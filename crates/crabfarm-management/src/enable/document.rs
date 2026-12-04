//! Atomic TOML persistence and comment/decor-preserving table edits.

use super::JOBS_MARKER;
use crate::cargo_cmd::INNER_WRAPPER_ENV;
use anyhow::Context;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, InlineTable, Item, Table, Value, value};

pub(super) fn read_doc(path: &Path) -> anyhow::Result<DocumentMut> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    text.parse::<DocumentMut>()
        .with_context(|| format!("{} is not valid TOML; not touching it", path.display()))
}

/// The file to write: a symlinked `config.toml` is followed, so the link
/// stays a link and the real file changes.
fn resolve_link(path: &Path) -> anyhow::Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path)
            .with_context(|| format!("{} is a symlink that cannot be followed", path.display())),
        _ => Ok(path.to_path_buf()),
    }
}

pub(super) fn write_if_changed(path: &Path, doc: &DocumentMut) -> anyhow::Result<()> {
    use std::io::Write;
    let target = resolve_link(path)?;
    let existing = std::fs::read_to_string(&target).ok();
    let mut new = doc.to_string();
    // Lines crabfarm adds end in `\n`; a file that uses CRLF keeps CRLF.
    if existing.as_deref().is_some_and(|t| t.contains("\r\n")) {
        new = new.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    if existing.as_deref() == Some(new.as_str()) {
        return Ok(());
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    // Replace in one step so an editor or cargo never sees half a file. The
    // temp name is unique, so two runs (or a leftover) never collide.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = target.with_file_name(format!(
        ".{name}.crabfarm-{}-{nanos}.tmp",
        std::process::id()
    ));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .with_context(|| format!("create {}", tmp.display()))?;
    let written = f.write_all(new.as_bytes()).and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write {}", tmp.display()));
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        anyhow::Error::new(e).context(format!("replace {}", target.display()))
    })
}

pub(super) fn table_mut<'a>(
    doc: &'a mut DocumentMut,
    name: &str,
    file: &Path,
) -> anyhow::Result<&'a mut dyn toml_edit::TableLike> {
    let item = doc.entry(name).or_insert(Item::Table(Table::new()));
    item.as_table_like_mut()
        .with_context(|| format!("`{name}` in {} is not a table", file.display()))
}

pub(super) fn str_of(item: &Item) -> Option<&str> {
    item.as_str()
}

/// Comment on the `[env]` line when crabfarm took the wrapper from OUTSIDE the
/// file (a parent directory or `CARGO_HOME`): `disable` then removes the entry
/// instead of putting a wrapper into the file that was never there.
pub(super) const INHERITED_MARKER: &str = " # crabfarm enable (inherited)";

/// The inner wrapper as stored in `[env]` (plain string or `{ value = .. }`),
/// and whether crabfarm took it from outside the file.
pub(super) fn env_inner(env: &dyn toml_edit::TableLike) -> Option<(String, bool)> {
    let item = env.get(INNER_WRAPPER_ENV)?;
    let inherited = item
        .as_value()
        .and_then(|v| v.decor().suffix())
        .and_then(|s| s.as_str())
        .is_some_and(|s| s.contains("crabfarm enable (inherited)"));
    if let Some(s) = item.as_str() {
        return Some((s.to_string(), inherited));
    }
    item.as_table_like()?
        .get("value")?
        .as_str()
        .map(|s| (s.to_string(), inherited))
}

/// `Programs/x` style values are relative to the folder above `.cargo`; the
/// `relative` flag makes cargo resolve them the same way for `[env]`.
pub(super) fn env_item_for(wrapper: &str) -> Item {
    if wrapper.contains(['/', '\\']) && !Path::new(wrapper).is_absolute() {
        let mut t = InlineTable::new();
        t.insert("value", wrapper.into());
        t.insert("relative", true.into());
        Item::Value(Value::InlineTable(t))
    } else {
        value(wrapper)
    }
}

/// What a table header has in front of it when its decor is unset: `toml_edit`
/// puts one newline (an empty line) before every table but the first.
const DEFAULT_TABLE_PREFIX: &str = "\n";

fn table_prefix(t: &Table) -> String {
    match t.decor().prefix() {
        Some(p) => p.as_str().unwrap_or_default().to_string(),
        None => DEFAULT_TABLE_PREFIX.to_string(),
    }
}

/// The comment lines of a prefix, ending in exactly one newline (the empty
/// lines that only separated them from the header dropped); `None` when the
/// prefix is only whitespace.
fn comment_part(prefix: &str) -> Option<String> {
    (!prefix.trim().is_empty()).then(|| format!("{}\n", prefix.trim_end_matches(['\n', '\r'])))
}

/// CF-33: `toml_edit` keeps comments after the file's last key as document
/// trailing, and a new table renders BEFORE them, splitting them from the
/// section they close. Move them in front of the new table instead.
pub(super) fn move_trailing_before(doc: &mut DocumentMut, new_table: &str) {
    let Some(comments) = doc.trailing().as_str().and_then(comment_part) else {
        return;
    };
    let Some(t) = doc.get_mut(new_table).and_then(Item::as_table_mut) else {
        return;
    };
    let own = table_prefix(t);
    t.decor_mut().set_prefix(format!("{comments}{own}"));
    doc.set_trailing("");
}

/// Where a table sits in the document, as keys and array indexes from the top.
#[derive(Debug, Clone)]
enum Seg {
    Key(String),
    Index(usize),
}

fn collect_tables(table: &Table, path: &mut Vec<Seg>, out: &mut Vec<(isize, Vec<Seg>)>) {
    for (k, item) in table.iter() {
        match item {
            Item::Table(t) => {
                path.push(Seg::Key(k.to_string()));
                if let Some(p) = t.position() {
                    out.push((p, path.clone()));
                }
                collect_tables(t, path, out);
                path.pop();
            }
            Item::ArrayOfTables(a) => {
                for (i, t) in a.iter().enumerate() {
                    path.push(Seg::Key(k.to_string()));
                    path.push(Seg::Index(i));
                    if let Some(p) = t.position() {
                        out.push((p, path.clone()));
                    }
                    collect_tables(t, path, out);
                    path.pop();
                    path.pop();
                }
            }
            _ => {}
        }
    }
}

fn table_at<'a>(doc: &'a mut DocumentMut, path: &[Seg]) -> Option<&'a mut Table> {
    let mut t: &mut Table = doc.as_table_mut();
    let mut i = 0;
    while i < path.len() {
        let Seg::Key(k) = &path[i] else { return None };
        match (t.get_mut(k)?, path.get(i + 1)) {
            (Item::ArrayOfTables(a), Some(Seg::Index(n))) => {
                t = a.get_mut(*n)?;
                i += 2;
            }
            (Item::Table(next), _) => {
                t = next;
                i += 1;
            }
            _ => return None,
        }
    }
    Some(t)
}

/// Remove a top-level table without losing the comments in front of its
/// header: they go to the table that follows it in the file, or to the end of
/// the file (the inverse of [`move_trailing_before`]).
pub(super) fn remove_table_keep_comments(doc: &mut DocumentMut, name: &str) {
    let Some(removed) = doc.remove(name) else {
        return;
    };
    let Some(t) = removed.as_table() else { return };
    let Some(comments) = comment_part(&table_prefix(t)) else {
        return;
    };
    let after = t.position();
    let mut all = Vec::new();
    collect_tables(doc.as_table(), &mut Vec::new(), &mut all);
    let next = after.and_then(|pos| {
        all.into_iter()
            .filter(|(p, _)| *p > pos)
            .min_by_key(|(p, _)| *p)
            .map(|(_, path)| path)
    });
    if let Some(next) = next.and_then(|path| table_at(doc, &path)) {
        let own = table_prefix(next);
        next.decor_mut().set_prefix(format!("{comments}{own}"));
        return;
    }
    let rest = doc.trailing().as_str().unwrap_or_default().to_string();
    doc.set_trailing(format!("{comments}{rest}"));
}

/// Replace a value, keeping the comment that trailed the old one.
pub(super) fn set_keep_decor(table: &mut dyn toml_edit::TableLike, key: &str, mut new: Value) {
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *new.decor_mut() = old.decor().clone();
    }
    table.insert(key, Item::Value(new));
}

/// What crabfarm remembers on the `jobs` line: the user's earlier value and
/// the user's own trailing comment (kept, so a comment never gets lost).
#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub(super) struct JobsMark {
    pub(super) was: Option<i64>,
    pub(super) comment: Option<String>,
}

pub(super) fn jobs_marker(item: &Item) -> Option<JobsMark> {
    let suffix = item.as_value()?.decor().suffix()?.as_str()?;
    let rest = suffix.trim().strip_prefix("# crabfarm enable")?;
    let (head, comment) = match rest.split_once(" | ") {
        Some((h, c)) => (h, Some(c.trim().to_string()).filter(|c| !c.is_empty())),
        None => (rest, None),
    };
    let head = head.trim();
    if head.is_empty() {
        return Some(JobsMark { was: None, comment });
    }
    let was = head.strip_prefix("(was ")?.strip_suffix(')')?;
    Some(JobsMark {
        was: was.trim().parse().ok(),
        comment,
    })
}

/// The user's own trailing comment of a value that crabfarm did not write.
pub(super) fn user_comment(item: &Item) -> Option<String> {
    let suffix = item.as_value()?.decor().suffix()?.as_str()?.trim();
    (suffix.starts_with('#') && !suffix.starts_with("# crabfarm enable"))
        .then(|| suffix.to_string())
}

pub(super) fn mark_suffix(mark: &JobsMark) -> String {
    let mut s = String::from(JOBS_MARKER);
    if let Some(w) = mark.was {
        s.push_str(&format!(" (was {w})"));
    }
    if let Some(c) = &mark.comment {
        s.push_str(&format!(" | {c}"));
    }
    s
}

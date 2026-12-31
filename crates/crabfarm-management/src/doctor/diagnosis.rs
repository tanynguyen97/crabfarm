//! Pure diagnostic findings from collected facts.

use super::{Facts, Finding, Fix, Level, f};
use crate::cargo_cmd;
use crate::node::Reach;
use std::path::Path;

pub(super) fn counter(c: &[(String, u64)], name: &str) -> u64 {
    c.iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| *v)
        .unwrap_or(0)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => {
            if cfg!(windows) {
                a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
            } else {
                a == b
            }
        }
    }
}

// ------------------------------------------------------------------ findings

pub(super) fn install_conflict(x: &Facts) -> Option<Finding> {
    let p = x.on_path.as_ref()?;
    if same_file(p, &x.exe) {
        return None;
    }
    let mut finding = f(
        Level::Warn,
        format!(
            "The `crabfarm` on PATH is another install: {} (this one is {}).",
            p.display(),
            x.exe.display()
        ),
    )
    .hint(if cfg!(windows) {
        "Fix user PATH in Crabfarm to prefer this install, then reopen the app and terminals. \
             System PATH can still take precedence. `crabfarm path add` from the install you want \
             (it moves that folder to the front of user PATH), then open a new terminal."
    } else {
        "Keep one install: uninstall the other, or run the one you want by its full path."
    });
    finding.can_align_user_path = cfg!(windows) && x.exe.is_file();
    Some(finding)
}

pub fn diagnose(x: &Facts) -> Vec<Finding> {
    let mut out = Vec::new();
    if let Some(status) = &x.routing {
        let installed = status.installed;
        let ready = installed && status.on_path && status.registered && !status.bypassed;
        let next = if !installed {
            "`crabfarm route install` installs the dispatcher"
        } else if !status.on_path {
            "open a new terminal (this process's PATH still starts with another Cargo), or check aliases and IDE Cargo paths"
        } else if !status.registered {
            "`crabfarm route enable` opts in the repository you are in"
        } else if status.bypassed {
            "unset CRABFARM_ROUTE to route again"
        } else {
            "verify in a terminal with `crabfarm route status`"
        };
        out.push(f(
            if ready { Level::Ok } else { Level::Note },
            status.summary(),
        ).hint(format!(
            "Cargo routing is separate from the CLI: `route install` adds only a `cargo` dispatcher, never `crabfarm` itself. \
             Next: {next}. Check with `crabfarm route status`; aliases and absolute IDE Cargo paths can bypass PATH routing. \
             Doctor never changes routing."
        )));
    }
    if let Some(esbuild) = &x.esbuild_status {
        match esbuild {
            super::RepoEsbuildStatus::Pinned { version } => {
                out.push(f(
                    Level::Ok,
                    format!("Node.js esbuild {version} is pinned for farm transforms."),
                ).hint("Use `crabfarm js transform --farm` (or `crabfarm js worker list`) to inspect or offload transforms."));
            }
            super::RepoEsbuildStatus::Unpinned { .. } => {
                out.push(
                    f(
                        Level::Warn,
                        "Node.js repository has a local esbuild binary that is not pinned yet.",
                    )
                    .hint("Choose Set up & repair to pin it in config.toml and reload this node."),
                );
            }
        }
    }
    let port = x.listen_port.unwrap_or(47070);

    // Farm membership.
    if x.in_farm {
        out.push(f(
            Level::Ok,
            if x.created_farm {
                "This machine is in a farm (it created it)."
            } else {
                "This machine is in a farm (it joined it)."
            },
        ));
    } else {
        out.push(
            f(Level::Problem, "This machine is in no farm yet.").hint(
                "On the first machine run `crabfarm farm create`. On every other one, run `crabfarm farm invite` on a machine \
                 of the farm and `crabfarm farm join <code>` here.",
            ),
        );
    }

    // The node.
    match (&x.node, x.node_running) {
        (Some(n), _) => {
            out.push(f(
                Level::Ok,
                format!(
                    "The node runs: {} ({}), {} slots for peers.",
                    n.local.node_name, n.local.host_triple, n.local.slots_total
                ),
            ));
            if x.unresponsive {
                out.push(
                    f(
                        Level::Warn,
                        "Wrappers skip the node for a while because it did not answer one of them a moment ago.",
                    )
                    .hint("It answers now; `--fix` drops that marker so builds use the farm again at once.")
                    .fix(Fix::ClearUnresponsive),
                );
            }
        }
        (None, true) => out.push(
            f(
                Level::Problem,
                "A node holds the data directory but does not answer (an older crabfarm version, or it hangs).",
            )
            .hint("Run `crabfarm node --stop`, then `crabfarm doctor --fix` to start the node of this install."),
        ),
        (None, false) => {
            let mut finding = f(
                Level::Problem,
                "The node is not running, so every rustc runs locally.",
            )
            .hint("Start it with `crabfarm node` (or `crabfarm service install` to start it at every sign-in).");
            if x.in_farm {
                finding = finding.fix(Fix::StartNode);
            }
            out.push(finding);
        }
    }

    // Autostart.
    if let Some(a) = &x.autostart {
        if a.stale {
            out.push(
                f(
                    Level::Warn,
                    "Autostart starts a different crabfarm install than this one.",
                )
                .hint("`crabfarm service install` points it at this install (`--fix` does that).")
                .fix(Fix::RepairAutostart),
            );
        } else if !a.autostart {
            out.push(f(
                Level::Note,
                "Autostart is off: after a restart the node runs only once you start it (`crabfarm service install` turns it on).",
            ));
        }
    }

    // PATH.
    let dispatcher = x.routing.as_ref().is_some_and(|s| s.installed && s.on_path);
    match &x.on_path {
        None => out.push(
            f(
                Level::Warn,
                "`crabfarm` is not on PATH, so terminals do not find it.",
            )
            .hint(if cfg!(windows) {
                if dispatcher {
                    "`route install` only adds the Cargo dispatcher, not `crabfarm`. Run this install's `crabfarm path add` \
                     (it uses its own executable, there is no path argument), then open a new terminal."
                } else {
                    "Run `crabfarm path add` from this install (it uses its own executable, there is no path argument), \
                     then open a new terminal."
                }
            } else {
                "Run `crabfarm path add` for the line to put into your shell profile."
            }),
        ),
        Some(_) => {
            if let Some(conflict) = install_conflict(x) {
                out.push(conflict);
            }
        }
    }

    // A wrapper in the environment wins over every config file.
    let routed = x
        .routing
        .as_ref()
        .is_some_and(|s| s.installed && s.on_path && s.registered && !s.bypassed);
    for (var, value) in x.env_wrappers.iter().filter(|_| !routed) {
        out.push(
            f(
                Level::Problem,
                format!(
                    "{var}={value} is set in the environment, so plain `cargo build` runs `{value}` and never crabfarm, \
                     whatever `crabfarm enable` wrote. Crates cargo builds that way are also unknown to crabfarm, and \
                     the farm keeps everything that depends on them local (UnknownDependency)."
                ),
            )
            .hint(format!(
                "Build with `crabfarm cargo build` (it keeps `{value}` for local compiles), or put `{value}` behind crabfarm \
                 for good: set CRABFARM_INNER_WRAPPER={value}, remove {var}{}, open a new terminal and run `crabfarm enable --global`.",
                if cfg!(windows) {
                    " (Settings > System > About > Advanced system settings > Environment Variables; it may be set for the user and for the machine)"
                } else {
                    " from your shell profile"
                }
            )),
        );
    }

    // This project.
    if let Some(p) = &x.project {
        match &p.config_wrapper {
            _ if routed => out.push(f(Level::Ok, "Plain Cargo compile commands here route through crabfarm; existing wrappers stay available for local compiles.")),
            None => out.push(f(
                Level::Note,
                format!(
                    "Plain `cargo build` in {} does not use crabfarm: no config names a rustc wrapper. \
                     `crabfarm enable` (this project) or `crabfarm enable --global` sets it; `crabfarm cargo build` works without.",
                    p.root.display()
                ),
            )),
            Some((w, file)) if cargo_cmd::is_crabfarm(w, Some(&x.exe)) => {
                if !Path::new(w).is_file() && Path::new(w).is_absolute() {
                    out.push(
                        f(
                            Level::Problem,
                            format!(
                                "{} names crabfarm at {w}, which does not exist: cargo fails there.",
                                file.display()
                            ),
                        )
                        .hint("Run `crabfarm enable` again (with `--global` when that file is the global one)."),
                    );
                } else if Path::new(w).is_absolute() && !same_file(Path::new(w), &x.exe) {
                    out.push(
                        f(
                            Level::Warn,
                            format!(
                                "{} names another crabfarm install: {w}.",
                                file.display()
                            ),
                        )
                        .hint("Run `crabfarm enable` again with the install you want to use."),
                    );
                } else if x.env_wrappers.is_empty() {
                    out.push(f(
                        Level::Ok,
                        format!("Plain `cargo build` here uses crabfarm ({}).", file.display()),
                    ));
                }
            }
            Some((w, file)) if w.is_empty() => out.push(f(
                Level::Note,
                format!("{} switches the rustc wrapper off for this project.", file.display()),
            )),
            Some((w, file)) => out.push(f(
                Level::Note,
                format!(
                    "Plain `cargo build` here uses `{w}` ({}), not crabfarm. `crabfarm enable` puts crabfarm in front and keeps `{w}` for local compiles.",
                    file.display()
                ),
            )),
        }
        if let Some(l) = &p.libs {
            let unknown = l.unrecorded + l.changed;
            let unknown_jobs = x
                .node
                .as_ref()
                .map(|n| counter(&n.counters, "local.UnknownDependency"))
                .unwrap_or(0);
            if l.total > 0 && unknown > 0 {
                let hint = if unknown_jobs > 0 || l.changed > 0 {
                    "Missing records can follow eviction, Clippy or other unsupported invocations, or builds that bypassed the node. \
                     Check the artifact path in node.log and rebuild the affected dependencies through crabfarm using fresh Cargo outputs. \
                     If an artifact changed, check what rewrote it before rebuilding."
                } else {
                    "No job fell back for `UnknownDependency` in this node session. These artifacts may come from \
                     evicted dependency history, a build that bypassed the node, or an unsupported invocation such as Clippy."
                };
                out.push(
                    f(
                        if unknown_jobs > 0 { Level::Warn } else { Level::Note },
                        format!(
                            "{} of {} libraries in {} lack a current crabfarm dependency record{}. Crates that depend on them build locally (UnknownDependency).",
                            unknown,
                            l.total,
                            l.dir.display(),
                            if l.changed > 0 {
                                format!(" or changed since being recorded ({} of them)", l.changed)
                            } else {
                                String::new()
                            }
                        ),
                    )
                    .hint(hint),
                );
            }
        }
    } else if let Some(n) = &x.node {
        let jobs = counter(&n.counters, "local.UnknownDependency");
        if jobs > 0 {
            out.push(f(
                Level::Note,
                format!(
                    "{jobs} jobs stayed local because a dependency was unknown to crabfarm; run `crabfarm doctor` inside the project to see why."
                ),
            ));
        }
    }

    // Peers.
    if let Some(n) = &x.node {
        if n.peers.is_empty() {
            out.push(
                f(Level::Warn, "The node knows no peers, so nothing is built elsewhere.").hint(
                    "Run `crabfarm farm invite` here and `crabfarm farm join <code>` on another machine. A machine that \
                     created its own farm cannot see this one: `crabfarm farm leave` there, then join.",
                ),
            );
        } else if n.peers.iter().all(|(_, s)| s.is_none()) {
            out.push(
                f(Level::Problem, "No peer is online.").hint(format!(
                    "Start the node on the other machines. When it runs there and `crabfarm status` there does not list this \
                     machine either, check that they can open TCP port {port} to each other and that both are in the same farm."
                )),
            );
        }
        for (p, s) in &n.peers {
            let Some(st) = s.as_ref() else {
                continue;
            };
            if !st.accepting {
                out.push(f(
                    Level::Note,
                    format!(
                        "{} is online, but does not accept remote jobs (`accept_remote_jobs = false`).",
                        p.node_name
                    ),
                ));
                continue;
            }
            let reach = Reach::from_code(counter(
                &n.counters,
                &format!("reach.{}", p.node_id.to_hex()),
            ));
            match reach {
                Reach::Failing => out.push(
                    f(
                        Level::Problem,
                        format!(
                            "{} is online, but job connections fail in both directions (status gets through, jobs do not).",
                            p.node_name
                        ),
                    )
                    .hint(format!(
                        "Allow crabfarmd to accept TCP port {port} in the firewall of at least one of the two machines, \
                         or connect them through a network that routes both ways."
                    )),
                ),
                Reach::DialBack => out.push(f(
                    Level::Note,
                    format!(
                        "{} cannot be reached from here, so it connects back for every job (dial-back). That works; \
                         opening TCP port {port} towards {} in its firewall or router makes it direct.",
                        p.node_name, p.node_name
                    ),
                )),
                Reach::Direct => out.push(f(Level::Ok, format!("{} is online and takes jobs directly.", p.node_name))),
                Reach::Untried => out.push(f(
                    Level::Ok,
                    format!("{} is online (no job sent to it yet).", p.node_name),
                )),
            }
        }
    }
    if let Some(tools) = &x.macos {
        out.extend(super::macos::diagnose(x, tools));
    }
    if out.iter().any(|x| x.level >= Level::Warn) {
        let where_log = x
            .log_path
            .as_ref()
            .map(|p| format!(" ({})", p.display()))
            .unwrap_or_default();
        out.push(f(
            Level::Note,
            format!(
                "Node log{where_log}: restart the node with `CRABFARM_LOG=debug` for verbose connection and dependency traces."
            ),
        ));
    }
    out
}

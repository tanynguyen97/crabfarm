use super::Reply;
use crabfarm::ccache;

pub(super) fn clear(dir: &std::path::Path) -> anyhow::Result<Reply> {
    ccache::clear(dir)?;
    Ok(Reply::Cleared(ccache::disk_usage(dir)))
}

pub(super) fn usage(dir: &std::path::Path) -> anyhow::Result<Reply> {
    Ok(Reply::Cache(ccache::disk_usage(dir)))
}

pub(super) fn open(dir: &std::path::Path) -> anyhow::Result<Reply> {
    let root = ccache::try_root_dir(dir)?;
    std::fs::create_dir_all(&root)?;
    crabfarm::shell::open_directory(&root)?;
    Ok(Reply::Message("Opened the local cache folder."))
}

pub(super) fn change(
    dir: &std::path::Path,
    path: &std::path::Path,
    mode: crabfarm::cache_admin::ChangeMode,
) -> anyhow::Result<Reply> {
    crabfarm::cache_admin::change_location(dir, path, mode)?;
    Ok(Reply::Done(
        "Cache folder changed. Start the node when ready. The original folder was retained.",
    ))
}

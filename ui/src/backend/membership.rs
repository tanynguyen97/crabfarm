use super::Reply;
use crabfarm::farm;
use zeroize::Zeroizing;

pub(super) fn setup(
    dir: &std::path::Path,
    name: String,
    code: Zeroizing<String>,
) -> anyhow::Result<Reply> {
    anyhow::ensure!(!farm::has_identity(dir), "already in a farm");
    if code.trim().is_empty() {
        crabfarm::farm_admin::create(dir, &name)?;
    } else {
        let code = farm::JoinCode::parse(&code)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(crabfarm::farm_admin::join(dir, &name, &code))?;
    }
    Ok(Reply::Done("Farm configured. Start the node when ready."))
}
pub(super) fn invite(dir: &std::path::Path, address: String) -> anyhow::Result<Reply> {
    let code = crabfarm::farm_admin::invite(dir, address)?;
    Ok(Reply::Invite(Zeroizing::new(code.encode())))
}

pub(super) fn join_farm(
    dir: &std::path::Path,
    name: String,
    code: Zeroizing<String>,
) -> anyhow::Result<Reply> {
    // Parse before leaving, so malformed/empty input never changes the old farm.
    let code = farm::JoinCode::parse(code.trim())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(crabfarm::farm_admin::join_another(dir, &name, &code))?;
    Ok(Reply::Done("Joined the farm. Start the node when ready."))
}

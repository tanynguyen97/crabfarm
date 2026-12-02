//! The application's compatibility facade retains library type identity.
use crabfarm::proto::{ClientPath, Message, PathStyle};

#[test]
fn facade_and_extracted_crate_share_type_identity() {
    let path: crabfarm_protocol::proto::ClientPath =
        ClientPath::parse(PathStyle::Posix, "/src/lib.rs").unwrap();
    let _: ClientPath = path;
    let message: crabfarm_protocol::proto::Message = Message::QueryStatus;
    let _: Message = message;
    let map = crabfarm::paths::SandboxMap::new(std::path::PathBuf::from("sandbox"));
    let _: crabfarm_protocol::paths::SandboxMap = map;
}

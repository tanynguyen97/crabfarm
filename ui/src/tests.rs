use super::abandoned_install;

#[test]
fn a_tray_launch_without_its_cli_leaves_the_folder_to_the_removal() {
    let root =
        std::env::temp_dir().join(format!("crabfarm-abandoned-install-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let ui = root.join(format!("crabfarm-ui{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&ui, b"fixture").unwrap();
    assert!(abandoned_install(&ui, true));
    assert!(!abandoned_install(&ui, false));
    std::fs::write(
        root.join(format!("crabfarm{}", std::env::consts::EXE_SUFFIX)),
        b"fixture",
    )
    .unwrap();
    assert!(!abandoned_install(&ui, true));
    std::fs::remove_dir_all(&root).unwrap();
}

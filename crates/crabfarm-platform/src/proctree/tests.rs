#[cfg(windows)]
#[test]
fn configured_child_cannot_exit_before_tree_adoption() {
    use super::*;
    use std::process::Stdio;

    let mut command = Command::new("cmd.exe");
    command.args(["/D", "/C", "exit", "0"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure(&mut command);
    let mut child = command.spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(
        child.try_wait().unwrap().is_none(),
        "child ran before adoption"
    );
    let mut tree = ProcessTree::adopt_std(&child).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "adopted child did not resume"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(status.success());
    tree.finished();
}

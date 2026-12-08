use super::*;

fn fixture() -> (Updates, mpsc::Sender<Event>) {
    let mut updates = Updates {
        supported: false,
        ..Default::default()
    };
    let (sender, receiver) = mpsc::channel();
    updates.receiver = Some(receiver);
    (updates, sender)
}

#[test]
fn check_results_and_download_progress_are_distinct_from_installation() {
    let (mut updates, sender) = fixture();
    sender.send(Event::Checked(Ok(None))).unwrap();
    assert!(updates.tick());
    assert!(!updates.busy());
    assert!(!updates.can_install());
    assert!(!updates.restart());
    let (mut updates, sender) = fixture();
    sender
        .send(Event::Progress(UpdateProgress::Downloading {
            received: 25,
            total: Some(100),
        }))
        .unwrap();
    assert!(updates.tick());
    assert!(updates.message().contains("25%"));
    assert!(!updates.restart());
}

#[test]
fn only_successful_automatic_install_requests_a_restart() {
    for success in [false, true] {
        let (mut updates, sender) = fixture();
        updates.installing = true;
        updates.auto_install = true;
        updates.auto_restart = true;
        let result = if success {
            Ok(UpdateOutcome::Installed)
        } else {
            Err(anyhow::anyhow!("private error"))
        };
        sender.send(Event::Installed(result)).unwrap();
        assert!(updates.tick());
        assert!(!updates.busy());
        assert!(!updates.installing());
        assert_eq!(updates.should_auto_restart(), success);
        assert!(!updates.message().contains("private error"));
    }
}

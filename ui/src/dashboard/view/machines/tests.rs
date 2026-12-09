use crate::dashboard::{Action, Block, Dashboard, Message, Tab, tests::snapshot};
use crate::state::State;
use crabfarm::proto::{NodeId, PeerInfo};
use iced::window;

fn fixture() -> Dashboard {
    let (state, _, _) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    let mut snapshot = snapshot();
    snapshot.in_farm = true;
    snapshot.can_invite = true;
    snapshot.settings.node_name = "Garden PC".into();
    snapshot.peers.push((
        PeerInfo {
            node_id: NodeId([7; 16]),
            node_name: "Offline desktop".into(),
            addrs: vec!["desktop.tailnet:47070".into()],
            last_seen: 0,
        },
        None,
    ));
    ui.state.snapshot = Some(Box::new(snapshot));
    ui.state.tab = Tab::Machines;
    ui.rebuild();
    ui
}

fn text(ui: &Dashboard) -> String {
    ui.blocks
        .iter()
        .filter_map(|b| match b {
            Block::Text { content, .. } => Some(content.text()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn summary_leads_with_capacity_and_shows_the_map_by_default() {
    let ui = fixture();
    assert!(text(&ui).contains("Farm at a glance"));
    assert!(ui.blocks.iter().any(|b| matches!(b, Block::FarmMap(_))));
    assert!(text(&ui).contains("Garden PC"));
    assert!(text(&ui).contains("Offline desktop"));
    let metrics = ui
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::MachineMetrics(metrics) => Some(metrics),
            _ => None,
        })
        .unwrap();
    assert_eq!(metrics[0].value, "0");
    assert_eq!(metrics[1].value, "—", "stopped-node capacity is unknown");
    assert_eq!(
        metrics[2].value, "—",
        "stopped-node serving count is unknown"
    );
    assert_eq!(metrics[3].value, "1");
}

#[test]
fn offline_machine_details_remain_accessible() {
    let mut ui = fixture();
    let id = NodeId([7; 16]);
    assert!(ui.blocks.iter().any(|b| matches!(b, Block::Buttons(actions)
        if actions.iter().any(|(_, action, enabled)| matches!(action, Action::PeerDetails(peer) if *peer == id) && *enabled))));
    ui.state.machine_tests.insert(
        (id, false),
        (crabfarm::proto::MachineTestOutcome::Passed, 500),
    );
    let _ = ui.update(Message::Act(Action::PeerDetails(id)));
    let details = text(&ui);
    assert!(details.contains("desktop.tailnet:47070"));
    assert!(details.contains(&id.to_hex()));
    assert!(details.contains("Start the remote node"));
    let tests: Vec<_> = ui
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::MachineTest(test) => Some(test),
            _ => None,
        })
        .collect();
    assert_eq!(tests.len(), 2);
    assert!(
        tests
            .iter()
            .all(|test| !test.enabled && !test.detail.is_empty())
    );
    assert!(tests[0].result.as_deref().unwrap().contains("Passed"));
    assert!(tests[0].result.as_deref().unwrap().contains("0.5 s"));
    assert!(tests[1].result.is_none());
}

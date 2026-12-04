use super::*;

struct Fake {
    valid: bool,
    calls: Vec<&'static str>,
    gathers: usize,
    fail_start: bool,
    fail_setup: bool,
    already_running: bool,
    in_farm: bool,
    marker: bool,
}
impl Host for Fake {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.valid, "invalid repository");
        Ok(())
    }
    fn gather(&mut self) -> anyhow::Result<Facts> {
        self.gathers += 1;
        let mut facts = super::super::tests::healthy();
        if (!self.already_running && self.gathers == 1) || self.fail_start {
            facts.node = None;
            facts.node_running = false;
        }
        facts.in_farm = self.in_farm;
        facts.unresponsive = self.marker;
        facts.autostart.as_mut().unwrap().stale = true;
        Ok(facts)
    }
    fn setup_repository(&mut self) -> RepositorySetup {
        self.calls.push("setup");
        RepositorySetup {
            repaired: 1,
            failed: self.fail_setup,
        }
    }
    fn repair(&mut self, fix: Fix, _: &Path) -> anyhow::Result<()> {
        match fix {
            Fix::StartNode => {
                self.calls.push("start");
                anyhow::ensure!(!self.fail_start, "private backend error");
            }
            Fix::ClearUnresponsive => {
                self.calls.push("clear");
                self.marker = false;
            }
            Fix::RepairAutostart => panic!("maintenance must leave startup alone"),
        }
        Ok(())
    }
}
fn fixture() -> Fake {
    Fake {
        valid: true,
        calls: vec![],
        gathers: 0,
        fail_start: false,
        fail_setup: false,
        already_running: false,
        in_farm: true,
        marker: false,
    }
}
#[test]
fn invalid_repository_never_starts_or_installs_anything() {
    let mut host = fixture();
    host.valid = false;
    assert!(maintain_with(&mut host).is_err());
    assert!(host.calls.is_empty());
    assert_eq!(host.gathers, 0);
}
#[test]
fn maintenance_repairs_then_reports_fresh_findings_without_changing_startup() {
    let mut host = fixture();
    let result = maintain_with(&mut host).unwrap();
    assert_eq!(host.calls, ["setup", "start"]);
    assert_eq!(host.gathers, 2);
    assert_eq!(result.repaired, 2);
    assert_eq!(result.failed, 0);
    assert!(
        !result
            .findings
            .iter()
            .any(|f| f.fix == Some(Fix::StartNode))
    );
    assert!(
        result
            .findings
            .iter()
            .any(|f| f.fix == Some(Fix::RepairAutostart))
    );
}
#[test]
fn failed_repair_keeps_remaining_problems_and_never_exposes_backend_error() {
    let mut host = fixture();
    host.fail_start = true;
    let result = maintain_with(&mut host).unwrap();
    assert_eq!(host.gathers, 2);
    assert_eq!(result.failed, 1);
    assert!(
        result
            .findings
            .iter()
            .any(|f| f.fix == Some(Fix::StartNode))
    );
    assert!(!super::super::render(&result.findings).contains("private backend error"));
}

#[test]
fn partial_repository_setup_is_counted_and_does_not_skip_runtime_repairs() {
    let mut host = fixture();
    host.fail_setup = true;
    let result = maintain_with(&mut host).unwrap();
    assert_eq!(host.calls, ["setup", "start"]);
    assert_eq!(result.repaired, 2);
    assert_eq!(result.failed, 1);
}
#[test]
fn running_node_is_not_started_again() {
    let mut host = fixture();
    host.already_running = true;
    let result = maintain_with(&mut host).unwrap();
    assert_eq!(host.calls, ["setup"]);
    assert_eq!(result.repaired, 1);
}
#[test]
fn missing_farm_is_reported_without_creating_or_starting_one() {
    let mut host = fixture();
    host.in_farm = false;
    let result = maintain_with(&mut host).unwrap();
    assert_eq!(host.calls, ["setup"]);
    assert!(result.findings.iter().any(|f| f.text.contains("no farm")));
}

#[test]
fn starting_node_also_clears_old_connection_delay_in_the_same_maintenance_run() {
    let mut host = fixture();
    host.marker = true;
    let result = maintain_with(&mut host).unwrap();
    assert_eq!(host.calls, ["setup", "start", "clear"]);
    assert_eq!(result.repaired, 3);
    assert!(
        !result
            .findings
            .iter()
            .any(|f| f.fix == Some(Fix::ClearUnresponsive))
    );
}

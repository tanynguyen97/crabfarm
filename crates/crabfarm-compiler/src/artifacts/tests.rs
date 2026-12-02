use super::*;

#[test]
fn oversized_output_is_rejected_before_reading() {
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len(MAX_OUTPUT_BYTES + 1).unwrap();
    assert!(read_output(file.path()).is_err());
}
#[test]
fn diagnostic_budget_rejects_line_and_total_overflow() {
    let mut budget = DiagnosticBudget::default();
    assert!(budget.admit(MAX_DIAGNOSTIC_LINE + 1).is_err());
    for _ in 0..63 {
        budget.admit(MAX_DIAGNOSTIC_LINE).unwrap();
    }
    assert!(budget.admit(MAX_DIAGNOSTIC_LINE).is_err());
}

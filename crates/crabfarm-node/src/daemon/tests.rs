use super::*;
use tokio_util::sync::CancellationToken;

#[test]
fn an_unavailable_console_signal_does_not_stop_a_background_node() {
    let token = CancellationToken::new();
    handle_shutdown_signal(
        &token,
        Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
    );
    assert!(
        !token.is_cancelled(),
        "a signal registration error is not Ctrl-C"
    );
}

#[test]
fn receiving_ctrl_c_requests_shutdown() {
    let token = CancellationToken::new();
    handle_shutdown_signal(&token, Ok(()));
    assert!(token.is_cancelled());
}

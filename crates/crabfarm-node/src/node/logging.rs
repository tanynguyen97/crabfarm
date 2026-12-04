//! Daemon tracing sinks and log initialization.

use super::lock;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Tracing to stderr and to `<data>/logs/node.log` (appended; rotation is P2).
/// `CRABFARM_LOG` selects the level (default `info`).
pub fn init_logging(data_dir: &Path) {
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone)]
    struct Tee(Option<Arc<Mutex<std::fs::File>>>);
    struct TeeWriter(Tee);
    impl std::io::Write for TeeWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let _ = std::io::stderr().write_all(buf);
            if let Some(f) = &(self.0).0 {
                let _ = lock(f).write_all(buf);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> MakeWriter<'a> for Tee {
        type Writer = TeeWriter;
        fn make_writer(&'a self) -> TeeWriter {
            TeeWriter(self.clone())
        }
    }
    let logs = data_dir.join("logs");
    let file = std::fs::create_dir_all(&logs)
        .ok()
        .and_then(|_| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(logs.join("node.log"))
                .ok()
        })
        .map(|f| Arc::new(Mutex::new(f)));
    let filter = tracing_subscriber::EnvFilter::try_from_env("CRABFARM_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Tee(file))
        .try_init();
}

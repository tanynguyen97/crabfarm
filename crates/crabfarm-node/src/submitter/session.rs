//! Authenticated IPC request routing. Classification is per frame, not per connection.
use super::*;

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Admin,
    Compiler,
    Esbuild,
    MachineTest,
    Close,
}

fn route(message: &Message) -> Route {
    match message {
        Message::QueryStatus
        | Message::QueryActivity
        | Message::ReloadSettings
        | Message::Shutdown
        | Message::ShutdownIfIdle => Route::Admin,
        Message::Submit { .. } | Message::QueueLocal { .. } | Message::TrackLocalLibrary { .. } => {
            Route::Compiler
        }
        Message::SubmitEsbuild { .. } => Route::Esbuild,
        Message::RunMachineTest { .. } => Route::MachineTest,
        _ => Route::Close,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AdminOutcome {
    Continue,
    Close,
}

impl Node {
    /// Serve one connection already authenticated by the IPC listener.
    pub async fn handle_ipc(self: Arc<Self>, mut link: Link) {
        while let Some(message) = link.recv().await {
            match route(&message) {
                Route::Admin => {
                    if self.handle_admin_request(&mut link, message).await == AdminOutcome::Close {
                        break;
                    }
                }
                Route::Compiler => {
                    let Some(_work) = self.update_idle.admit(&self.shutdown) else {
                        break;
                    };
                    self.handle_compiler_session(&mut link, message).await;
                    break;
                }
                Route::Esbuild => {
                    let Some(_work) = self.update_idle.admit(&self.shutdown) else {
                        break;
                    };
                    self.handle_esbuild_session(&mut link, message).await;
                    break;
                }
                Route::MachineTest => {
                    if let Message::RunMachineTest { peer, reverse } = message {
                        // The machine-test handler takes ownership and closes the link.
                        self.respond_machine_test(link, peer, reverse).await;
                        return;
                    }
                    unreachable!();
                }
                Route::Close => break,
            }
        }
        link.close().await;
    }

    async fn handle_admin_request(
        self: &Arc<Self>,
        link: &mut Link,
        request: Message,
    ) -> AdminOutcome {
        let reply = match request {
            Message::QueryActivity => Message::RecentActivity {
                jobs: lock(&self.activity).snapshot(),
            },
            Message::QueryStatus => self.farm_status(),
            Message::ReloadSettings => {
                let node = self.clone();
                let result = self.tasks.blocking(move || node.reload_settings()).await;
                if matches!(result, Ok(Ok(()))) {
                    Message::SettingsReloaded
                } else {
                    Message::Error {
                        message:
                            "Settings could not be reloaded; the active settings were retained."
                                .into(),
                    }
                }
            }
            Message::ShutdownIfIdle => {
                if self.update_idle.stop_if_idle(
                    &self.shutdown,
                    std::time::Duration::from_secs(crate::proto::AUTO_UPDATE_IDLE_SECS),
                ) {
                    tracing::info!("idle update stop requested over local IPC");
                    return AdminOutcome::Close;
                }
                Message::Error {
                    message: "Node is not idle long enough for an automatic update.".into(),
                }
            }
            Message::Shutdown => {
                tracing::info!("stop requested over local IPC");
                self.shutdown.cancel();
                return AdminOutcome::Close;
            }
            _ => unreachable!("only administrative requests enter this handler"),
        };
        if link.send(reply).await.is_ok() {
            AdminOutcome::Continue
        } else {
            AdminOutcome::Close
        }
    }
}

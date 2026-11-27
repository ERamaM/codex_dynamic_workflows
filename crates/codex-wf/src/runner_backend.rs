use wf_core::{EventSink, RunEvent, config::BackendMode};

use std::sync::Arc;
use wf_codex::{AppServerBackend, CodexBackend};
use wf_core::AgentBackend;

pub(super) enum Backend {
    Provided(Arc<dyn AgentBackend>),
    Native(CodexBackend),
}

pub(super) struct Active {
    pub(super) agent: Arc<dyn AgentBackend>,
    server: Option<Arc<AppServerBackend>>,
}

pub(super) fn approval_gate(
    config: &wf_core::config::ApprovalConfig,
    sink: Arc<dyn EventSink>,
) -> Arc<wf_engine::ApprovalGate> {
    Arc::new(wf_engine::ApprovalGate::new(
        config.interactive,
        std::time::Duration::from_secs(config.timeout_secs),
        sink,
    ))
}

impl Backend {
    pub(super) async fn activate(
        self,
        mode: BackendMode,
        sink: &dyn EventSink,
        approvals: Arc<wf_engine::ApprovalGate>,
    ) -> Result<Active, String> {
        match self {
            Self::Provided(agent) => Ok(Active {
                agent,
                server: None,
            }),
            Self::Native(exec) => {
                let server = select(
                    mode,
                    sink,
                    AppServerBackend::launch(exec.clone(), Some(approvals)),
                )
                .await?
                .map(Arc::new);
                let agent: Arc<dyn AgentBackend> = match &server {
                    Some(server) => server.clone(),
                    None => Arc::new(exec),
                };
                Ok(Active { agent, server })
            }
        }
    }
}
impl Active {
    pub(super) async fn shutdown(self, sink: &dyn EventSink) -> Result<(), String> {
        if let Some(server) = self.server
            && let Err(error) = server.shutdown().await
        {
            sink.emit_async(RunEvent::Limit {
                message: format!("app-server cleanup failed: {error}"),
            })
            .await?;
        }
        Ok(())
    }
}

async fn select<T>(
    mode: BackendMode,
    sink: &dyn EventSink,
    launch: impl Future<Output = Result<T, String>>,
) -> Result<Option<T>, String> {
    if mode == BackendMode::Exec {
        return Ok(None);
    }
    match launch.await {
        Ok(server) => Ok(Some(server)),
        Err(error) if mode == BackendMode::Auto => {
            sink.emit_async(RunEvent::Limit {
                message: format!("app-server unavailable, using exec: {error}"),
            })
            .await?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Events(Mutex<Vec<RunEvent>>);
    impl EventSink for Events {
        fn emit(&self, event: &RunEvent) -> Result<(), String> {
            self.0.lock().unwrap().push(event.clone());
            Ok(())
        }
    }

    #[tokio::test]
    async fn auto_backend_falls_back_to_exec_with_explicit_limit_notice() {
        let events = Events::default();
        let launch = || async { Err::<(), _>("handshake failed".into()) };
        assert_eq!(
            select(BackendMode::Auto, &events, launch()).await.unwrap(),
            None
        );
        assert!(
            matches!(events.0.lock().unwrap().as_slice(), [RunEvent::Limit { message }] if message.contains("exec") && message.contains("handshake failed"))
        );
        assert_eq!(
            select(BackendMode::AppServer, &events, launch())
                .await
                .unwrap_err(),
            "handshake failed"
        );
        assert_eq!(
            select(BackendMode::Exec, &events, async {
                panic!("exec must not launch app-server")
            })
            .await
            .unwrap(),
            None::<()>
        );
        assert_eq!(
            select(BackendMode::Auto, &events, async { Ok(5) })
                .await
                .unwrap(),
            Some(5)
        );
    }
}

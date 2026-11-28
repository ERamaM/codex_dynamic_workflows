use crate::{SessionHost, SessionRef};
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc};
use wf_core::{HostAdminBackend, SessionRequest, SessionResponse};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeliveryError {
    #[error("Codex session is closed; it will not be resumed")]
    SessionClosed,
    #[error("Codex session is busy; retain one pending delivery")]
    Busy,
    #[error("temporary session state read failure: {0}")]
    Transient(String),
    #[error("session delivery failed: {0}")]
    Failed(String),
}
pub trait Delivery: Send + Sync {
    /// Local host lifetime check; no model or RPC polling is required while a
    /// monitor is quiet. Unknown lifetime fails rather than assuming it is live.
    /// # Errors
    /// Reports an unknown, inaccessible or unsupported host lifetime guard.
    fn is_alive(&self, _session: &SessionRef) -> Result<bool, DeliveryError> {
        Err(DeliveryError::Failed(
            "delivery has no session lifetime guard".into(),
        ))
    }
    fn send<'a>(
        &'a self,
        session: &'a SessionRef,
        message: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), DeliveryError>> + Send + 'a>>;
}
pub struct CodexQueueDelivery {
    root: PathBuf,
    backend: Arc<dyn HostAdminBackend>,
}
impl std::fmt::Debug for CodexQueueDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexQueueDelivery")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}
impl CodexQueueDelivery {
    #[must_use]
    pub fn new(root: PathBuf, backend: Arc<dyn HostAdminBackend>) -> Self {
        Self { root, backend }
    }
    fn alive(&self, session: &SessionRef) -> Result<(), DeliveryError> {
        if SessionHost::is_alive(&self.root, session).map_err(DeliveryError::Failed)? {
            Ok(())
        } else {
            Err(DeliveryError::SessionClosed)
        }
    }
    fn rpc_error(&self, session: &SessionRef, error: String, read_only: bool) -> DeliveryError {
        if let Err(error) = self.alive(session) {
            return error;
        }
        if read_only {
            DeliveryError::Transient(error)
        } else {
            DeliveryError::Failed(error)
        }
    }
    fn endpoint_error(&self, session: &SessionRef, error: &std::io::Error) -> DeliveryError {
        if error.kind() == std::io::ErrorKind::NotFound
            && let Err(lifetime) = self.alive(session)
        {
            return lifetime;
        }
        DeliveryError::Failed(error.to_string())
    }
    async fn deliver(&self, session: &SessionRef, message: &str) -> Result<(), DeliveryError> {
        self.alive(session)?;
        if message.len() > 64 * 1024 {
            return Err(DeliveryError::Failed(
                "message exceeds 64 KiB delivery limit".into(),
            ));
        }
        if session.thread_id.is_empty()
            || session.thread_id.len() > 128
            || !session
                .thread_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(DeliveryError::Failed("invalid calling thread id".into()));
        }
        let endpoint = SessionHost::read_endpoint(&self.root, session)
            .map_err(|error| self.endpoint_error(session, &error))?;
        let lease = SessionHost::lease(&self.root, session).map_err(DeliveryError::Failed)?;
        let reply = self
            .backend
            .session(SessionRequest::DeliverIfIdle {
                home: endpoint.home,
                socket: endpoint.socket,
                thread_id: session.thread_id.clone(),
                message: message.into(),
                lease: Some(lease),
            })
            .await
            .map_err(|error| self.rpc_error(session, error, false))?;
        match reply {
            SessionResponse::Delivered => Ok(()),
            SessionResponse::Busy => Err(DeliveryError::Busy),
            SessionResponse::Closed => Err(DeliveryError::SessionClosed),
            SessionResponse::ReadUnavailable(error) => Err(self.rpc_error(session, error, true)),
            _ => Err(DeliveryError::Failed(
                "unexpected combined delivery response".into(),
            )),
        }
    }
}

impl Delivery for CodexQueueDelivery {
    fn is_alive(&self, session: &SessionRef) -> Result<bool, DeliveryError> {
        SessionHost::is_alive(&self.root, session).map_err(DeliveryError::Failed)
    }
    fn send<'a>(
        &'a self,
        session: &'a SessionRef,
        message: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), DeliveryError>> + Send + 'a>> {
        Box::pin(self.deliver(session, message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_maps_missing_endpoint_to_session_closed_when_host_dead() {
        struct Fixture;
        impl HostAdminBackend for Fixture {}
        let root = tempfile::tempdir().unwrap();
        let delivery = CodexQueueDelivery::new(root.path().into(), Arc::new(Fixture));
        let session = SessionRef {
            host_id: "closed-fixture".into(),
            thread_id: "fixture".into(),
        };
        let error = SessionHost::read_endpoint(root.path(), &session).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(
            delivery.endpoint_error(&session, &error),
            DeliveryError::SessionClosed
        );
    }
}

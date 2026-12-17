use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::sync::CancellationToken;
use wf_core::ApprovalHandler;

type Reply = oneshot::Sender<(Result<Value, String>, u64)>;
type Routes<K, V> = Arc<Mutex<HashMap<K, V>>>;
type Pending = Routes<u64, Reply>;
type Threads = Routes<String, ThreadRoute>;

struct ThreadRoute {
    send: mpsc::Sender<(u64, Value)>,
    dropped_deltas: Arc<AtomicU64>,
}

#[derive(Clone)]
pub(super) struct Client {
    outgoing: mpsc::Sender<Value>,
    pending: Pending,
    threads: Threads,
    next: Arc<AtomicU64>,
    sequence: Arc<AtomicU64>,
    stop: CancellationToken,
    driver: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    pub(super) approvals: Option<Arc<dyn ApprovalHandler>>,
    pub(super) traces: Option<std::path::PathBuf>,
}

struct Remove<K: std::hash::Hash + Eq, V> {
    routes: Routes<K, V>,
    key: K,
}
impl<K: std::hash::Hash + Eq, V> Drop for Remove<K, V> {
    fn drop(&mut self) {
        if let Ok(mut routes) = self.routes.lock() {
            routes.remove(&self.key);
        }
    }
}
pub(super) struct Subscription {
    messages: mpsc::Receiver<(u64, Value)>,
    dropped_deltas: Arc<AtomicU64>,
    _remove: Remove<String, ThreadRoute>,
}

impl Subscription {
    pub(super) fn take_dropped_deltas(&self) -> u64 {
        self.dropped_deltas.swap(0, Ordering::Relaxed)
    }

    pub(super) async fn next_ordered(&mut self) -> Option<(u64, Value)> {
        self.messages.recv().await
    }
}

const DEADLINE: Duration = Duration::from_secs(10);
const MESSAGE_LIMIT: usize = 8 * 1024 * 1024;
const THREAD_BUFFER: usize = 2048;
const CONTROL_RESERVE: usize = 16;

impl Client {
    #[cfg(test)]
    pub(super) async fn connect<S>(io: S, stop: CancellationToken) -> Result<Self, String>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_with_approvals(io, stop, None).await
    }

    pub(super) async fn connect_with_approvals<S>(
        io: S,
        stop: CancellationToken,
        approvals: Option<Arc<dyn ApprovalHandler>>,
    ) -> Result<Self, String>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let socket = tokio::time::timeout(
            DEADLINE,
            crate::session_rpc::connect_with_limit(io, MESSAGE_LIMIT),
        )
        .await
        .map_err(|_| "app-server WebSocket handshake timed out")??;
        let (outgoing, incoming) = mpsc::channel(64);
        let client = Self {
            outgoing,
            pending: Pending::default(),
            threads: Threads::default(),
            next: Arc::new(AtomicU64::new(1)),
            sequence: Arc::new(AtomicU64::new(1)),
            stop,
            driver: Arc::default(),
            approvals,
            traces: None,
        };
        let task = tokio::spawn(drive(
            socket,
            incoming,
            client.pending.clone(),
            client.threads.clone(),
            client.sequence.clone(),
            client.stop.clone(),
        ));
        *client.driver.lock().await = Some(task);
        let result = client.initialize().await;
        if result.is_err() {
            client.shutdown().await;
        }
        result.map(|()| client)
    }

    async fn initialize(&self) -> Result<(), String> {
        let response = self.call("initialize", json!({
            "clientInfo":{"name":"codex-wf","title":"codex-wf workflow","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true, "requiredHumanApproval":self.interactive()}
        })).await?;
        if response["userAgent"].as_str().is_none_or(str::is_empty) {
            return Err("app-server initialize response has no user agent".into());
        }
        self.send(json!({"method":"initialized","params":{}})).await
    }

    pub(super) fn interactive(&self) -> bool {
        self.approvals
            .as_ref()
            .is_some_and(|handler| handler.enabled())
    }

    pub(super) async fn respond(&self, frame: &Value, allowed: bool) -> Result<(), String> {
        let response = super::approvals::response(
            &frame["id"],
            frame["method"].as_str().unwrap_or_default(),
            allowed,
        );
        self.send(response).await
    }

    pub(super) fn close(&self) {
        self.stop.cancel();
    }

    pub(super) async fn shutdown(&self) {
        self.close();
        if let Some(mut driver) = self.driver.lock().await.take()
            && tokio::time::timeout(Duration::from_millis(400), &mut driver)
                .await
                .is_err()
        {
            driver.abort();
            let _ = driver.await;
        }
    }

    async fn send(&self, message: Value) -> Result<(), String> {
        tokio::time::timeout(DEADLINE, self.outgoing.send(message))
            .await
            .map_err(|_| "app-server write timed out")?
            .map_err(|_| "app-server connection closed".into())
    }

    pub(super) async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let (result, _) = self.call_ordered(method, params).await?;
        result
    }

    pub(super) async fn call_ordered(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(Result<Value, String>, u64), String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (reply, response) = oneshot::channel();
        self.pending
            .lock()
            .map_err(|_| "app-server pending requests poisoned")?
            .insert(id, reply);
        let _remove = Remove {
            routes: self.pending.clone(),
            key: id,
        };
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        tokio::time::timeout(DEADLINE, response)
            .await
            .map_err(|_| format!("app-server {method} timed out"))?
            .map_err(|_| format!("app-server connection closed during {method}"))
    }

    pub(super) fn subscribe(&self, thread: &str) -> Result<Subscription, String> {
        let (send, messages) = mpsc::channel(THREAD_BUFFER);

        let key = thread.to_owned();
        let mut threads = self
            .threads
            .lock()
            .map_err(|_| "app-server subscriptions poisoned")?;
        if self.stop.is_cancelled() || threads.contains_key(&key) {
            return Err("app-server thread already subscribed or connection closed".into());
        }
        let dropped_deltas = Arc::new(AtomicU64::new(0));
        threads.insert(
            key.clone(),
            ThreadRoute {
                send,
                dropped_deltas: dropped_deltas.clone(),
            },
        );
        Ok(Subscription {
            messages,
            dropped_deltas,
            _remove: Remove {
                routes: self.threads.clone(),
                key,
            },
        })
    }
}

async fn drive<S>(
    mut socket: WebSocketStream<S>,
    mut outgoing: mpsc::Receiver<Value>,
    pending: Pending,
    threads: Threads,
    sequence: Arc<AtomicU64>,
    stop: CancellationToken,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        let outgoing = tokio::select! {
            () = stop.cancelled() => break,
            request = outgoing.recv() => request,
            frame = socket.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                        eprintln!("app-server ignored a malformed JSON frame");
                        continue;
                    };
                    let sequence = sequence.fetch_add(1, Ordering::Relaxed);
                    if let Some(reply) = route(frame, sequence, &pending, &threads) {
                        Some(reply)
                    } else {
                        continue;
                    }
                }
                Some(Ok(Message::Ping(_))) => {
                    if !matches!(tokio::time::timeout(DEADLINE, socket.flush()).await, Ok(Ok(()))) {
                        break;
                    }
                    continue;
                }
                Some(Ok(Message::Pong(_))) => continue,
                _ => break,
            }
        };
        let Some(message) = outgoing else { break };
        let sent = tokio::select! {
            () = stop.cancelled() => break,
            sent = tokio::time::timeout(DEADLINE, socket.send(Message::Text(message.to_string().into()))) => sent,
        };
        if !matches!(sent, Ok(Ok(()))) {
            break;
        }
    }
    stop.cancel();
    if let Ok(mut requests) = pending.lock() {
        requests.clear();
    }
    if let Ok(mut subscribers) = threads.lock() {
        subscribers.clear();
    }
    let _ = tokio::time::timeout(Duration::from_millis(150), socket.close(None)).await;
}

fn route(frame: Value, sequence: u64, pending: &Pending, threads: &Threads) -> Option<Value> {
    let method = frame["method"].as_str();
    if let Some(method) = method {
        let rejected = frame
            .get("id")
            .map(|id| super::approvals::response(id, method, false));
        let known = rejected.is_none() || super::approvals::is_review(method);
        if known
            && let Some(thread) = frame["params"]["threadId"].as_str().map(str::to_owned)
            && let Ok(mut routes) = threads.lock()
            && let Some(route) = routes.get(&thread)
        {
            // Coalescible display updates must leave room for approvals and terminal events.
            if rejected.is_none()
                && method.ends_with("/delta")
                && route.send.capacity() <= CONTROL_RESERVE
            {
                route.dropped_deltas.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            if route.send.try_send((sequence, frame)).is_ok() {
                return None;
            }
            // An exhausted control reserve fails only this subscriber.
            routes.remove(&thread);
        }
        return rejected;
    } else if let Some(id) = frame["id"].as_u64()
        && let Ok(mut requests) = pending.lock()
        && let Some(reply) = requests.remove(&id)
    {
        let result = if let Some(error) = frame.get("error") {
            Err(format!(
                "app-server RPC: {}",
                error["message"].as_str().unwrap_or("unknown error")
            ))
        } else {
            frame
                .get("result")
                .cloned()
                .ok_or_else(|| "app-server RPC result missing".into())
        };
        let _ = reply.send((result, sequence));
    }
    None
}

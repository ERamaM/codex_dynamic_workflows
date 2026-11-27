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

type Reply = oneshot::Sender<Result<Value, String>>;
type Routes<K, V> = Arc<Mutex<HashMap<K, V>>>;
type Pending = Routes<u64, Reply>;
type Threads = Routes<String, mpsc::Sender<Value>>;

#[derive(Clone, Debug)]
pub(super) struct Client {
    outgoing: mpsc::Sender<Value>,
    pending: Pending,
    threads: Threads,
    next: Arc<AtomicU64>,
    stop: CancellationToken,
    driver: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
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
    pub messages: mpsc::Receiver<Value>,
    _remove: Remove<String, mpsc::Sender<Value>>,
}

const DEADLINE: Duration = Duration::from_secs(10);

impl Client {
    pub(super) async fn connect<S>(io: S, stop: CancellationToken) -> Result<Self, String>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let socket = tokio::time::timeout(DEADLINE, crate::session_rpc::connect(io))
            .await
            .map_err(|_| "app-server WebSocket handshake timed out")??;
        let (outgoing, incoming) = mpsc::channel(64);
        let client = Self {
            outgoing,
            pending: Pending::default(),
            threads: Threads::default(),
            next: Arc::new(AtomicU64::new(1)),
            stop,
            driver: Arc::default(),
        };
        let task = tokio::spawn(drive(
            socket,
            incoming,
            client.pending.clone(),
            client.threads.clone(),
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
            "capabilities":{"experimentalApi":true}
        })).await?;
        if response["userAgent"].as_str().is_none_or(str::is_empty) {
            return Err("app-server initialize response has no user agent".into());
        }
        self.send(json!({"method":"initialized","params":{}})).await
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
            .map_err(|_| format!("app-server connection closed during {method}"))?
    }

    pub(super) fn subscribe(&self, thread: &str) -> Result<Subscription, String> {
        let (send, messages) = mpsc::channel(128);
        let key = thread.to_owned();
        let mut threads = self
            .threads
            .lock()
            .map_err(|_| "app-server subscriptions poisoned")?;
        if self.stop.is_cancelled() || threads.contains_key(&key) {
            return Err("app-server thread already subscribed or connection closed".into());
        }
        threads.insert(key.clone(), send);
        Ok(Subscription {
            messages,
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
                    let Ok(frame) = serde_json::from_str::<Value>(&text) else { break };
                    if let Some(reply) = route(frame, &pending, &threads) {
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

fn route(frame: Value, pending: &Pending, threads: &Threads) -> Option<Value> {
    let method = frame["method"].as_str();
    if let Some(method) = method {
        if let Some(id) = frame.get("id") {
            return Some(match method {
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    json!({"id":id,"result":{"decision":"decline"}})
                }
                _ => {
                    json!({"id":id,"error":{"code":-32601,"message":"unsupported workflow request"}})
                }
            });
        }
        if let Some(thread) = frame["params"]["threadId"].as_str().map(str::to_owned)
            && let Ok(mut routes) = threads.lock()
            && routes
                .get(&thread)
                .is_some_and(|send| send.try_send(frame).is_err())
        {
            // A slow consumer fails locally; never stall other threads on this socket.
            routes.remove(&thread);
        }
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
        let _ = reply.send(result);
    }
    None
}

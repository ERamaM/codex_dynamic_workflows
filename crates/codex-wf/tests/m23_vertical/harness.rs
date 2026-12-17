//! Bounded MCP client and self-spawned child runner helpers for M23-T1.

use codex_wf::mcp::McpServer;
use rmcp::ServiceExt as _;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::OpenOptions,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tokio::io::{
    AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, ReadHalf, WriteHalf,
};
use wf_store::RunDir;

static CHILDREN: OnceLock<Mutex<HashMap<PathBuf, Child>>> = OnceLock::new();

fn registry() -> &'static Mutex<HashMap<PathBuf, Child>> {
    CHILDREN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn spawn(dir: &RunDir, mode: &str) -> Result<u32, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.path().join("m23-child.log"))
        .map_err(|error| error.to_string())?;
    let mut command = Command::new(exe);
    command
        .arg("--exact")
        .arg("m23_vertical_child_runner")
        .arg("--nocapture")
        .env("M23_CHILD_RUN_DIR", dir.path().as_os_str())
        .env("M23_CHILD_MODE", mode)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|error| error.to_string())?)
        .stderr(log);
    if let Some(root) = dir.path().parent().and_then(Path::parent) {
        command
            .env("CODEX_HOME", root.join("codex-home"))
            .env("CODEX_WF_HOME", root);
    }
    let child = command
        .spawn()
        .map_err(|error| format!("cannot spawn M23 child runner: {error}"))?;
    let pid = child.id();
    let mut children = registry()
        .lock()
        .map_err(|_| "M23 child registry poisoned".to_owned())?;
    if let Some(mut previous) = children.insert(dir.path().to_path_buf(), child) {
        let _ = previous.kill();
        let _ = previous.wait();
    }
    Ok(pid)
}

pub(super) fn launch_control(dir: &RunDir) -> Result<u32, String> {
    spawn(dir, "control")
}

pub(super) fn launch_interrupt(dir: &RunDir) -> Result<u32, String> {
    let mode = if dir.journal_path().is_file() {
        "recover"
    } else {
        "interrupt"
    };
    spawn(dir, mode)
}

fn take(dir: &RunDir) -> Option<Child> {
    registry().lock().ok()?.remove(dir.path())
}

pub(super) fn kill(dir: &RunDir) -> Result<(), String> {
    let mut child = take(dir).ok_or_else(|| "M23 child runner is missing".to_owned())?;
    let killed = child.kill();
    let waited = child.wait();
    killed.map_err(|error| error.to_string())?;
    waited.map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn reap(dir: &RunDir) -> Result<(), String> {
    let Some(mut child) = take(dir) else {
        return Ok(());
    };
    let status = child.wait().map_err(|error| error.to_string())?;
    if status.success() {
        return Ok(());
    }
    let log = std::fs::read_to_string(dir.path().join("m23-child.log")).unwrap_or_default();
    Err(format!("M23 child runner exited {status}: {log}"))
}

fn cleanup_path(path: &Path) {
    let child = registry()
        .lock()
        .ok()
        .and_then(|mut children| children.remove(path));
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[derive(Debug)]
pub(super) struct ChildGuard {
    path: PathBuf,
}

impl ChildGuard {
    pub(super) fn new(dir: &RunDir) -> Self {
        Self {
            path: dir.path().to_path_buf(),
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        cleanup_path(&self.path);
    }
}

pub(super) struct Client {
    reader: BufReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
    task: tokio::task::JoinHandle<()>,
    next: u64,
}

impl Client {
    pub(super) async fn connect(root: &Path, launcher: fn(&RunDir) -> Result<u32, String>) -> Self {
        let server = McpServer::with_launcher(root.to_path_buf(), launcher);
        let (server_io, client_io) = tokio::io::duplex(512 * 1024);
        let task = tokio::spawn(async move {
            if let Ok(service) = server.serve(server_io).await {
                let _ = service.waiting().await;
            }
        });
        let (reader, writer) = tokio::io::split(client_io);
        let mut client = Self {
            reader: BufReader::new(reader),
            writer,
            task,
            next: 1,
        };
        let init = client
            .call(
                "initialize",
                &json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "m23-vertical", "version": "0"}
                }),
            )
            .await;
        assert!(init.get("error").is_none(), "{init}");
        client
            .send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        client
    }

    async fn send(&mut self, value: &Value) {
        let mut bytes = serde_json::to_vec(value).expect("serialize MCP frame");
        bytes.push(b'\n');
        self.writer
            .write_all(&bytes)
            .await
            .expect("write MCP frame");
        self.writer.flush().await.expect("flush MCP frame");
    }

    async fn read(&mut self) -> Value {
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(60), self.reader.read_line(&mut line))
            .await
            .expect("MCP frame deadline")
            .expect("read MCP frame");
        assert!(read > 0, "MCP server closed the stream");
        serde_json::from_str(&line).expect("valid MCP JSON frame")
    }

    async fn call(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next;
        self.next = self.next.saturating_add(1);
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await;
        loop {
            let frame = self.read().await;
            if frame["id"] == json!(id) {
                return frame;
            }
        }
    }

    pub(super) async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
    ) -> Result<Value, String> {
        let reply = self
            .call("tools/call", &json!({"name": name, "arguments": arguments}))
            .await;
        if let Some(error) = reply.get("error").and_then(Value::as_str) {
            return Err(error.to_owned());
        }
        if reply["result"]["isError"].as_bool() == Some(true) {
            let message = reply["result"]["structuredContent"]["error"]
                .as_str()
                .map_or_else(|| reply["result"].to_string(), str::to_owned);
            return Err(message);
        }
        Ok(reply["result"]["structuredContent"].clone())
    }

    pub(super) async fn call_tool_ok(&mut self, name: &str, arguments: Value) -> Value {
        match self.call_tool(name, arguments).await {
            Ok(value) => value,
            Err(error) => panic!("MCP tool {name} failed: {error}"),
        }
    }

    pub(super) async fn tool_with_progress(
        &mut self,
        name: &str,
        arguments: Value,
        token: &str,
    ) -> (Value, Vec<Value>) {
        let id = self.next;
        self.next = self.next.saturating_add(1);
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
                "_meta": {"progressToken": token}
            }
        }))
        .await;
        let mut notifications = Vec::new();
        loop {
            let frame = self.read().await;
            if frame["method"] == "notifications/progress" {
                notifications.push(frame);
            } else if frame["id"] == json!(id) {
                assert!(frame.get("error").is_none(), "{frame}");
                assert_ne!(frame["result"]["isError"].as_bool(), Some(true), "{frame}");
                return (frame["result"]["structuredContent"].clone(), notifications);
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.task.abort();
    }
}

//! Bounded stdio client for explicitly authorized real MCP acceptance tests.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::Duration,
};
pub(super) struct McpClient {
    child: Child,
    input: ChildStdin,
    frames: Receiver<Value>,
    next: u64,
}
impl McpClient {
    #[allow(dead_code)] // Shared E2E entry point; direct-start tests supply explicit client capabilities.
    pub(super) fn open(root: &Path, home: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_codex-wf"));
        command
            .arg("mcp")
            .env("CODEX_HOME", home)
            .env("CODEX_WF_HOME", root.join("state"))
            .stderr(std::fs::File::create(root.join("mcp.stderr")).unwrap());
        Self::from_command(command, &json!({"elicitation":{"form":{}}}))
    }
    pub(super) fn from_command(mut command: Command, capabilities: &Value) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (sender, frames) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else {
                    break;
                };
                let Ok(frame) = serde_json::from_str(&line) else {
                    break;
                };
                if sender.send(frame).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input,
            frames,
            next: 1,
        };
        client.request("initialize",&json!({"protocolVersion":"2025-11-25","capabilities":capabilities,"clientInfo":{"name":"codex-wf-e2e","version":"0"}}),None);
        client.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }
    fn send(&mut self, value: &Value) {
        serde_json::to_writer(&mut self.input, value).unwrap();
        self.input.write_all(b"\n").unwrap();
        self.input.flush().unwrap();
    }
    pub(super) fn call(&mut self, name: &str, args: &Value, approval: Option<bool>) -> Value {
        self.request(
            "tools/call",
            &json!({"name":name,"arguments":args}),
            approval,
        )
    }
    #[allow(dead_code)] // Hosted registration is exercised by the native no-quota tests.
    pub(super) fn list_tools(&mut self) -> Value {
        self.request("tools/list", &json!({}), None)
    }
    fn request(&mut self, method: &str, params: &Value, approval: Option<bool>) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let frame = self
                .frames
                .recv_timeout(Duration::from_secs(180))
                .expect("MCP response deadline");
            if frame["method"] == "elicitation/create" {
                let accepted = approval.expect("unexpected approval request");
                assert!(
                    frame["params"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("Sandbox ceiling")
                );
                self.send(&json!({"jsonrpc":"2.0","id":frame["id"],"result":{"action":if accepted {"accept"} else {"decline"},"content":{"approved":accepted}}}));
            } else if frame["id"] == id {
                assert!(frame.get("error").is_none(), "{frame}");
                return frame["result"].clone();
            }
        }
    }
}
impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

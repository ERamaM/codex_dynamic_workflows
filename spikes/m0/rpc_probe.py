"""Bounded stdio RPC probes, independent of interactive approval."""
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import threading
import time


def main():
    codex, home, probe = sys.argv[1:]
    output = Path(__file__).resolve().parent / "private"
    env = dict(os.environ, CODEX_HOME=home)
    records = []

    class Rpc:
        def __init__(self, args):
            self.err = open(output / ("rpc-" + Path(args[0]).stem + ".stderr"), "w", encoding="utf-8")
            self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err, text=True, encoding="utf-8", env=env)
            self.q = queue.Queue()
            def read():
                for line in self.p.stdout:
                    self.q.put(json.loads(line))
            threading.Thread(target=read, daemon=True).start()
            self.seq = 0

        def send(self, method, params, notification=False):
            self.seq += 1
            message = {"jsonrpc": "2.0", "method": method, "params": params}
            if not notification:
                message["id"] = self.seq
            self.p.stdin.write(json.dumps(message) + "\n")
            self.p.stdin.flush()
            records.append({"sent": message})
            if notification:
                return None
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                response = self.q.get(timeout=max(0.1, deadline-time.monotonic()))
                records.append({"received": response})
                if response.get("id") == self.seq:
                    return response
            raise TimeoutError(method)

        def close(self):
            self.p.terminate()
            self.p.wait(timeout=10)
            self.err.close()

    mcp = Rpc([probe])
    try:
        mcp.send("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "m0", "version": "0"}})
        mcp.send("notifications/initialized", {}, notification=True)
        mcp.send("tools/list", {})
        pong = mcp.send("tools/call", {"name": "ping", "arguments": {}})
        assert pong["result"]["content"][0]["text"] == "pong", pong
    finally:
        mcp.close()
    app = Rpc([codex, "app-server"])
    try:
        app.send("initialize", {"clientInfo": {"name": "m0", "version": "0"}, "capabilities": {"experimentalApi": True}})
        app.send("initialized", {}, notification=True)
        thread = app.send("thread/start", {"cwd": str(output), "sandbox": "read-only", "approvalPolicy": "never"})
        thread_id = thread["result"]["thread"]["id"]
        app.send("thread/queue/start", {"threadId": thread_id})
        app.send("thread/queue/add", {"threadId": thread_id, "clientUserMessageId": "m0-queue-probe", "input": [{"type": "text", "text": "Responde OK"}]})
        time.sleep(2)
        app.send("thread/queue/list", {"threadId": thread_id})
        started = app.send("thread/queue/start", {"threadId": thread_id})
        auto_started = any(record.get("received", {}).get("method") == "turn/started" for record in records)
        assert "result" in started or auto_started, started
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            event = app.q.get(timeout=max(0.1, deadline-time.monotonic()))
            records.append({"received": event})
            if event.get("method") == "turn/completed":
                break
        else:
            raise TimeoutError("queued turn completion")
    finally:
        app.close()
        (output / "rpc.json").write_text(json.dumps(records, indent=2), encoding="utf-8")
    print("RPC probe complete")


if __name__ == "__main__":
    main()

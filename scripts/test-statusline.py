"""Exercise the actual MCP transport with synthetic, private run directories."""
import json
import hashlib
import os
import tomllib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from statusline import Events, standard


class StatusLine(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        # Match the canonical home recorded by the provider, including Windows short paths.
        self.root = Path(tmp.name).resolve()
        self.run = self.root / "runs" / "run-1797505388318-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        self.run.mkdir(parents=True)
        self.write("run", {"owner": {"DirectThread": {"codex_home": str(self.root), "thread_id": "mine"}}})
        self.write("state", {"status": "running"})
        self.write("meta", {"name": "demo"})
        self.proc = subprocess.Popen([sys.executable, "-I", str(Path(__file__).with_name("statusline.py")),
                                      str(self.root), str(self.root)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.addCleanup(self.close)

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=5)
        self.proc.stdout.close()

    def test_install(self):
        config = self.root / "config.toml"
        initial = b'[tui]\r\nstatus_line=["model"]\r\n[mcp_servers.codex-wf]\r\ncommand="codex-wf"\r\n'
        config.write_bytes(initial)
        cmd = [sys.executable, "-I", str(Path(__file__).with_name("install-statusline.py"))]
        env = dict(os.environ, CODEX_HOME=str(self.root), CODEX_WF_HOME=str(self.root))
        for _ in range(2):
            subprocess.run(cmd, check=True, env=env, capture_output=True)
        backup, = self.root.glob("config.pre-statusline-*")
        self.assertEqual(backup.read_bytes(), initial)
        data = tomllib.loads(config.read_text())
        self.assertEqual(data["tui"]["status_line"], ["model"])
        self.assertEqual(data["tui"]["status_line_provider"]["tool"], "workflow_footer")
        self.assertTrue(Path(data["mcp_servers"]["codex-wf-status"]["args"][2]).is_file())
        edited = config.read_bytes().replace(b"workflow_footer", b"existing_provider")
        config.write_bytes(edited)
        self.assertNotEqual(subprocess.run(cmd, env=env, capture_output=True).returncode, 0)
        self.assertEqual(config.read_bytes(), edited)

    def test_native_tokens(self):
        state = {"config":{"statusline_items":["used-tokens","total-input-tokens","total-output-tokens"]},
                 "thread":{"usage":{"context":{"used_tokens":123456},
                                    "total":{"total_input_tokens":1234567, "cache_read_input_tokens":1200000,
                                             "output_tokens":7654}}}}
        self.assertEqual(standard(state)["children"], ["42.2K used · 1.23M in · 7.65K out"])

    def test_upgrade_preserves_modified_provider(self):
        config = self.root / "config.toml"
        cmd = [sys.executable, "-I", str(Path(__file__).with_name("install-statusline.py"))]
        env = dict(os.environ, CODEX_HOME=str(self.root), CODEX_WF_HOME=str(self.root))
        config.write_text('[mcp_servers.codex-wf]\ncommand="codex-wf"\n')
        subprocess.run(cmd, check=True, env=env, capture_output=True)
        current = config.read_text()
        filename = Path(tomllib.loads(current)["mcp_servers"]["codex-wf-status"]["args"][2]).name
        data = b"previous build"
        previous = self.root / "bin" / ("statusline-" + hashlib.sha256(data).hexdigest()[:16] + ".py")
        previous.write_bytes(b"custom")
        config.write_text(current.replace(filename, previous.name))
        self.assertNotEqual(subprocess.run(cmd, env=env, capture_output=True).returncode, 0)
        self.assertIn(previous.name, config.read_text())
        previous.write_bytes(data)
        subprocess.run(cmd, check=True, env=env, capture_output=True)
        self.assertEqual(config.read_text(), current)
        self.assertEqual(previous.read_bytes(), data)

    def test_workflow_picker(self):
        skill = (Path(__file__).resolve().parents[1] / "skills/workflow/SKILL.md").read_text(encoding="utf8")
        for rule in ("workflow_search", "workflow_list", "request_user_input", "never starts a run"):
            self.assertIn(rule, skill)

    def test_progress_first(self):
        diary = self.run / "events.jsonl"
        events = Events()
        def append(*items):
            with diary.open("a", encoding="utf8") as f:
                for item in items:
                    f.write(json.dumps(item) + "\n")
            return events.render(self.run, "running")["children"][0]
        self.assertIn("●2 ✓0", append({"type":"agent_started","id":"a"},
                                     {"type":"agent_started","id":"b"})[:15])
        line = append({"type":"agent_finished","id":"a","outcome":{"type":"completed"}})
        self.assertIn("●1 ✓1", line[:15])
        self.assertIn("●2 ✓1", append({"type":"agent_started","id":"c"})[:15])
        self.assertIn("!1", append({"type":"agent_finished","id":"b","outcome":{"type":"failed"}})[:16])
        self.assertNotIn("!1", append({"type":"agent_started","id":"b"}))
        self.assertNotIn("%", line)

    def test_phase_report(self):
        def append(*events):
            with (self.run / "events.jsonl").open("a") as f:
                for e in events:
                    f.write(json.dumps(e) + "\n")
        def report(thread):
            return self.call("tools/call", name="phase_report", arguments={"runId":self.run.name},
                             _meta={"threadId":thread})
        def rows():
            return json.loads(report("mine")["result"]["content"][0]["text"])["phases"]
        def update(kind, n):
            return {"type":"agent_update","id":"a","event":{"type":kind,"input":n,
                    "cached_input":200,"output":25}}
        append({"type":"phase","title":"Plan"},{"type":"agent_started","id":"a"},
               update("usage_update", 400), update("usage_update", 600))
        self.assertIn("error", report("other"))
        self.assertEqual(rows()[0]["effectiveTokens"], 425)
        self.assertTrue(rows()[0]["partial"])
        append({"type":"phase","title":"Build"}, {"type":"agent_started","id":"b"},
               update("tokens", 600), {"type":"agent_finished","id":"a","outcome":{"type":"completed"}})
        plan, build = rows()
        self.assertEqual((plan["active"],plan["finished"],plan["effectiveTokens"]), (0,1,425))
        self.assertFalse(plan["partial"])
        self.assertEqual((build["active"],build["finished"],build["effectiveTokens"]), (1,0,None))
        line = Events().render(self.run, "running")["children"][0]
        self.assertIn("Build · ●1 ✓0 · — tok", line)
        self.assertIn("Plan ●0 ✓1 425", line)
        append({"type":"agent_reused","id":"c","outcome":{"type":"completed"}},
               {"type":"agent_finished","id":"b","outcome":{"type":"failed"}})
        self.assertEqual(rows()[1]["failed"],1)
        self.write("state", {"status":"completed"})
        self.assertEqual(rows()[1]["finished"],2)

    def test_idle_restored_on_any_terminal_state(self):
        state = {"thread":{"id":"mine","model":{"display_name":"Luna"}}}
        for status in ("stopped", "failed", "interrupted", "completed"):
            self.write("state", {"status":status})
            reply = self.call("resources/read", uri="ui://codex-wf/statusline",
                              _meta={"com.openai/codex-statusline-state":state})
            self.assertEqual(json.loads(reply["result"]["contents"][0]["text"]), standard(state))

    def test_report_for_resumed_run(self):
        events = Events()
        events.observe({"type":"agent_started","id":"a","spec":{"phase":"First"}})
        events.observe({"type":"agent_update","id":"a","event":{"type":"tokens","input":10,"output":2}})
        events.observe({"type":"retry","id":"a"})
        events.observe({"type":"agent_update","id":"a","event":{"type":"tokens","input":20,"output":1}})
        self.assertEqual(events.summary("First")["effectiveTokens"],33)
        events.observe({"type":"run_started"})
        events.observe({"type":"phase","title":"First"})
        events.observe({"type":"agent_reused","id":"a","outcome":{"type":"completed"}})
        self.assertEqual(events.summary("First")["effectiveTokens"],0)

    def test_select_run_only_in_own_thread(self):
        import shutil
        newer = self.run.with_name("run-1797505388319-" + "b"*32)
        shutil.copytree(self.run, newer)
        (newer / "meta.json").write_text('{"name":"newer"}')
        def display():
            return self.call("resources/read", uri="ui://codex-wf/statusline",
                             _meta={"com.openai/codex-statusline-state":{"thread":{"id":"mine"}}}
                             )["result"]["contents"][0]["text"]
        def select(target, **meta):
            return self.call("tools/call", name="focus_run", arguments={"runId":target}, _meta=meta)
        self.assertIn("newer", display())
        for meta in ({}, {"threadId":"other"}, {"threadId":"mine","sessionId":"other"}):
            self.assertIn("error", select(self.run.name, **meta))
        self.assertIn("error", select("../runs/" + self.run.name, threadId="mine"))
        self.assertIn("result", select(self.run.name, threadId="mine"))
        self.assertIn("demo", display())
        self.assertIn("result", select("auto", threadId="mine"))
        self.assertIn("newer", display())
        self.assertIn("result", select(self.run.name, threadId="mine"))
        self.write("run", {"owner":{"DirectThread":{"codex_home":str(self.root),"thread_id":"other"}}})
        self.assertIn("newer", display())

    def write(self, name, obj):
        (self.run / (name + ".json")).write_text(json.dumps(obj), encoding="utf8")

    def call(self, method, **params):
        self.proc.stdin.write(json.dumps(dict(jsonrpc="2.0", id=1, method=method, params=params)).encode()+b"\n")
        self.proc.stdin.flush()
        return json.loads(self.proc.stdout.readline())

    def test_refresh(self):
        self.assertIn("resources", self.call("initialize")["result"]["capabilities"])
        tool = self.call("tools/list")["result"]["tools"][0]
        entry, = tool["_meta"]["openai/ui"]["entrypoints"]
        self.assertEqual(entry["type"], "statusline")
        self.assertIn("error", self.call("resources/read", uri="file:///private"))
        def footer(thread="mine"):
            state = {"thread":{"id":thread, "model":{"display_name":"Luna"}}}
            response = self.call("resources/read", uri=entry["resourceUri"],
                                 _meta={"com.openai/codex-statusline-state":state})
            item, = response["result"]["contents"]
            self.assertEqual(item["mimeType"], "application/json")
            self.assertEqual(item["uri"], entry["resourceUri"])
            return str(json.loads(item["text"]))
        events = self.run / "events.jsonl"
        events.write_bytes(b'{"type":"phase","title":"Review\\u001b"}\n{"type":"agent_started","id":"a","spec":{"prompt":"SECRET"}}\n{"type":')
        self.assertNotIn("Review", footer("other"))
        active = footer()
        for value in ("Review", "●1 ✓0", "Luna"):
            self.assertIn(value, active)
        self.assertIn("'type': 'text'", active)
        self.assertNotIn("SECRET", active)
        self.assertNotIn("\\x1b", active)
        self.write("state", {"status": "paused"})
        self.assertIn("WF Pausa", footer())
        with events.open("ab") as f:
            f.write(b'"agent_finished","id":"a","outcome":{"type":"completed","text":"SECRET"}}\n')
        self.assertIn("result", self.call("tools/call", name="focus_run",
                      arguments={"runId":self.run.name}, _meta={"threadId":"mine"}))
        self.write("state", {"status":"completed"})
        self.assertEqual(footer(), footer("other"))
        self.assertNotIn("WF", footer())
        self.assertIn("error", self.call("tools/call", name="focus_run",
                      arguments={"runId":self.run.name}, _meta={"threadId":"mine"}))
        self.assertNotIn("SECRET", footer())
        self.assertNotIn("Review", footer("other"))
        self.write("run", {"owner":{"DirectThread":{"codex_home":str(self.root / "other"),"thread_id":"mine"}}})
        self.assertNotIn("Review", footer())
        self.write("run", {"owner":{"DirectThread":{"codex_home":str(self.root),"thread_id":"mine"}}})
        os.utime(self.run / "state.json", (1000000000, 1000000000))
        self.assertNotIn("Review", footer())
        self.assertIn("Luna", footer())


if __name__ == "__main__":
    unittest.main()

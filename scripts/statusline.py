"""Read-only Codex CLI status line. Protocol: OpenAI Codex rust-v0.178.0, create-statusline."""
from contextlib import suppress
import json
import os
import re
import sys
import time
import unicodedata
from collections import Counter
from pathlib import Path

URI = "ui://codex-wf/statusline"
TOOL = {
    "name": "workflow_footer", "title": "Codex Workflows",
    "description": "Read-only status line for Codex CLI. No workflow actions.",
    "inputSchema": {"type": "object", "properties": {}},
    "_meta": {"openai/ui": {"entrypoints": [{"type": "statusline", "resourceUri": URI}]}},
}
LIVE = {"running", "paused", "starting"}
FOCUS = {
    "name": "focus_run", "title": "Select workflow for the Codex status line",
    "description": "Pin an active or paused run to this thread's footer, or use auto to clear. Never starts or controls a workflow.",
    "inputSchema": {"type": "object", "properties": {"runId": {"type": "string"}},
                    "required": ["runId"], "additionalProperties": False},
}
REPORT = {
    "name": "phase_report", "title": "Workflow phase summary",
    "description": "Read phase counts and effective tokens for a run owned by this thread, including finished runs. Finished includes failures and stops. Partial usage is provisional. No workflow actions.",
    "inputSchema": FOCUS["inputSchema"],
}
LABEL = {"running": "En curso", "starting": "Iniciando", "paused": "Pausa",
         "completed": "Finalizado", "failed": "Error", "stopped": "Detenido",
         "interrupted": "Interrumpido"}


def clean(value, size=48):
    return "".join(c for c in str(value or "")[:size] if not unicodedata.category(c).startswith("C"))


def read(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 2**20:
        return {}
    with path.open("rb") as stream:
        return json.loads(stream.read(2**20))


def text(value, color="primary"):
    return {"type": "text", "props": {"color": color, "maxLines": 1}, "children": [value]}


def branch(cwd):
    # No subprocess or repository-controlled git commands on each refresh.
    if not cwd or not Path(cwd).is_absolute() or cwd.startswith(("\\\\", "//")):
        return ""
    with suppress(OSError):
        for folder in (Path(cwd), *Path(cwd).parents):
            git = folder / ".git"
            if git.is_symlink():
                break
            if git.is_dir():
                head = git / "HEAD"
                if head.is_file() and not head.is_symlink():
                    with head.open("rb") as f:
                        ref = f.read(256).decode("utf8", "replace").strip()
                    return clean(ref.removeprefix("ref: refs/heads/")) if ref.startswith("ref: refs/heads/") else ""
                break
            if git.exists():
                break
    return ""


def compact(value):
    """Match Codex CLI 0.178.0 format_tokens_compact, including unit promotion."""
    value = max(0, value)
    if value < 1000:
        return str(value)
    for divisor, suffix in ((10**12, "T"), (10**9, "B"), (10**6, "M"), (1000, "K")):
        if value * 1000 >= 999.5 * divisor:
            scaled = value / divisor
            digits = 2 if scaled < 10 else 1 if scaled < 100 else 0
            number = f"{scaled:.{digits}f}"
            return (number.rstrip("0").rstrip(".") if digits else number) + suffix
    return str(value)


def standard(state):
    thread = state.get("thread", {})
    model, usage = thread.get("model", {}), thread.get("usage", {})
    context, total = usage.get("context", {}), usage.get("total", {})
    cwd = thread.get("workspace", {}).get("cwd", "")
    fields = {
        "model-with-reasoning": " ".join(filter(None, (clean(model.get("display_name")), clean(model.get("reasoning_level"))))),
        "model": clean(model.get("display_name")), "current-dir": clean(Path(cwd).name),
        "approval-mode": clean(thread.get("approval", {}).get("policy")),
        "git-branch": branch(cwd), "run-state": clean(thread.get("agent", {}).get("state")),
    }
    if context.get("used_percentage") is not None:
        fields["context-used"] = f"ctx {context['used_percentage']:.0f}%"
    if total.get("total_input_tokens") is not None and total.get("output_tokens") is not None:
        incoming, outgoing = total["total_input_tokens"], total["output_tokens"]
        used = max(0, incoming - total.get("cache_read_input_tokens", 0)) + max(0, outgoing)
        if used:
            fields["used-tokens"] = f"{compact(used)} used"
        fields["total-input-tokens"] = f"{compact(incoming)} in"
        fields["total-output-tokens"] = f"{compact(outgoing)} out"
    for limit in state.get("account", {}).get("rate_limits", []):
        if limit.get("limit_id") not in ("codex", None):
            continue
        for w in (limit.get("primary_limit"), limit.get("secondary_limit")):
            if w and w.get("window_minutes") in (300, 10080):
                key, label = ("five-hour-limit", "5h") if w["window_minutes"] == 300 else ("weekly-limit", "7d")
                fields[key] = f"{label} {max(0,100-w['used_percent']):.0f}% libre"
    items = state.get("config", {}).get("statusline_items") or ["model-with-reasoning", "current-dir"]
    return text(" · ".join(fields[k] for k in items if fields.get(k))[:512] or "Codex", "primary")


class Events:
    def __init__(self):
        self.offset = 0
        self.phase = ""
        self.phases = {}
        self.agent_phase = {}
        self.usage = {}
        self.preview = {}
        self.skipping = False
        self.incomplete = False

    def update(self, path):
        if path.is_symlink() or not path.is_file():
            return
        with path.open("rb") as f:
            if os.fstat(f.fileno()).st_size < self.offset:
                self.__init__()
            f.seek(self.offset)
            end = self.offset + 2**20
            while f.tell() < end:
                line = f.readline(262144)
                if not line.endswith(b"\n"):
                    if len(line) < 262144:
                        break
                    self.skipping = self.incomplete = True
                    self.offset = f.tell()
                    continue
                self.offset = f.tell()
                if self.skipping:
                    self.skipping = False
                    continue
                try:
                    event = json.loads(line)
                    self.observe(event)
                except (ValueError, KeyError, TypeError, AttributeError, RecursionError):
                    self.incomplete = True
            self.behind = f.tell() < os.fstat(f.fileno()).st_size

    def observe(self, event):
        kind = event.get("type")
        if kind == "run_started":
            # A resumed run has its own agents. Reuse events carry no new cost.
            self.phases.clear()
            self.agent_phase.clear()
            self.usage.clear()
            self.preview.clear()
            self.phase = ""
            return
        if kind == "phase":
            self.phase = event["title"]
            self.phases.setdefault(self.phase, {})
            return
        if kind not in ("agent_started", "agent_reused", "agent_finished", "retry", "agent_update"):
            return
        agent = event["id"]
        if kind in ("agent_started", "agent_reused"):
            phase = (event.get("spec") or {}).get("phase") or self.phase
            self.agent_phase[agent] = phase
            if not self.phase:
                self.phase = phase
            self.phases.setdefault(phase, {})[agent] = "active"
        phase = self.agent_phase[agent]
        key = (phase, agent)
        if kind == "retry":
            self.phases[phase][agent] = "active"
        elif kind in ("agent_finished", "agent_reused"):
            self.phases[phase][agent] = event["outcome"]["type"]
            if kind == "agent_reused":
                self.usage[key] = 0
        elif kind == "agent_update":
            data = event["event"]
            if data["type"] not in ("usage_update", "tokens"):
                return
            amount = max(0, data["input"] - data.get("cached_input", 0)) + data["output"]
            # Live updates replace one another. Only final deltas accumulate.
            if data["type"] == "tokens":
                self.preview.pop(key, None)
                self.usage[key] = self.usage.get(key, 0) + amount
            else:
                self.preview[key] = amount

    def summary(self, phase):
        agents = self.phases.get(phase, {})
        counts = Counter(agents.values())
        keys = [(phase, agent) for agent in agents]
        known = [k for k in keys if k in self.usage or k in self.preview]
        total = sum(self.usage.get(k, 0) + self.preview.get(k, 0) for k in known)
        return {
            "phase": clean(phase) or "—", "active": counts["active"],
            "finished": len(agents) - counts["active"], "completed": counts["completed"],
            "failed": counts["failed"], "stopped": counts["stopped"],
            "effectiveTokens": total if known else None,
            "partial": any(k not in self.usage or k in self.preview for k in keys),
        }

    @staticmethod
    def metrics(row):
        counts = f"●{row['active']} ✓{row['completed']}"
        if row["failed"]:
            counts += f" !{row['failed']}"
        if row["stopped"]:
            counts += f" ×{row['stopped']}"
        tokens = row["effectiveTokens"]
        amount = "—" if tokens is None else ("~" if row["partial"] else "") + compact(tokens)
        return counts, amount

    def render(self, run, status):
        self.update(run / "events.jsonl")
        meta = read(run / "meta.json")
        name = clean(meta.get("name"), 24)
        phases = [p.get("title") for p in (meta.get("phases") or []) if isinstance(p, dict)]
        phase = clean(self.phase, 14)
        if len(phases) > 1 and phase and phases.count(self.phase) == 1:
            phase = f"{phases.index(self.phase)+1}/{len(phases)} {phase}"
        if self.incomplete or getattr(self, "behind", False):
            hint = "Registro parcial" if self.incomplete else "Sincronizando"
            return text(f"WF {LABEL[status]} · {hint} · {phase or name}", "yellow")
        row = self.summary(self.phase)
        agents = self.phases.get(self.phase, {})
        title = "WF" if status == "running" else "WF " + LABEL[status]
        counts, amount = self.metrics(row)
        parts = [f"{title} {phase}".strip(), counts, amount + " tok"]
        if 0 < len(agents) <= 8:
            symbols = {"active":"●", "completed":"✓", "failed":"!", "stopped":"×"}
            parts.append("[" + "".join(symbols.get(a, "?") for a in agents.values()) + "]")
        if re.fullmatch(r"run-\d{13}-[a-f0-9]+", run.name):
            elapsed = max(0, int(time.time()) - int(run.name.split("-")[1]) // 1000)
            parts.append(f"{elapsed // 60}:{elapsed % 60:02}")
        # A short phase can finish between two CLI refreshes.
        history = []
        for earlier in reversed(self.phases):
            if earlier == self.phase:
                continue
            previous = self.summary(earlier)
            numbers, usage = self.metrics(previous)
            history.append(f"{previous['phase'][:10]} {numbers} {usage} tok")
            if len(history) == 2:
                break
        parts.extend(history)
        parts.append(name)
        color = "red" if row["failed"] else "cyan" if status == "running" else "yellow"
        return text(" · ".join(filter(None, parts)), color)


class Provider:
    def __init__(self, root, home):
        self.runs = root / "runs"
        self.home = home.resolve()
        self.cache = {}
        self.expired = {}
        self.focus = {}

    def owned_status(self, run, thread):
        if run.is_symlink() or getattr(run, "is_junction", lambda:False)():
            return None
        owner = read(run / "run.json").get("owner", {}).get("DirectThread", {})
        if owner.get("thread_id") != thread or Path(owner["codex_home"]) != self.home:
            return None
        status = read(run / "state.json").get("status")
        return status if status in LABEL else None

    def run_tool(self, params):
        meta = params.get("_meta", {})
        thread = meta.get("threadId")
        target = params.get("arguments", {}).get("runId")
        if (not isinstance(thread, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{1,128}", thread)
                or meta.get("sessionId", thread) != thread or not isinstance(target, str)):
            raise ValueError()
        if target == "auto" and params["name"] == FOCUS["name"]:
            self.focus.pop(thread, None)
            return "Automatic workflow selection restored"
        if not re.fullmatch(r"run-\d{1,20}-[a-f0-9]{1,64}", target):
            raise ValueError()
        run = self.runs / target
        status = self.owned_status(run, thread)
        if not status:
            raise ValueError()
        if params["name"] == REPORT["name"]:
            events = self.events(run)
            events.update(run / "events.jsonl")
            return json.dumps({
                "status": status, "attempt": "latest",
                "incomplete": events.incomplete or getattr(events, "behind", False),
                "omitted": max(0, len(events.phases)-64),
                "phases": [events.summary(p) for p in list(events.phases)[-64:]],
            })
        if status not in LIVE:
            raise ValueError()
        self.focus[thread] = run
        return "Selected " + target + " for this thread's footer"

    def render(self, state):
        base = standard(state)
        thread = state.get("thread", {}).get("id")
        if not thread or not self.runs.is_dir():
            return base
        if thread in self.focus:
            chosen = self.focus[thread]
            with suppress(OSError, ValueError, TypeError, KeyError, AttributeError, RecursionError):
                status = self.owned_status(chosen, thread)
                if status in LIVE:
                    return self.line(chosen, status, base)
            self.focus.pop(thread, None)
        # A resume replaces state.json. Scan cold history in bounded batches.
        deadline = time.monotonic() + 0.2
        with os.scandir(self.runs) as entries:
            directories = sorted(entries, key=lambda e: e.name, reverse=True)
        for entry in directories:
            if not re.fullmatch(r"run-\d+-[a-f0-9]+", entry.name):
                continue
            try:
                stamp = entry.stat(follow_symlinks=False).st_mtime_ns
                if self.expired.get(entry.name) == stamp:
                    continue
                if time.monotonic() >= deadline:
                    break
                run = Path(entry.path)
                if not entry.is_dir(follow_symlinks=False) or getattr(run, "is_junction", lambda:False)():
                    continue
                status_file = run / "state.json"
                if not status_file.is_file():
                    continue
                status = read(status_file).get("status")
                if status not in LIVE:
                    if status in LABEL:
                        self.expired[entry.name] = stamp
                    continue
                owner = read(run / "run.json").get("owner", {}).get("DirectThread", {})
                if owner.get("thread_id") != thread or Path(owner["codex_home"]) != self.home:
                    continue
                return self.line(run, status, base)
            except (OSError, ValueError, TypeError, KeyError, AttributeError, RecursionError):
                continue
        return base

    def events(self, run):
        events = self.cache.setdefault(run, Events())
        if len(self.cache) > 8:
            del self.cache[next(iter(self.cache))]
        return events

    def line(self, run, status, base):
        line = self.events(run).render(run, status)
        line["children"][0] += "  │  " + base["children"][0]
        return line

    def respond(self, method, params):
        if method == "initialize":
            return {"protocolVersion":"2025-06-18", "capabilities":{"tools":{}, "resources":{}},
                    "serverInfo":{"name":"codex-wf-status", "version":"1.0.0"}}
        if method == "ping":
            return {}
        if method == "tools/list":
            return {"tools":[TOOL, FOCUS, REPORT]}
        if method == "tools/call" and params.get("name") in (FOCUS["name"], REPORT["name"]):
            return {"content":[{"type":"text","text":self.run_tool(params)}]}
        if method == "tools/call" and params.get("name") == TOOL["name"]:
            return {"content":[{"type":"text","text":"Status line resource: " + URI}]}
        if method == "resources/list":
            return {"resources":[{"name":"Workflow status", "uri":URI, "mimeType":"application/json"}]}
        if method == "resources/templates/list":
            return {"resourceTemplates":[]}
        if method == "resources/read":
            if params.get("uri") != URI:
                raise ValueError()
            state = params.get("_meta", {}).get("com.openai/codex-statusline-state", {})
            try:
                tree = self.render(state)
            except (OSError, TypeError, ValueError, KeyError, AttributeError, RecursionError):
                tree = text("Codex · estado no disponible")
            return {"contents":[{"uri":URI, "mimeType":"application/json", "text":json.dumps(tree)}]}
        raise KeyError()


def main():
    provider = Provider(Path(sys.argv[1]), Path(sys.argv[2]))
    for line in sys.stdin.buffer:
        reply = {"jsonrpc":"2.0", "id":None}
        try:
            request = json.loads(line)
            if "id" not in request:
                continue
            reply["id"] = request["id"]
            reply["result"] = provider.respond(request["method"], request.get("params", {}))
        except KeyError:
            reply["error"] = {"code":-32601, "message":"Unknown method"}
        except (ValueError, TypeError, AttributeError, RecursionError, OSError):
            reply["error"] = {"code":-32602, "message":"Invalid parameters"}
        print(json.dumps(reply), flush=True)


if __name__ == "__main__":
    main()

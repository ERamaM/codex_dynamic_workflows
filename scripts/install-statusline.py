"""Opt-in Codex CLI footer for an existing direct codex-wf installation (Python 3.11+)."""
import hashlib
import json
import os
import re
import sys
import tempfile
import tomllib
from pathlib import Path


def install(home, root):
    config = home / "config.toml"
    if config.is_symlink() or not config.is_file():
        raise SystemExit("Expected a regular config.toml")
    before = config.read_bytes()
    source = before.decode("utf-8")
    original = tomllib.loads(source)
    if original.get("features", {}).get("tui_extensions_statusline") is False:
        raise SystemExit("Custom status lines disabled")
    server = "codex-wf-status"
    selection = {"server": server, "tool": "workflow_footer"}
    current = original.get("tui", {}).get("status_line_provider")
    if current is not None and current != selection:
        raise SystemExit("Existing provider selection preserved")
    data = Path(__file__).with_name("statusline.py").read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    dest = root / "bin" / ("statusline-" + digest[:16] + ".py")
    command = sys.executable
    args = ["-I", "-u", str(dest), str(root), str(home)]
    servers = original.get("mcp_servers", {})
    if server in servers:
        if (servers[server] == dict(command=command, args=args) and current == selection
                and dest.is_file() and not dest.is_symlink() and dest.read_bytes() == data):
            print("Already installed")
            return
        old = servers[server]
        old_args = old.get("args", [])
        if current != selection or not isinstance(old_args, list) or len(old_args) != len(args):
            raise SystemExit("Existing codex-wf-status entry preserved")
        previous = Path(old_args[2])
        expected = [*args[:2], str(previous), *args[3:]]
        if (old != dict(command=command, args=expected) or previous.parent != dest.parent
                or not re.fullmatch(r"statusline-[a-f0-9]{16}\.py", previous.name)
                or previous.is_symlink() or not previous.is_file()
                or hashlib.sha256(previous.read_bytes()).hexdigest()[:16] != previous.stem[11:]):
            raise SystemExit("Modified statusline provider preserved")
        source = source.replace(previous.name, dest.name, 1)
    if "codex-wf" not in servers:
        raise SystemExit("Install codex-wf first")
    nl = "\r\n" if "\r\n" in source else "\n"
    if not current:
        line = 'status_line_provider = { server = "codex-wf-status", tool = "workflow_footer" }'
        if "tui" in original:
            source, count = re.subn(r"(?m)^\[tui\][ \t]*(?:#[^\r\n]*)?\r?$",
                                    lambda m: m[0].rstrip("\r") + nl + line, source)
            if count != 1:
                raise SystemExit("Expected one [tui] section")
        else:
            source += nl + "[tui]" + nl + line + nl
    if server not in servers:
        source += nl.join(["", f"[mcp_servers.{server}]", "command = " + json.dumps(command, ensure_ascii=False),
                           "args = " + json.dumps(args, ensure_ascii=False), ""])
    original.setdefault("tui", {})["status_line_provider"] = selection
    servers[server] = dict(command=command, args=args)
    if tomllib.loads(source) != original:
        raise SystemExit("Unexpected config change")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.is_symlink() or (dest.exists() and dest.read_bytes() != data):
        raise SystemExit("Provider file conflict")
    if not dest.exists():
        with dest.open("xb") as f:
            f.write(data)
    if dest.read_bytes() != data:
        raise SystemExit("Provider verification failed")
    with tempfile.NamedTemporaryFile(dir=home, prefix="config.pre-statusline-", delete=False) as backup:
        backup.write(before)
    with tempfile.NamedTemporaryFile(dir=home, delete=False) as tmp:
        tmp.write(source.encode("utf-8"))
    try:
        if config.read_bytes() != before:
            raise SystemExit("Config changed during installation")
        os.replace(tmp.name, config)
    finally:
        Path(tmp.name).unlink(missing_ok=True)
    print("Installed", digest, "backup", Path(backup.name).name)


if __name__ == "__main__":
    install(Path(os.getenv("CODEX_HOME") or Path.home()/".codex").resolve(),
            Path(os.getenv("CODEX_WF_HOME") or Path.home()/".codex-wf").resolve())

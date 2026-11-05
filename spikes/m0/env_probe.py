"""Codex MCP environment inheritance probe (no environment values logged)."""
import json
import os
from pathlib import Path
import subprocess
import sys

if sys.argv[1] == "server":
    Path(sys.argv[3]).write_text(json.dumps({name: name in os.environ for name in ("WT_SESSION", "WSL_DISTRO_NAME", "TMUX", "TMUX_PANE")}), encoding="utf-8")
    raise SystemExit(subprocess.call([sys.argv[2]], stdin=sys.stdin, stdout=sys.stdout, stderr=sys.stderr))

codex, home, probe = sys.argv[1:]
config = Path(home) / "config.toml"
original = config.read_text(encoding="utf-8")
out = Path(__file__).resolve().parent / "private/env.json"
env = dict(os.environ, CODEX_HOME=home, WT_SESSION="m0", WSL_DISTRO_NAME="m0", TMUX="m0", TMUX_PANE="m0")
records = []
try:
    for enabled in (False, True):
        out.unlink(missing_ok=True)
        args = [str(Path(__file__).resolve()), "server", probe, str(out)]
        text = "[mcp_servers.m0-probe]\ncommand = '" + sys.executable + "'\nargs = [" + ",".join("'"+arg+"'" for arg in args) + "]\n"
        if enabled:
            text += 'env_vars = ["WT_SESSION", "WSL_DISTRO_NAME", "TMUX", "TMUX_PANE"]\n'
        config.write_text(text, encoding="utf-8")
        run = subprocess.run([codex, "exec", "--json", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check", "-"], input="Responde OK", capture_output=True, env=env, text=True, timeout=60)
        records.append({"env_vars": enabled, "exit": run.returncode, "presence": json.loads(out.read_text()) if out.exists() else None})
finally:
    config.write_text(original, encoding="utf-8")
    out.write_text(json.dumps(records, indent=2), encoding="utf-8")
print(records)

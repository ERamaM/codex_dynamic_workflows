"""Prove own-MCP suppression by observing an instrumented server start."""
import json
import os
from pathlib import Path
import subprocess
import sys

codex, home = sys.argv[1:]
root = Path(__file__).resolve().parents[2]
marker = root / "spikes/m0/private/mcp-started"
config = Path(home) / "config.toml"
original = config.read_text(encoding="utf-8")
env = dict(os.environ, CODEX_HOME=home)
results = []
try:
    config.write_text(original + "\n[mcp_servers.m0-probe.env]\nM0_PROBE_START_FILE = '" + str(marker) + "'\n", encoding="utf-8")
    for disabled in (False, True):
        marker.unlink(missing_ok=True)
        args = [codex, "exec", "--json", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check"]
        if disabled:
            args += ["-c", "mcp_servers.m0-probe.enabled=false"]
        run = subprocess.run([*args, "-"], input="Responde OK", env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
        results.append({"disabled": disabled, "exit": run.returncode, "server_started": marker.exists()})
    assert results == [{"disabled": False, "exit": 0, "server_started": True}, {"disabled": True, "exit": 0, "server_started": False}], results
finally:
    config.write_text(original, encoding="utf-8")
    (root / "spikes/m0/private/disable.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
print(results)

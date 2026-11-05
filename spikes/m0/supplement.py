"""Remaining noninteractive Windows probes; no real Codex config changes."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    codex, home, probe = sys.argv[1:]
    root = Path(__file__).resolve().parents[2]
    output = root / "spikes/m0/private"
    env = dict(os.environ, CODEX_HOME=home)
    records = {}

    def run(name, args, prompt=None, cwd=None):
        result = subprocess.run(args, input=prompt, cwd=cwd, env=env, text=True, encoding="utf-8", errors="replace", capture_output=True, timeout=90)
        records[name] = {"command": args[1:], "stdin": prompt, "exit": result.returncode, "stdout": result.stdout, "stderr": result.stderr}
        print(name, result.returncode, flush=True)
        (output / "supplement.json").write_text(json.dumps(records, indent=2, ensure_ascii=False), encoding="utf-8")
        return result

    with tempfile.TemporaryDirectory(prefix="wf-m0-worktree-") as scratch:
        base = [codex, "exec", "--json", "--sandbox", "read-only", "--skip-git-repo-check", "-C", scratch, "--worktree", "-"]
        run("worktree-no-git", base, "Responde OK")
        subprocess.run(["git", "init", scratch], check=True, capture_output=True)
        subprocess.run(["git", "-C", scratch, "-c", "user.name=M0", "-c", "user.email=m0@example.invalid", "commit", "--allow-empty", "-m", "M0"], check=True, capture_output=True)
        run("worktree-git", base, "Responde OK")
        run("worktree-list", ["git", "-C", scratch, "worktree", "list", "--porcelain"])
        # Remove only scratch-owned worktrees created by this probe.
        info = subprocess.run(["git", "-C", scratch, "worktree", "list", "--porcelain"], capture_output=True, text=True, check=True).stdout
        for line in info.splitlines():
            if line.startswith("worktree ") and Path(line[9:]).resolve() != Path(scratch).resolve():
                subprocess.run(["git", "-C", scratch, "worktree", "remove", line[9:]], check=True, capture_output=True)

    run("mcp-add", [codex, "mcp", "add", "m0-probe", "--", probe])
    run("mcp-exec", [codex, "exec", "--json", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check", "-"], "Usa m0-probe ping una vez y responde su resultado.")
    run("mcp-elicitation", [codex, "exec", "--json", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check", "-"], "Llama a m0-probe approve para comprobar elicitation. No ejecutes ninguna otra acción.")
    run("mcp-disabled", [codex, "exec", "--json", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check", "-c", "mcp_servers.m0-probe.enabled=false", "-"], "Responde OK")
    run("sandbox-help", [codex, "sandbox", "--help"])
    run("app-server-schema", [codex, "app-server", "generate-json-schema", "--out", str(output / "app-schema")])


if __name__ == "__main__":
    main()

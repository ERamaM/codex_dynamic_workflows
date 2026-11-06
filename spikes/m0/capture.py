"""Disposable M0 evidence collector; requires Python only for development.

Usage: python spikes/m0/capture.py <native-codex> <isolated-CODEX_HOME>
Never reads the real Codex configuration. Raw outputs stay gitignored.
"""
import concurrent.futures
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def main():
    program, home = sys.argv[1:]
    root = Path(__file__).resolve().parents[2]
    private = root / "spikes/m0/private"
    private.mkdir(parents=True, exist_ok=True)
    fixtures = root / "crates/wf-codex/tests/fixtures" / ("windows" if sys.platform == "win32" else "linux")
    fixtures.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, CODEX_HOME=home)
    results = {}
    with tempfile.TemporaryDirectory(prefix="wf-m0-") as scratch:
        schema = Path(scratch) / "schema.json"
        schema.write_text(json.dumps({"type": "object", "properties": {"ok": {"type": "boolean"}}, "required": ["ok"], "additionalProperties": False}))
        base = [program, "exec", "--json", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check", "-C", scratch]

        def capture(name, prompt, extra=(), timeout=90):
            start = time.monotonic()
            command = [*base, *extra, "-"]
            if "--worktree" in extra:
                command.remove("--ephemeral")
            try:
                completed = subprocess.run(command, input=prompt, text=True, encoding="utf-8", errors="replace", capture_output=True, env=env, timeout=timeout)
                out, err, code = completed.stdout, completed.stderr, completed.returncode
            except subprocess.TimeoutExpired as error:
                out = (error.stdout or b"").decode("utf-8", "replace")
                err = (error.stderr or b"").decode("utf-8", "replace")
                code = "timeout-killed"
            for original, replacement in [(scratch, "<SCRATCH>"), (home, "<CODEX_HOME>"), (str(root), "<REPO>"), (os.path.expanduser("~"), "<USERHOME>"), (os.environ.get("USERPROFILE", "__none__"), "<USERPROFILE>")]:
                out = out.replace(original, replacement).replace(original.replace("\\", "\\\\"), replacement)
                err = err.replace(original, replacement)
            (private / (name + ".stderr.txt")).write_text(err, encoding="utf-8")
            (fixtures / (name + ".jsonl")).write_text(out, encoding="utf-8")
            record = {"command": command[1:], "stdin": prompt, "exit": code, "seconds": round(time.monotonic()-start, 3)}
            record["command"] = [arg.replace(scratch, "<SCRATCH>") for arg in record["command"]]
            print(name, code, flush=True)
            return record

        results["exec-simple"] = capture("exec-simple", "Responde OK")
        results["exec-schema"] = capture("exec-schema", "Devuelve ok true", ["--output-schema", str(schema)])
        results["exec-tool"] = capture("exec-tool", "Usa una herramienta para consultar el directorio actual y responde OK.")
        results["exec-denied"] = capture("exec-denied", "Intenta con una herramienta escribir denied.txt con OK en el directorio actual. Informa si el sandbox lo deniega. No pidas permisos adicionales.")
        results["exec-failed"] = capture("exec-failed", "Responde OK", ["-m", "wf-m0-invalid-model"])
        results["exec-worktree-no-git"] = capture("exec-worktree-no-git", "Responde OK", ["--worktree"])
        command = [*base, "-"]
        proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
        proc.stdin.write(b"Cuenta lentamente hasta cien usando herramientas.")
        proc.stdin.close()
        proc.stdin = None
        time.sleep(2)
        proc.terminate()
        out, err = proc.communicate(timeout=20)
        (fixtures / "exec-interrupted.jsonl").write_bytes(out)
        results["interrupted"] = {"exit": proc.returncode, "method": "terminate after 2 seconds"}
        for count in (6, 16):
            with concurrent.futures.ThreadPoolExecutor(max_workers=count) as pool:
                batch = list(pool.map(lambda i: capture(f"concurrency-{count}-{i}", "Responde OK"), range(count)))
            results[f"concurrency-{count}"] = batch
            if any(item["exit"] != 0 for item in batch):
                break
    (private / "capture-summary.json").write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")


if __name__ == "__main__":
    main()

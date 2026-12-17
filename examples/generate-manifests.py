#!/usr/bin/env python3
"""Generate deterministic M22 package v1 manifests for the runnable examples.

This developer helper uses only the Python standard library and never touches the
network. It writes examples/manifests/<name>.json with SHA-256 file hashes, or
checks existing manifests with --check without modifying files.
"""

from __future__ import annotations

import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
MANIFEST_DIR = ROOT / "manifests"

EXAMPLES = {
    "teams": {
        "capabilities": ["agents", "team", "worktree"],
        "sandbox": "workspace-write",
        "description": "Two synthetic producers, one consumer and an independent reviewer",
        "tags": ["example", "teams", "worktree"],
        "example": {"topic": "synthetic team artifact"},
        "args_schema": {
            "type": "object",
            "additionalProperties": False,
            "properties": {
                "topic": {"type": "string", "minLength": 1, "maxLength": 200}
            },
        },
    },
    "coverage-audit": {
        "capabilities": ["agents", "repo", "audit"],
        "sandbox": "read-only",
        "description": "Audit repository paths read-only and report explicit inspected-file coverage, findings and omissions",
        "tags": ["example", "audit", "coverage"],
        "example": {"paths": ["src"], "focus": "error handling"},
        "args_schema": {
            "type": "object",
            "additionalProperties": False,
            "required": ["paths"],
            "properties": {
                "paths": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 12,
                    "items": {"type": "string", "minLength": 1, "maxLength": 256},
                },
                "focus": {"type": "string", "minLength": 1, "maxLength": 1000},
            },
        },
    },
    "iterative-fix": {
        "capabilities": ["agents", "repo", "worktree", "bounded-loop"],
        "sandbox": "workspace-write",
        "description": "Adjust scoped files in isolated worktrees for a bounded number of test-driven rounds until local tests pass",
        "tags": ["example", "tests", "worktree", "bounded"],
        "example": {
            "goal": "Fix the failing parser test",
            "paths": ["src"],
            "testCommand": "cargo test --offline -p parser",
            "maxRounds": 3,
        },
        "args_schema": {
            "type": "object",
            "additionalProperties": False,
            "required": ["goal", "paths"],
            "properties": {
                "goal": {"type": "string", "minLength": 1, "maxLength": 4000},
                "paths": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 12,
                    "items": {"type": "string", "minLength": 1, "maxLength": 256},
                },
                "testCommand": {"type": "string", "minLength": 1, "maxLength": 2000},
                "maxRounds": {"type": "integer", "minimum": 1, "maximum": 3},
            },
        },
    },
    "parallel-migration": {
        "capabilities": ["agents", "team", "worktree", "parallel"],
        "sandbox": "workspace-write",
        "description": "Migrate independent path groups in parallel with an M17 team, isolated worktrees and independent review",
        "tags": ["example", "migration", "teams", "worktree"],
        "example": {
            "goal": "Move parser modules to the new package layout",
            "groups": [{"name": "parser", "paths": ["src/parser"]}],
        },
        "args_schema": {
            "type": "object",
            "additionalProperties": False,
            "required": ["goal", "groups"],
            "properties": {
                "goal": {"type": "string", "minLength": 1, "maxLength": 4000},
                "groups": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 8,
                    "items": {
                        "type": "object",
                        "additionalProperties": False,
                        "required": ["name", "paths"],
                        "properties": {
                            "name": {"type": "string", "minLength": 1, "maxLength": 120},
                            "paths": {
                                "type": "array",
                                "minItems": 1,
                                "maxItems": 32,
                                "items": {"type": "string", "minLength": 1, "maxLength": 256},
                            },
                        },
                    },
                },
                "verifyCommand": {"type": "string", "minLength": 1, "maxLength": 2000},
            },
        },
    },
}


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def build_manifest(name: str, spec: dict[str, object]) -> dict[str, object]:
    entry = f"{name}.js"
    workflow = ROOT / entry
    if not workflow.is_file():
        raise FileNotFoundError(f"missing example workflow: {workflow}")
    return {
        "manifestVersion": 1,
        "namespace": "codex-wf",
        "name": name,
        "version": "0.1.0",
        "minEngine": "0.1.0",
        "entry": entry,
        "files": {entry: sha256_file(workflow)},
        "argsSchema": spec["args_schema"],
        "capabilities": spec["capabilities"],
        "sandbox": spec["sandbox"],
        "provenance": f"examples/{entry}",
        "dependencies": {},
        "license": "UNLICENSED",
        "description": spec["description"],
        "tags": spec["tags"],
        "example": spec["example"],
    }


def main(argv: list[str]) -> int:
    check = "--check" in argv[1:]
    unknown = [arg for arg in argv[1:] if arg != "--check"]
    if unknown:
        print(f"usage: {Path(__file__).name} [--check]", file=sys.stderr)
        return 2
    if not check:
        MANIFEST_DIR.mkdir(parents=True, exist_ok=True)
    failed = False
    for name, spec in sorted(EXAMPLES.items()):
        manifest = build_manifest(name, spec)
        text = json.dumps(manifest, indent=2, sort_keys=True, ensure_ascii=False) + "\n"
        target = MANIFEST_DIR / f"{name}.json"
        if check:
            if not target.is_file() or target.read_text(encoding="utf-8") != text:
                print(f"outdated manifest: {target}", file=sys.stderr)
                failed = True
        else:
            target.write_text(text, encoding="utf-8", newline="\n")
            print(f"wrote {target.relative_to(ROOT)}")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))

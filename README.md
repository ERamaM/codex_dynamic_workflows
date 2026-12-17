# codex-wf

[![CI](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/ci.yml)
[![CodeQL](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/codeql.yml/badge.svg?branch=main)](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/codeql.yml)
[![Gitleaks](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/secrets.yml/badge.svg?branch=main)](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/secrets.yml)
[![Coverage job](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/coverage.yml/badge.svg?branch=main)](https://github.com/ERamaM/codex_dynamic_workflows/actions/workflows/coverage.yml)
[![Rust 1.99](https://img.shields.io/badge/Rust-1.99-93451e?logo=rust)](rust-toolchain.toml)

Script-driven Codex workflows with background agents, a terminal dashboard,
persistent execution history and resume support. Runs on Windows PowerShell
and native Linux in WSL.

**Status: experimental, 0.1.0.** See the
[verification record](specs/verificacion-final.md) for current validation and
open native acceptance checks.

## Features

- Optional [in-terminal workflow picker](docs/guia.md#panel-con-f8) with `codex-wf shell`. Press F8 to inspect a run and q to return to Codex.

- JavaScript and TypeScript workflows with parallel agents, pipelines and execution phases.
- Agent types and child workflows with model, effort and sandbox selection.
- Durable journals, result reuse and preservation of worktrees with changes.
- Terminal and local web dashboards showing activity and execution controls.
- Optional [Codex CLI status line](docs/guia.md#barra-de-estado-de-codex-cli) for the current thread. Tested on Windows with Codex CLI 0.178.0. Requires Python 3.11+ and installation from this checkout.
- MCP integration and the `workflow`, `ultracode`, `code-review`, `monitor` and `loop` skills.

QuickJS scripts have no direct file, network or process access. Agents perform
external operations through Codex under the declared sandbox ceiling. Workflows
start directly on the user's explicit execution request, without a second
confirmation. The server validates inputs, caller ownership and sandbox before launch.

## Integrated workflows

Use the [migration guide](docs/migration-v3.md) to switch from v2. The
[integration checks](docs/client-acceptance.md) distinguish offline protocol
tests from interactions observed in a native client. The integrated profile
uses conversation text by default. Live corrections require a backend that
advertises steering support.

- [Workflow catalog](docs/catalog.md) for local packages, signatures and rollback
- [Examples](docs/catalog-examples.md) for teams, coverage and parallel migrations
- [Operator guide](docs/guia.md) for recovery, checkpoints and optional automation

## Install from the release ZIP

If no [release](https://github.com/ERamaM/codex_dynamic_workflows/releases) is available, [build from source](#build-and-verify).

Extract the **entire** `codex-wf-0.1.0.zip`. A complete native Codex distribution
is required: the tested minimum is 0.166.0; hosted sessions, monitor and loop
require 0.167.0 or later. Git, Windows Terminal and tmux are optional.
Installing the ZIP does not require Rust, Node, Python, a compiler or C/C++ runtimes.

From the extracted directory in PowerShell:

```powershell
.\install.cmd
$wf = Join-Path $env:USERPROFILE '.codex-wf\bin\codex-wf.exe'
& $wf doctor
```

In WSL bash, including when the extracted ZIP is under `/mnt/...`:

```sh
sh install.sh
wf="$HOME/.codex-wf/bin/codex-wf"
"$wf" doctor
```

The Windows executable is **unsigned**. Check the files against `SHA256SUMS`,
which also records the source commit. Restart Codex after installation.
The installer registers MCP using an absolute path and installs the five skills;
it does not change `PATH`. Each operating system uses its own Codex login and
state. `doctor` does not consume model quota or validate authentication refresh.
To create a local plugin bundle instead of editing `CODEX_HOME/config.toml`,
pass an explicit directory: `codex-wf install --plugin <DIR>` (alias
`--plugin-dir`). It writes `.codex-plugin/plugin.json` pointing to `./skills/`
and `./.mcp.json`; `.mcp.json` registers `mcpServers.codex-wf` with the actual
installed absolute native command and `"args": ["mcp"]`. The bundle is generated
atomically with rollback, rejects linked paths or user-edited collisions, and
installing twice is idempotent without duplicating registration. Direct and
plugin installs in the same state root are mutually exclusive: uninstall the
existing one before switching. `uninstall` removes only unchanged files owned
by the installation manifest and preserves foreign TOML and files. This is a
local bundle, not hosted plugin publication or activation; loading it depends on
Codex client support and may require a restart or reload, which never kills
running processes.
`codex-wf doctor --integration-json` emits an offline inventory of the compiled,
installed and observed integration without paths or environment values; add
`--integration-input <file>` to compare a bounded synthetic `tools/list` fixture.
Missing observations are reported as `unknown`, and the inventory never edits
configuration or launches Codex.

To update, close processes using the installation and run the new ZIP installer.
`uninstall` preserves runs. `uninstall --purge` removes eligible runs while
preserving worktrees, unreadable data and unrelated changes with a warning.

See the [verification record](specs/verificacion-final.md) for the current local
ZIP, source commit and checksum. Installation can remain on an earlier build
while a live MCP process prevents replacement.

## Use from Codex

After installation and restart, request a workflow explicitly:

```text
$workflow Review crates/wf-store and crates/wf-engine with two parallel
reviewers and a final critic. Use gpt-6-luna high and read-only access.
Report areas that were not reviewed.
```

The v2 source uses a single `workflow_run` call for execution. Call
`workflow_capabilities` first to negotiate contract version, operations,
surfaces and progress. A `dry_run: true` call validates without creating a run.
The preview reports origin, permissions, static reference identities and any
requested budget. On a lost response, check existing runs before retrying. Use
`workflow_control` for pause, continue and stop. For active agents it also
exposes inspect_agent, stop_agent, restart_agent and steer_agent, selected by
stable agent_id and generation (starts at 1). Inspect first for state, phase,
activity, canSteer and reason; steer_agent accepts 1-8192 UTF-8 bytes and
returns accepted, unsupported, uncertain or rejected without automatic resend;
only restart_agent accepts validated model_override/effort_override. The same
controls are available through `codex-wf inspect-agent`, `stop-agent`,
`restart-agent` and `steer-agent` with an explicit run ID. Agent actions require
the run's owning caller and a live attempt. Approvals stay limited to the
interactive owner with a live request and are never approved through chat or by
the planner. If a client or server exposes only legacy tools, the skill falls
back to `workflow_prepare` followed by `workflow_start` linked to the same
preview and never launches twice. The default integrated surface is text;
explicit `workflow_open` and `codex-wf watch`/`ui` remain available, and no
window opens by error.

Global `~/.codex-wf/config.toml` and project `.codex-wf/config.toml` set limits,
default model and effort, and panel preferences. Explicit flags such as
`--max-concurrent` take precedence. `codex-wf doctor` checks applied settings.
Direct MCP exposes the workflow tools. Hosted sessions also expose monitor
and loop tools.

`$code-review high` runs the included review workflow. Without an explicit target,
it reviews working-tree changes against HEAD, including untracked files. That
is not a whole-repository audit. It supports `low`, `medium`, `high`, `xhigh`
and `max`, but not PR numbers, `ultra`, publishing comments or applying fixes.
A project or personal workflow can override the built-in definition. Check
its origin and sandbox in the preview. Workflow origins are `builtin`,
`project` and `personal`.

`$ultracode` is explicit-only and runs the registered `ultracode` workflow for
audit (`review`) or isolated implementation (`implement`). It accepts `goal`,
repository-relative `scope`, `constraints`, `acceptance`, `mode`, optional
`distribution` (`workers`, `parallelism`) and `model`. Review narrows the
declared `workspace-write` sandbox to `read-only`; writable tasks stay in
isolated worktrees and are never applied automatically. The report includes the
verdict (`complete` or `incomplete`), coverage, findings, attempts, omissions,
cost or unknown usage and `planHistory`. Active workers use the M16
`workflow_control` steering controls. No token budget is set unless requested.
See the [Spanish guide](docs/guia.md) and the audit and test-first implementation
JSON args examples in `docs/ultracode-audit.json` and
`docs/ultracode-implement.json`. Export a placeholder template on explicit request with
`codex-wf ultracode-template [--implement] [--output FILE]`.

In direct Codex sessions the skill receives results through `workflow_wait` in
the current turn. Idle-session notifications require `codex-wf session`.
MCP actions are scoped to the run's originating caller. The local CLI can access
saved runs from closed direct MCP connections and earlier runs without an owner.
If the panel cannot open, the tool returns a manual command. Closing the panel
with `q` leaves the runner active. Windows can deny process breakaway, in which
case closing the host may interrupt the runner.

## Built-in workflows

Launch with `codex-wf run --name <name> --args <JSON>` or `workflow_run` with
`name` and JSON `args`.

| Workflow | Purpose |
|---|---|
| `code-review` | Review a Git scope and verify findings. |
| `ultracode` | Adaptive audit or isolated implementation with evidence, verification and versioned plans. |
| `bug-hunt` | Audit correctness and reliability across paths. |
| `refactor-worktrees` | Edit named path groups in independent worktrees. |
| `test-coverage` | Find coverage gaps and generate reviewed test patches. |
| `deep-research` | Answer a repository question with checked file and line citations. |

Check a retained patch with `codex-wf apply <runId> <agentId> --check`.
Run the same command without `--check` to apply it. See the
[script API](skills/workflow/references/api.md) for options and examples.

## Dashboards

`codex-wf watch [runId]` opens the terminal dashboard. Navigate with arrows,
Enter and Esc. Use `l` for logs, `o` for the result, `t` for trace, `/` to search,
`c` to copy, `r` to retry and `R` to choose model and effort. The launcher
supports tmux, Windows Terminal, WezTerm, Kitty, Zellij and a Windows console
window. Ghostty and integrated VS Code or Cursor terminals use the manual command.

`codex-wf ui [runId] --port 0` prints a loopback URL with an access token.
The page shows activity, approvals and results up to 2 MiB. Set
`panel.preferred = "web"` to select it in the launcher. See the
[usage guide](docs/guia.md) for the full key map and terminal requirements.

The examples cover quota-free execution, agent types, review and child
workflows. Examples that launch agents consume quota and require an explicit
execution request. [Examples](examples/) · [Troubleshooting in Spanish](docs/solucion-de-problemas.md)

## Security and cost

Use trusted repositories and Git configuration. Worktree creation invokes Git
on the host before Codex starts. Internal commands disable hooks and fsmonitor.
Other configured Git helpers and filters run outside the agent sandbox. Token budgets are
disabled by default and enabled only when explicitly requested. Optional budgets
stop new starts at known usage thresholds, but active agents can exceed them.
Gross input usage includes cached input and is not a monetary cost estimate.
Unknown usage and interruptions limit accounting accuracy. An `incomplete`
review or an empty findings list is not evidence that the application is safe.

The dashboard distinguishes a finished script from an explicit `incomplete`
result. Archived runs show `archived`; agent-free phases show `no agents` when
entered, or `not entered` when the script never entered them. These labels do
not certify that script-only work was successful.

Runs and traces may contain prompts, source code, command output and sensitive
data. Do not publish Codex homes, runtime state, `.env`, private test homes or
raw diagnostics. Publish through Git rather than archiving the workspace folder.
See [SECURITY.md](SECURITY.md) and the [publication checklist](docs/publicacion.md).

## Build and verify

Development requires Rust 1.99, Cargo and a native C/C++ toolchain. Windows needs
Visual Studio Build Tools with C++; WSL needs native Linux tooling and Codex.
Build Linux inside its own filesystem, not `/mnt/d`, and keep build outputs
outside OneDrive. These tools are not required by users installing the ZIP.

```text
cargo build --locked -p codex-wf
cargo xtask check
cargo xtask ci
cargo xtask package
```

The debug binary is `target/debug/codex-wf.exe` on Windows or
`target/debug/codex-wf` on Linux. CI runs formatting, lints, workspace tests,
documentation and cargo-deny. Packaging requires a clean `main` checkout and
produces native Windows and WSL binaries in a verified ZIP under `dist/`.

Before publishing, install the official Gitleaks 8.30.1 distribution and run:

```text
python scripts/check-secrets.py --gitleaks <path-to-gitleaks>
```

The Python 3 scanner checks reachable Git
history and current publishable files, including non-ignored untracked files.
CI runs the same check with a checksum-pinned scanner. Exact fixture hash/path
exceptions are protected by three regression checks; test directories are not
blanket-excluded. A passing scan cannot guarantee that no secret exists.

Ordinary tests use temporary `CODEX_HOME` directories and never invoke Codex or
the network. Ignored end-to-end tests require an authorized gate and
`CODEX_WF_E2E=1`; they are not routine checks. The real-model smoke command is:

```text
cargo xtask smoke --package <zip> --codex <native-binary> --auth-file <auth.json> --root <new-private-directory>
```

It consumes model quota, installs in a private home, copies authentication only
into that home and removes it afterward. Do not share configuration or login
files between Windows and WSL. Do not run this gate without authorization.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for pull request checks and testing.
The Coverage badge shows job status. Open the run summary for measured Linux coverage.

## Architecture

| Component | Responsibility |
|---|---|
| `wf-core`, `wf-store` | Contracts, events, journals and execution files |
| `wf-engine` | QuickJS, scheduling, composition and reuse |
| `wf-codex` | Native Codex processes, event parsing and worktrees |
| `wf-tui`, `wf-watch` | Dashboard, monitors, loops and session delivery |
| `codex-wf`, `xtask` | CLI/MCP, installation, verification and packaging |

The engine is tested against `AgentBackend` without model processes or network
access. See the [design](specs/00-diseno.md), [implementation plans](specs/README.md)
and [platform verification](specs/verificacion-final.md) for evidence and limits.

## License

No distribution license has been selected for this repository. The owner must
choose one before offering it as open-source software. Dependency license checks
do not grant a license to this project's source code.

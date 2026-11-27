# codex-wf

Script-driven Codex workflows with background agents, a terminal dashboard,
persistent execution history and resume support. Runs on Windows PowerShell
and native Linux in WSL.

**Status: experimental, 0.1.0. Not approved for production.** Three Luna review
workflows and parent-owned regressions led to five bug fixes; native acceptance
still has open gates. See the [audit and repairs](docs/bug-audit-2026-11-09.md),
[publication report](docs/publicacion.md)
and [verification record](specs/verificacion-final.md) before deploying.

## Features

- JavaScript workflows with parallel agents, pipelines and execution phases.
- Agent types and child workflows with model, effort and sandbox selection.
- Durable journals, result reuse and preservation of worktrees with changes.
- Terminal dashboard showing activity, known token usage and execution controls.
- MCP integration and the `workflow`, `code-review`, `monitor` and `loop` skills.

QuickJS scripts have no direct file, network or process access. Agents perform
external operations through Codex under the declared sandbox ceiling. Workflows
start directly on the user's explicit execution request, without a second
confirmation. The server validates inputs, caller ownership and sandbox before launch.

## Install from the release ZIP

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
The installer registers MCP using an absolute path and installs the four skills;
it does not change `PATH`. Each operating system uses its own Codex login and
state. `doctor` does not consume model quota or validate authentication refresh.

To update, close processes using the installation and run the new ZIP installer.
`uninstall` preserves runs. `uninstall --purge` removes eligible runs while
preserving worktrees, unreadable data and unrelated changes with a warning.

The [release receipt](specs/evidence/bug-fixes-release.json) identifies the current
local ZIP and its exact source commit. Packaging passes on both platforms and
Windows smoke passes; Linux authenticated smoke and other native acceptance
steps remain open. The local installed plugin can still be older when a live
MCP process prevents replacement; package validation does not prove installation.

## Use from Codex

After installation and restart, request a workflow explicitly:

```text
$workflow Review crates/wf-store and crates/wf-engine with two parallel
reviewers and a final critic. Use gpt-6-luna high and read-only access.
Report areas that were not reviewed.
```

The v2 source uses a single `workflow_run` call for execution. A `dry_run: true`
call validates without creating a run. The preview reports origin, permissions,
static reference identities and any requested budget. On a lost response, check
existing runs before retrying. Use `workflow_control` for pause, continue and stop.

Global `~/.codex-wf/config.toml` and project `.codex-wf/config.toml` set limits,
default model and effort, and panel preferences. Explicit flags such as
`--max-concurrent` take precedence. `codex-wf doctor` checks applied settings.
Direct MCP exposes eight workflow tools. Hosted sessions also expose monitor
and loop tools.

`$code-review high` runs the included review workflow. Without an explicit target,
it reviews working-tree changes against HEAD, including untracked files. That
is not a whole-repository audit. It supports `low`, `medium`, `high`, `xhigh`
and `max`, but not PR numbers, `ultra`, publishing comments or applying fixes.
A project or personal workflow can override the included definition; check its
origin and sandbox in the preview. Preview origin values are `builtin`,
`project` and `personal`; `incluido` is accepted only for legacy compatibility.

In direct Codex sessions the skill receives results through `workflow_wait` in
the current turn. Idle-session notifications require `codex-wf session`.
MCP actions are scoped to the run's originating caller. The local CLI can access
saved runs from closed direct MCP connections and earlier runs without an owner.
If the panel cannot open, the tool returns a manual command. Closing the panel
with `q` leaves the runner active. Windows can deny process breakaway, in which
case closing the host may interrupt the runner.

The [usage guide](docs/guia.md) and [troubleshooting guide](docs/solucion-de-problemas.md)
currently provide additional instructions in Spanish. The [examples](examples/)
cover quota-free execution, agent types, review and child workflows. Examples
that launch agents consume quota and require an explicit execution request.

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

Python 3 is needed only for this development check. It scans reachable Git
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

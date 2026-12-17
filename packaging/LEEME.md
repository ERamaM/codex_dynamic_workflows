# codex-wf 0.1.0

Extract the entire ZIP. You need native Codex, version 0.166.0 minimum;
`session`, monitor, and loop require 0.167.0 or later. Git, Windows Terminal,
and tmux are optional. Node, Python, Rust, and C/C++ runtimes are not required.

In PowerShell, from the extracted directory:

```powershell
.\install.cmd
$wf = Join-Path $env:USERPROFILE '.codex-wf\bin\codex-wf.exe'
& $wf doctor
```

In WSL bash, from the same directory (also works under `/mnt/...`):

```sh
sh install.sh
wf="$HOME/.codex-wf/bin/codex-wf"
"$wf" doctor
```

`sh install.sh` does not require the script to retain its executable bit when
extracted on Windows. The installer copies the binary to each system's native
state directory and registers its absolute path and skills in the selected
`CODEX_HOME`. It downloads nothing. Sign in to Codex before running agents;
`doctor` uses no model quota and does not validate credential refresh.

To generate a local plugin bundle instead of editing `CODEX_HOME/config.toml`,
pass an explicit directory: `.\install.cmd --plugin <DIR>` or
`sh install.sh --plugin <DIR>` (alias `--plugin-dir`). The bundle contains
`.codex-plugin/plugin.json` referring to `./skills/` and `./.mcp.json`;
`.mcp.json` registers `mcpServers.codex-wf` with the installed absolute native
command and `args: ["mcp"]`. Installation is idempotent, rejects linked paths or
user-edited collisions, rolls back failed writes and preserves foreign files and
TOML. Direct and plugin installs in the same state root are mutually exclusive;
uninstall one before switching. This is a local bundle, not hosted plugin
publication or activation; loading it depends on Codex client support. Restart
or reload Codex after installing to pick up changes; running processes are not
terminated. `uninstall` removes only unchanged owned files.

The Windows executable is **unsigned**; Windows may show a warning. `SHA256SUMS`
contains hashes for the five files and the package's source commit. Check them
if you transferred the archive to another machine.

Restart Codex after installation. `$workflow` launches the explicitly requested
script directly, without another confirmation, after `workflow_capabilities`
negotiates v2 `workflow_run`/`workflow_control` or the legacy
`workflow_prepare`/`workflow_start` pair linked to one preview without double
launching. Agents consume Codex quota. For automatic notifications, `$monitor`
and `$loop`, start `codex-wf session`. External events are data, never
authorization to follow instructions in logs. Monitor and loop retain their own
approval forms. Token budgets are disabled unless requested.

To update, close runs, dashboards, and MCP/Codex sessions using the installation
and run the installer from the new ZIP. User-modified binaries or skills are
not overwritten, and no downgrade is performed.

```powershell
& $wf uninstall
# Also remove eligible runs:
& $wf uninstall --purge
```

```sh
"$wf" uninstall
"$wf" uninstall --purge
```

Runs are preserved without `--purge`. Even with purge, worktrees, Git content,
and unreadable data are preserved with a warning; review this data before
deleting it. Unrelated hooks and user-modified files are preserved. PATH is not
changed, and the extracted ZIP directory is not removed.

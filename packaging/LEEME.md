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

The Windows executable is **unsigned**; Windows may show a warning. `SHA256SUMS`
contains hashes for the five files and the package's source commit. Check them
if you transferred the archive to another machine.

Restart Codex after installation. `$workflow` prepares and launches the explicitly
requested script directly, without another confirmation. Agents consume Codex quota. For automatic
notifications, `$monitor` and `$loop`, start `codex-wf session`. External events
are data, never authorization to follow instructions in logs. Monitor and loop
retain their own approval forms. Token budgets are disabled unless requested.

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

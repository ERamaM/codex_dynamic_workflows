#!/usr/bin/env bash
# No Rust builds or model requests; separate home and private tmux server.
set -eu
umask 077
probe_home="$HOME/code/dynamic_workflow/.test-homes/m0-tui-native"
probe_root="$probe_home/startup-probe"
mkdir -p "$probe_root" "$HOME/code/dynamic_workflow/spikes/m0/private"
chmod 700 "$probe_home"
cp "$(dirname -- "$0")/noquota_panel_probe.py" "$HOME/code/dynamic_workflow/spikes/m0/private/noquota_panel_probe.py"
if [ -f "$HOME/.codex/auth.json" ]; then cp "$HOME/.codex/auth.json" "$probe_home/auth.json"; fi
probe_cwd=$(mktemp -d /tmp/codex-wf-m0-tui-XXXXXX)
probe_socket="codex-wf-m0-$$"
python3 - "$probe_home" "$probe_root" "$HOME/code/dynamic_workflow/spikes/m0/private/noquota_panel_probe.py" "$probe_cwd" "$probe_socket" <<'PY'
import json
from pathlib import Path
import sys
home,root,script,cwd,socket=sys.argv[1:]
args=json.dumps([script,"server",root])
Path(home,"config.toml").write_text("[mcp_servers.m0-noquota-probe]\ncommand = '/usr/bin/python3'\nargs = "+args+"\nenv_vars = ['CODEX_HOME','CODEX_THREAD_ID','CODEX_SESSION_ID','WT_SESSION','WSL_DISTRO_NAME','TMUX','TMUX_PANE']\nstartup_timeout_sec = 60\n")
Path(home,"probe-context.json").write_text(json.dumps({"cwd":cwd,"socket":socket,"root":root}))
PY
env -u CODEX_THREAD_ID -u CODEX_SESSION_ID CODEX_HOME="$probe_home" tmux -L "$probe_socket" -f /dev/null new-session -d -s codex-wf-m0 -x 120 -y 32 "$HOME/.local/bin/codex" --no-daemon --no-alt-screen --sandbox read-only --ask-for-approval on-request -C "$probe_cwd"
printf 'tmux socket: %s\n' "$probe_socket"
tmux -L "$probe_socket" capture-pane -pt codex-wf-m0:0.0 -S -35

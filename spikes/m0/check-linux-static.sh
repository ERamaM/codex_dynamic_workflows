#!/usr/bin/env bash
set -euo pipefail
. $CODEX_WF_WINDOWS_REPO/spikes/m0/wsl-env.sh
cd "$HOME/code/dynamic_workflow"
export CC="$wf_tool_root/usr/bin/musl-gcc"
unset CFLAGS
export RUSTFLAGS="-C linker=$CC -C target-feature=+crt-static"
cargo build -p m0-probe --release --locked --target x86_64-unknown-linux-musl
ldd "$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/m0-probe" || test "$?" = 1
"$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/m0-probe" --quickjs

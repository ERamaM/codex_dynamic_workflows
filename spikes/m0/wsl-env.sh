# Source this file in WSL after bootstrap-wsl.sh (development only).
wf_tool_root="$HOME/.local/share/codex-wf-toolchain"
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$wf_tool_root/usr/bin:$PATH"
export CC="$wf_tool_root/usr/bin/x86_64-linux-gnu-gcc-13"
export CFLAGS="--sysroot=$wf_tool_root"
export RUSTFLAGS="-C linker=$CC -C link-arg=--sysroot=$wf_tool_root"
export CARGO_TARGET_DIR="$HOME/.cache/codex-wf-target"

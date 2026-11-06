#!/usr/bin/env bash
# Development-only, user-local Ubuntu toolchain. No sudo or system changes.
set -euo pipefail
tool_root="$HOME/.local/share/codex-wf-toolchain"
mkdir -p "$tool_root/debs" "$HOME/.local/bin"
cd "$tool_root/debs"
apt download gcc-13 cpp-13 gcc-13-x86-64-linux-gnu cpp-13-x86-64-linux-gnu libgcc-13-dev libgcc-s1 libc6 libc6-dev libc-dev-bin linux-libc-dev binutils binutils-x86-64-linux-gnu musl musl-dev musl-tools
for package in ./*.deb; do dpkg-deb -x "$package" "$tool_root"; done
# Ubuntu's merged-/usr packages expect these aliases inside their sysroot.
for directory in lib lib64; do
    if [ ! -e "$tool_root/$directory" ]; then ln -s "usr/$directory" "$tool_root/$directory"; fi
done
if [ -d "$tool_root/lib" ] && [ ! -e "$tool_root/lib/x86_64-linux-gnu" ]; then
    ln -s ../usr/lib/x86_64-linux-gnu "$tool_root/lib/x86_64-linux-gnu"
fi
export PATH="$tool_root/usr/bin:$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
if ! command -v rustup >/dev/null; then
    curl --fail --location --proto '=https' --tlsv1.2 https://sh.rustup.rs -o "$tool_root/rustup-init.sh"
    sh "$tool_root/rustup-init.sh" -y --no-modify-path --profile minimal --default-toolchain 1.99.0
fi
rustup component add rustfmt clippy --toolchain 1.99.0
rustup target add x86_64-unknown-linux-musl --toolchain 1.99.0
# Relocate the official musl GCC specs and driver to this user-local prefix.
python3 - "$tool_root" <<'PY'
from pathlib import Path
import sys
root=Path(sys.argv[1])
spec=root/'usr/lib/x86_64-linux-musl/musl-gcc.specs'
text=spec.read_text().replace('/usr/',str(root)+'/usr/')
spec.write_text(text)
driver=root/'usr/bin/musl-gcc'
driver.write_text('#!/bin/sh\nexec "'+str(root)+'/usr/bin/x86_64-linux-gnu-gcc-13" -specs="'+str(spec)+'" "$@"\n')
driver.chmod(0o755)
host=root/'usr/bin/cc'
host.write_text('#!/bin/sh\nexec "'+str(root)+'/usr/bin/x86_64-linux-gnu-gcc-13" --sysroot="'+str(root)+'" "$@"\n')
host.chmod(0o755)
PY
export CC="$tool_root/usr/bin/x86_64-linux-gnu-gcc-13"
export CFLAGS="--sysroot=$tool_root"
export RUSTFLAGS="-C linker=$CC -C link-arg=--sysroot=$tool_root"
rustc --version
"$CC" --version | head -n 1
musl-gcc --version | head -n 1
printf 'int main(void) { return 0; }\n' > "$tool_root/check.c"
"$CC" --sysroot="$tool_root" "$tool_root/check.c" -o "$tool_root/check"
"$tool_root/check"
musl-gcc -static "$tool_root/check.c" -o "$tool_root/check-musl"
"$tool_root/check-musl"
ldd "$tool_root/check-musl" || test "$?" = 1

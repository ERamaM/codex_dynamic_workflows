#!/bin/sh
set -eu
base=$(CDPATH= cd -P -- "$(dirname -- "$0")" && pwd)
case "$(uname -sm)" in
    "Linux x86_64") ;;
    *) printf '%s\n' 'This package requires Linux x86_64 (WSL supported).' >&2; exit 1 ;;
esac
binary="$base/bin/linux-x86_64/codex-wf"
chmod u+x "$binary"
"$binary" install "$@"
"$binary" doctor

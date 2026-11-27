set -eEuo pipefail
trap 'printf "WSL package failed in %s at line %s (exit %s)\n" "${mode:-setup}" "$LINENO" "$?" >&2' ERR
mode=$1
source_repo=$(wslpath -a -u "$2")
case "$3" in /*) linux_repo=$3 ;; *) linux_repo="$HOME/$3" ;; esac
cd -- "$linux_repo"
case "$mode" in sync|build) ;; *) printf "unknown WSL package mode: %s\n" "$mode" >&2; exit 2 ;; esac
test "$(git branch --show-current)" = main
test -z "$(git status --porcelain)"
if [ "$mode" = sync ]; then
    git fetch "$source_repo" main
    git merge --ff-only FETCH_HEAD
    test "$(git rev-parse HEAD)" = "$4"
    exit 0
fi
test "$(git rev-parse HEAD)" = "$4"
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
if [ -n "$5" ]; then . "$5"; fi
windows_binary=$(wslpath -a -u "$6")
windows_provenance=$(wslpath -a -u "$7")
output=$(wslpath -a -u "$8")
mkdir -p -- "${output%/*}/"
cargo xtask package --windows-binary "$windows_binary" --windows-provenance "$windows_provenance" --output "$output"

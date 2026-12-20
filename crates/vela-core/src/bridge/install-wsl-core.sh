set -eu
dir="$HOME/.local/bin"
mkdir -p "$dir"
tmp=$(mktemp "$dir/.vela-wsl.XXXXXX")
trap 'rm -f "$tmp"' EXIT
install -m755 ./vela-wsl "$tmp"
mv -fT -- "$tmp" "$dir/vela-wsl"

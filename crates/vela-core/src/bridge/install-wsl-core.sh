set -eu
name="${1:-vela-wsl}"
case "$name" in
  vela-wsl|vela-wsl-preview) ;;
  *) echo "invalid install target: $name" >&2; exit 2 ;;
esac
dir="$HOME/.local/bin"
mkdir -p "$dir"
tmp=$(mktemp "$dir/.$name.XXXXXX")
trap 'rm -f "$tmp"' EXIT
install -m755 ./vela-wsl "$tmp"
mv -fT -- "$tmp" "$dir/$name"

#!/bin/sh
# Makes the package and its checksum file. make.sh calls this.
#   pack.sh PROGRAM VERSION OUT-FOLDER
set -eu
[ $# -eq 3 ] || { echo "use: $0 PROGRAM VERSION OUT-FOLDER" >&2; exit 2; }
here=$(cd -- "$(dirname -- "$0")" && pwd)
repo=$here/../..
name=sharecrab-$2-linux-x86_64
mkdir -p "$3"
out=$(cd -- "$3" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/$name"
install -m 755 "$1" "$work/$name/sharecrab"
install -m 755 "$here/install.sh" "$work/$name/install.sh"
install -m 644 "$repo/assets/brand/icon.svg" "$work/$name/sharecrab.svg"
install -m 644 "$repo/LICENSE" "$repo/CREDITS.md" "$repo/TRADEMARKS.md" "$work/$name"
# No names, numbers or times of this computer in the file, so that the same
# input gives the same package.
# Two steps: in a pipe, a failure of `tar` would go unseen.
tar -C "$work" --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -cf "$work/package.tar" "$name"
gzip -n9 <"$work/package.tar" >"$out/$name.tar.gz"
(cd "$out" && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
echo "$out/$name.tar.gz"

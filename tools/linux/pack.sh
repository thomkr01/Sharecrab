#!/bin/sh
# Makes the package and its checksum file. make.sh calls this.
#   pack.sh PROGRAM VERSION ICON.svg LICENSE CREDITS.md OUT-FOLDER
set -eu
[ $# -eq 6 ] || { echo "use: $0 PROGRAM VERSION ICON.svg LICENSE CREDITS.md OUT-FOLDER" >&2; exit 2; }
here=$(cd -- "$(dirname -- "$0")" && pwd)
name=sharecrab-$2-linux-x86_64
mkdir -p "$6"
out=$(cd -- "$6" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/$name"
install -m 755 "$1" "$work/$name/sharecrab"
install -m 755 "$here/install.sh" "$work/$name/install.sh"
install -m 644 "$3" "$work/$name/sharecrab.svg"
install -m 644 "$4" "$work/$name/LICENSE"
install -m 644 "$5" "$work/$name/CREDITS.md"
# No names, numbers or times of this computer in the file, so that the same
# input gives the same package.
# Two steps: in a pipe, a failure of `tar` would go unseen.
tar -C "$work" --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -cf "$work/package.tar" "$name"
gzip -n9 <"$work/package.tar" >"$out/$name.tar.gz"
(cd "$out" && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
echo "$out/$name.tar.gz"

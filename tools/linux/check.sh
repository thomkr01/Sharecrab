#!/bin/bash
# check.sh PACKAGE VERSION COMMIT NOTES: is this package the one to upload? It checks the files and
# starts the program, without a network.
set -euo pipefail
[ $# -ge 4 ] || { sed -n '2,3p' "$0" >&2; exit 2; }
. "$(dirname -- "$0")/env.sh"
package=$1; version=$2; commit=$3; notes=$4; name=sharecrab-$version-linux-x86_64
[ "$(basename "$package")" = "$name.tar.gz" ] || stop "its name must be $name.tar.gz"
[[ $commit =~ ^[0-9a-f]{40}$ ]] || stop "the commit must be its full id"
(cd "$(dirname "$package")" && [ "$(sha256sum "$name.tar.gz")" = "$(cat "$name.tar.gz.sha256")" ]) || stop "the checksum file doesn't fit"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT; chmod 755 "$work"
# Only real files and their folder, no links.
[ "$(tar -tzf "$package" | grep -vxF "$name/" | sort | xargs)" = "$(printf "$name/%s\n" CREDITS.md LICENSE TRADEMARKS.md install.sh sharecrab sharecrab.svg | sort | xargs)" ] || stop "it must hold exactly CREDITS.md, LICENSE, TRADEMARKS.md, install.sh, sharecrab and sharecrab.svg"
[ -z "$(tar -tvzf "$package" | grep -v '^[-d]')" ] || stop "a link is in it"
tar -C "$work" -xzf "$package"
# More than this, and something large came in with a library or a picture. If it is worth its size, raise the
# number here in the same commit.
for part in "$work/$name/sharecrab:135" "$package:68"; do
  size=$(stat -c %s "${part%:*}")
  [ $((size / 1000000)) -lt "${part##*:}" ] || stop "${part%:*} has $size bytes, and ${part##*:} MB is the limit"
done
cp -- "$notes" "$work/notes"
docker run --rm -i --network none -v "$work:/w:ro" "$image" python3 -I - "/w/$name/sharecrab" "$version" "$commit" /w/notes <<'P' || exit 1
import re, sys
file, version, commit, notes = sys.argv[1:]
program = open(file, "rb").read(); notes = open(notes, "rb").read()
def need(right, why): right or sys.exit("STOP: " + why)
need(program[:5] == b"\x7fELF\x02" and program[18] == 0x3E, "it holds no Linux program for x86-64")
need(notes and notes in program, "it holds other release notes")
# The notes name commits too, so they are left out where the program's own commit and version are looked for.
program = program.replace(notes, b"")
# (Left over when the notes in the program are longer than the release's.)
need(not re.search(rb"github\.com/thomkr01/sharecrab/(commit|compare)/", program, re.I), "it holds more than these release notes")
need(commit[:7].encode() in program, "it isn't built from " + commit)
need(version.encode() in program, "it isn't version " + version)
need("can't read iPhone photos (HEIC) on Linux".encode() in program, "the HEIC reader is in it")
# (src/ui/home is a folder of the code.)
folder = re.search(rb"(?<!src/ui)/(home|Users|mnt)/[A-Za-z0-9._-]+/", program)
need(not folder, "a folder of a computer is in it: %s" % (folder and folder[0]))
glibc = max(map(int, re.findall(rb"GLIBC_2\.([0-9]+)", program)))
need(glibc <= 35, "it needs glibc 2.%d" % glibc)
print("the same notes, commit %s, needs glibc 2.%d" % (commit[:7], glibc))
P
says=$(docker run --rm --network none -v "$work/$name:/p:ro" "$image" /p/sharecrab --version) || stop "the program doesn't start"
[ "$says" = "Sharecrab $version" ] || stop "the program says: $says"
echo "OK: $says, $(stat -c %s "$package") bytes"
echo "SHA256 $(cut -c1-64 "$package.sha256")"

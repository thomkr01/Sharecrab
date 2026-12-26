#!/bin/bash
# make.sh VERSION COMMIT NOTES OUT-FOLDER
# Builds the Linux package of a release and its .sha256 from the commit, and checks both. Uploads
# nothing. VERSION has no v (0.5.0). NOTES is the file with the finished release notes, the same as
# the Windows setup gets.
set -euo pipefail
[ $# -eq 4 ] || { sed -n '2,5p' "$0" >&2; exit 2; }
. "$(dirname -- "$0")/env.sh"
version=$1; notes_file=$3; mkdir -p "$4"; out=$(cd "$4" && pwd)
# (The x keeps the line ends at the end of the file.)
notes=$(cat "$notes_file"; echo x); notes=${notes%x}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || stop "the version looks like 0.5.0, without a v"
[ -n "$notes" ] || stop "the notes are empty"
commit=$(git -C "$repo" rev-parse HEAD)
[ "$commit" = "$(git -C "$repo" rev-parse "$2^{commit}")" ] || stop "the folder is at $commit, not at $2"
[ -z "$(git -C "$repo" status --porcelain)" ] || stop "the folder has changes that are in no commit"

fetch
# No --features: H.264 is on, H.265 and "heic" are off.
switches=$(offline tree --locked --target x86_64-unknown-linux-gnu -e normal --prefix none -f '{p} [{f}]' | sort -u)
grep -q '^nanocodec .*\[.*h264' <<<"$switches" || stop "the H.264 encoder is off"
! grep -q '^nanocodec .*\[.*hevc' <<<"$switches" || stop "H.265 is on"
! grep -q '^heifer-hevc-dec' <<<"$switches" || stop "the HEIC reader is on"

export SHARECRAB_VERSION=$version SHARECRAB_NOTES=$notes SHARECRAB_REPO=thomkr01/Sharecrab
log=$(mktemp); trap 'rm -f "$log"' EXIT
offline build --release --locked --bin sharecrab 2>&1 | tee "$log"
! grep -q '^warning' "$log" || stop "the build has warnings"

bash "$tools/pack.sh" "$target/release/sharecrab" "$version" "$repo/assets/brand/icon.svg" "$repo/LICENSE" "$repo/CREDITS.md" "$out"
bash "$tools/check.sh" "$out/sharecrab-$version-linux-x86_64.tar.gz" "$version" "$commit" "$notes_file"

#!/bin/bash
# cargo.sh ARGUMENTS: runs cargo on this code in the build image, for example
#   bash tools/linux/cargo.sh build --release --locked --bin sharecrab
set -euo pipefail
[ $# -gt 0 ] || { sed -n '2,3p' "$0" >&2; exit 2; }
. "$(dirname -- "$0")/env.sh"
fetch
offline "$@"

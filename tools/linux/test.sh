#!/bin/bash
# test.sh: all tests, with and without the H.264 encoder. A warning is a failure.
set -euo pipefail
. "$(dirname -- "$0")/env.sh"
fetch
log=$(mktemp); trap 'rm -f "$log"' EXIT
failed=()
run() {
  echo "=== cargo $*"
  offline "$@" 2>&1 | tee "$log" || failed+=("cargo $*")
  ! grep -q '^warning' "$log" || failed+=("warnings in: cargo $*")
}
# (The programs without the tests first: code that only tests use is a warning there.)
run check --locked
run check --locked --no-default-features
# (The Windows setup is left out: it builds only with a finished Windows program.)
run test --locked --workspace --exclude sharecrab-setup --no-fail-fast
run test --locked --no-default-features --no-fail-fast
[ ${#failed[@]} -eq 0 ] || { printf 'STOP: %s\n' "${failed[@]}" >&2; exit 1; }
echo "OK: all tests passed, no warnings"

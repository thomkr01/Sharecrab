#!/bin/bash
# test.sh [h264|webm]: the tests, with and without the H.264 encoder, or one of the two. A warning is a failure.
# .github/tests/run.py builds and tests, here and on GitHub.
set -euo pipefail
. "$(dirname -- "$0")/env.sh"
kinds=(h264 webm)
[ $# -eq 0 ] || kinds=("$@")
fetch
# On GitHub, the list of left-out tests goes on the page of the run.
summary=()
[ -z "${GITHUB_STEP_SUMMARY:-}" ] || summary=(-v "$GITHUB_STEP_SUMMARY:/summary" -e GITHUB_STEP_SUMMARY=/summary)
for kind in "${kinds[@]}"; do
  in_image --network none -e CARGO_NET_OFFLINE=true -e PYTHONUTF8=1 "${summary[@]}" -- python3 .github/tests/run.py "$kind"
done

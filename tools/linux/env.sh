# Read by the other scripts here: the image, the folders that are kept, and how to run in the image.
#
# Settings, all optional:
#   SHARECRAB_CACHE        where the libraries are kept (~/.cache/sharecrab-build)
#   SHARECRAB_BUILD_FLAGS  more flags for "docker build"
#   SHARECRAB_FETCH_FLAGS  more flags for the "docker run" that downloads the libraries
#                          (for a proxy or a local copy of a library; the builds have no network)

tools=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$tools/../.." && pwd)
stop() { echo "STOP: $*" >&2; exit 1; }

rust=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$repo/rust-toolchain.toml")
[ -n "$rust" ] || stop "rust-toolchain.toml names no version"
image=sharecrab-build:rust-$rust
docker build -q ${SHARECRAB_BUILD_FLAGS:-} -t "$image" --build-arg RUST="$rust" "$tools" >/dev/null || stop "the image can't be built"

# The build folder is in the copy of the repository: in the image every copy is at /build, and one
# folder for two of them would hand out the wrong programs.
cache=${SHARECRAB_CACHE:-$HOME/.cache/sharecrab-build}
target=$repo/target/linux
mkdir -p "$cache/cargo" "$target"
# Not as root, so that tests of file permissions mean something.
user=$(id -u):$(id -g)
if [ "$(id -u)" = 0 ]; then user=1001:1001; chown -R $user "$cache/cargo" "$target"; fi
# In a linked worktree, git keeps the commits outside the folder.
git_dir=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir) || stop "$repo is not a git repository"

# in_image [docker flags] -- command: runs it in the image, on the code, which it can't change.
in_image() {
  local flags=()
  while [ "$1" != -- ]; do flags+=("$1"); shift; done
  shift
  docker run --rm --user "$user" --tmpfs /tmp:exec,mode=1777 --tmpfs /home/build:mode=1777 -e HOME=/home/build \
    -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/target -e SHARECRAB_VERSION -e SHARECRAB_NOTES -e SHARECRAB_REPO \
    -v "$cache/cargo:/cargo" -v "$target:/target" -v "$repo:/build:ro" -v "$git_dir:$git_dir:ro" -w /build \
    "${flags[@]}" "$image" "$@"
}

# Downloads what Cargo.lock names. Everything after this works without a network.
fetch() { in_image ${SHARECRAB_FETCH_FLAGS:-} -- cargo fetch --locked || stop "the libraries can't be downloaded"; }
offline() { in_image --network none -e CARGO_NET_OFFLINE=true -- cargo "$@"; }

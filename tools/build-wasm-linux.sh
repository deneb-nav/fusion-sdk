#!/usr/bin/env bash
# Linux/amd64 reproducible build of the fusion_agent wasm inside a pinned Docker image.
# This is the pilot's reference hash: build the final main commit, compare with an independent build.
# usage: EXPECTED_NETWORK=<name> RPC_BASE=https://<minter-node> tools/build-wasm-linux.sh [--features icp-mainnet]
# Builds HEAD (git archive, so local files cannot leak in) twice, from two different directories
# (on the host and in the container), and fails unless both hashes are equal. Output: $OUT_DIR (default out)/fusion_agent-linux-amd64.wasm
set -euo pipefail
cd "$(dirname "$0")/.."

# Index digest of docker.io/library/rust:1.100.1-bookworm, read from the Docker Hub registry API
# (Docker-Content-Digest) on 2026-12-10. Bump together with rust-toolchain.toml.
RUST_VERSION=1.100.1
RUST_IMAGE="docker.io/library/rust:${RUST_VERSION}-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85"

usage() { echo "usage: EXPECTED_NETWORK=<name> RPC_BASE=https://<node> $0 [--features icp-mainnet]" >&2; exit 2; }
: "${EXPECTED_NETWORK:?EXPECTED_NETWORK must be set (no default)}"
: "${RPC_BASE:?RPC_BASE must be set (no default): https URL of the Minter node}"
case "$RPC_BASE" in https://?*) ;; *) echo "RPC_BASE must be an https:// URL" >&2; exit 2 ;; esac

features=()
case "$#:${1:-}:${2:-}" in
  0::) ;;
  2:--features:icp-mainnet) features=(--features icp-mainnet) ;;
  *) usage ;;
esac

channel=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)
[ "$channel" = "$RUST_VERSION" ] || { echo "rust-toolchain.toml says $channel, script pins $RUST_VERSION: update RUST_IMAGE" >&2; exit 2; }

sha256_of() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

commit=$(git rev-parse HEAD)
[ -z "$(git status --porcelain --untracked-files=no)" ] || echo "warning: working tree has uncommitted changes; only HEAD $commit is built" >&2

work=$(mktemp -d); work=$(cd "$work" && pwd -P)
trap 'rm -rf "$work"' EXIT

# crates are fetched first; the build itself runs offline
# called directly, not in $(...), so set -e covers every step
build() {
  local name=$1 dir="$work/$1"
  mkdir "$dir"; git archive HEAD | tar -x -C "$dir"
  docker run --rm --platform linux/amd64 \
    -e EXPECTED_NETWORK -e RPC_BASE -e "HOST_UID=$(id -u)" -e "HOST_GID=$(id -g)" \
    -v "$dir:/src/$name" -w "/src/$name" "$RUST_IMAGE" sh -euc '
      rustc -V | grep -q " '"$RUST_VERSION"' " || { echo "image has the wrong rustc" >&2; exit 1; }
      rustup target add wasm32-unknown-unknown
      cargo fetch --locked
      export CARGO_NET_OFFLINE=true
      rc=0; tools/build-wasm.sh "$@" || rc=$?
      chown -R "$HOST_UID:$HOST_GID" .
      exit $rc
    ' sh ${features[@]+"${features[@]}"} | tee "$work/$name.log" >&2
}
# build-wasm.sh prints "<sha256>  <path>" last
hash_of() { awk 'NF==2 && $2 ~ /fusion_agent\.wasm$/ {h=$1} END {print h}' "$work/$1.log"; }

build a
build b
h1=$(hash_of a)
h2=$(hash_of b)

for h in "$h1" "$h2"; do
  [[ $h =~ ^[0-9a-f]{64}$ ]] || { echo "not a sha256: '$h'" >&2; exit 1; }
done
[ "$h1" = "$h2" ] || { echo "builds differ: $h1 vs $h2" >&2; exit 1; }

wasm="$work/a/target/wasm32-unknown-unknown/release/fusion_agent.wasm"
actual=$(sha256_of "$wasm")
[ "$actual" = "$h1" ] || { echo "sha256 of the output file ($actual) differs from the reported hash ($h1)" >&2; exit 1; }

out_dir=${OUT_DIR:-out}
mkdir -p "$out_dir"
cp "$wasm" "$out_dir/fusion_agent-linux-amd64.wasm"
echo "commit  $commit"
echo "network $EXPECTED_NETWORK  rpc_base $RPC_BASE  features ${features[*]:-none}"
echo "sha256  $h1  $out_dir/fusion_agent-linux-amd64.wasm"

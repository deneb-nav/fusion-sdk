#!/usr/bin/env bash
# Reproducible release build of the fusion_agent wasm.
# Local paths (checkout dir, cargo home, rustup home) are remapped to fixed prefixes, so the
# hash does not depend on where the repo or the toolchain lives. Toolchain: rust-toolchain.toml.
# usage: EXPECTED_NETWORK=<name> RPC_BASE=https://<minter-node> tools/build-wasm.sh [extra cargo args, e.g. --features icp-mainnet]
set -euo pipefail
cd "$(dirname "$0")/.."
: "${EXPECTED_NETWORK:?EXPECTED_NETWORK must be set (no default)}"
: "${RPC_BASE:?RPC_BASE must be set (no default): https URL of the Minter node}"
CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME_DIR="${RUSTUP_HOME:-$HOME/.rustup}"
export RUSTFLAGS="--remap-path-prefix=$PWD=/fusion-sdk --remap-path-prefix=$CARGO_HOME_DIR=/cargo --remap-path-prefix=$RUSTUP_HOME_DIR=/rustup"
export SOURCE_DATE_EPOCH=0
cargo build -p fusion_agent --target wasm32-unknown-unknown --release --locked "$@"
out="${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/fusion_agent.wasm"
sha256sum "$out"

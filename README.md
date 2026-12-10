# Deneb Fusion SDK

An ICP canister that owns a native Minter address through threshold ECDSA (secp256k1) and signs **ordinary Minter transactions**, but only those that pass the owner's policy: per-coin limits including gas, payout allowlist, owner-pinned swap price floors, budgets, and a stop switch. Fusion adds programmability. It is not faster than Minter, not a bridge, and not a new token.

Status: **v0.1**. Tested on a test network only (`minter-deneb-testnet-1`). No external audit.

Documentation (Russian): [`docs/`](docs/README.md). Start with [quickstart](docs/quickstart.md), then [api](docs/api.md) and [security](docs/security.md). There is one glossary: [`docs/glossary.md`](docs/glossary.md).

## Layout (DDD)

| Path | Bounded context | IO |
|---|---|---|
| `crates/minter-tx` | Minter transaction codec (shared kernel: `Address`, `CoinId`, `Pip`) | none |
| `crates/fusion-policy` | What may be signed: `Policy::authorize` → `Authorization`; `Rules`, `VendorPolicy`, `Schedule`, `validate_config` | none |
| `crates/fusion-access` | Who may do what: `Role`, `Action`, owner + pause-only `Pauser` | none |
| `crates/fusion-ops` | Intent journal, node-response ACL, payments, invoices, scheduled runs, cycles budget | none |
| `crates/fusion-signing` | `sign_authorized(signer, Authorization, TxEnvelope)`, the only public way to sign | via port |
| `canisters/fusion_agent` | Thin ICP adapter: tECDSA, HTTPS outcalls, timer, typed Candid interface | yes |

The domain crates have no IC dependency. Candid derives sit behind an optional `candid` feature, and the canister's `.did` is generated from the same types.

## Build and test

`EXPECTED_NETWORK` and `RPC_BASE` are required build parameters with no default. The crate does not compile if either is unset or invalid. `EXPECTED_NETWORK` is the `/status.network` name the canister will sign for. `RPC_BASE` is a Minter node for that network that you trust: `https://<host>`, no query, no trailing slash (http is refused). The node must serve `/status` and `/transactions?query=`; otherwise incoming-transfer scanning does not work. For the Minter mainnet use `EXPECTED_NETWORK=minter-mainnet-5` and set `RPC_BASE` to the address of any Minter node with HTTPS. A build:

```bash
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> cargo test --workspace --features fusion-signing/local-signer
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> cargo build -p fusion_agent --target wasm32-unknown-unknown --release --locked
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> UPDATE_DID=1 cargo test -p fusion_agent candid_interface   # regenerate fusion_agent.did after interface changes
```

`--features icp-mainnet` is about ICP HTTP outcall pricing (v2), not about which Minter network is signed for. Use it when the canister itself runs on ICP mainnet.

`candid_interface_is_up_to_date` fails when `canisters/fusion_agent/fusion_agent.did` drifts from the Rust types.

For a mainnet Minter build: first read the node's live `/status.network`, then pass that exact name as `EXPECTED_NETWORK`. Do not assume a name from a unit test or from an older status. Use a node you operate or trust: the canister signs only what that node's answers allow.

## Pre-flight before a mainnet pilot

Read-only check of a deployed canister against a plan file: [docs/ops/mainnet-preflight.md](docs/ops/mainnet-preflight.md) (`fusion-preflight` CLI, `tools/preflight-collect.sh`, template `docs/ops/mainnet-pilot.expected.template.json`). A green pre-flight is a check, not an approval to go live.

## Reproducible wasm build

The toolchain is pinned in `rust-toolchain.toml` (`1.100.1`). `tools/build-wasm.sh` remaps the checkout dir, `CARGO_HOME` and `RUSTUP_HOME` to fixed prefixes (`--remap-path-prefix`), so the wasm carries no local paths and its hash does not depend on where the repo lives. (`trim-paths` is not stable in cargo 1.100.1.)

Command (canister on ICP mainnet, signing for your chosen Minter network):

```bash
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> tools/build-wasm.sh --features icp-mainnet
```

Output: `target/wasm32-unknown-unknown/release/fusion_agent.wasm`

The wasm hash depends on the commit, the toolchain, `EXPECTED_NETWORK` and `RPC_BASE`, so no hash is published here. To get the hash for your parameters, build twice from clean clones (different directories, ideally different `CARGO_HOME`) with `tools/build-wasm.sh` and compare:

```bash
sha256sum target/wasm32-unknown-unknown/release/fusion_agent.wasm
```

The two sums must match. The deployed wasm is checked against a fresh Linux build of the same commit with the same parameters.

## Safety rules for contributors

- Never send mainnet Minter funds to a canister address. Testnet and mainnet share chain id 1 and the address.
- A canister on a local replica still reaches the Minter node set in `RPC_BASE`. Do not run the timer or sign locally against a funded address.
- Keep keys, identities and seed phrases out of the repository.
- The controller of an ICP canister can replace its wasm. Treat controller access as the ability to change the code that holds the address.

## Known dependency notes

- `k256 0.13.4` pulls `crypto-bigint 0.5.5` (RUSTSEC-2026-0387, timing leaks in "constant-time" ops). The canister holds no secret scalar (tECDSA; `k256` only verifies and recovers public data); only the test-only `local-signer` is affected. Update when a stable `k256` on `crypto-bigint ≥ 0.7.6` ships. `paste` (RUSTSEC-2024-0436, unmaintained) comes in as a proc-macro through `candid`.
- `ref-go/` is a reference tool only, not shipped. It uses the old `go-ethereum v1.10.17` (known CVEs, LGPL). Do not reuse it in production code.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

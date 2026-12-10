# Design note: HTTPS outcalls and idempotent broadcast (stage 1, not implemented)

## Problem
An ICP HTTPS outcall is executed by **every replica** of the subnet (13+ nodes).
So one `send_transaction` from the canister = N identical POSTs to the Minter RPC.
Responses must also be identical across replicas or consensus on the response fails.

## Why it is safe for Minter if done this way
1. **Sign once, broadcast bytes.** Signing (`sign_with_ecdsa`) happens in a normal
   update call *before* the outcall. The canister stores the signed bytes in an
   intent journal: `Intent { id, nonce, tx_hash, signed_tx, status }`.
   Every replica then POSTs the **same** bytes. Minter dedupes by tx hash: the first
   copy enters the mempool, the rest get "tx already exists" — no double spend
   (same nonce + same signature = same tx).
2. **Transform function.** The outcall's `transform` strips everything
   non-deterministic (headers, timestamps, node id, error wording) and reduces the
   body to a canonical result: `Accepted(tx_hash)` | `AlreadyKnown(tx_hash)` |
   `Rejected(code)` | `Unknown`. "already exists in mempool / already in block" is
   mapped to the same value as success, so replicas agree.
3. **Nonce discipline.** One in-flight operation per address. A new tx with a new
   nonce is never created while the previous intent is `Submitted`/`Unknown`; first
   reconcile via `GET /transaction/{hash}` and `GET /address/{addr}` (nonce).
   Timeout ≠ failure: status goes to `Unknown` and is reconciled, never auto-resent
   with a fresh nonce.
4. **Re-broadcast = same bytes.** Retrying after a timeout re-sends the stored
   `signed_tx` (same hash), which is idempotent by construction.

## Trust and limits
* A single RPC node can lie (fake "accepted", wrong nonce/balance). For PoC a single
  trusted testnet node is acceptable; later: ≥2–3 independent nodes, compare canonical
  results, treat disagreement as `Unknown`.
* Outcall cost grows with `max_response_bytes` and subnet size → always set a small
  `max_response_bytes` (a few KB) and request only needed fields.
* Requires IPv6 or the IPv4 proxy support on the RPC side — to verify against the
  Minter testnet node in stage 2.

## Status of each operation (shared glossary)
`Prepared → Signing → Submitted → Confirmed | Failed | Unknown`; open (not final): `Rejected`, `Superseded`, `Failed`; final: `Confirmed`, `Dropped` (see `docs/architecture.md`).

#!/usr/bin/env bash
# Collect the inputs of `fusion-preflight`. READ-ONLY: it signs nothing, sends no Minter
# transaction, changes no canister. It runs exactly these commands:
#   dfx canister --network ic call <id> get_preflight_observed --query   (Owner or Pauser identity)
#   dfx canister --network ic info <id>                                  (controllers, module hash)
#   dfx canister --network ic call <id> get_minter_address               (public)
#   curl GET $NODE_URL/status, $NODE_URL/address/<Mx...> and $NODE_URL/estimate_tx_commission/<draft>
#
# usage: CANISTER=<canister id> NODE_URL=<https base of the Minter node> [DFX_IDENTITY=<name>] \
#          tools/preflight-collect.sh <outdir>
# NODE_URL must equal the RPC_BASE the canister was built with (its observed build.rpc_base): the checks
# describe that node, so the script fails when they differ.
# writes <outdir>/observed.txt and <outdir>/external.json; then:
#   fusion-preflight --expected plan.json --observed <outdir>/observed.txt --external <outdir>/external.json
# tools/preflight-collect.sh --send-fee-draft <bytes> prints the fee draft only (no network).
set -euo pipefail

# RLP string/list header: offset 0x80 (string) or 0xc0 (list), body length in bytes (≤ 65535)
rlp_header() {
  if [ "$2" -le 55 ]; then printf '%02x' $(($1 + $2))
  elif [ "$2" -le 255 ]; then printf '%02x%02x' $(($1 + 56)) "$2"
  else printf '%02x%04x' $(($1 + 57)) "$2"; fi
}
# BIP Send as the canister signs it (gas price 1) with an <n>-byte payload and empty signature
# data (the wallet's unsigned estimate form); pinned against minter-tx by a fusion-preflight test
send_fee_draft() {
  local item body
  item=$(printf "%${1}s" "" | sed 's/ /78/g')
  # one byte below 0x80 is its own RLP encoding
  [ "$1" -eq 1 ] || item="$(rlp_header 128 "$1")$item"
  body="010101800198d78094$(printf '%040d' 0)01${item}800180"
  printf '%s%s' "$(rlp_header 192 $((${#body} / 2)))" "$body"
}
if [ "${1:-}" = "--send-fee-draft" ]; then
  [[ "${2:-}" =~ ^[0-9]+$ ]] && [ "$2" -le 1024 ] || { echo "--send-fee-draft takes 0..1024" >&2; exit 2; }
  send_fee_draft "$2"; exit 0
fi

OUT="${1:?usage: tools/preflight-collect.sh <outdir>}"
: "${CANISTER:?CANISTER (canister id) is required}"
: "${NODE_URL:?NODE_URL (https base URL of the Minter node) is required}"
case "$NODE_URL" in https://*) ;; *) echo "NODE_URL must be https://..." >&2; exit 2 ;; esac
NODE_URL="${NODE_URL%/}"
IDENT=()
[ -n "${DFX_IDENTITY:-}" ] && IDENT=(--identity "$DFX_IDENTITY")

TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT

dfx canister --network ic "${IDENT[@]}" call "$CANISTER" get_preflight_observed --query > "$TMP/observed.txt"
grep -q 'Ok = ' "$TMP/observed.txt" || { echo "get_preflight_observed did not return Ok (wrong identity? it is Owner or Pauser only)" >&2; exit 3; }
# the fee is measured at the payload cap: the longest Send the canister signs
CAP=$(sed -n 's/.*max_payload_bytes = \([0-9_]*\) : nat32.*/\1/p' "$TMP/observed.txt" | tr -d _)
[[ "$CAP" =~ ^[0-9]+$ ]] && [ "$CAP" -le 1024 ] || { echo "observed policy has no max_payload_bytes in 0..1024" >&2; exit 3; }

# a fee or nonce read from another node than the canister uses proves nothing about the canister
BUILT=$(sed -n 's/.*rpc_base = "\([^"]*\)".*/\1/p' "$TMP/observed.txt" | head -1)
[ -n "$BUILT" ] || { echo "observed build has no rpc_base" >&2; exit 3; }
[ "$BUILT" = "$NODE_URL" ] || { echo "NODE_URL ($NODE_URL) differs from the canister's rpc_base ($BUILT)" >&2; exit 3; }

INFO=$(dfx canister --network ic "${IDENT[@]}" info "$CANISTER")
HASH=$(printf '%s\n' "$INFO" | sed -n 's/^Module hash: *//p' | sed 's/^0x//')
CONTROLLERS=$(printf '%s\n' "$INFO" | sed -n 's/^Controllers: *//p')
[ -n "$HASH" ] || { echo "no module hash in 'dfx canister info' (is the canister installed?)" >&2; exit 3; }

ADDR=$(dfx canister --network ic "${IDENT[@]}" call "$CANISTER" get_minter_address | grep -o 'Mx[0-9a-fA-F]\{40\}' | head -1)
[ -n "$ADDR" ] || { echo "no Mx address from get_minter_address" >&2; exit 3; }

STATUS=$(curl -fsS "$NODE_URL/status")
NETWORK=$(printf '%s' "$STATUS" | jq -er '.network | select(type=="string" and length>0)') || { echo "/status has no network" >&2; exit 3; }
# a missing or non-boolean catching_up counts as catching up (fail closed)
CATCHING=$(printf '%s' "$STATUS" | jq -r 'if (.catching_up|type)=="boolean" then .catching_up else true end')

AINFO=$(curl -fsS "$NODE_URL/address/$ADDR")
TXC=$(printf '%s' "$AINFO" | jq -er '.transaction_count | tostring | select(test("^[0-9]+$"))') || { echo "address info has no transaction_count" >&2; exit 3; }
BAL=$(printf '%s' "$AINFO" | jq -r '[.balance[]? | select((.coin.id|tostring)=="0") | .value] | first // "0"')

FEE=$(curl -fsS "$NODE_URL/estimate_tx_commission/0x$(send_fee_draft "$CAP")" | jq -er '.commission | tostring | select(test("^[0-9]+$"))') \
  || { echo "estimate_tx_commission has no numeric commission" >&2; exit 3; }

jq -n --arg net "$NETWORK" --argjson cu "$CATCHING" --arg hash "$HASH" --arg ctl "$CONTROLLERS" \
      --arg addr "$ADDR" --argjson txc "$TXC" --arg bal "$BAL" --arg fee "$FEE" --argjson cap "$CAP" \
  '{live_network:$net, live_catching_up:$cu, module_hash:$hash, controllers:($ctl|split(" ")|map(select(length>0))),
    agent_address:$addr, transaction_count:$txc, balance_pip:$bal, send_fee_pip:$fee, send_fee_payload_bytes:$cap}' > "$TMP/external.json"

mkdir -p "$OUT"
cp "$TMP/observed.txt" "$OUT/observed.txt"
cp "$TMP/external.json" "$OUT/external.json"
echo "wrote $OUT/observed.txt and $OUT/external.json (read-only collection)"

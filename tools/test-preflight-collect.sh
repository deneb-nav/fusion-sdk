#!/usr/bin/env bash
# Test of tools/preflight-collect.sh with shimmed `dfx` and `curl` (no network, no canister).
# Asserts: the files it writes, that it fails closed, and that it only runs read-only commands.
set -uo pipefail
cd "$(dirname "$0")/.."
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir "$T/bin"; LOG="$T/calls.log"; : > "$LOG"
HASH=79b1e4faa341306efe8fbeab4881fc5169720461f7f5de1590a37e183097f7e3
ADDR=Mxabababababababababababababababababababab
DRAFT32=$(tools/preflight-collect.sh --send-fee-draft 32)

cat > "$T/bin/dfx" <<SH
#!/usr/bin/env bash
echo "dfx \$*" >> "$LOG"
case "\$*" in
  *"canister"*"info"*) printf 'Controllers: aaaaa-aa bbbbb-bb\nModule hash: 0x$HASH\n' ;;
  *"get_preflight_observed"*) if [ -n "\${FAKE_OBSERVED:-}" ]; then echo "\$FAKE_OBSERVED"; else echo '(variant { Ok = record { build = record { rpc_base = "https://node.example" }; policy = record { max_payload_bytes = 32 : nat32 } } })'; fi ;;
  *"get_minter_address"*) echo '(variant { Ok = "$ADDR" })' ;;
  *) echo "UNEXPECTED dfx call: \$*" >&2; exit 99 ;;
esac
SH
cat > "$T/bin/curl" <<SH
#!/usr/bin/env bash
echo "curl \$*" >> "$LOG"
case "\$*" in
  *"/status"*) echo "\${FAKE_STATUS:-{\"network\":\"minter-mainnet-6\",\"catching_up\":false,\"version\":\"1\"}}" ;;
  *"/address/$ADDR"*) echo '{"balance":[{"coin":{"id":"0","symbol":"BIP"},"value":"1000000000000000000000"}],"transaction_count":"2"}' ;;
  *"/estimate_tx_commission/0x$DRAFT32") echo "\${FAKE_FEE:-{\"commission\":\"1240000000000000000\",\"base_price\":\"1\"}}" ;;
  *) echo "UNEXPECTED curl: \$*" >&2; exit 98 ;;
esac
SH
chmod +x "$T/bin/"*
export PATH="$T/bin:$PATH"
fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }

OUT="$T/out"
CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example tools/preflight-collect.sh "$OUT" >/dev/null 2>"$T/err"
[ $? -eq 0 ] && ok "collector exits 0" || { bad "collector exits 0"; cat "$T/err"; }
grep -q 'Ok = record' "$OUT/observed.txt" && ok "observed.txt is the canister's Candid text" || bad "observed.txt"
check() { [ "$(jq -r "$1" "$OUT/external.json")" = "$2" ] && ok "external.json $1" || bad "external.json $1 (got $(jq -r "$1" "$OUT/external.json"))"; }
check .live_network minter-mainnet-6
check .live_catching_up false
check .module_hash "$HASH"
check '.controllers | join(",")' "aaaaa-aa,bbbbb-bb"
check .agent_address "$ADDR"
check .transaction_count 2
check .balance_pip 1000000000000000000000
check .send_fee_pip 1240000000000000000
check .send_fee_payload_bytes 32
grep -q "estimate_tx_commission/0x$DRAFT32\$" "$LOG" && ok "fee draft carries the 32-byte payload cap" || bad "fee draft is not at the cap"

# read-only: every dfx call is info / get_preflight_observed --query / get_minter_address; curl only GET
if grep -E '^dfx' "$LOG" | grep -Ev 'canister .*info|get_preflight_observed|get_minter_address'; then bad "only read-only dfx calls"; else ok "only read-only dfx calls"; fi
if grep -E '^curl' "$LOG" | grep -E -- '-X|--data|-d ' ; then bad "curl is GET only"; else ok "curl is GET only"; fi
grep -q -- '--network ic' "$LOG" && ok "uses the ic network explicitly" || bad "uses the ic network explicitly"

# fails closed: a node that does not answer /status, a missing variable
FAKE_STATUS='not json' CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example tools/preflight-collect.sh "$T/out2" >/dev/null 2>&1 && bad "bad /status must fail" || ok "bad /status must fail"
[ ! -e "$T/out2/external.json" ] && ok "no external.json after a failure" || bad "no external.json after a failure"
FAKE_FEE='{"code":1,"message":"bad tx"}' CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example tools/preflight-collect.sh "$T/out5" >/dev/null 2>&1 && bad "no commission must fail" || ok "no commission must fail"
FAKE_FEE='{"commission":"1.5"}' CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example tools/preflight-collect.sh "$T/out6" >/dev/null 2>&1 && bad "non-integer commission must fail" || ok "non-integer commission must fail"
FAKE_OBSERVED='(variant { Ok = record { build = record { rpc_base = "https://node.example" }; x = 1 : nat } })' CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example tools/preflight-collect.sh "$T/out7" >/dev/null 2>&1 && bad "no payload cap must fail" || ok "no payload cap must fail"
FAKE_OBSERVED='(variant { Ok = record { build = record { rpc_base = "https://node.example" }; max_payload_bytes = 1_025 : nat32 } })' CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example tools/preflight-collect.sh "$T/out8" >/dev/null 2>&1 && bad "cap above 1024 must fail" || ok "cap above 1024 must fail"
CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://other.example tools/preflight-collect.sh "$T/out9" >/dev/null 2>"$T/err9" && bad "NODE_URL different from the canister's rpc_base must fail" || { grep -q "differs from the canister's rpc_base" "$T/err9" && ok "NODE_URL different from the canister's rpc_base must fail" || bad "mismatch fails for the wrong reason"; }
CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example/ tools/preflight-collect.sh "$T/out10" >/dev/null 2>&1 && ok "trailing slash in NODE_URL is the same node" || bad "trailing slash in NODE_URL is the same node"
FAKE_OBSERVED='(variant { Ok = record { policy = record { max_payload_bytes = 32 : nat32 } } })' CANISTER=rrkah-fqaaa-aaaaa-aaaaq-cai NODE_URL=https://node.example tools/preflight-collect.sh "$T/out11" >/dev/null 2>&1 && bad "no rpc_base in the observed build must fail" || ok "no rpc_base in the observed build must fail"
tools/preflight-collect.sh "$T/out3" >/dev/null 2>&1 && bad "missing CANISTER must fail" || ok "missing CANISTER must fail"
CANISTER=x NODE_URL=http://insecure.example tools/preflight-collect.sh "$T/out4" >/dev/null 2>&1 && bad "http node must fail" || ok "http node must fail"
exit $fail

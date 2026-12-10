#!/usr/bin/env bash
# Test of tools/build-wasm-linux.sh with a shimmed `docker` (no Docker, no network, no real build).
set -uo pipefail
cd "$(dirname "$0")/.."
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir "$T/bin"; LOG="$T/calls.log"; : > "$LOG"

# The shim plays the container: writes a fake wasm into the mounted dir and prints what build-wasm.sh prints.
cat > "$T/bin/docker" <<SH
#!/usr/bin/env bash
echo "docker \$*" >> "$LOG"
src=""; prev=""
for a in "\$@"; do [ "\$prev" = "-v" ] && src=\${a%%:*}; prev=\$a; done
dir=\$src/target/wasm32-unknown-unknown/release; mkdir -p "\$dir"
body="wasm-\${FAKE_BODY:-1}"
[ -n "\${FAKE_DIVERGE:-}" ] && [ "\${src##*/}" = b ] && body="\$body-other"
printf '%s' "\$body" > "\$dir/fusion_agent.wasm"
h=\$(printf '%s' "\$body" | shasum -a 256 | cut -d' ' -f1)
[ -n "\${FAKE_SHORT:-}" ] && h=\${h:0:40}
[ -n "\${FAKE_LIE:-}" ] && h=\$(printf '%s' lie | shasum -a 256 | cut -d' ' -f1)
echo "   Compiling fusion_agent"
echo "\$h  target/wasm32-unknown-unknown/release/fusion_agent.wasm"
[ -z "\${FAKE_FAIL:-}" ]
SH
chmod +x "$T/bin/docker"
export PATH="$T/bin:$PATH" OUT_DIR="$T/out"
fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }
run() { : > "$LOG"; "$@" >"$T/out.txt" 2>"$T/err.txt"; echo $?; }
good() { EXPECTED_NETWORK=minter-mainnet-5 RPC_BASE=https://node.example tools/build-wasm-linux.sh "$@"; }

[ "$(run good --features icp-mainnet)" = 0 ] && ok "happy path exits 0" || { bad "happy path exits 0"; cat "$T/err.txt"; }
want=$(printf '%s' wasm-1 | shasum -a 256 | cut -d' ' -f1)
grep -q "sha256  $want" "$T/out.txt" && ok "prints the hash" || bad "prints the hash"
grep -q "commit  $(git rev-parse HEAD)" "$T/out.txt" && ok "prints the commit" || bad "prints the commit"
[ "$(cat "$T/out/fusion_agent-linux-amd64.wasm")" = wasm-1 ] && ok "copies the wasm" || bad "copies the wasm"
[ "$(grep -c '^docker run' "$LOG")" = 2 ] && ok "two builds" || bad "two builds"
grep -q -- "--platform linux/amd64" "$LOG" && ok "platform pinned" || bad "platform pinned"
grep -q "rust:1.100.1-bookworm@sha256:[0-9a-f]\{64\}" "$LOG" && ok "image pinned by digest" || bad "image pinned by digest"
grep -q -- "-e EXPECTED_NETWORK -e RPC_BASE" "$LOG" && ok "passes the build parameters" || bad "passes the build parameters"
{ grep -q -- ":/src/a -w /src/a " "$LOG" && grep -q -- ":/src/b -w /src/b " "$LOG"; } && ok "different paths in the container" || bad "different paths in the container"
[ "$(run good)" = 0 ] && ok "no features is allowed" || bad "no features is allowed"

n=$(run env -u EXPECTED_NETWORK RPC_BASE=https://node.example tools/build-wasm-linux.sh)
{ [ "$n" != 0 ] && [ ! -s "$LOG" ]; } && ok "EXPECTED_NETWORK is required" || bad "EXPECTED_NETWORK is required"
n=$(run env -u RPC_BASE EXPECTED_NETWORK=minter-mainnet-5 tools/build-wasm-linux.sh)
{ [ "$n" != 0 ] && [ ! -s "$LOG" ]; } && ok "RPC_BASE is required" || bad "RPC_BASE is required"
n=$(run env EXPECTED_NETWORK=minter-mainnet-5 RPC_BASE=http://node.example tools/build-wasm-linux.sh)
{ [ "$n" != 0 ] && [ ! -s "$LOG" ]; } && ok "http RPC_BASE is refused" || bad "http RPC_BASE is refused"
for args in "--features" "--features other" "--features icp-mainnet,x" "icp-mainnet" "--features icp-mainnet extra"; do
  # shellcheck disable=SC2086
  n=$(run good $args)
  { [ "$n" = 2 ] && [ ! -s "$LOG" ]; } && ok "refuses args: $args" || bad "refuses args: $args"
done

n=$(FAKE_DIVERGE=1 run good); [ "$n" != 0 ] && grep -q "builds differ" "$T/err.txt" && ok "different hashes fail" || bad "different hashes fail"
n=$(FAKE_SHORT=1 run good); [ "$n" != 0 ] && grep -q "not a sha256" "$T/err.txt" && ok "short hash fails" || bad "short hash fails"
n=$(FAKE_LIE=1 run good); [ "$n" != 0 ] && grep -q "differs from the reported hash" "$T/err.txt" && ok "hash not matching the file fails" || bad "hash not matching the file fails"
n=$(FAKE_FAIL=1 run good); { [ "$n" != 0 ] && [ "$(grep -c '^docker run' "$LOG")" = 1 ]; } && ok "failed docker run fails the script" || bad "failed docker run fails the script"

exit $fail

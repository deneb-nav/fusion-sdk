#!/usr/bin/env bash
# Deneb Fusion — minimal owner CLI for the fusion_agent canister (typed Candid interface).
# Every signing call goes through the canister's policy; this script holds no keys.
# Pick the network and identity explicitly: NET=ic IDENT=<owner identity> ./fusion.sh <cmd>
# usage: ./fusion.sh <cmd> [args]
#   roles | status | balance | state | rules | journal | due | cycles | invoices | schedule
#   set-rules <rules.json> | set-vendors <vendors.json> | set-schedule <schedule.json>
#   set-pauser <principal|none> | pause | resume | cycles-budget <cycles>
#   skip <height> | scan <to_height> | claim <MtHash>
#   process <payment_id> | payout <MxPartner> | submit <intent_id> | reconcile <intent_id>
#   send <MxTo> <coin> <pip> [payload]          (manual send, policy-checked)
#   multisend <transfers.json> [payload]       (batch payout, policy-checked)
#   swap <coinIn> <coinOut> <pip> <minOutPip>   (manual swap, policy-checked)
#   invoice <id> <MxVendor> <pip> | approve <id> | reject <id> <reason> | pay <id>
#   runner-on <tick_secs> | runner-off | tick
set -euo pipefail
cd "$(dirname "$0")"
C="dfx canister call --network ${NET:-local} ${IDENT:+--identity $IDENT} fusion_agent"
j2c(){ python3 tools/json2candid.py "$1"; }
qs(){ python3 -c 'import json,sys;print(json.dumps(sys.argv[1]))' "$1"; }
cmd=${1:-}; shift || true
case "$cmd" in
  roles)        $C get_roles ;;
  status)       $C network_status ;;
  balance)      $C address_balance ;;
  state)        $C get_agent_state ;;
  rules)        $C get_rules ;;
  journal)      $C get_journal ;;
  due)          $C payouts_due ;;
  cycles)       $C get_cycles_report ;;
  invoices)     $C get_invoices ;;
  schedule)     $C get_schedule ;;
  set-rules)    $C set_rules "$(j2c "$1")" ;;
  set-vendors)  $C set_vendor_policy "$(j2c "$1")" ;;
  set-schedule) $C set_schedule "$(j2c "$1")" ;;
  set-pauser)   if [ "$1" = none ]; then $C set_pauser '(null)'; else $C set_pauser "(opt principal \"$1\")"; fi ;;
  pause)        $C pause ;;
  resume)       $C resume ;;
  cycles-budget) $C set_cycles_budget "($1 : nat)" ;;
  skip)         $C intake_skip_to "($1 : nat64)" ;;
  scan)         $C intake_scan "($1 : nat64)" ;;
  claim)        $C intake_claim "($(qs "$1"))" ;;
  process)      $C process_payment "($1 : nat64)" ;;
  payout)       $C prepare_payout "($(qs "$1"))" ;;
  submit)       $C submit_intent "($1 : nat64)" ;;
  reconcile)    $C reconcile_intent "($1 : nat64)" ;;
  send)         $C prepare_send "($(qs "$1"), $2 : nat32, $3 : nat, $(qs "${4:-deneb-fusion manual}"))" ;;
  multisend)    list=$(j2c "$1"); list=${list#(}; list=${list%)}; $C prepare_multisend "($list, $(qs "${2:-deneb-fusion multisend}"))" ;;
  swap)         $C prepare_swap "($1 : nat32, $2 : nat32, $3 : nat, $4 : nat, $(qs "deneb-fusion manual swap"))" ;;
  invoice)      $C register_invoice "($(qs "$1"), $(qs "$2"), $3 : nat)" ;;
  approve)      $C approve_invoice "($(qs "$1"))" ;;
  reject)       $C reject_invoice "($(qs "$1"), $(qs "$2"))" ;;
  pay)          $C pay_invoice "($(qs "$1"))" ;;
  runner-on)    $C schedule_enable "($1 : nat64)" ;;
  runner-off)   $C schedule_disable ;;
  tick)         $C schedule_tick ;;
  *) sed -n '2,15p' "$0"; exit 1 ;;
esac

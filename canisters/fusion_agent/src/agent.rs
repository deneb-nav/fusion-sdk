//! Payment agent adapter (scenario 1: intake → swap → splits → payouts) and the one signing path.
//!
//! Infrastructure only. The adapter fetches facts (outcalls), calls the domain, signs only with
//! an `Authorization` (enforced by `fusion_signing::sign_authorized`), persists.
//!
//! Signing path (`prepare_authorized_inner`):
//!   access → policy (fail fast, no IO) → signing lock → journal one-in-flight → /status guard →
//!   nonce → policy again (last sync step) → tECDSA via `sign_authorized` → record value + gas.

use crate::api;
use crate::error::{FusionError, R};
use crate::node::{self, MINTER_CHAIN_ID};
use crate::{require, TEcdsaSigner, STATE};
use fusion_access::Action;
use fusion_ops::{IntakeOutcome, Intent, InvoiceBook, PaymentBook, RunBook, TxLookup};
use fusion_policy::{
    validate_config, Authorization, Operation, PauseState, Rules, Schedule, SpendLedger, Transfer,
    VendorLedger, VendorPolicy,
};
use fusion_signing::TxEnvelope;
use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

const NANOS_PER_DAY: u64 = 86_400 * 1_000_000_000;

/// Persistent state of the agent (serialised as JSON into stable memory on upgrade).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentState {
    /// Stop switch (access context). Absent in older state → `Paused`.
    #[serde(default)]
    pub pause: PauseState,
    pub rules: Rules,
    pub spend: SpendLedger,
    pub book: PaymentBook,
    /// Number of tECDSA signature requests ever issued (evidence: refusals do not sign).
    pub signatures_issued: u64,
    #[serde(default)]
    pub cycles: fusion_ops::CyclesBudget,
    #[serde(default)]
    pub vendor_policy: VendorPolicy,
    #[serde(default)]
    pub vendor_ledger: VendorLedger,
    #[serde(default)]
    pub invoices: InvoiceBook,
    #[serde(default)]
    pub schedule: Schedule,
    #[serde(default)]
    pub runs: RunBook,
    /// timer period of the runner (restored after an upgrade)
    #[serde(default)]
    pub tick_secs: u64,
}

pub(crate) fn today() -> u64 {
    ic_cdk::api::time() / NANOS_PER_DAY
}

fn authorize_now(op: &Operation) -> R<Authorization> {
    STATE.with(|s| {
        let s = s.borrow();
        s.agent
            .rules
            .policy
            .authorize(s.agent.pause, &s.agent.spend, today(), op.clone())
            .map_err(Into::into)
    })
}

pub(crate) fn ensure_not_paused() -> R<()> {
    if STATE.with(|s| s.borrow().agent.pause) == PauseState::Paused {
        return Err(fusion_policy::Violation::Paused.into());
    }
    Ok(())
}

/// Budget gate before every cost-bearing call (signature, outcall).
pub(crate) fn cycles_ensure(kind: &str, attach: u128) -> R<()> {
    STATE
        .with(|s| s.borrow().agent.cycles.ensure(today(), kind, attach))
        .map_err(Into::into)
}

/// Measures the real cost (balance delta after refund) and latency (IC time) of one call.
pub(crate) struct Meter {
    balance: u128,
    t0: u64,
}

impl Meter {
    pub(crate) fn start() -> Self {
        Meter {
            balance: ic_cdk::api::canister_cycle_balance(),
            t0: ic_cdk::api::time(),
        }
    }
    pub(crate) fn finish(self, kind: &str) {
        let cost = self
            .balance
            .saturating_sub(ic_cdk::api::canister_cycle_balance());
        let ms = (ic_cdk::api::time() - self.t0) / 1_000_000;
        STATE.with(|s| s.borrow_mut().agent.cycles.record(today(), kind, cost, ms));
    }
}

/// Owner sets the per-day cycles budget (0 = nothing).
#[ic_cdk::update]
fn set_cycles_budget(daily_limit: u128) -> R<api::CyclesReport> {
    require(Action::Configure)?;
    STATE.with(|s| s.borrow_mut().agent.cycles.daily_limit = daily_limit);
    Ok(cycles_report())
}

fn cycles_report() -> api::CyclesReport {
    STATE.with(|s| {
        let c = &s.borrow().agent.cycles;
        api::CyclesReport {
            balance: ic_cdk::api::canister_cycle_balance(),
            daily_limit: c.daily_limit,
            day: c.day,
            spent_today: c.spent_today,
            summary: c
                .summary()
                .into_iter()
                .map(
                    |(kind, n, avg_cycles, min_ms, avg_ms, max_ms)| api::CostSummary {
                        kind,
                        count: n as u64,
                        avg_cycles,
                        min_ms,
                        avg_ms,
                        max_ms,
                    },
                )
                .collect(),
            samples: c.samples.clone(),
        }
    })
}

/// Cycles budget and measured costs. Owner or pauser.
#[ic_cdk::query]
fn get_cycles_report() -> R<api::CyclesReport> {
    require(Action::ReadPrivate)?;
    Ok(cycles_report())
}

pub(crate) fn count_signature() {
    STATE.with(|s| s.borrow_mut().agent.signatures_issued += 1);
}

/// One signing flow at a time (closes the race between the policy check and the journal
/// insert across awaits). Released on drop, also when the call traps after an await.
struct SigningLock;

impl SigningLock {
    fn acquire() -> R<Self> {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.signing_lock {
                return Err(FusionError::Busy(
                    "another signing flow is in progress".into(),
                ));
            }
            s.signing_lock = true;
            Ok(SigningLock)
        })
    }
}

impl Drop for SigningLock {
    fn drop(&mut self) {
        STATE.with(|s| s.borrow_mut().signing_lock = false);
    }
}

/// What a signature is for. Decides which domain book is updated, atomically with the journal
/// insert (no await in between), and which extra gate runs right before the signer.
pub(crate) enum Ctx {
    None,
    /// scenario 2: pay this invoice id (vendor budgets + approval + pay-once)
    Invoice(String),
    /// scenario 3: this recipient of this period
    Run {
        abs: u64,
        to: Address,
    },
}

/// The only path to a signature, for owner-initiated operations. Returns the intent id.
async fn prepare_authorized(kind: &str, op: Operation, payload: String) -> R<u64> {
    require(Action::Operate)?;
    prepare_authorized_inner(kind, op, payload, Ctx::None).await
}

/// Same gate without the caller check: used by the timer, whose authority is the schedule the
/// owner set (and which still passes pause, allowlist, limits, gas, cycles budget).
pub(crate) async fn prepare_authorized_inner(
    kind: &str,
    op: Operation,
    payload: String,
    ctx: Ctx,
) -> R<u64> {
    STATE.with(|s| {
        s.borrow()
            .agent
            .rules
            .policy
            .check_payload(payload.as_bytes())
    })?;
    authorize_now(&op)?; // fail fast: a refused operation causes no outcall and no signature
    let _lock = SigningLock::acquire()?;
    scenario_gate(&ctx, &op)?;
    STATE.with(|s| s.borrow().journal.ensure_can_prepare())?;
    node::ensure_expected_network().await?;
    let addr = node::own_address().await?;
    let nonce = node::address_info(&addr).await?.next_nonce();
    let auth = authorize_now(&op)?; // final checks; no await between here and the signer call
    scenario_gate(&ctx, &op)?;
    let env = TxEnvelope {
        nonce,
        chain_id: MINTER_CHAIN_ID,
        gas_price: 1,
        payload: payload.into_bytes(),
    };
    let out = fusion_signing::sign_authorized(&TEcdsaSigner::current(), auth, env).await?;
    let tx_hash = format!("Mt{}", hex::encode(out.signed.tx_hash()));
    let raw = format!("0x{}", hex::encode(out.signed.encode()));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = &mut *s;
        s.agent.spend.record(&out.authorization);
        let id = s.journal.add_prepared(kind, nonce, tx_hash, raw)?;
        record_signed(&mut s.agent, &ctx, out.authorization.op(), today(), id)?;
        Ok(id)
    })
}

/// Books updated by a signature, in the same state update as the journal insert (no await in
/// between): vendor budgets for every vendor transfer, then the scenario book of `ctx`.
pub(crate) fn record_signed(
    st: &mut AgentState,
    ctx: &Ctx,
    op: &Operation,
    day: u64,
    id: u64,
) -> R<()> {
    let policy = st.vendor_policy.clone();
    st.vendor_ledger.record_operation(&policy, day, op);
    match ctx {
        Ctx::None => {}
        Ctx::Invoice(inv) => st.invoices.start_paying(inv, id)?,
        Ctx::Run { abs, to } => st.runs.mark_inflight(*abs, to, id),
    }
    Ok(())
}

/// Scenario gate on the current state, evaluated before the signer twice: fail fast, and
/// again after the awaits (last synchronous step).
fn scenario_gate(ctx: &Ctx, op: &Operation) -> R<()> {
    STATE.with(|s| vendor_gate(&s.borrow().agent, ctx, op, today()))
}

/// Pure gate (unit-tested). Vendor budgets apply to every transfer to a vendor, whatever
/// path signs it: invoice, manual send, Multisend, scheduled run.
pub(crate) fn vendor_gate(st: &AgentState, ctx: &Ctx, op: &Operation, day: u64) -> R<()> {
    match (ctx, op) {
        (Ctx::Invoice(id), Operation::Payout { to, coin, value }) => {
            let inv = st.invoices.ensure_payable(id)?;
            if inv.vendor != *to || inv.coin != *coin || inv.amount != *value {
                return Err(FusionError::InvalidArgument(
                    "invoice does not match the operation".into(),
                ));
            }
            st.vendor_policy
                .check_payment(&st.vendor_ledger, day, to, *coin, *value)
                .map_err(Into::into)
        }
        (Ctx::Invoice(_), _) => Err(FusionError::InvalidArgument(
            "invoice payment must be a payout".into(),
        )),
        _ => st
            .vendor_policy
            .check_operation(&st.vendor_ledger, day, op)
            .map_err(Into::into),
    }
}

pub(crate) fn parse_address(s: &str) -> R<Address> {
    Address::parse(s).map_err(|e| FusionError::InvalidArgument(e.to_string()))
}

// ---------------------------------------------------------------- rules (owner) ----

/// Owner or pauser.
#[ic_cdk::query]
fn get_rules() -> R<Rules> {
    require(Action::ReadPrivate)?;
    Ok(STATE.with(|s| s.borrow().agent.rules.clone()))
}

/// Pure core of `set_rules` (unit-tested): the new rules must be valid on their own AND keep the
/// vendor policy and the schedule valid. The pause state is not part of `Rules`.
pub(crate) fn apply_rules(state: &mut AgentState, rules: Rules) -> R<()> {
    validate_config(&rules, &state.vendor_policy, &state.schedule)?;
    state.rules = rules;
    Ok(())
}

/// Replace the rules as a whole. Cannot unpause (use `resume`).
#[ic_cdk::update]
fn set_rules(rules: Rules) -> R<Rules> {
    require(Action::Configure)?;
    STATE.with(|s| apply_rules(&mut s.borrow_mut().agent, rules))?;
    Ok(STATE.with(|s| s.borrow().agent.rules.clone()))
}

/// Owner or pauser.
#[ic_cdk::query]
fn get_agent_state() -> R<api::AgentStateView> {
    require(Action::ReadPrivate)?;
    Ok(STATE.with(|s| {
        let s = s.borrow();
        let a = &s.agent;
        api::AgentStateView {
            pause: a.pause,
            day: today(),
            signatures_issued: a.signatures_issued,
            intents: s.journal.intents.len() as u64,
            spend: a.spend.clone(),
            book: a.book.clone(),
        }
    }))
}

// ---------------------------------------------------------------- intake ----

/// Skip history: the scan starts after `height` (forward only). Returns the cursor.
#[ic_cdk::update]
fn intake_skip_to(height: u64) -> R<u64> {
    require(Action::Configure)?;
    STATE.with(|s| {
        s.borrow_mut()
            .agent
            .book
            .record_scan(height, &[], &Address([0; 20]))
    });
    Ok(STATE.with(|s| s.borrow().agent.book.intake_cursor))
}

/// Detect incoming payments in (cursor, to_height] via `/transactions` and record them.
#[ic_cdk::update]
async fn intake_scan(to_height: u64) -> R<api::ScanResult> {
    require(Action::Configure)?;
    let from = STATE.with(|s| s.borrow().agent.book.intake_cursor);
    if to_height <= from {
        return Err(FusionError::InvalidArgument(format!(
            "to_height {to_height} must be > cursor {from}"
        )));
    }
    let own = node::own_address().await?;
    let (raw_count, transfers) = node::incoming_window(&own, from, to_height).await?;
    if raw_count >= node::INTAKE_PAGE {
        return Err(FusionError::InvalidArgument(format!(
            "{raw_count} txs in ({from}, {to_height}]: page full, scan a narrower window"
        )));
    }
    let outcomes: Vec<IntakeOutcome> = STATE.with(|s| {
        s.borrow_mut()
            .agent
            .book
            .record_scan(to_height, &transfers, &own)
    });
    Ok(api::ScanResult {
        from,
        to: to_height,
        outcomes,
    })
}

/// Late claim of one payment by tx hash via `/transaction/{hash}` (same dedupe).
#[ic_cdk::update]
async fn intake_claim(tx_hash: String) -> R<IntakeOutcome> {
    require(Action::Configure)?;
    let ok = tx_hash.len() == 66
        && tx_hash.starts_with("Mt")
        && tx_hash[2..].bytes().all(|b| b.is_ascii_hexdigit());
    if !ok {
        return Err(FusionError::InvalidArgument(
            "tx hash must be Mt + 64 hex".into(),
        ));
    }
    let own = node::own_address().await?;
    let t = node::transfer_by_hash(&tx_hash)
        .await?
        .ok_or_else(|| FusionError::InvalidArgument("not a successful Send transaction".into()))?;
    Ok(STATE.with(|s| s.borrow_mut().agent.book.record_incoming(&t, &own)))
}

// ---------------------------------------------------------------- swap + payouts ----

/// Swap a received payment into the payout coin through the pool.
/// minAmountOut = max(slippage floor of the quote, owner-pinned floor); a quote below the pinned
/// floor is refused (protects against a lowered RPC quote).
#[ic_cdk::update]
async fn process_payment(payment_id: u64) -> R<Intent> {
    require(Action::Operate)?;
    ensure_not_paused()?;
    let (coin_in, value_in, coin_out) = STATE.with(|s| {
        let s = s.borrow();
        let p = s.agent.book.ensure_swappable(payment_id)?;
        Ok::<_, FusionError>((p.coin, p.value, s.agent.rules.split.payout_coin))
    })?;
    if coin_in == coin_out {
        return Err(FusionError::InvalidArgument(
            "payout coin equals intake coin: nothing to swap".into(),
        ));
    }
    // fail fast before the quote outcall: pair floor, limits, cap
    STATE.with(|s| {
        s.borrow()
            .agent
            .rules
            .policy
            .pinned_floor(coin_in, coin_out, value_in)
    })?;
    let quote = node::pool_quote(coin_in.0, coin_out.0, value_in).await?;
    let min_out = STATE.with(|s| {
        s.borrow()
            .agent
            .rules
            .policy
            .required_min_out(coin_in, coin_out, value_in, quote)
    })?;
    let op = Operation::Swap {
        coin_in,
        value_in,
        coin_out,
        min_out,
        quote,
    };
    let id = prepare_authorized("swap", op, format!("df swap {payment_id}")).await?;
    STATE.with(|s| s.borrow_mut().agent.book.start_swap(payment_id, id))?;
    node::get_intent(id)
}

/// Partners whose accrual reached the threshold. Owner or pauser.
#[ic_cdk::query]
fn payouts_due() -> R<Vec<Transfer>> {
    require(Action::ReadPrivate)?;
    Ok(STATE.with(|s| {
        let a = &s.borrow().agent;
        let coin = a.rules.split.payout_coin;
        a.book
            .due(&a.rules.split)
            .into_iter()
            .map(|(to, value)| Transfer { to, coin, value })
            .collect()
    }))
}

/// Pay a partner everything accrued, if ≥ threshold and the policy allows it.
#[ic_cdk::update]
async fn prepare_payout(to: String) -> R<Intent> {
    require(Action::Operate)?;
    let to = parse_address(&to)?;
    let (coin, value) = STATE.with(|s| {
        let a = &s.borrow().agent;
        a.book
            .payout_value(&to, &a.rules.split)
            .map(|v| (a.rules.split.payout_coin, v))
    })?;
    let id = prepare_authorized(
        "payout",
        Operation::Payout { to, coin, value },
        "df payout".into(),
    )
    .await?;
    STATE.with(|s| s.borrow_mut().agent.book.start_payout(to, coin, value, id))?;
    node::get_intent(id)
}

/// Manual send, behind the same policy (allowlist, limits, gas, pause).
#[ic_cdk::update]
async fn prepare_send(to: String, coin: u32, value: Pip, payload: String) -> R<Intent> {
    let to = parse_address(&to)?;
    let id = prepare_authorized(
        "send",
        Operation::Payout {
            to,
            coin: CoinId(coin),
            value,
        },
        payload,
    )
    .await?;
    node::get_intent(id)
}

/// Batch payout (Minter Multisend). Each recipient is checked (allowlist, per-tx); the daily
/// limit counts the sum of values plus **one** gas reserve for the whole batch. Vendor
/// recipients are checked against their budgets and booked in the vendor ledger
/// (`vendor_gate` / `record_signed`).
#[ic_cdk::update]
async fn prepare_multisend(list: Vec<Transfer>, payload: String) -> R<Intent> {
    require(Action::Operate)?;
    let id = prepare_authorized("multisend", Operation::Multisend { items: list }, payload).await?;
    node::get_intent(id)
}

/// Manual direct pool swap, behind the policy: swap cap, limits, gas, pinned floor, slippage.
#[ic_cdk::update]
async fn prepare_swap(
    coin_in: u32,
    coin_out: u32,
    value_in: Pip,
    min_out: Pip,
    payload: String,
) -> R<Intent> {
    require(Action::Operate)?;
    ensure_not_paused()?;
    let (cin, cout) = (CoinId(coin_in), CoinId(coin_out));
    // fail fast before the quote outcall, as if the node quoted exactly `min_out`
    authorize_now(&Operation::Swap {
        coin_in: cin,
        value_in,
        coin_out: cout,
        min_out,
        quote: min_out,
    })?;
    let quote = node::pool_quote(coin_in, coin_out, value_in).await?;
    let op = Operation::Swap {
        coin_in: cin,
        value_in,
        coin_out: cout,
        min_out,
        quote,
    };
    let id = prepare_authorized("pool_sell", op, payload).await?;
    node::get_intent(id)
}

/// Hook from `reconcile_inner`: once an intent is final (`IntentStatus::is_final`), move the
/// payment / accrual (scenario 1), the invoice (scenario 2) and the scheduled run (scenario 3).
/// Open statuses (Failed, Rejected, Superseded, in flight) move nothing. All books are idempotent.
pub(crate) fn on_intent_final(intent: u64, lookup: &TxLookup) {
    let tx_return = match lookup {
        TxLookup::Found { tx_return, .. } => tx_return.clone(),
        _ => String::new(),
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Ok(status) = s.journal.get(intent).map(|i| i.status.clone()) else {
            return;
        };
        let rule = s.agent.rules.split.clone();
        if let Some(msg) = s
            .agent
            .book
            .on_intent_final(intent, &status, &tx_return, &rule)
        {
            ic_cdk::println!("{msg}");
        }
        if let Some(msg) = s.agent.invoices.on_intent_final(intent, &status) {
            ic_cdk::println!("{msg}");
        }
        let abs = crate::scenarios::current_abs_period(&s.agent.schedule);
        if let Some(msg) = s.agent.runs.on_intent_final(intent, &status, abs) {
            ic_cdk::println!("{msg}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusion_policy::*;

    const A: Address = Address([1; 20]);
    const B: Address = Address([2; 20]);
    const BIP: u128 = PIP_PER_COIN;

    fn state() -> AgentState {
        let mut st = AgentState::default();
        st.rules.policy = Policy {
            limits: vec![CoinLimit {
                coin: CoinId::BIP,
                per_tx: 100 * BIP,
                daily: 1_000 * BIP,
            }],
            payout_allowlist: vec![A, B],
            max_slippage_bps: 300,
            swap_floors: vec![],
            gas_reserve_per_tx: 200 * BIP,
            max_payload_bytes: 32,
        };
        st.vendor_policy = VendorPolicy {
            coin: CoinId::BIP,
            vendors: vec![Vendor {
                address: B,
                name: "api".into(),
                daily: 5 * BIP,
                monthly: 20 * BIP,
            }],
            total_daily: 5 * BIP,
            total_monthly: 20 * BIP,
            approval_threshold: 0,
        };
        st
    }

    #[test]
    fn fresh_state_is_paused() {
        assert_eq!(AgentState::default().pause, PauseState::Paused);
        // state JSON of the PoC (no "pause" field, "paused": false in the policy) restores paused
        let old = r#"{"rules":{"policy":{"paused":false,"limits":[],"payout_allowlist":[],"max_slippage_bps":0},"split":{"payout_coin":0,"shares":[],"threshold":0}},"spend":{"day":0,"spent":[]},"book":{"intake_coin":0,"intake_cursor":0,"payments":[],"accruals":[]},"signatures_issued":5}"#;
        let st: AgentState = serde_json::from_str(old).unwrap();
        assert_eq!(st.pause, PauseState::Paused);
        assert_eq!(
            st.rules.policy.gas_reserve_per_tx, 0,
            "old state gets no gas reserve → deny until the owner sets one"
        );
        assert_eq!(st.rules.policy.max_payload_bytes, 0);
    }

    #[test]
    fn set_rules_cannot_unpause() {
        let mut st = state();
        assert_eq!(st.pause, PauseState::Paused);
        let r = st.rules.clone();
        apply_rules(&mut st, r).unwrap();
        assert_eq!(st.pause, PauseState::Paused, "rules carry no pause flag");
    }

    #[test]
    fn set_rules_revalidates_vendor_policy_and_schedule() {
        let mut st = state();
        let mut r = st.rules.clone();
        r.policy.payout_allowlist = vec![A]; // drops vendor B
        let before = st.rules.clone();
        assert!(
            matches!(apply_rules(&mut st, r), Err(FusionError::Rules(RulesError::Invalid(m))) if m.contains("vendor policy"))
        );
        assert_eq!(
            st.rules, before,
            "refused rules leave the old rules in place"
        );

        st.vendor_policy = VendorPolicy::default();
        st.schedule = Schedule {
            coin: CoinId::BIP,
            period_secs: 600,
            pool: 0,
            period_cap: 50 * BIP,
            recipients: vec![Recipient {
                to: A,
                kind: ShareKind::Fixed(50 * BIP),
            }],
            max_periods: 1,
        };
        let mut r = st.rules.clone();
        r.policy.limits[0].per_tx = 10 * BIP; // schedule pays 50 per tx
        assert!(
            matches!(apply_rules(&mut st, r), Err(FusionError::Rules(RulesError::Invalid(m))) if m.contains("schedule"))
        );
    }

    #[test]
    fn two_multisends_to_one_vendor_over_daily_budget_second_is_refused() {
        let mut st = state(); // vendor B: daily 5 BIP
        let op = Operation::Multisend {
            items: vec![
                Transfer {
                    to: B,
                    coin: CoinId::BIP,
                    value: 4 * BIP,
                },
                Transfer {
                    to: A,
                    coin: CoinId::BIP,
                    value: BIP,
                },
            ],
        };
        vendor_gate(&st, &Ctx::None, &op, 1).unwrap();
        record_signed(&mut st, &Ctx::None, &op, 1, 1).unwrap();
        assert!(matches!(
            vendor_gate(&st, &Ctx::None, &op, 1),
            Err(FusionError::Vendor(VendorViolation::OverVendorDaily { .. }))
        ));
    }

    #[test]
    fn manual_send_to_a_vendor_counts_against_its_budget() {
        let mut st = state();
        let op = Operation::Payout {
            to: B,
            coin: CoinId::BIP,
            value: 3 * BIP,
        };
        vendor_gate(&st, &Ctx::None, &op, 1).unwrap();
        record_signed(&mut st, &Ctx::None, &op, 1, 1).unwrap();
        assert!(vendor_gate(&st, &Ctx::None, &op, 1).is_err(), "3 + 3 > 5");
        let to_a = Operation::Payout {
            to: A,
            coin: CoinId::BIP,
            value: 50 * BIP,
        };
        assert!(
            vendor_gate(&st, &Ctx::None, &to_a, 1).is_ok(),
            "A is not a vendor"
        );
    }

    #[test]
    fn invoice_payment_is_recorded_once() {
        let mut st = state();
        st.invoices
            .register("i1", B, CoinId::BIP, 3 * BIP, false)
            .unwrap();
        let op = Operation::Payout {
            to: B,
            coin: CoinId::BIP,
            value: 3 * BIP,
        };
        let ctx = Ctx::Invoice("i1".into());
        vendor_gate(&st, &ctx, &op, 1).unwrap();
        record_signed(&mut st, &ctx, &op, 1, 1).unwrap();
        assert_eq!(
            st.vendor_ledger.spent_today(1),
            3 * BIP,
            "not double-counted"
        );
    }
}

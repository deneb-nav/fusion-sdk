//! Scenario 2 (service payments) and scenario 3 (recurring payouts) — adapter.
//!
//! Rules live in domain crates: `fusion_policy::{VendorPolicy, VendorLedger, Schedule}` and
//! `fusion_ops::{InvoiceBook, RunBook}`. This file only: checks access, fetches facts, calls the
//! domain, runs the ICP timer. Every signature still goes through
//! `agent::prepare_authorized_inner` (pause, allowlist, limits, gas, cycles budget, `/status`).

use crate::agent::{self, Ctx};
use crate::api::{self, TickOutcome};
use crate::error::{FusionError, R};
use crate::node;
use crate::{require, STATE};
use fusion_access::Action;
use fusion_ops::{Intent, Invoice, TickAction};
use fusion_policy::{validate_config, Operation, PauseState, Schedule, VendorPolicy};
use minter_tx::Pip;
use std::cell::RefCell;
use std::time::Duration;

pub const MIN_TICK_SECS: u64 = 20;
const NANOS: u64 = 1_000_000_000;

thread_local! {
    static TIMER: RefCell<Option<ic_cdk_timers::TimerId>> = const { RefCell::new(None) };
}

pub(crate) fn current_abs_period(schedule: &Schedule) -> u64 {
    ic_cdk::api::time() / NANOS / schedule.period_secs.max(1)
}

// ------------------------------------------------------------ scenario 2: service payments ----

/// Replace the vendor policy; checked together with the rules and the schedule.
#[ic_cdk::update]
fn set_vendor_policy(policy: VendorPolicy) -> R<VendorPolicy> {
    require(Action::Configure)?;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        validate_config(&s.agent.rules, &policy, &s.agent.schedule)?;
        s.agent.vendor_policy = policy;
        Ok(s.agent.vendor_policy.clone())
    })
}

/// Register an invoice (dedup by id). Above the approval threshold it waits for `approve_invoice`.
#[ic_cdk::update]
fn register_invoice(id: String, vendor: String, amount: Pip) -> R<Invoice> {
    require(Action::Configure)?;
    let vendor = agent::parse_address(&vendor)?;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let vp = s.agent.vendor_policy.clone();
        vp.check_registration(&vendor, vp.coin, amount)?;
        s.agent
            .invoices
            .register(&id, vendor, vp.coin, amount, vp.needs_approval(amount))?;
        Ok(s.agent.invoices.get(&id)?.clone())
    })
}

#[ic_cdk::update]
fn approve_invoice(id: String) -> R<Invoice> {
    require(Action::Configure)?;
    STATE.with(|s| approve_checked(&mut s.borrow_mut().agent, &id))
}

/// The id is the payment payload: refuse now what pay_invoice would refuse later.
fn approve_checked(agent: &mut agent::AgentState, id: &str) -> R<Invoice> {
    agent.rules.policy.check_payload(id.as_bytes())?;
    agent.invoices.approve(id)?;
    Ok(agent.invoices.get(id)?.clone())
}

#[ic_cdk::update]
fn reject_invoice(id: String, reason: String) -> R<Invoice> {
    require(Action::Configure)?;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.agent.invoices.reject(&id, &reason)?;
        Ok(s.agent.invoices.get(&id)?.clone())
    })
}

/// Pay an invoice once: pause → invoice state/approval → vendor budgets → base policy → sign → submit.
#[ic_cdk::update]
async fn pay_invoice(id: String) -> R<Intent> {
    require(Action::Operate)?;
    agent::ensure_not_paused()?;
    let (to, coin, amount) = STATE.with(|s| {
        s.borrow()
            .agent
            .invoices
            .ensure_payable(&id)
            .map(|i| (i.vendor, i.coin, i.amount))
    })?;
    let intent = agent::prepare_authorized_inner(
        "invoice",
        Operation::Payout {
            to,
            coin,
            value: amount,
        },
        id.clone(),
        Ctx::Invoice(id),
    )
    .await?;
    node::submit_inner(intent).await?;
    node::get_intent(intent)
}

/// Owner or pauser.
#[ic_cdk::query]
fn get_invoices() -> R<api::InvoicesView> {
    require(Action::ReadPrivate)?;
    Ok(STATE.with(|s| {
        let a = &s.borrow().agent;
        api::InvoicesView {
            policy: a.vendor_policy.clone(),
            ledger: a.vendor_ledger.clone(),
            invoices: a.invoices.invoices.clone(),
        }
    }))
}

// ------------------------------------------------------------ scenario 3: recurring payouts ----

/// Replace the schedule. Owner only, and only while the runner is off.
#[ic_cdk::update]
fn set_schedule(schedule: Schedule) -> R<Schedule> {
    require(Action::Configure)?;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.agent.runs.enabled {
            return Err(FusionError::InvalidArgument(
                "the runner is on: disable it before changing the recipient list".into(),
            ));
        }
        validate_config(&s.agent.rules, &s.agent.vendor_policy, &schedule)?;
        s.agent.schedule = schedule;
        Ok(s.agent.schedule.clone())
    })
}

/// Start the runner: period 1 = the current period; one tick every `tick_secs` (≥ 20).
#[ic_cdk::update]
fn schedule_enable(tick_secs: u64) -> R<()> {
    require(Action::Configure)?;
    if tick_secs < MIN_TICK_SECS {
        return Err(FusionError::InvalidArgument(format!(
            "tick must be ≥ {MIN_TICK_SECS} s"
        )));
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.agent.runs.enabled {
            return Err(FusionError::InvalidArgument("runner already on".into()));
        }
        if s.agent.schedule.recipients.is_empty() || s.agent.schedule.max_periods == 0 {
            return Err(FusionError::InvalidArgument(
                "no schedule configured".into(),
            ));
        }
        let abs = current_abs_period(&s.agent.schedule);
        s.agent.runs.enable(abs);
        s.agent.tick_secs = tick_secs;
        Ok(())
    })?;
    start_timer(tick_secs);
    Ok(())
}

#[ic_cdk::update]
fn schedule_disable() -> R<()> {
    require(Action::Configure)?;
    stop_timer();
    STATE.with(|s| s.borrow_mut().agent.runs.disable());
    Ok(())
}

/// One manual scheduler step (same code as the timer). Idempotent by construction.
#[ic_cdk::update]
async fn schedule_tick() -> R<TickOutcome> {
    require(Action::Operate)?;
    Ok(tick().await)
}

/// Owner or pauser.
#[ic_cdk::query]
fn get_schedule() -> R<api::ScheduleView> {
    require(Action::ReadPrivate)?;
    Ok(STATE.with(|s| {
        let a = &s.borrow().agent;
        api::ScheduleView {
            timer_on: timer_on(),
            tick_secs: a.tick_secs,
            abs_period_now: current_abs_period(&a.schedule),
            schedule: a.schedule.clone(),
            runs: a.runs.clone(),
        }
    }))
}

pub(crate) fn timer_on() -> bool {
    TIMER.with(|t| t.borrow().is_some())
}

pub(crate) fn start_timer(tick_secs: u64) {
    stop_timer();
    let id = ic_cdk_timers::set_timer_interval_serial(Duration::from_secs(tick_secs), async || {
        let out = tick().await;
        ic_cdk::println!("tick: {out:?}");
    });
    TIMER.with(|t| *t.borrow_mut() = Some(id));
}

pub(crate) fn stop_timer() {
    if let Some(id) = TIMER.with(|t| t.borrow_mut().take()) {
        ic_cdk_timers::clear_timer(id);
    }
}

/// Timers do not survive an upgrade: restart if the runner was on.
pub(crate) fn restore_timer() {
    let (on, secs) = STATE.with(|s| {
        let a = &s.borrow().agent;
        (a.runs.enabled, a.tick_secs)
    });
    if on && secs >= MIN_TICK_SECS {
        start_timer(secs);
    }
}

struct TickGuard;
impl TickGuard {
    fn acquire() -> Option<Self> {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.tick_running {
                None
            } else {
                s.tick_running = true;
                Some(TickGuard)
            }
        })
    }
}
impl Drop for TickGuard {
    fn drop(&mut self) {
        STATE.with(|s| s.borrow_mut().tick_running = false);
    }
}

/// One scheduler step: (1) an intent in flight → (re)submit if needed and reconcile it;
/// (2) otherwise `RunBook::plan` picks the next recipient → policy-checked payout → submit.
pub(crate) async fn tick() -> TickOutcome {
    let Some(_g) = TickGuard::acquire() else {
        return TickOutcome::Busy;
    };
    if !STATE.with(|s| s.borrow().agent.runs.enabled) {
        return TickOutcome::RunnerOff;
    }
    // (1) anything in flight (also a stuck invoice/payment intent) blocks new nonces
    let inflight = STATE.with(|s| {
        s.borrow()
            .journal
            .in_flight()
            .map(|i| (i.id, i.status.clone()))
    });
    if let Some((id, status)) = inflight {
        use fusion_ops::IntentStatus::*;
        if matches!(status, Prepared | Unknown { .. }) {
            if let Err(e) = node::submit_inner(id).await {
                return TickOutcome::SubmitRefused {
                    intent: id,
                    reason: e.to_string(),
                };
            }
        }
        return match node::reconcile_inner(id).await {
            Ok(i) => TickOutcome::Reconciled {
                intent: id,
                status: i.status,
            },
            Err(e) => TickOutcome::Error {
                reason: format!("intent {id}: reconcile: {e}"),
            },
        };
    }
    // (1b) open intents that do not block nonces (Rejected / Superseded): their bytes may
    // still land, so look them up; their books stay locked until they are final.
    let open = STATE.with(|s| s.borrow().journal.open_not_in_flight());
    for id in open {
        if let Err(e) = node::reconcile_inner(id).await {
            return TickOutcome::Error {
                reason: format!("intent {id}: reconcile: {e}"),
            };
        }
    }
    // (2) plan
    let (action, pause) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let abs = current_abs_period(&s.agent.schedule);
        let sch = s.agent.schedule.clone();
        let pause = s.agent.pause;
        (s.agent.runs.plan(&sch, abs), pause)
    });
    match action {
        TickAction::Idle => TickOutcome::Idle,
        TickAction::Finished => {
            stop_timer();
            TickOutcome::Finished
        }
        TickAction::Pay {
            n,
            abs,
            to,
            coin,
            amount,
        } => {
            if pause == PauseState::Paused {
                return TickOutcome::WaitingPaused { period: n, to };
            }
            let op = Operation::Payout {
                to,
                coin,
                value: amount,
            };
            match agent::prepare_authorized_inner(
                "schedule",
                op,
                String::new(),
                Ctx::Run { abs, to },
            )
            .await
            {
                Ok(intent) => match node::submit_inner(intent).await {
                    Ok(_) => TickOutcome::Submitted {
                        period: n,
                        to,
                        intent,
                    },
                    Err(e) => TickOutcome::SubmitRefused {
                        intent,
                        reason: e.to_string(),
                    },
                },
                Err(e) => {
                    let reason = e.to_string();
                    STATE.with(|s| {
                        s.borrow_mut()
                            .agent
                            .runs
                            .on_prepare_error(abs, &to, &reason)
                    });
                    TickOutcome::NotSigned {
                        period: n,
                        to,
                        reason,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusion_policy::PIP_PER_COIN;
    use minter_tx::Address;

    fn agent_with(id: &str, max_payload_bytes: u32) -> agent::AgentState {
        let mut a = agent::AgentState::default();
        a.rules.policy.max_payload_bytes = max_payload_bytes;
        a.invoices
            .register(
                id,
                Address([2; 20]),
                minter_tx::CoinId::BIP,
                PIP_PER_COIN,
                true,
            )
            .unwrap();
        a
    }

    #[test]
    fn approve_refuses_an_id_longer_than_the_payload_cap_and_changes_nothing() {
        let id = "a".repeat(20);
        let mut a = agent_with(&id, 8);
        let before = serde_json::to_string(&a).unwrap();
        assert!(matches!(
            approve_checked(&mut a, &id),
            Err(FusionError::Policy(
                fusion_policy::Violation::PayloadTooLong { len: 20, max: 8 }
            ))
        ));
        assert_eq!(serde_json::to_string(&a).unwrap(), before);
    }

    #[test]
    fn approve_accepts_an_id_at_the_cap() {
        let id = "a".repeat(8);
        let mut a = agent_with(&id, 8);
        assert!(approve_checked(&mut a, &id).unwrap().approved);
    }
}

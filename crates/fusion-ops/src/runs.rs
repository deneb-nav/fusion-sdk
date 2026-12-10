//! Scenario 3 — scheduled payouts: what was paid to whom in which period.
//!
//! The runner (an ICP timer in the adapter) is a state machine driven by `plan`. Each recipient
//! of each period is one `Run`: `Pending → InFlight{intent} → Paid{intent}`; a dropped payment (nonce
//! taken by another tx) goes back to `Pending` (retry, max `MAX_ATTEMPTS`) and then `Skipped`. A period that ends closes its
//! unfinished runs as `Skipped` — there is no back-pay. `Paid` is terminal and an `InFlight` run
//! is never prepared again, so a retry cannot double-pay.

use crate::journal::IntentStatus;
use fusion_policy::Schedule;
use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

pub const MAX_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum RunStatus {
    Pending {
        attempts: u32,
    },
    /// `attempts` = signatures already tried for this run (kept across failures)
    InFlight {
        intent: u64,
        attempts: u32,
    },
    Paid {
        intent: u64,
    },
    Skipped {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Run {
    /// 1-based period number since the runner was enabled
    pub n: u32,
    /// absolute period index (`time / period_secs`)
    pub abs: u64,
    pub to: Address,
    pub coin: CoinId,
    pub amount: Pip,
    pub status: RunStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum TickAction {
    /// nothing to do now (everything paid/skipped, or waiting for the next period)
    Idle,
    /// `max_periods` reached: the runner disabled itself
    Finished,
    Pay {
        n: u32,
        abs: u64,
        to: Address,
        coin: CoinId,
        amount: Pip,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct RunBook {
    pub enabled: bool,
    /// absolute period index at which the runner was enabled (period 1)
    pub first_abs: u64,
    pub runs: Vec<Run>,
}

impl RunBook {
    /// Start the runner: period 1 = the period that contains `abs_now`.
    pub fn enable(&mut self, abs_now: u64) {
        self.enabled = true;
        self.first_abs = abs_now;
        self.runs.clear();
    }

    pub fn disable(&mut self) {
        self.enabled = false;
    }

    fn committed(&self, abs: u64) -> Pip {
        self.runs
            .iter()
            .filter(|r| {
                r.abs == abs
                    && matches!(
                        r.status,
                        RunStatus::InFlight { .. } | RunStatus::Paid { .. }
                    )
            })
            .fold(0, |a, r| a.saturating_add(r.amount))
    }

    pub fn period_paid(&self, abs: u64) -> Pip {
        self.committed(abs)
    }

    /// One scheduler step. Creates the runs of a new period, closes finished ones, picks the next
    /// recipient to pay. No IO, no clock: the adapter passes `abs_now`.
    pub fn plan(&mut self, schedule: &Schedule, abs_now: u64) -> TickAction {
        if !self.enabled || abs_now < self.first_abs {
            return TickAction::Idle;
        }
        let n = (abs_now - self.first_abs + 1).min(u32::MAX as u64) as u32;
        if n > schedule.max_periods {
            self.enabled = false;
            return TickAction::Finished;
        }
        if !self.runs.iter().any(|r| r.abs == abs_now) {
            // period rolled over: unfinished runs of earlier periods are skipped (never back-paid)
            for r in self.runs.iter_mut().filter(|r| r.abs < abs_now) {
                if matches!(r.status, RunStatus::Pending { .. }) {
                    r.status = RunStatus::Skipped {
                        reason: "period ended".into(),
                    };
                }
            }
            for (to, amount) in schedule.amounts() {
                self.runs.push(Run {
                    n,
                    abs: abs_now,
                    to,
                    coin: schedule.coin,
                    amount,
                    status: RunStatus::Pending { attempts: 0 },
                });
            }
        }
        let committed = self.committed(abs_now);
        if let Some(r) = self
            .runs
            .iter_mut()
            .find(|r| r.abs == abs_now && matches!(r.status, RunStatus::Pending { .. }))
        {
            if committed.saturating_add(r.amount) > schedule.period_cap {
                r.status = RunStatus::Skipped {
                    reason: "period cap".into(),
                };
                return TickAction::Idle; // next tick looks at the next pending run
            }
            return TickAction::Pay {
                n: r.n,
                abs: r.abs,
                to: r.to,
                coin: r.coin,
                amount: r.amount,
            };
        }
        TickAction::Idle
    }

    fn run_mut(&mut self, abs: u64, to: &Address) -> Option<&mut Run> {
        self.runs.iter_mut().find(|r| r.abs == abs && r.to == *to)
    }

    pub fn mark_inflight(&mut self, abs: u64, to: &Address, intent: u64) {
        if let Some(r) = self.run_mut(abs, to) {
            if let RunStatus::Pending { attempts } = r.status {
                r.status = RunStatus::InFlight {
                    intent,
                    attempts: attempts + 1,
                };
            }
        }
    }

    /// Preparation failed (policy refused, outcall failed, cycles budget...). Nothing was signed.
    pub fn on_prepare_error(&mut self, abs: u64, to: &Address, reason: &str) {
        if let Some(r) = self.run_mut(abs, to) {
            if let RunStatus::Pending { attempts } = r.status {
                r.status = if attempts + 1 >= MAX_ATTEMPTS {
                    RunStatus::Skipped {
                        reason: format!(
                            "gave up after {MAX_ATTEMPTS} attempts: {}",
                            reason.chars().take(120).collect::<String>()
                        ),
                    }
                } else {
                    RunStatus::Pending {
                        attempts: attempts + 1,
                    }
                };
            }
        }
    }

    /// Journal reached a final status for `intent`.
    pub fn on_intent_final(
        &mut self,
        intent: u64,
        status: &IntentStatus,
        abs_now: u64,
    ) -> Option<String> {
        let r = self
            .runs
            .iter_mut()
            .find(|r| matches!(r.status, RunStatus::InFlight { intent: i, .. } if i == intent))?;
        let attempts = match r.status {
            RunStatus::InFlight { attempts, .. } => attempts,
            _ => 0,
        };
        match status {
            s if s.pays() => {
                r.status = RunStatus::Paid { intent };
                Some(format!("period {}: {} paid (intent {intent})", r.n, r.to))
            }
            s if s.releases() => {
                r.status = if r.abs < abs_now {
                    RunStatus::Skipped {
                        reason: "dropped after the period ended".into(),
                    }
                } else if attempts >= MAX_ATTEMPTS {
                    RunStatus::Skipped {
                        reason: format!("gave up after {MAX_ATTEMPTS} dropped payments"),
                    }
                } else {
                    RunStatus::Pending { attempts }
                };
                Some(format!(
                    "period {}: {} payment dropped → {:?}",
                    r.n, r.to, r.status
                ))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusion_policy::{Recipient, ShareKind};
    const BIP: Pip = 1_000_000_000_000_000_000;
    const A: Address = Address([1; 20]);
    const B: Address = Address([2; 20]);

    fn sch() -> Schedule {
        Schedule {
            coin: CoinId::BIP,
            period_secs: 420,
            pool: 10 * BIP,
            period_cap: 8 * BIP,
            recipients: vec![
                Recipient {
                    to: A,
                    kind: ShareKind::Fixed(2 * BIP),
                },
                Recipient {
                    to: B,
                    kind: ShareKind::ShareBps(5_000),
                },
            ],
            max_periods: 3,
        }
    }

    fn pay(a: TickAction) -> (u32, u64, Address, Pip) {
        match a {
            TickAction::Pay {
                n, abs, to, amount, ..
            } => (n, abs, to, amount),
            other => panic!("expected Pay, got {other:?}"),
        }
    }

    #[test]
    fn disabled_does_nothing() {
        let mut b = RunBook::default();
        assert_eq!(b.plan(&sch(), 100), TickAction::Idle);
        assert!(b.runs.is_empty());
    }

    #[test]
    fn one_period_pays_each_once() {
        let mut b = RunBook::default();
        b.enable(100);
        let (n, abs, to, amt) = pay(b.plan(&sch(), 100));
        assert_eq!((n, abs, to, amt), (1, 100, A, 2 * BIP));
        b.mark_inflight(abs, &to, 11);
        assert_eq!(
            b.plan(&sch(), 100),
            TickAction::Pay {
                n: 1,
                abs: 100,
                to: B,
                coin: CoinId::BIP,
                amount: 5 * BIP
            },
            "A is in flight → next is B"
        );
        b.on_intent_final(11, &IntentStatus::Confirmed { height: 1 }, 100)
            .unwrap();
        b.mark_inflight(100, &B, 12);
        b.on_intent_final(12, &IntentStatus::Confirmed { height: 2 }, 100)
            .unwrap();
        assert_eq!(
            b.plan(&sch(), 100),
            TickAction::Idle,
            "same period again: nothing, no double pay"
        );
        assert_eq!(b.plan(&sch(), 100), TickAction::Idle);
        assert_eq!(b.period_paid(100), 7 * BIP);
        assert_eq!(b.runs.len(), 2);
    }

    #[test]
    fn dropped_payment_retries_without_double_pay() {
        let mut b = RunBook::default();
        b.enable(100);
        b.mark_inflight(100, &A, 1); // no-op: runs not created yet
        let (_, abs, to, _) = pay(b.plan(&sch(), 100));
        b.mark_inflight(abs, &to, 1);
        b.on_intent_final(
            1,
            &IntentStatus::Dropped {
                reason: "nonce taken".into(),
            },
            100,
        )
        .unwrap();
        assert!(
            matches!(b.runs[0].status, RunStatus::Pending { attempts: 1 }),
            "1 signature tried"
        );
        let (_, abs, to, _) = pay(b.plan(&sch(), 100));
        assert_eq!(to, A, "retry the same recipient");
        b.mark_inflight(abs, &to, 2);
        b.on_intent_final(2, &IntentStatus::Confirmed { height: 3 }, 100)
            .unwrap();
        assert!(b
            .on_intent_final(2, &IntentStatus::Confirmed { height: 3 }, 100)
            .is_none());
        assert!(
            b.on_intent_final(
                1,
                &IntentStatus::Failed {
                    code: "1".into(),
                    message: "".into(),
                    height: 1
                },
                100
            )
            .is_none(),
            "old intent id is not InFlight anymore"
        );
        assert_eq!(
            b.runs
                .iter()
                .filter(|r| matches!(r.status, RunStatus::Paid { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn repeated_dropped_payments_give_up() {
        let mut b = RunBook::default();
        b.enable(100);
        for i in 1..=3u64 {
            let (_, abs, to, _) = pay(b.plan(&sch(), 100));
            assert_eq!(to, A);
            b.mark_inflight(abs, &to, i);
            b.on_intent_final(
                i,
                &IntentStatus::Dropped {
                    reason: "nonce taken".into(),
                },
                100,
            )
            .unwrap();
        }
        assert!(
            matches!(&b.runs[0].status, RunStatus::Skipped { reason } if reason.contains("gave up")),
            "{:?}",
            b.runs[0].status
        );
        assert_eq!(
            pay(b.plan(&sch(), 100)).2,
            B,
            "no endless retries: moves on"
        );
    }

    #[test]
    fn prepare_errors_give_up_after_three() {
        let mut b = RunBook::default();
        b.enable(100);
        for _ in 0..2 {
            let (_, abs, to, _) = pay(b.plan(&sch(), 100));
            b.on_prepare_error(abs, &to, "outcall failed");
        }
        assert!(matches!(
            b.runs[0].status,
            RunStatus::Pending { attempts: 2 }
        ));
        let (_, abs, to, _) = pay(b.plan(&sch(), 100));
        b.on_prepare_error(abs, &to, "outcall failed");
        assert!(
            matches!(&b.runs[0].status, RunStatus::Skipped { reason } if reason.contains("gave up"))
        );
        assert_eq!(
            pay(b.plan(&sch(), 100)).2,
            B,
            "moves on to the next recipient"
        );
    }

    #[test]
    fn period_rollover_skips_without_back_pay_and_caps() {
        let mut b = RunBook::default();
        b.enable(100);
        let (_, abs, to, _) = pay(b.plan(&sch(), 100)); // A pending, never paid (e.g. paused)
        let _ = (abs, to);
        // period 2 starts: period-1 pending runs are skipped, new runs created
        let (n, abs, to, _) = pay(b.plan(&sch(), 101));
        assert_eq!((n, abs, to), (2, 101, A));
        assert!(b.runs.iter().filter(|r| r.abs == 100).all(
            |r| matches!(&r.status, RunStatus::Skipped { reason } if reason == "period ended")
        ));
        // late drop of an old in-flight run → skipped, not retried
        b.enable(100);
        let (_, abs, to, _) = pay(b.plan(&sch(), 100));
        b.mark_inflight(abs, &to, 5);
        let _ = b.plan(&sch(), 101);
        b.on_intent_final(
            5,
            &IntentStatus::Dropped {
                reason: "nonce taken".into(),
            },
            101,
        )
        .unwrap();
        assert!(matches!(&b.runs[0].status, RunStatus::Skipped { .. }));
    }

    #[test]
    fn period_cap_is_enforced_at_run_time() {
        let mut s = sch();
        s.period_cap = 6 * BIP; // A 2 + B 5 = 7 > 6 (config would be refused by validate, runtime still guards)
        let mut b = RunBook::default();
        b.enable(100);
        let (_, abs, to, _) = pay(b.plan(&s, 100));
        b.mark_inflight(abs, &to, 1);
        b.on_intent_final(1, &IntentStatus::Confirmed { height: 1 }, 100);
        assert_eq!(b.plan(&s, 100), TickAction::Idle);
        assert!(
            matches!(&b.runs[1].status, RunStatus::Skipped { reason } if reason == "period cap")
        );
    }

    #[test]
    fn stops_after_max_periods() {
        let mut b = RunBook::default();
        b.enable(100);
        assert!(matches!(b.plan(&sch(), 102), TickAction::Pay { n: 3, .. }));
        assert_eq!(b.plan(&sch(), 103), TickAction::Finished);
        assert!(!b.enabled);
        assert_eq!(b.plan(&sch(), 104), TickAction::Idle);
    }

    #[test]
    fn open_statuses_keep_the_run_in_flight() {
        let mut b = RunBook::default();
        b.enable(100);
        let (_, abs, to, _) = pay(b.plan(&sch(), 100));
        b.mark_inflight(abs, &to, 1);
        assert!(b
            .on_intent_final(
                1,
                &IntentStatus::Rejected {
                    code: "107".into(),
                    message: "".into()
                },
                100
            )
            .is_none());
        assert!(b
            .on_intent_final(1, &IntentStatus::Superseded { reason: "".into() }, 100)
            .is_none());
        let failed = IntentStatus::Failed {
            code: "107".into(),
            message: "".into(),
            height: 1,
        };
        assert!(
            b.on_intent_final(1, &failed, 100).is_none(),
            "failed bytes may still land"
        );
        assert!(matches!(b.runs[0].status, RunStatus::InFlight { .. }));
        assert!(b
            .on_intent_final(1, &IntentStatus::Dropped { reason: "".into() }, 100)
            .is_some());
        assert!(matches!(b.runs[0].status, RunStatus::Pending { .. }));
    }
}

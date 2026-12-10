//! Payments: lifecycle of money that comes in and goes out.
//!
//! `Payment`: `Received → Swapping{intent} → Swapped{out}` (a dropped swap — nonce taken by
//! another tx — returns it to `Received`; a `Failed` one stays locked, its bytes may still land). The swap output is split by the `SplitRule` into `Accrual`s per partner.
//! `Payout`: an accrual ≥ threshold is moved to `pending{intent}`; Confirmed → `paid`,
//! Dropped → back to `accrued`. Every transition is keyed by tx hash or intent id, so a
//! repeated scan, claim, swap or payout call cannot double-count (idempotency).

use crate::canonical::IncomingTransfer;
use crate::journal::IntentStatus;
use fusion_policy::SplitRule;
use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum PaymentStatus {
    Received,
    Swapping { intent: u64 },
    Swapped { intent: u64, out: Pip },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Payment {
    pub id: u64,
    pub tx_hash: String,
    pub from: Address,
    pub coin: CoinId,
    pub value: Pip,
    pub height: u64,
    pub status: PaymentStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct PendingPayout {
    pub intent: u64,
    pub value: Pip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Accrual {
    pub to: Address,
    pub coin: CoinId,
    pub accrued: Pip,
    pub pending: Option<PendingPayout>,
    pub paid: Pip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum PaymentsError {
    UnknownPayment(u64),
    NotReceived {
        id: u64,
        status: String,
    },
    NoAccrual(String),
    PayoutInFlight {
        to: String,
        intent: u64,
    },
    BelowThreshold {
        to: String,
        accrued: Pip,
        threshold: Pip,
    },
    BadAmount(String),
}

impl core::fmt::Display for PaymentsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PaymentsError::BelowThreshold {
                to,
                accrued,
                threshold,
            } => {
                write!(
                    f,
                    "payout refused: {to} accrued {accrued} < threshold {threshold}"
                )
            }
            other => write!(f, "payments: {other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum IntakeOutcome {
    New(u64),
    AlreadyKnown(u64),
    Ignored(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct PaymentBook {
    /// Only transfers in this coin to the agent's own address are payments.
    pub intake_coin: CoinId,
    /// Scan cursor: heights ≤ cursor were already scanned.
    pub intake_cursor: u64,
    pub payments: Vec<Payment>,
    pub accruals: Vec<Accrual>,
}

impl Default for PaymentBook {
    fn default() -> Self {
        PaymentBook {
            intake_coin: CoinId::BIP,
            intake_cursor: 0,
            payments: vec![],
            accruals: vec![],
        }
    }
}

fn pip(s: &str) -> Result<Pip, PaymentsError> {
    s.parse()
        .map_err(|_| PaymentsError::BadAmount(s.to_string()))
}

impl PaymentBook {
    /// Intake of one on-chain transfer. Dedupe by tx hash; transfers below the cursor are
    /// still accepted when claimed by hash (late claim), never twice.
    pub fn record_incoming(&mut self, t: &IncomingTransfer, own: &Address) -> IntakeOutcome {
        if let Some(p) = self
            .payments
            .iter()
            .find(|p| p.tx_hash.eq_ignore_ascii_case(&t.tx_hash))
        {
            return IntakeOutcome::AlreadyKnown(p.id);
        }
        match Address::parse(&t.to) {
            Ok(to) if to == *own => {}
            _ => return IntakeOutcome::Ignored(format!("{} is not to the agent", t.tx_hash)),
        }
        if CoinId(t.coin) != self.intake_coin {
            return IntakeOutcome::Ignored(format!(
                "{}: coin {} is not the intake coin",
                t.tx_hash, t.coin
            ));
        }
        let (Ok(from), Ok(value)) = (Address::parse(&t.from), pip(&t.value)) else {
            return IntakeOutcome::Ignored(format!("{}: unparsable", t.tx_hash));
        };
        if value == 0 {
            return IntakeOutcome::Ignored(format!("{}: zero value", t.tx_hash));
        }
        let id = self.payments.len() as u64 + 1;
        self.payments.push(Payment {
            id,
            tx_hash: t.tx_hash.clone(),
            from,
            coin: CoinId(t.coin),
            value,
            height: t.height,
            status: PaymentStatus::Received,
        });
        IntakeOutcome::New(id)
    }

    /// Scan result for the window (cursor, to_height]. Moves the cursor forward only.
    pub fn record_scan(
        &mut self,
        to_height: u64,
        transfers: &[IncomingTransfer],
        own: &Address,
    ) -> Vec<IntakeOutcome> {
        let out = transfers
            .iter()
            .map(|t| self.record_incoming(t, own))
            .collect();
        self.intake_cursor = self.intake_cursor.max(to_height);
        out
    }

    pub fn payment(&self, id: u64) -> Result<&Payment, PaymentsError> {
        self.payments
            .iter()
            .find(|p| p.id == id)
            .ok_or(PaymentsError::UnknownPayment(id))
    }

    /// Refuses unless the payment is `Received` (a second call while Swapping/Swapped is refused).
    pub fn ensure_swappable(&self, id: u64) -> Result<&Payment, PaymentsError> {
        let p = self.payment(id)?;
        if p.status != PaymentStatus::Received {
            return Err(PaymentsError::NotReceived {
                id,
                status: format!("{:?}", p.status),
            });
        }
        Ok(p)
    }

    pub fn start_swap(&mut self, id: u64, intent: u64) -> Result<(), PaymentsError> {
        self.ensure_swappable(id)?;
        let p = self
            .payments
            .iter_mut()
            .find(|p| p.id == id)
            .expect("checked");
        p.status = PaymentStatus::Swapping { intent };
        Ok(())
    }

    fn accrual_mut(&mut self, to: Address, coin: CoinId) -> &mut Accrual {
        if let Some(i) = self
            .accruals
            .iter()
            .position(|a| a.to == to && a.coin == coin)
        {
            return &mut self.accruals[i];
        }
        self.accruals.push(Accrual {
            to,
            coin,
            accrued: 0,
            pending: None,
            paid: 0,
        });
        self.accruals.last_mut().expect("pushed")
    }

    /// Accrued amount (excluding pending) ready to pay, if ≥ threshold and nothing in flight.
    pub fn due(&self, rule: &SplitRule) -> Vec<(Address, Pip)> {
        self.accruals
            .iter()
            .filter(|a| a.coin == rule.payout_coin && a.pending.is_none() && rule.is_due(a.accrued))
            .map(|a| (a.to, a.accrued))
            .collect()
    }

    /// Value of the payout to `to` (all accrued), or why not.
    pub fn payout_value(&self, to: &Address, rule: &SplitRule) -> Result<Pip, PaymentsError> {
        let a = self
            .accruals
            .iter()
            .find(|a| a.to == *to && a.coin == rule.payout_coin)
            .ok_or_else(|| PaymentsError::NoAccrual(to.to_string()))?;
        if let Some(p) = &a.pending {
            return Err(PaymentsError::PayoutInFlight {
                to: to.to_string(),
                intent: p.intent,
            });
        }
        if !rule.is_due(a.accrued) {
            return Err(PaymentsError::BelowThreshold {
                to: to.to_string(),
                accrued: a.accrued,
                threshold: rule.threshold,
            });
        }
        Ok(a.accrued)
    }

    pub fn start_payout(
        &mut self,
        to: Address,
        coin: CoinId,
        value: Pip,
        intent: u64,
    ) -> Result<(), PaymentsError> {
        let a = self.accrual_mut(to, coin);
        if let Some(p) = &a.pending {
            return Err(PaymentsError::PayoutInFlight {
                to: to.to_string(),
                intent: p.intent,
            });
        }
        if a.accrued < value {
            return Err(PaymentsError::BadAmount(format!(
                "payout {value} > accrued {}",
                a.accrued
            )));
        }
        a.accrued -= value;
        a.pending = Some(PendingPayout { intent, value });
        Ok(())
    }

    /// Called after the journal reached a final status for `intent`. `tx_return` = swap output.
    /// Returns a short description of what changed (for logs), None if the intent is unrelated.
    pub fn on_intent_final(
        &mut self,
        intent: u64,
        status: &IntentStatus,
        tx_return: &str,
        rule: &SplitRule,
    ) -> Option<String> {
        let confirmed = status.pays();
        let dropped = status.releases();
        if !confirmed && !dropped {
            return None;
        }
        if let Some(p) = self
            .payments
            .iter_mut()
            .find(|p| p.status == PaymentStatus::Swapping { intent })
        {
            let id = p.id;
            if dropped {
                p.status = PaymentStatus::Received;
                return Some(format!("payment {id}: swap dropped, back to Received"));
            }
            // An empty or unreadable `tx.return` is not "0 bought": keep the payment Swapping
            // and let the next reconcile read it again. Never credit a guess.
            let Ok(out) = tx_return.parse::<Pip>() else {
                return Some(format!("payment {id}: swap confirmed but tx.return {tx_return:?} is unreadable; reconcile again"));
            };
            p.status = PaymentStatus::Swapped { intent, out };
            let parts = rule.split(out);
            for (to, v) in &parts {
                self.accrual_mut(*to, rule.payout_coin).accrued += v;
            }
            return Some(format!("payment {id}: swapped → {out}, accrued {parts:?}"));
        }
        if let Some(a) = self
            .accruals
            .iter_mut()
            .find(|a| a.pending.as_ref().map(|p| p.intent) == Some(intent))
        {
            let p = a.pending.take().expect("matched");
            if confirmed {
                a.paid += p.value;
                return Some(format!("payout {} → {} paid", p.value, a.to));
            }
            a.accrued += p.value;
            return Some(format!(
                "payout {} → {} dropped, back to accrued",
                p.value, a.to
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusion_policy::Share;

    const OWN: Address = Address([0xc8; 20]);
    const A: Address = Address([0xa; 20]);
    const B: Address = Address([0xb; 20]);

    fn rule() -> SplitRule {
        SplitRule {
            payout_coin: CoinId(1993),
            shares: vec![Share { to: A, bps: 7_000 }, Share { to: B, bps: 3_000 }],
            threshold: 1_000,
        }
    }

    fn tr(hash: &str, value: &str, coin: u32, to: Address) -> IncomingTransfer {
        IncomingTransfer {
            tx_hash: hash.into(),
            height: 10,
            from: Address([5; 20]).to_string(),
            to: to.to_string(),
            coin,
            value: value.into(),
        }
    }

    #[test]
    fn intake_dedupes_and_filters() {
        let mut b = PaymentBook::default();
        assert_eq!(
            b.record_incoming(&tr("Mt1", "300", 0, OWN), &OWN),
            IntakeOutcome::New(1)
        );
        assert_eq!(
            b.record_incoming(&tr("MT1", "300", 0, OWN), &OWN),
            IntakeOutcome::AlreadyKnown(1),
            "same hash, any case"
        );
        assert!(matches!(
            b.record_incoming(&tr("Mt2", "1", 1993, OWN), &OWN),
            IntakeOutcome::Ignored(_)
        ));
        assert!(matches!(
            b.record_incoming(&tr("Mt3", "1", 0, A), &OWN),
            IntakeOutcome::Ignored(_)
        ));
        let r = b.record_scan(
            50,
            &[tr("Mt1", "300", 0, OWN), tr("Mt4", "7", 0, OWN)],
            &OWN,
        );
        assert_eq!(
            r,
            vec![IntakeOutcome::AlreadyKnown(1), IntakeOutcome::New(2)]
        );
        assert_eq!(b.intake_cursor, 50);
        b.record_scan(40, &[], &OWN);
        assert_eq!(b.intake_cursor, 50, "cursor never moves back");
    }

    #[test]
    fn full_cycle_with_threshold() {
        let mut b = PaymentBook::default();
        b.record_incoming(&tr("Mt1", "300", 0, OWN), &OWN);
        b.start_swap(1, 7).unwrap();
        assert!(
            b.start_swap(1, 8).is_err(),
            "no second swap for one payment"
        );
        assert!(b.ensure_swappable(1).is_err());
        // swap confirmed, 2 000 out → A 1 400, B 600
        b.on_intent_final(7, &IntentStatus::Confirmed { height: 1 }, "2000", &rule())
            .unwrap();
        assert_eq!(b.due(&rule()), vec![(A, 1_400)], "B below threshold");
        assert!(matches!(
            b.payout_value(&B, &rule()),
            Err(PaymentsError::BelowThreshold { .. })
        ));
        let v = b.payout_value(&A, &rule()).unwrap();
        b.start_payout(A, CoinId(1993), v, 9).unwrap();
        assert!(matches!(
            b.payout_value(&A, &rule()),
            Err(PaymentsError::PayoutInFlight { .. })
        ));
        // payout dropped (nonce taken) → back to accrued; retry confirmed → paid
        b.on_intent_final(
            9,
            &IntentStatus::Dropped {
                reason: "nonce taken".into(),
            },
            "",
            &rule(),
        )
        .unwrap();
        assert_eq!(b.payout_value(&A, &rule()).unwrap(), 1_400);
        b.start_payout(A, CoinId(1993), 1_400, 10).unwrap();
        b.on_intent_final(10, &IntentStatus::Confirmed { height: 2 }, "", &rule())
            .unwrap();
        assert!(
            b.on_intent_final(10, &IntentStatus::Confirmed { height: 2 }, "", &rule())
                .is_none(),
            "second final event is a no-op"
        );
        let a = b.accruals.iter().find(|x| x.to == A).unwrap();
        assert_eq!((a.accrued, a.paid), (0, 1_400));
        // second payment pushes B over threshold
        b.record_incoming(&tr("Mt2", "300", 0, OWN), &OWN);
        b.start_swap(2, 11).unwrap();
        b.on_intent_final(11, &IntentStatus::Confirmed { height: 3 }, "2001", &rule())
            .unwrap();
        assert_eq!(b.due(&rule()), vec![(A, 1_401), (B, 1_200)]);
    }

    #[test]
    fn dropped_swap_returns_payment() {
        let mut b = PaymentBook::default();
        b.record_incoming(&tr("Mt1", "300", 0, OWN), &OWN);
        b.start_swap(1, 3).unwrap();
        assert!(b
            .on_intent_final(3, &IntentStatus::Submitted, "", &rule())
            .is_none());
        b.on_intent_final(
            3,
            &IntentStatus::Dropped {
                reason: "nonce taken".into(),
            },
            "",
            &rule(),
        )
        .unwrap();
        assert!(b.ensure_swappable(1).is_ok());
        assert!(b.accruals.is_empty());
    }

    #[test]
    fn unreadable_swap_return_is_not_credited_as_zero() {
        let mut b = PaymentBook::default();
        b.record_incoming(&tr("Mt1", "300", 0, OWN), &OWN);
        b.start_swap(1, 3).unwrap();
        for bad in ["", "abc"] {
            let msg = b
                .on_intent_final(3, &IntentStatus::Confirmed { height: 1 }, bad, &rule())
                .expect("reported");
            assert!(msg.contains("reconcile"), "{msg}");
            assert_eq!(
                b.payment(1).unwrap().status,
                PaymentStatus::Swapping { intent: 3 },
                "stays open for a new reconcile"
            );
            assert!(b.accruals.is_empty(), "nothing credited");
        }
        b.on_intent_final(3, &IntentStatus::Confirmed { height: 1 }, "2000", &rule())
            .unwrap();
        assert!(matches!(
            b.payment(1).unwrap().status,
            PaymentStatus::Swapped { out: 2000, .. }
        ));
    }

    #[test]
    fn open_statuses_do_not_release_a_payout() {
        let mut b = PaymentBook::default();
        b.record_incoming(&tr("Mt1", "300", 0, OWN), &OWN);
        b.start_swap(1, 3).unwrap();
        for st in [
            IntentStatus::Rejected {
                code: "107".into(),
                message: "".into(),
            },
            IntentStatus::Superseded { reason: "".into() },
            IntentStatus::Failed {
                code: "302".into(),
                message: "".into(),
                height: 1,
            },
        ] {
            assert!(b.on_intent_final(3, &st, "", &rule()).is_none());
        }
        assert!(b
            .on_intent_final(
                3,
                &IntentStatus::Dropped {
                    reason: "nonce taken".into()
                },
                "",
                &rule()
            )
            .is_some());
        assert!(b.ensure_swappable(1).is_ok());
    }
}

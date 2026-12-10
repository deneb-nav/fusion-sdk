//! Scenario 2 — invoice lifecycle: register once, optionally approve, pay once.
//!
//! `Open → Paying{intent} → Paid{intent}`; the invoice returns to `Open` only when its intent is
//! `Dropped` (another transaction took the nonce, so these bytes can never land). A `Failed` one
//! keeps it `Paying`: on Minter its bytes stay valid. Retry = re-broadcast of the same bytes, never
//! a second signature: `Paid` is terminal and `Paying` blocks one. Invoice ids are the dedup key.

use crate::journal::IntentStatus;
use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

pub const MAX_ID_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum InvoiceState {
    Open,
    Paying { intent: u64 },
    Paid { intent: u64 },
    Rejected { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Invoice {
    pub id: String,
    pub vendor: Address,
    pub coin: CoinId,
    pub amount: Pip,
    pub needs_approval: bool,
    pub approved: bool,
    pub state: InvoiceState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum InvoiceError {
    BadId(String),
    DuplicateId(String),
    Unknown(String),
    NeedsApproval(String),
    AlreadyPaid(String),
    PaymentInFlight { id: String, intent: u64 },
    Rejected(String),
    NotApprovable(String),
}

impl core::fmt::Display for InvoiceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            InvoiceError::BadId(i) => write!(
                f,
                "invoice id {i:?}: 1..={MAX_ID_LEN} chars of [A-Za-z0-9_.-]"
            ),
            InvoiceError::DuplicateId(i) => write!(
                f,
                "invoice {i} already registered (pay once: ids are unique)"
            ),
            InvoiceError::Unknown(i) => write!(f, "invoice {i} not found"),
            InvoiceError::NeedsApproval(i) => write!(
                f,
                "invoice {i} is above the approval threshold and is not approved"
            ),
            InvoiceError::AlreadyPaid(i) => write!(f, "invoice {i} is already paid"),
            InvoiceError::PaymentInFlight { id, intent } => {
                write!(f, "invoice {id}: payment in flight (intent {intent})")
            }
            InvoiceError::Rejected(i) => write!(f, "invoice {i} was rejected"),
            InvoiceError::NotApprovable(i) => write!(f, "invoice {i} does not wait for approval"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct InvoiceBook {
    pub invoices: Vec<Invoice>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

impl InvoiceBook {
    pub fn get(&self, id: &str) -> Result<&Invoice, InvoiceError> {
        self.invoices
            .iter()
            .find(|i| i.id == id)
            .ok_or_else(|| InvoiceError::Unknown(id.to_string()))
    }

    fn get_mut(&mut self, id: &str) -> Result<&mut Invoice, InvoiceError> {
        self.invoices
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| InvoiceError::Unknown(id.to_string()))
    }

    /// Dedup by id, regardless of the other fields: the same id with another amount or vendor
    /// is still refused.
    pub fn register(
        &mut self,
        id: &str,
        vendor: Address,
        coin: CoinId,
        amount: Pip,
        needs_approval: bool,
    ) -> Result<(), InvoiceError> {
        if !valid_id(id) {
            return Err(InvoiceError::BadId(id.to_string()));
        }
        if self.invoices.iter().any(|i| i.id == id) {
            return Err(InvoiceError::DuplicateId(id.to_string()));
        }
        self.invoices.push(Invoice {
            id: id.to_string(),
            vendor,
            coin,
            amount,
            needs_approval,
            approved: false,
            state: InvoiceState::Open,
        });
        Ok(())
    }

    pub fn approve(&mut self, id: &str) -> Result<(), InvoiceError> {
        let i = self.get_mut(id)?;
        if i.state != InvoiceState::Open || !i.needs_approval || i.approved {
            return Err(InvoiceError::NotApprovable(id.to_string()));
        }
        i.approved = true;
        Ok(())
    }

    pub fn reject(&mut self, id: &str, reason: &str) -> Result<(), InvoiceError> {
        let i = self.get_mut(id)?;
        match &i.state {
            InvoiceState::Paid { .. } => Err(InvoiceError::AlreadyPaid(id.to_string())),
            InvoiceState::Paying { intent } => Err(InvoiceError::PaymentInFlight {
                id: id.to_string(),
                intent: *intent,
            }),
            _ => {
                i.state = InvoiceState::Rejected {
                    reason: reason.chars().take(64).collect(),
                };
                Ok(())
            }
        }
    }

    /// The invoice may be paid now (no side effects).
    pub fn ensure_payable(&self, id: &str) -> Result<&Invoice, InvoiceError> {
        let i = self.get(id)?;
        match &i.state {
            InvoiceState::Paid { .. } => Err(InvoiceError::AlreadyPaid(id.to_string())),
            InvoiceState::Paying { intent } => Err(InvoiceError::PaymentInFlight {
                id: id.to_string(),
                intent: *intent,
            }),
            InvoiceState::Rejected { .. } => Err(InvoiceError::Rejected(id.to_string())),
            InvoiceState::Open if i.needs_approval && !i.approved => {
                Err(InvoiceError::NeedsApproval(id.to_string()))
            }
            InvoiceState::Open => Ok(i),
        }
    }

    pub fn start_paying(&mut self, id: &str, intent: u64) -> Result<(), InvoiceError> {
        self.ensure_payable(id)?;
        self.get_mut(id)?.state = InvoiceState::Paying { intent };
        Ok(())
    }

    /// Journal reached a final status for `intent`. No-op for unrelated intents and repeats.
    pub fn on_intent_final(&mut self, intent: u64, status: &IntentStatus) -> Option<String> {
        let i = self
            .invoices
            .iter_mut()
            .find(|i| i.state == InvoiceState::Paying { intent })?;
        if status.pays() {
            i.state = InvoiceState::Paid { intent };
            Some(format!("invoice {} paid (intent {intent})", i.id))
        } else if status.releases() {
            i.state = InvoiceState::Open;
            Some(format!("invoice {} payment dropped, open again", i.id))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const V: Address = Address([1; 20]);

    #[test]
    fn dedup_and_ids() {
        let mut b = InvoiceBook::default();
        b.register("inv-1", V, CoinId::BIP, 5, false).unwrap();
        assert_eq!(
            b.register("inv-1", V, CoinId::BIP, 6, false),
            Err(InvoiceError::DuplicateId("inv-1".into())),
            "same id, other amount"
        );
        assert!(matches!(
            b.register("", V, CoinId::BIP, 1, false),
            Err(InvoiceError::BadId(_))
        ));
        assert!(matches!(
            b.register("a b", V, CoinId::BIP, 1, false),
            Err(InvoiceError::BadId(_))
        ));
        assert!(matches!(
            b.register(&"x".repeat(33), V, CoinId::BIP, 1, false),
            Err(InvoiceError::BadId(_))
        ));
    }

    #[test]
    fn pay_once() {
        let mut b = InvoiceBook::default();
        b.register("a", V, CoinId::BIP, 5, false).unwrap();
        b.start_paying("a", 7).unwrap();
        assert_eq!(
            b.start_paying("a", 8),
            Err(InvoiceError::PaymentInFlight {
                id: "a".into(),
                intent: 7
            })
        );
        assert!(b.on_intent_final(7, &IntentStatus::Submitted).is_none());
        b.on_intent_final(7, &IntentStatus::Confirmed { height: 1 })
            .unwrap();
        assert_eq!(
            b.ensure_payable("a").err(),
            Some(InvoiceError::AlreadyPaid("a".into()))
        );
        assert!(
            b.on_intent_final(7, &IntentStatus::Confirmed { height: 1 })
                .is_none(),
            "repeat is a no-op"
        );
        assert!(
            b.on_intent_final(7, &IntentStatus::Dropped { reason: "".into() })
                .is_none(),
            "paid is terminal"
        );
        assert!(b.reject("a", "x").is_err());
    }

    #[test]
    fn failed_payment_stays_paying_until_dropped() {
        let mut b = InvoiceBook::default();
        b.register("a", V, CoinId::BIP, 5, false).unwrap();
        b.start_paying("a", 1).unwrap();
        let failed = IntentStatus::Failed {
            code: "107".into(),
            message: "".into(),
            height: 1,
        };
        assert!(b.on_intent_final(1, &failed).is_none());
        assert_eq!(
            b.ensure_payable("a").err(),
            Some(InvoiceError::PaymentInFlight {
                id: "a".into(),
                intent: 1
            }),
            "failed bytes may still land: no second signature"
        );
        b.on_intent_final(1, &IntentStatus::Dropped { reason: "".into() })
            .unwrap();
        b.start_paying("a", 2).unwrap();
    }

    #[test]
    fn approval_flow() {
        let mut b = InvoiceBook::default();
        b.register("big", V, CoinId::BIP, 15, true).unwrap();
        b.register("small", V, CoinId::BIP, 1, false).unwrap();
        assert_eq!(
            b.start_paying("big", 1),
            Err(InvoiceError::NeedsApproval("big".into()))
        );
        assert!(b.approve("small").is_err(), "nothing to approve");
        b.approve("big").unwrap();
        assert!(b.approve("big").is_err(), "approve once");
        b.start_paying("big", 1).unwrap();
        b.register("r", V, CoinId::BIP, 1, false).unwrap();
        b.reject("r", "wrong amount").unwrap();
        assert_eq!(
            b.start_paying("r", 2),
            Err(InvoiceError::Rejected("r".into()))
        );
        assert!(matches!(b.get("none"), Err(InvoiceError::Unknown(_))));
    }

    #[test]
    fn open_statuses_keep_the_invoice_paying() {
        let mut b = InvoiceBook::default();
        b.register("a", V, CoinId::BIP, 5, false).unwrap();
        b.start_paying("a", 7).unwrap();
        assert!(b
            .on_intent_final(
                7,
                &IntentStatus::Rejected {
                    code: "107".into(),
                    message: "".into()
                }
            )
            .is_none());
        assert!(b
            .on_intent_final(7, &IntentStatus::Superseded { reason: "".into() })
            .is_none());
        let failed = IntentStatus::Failed {
            code: "107".into(),
            message: "".into(),
            height: 1,
        };
        assert!(b.on_intent_final(7, &failed).is_none());
        assert!(
            b.start_paying("a", 8).is_err(),
            "no second payment while old bytes may land"
        );
        assert!(b
            .on_intent_final(7, &IntentStatus::Dropped { reason: "".into() })
            .is_some());
        assert!(b.start_paying("a", 8).is_ok());
    }
}

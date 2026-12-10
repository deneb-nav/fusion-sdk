//! Scenario 2 — service payments: which vendors may be paid, and how much per vendor/total.

use crate::policy::{Operation, Policy};
use crate::split::RulesError;
use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

/// A budget "month" is 30 days of IC time (`day / 30`). Calendar months are a UI concern.
pub const DAYS_PER_BUDGET_MONTH: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Vendor {
    pub address: Address,
    pub name: String,
    /// per-vendor budget, pip of `VendorPolicy::coin`
    pub daily: Pip,
    pub monthly: Pip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct VendorPolicy {
    /// Invoices are paid in this coin only.
    pub coin: CoinId,
    /// Per-vendor allowlist with budgets. Deny by default: empty = nobody can be paid.
    pub vendors: Vec<Vendor>,
    pub total_daily: Pip,
    pub total_monthly: Pip,
    /// An invoice with amount > threshold needs controller approval before payment. 0 = off.
    pub approval_threshold: Pip,
}

impl Default for VendorPolicy {
    fn default() -> Self {
        VendorPolicy {
            coin: CoinId::BIP,
            vendors: vec![],
            total_daily: 0,
            total_monthly: 0,
            approval_threshold: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum VendorViolation {
    UnknownVendor {
        vendor: Address,
    },
    WrongCoin {
        coin: CoinId,
    },
    ZeroAmount,
    OverVendorDaily {
        vendor: Address,
        limit: Pip,
        spent: Pip,
        amount: Pip,
    },
    OverVendorMonthly {
        vendor: Address,
        limit: Pip,
        spent: Pip,
        amount: Pip,
    },
    OverTotalDaily {
        limit: Pip,
        spent: Pip,
        amount: Pip,
    },
    OverTotalMonthly {
        limit: Pip,
        spent: Pip,
        amount: Pip,
    },
}

impl core::fmt::Display for VendorViolation {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "vendor budget refused: ")?;
        match self {
            VendorViolation::UnknownVendor { vendor } => write!(f, "{vendor} is not a vendor"),
            VendorViolation::WrongCoin { coin } => {
                write!(f, "coin {} is not the service coin", coin.0)
            }
            VendorViolation::ZeroAmount => write!(f, "zero amount"),
            VendorViolation::OverVendorDaily {
                vendor,
                limit,
                spent,
                amount,
            } => write!(
                f,
                "{vendor}: today {spent} + {amount} > vendor daily {limit}"
            ),
            VendorViolation::OverVendorMonthly {
                vendor,
                limit,
                spent,
                amount,
            } => write!(
                f,
                "{vendor}: month {spent} + {amount} > vendor monthly {limit}"
            ),
            VendorViolation::OverTotalDaily {
                limit,
                spent,
                amount,
            } => write!(f, "total today {spent} + {amount} > total daily {limit}"),
            VendorViolation::OverTotalMonthly {
                limit,
                spent,
                amount,
            } => write!(f, "total month {spent} + {amount} > total monthly {limit}"),
        }
    }
}

/// Spend per vendor in the current day and budget month. Recorded when an invoice is signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct VendorLedger {
    pub day: u64,
    pub month: u64,
    pub daily: Vec<(Address, Pip)>,
    pub monthly: Vec<(Address, Pip)>,
}

fn sum(v: &[(Address, Pip)]) -> Pip {
    v.iter().fold(0, |a, (_, x)| a.saturating_add(*x))
}

fn of(v: &[(Address, Pip)], a: &Address) -> Pip {
    v.iter().find(|(k, _)| k == a).map(|(_, x)| *x).unwrap_or(0)
}

fn add(v: &mut Vec<(Address, Pip)>, a: Address, x: Pip) {
    match v.iter_mut().find(|(k, _)| *k == a) {
        Some((_, y)) => *y = y.saturating_add(x),
        None => v.push((a, x)),
    }
}

/// Daily and monthly spend per vendor. A stale window is an empty list.
type VendorWindowSpend = (Vec<(Address, Pip)>, Vec<(Address, Pip)>);

impl VendorLedger {
    fn roll(&mut self, day: u64) {
        if day != self.day {
            self.day = day;
            self.daily.clear();
        }
        let month = day / DAYS_PER_BUDGET_MONTH;
        if month != self.month {
            self.month = month;
            self.monthly.clear();
        }
    }

    /// Read view valid for `day` (a stale window counts as zero).
    fn view(&self, day: u64) -> VendorWindowSpend {
        let d = if day == self.day {
            self.daily.clone()
        } else {
            vec![]
        };
        let m = if day / DAYS_PER_BUDGET_MONTH == self.month {
            self.monthly.clone()
        } else {
            vec![]
        };
        (d, m)
    }

    pub fn record(&mut self, day: u64, vendor: Address, amount: Pip) {
        self.roll(day);
        add(&mut self.daily, vendor, amount);
        add(&mut self.monthly, vendor, amount);
    }

    /// Book every vendor transfer of a signed operation (Send, Multisend, invoice payment).
    /// Called once, right after the signature, in the same state update as the journal insert.
    pub fn record_operation(&mut self, policy: &VendorPolicy, day: u64, op: &Operation) {
        for (to, _, value) in policy.vendor_items(op) {
            self.record(day, to, value);
        }
    }

    pub fn spent_today(&self, day: u64) -> Pip {
        self.view(day).0.iter().map(|(_, x)| *x).sum()
    }
}

impl VendorPolicy {
    pub fn vendor(&self, a: &Address) -> Option<&Vendor> {
        self.vendors.iter().find(|v| v.address == *a)
    }

    pub fn needs_approval(&self, amount: Pip) -> bool {
        self.approval_threshold > 0 && amount > self.approval_threshold
    }

    /// Registration gate: known vendor, service coin, non-zero.
    pub fn check_registration(
        &self,
        vendor: &Address,
        coin: CoinId,
        amount: Pip,
    ) -> Result<(), VendorViolation> {
        if amount == 0 {
            return Err(VendorViolation::ZeroAmount);
        }
        if coin != self.coin {
            return Err(VendorViolation::WrongCoin { coin });
        }
        self.vendor(vendor)
            .map(|_| ())
            .ok_or(VendorViolation::UnknownVendor { vendor: *vendor })
    }

    /// Payment gate: budgets per vendor and in total, day and month.
    pub fn check_payment(
        &self,
        ledger: &VendorLedger,
        day: u64,
        vendor: &Address,
        coin: CoinId,
        amount: Pip,
    ) -> Result<(), VendorViolation> {
        self.check_registration(vendor, coin, amount)?;
        let v = self.vendor(vendor).expect("checked");
        let (d, m) = ledger.view(day);
        let (vd, vm) = (of(&d, vendor), of(&m, vendor));
        if vd.saturating_add(amount) > v.daily {
            return Err(VendorViolation::OverVendorDaily {
                vendor: *vendor,
                limit: v.daily,
                spent: vd,
                amount,
            });
        }
        if vm.saturating_add(amount) > v.monthly {
            return Err(VendorViolation::OverVendorMonthly {
                vendor: *vendor,
                limit: v.monthly,
                spent: vm,
                amount,
            });
        }
        let (td, tm) = (sum(&d), sum(&m));
        if td.saturating_add(amount) > self.total_daily {
            return Err(VendorViolation::OverTotalDaily {
                limit: self.total_daily,
                spent: td,
                amount,
            });
        }
        if tm.saturating_add(amount) > self.total_monthly {
            return Err(VendorViolation::OverTotalMonthly {
                limit: self.total_monthly,
                spent: tm,
                amount,
            });
        }
        Ok(())
    }

    /// Sequential budget check for a batch of payments (one Multisend). Each item is checked
    /// against the ledger plus the previous items of the same batch, so two invoices to one
    /// vendor in one transaction cannot sneak past the daily cap.
    pub fn check_batch(
        &self,
        ledger: &VendorLedger,
        day: u64,
        items: &[(Address, CoinId, Pip)],
    ) -> Result<(), VendorViolation> {
        let mut forecast = ledger.clone();
        for (to, coin, value) in items {
            self.check_payment(&forecast, day, to, *coin, *value)?;
            forecast.record(day, *to, *value);
        }
        Ok(())
    }

    /// Transfers of `op` whose recipient is a known vendor. Budgets apply to every outgoing
    /// transfer to a vendor, whatever path signed it (invoice, manual send, Multisend, run).
    pub fn vendor_items(&self, op: &Operation) -> Vec<(Address, CoinId, Pip)> {
        let all: Vec<(Address, CoinId, Pip)> = match op {
            Operation::Payout { to, coin, value } => vec![(*to, *coin, *value)],
            Operation::Multisend { items } => {
                items.iter().map(|t| (t.to, t.coin, t.value)).collect()
            }
            Operation::Swap { .. } => vec![],
        };
        all.into_iter()
            .filter(|(to, _, _)| self.vendor(to).is_some())
            .collect()
    }

    /// Budget gate for a whole operation (all vendor items counted together).
    pub fn check_operation(
        &self,
        ledger: &VendorLedger,
        day: u64,
        op: &Operation,
    ) -> Result<(), VendorViolation> {
        let items = self.vendor_items(op);
        if items.is_empty() {
            return Ok(());
        }
        self.check_batch(ledger, day, &items)
    }

    /// Cross-check with the base policy: every vendor must be on the payout allowlist and the
    /// service coin must have a limit, otherwise the vendor could never be paid (or worse,
    /// the two lists would drift apart).
    pub fn validate(&self, policy: &Policy) -> Result<(), RulesError> {
        let bad = |m: String| Err(RulesError::Invalid(m));
        for (i, v) in self.vendors.iter().enumerate() {
            if self.vendors[..i].iter().any(|o| o.address == v.address) {
                return bad(format!("duplicate vendor {}", v.address));
            }
            if !policy.payout_allowlist.contains(&v.address) {
                return bad(format!(
                    "vendor {} is not in the payout allowlist",
                    v.address
                ));
            }
            if v.daily > v.monthly {
                return bad(format!("vendor {}: daily budget above monthly", v.address));
            }
            if v.name.is_empty() || v.name.len() > 64 {
                return bad(format!("vendor {}: name 1..=64 bytes", v.address));
            }
        }
        if self.total_daily > self.total_monthly {
            return bad("total daily budget above total monthly".into());
        }
        if !self.vendors.is_empty() && policy.limit(self.coin).is_none() {
            return bad(format!(
                "service coin {} has no limit in the policy",
                self.coin.0
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::CoinLimit;
    const BIP: Pip = 1_000_000_000_000_000_000;
    const A: Address = Address([1; 20]);
    const B: Address = Address([2; 20]);

    fn vp() -> VendorPolicy {
        VendorPolicy {
            coin: CoinId::BIP,
            vendors: vec![
                Vendor {
                    address: A,
                    name: "host".into(),
                    daily: 5 * BIP,
                    monthly: 20 * BIP,
                },
                Vendor {
                    address: B,
                    name: "api".into(),
                    daily: 15 * BIP,
                    monthly: 30 * BIP,
                },
            ],
            total_daily: 20 * BIP,
            total_monthly: 40 * BIP,
            approval_threshold: 10 * BIP,
        }
    }

    #[test]
    fn registration_gate() {
        let p = vp();
        assert_eq!(
            p.check_registration(&Address([9; 20]), CoinId::BIP, 1),
            Err(VendorViolation::UnknownVendor {
                vendor: Address([9; 20])
            })
        );
        assert_eq!(
            p.check_registration(&A, CoinId(1993), 1),
            Err(VendorViolation::WrongCoin { coin: CoinId(1993) })
        );
        assert_eq!(
            p.check_registration(&A, CoinId::BIP, 0),
            Err(VendorViolation::ZeroAmount)
        );
        assert!(
            p.check_registration(&A, CoinId::BIP, 999 * BIP).is_ok(),
            "budgets are checked at payment time"
        );
        assert_eq!(
            VendorPolicy::default().check_registration(&A, CoinId::BIP, 1),
            Err(VendorViolation::UnknownVendor { vendor: A })
        );
    }

    #[test]
    fn approval_threshold() {
        let p = vp();
        assert!(
            !p.needs_approval(10 * BIP),
            "exactly at the threshold: no approval"
        );
        assert!(p.needs_approval(10 * BIP + 1));
        assert!(
            !VendorPolicy::default().needs_approval(u128::MAX),
            "0 = off"
        );
    }

    #[test]
    fn budgets_day_month_total() {
        let p = vp();
        let mut l = VendorLedger::default();
        assert!(p.check_payment(&l, 100, &A, CoinId::BIP, 3 * BIP).is_ok());
        l.record(100, A, 3 * BIP);
        assert!(matches!(
            p.check_payment(&l, 100, &A, CoinId::BIP, 3 * BIP),
            Err(VendorViolation::OverVendorDaily { .. })
        ));
        assert!(
            p.check_payment(&l, 100, &A, CoinId::BIP, 2 * BIP).is_ok(),
            "exactly at daily"
        );
        // next day, same month: daily resets, monthly keeps
        assert!(p.check_payment(&l, 101, &A, CoinId::BIP, 5 * BIP).is_ok());
        l.record(101, A, 5 * BIP);
        l.record(102, A, 5 * BIP);
        l.record(103, A, 5 * BIP); // 3+5+5+5 = 18
        assert!(matches!(
            p.check_payment(&l, 104, &A, CoinId::BIP, 3 * BIP),
            Err(VendorViolation::OverVendorMonthly { .. })
        ));
        // new budget month: monthly resets
        assert!(p
            .check_payment(&l, 100 + 30, &A, CoinId::BIP, 3 * BIP)
            .is_ok());
        // total daily: B 15 + A 5 = 20 ok, + anything more refused
        let mut l = VendorLedger::default();
        l.record(200, B, 15 * BIP);
        assert!(p.check_payment(&l, 200, &A, CoinId::BIP, 5 * BIP).is_ok());
        l.record(200, A, 5 * BIP);
        let mut p2 = p.clone();
        p2.vendors[0].daily = 6 * BIP;
        assert!(matches!(
            p2.check_payment(&l, 200, &A, CoinId::BIP, BIP),
            Err(VendorViolation::OverTotalDaily { .. })
        ));
        let mut p3 = p.clone();
        p3.total_daily = 100 * BIP;
        p3.vendors[1].daily = 40 * BIP;
        p3.vendors[1].monthly = 40 * BIP;
        let mut l = VendorLedger::default();
        l.record(300, B, 39 * BIP);
        assert!(matches!(
            p3.check_payment(&l, 300, &A, CoinId::BIP, 2 * BIP),
            Err(VendorViolation::OverTotalMonthly { .. })
        ));
    }

    #[test]
    fn validate_against_policy() {
        let mut pol = Policy::default();
        pol.limits.push(CoinLimit {
            coin: CoinId::BIP,
            per_tx: 1,
            daily: 1,
        });
        let p = vp();
        assert!(
            matches!(p.validate(&pol), Err(RulesError::Invalid(m)) if m.contains("not in the payout allowlist"))
        );
        pol.payout_allowlist = vec![A, B];
        assert!(p.validate(&pol).is_ok());
        let mut q = vp();
        q.vendors[1].address = A;
        assert!(q.validate(&pol).is_err());
        let mut q = vp();
        q.vendors[0].daily = 99 * BIP;
        assert!(q.validate(&pol).is_err());
        pol.limits.clear();
        assert!(p.validate(&pol).is_err(), "service coin without a limit");
    }

    #[test]
    fn check_batch_counts_items_together() {
        let p = vp();
        let l = VendorLedger::default();
        // host daily 5 BIP: two 3 BIP invoices in one batch must fail on the second
        let items = [(A, CoinId::BIP, 3 * BIP), (A, CoinId::BIP, 3 * BIP)];
        assert!(matches!(
            p.check_batch(&l, 1, &items),
            Err(VendorViolation::OverVendorDaily { .. })
        ));
        let ok = [(A, CoinId::BIP, 2 * BIP), (B, CoinId::BIP, 2 * BIP)];
        assert_eq!(p.check_batch(&l, 1, &ok), Ok(()));
        assert_eq!(l, VendorLedger::default(), "check_batch is a dry-run");
    }

    #[test]
    fn operation_budgets_accumulate_across_batches() {
        use crate::{Operation, Transfer};
        let p = VendorPolicy {
            coin: CoinId::BIP,
            vendors: vec![Vendor {
                address: Address([2; 20]),
                name: "api".into(),
                daily: 5,
                monthly: 20,
            }],
            total_daily: 5,
            total_monthly: 20,
            approval_threshold: 0,
        };
        let v = Address([2; 20]);
        let other = Address([1; 20]);
        let batch = Operation::Multisend {
            items: vec![
                Transfer {
                    to: v,
                    coin: CoinId::BIP,
                    value: 4,
                },
                Transfer {
                    to: other,
                    coin: CoinId::BIP,
                    value: 9,
                },
            ],
        };
        assert_eq!(
            p.vendor_items(&batch),
            vec![(v, CoinId::BIP, 4)],
            "only vendor recipients count"
        );
        let mut l = VendorLedger::default();
        p.check_operation(&l, 1, &batch).unwrap();
        l.record_operation(&p, 1, &batch);
        assert!(
            matches!(
                p.check_operation(&l, 1, &batch),
                Err(VendorViolation::OverVendorDaily { .. })
            ),
            "second batch over the daily budget"
        );
        let send = Operation::Payout {
            to: v,
            coin: CoinId::BIP,
            value: 2,
        };
        assert!(
            p.check_operation(&l, 1, &send).is_err(),
            "a plain send to a vendor counts too"
        );
        assert!(
            p.check_operation(
                &l,
                1,
                &Operation::Payout {
                    to: other,
                    coin: CoinId::BIP,
                    value: 9
                }
            )
            .is_ok(),
            "non-vendor unaffected"
        );
        assert!(
            p.check_operation(&l, 2, &batch).is_ok(),
            "next day resets the daily window"
        );
    }
}

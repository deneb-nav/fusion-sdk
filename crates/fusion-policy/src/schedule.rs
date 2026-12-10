//! Scenario 3 — recurring payouts: who is paid how much each period.

use crate::policy::{Policy, BPS};
use crate::split::RulesError;
use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum ShareKind {
    /// fixed amount per period, pip
    Fixed(Pip),
    /// bps of the schedule `pool` per period
    ShareBps(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Recipient {
    pub to: Address,
    pub kind: ShareKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Schedule {
    pub coin: CoinId,
    /// Period length in seconds of IC time. A period is `floor(time / period_secs)`.
    pub period_secs: u64,
    /// Amount that `ShareBps` recipients split each period.
    pub pool: Pip,
    /// Hard cap of everything paid (or in flight) in one period.
    pub period_cap: Pip,
    pub recipients: Vec<Recipient>,
    /// The runner stops itself after this many periods (cycles safety). 0 = never runs.
    pub max_periods: u32,
}

impl Default for Schedule {
    /// Deny by default: nobody, never.
    fn default() -> Self {
        Schedule {
            coin: CoinId::BIP,
            period_secs: 3600,
            pool: 0,
            period_cap: 0,
            recipients: vec![],
            max_periods: 0,
        }
    }
}

pub const MIN_PERIOD_SECS: u64 = 60;

impl Schedule {
    pub fn amount_of(&self, r: &Recipient) -> Pip {
        match r.kind {
            ShareKind::Fixed(v) => v,
            ShareKind::ShareBps(b) => {
                self.pool / BPS * b as u128 + self.pool % BPS * b as u128 / BPS
            }
        }
    }

    /// What each recipient gets in one period (zero amounts dropped).
    pub fn amounts(&self) -> Vec<(Address, Pip)> {
        self.recipients
            .iter()
            .map(|r| (r.to, self.amount_of(r)))
            .filter(|(_, v)| *v > 0)
            .collect()
    }

    pub fn period_total(&self) -> Pip {
        self.amounts()
            .iter()
            .fold(0, |a, (_, v)| a.saturating_add(*v))
    }

    pub fn validate(&self, policy: &Policy) -> Result<(), RulesError> {
        let bad = |m: String| Err(RulesError::Invalid(m));
        if self.period_secs < MIN_PERIOD_SECS {
            return bad(format!("period must be ≥ {MIN_PERIOD_SECS} s"));
        }
        let mut bps: u128 = 0;
        for (i, r) in self.recipients.iter().enumerate() {
            if self.recipients[..i].iter().any(|o| o.to == r.to) {
                return bad(format!("duplicate recipient {}", r.to));
            }
            if !policy.payout_allowlist.contains(&r.to) {
                return bad(format!("recipient {} is not in the payout allowlist", r.to));
            }
            match r.kind {
                ShareKind::Fixed(0) | ShareKind::ShareBps(0) => {
                    return bad(format!("recipient {}: zero amount", r.to))
                }
                ShareKind::ShareBps(b) => bps += b as u128,
                ShareKind::Fixed(_) => {}
            }
        }
        if bps > BPS {
            return bad(format!("shares add up to {bps} bps > 10000"));
        }
        if self.recipients.is_empty() {
            return Ok(()); // an empty schedule pays nobody
        }
        if self.period_total() > self.period_cap {
            return bad(format!(
                "period total {} > period cap {}",
                self.period_total(),
                self.period_cap
            ));
        }
        let limit = policy.limit(self.coin).ok_or_else(|| {
            RulesError::Invalid(format!("coin {} has no limit in the policy", self.coin.0))
        })?;
        if self.amounts().iter().any(|(_, v)| *v > limit.per_tx) {
            return bad("a recipient amount is above the per-tx limit".into());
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

    fn pol() -> Policy {
        Policy {
            limits: vec![CoinLimit {
                coin: CoinId::BIP,
                per_tx: 100 * BIP,
                daily: 200 * BIP,
            }],
            payout_allowlist: vec![A, B],
            max_slippage_bps: 300,
            ..Policy::default()
        }
    }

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

    #[test]
    fn amounts_fixed_and_shares() {
        let s = sch();
        assert_eq!(s.amounts(), vec![(A, 2 * BIP), (B, 5 * BIP)]);
        assert_eq!(s.period_total(), 7 * BIP);
        let mut t = s.clone();
        t.pool = 1;
        t.recipients[1].kind = ShareKind::ShareBps(5_000);
        assert_eq!(
            t.amounts(),
            vec![(A, 2 * BIP)],
            "dust share rounds to 0 and is dropped"
        );
    }

    #[test]
    fn validation() {
        assert!(sch().validate(&pol()).is_ok());
        let mut s = sch();
        s.period_cap = 6 * BIP;
        assert!(
            matches!(s.validate(&pol()), Err(RulesError::Invalid(m)) if m.contains("period cap"))
        );
        let mut s = sch();
        s.recipients[1].to = Address([9; 20]);
        assert!(
            matches!(s.validate(&pol()), Err(RulesError::Invalid(m)) if m.contains("allowlist"))
        );
        let mut s = sch();
        s.recipients[1].to = A;
        assert!(s.validate(&pol()).is_err(), "duplicate");
        let mut s = sch();
        s.recipients[0].kind = ShareKind::ShareBps(6_000);
        assert!(s.validate(&pol()).is_err(), "> 10000 bps");
        let mut s = sch();
        s.period_secs = 5;
        assert!(s.validate(&pol()).is_err());
        let mut s = sch();
        s.recipients[0].kind = ShareKind::Fixed(0);
        assert!(s.validate(&pol()).is_err());
        let mut s = sch();
        s.period_cap = 1000 * BIP;
        s.recipients[0].kind = ShareKind::Fixed(101 * BIP);
        assert!(s.validate(&pol()).is_err(), "above per-tx limit");
        assert!(
            Schedule::default().validate(&pol()).is_ok(),
            "default schedule pays nobody"
        );
    }
}

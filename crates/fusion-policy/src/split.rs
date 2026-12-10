//! Payout split rule: how a swapped payment is shared between partners.

use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

use crate::policy::BPS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Share {
    pub to: Address,
    pub bps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct SplitRule {
    /// Coin bought by the swap and paid out to partners.
    pub payout_coin: CoinId,
    /// Shares in bps, sum = 10 000 (or empty = no splits configured).
    pub shares: Vec<Share>,
    /// A partner is paid only when its accrued amount ≥ threshold (saves gas on dust).
    pub threshold: Pip,
}

impl Default for SplitRule {
    fn default() -> Self {
        SplitRule {
            payout_coin: CoinId::BIP,
            shares: vec![],
            threshold: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum RulesError {
    SharesSum(u32),
    ZeroShare(String),
    DuplicateShare(String),
    ShareNotAllowlisted(String),
    PayoutCoinWithoutLimit(u32),
    PerTxAboveDaily(u32),
    DuplicateCoin(u32),
    Slippage(u32),
    /// `max_payload_bytes` above `MAX_PAYLOAD_BYTES`.
    PayloadCap(u32),
    /// Scenario 2/3 configuration errors (vendors, schedule): human readable.
    Invalid(String),
}

impl core::fmt::Display for RulesError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "invalid rules: {self:?}")
    }
}

impl SplitRule {
    pub fn validate(&self) -> Result<(), RulesError> {
        if self.shares.is_empty() {
            return Ok(());
        }
        let sum: u32 = self.shares.iter().map(|s| s.bps).sum();
        if sum as u128 != BPS {
            return Err(RulesError::SharesSum(sum));
        }
        for (i, s) in self.shares.iter().enumerate() {
            if s.bps == 0 {
                return Err(RulesError::ZeroShare(s.to.to_string()));
            }
            if self.shares[..i].iter().any(|o| o.to == s.to) {
                return Err(RulesError::DuplicateShare(s.to.to_string()));
            }
        }
        Ok(())
    }

    /// Splits `amount` by shares, rounding down; the remainder (≤ shares-1 pip) goes to the
    /// first share so the sum is exact and the result is deterministic.
    pub fn split(&self, amount: Pip) -> Vec<(Address, Pip)> {
        let mut out: Vec<(Address, Pip)> = self
            .shares
            .iter()
            .map(|s| {
                (
                    s.to,
                    amount / BPS * s.bps as u128 + amount % BPS * s.bps as u128 / BPS,
                )
            })
            .collect();
        let paid: Pip = out.iter().map(|(_, v)| *v).sum();
        if let Some(first) = out.first_mut() {
            first.1 += amount - paid;
        }
        out
    }

    pub fn is_due(&self, accrued: Pip) -> bool {
        accrued > 0 && accrued >= self.threshold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> SplitRule {
        SplitRule {
            payout_coin: CoinId(1993),
            shares: vec![
                Share {
                    to: Address([1; 20]),
                    bps: 7_000,
                },
                Share {
                    to: Address([2; 20]),
                    bps: 3_000,
                },
            ],
            threshold: 10,
        }
    }

    #[test]
    fn split_is_exact() {
        let r = rule();
        for amount in [0u128, 1, 9, 10_001, 23_145_996_060_202_962, u128::MAX / 2] {
            let parts = r.split(amount);
            assert_eq!(parts.iter().map(|(_, v)| *v).sum::<u128>(), amount);
        }
        assert_eq!(
            r.split(1_000),
            vec![(Address([1; 20]), 700), (Address([2; 20]), 300)]
        );
        assert_eq!(
            r.split(1_001),
            vec![(Address([1; 20]), 701), (Address([2; 20]), 300)]
        );
    }

    #[test]
    fn threshold() {
        let r = rule();
        assert!(!r.is_due(9));
        assert!(r.is_due(10));
        assert!(!r.is_due(0));
    }

    #[test]
    fn validate() {
        let mut r = rule();
        assert!(r.validate().is_ok());
        r.shares[1].bps = 2_999;
        assert_eq!(r.validate(), Err(RulesError::SharesSum(9_999)));
        let mut r = rule();
        r.shares[1].to = r.shares[0].to;
        assert!(matches!(r.validate(), Err(RulesError::DuplicateShare(_))));
    }
}

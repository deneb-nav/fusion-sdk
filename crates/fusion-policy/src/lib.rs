//! # fusion-policy — bounded context "Payment rules"
//!
//! Pure domain rules that decide **whether the agent may sign** an operation and **how a
//! received payment is split**. No IO, no clock (the caller passes `day`), no IC deps (the
//! optional `candid` feature only derives interface types).
//! Terms follow `docs/glossary.md` (Policy, Allowlist, Limit, Spend, Gas reserve, Swap floor,
//! SplitRule, Share, Threshold, Slippage, Authorization; scenario 2: VendorPolicy, Vendor budget,
//! Approval; scenario 3: Schedule, Recipient, Period cap). The pause switch lives in the access
//! context and is passed in as [`PauseState`].
//!
//! The only way to obtain an [`Authorization`] is [`Policy::authorize`], and the signer
//! (`fusion_signing::sign_authorized`) takes it by value: a refused operation cannot be signed.

mod math;
pub mod policy;
pub mod schedule;
pub mod split;
pub mod vendors;

pub use math::mul_div;
pub use policy::{
    Authorization, CoinLimit, Operation, PauseState, Policy, SpendLedger, SwapFloor, Transfer,
    Violation, BPS, GAS_COIN, HARD_MAX_SWAP_BIP_PIP, MAX_PAYLOAD_BYTES, MULTISEND_MAX_RECIPIENTS,
    PIP_PER_COIN,
};
pub use schedule::{Recipient, Schedule, ShareKind};
pub use split::{RulesError, Share, SplitRule};
pub use vendors::{Vendor, VendorLedger, VendorPolicy, VendorViolation, DAYS_PER_BUDGET_MONTH};

use serde::{Deserialize, Serialize};

/// Everything the owner edits for the payment agent (scenario 1). Validated as a whole.
/// There is no pause flag here: replacing the rules can never unpause the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Rules {
    pub policy: Policy,
    pub split: SplitRule,
}

impl Rules {
    /// Invariants across the two parts: every share recipient must be allowlisted and the
    /// payout coin must have a limit (deny by default).
    pub fn validate(&self) -> Result<(), RulesError> {
        self.policy.validate()?;
        self.split.validate()?;
        for s in &self.split.shares {
            if !self.policy.payout_allowlist.contains(&s.to) {
                return Err(RulesError::ShareNotAllowlisted(s.to.to_string()));
            }
        }
        if !self.split.shares.is_empty() && self.policy.limit(self.split.payout_coin).is_none() {
            return Err(RulesError::PayoutCoinWithoutLimit(self.split.payout_coin.0));
        }
        Ok(())
    }
}

/// Cross-check of everything the owner configured: the rules themselves and the scenario-2/3
/// configurations that depend on the rules' allowlist and limits. Run on every change of any
/// part (`set_rules`, `set_vendor_policy`, `set_schedule`), so the parts cannot drift apart.
pub fn validate_config(
    rules: &Rules,
    vendors: &VendorPolicy,
    schedule: &Schedule,
) -> Result<(), RulesError> {
    rules.validate()?;
    vendors
        .validate(&rules.policy)
        .map_err(|e| prefix("vendor policy", e))?;
    schedule
        .validate(&rules.policy)
        .map_err(|e| prefix("schedule", e))?;
    Ok(())
}

fn prefix(what: &str, e: RulesError) -> RulesError {
    match e {
        RulesError::Invalid(m) => RulesError::Invalid(format!("{what}: {m}")),
        other => RulesError::Invalid(format!("{what}: {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minter_tx::{Address, CoinId};
    const BIP: u128 = PIP_PER_COIN;
    const A: Address = Address([1; 20]);
    const B: Address = Address([2; 20]);

    fn rules() -> Rules {
        Rules {
            policy: Policy {
                limits: vec![CoinLimit {
                    coin: CoinId::BIP,
                    per_tx: 100 * BIP,
                    daily: 500 * BIP,
                }],
                payout_allowlist: vec![A, B],
                max_slippage_bps: 300,
                swap_floors: vec![],
                gas_reserve_per_tx: 200 * BIP,
                max_payload_bytes: 32,
            },
            split: SplitRule::default(),
        }
    }

    fn vendors() -> VendorPolicy {
        VendorPolicy {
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
        }
    }

    fn schedule() -> Schedule {
        Schedule {
            coin: CoinId::BIP,
            period_secs: 600,
            pool: 0,
            period_cap: 2 * BIP,
            recipients: vec![Recipient {
                to: A,
                kind: ShareKind::Fixed(2 * BIP),
            }],
            max_periods: 1,
        }
    }

    #[test]
    fn rules_have_no_pause_flag() {
        // the JSON of the old PoC (with "paused": false) still parses, the flag is ignored
        let old = r#"{"policy":{"paused":false,"limits":[],"payout_allowlist":[],"max_slippage_bps":0},"split":{"payout_coin":0,"shares":[],"threshold":0}}"#;
        let r: Rules = serde_json::from_str(old).unwrap();
        assert_eq!(r, Rules::default());
        assert!(!serde_json::to_string(&r).unwrap().contains("paused"));
    }

    #[test]
    fn shipped_examples_are_valid() {
        let rules: Rules =
            serde_json::from_str(include_str!("../../../examples/rules.json")).unwrap();
        let vendors: VendorPolicy =
            serde_json::from_str(include_str!("../../../examples/vendors.json")).unwrap();
        let schedule: Schedule =
            serde_json::from_str(include_str!("../../../examples/schedule.json")).unwrap();
        assert_eq!(validate_config(&rules, &vendors, &schedule), Ok(()));
        assert!(rules.policy.gas_reserve_per_tx > 0 && !rules.policy.swap_floors.is_empty());
    }

    #[test]
    fn config_is_consistent() {
        assert_eq!(validate_config(&rules(), &vendors(), &schedule()), Ok(()));
        assert_eq!(
            validate_config(&rules(), &VendorPolicy::default(), &Schedule::default()),
            Ok(()),
            "empty configs are fine"
        );
    }

    #[test]
    fn removing_a_vendor_from_the_allowlist_is_refused() {
        let mut r = rules();
        r.policy.payout_allowlist.retain(|a| *a != B);
        let e = validate_config(&r, &vendors(), &Schedule::default()).unwrap_err();
        assert!(
            matches!(&e, RulesError::Invalid(m) if m.starts_with("vendor policy:") && m.contains("allowlist")),
            "{e:?}"
        );
    }

    #[test]
    fn removing_a_recipient_or_a_limit_is_refused() {
        let mut r = rules();
        r.policy.payout_allowlist.retain(|a| *a != A);
        let e = validate_config(&r, &VendorPolicy::default(), &schedule()).unwrap_err();
        assert!(
            matches!(&e, RulesError::Invalid(m) if m.starts_with("schedule:")),
            "{e:?}"
        );
        let mut r = rules();
        r.policy.limits[0].per_tx = BIP; // schedule pays 2 BIP per tx
        assert!(validate_config(&r, &VendorPolicy::default(), &schedule()).is_err());
        let mut r = rules();
        r.policy.limits.clear();
        assert!(
            validate_config(&r, &vendors(), &Schedule::default()).is_err(),
            "vendor coin without a limit"
        );
    }
}

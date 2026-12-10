//! Pre-flight read model: what this canister reports about itself for `fusion-preflight`.
//! Pure over `State`; the query in `lib.rs` only adds the cycles balance and the access check.

use crate::State;
use fusion_ops::Intent;
use fusion_preflight::{BuildFacts, JournalFacts, KeyFacts, PreflightObserved, ScheduleFacts};

pub(crate) fn observe(
    s: &State,
    cycles_balance: u128,
    network: &str,
    icp_mainnet: bool,
    rpc_base: &str,
    timer_on: bool,
) -> PreflightObserved {
    let unknown = s
        .journal
        .intents
        .iter()
        .filter(|i: &&Intent| matches!(i.status, fusion_ops::IntentStatus::Unknown { .. }))
        .count() as u64;
    PreflightObserved {
        build: BuildFacts {
            network: network.to_string(),
            icp_mainnet,
            version: env!("CARGO_PKG_VERSION").to_string(),
            rpc_base: rpc_base.to_string(),
        },
        key: KeyFacts {
            key_name: s.key_name.clone(),
            derivation_path: String::from_utf8_lossy(s.derivation_path.as_bytes()).into_owned(),
            legacy: s.derivation_path.is_legacy(),
        },
        owner: s.roles.owner,
        pauser: s.roles.pauser,
        pause: s.agent.pause,
        rules: s.agent.rules.clone(),
        vendor_policy: s.agent.vendor_policy.clone(),
        cycles_balance,
        cycles_daily_limit: s.agent.cycles.daily_limit,
        signatures_issued: s.agent.signatures_issued,
        journal: JournalFacts {
            intents: s.journal.intents.len() as u64,
            in_flight: s.journal.open_count(),
            unknown,
            last_consumed_nonce: s.journal.last_consumed_nonce(),
        },
        schedule: ScheduleFacts {
            recipients: s.agent.schedule.recipients.len() as u64,
            max_periods: s.agent.schedule.max_periods,
            runner_enabled: s.agent.runs.enabled,
            timer_on,
            tick_secs: s.agent.tick_secs,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use candid::Principal;
    use fusion_ops::IntentStatus;
    use fusion_policy::{CoinLimit, PauseState, Rules};
    use minter_tx::CoinId;

    const TESTNET: &str = "minter-deneb-testnet-1";
    const RPC: &str = "https://node.example";

    fn state() -> State {
        let mut s = State::default();
        s.bind_to_network(TESTNET).unwrap();
        s.key_name = "test_key_1".into();
        s.roles = fusion_access::Roles {
            owner: Principal::from_slice(&[1; 29]),
            pauser: Some(Principal::from_slice(&[2; 29])),
        };
        s
    }

    fn intent(id: u64, nonce: u64, status: IntentStatus) -> Intent {
        Intent {
            id,
            kind: "send".into(),
            nonce,
            tx_hash: String::new(),
            signed_tx_hex: "ab".into(),
            status,
            submit_attempts: 0,
            history: vec![],
        }
    }

    #[test]
    fn reports_build_key_roles_pause_and_cycles() {
        let o = observe(&state(), 42, TESTNET, true, RPC, false);
        assert_eq!(
            o.build,
            BuildFacts {
                network: TESTNET.into(),
                icp_mainnet: true,
                version: env!("CARGO_PKG_VERSION").into(),
                rpc_base: RPC.into()
            }
        );
        assert_eq!(
            o.key,
            KeyFacts {
                key_name: "test_key_1".into(),
                derivation_path: format!("deneb-fusion/{TESTNET}/payment-agent/v1"),
                legacy: false
            }
        );
        assert_eq!(o.owner, Principal::from_slice(&[1; 29]));
        assert_eq!(o.pauser, Some(Principal::from_slice(&[2; 29])));
        assert_eq!(o.pause, PauseState::Paused, "a fresh canister is paused");
        assert_eq!(o.cycles_balance, 42);
        assert_eq!(o.cycles_daily_limit, 0, "deny by default");
        assert_eq!(o.signatures_issued, 0);
    }

    #[test]
    fn reports_the_rules_as_set() {
        let mut s = state();
        let mut rules = Rules::default();
        rules.policy.limits = vec![CoinLimit {
            coin: CoinId(0),
            per_tx: 10,
            daily: 700,
        }];
        rules.policy.gas_reserve_per_tx = 200;
        s.agent.rules = rules.clone();
        let o = observe(&s, 0, TESTNET, true, RPC, false);
        assert_eq!(o.rules, rules);
    }

    #[test]
    fn a_legacy_canister_says_so() {
        let mut s = state();
        s.derivation_path = fusion_signing::DerivationPath::legacy();
        let o = observe(&s, 0, TESTNET, true, RPC, false);
        assert!(o.key.legacy);
        assert_eq!(o.key.derivation_path, "deneb-fusion/poc/payment-agent/v1");
    }

    #[test]
    fn empty_journal() {
        let o = observe(&state(), 0, TESTNET, true, RPC, false);
        assert_eq!(
            o.journal,
            JournalFacts {
                intents: 0,
                in_flight: 0,
                unknown: 0,
                last_consumed_nonce: None
            }
        );
    }

    #[test]
    fn journal_facts_count_open_intents_and_consumed_nonces() {
        let mut s = state();
        s.journal.intents = vec![
            intent(1, 1, IntentStatus::Confirmed { height: 10 }),
            intent(
                2,
                2,
                IntentStatus::Failed {
                    code: "1".into(),
                    message: "m".into(),
                    height: 11,
                },
            ),
            // a Dropped intent never took its nonce
            intent(3, 3, IntentStatus::Dropped { reason: "r".into() }),
            // not final: can still land, so not clean
            intent(
                4,
                3,
                IntentStatus::Rejected {
                    code: "1".into(),
                    message: "m".into(),
                },
            ),
            intent(5, 4, IntentStatus::Unknown { reason: "r".into() }),
            intent(6, 5, IntentStatus::Submitted),
        ];
        let o = observe(&s, 0, TESTNET, true, RPC, false);
        assert_eq!(o.journal.intents, 6);
        assert_eq!(
            o.journal.in_flight, 4,
            "Failed, Rejected, Unknown and Submitted are not final"
        );
        assert_eq!(o.journal.unknown, 1);
        assert_eq!(
            o.journal.last_consumed_nonce,
            Some(1),
            "a failed tx does not take its nonce"
        );
    }

    #[test]
    fn a_fresh_canister_has_no_schedule_and_no_runner() {
        let o = observe(&state(), 0, TESTNET, true, RPC, false);
        assert_eq!(
            o.schedule,
            ScheduleFacts {
                recipients: 0,
                max_periods: 0,
                runner_enabled: false,
                timer_on: false,
                tick_secs: o.schedule.tick_secs,
            }
        );
    }

    #[test]
    fn reports_the_schedule_and_the_runner() {
        let mut s = state();
        s.agent.schedule.recipients = vec![fusion_policy::Recipient {
            to: minter_tx::Address([7; 20]),
            kind: fusion_policy::ShareKind::Fixed(1),
        }];
        s.agent.schedule.max_periods = 3;
        s.agent.runs.enable(1);
        s.agent.tick_secs = 60;
        let o = observe(&s, 0, TESTNET, true, RPC, true);
        assert_eq!(
            o.schedule,
            ScheduleFacts {
                recipients: 1,
                max_periods: 3,
                runner_enabled: true,
                timer_on: true,
                tick_secs: 60,
            }
        );
    }

    #[test]
    fn reports_signatures_issued() {
        let mut s = state();
        s.agent.signatures_issued = 7;
        assert_eq!(
            observe(&s, 0, TESTNET, true, RPC, false).signatures_issued,
            7
        );
    }

    #[test]
    fn the_observed_record_round_trips_through_candid() {
        use candid::{Decode, Encode};
        let o = observe(&state(), 1_800_000_000_000, TESTNET, true, RPC, false);
        assert_eq!(
            Decode!(&Encode!(&o).unwrap(), PreflightObserved).unwrap(),
            o
        );
    }
}

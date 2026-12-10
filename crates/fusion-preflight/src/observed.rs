//! What is observed: by the canister itself, and from outside.

use candid::{CandidType, Deserialize, Principal};
use fusion_policy::{PauseState, Rules, VendorPolicy};
use serde::Serialize;

/// The build the canister runs.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct BuildFacts {
    /// `EXPECTED_NETWORK` compiled into the wasm (the network guard).
    pub network: String,
    /// Built with `--features icp-mainnet`.
    pub icp_mainnet: bool,
    pub version: String,
    /// Base URL of the Minter node the canister talks to (compiled in).
    pub rpc_base: String,
}

/// Where the agent address comes from (see `fusion_signing::binding`).
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct KeyFacts {
    pub key_name: String,
    pub derivation_path: String,
    pub legacy: bool,
}

/// The Journal, reduced to what reconciliation needs.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct JournalFacts {
    pub intents: u64,
    /// Not final yet: in flight, Failed, Rejected or Superseded.
    pub in_flight: u64,
    pub unknown: u64,
    /// Highest nonce of a `Confirmed` intent: such a nonce is consumed (a failed tx does not
    /// take it). `None` if there is none.
    pub last_consumed_nonce: Option<u64>,
}

/// Scenario 3: the schedule and its runner. They pay listed addresses with no invoice and no
/// Approval, and the timer restarts itself after an upgrade.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ScheduleFacts {
    pub recipients: u64,
    pub max_periods: u32,
    /// Runner state that survives upgrades (`schedule_enable` until `schedule_disable`).
    pub runner_enabled: bool,
    /// The interval timer exists right now.
    pub timer_on: bool,
    pub tick_secs: u64,
}

/// Everything the canister reports about itself. Read-only; Owner or Pauser.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PreflightObserved {
    pub build: BuildFacts,
    pub key: KeyFacts,
    pub owner: Principal,
    pub pauser: Option<Principal>,
    pub pause: PauseState,
    pub rules: Rules,
    pub vendor_policy: VendorPolicy,
    pub cycles_balance: u128,
    pub cycles_daily_limit: u128,
    pub signatures_issued: u64,
    pub journal: JournalFacts,
    pub schedule: ScheduleFacts,
}

/// Facts that only the outside world knows. A JSON file written by the collector script;
/// big numbers are decimal strings.
#[derive(Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExternalFacts {
    /// `/status.network` of the live Minter node, read right now.
    pub live_network: String,
    pub live_catching_up: bool,
    /// ICP module hash of the canister (`dfx canister info`), lowercase hex.
    pub module_hash: String,
    /// ICP controllers, principal text.
    pub controllers: Vec<String>,
    /// The agent's Minter address as the canister reports it (`get_minter_address`).
    pub agent_address: String,
    /// Minter `transaction_count` of that address (`address_balance`).
    pub transaction_count: u64,
    /// Balance of that address in `ExpectedConfig::coin`, pip as decimal string.
    pub balance_pip: String,
    /// Live fee of a Send with a `send_fee_payload_bytes` payload (`/estimate_tx_commission`,
    /// gas coin BIP), pip as decimal string.
    pub send_fee_pip: String,
    /// Payload length of that draft: the canister's `max_payload_bytes`.
    pub send_fee_payload_bytes: u32,
}

#[cfg(test)]
mod send_fee_draft {
    use fusion_policy::MAX_PAYLOAD_BYTES;
    use minter_tx::{rlp, Address, ChainId, CoinId, SingleSignature, TxData, UnsignedTx};
    use std::process::Command;

    /// `tools/preflight-collect.sh` asks the node for the fee of exactly this draft at the
    /// policy's payload cap: a BIP Send as the canister signs it (gas price 1) and empty
    /// signature data like the wallet's unsigned estimate form.
    fn draft(len: usize) -> String {
        let signed = UnsignedTx {
            nonce: 1,
            chain_id: ChainId::Mainnet,
            gas_price: 1,
            gas_coin: CoinId(0),
            data: TxData::Send {
                coin: CoinId(0),
                to: Address([0; 20]),
                value: 1,
            },
            payload: vec![b'x'; len],
        }
        .into_signed(SingleSignature {
            v: 27,
            r: [0; 32],
            s: [0; 32],
        });
        let mut fields = rlp::decode(&signed.encode())
            .unwrap()
            .as_list()
            .unwrap()
            .to_vec();
        *fields.last_mut().unwrap() = rlp::Item::bytes(Vec::new());
        rlp::encode(&rlp::Item::List(fields))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    // lengths around every RLP header boundary of the payload and of the outer list
    #[test]
    fn the_collector_builds_the_draft_minter_tx_encodes() {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/preflight-collect.sh"
        );
        for len in [
            0,
            1,
            2,
            21,
            22,
            32,
            55,
            56,
            220,
            221,
            255,
            256,
            MAX_PAYLOAD_BYTES as usize,
        ] {
            let out = Command::new("bash")
                .args([script, "--send-fee-draft", &len.to_string()])
                .output()
                .unwrap();
            assert!(out.status.success(), "len {len}");
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                draft(len),
                "len {len}"
            );
        }
        let over = Command::new("bash")
            .args([
                script,
                "--send-fee-draft",
                &(MAX_PAYLOAD_BYTES + 1).to_string(),
            ])
            .output()
            .unwrap();
        assert!(!over.status.success());
    }
}

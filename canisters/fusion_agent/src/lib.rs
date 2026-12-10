//! fusion_agent — ICP canister adapter of Deneb Fusion.
//!
//! Infrastructure layer only. Business rules live in the domain crates:
//! `fusion-policy` (what may be signed), `fusion-ops` (journal, payments, invoices, runs,
//! cycles), `fusion-access` (who may do what), `fusion-signing` (sign only an Authorization),
//! `minter-tx` (codec). Terms: `docs/glossary.md`.
//!
//! Files: `lib.rs` (state, upgrade, roles, pause, tECDSA adapter, public reads),
//! `node.rs` (Minter node via HTTPS outcalls, network guard, submit / reconcile),
//! `agent.rs` (signing path, rules, intake, swaps, payouts, cycles budget),
//! `scenarios.rs` (scenario 2 invoices, scenario 3 schedule + timer), `api.rs` (interface records).
//!
//! Hard guards: signs only for the Minter network fixed at build time (`EXPECTED_NETWORK`,
//! `/status` of `RPC_BASE` checked before every signature and broadcast); every signature needs a `fusion_policy::Authorization`.

use candid::{CandidType, Deserialize, Principal};
use fusion_access::{Action, Roles};
use fusion_signing::{
    restore_binding, BindingError, DerivationPath, EcdsaSignerPort, SigningError,
};
use ic_cdk_management_canister::{
    ecdsa_public_key, sign_with_ecdsa, EcdsaCurve, EcdsaKeyId, EcdsaPublicKeyArgs,
    SignWithEcdsaArgs,
};
use minter_tx::{SignHash, SignedTx};
use std::cell::RefCell;

mod agent;
pub mod api;
pub mod error;
mod node;
mod preflight;
mod scenarios;

pub use error::{FusionError, R};

/// tECDSA derivation path of this canister. It is a **persisted fact of the canister**
/// (`State::derivation_path`, bound at `init`, restored by every upgrade; see
/// `fusion_signing::binding`), not a constant of the build: a build must never re-derive it,
/// because a changed path is a different Minter address and the funds stay behind.
pub(crate) fn derivation_path() -> Vec<u8> {
    STATE.with(|s| s.borrow().derivation_path.as_bytes().to_vec())
}

/// tECDSA key names. On ICP mainnet: `test_key_1` (test) or `key_1` (production); on a local
/// replica: `dfx_test_key` or `key_1` (local, deterministic).
/// Rule: no default. An ICP-mainnet build signing for the Deneb testnet (exact name) must use
/// `test_key_1`; one signing for any other network must use `key_1`.
pub fn validate_key_name(key: &str, network: &str, icp_mainnet: bool) -> R<()> {
    let ok = match (icp_mainnet, network == fusion_signing::DENEB_TESTNET) {
        (true, true) => key == "test_key_1",
        (true, false) => key == "key_1",
        (false, _) => key == "dfx_test_key" || key == "key_1",
    };
    if ok {
        Ok(())
    } else {
        Err(FusionError::InvalidArgument(format!(
            "key_name {key:?} is not allowed for network {network:?} (icp-mainnet build: {icp_mainnet})"
        )))
    }
}

struct State {
    roles: Roles<Principal>,
    key_name: String,
    /// tECDSA derivation path of the agent address (persisted, stable across upgrades)
    derivation_path: DerivationPath,
    pubkey_cache: Option<Vec<u8>>,
    journal: fusion_ops::Journal,
    agent: agent::AgentState,
    /// one signing flow at a time (not persisted)
    signing_lock: bool,
    /// one scheduler step at a time (not persisted)
    tick_running: bool,
}

impl State {
    /// Bind a NEW canister to this build's network (done once, at `init`).
    fn bind_to_network(&mut self, network: &str) -> Result<(), BindingError> {
        self.derivation_path = DerivationPath::for_network(network)?;
        Ok(())
    }
}

impl Default for State {
    fn default() -> Self {
        State {
            roles: Roles::new(Principal::anonymous()),
            key_name: String::new(),
            // always replaced by `init` (bound to the network) or `post_upgrade` (restored)
            derivation_path: DerivationPath::legacy(),
            pubkey_cache: None,
            journal: Default::default(),
            agent: Default::default(),
            signing_lock: false,
            tick_running: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

#[derive(CandidType, Deserialize)]
pub struct InitArgs {
    /// tECDSA key, required (no default); see `validate_key_name`. Each key gives a different
    /// Minter address.
    pub key_name: String,
    /// Optional pause-only principal (none by default). The owner may set or clear it later with `set_pauser`. The pauser can pause, and cannot resume or move funds.
    pub pauser: Option<Principal>,
}

/// Pure check of a pauser candidate (unit-tested).
pub fn validate_pauser(owner: Principal, pauser: Option<Principal>) -> R<()> {
    match pauser {
        Some(p) if p == Principal::anonymous() => Err(FusionError::InvalidArgument(
            "the pauser cannot be the anonymous principal".into(),
        )),
        Some(p) if p == owner => Err(fusion_access::AccessError::PauserIsOwner.into()),
        _ => Ok(()),
    }
}

#[ic_cdk::init]
fn init(args: InitArgs) {
    let owner = ic_cdk::api::msg_caller();
    let InitArgs { key_name, pauser } = args;
    validate_pauser(owner, pauser).unwrap_or_else(|e| ic_cdk::trap(e.to_string()));
    validate_key_name(
        &key_name,
        node::EXPECTED_NETWORK,
        cfg!(feature = "icp-mainnet"),
    )
    .unwrap_or_else(|e| ic_cdk::trap(e.to_string()));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.roles = Roles { owner, pauser };
        s.key_name = key_name;
        s.bind_to_network(node::EXPECTED_NETWORK)
            .unwrap_or_else(|e| ic_cdk::trap(e.to_string()));
    });
}

// ------------------------------------------------------------------ upgrade ----

/// Stable layout v3: (owner, key name, journal JSON, agent JSON, pauser, derivation path).
/// v2 had no derivation path, v1 no pauser, v0 no agent. A missing trailing field decodes as
/// `None`, so every older layout decodes as v3. A missing path means a canister deployed by
/// the PoC build: it keeps the legacy path (its address is funded). Older layouts restore to
/// a paused, deny-all agent.
type LayoutV3 = (
    Option<Principal>,
    String,
    String,
    Option<String>,
    Option<Principal>,
    Option<Vec<u8>>,
);
#[cfg(test)]
type LayoutV2 = (
    Option<Principal>,
    String,
    String,
    Option<String>,
    Option<Principal>,
);
#[cfg(test)]
type LayoutV1 = (Option<Principal>, String, String, Option<String>);
#[cfg(test)]
type LayoutV0 = (Option<Principal>, String, String);

fn layout_of(s: &State) -> LayoutV3 {
    (
        Some(s.roles.owner),
        s.key_name.clone(),
        serde_json::to_string(&s.journal).expect("journal json"),
        Some(serde_json::to_string(&s.agent).expect("agent json")),
        s.roles.pauser,
        Some(s.derivation_path.as_bytes().to_vec()),
    )
}

/// Same decoding as `ic_cdk::storage::stable_restore` (trailing values are ignored).
fn decode_layout(bytes: &[u8]) -> Result<LayoutV3, String> {
    let mut de = candid::de::IDLDeserialize::new(bytes).map_err(|e| format!("{e:?}"))?;
    candid::utils::ArgumentDecoder::decode(&mut de).map_err(|e| format!("{e:?}"))
}

/// Pure: rebuild the state from a stored layout for a build that signs for `network`.
/// Refuses (the upgrade is rolled back, the canister keeps running its old code) when the
/// stored derivation path does not belong to this build's network.
fn restore_state(layout: LayoutV3, network: &str) -> Result<State, String> {
    let (owner, key, journal, agent, pauser, path) = layout;
    let derivation_path = restore_binding(path, network).map_err(|e| e.to_string())?;
    Ok(State {
        roles: Roles {
            owner: owner.ok_or("stored layout has no owner")?,
            pauser,
        },
        key_name: key,
        derivation_path,
        journal: serde_json::from_str(&journal).map_err(|e| format!("journal restore: {e}"))?,
        // missing fields (pause, swap floors, gas reserve) default to paused / deny
        agent: agent
            .map(|a| serde_json::from_str(&a).map_err(|e| format!("agent restore: {e}")))
            .transpose()?
            .unwrap_or_default(),
        ..State::default()
    })
}

#[ic_cdk::pre_upgrade]
fn pre_upgrade() {
    let v = STATE.with(|s| layout_of(&s.borrow()));
    ic_cdk::storage::stable_save(v).expect("stable_save");
}

#[ic_cdk::post_upgrade]
fn post_upgrade() {
    let layout = decode_layout(&ic_cdk::stable::stable_bytes())
        .unwrap_or_else(|e| ic_cdk::trap(format!("stable_restore: {e}")));
    let restored =
        restore_state(layout, node::EXPECTED_NETWORK).unwrap_or_else(|e| ic_cdk::trap(e));
    STATE.with(|s| *s.borrow_mut() = restored);
    scenarios::restore_timer();
}

/// Where the agent address comes from. Public, read-only, signs nothing: after an upgrade the
/// Owner can confirm the path did not change (compare with the value before).
#[ic_cdk::query]
fn get_key_binding() -> api::KeyBindingView {
    STATE.with(|s| key_binding_of(&s.borrow()))
}

/// Everything `fusion-preflight` needs from the canister, in one read-only call. Owner or
/// Pauser (it contains the private rules). Signs nothing, moves nothing.
/// Use: `dfx canister --network ic call <id> get_preflight_observed --query` (see
/// `docs/ops/mainnet-preflight.md`).
#[ic_cdk::query]
fn get_preflight_observed() -> R<fusion_preflight::PreflightObserved> {
    require(Action::ReadPrivate)?;
    let balance = ic_cdk::api::canister_cycle_balance();
    Ok(STATE.with(|s| {
        preflight::observe(
            &s.borrow(),
            balance,
            node::EXPECTED_NETWORK,
            cfg!(feature = "icp-mainnet"),
            node::RPC_BASE,
            scenarios::timer_on(),
        )
    }))
}

fn key_binding_of(s: &State) -> api::KeyBindingView {
    api::KeyBindingView {
        key_name: s.key_name.clone(),
        derivation_path: String::from_utf8_lossy(s.derivation_path.as_bytes()).into_owned(),
        legacy: s.derivation_path.is_legacy(),
    }
}

// ------------------------------------------------------------------ access ----

/// The one access check: role of the caller vs. the permission table of `fusion-access`.
pub(crate) fn require(action: Action) -> R<()> {
    require_role(action).map(|_| ())
}

/// Same check, returning the caller's role (for views that differ by role).
pub(crate) fn require_role(action: Action) -> R<fusion_access::Role> {
    let caller = ic_cdk::api::msg_caller();
    STATE
        .with(|s| s.borrow().roles.check(&caller, action))
        .map_err(Into::into)
}

#[ic_cdk::query]
fn get_roles() -> api::RolesView {
    STATE.with(|s| {
        let s = s.borrow();
        api::RolesView {
            owner: s.roles.owner,
            pauser: s.roles.pauser,
        }
    })
}

/// Owner sets or clears the pause-only principal.
#[ic_cdk::update]
fn set_pauser(pauser: Option<Principal>) -> R<api::RolesView> {
    let caller = ic_cdk::api::msg_caller();
    let owner = STATE.with(|s| s.borrow().roles.owner);
    require(Action::SetPauser)?;
    validate_pauser(owner, pauser)?;
    STATE.with(|s| s.borrow_mut().roles.set_pauser(&caller, pauser))?;
    Ok(get_roles())
}

/// Stop switch on. Owner or pauser. Blocks new signatures and broadcasts (reconcile still works).
#[ic_cdk::update]
fn pause() -> R<fusion_policy::PauseState> {
    require(Action::Pause)?;
    STATE.with(|s| s.borrow_mut().agent.pause = fusion_policy::PauseState::Paused);
    Ok(fusion_policy::PauseState::Paused)
}

/// Stop switch off. Owner only; `set_rules` cannot do this.
#[ic_cdk::update]
fn resume() -> R<fusion_policy::PauseState> {
    require(Action::Resume)?;
    STATE.with(|s| s.borrow_mut().agent.pause = fusion_policy::PauseState::Running);
    Ok(fusion_policy::PauseState::Running)
}

// ------------------------------------------------------------------ tECDSA ----

/// tECDSA adapter implementing the signer port.
pub(crate) struct TEcdsaSigner {
    key_id: EcdsaKeyId,
}

impl TEcdsaSigner {
    pub(crate) fn current() -> Self {
        let name = STATE.with(|s| s.borrow().key_name.clone());
        TEcdsaSigner {
            key_id: EcdsaKeyId {
                curve: EcdsaCurve::Secp256k1,
                name,
            },
        }
    }
}

impl EcdsaSignerPort for TEcdsaSigner {
    async fn public_key_sec1(&self) -> Result<Vec<u8>, SigningError> {
        if let Some(pk) = STATE.with(|s| s.borrow().pubkey_cache.clone()) {
            return Ok(pk);
        }
        let res = ecdsa_public_key(&EcdsaPublicKeyArgs {
            canister_id: None,
            derivation_path: vec![derivation_path()],
            key_id: self.key_id.clone(),
        })
        .await
        .map_err(|e| SigningError::Signer(format!("ecdsa_public_key: {e:?}")))?;
        STATE.with(|s| s.borrow_mut().pubkey_cache = Some(res.public_key.clone()));
        Ok(res.public_key)
    }

    async fn sign_prehash(&self, hash: SignHash) -> Result<[u8; 64], SigningError> {
        let args = SignWithEcdsaArgs {
            message_hash: hash.to_vec(),
            derivation_path: vec![derivation_path()],
            key_id: self.key_id.clone(),
        };
        // current sign pricing: ic0.cost_sign_with_ecdsa (the helper attaches exactly this)
        let attach = ic_cdk_management_canister::cost_sign_with_ecdsa(&args)
            .map_err(|e| SigningError::Signer(format!("cost_sign_with_ecdsa: {e:?}")))?;
        agent::cycles_ensure("sign", attach).map_err(|e| SigningError::Signer(e.to_string()))?;
        agent::count_signature();
        let meter = agent::Meter::start();
        let res = sign_with_ecdsa(&args).await;
        meter.finish("sign");
        let res = res.map_err(|e| SigningError::Signer(format!("sign_with_ecdsa: {e:?}")))?;
        res.signature
            .try_into()
            .map_err(|_| SigningError::Signer("signature is not 64 bytes".into()))
    }
}

// ------------------------------------------------------------------ public reads ----

/// Compressed SEC1 public key of the agent address, hex. Public.
#[ic_cdk::update]
async fn get_public_key_hex() -> R<String> {
    Ok(hex::encode(
        TEcdsaSigner::current().public_key_sec1().await?,
    ))
}

/// The agent's Minter address `Mx…`. Public.
#[ic_cdk::update]
async fn get_minter_address() -> R<String> {
    Ok(fusion_signing::minter_address(&TEcdsaSigner::current())
        .await?
        .to_string())
}

/// Pure decoder: recovers the sender of any single-signed Minter tx (`0x…` hex). Public.
#[ic_cdk::query]
fn decode_sender(signed_tx_hex: String) -> R<String> {
    let raw = hex::decode(signed_tx_hex.trim_start_matches("0x"))
        .map_err(|e| FusionError::InvalidArgument(e.to_string()))?;
    let tx = SignedTx::decode(&raw).map_err(|e| FusionError::InvalidArgument(e.to_string()))?;
    tx.sender()
        .map(|a| a.to_string())
        .map_err(|e| FusionError::InvalidArgument(e.to_string()))
}

// types referenced by the exported interface
#[allow(unused_imports)]
use {
    api::TickOutcome,
    fusion_ops::{IntakeOutcome, Intent, Invoice, NetworkInfo},
    fusion_policy::{Rules, Schedule, Transfer, VendorPolicy},
    minter_tx::Pip,
};

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    use super::*;

    /// The checked-in `.did` must equal the interface generated from the Rust types.
    /// Regenerate: `UPDATE_DID=1 cargo test -p fusion_agent candid_interface`.
    #[test]
    fn candid_interface_is_up_to_date() {
        let generated = __export_service();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/fusion_agent.did");
        if std::env::var("UPDATE_DID").is_ok() {
            std::fs::write(path, &generated).unwrap();
        }
        let on_disk = std::fs::read_to_string(path).unwrap();
        assert_eq!(on_disk, generated, "fusion_agent.did is stale: run UPDATE_DID=1 cargo test -p fusion_agent candid_interface");
    }

    #[test]
    fn candid_interface_has_no_json_text_results() {
        let did = __export_service();
        // every method returns typed records/variants; no `(text) query` blobs of JSON
        for m in [
            "get_rules",
            "get_agent_state",
            "get_journal",
            "get_cycles_report",
            "get_invoices",
            "get_schedule",
            "payouts_due",
        ] {
            let line = did
                .lines()
                .find(|l| l.trim_start().starts_with(&format!("{m} :")))
                .unwrap_or_else(|| panic!("{m} missing"));
            assert!(!line.contains("-> (text)"), "{line}");
        }
        assert!(
            !did.contains("sign_send") && !did.contains("sign_pool_sell"),
            "no-policy signing endpoints are gone"
        );
    }

    #[test]
    fn pauser_validation() {
        let owner = Principal::from_slice(&[1; 29]);
        let pauser = Principal::from_slice(&[2; 29]);
        assert!(validate_pauser(owner, Some(pauser)).is_ok());
        assert!(validate_pauser(owner, None).is_ok(), "none is the default");
        assert_eq!(
            validate_pauser(owner, Some(owner)),
            Err(FusionError::Access(
                fusion_access::AccessError::PauserIsOwner
            ))
        );
        assert!(matches!(
            validate_pauser(owner, Some(Principal::anonymous())),
            Err(FusionError::InvalidArgument(_))
        ));
    }

    #[test]
    fn domain_types_round_trip_through_candid() {
        use candid::{Decode, Encode};
        use fusion_policy::*;
        use minter_tx::{Address, CoinId};
        let r = Rules {
            policy: Policy {
                limits: vec![CoinLimit {
                    coin: CoinId::BIP,
                    per_tx: u128::MAX / 3,
                    daily: u128::MAX / 2,
                }],
                payout_allowlist: vec![Address([0xab; 20])],
                max_slippage_bps: 300,
                swap_floors: vec![SwapFloor {
                    coin_in: CoinId::BIP,
                    coin_out: CoinId(1993),
                    min_out_per_coin_in: 7,
                }],
                gas_reserve_per_tx: 250 * PIP_PER_COIN,
                max_payload_bytes: 32,
            },
            split: SplitRule {
                payout_coin: CoinId(1993),
                shares: vec![Share {
                    to: Address([0xab; 20]),
                    bps: 10_000,
                }],
                threshold: 5,
            },
        };
        let bytes = Encode!(&r).unwrap();
        assert_eq!(
            Decode!(&bytes, Rules).unwrap(),
            r,
            "u128 amounts survive as Candid nat"
        );
        let s = Schedule {
            coin: CoinId::BIP,
            period_secs: 60,
            pool: 1,
            period_cap: 1,
            recipients: vec![Recipient {
                to: Address([1; 20]),
                kind: ShareKind::ShareBps(5),
            }],
            max_periods: 1,
        };
        assert_eq!(Decode!(&Encode!(&s).unwrap(), Schedule).unwrap(), s);
        let e = FusionError::Policy(Violation::NotAllowlisted {
            to: Address([9; 20]),
        });
        assert_eq!(Decode!(&Encode!(&e).unwrap(), FusionError).unwrap(), e);
    }

    /// The tECDSA derivation path of a canister already deployed by the PoC build. Its Minter
    /// address, with funds on it, is derived from this path.
    const DEPLOYED_PATH: &[u8] = b"deneb-fusion/poc/payment-agent/v1";
    const TESTNET: &str = "minter-deneb-testnet-1";

    fn address_of(path: &[u8]) -> minter_tx::Address {
        use fusion_signing::local::DerivedKeySigner;
        fusion_signing::block_on(fusion_signing::minter_address(&DerivedKeySigner::new(
            [7; 32], path,
        )))
        .unwrap()
    }

    fn address_of_state(s: &State) -> minter_tx::Address {
        address_of(s.derivation_path.as_bytes())
    }

    /// What the live canister persisted: layout v2 (no derivation path), owner `[1;29]`.
    fn deployed_v2_bytes() -> Vec<u8> {
        let owner = Principal::from_slice(&[1; 29]);
        let v: LayoutV2 = (Some(owner), "key_1".into(), journal_json(), None, None);
        candid::encode_args(v).unwrap()
    }

    fn journal_json() -> String {
        serde_json::to_string(&fusion_ops::Journal::default()).unwrap()
    }

    /// A canister deployed before the path was persisted must derive the
    /// same address after the upgrade.
    #[test]
    fn upgrade_keeps_the_address_of_a_deployed_canister() {
        let restored =
            restore_state(decode_layout(&deployed_v2_bytes()).unwrap(), TESTNET).expect("restore");
        assert_eq!(
            address_of(DEPLOYED_PATH),
            address_of_state(&restored),
            "the address changed across the upgrade"
        );
    }

    /// A new canister is bound to its network once, at init; every later upgrade restores the
    /// stored path, whatever the build would derive.
    #[test]
    fn new_canister_keeps_its_bound_address_across_two_upgrades() {
        let mut fresh = State::default();
        fresh.bind_to_network(TESTNET).unwrap();
        fresh.roles = Roles::new(Principal::from_slice(&[1; 29]));
        let a0 = address_of_state(&fresh);
        assert_ne!(
            a0,
            address_of(DEPLOYED_PATH),
            "a new canister is bound to its network, not to the PoC path"
        );
        let mut s = fresh;
        for _ in 0..2 {
            let bytes = candid::encode_args(layout_of(&s)).unwrap();
            s = restore_state(decode_layout(&bytes).unwrap(), TESTNET).unwrap();
            assert_eq!(address_of_state(&s), a0);
        }
    }

    /// The stored path wins over the build: the build never re-derives the path.
    #[test]
    fn upgrade_does_not_rederive_the_path_from_the_build() {
        let s = State {
            derivation_path: fusion_signing::DerivationPath::legacy(),
            roles: Roles::new(Principal::from_slice(&[1; 29])),
            ..State::default()
        };
        let restored = restore_state(layout_of(&s), TESTNET).unwrap();
        assert!(restored.derivation_path.is_legacy());
    }

    /// Older stable layouts decode into the current one; the path is then unknown (`None`).
    #[test]
    fn older_stable_layouts_decode() {
        let owner = Some(Principal::from_slice(&[1; 29]));
        let v0: LayoutV0 = (owner, "key_1".into(), journal_json());
        let v1: LayoutV1 = (owner, "key_1".into(), journal_json(), Some("{}".into()));
        let v2: LayoutV2 = (
            owner,
            "key_1".into(),
            journal_json(),
            Some("{}".into()),
            Some(Principal::from_slice(&[2; 29])),
        );
        for (name, bytes) in [
            ("v0", candid::encode_args(v0).unwrap()),
            ("v1", candid::encode_args(v1).unwrap()),
            ("v2", candid::encode_args(v2).unwrap()),
        ] {
            let l = decode_layout(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(l.5, None, "{name}: no stored derivation path");
            assert_eq!(l.1, "key_1", "{name}");
        }
    }

    // ---- negative: wrong network ----

    #[test]
    fn upgrade_into_a_build_for_another_network_is_refused() {
        // legacy canister (testnet PoC) into a mainnet build
        let v: LayoutV3 = (
            Some(Principal::from_slice(&[1; 29])),
            "key_1".into(),
            journal_json(),
            None,
            None,
            None,
        );
        let err = restore_state(v, "minter-mainnet-6")
            .err()
            .expect("must be refused");
        assert!(err.contains("testnet-only"), "{err}");
        // bound testnet canister into a mainnet build
        let mut s = State::default();
        s.bind_to_network(TESTNET).unwrap();
        s.roles = Roles::new(Principal::from_slice(&[1; 29]));
        let err = restore_state(layout_of(&s), "minter-mainnet-6")
            .err()
            .expect("must be refused");
        assert!(err.contains("upgrade refused"), "{err}");
    }

    #[test]
    fn corrupt_stored_path_is_refused() {
        let v: LayoutV3 = (
            Some(Principal::from_slice(&[1; 29])),
            "key_1".into(),
            journal_json(),
            None,
            None,
            Some(vec![]),
        );
        assert!(restore_state(v, TESTNET).is_err());
    }

    #[test]
    fn key_binding_view_reports_the_path_without_signing() {
        let mut s = State::default();
        s.bind_to_network(TESTNET).unwrap();
        s.key_name = "test_key_1".into();
        let v = key_binding_of(&s);
        assert_eq!(
            v.derivation_path,
            "deneb-fusion/minter-deneb-testnet-1/payment-agent/v1"
        );
        assert_eq!(v.key_name, "test_key_1");
        assert!(!v.legacy);
        s.derivation_path = fusion_signing::DerivationPath::legacy();
        assert!(key_binding_of(&s).legacy);
    }

    #[test]
    fn key_name_is_required_and_matches_the_build() {
        assert!(matches!(
            validate_key_name("", "minter-deneb-testnet-1", true),
            Err(FusionError::InvalidArgument(_))
        ));
        // ICP mainnet canister signing for a test network: only the test key
        assert!(validate_key_name("test_key_1", "minter-deneb-testnet-1", true).is_ok());
        assert!(validate_key_name("key_1", "minter-deneb-testnet-1", true).is_err());
        // ICP mainnet canister signing for another network: only the production key
        assert!(validate_key_name("key_1", "minter-mainnet-6", true).is_ok());
        assert!(validate_key_name("test_key_1", "minter-mainnet-6", true).is_err());
        assert!(validate_key_name("key_1", "minter-mainnet-5", true).is_ok());
        // "testnet" in the name is not enough for the test key
        assert!(validate_key_name("test_key_1", "minter-deneb-testnet-2", true).is_err());
        assert!(validate_key_name("test_key_1", "Minter-Deneb-Testnet-1", true).is_err());
        // local replica: local keys only
        assert!(validate_key_name("dfx_test_key", "minter-deneb-testnet-1", false).is_ok());
        assert!(validate_key_name("key_1", "minter-deneb-testnet-1", false).is_ok());
        assert!(validate_key_name("test_key_1", "minter-deneb-testnet-1", false).is_err());
    }
}

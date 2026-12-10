use candid::types::value::IDLArgs;
use candid::{CandidType, Principal};
use fusion_policy::{CoinLimit, PauseState, Policy, Rules, Vendor, VendorPolicy};
use fusion_preflight::*;
use fusion_preflight_cli::{observed_from_candid_text, run_with};
use minter_tx::{Address, CoinId};

const MAINNET: &str = "minter-mainnet-6";
const HASH: &str = "79b1e4faa341306efe8fbeab4881fc5169720461f7f5de1590a37e183097f7e3";
const BIP: u128 = 1_000_000_000_000_000_000;

fn p(n: u8) -> Principal {
    Principal::from_slice(&[n; 29])
}
fn a(n: u8) -> Address {
    Address([n; 20])
}

fn plan() -> ExpectedConfig {
    ExpectedConfig {
        network: MAINNET.into(),
        icp_mainnet: true,
        rpc_base: "https://node.mainnet.example".into(),
        profile: "mainnet".into(),
        key_name: "key_1".into(),
        wasm_sha256: HASH.into(),
        owner: p(1).to_text(),
        pauser: p(2).to_text(),
        controllers: vec![p(1).to_text(), p(3).to_text()],
        pause: PauseWanted::Paused,
        fresh: true,
        coin: 0,
        per_tx: "10".into(),
        daily: "700".into(),
        gas_reserve_per_tx: "200".into(),
        max_payload_bytes: 32,
        payout_allowlist: vec![a(10).to_string(), a(11).to_string()],
        vendor_policy: ExpectedVendorPolicy {
            vendors: vec![
                ExpectedVendor {
                    address: a(10).to_string(),
                    name: "vendor-a".into(),
                    daily: "15".into(),
                    monthly: "40".into(),
                },
                ExpectedVendor {
                    address: a(11).to_string(),
                    name: "vendor-b".into(),
                    daily: "15".into(),
                    monthly: "40".into(),
                },
            ],
            total_daily: "25".into(),
            total_monthly: "80".into(),
            approval_threshold: "5".into(),
        },
        cycles_daily_limit: "200000000000".into(),
        min_cycles_balance: "1500000000000".into(),
        funding: ExpectedFunding {
            address: a(0xab).to_string(),
            amount: "1000".into(),
            max_amount: "1000".into(),
            phase: FundingPhase::BeforeFunding,
        },
    }
}

fn observed() -> PreflightObserved {
    PreflightObserved {
        build: BuildFacts {
            network: MAINNET.into(),
            icp_mainnet: true,
            version: "0.1.0".into(),
            rpc_base: "https://node.mainnet.example".into(),
        },
        key: KeyFacts {
            key_name: "key_1".into(),
            derivation_path: format!("deneb-fusion/{MAINNET}/payment-agent/v1"),
            legacy: false,
        },
        owner: p(1),
        pauser: Some(p(2)),
        pause: PauseState::Paused,
        rules: Rules {
            policy: Policy {
                limits: vec![CoinLimit {
                    coin: CoinId(0),
                    per_tx: 10 * BIP,
                    daily: 700 * BIP,
                }],
                payout_allowlist: vec![a(10), a(11)],
                max_slippage_bps: 0,
                swap_floors: vec![],
                gas_reserve_per_tx: 200 * BIP,
                max_payload_bytes: 32,
            },
            split: Default::default(),
        },
        vendor_policy: VendorPolicy {
            coin: CoinId(0),
            vendors: vec![
                Vendor {
                    address: a(10),
                    name: "vendor-a".into(),
                    daily: 15 * BIP,
                    monthly: 40 * BIP,
                },
                Vendor {
                    address: a(11),
                    name: "vendor-b".into(),
                    daily: 15 * BIP,
                    monthly: 40 * BIP,
                },
            ],
            total_daily: 25 * BIP,
            total_monthly: 80 * BIP,
            approval_threshold: 5 * BIP,
        },
        cycles_balance: 1_800_000_000_000,
        cycles_daily_limit: 200_000_000_000,
        signatures_issued: 0,
        journal: JournalFacts {
            intents: 0,
            in_flight: 0,
            unknown: 0,
            last_consumed_nonce: None,
        },
        schedule: ScheduleFacts {
            recipients: 0,
            max_periods: 0,
            runner_enabled: false,
            timer_on: false,
            tick_secs: 0,
        },
    }
}

fn external() -> ExternalFacts {
    ExternalFacts {
        live_network: MAINNET.into(),
        live_catching_up: false,
        module_hash: HASH.into(),
        controllers: vec![p(1).to_text(), p(3).to_text()],
        agent_address: a(0xab).to_string(),
        transaction_count: 0,
        balance_pip: "0".into(),
        send_fee_pip: BIP.to_string(),
        send_fee_payload_bytes: 32,
    }
}

#[derive(CandidType)]
enum Reply {
    Ok(PreflightObserved),
}

/// The text `dfx canister call get_preflight_observed --query` prints: the real Candid
/// pretty-printer with the types of the checked-in `.did` (field names, `: nat` annotations).
fn dfx_text(o: &PreflightObserved) -> String {
    let did = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../canisters/fusion_agent/fusion_agent.did");
    let (env, actor, _) = candid_parser::check_file(&did).expect("did");
    let actor = actor.expect("service");
    let func = env
        .get_method(&actor, "get_preflight_observed")
        .expect("get_preflight_observed is in the .did");
    let bytes = candid::encode_one(Reply::Ok(o.clone())).unwrap();
    IDLArgs::from_bytes_with_types(&bytes, &env, &func.rets)
        .expect("decode with did types")
        .to_string()
}

fn run(e: &ExpectedConfig, o: &PreflightObserved, x: &ExternalFacts) -> (i32, String) {
    run_with(
        &serde_json::to_string(e).unwrap(),
        &dfx_text(o),
        &serde_json::to_string(x).unwrap(),
        false,
    )
}

#[test]
fn dfx_text_decodes_back_to_the_same_record() {
    let text = dfx_text(&observed());
    assert!(text.contains("Ok = record"), "{text}");
    assert_eq!(observed_from_candid_text(&text).unwrap(), observed());
}

#[test]
fn a_canister_as_planned_exits_0() {
    let (code, out) = run(&plan(), &observed(), &external());
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("GO: all 29 checks passed"), "{out}");
    assert!(!out.contains("FAIL"));
}

// ---- the five negatives of the brief, end to end ----

#[test]
fn wrong_network_exits_1() {
    let mut x = external();
    x.live_network = "minter-deneb-testnet-1".into();
    let (code, out) = run(&plan(), &observed(), &x);
    assert_eq!(code, 1);
    assert!(out.contains("FAIL  network.live"), "{out}");
    assert!(out.contains("NO-GO"));
}

#[test]
fn wrong_key_exits_1() {
    let mut o = observed();
    o.key.key_name = "test_key_1".into();
    let (code, out) = run(&plan(), &o, &external());
    assert_eq!(code, 1);
    assert!(out.contains("FAIL  key.name"), "{out}");
}

#[test]
fn limits_that_differ_from_the_plan_exit_1() {
    let mut o = observed();
    o.rules.policy.limits[0].per_tx = 11 * BIP;
    let (code, out) = run(&plan(), &o, &external());
    assert_eq!(code, 1);
    assert!(out.contains("FAIL  policy.limits"), "{out}");
}

#[test]
fn wrong_pauser_exits_1() {
    let mut o = observed();
    o.pauser = Some(p(9));
    let (code, out) = run(&plan(), &o, &external());
    assert_eq!(code, 1);
    assert!(out.contains("FAIL  roles.pauser"), "{out}");
}

#[test]
fn hash_mismatch_exits_1() {
    let mut x = external();
    x.module_hash = "11".repeat(32);
    let (code, out) = run(&plan(), &observed(), &x);
    assert_eq!(code, 1);
    assert!(out.contains("FAIL  wasm.hash"), "{out}");
}

// ---- bad input is never a pass ----

#[test]
fn unknown_field_in_the_plan_exits_2() {
    let mut v = serde_json::to_value(plan()).unwrap();
    v["per_txx"] = "10".into();
    let (code, out) = run_with(
        &v.to_string(),
        &dfx_text(&observed()),
        &serde_json::to_string(&external()).unwrap(),
        false,
    );
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("BAD INPUT"));
}

#[test]
fn a_plan_without_max_payload_bytes_exits_2() {
    let mut v = serde_json::to_value(plan()).unwrap();
    v.as_object_mut()
        .unwrap()
        .remove("max_payload_bytes")
        .unwrap();
    let (code, out) = run_with(
        &v.to_string(),
        &dfx_text(&observed()),
        &serde_json::to_string(&external()).unwrap(),
        false,
    );
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("BAD INPUT"));
}

#[test]
fn an_err_reply_from_the_canister_exits_2() {
    let (code, out) = run_with(
        &serde_json::to_string(&plan()).unwrap(),
        "(variant { Err = variant { Unauthorized } })",
        &serde_json::to_string(&external()).unwrap(),
        false,
    );
    assert_eq!(code, 2);
    assert!(out.contains("refused"), "{out}");
}

#[test]
fn malformed_candid_exits_2() {
    for bad in [
        "",
        "garbage",
        "(record { x = 1 : nat })",
        "(1 : nat, 2 : nat)",
    ] {
        let (code, _) = run_with(
            &serde_json::to_string(&plan()).unwrap(),
            bad,
            &serde_json::to_string(&external()).unwrap(),
            false,
        );
        assert_eq!(code, 2, "{bad:?}");
    }
}

#[test]
fn the_template_is_a_valid_plan_that_fails_until_it_is_filled() {
    let t = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/ops/mainnet-pilot.expected.template.json"),
    )
    .unwrap();
    let e = fusion_preflight_cli::expected_from_json(&t)
        .expect("template parses (deny_unknown_fields)");
    // numbers of the deployment plan
    assert_eq!(
        (
            e.per_tx.as_str(),
            e.daily.as_str(),
            e.gas_reserve_per_tx.as_str()
        ),
        ("10", "700", "200")
    );
    // the Send fee at 32 bytes (≈154 BIP on mainnet) fits the 200 BIP reserve, at 1024 (≈2018 BIP) it does not
    assert_eq!(e.max_payload_bytes, 32);
    assert_eq!(e.key_name, "key_1");
    assert_eq!(
        (
            e.vendor_policy.total_daily.as_str(),
            e.vendor_policy.total_monthly.as_str(),
            e.vendor_policy.approval_threshold.as_str()
        ),
        ("25", "80", "5")
    );
    assert_eq!(e.funding.amount, "1000");
    let (code, out) = run_with(
        &t,
        &dfx_text(&observed()),
        &serde_json::to_string(&external()).unwrap(),
        false,
    );
    assert_eq!(code, 1, "an unfilled template must never pass\n{out}");
}

#[test]
fn json_output_lists_every_check() {
    let (code, out) = run_with(
        &serde_json::to_string(&plan()).unwrap(),
        &dfx_text(&observed()),
        &serde_json::to_string(&external()).unwrap(),
        true,
    );
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["checks"].as_array().unwrap().len(), CheckId::ALL.len());
}

#[test]
fn args() {
    let ok = fusion_preflight_cli::parse_args(&[
        "--expected".into(),
        "e".into(),
        "--observed".into(),
        "-".into(),
        "--external".into(),
        "x".into(),
        "--json".into(),
    ])
    .unwrap();
    assert!(ok.json && ok.observed == "-");
    assert!(fusion_preflight_cli::parse_args(&["--expected".into(), "e".into()]).is_err());
    assert!(fusion_preflight_cli::parse_args(&["--nope".into()]).is_err());
}

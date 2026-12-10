//! The rules. One [`CheckId`] per rule of the pre-flight checklist (`docs/ops/mainnet-preflight.md`).

use crate::{
    parse_bip, ExpectedConfig, ExternalFacts, FundingPhase, PauseWanted, PreflightObserved,
};
use candid::Principal;
use fusion_policy::{PauseState, MAX_PAYLOAD_BYTES};
use fusion_signing::{DerivationPath, DENEB_TESTNET, LEGACY_POC_PATH};
use minter_tx::Address;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckId {
    Profile,
    NetworkBuild,
    NetworkLive,
    RpcBase,
    IcpMainnetBuild,
    KeyName,
    KeyBinding,
    WasmHash,
    Controllers,
    Owner,
    Pauser,
    PauseState,
    Limits,
    GasReserve,
    PayloadCap,
    SendFee,
    DailyCoversOnePayout,
    SwapsOff,
    SplitOff,
    ScheduleOff,
    Allowlist,
    VendorPolicy,
    VendorsAllowlisted,
    Cycles,
    JournalClean,
    NonceReconciled,
    FreshCanister,
    AgentAddress,
    Funding,
}

impl CheckId {
    pub const ALL: [CheckId; 29] = [
        CheckId::Profile,
        CheckId::NetworkBuild,
        CheckId::NetworkLive,
        CheckId::RpcBase,
        CheckId::IcpMainnetBuild,
        CheckId::KeyName,
        CheckId::KeyBinding,
        CheckId::WasmHash,
        CheckId::Controllers,
        CheckId::Owner,
        CheckId::Pauser,
        CheckId::PauseState,
        CheckId::Limits,
        CheckId::GasReserve,
        CheckId::PayloadCap,
        CheckId::SendFee,
        CheckId::DailyCoversOnePayout,
        CheckId::SwapsOff,
        CheckId::SplitOff,
        CheckId::ScheduleOff,
        CheckId::Allowlist,
        CheckId::VendorPolicy,
        CheckId::VendorsAllowlisted,
        CheckId::Cycles,
        CheckId::JournalClean,
        CheckId::NonceReconciled,
        CheckId::FreshCanister,
        CheckId::AgentAddress,
        CheckId::Funding,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            CheckId::Profile => "profile",
            CheckId::NetworkBuild => "network.build",
            CheckId::NetworkLive => "network.live",
            CheckId::RpcBase => "network.rpc_base",
            CheckId::IcpMainnetBuild => "build.icp_mainnet",
            CheckId::KeyName => "key.name",
            CheckId::KeyBinding => "key.binding",
            CheckId::WasmHash => "wasm.hash",
            CheckId::Controllers => "icp.controllers",
            CheckId::Owner => "roles.owner",
            CheckId::Pauser => "roles.pauser",
            CheckId::PauseState => "pause.state",
            CheckId::Limits => "policy.limits",
            CheckId::GasReserve => "policy.gas_reserve",
            CheckId::PayloadCap => "policy.payload_cap",
            CheckId::SendFee => "policy.send_fee",
            CheckId::DailyCoversOnePayout => "policy.daily_covers_payout",
            CheckId::SwapsOff => "policy.swaps_off",
            CheckId::SplitOff => "policy.split_off",
            CheckId::ScheduleOff => "schedule.off",
            CheckId::Allowlist => "policy.allowlist",
            CheckId::VendorPolicy => "vendors.policy",
            CheckId::VendorsAllowlisted => "vendors.allowlisted",
            CheckId::Cycles => "cycles",
            CheckId::JournalClean => "journal.clean",
            CheckId::NonceReconciled => "journal.nonce",
            CheckId::FreshCanister => "canister.fresh",
            CheckId::AgentAddress => "address.published",
            CheckId::Funding => "funding",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub id: CheckId,
    pub status: Status,
    pub expected: String,
    pub observed: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    /// `true` only if every check passed.
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.status == Status::Pass)
    }
    pub fn failed(&self) -> Vec<&Check> {
        self.checks
            .iter()
            .filter(|c| c.status == Status::Fail)
            .collect()
    }
    pub fn get(&self, id: CheckId) -> Option<&Check> {
        self.checks.iter().find(|c| c.id == id)
    }
}

/// Run every rule. Pure. Every [`CheckId`] is evaluated exactly once, in order; bad input in the
/// plan or in the facts is a `Fail`, never a `Pass`.
pub fn evaluate(e: &ExpectedConfig, o: &PreflightObserved, x: &ExternalFacts) -> Report {
    let checks = vec![
        profile(e),
        network_build(e, o),
        network_live(e, x),
        rpc_base(e, o),
        icp_mainnet_build(e, o),
        key_name(e, o),
        key_binding(e, o),
        wasm_hash(e, x),
        controllers(e, x),
        owner(e, o),
        pauser(e, o),
        pause_state(e, o),
        limits(e, o),
        gas_reserve(e, o),
        payload_cap(e, o),
        send_fee(o, x),
        daily_covers_one_payout(e, o),
        swaps_off(o),
        split_off(o),
        schedule_off(e, o),
        allowlist(e, o),
        vendor_policy(e, o),
        vendors_allowlisted(o),
        cycles(e, o),
        journal_clean(o),
        nonce_reconciled(o, x),
        fresh_canister(e, o, x),
        agent_address(e, x),
        funding(e, x),
    ];
    debug_assert_eq!(
        checks.iter().map(|c| c.id).collect::<Vec<_>>(),
        CheckId::ALL.to_vec()
    );
    Report { checks }
}

// ---------------------------------------------------------------- helpers ----

fn check(id: CheckId, ok: bool, expected: impl ToString, observed: impl ToString) -> Check {
    Check {
        id,
        status: if ok { Status::Pass } else { Status::Fail },
        expected: expected.to_string(),
        observed: observed.to_string(),
    }
}

/// A rule that could not even be evaluated (bad plan or bad fact).
fn bad_input(id: CheckId, what: impl ToString) -> Check {
    Check {
        id,
        status: Status::Fail,
        expected: "valid input".into(),
        observed: what.to_string(),
    }
}

fn bip(id: CheckId, field: &str, s: &str) -> Result<u128, Check> {
    parse_bip(s).map_err(|er| bad_input(id, format!("{field} = {s:?}: {er}")))
}

fn principal(id: CheckId, field: &str, s: &str) -> Result<Principal, Check> {
    Principal::from_text(s).map_err(|er| bad_input(id, format!("{field} = {s:?}: {er}")))
}

fn address(id: CheckId, field: &str, s: &str) -> Result<Address, Check> {
    Address::parse(s).map_err(|er| bad_input(id, format!("{field} = {s:?}: {er}")))
}

/// A plain non-negative integer (cycles, pip).
fn cycles_value(id: CheckId, field: &str, s: &str) -> Result<u128, Check> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad_input(
            id,
            format!("{field} = {s:?}: not a plain integer"),
        ));
    }
    s.parse()
        .map_err(|_| bad_input(id, format!("{field} = {s:?}: does not fit in u128")))
}

fn norm_hash(h: &str) -> String {
    h.trim().trim_start_matches("0x").to_ascii_lowercase()
}

fn is_sha256_hex(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(c) => return c,
        }
    };
}

fn sorted_addresses(v: &[Address]) -> Vec<[u8; 20]> {
    let mut v: Vec<[u8; 20]> = v.iter().map(|a| a.0).collect();
    v.sort_unstable();
    v
}

// ------------------------------------------------------------------ rules ----

fn profile(e: &ExpectedConfig) -> Check {
    let id = CheckId::Profile;
    let testnet_name = e.network == DENEB_TESTNET;
    let (ok, want) = match e.profile.as_str() {
        "mainnet" => (
            !testnet_name && !e.network.is_empty() && e.key_name == "key_1" && e.icp_mainnet,
            "mainnet: a network other than the Deneb testnet, key_1, icp_mainnet build",
        ),
        "testnet" => (testnet_name, "testnet: network minter-deneb-testnet-1"),
        _ => (false, "profile \"mainnet\" or \"testnet\""),
    };
    check(
        id,
        ok,
        want,
        format!(
            "profile {:?}, network {:?}, key {:?}, icp_mainnet {}",
            e.profile, e.network, e.key_name, e.icp_mainnet
        ),
    )
}

fn network_build(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    check(
        CheckId::NetworkBuild,
        !e.network.is_empty() && o.build.network == e.network,
        &e.network,
        &o.build.network,
    )
}

fn network_live(e: &ExpectedConfig, x: &ExternalFacts) -> Check {
    let mainnet_vs_testnet = e.profile == "mainnet" && x.live_network == DENEB_TESTNET;
    let ok = !e.network.is_empty()
        && x.live_network == e.network
        && !x.live_catching_up
        && !mainnet_vs_testnet;
    check(
        CheckId::NetworkLive,
        ok,
        format!("{} and not catching_up", e.network),
        format!("{}, catching_up {}", x.live_network, x.live_catching_up),
    )
}

fn rpc_base(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    check(
        CheckId::RpcBase,
        e.rpc_base.starts_with("https://") && o.build.rpc_base == e.rpc_base,
        &e.rpc_base,
        &o.build.rpc_base,
    )
}

fn icp_mainnet_build(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    check(
        CheckId::IcpMainnetBuild,
        o.build.icp_mainnet == e.icp_mainnet,
        e.icp_mainnet,
        o.build.icp_mainnet,
    )
}

fn key_name(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    check(
        CheckId::KeyName,
        !e.key_name.is_empty() && o.key.key_name == e.key_name,
        &e.key_name,
        &o.key.key_name,
    )
}

fn key_binding(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::KeyBinding;
    let bound = match DerivationPath::for_network(&e.network) {
        Ok(p) => String::from_utf8_lossy(p.as_bytes()).into_owned(),
        Err(er) => return bad_input(id, er),
    };
    let legacy_ok = e.profile == "testnet"
        && o.key.legacy
        && o.key.derivation_path.as_bytes() == LEGACY_POC_PATH;
    let ok = legacy_ok || (!o.key.legacy && o.key.derivation_path == bound);
    check(
        id,
        ok,
        format!("{bound} (not legacy)"),
        format!("{} (legacy {})", o.key.derivation_path, o.key.legacy),
    )
}

fn wasm_hash(e: &ExpectedConfig, x: &ExternalFacts) -> Check {
    let (want, got) = (norm_hash(&e.wasm_sha256), norm_hash(&x.module_hash));
    check(
        CheckId::WasmHash,
        is_sha256_hex(&want) && want == got,
        want,
        got,
    )
}

fn controllers(e: &ExpectedConfig, x: &ExternalFacts) -> Check {
    let id = CheckId::Controllers;
    let mut want = Vec::new();
    for c in &e.controllers {
        want.push(tri!(principal(id, "controllers", c)));
    }
    let mut got = Vec::new();
    for c in &x.controllers {
        got.push(tri!(principal(id, "live controllers", c)));
    }
    want.sort();
    want.dedup();
    got.sort();
    got.dedup();
    check(
        id,
        want.len() >= 2 && want == got,
        format!(
            "{} controllers (at least 2): {:?}",
            want.len(),
            e.controllers
        ),
        format!("{:?}", x.controllers),
    )
}

fn owner(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let want = tri!(principal(CheckId::Owner, "owner", &e.owner));
    check(CheckId::Owner, o.owner == want, want, o.owner)
}

fn pauser(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::Pauser;
    let want = tri!(principal(id, "pauser", &e.pauser));
    let want_owner = tri!(principal(id, "owner", &e.owner));
    let ok = want != want_owner && o.pauser == Some(want) && o.pauser != Some(o.owner);
    check(
        id,
        ok,
        format!("{want} (separate from the owner)"),
        format!("{:?}, owner {}", o.pauser.map(|p| p.to_text()), o.owner),
    )
}

fn pause_state(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let observed = match o.pause {
        PauseState::Paused => PauseWanted::Paused,
        PauseState::Running => PauseWanted::Running,
    };
    check(
        CheckId::PauseState,
        observed == e.pause,
        format!("{:?}", e.pause),
        format!("{observed:?}"),
    )
}

fn limits(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::Limits;
    let per_tx = tri!(bip(id, "per_tx", &e.per_tx));
    let daily = tri!(bip(id, "daily", &e.daily));
    let want = [(e.coin, per_tx, daily)];
    let got: Vec<(u32, u128, u128)> = o
        .rules
        .policy
        .limits
        .iter()
        .map(|l| (l.coin.0, l.per_tx, l.daily))
        .collect();
    check(id, got == want, format!("{want:?}"), format!("{got:?}"))
}

fn gas_reserve(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::GasReserve;
    let want = tri!(bip(id, "gas_reserve_per_tx", &e.gas_reserve_per_tx));
    check(
        id,
        want > 0 && o.rules.policy.gas_reserve_per_tx == want,
        want,
        o.rules.policy.gas_reserve_per_tx,
    )
}

fn payload_cap(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let want = e.max_payload_bytes;
    let got = o.rules.policy.max_payload_bytes;
    check(
        CheckId::PayloadCap,
        want <= MAX_PAYLOAD_BYTES && got == want,
        format!("{want} (≤ {MAX_PAYLOAD_BYTES})"),
        got,
    )
}

fn send_fee(o: &PreflightObserved, x: &ExternalFacts) -> Check {
    let id = CheckId::SendFee;
    let fee = tri!(cycles_value(id, "send_fee_pip", &x.send_fee_pip));
    let reserve = o.rules.policy.gas_reserve_per_tx;
    let cap = o.rules.policy.max_payload_bytes;
    let measured = x.send_fee_payload_bytes;
    check(
        id,
        measured == cap && fee > 0 && fee <= reserve,
        format!("live fee of a Send with a {cap}-byte payload > 0 and ≤ gas_reserve_per_tx ({reserve} pip)"),
        format!("{fee} pip for a {measured}-byte payload"),
    )
}

fn daily_covers_one_payout(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::DailyCoversOnePayout;
    let per_tx = tri!(bip(id, "per_tx", &e.per_tx));
    let daily = tri!(bip(id, "daily", &e.daily));
    let gas = tri!(bip(id, "gas_reserve_per_tx", &e.gas_reserve_per_tx));
    let need = per_tx.saturating_add(gas);
    let observed_daily = o.rules.policy.limits.first().map(|l| l.daily).unwrap_or(0);
    let observed_need = o
        .rules
        .policy
        .limits
        .first()
        .map(|l| l.per_tx)
        .unwrap_or(0)
        .saturating_add(o.rules.policy.gas_reserve_per_tx);
    check(
        id,
        daily >= need && observed_daily >= observed_need,
        format!("daily >= per_tx + gas_reserve ({need})"),
        format!("plan daily {daily}; canister daily {observed_daily} vs {observed_need}"),
    )
}

fn swaps_off(o: &PreflightObserved) -> Check {
    check(
        CheckId::SwapsOff,
        o.rules.policy.swap_floors.is_empty(),
        "no swap floors",
        format!("{} swap floors", o.rules.policy.swap_floors.len()),
    )
}

fn split_off(o: &PreflightObserved) -> Check {
    check(
        CheckId::SplitOff,
        o.rules.split.shares.is_empty(),
        "no split shares (scenario 2)",
        format!("{} shares", o.rules.split.shares.len()),
    )
}

fn schedule_off(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let s = &o.schedule;
    let off = s.recipients == 0 && s.max_periods == 0 && !s.runner_enabled && !s.timer_on;
    let observed = format!(
        "{} recipients, max_periods {}, runner {}, timer {}",
        s.recipients,
        s.max_periods,
        if s.runner_enabled { "on" } else { "off" },
        if s.timer_on { "on" } else { "off" },
    );
    if e.profile != "mainnet" {
        return check(
            CheckId::ScheduleOff,
            true,
            "not required (testnet)",
            observed,
        );
    }
    check(
        CheckId::ScheduleOff,
        off,
        "no recipients, max_periods 0, runner and timer off (scenario 2)",
        observed,
    )
}

fn allowlist(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::Allowlist;
    let mut want = Vec::new();
    for a in &e.payout_allowlist {
        want.push(tri!(address(id, "payout_allowlist", a)));
    }
    let (w, g) = (
        sorted_addresses(&want),
        sorted_addresses(&o.rules.policy.payout_allowlist),
    );
    check(
        id,
        !w.is_empty() && w == g,
        format!("{:?}", e.payout_allowlist),
        format!(
            "{:?}",
            o.rules
                .policy
                .payout_allowlist
                .iter()
                .map(|a| a.to_string())
                .collect::<Vec<_>>()
        ),
    )
}

fn vendor_policy(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::VendorPolicy;
    let ep = &e.vendor_policy;
    let total_daily = tri!(bip(id, "total_daily", &ep.total_daily));
    let total_monthly = tri!(bip(id, "total_monthly", &ep.total_monthly));
    let threshold = tri!(bip(id, "approval_threshold", &ep.approval_threshold));
    let per_tx = tri!(bip(id, "per_tx", &e.per_tx));
    let mut want = Vec::new();
    for v in &ep.vendors {
        want.push((
            tri!(address(id, "vendor", &v.address)).0,
            v.name.clone(),
            tri!(bip(id, "vendor daily", &v.daily)),
            tri!(bip(id, "vendor monthly", &v.monthly)),
        ));
    }
    want.sort();
    let mut got: Vec<_> = o
        .vendor_policy
        .vendors
        .iter()
        .map(|v| (v.address.0, v.name.clone(), v.daily, v.monthly))
        .collect();
    got.sort();
    let p = &o.vendor_policy;
    let plan_sane = threshold > 0 && threshold <= per_tx && !want.is_empty();
    let ok = plan_sane
        && p.coin.0 == e.coin
        && want == got
        && p.total_daily == total_daily
        && p.total_monthly == total_monthly
        && p.approval_threshold == threshold;
    check(
        id,
        ok,
        format!(
            "coin {}, {} vendors, total {}/{}, approval above {} (0 < threshold <= per_tx)",
            e.coin,
            want.len(),
            total_daily,
            total_monthly,
            threshold
        ),
        format!(
            "coin {}, {} vendors, total {}/{}, approval above {}",
            p.coin.0,
            got.len(),
            p.total_daily,
            p.total_monthly,
            p.approval_threshold
        ),
    )
}

fn vendors_allowlisted(o: &PreflightObserved) -> Check {
    let missing: Vec<String> = o
        .vendor_policy
        .vendors
        .iter()
        .filter(|v| !o.rules.policy.payout_allowlist.contains(&v.address))
        .map(|v| v.address.to_string())
        .collect();
    check(
        CheckId::VendorsAllowlisted,
        missing.is_empty() && !o.vendor_policy.vendors.is_empty(),
        "every vendor is in payout_allowlist",
        format!("missing: {missing:?}"),
    )
}

fn cycles(e: &ExpectedConfig, o: &PreflightObserved) -> Check {
    let id = CheckId::Cycles;
    let min = tri!(cycles_value(
        id,
        "min_cycles_balance",
        &e.min_cycles_balance
    ));
    let daily = tri!(cycles_value(
        id,
        "cycles_daily_limit",
        &e.cycles_daily_limit
    ));
    check(
        id,
        o.cycles_balance >= min && daily > 0 && o.cycles_daily_limit == daily,
        format!("balance >= {min}, daily limit {daily}"),
        format!(
            "balance {}, daily limit {}",
            o.cycles_balance, o.cycles_daily_limit
        ),
    )
}

fn journal_clean(o: &PreflightObserved) -> Check {
    let j = &o.journal;
    check(
        CheckId::JournalClean,
        j.in_flight == 0 && j.unknown == 0,
        "no intent in flight, none Unknown",
        format!(
            "{} in flight, {} unknown of {}",
            j.in_flight, j.unknown, j.intents
        ),
    )
}

fn nonce_reconciled(o: &PreflightObserved, x: &ExternalFacts) -> Check {
    let want = o.journal.last_consumed_nonce.unwrap_or(0);
    check(
        CheckId::NonceReconciled,
        x.transaction_count == want,
        format!("chain transaction_count = journal's last consumed nonce ({want})"),
        format!("chain transaction_count {}", x.transaction_count),
    )
}

fn fresh_canister(e: &ExpectedConfig, o: &PreflightObserved, x: &ExternalFacts) -> Check {
    if e.profile == "mainnet" && !e.fresh {
        return check(
            CheckId::FreshCanister,
            false,
            "fresh = true in a mainnet plan",
            "fresh = false",
        );
    }
    if !e.fresh {
        return check(CheckId::FreshCanister, true, "not required", "-");
    }
    let ok = o.signatures_issued == 0 && o.journal.intents == 0 && x.transaction_count == 0;
    check(
        CheckId::FreshCanister,
        ok,
        "0 signatures, 0 intents, 0 chain transactions",
        format!(
            "{} signatures, {} intents, {} chain transactions",
            o.signatures_issued, o.journal.intents, x.transaction_count
        ),
    )
}

fn agent_address(e: &ExpectedConfig, x: &ExternalFacts) -> Check {
    let id = CheckId::AgentAddress;
    let want = tri!(address(id, "funding.address", &e.funding.address));
    let got = tri!(address(id, "agent_address", &x.agent_address));
    check(id, want == got, want, got)
}

fn funding(e: &ExpectedConfig, x: &ExternalFacts) -> Check {
    let id = CheckId::Funding;
    let f = &e.funding;
    let amount = tri!(bip(id, "funding.amount", &f.amount));
    let max = tri!(bip(id, "funding.max_amount", &f.max_amount));
    let per_tx = tri!(bip(id, "per_tx", &e.per_tx));
    let gas = tri!(bip(id, "gas_reserve_per_tx", &e.gas_reserve_per_tx));
    let balance = tri!(cycles_value(id, "balance_pip", &x.balance_pip));
    let need = per_tx.saturating_add(gas);
    let plan_ok = amount >= need && amount <= max;
    let (balance_ok, balance_want) = match f.phase {
        FundingPhase::BeforeFunding => (
            balance == 0,
            "balance 0 before funding approval".to_string(),
        ),
        FundingPhase::AfterFunding => (
            balance >= need && balance <= max,
            format!("balance between {need} and {max}"),
        ),
    };
    check(
        id,
        plan_ok && balance_ok,
        format!("amount in [{need}, {max}]; {balance_want}"),
        format!("amount {amount}; balance {balance}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;
    use candid::Principal;
    use fusion_policy::{CoinLimit, PauseState, Policy, Rules, VendorPolicy};
    use minter_tx::{Address, CoinId};

    const MAINNET: &str = "minter-mainnet-6";
    const TESTNET: &str = "minter-deneb-testnet-1";
    const HASH: &str = "79b1e4faa341306efe8fbeab4881fc5169720461f7f5de1590a37e183097f7e3";
    const BIP: u128 = 1_000_000_000_000_000_000;
    const RPC: &str = "https://node.mainnet.example";

    fn p(n: u8) -> Principal {
        Principal::from_slice(&[n; 29])
    }
    fn a(n: u8) -> Address {
        Address([n; 20])
    }
    fn bip(n: u128) -> u128 {
        n * BIP
    }

    /// The pilot plan as the operator would write it.
    fn plan() -> ExpectedConfig {
        ExpectedConfig {
            network: MAINNET.into(),
            icp_mainnet: true,
            rpc_base: RPC.into(),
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
                address: "Mx".to_string() + &"ab".repeat(20),
                amount: "1000".into(),
                max_amount: "1000".into(),
                phase: FundingPhase::BeforeFunding,
            },
        }
    }

    /// A canister configured exactly as the plan says.
    fn observed() -> PreflightObserved {
        let path = format!("deneb-fusion/{MAINNET}/payment-agent/v1");
        PreflightObserved {
            build: BuildFacts {
                network: MAINNET.into(),
                icp_mainnet: true,
                version: "0.1.0".into(),
                rpc_base: RPC.into(),
            },
            key: KeyFacts {
                key_name: "key_1".into(),
                derivation_path: path,
                legacy: false,
            },
            owner: p(1),
            pauser: Some(p(2)),
            pause: PauseState::Paused,
            rules: Rules {
                policy: Policy {
                    limits: vec![CoinLimit {
                        coin: CoinId(0),
                        per_tx: bip(10),
                        daily: bip(700),
                    }],
                    payout_allowlist: vec![a(10), a(11)],
                    max_slippage_bps: 0,
                    swap_floors: vec![],
                    gas_reserve_per_tx: bip(200),
                    max_payload_bytes: 32,
                },
                split: Default::default(),
            },
            vendor_policy: VendorPolicy {
                coin: CoinId(0),
                vendors: vec![
                    fusion_policy::Vendor {
                        address: a(10),
                        name: "vendor-a".into(),
                        daily: bip(15),
                        monthly: bip(40),
                    },
                    fusion_policy::Vendor {
                        address: a(11),
                        name: "vendor-b".into(),
                        daily: bip(15),
                        monthly: bip(40),
                    },
                ],
                total_daily: bip(25),
                total_monthly: bip(80),
                approval_threshold: bip(5),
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
            agent_address: "Mx".to_string() + &"ab".repeat(20),
            transaction_count: 0,
            balance_pip: "0".into(),
            send_fee_pip: bip(1).to_string(),
            send_fee_payload_bytes: 32,
        }
    }

    fn run(e: &ExpectedConfig, o: &PreflightObserved, x: &ExternalFacts) -> Report {
        evaluate(e, o, x)
    }

    /// The report has failed exactly the given rules and no others.
    fn assert_fails(r: &Report, ids: &[CheckId]) {
        let got: Vec<CheckId> = r.failed().iter().map(|c| c.id).collect();
        for id in ids {
            assert!(
                got.contains(id),
                "{} should fail; failed: {:?}",
                id.as_str(),
                got.iter().map(|i| i.as_str()).collect::<Vec<_>>()
            );
        }
        assert_eq!(
            got.len(),
            ids.len(),
            "unexpected failures: {:?}",
            r.failed()
                .iter()
                .map(|c| (c.id.as_str(), &c.expected, &c.observed))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_canister_as_planned_passes_every_check() {
        let r = run(&plan(), &observed(), &external());
        assert!(r.ok(), "{:?}", r.failed());
        for id in CheckId::ALL {
            assert!(r.get(id).is_some(), "{} was not evaluated", id.as_str());
        }
        assert_eq!(r.checks.len(), CheckId::ALL.len());
    }

    // ---- network ----

    #[test]
    fn wrong_network_in_the_build_fails() {
        let mut o = observed();
        o.build.network = TESTNET.into();
        // the build name is also what the plan's key binding is built from
        o.key.derivation_path = format!("deneb-fusion/{TESTNET}/payment-agent/v1");
        assert_fails(
            &run(&plan(), &o, &external()),
            &[CheckId::NetworkBuild, CheckId::KeyBinding],
        );
    }

    #[test]
    fn wrong_live_network_fails() {
        let mut x = external();
        x.live_network = "minter-mainnet-5".into();
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::NetworkLive]);
    }

    #[test]
    fn live_testnet_is_never_the_mainnet_pilot() {
        let mut x = external();
        x.live_network = TESTNET.into();
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::NetworkLive]);
    }

    #[test]
    fn rpc_base_of_another_network_fails() {
        // a mainnet build that still talks to the testnet node (the base is compiled in)
        let mut o = observed();
        o.build.rpc_base = "https://node.example".into();
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::RpcBase]);
        let mut e = plan();
        e.rpc_base = String::new();
        assert!(
            !run(&e, &observed(), &external()).ok(),
            "an empty rpc_base in the plan is never a pass"
        );
    }

    #[test]
    fn a_node_that_is_catching_up_fails() {
        let mut x = external();
        x.live_catching_up = true;
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::NetworkLive]);
    }

    #[test]
    fn mainnet_profile_refuses_a_testnet_plan_and_test_key() {
        // the plan itself is wrong: everything matches, but the profile forbids it
        let mut e = plan();
        let mut o = observed();
        let mut x = external();
        e.network = TESTNET.into();
        o.build.network = TESTNET.into();
        x.live_network = TESTNET.into();
        o.key.derivation_path = format!("deneb-fusion/{TESTNET}/payment-agent/v1");
        e.key_name = "test_key_1".into();
        o.key.key_name = "test_key_1".into();
        assert_fails(&run(&e, &o, &x), &[CheckId::Profile, CheckId::NetworkLive]);
    }

    #[test]
    fn testnet_profile_is_the_exact_testnet_name_only() {
        for net in [
            "minter-deneb-testnet-2",
            "Minter-Deneb-Testnet-1",
            "minter-mainnet-5",
        ] {
            let mut e = plan();
            e.profile = "testnet".into();
            e.network = net.into();
            let r = run(&e, &observed(), &external());
            assert_eq!(
                r.get(CheckId::Profile).map(|c| c.status),
                Some(Status::Fail),
                "{net}"
            );
        }
    }

    #[test]
    fn wrong_icp_build_flag_fails() {
        let mut o = observed();
        o.build.icp_mainnet = false;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::IcpMainnetBuild]);
    }

    // ---- key ----

    #[test]
    fn wrong_key_fails() {
        let mut o = observed();
        o.key.key_name = "test_key_1".into();
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::KeyName]);
    }

    #[test]
    fn a_legacy_or_foreign_derivation_path_fails() {
        let mut o = observed();
        o.key.derivation_path = "deneb-fusion/poc/payment-agent/v1".into();
        o.key.legacy = true;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::KeyBinding]);
        let mut o = observed();
        o.key.derivation_path = format!("deneb-fusion/{TESTNET}/payment-agent/v1");
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::KeyBinding]);
    }

    // ---- wasm, controllers ----

    #[test]
    fn hash_mismatch_fails() {
        let mut x = external();
        x.module_hash = "00".repeat(32);
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::WasmHash]);
    }

    #[test]
    fn hash_compare_ignores_case_and_0x_but_nothing_else() {
        let mut x = external();
        x.module_hash = format!("0x{}", HASH.to_uppercase());
        assert!(run(&plan(), &observed(), &x).ok());
        x.module_hash = HASH[..63].to_string();
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::WasmHash]);
        let mut e = plan();
        e.wasm_sha256 = String::new();
        assert!(
            !run(&e, &observed(), &external()).ok(),
            "an empty expected hash is never a pass"
        );
    }

    #[test]
    fn controllers_must_match_and_be_at_least_two() {
        let mut x = external();
        x.controllers = vec![p(1).to_text()];
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::Controllers]);
        let mut x = external();
        x.controllers = vec![p(1).to_text(), p(9).to_text()];
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::Controllers]);
        // the plan itself with one controller is refused, even if reality matches
        let mut e = plan();
        e.controllers = vec![p(1).to_text()];
        let mut x = external();
        x.controllers = vec![p(1).to_text()];
        assert_fails(&run(&e, &observed(), &x), &[CheckId::Controllers]);
    }

    // ---- roles, pause ----

    #[test]
    fn wrong_owner_fails() {
        let mut o = observed();
        o.owner = p(9);
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::Owner]);
    }

    #[test]
    fn wrong_or_missing_pauser_fails() {
        let mut o = observed();
        o.pauser = Some(p(9));
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::Pauser]);
        let mut o = observed();
        o.pauser = None;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::Pauser]);
    }

    #[test]
    fn pauser_equal_to_owner_fails_even_if_the_plan_says_so() {
        let mut e = plan();
        e.pauser = p(1).to_text();
        let mut o = observed();
        o.pauser = Some(p(1));
        assert_fails(&run(&e, &o, &external()), &[CheckId::Pauser]);
    }

    #[test]
    fn running_agent_fails_when_the_plan_wants_pause() {
        let mut o = observed();
        o.pause = PauseState::Running;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::PauseState]);
    }

    // ---- policy ----

    #[test]
    fn limits_that_differ_from_the_plan_fail() {
        for (per_tx, daily) in [(11, 700), (10, 701), (10, 600)] {
            let mut o = observed();
            o.rules.policy.limits = vec![CoinLimit {
                coin: CoinId(0),
                per_tx: bip(per_tx),
                daily: bip(daily),
            }];
            let r = run(&plan(), &o, &external());
            assert!(
                r.get(CheckId::Limits).unwrap().status == Status::Fail,
                "{per_tx}/{daily}"
            );
        }
    }

    #[test]
    fn no_limit_or_an_extra_coin_limit_fails() {
        let mut o = observed();
        o.rules.policy.limits = vec![];
        assert!(
            run(&plan(), &o, &external())
                .get(CheckId::Limits)
                .unwrap()
                .status
                == Status::Fail
        );
        let mut o = observed();
        o.rules.policy.limits.push(CoinLimit {
            coin: CoinId(1993),
            per_tx: 1,
            daily: 1,
        });
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::Limits]);
    }

    #[test]
    fn gas_reserve_that_differs_fails() {
        let mut o = observed();
        o.rules.policy.gas_reserve_per_tx = bip(100);
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::GasReserve]);
        o.rules.policy.gas_reserve_per_tx = 0;
        assert!(
            run(&plan(), &o, &external())
                .get(CheckId::GasReserve)
                .unwrap()
                .status
                == Status::Fail
        );
    }

    #[test]
    fn a_plan_whose_daily_cannot_pay_one_payout_is_refused() {
        // first plan version: daily 30 with a 98+ BIP fee: nothing could ever be paid
        let mut e = plan();
        e.daily = "100".into();
        let mut o = observed();
        o.rules.policy.limits = vec![CoinLimit {
            coin: CoinId(0),
            per_tx: bip(10),
            daily: bip(100),
        }];
        assert_fails(&run(&e, &o, &external()), &[CheckId::DailyCoversOnePayout]);
    }

    #[test]
    fn swaps_must_be_off() {
        let mut o = observed();
        o.rules.policy.swap_floors = vec![fusion_policy::SwapFloor {
            coin_in: CoinId(0),
            coin_out: CoinId(1993),
            min_out_per_coin_in: 1,
        }];
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::SwapsOff]);
    }

    #[test]
    fn split_rule_must_be_empty_in_scenario_2() {
        let mut o = observed();
        o.rules.split.shares = vec![fusion_policy::Share {
            to: a(10),
            bps: 10_000,
        }];
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::SplitOff]);
    }

    #[test]
    fn allowlist_must_equal_the_plan() {
        let mut o = observed();
        o.rules.policy.payout_allowlist.push(a(99));
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::Allowlist]);
        let mut o = observed();
        o.rules.policy.payout_allowlist.pop();
        assert!(
            run(&plan(), &o, &external())
                .get(CheckId::Allowlist)
                .unwrap()
                .status
                == Status::Fail
        );
        let mut o = observed();
        o.rules.policy.payout_allowlist = vec![];
        assert!(
            run(&plan(), &o, &external())
                .get(CheckId::Allowlist)
                .unwrap()
                .status
                == Status::Fail
        );
        // order does not matter
        let mut o = observed();
        o.rules.policy.payout_allowlist = vec![a(11), a(10)];
        assert!(run(&plan(), &o, &external()).ok());
    }

    // ---- vendors ----

    #[test]
    fn vendor_budgets_that_differ_fail() {
        let mut o = observed();
        o.vendor_policy.total_daily = bip(26);
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::VendorPolicy]);
        let mut o = observed();
        o.vendor_policy.total_monthly = bip(81);
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::VendorPolicy]);
        let mut o = observed();
        o.vendor_policy.approval_threshold = bip(6);
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::VendorPolicy]);
        let mut o = observed();
        o.vendor_policy.vendors[0].daily = bip(16);
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::VendorPolicy]);
        let mut o = observed();
        o.vendor_policy.vendors[1].monthly = bip(41);
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::VendorPolicy]);
    }

    #[test]
    fn approval_off_or_a_foreign_vendor_fails() {
        let mut o = observed();
        o.vendor_policy.approval_threshold = 0;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::VendorPolicy]);
        let mut o = observed();
        o.vendor_policy.vendors.push(fusion_policy::Vendor {
            address: a(77),
            name: "x".into(),
            daily: 1,
            monthly: 1,
        });
        assert!(
            run(&plan(), &o, &external())
                .get(CheckId::VendorPolicy)
                .unwrap()
                .status
                == Status::Fail
        );
        let mut o = observed();
        o.vendor_policy.coin = CoinId(1993);
        assert!(
            run(&plan(), &o, &external())
                .get(CheckId::VendorPolicy)
                .unwrap()
                .status
                == Status::Fail
        );
    }

    #[test]
    fn a_vendor_missing_from_the_allowlist_could_never_be_paid() {
        let mut e = plan();
        let mut o = observed();
        e.payout_allowlist = vec![a(10).to_string()];
        o.rules.policy.payout_allowlist = vec![a(10)];
        assert_fails(&run(&e, &o, &external()), &[CheckId::VendorsAllowlisted]);
    }

    #[test]
    fn approval_threshold_above_per_tx_fails() {
        // Approval would never trigger: a bigger invoice than per_tx is refused anyway, but the
        // plan says "above 5 BIP waits for the owner"; a threshold over per_tx disables it.
        let mut e = plan();
        e.vendor_policy.approval_threshold = "11".into();
        let mut o = observed();
        o.vendor_policy.approval_threshold = bip(11);
        assert_fails(&run(&e, &o, &external()), &[CheckId::VendorPolicy]);
    }

    // ---- cycles ----

    #[test]
    fn low_cycles_balance_or_wrong_daily_limit_fails() {
        let mut o = observed();
        o.cycles_balance = 1_000_000_000_000;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::Cycles]);
        let mut o = observed();
        o.cycles_daily_limit = 0;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::Cycles]);
    }

    // ---- journal, nonce ----

    #[test]
    fn an_intent_in_flight_fails() {
        let mut o = observed();
        o.journal = JournalFacts {
            intents: 1,
            in_flight: 1,
            unknown: 0,
            last_consumed_nonce: None,
        };
        let mut e = plan();
        e.fresh = false;
        assert!(
            run(&e, &o, &external())
                .get(CheckId::JournalClean)
                .unwrap()
                .status
                == Status::Fail
        );
    }

    #[test]
    fn an_unknown_intent_fails() {
        let mut o = observed();
        o.journal = JournalFacts {
            intents: 1,
            in_flight: 1,
            unknown: 1,
            last_consumed_nonce: None,
        };
        let mut e = plan();
        e.fresh = false;
        assert!(
            run(&e, &o, &external())
                .get(CheckId::JournalClean)
                .unwrap()
                .status
                == Status::Fail
        );
    }

    #[test]
    fn nonce_must_match_the_chain() {
        // journal says 2 nonces consumed; chain agrees → pass
        let mut e = plan();
        e.fresh = false;
        let mut o = observed();
        o.journal = JournalFacts {
            intents: 2,
            in_flight: 0,
            unknown: 0,
            last_consumed_nonce: Some(2),
        };
        let mut x = external();
        x.transaction_count = 2;
        assert!(
            run(&e, &o, &x)
                .get(CheckId::NonceReconciled)
                .unwrap()
                .status
                == Status::Pass
        );
        // chain is ahead of the journal: somebody else signed with this address
        x.transaction_count = 3;
        assert_fails(
            &run(&e, &o, &x),
            &[CheckId::FreshCanister, CheckId::NonceReconciled],
        );
        // journal is ahead of the chain: a booked tx never landed
        x.transaction_count = 1;
        assert_fails(
            &run(&e, &o, &x),
            &[CheckId::FreshCanister, CheckId::NonceReconciled],
        );
    }

    #[test]
    fn a_fresh_canister_has_no_history() {
        let mut o = observed();
        o.signatures_issued = 1;
        assert_fails(&run(&plan(), &o, &external()), &[CheckId::FreshCanister]);
        // a fresh canister whose address already sent transactions: not fresh
        let mut x = external();
        x.transaction_count = 1;
        let r = run(&plan(), &observed(), &x);
        assert!(
            r.get(CheckId::FreshCanister).unwrap().status == Status::Fail
                || r.get(CheckId::NonceReconciled).unwrap().status == Status::Fail
        );
        assert!(!r.ok());
    }

    #[test]
    fn a_mainnet_plan_must_be_fresh() {
        let mut e = plan();
        e.fresh = false;
        assert_fails(
            &run(&e, &observed(), &external()),
            &[CheckId::FreshCanister],
        );
    }

    // ---- schedule, send fee ----

    #[test]
    fn a_default_schedule_passes() {
        let r = run(&plan(), &observed(), &external());
        assert!(r.get(CheckId::ScheduleOff).unwrap().status == Status::Pass);
    }

    #[test]
    fn any_schedule_or_runner_fails_on_mainnet() {
        let cases: [fn(&mut ScheduleFacts); 4] = [
            |s| s.recipients = 1,
            |s| s.max_periods = 3,
            |s| s.runner_enabled = true,
            |s| s.timer_on = true,
        ];
        for set in cases {
            let mut o = observed();
            set(&mut o.schedule);
            assert_fails(&run(&plan(), &o, &external()), &[CheckId::ScheduleOff]);
        }
    }

    #[test]
    fn a_testnet_plan_may_run_a_schedule() {
        let mut e = plan();
        e.profile = "testnet".into();
        let mut o = observed();
        o.schedule = ScheduleFacts {
            recipients: 2,
            max_periods: 3,
            runner_enabled: true,
            timer_on: true,
            tick_secs: 60,
        };
        let r = run(&e, &o, &external());
        assert!(r.get(CheckId::ScheduleOff).unwrap().status == Status::Pass);
    }

    #[test]
    fn the_payload_cap_must_match_the_plan() {
        let mut o = observed();
        o.rules.policy.max_payload_bytes = 33;
        let mut x = external();
        x.send_fee_payload_bytes = 33;
        assert_fails(&run(&plan(), &o, &x), &[CheckId::PayloadCap]);
        let mut e = plan();
        e.max_payload_bytes = MAX_PAYLOAD_BYTES + 1;
        o.rules.policy.max_payload_bytes = MAX_PAYLOAD_BYTES + 1;
        x.send_fee_payload_bytes = MAX_PAYLOAD_BYTES + 1;
        assert_fails(&run(&e, &o, &x), &[CheckId::PayloadCap]);
    }

    #[test]
    fn the_send_fee_must_be_measured_at_the_payload_cap() {
        let mut x = external();
        x.send_fee_payload_bytes = 0;
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::SendFee]);
        x.send_fee_payload_bytes = MAX_PAYLOAD_BYTES;
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::SendFee]);
    }

    #[test]
    fn the_send_fee_must_fit_the_gas_reserve() {
        let mut x = external();
        x.send_fee_pip = bip(200).to_string();
        let r = run(&plan(), &observed(), &x);
        assert!(r.get(CheckId::SendFee).unwrap().status == Status::Pass);
        for bad in [
            (bip(200) + 1).to_string(),
            "0".into(),
            "1e18".into(),
            "".into(),
            "-1".into(),
        ] {
            x.send_fee_pip = bad;
            assert_fails(&run(&plan(), &observed(), &x), &[CheckId::SendFee]);
        }
    }

    // ---- address, funding ----

    #[test]
    fn the_address_must_be_the_published_one() {
        let mut x = external();
        x.agent_address = "Mx".to_string() + &"cd".repeat(20);
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::AgentAddress]);
    }

    #[test]
    fn funding_before_the_yes_fails() {
        let mut x = external();
        x.balance_pip = bip(1).to_string();
        assert_fails(&run(&plan(), &observed(), &x), &[CheckId::Funding]);
    }

    #[test]
    fn funding_amount_must_cover_a_payout_and_stay_under_the_cap() {
        // 10 payout + 200 reserve = 210 minimum
        let mut e = plan();
        e.funding.amount = "209".into();
        assert_fails(&run(&e, &observed(), &external()), &[CheckId::Funding]);
        let mut e = plan();
        e.funding.amount = "1001".into();
        assert_fails(&run(&e, &observed(), &external()), &[CheckId::Funding]);
        let mut e = plan();
        e.funding.amount = "210".into();
        assert!(run(&e, &observed(), &external()).ok());
    }

    #[test]
    fn after_funding_the_balance_must_have_landed() {
        let mut e = plan();
        e.funding.phase = FundingPhase::AfterFunding;
        let mut x = external();
        x.balance_pip = bip(1000).to_string();
        assert!(
            run(&e, &observed(), &x).ok(),
            "{:?}",
            run(&e, &observed(), &x).failed()
        );
        x.balance_pip = bip(5).to_string();
        assert_fails(&run(&e, &observed(), &x), &[CheckId::Funding]);
        x.balance_pip = "0".into();
        assert_fails(&run(&e, &observed(), &x), &[CheckId::Funding]);
        x.balance_pip = bip(1500).to_string();
        assert_fails(&run(&e, &observed(), &x), &[CheckId::Funding]);
    }

    // ---- bad input is a fail, never a pass or a panic ----

    #[test]
    fn unparsable_plan_values_fail_instead_of_passing() {
        let mut e = plan();
        e.per_tx = "ten".into();
        e.gas_reserve_per_tx = "-1".into();
        e.vendor_policy.total_daily = "".into();
        e.funding.amount = "1e3".into();
        e.min_cycles_balance = "x".into();
        e.payout_allowlist = vec!["not-an-address".into()];
        let r = run(&e, &observed(), &external());
        assert!(!r.ok());
        assert_eq!(r.checks.len(), CheckId::ALL.len());
        for id in [
            CheckId::Limits,
            CheckId::GasReserve,
            CheckId::VendorPolicy,
            CheckId::Funding,
            CheckId::Cycles,
            CheckId::Allowlist,
        ] {
            assert!(r.get(id).unwrap().status == Status::Fail, "{}", id.as_str());
        }
        let mut x = external();
        x.balance_pip = "abc".into();
        assert!(
            run(&plan(), &observed(), &x)
                .get(CheckId::Funding)
                .unwrap()
                .status
                == Status::Fail
        );
        let mut e = plan();
        e.owner = "not a principal".into();
        assert!(
            run(&e, &observed(), &external())
                .get(CheckId::Owner)
                .unwrap()
                .status
                == Status::Fail
        );
    }

    #[test]
    fn bip_parser() {
        assert_eq!(parse_bip("10"), Ok(10 * BIP));
        assert_eq!(parse_bip("0.5"), Ok(BIP / 2));
        assert_eq!(parse_bip("0.000000000000000001"), Ok(1));
        assert_eq!(parse_bip(""), Err(BipError::Empty));
        assert_eq!(parse_bip(".5"), Err(BipError::Empty));
        assert_eq!(parse_bip("-1"), Err(BipError::BadChar('-')));
        assert_eq!(parse_bip("1e3"), Err(BipError::BadChar('e')));
        assert_eq!(
            parse_bip("0.0000000000000000001"),
            Err(BipError::TooManyDecimals)
        );
        assert_eq!(parse_bip("340282366920938463464"), Err(BipError::Overflow));
    }
}

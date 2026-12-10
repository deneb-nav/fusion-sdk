//! The plan as a file. Amounts of the Minter coin are decimal strings in whole coins
//! ("10", "0.5"); cycles are plain integers as strings.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BipError {
    Empty,
    BadChar(char),
    TooManyDecimals,
    Overflow,
}

impl core::fmt::Display for BipError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BipError::Empty => write!(f, "empty amount"),
            BipError::BadChar(c) => write!(f, "bad character {c:?} in amount"),
            BipError::TooManyDecimals => write!(f, "more than 18 decimals"),
            BipError::Overflow => write!(f, "amount does not fit in u128"),
        }
    }
}

/// "10" → 10·10^18 pip, "0.5" → 5·10^17. No sign, no exponent, at most 18 decimals.
pub fn parse_bip(s: &str) -> Result<u128, BipError> {
    if s.is_empty() {
        return Err(BipError::Empty);
    }
    let (whole, frac) = match s.split_once('.') {
        Some((w, f)) => (w, f),
        None => (s, ""),
    };
    if whole.is_empty() {
        return Err(BipError::Empty);
    }
    if let Some(c) = whole
        .chars()
        .chain(frac.chars())
        .find(|c| !c.is_ascii_digit())
    {
        return Err(BipError::BadChar(c));
    }
    if frac.len() > 18 {
        return Err(BipError::TooManyDecimals);
    }
    let whole: u128 = whole.parse().map_err(|_| BipError::Overflow)?;
    let frac_pip: u128 = if frac.is_empty() {
        0
    } else {
        format!("{frac:0<18}")
            .parse()
            .map_err(|_| BipError::Overflow)?
    };
    whole
        .checked_mul(1_000_000_000_000_000_000)
        .and_then(|w| w.checked_add(frac_pip))
        .ok_or(BipError::Overflow)
}

/// Expected stop switch at the moment of the check.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseWanted {
    Paused,
    Running,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FundingPhase {
    /// The address must be empty: nothing was sent before the funding approval.
    BeforeFunding,
    /// The funding landed: the balance must cover one payout, the gas reserve and then some.
    AfterFunding,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExpectedVendor {
    pub address: String,
    pub name: String,
    pub daily: String,
    pub monthly: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExpectedVendorPolicy {
    pub vendors: Vec<ExpectedVendor>,
    pub total_daily: String,
    pub total_monthly: String,
    pub approval_threshold: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExpectedFunding {
    /// The agent address the owner said "yes" to (published before funding).
    pub address: String,
    /// The funding amount, BIP. Must cover one payout plus its gas reserve.
    pub amount: String,
    /// Hard cap approved by the owner, BIP. The amount must not exceed it.
    pub max_amount: String,
    pub phase: FundingPhase,
}

/// The pilot plan. Deny unknown fields: a typo in the file is an error, not a silent default.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExpectedConfig {
    /// `/status.network` the canister must sign for. Fixed in the plan, read live before build.
    pub network: String,
    pub icp_mainnet: bool,
    /// Base URL of the Minter node of that network (compiled into the wasm). Never the node of
    /// another network.
    pub rpc_base: String,
    /// `"mainnet"` or `"testnet"`. A mainnet profile additionally forbids a testnet network,
    /// a test key and a legacy derivation path.
    pub profile: String,
    pub key_name: String,
    /// sha256 of the wasm (`tools/build-wasm-linux.sh`), lowercase hex.
    pub wasm_sha256: String,
    pub owner: String,
    pub pauser: String,
    /// ICP controllers; at least two, no blackhole, unless the plan says otherwise.
    pub controllers: Vec<String>,
    pub pause: PauseWanted,
    /// A new canister: empty journal, no signatures yet.
    pub fresh: bool,
    pub coin: u32,
    pub per_tx: String,
    pub daily: String,
    pub gas_reserve_per_tx: String,
    /// `Policy::max_payload_bytes`; the Send fee is measured at this length.
    pub max_payload_bytes: u32,
    pub payout_allowlist: Vec<String>,
    pub vendor_policy: ExpectedVendorPolicy,
    /// CyclesBudget, cycles per UTC day.
    pub cycles_daily_limit: String,
    /// The canister must hold at least this many cycles.
    pub min_cycles_balance: String,
    pub funding: ExpectedFunding,
}

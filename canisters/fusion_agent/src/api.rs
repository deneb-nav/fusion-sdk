//! Interface records of the canister (Candid). Domain types (`Rules`, `Intent`, `Invoice`, …)
//! are exposed as they are; these records only group them for one call.

use candid::{CandidType, Deserialize, Principal};
use fusion_ops::{
    AddressInfo, CostSample, IntakeOutcome, Intent, IntentStatus, Invoice, PaymentBook, RunBook,
};
use fusion_policy::{PauseState, Schedule, SpendLedger, VendorLedger, VendorPolicy};
use minter_tx::Address;

#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RolesView {
    pub owner: Principal,
    pub pauser: Option<Principal>,
}

/// Where the agent's Minter address comes from. The address is a function of the tECDSA key and
/// this derivation path; the path is persisted and never changes across upgrades.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct KeyBindingView {
    pub key_name: String,
    pub derivation_path: String,
    /// `true` for a canister deployed by the PoC build (kept on its funded address)
    pub legacy: bool,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct AgentStateView {
    pub pause: PauseState,
    pub day: u64,
    /// every tECDSA request ever issued (evidence: refusals sign nothing)
    pub signatures_issued: u64,
    pub intents: u64,
    pub spend: SpendLedger,
    pub book: PaymentBook,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct AddressInfoView {
    pub address: Address,
    pub info: AddressInfo,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct ScanResult {
    /// window (from, to] that was scanned
    pub from: u64,
    pub to: u64,
    pub outcomes: Vec<IntakeOutcome>,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct CostSummary {
    pub kind: String,
    pub count: u64,
    pub avg_cycles: u128,
    pub min_ms: u64,
    pub avg_ms: u64,
    pub max_ms: u64,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct CyclesReport {
    pub balance: u128,
    pub daily_limit: u128,
    pub day: u64,
    pub spent_today: u128,
    pub summary: Vec<CostSummary>,
    pub samples: Vec<CostSample>,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct InvoicesView {
    pub policy: VendorPolicy,
    pub ledger: VendorLedger,
    pub invoices: Vec<Invoice>,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct ScheduleView {
    pub timer_on: bool,
    pub tick_secs: u64,
    pub abs_period_now: u64,
    pub schedule: Schedule,
    pub runs: RunBook,
}

/// What one scheduler step did.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum TickOutcome {
    /// another step is running
    Busy,
    RunnerOff,
    /// nothing to do now
    Idle,
    /// `max_periods` reached: runner and timer off
    Finished,
    /// a payout is due but the agent is paused; it stays pending
    WaitingPaused {
        period: u32,
        to: Address,
    },
    /// an in-flight intent was (re)submitted and/or reconciled
    Reconciled {
        intent: u64,
        status: IntentStatus,
    },
    Submitted {
        period: u32,
        to: Address,
        intent: u64,
    },
    /// signed, but the broadcast was refused (stays in flight, next tick retries)
    SubmitRefused {
        intent: u64,
        reason: String,
    },
    /// not signed (policy, budget, outcall); counts as an attempt
    NotSigned {
        period: u32,
        to: Address,
        reason: String,
    },
    Error {
        reason: String,
    },
}

pub type Journal = Vec<Intent>;

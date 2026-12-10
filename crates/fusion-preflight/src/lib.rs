//! # fusion-preflight — read-only pre-flight check of a Fusion canister
//!
//! Bounded context **"Preflight"**. Answers one question before a pilot: *is the canister
//! configured exactly as the plan says?* It compares three things:
//!
//! - [`ExpectedConfig`]: the plan, as a file the operator reviews (BIP as decimal strings);
//! - [`PreflightObserved`]: what the canister reports about itself (`get_preflight_observed`,
//!   a query for Owner or Pauser, signs nothing);
//! - [`ExternalFacts`]: what only the outside world knows (live `/status` network, ICP module
//!   hash and controllers, the address's nonce and balance on Minter).
//!
//! The result is a [`Report`]: one [`Check`] per rule, each `Pass` or `Fail`. **No check can be
//! skipped silently**: a missing or unparsable input is a `Fail`, never a `Pass`. Pure domain
//! code: no IC calls, no I/O.

mod check;
mod expected;
mod observed;

pub use check::{evaluate, Check, CheckId, Report, Status};
pub use expected::{
    parse_bip, BipError, ExpectedConfig, ExpectedFunding, ExpectedVendor, ExpectedVendorPolicy,
    FundingPhase, PauseWanted,
};
pub use observed::{
    BuildFacts, ExternalFacts, JournalFacts, KeyFacts, PreflightObserved, ScheduleFacts,
};

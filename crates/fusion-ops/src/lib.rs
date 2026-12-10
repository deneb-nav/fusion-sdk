//! # fusion-ops — bounded context "Operations"
//!
//! * `canonical` — reduces raw Minter node HTTP responses to small deterministic values.
//!   The SAME functions run inside the HTTPS-outcall `transform` (so every replica agrees)
//!   and in the update call that interprets the result.
//! * `cycles` — daily ICP cycles budget + measured cost/latency per signature and outcall.
//! * `invoices` — scenario 2: invoice register / approve / pay-once lifecycle.
//! * `runs` — scenario 3: per-period payout runs (pending → in flight → paid, skip/retry).
//! * `payments` — intake of incoming transfers, payment lifecycle, accruals and payouts
//!   (split by `fusion_policy::SplitRule`).
//! * `journal` — intent journal + status machine:
//!   `Prepared → Submitted → Confirmed | Failed | Unknown`.
//!   Rules (docs-outcalls-idempotency.md):
//!     1. one in-flight operation per address (no new nonce while Prepared/Submitted/Unknown);
//!     2. sign once, store bytes; re-broadcast = the same bytes (same tx hash);
//!     3. timeout / disagreement → `Unknown`, then reconcile by tx hash; never auto-resend
//!        with a fresh nonce.

pub mod canonical;
pub mod cycles;
pub mod invoices;
pub mod journal;
pub mod payments;
pub mod runs;

pub use canonical::{AddressInfo, IncomingTransfer, NetworkInfo, SendOutcome, TxLookup};
pub use cycles::{CostSample, CyclesBudget, OverBudget};
pub use invoices::{Invoice, InvoiceBook, InvoiceError, InvoiceState};
pub use journal::{Intent, IntentStatus, Journal, OpsError};
pub use payments::{Accrual, IntakeOutcome, Payment, PaymentBook, PaymentStatus, PaymentsError};
pub use runs::{Run, RunBook, RunStatus, TickAction};

//! The one error type of the canister interface (Candid `variant`). Each domain error keeps its
//! own typed variant, so clients can match on it instead of parsing strings.

use candid::{CandidType, Deserialize};
use fusion_access::AccessError;
use fusion_ops::{InvoiceError, OpsError, OverBudget, PaymentsError};
use fusion_policy::{RulesError, VendorViolation, Violation};

#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum FusionError {
    /// Caller's role may not do this (see `fusion_access::allowed`).
    Access(AccessError),
    /// The spending policy refused the operation; nothing was signed.
    Policy(Violation),
    /// Rules / vendor policy / schedule are inconsistent; nothing was changed.
    Rules(RulesError),
    /// Scenario 2: vendor budgets refused the invoice payment.
    Vendor(VendorViolation),
    Invoice(InvoiceError),
    Payments(PaymentsError),
    /// Intent journal (e.g. another intent is still in flight).
    Journal(OpsError),
    CyclesBudget(OverBudget),
    /// The node is not the expected network: refused before signing.
    WrongNetwork {
        expected: String,
        got: String,
    },
    NodeCatchingUp,
    /// HTTPS outcall / node / parsing problem.
    Rpc(String),
    Signing(String),
    /// Another signing flow or scheduler step is running.
    Busy(String),
    InvalidArgument(String),
}

pub type R<T> = Result<T, FusionError>;

macro_rules! from {
    ($t:ty, $v:ident) => {
        impl From<$t> for FusionError {
            fn from(e: $t) -> Self {
                FusionError::$v(e)
            }
        }
    };
}
from!(AccessError, Access);
from!(Violation, Policy);
from!(RulesError, Rules);
from!(VendorViolation, Vendor);
from!(InvoiceError, Invoice);
from!(PaymentsError, Payments);
from!(OpsError, Journal);
from!(OverBudget, CyclesBudget);

impl From<fusion_signing::SigningError> for FusionError {
    fn from(e: fusion_signing::SigningError) -> Self {
        FusionError::Signing(e.to_string())
    }
}

impl core::fmt::Display for FusionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FusionError::Access(e) => write!(f, "{e}"),
            FusionError::Policy(e) => write!(f, "{e}"),
            FusionError::Rules(e) => write!(f, "{e}"),
            FusionError::Vendor(e) => write!(f, "{e}"),
            FusionError::Invoice(e) => write!(f, "{e}"),
            FusionError::Payments(e) => write!(f, "{e}"),
            FusionError::Journal(e) => write!(f, "{e}"),
            FusionError::CyclesBudget(e) => write!(f, "{e}"),
            FusionError::WrongNetwork { expected, got } => write!(
                f,
                "refusing: node network is {got:?}, expected {expected:?}"
            ),
            FusionError::NodeCatchingUp => write!(f, "refusing: node is catching up"),
            FusionError::Rpc(m)
            | FusionError::Signing(m)
            | FusionError::Busy(m)
            | FusionError::InvalidArgument(m) => write!(f, "{m}"),
        }
    }
}

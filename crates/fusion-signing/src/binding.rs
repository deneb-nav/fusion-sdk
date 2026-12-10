//! # Key binding — which derivation path the agent's Minter address comes from
//!
//! The agent's Minter address is a function of two things the canister cannot change after
//! the first deposit: the tECDSA key (`key_name`) and the **derivation path**. If the path
//! changes between two builds of the same canister, an upgrade silently moves the agent to a
//! different address and every coin on the old address is stranded.
//!
//! So the path is a **persisted fact of the canister**, not a constant of the build:
//! - `init` binds the agent to `deneb-fusion/<network>/payment-agent/v1` and stores it;
//! - an upgrade restores the stored path; it never re-derives it from the build;
//! - a canister that stored no path was deployed by the PoC build and keeps the **legacy**
//!   path (its address is already funded). The PoC ran on the testnet only;
//! - the build's network must agree with the stored path, else the upgrade is refused
//!   (a testnet canister must not be upgraded into a mainnet build, nor the reverse).
//!
//! Pure domain code: no IC calls, tested without a replica.

/// The Deneb testnet `/status.network`. Compared exactly: a substring test would let a
/// mainnet build with "testnet" in some other name pass as testnet.
pub const DENEB_TESTNET: &str = "minter-deneb-testnet-1";

/// Path of the PoC build (stages 1–5). Funded addresses on the testnet derive from it.
pub const LEGACY_POC_PATH: &[u8] = b"deneb-fusion/poc/payment-agent/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    /// The network name is empty or contains whitespace / control characters.
    InvalidNetwork(String),
    /// A stored path is empty.
    EmptyPath,
    /// The stored path belongs to another network than this build.
    WrongNetwork {
        build_network: String,
        stored_path: String,
    },
    /// The legacy (PoC) path is a testnet-only fact; refuse it in a build for another network.
    LegacyOutsideTestnet { build_network: String },
}

impl core::fmt::Display for BindingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BindingError::InvalidNetwork(n) => write!(f, "invalid network name {n:?}"),
            BindingError::EmptyPath => write!(f, "stored derivation path is empty"),
            BindingError::WrongNetwork {
                build_network,
                stored_path,
            } => {
                write!(f, "stored derivation path {stored_path:?} does not belong to this build's network {build_network:?}; upgrade refused")
            }
            BindingError::LegacyOutsideTestnet { build_network } => {
                write!(f, "the legacy PoC derivation path is testnet-only; refused for network {build_network:?}")
            }
        }
    }
}

/// The tECDSA derivation path of the agent address (value object).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivationPath(Vec<u8>);

impl DerivationPath {
    /// The PoC path (see [`LEGACY_POC_PATH`]).
    pub fn legacy() -> Self {
        DerivationPath(LEGACY_POC_PATH.to_vec())
    }

    /// The path a NEW canister is bound to: `deneb-fusion/<network>/payment-agent/v1`.
    pub fn for_network(network: &str) -> Result<Self, BindingError> {
        if network.is_empty()
            || network
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '/')
        {
            return Err(BindingError::InvalidNetwork(network.to_string()));
        }
        Ok(DerivationPath(
            format!("deneb-fusion/{network}/payment-agent/v1").into_bytes(),
        ))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_legacy(&self) -> bool {
        self.0 == LEGACY_POC_PATH
    }
}

/// Decide the path after an upgrade. `stored` is what the previous version persisted
/// (`None` for a canister deployed before the path was persisted); `build_network` is the
/// network this build signs for.
pub fn restore_binding(
    stored: Option<Vec<u8>>,
    build_network: &str,
) -> Result<DerivationPath, BindingError> {
    // validates the network name too
    let current = DerivationPath::for_network(build_network)?;
    let path = match stored {
        None => DerivationPath::legacy(),
        Some(p) if p.is_empty() => return Err(BindingError::EmptyPath),
        Some(p) => DerivationPath(p),
    };
    if path.is_legacy() {
        return if build_network == DENEB_TESTNET {
            Ok(path)
        } else {
            Err(BindingError::LegacyOutsideTestnet {
                build_network: build_network.to_string(),
            })
        };
    }
    if path == current {
        Ok(path)
    } else {
        Err(BindingError::WrongNetwork {
            build_network: build_network.to_string(),
            stored_path: String::from_utf8_lossy(path.as_bytes()).into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TESTNET: &str = "minter-deneb-testnet-1";

    #[test]
    fn new_canister_is_bound_to_its_network() {
        let p = DerivationPath::for_network(TESTNET).unwrap();
        assert_eq!(
            p.as_bytes(),
            b"deneb-fusion/minter-deneb-testnet-1/payment-agent/v1"
        );
        assert!(!p.is_legacy());
        assert_ne!(
            p,
            DerivationPath::for_network("minter-mainnet-6").unwrap(),
            "another network, another path"
        );
    }

    #[test]
    fn network_name_is_validated() {
        for bad in ["", "a b", "a/b", "a\nb"] {
            assert_eq!(
                DerivationPath::for_network(bad),
                Err(BindingError::InvalidNetwork(bad.to_string()))
            );
        }
    }

    /// A canister deployed by the PoC build persisted no path. Upgrading it must keep
    /// the address it already has.
    #[test]
    fn deployed_canister_without_stored_path_keeps_the_legacy_path() {
        assert_eq!(
            restore_binding(None, TESTNET).unwrap(),
            DerivationPath::legacy()
        );
    }

    #[test]
    fn stored_path_survives_upgrades_unchanged() {
        let stored = DerivationPath::for_network(TESTNET).unwrap();
        assert_eq!(
            restore_binding(Some(stored.as_bytes().to_vec()), TESTNET).unwrap(),
            stored
        );
        let legacy = restore_binding(Some(LEGACY_POC_PATH.to_vec()), TESTNET).unwrap();
        assert!(
            legacy.is_legacy(),
            "a legacy canister stays legacy after it has been upgraded once"
        );
    }

    // ---- negative: wrong network ----

    #[test]
    fn mainnet_build_refuses_the_legacy_testnet_path() {
        // only the exact testnet name keeps the legacy path, not any name with "testnet" in it
        for net in [
            "minter-mainnet-5",
            "minter-mainnet-6",
            "minter-deneb-testnet-2",
            "Minter-Deneb-Testnet-1",
            "testnet",
        ] {
            for stored in [None, Some(LEGACY_POC_PATH.to_vec())] {
                assert_eq!(
                    restore_binding(stored, net),
                    Err(BindingError::LegacyOutsideTestnet {
                        build_network: net.into()
                    })
                );
            }
        }
    }

    #[test]
    fn build_for_another_network_refuses_a_stored_path() {
        let testnet_path = DerivationPath::for_network(TESTNET).unwrap();
        assert!(matches!(
            restore_binding(Some(testnet_path.as_bytes().to_vec()), "minter-mainnet-6"),
            Err(BindingError::WrongNetwork { .. })
        ));
        let mainnet_path = DerivationPath::for_network("minter-mainnet-6").unwrap();
        assert!(matches!(
            restore_binding(Some(mainnet_path.as_bytes().to_vec()), TESTNET),
            Err(BindingError::WrongNetwork { .. })
        ));
    }

    #[test]
    fn corrupt_or_foreign_stored_path_is_refused() {
        assert_eq!(
            restore_binding(Some(vec![]), TESTNET),
            Err(BindingError::EmptyPath)
        );
        assert!(matches!(
            restore_binding(Some(b"somebody/else".to_vec()), TESTNET),
            Err(BindingError::WrongNetwork { .. })
        ));
    }

    #[test]
    fn invalid_build_network_is_refused_even_for_legacy() {
        assert!(matches!(
            restore_binding(None, ""),
            Err(BindingError::InvalidNetwork(_))
        ));
    }
}

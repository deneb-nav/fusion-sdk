//! # minter-tx — domain codec for Minter transactions
//!
//! Bounded context **"Minter transaction"** of the Deneb Fusion shared core.
//! Pure functions only: no network, no clock, no key material, no IC dependencies.
//! Everything that talks to the outside world (tECDSA, RPC) lives behind ports in
//! other crates (`fusion-signing`, canister adapters).
//!
//! Glossary: `docs/glossary.md` (single source). Terms here: `Address`, `CoinId`, `Pip`, `ChainId`,
//! ``TxData` (Send, Sell, Multisend, SellSwapPool), `UnsignedTx`, `SignHash`, `SignedTx`.
//!
//! Wire format (verified against minter-js-sdk 0.46.2 / minterjs-tx 12.0.3 test vectors):
//! `rlp([nonce, chain_id, gas_price, gas_coin, type, rlp(data), payload, service_data,
//!       signature_type, rlp([v, r, s])])`,
//! sign hash = `keccak256(rlp(first 9 fields))`, `v = 27 + recovery_id`,
//! address = last 20 bytes of `keccak256(uncompressed_pubkey[1..])` (same as Ethereum).

pub mod address;
pub mod error;
pub mod rlp;
pub mod signature;
pub mod tx;

pub use address::Address;
pub use error::CodecError;
pub use signature::{assemble_signature, recover_sender, SingleSignature};
pub use tx::{ChainId, CoinId, Pip, SignHash, SignedTx, TxData, TxType, UnsignedTx};

/// keccak256 helper (Ethereum flavour, NOT NIST SHA3-256).
pub fn keccak256(data: &[u8]) -> [u8; 32] {
    use sha3::{Digest, Keccak256};
    let mut h = Keccak256::new();
    h.update(data);
    h.finalize().into()
}

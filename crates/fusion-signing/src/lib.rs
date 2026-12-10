//! # fusion-signing — signer port + signing service
//!
//! Bounded context **"Signing"**. Depends on the `minter-tx` domain and consumes
//! `fusion_policy::Authorization`; knows nothing about the IC. The canister plugs in a
//! threshold-ECDSA adapter; tests plug in a local key.
//!
//! **The only public way to sign is [`sign_authorized`]**, which takes an `Authorization` by
//! value. An `Authorization` can only be created by `Policy::authorize`, so an operation the
//! policy refused cannot reach the signer — enforced by types, not by adapter discipline:
//!
//! ```compile_fail
//! // there is no public "sign any tx" function
//! use fusion_signing::sign_tx;
//! ```
//! ```compile_fail
//! // an Authorization cannot be forged outside fusion-policy
//! let a = fusion_policy::Authorization { op: todo!(), day: 0, gas: 0, max_payload_bytes: 1024 };
//! ```
//!
//! The payload cap travels in the `Authorization` too: `sign_authorized` refuses a longer
//! payload, whatever the caller checked before.
//!
//! The service never trusts the signer blindly: after signing it recovers the sender from
//! the final bytes and checks it equals the address derived from the signer's public key.

mod binding;
pub use binding::{restore_binding, BindingError, DerivationPath, DENEB_TESTNET, LEGACY_POC_PATH};

use fusion_policy::{Authorization, Operation, GAS_COIN};
use minter_tx::{
    assemble_signature, Address, ChainId, CodecError, SignHash, SignedTx, TxData, UnsignedTx,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SigningError {
    Signer(String),
    Codec(CodecError),
    /// Self-check failed: recovered sender != canister address. Never broadcast.
    SenderMismatch {
        expected: Address,
        got: Address,
    },
    /// Payload longer than the cap of the policy that authorized the operation.
    PayloadTooLong {
        len: u32,
        max: u32,
    },
}

impl From<CodecError> for SigningError {
    fn from(e: CodecError) -> Self {
        SigningError::Codec(e)
    }
}

impl core::fmt::Display for SigningError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            SigningError::Signer(m) => write!(f, "signer: {m}"),
            SigningError::Codec(e) => write!(f, "codec: {e}"),
            SigningError::SenderMismatch { expected, got } => {
                write!(f, "sender mismatch: expected {expected}, got {got}")
            }
            SigningError::PayloadTooLong { len, max } => {
                write!(f, "payload is {len} bytes, max is {max}")
            }
        }
    }
}

/// Port: anything that can produce secp256k1 ECDSA signatures over a 32-byte prehash
/// for ONE fixed key (ICP management canister `ecdsa_public_key` / `sign_with_ecdsa`).
#[allow(async_fn_in_trait)]
pub trait EcdsaSignerPort {
    /// SEC1 public key (compressed 33 bytes for ICP).
    async fn public_key_sec1(&self) -> Result<Vec<u8>, SigningError>;
    /// Raw `r || s` (64 bytes). No recovery id — the service computes it.
    async fn sign_prehash(&self, hash: SignHash) -> Result<[u8; 64], SigningError>;
}

pub async fn minter_address<S: EcdsaSignerPort>(signer: &S) -> Result<Address, SigningError> {
    let pk = signer.public_key_sec1().await?;
    Ok(Address::from_sec1_public_key(&pk)?)
}

/// Transaction fields that are not part of the authorized operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxEnvelope {
    pub nonce: u64,
    pub chain_id: ChainId,
    pub gas_price: u64,
    pub payload: Vec<u8>,
}

/// A signed transaction together with the authorization it consumed (the caller records the
/// spend from it, atomically with the journal entry).
#[derive(Debug)]
pub struct SignedOperation {
    pub signed: SignedTx,
    pub authorization: Authorization,
}

/// Minter transaction body of an operation. A swap is a direct 2-coin pool swap with the
/// authorized `min_out` as the protocol-enforced `minimum_value_to_buy`.
pub fn tx_data(op: &Operation) -> TxData {
    match op {
        Operation::Payout { to, coin, value } => TxData::Send {
            coin: *coin,
            to: *to,
            value: *value,
        },
        Operation::Swap {
            coin_in,
            value_in,
            coin_out,
            min_out,
            ..
        } => TxData::SellSwapPool {
            route: vec![*coin_in, *coin_out],
            value_to_sell: *value_in,
            minimum_value_to_buy: *min_out,
        },
        Operation::Multisend { items } => TxData::Multisend {
            list: items.iter().map(|t| (t.coin, t.to, t.value)).collect(),
        },
    }
}

/// The only public signing entry point: sign exactly the authorized operation, pay gas in
/// `GAS_COIN` (the coin the policy counted the gas reserve in), self-verify the sender.
pub async fn sign_authorized<S: EcdsaSignerPort>(
    signer: &S,
    authorization: Authorization,
    env: TxEnvelope,
) -> Result<SignedOperation, SigningError> {
    let max = authorization.max_payload_bytes();
    if env.payload.len() > max as usize {
        return Err(SigningError::PayloadTooLong {
            len: u32::try_from(env.payload.len()).unwrap_or(u32::MAX),
            max,
        });
    }
    let tx = UnsignedTx {
        nonce: env.nonce,
        chain_id: env.chain_id,
        gas_price: env.gas_price,
        gas_coin: GAS_COIN,
        data: tx_data(authorization.op()),
        payload: env.payload,
    };
    let signed = sign_unchecked(signer, tx).await?;
    Ok(SignedOperation {
        signed,
        authorization,
    })
}

/// Sign any tx and self-verify. Private: production code must go through `sign_authorized`.
async fn sign_unchecked<S: EcdsaSignerPort>(
    signer: &S,
    tx: UnsignedTx,
) -> Result<SignedTx, SigningError> {
    let pk = signer.public_key_sec1().await?;
    let expected = Address::from_sec1_public_key(&pk)?;
    let hash = tx.sign_hash();
    let rs = signer.sign_prehash(hash).await?;
    let sig = assemble_signature(&hash, &rs, &pk)?;
    let signed = tx.into_signed(sig);
    // Re-decode the final bytes and recover, exactly like a Minter node.
    let got = SignedTx::decode(&signed.encode())?.sender()?;
    if got != expected {
        return Err(SigningError::SenderMismatch { expected, got });
    }
    Ok(signed)
}

/// Test vectors need to sign arbitrary txs (e.g. bonding-curve `Sell`) with a local key.
/// Only compiled with the test-only `local-signer` feature, never in the canister.
#[cfg(feature = "local-signer")]
pub mod testing {
    use super::*;
    pub async fn sign_tx_unchecked<S: EcdsaSignerPort>(
        signer: &S,
        tx: UnsignedTx,
    ) -> Result<SignedTx, SigningError> {
        sign_unchecked(signer, tx).await
    }
}

/// Minimal executor for tests/tools where the futures resolve immediately.
pub fn block_on<F: core::future::Future>(f: F) -> F::Output {
    use core::task::{Context, Poll, Waker};
    let mut f = core::pin::pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

#[cfg(feature = "local-signer")]
pub mod local {
    //! In-memory key adapter. TESTS ONLY. Mimics ICP: returns r||s without recovery id.
    use super::*;
    pub struct LocalKeySigner(pub k256::ecdsa::SigningKey);

    impl EcdsaSignerPort for LocalKeySigner {
        async fn public_key_sec1(&self) -> Result<Vec<u8>, SigningError> {
            Ok(self
                .0
                .verifying_key()
                .to_encoded_point(true)
                .as_bytes()
                .to_vec())
        }
        async fn sign_prehash(&self, hash: SignHash) -> Result<[u8; 64], SigningError> {
            let (sig, _rid) = self
                .0
                .sign_prehash_recoverable(&hash)
                .map_err(|e| SigningError::Signer(e.to_string()))?;
            Ok(sig.to_bytes().into())
        }
    }

    /// Emulates ICP tECDSA key derivation: one master key, one derived key per derivation path.
    /// The same master and the same path always give the same key (so the same Minter address);
    /// another path gives another address. TESTS ONLY.
    pub struct DerivedKeySigner {
        master: [u8; 32],
        path: Vec<u8>,
    }

    impl DerivedKeySigner {
        pub fn new(master: [u8; 32], path: &[u8]) -> Self {
            DerivedKeySigner {
                master,
                path: path.to_vec(),
            }
        }
        fn key(&self) -> k256::ecdsa::SigningKey {
            use sha3::{Digest, Keccak256};
            let mut h = Keccak256::new();
            h.update(self.master);
            h.update(&self.path);
            k256::ecdsa::SigningKey::from_slice(&h.finalize())
                .expect("a keccak digest is a valid scalar")
        }
    }

    impl EcdsaSignerPort for DerivedKeySigner {
        async fn public_key_sec1(&self) -> Result<Vec<u8>, SigningError> {
            LocalKeySigner(self.key()).public_key_sec1().await
        }
        async fn sign_prehash(&self, hash: SignHash) -> Result<[u8; 64], SigningError> {
            LocalKeySigner(self.key()).sign_prehash(hash).await
        }
    }
}

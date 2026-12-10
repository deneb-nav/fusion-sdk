//! Turning a raw `(r, s)` from ICP threshold ECDSA into a Minter single signature `(v, r, s)`.
//!
//! ICP `sign_with_ecdsa` returns 64 bytes `r || s` and NO recovery id. Minter (like
//! Ethereum pre-EIP-155) needs `v = 27 + recovery_id` and rejects high-S signatures.
//! So we: (1) normalise S to the lower half, (2) try recovery id 0 and 1 and keep the
//! one that recovers the canister's own public key.

use crate::rlp::{self, Item};
use crate::{Address, CodecError, SignHash};
use k256::ecdsa::{RecoveryId, Signature, VerifyingKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SingleSignature {
    /// 27 or 28.
    pub v: u8,
    pub r: [u8; 32],
    pub s: [u8; 32],
}

impl SingleSignature {
    pub fn recovery_id(&self) -> Result<RecoveryId, CodecError> {
        match self.v {
            27 => Ok(RecoveryId::new(false, false)),
            28 => Ok(RecoveryId::new(true, false)),
            _ => Err(CodecError::InvalidField("v must be 27 or 28")),
        }
    }

    pub fn to_rlp(&self) -> Vec<u8> {
        rlp::encode(&Item::List(vec![
            Item::uint(self.v as u128),
            Item::bytes(strip(&self.r)),
            Item::bytes(strip(&self.s)),
        ]))
    }

    pub fn from_rlp(data: &[u8]) -> Result<Self, CodecError> {
        let item = rlp::decode(data)?;
        let f = item.as_list()?;
        if f.len() != 3 {
            return Err(CodecError::Rlp("signature must be [v, r, s]"));
        }
        let v = match f[0].as_bytes()? {
            [b] => *b,
            _ => return Err(CodecError::InvalidField("v")),
        };
        Ok(SingleSignature {
            v,
            r: pad32(f[1].as_bytes()?)?,
            s: pad32(f[2].as_bytes()?)?,
        })
    }
}

fn strip(b: &[u8; 32]) -> Vec<u8> {
    let first = b.iter().position(|&x| x != 0).unwrap_or(32);
    b[first..].to_vec()
}

fn pad32(b: &[u8]) -> Result<[u8; 32], CodecError> {
    if b.len() > 32 {
        return Err(CodecError::InvalidField("r/s longer than 32 bytes"));
    }
    let mut out = [0u8; 32];
    out[32 - b.len()..].copy_from_slice(b);
    Ok(out)
}

/// Build a Minter signature from raw `r || s` (any S) and the signer's SEC1 public key.
pub fn assemble_signature(
    hash: &SignHash,
    rs: &[u8; 64],
    expected_sec1_pubkey: &[u8],
) -> Result<SingleSignature, CodecError> {
    let expected = VerifyingKey::from_sec1_bytes(expected_sec1_pubkey)
        .map_err(|_| CodecError::InvalidPublicKey)?;
    let sig = Signature::from_slice(rs).map_err(|_| CodecError::InvalidSignature)?;
    // Minter/Ethereum reject s > n/2: normalise (flips parity, handled by trying both ids).
    let sig = sig.normalize_s().unwrap_or(sig);
    for parity in [false, true] {
        let rid = RecoveryId::new(parity, false);
        if let Ok(vk) = VerifyingKey::recover_from_prehash(hash, &sig, rid) {
            if vk == expected {
                let (r, s) = sig.split_bytes();
                return Ok(SingleSignature {
                    v: 27 + parity as u8,
                    r: r.into(),
                    s: s.into(),
                });
            }
        }
    }
    Err(CodecError::RecoveryFailed)
}

/// What a Minter node does: low-S check + ecrecover + address derivation.
pub fn recover_sender(hash: &SignHash, sig: &SingleSignature) -> Result<Address, CodecError> {
    let mut rs = [0u8; 64];
    rs[..32].copy_from_slice(&sig.r);
    rs[32..].copy_from_slice(&sig.s);
    let s = Signature::from_slice(&rs).map_err(|_| CodecError::InvalidSignature)?;
    if s.normalize_s().is_some() {
        return Err(CodecError::InvalidSignature); // high-S is invalid on Minter
    }
    let vk = VerifyingKey::recover_from_prehash(hash, &s, sig.recovery_id()?)
        .map_err(|_| CodecError::InvalidSignature)?;
    Ok(Address::from_public_key(&k256::PublicKey::from(&vk)))
}

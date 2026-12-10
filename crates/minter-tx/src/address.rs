//! Minter address: `Mx` + hex(last 20 bytes of keccak256(uncompressed pubkey without 0x04)).

use crate::{keccak256, CodecError};
use core::fmt;
use k256::elliptic_curve::sec1::ToEncodedPoint;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Address(pub [u8; 20]);

impl Address {
    /// Accepts a SEC1 public key, compressed (33 bytes, what ICP `ecdsa_public_key` returns)
    /// or uncompressed (65 bytes).
    pub fn from_sec1_public_key(sec1: &[u8]) -> Result<Self, CodecError> {
        let pk =
            k256::PublicKey::from_sec1_bytes(sec1).map_err(|_| CodecError::InvalidPublicKey)?;
        Ok(Self::from_public_key(&pk))
    }

    pub fn from_public_key(pk: &k256::PublicKey) -> Self {
        let unc = pk.to_encoded_point(false);
        let h = keccak256(&unc.as_bytes()[1..]);
        let mut a = [0u8; 20];
        a.copy_from_slice(&h[12..]);
        Address(a)
    }

    pub fn parse(s: &str) -> Result<Self, CodecError> {
        let hex_part = s
            .strip_prefix("Mx")
            .or_else(|| s.strip_prefix("mx"))
            .ok_or_else(|| CodecError::InvalidAddress(s.to_string()))?;
        let raw = hex::decode(hex_part).map_err(|_| CodecError::InvalidAddress(s.to_string()))?;
        let arr: [u8; 20] = raw
            .try_into()
            .map_err(|_| CodecError::InvalidAddress(s.to_string()))?;
        Ok(Address(arr))
    }

    pub fn as_bytes(&self) -> &[u8; 20] {
        &self.0
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mx{}", hex::encode(self.0))
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl core::str::FromStr for Address {
    type Err = CodecError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Address::parse(s)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Address {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Address {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = <std::string::String as serde::Deserialize>::deserialize(d)?;
        Address::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "candid")]
impl candid::CandidType for Address {
    fn _ty() -> candid::types::Type {
        <String as candid::CandidType>::_ty()
    }
    fn idl_serialize<S: candid::types::Serializer>(&self, s: S) -> Result<(), S::Error> {
        s.serialize_text(&self.to_string())
    }
}

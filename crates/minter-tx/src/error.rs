use core::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    InvalidAddress(String),
    InvalidPublicKey,
    InvalidSignature,
    /// Neither recovery id 0 nor 1 recovers the expected public key.
    RecoveryFailed,
    Rlp(&'static str),
    UnsupportedTxType(u8),
    InvalidField(&'static str),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::InvalidAddress(a) => write!(f, "invalid Minter address: {a}"),
            CodecError::InvalidPublicKey => write!(f, "invalid secp256k1 public key"),
            CodecError::InvalidSignature => write!(f, "invalid ECDSA signature"),
            CodecError::RecoveryFailed => {
                write!(f, "no recovery id matches the expected public key")
            }
            CodecError::Rlp(m) => write!(f, "rlp: {m}"),
            CodecError::UnsupportedTxType(t) => write!(f, "unsupported tx type 0x{t:02x}"),
            CodecError::InvalidField(m) => write!(f, "invalid field: {m}"),
        }
    }
}

impl std::error::Error for CodecError {}

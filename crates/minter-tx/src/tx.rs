//! Minter transaction model and codec (single-signature, signature_type = 1).

use crate::rlp::{self, be_to_u128, Item};
use crate::signature::SingleSignature;
use crate::{keccak256, Address, CodecError};

/// Amount in pip (1 BIP = 10^18 pip). Protocol allows up to 256 bit; u128 covers
/// 3.4e20 BIP which is far beyond any real balance — explicit limit of this PoC codec.
pub type Pip = u128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct CoinId(pub u32);

impl CoinId {
    pub const BIP: CoinId = CoinId(0);
}

#[cfg(feature = "candid")]
impl candid::CandidType for CoinId {
    fn _ty() -> candid::types::Type {
        <u32 as candid::CandidType>::_ty()
    }
    fn idl_serialize<S: candid::types::Serializer>(&self, s: S) -> Result<(), S::Error> {
        s.serialize_nat32(self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainId {
    Mainnet,
    Testnet,
}

impl ChainId {
    pub fn as_u8(self) -> u8 {
        match self {
            ChainId::Mainnet => 1,
            ChainId::Testnet => 2,
        }
    }
    pub fn from_u8(v: u8) -> Result<Self, CodecError> {
        match v {
            1 => Ok(ChainId::Mainnet),
            2 => Ok(ChainId::Testnet),
            _ => Err(CodecError::InvalidField("chain_id")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TxType {
    Send = 0x01,
    Sell = 0x02,
    /// Batch of Sends in one transaction (Minter type 0x0D).
    Multisend = 0x0D,
    SellSwapPool = 0x17,
}

impl TxType {
    pub fn from_u8(v: u8) -> Result<Self, CodecError> {
        match v {
            0x01 => Ok(TxType::Send),
            0x02 => Ok(TxType::Sell),
            0x0D => Ok(TxType::Multisend),
            0x17 => Ok(TxType::SellSwapPool),
            other => Err(CodecError::UnsupportedTxType(other)),
        }
    }
}

/// Operation payload. Only what the payment-agent PoC needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxData {
    Send {
        coin: CoinId,
        to: Address,
        value: Pip,
    },
    /// Bonding-curve sell (legacy coins). Kept for completeness.
    Sell {
        coin_to_sell: CoinId,
        value_to_sell: Pip,
        coin_to_buy: CoinId,
        minimum_value_to_buy: Pip,
    },
    /// DEX pool swap along `route` (first = sold coin, last = bought coin).
    /// `minimum_value_to_buy` is the protocol-enforced `minAmountOut`.
    SellSwapPool {
        route: Vec<CoinId>,
        value_to_sell: Pip,
        minimum_value_to_buy: Pip,
    },
    /// Batch payout: list of Send items in one transaction. Protocol max is 100 recipients.
    Multisend { list: Vec<(CoinId, Address, Pip)> },
}

impl TxData {
    pub fn tx_type(&self) -> TxType {
        match self {
            TxData::Send { .. } => TxType::Send,
            TxData::Sell { .. } => TxType::Sell,
            TxData::SellSwapPool { .. } => TxType::SellSwapPool,
            TxData::Multisend { .. } => TxType::Multisend,
        }
    }

    pub fn to_rlp(&self) -> Vec<u8> {
        let item = match self {
            TxData::Send { coin, to, value } => Item::List(vec![
                Item::uint(coin.0 as u128),
                Item::bytes(to.0.to_vec()),
                Item::uint(*value),
            ]),
            TxData::Sell {
                coin_to_sell,
                value_to_sell,
                coin_to_buy,
                minimum_value_to_buy,
            } => Item::List(vec![
                Item::uint(coin_to_sell.0 as u128),
                Item::uint(*value_to_sell),
                Item::uint(coin_to_buy.0 as u128),
                Item::uint(*minimum_value_to_buy),
            ]),
            TxData::SellSwapPool {
                route,
                value_to_sell,
                minimum_value_to_buy,
            } => Item::List(vec![
                Item::List(route.iter().map(|c| Item::uint(c.0 as u128)).collect()),
                Item::uint(*value_to_sell),
                Item::uint(*minimum_value_to_buy),
            ]),
            // one field `list`: [[coin, to, value], ...]  (matches minterjs-tx TxDataMultisend)
            TxData::Multisend { list } => Item::List(vec![Item::List(
                list.iter()
                    .map(|(coin, to, value)| {
                        Item::List(vec![
                            Item::uint(coin.0 as u128),
                            Item::bytes(to.0.to_vec()),
                            Item::uint(*value),
                        ])
                    })
                    .collect(),
            )]),
        };
        rlp::encode(&item)
    }

    pub fn from_rlp(tx_type: TxType, data: &[u8]) -> Result<Self, CodecError> {
        let item = rlp::decode(data)?;
        let f = item.as_list()?;
        let coin = |i: &Item| -> Result<CoinId, CodecError> {
            let v = be_to_u128(i.as_bytes()?)?;
            u32::try_from(v)
                .map(CoinId)
                .map_err(|_| CodecError::InvalidField("coin id"))
        };
        let pip = |i: &Item| -> Result<Pip, CodecError> { be_to_u128(i.as_bytes()?) };
        match (tx_type, f.len()) {
            (TxType::Send, 3) => {
                let to: [u8; 20] = f[1]
                    .as_bytes()?
                    .try_into()
                    .map_err(|_| CodecError::InvalidField("to"))?;
                Ok(TxData::Send {
                    coin: coin(&f[0])?,
                    to: Address(to),
                    value: pip(&f[2])?,
                })
            }
            (TxType::Sell, 4) => Ok(TxData::Sell {
                coin_to_sell: coin(&f[0])?,
                value_to_sell: pip(&f[1])?,
                coin_to_buy: coin(&f[2])?,
                minimum_value_to_buy: pip(&f[3])?,
            }),
            (TxType::SellSwapPool, 3) => Ok(TxData::SellSwapPool {
                route: f[0].as_list()?.iter().map(coin).collect::<Result<_, _>>()?,
                value_to_sell: pip(&f[1])?,
                minimum_value_to_buy: pip(&f[2])?,
            }),
            (TxType::Multisend, 1) => {
                let inner = f[0].as_list()?;
                let mut list = Vec::with_capacity(inner.len());
                for item in inner {
                    let g = item.as_list()?;
                    if g.len() != 3 {
                        return Err(CodecError::Rlp("multisend item must be [coin, to, value]"));
                    }
                    let to: [u8; 20] = g[1]
                        .as_bytes()?
                        .try_into()
                        .map_err(|_| CodecError::InvalidField("to"))?;
                    list.push((coin(&g[0])?, Address(to), pip(&g[2])?));
                }
                Ok(TxData::Multisend { list })
            }
            _ => Err(CodecError::Rlp("wrong number of data fields")),
        }
    }
}

pub type SignHash = [u8; 32];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsignedTx {
    pub nonce: u64,
    pub chain_id: ChainId,
    pub gas_price: u64,
    pub gas_coin: CoinId,
    pub data: TxData,
    pub payload: Vec<u8>,
}

const SIGNATURE_TYPE_SINGLE: u128 = 1;

impl UnsignedTx {
    fn fields_without_signature(&self) -> Vec<Item> {
        vec![
            Item::uint(self.nonce as u128),
            Item::uint(self.chain_id.as_u8() as u128),
            Item::uint(self.gas_price as u128),
            Item::uint(self.gas_coin.0 as u128),
            Item::uint(self.data.tx_type() as u8 as u128),
            Item::bytes(self.data.to_rlp()),
            Item::bytes(self.payload.clone()),
            Item::bytes(Vec::new()), // service_data (unused)
            Item::uint(SIGNATURE_TYPE_SINGLE),
        ]
    }

    /// The exact 32-byte digest that must be signed (`sign_with_ecdsa.message_hash`).
    pub fn sign_hash(&self) -> SignHash {
        keccak256(&rlp::encode(&Item::List(self.fields_without_signature())))
    }

    pub fn into_signed(self, signature: SingleSignature) -> SignedTx {
        SignedTx {
            tx: self,
            signature,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedTx {
    pub tx: UnsignedTx,
    pub signature: SingleSignature,
}

impl SignedTx {
    /// Raw bytes for `send_transaction` (hex-encode with `0x` for the Minter API).
    pub fn encode(&self) -> Vec<u8> {
        let mut f = self.tx.fields_without_signature();
        f.push(Item::bytes(self.signature.to_rlp()));
        rlp::encode(&Item::List(f))
    }

    /// Minter tx hash ("Mt…") = SHA-256 of the full signed encoding (Tendermint tx hash).
    /// NOT keccak — verified against a real Deneb-testnet tx (stage 2).
    pub fn tx_hash(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        Sha256::digest(self.encode()).into()
    }

    pub fn decode(raw: &[u8]) -> Result<Self, CodecError> {
        let item = rlp::decode(raw)?;
        let f = item.as_list()?;
        if f.len() != 10 {
            return Err(CodecError::Rlp("signed tx must have 10 fields"));
        }
        let u = |i: usize| -> Result<u128, CodecError> { be_to_u128(f[i].as_bytes()?) };
        let small = |v: u128, name| u64::try_from(v).map_err(|_| CodecError::InvalidField(name));
        if u(8)? != SIGNATURE_TYPE_SINGLE {
            return Err(CodecError::InvalidField(
                "signature_type (only single supported)",
            ));
        }
        if !f[7].as_bytes()?.is_empty() {
            return Err(CodecError::InvalidField("service_data must be empty"));
        }
        let tx_type =
            TxType::from_u8(u8::try_from(u(4)?).map_err(|_| CodecError::InvalidField("type"))?)?;
        let tx = UnsignedTx {
            nonce: small(u(0)?, "nonce")?,
            chain_id: ChainId::from_u8(
                u8::try_from(u(1)?).map_err(|_| CodecError::InvalidField("chain_id"))?,
            )?,
            gas_price: small(u(2)?, "gas_price")?,
            gas_coin: CoinId(
                u32::try_from(u(3)?).map_err(|_| CodecError::InvalidField("gas_coin"))?,
            ),
            data: TxData::from_rlp(tx_type, f[5].as_bytes()?)?,
            payload: f[6].as_bytes()?.to_vec(),
        };
        let signature = SingleSignature::from_rlp(f[9].as_bytes()?)?;
        Ok(SignedTx { tx, signature })
    }

    /// Recovers the sender address from the signature (what a Minter node does).
    pub fn sender(&self) -> Result<Address, CodecError> {
        crate::recover_sender(&self.tx.sign_hash(), &self.signature)
    }
}

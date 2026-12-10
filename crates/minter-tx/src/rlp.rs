//! Minimal RLP (Ethereum Yellow Paper, appendix B) — encode + decode.

use crate::CodecError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Bytes(Vec<u8>),
    List(Vec<Item>),
}

impl Item {
    pub fn bytes(b: impl Into<Vec<u8>>) -> Self {
        Item::Bytes(b.into())
    }
    /// Big-endian unsigned integer with leading zeros stripped; zero = empty string (0x80).
    pub fn uint(v: u128) -> Self {
        Item::Bytes(uint_be(v))
    }
    pub fn as_bytes(&self) -> Result<&[u8], CodecError> {
        match self {
            Item::Bytes(b) => Ok(b),
            Item::List(_) => Err(CodecError::Rlp("expected bytes, got list")),
        }
    }
    pub fn as_list(&self) -> Result<&[Item], CodecError> {
        match self {
            Item::List(l) => Ok(l),
            Item::Bytes(_) => Err(CodecError::Rlp("expected list, got bytes")),
        }
    }
}

pub fn uint_be(v: u128) -> Vec<u8> {
    let b = v.to_be_bytes();
    let first = b.iter().position(|&x| x != 0).unwrap_or(b.len());
    b[first..].to_vec()
}

pub fn be_to_u128(b: &[u8]) -> Result<u128, CodecError> {
    if b.len() > 16 {
        return Err(CodecError::Rlp("integer wider than 128 bits"));
    }
    if !b.is_empty() && b[0] == 0 {
        return Err(CodecError::Rlp("non-canonical integer (leading zero)"));
    }
    Ok(b.iter().fold(0u128, |acc, &x| (acc << 8) | x as u128))
}

fn encode_len(len: usize, offset: u8, out: &mut Vec<u8>) {
    if len <= 55 {
        out.push(offset + len as u8);
    } else {
        let lb = uint_be(len as u128);
        out.push(offset + 55 + lb.len() as u8);
        out.extend_from_slice(&lb);
    }
}

pub fn encode(item: &Item) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(item, &mut out);
    out
}

fn encode_into(item: &Item, out: &mut Vec<u8>) {
    match item {
        Item::Bytes(b) if b.len() == 1 && b[0] < 0x80 => out.push(b[0]),
        Item::Bytes(b) => {
            encode_len(b.len(), 0x80, out);
            out.extend_from_slice(b);
        }
        Item::List(items) => {
            let mut payload = Vec::new();
            for i in items {
                encode_into(i, &mut payload);
            }
            encode_len(payload.len(), 0xc0, out);
            out.extend_from_slice(&payload);
        }
    }
}

/// Decode exactly one item; trailing bytes are an error.
pub fn decode(input: &[u8]) -> Result<Item, CodecError> {
    let (item, rest) = decode_one(input)?;
    if !rest.is_empty() {
        return Err(CodecError::Rlp("trailing bytes"));
    }
    Ok(item)
}

fn read_len(input: &[u8], n: usize) -> Result<(usize, &[u8]), CodecError> {
    if input.len() < n || n == 0 || n > 8 {
        return Err(CodecError::Rlp("bad length prefix"));
    }
    if input[0] == 0 {
        return Err(CodecError::Rlp("non-canonical length"));
    }
    let len = input[..n]
        .iter()
        .fold(0usize, |a, &x| (a << 8) | x as usize);
    if len <= 55 {
        return Err(CodecError::Rlp("non-canonical long length"));
    }
    Ok((len, &input[n..]))
}

fn take(input: &[u8], len: usize) -> Result<(&[u8], &[u8]), CodecError> {
    if input.len() < len {
        return Err(CodecError::Rlp("truncated"));
    }
    Ok(input.split_at(len))
}

fn decode_one(input: &[u8]) -> Result<(Item, &[u8]), CodecError> {
    let (&p, rest) = input.split_first().ok_or(CodecError::Rlp("empty input"))?;
    match p {
        0x00..=0x7f => Ok((Item::Bytes(vec![p]), rest)),
        0x80..=0xb7 => {
            let (b, rest) = take(rest, (p - 0x80) as usize)?;
            if b.len() == 1 && b[0] < 0x80 {
                return Err(CodecError::Rlp("non-canonical single byte"));
            }
            Ok((Item::Bytes(b.to_vec()), rest))
        }
        0xb8..=0xbf => {
            let (len, rest) = read_len(rest, (p - 0xb7) as usize)?;
            let (b, rest) = take(rest, len)?;
            Ok((Item::Bytes(b.to_vec()), rest))
        }
        0xc0..=0xf7 => {
            let (payload, rest) = take(rest, (p - 0xc0) as usize)?;
            Ok((Item::List(decode_list(payload)?), rest))
        }
        0xf8..=0xff => {
            let (len, rest) = read_len(rest, (p - 0xf7) as usize)?;
            let (payload, rest) = take(rest, len)?;
            Ok((Item::List(decode_list(payload)?), rest))
        }
    }
}

fn decode_list(mut payload: &[u8]) -> Result<Vec<Item>, CodecError> {
    let mut items = Vec::new();
    while !payload.is_empty() {
        let (i, rest) = decode_one(payload)?;
        items.push(i);
        payload = rest;
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yellow_paper_examples() {
        assert_eq!(
            encode(&Item::bytes(b"dog".to_vec())),
            vec![0x83, b'd', b'o', b'g']
        );
        assert_eq!(encode(&Item::List(vec![])), vec![0xc0]);
        assert_eq!(encode(&Item::uint(0)), vec![0x80]);
        assert_eq!(encode(&Item::uint(15)), vec![0x0f]);
        assert_eq!(encode(&Item::uint(1024)), vec![0x82, 0x04, 0x00]);
        let long = vec![b'a'; 56];
        let e = encode(&Item::bytes(long.clone()));
        assert_eq!(&e[..2], &[0xb8, 56]);
        assert_eq!(decode(&e).unwrap(), Item::Bytes(long));
    }

    #[test]
    fn roundtrip_nested() {
        let it = Item::List(vec![
            Item::uint(1),
            Item::List(vec![Item::uint(0), Item::bytes(vec![0xff; 70])]),
        ]);
        assert_eq!(decode(&encode(&it)).unwrap(), it);
    }

    #[test]
    fn rejects_non_canonical() {
        assert!(decode(&[0x81, 0x05]).is_err());
        assert!(decode(&[0x83, 0x01]).is_err());
        assert!(decode(&[0x01, 0x02]).is_err());
    }
}

#[cfg(feature = "local-signer")]
use fusion_signing::testing::sign_tx_unchecked as sign_tx;
use fusion_signing::{block_on, minter_address, EcdsaSignerPort, SigningError};
use minter_tx::*;

#[cfg(feature = "local-signer")]
#[test]
fn local_signer_reproduces_sdk_vector() {
    use fusion_signing::local::LocalKeySigner;
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../vectors/minter_js_sdk_vectors.json"
    );
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let sk = k256::ecdsa::SigningKey::from_slice(
        &hex::decode(v["signer"]["private_key"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    let s = LocalKeySigner(sk);
    let addr = block_on(minter_address(&s)).unwrap();
    assert_eq!(addr.to_string(), v["signer"]["address"].as_str().unwrap());
    let t = &v["txs"][0]; // send_bip_testnet_basic
    let tx = UnsignedTx {
        nonce: 1,
        chain_id: ChainId::Testnet,
        gas_price: 1,
        gas_coin: CoinId::BIP,
        data: TxData::Send {
            coin: CoinId::BIP,
            to: Address::parse(t["data"]["to"].as_str().unwrap()).unwrap(),
            value: 1_500_000_000_000_000_000,
        },
        payload: vec![],
    };
    let signed = block_on(sign_tx(&s, tx)).unwrap();
    assert_eq!(
        hex::encode(signed.encode()),
        t["signed_tx"].as_str().unwrap()
    );
}

/// A misbehaving signer (signs with a different key than it advertises) must be caught.
struct LyingSigner;
impl EcdsaSignerPort for LyingSigner {
    async fn public_key_sec1(&self) -> Result<Vec<u8>, SigningError> {
        // generator point G = pubkey of private key 1
        Ok(
            hex::decode("0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798")
                .unwrap(),
        )
    }
    async fn sign_prehash(&self, _h: SignHash) -> Result<[u8; 64], SigningError> {
        let mut rs = [0u8; 64];
        rs[31] = 7;
        rs[63] = 9;
        Ok(rs)
    }
}

fn authorization(to: Address, value: Pip) -> fusion_policy::Authorization {
    use fusion_policy::{CoinLimit, Operation, PauseState, Policy, SpendLedger};
    let p = Policy {
        limits: vec![CoinLimit {
            coin: CoinId::BIP,
            per_tx: 10 * 10u128.pow(18),
            daily: 100 * 10u128.pow(18),
        }],
        payout_allowlist: vec![to],
        max_slippage_bps: 0,
        swap_floors: vec![],
        gas_reserve_per_tx: 1,
        max_payload_bytes: 32,
    };
    p.authorize(
        PauseState::Running,
        &SpendLedger::default(),
        1,
        Operation::Payout {
            to,
            coin: CoinId::BIP,
            value,
        },
    )
    .unwrap()
}

fn env() -> fusion_signing::TxEnvelope {
    fusion_signing::TxEnvelope {
        nonce: 7,
        chain_id: ChainId::Mainnet,
        gas_price: 1,
        payload: b"df payout".to_vec(),
    }
}

#[test]
fn lying_signer_is_rejected() {
    let auth = authorization(Address([1; 20]), 1);
    assert!(block_on(fusion_signing::sign_authorized(&LyingSigner, auth, env())).is_err());
}

#[cfg(feature = "local-signer")]
#[test]
fn sign_authorized_signs_exactly_the_authorized_operation() {
    use fusion_signing::local::LocalKeySigner;
    let s = LocalKeySigner(k256::ecdsa::SigningKey::from_slice(&[7u8; 32]).unwrap());
    let to = Address([1; 20]);
    let auth = authorization(to, 5);
    let expected = fusion_signing::tx_data(auth.op());
    let out = block_on(fusion_signing::sign_authorized(&s, auth, env())).unwrap();
    let decoded = SignedTx::decode(&out.signed.encode()).unwrap();
    assert_eq!(decoded.tx.data, expected);
    assert_eq!(
        decoded.tx.data,
        TxData::Send {
            coin: CoinId::BIP,
            to,
            value: 5
        }
    );
    assert_eq!(
        decoded.tx.gas_coin,
        fusion_policy::GAS_COIN,
        "gas is paid in the coin the policy counted"
    );
    assert_eq!(decoded.tx.nonce, 7);
    assert_eq!(
        decoded.sender().unwrap(),
        block_on(minter_address(&s)).unwrap()
    );
    assert_eq!(
        out.authorization.gas(),
        1,
        "the consumed authorization comes back for spend recording"
    );
}

#[test]
fn payload_above_the_authorized_cap_is_refused_before_signing() {
    let auth = authorization(Address([1; 20]), 1);
    let mut e = env();
    e.payload = vec![b'x'; 33];
    let err = block_on(fusion_signing::sign_authorized(&LyingSigner, auth, e)).unwrap_err();
    assert_eq!(
        err,
        fusion_signing::SigningError::PayloadTooLong { len: 33, max: 32 }
    );
}

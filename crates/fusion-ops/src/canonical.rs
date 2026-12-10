//! Canonical results of Minter Node API v2 calls.
//! Input: HTTP status + raw body. Output: a small, replica-independent value.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum SendOutcome {
    /// Node took the tx into the mempool (or already had exactly this tx).
    /// Both are mapped to the same value so replicas that raced each other agree.
    Submitted { tx_hash: String },
    /// Deterministic rejection by CheckTx (bad nonce, funds, chain id, signature...).
    Rejected { code: String, message: String },
    /// Anything we cannot classify safely → reconcile later.
    Unknown { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum TxLookup {
    Found {
        height: u64,
        code: String,
        log: String,
        from: String,
        /// `tags["tx.return"]`: amount bought by a swap (pip), empty for other types.
        #[serde(default)]
        tx_return: String,
        /// `tags["tx.commission_amount"]` (pip of the gas coin).
        #[serde(default)]
        commission: String,
    },
    NotFound,
    Unknown {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct AddressInfo {
    pub transaction_count: u64,
    /// pip balances as decimal strings: (coin id, value)
    pub balances: Vec<(u32, String)>,
}

impl AddressInfo {
    /// Minter nonce for the NEXT tx of this address.
    pub fn next_nonce(&self) -> u64 {
        self.transaction_count + 1
    }
    pub fn balance(&self, coin: u32) -> u128 {
        self.balances
            .iter()
            .find(|(c, _)| *c == coin)
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct NetworkInfo {
    pub network: String,
    pub version: String,
    pub catching_up: bool,
}

fn json(body: &[u8]) -> Option<Value> {
    serde_json::from_slice(body).ok()
}

fn s(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Codes that mean "this exact tx (or our in-flight one) is already known" → Unknown
/// (must reconcile by hash) rather than a hard failure.
const RECONCILE_CODES: &[&str] = &[
    "101", // unexpected nonce — e.g. our tx was already committed by an earlier attempt
    "113", // tx from this sender already in mempool (with one-in-flight rule it is ours)
];

pub fn send_outcome(status: u16, body: &[u8], expected_tx_hash: &str) -> SendOutcome {
    let Some(v) = json(body) else {
        return SendOutcome::Unknown {
            reason: format!("http {status}: non-json body"),
        };
    };
    if let Some(err) = v.get("error") {
        let code = s(&err["code"]);
        let message = s(&err["message"]);
        let lower = message.to_lowercase();
        if lower.contains("already exists in cache") || lower.contains("tx already exists") {
            return SendOutcome::Submitted {
                tx_hash: expected_tx_hash.to_string(),
            };
        }
        if RECONCILE_CODES.contains(&code.as_str()) {
            return SendOutcome::Unknown {
                reason: format!("code {code}: {message}"),
            };
        }
        if status >= 500 {
            return SendOutcome::Unknown {
                reason: format!("http {status}: {message}"),
            };
        }
        return SendOutcome::Rejected { code, message };
    }
    match (s(&v["code"]).as_str(), v.get("hash")) {
        ("0", Some(h)) => {
            let got = s(h);
            if got.eq_ignore_ascii_case(expected_tx_hash) {
                SendOutcome::Submitted {
                    tx_hash: expected_tx_hash.to_string(),
                }
            } else {
                SendOutcome::Unknown {
                    reason: format!("node returned hash {got}, expected {expected_tx_hash}"),
                }
            }
        }
        (code, _) => SendOutcome::Unknown {
            reason: format!("http {status}: unexpected response code {code:?}"),
        },
    }
}

pub fn tx_lookup(status: u16, body: &[u8]) -> TxLookup {
    let Some(v) = json(body) else {
        return TxLookup::Unknown {
            reason: format!("http {status}: non-json body"),
        };
    };
    if let Some(err) = v.get("error") {
        let message = s(&err["message"]);
        if message.contains("not found") {
            return TxLookup::NotFound;
        }
        return TxLookup::Unknown {
            reason: format!("code {}: {message}", s(&err["code"])),
        };
    }
    match s(&v["height"]).parse::<u64>() {
        Ok(height) => TxLookup::Found {
            height,
            code: s(&v["code"]),
            log: s(&v["log"]),
            from: s(&v["from"]),
            tx_return: s(&v["tags"]["tx.return"]),
            commission: s(&v["tags"]["tx.commission_amount"]),
        },
        Err(_) => TxLookup::Unknown {
            reason: "no height in response".into(),
        },
    }
}

/// An incoming Send seen on chain (payment intake). Amounts stay decimal strings here; the
/// Payments context parses them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct IncomingTransfer {
    pub tx_hash: String,
    pub height: u64,
    pub from: String,
    pub to: String,
    pub coin: u32,
    pub value: String,
}

/// Only successful (`code 0`) type-1 Send txs are transfers; everything else → None.
fn transfer_of(v: &Value) -> Option<IncomingTransfer> {
    if s(&v["type"]) != "1" || s(&v["code"]) != "0" {
        return None;
    }
    let d = &v["data"];
    Some(IncomingTransfer {
        tx_hash: s(&v["hash"]),
        height: s(&v["height"]).parse().ok()?,
        from: s(&v["from"]),
        to: s(&d["to"]),
        coin: s(&d["coin"]["id"]).parse().ok()?,
        value: s(&d["value"]),
    })
}

/// `GET /transaction/{hash}` → the transfer, if it is a successful Send.
pub fn incoming_transfer(status: u16, body: &[u8]) -> Result<Option<IncomingTransfer>, String> {
    let v = json(body).ok_or_else(|| format!("http {status}: non-json body"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("code {}: {}", s(&err["code"]), s(&err["message"])));
    }
    Ok(transfer_of(&v))
}

/// `GET /transactions?query=tags.tx.to='…' AND tx.height>A AND tx.height<=B` → transfers in
/// the window, sorted by (height, hash). `max_height` is re-applied here so a replica that
/// sees a newer block still produces the same value; a replica that has not yet seen block B
/// produces a different value → consensus fails → the scan is retried (fail-safe).
/// Returns `(raw tx count on the page, transfers)`; the raw count lets the caller detect a full page.
pub fn incoming_transfers(
    status: u16,
    body: &[u8],
    max_height: u64,
) -> Result<(usize, Vec<IncomingTransfer>), String> {
    let v = json(body).ok_or_else(|| format!("http {status}: non-json body"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("code {}: {}", s(&err["code"]), s(&err["message"])));
    }
    let raw = v["transactions"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<IncomingTransfer> = raw
        .iter()
        .filter_map(transfer_of)
        .filter(|t| t.height <= max_height)
        .collect();
    out.sort_by(|a, b| (a.height, &a.tx_hash).cmp(&(b.height, &b.tx_hash)));
    Ok((raw.len(), out))
}

/// `GET /estimate_coin_sell?…&swap_from=pool` → `will_get` (pip).
pub fn quote(status: u16, body: &[u8]) -> Result<String, String> {
    let v = json(body).ok_or_else(|| format!("http {status}: non-json body"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("code {}: {}", s(&err["code"]), s(&err["message"])));
    }
    let w = s(&v["will_get"]);
    if w.is_empty() || w.parse::<u128>().is_err() {
        return Err("no will_get in quote".into());
    }
    Ok(w)
}

pub fn address_info(status: u16, body: &[u8]) -> Result<AddressInfo, String> {
    let v = json(body).ok_or_else(|| format!("http {status}: non-json body"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("code {}: {}", s(&err["code"]), s(&err["message"])));
    }
    let transaction_count = s(&v["transaction_count"])
        .parse()
        .map_err(|_| "transaction_count missing".to_string())?;
    let mut balances = Vec::new();
    for b in v["balance"].as_array().cloned().unwrap_or_default() {
        let id: u32 = s(&b["coin"]["id"])
            .parse()
            .map_err(|_| "coin id".to_string())?;
        balances.push((id, s(&b["value"])));
    }
    balances.sort();
    Ok(AddressInfo {
        transaction_count,
        balances,
    })
}

pub fn network_info(status: u16, body: &[u8]) -> Result<NetworkInfo, String> {
    let v = json(body).ok_or_else(|| format!("http {status}: non-json body"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("code {}: {}", s(&err["code"]), s(&err["message"])));
    }
    // latest height/time are deliberately dropped: they differ between replicas' requests.
    Ok(NetworkInfo {
        network: s(&v["network"]),
        version: s(&v["version"]),
        catching_up: v["catching_up"].as_bool().unwrap_or(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const H: &str = "Mtabc";

    #[test]
    fn send_accepted_and_cache_duplicate_agree() {
        let ok = send_outcome(200, br#"{"code":"0","log":"","hash":"MtABC"}"#, H);
        let dup = send_outcome(
            400,
            br#"{"error":{"code":"1","message":"tx already exists in cache"}}"#,
            H,
        );
        assert_eq!(ok, SendOutcome::Submitted { tx_hash: H.into() });
        assert_eq!(
            ok, dup,
            "racing replicas must produce identical canonical values"
        );
    }

    #[test]
    fn send_rejections() {
        let wrong_chain = br#"{"error":{"code":"115","message":"Wrong chain id","data":{"current_chain_id":"1","got_chain_id":"2"}}}"#;
        assert_eq!(
            send_outcome(400, wrong_chain, H),
            SendOutcome::Rejected {
                code: "115".into(),
                message: "Wrong chain id".into()
            }
        );
        assert!(matches!(
            send_outcome(
                400,
                br#"{"error":{"code":"101","message":"Unexpected nonce"}}"#,
                H
            ),
            SendOutcome::Unknown { .. }
        ));
        assert!(matches!(
            send_outcome(502, b"<html>bad gateway</html>", H),
            SendOutcome::Unknown { .. }
        ));
        assert!(matches!(
            send_outcome(200, br#"{"code":"0","hash":"MtOTHER"}"#, H),
            SendOutcome::Unknown { .. }
        ));
    }

    #[test]
    fn lookup() {
        assert_eq!(
            tx_lookup(
                400,
                br#"{"error":{"code":"400","message":"tx (AB) not found","data":{}}}"#
            ),
            TxLookup::NotFound
        );
        let found = br#"{"hash":"Mt1","height":"42","code":"0","log":"","from":"Mx1"}"#;
        assert_eq!(
            tx_lookup(200, found),
            TxLookup::Found {
                height: 42,
                code: "0".into(),
                log: "".into(),
                from: "Mx1".into(),
                tx_return: "".into(),
                commission: "".into()
            }
        );
        let swap = br#"{"hash":"Mt2","height":"7","code":"0","log":"","from":"Mx1","tags":{"tx.return":"7716046081116370","tx.commission_amount":"458"}}"#;
        assert!(
            matches!(tx_lookup(200, swap), TxLookup::Found { tx_return, commission, .. } if tx_return == "7716046081116370" && commission == "458")
        );
    }

    #[test]
    fn old_journal_json_still_loads() {
        let old = r#"{"Found":{"height":1,"code":"0","log":"","from":"Mx1"}}"#;
        assert!(matches!(
            serde_json::from_str::<TxLookup>(old).unwrap(),
            TxLookup::Found { .. }
        ));
    }

    #[test]
    fn intake_window() {
        // shape of a real Deneb testnet /transactions response (trimmed)
        let body = br#"{"transactions":[
          {"hash":"MtB","height":"20","type":"1","code":"0","from":"Mx5f","data":{"coin":{"id":"0"},"to":"Mxc8","value":"300"}},
          {"hash":"MtA","height":"10","type":"1","code":"0","from":"Mx5f","data":{"coin":{"id":"0"},"to":"Mxc8","value":"5"}},
          {"hash":"MtF","height":"11","type":"1","code":"107","from":"Mx5f","data":{"coin":{"id":"0"},"to":"Mxc8","value":"9"}},
          {"hash":"MtS","height":"12","type":"23","code":"0","from":"Mx5f","data":{}},
          {"hash":"MtL","height":"31","type":"1","code":"0","from":"Mx5f","data":{"coin":{"id":"0"},"to":"Mxc8","value":"1"}}]}"#;
        let (n, t) = incoming_transfers(200, body, 30).unwrap();
        assert_eq!(n, 5);
        assert_eq!(
            t.iter().map(|x| x.tx_hash.as_str()).collect::<Vec<_>>(),
            vec!["MtA", "MtB"],
            "sorted, failed/non-send/late dropped"
        );
        assert_eq!(t[1].value, "300");
        assert!(
            incoming_transfers(400, br#"{"error":{"code":"400","message":"page"}}"#, 1).is_err()
        );
    }

    #[test]
    fn quote_parse() {
        assert_eq!(
            quote(
                200,
                br#"{"will_get":"23145996060202962","commission":"386","swap_from":"pool"}"#
            )
            .unwrap(),
            "23145996060202962"
        );
        assert!(quote(400, br#"{"error":{"code":"302","message":"x"}}"#).is_err());
    }

    #[test]
    fn address() {
        let body = br#"{"balance":[{"coin":{"id":"1993","symbol":"USDTE"},"value":"5"},{"coin":{"id":"0","symbol":"BIP"},"value":"100"}],"transaction_count":"3"}"#;
        let a = address_info(200, body).unwrap();
        assert_eq!(a.next_nonce(), 4);
        assert_eq!(a.balance(0), 100);
        assert_eq!(a.balances[0].0, 0, "sorted → deterministic");
    }
}

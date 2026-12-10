//! Adapter: broadcast to a Minter node via HTTPS outcalls.
//!
//! `EXPECTED_NETWORK` and `RPC_BASE` are required build parameters (no default): the crate
//! does not compile unless both are set (see build.rs). Before every signature and broadcast
//! the canister fetches `/status` and refuses unless `network` equals `EXPECTED_NETWORK` and
//! the node is not `catching_up`. An unreachable `/status` is also a refusal — signing never
//! proceeds on a transport or parse error.
//!
//! Why the extra `/status` guard: Deneb testnet and Minter mainnet share chain id 1,
//! so the chain id alone cannot tell the networks apart. A signed transaction is
//! replayable on the other network if the nonce matches and funds are present.

use crate::api;
use crate::error::{FusionError, R};
use crate::{require, TEcdsaSigner, STATE};
#[cfg(not(feature = "icp-mainnet"))]
use candid::Principal;
use fusion_access::Action;
use fusion_ops::{
    canonical, AddressInfo, IncomingTransfer, Intent, NetworkInfo, SendOutcome, TxLookup,
};
#[cfg(not(feature = "icp-mainnet"))]
use ic_cdk::call::Call;
use ic_cdk_management_canister::{
    transform_context_from_query, HttpHeader, HttpMethod, HttpRequestArgs, HttpRequestResult,
    TransformArgs,
};
use minter_tx::{Address, ChainId};
use serde::{Deserialize, Serialize};

fn rpc<E: core::fmt::Display>(e: E) -> FusionError {
    FusionError::Rpc(e.to_string())
}

/// The Minter node (https, no trailing slash). Required at build time, see build.rs.
pub(crate) const RPC_BASE: &str = env!("RPC_BASE");
/// Required at build time, see build.rs.
pub(crate) const EXPECTED_NETWORK: &str = env!("EXPECTED_NETWORK");
/// Minter mainnet and Deneb testnet both use chain id byte 1 (the testnet node rejects 2 with
/// code 115); the network is told apart by `/status`, not by this.
pub(crate) const MINTER_CHAIN_ID: ChainId = ChainId::Mainnet;
const MAX_RESPONSE_BYTES: u64 = 8_000;
#[cfg(not(feature = "icp-mainnet"))]
const LOCAL_OUTCALL_CYCLES: u128 = 2_000_000_000;

#[derive(Serialize, Deserialize)]
enum Kind {
    Status,
    Address,
    Send {
        expected_tx_hash: String,
    },
    Lookup,
    /// stage 3: pool quote, intake window scan, single transfer claim
    Quote,
    Intake {
        max_height: u64,
    },
    Transfer,
}

impl Kind {
    fn max_response_bytes(&self) -> u64 {
        match self {
            // /transactions returns full txs (~1.3 KB each), page of ≤ 20
            Kind::Intake { .. } => 40_000,
            _ => MAX_RESPONSE_BYTES,
        }
    }
}

/// Outcall transform: runs on every replica, must be deterministic.
/// Reduces the node response to a canonical JSON value; drops headers.
#[ic_cdk::query(hidden = true)]
fn transform_minter(args: TransformArgs) -> HttpRequestResult {
    let status: u16 = u16::try_from(args.response.status.0.clone()).unwrap_or(599);
    let body = &args.response.body;
    let canonical: Vec<u8> = match serde_json::from_slice::<Kind>(&args.context) {
        Ok(Kind::Status) => serde_json::to_vec(&canonical::network_info(status, body)),
        Ok(Kind::Address) => serde_json::to_vec(&canonical::address_info(status, body)),
        Ok(Kind::Send { expected_tx_hash }) => {
            serde_json::to_vec(&canonical::send_outcome(status, body, &expected_tx_hash))
        }
        Ok(Kind::Lookup) => serde_json::to_vec(&canonical::tx_lookup(status, body)),
        Ok(Kind::Quote) => serde_json::to_vec(&canonical::quote(status, body)),
        Ok(Kind::Intake { max_height }) => {
            serde_json::to_vec(&canonical::incoming_transfers(status, body, max_height))
        }
        Ok(Kind::Transfer) => serde_json::to_vec(&canonical::incoming_transfer(status, body)),
        Err(_) => Ok(b"\"bad transform context\"".to_vec()),
    }
    .unwrap_or_default();
    HttpRequestResult {
        status: 200u32.into(),
        headers: vec![],
        body: canonical,
    }
}

async fn outcall<T: for<'de> Deserialize<'de>>(
    method: HttpMethod,
    path: &str,
    body: Option<Vec<u8>>,
    kind: Kind,
) -> R<T> {
    let ctx = serde_json::to_vec(&kind).map_err(rpc)?;
    let max_response_bytes = kind.max_response_bytes();
    let args = HttpRequestArgs {
        url: format!("{RPC_BASE}{path}"),
        max_response_bytes: Some(max_response_bytes),
        method,
        headers: vec![HttpHeader {
            name: "content-type".into(),
            value: "application/json".into(),
        }],
        body,
        transform: Some(transform_context_from_query(
            "transform_minter".to_string(),
            ctx,
        )),
        is_replicated: None,
        pricing_version: None,
    };
    let res = send_metered(args).await?;
    serde_json::from_slice(&res.body)
        .map_err(|e| FusionError::Rpc(format!("canonical decode: {e}")))
}

/// ICP mainnet: pricing v2 through the ic-cdk builder (attaches `cost_http_request_v2`,
/// surplus refunded). Every outcall passes the daily cycles budget first and is metered.
#[cfg(feature = "icp-mainnet")]
async fn send_metered(args: HttpRequestArgs) -> R<HttpRequestResult> {
    let req = ic_cdk_management_canister::HttpRequest::from_args(args)
        .with_expected_roundtrip_time_ms(5_000)
        .with_expected_transform_instructions(50_000_000);
    let attach = req.get_cost();
    crate::agent::cycles_ensure("outcall", attach)?;
    let meter = crate::agent::Meter::start();
    let res = req
        .send()
        .await
        .map_err(|e| FusionError::Rpc(format!("outcall failed: {e:?}")));
    meter.finish("outcall");
    res
}

/// Local dfx 0.33.1 replica: raw management call with pricing v1 (the v2 cost API is not
/// supported there). Cycles are LOCAL replica cycles; unused part is refunded.
#[cfg(not(feature = "icp-mainnet"))]
async fn send_metered(args: HttpRequestArgs) -> R<HttpRequestResult> {
    crate::agent::cycles_ensure("outcall", LOCAL_OUTCALL_CYCLES)?;
    let meter = crate::agent::Meter::start();
    let res = Call::unbounded_wait(Principal::management_canister(), "http_request")
        .with_arg(&args)
        .with_cycles(LOCAL_OUTCALL_CYCLES)
        .await
        .map_err(|e| FusionError::Rpc(format!("outcall failed: {e:?}")))
        .and_then(|r| {
            r.candid::<HttpRequestResult>()
                .map_err(|e| FusionError::Rpc(format!("outcall decode: {e:?}")))
        });
    meter.finish("outcall");
    res
}

/// Canonical results that may carry a node-side error string.
fn flat<T>(r: Result<T, String>) -> R<T> {
    r.map_err(FusionError::Rpc)
}

async fn network_info() -> R<NetworkInfo> {
    flat(
        outcall::<Result<NetworkInfo, String>>(HttpMethod::GET, "/status", None, Kind::Status)
            .await?,
    )
}

/// Apply a `/status` fetch: transport or parse errors refuse signing, then the
/// network name and `catching_up` checks run.
pub(crate) fn ensure_network(fetched: R<NetworkInfo>) -> R<NetworkInfo> {
    let n = fetched?;
    check_network(&n)?;
    Ok(n)
}

/// Network guard before every signature and broadcast.
pub(crate) async fn ensure_expected_network() -> R<NetworkInfo> {
    ensure_network(network_info().await)
}

/// Pure part of the guard (unit-tested).
pub(crate) fn check_network(n: &NetworkInfo) -> R<()> {
    if n.network != EXPECTED_NETWORK {
        return Err(FusionError::WrongNetwork {
            expected: EXPECTED_NETWORK.into(),
            got: n.network.clone(),
        });
    }
    if n.catching_up {
        return Err(FusionError::NodeCatchingUp);
    }
    Ok(())
}

pub(crate) async fn own_address() -> R<Address> {
    Ok(fusion_signing::minter_address(&TEcdsaSigner::current()).await?)
}

pub(crate) async fn address_info(addr: &Address) -> R<AddressInfo> {
    flat(
        outcall::<Result<AddressInfo, String>>(
            HttpMethod::GET,
            &format!("/address/{addr}"),
            None,
            Kind::Address,
        )
        .await?,
    )
}

/// `/status` of the node, canonical. Owner.
#[ic_cdk::update]
async fn network_status() -> R<NetworkInfo> {
    require(Action::Operate)?;
    network_info().await
}

/// Nonce and balances of the agent address. Owner.
#[ic_cdk::update]
async fn address_balance() -> R<api::AddressInfoView> {
    require(Action::Operate)?;
    let address = own_address().await?;
    let info = address_info(&address).await?;
    Ok(api::AddressInfoView { address, info })
}

pub(crate) fn get_intent(id: u64) -> R<Intent> {
    STATE
        .with(|s| s.borrow().journal.get(id).cloned())
        .map_err(Into::into)
}

/// `/estimate_coin_sell` from the pool → `will_get` pip.
pub(crate) async fn pool_quote(coin_in: u32, coin_out: u32, value: u128) -> R<u128> {
    let path = format!("/estimate_coin_sell?coin_id_to_sell={coin_in}&coin_id_to_buy={coin_out}&value_to_sell={value}&swap_from=pool");
    let q =
        flat(outcall::<Result<String, String>>(HttpMethod::GET, &path, None, Kind::Quote).await?)?;
    q.parse()
        .map_err(|_| FusionError::Rpc("quote: not an integer".into()))
}

fn url_encode(q: &str) -> String {
    q.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Max transfers per scan page; a full page means the window is too wide.
pub(crate) const INTAKE_PAGE: usize = 20;

/// Transfers to `to` with height in (from, to_height].
pub(crate) async fn incoming_window(
    to: &Address,
    from: u64,
    to_height: u64,
) -> R<(usize, Vec<IncomingTransfer>)> {
    let hex_to = to.to_string().trim_start_matches("Mx").to_lowercase();
    let q = format!("tags.tx.to='{hex_to}' AND tx.height>{from} AND tx.height<={to_height}");
    let path = format!(
        "/transactions?query={}&page=1&per_page={INTAKE_PAGE}",
        url_encode(&q)
    );
    flat(
        outcall::<Result<(usize, Vec<IncomingTransfer>), String>>(
            HttpMethod::GET,
            &path,
            None,
            Kind::Intake {
                max_height: to_height,
            },
        )
        .await?,
    )
}

/// One transfer by tx hash (late claim).
pub(crate) async fn transfer_by_hash(hash: &str) -> R<Option<IncomingTransfer>> {
    flat(
        outcall::<Result<Option<IncomingTransfer>, String>>(
            HttpMethod::GET,
            &format!("/transaction/{hash}"),
            None,
            Kind::Transfer,
        )
        .await?,
    )
}

/// Broadcast the STORED bytes of an in-flight intent (idempotent re-broadcast). Owner.
#[ic_cdk::update]
async fn submit_intent(id: u64) -> R<Intent> {
    require(Action::Operate)?;
    submit_inner(id).await
}

/// Caller-free core, also used by the scenario-3 timer (it acts for the schedule the owner set).
pub(crate) async fn submit_inner(id: u64) -> R<Intent> {
    // the stop switch also blocks broadcasting already-signed bytes
    crate::agent::ensure_not_paused()?;
    ensure_expected_network().await?;
    let (raw, hash) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let raw = s.journal.begin_submit(id)?;
        let hash = s.journal.get(id)?.tx_hash.clone();
        Ok::<_, FusionError>((raw, hash))
    })?;
    let body = format!("{{\"tx\":\"{raw}\"}}").into_bytes();
    let res = outcall::<SendOutcome>(
        HttpMethod::POST,
        "/send_transaction",
        Some(body),
        Kind::Send {
            expected_tx_hash: hash,
        },
    )
    .await;
    let out = STATE.with(|s| {
        let mut s = s.borrow_mut();
        match res {
            Ok(outcome) => s.journal.on_send(id, &outcome).cloned(),
            Err(e) => s.journal.on_transport_error(id, e.to_string()).cloned(),
        }
    })?;
    // A CheckTx rejection is NOT final: the signed bytes stay valid and may still land, so no
    // book is released here. Only reconcile (lookup / nonce taken) finalises an intent.
    Ok(out)
}

/// Reconcile by tx hash (never creates a new nonce). Owner. Allowed while paused.
#[ic_cdk::update]
async fn reconcile_intent(id: u64) -> R<Intent> {
    require(Action::Operate)?;
    reconcile_inner(id).await
}

/// Looks up `id` and every other open intent at the same nonce (so the one that landed is
/// found), then marks intents whose nonce another journal tx took as `Dropped`. Books move only
/// for final statuses. A lookup that contradicts a booked final status pauses the agent.
pub(crate) async fn reconcile_inner(id: u64) -> R<Intent> {
    let ids = STATE.with(|s| s.borrow().journal.open_at_same_nonce(id))?;
    for i in ids {
        let hash = STATE.with(|s| s.borrow().journal.get(i).map(|x| x.tx_hash.clone()))?;
        let lookup = outcall::<TxLookup>(
            HttpMethod::GET,
            &format!("/transaction/{hash}"),
            None,
            Kind::Lookup,
        )
        .await?;
        let applied = STATE.with(|s| s.borrow_mut().journal.on_lookup(i, &lookup).map(|_| ()));
        if let Err(e) = applied {
            STATE.with(|s| s.borrow_mut().agent.pause = fusion_policy::PauseState::Paused);
            ic_cdk::println!("reconcile conflict, agent paused: {e}");
            return Err(e.into());
        }
        crate::agent::on_intent_final(i, &lookup);
    }
    let dropped = STATE.with(|s| s.borrow_mut().journal.settle_superseded());
    for d in dropped {
        crate::agent::on_intent_final(d, &TxLookup::NotFound);
    }
    get_intent(id)
}

/// Abandon an Unknown/Prepared intent only if the chain proves its nonce is unused. Owner.
#[ic_cdk::update]
async fn abandon_intent(id: u64) -> R<Intent> {
    require(Action::Operate)?;
    let addr = own_address().await?;
    let info = address_info(&addr).await?;
    STATE
        .with(|s| {
            s.borrow_mut()
                .journal
                .abandon_if_nonce_unused(id, info.transaction_count)
                .cloned()
        })
        .map_err(Into::into)
}

/// Every signed operation. Owner or pauser. Only the owner gets `signed_tx_hex`; the pauser
/// sees hashes and statuses, never broadcastable bytes.
#[ic_cdk::query]
fn get_journal() -> R<api::Journal> {
    let role = crate::require_role(Action::ReadPrivate)?;
    Ok(STATE.with(|s| journal_view(&s.borrow().journal.intents, role)))
}

pub(crate) fn journal_view(intents: &[Intent], role: fusion_access::Role) -> api::Journal {
    match role {
        fusion_access::Role::Owner => intents.to_vec(),
        _ => intents.iter().map(Intent::redacted).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(name: &str, catching_up: bool) -> NetworkInfo {
        NetworkInfo {
            network: name.into(),
            version: "x".into(),
            catching_up,
        }
    }

    fn wrong(got: &str) -> FusionError {
        FusionError::WrongNetwork {
            expected: EXPECTED_NETWORK.into(),
            got: got.into(),
        }
    }

    #[test]
    fn pauser_journal_view_has_no_signed_bytes() {
        let mut j = fusion_ops::Journal::default();
        j.add_prepared("send", 1, "Mt1".into(), "0xaa".into())
            .unwrap();
        assert_eq!(
            journal_view(&j.intents, fusion_access::Role::Owner)[0].signed_tx_hex,
            "0xaa"
        );
        let v = journal_view(&j.intents, fusion_access::Role::Pauser);
        assert_eq!(
            (v[0].tx_hash.as_str(), v[0].signed_tx_hex.as_str()),
            ("Mt1", "")
        );
    }

    #[test]
    fn accepts_expected_network_when_synced() {
        assert!(check_network(&net(EXPECTED_NETWORK, false)).is_ok());
    }

    // Holds for any EXPECTED_NETWORK the crate is built with (testnet or mainnet).
    #[test]
    fn refuses_every_other_network_name() {
        let upper = EXPECTED_NETWORK.to_uppercase();
        let spaced = format!("{EXPECTED_NETWORK} ");
        let leading = format!(" {EXPECTED_NETWORK}");
        let inner = EXPECTED_NETWORK.replacen('-', " ", 1);
        let others = [
            "minter-deneb-testnet-1",
            "minter-deneb-testnet-2",
            "minter-mainnet-5",
            "minter-mainnet-6",
            "",
            upper.as_str(),
            spaced.as_str(),
            leading.as_str(),
            inner.as_str(),
        ];
        let mut checked = 0;
        for other in others.iter().filter(|o| **o != EXPECTED_NETWORK) {
            assert_eq!(
                check_network(&net(other, false)),
                Err(wrong(other)),
                "{other:?}"
            );
            checked += 1;
        }
        assert!(checked >= others.len() - 1);
    }

    #[test]
    fn refuses_when_node_is_catching_up() {
        assert_eq!(
            check_network(&net(EXPECTED_NETWORK, true)),
            Err(FusionError::NodeCatchingUp)
        );
    }

    #[test]
    fn refuses_when_status_unreachable() {
        let err = ensure_network(Err(FusionError::Rpc(
            "outcall failed: /status unreachable".into(),
        )));
        assert!(
            matches!(err, Err(FusionError::Rpc(m)) if m.contains("status") || m.contains("outcall failed"))
        );
    }

    #[test]
    fn refuses_when_status_body_unreadable() {
        let parsed = canonical::network_info(502, b"<html>bad gateway</html>");
        assert!(
            parsed.is_err(),
            "non-JSON /status must not look like a valid network"
        );
        let err = ensure_network(parsed.map_err(FusionError::Rpc));
        assert!(matches!(err, Err(FusionError::Rpc(_))));
    }
}

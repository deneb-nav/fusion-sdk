//! P1: a signed Minter tx never expires. Until its nonce is provably
//! taken by a *different* successful transaction, `Rejected` (CheckTx refusal), `Superseded`
//! (owner abandon) and `Failed` (in a block with code≠0 — Minter does not advance the nonce) must
//! not release the books. Otherwise the same funds are paid twice.

use fusion_ops::{
    IncomingTransfer, IntentStatus, InvoiceBook, InvoiceError, InvoiceState, Journal, OpsError,
    PaymentBook, PaymentsError, SendOutcome, TxLookup,
};
use fusion_policy::{Share, SplitRule};
use minter_tx::{Address, CoinId};

const OWN: Address = Address([0xc8; 20]);
const A: Address = Address([0xa; 20]);
const COIN: CoinId = CoinId(1993);

fn rule() -> SplitRule {
    SplitRule {
        payout_coin: COIN,
        shares: vec![Share { to: A, bps: 10_000 }],
        threshold: 1,
    }
}

fn found(height: u64, code: &str) -> TxLookup {
    TxLookup::Found {
        height,
        code: code.into(),
        log: String::new(),
        from: "Mx".into(),
        tx_return: String::new(),
        commission: String::new(),
    }
}

/// Book with 1_000 accrued for A and a payout of it pending as intent `id` (nonce 5).
fn with_pending_payout(intent_hash: &str) -> (Journal, PaymentBook, u64) {
    let mut b = PaymentBook::default();
    let t = IncomingTransfer {
        tx_hash: "MtIn".into(),
        height: 1,
        from: Address([5; 20]).to_string(),
        to: OWN.to_string(),
        coin: 0,
        value: "10".into(),
    };
    b.record_incoming(&t, &OWN);
    b.start_swap(1, 100).unwrap();
    b.on_intent_final(100, &IntentStatus::Confirmed { height: 2 }, "1000", &rule())
        .unwrap();
    let mut j = Journal::default();
    let id = j
        .add_prepared("payout", 5, intent_hash.into(), "0xaa".into())
        .unwrap();
    let v = b.payout_value(&A, &rule()).unwrap();
    assert_eq!(v, 1_000);
    b.start_payout(A, COIN, v, id).unwrap();
    (j, b, id)
}

fn settle(j: &Journal, b: &mut PaymentBook, id: u64) -> Option<String> {
    let st = j.get(id).unwrap().status.clone();
    b.on_intent_final(id, &st, "", &rule())
}

#[test]
fn abandon_then_notfound_then_landed_pays_once() {
    let (mut j, mut b, id) = with_pending_payout("Mt1");
    j.on_transport_error(id, "timeout".into()).unwrap();
    // tx sits in mempool: tx_count 4 < nonce 5 → abandon allowed, but only as Superseded
    j.abandon_if_nonce_unused(id, 4).unwrap();
    assert!(matches!(
        j.get(id).unwrap().status,
        IntentStatus::Superseded { .. }
    ));
    assert!(
        !j.get(id).unwrap().status.is_final(),
        "abandoned bytes are still valid"
    );
    j.on_lookup(id, &TxLookup::NotFound).unwrap();
    assert!(
        settle(&j, &mut b, id).is_none(),
        "NotFound must not release the payout"
    );
    assert!(
        matches!(
            b.payout_value(&A, &rule()),
            Err(PaymentsError::PayoutInFlight { .. })
        ),
        "no second payout"
    );
    // the old tx lands
    j.on_lookup(id, &found(9, "0")).unwrap();
    assert!(matches!(
        j.get(id).unwrap().status,
        IntentStatus::Confirmed { height: 9 }
    ));
    settle(&j, &mut b, id).expect("Superseded → Confirmed posts the payout");
    let acc = b.accruals.iter().find(|a| a.to == A).unwrap();
    assert_eq!((acc.accrued, acc.paid), (0, 1_000), "paid exactly once");
}

#[test]
fn checktx_rejection_then_external_broadcast_pays_once() {
    let (mut j, mut b, id) = with_pending_payout("Mt1");
    j.begin_submit(id).unwrap();
    j.on_send(
        id,
        &SendOutcome::Rejected {
            code: "107".into(),
            message: "Insufficient funds".into(),
        },
    )
    .unwrap();
    assert!(matches!(
        j.get(id).unwrap().status,
        IntentStatus::Rejected { .. }
    ));
    assert!(!j.get(id).unwrap().status.is_final());
    assert!(
        settle(&j, &mut b, id).is_none(),
        "CheckTx refusal must not release the payout"
    );
    assert!(matches!(
        b.payout_value(&A, &rule()),
        Err(PaymentsError::PayoutInFlight { .. })
    ));
    // someone re-broadcasts the stored bytes; they land
    j.on_lookup(id, &found(7, "0")).unwrap();
    settle(&j, &mut b, id).expect("Rejected → Confirmed posts the payout");
    let acc = b.accruals.iter().find(|a| a.to == A).unwrap();
    assert_eq!((acc.accrued, acc.paid), (0, 1_000));
}

#[test]
fn released_only_when_another_journal_tx_takes_the_nonce() {
    let (mut j, mut b, id) = with_pending_payout("Mt1");
    j.on_send(
        id,
        &SendOutcome::Rejected {
            code: "107".into(),
            message: "x".into(),
        },
    )
    .unwrap();
    // a Rejected intent does not block a new nonce: another op is prepared at the same nonce 5
    let other = j
        .add_prepared("send", 5, "Mt2".into(), "0xbb".into())
        .unwrap();
    assert!(
        j.settle_superseded().is_empty(),
        "nothing occupies nonce 5 yet"
    );
    j.on_send(
        other,
        &SendOutcome::Submitted {
            tx_hash: "Mt2".into(),
        },
    )
    .unwrap();
    j.on_lookup(other, &found(8, "0")).unwrap();
    assert_eq!(j.settle_superseded(), vec![id]);
    assert!(matches!(
        j.get(id).unwrap().status,
        IntentStatus::Dropped { .. }
    ));
    assert!(j.get(id).unwrap().status.is_final());
    settle(&j, &mut b, id).expect("Dropped releases the payout");
    assert_eq!(
        b.payout_value(&A, &rule()).unwrap(),
        1_000,
        "back to accrued, once"
    );
    assert!(j.settle_superseded().is_empty(), "idempotent");
}

#[test]
fn failed_in_block_does_not_take_the_nonce() {
    let mut j = Journal::default();
    let a = j
        .add_prepared("send", 5, "Mt1".into(), "0xaa".into())
        .unwrap();
    j.on_send(
        a,
        &SendOutcome::Rejected {
            code: "107".into(),
            message: "x".into(),
        },
    )
    .unwrap();
    let b = j
        .add_prepared("send", 5, "Mt2".into(), "0xbb".into())
        .unwrap();
    j.on_send(
        b,
        &SendOutcome::Submitted {
            tx_hash: "Mt2".into(),
        },
    )
    .unwrap();
    j.on_lookup(b, &found(8, "302")).unwrap();
    assert!(
        j.settle_superseded().is_empty(),
        "a failed tx leaves nonce 5 free: Mt1 can still land"
    );
    assert!(!j.get(a).unwrap().status.is_final());
    assert!(!j.get(b).unwrap().status.is_final());
}

const V: Address = Address([0xd; 20]);

/// Invoice "inv-A" Paying via intent T1 (nonce 5) that landed Failed in block 7.
fn invoice_paying_failed() -> (Journal, InvoiceBook, u64) {
    let mut inv = InvoiceBook::default();
    inv.register("inv-A", V, CoinId::BIP, 5, false).unwrap();
    inv.ensure_payable("inv-A").unwrap();
    let mut j = Journal::default();
    let t1 = j
        .add_prepared("invoice", 5, "Mt1".into(), "0xaa".into())
        .unwrap();
    inv.start_paying("inv-A", t1).unwrap();
    j.begin_submit(t1).unwrap();
    j.on_send(
        t1,
        &SendOutcome::Submitted {
            tx_hash: "Mt1".into(),
        },
    )
    .unwrap();
    j.on_lookup(t1, &found(7, "107")).unwrap();
    assert!(matches!(
        j.get(t1).unwrap().status,
        IntentStatus::Failed { .. }
    ));
    (j, inv, t1)
}

fn settle_invoice(j: &Journal, inv: &mut InvoiceBook, id: u64) -> Option<String> {
    inv.on_intent_final(id, &j.get(id).unwrap().status.clone())
}

#[test]
fn failed_invoice_payment_rebroadcast_pays_once() {
    let (mut j, mut inv, t1) = invoice_paying_failed();
    assert!(settle_invoice(&j, &mut inv, t1).is_none());
    assert_eq!(
        inv.ensure_payable("inv-A").err(),
        Some(InvoiceError::PaymentInFlight {
            id: "inv-A".into(),
            intent: t1
        }),
        "failed bytes may still land: no second signature"
    );
    assert!(inv.start_paying("inv-A", t1 + 1).is_err());
    // anyone (or the canister) re-broadcasts the same bytes once the balance is there
    assert_eq!(
        j.begin_submit(t1).unwrap(),
        "0xaa",
        "same bytes, no new nonce"
    );
    j.on_send(
        t1,
        &SendOutcome::Submitted {
            tx_hash: "Mt1".into(),
        },
    )
    .unwrap();
    j.on_lookup(t1, &found(9, "0")).unwrap();
    settle_invoice(&j, &mut inv, t1).expect("Failed → Confirmed pays");
    assert_eq!(
        inv.get("inv-A").unwrap().state,
        InvoiceState::Paid { intent: t1 }
    );
    assert_eq!(
        inv.ensure_payable("inv-A").err(),
        Some(InvoiceError::AlreadyPaid("inv-A".into()))
    );
    assert_eq!(j.get(t1).unwrap().nonce, 5);
    assert!(j.settle_superseded().is_empty());
}

#[test]
fn failed_invoice_payment_reopens_only_when_another_tx_takes_the_nonce() {
    let (mut j, mut inv, t1) = invoice_paying_failed();
    // another op of the canister lands at the same nonce 5
    let other = j
        .add_prepared("send", 5, "Mt2".into(), "0xbb".into())
        .unwrap();
    j.on_lookup(other, &found(8, "0")).unwrap();
    assert_eq!(j.settle_superseded(), vec![t1]);
    settle_invoice(&j, &mut inv, t1).expect("Dropped reopens");
    assert!(inv.ensure_payable("inv-A").is_ok());
    // the node still indexes T1's failed copy: not a conflict, nothing moves
    j.on_lookup(t1, &found(7, "107")).unwrap();
    assert!(matches!(
        j.get(t1).unwrap().status,
        IntentStatus::Dropped { .. }
    ));
}

#[test]
fn failed_tx_landing_later_drops_the_new_one_at_its_nonce() {
    let (mut j, _inv, t1) = invoice_paying_failed();
    // nothing in flight: a new op takes the RPC nonce, which is still 5
    let t2 = j
        .add_prepared("send", 5, "Mt2".into(), "0xbb".into())
        .unwrap();
    // T1's bytes land first (re-broadcast by anyone)
    j.on_lookup(t1, &found(9, "0")).unwrap();
    assert_eq!(j.settle_superseded(), vec![t2]);
    assert!(j.ensure_can_prepare().is_ok(), "not stuck behind T2");
}

#[test]
fn late_confirmation_of_a_dropped_intent_is_a_reconcile_conflict() {
    let mut j = Journal::default();
    let a = j
        .add_prepared("send", 5, "Mt1".into(), "0xaa".into())
        .unwrap();
    j.on_send(
        a,
        &SendOutcome::Rejected {
            code: "107".into(),
            message: "x".into(),
        },
    )
    .unwrap();
    let b = j
        .add_prepared("send", 5, "Mt2".into(), "0xbb".into())
        .unwrap();
    j.on_lookup(b, &found(8, "0")).unwrap();
    j.settle_superseded();
    let before = j.get(a).unwrap().status.clone();
    assert!(
        matches!(j.on_lookup(a, &found(9, "0")), Err(OpsError::ReconcileConflict { id, .. }) if id == a)
    );
    assert_eq!(j.get(a).unwrap().status, before, "no silent status change");
}

#[test]
fn rejected_intent_may_be_rebroadcast_with_the_same_bytes() {
    let mut j = Journal::default();
    let a = j
        .add_prepared("send", 5, "Mt1".into(), "0xaa".into())
        .unwrap();
    j.on_send(
        a,
        &SendOutcome::Rejected {
            code: "107".into(),
            message: "x".into(),
        },
    )
    .unwrap();
    assert_eq!(j.begin_submit(a).unwrap(), "0xaa");
}

#[test]
fn redacted_intent_has_no_signed_bytes() {
    let mut j = Journal::default();
    let a = j
        .add_prepared("send", 5, "Mt1".into(), "0xaa".into())
        .unwrap();
    let r = j.get(a).unwrap().redacted();
    assert_eq!(r.tx_hash, "Mt1");
    assert!(
        r.signed_tx_hex.is_empty(),
        "pauser view must not carry signed_tx_hex"
    );
}

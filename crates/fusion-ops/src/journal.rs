//! Intent journal: the canister's memory of every signed operation.

use crate::canonical::{SendOutcome, TxLookup};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum IntentStatus {
    Prepared,
    Submitted,
    /// Final: in a block with code 0.
    Confirmed {
        height: u64,
    },
    /// In a block with a non-zero code. NOT final: Minter sets the nonce only on success, so the
    /// nonce is still free and anyone holding the bytes may re-broadcast them later. Does not
    /// block a new nonce; the next transaction takes the same nonce and, once it lands, drops this
    /// one. `height` is 0 only in journals written before v0.1 review fixes.
    Failed {
        code: String,
        message: String,
        #[serde(default)]
        height: u64,
    },
    Unknown {
        reason: String,
    },
    /// CheckTx refused the first broadcast. NOT final: the signed bytes never expire and can
    /// still land (anyone holding them may re-broadcast). Does not block a new nonce.
    Rejected {
        code: String,
        message: String,
    },
    /// The owner abandoned an intent whose nonce looked unused. NOT final, for the same reason.
    Superseded {
        reason: String,
    },
    /// Final: another journal transaction took the same nonce, so these bytes can never land.
    Dropped {
        reason: String,
    },
}

impl IntentStatus {
    /// In-flight = may still land on chain and blocks new nonces.
    pub fn in_flight(&self) -> bool {
        matches!(
            self,
            IntentStatus::Prepared | IntentStatus::Submitted | IntentStatus::Unknown { .. }
        )
    }

    /// Final = the chain decided; the books may move. `Failed`, `Rejected` and `Superseded` are
    /// open: their bytes are still valid, so nothing is released until a final status.
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            IntentStatus::Confirmed { .. } | IntentStatus::Dropped { .. }
        )
    }

    /// The books treat the operation as done (paid).
    pub fn pays(&self) -> bool {
        matches!(self, IntentStatus::Confirmed { .. })
    }

    /// The books may return the money to work: the transaction provably cannot transfer.
    pub fn releases(&self) -> bool {
        matches!(self, IntentStatus::Dropped { .. })
    }

    /// This transaction took its nonce on chain (only a successful one does on Minter).
    fn occupies_nonce(&self) -> bool {
        matches!(self, IntentStatus::Confirmed { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Intent {
    pub id: u64,
    pub kind: String,
    pub nonce: u64,
    pub tx_hash: String,
    pub signed_tx_hex: String,
    pub status: IntentStatus,
    pub submit_attempts: u32,
    pub history: Vec<String>,
}

impl Intent {
    /// The same intent without the signed bytes: for roles that may read the journal but must
    /// not be able to broadcast (the pauser).
    pub fn redacted(&self) -> Intent {
        Intent {
            signed_tx_hex: String::new(),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum OpsError {
    InFlight {
        id: u64,
    },
    NotFound(u64),
    InvalidTransition {
        id: u64,
        from: String,
        event: String,
    },
    /// The chain contradicts a final status already booked (e.g. a Dropped intent landed).
    /// Never applied silently; the adapter pauses the agent.
    ReconcileConflict {
        id: u64,
        booked: String,
        observed: String,
    },
}

impl core::fmt::Display for OpsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            OpsError::InFlight { id } => write!(
                f,
                "intent {id} is still in flight: reconcile it before creating a new nonce"
            ),
            OpsError::NotFound(id) => write!(f, "intent {id} not found"),
            OpsError::InvalidTransition { id, from, event } => {
                write!(f, "intent {id}: {event} not allowed in state {from}")
            }
            OpsError::ReconcileConflict {
                id,
                booked,
                observed,
            } => write!(
                f,
                "intent {id}: reconcile conflict, booked {booked} but chain shows {observed}"
            ),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Journal {
    pub intents: Vec<Intent>,
}

impl Journal {
    pub fn in_flight(&self) -> Option<&Intent> {
        self.intents.iter().find(|i| i.status.in_flight())
    }

    /// Intents that are not final: they may still land on chain (Prepared, Submitted, Unknown,
    /// Failed, Rejected, Superseded). Pre-flight wants this to be 0.
    pub fn open_count(&self) -> u64 {
        self.intents.iter().filter(|i| !i.status.is_final()).count() as u64
    }

    /// Highest nonce that a journal tx took on chain (Confirmed). `Failed` and `Dropped` never took
    /// their nonce. The chain's `transaction_count` of the agent address must equal this once
    /// nothing is open.
    pub fn last_consumed_nonce(&self) -> Option<u64> {
        self.intents
            .iter()
            .filter(|i| i.status.occupies_nonce())
            .map(|i| i.nonce)
            .max()
    }

    /// Rule 1: refuse a new nonce while anything is in flight.
    pub fn ensure_can_prepare(&self) -> Result<(), OpsError> {
        match self.in_flight() {
            Some(i) => Err(OpsError::InFlight { id: i.id }),
            None => Ok(()),
        }
    }

    pub fn add_prepared(
        &mut self,
        kind: &str,
        nonce: u64,
        tx_hash: String,
        signed_tx_hex: String,
    ) -> Result<u64, OpsError> {
        self.ensure_can_prepare()?;
        let id = self.intents.len() as u64 + 1;
        self.intents.push(Intent {
            id,
            kind: kind.to_string(),
            nonce,
            tx_hash,
            signed_tx_hex,
            status: IntentStatus::Prepared,
            submit_attempts: 0,
            history: vec!["Prepared".into()],
        });
        Ok(id)
    }

    pub fn get(&self, id: u64) -> Result<&Intent, OpsError> {
        self.intents
            .iter()
            .find(|i| i.id == id)
            .ok_or(OpsError::NotFound(id))
    }

    fn get_mut(&mut self, id: u64) -> Result<&mut Intent, OpsError> {
        self.intents
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or(OpsError::NotFound(id))
    }

    /// Bytes to (re)broadcast; always the stored bytes (rule 2). Allowed for in-flight intents
    /// and for a `Rejected` or `Failed` one (retry of the same bytes, same nonce) when nothing
    /// else is in flight.
    pub fn begin_submit(&mut self, id: u64) -> Result<String, OpsError> {
        let retry = matches!(
            self.get(id)?.status,
            IntentStatus::Rejected { .. } | IntentStatus::Failed { .. }
        );
        if retry {
            if let Some(o) = self.in_flight() {
                return Err(OpsError::InFlight { id: o.id });
            }
        }
        let i = self.get_mut(id)?;
        if !(i.status.in_flight() || retry) {
            return Err(OpsError::InvalidTransition {
                id,
                from: format!("{:?}", i.status),
                event: "submit".into(),
            });
        }
        i.submit_attempts += 1;
        Ok(i.signed_tx_hex.clone())
    }

    pub fn on_send(&mut self, id: u64, outcome: &SendOutcome) -> Result<&Intent, OpsError> {
        let i = self.get_mut(id)?;
        i.status = match outcome {
            SendOutcome::Submitted { .. } => IntentStatus::Submitted,
            // A CheckTx rejection of the first broadcast (or of a retry of a Rejected intent):
            // not in the mempool now, but the bytes stay valid → Rejected, not final.
            SendOutcome::Rejected { code, message }
                if matches!(
                    i.status,
                    IntentStatus::Prepared | IntentStatus::Rejected { .. }
                ) =>
            {
                IntentStatus::Rejected {
                    code: code.clone(),
                    message: message.clone(),
                }
            }
            // Re-broadcast of failed bytes refused (cause still there, or the nonce got taken):
            // stays Failed, open; reconcile decides. Not Unknown, which would block new nonces.
            SendOutcome::Rejected { .. } if matches!(i.status, IntentStatus::Failed { .. }) => {
                i.status.clone()
            }
            // A rejection of a RE-broadcast may just mean the earlier copy already landed
            // (funds spent, nonce used) → reconcile by hash instead of declaring failure.
            SendOutcome::Rejected { code, message } => IntentStatus::Unknown {
                reason: format!("re-broadcast rejected {code}: {message}"),
            },
            SendOutcome::Unknown { reason } => IntentStatus::Unknown {
                reason: reason.clone(),
            },
        };
        i.history
            .push(format!("send#{} → {:?}", i.submit_attempts, i.status));
        Ok(i)
    }

    /// Transport error of the outcall itself (timeout, consensus failure): rule 3.
    pub fn on_transport_error(&mut self, id: u64, reason: String) -> Result<&Intent, OpsError> {
        let i = self.get_mut(id)?;
        if i.status.in_flight() {
            i.status = IntentStatus::Unknown { reason };
            i.history.push(format!("transport error → {:?}", i.status));
        }
        Ok(i)
    }

    /// Reconciliation by tx hash. A `Found` moves any open status (in flight, Failed, Rejected,
    /// Superseded) to what the chain shows: `Confirmed` (final) or `Failed` (open). A `Found` that
    /// contradicts a final status is a `ReconcileConflict` and changes nothing; a `Dropped` intent
    /// still indexed as failed is not one (that block is where its failed copy landed). NotFound
    /// never finalises anything: absence from the index does not prove the bytes are dead.
    pub fn on_lookup(&mut self, id: u64, lookup: &TxLookup) -> Result<&Intent, OpsError> {
        let i = self.get_mut(id)?;
        if let TxLookup::Found {
            height, code, log, ..
        } = lookup
        {
            let observed = if code == "0" {
                IntentStatus::Confirmed { height: *height }
            } else {
                // In a block but failed: the nonce is still free, the bytes still valid.
                IntentStatus::Failed {
                    code: code.clone(),
                    message: log.clone(),
                    height: *height,
                }
            };
            if i.status.is_final() {
                let same = matches!(
                    (&i.status, &observed),
                    (
                        IntentStatus::Confirmed { .. },
                        IntentStatus::Confirmed { .. }
                    ) | (IntentStatus::Dropped { .. }, IntentStatus::Failed { .. })
                );
                if !same {
                    return Err(OpsError::ReconcileConflict {
                        id,
                        booked: format!("{:?}", i.status),
                        observed: format!("{observed:?}"),
                    });
                }
            } else {
                i.status = observed;
            }
        }
        i.history
            .push(format!("lookup {:?} → {:?}", lookup, i.status));
        Ok(i)
    }

    /// Owner-only escape hatch: an Unknown/Prepared intent whose nonce looks unused
    /// (address transaction_count < nonce) may be abandoned. It becomes `Superseded`: it stops
    /// blocking new nonces, but its books stay locked until `settle_superseded` or a lookup
    /// proves what happened to the bytes.
    pub fn abandon_if_nonce_unused(
        &mut self,
        id: u64,
        current_tx_count: u64,
    ) -> Result<&Intent, OpsError> {
        let i = self.get_mut(id)?;
        let abandonable = matches!(
            i.status,
            IntentStatus::Prepared | IntentStatus::Unknown { .. }
        ) && current_tx_count < i.nonce;
        if !abandonable {
            return Err(OpsError::InvalidTransition {
                id,
                from: format!("{:?}", i.status),
                event: "abandon".into(),
            });
        }
        i.status = IntentStatus::Superseded {
            reason: format!(
                "abandoned: nonce {} looked unused (tx_count {current_tx_count})",
                i.nonce
            ),
        };
        i.history.push("abandoned → Superseded".into());
        Ok(i)
    }

    /// Open intents whose nonce is now taken by a *different* journal transaction that succeeded
    /// (`Confirmed`) become `Dropped` (final); a failed one does not take the nonce. Only the
    /// canister can sign for its address, so every transaction at that nonce is in this journal;
    /// this proof does not depend on the node's index lagging or not. Returns the ids that changed (for the books). Idempotent.
    pub fn settle_superseded(&mut self) -> Vec<u64> {
        let taken: Vec<(u64, u64, String)> = self
            .intents
            .iter()
            .filter(|i| i.status.occupies_nonce())
            .map(|i| (i.id, i.nonce, i.tx_hash.clone()))
            .collect();
        let mut changed = vec![];
        for i in self.intents.iter_mut().filter(|i| !i.status.is_final()) {
            if let Some((by, _, _)) = taken
                .iter()
                .find(|(id, n, h)| *id != i.id && *n == i.nonce && *h != i.tx_hash)
            {
                i.status = IntentStatus::Dropped {
                    reason: format!("nonce {} taken by intent {by}", i.nonce),
                };
                i.history
                    .push(format!("nonce taken by intent {by} → Dropped"));
                changed.push(i.id);
            }
        }
        changed
    }

    /// Open (not final) intents sharing `id`'s nonce, including `id` itself.
    pub fn open_at_same_nonce(&self, id: u64) -> Result<Vec<u64>, OpsError> {
        let n = self.get(id)?.nonce;
        Ok(self
            .intents
            .iter()
            .filter(|i| i.nonce == n && (i.id == id || !i.status.is_final()))
            .map(|i| i.id)
            .collect())
    }

    /// Open intents that are not in flight (Failed / Rejected / Superseded): they need reconciling
    /// too.
    pub fn open_not_in_flight(&self) -> Vec<u64> {
        self.intents
            .iter()
            .filter(|i| !i.status.is_final() && !i.status.in_flight())
            .map(|i| i.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j() -> (Journal, u64) {
        let mut j = Journal::default();
        let id = j
            .add_prepared("send", 1, "Mt1".into(), "0xaa".into())
            .unwrap();
        (j, id)
    }

    #[test]
    fn one_in_flight_per_address() {
        let (mut j, id) = j();
        assert_eq!(
            j.add_prepared("send", 2, "Mt2".into(), "0xbb".into()),
            Err(OpsError::InFlight { id })
        );
        j.on_send(
            id,
            &SendOutcome::Submitted {
                tx_hash: "Mt1".into(),
            },
        )
        .unwrap();
        assert!(
            j.ensure_can_prepare().is_err(),
            "submitted is still in flight"
        );
        j.on_lookup(
            id,
            &TxLookup::Found {
                height: 10,
                code: "0".into(),
                log: "".into(),
                from: "Mx".into(),
                tx_return: "".into(),
                commission: "".into(),
            },
        )
        .unwrap();
        assert!(j.ensure_can_prepare().is_ok());
    }

    #[test]
    fn timeout_goes_unknown_and_resend_uses_same_bytes() {
        let (mut j, id) = j();
        assert_eq!(j.begin_submit(id).unwrap(), "0xaa");
        j.on_transport_error(id, "timeout".into()).unwrap();
        assert!(matches!(
            j.get(id).unwrap().status,
            IntentStatus::Unknown { .. }
        ));
        assert!(
            j.ensure_can_prepare().is_err(),
            "no new nonce while Unknown"
        );
        assert_eq!(
            j.begin_submit(id).unwrap(),
            "0xaa",
            "re-broadcast = identical bytes"
        );
        j.on_lookup(id, &TxLookup::NotFound).unwrap();
        assert!(j.get(id).unwrap().status.in_flight());
    }

    #[test]
    fn rejection_is_open_and_frees_nonce() {
        let (mut j, id) = j();
        j.on_send(
            id,
            &SendOutcome::Rejected {
                code: "107".into(),
                message: "Insufficient funds".into(),
            },
        )
        .unwrap();
        assert!(!j.get(id).unwrap().status.is_final(), "bytes still valid");
        assert!(
            j.ensure_can_prepare().is_ok(),
            "a new nonce may take its place"
        );
    }

    #[test]
    fn rejected_rebroadcast_is_not_final() {
        let (mut j, id) = j();
        j.on_send(
            id,
            &SendOutcome::Submitted {
                tx_hash: "Mt1".into(),
            },
        )
        .unwrap();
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
            IntentStatus::Unknown { .. }
        ));
    }

    fn found(height: u64, code: &str) -> TxLookup {
        TxLookup::Found {
            height,
            code: code.into(),
            log: "".into(),
            from: "Mx".into(),
            tx_return: "".into(),
            commission: "".into(),
        }
    }

    #[test]
    fn failed_in_block_is_open_and_keeps_the_nonce_free() {
        let (mut j, id) = j();
        j.on_send(
            id,
            &SendOutcome::Submitted {
                tx_hash: "Mt1".into(),
            },
        )
        .unwrap();
        j.on_lookup(id, &found(5, "302")).unwrap();
        let st = &j.get(id).unwrap().status;
        assert!(matches!(st, IntentStatus::Failed { height: 5, .. }));
        assert!(!st.is_final() && !st.releases(), "bytes still valid");
        assert!(!st.in_flight(), "a new nonce may take its place");
        assert_eq!(j.open_count(), 1);
        assert_eq!(j.last_consumed_nonce(), None, "Minter keeps the nonce free");
        assert_eq!(j.open_not_in_flight(), vec![id], "reconciled again");
    }

    #[test]
    fn failed_bytes_rebroadcast_and_land() {
        let (mut j, id) = j();
        j.on_lookup(id, &found(5, "107")).unwrap();
        assert_eq!(
            j.begin_submit(id).unwrap(),
            "0xaa",
            "same bytes, same nonce"
        );
        j.on_send(
            id,
            &SendOutcome::Rejected {
                code: "107".into(),
                message: "Insufficient funds".into(),
            },
        )
        .unwrap();
        assert!(
            matches!(j.get(id).unwrap().status, IntentStatus::Failed { .. }),
            "a refused re-broadcast stays Failed and does not block new nonces"
        );
        assert!(j.ensure_can_prepare().is_ok());
        j.begin_submit(id).unwrap();
        j.on_send(
            id,
            &SendOutcome::Submitted {
                tx_hash: "Mt1".into(),
            },
        )
        .unwrap();
        assert!(j.get(id).unwrap().status.in_flight());
        j.on_lookup(id, &found(9, "0")).unwrap();
        assert_eq!(
            j.get(id).unwrap().status,
            IntentStatus::Confirmed { height: 9 }
        );
        assert_eq!(j.last_consumed_nonce(), Some(1));
    }

    #[test]
    fn failed_rebroadcast_waits_for_the_one_in_flight() {
        let (mut j, id) = j();
        j.on_lookup(id, &found(5, "107")).unwrap();
        let other = j
            .add_prepared("send", 1, "Mt2".into(), "0xbb".into())
            .unwrap();
        assert_eq!(j.begin_submit(id), Err(OpsError::InFlight { id: other }));
    }

    #[test]
    fn confirmed_then_seen_failed_is_a_conflict() {
        let (mut j, id) = j();
        j.on_lookup(id, &found(5, "0")).unwrap();
        assert!(matches!(
            j.on_lookup(id, &found(6, "302")),
            Err(OpsError::ReconcileConflict { .. })
        ));
    }

    #[test]
    fn abandon_only_when_nonce_unused() {
        let (mut j, id) = j();
        j.on_transport_error(id, "t".into()).unwrap();
        assert!(
            j.abandon_if_nonce_unused(id, 1).is_err(),
            "tx_count 1 means nonce 1 was used"
        );
        assert!(matches!(
            j.abandon_if_nonce_unused(id, 0).unwrap().status,
            IntentStatus::Superseded { .. }
        ));
    }

    #[test]
    fn old_failed_json_still_loads() {
        let old = r#"{"Failed":{"code":"abandoned","message":"x"}}"#;
        let st: IntentStatus = serde_json::from_str(old).unwrap();
        assert!(matches!(st, IntentStatus::Failed { height: 0, .. }));
        assert!(
            !st.occupies_nonce(),
            "legacy Failed without height does not prove the nonce is taken"
        );
    }
}

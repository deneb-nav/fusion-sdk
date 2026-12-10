//! # fusion-access — bounded context "Access"
//!
//! Who may do what with the agent. Two roles:
//! * **Owner** — the principal that installed the canister: rules, budgets, invoices,
//!   schedules, signing flows, pause **and resume**, choosing the pauser.
//! * **Pauser** — an optional principal the owner may appoint (none by default). It may only
//!   **pause** and read the private state. It cannot resume, change rules or recipients, sign,
//!   or move funds. The role is generic: it is not reserved for any organisation.
//!
//! Everyone else may read only public facts (address, public key, roles).
//! Generic over the principal type so the rules are unit-tested without the IC.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum Role {
    Owner,
    Pauser,
    Anyone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum Action {
    /// Stop switch on.
    Pause,
    /// Stop switch off. Owner only: the pauser can stop, never restart.
    Resume,
    /// Rules, vendor policy, schedule, cycles budget, invoices, intake.
    Configure,
    /// Anything that leads to a signature or a broadcast (prepare, submit, reconcile, tick).
    Operate,
    /// Set or clear the pauser.
    SetPauser,
    /// Journal, agent state, cycles report, invoices, schedule, rules.
    ReadPrivate,
    /// Address, public key, roles.
    ReadPublic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum AccessError {
    Unauthorized {
        action: Action,
        role: Role,
    },
    /// The pauser must be a separate principal from the owner.
    PauserIsOwner,
}

impl core::fmt::Display for AccessError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            AccessError::Unauthorized { action, role } => {
                write!(f, "unauthorized: {role:?} may not {action:?}")
            }
            AccessError::PauserIsOwner => write!(f, "the pauser must differ from the owner"),
        }
    }
}

/// What a role may do. The single permission table of the agent.
pub fn allowed(role: Role, action: Action) -> bool {
    match role {
        Role::Owner => true,
        Role::Pauser => matches!(
            action,
            Action::Pause | Action::ReadPrivate | Action::ReadPublic
        ),
        Role::Anyone => matches!(action, Action::ReadPublic),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Roles<P> {
    pub owner: P,
    pub pauser: Option<P>,
}

impl<P: PartialEq + Clone> Roles<P> {
    pub fn new(owner: P) -> Self {
        Roles {
            owner,
            pauser: None,
        }
    }

    pub fn role_of(&self, caller: &P) -> Role {
        if *caller == self.owner {
            Role::Owner
        } else if self.pauser.as_ref() == Some(caller) {
            Role::Pauser
        } else {
            Role::Anyone
        }
    }

    /// The one access check every endpoint calls.
    pub fn check(&self, caller: &P, action: Action) -> Result<Role, AccessError> {
        let role = self.role_of(caller);
        if allowed(role, action) {
            Ok(role)
        } else {
            Err(AccessError::Unauthorized { action, role })
        }
    }

    /// Owner sets or clears the pauser.
    pub fn set_pauser(&mut self, caller: &P, pauser: Option<P>) -> Result<(), AccessError> {
        self.check(caller, Action::SetPauser)?;
        if pauser.as_ref() == Some(&self.owner) {
            return Err(AccessError::PauserIsOwner);
        }
        self.pauser = pauser;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWNER: &str = "owner";
    const PAUSER: &str = "pauser";
    const EVE: &str = "eve";

    fn roles() -> Roles<&'static str> {
        let mut r = Roles::new(OWNER);
        r.set_pauser(&OWNER, Some(PAUSER)).unwrap();
        r
    }

    #[test]
    fn pauser_can_only_pause_and_read() {
        let r = roles();
        assert_eq!(r.check(&PAUSER, Action::Pause), Ok(Role::Pauser));
        assert_eq!(r.check(&PAUSER, Action::ReadPrivate), Ok(Role::Pauser));
        for a in [
            Action::Resume,
            Action::Configure,
            Action::Operate,
            Action::SetPauser,
        ] {
            assert_eq!(
                r.check(&PAUSER, a),
                Err(AccessError::Unauthorized {
                    action: a,
                    role: Role::Pauser
                }),
                "{a:?}"
            );
        }
    }

    #[test]
    fn owner_can_do_everything() {
        let r = roles();
        for a in [
            Action::Pause,
            Action::Resume,
            Action::Configure,
            Action::Operate,
            Action::SetPauser,
            Action::ReadPrivate,
            Action::ReadPublic,
        ] {
            assert_eq!(r.check(&OWNER, a), Ok(Role::Owner));
        }
    }

    #[test]
    fn anyone_reads_public_only() {
        let r = roles();
        assert!(r.check(&EVE, Action::ReadPublic).is_ok());
        for a in [
            Action::Pause,
            Action::Resume,
            Action::ReadPrivate,
            Action::Configure,
            Action::Operate,
        ] {
            assert!(r.check(&EVE, a).is_err(), "{a:?}");
        }
    }

    #[test]
    fn pauser_management() {
        let mut r = roles();
        assert_eq!(
            r.set_pauser(&PAUSER, None),
            Err(AccessError::Unauthorized {
                action: Action::SetPauser,
                role: Role::Pauser
            }),
            "pauser cannot remove itself or replace"
        );
        assert_eq!(
            r.set_pauser(&OWNER, Some(OWNER)),
            Err(AccessError::PauserIsOwner)
        );
        r.set_pauser(&OWNER, None).unwrap();
        assert_eq!(
            r.role_of(&PAUSER),
            Role::Anyone,
            "cleared pauser loses the right to pause"
        );
        assert!(r.check(&PAUSER, Action::Pause).is_err());
    }

    #[test]
    fn no_pauser_by_default_non_owner_cannot_pause() {
        let r = Roles::new(OWNER);
        assert_eq!(r.pauser, None, "init / default: no pauser");
        assert_eq!(r.role_of(&PAUSER), Role::Anyone);
        assert_eq!(
            r.check(&PAUSER, Action::Pause),
            Err(AccessError::Unauthorized {
                action: Action::Pause,
                role: Role::Anyone
            })
        );
        assert_eq!(
            r.check(&EVE, Action::Pause),
            Err(AccessError::Unauthorized {
                action: Action::Pause,
                role: Role::Anyone
            })
        );
        assert_eq!(r.check(&OWNER, Action::Pause), Ok(Role::Owner));
    }

    #[test]
    fn owner_sets_pauser_who_can_pause_but_cannot_resume_configure_or_operate() {
        let mut r = Roles::new(OWNER);
        r.set_pauser(&OWNER, Some(PAUSER)).unwrap();
        assert_eq!(r.pauser, Some(PAUSER));
        assert_eq!(r.check(&PAUSER, Action::Pause), Ok(Role::Pauser));
        for a in [
            Action::Resume,
            Action::Configure,
            Action::Operate,
            Action::SetPauser,
        ] {
            assert_eq!(
                r.check(&PAUSER, a),
                Err(AccessError::Unauthorized {
                    action: a,
                    role: Role::Pauser
                }),
                "{a:?}"
            );
        }
    }

    #[test]
    fn owner_clears_pauser() {
        let mut r = Roles::new(OWNER);
        r.set_pauser(&OWNER, Some(PAUSER)).unwrap();
        r.set_pauser(&OWNER, None).unwrap();
        assert_eq!(r.pauser, None);
        assert_eq!(r.role_of(&PAUSER), Role::Anyone);
        assert_eq!(
            r.check(&PAUSER, Action::Pause),
            Err(AccessError::Unauthorized {
                action: Action::Pause,
                role: Role::Anyone
            })
        );
        assert_eq!(r.check(&OWNER, Action::Pause), Ok(Role::Owner));
        assert_eq!(r.check(&OWNER, Action::Resume), Ok(Role::Owner));
    }
}

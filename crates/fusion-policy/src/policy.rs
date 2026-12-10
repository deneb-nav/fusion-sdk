//! Spending policy: what the agent may sign.
//!
//! The pause switch is NOT part of the policy: it belongs to the access context (owner and the
//! pause-only role) and is passed in as [`PauseState`]. So replacing the rules can never unpause
//! the agent.

use crate::math::mul_div;
use crate::split::RulesError;
use minter_tx::{Address, CoinId, Pip};
use serde::{Deserialize, Serialize};

/// Basis points: 10 000 = 100 %.
pub const BPS: u128 = 10_000;
/// 1 coin = 10^18 pip.
pub const PIP_PER_COIN: Pip = 1_000_000_000_000_000_000;
/// Hard bound of the Deneb test stand: at most 1 000 BIP per swap. Not editable through rules.
pub const HARD_MAX_SWAP_BIP_PIP: Pip = 1_000 * PIP_PER_COIN;
/// Coin the agent pays gas in (the adapter signs with `gas_coin = GAS_COIN`).
pub const GAS_COIN: CoinId = CoinId::BIP;
/// Minter protocol limit for a Multisend (minterjs-util `MULTISEND_RECIPIENT_MAX_COUNT`).
pub const MULTISEND_MAX_RECIPIENTS: usize = 100;

/// Hard upper bound of `Policy::max_payload_bytes`, not editable through rules.
pub const MAX_PAYLOAD_BYTES: u32 = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct CoinLimit {
    pub coin: CoinId,
    /// max value of one operation, pip (gas not included)
    pub per_tx: Pip,
    /// max total per UTC day, pip (gas included for the gas coin)
    pub daily: Pip,
}

/// Owner-pinned minimum price of a swap pair: at least `min_out_per_coin_in` pip of `coin_out`
/// for each whole coin (10^18 pip) of `coin_in`. Protects `minAmountOut` from a lowered RPC quote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct SwapFloor {
    pub coin_in: CoinId,
    pub coin_out: CoinId,
    pub min_out_per_coin_in: Pip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Policy {
    /// Deny by default: a coin without a limit cannot be spent (also as gas).
    pub limits: Vec<CoinLimit>,
    /// Payouts (Send) only to these addresses.
    pub payout_allowlist: Vec<Address>,
    /// Max accepted slippage of a swap vs. the quote, bps.
    pub max_slippage_bps: u32,
    /// Deny by default: a swap pair without a floor cannot be swapped.
    #[serde(default)]
    pub swap_floors: Vec<SwapFloor>,
    /// Gas counted into the daily limit of `GAS_COIN` for every signed tx (conservative reserve,
    /// must be ≥ the real network fee). 0 = nothing can be signed.
    #[serde(default)]
    pub gas_reserve_per_tx: Pip,
    /// Longest payload the agent signs, bytes, ≤ `MAX_PAYLOAD_BYTES`. The fee grows with the
    /// payload while the gas reserve is fixed, so the owner sets the cap the reserve covers.
    /// 0 = only an empty payload.
    #[serde(default)]
    pub max_payload_bytes: u32,
}

impl Default for Policy {
    /// Fresh canister: nothing allowed.
    fn default() -> Self {
        Policy {
            limits: vec![],
            payout_allowlist: vec![],
            max_slippage_bps: 0,
            swap_floors: vec![],
            gas_reserve_per_tx: 0,
            max_payload_bytes: 0,
        }
    }
}

/// Stop switch, owned by the access context. Fresh canister: `Paused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum PauseState {
    Running,
    #[default]
    Paused,
}

/// What the agent wants to sign.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum Operation {
    Payout {
        to: Address,
        coin: CoinId,
        value: Pip,
    },
    /// `quote` = expected output from the node right before signing.
    Swap {
        coin_in: CoinId,
        value_in: Pip,
        coin_out: CoinId,
        min_out: Pip,
        quote: Pip,
    },
    /// Batch payout (Minter Multisend). One signature, one gas reserve, per-recipient checks.
    Multisend { items: Vec<Transfer> },
}

/// One recipient in a payout or a Multisend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct Transfer {
    pub to: Address,
    pub coin: CoinId,
    pub value: Pip,
}

impl Operation {
    /// Value leaving the agent's balance, per coin (gas excluded). Multisend sums items of the same coin.
    pub fn spends(&self) -> Vec<(CoinId, Pip)> {
        match self {
            Operation::Payout { coin, value, .. } => vec![(*coin, *value)],
            Operation::Swap {
                coin_in, value_in, ..
            } => vec![(*coin_in, *value_in)],
            Operation::Multisend { items } => {
                let mut out: Vec<(CoinId, Pip)> = Vec::new();
                for t in items {
                    match out.iter_mut().find(|(c, _)| *c == t.coin) {
                        Some((_, v)) => *v = v.saturating_add(t.value),
                        None => out.push((t.coin, t.value)),
                    }
                }
                out
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub enum Violation {
    Paused,
    NotAllowlisted {
        to: Address,
    },
    CoinNotAllowed {
        coin: CoinId,
    },
    ZeroValue,
    OverPerTx {
        coin: CoinId,
        limit: Pip,
        value: Pip,
    },
    OverDaily {
        coin: CoinId,
        limit: Pip,
        spent_today: Pip,
        value: Pip,
    },
    NoGasReserve,
    SwapOverHardCap {
        value: Pip,
        cap: Pip,
    },
    NoSwapFloor {
        coin_in: CoinId,
        coin_out: CoinId,
    },
    /// The node's quote is below the owner's pinned floor: wrong/manipulated quote or the market
    /// moved below what the owner accepts. Nothing is signed.
    QuoteBelowFloor {
        quote: Pip,
        floor: Pip,
    },
    SlippageTooHigh {
        min_out: Pip,
        floor: Pip,
    },
    NoMinAmountOut,
    Overflow,
    EmptyBatch,
    TooManyRecipients {
        count: u32,
        max: u32,
    },
    PayloadTooLong {
        len: u32,
        max: u32,
    },
}

impl core::fmt::Display for Violation {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "policy refused: ")?;
        match self {
            Violation::Paused => write!(f, "agent is paused"),
            Violation::NotAllowlisted { to } => {
                write!(f, "payout address {to} is not in the allowlist")
            }
            Violation::CoinNotAllowed { coin } => {
                write!(f, "coin {} has no limit (deny by default)", coin.0)
            }
            Violation::ZeroValue => write!(f, "zero value"),
            Violation::OverPerTx { coin, limit, value } => {
                write!(f, "coin {}: value {value} > per-tx limit {limit}", coin.0)
            }
            Violation::OverDaily {
                coin,
                limit,
                spent_today,
                value,
            } => {
                write!(
                    f,
                    "coin {}: spent today {spent_today} + {value} > daily limit {limit}",
                    coin.0
                )
            }
            Violation::NoGasReserve => write!(f, "gas_reserve_per_tx is 0 (deny by default)"),
            Violation::SwapOverHardCap { value, cap } => {
                write!(f, "swap {value} > hard cap {cap} (1000 BIP)")
            }
            Violation::NoSwapFloor { coin_in, coin_out } => write!(
                f,
                "swap {}→{} has no price floor (deny by default)",
                coin_in.0, coin_out.0
            ),
            Violation::QuoteBelowFloor { quote, floor } => {
                write!(f, "quote {quote} < pinned floor {floor}")
            }
            Violation::SlippageTooHigh { min_out, floor } => {
                write!(f, "minAmountOut {min_out} < allowed floor {floor}")
            }
            Violation::NoMinAmountOut => write!(f, "swap without minAmountOut (0) is not allowed"),
            Violation::Overflow => write!(f, "amount overflow"),
            Violation::EmptyBatch => write!(f, "multisend with no recipients"),
            Violation::TooManyRecipients { count, max } => {
                write!(f, "multisend has {count} recipients, max is {max}")
            }
            Violation::PayloadTooLong { len, max } => {
                write!(f, "payload is {len} bytes, max is {max}")
            }
        }
    }
}

/// Spend per UTC day. Recorded when an operation is signed (conservative: a later rejection
/// does not give the limit back). Gas reserve is recorded under `GAS_COIN`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct SpendLedger {
    pub day: u64,
    pub spent: Vec<(CoinId, Pip)>,
}

impl SpendLedger {
    pub fn spent_on(&self, day: u64, coin: CoinId) -> Pip {
        if day != self.day {
            return 0;
        }
        self.spent
            .iter()
            .find(|(c, _)| *c == coin)
            .map(|(_, v)| *v)
            .unwrap_or(0)
    }

    fn add(&mut self, coin: CoinId, value: Pip) {
        match self.spent.iter_mut().find(|(c, _)| *c == coin) {
            Some((_, v)) => *v = v.saturating_add(value),
            None => self.spent.push((coin, value)),
        }
    }

    /// Records value (all coins) and the single gas reserve of an authorization that was signed.
    pub fn record(&mut self, auth: &Authorization) {
        if auth.day != self.day {
            self.day = auth.day;
            self.spent.clear();
        }
        for (coin, value) in auth.op.spends() {
            self.add(coin, value);
        }
        self.add(GAS_COIN, auth.gas);
    }
}

/// Proof that `op` passed the policy on `day`. Constructed only by `Policy::authorize`.
/// Not `Clone`: one authorization = one signature (the signer consumes it by value).
#[derive(Debug, PartialEq, Eq)]
pub struct Authorization {
    op: Operation,
    day: u64,
    gas: Pip,
    max_payload_bytes: u32,
}

impl Authorization {
    pub fn op(&self) -> &Operation {
        &self.op
    }
    pub fn day(&self) -> u64 {
        self.day
    }
    /// Gas reserve counted for this operation (pip of `GAS_COIN`).
    pub fn gas(&self) -> Pip {
        self.gas
    }
    /// Payload cap of the policy that authorized the operation; the signer enforces it.
    pub fn max_payload_bytes(&self) -> u32 {
        self.max_payload_bytes
    }
}

impl Policy {
    pub fn limit(&self, coin: CoinId) -> Option<&CoinLimit> {
        self.limits.iter().find(|l| l.coin == coin)
    }

    pub fn swap_floor(&self, coin_in: CoinId, coin_out: CoinId) -> Option<&SwapFloor> {
        self.swap_floors
            .iter()
            .find(|f| f.coin_in == coin_in && f.coin_out == coin_out)
    }

    pub fn validate(&self) -> Result<(), RulesError> {
        if self.max_slippage_bps as u128 >= BPS {
            return Err(RulesError::Slippage(self.max_slippage_bps));
        }
        if self.max_payload_bytes > MAX_PAYLOAD_BYTES {
            return Err(RulesError::PayloadCap(self.max_payload_bytes));
        }
        for (i, l) in self.limits.iter().enumerate() {
            if l.per_tx > l.daily {
                return Err(RulesError::PerTxAboveDaily(l.coin.0));
            }
            if self.limits[..i].iter().any(|o| o.coin == l.coin) {
                return Err(RulesError::DuplicateCoin(l.coin.0));
            }
        }
        for (i, f) in self.swap_floors.iter().enumerate() {
            if f.coin_in == f.coin_out || f.min_out_per_coin_in == 0 {
                return Err(RulesError::Invalid(format!(
                    "swap floor {}→{}: coins must differ and the floor must be > 0",
                    f.coin_in.0, f.coin_out.0
                )));
            }
            if self.swap_floors[..i]
                .iter()
                .any(|o| o.coin_in == f.coin_in && o.coin_out == f.coin_out)
            {
                return Err(RulesError::Invalid(format!(
                    "duplicate swap floor {}→{}",
                    f.coin_in.0, f.coin_out.0
                )));
            }
        }
        Ok(())
    }

    /// Lowest acceptable minAmountOut for a quote (slippage only).
    pub fn min_out_floor(&self, quote: Pip) -> Pip {
        quote / BPS * (BPS - self.max_slippage_bps as u128)
            + quote % BPS * (BPS - self.max_slippage_bps as u128) / BPS
    }

    /// Owner-pinned absolute floor for selling `value_in` of `coin_in` into `coin_out`.
    pub fn pinned_floor(
        &self,
        coin_in: CoinId,
        coin_out: CoinId,
        value_in: Pip,
    ) -> Result<Pip, Violation> {
        let f = self
            .swap_floor(coin_in, coin_out)
            .ok_or(Violation::NoSwapFloor { coin_in, coin_out })?;
        mul_div(value_in, f.min_out_per_coin_in, PIP_PER_COIN).ok_or(Violation::Overflow)
    }

    /// The minAmountOut the agent puts into a swap: max(slippage floor of the quote, pinned floor).
    /// Refuses when the quote itself is below the pinned floor.
    pub fn required_min_out(
        &self,
        coin_in: CoinId,
        coin_out: CoinId,
        value_in: Pip,
        quote: Pip,
    ) -> Result<Pip, Violation> {
        let pinned = self.pinned_floor(coin_in, coin_out, value_in)?;
        if quote < pinned {
            return Err(Violation::QuoteBelowFloor {
                quote,
                floor: pinned,
            });
        }
        Ok(self.min_out_floor(quote).max(pinned))
    }

    /// Payload gate, checked before any outcall or signature.
    pub fn check_payload(&self, payload: &[u8]) -> Result<(), Violation> {
        if payload.len() > self.max_payload_bytes as usize {
            return Err(Violation::PayloadTooLong {
                len: u32::try_from(payload.len()).unwrap_or(u32::MAX),
                max: self.max_payload_bytes,
            });
        }
        Ok(())
    }

    fn check_recipient(&self, to: Address, coin: CoinId, value: Pip) -> Result<(), Violation> {
        if value == 0 {
            return Err(Violation::ZeroValue);
        }
        if !self.payout_allowlist.contains(&to) {
            return Err(Violation::NotAllowlisted { to });
        }
        let limit = self.limit(coin).ok_or(Violation::CoinNotAllowed { coin })?;
        if value > limit.per_tx {
            return Err(Violation::OverPerTx {
                coin,
                limit: limit.per_tx,
                value,
            });
        }
        Ok(())
    }

    fn check_daily(
        &self,
        ledger: &SpendLedger,
        day: u64,
        spends: &[(CoinId, Pip)],
        gas: Pip,
    ) -> Result<(), Violation> {
        // daily sums per coin; gas reserve is counted once, under GAS_COIN
        let mut totals = spends.to_vec();
        match totals.iter_mut().find(|(c, _)| *c == GAS_COIN) {
            Some((_, v)) => *v = v.checked_add(gas).ok_or(Violation::Overflow)?,
            None => totals.push((GAS_COIN, gas)),
        }
        for (coin, value) in totals {
            let limit = self.limit(coin).ok_or(Violation::CoinNotAllowed { coin })?;
            let spent = ledger.spent_on(day, coin);
            if spent.saturating_add(value) > limit.daily {
                return Err(Violation::OverDaily {
                    coin,
                    limit: limit.daily,
                    spent_today: spent,
                    value,
                });
            }
        }
        Ok(())
    }

    /// The single gate before signing. Order: pause → (per recipient: value, allowlist, coin, per-tx)
    /// → one gas reserve for the whole operation → daily (sum of values + one gas) → swap-specific.
    pub fn authorize(
        &self,
        pause: PauseState,
        ledger: &SpendLedger,
        day: u64,
        op: Operation,
    ) -> Result<Authorization, Violation> {
        if pause == PauseState::Paused {
            return Err(Violation::Paused);
        }
        match &op {
            Operation::Payout { to, coin, value } => self.check_recipient(*to, *coin, *value)?,
            Operation::Swap {
                coin_in, value_in, ..
            } => {
                if *value_in == 0 {
                    return Err(Violation::ZeroValue);
                }
                let limit = self
                    .limit(*coin_in)
                    .ok_or(Violation::CoinNotAllowed { coin: *coin_in })?;
                if *value_in > limit.per_tx {
                    return Err(Violation::OverPerTx {
                        coin: *coin_in,
                        limit: limit.per_tx,
                        value: *value_in,
                    });
                }
            }
            Operation::Multisend { items } => {
                if items.is_empty() {
                    return Err(Violation::EmptyBatch);
                }
                if items.len() > MULTISEND_MAX_RECIPIENTS {
                    return Err(Violation::TooManyRecipients {
                        count: items.len() as u32,
                        max: MULTISEND_MAX_RECIPIENTS as u32,
                    });
                }
                for t in items {
                    self.check_recipient(t.to, t.coin, t.value)?;
                }
            }
        }
        let gas = self.gas_reserve_per_tx;
        if gas == 0 {
            return Err(Violation::NoGasReserve);
        }
        self.check_daily(ledger, day, &op.spends(), gas)?;
        if let Operation::Swap {
            coin_in,
            value_in,
            coin_out,
            min_out,
            quote,
        } = &op
        {
            if *coin_in == CoinId::BIP && *value_in > HARD_MAX_SWAP_BIP_PIP {
                return Err(Violation::SwapOverHardCap {
                    value: *value_in,
                    cap: HARD_MAX_SWAP_BIP_PIP,
                });
            }
            if *min_out == 0 {
                return Err(Violation::NoMinAmountOut);
            }
            let required = self.required_min_out(*coin_in, *coin_out, *value_in, *quote)?;
            if *min_out < required {
                return Err(Violation::SlippageTooHigh {
                    min_out: *min_out,
                    floor: required,
                });
            }
        }
        Ok(Authorization {
            op,
            day,
            gas,
            max_payload_bytes: self.max_payload_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const BIP: Pip = PIP_PER_COIN;
    const USDTE: CoinId = CoinId(1993);
    const RUN: PauseState = PauseState::Running;

    fn a(n: u8) -> Address {
        Address([n; 20])
    }

    fn policy() -> Policy {
        Policy {
            limits: vec![CoinLimit {
                coin: CoinId::BIP,
                per_tx: 1_000 * BIP,
                daily: 1_500 * BIP,
            }],
            payout_allowlist: vec![a(1)],
            max_slippage_bps: 300,
            swap_floors: vec![],
            gas_reserve_per_tx: 1, // 1 pip: keeps the classic limit arithmetic readable
            max_payload_bytes: 32,
        }
    }

    fn pay(to: Address, value: Pip) -> Operation {
        Operation::Payout {
            to,
            coin: CoinId::BIP,
            value,
        }
    }

    #[test]
    fn default_is_paused_and_denies() {
        let p = Policy::default();
        assert_eq!(
            p.authorize(
                PauseState::default(),
                &SpendLedger::default(),
                1,
                pay(a(1), 1)
            ),
            Err(Violation::Paused)
        );
        assert_eq!(
            p.authorize(RUN, &SpendLedger::default(), 1, pay(a(1), 1)),
            Err(Violation::NotAllowlisted { to: a(1) })
        );
    }

    #[test]
    fn pause_wins_over_everything() {
        let p = policy();
        assert_eq!(
            p.authorize(
                PauseState::Paused,
                &SpendLedger::default(),
                1,
                pay(a(1), BIP)
            ),
            Err(Violation::Paused)
        );
    }

    #[test]
    fn allowlist() {
        let p = policy();
        assert_eq!(
            p.authorize(RUN, &SpendLedger::default(), 1, pay(a(9), BIP)),
            Err(Violation::NotAllowlisted { to: a(9) })
        );
        assert!(p
            .authorize(RUN, &SpendLedger::default(), 1, pay(a(1), BIP))
            .is_ok());
    }

    #[test]
    fn coin_without_limit_is_denied() {
        let p = policy();
        let op = Operation::Payout {
            to: a(1),
            coin: USDTE,
            value: 1,
        };
        assert_eq!(
            p.authorize(RUN, &SpendLedger::default(), 1, op),
            Err(Violation::CoinNotAllowed { coin: USDTE })
        );
    }

    #[test]
    fn per_tx_and_daily() {
        let mut p = policy();
        p.gas_reserve_per_tx = 0;
        let mut l = SpendLedger::default();
        assert_eq!(
            p.authorize(RUN, &l, 1, pay(a(1), BIP)),
            Err(Violation::NoGasReserve),
            "gas reserve 0 = deny"
        );
        p.gas_reserve_per_tx = 1;
        assert!(matches!(
            p.authorize(RUN, &l, 1, pay(a(1), 1_001 * BIP)),
            Err(Violation::OverPerTx { .. })
        ));
        let auth = p.authorize(RUN, &l, 1, pay(a(1), 1_000 * BIP)).unwrap();
        l.record(&auth);
        assert!(matches!(
            p.authorize(RUN, &l, 1, pay(a(1), 600 * BIP)),
            Err(Violation::OverDaily { .. })
        ));
        assert!(
            p.authorize(RUN, &l, 1, pay(a(1), 500 * BIP - 2)).is_ok(),
            "exactly at the daily limit incl. gas"
        );
        assert!(p.authorize(RUN, &l, 1, pay(a(1), 500 * BIP - 1)).is_err());
        assert!(
            p.authorize(RUN, &l, 2, pay(a(1), 1_000 * BIP)).is_ok(),
            "new day resets"
        );
    }

    #[test]
    fn gas_counts_into_the_daily_limit() {
        // stage-4 lesson: transfers fit, but fees pushed the total over the budget
        let mut p = policy();
        p.gas_reserve_per_tx = 250 * BIP;
        let mut l = SpendLedger::default();
        let auth = p.authorize(RUN, &l, 1, pay(a(1), 1_000 * BIP)).unwrap();
        assert_eq!(auth.gas(), 250 * BIP);
        l.record(&auth);
        assert_eq!(l.spent_on(1, CoinId::BIP), 1_250 * BIP);
        // 250 value would fit without gas (1250 + 250 = 1500), but not with gas (1750)
        assert!(matches!(
            p.authorize(RUN, &l, 1, pay(a(1), 250 * BIP)),
            Err(Violation::OverDaily { .. })
        ));
        assert!(
            p.authorize(RUN, &l, 1, pay(a(1), 1)).is_err(),
            "even dust: gas alone exceeds"
        );
        // a USDTE payout also consumes BIP gas; BIP must have a limit
        p.limits.push(CoinLimit {
            coin: USDTE,
            per_tx: 10,
            daily: 100,
        });
        let usd = |v| Operation::Payout {
            to: a(1),
            coin: USDTE,
            value: v,
        };
        assert!(
            p.authorize(RUN, &l, 1, usd(5)).is_ok(),
            "1250 + 250 gas = 1500: exactly at the BIP limit"
        );
        p.gas_reserve_per_tx = 300 * BIP;
        assert_eq!(
            p.authorize(RUN, &l, 1, usd(5)),
            Err(Violation::OverDaily {
                coin: CoinId::BIP,
                limit: 1_500 * BIP,
                spent_today: 1_250 * BIP,
                value: 300 * BIP
            })
        );
        assert!(p.authorize(RUN, &l, 2, usd(5)).is_ok());
        p.limits.retain(|x| x.coin != CoinId::BIP);
        assert_eq!(
            p.authorize(RUN, &l, 2, usd(5)),
            Err(Violation::CoinNotAllowed { coin: CoinId::BIP }),
            "gas coin needs a limit"
        );
    }

    fn swap_policy() -> Policy {
        let mut p = policy();
        p.limits[0].per_tx = 2_000 * BIP;
        p.limits[0].daily = 5_000 * BIP;
        // ≥ 0.00007 USDTE per BIP (stage 4 market: ≈ 0.0000771)
        p.swap_floors = vec![SwapFloor {
            coin_in: CoinId::BIP,
            coin_out: USDTE,
            min_out_per_coin_in: 70_000_000_000_000,
        }];
        p
    }

    fn swap(value_in: Pip, min_out: Pip, quote: Pip) -> Operation {
        Operation::Swap {
            coin_in: CoinId::BIP,
            value_in,
            coin_out: USDTE,
            min_out,
            quote,
        }
    }

    #[test]
    fn swap_cap_and_slippage() {
        let p = swap_policy();
        let l = SpendLedger::default();
        // 300 BIP: pinned floor 0.021 USDTE; stage-4 quote 0.023140 USDTE
        let q = 23_140_000_000_000_000;
        assert!(matches!(
            p.authorize(RUN, &l, 1, swap(1_001 * BIP, q, q)),
            Err(Violation::SwapOverHardCap { .. })
        ));
        assert!(p
            .authorize(RUN, &l, 1, swap(300 * BIP, q / 100 * 97, q))
            .is_ok());
        assert!(matches!(
            p.authorize(RUN, &l, 1, swap(300 * BIP, q / 100 * 96, q)),
            Err(Violation::SlippageTooHigh { .. })
        ));
        assert_eq!(
            p.authorize(RUN, &l, 1, swap(300 * BIP, 0, q)),
            Err(Violation::NoMinAmountOut),
            "min 0 = no protection"
        );
        assert_eq!(
            p.min_out_floor(23_145_996_060_202_962),
            22_451_616_178_396_873
        );
    }

    #[test]
    fn swap_without_floor_is_denied() {
        let mut p = swap_policy();
        p.swap_floors.clear();
        assert_eq!(
            p.authorize(RUN, &SpendLedger::default(), 1, swap(300 * BIP, 1, 1)),
            Err(Violation::NoSwapFloor {
                coin_in: CoinId::BIP,
                coin_out: USDTE
            })
        );
    }

    #[test]
    fn lowered_rpc_quote_is_caught_by_the_pinned_floor() {
        let p = swap_policy();
        let l = SpendLedger::default();
        let pinned = p.pinned_floor(CoinId::BIP, USDTE, 300 * BIP).unwrap();
        assert_eq!(pinned, 21_000_000_000_000_000);
        // a lying node reports half the real quote: refused before signing
        let lowered = 11_570_000_000_000_000;
        assert_eq!(
            p.required_min_out(CoinId::BIP, USDTE, 300 * BIP, lowered),
            Err(Violation::QuoteBelowFloor {
                quote: lowered,
                floor: pinned
            })
        );
        assert!(matches!(
            p.authorize(RUN, &l, 1, swap(300 * BIP, lowered, lowered)),
            Err(Violation::QuoteBelowFloor { .. })
        ));
        // a slightly lowered quote (above the pin): min_out is lifted to the pinned floor
        let slightly = 21_200_000_000_000_000;
        let need = p
            .required_min_out(CoinId::BIP, USDTE, 300 * BIP, slightly)
            .unwrap();
        assert_eq!(
            need, pinned,
            "slippage floor 0.020564 < pin 0.021 → pin wins"
        );
        assert!(matches!(
            p.authorize(
                RUN,
                &l,
                1,
                swap(300 * BIP, p.min_out_floor(slightly), slightly)
            ),
            Err(Violation::SlippageTooHigh { .. })
        ));
        assert!(p
            .authorize(RUN, &l, 1, swap(300 * BIP, need, slightly))
            .is_ok());
    }

    #[test]
    fn validate() {
        let mut p = policy();
        p.limits.push(CoinLimit {
            coin: CoinId::BIP,
            per_tx: 1,
            daily: 1,
        });
        assert_eq!(p.validate(), Err(RulesError::DuplicateCoin(0)));
        let mut p = policy();
        p.limits[0].per_tx = p.limits[0].daily + 1;
        assert_eq!(p.validate(), Err(RulesError::PerTxAboveDaily(0)));
        let mut p = swap_policy();
        p.swap_floors.push(p.swap_floors[0].clone());
        assert!(matches!(p.validate(), Err(RulesError::Invalid(_))));
        let mut p = swap_policy();
        p.swap_floors[0].min_out_per_coin_in = 0;
        assert!(matches!(p.validate(), Err(RulesError::Invalid(_))));
    }

    fn batch(items: Vec<(Address, CoinId, Pip)>) -> Operation {
        Operation::Multisend {
            items: items
                .into_iter()
                .map(|(to, coin, value)| Transfer { to, coin, value })
                .collect(),
        }
    }

    #[test]
    fn multisend_checks_each_recipient_and_counts_gas_once() {
        let mut p = policy();
        p.payout_allowlist = vec![a(1), a(2), a(3)];
        p.gas_reserve_per_tx = 250 * BIP;
        p.limits[0].daily = 2_000 * BIP;
        let mut l = SpendLedger::default();
        let op = batch(vec![
            (a(1), CoinId::BIP, 100 * BIP),
            (a(2), CoinId::BIP, 200 * BIP),
            (a(3), CoinId::BIP, 50 * BIP),
        ]);
        let auth = p.authorize(RUN, &l, 1, op).unwrap();
        assert_eq!(
            auth.gas(),
            250 * BIP,
            "one reserve for the whole batch, not per recipient"
        );
        l.record(&auth);
        assert_eq!(l.spent_on(1, CoinId::BIP), 350 * BIP + 250 * BIP);

        // a 4th 1-BIP send would be 601 + 250 = 851 if it were a new tx; batch of 1400 + 250 = 1650 fits
        // daily already 600; another batch of 1200 + 250 gas = 1450, total 2050 > 2000
        let too_big = batch(vec![
            (a(1), CoinId::BIP, 400 * BIP),
            (a(2), CoinId::BIP, 400 * BIP),
            (a(3), CoinId::BIP, 400 * BIP),
        ]);
        assert!(
            matches!(
                p.authorize(RUN, &l, 1, too_big),
                Err(Violation::OverDaily { .. })
            ),
            "sum of items + one gas"
        );
        // three separate sends would have cost 3*250 gas; the same 150+150+150 + one 250 still fits
        let small = batch(vec![
            (a(1), CoinId::BIP, 150 * BIP),
            (a(2), CoinId::BIP, 150 * BIP),
            (a(3), CoinId::BIP, 150 * BIP),
        ]);
        assert!(
            p.authorize(RUN, &l, 1, small).is_ok(),
            "450 value + 250 gas on top of 600 = 1300 ≤ 2000"
        );
    }

    #[test]
    fn multisend_rejects_a_non_allowlisted_recipient() {
        let mut p = policy();
        p.payout_allowlist = vec![a(1), a(2)];
        p.gas_reserve_per_tx = 1;
        let op = batch(vec![(a(1), CoinId::BIP, BIP), (a(9), CoinId::BIP, BIP)]);
        assert_eq!(
            p.authorize(RUN, &SpendLedger::default(), 1, op),
            Err(Violation::NotAllowlisted { to: a(9) })
        );
    }

    #[test]
    fn multisend_rejects_empty_or_too_many_or_zero_or_over_per_tx() {
        let mut p = policy();
        p.payout_allowlist = vec![a(1)];
        p.gas_reserve_per_tx = 1;
        assert_eq!(
            p.authorize(RUN, &SpendLedger::default(), 1, batch(vec![])),
            Err(Violation::EmptyBatch)
        );
        let many = batch((0..101).map(|_| (a(1), CoinId::BIP, 1)).collect());
        assert!(matches!(
            p.authorize(RUN, &SpendLedger::default(), 1, many),
            Err(Violation::TooManyRecipients { count: 101, .. })
        ));
        assert_eq!(
            p.authorize(
                RUN,
                &SpendLedger::default(),
                1,
                batch(vec![(a(1), CoinId::BIP, 0)])
            ),
            Err(Violation::ZeroValue)
        );
        assert!(matches!(
            p.authorize(
                RUN,
                &SpendLedger::default(),
                1,
                batch(vec![(a(1), CoinId::BIP, 1_001 * BIP)])
            ),
            Err(Violation::OverPerTx { .. })
        ));
    }

    #[test]
    fn payload_is_capped_by_the_owner() {
        let mut p = policy();
        assert!(p.check_payload(&[0u8; 32]).is_ok());
        assert_eq!(
            p.check_payload(&[0u8; 33]),
            Err(Violation::PayloadTooLong { len: 33, max: 32 })
        );
        let auth = p
            .authorize(RUN, &SpendLedger::default(), 1, pay(a(1), BIP))
            .unwrap();
        assert_eq!(auth.max_payload_bytes(), 32);
        p.max_payload_bytes = 0;
        assert!(p.check_payload(&[]).is_ok());
        assert!(p.check_payload(&[0]).is_err());
        assert_eq!(Policy::default().max_payload_bytes, 0);
    }

    #[test]
    fn payload_cap_has_a_hard_bound() {
        let mut p = policy();
        p.max_payload_bytes = MAX_PAYLOAD_BYTES;
        assert!(p.validate().is_ok());
        p.max_payload_bytes = MAX_PAYLOAD_BYTES + 1;
        assert_eq!(p.validate(), Err(RulesError::PayloadCap(1025)));
    }
}

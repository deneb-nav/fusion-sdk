//! Cycles budget: how much ICP cycles the agent may burn per UTC day, and what each
//! cost-bearing call (tECDSA signature, HTTPS outcall) really cost.
//! Pure: the adapter passes the day, the estimate before the call and the measured
//! balance delta / latency after it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct CostSample {
    pub kind: String,
    pub cycles: u128,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct CyclesBudget {
    /// Max cycles per UTC day for signatures + outcalls. 0 = nothing allowed (deny by default).
    pub daily_limit: u128,
    pub day: u64,
    pub spent_today: u128,
    /// Measured samples (kept small: last 200).
    pub samples: Vec<CostSample>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "candid", derive(candid::CandidType))]
pub struct OverBudget {
    pub kind: String,
    pub estimate: u128,
    pub spent_today: u128,
    pub daily_limit: u128,
}

impl core::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "cycles budget refused {}: spent today {} + up to {} > daily limit {}",
            self.kind, self.spent_today, self.estimate, self.daily_limit
        )
    }
}

const MAX_SAMPLES: usize = 200;

impl CyclesBudget {
    fn spent_on(&self, day: u64) -> u128 {
        if day == self.day {
            self.spent_today
        } else {
            0
        }
    }

    /// Before a call: the worst case (attached cycles) must fit into today's budget.
    pub fn ensure(&self, day: u64, kind: &str, estimate: u128) -> Result<(), OverBudget> {
        let spent = self.spent_on(day);
        if spent.saturating_add(estimate) > self.daily_limit {
            return Err(OverBudget {
                kind: kind.into(),
                estimate,
                spent_today: spent,
                daily_limit: self.daily_limit,
            });
        }
        Ok(())
    }

    /// After a call: the real cost (balance delta after refund).
    pub fn record(&mut self, day: u64, kind: &str, cycles: u128, latency_ms: u64) {
        if day != self.day {
            self.day = day;
            self.spent_today = 0;
        }
        self.spent_today = self.spent_today.saturating_add(cycles);
        self.samples.push(CostSample {
            kind: kind.into(),
            cycles,
            latency_ms,
        });
        if self.samples.len() > MAX_SAMPLES {
            self.samples.remove(0);
        }
    }

    /// (kind, count, avg cycles, min latency, avg latency, max latency)
    pub fn summary(&self) -> Vec<(String, usize, u128, u64, u64, u64)> {
        let mut kinds: Vec<String> = self.samples.iter().map(|s| s.kind.clone()).collect();
        kinds.sort();
        kinds.dedup();
        kinds
            .into_iter()
            .map(|k| {
                let v: Vec<&CostSample> = self.samples.iter().filter(|s| s.kind == k).collect();
                let n = v.len();
                let avg_c = v.iter().map(|s| s.cycles).sum::<u128>() / n as u128;
                let lat: Vec<u64> = v.iter().map(|s| s.latency_ms).collect();
                let avg_l = lat.iter().sum::<u64>() / n as u64;
                (
                    k,
                    n,
                    avg_c,
                    *lat.iter().min().unwrap(),
                    avg_l,
                    *lat.iter().max().unwrap(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_by_default_and_daily_reset() {
        let mut b = CyclesBudget::default();
        assert!(b.ensure(1, "sign", 1).is_err(), "limit 0 = nothing allowed");
        b.daily_limit = 100;
        assert!(b.ensure(1, "sign", 100).is_ok());
        b.record(1, "sign", 70, 2_000);
        assert!(b.ensure(1, "outcall", 31).is_err());
        assert!(b.ensure(1, "outcall", 30).is_ok());
        assert!(b.ensure(2, "outcall", 100).is_ok(), "new day");
        b.record(2, "outcall", 5, 300);
        assert_eq!(b.spent_today, 5);
        b.record(2, "outcall", 7, 500);
        let s = b.summary();
        assert_eq!(s[0], ("outcall".to_string(), 2, 6, 300, 400, 500));
    }
}

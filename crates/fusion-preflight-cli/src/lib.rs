//! `fusion-preflight` command line (adapter). Read-only: it reads three files and prints a
//! report. It never calls a canister, never signs, never sends anything.
//!
//! ```text
//! fusion-preflight --expected plan.json --observed observed.txt --external external.json [--json]
//! ```
//! Exit code: 0 = every check passed, 1 = at least one check failed, 2 = bad input (unreadable
//! file, unknown field in the plan, malformed Candid, an `Err` from the canister). Bad input is
//! never a pass.

use candid::types::value::{IDLArgs, IDLValue};
use candid::types::Label;
use fusion_preflight::{
    evaluate, ExpectedConfig, ExternalFacts, PreflightObserved, Report, Status,
};

/// Decode what `dfx canister call <id> get_preflight_observed --query` printed: Candid text,
/// either `(variant { Ok = record {...} })` or the bare record.
pub fn observed_from_candid_text(text: &str) -> Result<PreflightObserved, String> {
    let args = candid_parser::parse_idl_args(text.trim())
        .map_err(|e| format!("observed: not Candid text: {e}"))?;
    let [value] = args.args.as_slice() else {
        return Err(format!(
            "observed: expected one value, got {}",
            args.args.len()
        ));
    };
    let inner = match value {
        IDLValue::Variant(v) => {
            let label = match &v.0.id {
                Label::Named(n) => n.clone(),
                other => other.to_string(),
            };
            match label.as_str() {
                "Ok" => v.0.val.clone(),
                "Err" => return Err(format!("the canister refused the call: {}", v.0.val)),
                other => return Err(format!("observed: unexpected variant {other}")),
            }
        }
        other => other.clone(),
    };
    let bytes = IDLArgs::new(&[inner])
        .to_bytes()
        .map_err(|e| format!("observed: cannot encode: {e}"))?;
    candid::decode_one::<PreflightObserved>(&bytes)
        .map_err(|e| format!("observed: does not match PreflightObserved: {e}"))
}

pub fn expected_from_json(json: &str) -> Result<ExpectedConfig, String> {
    serde_json::from_str(json).map_err(|e| format!("expected: {e}"))
}

pub fn external_from_json(json: &str) -> Result<ExternalFacts, String> {
    serde_json::from_str(json).map_err(|e| format!("external: {e}"))
}

/// Human report: one line per check, then the verdict.
pub fn render(report: &Report) -> String {
    let mut out = String::new();
    for c in &report.checks {
        let tag = if c.status == Status::Pass {
            "PASS"
        } else {
            "FAIL"
        };
        out.push_str(&format!("{tag}  {:<26}", c.id.as_str()));
        if c.status == Status::Fail {
            out.push_str(&format!(
                " expected: {} | observed: {}",
                c.expected, c.observed
            ));
        }
        out.push('\n');
    }
    let failed = report.failed().len();
    if failed == 0 {
        out.push_str(&format!(
            "\nGO: all {} checks passed. This is a read-only check; it is not an approval to go live.\n",
            report.checks.len()
        ));
    } else {
        out.push_str(&format!(
            "\nNO-GO: {failed} of {} checks failed.\n",
            report.checks.len()
        ));
    }
    out
}

pub fn render_json(report: &Report) -> String {
    let checks: Vec<serde_json::Value> = report
        .checks
        .iter()
        .map(|c| serde_json::json!({"id": c.id.as_str(), "status": if c.status == Status::Pass {"pass"} else {"fail"}, "expected": c.expected, "observed": c.observed}))
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({"ok": report.ok(), "checks": checks}))
        .expect("json")
}

pub struct Args {
    pub expected: String,
    pub observed: String,
    pub external: String,
    pub json: bool,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let (mut expected, mut observed, mut external, mut json) = (None, None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--expected" => expected = it.next().cloned(),
            "--observed" => observed = it.next().cloned(),
            "--external" => external = it.next().cloned(),
            "--json" => json = true,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Args {
        expected: expected.ok_or("missing --expected <plan.json>")?,
        observed: observed.ok_or("missing --observed <file | ->")?,
        external: external.ok_or("missing --external <external.json>")?,
        json,
    })
}

/// Run with the three inputs already read. Returns (exit code, text for stdout).
pub fn run_with(
    expected_json: &str,
    observed_text: &str,
    external_json: &str,
    json: bool,
) -> (i32, String) {
    let parsed = (|| {
        Ok::<_, String>((
            expected_from_json(expected_json)?,
            observed_from_candid_text(observed_text)?,
            external_from_json(external_json)?,
        ))
    })();
    match parsed {
        Err(e) => (2, format!("BAD INPUT: {e}\n")),
        Ok((e, o, x)) => {
            let report = evaluate(&e, &o, &x);
            let text = if json {
                render_json(&report) + "\n"
            } else {
                render(&report)
            };
            (if report.ok() { 0 } else { 1 }, text)
        }
    }
}

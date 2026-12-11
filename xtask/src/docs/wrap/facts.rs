// SPDX-License-Identifier: AGPL-3.0-only
//! The run facts band: chips for the last proof run on the landing page and the report, every
//! one read from `reports/results.json`, so nothing in the band is typed by hand.

use serde_json::{Map, Value};

use super::error::WrapError;
use super::html_text::escaped;

/// How much of the run's ISO 8601 time is its date.
const DATE_LENGTH: usize = 10;
const NOT_SHOWABLE: &str = "a layer has a value that is neither text nor a whole number";

type Object = Map<String, Value>;

/// The chips for the run in `json`, the text of `reports/results.json`, as list items.
pub(super) fn chips(json: &str) -> Result<String, WrapError> {
    let results: Value = serde_json::from_str(json)?;
    let results = results.as_object().ok_or(WrapError::Facts("it is not a JSON object"))?;
    let chips = run_facts(results)?;
    Ok(chips.iter().map(|chip| format!(r#"<li class="k-chip">{}</li>"#, escaped(chip))).collect())
}

/// The band for a page whose links start with `root`, around `chips`.
pub(super) fn ticker(chips: &str, root: &str) -> String {
    [
        r#"<section class="k-ticker" aria-label="Last proof run"><div class="k-ticker-inner">"#,
        &format!(
            r#"<a class="k-ticker-title" href="{root}report/run-report.html">Last proof run</a>"#
        ),
        &format!("<ul class=\"k-ticker-chips\">{chips}</ul></div></section>\n"),
    ]
    .concat()
}

/// The facts of the run: how many theorems, one fact per layer, and the date if there is one.
fn run_facts(results: &Object) -> Result<Vec<String>, WrapError> {
    let theorems = list(results, "theorems", "`theorems` is not a list")?;
    let mut facts = vec![format!("{} theorems", theorems.len())];
    for layer in list(results, "layers", "`layers` is not a list")? {
        let layer = layer.as_object().ok_or(WrapError::Facts("a layer is not a JSON object"))?;
        facts.push(layer_fact(layer)?);
    }
    let date = run_date(results)?;
    if !date.is_empty() {
        facts.push(format!("run {date}"));
    }
    Ok(facts)
}

/// The list under `key`, empty if there is none.
fn list<'a>(
    results: &'a Object,
    key: &str,
    problem: &'static str,
) -> Result<&'a [Value], WrapError> {
    match results.get(key) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(WrapError::Facts(problem)),
    }
}

/// The day of the run, `YYYY-MM-DD`, or nothing if the results do not say.
fn run_date(results: &Object) -> Result<String, WrapError> {
    let run = match results.get("run") {
        None => return Ok(String::new()),
        Some(run) => run.as_object().ok_or(WrapError::Facts("`run` is not a JSON object"))?,
    };
    match truthy(run.get("date")) {
        None => Ok(String::new()),
        Some(Value::String(date)) => Ok(date.chars().take(DATE_LENGTH).collect()),
        Some(_) => Err(WrapError::Facts("the run's `date` is not text")),
    }
}

/// One fact per layer; a failure always shows, even when some checks passed.
fn layer_fact(layer: &Object) -> Result<String, WrapError> {
    let (name, status) = (shown(layer.get("layer"))?, shown(layer.get("status"))?);
    let mut fact = if let Some(verified) = layer.get("verified") {
        let mut fact = format!("{} verified", shown(Some(verified))?);
        if let Some(errors) = truthy(layer.get("errors")) {
            fact.push_str(&format!(", {} errors", shown(Some(errors))?));
        }
        fact.push_str(&format!(" ({name})"));
        fact
    } else if let Some(passed) = layer.get("passed") {
        let mut fact = format!("{} {} passed", shown(Some(passed))?, name.to_lowercase());
        if let Some(failed) = truthy(layer.get("failed")) {
            fact.push_str(&format!(", {} failed", shown(Some(failed))?));
        }
        fact
    } else {
        return Ok(format!("{name}: {status}"));
    };
    if status == "failed" && !fact.contains("failed") && !fact.contains("errors") {
        fact.push_str(": failed");
    }
    Ok(fact)
}

/// `value` as it reads in a fact: text as it is, a whole number in digits, nothing for none.
fn shown(value: Option<&Value>) -> Result<String, WrapError> {
    match value {
        None => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        Some(_) => Err(WrapError::Facts(NOT_SHOWABLE)),
    }
}

/// `value`, unless it is missing, null, false, zero or empty.
fn truthy(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| match value {
        Value::Null => false,
        Value::Bool(is_true) => *is_true,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(layer: &str) -> String {
        let layer: Value = serde_json::from_str(layer).unwrap();
        layer_fact(layer.as_object().unwrap()).unwrap()
    }

    #[test]
    fn a_verifier_layer_counts_what_it_verified() {
        let layer = r#"{"layer": "Verus", "status": "passed", "verified": 51, "errors": 0}"#;
        assert_eq!(fact(layer), "51 verified (Verus)");
        let layer = r#"{"layer": "Verus", "status": "failed", "verified": 49, "errors": 2}"#;
        assert_eq!(fact(layer), "49 verified, 2 errors (Verus)");
    }

    #[test]
    fn a_test_layer_counts_what_passed_under_its_name_in_lower_case() {
        let layer = r#"{"layer": "Unit tests", "status": "passed", "passed": 18, "failed": 0}"#;
        assert_eq!(fact(layer), "18 unit tests passed");
        let layer = r#"{"layer": "Unit tests", "status": "failed", "passed": 17, "failed": 1}"#;
        assert_eq!(fact(layer), "17 unit tests passed, 1 failed");
    }

    #[test]
    fn a_layer_without_counts_shows_its_status() {
        assert_eq!(fact(r#"{"layer": "Kani", "status": "not run yet"}"#), "Kani: not run yet");
        assert_eq!(fact("{}"), ": ");
    }

    #[test]
    fn a_failure_shows_even_when_the_counts_do_not_say_so() {
        let layer = r#"{"layer": "Verus", "status": "failed", "verified": 3}"#;
        assert_eq!(fact(layer), "3 verified (Verus): failed");
        let layer = r#"{"layer": "proptest", "status": "failed", "passed": "4"}"#;
        assert_eq!(fact(layer), "4 proptest passed: failed");
    }

    #[test]
    fn the_chips_are_the_theorems_the_layers_and_the_day_of_the_run() {
        let json = r#"{"run": {"date": "2026-12-09T18:09:05Z"},
            "layers": [{"layer": "Lean <model>", "status": "passed"}],
            "theorems": [{}, {}]}"#;
        assert_eq!(
            chips(json).unwrap(),
            concat!(
                r#"<li class="k-chip">2 theorems</li>"#,
                r#"<li class="k-chip">Lean &lt;model&gt;: passed</li>"#,
                r#"<li class="k-chip">run 2026-12-09</li>"#,
            )
        );
    }

    #[test]
    fn results_with_nothing_in_them_still_count_the_theorems() {
        assert_eq!(chips("{}").unwrap(), r#"<li class="k-chip">0 theorems</li>"#);
        assert_eq!(
            chips(r#"{"run": {"date": null}}"#).unwrap(),
            r#"<li class="k-chip">0 theorems</li>"#
        );
    }

    #[test]
    fn results_of_another_shape_are_refused() {
        for json in ["[]", r#"{"layers": {}}"#, r#"{"layers": [1]}"#, r#"{"run": {"date": 5}}"#] {
            assert!(matches!(chips(json), Err(WrapError::Facts(_))), "{json}");
        }
        assert!(matches!(chips("{"), Err(WrapError::Json(_))));
        let layer = r#"{"layers": [{"layer": "Verus", "verified": 1.5}]}"#;
        assert!(matches!(chips(layer), Err(WrapError::Facts(_))));
    }

    #[test]
    fn the_band_links_to_the_report_from_the_page() {
        let band = ticker("<li>x</li>", "../");
        assert!(band.contains(r#"href="../report/run-report.html">Last proof run</a>"#));
        assert!(band.ends_with("<ul class=\"k-ticker-chips\"><li>x</li></ul></div></section>\n"));
    }
}

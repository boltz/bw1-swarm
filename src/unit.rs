//! Builds a job for a whole unit from the progress report: every function not yet matched.

use crate::job::{DifferenceClass, Job};
use serde_json::Value;

pub const REPORT_PATH: &str = "build/BW1W120/report.json";
pub const DEFAULT_BUDGET: u32 = 2000;
const MATCHED_PERCENT: f64 = 100.0;
const MAX_ID_LENGTH: usize = 64;
const UNNAMED_PREFIX: &str = "fn_";
const PADDING_PREFIX: &str = "gap_";

#[derive(Debug, PartialEq)]
pub struct UnitFunctions {
    /// Mangled names of the functions the report scores below 100, in report order.
    pub unmatched: Vec<String>,
    pub total: usize,
    /// Names the sweep tools cannot judge because another function's name contains them.
    pub ambiguous: Vec<String>,
    /// Unmatched functions the splitter has not named yet. A variant cannot produce their symbol.
    pub unnamed: usize,
}

fn normal(path: &str) -> String {
    path.replace('\\', "/")
}

/// The functions of the unit built from `source`, as `objdiff-cli report generate` lists them.
pub fn unit_functions(report: &str, source: &str) -> Result<UnitFunctions, String> {
    let report: Value = serde_json::from_str(report).map_err(|e| format!("the report is not JSON: {e}"))?;
    let units = report.get("units").and_then(Value::as_array).ok_or("the report has no units")?;
    let wanted = normal(source);
    let unit = units
        .iter()
        .find(|unit| unit.pointer("/metadata/source_path").and_then(Value::as_str).is_some_and(|path| normal(path) == wanted))
        .ok_or(format!("no unit in the report is built from {source}"))?;
    let mut functions = unit.get("functions").and_then(Value::as_array).cloned().unwrap_or_default();
    functions.retain(|function| !function.get("name").and_then(Value::as_str).is_some_and(|name| name.starts_with(PADDING_PREFIX)));
    let names: Vec<&str> = functions.iter().filter_map(|function| function.get("name").and_then(Value::as_str)).collect();
    let mut found = UnitFunctions { unmatched: Vec::new(), total: functions.len(), ambiguous: Vec::new(), unnamed: 0 };
    for function in &functions {
        let Some(name) = function.get("name").and_then(Value::as_str) else { continue };
        let percent = function.get("fuzzy_match_percent").and_then(Value::as_f64).unwrap_or(0.0);
        if percent >= MATCHED_PERCENT {
            continue;
        }
        if name.starts_with(UNNAMED_PREFIX) {
            found.unnamed += 1;
        } else if names.iter().filter(|other| other.contains(name)).count() > 1 {
            found.ambiguous.push(name.to_string());
        } else if !found.unmatched.iter().any(|known| known == name) {
            found.unmatched.push(name.to_string());
        }
    }
    Ok(found)
}

/// `src/Black/RoutePlan.cpp` gives `routeplan`.
pub fn default_id(source: &str) -> String {
    let file = normal(source);
    let stem = file.rsplit('/').next().unwrap_or("").rsplit_once('.').map_or("", |(stem, _)| stem);
    let slug: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    slug.trim_matches('-').chars().take(MAX_ID_LENGTH).collect()
}

pub fn unit_job(id: &str, source: &str, base_commit: &str, class: DifferenceClass, budget: u32, functions: Vec<String>) -> Job {
    Job { id: id.to_string(), source: normal(source), functions, base_commit: base_commit.trim().to_string(), class, budget, sweeps: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::check_job;

    const REPORT: &str = r#"{"units": [
        {"name": "runblack/Black/Tree", "metadata": {"source_path": "src/Black/Tree.cpp"}, "functions": [
            {"name": "?Draw@Tree@@UAEXXZ", "size": "120", "fuzzy_match_percent": 97.5},
            {"name": "?Grow@Tree@@QAEXXZ", "size": "40", "fuzzy_match_percent": 100.0},
            {"name": "?Fall@Tree@@QAEXXZ", "size": "64"},
            {"name": "?Fall@Tree@@QAEXXZ$again", "size": "8", "fuzzy_match_percent": 12.0},
            {"name": "fn_008A7B00", "size": "8", "fuzzy_match_percent": 0.0},
            {"name": "gap_00_008A7B0B_text", "size": "5"}]},
        {"name": "runblack/Black/Rock", "metadata": {"source_path": "src/Black/Rock.cpp"}, "functions": [
            {"name": "?Roll@Rock@@QAEXXZ", "size": "16", "fuzzy_match_percent": 50.0}]}]}"#;

    #[test]
    fn a_unit_job_holds_every_function_the_report_scores_below_100() {
        let found = unit_functions(REPORT, "src\\Black\\Tree.cpp").unwrap();
        assert_eq!(found.unmatched, ["?Draw@Tree@@UAEXXZ", "?Fall@Tree@@QAEXXZ$again"]);
        assert_eq!(found.ambiguous, ["?Fall@Tree@@QAEXXZ"]);
        assert_eq!((found.total, found.unnamed), (5, 1));
        let job = unit_job(&default_id("src/Black/Tree.cpp"), "src/Black/Tree.cpp", &"a".repeat(40), DifferenceClass::Unclassified, DEFAULT_BUDGET, found.unmatched);
        assert_eq!(job.id, "tree");
        assert_eq!(check_job(&job), Vec::<String>::new());
    }

    #[test]
    fn a_source_the_report_does_not_build_is_refused() {
        assert!(unit_functions(REPORT, "src/Black/Cloud.cpp").is_err());
        assert!(unit_functions("{}", "src/Black/Tree.cpp").is_err());
        assert_eq!(default_id("src/Lionhead/LHLib/ver5.0/LH_Heap 2.cpp"), "lh-heap-2");
    }
}

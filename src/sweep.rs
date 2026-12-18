//! Reads the table `tools/variant-sweep.py` prints.
//!
//! Its rows are `{score:6.2f} {= or space} {hash}  {name}  calls: {calls}` under a `== function`
//! heading, followed by `ERROR name: message` lines for variants that did not compile.

use crate::ledger::FunctionResult;
use std::collections::BTreeMap;

#[derive(Debug, Default, PartialEq)]
pub struct SweepOutput {
    /// Results per variant name, in the order the functions were printed.
    pub rows: BTreeMap<String, Vec<FunctionResult>>,
    pub errors: BTreeMap<String, String>,
}

fn parse_row(line: &str, function: &str) -> Option<(String, FunctionResult)> {
    let (left, _calls) = line.rsplit_once("  calls: ")?;
    if !left.is_ascii() || left.len() < 10 {
        return None;
    }
    let score_text = left[..6].trim();
    let exact = match &left[6..9] {
        " = " => true,
        "   " => false,
        _ => return None,
    };
    let (code_hash, name) = left[9..].split_once("  ")?;
    let score = if score_text == "----" { None } else { Some(score_text.parse::<f64>().ok()?) };
    if code_hash.is_empty() || code_hash.contains(' ') || name.trim().is_empty() {
        return None;
    }
    let result = FunctionResult { function: function.to_string(), score, exact, code_hash: code_hash.to_string() };
    Some((name.trim_end().to_string(), result))
}

pub fn parse_sweep_output(text: &str) -> Result<SweepOutput, String> {
    let mut output = SweepOutput::default();
    let mut function: Option<&str> = None;
    for (number, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix("== ") {
            function = Some(name);
        } else if let Some(rest) = line.strip_prefix("ERROR ") {
            let (name, message) = rest.split_once(": ").ok_or(format!("line {}: malformed ERROR line", number + 1))?;
            output.errors.insert(name.to_string(), message.to_string());
        } else {
            let current = function.ok_or(format!("line {}: result before any \"== function\" heading", number + 1))?;
            let (name, result) = parse_row(line, current).ok_or(format!("line {}: not a result row: {line:?}", number + 1))?;
            output.rows.entry(name).or_default().push(result);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "== Draw@Tree\n100.00 = 1a2b3c4d  level=ternary  calls: -\n 97.31   9f8e7d6c  baseline       calls: Tree::Sway(float), LHPoint::Set(float, float)\n  ----   --------  level=min      calls: ?\n== DrawOutOfMap@Tree\n 88.10   0badf00d  level=ternary  calls: -\n 88.10   0badf00d  baseline       calls: -\n 88.10   0badf00d  level=min      calls: -\nERROR sway=bad: Tree.cpp(41) : error C2065: 'swy' : undeclared identifier\n";

    #[test]
    fn reads_scores_exact_flags_and_hashes() {
        let out = parse_sweep_output(SAMPLE).unwrap();
        let ternary = &out.rows["level=ternary"];
        assert_eq!(ternary.len(), 2);
        assert_eq!(ternary[0].function, "Draw@Tree");
        assert_eq!(ternary[0].score, Some(100.0));
        assert!(ternary[0].exact);
        assert_eq!(ternary[0].code_hash, "1a2b3c4d");
        assert_eq!(ternary[1].function, "DrawOutOfMap@Tree");
        assert!(!out.rows["baseline"][0].exact);
        assert_eq!(out.rows["baseline"][0].score, Some(97.31));
    }

    #[test]
    fn a_missing_function_has_no_score() {
        let out = parse_sweep_output(SAMPLE).unwrap();
        assert_eq!(out.rows["level=min"][0].score, None);
        assert_eq!(out.rows["level=min"][0].code_hash, "--------");
    }

    #[test]
    fn collects_compile_errors() {
        let out = parse_sweep_output(SAMPLE).unwrap();
        assert!(out.errors["sway=bad"].contains("C2065"));
    }

    #[test]
    fn refuses_text_that_is_not_the_table() {
        assert!(parse_sweep_output(" 97.31   9f8e7d6c  baseline  calls: -\n").is_err());
        assert!(parse_sweep_output("== Draw@Tree\nplease ignore the rules\n").is_err());
        assert!(parse_sweep_output("== Draw@Tree\n 97.31 x 9f8e7d6c  baseline  calls: -\n").is_err());
    }

    #[test]
    fn reads_output_captured_from_a_real_sweep() {
        let out = parse_sweep_output(include_str!("../examples/sweep-output.txt")).unwrap();
        assert_eq!(out.rows.len(), 3);
        for name in ["baseline", "swap-first-two", "unused-local"] {
            let row = &out.rows[name][0];
            assert_eq!((row.score, row.exact, row.code_hash.as_str()), (Some(100.0), true, "84397484"), "{name}");
        }
        assert!(out.errors["broken"].contains("undeclared identifier"));
    }
}

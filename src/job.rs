//! A job: one unit and its functions, put up for contributors to work on.

use serde::{Deserialize, Serialize};

/// The classes of difference AGENTS.md tells a contributor to tell apart before experimenting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceClass {
    InlineBudget,
    X87OperandOrder,
    Scheduling,
    SymbolNumbering,
    SourceDifference,
    Unclassified,
}

/// A sweep whose variants can be counted, such as 0 to 130 unused locals before one line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumerableSweep {
    pub name: String,
    pub first: u32,
    pub last: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    /// Source file of the unit, as the sweep tools take it with `--source`.
    pub source: String,
    /// Substrings of the mangled or demangled names to judge, as the sweep tools take them with `-f`.
    pub functions: Vec<String>,
    /// The commit every variant applies to.
    pub base_commit: String,
    pub class: DifferenceClass,
    /// The most variants this job may spend.
    pub budget: u32,
    #[serde(default)]
    pub sweeps: Vec<EnumerableSweep>,
}

pub fn parse_job(json: &str) -> Result<Job, String> {
    serde_json::from_str(json).map_err(|e| format!("job file is not valid: {e}"))
}

fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A job file names code by path and symbol only. It never carries bytes of the original game.
pub fn check_job(job: &Job) -> Vec<String> {
    let mut problems = Vec::new();
    if !is_slug(&job.id) {
        problems.push("id must be 1 to 64 lower-case letters, digits or hyphens".to_string());
    }
    let source = job.source.replace('\\', "/");
    let plain = source.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'));
    if !plain || !source.starts_with("src/") || source.contains("..") || !(source.ends_with(".cpp") || source.ends_with(".c")) {
        problems.push(format!("source must be a .cpp or .c file under src/: {:?}", job.source));
    }
    if job.functions.is_empty() {
        problems.push("at least one function is needed".to_string());
    }
    for function in &job.functions {
        let printable = function.bytes().all(|b| (0x21..=0x7e).contains(&b) || b == b' ');
        if function.is_empty() || function.len() > 200 || !printable {
            problems.push(format!("function must be 1 to 200 printable characters: {function:?}"));
        }
    }
    let is_commit = job.base_commit.len() == 40 && job.base_commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !is_commit {
        problems.push("base_commit must be a full 40-character commit id".to_string());
    }
    if job.budget == 0 {
        problems.push("budget must be at least 1".to_string());
    }
    if job.class == DifferenceClass::X87OperandOrder {
        problems.push(
            "an x87 operand-order tie-break is not swept: AGENTS.md says to stop and ask about a fake match".to_string(),
        );
    }
    let mut names = std::collections::HashSet::new();
    for sweep in &job.sweeps {
        if !is_slug(&sweep.name) {
            problems.push(format!("sweep name must be lower-case letters, digits or hyphens: {:?}", sweep.name));
        }
        if sweep.first > sweep.last {
            problems.push(format!("sweep {:?} has first after last", sweep.name));
        }
        if !names.insert(&sweep.name) {
            problems.push(format!("sweep name is used twice: {:?}", sweep.name));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> Job {
        parse_job(include_str!("../examples/job.json")).unwrap()
    }

    #[test]
    fn the_example_job_is_valid() {
        assert_eq!(check_job(&job()), Vec::<String>::new());
    }

    #[test]
    fn rejects_bad_fields() {
        let mut bad = job();
        bad.id = "Tree Draw".into();
        bad.source = "tools/x.py".into();
        bad.functions.clear();
        bad.base_commit = "e5cf0e2ef".into();
        bad.budget = 0;
        assert_eq!(check_job(&bad).len(), 5);
    }

    #[test]
    fn refuses_to_sweep_a_known_tie_break() {
        let mut tie = job();
        tie.class = DifferenceClass::X87OperandOrder;
        assert_eq!(check_job(&tie).len(), 1);
    }

    #[test]
    fn unknown_fields_are_refused() {
        let json = include_str!("../examples/job.json").replacen('{', "{\"target_asm\": \"8b 44 24 04\",", 1);
        assert!(parse_job(&json).is_err());
    }
}

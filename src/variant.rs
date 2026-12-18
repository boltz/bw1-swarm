//! Variants in the JSON format `tools/variant-sweep.py` and `tools/tiebreak-probe.py` read.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// The longest name the sweep tools print without cutting it.
pub const MAX_NAME_LEN: usize = 70;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub file: String,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    pub name: String,
    pub edits: Vec<Edit>,
}

pub fn parse_variants(json: &str) -> Result<Vec<Variant>, String> {
    serde_json::from_str(json).map_err(|e| format!("variants file is not a list of {{name, edits}}: {e}"))
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Identifies what a variant changes, whatever it is called. Edits apply in order, so order counts.
pub fn edit_hash(edits: &[Edit]) -> String {
    let mut hasher = Sha256::new();
    for edit in edits {
        for part in [normalize_path(&edit.file), normalize_text(&edit.old), normalize_text(&edit.new)] {
            hasher.update((part.len() as u64).to_le_bytes());
            hasher.update(part.as_bytes());
        }
    }
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The sweep tools report results by name, so names must survive their output format.
pub fn check_names(variants: &[Variant]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    for variant in variants {
        let name = &variant.name;
        if name.is_empty() || name.len() > MAX_NAME_LEN {
            problems.push(format!("variant name must be 1 to {MAX_NAME_LEN} characters: {name:?}"));
        }
        if !name.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            problems.push(format!("variant name must be printable ASCII: {name:?}"));
        }
        if name.contains("  ") || name.starts_with(' ') || name.ends_with(' ') {
            problems.push(format!("variant name must not have leading, trailing or double spaces: {name:?}"));
        }
        if name.starts_with("baseline") {
            problems.push(format!("variant name must not start with \"baseline\": {name:?}"));
        }
        if !seen.insert(name.as_str()) {
            problems.push(format!("variant name is used twice: {name:?}"));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(file: &str, old: &str, new: &str) -> Edit {
        Edit { file: file.into(), old: old.into(), new: new.into() }
    }

    #[test]
    fn parses_the_sweep_tool_format() {
        let json = r#"[{"name": "ternary", "edits": [{"file": "src/Black/Tree.cpp", "old": "a", "new": "b"}]}]"#;
        let variants = parse_variants(json).unwrap();
        assert_eq!(variants[0].name, "ternary");
        assert_eq!(variants[0].edits[0].file, "src/Black/Tree.cpp");
    }

    #[test]
    fn rejects_unknown_fields() {
        let json = r#"[{"name": "x", "edits": [], "note": "read this"}]"#;
        assert!(parse_variants(json).is_err());
    }

    #[test]
    fn hash_ignores_line_endings_and_slashes_but_not_order() {
        let a = [edit("src/Black/Tree.cpp", "x\r\ny", "z"), edit("include/A.h", "1", "2")];
        let b = [edit("src\\Black\\Tree.cpp", "x\ny", "z"), edit("include/A.h", "1", "2")];
        let swapped = [b[1].clone(), b[0].clone()];
        assert_eq!(edit_hash(&a), edit_hash(&b));
        assert_ne!(edit_hash(&a), edit_hash(&swapped));
    }

    #[test]
    fn hash_keeps_field_boundaries() {
        let a = [edit("f", "ab", "c")];
        let b = [edit("f", "a", "bc")];
        assert_ne!(edit_hash(&a), edit_hash(&b));
    }

    #[test]
    fn name_rules() {
        let ok = Variant { name: "level=ternary sway=if".into(), edits: vec![] };
        assert!(check_names(std::slice::from_ref(&ok)).is_empty());
        let bad = ["", "baseline 2", "two  spaces", " lead", "caf\u{e9}"];
        for name in bad {
            assert!(!check_names(&[Variant { name: name.into(), edits: vec![] }]).is_empty(), "{name:?}");
        }
        assert!(!check_names(&[ok.clone(), ok]).is_empty());
    }
}

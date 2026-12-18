//! The tidy pass: proves that a cleanup of a verified match changes no compiled bytes.
//!
//! A match found by brute force often needs names, constants and formatting put right before
//! it can be reviewed. The cleanup is applied on top of the match in a private copy of the
//! source, and `tools/codegen-check.py` compares every object that could see the change, in the
//! same sealed container the verifier uses.

use crate::variant::Edit;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const SNAPSHOT_NAME: &str = "swarm-tidy";
pub const CHECK_WORK_DIR: &str = "build/codegen-check";
pub const DEFAULT_MAX_OBJECTS: usize = 300;
/// The wrapper that runs the checkout's codegen-check.py over every compile rule.
pub const CHECK_SCRIPT: &str = include_str!("../verifier/codegen-check-all.py");
pub const CHECK_SCRIPT_NAME: &str = "codegen-check-all.py";
pub const PCH_HEADER_SUFFIX: &str = "PCH.h";
pub const SOURCE_DIRS: [&str; 2] = ["src", "include"];
const IDENTICAL: &str = "identical";

/// The files an `#include` line of `text` names.
pub fn includes(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.trim_start().strip_prefix('#'))
        .filter_map(|rest| rest.trim_start().strip_prefix("include"))
        .filter_map(|rest| {
            let rest = rest.trim_start();
            let close = match rest.bytes().next()? {
                b'"' => '"',
                b'<' => '>',
                _ => return None,
            };
            rest[1..].split_once(close).map(|(name, _)| name)
        })
        .collect()
}

fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn base_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Which files each file includes, resolved against the tree by path ending.
pub struct IncludeGraph {
    edges: HashMap<String, Vec<String>>,
}

impl IncludeGraph {
    /// `files` maps each path under `src/` and `include/` to its text.
    pub fn build(files: &BTreeMap<String, String>) -> Self {
        let mut by_name: HashMap<&str, Vec<&str>> = HashMap::new();
        for path in files.keys() {
            by_name.entry(base_name(path)).or_default().push(path);
        }
        let mut edges = HashMap::new();
        for (path, text) in files {
            let mut found = Vec::new();
            for name in includes(text) {
                let name = name.replace('\\', "/");
                let beside = format!("{}/{name}", directory(path));
                let candidates = by_name.get(base_name(&name)).map_or(&[][..], |list| &list[..]);
                if candidates.contains(&beside.as_str()) {
                    found.push(beside);
                } else {
                    let ending = format!("/{name}");
                    found.extend(candidates.iter().filter(|c| c.ends_with(&ending)).map(|c| c.to_string()));
                }
            }
            edges.insert(path.clone(), found);
        }
        IncludeGraph { edges }
    }

    /// Everything a file reads, itself included.
    pub fn closure(&self, start: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue = vec![start.to_string()];
        while let Some(path) = queue.pop() {
            if seen.insert(path.clone()) {
                queue.extend(self.edges.get(&path).into_iter().flatten().cloned());
            }
        }
        seen
    }

    /// The configured sources whose objects could change when `edited` files change: those that
    /// read an edited file, and every source beside or below a precompiled header that does.
    pub fn consumers(&self, configured: &[String], edited: &BTreeSet<String>) -> BTreeSet<String> {
        let reads_edited = |path: &str| self.closure(path).iter().any(|file| edited.contains(file));
        let pch_dirs: Vec<&str> = self
            .edges
            .keys()
            .filter(|path| path.ends_with(PCH_HEADER_SUFFIX) && reads_edited(path))
            .map(|path| directory(path))
            .collect();
        configured
            .iter()
            .filter(|source| {
                pch_dirs.iter().any(|dir| source.starts_with(&format!("{dir}/"))) || reads_edited(source)
            })
            .cloned()
            .collect()
    }
}

/// The source path of every unit in `objdiff.json`.
pub fn configured_sources(objdiff_json: &str) -> Result<Vec<String>, String> {
    let parsed: serde_json::Value = serde_json::from_str(objdiff_json).map_err(|e| format!("objdiff.json: {e}"))?;
    let units = parsed.get("units").and_then(|u| u.as_array()).ok_or("objdiff.json has no units")?;
    Ok(units
        .iter()
        .filter_map(|unit| unit.pointer("/metadata/source_path").and_then(|p| p.as_str()))
        .map(|path| path.replace('\\', "/"))
        .collect())
}

/// Applies edits to the tree in memory, first match each, and returns the files that changed.
pub fn apply(files: &mut BTreeMap<String, String>, edits: &[Edit]) -> Result<BTreeSet<String>, String> {
    let mut changed = BTreeSet::new();
    for edit in edits {
        let text = files.get_mut(&edit.file).ok_or(format!("{} is not in the source tree", edit.file))?;
        if !text.contains(&edit.old) {
            return Err(format!("an edit's old text is not in {}", edit.file));
        }
        *text = text.replacen(&edit.old, &edit.new, 1);
        changed.insert(edit.file.clone());
    }
    Ok(changed)
}

pub fn snapshot_command(sources: &BTreeSet<String>, timeout: u64) -> Vec<String> {
    let mut command = check_command("snapshot", timeout);
    for source in sources {
        command.extend(["--source".to_string(), source.clone()]);
    }
    command
}

pub fn compare_command(timeout: u64) -> Vec<String> {
    check_command("compare", timeout)
}

fn check_command(mode: &str, timeout: u64) -> Vec<String> {
    ["timeout", "-k", "5", &timeout.to_string(), "python3", &format!("{}/{CHECK_SCRIPT_NAME}", crate::verify::CONTAINER_INPUT_DIR), mode, SNAPSHOT_NAME]
        .iter()
        .map(|part| part.to_string())
        .collect()
}

#[derive(Debug, Default, PartialEq)]
pub struct Comparison {
    pub identical: usize,
    /// Sources whose object differs or did not compile.
    pub different: Vec<String>,
}

/// Reads what `codegen-check.py compare` printed: one `<source>  <result>` line per object.
pub fn parse_comparison(output: &str) -> Comparison {
    let mut comparison = Comparison::default();
    for line in output.lines().filter(|line| !line.starts_with(' ') && !line.trim().is_empty()) {
        match line.split_once(char::is_whitespace) {
            Some((_, result)) if result.trim() == IDENTICAL => comparison.identical += 1,
            Some((source, _)) => comparison.different.push(source.to_string()),
            None => comparison.different.push(line.to_string()),
        }
    }
    comparison
}

/// Whether the comparison proves the cleanup changed nothing: the tool said so, for every object.
pub fn proven(exit_code: Option<i32>, comparison: &Comparison, expected_objects: usize) -> bool {
    exit_code == Some(0) && comparison.different.is_empty() && comparison.identical == expected_objects && expected_objects > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> BTreeMap<String, String> {
        [
            ("src/Black/BlackPCH.h", "#include \"Abode.h\"\n#include <re_common.h>\n"),
            ("src/Black/Abode.h", "#include <Lionhead/LHLib/ver5.0/LHWin.h>\nclass Abode {};\n"),
            ("src/Black/Abode.cpp", "#include \"Abode.h\"\n"),
            ("src/Black/Tree.h", "class Tree {};\n"),
            ("src/Black/Tree.cpp", "  #  include \"Tree.h\"\n// #include \"Abode.h\" is not here\n"),
            ("src/Black/Villager.cpp", "#include <math.h>\n"),
            ("src/Lionhead/LHLib/ver5.0/LHWin.h", "#define NEW new\n"),
            ("src/Lionhead/LHLib/ver5.0/LHHeap2.cpp", "#include \"LHWin.h\"\n"),
            ("src/Lionhead/LHAudio/Tree.h", "class AudioTree {};\n"),
            ("include/re_common.h", "typedef int bool32_t;\n"),
        ]
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect()
    }

    fn sources(files: &BTreeMap<String, String>) -> Vec<String> {
        files.keys().filter(|path| path.ends_with(".cpp")).cloned().collect()
    }

    fn consumers(edited: &[&str]) -> Vec<String> {
        let files = tree();
        let edited: BTreeSet<String> = edited.iter().map(|path| path.to_string()).collect();
        IncludeGraph::build(&files).consumers(&sources(&files), &edited).into_iter().collect()
    }

    #[test]
    fn reads_include_lines() {
        assert_eq!(includes("#include \"a.h\"\n # include <b/c.h> // why\nint include;\n#define X\n"), ["a.h", "b/c.h"]);
    }

    #[test]
    fn a_source_edit_touches_one_object() {
        assert_eq!(consumers(&["src/Black/Tree.cpp"]), ["src/Black/Tree.cpp"]);
    }

    #[test]
    fn a_header_edit_reaches_every_source_that_reads_it() {
        assert_eq!(consumers(&["src/Black/Tree.h"]), ["src/Black/Tree.cpp"]);
        assert!(consumers(&["src/Lionhead/LHAudio/Tree.h"]).is_empty());
    }

    #[test]
    fn a_header_in_the_precompiled_header_reaches_the_whole_library() {
        let through_pch = ["src/Black/Abode.cpp", "src/Black/Tree.cpp", "src/Black/Villager.cpp"];
        assert_eq!(consumers(&["src/Black/Abode.h"]), through_pch);
        let mut all = through_pch.to_vec();
        all.push("src/Lionhead/LHLib/ver5.0/LHHeap2.cpp");
        assert_eq!(consumers(&["src/Lionhead/LHLib/ver5.0/LHWin.h"]), all);
        assert_eq!(consumers(&["include/re_common.h"]), through_pch);
    }

    #[test]
    fn applies_edits_and_names_the_changed_files() {
        let mut files = tree();
        let edit = Edit { file: "src/Black/Tree.h".into(), old: "Tree".into(), new: "Oak".into() };
        let changed = apply(&mut files, std::slice::from_ref(&edit)).unwrap();
        assert_eq!(files["src/Black/Tree.h"], "class Oak {};\n");
        assert_eq!(changed.into_iter().collect::<Vec<_>>(), ["src/Black/Tree.h"]);
        assert!(apply(&mut files, &[edit]).is_err());
        let outside = Edit { file: "tools/x.py".into(), old: "a".into(), new: "b".into() };
        assert!(apply(&mut files, &[outside]).is_err());
    }

    #[test]
    fn only_a_clean_complete_comparison_is_proof() {
        let good = "src/Black/Tree.cpp                                           identical\n\
                    src/Black/Abode.cpp                                          identical\n";
        let comparison = parse_comparison(good);
        assert_eq!(comparison, Comparison { identical: 2, different: vec![] });
        assert!(proven(Some(0), &comparison, 2));
        assert!(!proven(Some(0), &comparison, 3));
        assert!(!proven(Some(1), &comparison, 2));
        assert!(!proven(None, &comparison, 2));
        assert!(!proven(Some(0), &Comparison::default(), 0));
        let bad = "src/Black/Tree.cpp                                           DIFFERS\n  .text: size 0x40 -> 0x44\n\
                   src/Black/Abode.cpp                                          COMPILE FAILED\n  error C2065\n\
                   src/Black/Villager.cpp                                       identical\n";
        let comparison = parse_comparison(bad);
        assert_eq!(comparison.identical, 1);
        assert_eq!(comparison.different, ["src/Black/Tree.cpp", "src/Black/Abode.cpp"]);
        assert!(!proven(Some(1), &comparison, 3));
    }

    #[test]
    fn reads_the_configured_sources() {
        let json = r#"{"units":[{"name":"a","metadata":{"source_path":"src/Black/Tree.cpp"}},{"name":"b","metadata":{}}]}"#;
        assert_eq!(configured_sources(json).unwrap(), ["src/Black/Tree.cpp"]);
        assert!(configured_sources("{}").is_err());
    }
}

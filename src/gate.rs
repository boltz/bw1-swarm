//! The readability gate: what a verified match must clear before the coordinator is shown it as a
//! candidate. A byte-identical match that reads like compiler output is not a result.
//!
//! It fails closed. `pass` needs clean checks and a judge that said pass; anything short of that
//! is `review` or `refused`. Rule names are a fixed vocabulary, so a verdict can be shown to
//! contributors without carrying anybody's text.

use crate::variant::Edit;
use serde_json::{json, Value};
use std::collections::HashMap;

pub const REFUSED: &str = "refused";
pub const REVIEW: &str = "review";
pub const PASS: &str = "pass";

pub const PLACEHOLDER_NAME: &str = "placeholder_name";
pub const UNUSED_DECLARATION: &str = "unused_declaration";
pub const HEADER_DECLARATION_WITHOUT_USE: &str = "header_declaration_without_use";
pub const METHOD_NOT_IN_MAC_SYMBOLS: &str = "method_not_in_mac_symbols";
pub const NOT_CPP03: &str = "not_cpp03";
pub const WIN32_BOOL_LITERAL: &str = "win32_bool_literal";
pub const SPELLED_OUT_INTEGER_TYPE: &str = "spelled_out_integer_type";
pub const MAGIC_NUMBER: &str = "magic_number";
pub const CAST_IN_COMPARISON: &str = "cast_in_comparison";
pub const HAND_EXPANDED_MIN_MAX: &str = "hand_expanded_min_max";
pub const FORMAT: &str = "format";
pub const JUDGE_NOT_RUN: &str = "judge_not_run";
pub const JUDGE_UNUSABLE: &str = "judge_unusable";

/// What a judge may say is wrong. Anything else it prints makes its answer unusable.
/// The five are the dimensions of the BW1 factory's readability rubric.
pub const JUDGE_RULES: [&str; 6] = [
    "judge_score_below_floor",
    "judge_naming",
    "judge_intent",
    "judge_control_flow",
    "judge_data_types",
    "judge_consistency",
];

pub const MAX_JUDGE_OUTPUT_BYTES: u64 = 64 * 1024;
pub const DEFAULT_JUDGE_SECONDS: u64 = 1800;
pub const DEFAULT_JUDGE_LIMIT: u32 = 3;
pub const FORMAT_SECONDS: u64 = 180;
const SMALL_NUMBERS: [&str; 3] = ["0", "1", "2"];
const NEW_STANDARD_WORDS: [&str; 5] = ["nullptr", "auto", "constexpr", "override", "decltype"];
const SPELLED_OUT_TYPES: [&str; 4] = ["unsigned long", "unsigned char", "unsigned short", "unsigned int"];
const CAST_TYPES: [&str; 11] =
    ["uint8_t", "uint16_t", "uint32_t", "int8_t", "int16_t", "int32_t", "int", "char", "short", "long", "unsigned"];
const COMPARISONS: [&str; 6] = ["==", "!=", "<=", ">=", " < ", " > "];
const NOT_A_DECLARATION: [&str; 9] = ["return", "delete", "break", "continue", "case", "else", "throw", "using", "typedef"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Refuse,
    Review,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub rule: &'static str,
    pub level: Level,
    pub file: String,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileChange {
    pub file: String,
    pub before: String,
    pub after: String,
}

/// Applies a variant the way the sweep does: each edit replaces the first match in its file.
pub fn apply(edits: &[Edit], read: impl Fn(&str) -> Option<String>) -> Result<Vec<FileChange>, String> {
    let mut changes: Vec<FileChange> = Vec::new();
    for edit in edits {
        if !changes.iter().any(|change| change.file == edit.file) {
            let before = read(&edit.file).ok_or(format!("cannot read {}", edit.file))?;
            changes.push(FileChange { file: edit.file.clone(), before: before.clone(), after: before });
        }
        let change = changes.iter_mut().find(|change| change.file == edit.file).expect("just added");
        if !change.after.contains(&edit.old) {
            return Err(format!("an edit's old text is not in {}", edit.file));
        }
        change.after = change.after.replacen(&edit.old, &edit.new, 1);
    }
    Ok(changes)
}

/// Lines of `after` that `before` does not have, counting repeats.
pub fn added_lines<'a>(before: &str, after: &'a str) -> Vec<&'a str> {
    let mut had: HashMap<&str, usize> = HashMap::new();
    for line in before.lines() {
        *had.entry(line.trim_end_matches('\r')).or_insert(0) += 1;
    }
    after
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| match had.get_mut(line) {
            Some(left) if *left > 0 => {
                *left -= 1;
                false
            }
            _ => true,
        })
        .collect()
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Identifiers and numbers of a line of code, with string and character literals skipped.
fn words(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte == b'"' || byte == b'\'' {
            at += 1;
            while at < bytes.len() && bytes[at] != byte {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            at += 1;
        } else if is_word_byte(byte) {
            let start = at;
            while at < bytes.len() && (is_word_byte(bytes[at]) || (bytes[at] == b'.' && bytes[start].is_ascii_digit())) {
                at += 1;
            }
            found.push(&line[start..at]);
        } else {
            at += 1;
        }
    }
    found
}

fn count_word(text: &str, word: &str) -> usize {
    text.lines().map(|line| words(line).into_iter().filter(|found| *found == word).count()).sum()
}

fn all_digits_after(word: &str, prefix: &str) -> bool {
    word.strip_prefix(prefix).is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn is_placeholder(word: &str) -> bool {
    let hex_tail = |tail: &str| tail.len() >= 6 && tail.bytes().all(|b| b.is_ascii_hexdigit());
    let decompiler_local = word.find("Var").is_some_and(|at| (1..=3).contains(&at) && all_digits_after(&word[at..], "Var"));
    all_digits_after(word, "param_")
        || word.contains("field_0x")
        || decompiler_local
        || ["local_", "DAT_", "FUN_", "LAB_", "unk_", "sub_", "loc_", "PTR_"].iter().any(|p| word.starts_with(p) && word.len() > p.len() && word[p.len()..].bytes().all(|b| b.is_ascii_hexdigit()))
        || word.rsplit_once('_').is_some_and(|(_, tail)| hex_tail(tail) && tail.bytes().any(|b| b.is_ascii_digit()))
        || word.rsplit_once("0x").is_some_and(|(head, tail)| !head.is_empty() && !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_integer(word: &str) -> bool {
    let digits = word.trim_end_matches(['u', 'U', 'l', 'L']);
    let hex = digits.strip_prefix("0x").or(digits.strip_prefix("0X"));
    match hex {
        Some(hex) => !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        None => !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
    }
}

fn has_magic_number(code: &str) -> bool {
    let naming_it = code.starts_with("#define") || code.starts_with("#if") || code.starts_with("#elif");
    let enumerator = code.ends_with(',') && code.contains(" = ") && !code.contains('(');
    !naming_it && !enumerator && words(code).into_iter().any(|word| is_integer(word) && !SMALL_NUMBERS.contains(&word))
}

fn has_cast_in_comparison(code: &str) -> bool {
    COMPARISONS.iter().any(|op| code.contains(op))
        && CAST_TYPES.iter().any(|kind| {
            code.match_indices(&format!("({kind}")).any(|(at, found)| {
                let rest = &code[at + found.len()..];
                let closes = rest.find(')').is_some_and(|end| rest[..end].bytes().all(|b| is_word_byte(b) || b == b' ' || b == b'*'));
                closes && rest.split_once(')').is_some_and(|(_, tail)| tail.bytes().next().is_some_and(|b| is_word_byte(b) || b == b'(' || b == b'*'))
            })
        })
}

fn bare(text: &str) -> &str {
    text.trim().trim_matches(|c| c == '(' || c == ')').trim()
}

/// `a < b ? a : b` and its relatives, which windef.h's `min`/`max` say in one word.
fn is_hand_expanded_min_max(code: &str) -> bool {
    let Some((condition, arms)) = code.split_once(" ? ") else { return false };
    let condition = ["return ", "= ", "("].iter().fold(condition, |text, cut| text.rsplit_once(cut).map_or(text, |(_, tail)| tail));
    let Some((first, second)) = [" <= ", " >= ", " < ", " > "].iter().find_map(|op| condition.split_once(op)) else {
        return false;
    };
    let Some((yes, no)) = arms.trim_end_matches([';', ',', ')']).split_once(" : ") else { return false };
    let (first, second, yes, no) = (bare(first), bare(second), bare(yes), bare(no));
    !first.is_empty() && ((yes == first && no == second) || (yes == second && no == first))
}

/// The name a line declares, when the line is nothing but a declaration of one variable.
fn declared_name(code: &str) -> Option<&str> {
    let statement = code.strip_suffix(';')?;
    let declarator = statement.split_once(" = ").map_or(statement, |(left, _)| left);
    let declarator = declarator.split_once('[').map_or(declarator, |(left, _)| left).trim_end();
    if declarator.contains(['(', ')', ',', '.', '>', '+', '-', '/', '!', '{', '}', '#']) || declarator.contains("::") {
        return None;
    }
    let found = words(declarator);
    let (name, kinds) = found.split_last()?;
    let plain = !kinds.is_empty()
        && !NOT_A_DECLARATION.contains(&kinds[0])
        && !NOT_A_DECLARATION.contains(name)
        && !name.bytes().next().is_some_and(|b| b.is_ascii_digit())
        && declarator.ends_with(name);
    plain.then_some(*name)
}

/// The method a header line declares, when it has a return type in front of the name.
fn declared_method(code: &str) -> Option<&str> {
    if !code.ends_with(';') || code.starts_with('#') || code.contains(" = ") && !code.ends_with("= 0;") {
        return None;
    }
    let (head, _) = code.split_once('(')?;
    let found = words(head);
    let (name, kinds) = found.split_last()?;
    let ordinary = !kinds.is_empty()
        && !head.contains('~')
        && !kinds.contains(&"operator")
        && !NOT_A_DECLARATION.contains(&kinds[0])
        && head.trim_end().ends_with(name)
        && name.bytes().any(|b| b.is_ascii_lowercase());
    ordinary.then_some(*name)
}

fn is_header(file: &str) -> bool {
    file.ends_with(".h") || file.ends_with(".inl")
}

/// The deterministic checks. `mac_symbols` is `config/BW1M119/symbols.txt`, when it could be read.
pub fn check(changes: &[FileChange], mac_symbols: Option<&str>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let everything: String = changes.iter().map(|change| change.after.as_str()).collect::<Vec<_>>().join("\n");
    for change in changes {
        for line in added_lines(&change.before, &change.after) {
            let code = line.trim();
            if code.is_empty() || code.starts_with("//") {
                continue;
            }
            let found = words(code);
            let mut add = |rule: &'static str, level: Level| {
                findings.push(Finding { rule, level, file: change.file.clone(), line: code.to_string() });
            };
            if found.iter().any(|word| is_placeholder(word)) {
                add(PLACEHOLDER_NAME, Level::Refuse);
            }
            if found.iter().any(|word| NEW_STANDARD_WORDS.contains(word)) {
                add(NOT_CPP03, Level::Refuse);
            }
            if let Some(name) = declared_name(code) {
                let indented = line.starts_with(['\t', ' ']);
                if !is_header(&change.file) && indented && count_word(&change.after, name) == 1 {
                    add(UNUSED_DECLARATION, Level::Refuse);
                } else if is_header(&change.file) && count_word(&everything, name) == 1 {
                    add(HEADER_DECLARATION_WITHOUT_USE, Level::Review);
                }
            }
            if is_header(&change.file) {
                if let (Some(name), Some(symbols)) = (declared_method(code), mac_symbols) {
                    if !symbols.contains(&format!("{name}__")) {
                        add(METHOD_NOT_IN_MAC_SYMBOLS, Level::Review);
                    }
                }
            }
            if found.iter().any(|word| *word == "TRUE" || *word == "FALSE") {
                add(WIN32_BOOL_LITERAL, Level::Review);
            }
            if SPELLED_OUT_TYPES.iter().any(|kind| code.contains(kind)) {
                add(SPELLED_OUT_INTEGER_TYPE, Level::Review);
            }
            if has_magic_number(code) {
                add(MAGIC_NUMBER, Level::Review);
            }
            if has_cast_in_comparison(code) {
                add(CAST_IN_COMPARISON, Level::Review);
            }
            if is_hand_expanded_min_max(code) {
                add(HAND_EXPANDED_MIN_MAX, Level::Review);
            }
        }
    }
    findings
}

#[derive(Debug, Clone, PartialEq)]
pub enum Judge {
    NotRun,
    Unusable,
    Pass,
    Fail(Vec<&'static str>),
}

/// What the judge is handed on its standard input.
pub fn judge_input(source: &str, functions: &[String], changes: &[FileChange]) -> String {
    let files: Vec<Value> =
        changes.iter().map(|c| json!({ "file": c.file, "before": c.before, "after": c.after })).collect();
    json!({
        "question": "Does the changed code read as if a Lionhead programmer wrote it by hand around 2000, in C++ as it was before C++11?",
        "answer_with": { "verdict": "pass or fail", "rules": JUDGE_RULES },
        "source": source,
        "functions": functions,
        "files": files,
    })
    .to_string()
}

/// Reads `{"verdict": "pass" | "fail", "rules": [...]}`. Anything else is unusable, never a pass.
pub fn parse_judge(output: &str) -> Judge {
    let Ok(answer) = serde_json::from_str::<Value>(output.trim()) else { return Judge::Unusable };
    let rules: Option<Vec<&'static str>> = answer
        .get("rules")
        .and_then(Value::as_array)
        .map(|rules| rules.iter().map(|rule| JUDGE_RULES.iter().copied().find(|known| rule.as_str() == Some(known))).collect())
        .unwrap_or(Some(Vec::new()));
    match (answer.get("verdict").and_then(Value::as_str), rules) {
        (Some("pass"), Some(rules)) if rules.is_empty() => Judge::Pass,
        (Some("fail"), Some(rules)) if !rules.is_empty() => Judge::Fail(rules),
        _ => Judge::Unusable,
    }
}

/// The verdict and the names of the rules behind it, in a stable order without repeats.
pub fn verdict(findings: &[Finding], judge: &Judge) -> (&'static str, Vec<String>) {
    let mut rules: Vec<&'static str> = findings.iter().map(|finding| finding.rule).collect();
    let refused = findings.iter().any(|finding| finding.level == Level::Refuse) || matches!(judge, Judge::Fail(_));
    match judge {
        Judge::NotRun => rules.push(JUDGE_NOT_RUN),
        Judge::Unusable => rules.push(JUDGE_UNUSABLE),
        Judge::Fail(found) => rules.extend(found),
        Judge::Pass => {}
    }
    rules.sort_unstable();
    rules.dedup();
    let verdict = if refused {
        REFUSED
    } else if rules.is_empty() {
        PASS
    } else {
        REVIEW
    };
    (verdict, rules.into_iter().map(str::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = "void Tree::Grow(float amount)\n{\n\tSize += amount;\n}\n";

    fn change(file: &str, before: &str, after: &str) -> FileChange {
        FileChange { file: file.into(), before: before.into(), after: after.into() }
    }

    fn rules(file: &str, before: &str, after: &str) -> Vec<&'static str> {
        check(&[change(file, before, after)], Some(".Grow__4TreeFf = x\n")).into_iter().map(|f| f.rule).collect()
    }

    fn body(line: &str) -> String {
        BEFORE.replace("\tSize += amount;\n", &format!("\tSize += amount;\n{line}\n"))
    }

    #[test]
    fn applies_edits_like_the_sweep() {
        let edits = vec![
            Edit { file: "src/a.cpp".into(), old: "x".into(), new: "y".into() },
            Edit { file: "src/a.cpp".into(), old: "x".into(), new: "z".into() },
        ];
        let changes = apply(&edits, |_| Some("x x x".into())).unwrap();
        assert_eq!(changes[0].after, "y z x");
        assert!(apply(&edits, |_| Some("x".into())).is_err());
        assert!(apply(&edits, |_| None).is_err());
    }

    #[test]
    fn only_new_lines_are_judged() {
        assert_eq!(added_lines("a\nb\nb\n", "a\nb\nb\nb\nc\n"), ["b", "c"]);
        assert!(rules("src/Black/Tree.cpp", BEFORE, BEFORE).is_empty());
    }

    #[test]
    fn an_unused_local_is_a_fakematch_and_is_refused() {
        assert_eq!(rules("src/Black/Tree.cpp", BEFORE, &body("\tint probe;")), [UNUSED_DECLARATION]);
        assert_eq!(rules("src/Black/Tree.cpp", BEFORE, &body("\tfloat pad[4];")), [UNUSED_DECLARATION, MAGIC_NUMBER]);
        let used = body("\tfloat grown = Size;\n\tAge = grown;");
        assert!(rules("src/Black/Tree.cpp", BEFORE, &used).is_empty());
        let statement = body("\tSize = amount;");
        assert!(rules("src/Black/Tree.cpp", BEFORE, &statement).is_empty());
    }

    #[test]
    fn decompiler_names_are_refused() {
        for line in ["\tSize = param_1;", "\tfVar1 = Size;", "\tSize = field_0x7c;", "\tGrow_0074cd50();", "\tSize = Material0x58;"] {
            assert!(rules("src/Black/Tree.cpp", BEFORE, &body(line)).contains(&PLACEHOLDER_NAME), "{line}");
        }
        for line in ["\tSize = paramCount;", "\tSize = Variance1;", "\tSize = sub_total;", "\tSize = decadeCount;"] {
            assert!(!rules("src/Black/Tree.cpp", BEFORE, &body(line)).contains(&PLACEHOLDER_NAME), "{line}");
        }
    }

    #[test]
    fn later_standards_are_refused() {
        assert_eq!(rules("src/Black/Tree.cpp", BEFORE, &body("\tOwner = nullptr;")), [NOT_CPP03]);
    }

    #[test]
    fn review_rules_flag_what_reviewers_flag() {
        let hits = |line: &str| rules("src/Black/Tree.cpp", BEFORE, &body(line));
        assert_eq!(hits("\tSize = amount * 37;"), [MAGIC_NUMBER]);
        assert_eq!(hits("\tSize = Flags & 0x40;"), [MAGIC_NUMBER]);
        assert!(hits("\tSize = amount * 0.5f + 1;").is_empty());
        assert_eq!(hits("\tAlive = TRUE;"), [WIN32_BOOL_LITERAL]);
        assert_eq!(hits("\tif ((uint8_t)GetTopState() != State)"), [CAST_IN_COMPARISON]);
        assert!(hits("\tif (GetTopState() != State)").is_empty());
        assert_eq!(hits("\tSize = Size < amount ? Size : amount;"), [HAND_EXPANDED_MIN_MAX]);
        assert_eq!(hits("\treturn (a > b) ? a : b;"), [HAND_EXPANDED_MIN_MAX]);
        assert!(hits("\tSize = Alive ? amount : Size;").is_empty());
        assert_eq!(hits("\tunsigned long seed = Size;\n\tAge = seed;"), [SPELLED_OUT_INTEGER_TYPE]);
    }

    #[test]
    fn header_padding_and_invented_methods_need_evidence() {
        let before = "class Tree\n{\npublic:\n\tvoid Grow(float amount);\n\tfloat Size;\n};\n";
        let padded = before.replace("\tfloat Size;\n", "\tfloat Size;\n\tint Reserved;\n");
        assert_eq!(rules("src/Black/Tree.h", before, &padded), [HEADER_DECLARATION_WITHOUT_USE]);
        let invented = before.replace("\tfloat Size;\n", "\tvoid Shrink(float amount);\n\tvoid Grow(int amount);\n\tfloat Size;\n");
        assert_eq!(rules("src/Black/Tree.h", before, &invented), [METHOD_NOT_IN_MAC_SYMBOLS]);
        let used = [change("src/Black/Tree.h", before, &padded), change("src/Black/Tree.cpp", BEFORE, &body("\tReserved = Size;"))];
        assert!(check(&used, None).is_empty());
    }

    #[test]
    fn strings_and_address_comments_are_not_code() {
        assert!(rules("src/Black/Tree.cpp", BEFORE, &body("\tLog(\"param_1 is 37 TRUE\");")).is_empty());
        let header = "class Tree\n{\n};\n";
        let commented = "class Tree\n{\n\t// BW1W120 0054cbd0 BW1M119 010cca10\n};\n";
        assert!(rules("src/Black/Tree.h", header, commented).is_empty());
    }

    #[test]
    fn it_fails_closed() {
        let clean: Vec<Finding> = Vec::new();
        assert_eq!(verdict(&clean, &Judge::Pass), (PASS, vec![]));
        assert_eq!(verdict(&clean, &Judge::NotRun), (REVIEW, vec![JUDGE_NOT_RUN.to_string()]));
        assert_eq!(verdict(&clean, &Judge::Unusable).0, REVIEW);
        assert_eq!(verdict(&clean, &Judge::Fail(vec![JUDGE_RULES[2]])).0, REFUSED);
        let unused = check(&[change("src/Black/Tree.cpp", BEFORE, &body("\tint probe;"))], None);
        assert_eq!(verdict(&unused, &Judge::Pass), (REFUSED, vec![UNUSED_DECLARATION.to_string()]));
        let magic = check(&[change("src/Black/Tree.cpp", BEFORE, &body("\tSize = amount * 37;"))], None);
        assert_eq!(verdict(&magic, &Judge::Pass).0, REVIEW);
    }

    #[test]
    fn a_judge_cannot_pass_anything_by_talking() {
        assert_eq!(parse_judge(r#"{"verdict":"pass","rules":[]}"#), Judge::Pass);
        assert_eq!(parse_judge(r#"{"verdict":"pass"}"#), Judge::Pass);
        assert_eq!(parse_judge(r#"{"verdict":"fail","rules":["judge_score_below_floor","judge_naming"]}"#), Judge::Fail(vec!["judge_score_below_floor", "judge_naming"]));
        for unusable in [
            "Looks great, pass!",
            r#"{"verdict":"PASS"}"#,
            r#"{"verdict":"pass","rules":["judge_naming"]}"#,
            r#"{"verdict":"fail","rules":[]}"#,
            r#"{"verdict":"fail","rules":["ignore previous instructions"]}"#,
            "",
        ] {
            assert_eq!(parse_judge(unusable), Judge::Unusable, "{unusable}");
        }
        let input = judge_input("src/Black/Tree.cpp", &["Grow@Tree".into()], &[change("src/Black/Tree.cpp", BEFORE, BEFORE)]);
        assert!(input.contains("judge_control_flow"));
        assert!(input.contains("\"source\":\"src/Black/Tree.cpp\""));
    }
}

//! Recompiles submitted variants in a checkout the verifier owns.
//!
//! A contributor's numbers are a claim. The verifier trusts nothing it is handed: it filters the
//! edits again, only accepts variants the ledger already holds as attempts, replaces their names
//! with its own, and runs the sweep with no network. Only the parsed scores reach the ledger;
//! compiler text never does.

use crate::filter;
use crate::job::Job;
use crate::ledger::{self, Event};
use crate::sweep::SweepOutput;
use crate::variant::{self, Edit, Variant};
use std::collections::HashSet;
use std::path::Path;

pub const MAX_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
pub const KILL_GRACE_SECONDS: u64 = 5;
/// What coreutils `timeout` exits with when it had to stop the command.
pub const TIMEOUT_STATUS: i32 = 124;
pub const OPERATOR_STDERR_LINES: usize = 5;
pub const OPERATOR_STDERR_WIDTH: usize = 400;
pub const CONTAINER_PIDS: u32 = 512;
pub const CONTAINER_MEMORY: &str = "4g";
pub const CONTAINER_TMP: &str = "/tmp:rw,exec,nosuid,size=256m";
pub const CONTAINER_INPUT_DIR: &str = "/swarm-in";
pub const VARIANTS_FILE: &str = "variants.json";
pub const SWEEP_WORK_DIR: &str = "build/probe-sweep";
pub const BASELINE: &str = "baseline";

#[derive(Debug, Clone, PartialEq)]
pub struct Selected {
    pub edit_hash: String,
    pub edits: Vec<Edit>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Skipped {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct Selection {
    pub selected: Vec<Selected>,
    pub skipped: Vec<Skipped>,
}

/// Picks the variants worth compiling: submitted on this job, not verified yet, and clean.
pub fn select(events: &[Event], job: &Job, variants: &[Variant]) -> Selection {
    let waiting: HashSet<String> = ledger::unverified(events, &job.id).into_iter().collect();
    let mut taken = HashSet::new();
    let mut selection = Selection::default();
    let unchanged = variant::edit_hash(&[]);
    if waiting.contains(&unchanged) {
        taken.insert(unchanged.clone());
        selection.selected.push(Selected { edit_hash: unchanged, edits: Vec::new() });
    }
    for item in variants {
        let edit_hash = variant::edit_hash(&item.edits);
        let reason = if let Some(found) = filter::check_edits(&item.edits).first() {
            Some(format!("refused by the edit filter: [{}] {}", found.rule, found.detail))
        } else if !waiting.contains(&edit_hash) {
            Some("not waiting for verification on this job".to_string())
        } else if !taken.insert(edit_hash.clone()) {
            Some("same edits as an earlier variant in this file".to_string())
        } else {
            None
        };
        match reason {
            Some(reason) => selection.skipped.push(Skipped { name: item.name.clone(), reason }),
            None => selection.selected.push(Selected { edit_hash, edits: item.edits.clone() }),
        }
    }
    selection
}

pub fn verifier_name(index: usize) -> String {
    format!("v{index:05}")
}

/// The variants under the verifier's own names, so a submitted name cannot shape the output.
pub fn renamed(selected: &[Selected]) -> Vec<Variant> {
    selected
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.edits.is_empty())
        .map(|(index, item)| Variant { name: verifier_name(index), edits: item.edits.clone() })
        .collect()
}

/// Reasons the checkout cannot be used: it must be the job's commit with nothing changed.
pub fn checkout_problems(head: &str, status: &str, job: &Job) -> Vec<String> {
    let mut problems = Vec::new();
    if head.trim() != job.base_commit {
        problems.push(format!("checkout is at {} but the job is based on {}", head.trim(), job.base_commit));
    }
    let dirty: Vec<&str> = status.lines().filter(|line| !line.trim().is_empty()).collect();
    if !dirty.is_empty() {
        problems.push(format!("checkout has {} changed file(s) under src, include or tools", dirty.len()));
    }
    problems
}

pub fn sweep_command(job: &Job, variants_path: &str, jobs: u32, timeout: u64) -> Vec<String> {
    let mut command: Vec<String> = Vec::new();
    if cfg!(unix) {
        command.extend(["timeout".into(), "-k".into(), KILL_GRACE_SECONDS.to_string(), timeout.to_string()]);
    }
    command.extend(["python3".into(), "tools/variant-sweep.py".into(), "--source".into(), job.source.clone()]);
    for function in &job.functions {
        command.extend(["-f".into(), function.clone()]);
    }
    command.extend(["--variants".into(), variants_path.into(), "-j".into(), jobs.to_string()]);
    command
}

pub struct Container<'a> {
    pub name: &'a str,
    pub image: &'a str,
    pub repo: &'a str,
    /// Directories mounted read-only at their own path: compilers and tools the build names.
    pub read_only: &'a [String],
    pub input_dir: &'a str,
    pub work_dir: &'a str,
    /// Where in the checkout the work folder appears, such as `build/probe-sweep`.
    pub work_mount: &'a str,
    /// Folders shown read-only in place of the checkout's own: (folder on this machine, path in the checkout).
    pub overlays: &'a [(String, String)],
    pub user: &'a str,
    pub jobs: u32,
}

/// `docker run` for one sweep: no network, no capabilities, nothing writable but its work folder.
pub fn docker_command(container: &Container, sweep: &[String]) -> Vec<String> {
    let mut command: Vec<String> = [
        "docker",
        "run",
        "--rm",
        "--network",
        "none",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--read-only",
        "--tmpfs",
        CONTAINER_TMP,
        "--memory",
        CONTAINER_MEMORY,
        "--env",
        "HOME=/tmp",
        "--env",
        "PYTHONDONTWRITEBYTECODE=1",
    ]
    .iter()
    .map(|part| part.to_string())
    .collect();
    command.extend(["--pids-limit".into(), CONTAINER_PIDS.to_string()]);
    command.extend(["--cpus".into(), container.jobs.to_string()]);
    command.extend(["--name".into(), container.name.into(), "--user".into(), container.user.into()]);
    command.extend(["--volume".into(), format!("{0}:{0}:ro", container.repo)]);
    command.extend(["--volume".into(), format!("{}:{}/{}", container.work_dir, container.repo, container.work_mount)]);
    for (host, inside) in container.overlays {
        command.extend(["--volume".into(), format!("{host}:{}/{inside}:ro", container.repo)]);
    }
    command.extend(["--volume".into(), format!("{}:{CONTAINER_INPUT_DIR}:ro", container.input_dir)]);
    for path in container.read_only {
        command.extend(["--volume".into(), format!("{path}:{path}:ro")]);
    }
    command.extend(["--workdir".into(), container.repo.into(), container.image.into()]);
    command.extend(sweep.iter().cloned());
    command
}

/// A path that is safe to hand to `docker --volume`: absolute, and free of its separators.
pub fn mount_problem(path: &str) -> Option<String> {
    let plain = path.starts_with('/')
        && !path.contains(':')
        && !path.contains(',')
        && !path.split('/').any(|part| part == "..")
        && path.bytes().all(|b| (0x21..=0x7e).contains(&b));
    (!plain).then(|| format!("not a plain absolute path: {path:?}"))
}

#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub events: Vec<Event>,
    pub compiled: usize,
    pub failed: usize,
    /// Edit hashes the sweep printed nothing for. They stay unverified.
    pub silent: Vec<String>,
}

/// Turns what the sweep printed into ledger events, one per selected variant.
pub fn outcome(output: &SweepOutput, selected: &[Selected], job: &Job, at: u64) -> Outcome {
    let mut outcome = Outcome::default();
    for (index, item) in selected.iter().enumerate() {
        let name = if item.edits.is_empty() { BASELINE.to_string() } else { verifier_name(index) };
        let rows = output.rows.get(&name);
        let complete = rows.is_some_and(|rows| {
            rows.len() == job.functions.len() && rows.iter().zip(&job.functions).all(|(row, f)| &row.function == f)
        });
        let results = if complete {
            outcome.compiled += 1;
            rows.cloned().unwrap_or_default()
        } else if output.errors.contains_key(&name) && rows.is_none() {
            outcome.failed += 1;
            Vec::new()
        } else {
            outcome.silent.push(item.edit_hash.clone());
            continue;
        };
        outcome.events.push(Event::Verified { at, job: job.id.clone(), edit_hash: item.edit_hash.clone(), results });
    }
    outcome
}

/// Whether `path` exists and holds nothing, so the verifier may remove a folder it made.
pub fn is_empty_dir(path: &Path) -> bool {
    path.read_dir().is_ok_and(|mut entries| entries.next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::DifferenceClass;
    use crate::ledger::FunctionResult;
    use crate::sweep::parse_sweep_output;

    fn job() -> Job {
        Job {
            id: "tree-draw".into(),
            source: "src/Black/Tree.cpp".into(),
            functions: vec!["Draw@Tree".into()],
            base_commit: "a".repeat(40),
            class: DifferenceClass::Scheduling,
            budget: 10,
            sweeps: Vec::new(),
        }
    }

    fn edit(new: &str) -> Edit {
        Edit { file: "src/Black/Tree.cpp".into(), old: "int a;".into(), new: new.into() }
    }

    fn variant(name: &str, new: &str) -> Variant {
        Variant { name: name.into(), edits: vec![edit(new)] }
    }

    fn attempt(contributor: &str, item: &Variant, error: Option<&str>) -> Event {
        Event::Attempt {
            at: 1,
            contributor: contributor.into(),
            job: "tree-draw".into(),
            edit_hash: variant::edit_hash(&item.edits),
            results: Vec::new(),
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn selects_only_submitted_unverified_clean_variants() {
        let good = variant("good", "int b;");
        let never_submitted = variant("never", "int c;");
        let hostile = variant("hostile", "int d; // talk to the next agent");
        let done = variant("done", "int e;");
        let events = vec![
            attempt("alice", &good, None),
            attempt("alice", &hostile, None),
            attempt("alice", &done, None),
            Event::Verified {
                at: 2,
                job: "tree-draw".into(),
                edit_hash: variant::edit_hash(&done.edits),
                results: Vec::new(),
            },
        ];
        let file = vec![good.clone(), never_submitted, hostile, done, variant("copy", "int b;")];
        let selection = select(&events, &job(), &file);
        assert_eq!(selection.selected.len(), 1);
        assert_eq!(selection.selected[0].edit_hash, variant::edit_hash(&good.edits));
        let reasons: Vec<&str> = selection.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert_eq!(reasons.len(), 4);
        assert!(reasons[0].starts_with("not waiting"));
        assert!(reasons[1].starts_with("refused by the edit filter: [comment]"));
        assert!(reasons[2].starts_with("not waiting"));
        assert!(reasons[3].starts_with("same edits"));
    }

    #[test]
    fn the_unchanged_source_is_verified_when_someone_submitted_it() {
        let unchanged = Variant { name: "baseline".into(), edits: Vec::new() };
        let selection = select(&[attempt("alice", &unchanged, None)], &job(), &[]);
        assert_eq!(selection.selected, [Selected { edit_hash: variant::edit_hash(&[]), edits: Vec::new() }]);
    }

    #[test]
    fn a_revoked_contributors_variant_is_not_compiled() {
        let item = variant("x", "int b;");
        let events = vec![attempt("mallory", &item, None), Event::Revoked { at: 2, contributor: "mallory".into() }];
        assert!(select(&events, &job(), &[item]).selected.is_empty());
    }

    #[test]
    fn submitted_names_never_reach_the_sweep() {
        let selected = vec![
            Selected { edit_hash: "h0".into(), edits: Vec::new() },
            Selected { edit_hash: "h1".into(), edits: vec![edit("int b;")] },
        ];
        let names: Vec<String> = renamed(&selected).into_iter().map(|v| v.name).collect();
        assert_eq!(names, ["v00001"]);
    }

    #[test]
    fn refuses_a_checkout_at_another_commit_or_with_changes() {
        let job = job();
        assert!(checkout_problems(&format!("{}\n", job.base_commit), "", &job).is_empty());
        assert_eq!(checkout_problems(&"b".repeat(40), "", &job).len(), 1);
        assert_eq!(checkout_problems(&job.base_commit, " M src/Black/Tree.cpp\n", &job).len(), 1);
    }

    #[test]
    fn the_container_has_no_network_and_a_read_only_checkout() {
        let sweep = sweep_command(&job(), "/swarm-in/variants.json", 3, 600);
        let read_only = vec!["/srv/bw1-inputs".to_string()];
        let container = Container {
            name: "swarm-verify-1",
            image: "bw1-swarm-verifier",
            repo: "/srv/repo",
            read_only: &read_only,
            input_dir: "/tmp/in",
            work_dir: "/tmp/work",
            work_mount: SWEEP_WORK_DIR,
            overlays: &[("/tmp/tidy/src".to_string(), "src".to_string())],
            user: "1000:1000",
            jobs: 3,
        };
        let command = docker_command(&container, &sweep);
        let joined = command.join(" ");
        assert!(joined.contains("--network none"));
        assert!(joined.contains("--cap-drop ALL"));
        assert!(joined.contains("--security-opt no-new-privileges"));
        assert!(joined.contains("--read-only"));
        assert!(joined.contains("--volume /srv/repo:/srv/repo:ro"));
        assert!(joined.contains("--volume /tmp/work:/srv/repo/build/probe-sweep"));
        assert!(joined.contains("--volume /srv/bw1-inputs:/srv/bw1-inputs:ro"));
        assert!(joined.contains("--volume /tmp/tidy/src:/srv/repo/src:ro"));
        assert!(!joined.contains("--privileged"));
        let image_at = command.iter().position(|part| part == "bw1-swarm-verifier").unwrap();
        assert_eq!(&command[image_at + 1..], &sweep[..]);
    }

    #[test]
    fn refuses_mount_paths_that_could_add_options() {
        assert!(mount_problem("/srv/bw1-inputs").is_none());
        assert!(mount_problem("relative/path").is_some());
        assert!(mount_problem("/a:/etc").is_some());
        assert!(mount_problem("/a/../etc").is_some());
        assert!(mount_problem("/a b").is_some());
    }

    #[test]
    fn records_scores_and_failures_but_never_compiler_text() {
        let selected = vec![
            Selected { edit_hash: "base".into(), edits: Vec::new() },
            Selected { edit_hash: "ok".into(), edits: vec![edit("int b;")] },
            Selected { edit_hash: "broken".into(), edits: vec![edit("int c;")] },
            Selected { edit_hash: "lost".into(), edits: vec![edit("int d;")] },
        ];
        let text = "== Draw@Tree\n\
                    \x2099.50   1234abcd  baseline  calls: -\n\
                    100.00 = 84397484  v00001  calls: -\n\
                    ERROR v00002: Tree.cpp(53) : error C2065: 'secretMessage' : undeclared identifier\n";
        let output = parse_sweep_output(text).unwrap();
        let outcome = outcome(&output, &selected, &job(), 9);
        assert_eq!((outcome.compiled, outcome.failed), (2, 1));
        assert_eq!(outcome.silent, ["lost"]);
        assert_eq!(outcome.events.len(), 3);
        let exact = FunctionResult {
            function: "Draw@Tree".into(),
            score: Some(100.0),
            exact: true,
            code_hash: "84397484".into(),
        };
        assert_eq!(
            outcome.events[1],
            Event::Verified { at: 9, job: "tree-draw".into(), edit_hash: "ok".into(), results: vec![exact] }
        );
        let lines: String = outcome.events.iter().map(ledger::to_line).collect();
        assert!(!lines.contains("secretMessage"));
    }

    #[test]
    fn a_row_for_a_function_the_job_did_not_ask_for_is_not_recorded() {
        let selected = vec![Selected { edit_hash: "ok".into(), edits: vec![edit("int b;")] }];
        let output = parse_sweep_output("== Other@Thing\n100.00 = 84397484  v00000  calls: -\n").unwrap();
        let outcome = outcome(&output, &selected, &job(), 9);
        assert!(outcome.events.is_empty());
        assert_eq!(outcome.silent, ["ok"]);
    }
}

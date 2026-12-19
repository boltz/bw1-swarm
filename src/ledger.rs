//! The append-only record of what contributors tried, and the views computed from it.
//!
//! Nothing but the ledger is ever written. Leaderboards, the tried list and shard leases are
//! rebuilt from its events, so removing a contributor is one more event and a rebuild.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

static WRITING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionResult {
    pub function: String,
    /// objdiff's match percent, or `None` when the function was missing from the object.
    pub score: Option<f64>,
    /// The compiled code bytes equal the target's, with relocation fields masked.
    pub exact: bool,
    /// Short hash of the compiled code: equal hashes mean the variants compiled the same.
    pub code_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shard {
    pub first: u32,
    pub last: u32,
}

/// Whether contributors may work on a job. The coordinator sets it; a job starts open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Open,
    /// Listed, but nothing is accepted until the coordinator opens it again.
    Paused,
    /// Finished or given up: not listed and nothing is accepted.
    Closed,
}

impl JobState {
    pub fn name(self) -> &'static str {
        match self {
            JobState::Open => "open",
            JobState::Paused => "paused",
            JobState::Closed => "closed",
        }
    }

    pub fn parse(text: &str) -> Option<JobState> {
        [JobState::Open, JobState::Paused, JobState::Closed].into_iter().find(|state| state.name() == text)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    /// A contributor's own machine compiled a variant. The numbers are a claim.
    Attempt {
        at: u64,
        contributor: String,
        job: String,
        edit_hash: String,
        results: Vec<FunctionResult>,
        error: Option<String>,
    },
    /// The verifier recompiled a variant. Only these numbers reach the leaderboard.
    Verified { at: u64, job: String, edit_hash: String, results: Vec<FunctionResult> },
    Leased { at: u64, contributor: String, job: String, sweep: String, shard: Shard, ttl: u64 },
    ShardDone { at: u64, contributor: String, job: String, sweep: String, shard: Shard },
    Revoked { at: u64, contributor: String },
    /// The readability gate looked at a verified match. `rules` are rule names, never text.
    /// A cleanup of the exact match `from` was proven to compile to the same bytes.
    Tidied { at: u64, job: String, from: String, edit_hash: String, objects: u32 },
    Gated { at: u64, job: String, edit_hash: String, verdict: String, rules: Vec<String> },
    /// The coordinator steered a job. A field left out keeps its earlier value.
    Directed {
        at: u64,
        job: String,
        #[serde(default)]
        state: Option<JobState>,
        #[serde(default)]
        priority: Option<u32>,
        /// The only contributors who may work on the job. Empty means anyone.
        #[serde(default)]
        assigned: Option<Vec<String>>,
    },
}

pub fn parse_ledger(jsonl: &str) -> Result<Vec<Event>, String> {
    jsonl
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(number, line)| serde_json::from_str(line).map_err(|e| format!("ledger line {}: {e}", number + 1)))
        .collect()
}

pub fn read_file(path: &Path) -> Result<Vec<Event>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    parse_ledger(&fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?)
}

/// Appends events as whole lines. The file is only ever added to.
pub fn append_file(path: &Path, events: &[Event]) -> Result<(), String> {
    if events.is_empty() {
        return Ok(());
    }
    let _writing = WRITING.lock().map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let lines: String = events.iter().map(|event| to_line(event) + "\n").collect();
    let mut file =
        fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(lines.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn to_line(event: &Event) -> String {
    serde_json::to_string(event).expect("an event always serializes")
}

fn revoked(events: &[Event]) -> HashSet<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Revoked { contributor, .. } => Some(contributor.as_str()),
            _ => None,
        })
        .collect()
}

/// Edit hashes already tried on a job, so nobody compiles the same variant twice.
pub fn tried(events: &[Event], job: &str) -> HashSet<String> {
    let gone = revoked(events);
    events
        .iter()
        .filter_map(|event| match event {
            Event::Attempt { contributor, job: j, edit_hash, .. } if j == job && !gone.contains(contributor.as_str()) => {
                Some(edit_hash.clone())
            }
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    pub edit_hash: String,
    /// The first contributor who is still trusted and submitted this variant.
    pub contributor: String,
    pub score: Option<f64>,
    pub exact: bool,
    pub code_hash: String,
}

fn better(a: &Standing, b: &Standing) -> bool {
    (a.exact, a.score.unwrap_or(-1.0)) > (b.exact, b.score.unwrap_or(-1.0))
}

/// The best verified variant for each function of a job. Ties go to the earlier verification.
pub fn leaderboard(events: &[Event], job: &str) -> BTreeMap<String, Standing> {
    let gone = revoked(events);
    let mut first_by: HashMap<&str, &str> = HashMap::new();
    for event in events {
        if let Event::Attempt { contributor, job: j, edit_hash, .. } = event {
            if j == job && !gone.contains(contributor.as_str()) {
                first_by.entry(edit_hash.as_str()).or_insert(contributor.as_str());
            }
        }
    }
    let mut board: BTreeMap<String, Standing> = BTreeMap::new();
    for event in events {
        let Event::Verified { job: j, edit_hash, results, .. } = event else { continue };
        let Some(contributor) = first_by.get(edit_hash.as_str()) else { continue };
        if j != job {
            continue;
        }
        for result in results {
            let standing = Standing {
                edit_hash: edit_hash.clone(),
                contributor: contributor.to_string(),
                score: result.score,
                exact: result.exact,
                code_hash: result.code_hash.clone(),
            };
            match board.get(&result.function) {
                Some(current) if !better(&standing, current) => {}
                _ => {
                    board.insert(result.function.clone(), standing);
                }
            }
        }
    }
    board
}

/// Submitted variants that still wait for the verifier, oldest first.
pub fn unverified(events: &[Event], job: &str) -> Vec<String> {
    let done: HashSet<&str> = events
        .iter()
        .filter_map(|event| match event {
            Event::Verified { job: j, edit_hash, .. } if j == job => Some(edit_hash.as_str()),
            _ => None,
        })
        .collect();
    let gone = revoked(events);
    let mut seen = HashSet::new();
    events
        .iter()
        .filter_map(|event| match event {
            Event::Attempt { contributor, job: j, edit_hash, error: None, .. }
                if j == job && !gone.contains(contributor.as_str()) && !done.contains(edit_hash.as_str()) =>
            {
                seen.insert(edit_hash.as_str()).then(|| edit_hash.clone())
            }
            _ => None,
        })
        .collect()
}

/// The latest gate verdict and its rules for each variant of a job.
pub fn gate_verdicts(events: &[Event], job: &str) -> HashMap<String, (String, Vec<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Gated { job: j, edit_hash, verdict, rules, .. } if j == job => {
                Some((edit_hash.clone(), (verdict.clone(), rules.clone())))
            }
            _ => None,
        })
        .collect()
}

/// Verified variants that match every function of a job exactly, oldest first.
pub fn exact_matches(events: &[Event], job: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    events
        .iter()
        .filter_map(|event| match event {
            Event::Verified { job: j, edit_hash, results, .. }
                if j == job && !results.is_empty() && results.iter().all(|result| result.exact) =>
            {
                seen.insert(edit_hash.as_str()).then(|| edit_hash.clone())
            }
            Event::Tidied { job: j, from, edit_hash, .. } if j == job && seen.contains(from.as_str()) => {
                seen.insert(edit_hash.as_str()).then(|| edit_hash.clone())
            }
            _ => None,
        })
        .collect()
}

/// How the coordinator has steered a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Direction {
    pub state: JobState,
    /// Higher is worked first.
    pub priority: u32,
    /// The only contributors who may work on the job. Empty means anyone.
    pub assigned: Vec<String>,
}

impl Direction {
    pub fn allows(&self, contributor: &str) -> bool {
        self.assigned.is_empty() || self.assigned.iter().any(|login| login == contributor)
    }
}

/// The coordinator's latest word on a job: open, priority 0 and unassigned until said otherwise.
/// A revoked contributor drops off the list; a list emptied that way frees the job for anyone.
pub fn direction(events: &[Event], job: &str) -> Direction {
    let mut current = Direction { state: JobState::Open, priority: 0, assigned: Vec::new() };
    for event in events {
        let Event::Directed { job: j, state, priority, assigned, .. } = event else { continue };
        if j != job {
            continue;
        }
        current.state = state.unwrap_or(current.state);
        current.priority = priority.unwrap_or(current.priority);
        if let Some(logins) = assigned {
            current.assigned = logins.clone();
        }
    }
    let gone = revoked(events);
    current.assigned.retain(|login| !gone.contains(login.as_str()));
    current
}

/// The functions of a job that no verified variant matches exactly yet.
pub fn unsolved(events: &[Event], job: &str, functions: &[String]) -> Vec<String> {
    let board = leaderboard(events, job);
    functions.iter().filter(|function| !board.get(*function).is_some_and(|standing| standing.exact)).cloned().collect()
}

/// When each trusted contributor last handed something in or took a range on a job.
pub fn last_active(events: &[Event], job: &str) -> BTreeMap<String, u64> {
    let gone = revoked(events);
    let mut seen = BTreeMap::new();
    for event in events {
        let (Event::Attempt { at, contributor, job: j, .. } | Event::Leased { at, contributor, job: j, .. }) = event else {
            continue;
        };
        if j == job && !gone.contains(contributor.as_str()) {
            let latest = seen.entry(contributor.clone()).or_insert(*at);
            *latest = (*latest).max(*at);
        }
    }
    seen
}

pub fn split(first: u32, last: u32, size: u32) -> Vec<Shard> {
    let size = size.max(1);
    let mut shards = Vec::new();
    let mut start = first;
    while start <= last {
        let end = start.saturating_add(size - 1).min(last);
        shards.push(Shard { first: start, last: end });
        if end == u32::MAX {
            break;
        }
        start = end + 1;
    }
    shards
}

/// The first shard of a sweep that is neither finished nor under a live lease.
pub fn next_shard(events: &[Event], job: &str, sweep: &str, shards: &[Shard], now: u64) -> Option<Shard> {
    let gone = revoked(events);
    let mut done = HashSet::new();
    let mut held = HashSet::new();
    for event in events {
        match event {
            Event::ShardDone { contributor, job: j, sweep: s, shard, .. }
                if j == job && s == sweep && !gone.contains(contributor.as_str()) =>
            {
                done.insert(*shard);
            }
            Event::Leased { at, contributor, job: j, sweep: s, shard, ttl }
                if j == job && s == sweep && !gone.contains(contributor.as_str()) && at.saturating_add(*ttl) > now =>
            {
                held.insert(*shard);
            }
            _ => {}
        }
    }
    let overlaps = |taken: &HashSet<Shard>, shard: &Shard| taken.iter().any(|t| t.first <= shard.last && shard.first <= t.last);
    shards.iter().copied().find(|shard| !overlaps(&done, shard) && !overlaps(&held, shard))
}

/// The first free run of up to `size` values in a sweep, whatever sizes were taken before.
pub fn next_range(events: &[Event], job: &str, sweep: &str, first: u32, last: u32, size: u32, now: u64) -> Option<Shard> {
    let free = |value: u32| next_shard(events, job, sweep, &[Shard { first: value, last: value }], now).is_some();
    let start = (first..=last).find(|value| free(*value))?;
    let limit = start.saturating_add(size.max(1) - 1).min(last);
    let end = (start..=limit).take_while(|value| free(*value)).last()?;
    Some(Shard { first: start, last: end })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proven_cleanup_of_an_exact_match_is_an_exact_match() {
        let exact = FunctionResult { function: "Draw@Tree".into(), score: Some(100.0), exact: true, code_hash: "aa".into() };
        let near = FunctionResult { exact: false, ..exact.clone() };
        let verified = |hash: &str, result: &FunctionResult| Event::Verified { at: 1, job: "tree-draw".into(), edit_hash: hash.into(), results: vec![result.clone()] };
        let tidied = |from: &str, hash: &str| Event::Tidied { at: 2, job: "tree-draw".into(), from: from.into(), edit_hash: hash.into(), objects: 1 };
        let events = vec![verified("match", &exact), verified("near", &near), tidied("match", "clean"), tidied("near", "fake"), tidied("nowhere", "ghost")];
        assert_eq!(exact_matches(&events, "tree-draw"), ["match", "clean"]);
    }

    #[test]
    fn ranges_of_mixed_sizes_leave_no_gap() {
        let lease = |first, last| Event::Leased {
            at: 1,
            contributor: "alice".into(),
            job: "tree-draw".into(),
            sweep: "unused-locals".into(),
            shard: Shard { first, last },
            ttl: 100,
        };
        let events = vec![lease(0, 15), lease(20, 23)];
        assert_eq!(next_range(&events, "tree-draw", "unused-locals", 0, 39, 30, 2), Some(Shard { first: 16, last: 19 }));
        let events = vec![lease(0, 15), lease(16, 19), lease(20, 23)];
        assert_eq!(next_range(&events, "tree-draw", "unused-locals", 0, 39, 8, 2), Some(Shard { first: 24, last: 31 }));
        assert_eq!(next_range(&[lease(0, 39)], "tree-draw", "unused-locals", 0, 39, 8, 2), None);
    }

    #[test]
    fn a_range_of_another_size_never_overlaps_one_already_taken() {
        let held = Event::Leased {
            at: 1,
            contributor: "alice".into(),
            job: "tree-draw".into(),
            sweep: "unused-locals".into(),
            shard: Shard { first: 0, last: 15 },
            ttl: 100,
        };
        let next = next_shard(&[held], "tree-draw", "unused-locals", &split(0, 39, 8), 2);
        assert_eq!(next, Some(Shard { first: 16, last: 23 }));
    }

    fn result(score: f64, exact: bool, hash: &str) -> FunctionResult {
        FunctionResult { function: "Draw@Tree".into(), score: Some(score), exact, code_hash: hash.into() }
    }

    fn attempt(who: &str, edit: &str) -> Event {
        Event::Attempt {
            at: 1,
            contributor: who.into(),
            job: "tree-draw".into(),
            edit_hash: edit.into(),
            results: vec![result(99.0, false, "aaaa")],
            error: None,
        }
    }

    fn verified(edit: &str, score: f64, exact: bool) -> Event {
        Event::Verified { at: 2, job: "tree-draw".into(), edit_hash: edit.into(), results: vec![result(score, exact, "bbbb")] }
    }

    #[test]
    fn events_round_trip_one_per_line() {
        let events = vec![attempt("ann", "e1"), verified("e1", 97.5, false), Event::Revoked { at: 3, contributor: "ann".into() }];
        let text: String = events.iter().map(|e| to_line(e) + "\n").collect();
        assert_eq!(parse_ledger(&text).unwrap(), events);
    }

    #[test]
    fn a_claim_does_not_reach_the_leaderboard_until_verified() {
        let mut events = vec![attempt("ann", "e1")];
        assert!(leaderboard(&events, "tree-draw").is_empty());
        assert_eq!(unverified(&events, "tree-draw"), vec!["e1".to_string()]);
        events.push(verified("e1", 97.5, false));
        let board = leaderboard(&events, "tree-draw");
        assert_eq!(board["Draw@Tree"].score, Some(97.5));
        assert_eq!(board["Draw@Tree"].contributor, "ann");
        assert!(unverified(&events, "tree-draw").is_empty());
    }

    #[test]
    fn an_exact_match_beats_a_higher_score_and_ties_keep_the_earlier_one() {
        let events = vec![
            attempt("ann", "e1"),
            attempt("bob", "e2"),
            attempt("cat", "e3"),
            verified("e1", 99.9, false),
            verified("e2", 99.0, true),
            verified("e3", 99.0, true),
        ];
        assert_eq!(leaderboard(&events, "tree-draw")["Draw@Tree"].edit_hash, "e2");
    }

    #[test]
    fn a_verification_nobody_submitted_is_ignored() {
        assert!(leaderboard(&[verified("e9", 100.0, true)], "tree-draw").is_empty());
    }

    #[test]
    fn revoking_a_contributor_drops_their_rows() {
        let mut events = vec![attempt("ann", "e1"), verified("e1", 100.0, true), attempt("bob", "e2")];
        events.push(Event::Revoked { at: 9, contributor: "ann".into() });
        assert!(leaderboard(&events, "tree-draw").is_empty());
        assert_eq!(tried(&events, "tree-draw"), HashSet::from(["e2".to_string()]));
    }

    #[test]
    fn credit_passes_to_the_next_contributor_when_the_first_is_revoked() {
        let events = vec![
            attempt("ann", "e1"),
            attempt("bob", "e1"),
            verified("e1", 100.0, true),
            Event::Revoked { at: 9, contributor: "ann".into() },
        ];
        assert_eq!(leaderboard(&events, "tree-draw")["Draw@Tree"].contributor, "bob");
    }

    #[test]
    fn splits_a_range_into_shards() {
        assert_eq!(
            split(0, 130, 50),
            vec![Shard { first: 0, last: 49 }, Shard { first: 50, last: 99 }, Shard { first: 100, last: 130 }]
        );
        assert_eq!(split(5, 5, 0), vec![Shard { first: 5, last: 5 }]);
        assert_eq!(split(u32::MAX - 1, u32::MAX, 10).len(), 1);
    }

    #[test]
    fn leases_expire_and_finished_shards_stay_finished() {
        let shards = split(0, 99, 50);
        let lease = |who: &str, shard: Shard, at: u64| Event::Leased {
            at,
            contributor: who.into(),
            job: "tree-draw".into(),
            sweep: "unused-locals".into(),
            shard,
            ttl: 600,
        };
        let mut events = vec![lease("ann", shards[0], 1000)];
        assert_eq!(next_shard(&events, "tree-draw", "unused-locals", &shards, 1100), Some(shards[1]));
        assert_eq!(next_shard(&events, "tree-draw", "unused-locals", &shards, 1600), Some(shards[0]));
        events.push(Event::ShardDone {
            at: 1200,
            contributor: "ann".into(),
            job: "tree-draw".into(),
            sweep: "unused-locals".into(),
            shard: shards[0],
        });
        events.push(lease("bob", shards[1], 1300));
        assert_eq!(next_shard(&events, "tree-draw", "unused-locals", &shards, 1400), None);
        assert_eq!(next_shard(&events, "tree-draw", "unused-locals", &shards, 2000), Some(shards[1]));
    }

    #[test]
    fn the_coordinators_latest_word_on_each_field_stands() {
        let directed = |state, priority, assigned: Option<&[&str]>| Event::Directed {
            at: 1,
            job: "tree".into(),
            state,
            priority,
            assigned: assigned.map(|logins| logins.iter().map(|login| login.to_string()).collect()),
        };
        assert_eq!(direction(&[], "tree"), Direction { state: JobState::Open, priority: 0, assigned: vec![] });
        let mut events = vec![
            directed(Some(JobState::Paused), Some(5), None),
            directed(None, None, Some(&["alice", "bob"])),
            directed(Some(JobState::Open), None, None),
            Event::Directed { at: 2, job: "other".into(), state: Some(JobState::Closed), priority: Some(9), assigned: None },
        ];
        let current = direction(&events, "tree");
        assert_eq!((current.state, current.priority), (JobState::Open, 5));
        assert!(current.allows("alice") && !current.allows("carol"));
        events.push(Event::Revoked { at: 3, contributor: "alice".into() });
        assert_eq!(direction(&events, "tree").assigned, ["bob"]);
        events.push(directed(None, None, Some(&[])));
        assert!(direction(&events, "tree").allows("carol"));
        let line = r#"{"kind":"directed","at":1,"job":"tree","priority":3}"#;
        assert_eq!(parse_ledger(line).unwrap(), [Event::Directed { at: 1, job: "tree".into(), state: None, priority: Some(3), assigned: None }]);
    }

    #[test]
    fn a_function_is_solved_once_a_verified_variant_matches_it_exactly() {
        let result = |function: &str, exact| FunctionResult { function: function.into(), score: Some(99.0), exact, code_hash: "aa".into() };
        let events = vec![
            Event::Attempt { at: 4, contributor: "alice".into(), job: "tree".into(), edit_hash: "h".into(), results: vec![], error: None },
            Event::Verified { at: 5, job: "tree".into(), edit_hash: "h".into(), results: vec![result("Draw", true), result("Grow", false)] },
        ];
        let functions = ["Draw".to_string(), "Grow".to_string(), "Fall".to_string()];
        assert_eq!(unsolved(&events, "tree", &functions), ["Grow", "Fall"]);
        assert_eq!(last_active(&events, "tree").get("alice"), Some(&4));
    }
}

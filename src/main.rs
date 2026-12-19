use clap::{Parser, Subcommand};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitCode, Stdio};
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};
use swarm::ledger::{self, Event};
use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use swarm::client::{self, Client};
use swarm::coordinator::{self, Coordinator};
use std::collections::{BTreeMap, BTreeSet};
use swarm::{filter, gate, job, sweep, tidy, unit, variant, verify};

#[derive(Parser)]
#[command(about = "Coordinates contributor agents on the Black & White 1 decompilation")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a job file.
    JobCheck { job: PathBuf },
    /// Check a variants file against the edit filter and print each variant's edit hash.
    VariantsCheck { variants: PathBuf },
    /// Record the results of a local sweep in the ledger.
    Record {
        #[arg(long)]
        ledger: PathBuf,
        #[arg(long)]
        job: PathBuf,
        #[arg(long)]
        contributor: String,
        #[arg(long)]
        variants: PathBuf,
        /// What tools/variant-sweep.py printed for those variants.
        #[arg(long)]
        sweep_output: PathBuf,
    },
    /// Show the best verified variant for each function of a job.
    Board {
        #[arg(long)]
        ledger: PathBuf,
        #[arg(long)]
        job: String,
    },
    /// List the variants of a file that nobody has tried on a job yet.
    Untried {
        #[arg(long)]
        ledger: PathBuf,
        #[arg(long)]
        job: String,
        #[arg(long)]
        variants: PathBuf,
    },
    /// Lease the next free shard of an enumerable sweep.
    Lease {
        #[arg(long)]
        ledger: PathBuf,
        #[arg(long)]
        job: PathBuf,
        #[arg(long)]
        sweep: String,
        #[arg(long)]
        contributor: String,
        #[arg(long, default_value_t = 16)]
        size: u32,
        /// Seconds until an unfinished lease returns to the pool.
        #[arg(long, default_value_t = 3600)]
        ttl: u64,
    },
    /// Contributor: list the jobs the maintainer has up, highest priority first.
    Jobs,
    /// Contributor: the job the maintainer most wants you on.
    Next,
    /// Maintainer: write a job for a whole unit, holding every function the report scores below 100.
    JobForUnit {
        /// A built checkout at the commit the job is based on.
        #[arg(long)]
        repo: PathBuf,
        /// Source file of the unit, such as src/Black/Tree.cpp. Repeat for more units.
        #[arg(long, required = true)]
        source: Vec<String>,
        /// The folder to write `<id>.json` into, such as DATA/jobs.
        #[arg(long)]
        out: PathBuf,
        /// The job id, for one --source. Otherwise the file name in lower case.
        #[arg(long)]
        id: Option<String>,
        /// The progress report, if not build/BW1W120/report.json in the checkout.
        #[arg(long)]
        report: Option<PathBuf>,
        #[arg(long, default_value_t = unit::DEFAULT_BUDGET)]
        budget: u32,
        /// inline_budget, scheduling, symbol_numbering, source_difference or unclassified.
        #[arg(long, default_value = "unclassified")]
        class: String,
        /// Replace a job file that is already there.
        #[arg(long)]
        replace: bool,
    },
    /// Maintainer: open, pause or close a job, set its priority, or say who may work on it.
    SetJob {
        #[arg(long)]
        data: PathBuf,
        #[arg(long)]
        job: String,
        /// open, paused or closed.
        #[arg(long)]
        state: Option<String>,
        /// Higher is worked first; jobs start at 0.
        #[arg(long)]
        priority: Option<u32>,
        /// GitHub logins, separated by commas: only they may work on the job.
        #[arg(long, conflicts_with = "unassign")]
        assign: Option<String>,
        /// Let anyone work on the job again.
        #[arg(long)]
        unassign: bool,
    },
    /// Maintainer: every job with its state, priority, progress, budget and who is on it.
    Overview {
        #[arg(long)]
        data: PathBuf,
    },
    /// Contributor: a job's budget, queue and best verified scores.
    Status {
        #[arg(long)]
        job: String,
    },
    /// Contributor: sweep the untried variants of a file in this checkout and hand the results in.
    Sweep {
        #[arg(long)]
        job: String,
        #[arg(long)]
        variants: PathBuf,
        /// The built checkout to compile in.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[arg(long, default_value_t = 4)]
        jobs: u32,
        /// Run the sweep and print it, but hand nothing in.
        #[arg(long)]
        dry_run: bool,
    },
    /// Contributor: take the next free range of a countable sweep.
    TakeShard {
        #[arg(long)]
        job: String,
        #[arg(long)]
        sweep: String,
        #[arg(long)]
        size: Option<u32>,
    },
    /// Contributor: mark a range you took as done.
    FinishShard {
        #[arg(long)]
        job: String,
        #[arg(long)]
        sweep: String,
        #[arg(long)]
        first: u32,
        #[arg(long)]
        last: u32,
    },
    /// Give a contributor a token for the coordinator. It is shown once and only its hash is kept.
    Token {
        #[arg(long)]
        data: PathBuf,
        #[arg(long)]
        contributor: String,
    },
    /// Take a contributor's token away and drop their rows from every view.
    Revoke {
        #[arg(long)]
        data: PathBuf,
        #[arg(long)]
        contributor: String,
    },
    /// Run the coordinator: jobs from DATA/jobs, the ledger, and the MCP endpoint at /mcp.
    Serve {
        #[arg(long)]
        data: PathBuf,
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
        /// Needed to listen beyond this machine: tokens travel unencrypted unless TLS sits in front.
        #[arg(long)]
        allow_plain_http: bool,
        #[arg(long)]
        judge_command: Option<String>,
        /// Seconds the judge may take on one variant.
        #[arg(long, default_value_t = gate::DEFAULT_JUDGE_SECONDS)]
        judge_seconds: u64,
        /// The most variants one run may send to the judge; the rest stay at review.
        #[arg(long, default_value_t = gate::DEFAULT_JUDGE_LIMIT)]
        judge_limit: u32,
        #[arg(long)]
        clang_format: Option<PathBuf>,
        /// A built checkout for the verifier. Without it nothing is verified.
        #[arg(long)]
        verify_repo: Option<PathBuf>,
        /// Seconds between looks for submitted variants to verify.
        #[arg(long, default_value_t = 30)]
        verify_every: u64,
        #[arg(long, default_value_t = 4)]
        jobs: u32,
        #[arg(long, default_value_t = 900)]
        timeout: u64,
        #[arg(long, default_value = "docker")]
        sandbox: String,
        #[arg(long, default_value = "bw1-swarm-verifier")]
        image: String,
        #[arg(long)]
        mount: Vec<String>,
    },
    /// Maintainer: run the readability gate over verified exact matches and list the candidates.
    Gate {
        #[arg(long)]
        data: PathBuf,
        /// The checkout the edits apply to, at the job's base commit.
        #[arg(long)]
        repo: PathBuf,
        /// Only this job.
        #[arg(long)]
        job: Option<String>,
        /// A program that reads the judge question on standard input and prints a JSON verdict.
        #[arg(long)]
        judge_command: Option<String>,
        /// Seconds the judge may take on one variant.
        #[arg(long, default_value_t = gate::DEFAULT_JUDGE_SECONDS)]
        judge_seconds: u64,
        /// The most variants one run may send to the judge; the rest stay at review.
        #[arg(long, default_value_t = gate::DEFAULT_JUDGE_LIMIT)]
        judge_limit: u32,
        /// clang-format 22, to refuse a variant that breaks a file's formatting.
        #[arg(long)]
        clang_format: Option<PathBuf>,
        /// Judge again variants that already have a verdict.
        #[arg(long)]
        again: bool,
    },
    /// Maintainer: prove that a cleanup of an exact match compiles to the same bytes, then gate it.
    Tidy {
        #[arg(long)]
        data: PathBuf,
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        job: String,
        /// The exact match to clean up: its edit hash, or the start of it.
        #[arg(long)]
        edit_hash: String,
        /// A JSON list of edits `[{file, old, new}]` applied on top of the match.
        #[arg(long)]
        edits: PathBuf,
        #[arg(long, default_value_t = tidy::DEFAULT_MAX_OBJECTS)]
        max_objects: usize,
        #[arg(long, default_value_t = 4)]
        jobs: u32,
        /// Seconds each of the two compile rounds may take.
        #[arg(long, default_value_t = 1800)]
        timeout: u64,
        #[arg(long, default_value = "bw1-swarm-verifier")]
        image: String,
        #[arg(long)]
        mount: Vec<String>,
        #[arg(long)]
        judge_command: Option<String>,
        /// Seconds the judge may take on one variant.
        #[arg(long, default_value_t = gate::DEFAULT_JUDGE_SECONDS)]
        judge_seconds: u64,
        /// The most variants one run may send to the judge; the rest stay at review.
        #[arg(long, default_value_t = gate::DEFAULT_JUDGE_LIMIT)]
        judge_limit: u32,
        #[arg(long)]
        clang_format: Option<PathBuf>,
    },
    /// Recompile submitted variants in a clean checkout and record what they really score.
    Verify {
        #[arg(long)]
        ledger: PathBuf,
        #[arg(long)]
        job: PathBuf,
        #[arg(long)]
        variants: PathBuf,
        /// A built checkout at the job's base commit, with nothing changed.
        #[arg(long)]
        repo: PathBuf,
        #[arg(long, default_value_t = 4)]
        jobs: u32,
        /// Seconds the whole sweep may take before it is killed.
        #[arg(long, default_value_t = 900)]
        timeout: u64,
        /// `docker` runs the sweep in a container with no network; `none` runs it directly.
        #[arg(long, default_value = "docker")]
        sandbox: String,
        #[arg(long, default_value = "bw1-swarm-verifier")]
        image: String,
        /// A directory the build names by absolute path (compilers, tools), mounted read-only.
        #[arg(long)]
        mount: Vec<String>,
    },
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_ledger(path: &Path) -> Result<Vec<Event>, String> {
    ledger::read_file(path)
}

fn append(path: &Path, events: &[Event]) -> Result<(), String> {
    ledger::append_file(path, events)
}

fn load_job(path: &Path) -> Result<job::Job, String> {
    let parsed = job::parse_job(&read(path)?)?;
    let problems = job::check_job(&parsed);
    if problems.is_empty() {
        Ok(parsed)
    } else {
        Err(format!("{}:\n  {}", path.display(), problems.join("\n  ")))
    }
}

fn check_contributor(name: &str) -> Result<(), String> {
    if coordinator::is_github_login(name) {
        Ok(())
    } else {
        Err(format!("contributor must be a GitHub login: {name:?}"))
    }
}

/// Loads a variants file and refuses it whole if any variant fails the name rules or the filter.
fn load_variants(path: &Path) -> Result<Vec<variant::Variant>, String> {
    let variants = variant::parse_variants(&read(path)?)?;
    let problems = coordinator::variant_problems(&variants);
    if problems.is_empty() {
        Ok(variants)
    } else {
        Err(format!("{}:\n  {}", path.display(), problems.join("\n  ")))
    }
}

fn capture(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Process::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if !output.status.success() {
        return Err(format!("{program} {} failed", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Runs a command with its output in a file, and kills it when the time is up.
fn run_limited(command: &[String], cwd: &Path, stdin: Option<&Path>, stdout: &Path, stderr: &Path, limit: Duration) -> Result<Option<i32>, String> {
    let out = fs::File::create(stdout).map_err(|e| format!("{}: {e}", stdout.display()))?;
    let err = fs::File::create(stderr).map_err(|e| format!("{}: {e}", stderr.display()))?;
    let mut child = Process::new(&command[0])
        .args(&command[1..])
        .current_dir(cwd)
        .stdin(match stdin {
            Some(path) => Stdio::from(fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?),
            None => Stdio::null(),
        })
        .stdout(out)
        .stderr(err)
        .spawn()
        .map_err(|e| format!("{}: {e}", command[0]))?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(Some(status.code().unwrap_or(-1)));
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

struct VerifyArgs {
    ledger: PathBuf,
    job: PathBuf,
    variants: PathBuf,
    repo: PathBuf,
    jobs: u32,
    timeout: u64,
    sandbox: String,
    image: String,
    mount: Vec<String>,
}

fn verify_run(args: VerifyArgs) -> Result<(), String> {
    let job = load_job(&args.job)?;
    let variants = variant::parse_variants(&read(&args.variants)?)?;
    let events = read_ledger(&args.ledger)?;
    let selection = verify::select(&events, &job, &variants);
    for skipped in &selection.skipped {
        println!("skipped {:?}: {}", skipped.name, skipped.reason);
    }
    if selection.selected.is_empty() {
        println!("nothing to verify on {}", job.id);
        return Ok(());
    }

    let repo = fs::canonicalize(&args.repo).map_err(|e| format!("{}: {e}", args.repo.display()))?;
    let repo_text = repo.to_str().ok_or("the checkout path is not valid UTF-8")?.to_string();
    let head = capture("git", &["-C", &repo_text, "rev-parse", "HEAD"])?;
    let status = capture("git", &["-C", &repo_text, "status", "--porcelain", "--", "src", "include", "tools"])?;
    let problems = verify::checkout_problems(&head, &status, &job);
    if !problems.is_empty() {
        return Err(format!("{}:\n  {}", repo.display(), problems.join("\n  ")));
    }

    let at = now();
    let scratch = std::env::temp_dir().join(format!("swarm-verify-{}-{at}", std::process::id()));
    let input_dir = scratch.join("in");
    let work_dir = scratch.join("work");
    for dir in [&input_dir, &work_dir] {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let renamed = serde_json::to_string(&verify::renamed(&selection.selected)).map_err(|e| e.to_string())?;
    let variants_path = input_dir.join(verify::VARIANTS_FILE);
    fs::write(&variants_path, renamed).map_err(|e| format!("{}: {e}", variants_path.display()))?;
    let stdout_path = scratch.join("sweep.txt");
    let stderr_path = scratch.join("sweep-errors.txt");
    let sweep_dir = repo.join(verify::SWEEP_WORK_DIR);
    let had_sweep_dir = sweep_dir.exists();
    let limit = Duration::from_secs(args.timeout + 2 * verify::KILL_GRACE_SECONDS);

    let finished = match args.sandbox.as_str() {
        "none" => {
            eprintln!("warning: --sandbox none compiles submitted code with this account's access");
            let path = variants_path.to_str().ok_or("the scratch path is not valid UTF-8")?;
            let command = verify::sweep_command(&job, path, args.jobs, args.timeout);
            run_limited(&command, &repo, None, &stdout_path, &stderr_path, limit)?
        }
        "docker" => {
            let mut mounted = vec![repo_text.clone()];
            mounted.extend(args.mount.iter().cloned());
            if let Some(problem) = mounted.iter().find_map(|path| verify::mount_problem(path)) {
                return Err(problem);
            }
            fs::create_dir_all(&sweep_dir).map_err(|e| format!("{}: {e}", sweep_dir.display()))?;
            let user = format!("{}:{}", capture("id", &["-u"])?.trim(), capture("id", &["-g"])?.trim());
            let name = format!("swarm-verify-{}-{at}", std::process::id());
            let inside = format!("{}/{}", verify::CONTAINER_INPUT_DIR, verify::VARIANTS_FILE);
            let container = verify::Container {
                name: &name,
                image: &args.image,
                repo: &repo_text,
                read_only: &args.mount,
                input_dir: input_dir.to_str().ok_or("the scratch path is not valid UTF-8")?,
                work_dir: work_dir.to_str().ok_or("the scratch path is not valid UTF-8")?,
                work_mount: verify::SWEEP_WORK_DIR,
                overlays: &[],
                user: &user,
                jobs: args.jobs,
            };
            let sweep = verify::sweep_command(&job, &inside, args.jobs, args.timeout);
            let finished = run_limited(&verify::docker_command(&container, &sweep), &repo, None, &stdout_path, &stderr_path, limit)?;
            if finished.is_none() {
                let _ = Process::new("docker").args(["kill", &name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
            finished
        }
        other => return Err(format!("--sandbox must be docker or none, not {other:?}")),
    };

    let size = fs::metadata(&stdout_path).map_or(0, |m| m.len());
    let text = if size <= verify::MAX_OUTPUT_BYTES { read(&stdout_path) } else { Err("the sweep printed too much".into()) };
    if args.sandbox == "none" && !had_sweep_dir {
        let _ = fs::remove_dir_all(&sweep_dir);
    } else if !had_sweep_dir && verify::is_empty_dir(&sweep_dir) {
        let _ = fs::remove_dir(&sweep_dir);
    }
    let complaints: Vec<String> = fs::read_to_string(&stderr_path)
        .unwrap_or_default()
        .lines()
        .take(verify::OPERATOR_STDERR_LINES)
        .map(|line| line.chars().take(verify::OPERATOR_STDERR_WIDTH).collect())
        .collect();
    let _ = fs::remove_dir_all(&scratch);
    let Some(code) = finished else {
        return Err(format!("the sweep ran past {} seconds and was killed; nothing recorded", args.timeout));
    };
    if code == verify::TIMEOUT_STATUS {
        return Err(format!("the sweep ran past {} seconds and was stopped; nothing recorded", args.timeout));
    }
    if code != 0 {
        for line in &complaints {
            eprintln!("sweep: {line}");
        }
        return Err(format!("the sweep exited with status {code}; nothing recorded"));
    }
    let output = sweep::parse_sweep_output(&text?).map_err(|e| format!("could not read the sweep's output: {e}"))?;
    let outcome = verify::outcome(&output, &selection.selected, &job, now());
    append(&args.ledger, &outcome.events)?;
    println!("verified {} variant(s) on {}: {} compiled, {} failed to compile", outcome.events.len(), job.id, outcome.compiled, outcome.failed);
    if !outcome.silent.is_empty() {
        println!("{} variant(s) got no result and stay unverified", outcome.silent.len());
    }
    Ok(())
}

struct UnitJobArgs {
    repo: PathBuf,
    sources: Vec<String>,
    out: PathBuf,
    id: Option<String>,
    report: Option<PathBuf>,
    budget: u32,
    class: String,
    replace: bool,
}

fn write_unit_jobs(args: UnitJobArgs) -> Result<(), String> {
    if args.id.is_some() && args.sources.len() != 1 {
        return Err("--id names one job, so give one --source".to_string());
    }
    let class: job::DifferenceClass =
        serde_json::from_value(serde_json::Value::String(args.class.clone())).map_err(|_| format!("no class {:?}", args.class))?;
    let repo_text = args.repo.to_str().ok_or("the checkout path is not valid UTF-8")?;
    let head = capture("git", &["-C", repo_text, "rev-parse", "HEAD"])?;
    let report = read(&args.report.clone().unwrap_or_else(|| args.repo.join(unit::REPORT_PATH)))?;
    let mut written = Vec::new();
    for source in &args.sources {
        let found = unit::unit_functions(&report, source)?;
        let id = args.id.clone().unwrap_or_else(|| unit::default_id(source));
        if found.unnamed > 0 {
            println!("{source}: {} unmatched function(s) have no name yet (fn_...) and are left out", found.unnamed);
        }
        if found.unmatched.is_empty() {
            println!("{source}: none of its {} function(s) is left for a job; no job written", found.total);
            continue;
        }
        let job = unit::unit_job(&id, source, &head, class, args.budget, found.unmatched);
        let problems = job::check_job(&job);
        if !problems.is_empty() {
            return Err(format!("{source}:\n  {}", problems.join("\n  ")));
        }
        let path = args.out.join(format!("{id}.json"));
        if path.exists() && !args.replace {
            return Err(format!("{} is already there; pass --replace or another --id", path.display()));
        }
        written.push((path, job, found.total, found.ambiguous));
    }
    fs::create_dir_all(&args.out).map_err(|e| format!("{}: {e}", args.out.display()))?;
    for (path, job, total, ambiguous) in written {
        let text = serde_json::to_string_pretty(&job).map_err(|e| e.to_string())?;
        fs::write(&path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
        println!("{}: {} of {total} function(s) of {} left to match, at {}", job.id, job.functions.len(), job.source, &job.base_commit[..12]);
        for name in ambiguous {
            println!("  left out, its name is part of another function's: {name}");
        }
    }
    Ok(())
}

fn ago(at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(at);
    match seconds {
        0..=119 => format!("{seconds}s ago"),
        120..=7199 => format!("{}m ago", seconds / 60),
        7200..=172_799 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

fn show_overview(data: &Path) -> Result<(), String> {
    let rows = Coordinator::new(data).overview()?;
    if rows.is_empty() {
        println!("no jobs");
    }
    let at = now();
    for row in rows {
        let total = row.job.functions.len();
        let score = row.mean_score.map_or("no verified scores".to_string(), |mean| format!("mean best score {mean:.2}"));
        println!("{:<7} p{:<3} {}  {}", row.direction.state.name(), row.direction.priority, row.job.id, row.job.source);
        println!("    {} of {total} function(s) matched, {score}", total - row.left);
        println!("    {} of {} variants spent, {} waiting for the verifier", row.spent, row.job.budget, row.waiting);
        if !row.direction.assigned.is_empty() {
            println!("    assigned to: {}", row.direction.assigned.join(", "));
        }
        let mut active: Vec<(String, u64)> = row.active.into_iter().collect();
        active.sort_by(|a, b| b.1.cmp(&a.1));
        if !active.is_empty() {
            let list: Vec<String> = active.iter().map(|(login, last)| format!("{login} ({})", ago(*last, at))).collect();
            println!("    worked by: {}", list.join(", "));
        }
    }
    Ok(())
}

fn connect() -> Result<Client, String> {
    let variable = |name: &str| std::env::var(name).unwrap_or_default();
    let url = variable(client::URL_VARIABLE);
    let url = if url.is_empty() { client::DEFAULT_URL.to_string() } else { url };
    Client::new(&url, &variable(client::TOKEN_VARIABLE), variable(client::PLAIN_HTTP_VARIABLE) == "1")
}

fn show_status(client: &Client, job: &str) -> Result<(), String> {
    let status = client.call("job_status", &serde_json::json!({ "job": job }))?;
    let number = |name: &str| status.get(name).and_then(serde_json::Value::as_u64).unwrap_or(0);
    let budget = status.pointer("/job/budget").and_then(serde_json::Value::as_u64).unwrap_or(0);
    println!("{job}: {} of {budget} variants spent, {} waiting for the verifier", number("spent"), number("waiting_for_verifier"));
    if let Some(direction) = status.get("direction") {
        println!("{}", client::direction_line(direction));
    }
    let best = status.get("verified_best").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    if best.is_empty() {
        println!("no verified results yet");
    }
    for row in best {
        let text = |name: &str| row.get(name).and_then(serde_json::Value::as_str).unwrap_or("").to_string();
        let score = row.get("score").and_then(serde_json::Value::as_f64).map_or("  ----".to_string(), |s| format!("{s:6.2}"));
        let exact = if row.get("exact").and_then(serde_json::Value::as_bool).unwrap_or(false) { "=" } else { " " };
        let hash = text("edit_hash");
        let readability = row.pointer("/readability/verdict").and_then(serde_json::Value::as_str).unwrap_or("not gated");
        println!("{score} {exact} {}  {}  {}  readability: {readability}", &hash[..16.min(hash.len())], text("contributor"), text("function"));
    }
    Ok(())
}

fn show_job(job: &job::Job, direction: &serde_json::Value) {
    let class = serde_json::to_value(job.class).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    println!("{}  {}  [{}]  budget {}  at {}", job.id, job.source, class, job.budget, &job.base_commit[..12.min(job.base_commit.len())]);
    println!("    {}", client::direction_line(direction));
    let left: Vec<&str> = direction.get("functions_left").and_then(serde_json::Value::as_array).map(|list| list.iter().filter_map(serde_json::Value::as_str).collect()).unwrap_or_default();
    if left.len() == job.functions.len() || direction.is_null() {
        println!("    functions: {}", job.functions.join(", "));
    } else {
        println!("    functions left: {}", left.join(", "));
    }
    for sweep in &job.sweeps {
        println!("    countable sweep: {} ({} to {})", sweep.name, sweep.first, sweep.last);
    }
}

fn sweep_and_submit(job_id: &str, variants_path: &Path, repo: &Path, jobs: u32, dry_run: bool) -> Result<(), String> {
    let variants = load_variants(variants_path)?;
    let client = connect()?;
    let (job, direction) =
        client.listing()?.into_iter().find(|(job, _)| job.id == job_id).ok_or(format!("no job {job_id:?}; run `swarm jobs`"))?;
    let open = direction.get("state").and_then(serde_json::Value::as_str).is_none_or(|state| state == "open");
    let yours = direction.get("yours").and_then(serde_json::Value::as_bool).unwrap_or(true);
    let workable = open && yours;
    if !dry_run && !workable {
        return Err(format!("{job_id} is not yours to work on now ({}); run `swarm next`", client::direction_line(&direction)));
    }
    let repo_text = repo.to_str().ok_or("the checkout path is not valid UTF-8")?;
    let head = capture("git", &["-C", repo_text, "rev-parse", "HEAD"])?;
    let status = capture("git", &["-C", repo_text, "status", "--porcelain", "--", "src", "include"])?;
    let problems = client::checkout_problems(&head, &status, &job);
    if !problems.is_empty() {
        return Err(problems.join("\n  "));
    }
    let untried = client.untried(&job.id, &variants)?;
    println!("{} of {} variant(s) are untried on {}", untried.len(), variants.len(), job.id);
    if untried.is_empty() {
        return Ok(());
    }
    let scratch = std::env::temp_dir().join(format!("swarm-sweep-{}-{}", std::process::id(), now()));
    fs::create_dir_all(&scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    let list_path = scratch.join("variants.json");
    let list = serde_json::to_string(&untried).map_err(|e| e.to_string())?;
    fs::write(&list_path, list).map_err(|e| format!("{}: {e}", list_path.display()))?;
    let command = client::sweep_command(&job, list_path.to_str().ok_or("the scratch path is not valid UTF-8")?, jobs);
    let ran = Process::new(&command[0]).args(&command[1..]).current_dir(repo).stdin(Stdio::null()).stderr(Stdio::inherit()).output();
    let _ = fs::remove_dir_all(&scratch);
    let ran = ran.map_err(|e| format!("{}: {e}", command[0]))?;
    let output = String::from_utf8_lossy(&ran.stdout).into_owned();
    print!("{output}");
    if !ran.status.success() {
        return Err("the sweep failed; nothing handed in".to_string());
    }
    if dry_run {
        println!("dry run: nothing handed in");
        return Ok(());
    }
    let answer = client.call("submit", &serde_json::json!({ "job": job.id, "variants": untried, "sweep_output": output }))?;
    let number = |name: &str| answer.get(name).and_then(serde_json::Value::as_u64).unwrap_or(0);
    println!("handed in {} variant(s); {} left in the job's budget. Only the verifier's scores count: run `swarm status --job {}` shortly.", number("recorded"), number("budget_left"), job.id);
    Ok(())
}

const HTTP_WORKERS: usize = 4;
const VERIFY_TRIES: u32 = 3;

fn answer(request: tiny_http::Request, status: u16, body: String) {
    let kind = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).expect("a fixed header");
    let _ = request.respond(tiny_http::Response::from_string(body).with_status_code(status).with_header(kind));
}

fn refuse(request: tiny_http::Request, status: u16, why: &str) {
    answer(request, status, serde_json::json!({ "error": why }).to_string());
}

fn header<'a>(request: &'a tiny_http::Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

fn handle(coordinator: &Coordinator, mut request: tiny_http::Request) {
    let path = request.url().split('?').next().unwrap_or("").to_string();
    if path == "/healthz" {
        return answer(request, 200, "{\"ok\":true}".to_string());
    }
    if path != "/mcp" {
        return refuse(request, 404, "not found");
    }
    if *request.method() != tiny_http::Method::Post {
        return refuse(request, 405, "POST only");
    }
    if header(&request, "Origin").is_some() {
        return refuse(request, 403, "browsers are not served");
    }
    let token = header(&request, "Authorization").and_then(|value| value.strip_prefix("Bearer "));
    let Some(contributor) = token.and_then(|token| coordinator.authenticate(token)) else {
        return refuse(request, 401, "a valid token is required");
    };
    if request.body_length().is_some_and(|length| length > coordinator::MAX_BODY_BYTES) {
        return refuse(request, 413, "request too large");
    }
    let mut body = String::new();
    let limit = coordinator::MAX_BODY_BYTES as u64 + 1;
    let read = request.as_reader().take(limit).read_to_string(&mut body);
    if read.is_err() || body.len() > coordinator::MAX_BODY_BYTES {
        return refuse(request, 400, "unreadable or oversized request");
    }
    match coordinator.rpc(&contributor, &body, now()) {
        Some(text) => answer(request, 200, text),
        None => {
            let _ = request.respond(tiny_http::Response::empty(202));
        }
    }
}

struct GateSettings {
    judge_command: Option<String>,
    judge_seconds: u64,
    judge_limit: u32,
    clang_format: Option<PathBuf>,
}

/// Whether clang-format accepts every file of a tree written from `texts`.
fn well_formatted(clang_format: &Path, repo: &Path, scratch: &Path, texts: &[(&str, &str)]) -> Result<bool, String> {
    let _ = fs::remove_dir_all(scratch);
    fs::create_dir_all(scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    fs::copy(repo.join(".clang-format"), scratch.join(".clang-format")).map_err(|e| format!(".clang-format: {e}"))?;
    let mut command = vec![clang_format.display().to_string(), "--dry-run".into(), "-Werror".into(), "--style=file".into()];
    for (file, text) in texts {
        let path = scratch.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::write(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        command.push(file.to_string());
    }
    let limit = Duration::from_secs(gate::FORMAT_SECONDS);
    let code = run_limited(&command, scratch, None, &scratch.join(".out"), &scratch.join(".err"), limit)?;
    Ok(code == Some(0))
}

fn ask_judge(settings: &GateSettings, command: &str, scratch: &Path, job: &job::Job, changes: &[gate::FileChange]) -> gate::Judge {
    let parts: Vec<String> = command.split_whitespace().map(str::to_string).collect();
    let (question, reply) = (scratch.join("judge-in.json"), scratch.join("judge-out.json"));
    if parts.is_empty() || fs::create_dir_all(scratch).is_err() || fs::write(&question, gate::judge_input(&job.source, &job.functions, changes)).is_err() {
        return gate::Judge::Unusable;
    }
    let limit = Duration::from_secs(settings.judge_seconds);
    let finished = run_limited(&parts, scratch, Some(&question), &reply, &scratch.join("judge-err.txt"), limit);
    let small = fs::metadata(&reply).is_ok_and(|m| m.len() <= gate::MAX_JUDGE_OUTPUT_BYTES);
    match (finished, small) {
        (Ok(Some(0)), true) => gate::parse_judge(&fs::read_to_string(&reply).unwrap_or_default()),
        _ => {
            let complaints = fs::read_to_string(scratch.join("judge-err.txt")).unwrap_or_default();
            for line in complaints.lines().rev().take(verify::OPERATOR_STDERR_LINES).collect::<Vec<_>>().into_iter().rev() {
                eprintln!("judge: {}", line.chars().take(verify::OPERATOR_STDERR_WIDTH).collect::<String>());
            }
            gate::Judge::Unusable
        }
    }
}

/// Gates every verified exact match that has no verdict yet. `show` prints the maintainer's report.
fn gate_run(coordinator: &Coordinator, repo: &Path, only: Option<&str>, settings: &GateSettings, again: bool, show: bool) -> Result<(), String> {
    let repo = fs::canonicalize(repo).map_err(|e| format!("{}: {e}", repo.display()))?;
    let repo_text = repo.to_str().ok_or("the checkout path is not valid UTF-8")?.to_string();
    let mac_symbols = fs::read(repo.join("config/BW1M119/symbols.txt")).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let read_source = |file: &str| fs::read(repo.join(file)).ok().map(|bytes| bytes.iter().map(|b| *b as char).collect::<String>());
    let mut judged = 0;
    for job in coordinator.jobs()?.into_iter().filter(|job| only.is_none_or(|id| id == job.id)) {
        let events = read_ledger(&coordinator.ledger_path())?;
        let known = ledger::gate_verdicts(&events, &job.id);
        let unchanged = variant::edit_hash(&[]);
        let matches: Vec<String> = ledger::exact_matches(&events, &job.id).into_iter().filter(|hash| *hash != unchanged).collect();
        let waiting: Vec<&String> = matches.iter().filter(|hash| again || !known.contains_key(*hash)).collect();
        if !waiting.is_empty() {
            let head = capture("git", &["-C", &repo_text, "rev-parse", "HEAD"])?;
            let status = capture("git", &["-C", &repo_text, "status", "--porcelain", "--", "src", "include", "config"])?;
            let problems = verify::checkout_problems(&head, &status, &job);
            if !problems.is_empty() {
                return Err(format!("{}:\n  {}", repo.display(), problems.join("\n  ")));
            }
        }
        if show {
            println!("{}: {} exact match(es), {} to gate", job.id, matches.len(), waiting.len());
        }
        for edit_hash in waiting {
            let Some(edits) = coordinator.stored_edits(&job.id, edit_hash) else {
                eprintln!("gate: no stored edits for {edit_hash} on {}", job.id);
                continue;
            };
            let scratch = std::env::temp_dir().join(format!("swarm-gate-{}-{}", std::process::id(), now()));
            let (verdict, rules, findings) = match gate::apply(&edits, read_source) {
                Err(message) => {
                    eprintln!("gate: {edit_hash}: {message}");
                    continue;
                }
                Ok(changes) => {
                    let mut findings = gate::check(&changes, mac_symbols.as_deref());
                    if let Some(clang_format) = &settings.clang_format {
                        let before: Vec<(&str, &str)> = changes.iter().map(|c| (c.file.as_str(), c.before.as_str())).collect();
                        let after: Vec<(&str, &str)> = changes.iter().map(|c| (c.file.as_str(), c.after.as_str())).collect();
                        if well_formatted(clang_format, &repo, &scratch, &before)? && !well_formatted(clang_format, &repo, &scratch, &after)? {
                            let file = changes.iter().map(|c| c.file.as_str()).collect::<Vec<_>>().join(", ");
                            findings.push(gate::Finding { rule: gate::FORMAT, level: gate::Level::Refuse, file, line: "clang-format would change this".into() });
                        }
                    }
                    let refused = findings.iter().any(|finding| finding.level == gate::Level::Refuse);
                    let judge = match &settings.judge_command {
                        Some(command) if !refused && judged < settings.judge_limit => {
                            judged += 1;
                            ask_judge(settings, command, &scratch, &job, &changes)
                        }
                        _ => gate::Judge::NotRun,
                    };
                    let (verdict, rules) = gate::verdict(&findings, &judge);
                    (verdict, rules, findings)
                }
            };
            let _ = fs::remove_dir_all(&scratch);
            append(&coordinator.ledger_path(), &[Event::Gated { at: now(), job: job.id.clone(), edit_hash: edit_hash.clone(), verdict: verdict.to_string(), rules: rules.clone() }])?;
            if show {
                println!("  {verdict:<8} {}  {}", &edit_hash[..16], rules.join(", "));
                for finding in &findings {
                    println!("           [{}] {}: {}", finding.rule, finding.file, finding.line);
                }
            } else {
                println!("gate: {} {} {verdict}", job.id, &edit_hash[..16]);
            }
        }
        if show {
            let events = read_ledger(&coordinator.ledger_path())?;
            let verdicts = ledger::gate_verdicts(&events, &job.id);
            for (wanted, label) in [(gate::PASS, "ready to tidy into a pull request"), (gate::REVIEW, "needs your eyes")] {
                for hash in matches.iter().filter(|hash| verdicts.get(*hash).is_some_and(|(v, _)| v == wanted)) {
                    println!("  candidate ({label}): {}", coordinator.edits_path(&job.id, hash).display());
                }
            }
        }
    }
    Ok(())
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| *byte as char).collect()
}

fn from_latin1(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u32 as u8).collect()
}

/// Copies a folder to `to`, and collects the text of its C and C++ files under `prefix/...`.
fn copy_tree(from: &Path, to: &Path, prefix: &str, texts: &mut BTreeMap<String, String>) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let (source, target, inside) = (entry.path(), to.join(&name), format!("{prefix}/{name}"));
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            copy_tree(&source, &target, &inside, texts)?;
        } else if kind.is_file() {
            let bytes = fs::read(&source).map_err(|e| format!("{}: {e}", source.display()))?;
            fs::write(&target, &bytes).map_err(|e| format!("{}: {e}", target.display()))?;
            if [".cpp", ".c", ".h", ".inl"].iter().any(|ext| name.ends_with(ext)) {
                texts.insert(inside, latin1(&bytes));
            }
        }
    }
    Ok(())
}

struct TidyArgs {
    data: PathBuf,
    repo: PathBuf,
    job: String,
    edit_hash: String,
    edits: PathBuf,
    max_objects: usize,
    jobs: u32,
    timeout: u64,
    image: String,
    mount: Vec<String>,
    gate: GateSettings,
}

fn tidy_run(args: TidyArgs) -> Result<(), String> {
    let coordinator = Coordinator::new(&args.data);
    let job = coordinator.jobs()?.into_iter().find(|job| job.id == args.job).ok_or(format!("no job {:?}", args.job))?;
    let events = read_ledger(&coordinator.ledger_path())?;
    let matches: Vec<String> =
        ledger::exact_matches(&events, &job.id).into_iter().filter(|hash| hash.starts_with(&args.edit_hash)).collect();
    let [from] = matches.as_slice() else {
        return Err(format!("{} exact match(es) on {} start with {:?}; one is needed", matches.len(), job.id, args.edit_hash));
    };
    let match_edits = coordinator.stored_edits(&job.id, from).ok_or("the match's edits are not stored")?;
    let tidy_edits: Vec<variant::Edit> =
        serde_json::from_str(&read(&args.edits)?).map_err(|e| format!("{}: {e}", args.edits.display()))?;
    let composed: Vec<variant::Edit> = match_edits.iter().chain(&tidy_edits).cloned().collect();
    if let Some(found) = filter::check_edits(&composed).first() {
        return Err(format!("refused by the edit filter: [{}] {}", found.rule, found.detail));
    }
    let edit_hash = variant::edit_hash(&composed);

    let repo = fs::canonicalize(&args.repo).map_err(|e| format!("{}: {e}", args.repo.display()))?;
    let repo_text = repo.to_str().ok_or("the checkout path is not valid UTF-8")?.to_string();
    let mut mounted = vec![repo_text.clone()];
    mounted.extend(args.mount.iter().cloned());
    if let Some(problem) = mounted.iter().find_map(|path| verify::mount_problem(path)) {
        return Err(problem);
    }
    let head = capture("git", &["-C", &repo_text, "rev-parse", "HEAD"])?;
    let status = capture("git", &["-C", &repo_text, "status", "--porcelain", "--", "src", "include", "tools", "config"])?;
    let problems = verify::checkout_problems(&head, &status, &job);
    if !problems.is_empty() {
        return Err(format!("{}:\n  {}", repo.display(), problems.join("\n  ")));
    }

    let at = now();
    let scratch = std::env::temp_dir().join(format!("swarm-tidy-{}-{at}", std::process::id()));
    let mut matched = BTreeMap::new();
    for dir in tidy::SOURCE_DIRS {
        copy_tree(&repo.join(dir), &scratch.join(dir), dir, &mut matched)?;
    }
    let mut edited = tidy::apply(&mut matched, &match_edits)?;
    let mut tidied = matched.clone();
    let cleaned = tidy::apply(&mut tidied, &tidy_edits)?;
    edited.extend(cleaned.iter().cloned());
    let configured = tidy::configured_sources(&read(&repo.join("objdiff.json"))?)?;
    let mut sources: BTreeSet<String> = tidy::IncludeGraph::build(&matched).consumers(&configured, &edited);
    sources.extend(tidy::IncludeGraph::build(&tidied).consumers(&configured, &edited));
    sources.insert(job.source.clone());
    if sources.len() > args.max_objects {
        let _ = fs::remove_dir_all(&scratch);
        return Err(format!("the cleanup reaches {} objects; pass --max-objects {} to compile them all twice", sources.len(), sources.len()));
    }
    println!("{}: cleaning up {} with {} edit(s); {} object(s) could change", job.id, &from[..16], tidy_edits.len(), sources.len());

    let write = |files: &BTreeMap<String, String>, which: &BTreeSet<String>| -> Result<(), String> {
        for file in which {
            let path = scratch.join(file);
            fs::write(&path, from_latin1(&files[file])).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    };
    let (input_dir, work_dir) = (scratch.join("in"), scratch.join("check"));
    for dir in [&input_dir, &work_dir] {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(input_dir.join(tidy::CHECK_SCRIPT_NAME), tidy::CHECK_SCRIPT).map_err(|e| format!("{}: {e}", input_dir.display()))?;
    let check_dir = repo.join(tidy::CHECK_WORK_DIR);
    let had_check_dir = check_dir.exists();
    fs::create_dir_all(&check_dir).map_err(|e| format!("{}: {e}", check_dir.display()))?;
    let scratch_text = scratch.to_str().ok_or("the scratch path is not valid UTF-8")?.to_string();
    let overlays: Vec<(String, String)> = tidy::SOURCE_DIRS.iter().map(|dir| (format!("{scratch_text}/{dir}"), dir.to_string())).collect();
    let user = format!("{}:{}", capture("id", &["-u"])?.trim(), capture("id", &["-g"])?.trim());
    let limit = Duration::from_secs(args.timeout + 2 * verify::KILL_GRACE_SECONDS);
    let round = |label: &str, command: Vec<String>| -> Result<(Option<i32>, String), String> {
        let name = format!("swarm-tidy-{}-{at}-{label}", std::process::id());
        let container = verify::Container {
            name: &name,
            image: &args.image,
            repo: &repo_text,
            read_only: &args.mount,
            input_dir: &format!("{scratch_text}/in"),
            work_dir: &format!("{scratch_text}/check"),
            work_mount: tidy::CHECK_WORK_DIR,
            overlays: &overlays,
            user: &user,
            jobs: args.jobs,
        };
        let (out, err) = (scratch.join(format!("{label}.txt")), scratch.join(format!("{label}-errors.txt")));
        let code = run_limited(&verify::docker_command(&container, &command), &repo, None, &out, &err, limit)?;
        if code.is_none() {
            let _ = Process::new("docker").args(["kill", &name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        let text = fs::read_to_string(&out).unwrap_or_default() + &fs::read_to_string(&err).unwrap_or_default();
        Ok((code, text))
    };
    let outcome = (|| {
        write(&matched, &edited)?;
        let (code, text) = round("snapshot", tidy::snapshot_command(&sources, args.timeout))?;
        if code != Some(0) {
            return Err(format!("the match itself did not compile cleanly for the snapshot:\n{}", text.lines().take(12).collect::<Vec<_>>().join("\n")));
        }
        write(&tidied, &cleaned)?;
        round("compare", tidy::compare_command(args.timeout))
    })();
    if !had_check_dir && verify::is_empty_dir(&check_dir) {
        let _ = fs::remove_dir(&check_dir);
    }
    let _ = fs::remove_dir_all(&scratch);
    let (code, text) = outcome?;
    let comparison = tidy::parse_comparison(text.lines().filter(|line| line.contains("identical") || line.contains("DIFFERS") || line.contains("COMPILE FAILED")).collect::<Vec<_>>().join("\n").as_str());
    if !tidy::proven(code, &comparison, sources.len()) {
        for line in text.lines().filter(|line| !line.ends_with("identical")).take(30) {
            println!("  {line}");
        }
        return Err(format!("not proven: {} of {} object(s) identical; nothing recorded", comparison.identical, sources.len()));
    }
    coordinator.store_edits(&job.id, &edit_hash, &composed)?;
    append(&coordinator.ledger_path(), &[Event::Tidied { at: now(), job: job.id.clone(), from: from.clone(), edit_hash: edit_hash.clone(), objects: sources.len() as u32 }])?;
    println!("proven: all {} object(s) are byte-identical. The cleaned-up variant is {}", sources.len(), &edit_hash[..16]);
    gate_run(&coordinator, &repo, Some(&job.id), &args.gate, false, true)
}

struct VerifySettings {
    repo: PathBuf,
    every: u64,
    jobs: u32,
    timeout: u64,
    sandbox: String,
    image: String,
    mount: Vec<String>,
    gate: GateSettings,
}

/// One pass of the verifier over every job's waiting variants.
fn verify_waiting(coordinator: &Coordinator, settings: &VerifySettings, tries: &mut HashMap<String, u32>) -> Result<(), String> {
    for job in coordinator.jobs()? {
        let events = read_ledger(&coordinator.ledger_path())?;
        let unchanged = variant::edit_hash(&[]);
        let mut variants = Vec::new();
        let mut any = false;
        for edit_hash in ledger::unverified(&events, &job.id) {
            let seen = tries.entry(format!("{}/{edit_hash}", job.id)).or_insert(0);
            if *seen >= VERIFY_TRIES {
                continue;
            }
            *seen += 1;
            any = true;
            if edit_hash == unchanged {
                continue;
            }
            match coordinator.stored_edits(&job.id, &edit_hash) {
                Some(edits) => variants.push(variant::Variant { name: format!("q{}", variants.len()), edits }),
                None => eprintln!("verifier: no stored edits for {edit_hash} on {}", job.id),
            }
        }
        if !any {
            continue;
        }
        let scratch = std::env::temp_dir().join(format!("swarm-queue-{}-{}", std::process::id(), now()));
        fs::create_dir_all(&scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
        let job_path = scratch.join("job.json");
        let variants_path = scratch.join("variants.json");
        let written = fs::write(&job_path, serde_json::to_string(&job).map_err(|e| e.to_string())?)
            .and_then(|()| fs::write(&variants_path, serde_json::to_string(&variants).unwrap_or_default()));
        let outcome = written.map_err(|e| e.to_string()).and_then(|()| {
            verify_run(VerifyArgs {
                ledger: coordinator.ledger_path(),
                job: job_path,
                variants: variants_path,
                repo: settings.repo.clone(),
                jobs: settings.jobs,
                timeout: settings.timeout,
                sandbox: settings.sandbox.clone(),
                image: settings.image.clone(),
                mount: settings.mount.clone(),
            })
        });
        let _ = fs::remove_dir_all(&scratch);
        if let Err(message) = outcome {
            eprintln!("verifier: {}: {message}", job.id);
        }
    }
    Ok(())
}

fn serve(data: PathBuf, bind: String, allow_plain_http: bool, verifier: Option<VerifySettings>) -> Result<(), String> {
    let local = bind.starts_with("127.0.0.1:") || bind.starts_with("localhost:") || bind.starts_with("[::1]:");
    if !local && !allow_plain_http {
        return Err(format!("{bind} is reachable from other machines and this server speaks plain HTTP; put TLS in front and pass --allow-plain-http"));
    }
    let coordinator = Arc::new(Coordinator::new(&data));
    let jobs = coordinator.jobs()?;
    let server = Arc::new(tiny_http::Server::http(&bind).map_err(|e| format!("{bind}: {e}"))?);
    println!("coordinator on http://{bind}/mcp with {} job(s)", jobs.len());
    let mut workers = Vec::new();
    for _ in 0..HTTP_WORKERS {
        let (server, coordinator) = (Arc::clone(&server), Arc::clone(&coordinator));
        workers.push(std::thread::spawn(move || {
            while let Ok(request) = server.recv() {
                handle(&coordinator, request);
            }
        }));
    }
    match verifier {
        Some(settings) => {
            println!("verifier on, checkout {}", settings.repo.display());
            let mut tries = HashMap::new();
            loop {
                if let Err(message) = verify_waiting(&coordinator, &settings, &mut tries) {
                    eprintln!("verifier: {message}");
                }
                if let Err(message) = gate_run(&coordinator, &settings.repo, None, &settings.gate, false, false) {
                    eprintln!("gate: {message}");
                }
                std::thread::sleep(Duration::from_secs(settings.every.max(1)));
            }
        }
        None => {
            println!("verifier off: submissions will wait");
            for worker in workers {
                let _ = worker.join();
            }
            Ok(())
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::JobCheck { job } => {
            let parsed = load_job(&job)?;
            println!("{}: ok ({} function(s), budget {})", parsed.id, parsed.functions.len(), parsed.budget);
        }
        Command::VariantsCheck { variants } => {
            for item in load_variants(&variants)? {
                println!("{}  {}", &variant::edit_hash(&item.edits)[..16], item.name);
            }
        }
        Command::Record { ledger: path, job, contributor, variants, sweep_output } => {
            check_contributor(&contributor)?;
            let job = load_job(&job)?;
            let variants = load_variants(&variants)?;
            let output = sweep::parse_sweep_output(&read(&sweep_output)?)?;
            let events = read_ledger(&path)?;
            let submission = coordinator::attempts(&events, &job, &contributor, &variants, &output, now())?;
            append(&path, &submission.events)?;
            println!("recorded {} attempt(s) on {}", submission.events.len(), job.id);
            if !submission.repeated.is_empty() {
                println!("already tried, so not recorded: {}", submission.repeated.join(", "));
            }
            if !submission.missing.is_empty() {
                println!("not in the sweep output, so not recorded: {}", submission.missing.join(", "));
            }
        }
        Command::Board { ledger: path, job } => {
            let events = read_ledger(&path)?;
            let board = ledger::leaderboard(&events, &job);
            if board.is_empty() {
                println!("no verified results for {job}");
            }
            for (function, standing) in board {
                let score = standing.score.map_or("  ----".to_string(), |s| format!("{s:6.2}"));
                let exact = if standing.exact { "=" } else { " " };
                println!("{score} {exact} {}  {}  {function}", &standing.edit_hash[..16.min(standing.edit_hash.len())], standing.contributor);
            }
            let waiting = ledger::unverified(&events, &job).len();
            if waiting > 0 {
                println!("{waiting} submitted variant(s) wait for the verifier");
            }
        }
        Command::Untried { ledger: path, job, variants } => {
            let tried = ledger::tried(&read_ledger(&path)?, &job);
            for item in load_variants(&variants)? {
                if !tried.contains(&variant::edit_hash(&item.edits)) {
                    println!("{}", item.name);
                }
            }
        }
        Command::Lease { ledger: path, job, sweep, contributor, size, ttl } => {
            check_contributor(&contributor)?;
            let job = load_job(&job)?;
            let range = job.sweeps.iter().find(|s| s.name == sweep).ok_or(format!("job {} has no sweep {sweep:?}", job.id))?;
            let shards = ledger::split(range.first, range.last, size);
            let at = now();
            let events = read_ledger(&path)?;
            match ledger::next_shard(&events, &job.id, &sweep, &shards, at) {
                Some(shard) => {
                    append(&path, &[Event::Leased { at, contributor, job: job.id, sweep, shard, ttl }])?;
                    println!("{} {}", shard.first, shard.last);
                }
                None => println!("no free shard"),
            }
        }
        Command::Jobs => {
            for (job, direction) in connect()?.listing()? {
                show_job(&job, &direction);
            }
        }
        Command::Next => {
            let answer = connect()?.call("next_job", &serde_json::json!({}))?;
            match serde_json::from_value::<Option<job::Job>>(answer.get("job").cloned().unwrap_or_default()) {
                Ok(Some(job)) => show_job(&job, answer.get("direction").unwrap_or(&serde_json::Value::Null)),
                Ok(None) => println!("no job for you now: everything is matched, spent, paused or assigned to others"),
                Err(e) => return Err(format!("unreadable answer: {e}")),
            }
        }
        Command::JobForUnit { repo, source, out, id, report, budget, class, replace } => {
            write_unit_jobs(UnitJobArgs { repo, sources: source, out, id, report, budget, class, replace })?;
        }
        Command::SetJob { data, job, state, priority, assign, unassign } => {
            let state = match state {
                Some(text) => Some(ledger::JobState::parse(&text).ok_or(format!("state must be open, paused or closed, not {text:?}"))?),
                None => None,
            };
            let assigned = match (assign, unassign) {
                (Some(list), _) => Some(list.split(',').map(|login| login.trim().to_string()).filter(|login| !login.is_empty()).collect::<Vec<_>>()),
                (None, true) => Some(Vec::new()),
                (None, false) => None,
            };
            if assigned.as_ref().is_some_and(Vec::is_empty) && !unassign {
                return Err("--assign needs at least one login; use --unassign to free the job".to_string());
            }
            let now_is = Coordinator::new(&data).direct(&job, state, priority, assigned, now())?;
            let who = if now_is.assigned.is_empty() { "anyone".to_string() } else { now_is.assigned.join(", ") };
            println!("{job}: {}, priority {}, for {who}", now_is.state.name(), now_is.priority);
        }
        Command::Overview { data } => show_overview(&data)?,
        Command::Status { job } => show_status(&connect()?, &job)?,
        Command::Sweep { job, variants, repo, jobs, dry_run } => sweep_and_submit(&job, &variants, &repo, jobs, dry_run)?,
        Command::TakeShard { job, sweep, size } => {
            let mut arguments = serde_json::json!({ "job": job, "sweep": sweep });
            if let Some(size) = size {
                arguments["size"] = size.into();
            }
            let answer = connect()?.call("lease_shard", &arguments)?;
            match (answer.pointer("/shard/first"), answer.pointer("/shard/last")) {
                (Some(first), Some(last)) => println!("{first} {last}"),
                _ => println!("no free range"),
            }
        }
        Command::FinishShard { job, sweep, first, last } => {
            connect()?.call("finish_shard", &serde_json::json!({ "job": job, "sweep": sweep, "first": first, "last": last }))?;
            println!("finished {first} {last}");
        }
        Command::Token { data, contributor } => {
            let mut random = [0u8; coordinator::TOKEN_BYTES];
            getrandom::getrandom(&mut random).map_err(|e| format!("no random numbers: {e}"))?;
            let token = Coordinator::new(&data).issue_token(&contributor, &random)?;
            println!("{token}");
            eprintln!("token for {contributor}: shown once, give it to them privately");
        }
        Command::Revoke { data, contributor } => {
            check_contributor(&contributor)?;
            Coordinator::new(&data).revoke(&contributor, now())?;
            println!("revoked {contributor}");
        }
        Command::Tidy { data, repo, job, edit_hash, edits, max_objects, jobs, timeout, image, mount, judge_command, judge_seconds, judge_limit, clang_format } => {
            let gate = GateSettings { judge_command, judge_seconds, judge_limit, clang_format };
            tidy_run(TidyArgs { data, repo, job, edit_hash, edits, max_objects, jobs, timeout, image, mount, gate })?;
        }
        Command::Gate { data, repo, job, judge_command, judge_seconds, judge_limit, clang_format, again } => {
            let settings = GateSettings { judge_command, judge_seconds, judge_limit, clang_format };
            gate_run(&Coordinator::new(&data), &repo, job.as_deref(), &settings, again, true)?;
        }
        Command::Serve { data, bind, allow_plain_http, judge_command, judge_seconds, judge_limit, clang_format, verify_repo, verify_every, jobs, timeout, sandbox, image, mount } => {
            let gate = GateSettings { judge_command, judge_seconds, judge_limit, clang_format };
            let verifier =
                verify_repo.map(|repo| VerifySettings { repo, every: verify_every, jobs, timeout, sandbox, image, mount, gate });
            serve(data, bind, allow_plain_http, verifier)?;
        }
        Command::Verify { ledger, job, variants, repo, jobs, timeout, sandbox, image, mount } => {
            verify_run(VerifyArgs { ledger, job, variants, repo, jobs, timeout, sandbox, image, mount })?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

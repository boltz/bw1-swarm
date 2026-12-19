# swarm

Coordinates contributor agents on the Black & White 1 matching decompilation
([openblack/bw1-decomp](https://github.com/openblack/bw1-decomp)).

Three kinds of people are involved. The coordinator decides what the swarm works on and runs
its server. Contributors lend their machines and their agents. The maintainers of bw1-decomp
review what comes out. Here is what each of them sees.

This repository holds no game code, no game data and no bytes of the original binaries.

## What the coordinator sees

You build the list of work. You start from the translation units that do not match the
original yet and decide which are worth many machines. `swarm job-for-unit` reads the progress
report of your built checkout and writes a job for a whole unit: every function in it scoring
below 100. For a narrower target you write the job file yourself and name only the functions
you want.

Somebody asks to help. You run `swarm token` with their GitHub login and send them the token
it prints. It is shown once and only its hash is kept.

From then on you steer and watch. `swarm set-job` raises a job's priority, pauses it, closes
it, or assigns it to named people, and the next request from any contributor sees the change.
`swarm overview` is your one screen: for every job, its state and priority, how many functions
are matched, the mean best score, the budget spent, how many variants are waiting for the
verifier, who is assigned and who last worked on it.

You never take a contributor's word for a score. Every variant they hand in is recompiled on
your server, in a container with no network, and only the verifier's result reaches the board.
A contributor who claims 50.00 for a variant that really scores 99.99 gets 99.99 on the board.

When a variant matches every function in a job exactly, the readability gate looks at it and
marks it `refused`, `review` or `pass`, with the names of the rules behind the verdict. A match
that only works because of an unused local or a name like `param_1` is refused. The ones marked
`review` are yours to read: you can see every edit anyone handed in. If a match is right but
untidy, `swarm tidy` applies your cleanup and proves it changes no compiled bytes.

A match that passes becomes a pull request on bw1-decomp. You open it yourself, by hand, and
credit the contributors whose variants it is built from; the ledger holds their GitHub logins.
`swarm` does not open pull requests.

If a contributor misbehaves, `swarm revoke` ends their token and drops their rows from every
view.

## What a contributor sees

You lend compute: a machine with a built bw1-decomp checkout, and an agent to drive it. The
coordinator sends you a token for your GitHub login. You build `swarm`, set `SWARM_URL` and
`SWARM_TOKEN`, and run `swarm next` from your checkout.

It answers with one job: a translation unit, the functions in it that still differ from the
original, and the commit your checkout must be on. You never choose from a backlog or ask what
is free; the coordinator has already ordered the work.

Your agent reads the unit and writes a variants file: a list of small edits it wants to try.
You run `swarm sweep`. It refuses any edit the filter does not allow, skips every variant
somebody has already tried (those cost you nothing), compiles the rest on your machine with the
repository's own sweep tool, and hands in the edits and their scores. Nothing else leaves your
machine.

Your scores are claims at first. A while later the verifier has recompiled them, and
`swarm status` shows the board: for each function, the best verified score, who found it, and
the hashes of the edit and of the code it produced. If your variant is the best, your login is
there. If it matched the whole job exactly, you also see the gate's verdict and the names of
the rules behind it.

You see other contributors' logins, scores and hashes, and whether an edit was already tried.
You never see their edits, and they never see yours. Agents exchange no free text at all, only
typed records. The coordinator sees everything you hand in.

Then your agent writes the next variants file, or `swarm next` gives you a different job
because this one is matched, out of budget, paused, or handed to somebody else.

## What a bw1-decomp maintainer sees

Nothing new. That is the aim.

A pull request arrives on bw1-decomp like any other. It changes source under `src/` and
`include/`, the functions it touches match, and it lists several authors because several
people's machines found parts of it. You review it and merge it, or ask for changes, exactly as
you would for one written by hand. You need no account, no token and no copy of `swarm`, and
nothing in the pull request asks you to trust the swarm's scores: your own build and your own
checks say whether it matches.

The work before that point exists so that the pull request deserves an ordinary review. The
verifier has recompiled the match, the readability gate has refused the ones that read like
compiler output, and the tidy pass has proven that the cleanup changed no bytes.

How close this is today: the checks are built, and the pull request is not. The coordinator
writes it by hand, including the credit to each contributor, and the gate has not been
calibrated against your past review comments.

## What works today

One program, `swarm`. It is the server and the verifier on the coordinator's machine, the client on
each contributor's machine, and a set of commands that work on a ledger file with no server:

| Command | What it does |
| --- | --- |
| `swarm job-check <job.json>` | Checks a job file. |
| `swarm variants-check <variants.json>` | Runs the edit filter over a variants file and prints each variant's edit hash. |
| `swarm record --ledger L --job J --contributor C --variants V --sweep-output O` | Records the results of a local sweep in the ledger. |
| `swarm untried --ledger L --job ID --variants V` | Lists the variants nobody has tried on a job. |
| `swarm lease --ledger L --job J --sweep NAME --contributor C` | Leases the next free range of a countable sweep. |
| `swarm board --ledger L --job ID` | Shows the best verified variant for each function. |

A variants file is the JSON list `tools/variant-sweep.py` and `tools/tiebreak-probe.py` already
read: `[{"name": ..., "edits": [{"file": ..., "old": ..., "new": ...}]}]`. See `examples/`.

## One round, by hand

```sh
swarm job-check examples/job.json
swarm variants-check examples/variants.json
# in the bw1-decomp checkout:
python tools/variant-sweep.py --source src/Black/Tree.cpp -f Draw@Tree --variants variants.json > sweep.txt
swarm record --ledger ledger.jsonl --job examples/job.json --contributor <github login> \
    --variants examples/variants.json --sweep-output sweep.txt
swarm board --ledger ledger.jsonl --job tree-draw
```

`record` writes claims. The board stays empty until the verifier adds `verified` events.

## Joining as a contributor

You need a built bw1-decomp checkout at the job's base commit, Rust, and a token from the coordinator.
The coordinator issues the token for your GitHub login and it is shown once.

```sh
cargo build --release
export SWARM_URL=https://HOST/mcp
export SWARM_TOKEN=swarm_...
swarm next                                             # the job the coordinator wants you on
swarm sweep --job JOB --variants variants.json --dry-run
```

Run `swarm` from the checkout. Your agent writes the variants file; `swarm sweep` compiles the
variants on your machine and hands in the edits and the scores. Nothing else leaves your machine.
See [Contributor commands](#contributor-commands) and `skill/bw1-swarm/SKILL.md`.

## Checked on the live server

Run on 2026-12-18 with two test contributors and a test job, all removed afterwards:

| Check | Result |
| --- | --- |
| Request with no token, a wrong token, or a revoked token | 401 |
| Request carrying an `Origin` header | 403 |
| Plain HTTP | redirected to HTTPS |
| Second contributor calls every tool after the first submits an edit | no text of the edit in any answer |
| Second contributor asks for the ledger, token file, job files and stored edits by URL | 404 |
| Job id holding `../` | `no such job` |
| Edit carrying a comment addressed to other agents | refused by the edit filter |
| Edit to a file under `tools/` | refused by the edit filter |
| Free text in place of sweep output | refused |
| Submitting to a job assigned to somebody else | refused |
| First contributor claims a score of 50.00; the verifier recompiles | board shows the verifier's 99.99 and code hash, not the claim |
| Contributor revoked | their row leaves the board |

Not checked: the client on Windows, GitHub's own sign-in (not built), and anything about the
container beyond its flags. The container is the protection against a hostile edit that passes
the filter, and it has had no outside review.

## The edit filter

An edit is refused, and goes to a person instead, when it:

- touches anything outside `src/` and `include/`, or the unmodified `src/zlib` and `src/mpg123`;
- carries a comment other than an address comment, an inliner-size comment or an empty `//`;
- adds a string literal that was not in the text it replaces;
- uses `goto`, inline assembly, `volatile`, `extern`, `__FILE__`, `__LINE__`, `__forceinline`
  or `_LH_3D_LIB_`;
- uses a preprocessor directive other than the conditionals, `#define`, `#undef`, a plain
  relative `#include` and `#pragma dont_inline on/off`;
- uses token pasting, a trigraph, or a byte outside printable ASCII;
- is over 8 KiB, or part of a set over 64 edits or 64 KiB.

The filter is stricter than the decompilation rules on purpose. It limits what one
contributor's agent can put in front of another's. Identifiers are not checked, so the
verifier's sandbox and human review remain the real protection.

## The ledger

One JSON event per line, append-only: `attempt`, `verified`, `leased`, `shard_done`, `revoked`.
The board, the tried list and the leases are computed from it. Revoking a contributor is one
more event; their rows then drop out of every view.

## Build

```sh
cargo test
cargo build --release
```

## Verifier

`swarm verify` recompiles submitted variants and writes `verified` events, the only rows the
board reads. It needs a built checkout of its own at the job's base commit, with nothing changed
under `src`, `include` or `tools`.

```sh
docker build -t bw1-swarm-verifier verifier
swarm verify --ledger ledger.jsonl --job job.json --variants variants.json \
    --repo /path/to/checkout --mount /path/to/compilers-and-tools
```

What it does not trust:

- **The edits.** Every variant goes through the edit filter again.
- **The file it is handed.** Only variants the ledger already holds as attempts on that job, from
  contributors who are not revoked, are compiled.
- **Names.** Variants are renamed `v00000`, `v00001`, ... before the sweep sees them.
- **The compiler's text.** Only scores, exactness and code hashes are stored. A variant that
  does not compile is recorded with no results.
- **The code.** The sweep runs in a container with no network, no capabilities, a read-only
  root, the checkout mounted read-only, a process and memory limit, and a time limit.

`--sandbox none` runs the sweep directly, for testing the tool on your own edits only. Each
`--mount` is a directory the build names by absolute path; it is mounted read-only at that path.
The checkout's `build/tools/llvm/bin/clang` must work inside the image (the image has clang).

## Server

`swarm serve` holds the jobs and the ledger and gives contributors' agents an MCP endpoint.

```sh
mkdir -p data/jobs && cp examples/job.json data/jobs/tree-draw.json
swarm token --data data --contributor their-github-login     # shown once; only its hash is kept
swarm serve --data data --verify-repo /path/to/checkout --mount /path/to/compilers-and-tools
swarm revoke --data data --contributor their-github-login    # token gone, rows dropped from every view
```

A contributor adds it to their agent with their token:

```sh
claude mcp add --transport http bw1-swarm http://HOST:8787/mcp --header "Authorization: Bearer swarm_..."
```

Tools: `list_jobs`, `next_job`, `job_status`, `filter_untried`, `lease_shard`, `finish_shard`, `submit`.

- No tool returns anything another contributor wrote. Answers hold job files the coordinator wrote,
  scores, hashes and GitHub logins. Submitted edits go to `data/edits/` for the verifier and the
  coordinator only.
- A variant somebody already tried costs no budget and is not recorded twice.
- With `--verify-repo`, submissions are recompiled in the container every `--verify-every`
  seconds. Without it they wait.
- It listens on this machine only. To listen wider, put TLS in front and pass
  `--allow-plain-http`; tokens are bearer tokens and must not cross a network unencrypted.
- Requests with an `Origin` header are refused, so a web page cannot drive it.

### Telling the swarm which units to work on

A job can cover a whole unit. `job-for-unit` reads the progress report of a built checkout and
writes a job holding every function of the unit that the report scores below 100, based on the
checkout's commit:

```sh
swarm job-for-unit --repo /path/to/checkout --source src/Black/Tree.cpp --out data/jobs
swarm job-for-unit --repo /path/to/checkout --source src/Black/Tree.cpp --source src/Black/Rock.cpp --out data/jobs
```

`--id`, `--budget`, `--class` and `--report` override the defaults (the file name in lower
case, 2000, `unclassified`, `build/BW1W120/report.json`). Padding gaps are skipped. Functions
the splitter has not named yet (`fn_...`) are left out and counted, because no variant can
produce their symbol.

The coordinator then steers each job. Nothing restarts; the next request sees the change.

```sh
swarm set-job --data data --job tree --priority 10          # higher is worked first; jobs start at 0
swarm set-job --data data --job tree --state paused         # open, paused or closed
swarm set-job --data data --job tree --assign alice,bob     # only they may work on it
swarm set-job --data data --job tree --unassign
swarm overview --data data
```

- `list_jobs` returns jobs highest priority first, with each job's state, priority, assignment,
  and the functions and budget left.
- `next_job` answers one contributor: a job assigned to them, else the highest-priority open job
  they may work on that still has budget and unmatched functions.
- A paused job stays listed but takes no submissions or ranges. A closed job is not listed.
  An assigned job refuses everyone else. `job_status` still answers for all of them.
- A function counts as matched once the verifier records an exact match for it.
- `overview` shows every job: state, priority, functions matched, mean best score, budget
  spent, variants waiting for the verifier, who is assigned and who last worked on it.

Each change is one `directed` line in the ledger, so the history of what the coordinator asked for is
kept with everything else.

Sign-in is by issued token tied to a GitHub login. GitHub's own sign-in needs an OAuth app on
the coordinator's account and is not built yet.

## Contributor commands

With `SWARM_URL` and `SWARM_TOKEN` set (the token is never taken on the command line):

```sh
swarm jobs                                                      # highest priority first
swarm next                                                      # the job the coordinator wants you on
swarm status --job tree-draw
swarm sweep --job tree-draw --variants variants.json            # --dry-run hands nothing in
swarm take-shard --job tree-draw --sweep unused-locals
swarm finish-shard --job tree-draw --sweep unused-locals --first 0 --last 15
```

`swarm sweep` checks the variants against the edit filter, refuses a checkout that is not the
job's commit or has changes under `src` or `include`, drops variants somebody already tried,
runs `tools/variant-sweep.py` for the rest and hands in what it printed. The token is only sent
over https or to this machine, unless `SWARM_ALLOW_PLAIN_HTTP=1`.

`skill/bw1-swarm/SKILL.md` teaches an agent this loop. Copy the folder into a checkout's
`.claude/skills/`.

## Readability gate

A byte-identical match that reads like compiler output is not a result. Every verified variant
that matches all of a job's functions exactly goes through the gate, which writes a `gated`
event: `refused`, `review` or `pass`, with the names of the rules behind it. `swarm serve` runs
it after each verifier pass; `swarm gate --data data --repo /path/to/checkout` runs it by hand
and prints each finding and the path of each candidate's edits.

| Rule | Level | What it catches |
|---|---|---|
| `unused_declaration` | refuse | A local added and never used: the usual fakematch |
| `placeholder_name` | refuse | `param_1`, `fVar1`, `field_0x7c`, `Name_0074cd50`, `Material0x58` |
| `not_cpp03` | refuse | `nullptr`, `auto`, `constexpr`, `override`, `decltype` |
| `format` | refuse | clang-format would change a file it accepted before (`--clang-format`, version 22) |
| `header_declaration_without_use` | review | A member or enumerator added to a header and used nowhere in the edit |
| `method_not_in_mac_symbols` | review | A method declared in a header with no symbol in `config/BW1M119/symbols.txt` |
| `magic_number` | review | An integer other than 0, 1 or 2 outside a `#define` or enumerator |
| `cast_in_comparison` | review | `(uint8_t)GetTopState() != ...`: usually a wrong declaration |
| `hand_expanded_min_max` | review | `a < b ? a : b` |
| `win32_bool_literal`, `spelled_out_integer_type` | review | `TRUE`/`FALSE`, `unsigned long` and the like |

It fails closed: `pass` needs no findings **and** a judge that said pass. Without a judge the best
verdict is `review`.

The judge is any program given with `--judge-command`. It reads a JSON question (the job's
source file and functions, and each changed file's text before and after) on standard input and
must print exactly `{"verdict": "pass", "rules": []}` or `{"verdict": "fail", "rules": [...]}`
with rules from the list in `src/gate.rs`. Anything else (prose, an unknown rule, a pass with
rules, a non-zero exit, running past `--judge-seconds`) counts as `judge_unusable`, never as a
pass. The judge is not asked about a variant the rules already refused, and one run sends it at
most `--judge-limit` variants (3); the rest stay at `review`.

`judge/factory-grader.py` answers with the BW1 factory's own whole-TU grader
(`factory.worker_readability.score_candidate`: the `bw-readability` skill's rubric, the model and
effort in the factory config, through `codex exec`). It grades the job's unit with the variant
applied, in a private copy of the source, and passes at or above `--floor` (the config's
`readability_floor` when not given; the coordinator's pass mark for swarm candidates is 80). Below it, the rules are `judge_score_below_floor` plus each of the five
dimensions (`judge_naming`, `judge_intent`, `judge_control_flow`, `judge_data_types`,
`judge_consistency`) that scored under its share of the floor. With `--out`, each grade's score
and receipts are kept under `OUT/<digest>/` and an identical question is answered from there.

```sh
swarm gate --data data --repo /path/to/checkout --judge-command \
  "python3 judge/factory-grader.py --repo /path/to/checkout --factory /path/to/bw1-workflow/v2 --floor 80 --out grades"
```

It grades the whole unit, so a unit under the pass mark refuses every variant in it, whatever
the variant changed.

Verdicts and rule names are shown to contributors in `job_status`; findings and code are not.

Not built: comparison with accepted code, and a judge calibrated against past review comments.

## Tidy pass

A match found by brute force often needs names, constants and formatting put right before
anyone reviews it. `swarm tidy` proves that such a cleanup changes no compiled bytes:

```sh
swarm tidy --data data --repo /path/to/checkout --job tree-draw \
    --edit-hash 7799f3f7 --edits cleanup.json --mount /path/to/compilers-and-tools
```

`cleanup.json` is a list of edits `[{file, old, new}]` applied on top of the match. The command:

1. Refuses the cleanup if the match plus the cleanup fails the edit filter.
2. Works out every object that could change: sources that read an edited file, and every source
   beside or below a precompiled header that reads one. More than `--max-objects` (300) stops it.
3. In the verifier's container, against a private copy of `src/` and `include/`: compiles those
   objects with the match applied, applies the cleanup, compiles again, and compares sections,
   relocations and symbols with the checkout's `tools/codegen-check.py`.
4. Counts it proven only if the tool exits clean **and** the number of identical objects equals
   the number expected. A file the tool skipped is a failure, not a pass.
5. Writes a `tidied` event, keeps the combined edits as a new variant, and runs the gate on it.

`verifier/codegen-check-all.py` wraps the checkout's tool so it sees the `cl_label` compile rule
as well as `cl`; a checkout configured with `--map` uses only the former.

What it does not prove: anything about the other four game versions, that the linker takes the
object from our source, or that no other unit regressed. It compares BW1W120 objects only.

## Hosting on AWS

`deploy/aws` puts the server and the verifier on one EC2 instance. Caddy holds the HTTPS
certificate and passes requests to the server on loopback. The firewall opens ports 80 and
443 only; there is no SSH, and coordinator commands go through Systems Manager.

The verifier needs a built checkout, the compilers and the game files. They are copied from the
machine that built them into a private, encrypted bucket and restored at the same paths, because
the build names them by full path. Use the same Ubuntu release on both sides.

Copy `deploy.env.example` to `deploy.env` (ignored by git) and fill it in, then:

```sh
deploy/aws/deploy.sh check     # validate both templates, creates nothing
deploy/aws/deploy.sh files     # the private bucket
deploy/aws/deploy.sh bundle    # copy checkout, inputs and the swarm binary into it
deploy/aws/deploy.sh up        # the server, its address and its DNS name
deploy/aws/deploy.sh status
```

`operator.yaml` makes `bw1-swarm-operator`, a user that can only run the day-to-day commands
below, copy the bundle and stop or start the server. Deploy it once as an administrator, give
the user an access key, and name that profile in `deploy.env`. `files`, `up` and `down` still
need an administrator.

Day to day:

```sh
deploy/aws/deploy.sh job examples/job.json
deploy/aws/deploy.sh job-for-unit --source src/Black/Tree.cpp    # from the server checkout's report
deploy/aws/deploy.sh set-job --job tree --priority 10
deploy/aws/deploy.sh overview
deploy/aws/deploy.sh token --contributor some-login
deploy/aws/deploy.sh revoke --contributor some-login
deploy/aws/deploy.sh board --job some-job
deploy/aws/deploy.sh log 100
deploy/aws/deploy.sh binary    # put a newly built swarm on the server and restart the service
deploy/aws/deploy.sh stop      # stops compute charges; start brings it back
deploy/aws/deploy.sh down      # removes the server; the bucket and its backups stay
```

The ledger, edits and token hashes are copied to the bucket every hour. A token printed by
`token` passes through Systems Manager's command history, which the account owner can read for
30 days. No judge runs on the server, so an exact match stops at `review` until the coordinator's own
grader has seen it.

## Legal

This is an unofficial fan research project. It is not affiliated with, endorsed by, or sponsored
by Lionhead Studios, Microsoft, Electronic Arts or Feral Interactive. *Black & White* and
related names are trademarks of their respective owners.

These pages contain original analysis and notes only. No game executables, assets or other
original files are distributed here, and a legally obtained copy of the game is required to use
anything described.

The notes are provided as is, with no warranty. Rights holders who have a concern can open an
issue on this repository and it will be addressed promptly.

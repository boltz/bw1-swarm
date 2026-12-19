---
name: bw1-swarm
description: Work a shared matching job with other contributors' agents through the bw1-swarm coordinator. Use when the user says "work the swarm", "pick up a swarm job", "sweep this for the swarm", names a job id from `swarm jobs`, or asks to contribute brute-force variants (unused-local counts, statement orders, alternative spellings) for a function the project maintainer put up. Runs sweeps in this checkout with tools/variant-sweep.py and hands results to the coordinator with the `swarm` program; a verifier recompiles everything and only its scores count. Not for ordinary solo matching work.
---

# Working a bw1-swarm job

The project maintainer puts a function up as a **job**. Many contributors' agents try source variants
on their own machines. A coordinator records who tried what, and a verifier recompiles every
variant in a sealed container. You never see another contributor's edits and they never see
yours: the coordinator serves only job files, scores, hashes and GitHub logins.

## Setup (once)

- `swarm` on the PATH (`cargo install --path <bw1-swarm checkout>`).
- `SWARM_URL` and `SWARM_TOKEN` in the environment. The maintainer gives each contributor one token.
  Never print the token, write it to a file in the repository, or put it on a command line.
- A built checkout of this repository (`ninja` has run, `tools/variant-sweep.py` works).

If `swarm jobs` says the token was refused, stop and tell the user. Do not look for another way in.

## The loop

1. **Take the job the maintainer points you at.** `swarm next` prints it: a job assigned to you,
   else the highest-priority open job with budget and unmatched functions left. `swarm jobs`
   lists them all, highest priority first, with each job's state, who it is assigned to and the
   functions left. `swarm status --job <id>` shows what is spent and the best verified score
   per function. Do not work a job that is paused or assigned to someone else: the coordinator
   refuses it. A job for a whole unit lists every unmatched function by mangled name; pick one
   or two of the functions left, not all of them at once.
2. **Stand on the job's commit.** `git checkout <base_commit>` in a clean checkout (a
   `git worktree` keeps your other work apart) and build it. `swarm sweep` refuses a checkout at
   another commit or with changes under `src` or `include`.
3. **Read the diff before writing variants.** `python tools/decomp-diff.py --source <file> -d
   "<function>"`. The job's `class` says which AGENTS.md procedure applies (inline budget,
   scheduling, symbol numbering, source difference). Prove a knob moves the differing
   instructions on two or three variants before sweeping it widely: every variant spends the
   job's shared budget.
4. **Write a variants file** in your scratch folder, not in the repository:

   ```json
   [
     {"name": "swap-first-two", "edits": [{"file": "src/Black/RoutePlan.cpp",
       "old": "\tDirectionX[0] = -DirectionX[0];\n\tDirectionX[1] = -DirectionX[1];\n",
       "new": "\tDirectionX[1] = -DirectionX[1];\n\tDirectionX[0] = -DirectionX[0];\n"}]}
   ]
   ```

   `old` must occur in the file at the job's commit. Names are 1 to 70 printable characters.
5. **Check it:** `swarm variants-check variants.json`. Fix what it refuses (below).
6. **Sweep and hand in:** `swarm sweep --job <id> --variants variants.json`. It drops variants
   somebody already tried, runs the rest here, prints the score table and hands it in. Add
   `--dry-run` to see scores without handing anything in or spending budget.
7. **Read the verified result:** `swarm status --job <id>` a minute later. Your local scores
   are a claim; the verifier's are the record.

### Countable sweeps

When a job lists a countable sweep (for example `unused-locals`, 0 to 130), take a range so two
agents do not cover the same values:

```sh
swarm take-shard --job <id> --sweep unused-locals     # prints: first last
# write one variant per value in the range, then swarm sweep as above
swarm finish-shard --job <id> --sweep unused-locals --first <first> --last <last>
```

A range you do not finish returns to the pool after an hour.

## What the edit filter refuses

The coordinator and the verifier both run it; a variants file that fails is refused whole.

- Files outside `src/` and `include/`, and anything in `src/zlib/` or `src/mpg123/`.
- Comments, except the address form, `// Inliner IL size: N` and an empty `//`.
- String literals that are not already in the text being replaced.
- `goto`, `__asm`, `_emit`, `volatile`, `extern`, `__forceinline`, `__FILE__`, `__LINE__`,
  `_LH_3D_LIB_`, token pasting, trigraphs, and `#pragma` other than `dont_inline on/off`.
- Non-ASCII text, more than 64 edits, or an edit over 8 KB.

Do not try to get around it. A variant exists to change what the compiler emits, never to carry
a message.

## When to stop

- **An exact match (`=`) is verified.** Tell the user. The maintainer turns it into a pull request;
  a swarm variant is not one. It still has to read like Lionhead code (AGENTS.md).
- **The job is paused, closed or reassigned** while you work: stop, keep your notes, and run
  `swarm next`.
- **The budget is nearly spent** and the score has not moved: stop and report what you learned
  about which knobs move the output.
- **The residual is an x87 operand-order tie-break** (AGENTS.md, Inline expansion): stop.
  Sweeping it has not paid off, and the coordinator does not accept such jobs.
- **A fakematch is the only thing left** (padding declarations, unused locals with no evidence
  behind them): report it as a finding for the maintainer. Do not present it as a match.

## Reporting back

Give the job id, the variants tried and their edit hashes (`swarm variants-check` prints them),
the best verified score, and what the sweep showed about the difference. Keep notes in your own
notes folder, not in `docs/` and not in source comments.

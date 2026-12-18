#!/usr/bin/env python3
"""Readability judge for `swarm gate`, answered by the BW1 factory's whole-TU grader.

Reads the gate's question on standard input, builds a private copy of the source with the
variant applied, and runs factory.worker_readability.score_candidate on the job's unit: the same
grader, rubric, model and floor the factory uses. Prints one JSON verdict on standard output.

  swarm gate ... --judge-command "python3 judge/factory-grader.py --repo CHECKOUT --factory FACTORY --out GRADES"

Any failure exits non-zero, which the gate counts as an unusable judge, never as a pass.
"""

import argparse
import contextlib
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tempfile
import time

DIMENSIONS = ("naming", "intent", "control_flow", "data_types", "consistency")
BELOW_FLOOR = "judge_score_below_floor"
SOURCE_DIRS = ("src", "include")
HEADER_SUFFIXES = (".h", ".hh", ".hpp")
DEFAULT_FLOOR = 84
DEFAULT_SECONDS = 1500


def verdict(score, floor):
    """Pass at or above the floor; otherwise fail, naming every dimension under its share."""
    if score["score"] >= floor:
        return {"verdict": "pass", "rules": []}
    share = -(-floor // len(DIMENSIONS))
    weak = ["judge_" + name for name in DIMENSIONS if score["dimensions"].get(name, 0) < share]
    return {"verdict": "fail", "rules": [BELOW_FLOOR] + weak}


def context_headers(tree, source, edited):
    headers = [path for path in edited if path.endswith(HEADER_SUFFIXES)]
    beside = str(Path(source).with_suffix(".h")).replace("\\", "/")
    if (tree / beside).is_file() and beside not in headers:
        headers.append(beside)
    return headers


def grade(args, question, digest):
    sys.path.insert(0, str(args.factory))
    from factory import worker_readability
    from factory.worker import codex_command

    config = json.loads((args.config or args.factory / "state/factory/config.json").read_text())
    work = Path(tempfile.mkdtemp(prefix="swarm-judge-"))
    try:
        tree, attempt = work / "tree", work / "attempt"
        for name in SOURCE_DIRS:
            shutil.copytree(args.repo / name, tree / name)
        (tree / ".git").mkdir()
        attempt.mkdir()
        for changed in question["files"]:
            (tree / changed["file"]).write_bytes(changed["after"].encode("latin-1"))
        source = question["source"]
        item = {"candidate": digest, "tu": source.removeprefix("src/")}
        evidence = {"files": context_headers(tree, source, [f["file"] for f in question["files"]])}
        score, receipts = worker_readability.score_candidate(
            config, item, attempt, tree, time.monotonic() + args.seconds,
            lambda sandbox, cwd: codex_command(config, sandbox, cwd, "grade", item), evidence)
        floor = args.floor or config.get("readability_floor", DEFAULT_FLOOR)
        answer = verdict(score, floor)
        if args.out:
            kept = args.out / digest
            kept.mkdir(parents=True, exist_ok=True)
            for receipt in receipts:
                if Path(receipt).is_file():
                    shutil.copy2(receipt, kept / Path(receipt).name)
            record = {"source": source, "score": score, "floor": floor, **answer}
            (kept / "verdict.json").write_text(json.dumps(record, indent=1))
        return answer
    finally:
        shutil.rmtree(work, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--repo", type=Path, required=True, help="checkout at the job's base commit")
    parser.add_argument("--factory", type=Path, required=True, help="folder that holds the `factory` package")
    parser.add_argument("--config", type=Path, help="factory config; default FACTORY/state/factory/config.json")
    parser.add_argument("--out", type=Path, help="keep each grade's score and receipts under OUT/<digest>/")
    parser.add_argument("--floor", type=int, help="pass mark out of 100; default the config's readability_floor")
    parser.add_argument("--seconds", type=int, default=DEFAULT_SECONDS)
    args = parser.parse_args()
    question = json.load(sys.stdin)
    after = [[changed["file"], changed["after"]] for changed in question["files"]]
    digest = hashlib.sha256(json.dumps([question["source"], after]).encode()).hexdigest()
    cached = args.out / digest / "verdict.json" if args.out else None
    if cached and cached.is_file():
        record = json.loads(cached.read_text())
        answer = verdict(record["score"], args.floor or record["floor"])
    else:
        with contextlib.redirect_stdout(sys.stderr):
            answer = grade(args, question, digest)
    print(json.dumps(answer))


if __name__ == "__main__":
    main()

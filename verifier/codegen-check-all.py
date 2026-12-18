"""Runs the checkout's tools/codegen-check.py over every compile rule.

codegen-check.py asks Ninja for the `cl` rule only. A checkout configured with --map compiles
its units with `cl_label` (the same compile, then tools/label-objects.py), so the tool would
find nothing. This asks for both rules and drops the labelling step, which is the same
post-process on both sides of the comparison.
"""

import importlib.util
import json
import sys
from pathlib import Path

RULES = ["cl", "cl_label"]
LABEL_STEP = "label-objects.py"

root = Path.cwd()
sys.dont_write_bytecode = True
sys.path.insert(0, str(root / "tools"))
spec = importlib.util.spec_from_file_location("codegen_check", root / "tools" / "codegen-check.py")
codegen_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(codegen_check)
load_verify = codegen_check.load_verify


def compile_only(command):
    head, separator, tail = command.rpartition(" && ")
    return head if separator and LABEL_STEP in tail else command


def load_verify_all_rules():
    verify = load_verify()
    capture = verify.capture

    def capture_all_rules(argv, *args, **kwargs):
        if list(argv[:3]) != ["ninja", "-t", "compdb"]:
            return capture(argv, *args, **kwargs)
        records = json.loads(capture(["ninja", "-t", "compdb"] + RULES, *args, **kwargs))
        for record in records:
            record["command"] = compile_only(record["command"])
        return json.dumps(records)

    verify.capture = capture_all_rules
    return verify


codegen_check.load_verify = load_verify_all_rules
sys.exit(codegen_check.main(sys.argv[1:]))

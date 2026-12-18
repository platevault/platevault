#!/usr/bin/env python3
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
"""Print whether each ci.yml job's `if:` is true for one set of `changes` outputs.

The aggregates in ci.yml decide which jobs a change needs from the lane outputs of
`changes` (scripts/ci/check-gates.sh). Each job also carries its own `if:`. This
evaluates the second against the same outputs so test-check-gates.sh can prove
the two agree.

Usage: gate-if-eval.py ci.yml rust=true frontend=false scripts=false spec_contracts=false all_files=... [draft=true] [changes_result=success] [select_result=success|failure|skipped]
Prints `job<TAB>true|false` for every job whose `if:` reads only `needs.changes.outputs`
(frontend-lint's also reads the selector result, the draft flag and the changes result).
A job with no `if:`, or one using anything else, is left out.

Only the expression subset ci.yml uses is understood: `needs.changes.outputs.X`,
string literals, ==, !=, &&, ||, parentheses and contains(). Anything else makes
the job fail to translate and the script exits 1, rather than guessing.
"""
import json
import re
import sys


def job_conditions(path):
    """Yield (job, if-expression) for each top-level job, with folded scalars joined."""
    try:
        with open(path, encoding="utf-8") as handle:
            lines = handle.read().splitlines()
    except OSError as exc:
        raise SystemExit("cannot read %s: %s" % (path, exc))
    in_jobs = False
    job = None
    i = 0
    while i < len(lines):
        line = lines[i]
        if re.match(r"^jobs:\s*$", line):
            in_jobs = True
        elif in_jobs and re.match(r"^\S", line):
            in_jobs = False
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line) if in_jobs else None
        if m:
            job = m.group(1)
        elif in_jobs and job and line.startswith("    if:"):
            rest = line[len("    if:"):].strip()
            if rest in (">-", ">", "|", "|-"):
                parts = []
                i += 1
                while i < len(lines) and (lines[i].startswith("      ") or not lines[i].strip()):
                    parts.append(lines[i].strip())
                    i += 1
                i -= 1
                rest = " ".join(p for p in parts if p)
            yield job, rest
        i += 1


def evaluate(expr, outputs):
    if "needs.select-runner.result" in expr:
        return evaluate_selector_aware(expr, outputs)
    if re.search(r"github\.|needs\.(?!changes\.outputs\.)|always\(|success\(|failure\(|cancelled\(", expr):
        return None
    py = expr
    py = re.sub(r"contains\(\s*needs\.changes\.outputs\.(\w+)\s*,\s*('[^']*')\s*\)",
                lambda m: "(%s.lower() in o[%r].lower())" % (m.group(2), m.group(1)), py)
    py = re.sub(r"needs\.changes\.outputs\.(\w+)", lambda m: "o[%r]" % m.group(1), py)
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"(?<![=!<>])!(?!=)", " not ", py)
    if re.search(r"[A-Za-z_]+\(", py.replace("o[", "").replace(".lower()", "")):
        raise ValueError("unsupported expression: %s" % expr)
    return bool(eval(py, {"__builtins__": {}}, {"o": outputs}))


def evaluate_selector_aware(expr, outputs):
    """Evaluate the one `if:` that also reads the selector job (frontend-lint).

    Beyond the subset above it understands `!cancelled()` (modelled as never
    cancelled), `!github.event.pull_request.draft`, `needs.changes.result`,
    `needs.select-runner.result` and `contains(fromJSON('["a","b"]'), X)`. The
    extra inputs are the keys `draft`, `changes_result` and `select_result` of
    `outputs`. Any other github./needs. reference, or always()/success()/
    failure(), still fails to translate.
    """
    py = expr.strip()
    if py.startswith("${{") and py.endswith("}}"):
        py = py[3:-2]
    py = re.sub(r"!cancelled\(\)", "True", py)
    py = re.sub(r"!github\.event\.pull_request\.draft", "(o['draft'] != 'true')", py)
    py = re.sub(r"needs\.changes\.result", "o['changes_result']", py)
    py = re.sub(r"needs\.select-runner\.result", "o['select_result']", py)
    py = re.sub(r"contains\(\s*fromJSON\(\s*'(\[[^']*\])'\s*\)\s*,\s*(o\['select_result'\])\s*\)",
                lambda m: "(%s in %s)" % (m.group(2), json.loads(m.group(1))), py)
    py = re.sub(r"needs\.changes\.outputs\.(\w+)", lambda m: "o[%r]" % m.group(1), py)
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"(?<![=!<>])!(?!=)", " not ", py)
    if re.search(r"github\.|needs\.|always\(|success\(|failure\(|cancelled\(|[A-Za-z_]+\(", py):
        raise ValueError("unsupported expression: %s" % expr)
    return bool(eval(py, {"__builtins__": {}}, {"o": outputs}))


def main():
    path = sys.argv[1]
    outputs = {"rust": "", "frontend": "", "scripts": "", "spec_contracts": "", "all_files": "", "heavy": "true",
               "draft": "false", "changes_result": "success", "select_result": "success"}
    for arg in sys.argv[2:]:
        key, _, value = arg.partition("=")
        outputs[key] = value
    seen = 0
    for job, expr in job_conditions(path):
        try:
            result = evaluate(expr, outputs)
        except Exception as exc:  # noqa: BLE001 - report which job could not be read
            print("cannot evaluate %s: %s" % (job, exc), file=sys.stderr)
            return 1
        if result is None:
            continue
        seen += 1
        print("%s\t%s" % (job, "true" if result else "false"))
    if seen == 0:
        print("no job condition could be read from %s" % path, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

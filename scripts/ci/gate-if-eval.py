#!/usr/bin/env python3
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
"""Print whether each ci.yml job's `if:` is true for one set of `changes` outputs.

The aggregates in ci.yml decide which jobs a change needs from the lane outputs of
`changes` (scripts/ci/check-gates.sh). Each job also carries its own `if:`. This
evaluates the second against the same outputs so test-check-gates.sh can prove
the two agree.

Usage: gate-if-eval.py [--batch] ci.yml rust=true frontend=false scripts=false spec_contracts=false all_files=... [event=pull_request] [heavy=true] [heavy_tier=true] [queue_covered=true] [drift_cargo=false] [ui_vitest=none] [desktop_vitest=none] [draft=true] [changes_result=success] [result.<job>=<result> ...]
A `needs.<job>.result` read (any job but `changes`) takes the value of `result.<job>`,
and `success` when that argument is absent. This lets a test model a failed shard.
`github.event_name` reads `event` (default merge_group).
With `--batch` the arguments after the file are ignored: each stdin line is one set of
`key=value` arguments, and every output line is prefixed with that line's 0-based index.
Prints `job<TAB>true|false` for every job whose `if:` reads only `needs.changes.outputs`,
`needs.changes.result`, `github.event_name` and the draft flag. A job with no `if:`, or
one using anything else, is left out.

A leading `!cancelled() &&` is stripped (a run is never cancelled here): the routed
jobs carry it so a failed or skipped runner selector does not stop them. A
`cancelled()` anywhere else leaves the job out. An `if:` without that guard gets
Actions' implicit `success()`: it is true only when every job in its `needs:`
succeeded (`changes_result`, and `result.<job>` for the others).

Only the expression subset ci.yml uses is understood: `needs.changes.outputs.X`,
`needs.changes.result`, `github.event_name`, `!github.event.pull_request.draft`, string
literals, ==, !=, &&, ||, parentheses and contains(). Anything else makes the job fail to
translate and the script exits 1, rather than guessing.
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


def strip_routing_guard(expr):
    """Drop the `${{ }}` wrapper and a leading `!cancelled() &&` from an `if:`.

    A job whose `if:` starts with `!cancelled()` still runs when an upstream job
    failed or was skipped, while a cancelled run does not. For the evaluation a
    run is never cancelled, which makes the guard `true`. It is only
    stripped in front position; `cancelled()` anywhere else still fails to translate.
    """
    out = expr.strip()
    if out.startswith("${{") and out.endswith("}}"):
        out = out[3:-2].strip()
    return re.sub(r"^!cancelled\(\)\s*&&\s*", "", out)


def job_needs(path):
    """Map each top-level job to the set of jobs in its `needs:` (inline or block list)."""
    with open(path, encoding="utf-8") as handle:
        lines = handle.read().splitlines()
    needs, job, in_jobs, collecting = {}, None, False, False
    for line in lines:
        if re.match(r"^jobs:\s*$", line):
            in_jobs = True
        elif in_jobs and re.match(r"^\S", line):
            in_jobs = False
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line) if in_jobs else None
        if m:
            job, collecting = m.group(1), False
            needs[job] = set()
        elif in_jobs and job and line.startswith("    needs:"):
            value = line[len("    needs:"):].split("#")[0]
            needs[job].update(re.findall(r"[A-Za-z0-9_-]+", value))
            collecting = not value.strip()
        elif collecting and line.startswith("      - "):
            needs[job].add(line[len("      - "):].split("#")[0].strip())
        elif collecting and line.strip() and not line.startswith("      "):
            collecting = False
    return needs


def evaluate(expr, outputs, declared=None):
    """`declared` is the job's `needs:` set; a `needs.<job>.result` read of any other
    job is empty in Actions, so it never equals `success` here either."""
    py = strip_routing_guard(expr)
    # Inputs besides the lane outputs: the draft flag and the `changes` result.
    py = re.sub(r"!github\.event\.pull_request\.draft", "(o['draft'] != 'true')", py)
    py = re.sub(r"github\.event_name\b", "o['event']", py)
    py = re.sub(r"needs\.changes\.result",
                "o['changes_result']" if declared is None or "changes" in declared else "''", py)
    py = re.sub(r"needs\.([\w-]+)\.result",
                lambda m: "o.get('result.%s', 'success')" % m.group(1)
                if declared is None or m.group(1) in declared else "''", py)
    if re.search(r"github\.|needs\.(?!changes\.outputs\.)|always\(|success\(|failure\(|cancelled\(", py):
        return None
    py = re.sub(r"contains\(\s*needs\.changes\.outputs\.(\w+)\s*,\s*('[^']*')\s*\)",
                lambda m: "(%s.lower() in o[%r].lower())" % (m.group(2), m.group(1)), py)
    py = re.sub(r"needs\.changes\.outputs\.(\w+)", lambda m: "o[%r]" % m.group(1), py)
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"(?<![=!<>])!(?!=)", " not ", py)
    if re.search(r"[A-Za-z_]+\(", py.replace("o[", "").replace("o.get(", "").replace(".lower()", "")):
        raise ValueError("unsupported expression: %s" % expr)
    result = bool(eval(py, {"__builtins__": {}}, {"o": outputs}))
    if not guarded(expr):
        # Without a status function Actions adds an implicit `success()`: the job
        # runs only when every job in its `needs:` succeeded.
        result = result and needs_succeeded(outputs, declared)
    return result


def guarded(expr):
    """True when the `if:` leads with the `!cancelled() &&` that strip_routing_guard drops."""
    out = expr.strip()
    if out.startswith("${{") and out.endswith("}}"):
        out = out[3:-2].strip()
    return re.match(r"!cancelled\(\)\s*&&", out) is not None


def needs_succeeded(outputs, declared):
    """The implicit `success()`: every declared need concluded `success`."""
    for job in sorted(declared or ()):
        value = outputs["changes_result"] if job == "changes" else outputs.get("result.%s" % job, "success")
        if value != "success":
            return False
    return True


DEFAULT_OUTPUTS = {"rust": "", "frontend": "", "scripts": "", "spec_contracts": "", "all_files": "",
                   "heavy": "true", "heavy_tier": "false", "draft": "false", "changes_result": "success",
                   "queue_covered": "false", "drift_cargo": "true", "event": "merge_group",
                   "ui_vitest": "related", "desktop_vitest": "related", "os_macos": "", "os_windows": ""}


def evaluate_all(conditions, declared, args):
    """[(job, bool)] for the `key=value` `args`, in file order; None when one job cannot be read."""
    outputs = dict(DEFAULT_OUTPUTS)
    for arg in args:
        key, _, value = arg.partition("=")
        outputs[key] = value
    results = []
    for job, expr in conditions:
        try:
            result = evaluate(expr, outputs, declared.get(job))
        except Exception as exc:  # noqa: BLE001 - report which job could not be read
            print("cannot evaluate %s: %s" % (job, exc), file=sys.stderr)
            return None
        if result is not None:
            results.append((job, result))
    return results


def main():
    """One configuration from argv, or with `--batch` one per stdin line (the file is read once)."""
    args = sys.argv[1:]
    batch = "--batch" in args
    args = [arg for arg in args if arg != "--batch"]
    path = args[0]
    conditions = list(job_conditions(path))
    declared = job_needs(path)
    configs = [line.split() for line in sys.stdin.read().splitlines()] if batch else [args[1:]]
    for index, config in enumerate(configs):
        results = evaluate_all(conditions, declared, config)
        if results is None:
            return 1
        if not results:
            print("no job condition could be read from %s" % path, file=sys.stderr)
            return 1
        for job, result in results:
            prefix = "%d\t" % index if batch else ""
            print("%s%s\t%s" % (prefix, job, "true" if result else "false"))
    return 0


if __name__ == "__main__":
    sys.exit(main())

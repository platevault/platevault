#!/usr/bin/env python3
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
"""Check the runner-routing contract of a workflow file (default .github/workflows/ci.yml).

Prints one problem per line and exits 1 when there is any; prints nothing and exits 0
when the file is clean. Rules:

* a job that reads `needs.select-runner-*.outputs.runs-on` lists that selector in
  `needs:`, has the `|| '"ubuntu-latest"'` default in its `runs-on:`, and has a status function in its
  job-level `if:`;
* a job with a runner selector anywhere upstream has a status function (`!cancelled()`
  or `always()`) in its job-level `if:`, because Actions skips a job without one when
  an ancestor failed or was skipped;
* the five routed jobs named in ROUTED read their selector in `runs-on:`;
* each matrix job named in HEAVY (the Rust test shards) needs one heavy selector per
  shard and reads its own shard's selector in `runs-on:`, with the hosted default, and
  no selector job exists beyond the ones in SELECTOR_EVENTS;
* each selector's `if:` runs it on every event the routing contract names (merge queue
  included);
* `integration` and `ui-e2e-gate` never read or need a selector.

The `if:` is read from the job's own `if:` key (via gate-if-eval.job_conditions), not
from the job text, so a comment that names `!cancelled()` does not count. Comment
lines are dropped from the rest of the job text for the same reason.
"""
import importlib.util
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("gate_if_eval", os.path.join(HERE, "gate-if-eval.py"))
if _spec is None or _spec.loader is None:
    raise SystemExit("cannot load gate-if-eval.py")
_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_mod)

HOSTED_DEFAULT = "ubuntu-latest"
STATUS_FN = re.compile(r"(?<![\w.])(?:!\s*cancelled\(\)|always\(\))")


def strip_comment(expr):
    """Drop a trailing ` # comment` when the text before it has balanced quotes."""
    for m in re.finditer(r"(?:^|\s)#", expr):
        if expr[: m.start()].count("'") % 2 == 0 and expr[: m.start()].count('"') % 2 == 0:
            return expr[: m.start()]
    return expr


def split_jobs(lines):
    jobs, cur, in_jobs = {}, None, False
    for line in lines:
        if re.match(r"^jobs:\s*$", line):
            in_jobs = True
            continue
        if in_jobs and re.match(r"^\S", line):
            in_jobs = False
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line) if in_jobs else None
        if m:
            cur = jobs.setdefault(m.group(1), [])
        elif in_jobs and cur is not None and not line.lstrip().startswith("#"):
            cur.append(line)
    return jobs


def job_key(text, key):
    """Return the value of a job-level key as one string, comments removed.

    Handles an inline value, a folded or literal block scalar and a block list.
    Returns None when the job has no such key.
    """
    lines = text.split("\n")
    for idx, line in enumerate(lines):
        m = re.match(r"^    %s:[ \t]*(.*)$" % re.escape(key), line)
        if not m:
            continue
        inline = strip_comment(m.group(1)).strip()
        if inline and inline not in (">-", ">", "|", "|-"):
            return inline
        parts = []
        for nxt in lines[idx + 1:]:
            if nxt.strip() and not nxt.startswith("      "):
                break
            part = strip_comment(nxt.strip()).strip()
            if part:
                parts.append(part)
        return " ".join(parts)
    return None


def needs_of(text):
    value = job_key(text, "needs")
    return re.findall(r"[A-Za-z0-9_-]+", value) if value else []


# What each selector's `if:` must evaluate to per event (a non-draft pull request).
# Routing applies on every event, the merge queue included. The heavy shards do not
# run on pull requests at all, so their selectors skip there too (see HEAVY).
SHARD_SELECTORS = ["select-runner-shard-1", "select-runner-shard-2", "select-runner-shard-3"]
SELECTOR_EVENTS = {
    "select-runner-light": {"pull_request": True, "push": True, "merge_group": True},
    **{sel: {"pull_request": False, "push": True, "merge_group": True} for sel in SHARD_SELECTORS},
}


# The jobs that must run on the pool-or-hosted fallback, and the selector each one reads.
# Dropping one of these back to a literal `runs-on:` would switch its routing off.
ROUTED = {
    "rust-guards": "select-runner-light",
    "contracts-drift": "select-runner-light",
    "frontend-lint": "select-runner-light",
    "frontend-typecheck": "select-runner-light",
    "release-scripts": "select-runner-light",
}

# Matrix jobs routed to the heavy class, one selector per shard: the job needs every
# selector, and its runs-on reads the selector of its own shard, with the hosted
# default. The shards run the core tests on fake volumes, so they need no
# /dev/disk/by-uuid; the real_volume_* probes stay hosted (platform-tests.yml,
# release-candidate.yml). Move a job to HOSTED to pin it back on ubuntu-latest.
HEAVY = {"rust-tests": SHARD_SELECTORS}
SHARD_RUNS_ON = (
    "${{ fromJSON(needs[format('select-runner-shard-{0}', matrix.shard)].outputs.runs-on"
    " || '\"ubuntu-latest\"') }}"
)

# Jobs that must stay on a literal hosted runner and need no selector. Empty today.
HOSTED = []


def eval_selector_if(expr, event):
    py = expr.strip()
    if py.startswith("${{") and py.endswith("}}"):
        py = py[3:-2].strip()
    py = py.replace("!github.event.pull_request.draft", "True")
    py = re.sub(r"github\.event_name", repr(event), py)
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"(?<![=!<>])!(?!=)", " not ", py)
    if re.search(r"[A-Za-z_][\w.]*", re.sub(r"'[^']*'|\band\b|\bor\b|\bnot\b|\bTrue\b", "", py)):
        raise ValueError("unsupported expression: %s" % expr)
    return bool(eval(py, {"__builtins__": {}}, {}))  # noqa: S307 - input is the repo's own workflow


def check(path):
    try:
        with open(path, encoding="utf-8") as handle:
            lines = handle.read().splitlines()
    except OSError as exc:
        raise SystemExit("cannot read %s: %s" % (path, exc))
    jobs = split_jobs(lines)
    texts = {name: "\n".join(body) for name, body in jobs.items()}
    conds = {}
    for job, expr in _mod.job_conditions(path):
        conds[job] = strip_comment(expr)
    graph = {name: needs_of(text) for name, text in texts.items()}

    def upstream(name, seen=None):
        seen = set() if seen is None else seen
        for dep in graph.get(name, []):
            if dep not in seen:
                seen.add(dep)
                upstream(dep, seen)
        return seen

    def guarded(name):
        return bool(STATUS_FN.search(conds.get(name, "")))

    bad = []
    for name, text in texts.items():
        for sel in sorted(set(re.findall(r"needs\.(select-runner-[\w-]+)\.outputs\.runs-on", text))):
            if sel not in graph[name]:
                bad.append("%s reads %s but does not need it" % (name, sel))
            if not guarded(name):
                bad.append("%s reads %s without !cancelled() in its if:" % (name, sel))
            default = re.search(r"needs\.%s\.outputs\.runs-on \|\| '\"([^\"]+)\"'" % sel,
                                job_key(text, "runs-on") or "")
            if not default or default.group(1) != HOSTED_DEFAULT:
                bad.append("%s runs-on has no %s default for %s" % (name, HOSTED_DEFAULT, sel))
        if name in ("integration", "ui-e2e-gate") and re.search(r"select-runner", text):
            bad.append("%s needs a selector job" % name)
        if any(dep.startswith("select-runner-") for dep in upstream(name)) and not guarded(name):
            bad.append("%s has a runner selector upstream but no !cancelled() in its if:" % name)
    for job, sel in ROUTED.items():
        if job not in texts:
            bad.append("%s: routed job not found in the workflow" % job)
        elif not re.search(r"needs\.%s\.outputs\.runs-on" % sel, job_key(texts[job], "runs-on") or ""):
            bad.append("%s runs-on does not read %s" % (job, sel))
    for job, sels in HEAVY.items():
        if job not in texts:
            bad.append("%s: heavy job not found in the workflow" % job)
            continue
        for sel in sels:
            if sel not in graph[job]:
                bad.append("%s does not need %s" % (job, sel))
        if not guarded(job):
            bad.append("%s reads a shard selector without !cancelled() in its if:" % job)
        runs_on = (job_key(texts[job], "runs-on") or "").strip()
        if runs_on != SHARD_RUNS_ON:
            bad.append("%s runs-on is '%s', want %s" % (job, runs_on, SHARD_RUNS_ON))
    for job in HOSTED:
        if job not in texts:
            bad.append("%s: hosted job not found in the workflow" % job)
            continue
        runs_on = (job_key(texts[job], "runs-on") or "").strip()
        if runs_on != HOSTED_DEFAULT:
            bad.append("%s runs-on is '%s', want the literal %s" % (job, runs_on, HOSTED_DEFAULT))
        if any(dep.startswith("select-runner") for dep in graph[job]):
            bad.append("%s needs a runner selector but must stay hosted" % job)
    for name in texts:
        if name.startswith("select-runner") and name not in SELECTOR_EVENTS:
            bad.append("%s: unexpected selector job (only %s may exist)" % (name, ", ".join(sorted(SELECTOR_EVENTS))))
    for sel, want in SELECTOR_EVENTS.items():
        if sel not in texts:
            continue
        for event, expect in want.items():
            expr = conds.get(sel)
            try:
                got = True if expr is None else eval_selector_if(expr, event)
            except (ValueError, SyntaxError) as exc:
                bad.append("%s: %s" % (sel, exc))
                break
            if got != expect:
                bad.append("%s if: is %s on %s, want %s" % (sel, got, event, expect))
    return sorted(set(bad))


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else ".github/workflows/ci.yml"
    bad = check(path)
    print("\n".join(bad))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

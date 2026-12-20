#!/usr/bin/env python3
# Copyright (C) 2024-2026 Sjors Robroek
# SPDX-License-Identifier: AGPL-3.0-only
"""Check the runner-routing contract of a workflow file (default .github/workflows/ci.yml).

Prints one problem per line and exits 1 when there is any; prints nothing and exits 0
when the file is clean. Rules:

* the `changes` job carries the route step (`sjors-agentic/ci-workflows/actions/route`)
  with `continue-on-error: true`, the `pull-requests: read` grant, a `routes` output,
  and a `routes:` input that names every key in ROUTED and HEAVY;
* no job reads `needs.changes.outputs.routes` unless it needs `changes`, has a status
  function in its job-level `if:` and gives its `runs-on:` the
  `|| '"ubuntu-latest"'` default;
* the five routed jobs named in ROUTED read their key in `runs-on:`, exactly;
* the matrix job named in HEAVY (the Rust test shards) reads its own shard's key in
  `runs-on:`, with the hosted default;
* no selector job (`select-runner*`) exists any more;
* `integration` and `ui-e2e-gate` keep `if: always()` and never read a route.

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


def routes_read(expr):
    """The route keys a runs-on expression reads: literal ['key'] and the shard format."""
    return re.findall(r"needs\.changes\.outputs\.routes", expr or "")


def route_runs_on(key_expr):
    return "${{ fromJSON(fromJSON(needs.changes.outputs.routes || '{}')[%s] || '\"ubuntu-latest\"') }}" % key_expr


# The jobs that must run on the pool-or-hosted fallback, and the route key each one reads.
# Dropping one of these back to a literal `runs-on:` would switch its routing off.
ROUTED = {
    "rust-guards": "light",
    "contracts-drift": "light",
    "frontend-lint": "light",
    "frontend-typecheck": "light",
    "release-scripts": "light",
}

# Matrix jobs routed to the heavy class, one key per shard: the job reads the key of its
# own shard, with the hosted default. The shards run the core tests on fake volumes, so
# they need no /dev/disk/by-uuid; the real_volume_* probes stay hosted (platform-tests.yml,
# release-candidate.yml). Move a job to HOSTED to pin it back on ubuntu-latest.
HEAVY = {"rust-tests": ("shard-1", "shard-2", "shard-3")}
SHARD_RUNS_ON = route_runs_on("format('shard-{0}', matrix.shard)")

# Jobs that must stay on a literal hosted runner and need no route. Empty today.
HOSTED = []

ROUTE_ACTION = re.compile(r"uses:\s*sjors-agentic/ci-workflows/actions/route@[0-9a-f]{40}\b")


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

    def guarded(name):
        return bool(STATUS_FN.search(conds.get(name, "")))

    bad = []
    changes = texts.get("changes")
    if changes is None:
        bad.append("changes: job not found in the workflow")
    else:
        if not ROUTE_ACTION.search(changes):
            bad.append("changes has no route step pinned to a 40-hex sjors-agentic/ci-workflows/actions/route")
        step = re.search(r"(?ms)^      - id: route\n(.*?)(?=^      - |\Z)", changes)
        step_text = step.group(1) if step else ""
        if not step:
            bad.append("changes: the route step has no `id: route`")
        elif not re.search(r"(?m)^        continue-on-error: true\s*$", step_text):
            bad.append("changes: the route step lacks continue-on-error: true, so a routing failure would fail the required context")
        spec = re.search(r"(?m)^          routes: (.*)$", step_text)
        if step and not spec:
            bad.append("changes: the route step has no routes: input")
        elif spec:
            wanted = set(ROUTED.values()).union(*HEAVY.values())
            for key in sorted(wanted):
                if '"%s"' % key not in spec.group(1):
                    bad.append("changes: the routes: input does not name the key %s" % key)
        if not re.search(r"(?m)^      pull-requests: read\s*$", changes):
            bad.append("changes lacks pull-requests: read, so a merge group would stay hosted")
        if not re.search(r"(?m)^      routes: \$\{\{ steps\.route\.outputs\.routes \}\}\s*$", changes):
            bad.append("changes does not publish the routes output")
    for name, text in texts.items():
        if name == "changes":
            continue
        if routes_read(job_key(text, "runs-on")) or "outputs.routes" in re.sub(r"(?m)^\s*#.*$", "", text):
            if "changes" not in graph[name]:
                bad.append("%s reads a route but does not need changes" % name)
            if not guarded(name):
                bad.append("%s reads a route without !cancelled() in its if:" % name)
            default = re.search(r"\|\| '\"([^\"]+)\"'\) \}\}\s*$", job_key(text, "runs-on") or "")
            if not default or default.group(1) != HOSTED_DEFAULT:
                bad.append("%s runs-on has no %s default for its route" % (name, HOSTED_DEFAULT))
        if name in ("integration", "ui-e2e-gate"):
            if re.search(r"outputs\.routes|select-runner", text):
                bad.append("%s reads a route or needs a selector job" % name)
            if not re.search(r"\balways\(\)", conds.get(name, "")):
                bad.append("%s has no always() in its if:, so a skipped need would skip the required context" % name)
    for job, key in ROUTED.items():
        if job not in texts:
            bad.append("%s: routed job not found in the workflow" % job)
            continue
        want = route_runs_on("'%s'" % key)
        runs_on = (job_key(texts[job], "runs-on") or "").strip()
        if runs_on != want:
            bad.append("%s runs-on is '%s', want %s" % (job, runs_on, want))
    for job in HEAVY:
        if job not in texts:
            bad.append("%s: heavy job not found in the workflow" % job)
            continue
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
    for name in texts:
        if name.startswith("select-runner"):
            bad.append("%s: unexpected selector job (routing is the route step in changes)" % name)
    return sorted(set(bad))


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else ".github/workflows/ci.yml"
    bad = check(path)
    print("\n".join(bad))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

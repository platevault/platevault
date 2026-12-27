#!/usr/bin/env python3
"""Pick the real-UI journeys for the manually dispatched journeys.yml.

select  --journeys 'J21,J25' | auto  [--changed FILE]
        Prints key=value lines for $GITHUB_OUTPUT and a note per journey on
        stderr. `auto` maps the changed files (one path per line in FILE) to
        the journeys whose journey.md names them: backticked paths in the
        body and path-like items of the front-matter `trace:` list. A changed
        file matches a path when it equals it or sits under it. A change to a
        journey's own folder selects that journey too.
report  JUNIT_XML [--journeys 'J21,J25']
        Prints a markdown PASS/FAIL table, one row per test, for the job
        summary. Exit 1 when any test failed.

A journey is runnable when a real-UI test names it. The convention (see
crates/e2e-tests/README.md): a `J<nn>` in the `//!` header of a test file maps
the whole binary; a `J<nn>` in the `///` doc comment of a test maps that test.
Only binaries that read PV_E2E_WINDOW_LABEL run against the rebuilt frontend
(platevault-library), which is the one lane this workflow builds.
"""

from __future__ import annotations

import argparse
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
JOURNEY_ID = re.compile(r"^J\d{2}$")
J_TOKEN = re.compile(r"\bJ\d{2}\b")
# A repo path: no spaces, has a slash, and a file extension or a trailing slash.
PATH_TOKEN = re.compile(r"^[\w.@-]+(/[\w.@*-]+)+/?$")
BACKTICKED = re.compile(r"`([^`\s]+)`")
TEST_FN = re.compile(r"^\s*(?:pub\s+)?async\s+fn\s+(\w+)|^\s*(?:pub\s+)?fn\s+(\w+)")


def parse_journeys(raw: str, all_ids: set[str]) -> list[str]:
    ids = [t.strip().upper() for t in re.split(r"[,\s]+", raw) if t.strip()]
    bad = [i for i in ids if not JOURNEY_ID.match(i) or i not in all_ids]
    if bad:
        raise SystemExit(f"unknown journey id(s): {', '.join(bad)}")
    return list(dict.fromkeys(ids))


def journey_dirs(jroot: Path) -> dict[str, Path]:
    return {d.name.split("-", 1)[0]: d for d in sorted(jroot.glob("J[0-9][0-9]-*")) if d.is_dir()}


def trace_paths(journey_md: Path) -> set[str]:
    """Repo paths a journey names: front-matter trace items and backticked body tokens."""
    text = journey_md.read_text(encoding="utf-8")
    found: set[str] = set()
    lines = text.splitlines()
    if lines and lines[0].strip() == "---":
        for line in lines[1:]:
            if line.strip() == "---":
                break
            if line.startswith("trace:"):
                inner = line.split(":", 1)[1].strip().strip("[]")
                for item in inner.split(","):
                    found.add(item.strip().split("#", 1)[0])
    for tok in BACKTICKED.findall(text):
        found.add(tok.split("#", 1)[0])
    return {p for p in found if PATH_TOKEN.match(p) and "*" not in p}


def touches(changed: str, path: str) -> bool:
    return changed == path or changed.startswith(path.rstrip("/") + "/")


def affected(changed: list[str], dirs: dict[str, Path], jroot: Path) -> dict[str, str]:
    """journey id -> first changed file that selected it."""
    hits: dict[str, str] = {}
    for jid, d in dirs.items():
        paths = trace_paths(d / "journey.md")
        try:
            own = d.relative_to(ROOT).as_posix()
        except ValueError:  # a fixture tree outside the repo
            own = d.as_posix()
        for c in changed:
            if touches(c, own) or any(touches(c, p) for p in paths):
                hits[jid] = c
                break
    return hits


def test_map(tests_dir: Path) -> dict[str, dict]:
    """journey id -> {'binaries': set, 'tests': {binary: set}}, plus which binaries are rebuilt."""
    out: dict[str, dict] = {}
    rebuilt: set[str] = set()
    for f in sorted(tests_dir.glob("*.rs")):
        binary = f.stem
        src = f.read_text(encoding="utf-8").splitlines()
        if any("PV_E2E_WINDOW_LABEL" in line for line in src):
            rebuilt.add(binary)
        for line in src:
            if line.startswith("//!"):
                for j in J_TOKEN.findall(line):
                    out.setdefault(j, {"binaries": set(), "tests": {}})["binaries"].add(binary)
        pending: set[str] = set()
        for line in src:
            s = line.strip()
            if s.startswith("///"):
                pending.update(J_TOKEN.findall(s))
            elif s.startswith("#[") or s.startswith("//"):
                continue
            else:
                m = TEST_FN.match(line)
                if m and pending:
                    name = m.group(1) or m.group(2)
                    for j in pending:
                        out.setdefault(j, {"binaries": set(), "tests": {}})["tests"].setdefault(binary, set()).add(name)
                pending = set()
    for v in out.values():
        v["rebuilt"] = rebuilt
    return out


def build_filter(selected: list[str], tmap: dict[str, dict]) -> tuple[str, list[str], list[str]]:
    """Return (nextest filter for the rebuilt lane, runnable ids, ids with no rebuilt-lane test)."""
    terms: list[str] = []
    runnable: list[str] = []
    skipped: list[str] = []
    for j in selected:
        entry = tmap.get(j)
        if not entry:
            skipped.append(j)
            continue
        rebuilt = entry["rebuilt"]
        got = False
        for b in sorted(entry["binaries"] & rebuilt):
            terms.append(f"binary({b})")
            got = True
        for b, names in sorted(entry["tests"].items()):
            if b in rebuilt and b not in entry["binaries"]:
                for n in sorted(names):
                    terms.append(f"(binary({b}) & test(={n}))")
                    got = True
        (runnable if got else skipped).append(j)
    return " | ".join(dict.fromkeys(terms)), runnable, skipped


def cmd_select(a: argparse.Namespace) -> int:
    jroot = Path(a.journeys_dir)
    dirs = journey_dirs(jroot)
    tmap = test_map(Path(a.tests_dir))
    raw = a.journeys.strip()
    if raw.lower() == "auto":
        if not a.changed:
            raise SystemExit("auto needs --changed FILE (changed paths, one per line)")
        changed = [x.strip() for x in Path(a.changed).read_text(encoding="utf-8").splitlines() if x.strip()]
        hits = affected(changed, dirs, jroot)
        # A changed test file selects the journeys it names. shortcut: a change
        # to tests/common/ selects none, since every journey uses it; dispatch
        # the journeys by id for that.
        tests_rel = Path(a.tests_dir)
        try:
            tests_rel = tests_rel.relative_to(ROOT)
        except ValueError:
            pass
        for j, entry in tmap.items():
            bins = set(entry["binaries"]) | set(entry["tests"])
            for c in changed:
                if j in dirs and any(c == f"{tests_rel.as_posix()}/{b}.rs" for b in bins):
                    hits.setdefault(j, c)
        selected = sorted(hits)
        for j in selected:
            print(f"auto: {j} selected by {hits[j]}", file=sys.stderr)
        if not selected:
            print("auto: no journey names any changed path", file=sys.stderr)
    else:
        selected = parse_journeys(raw, set(dirs))
    filt, runnable, skipped = build_filter(selected, tmap)
    for j in skipped:
        print(f"skip: {j} has no real-UI test on the rebuilt frontend (see crates/e2e-tests/README.md)", file=sys.stderr)
    print(f"selected={','.join(selected)}")
    print(f"runnable={','.join(runnable)}")
    print(f"skipped={','.join(skipped)}")
    print(f"filter={filt}")
    print(f"run={'true' if filt else 'false'}")
    # An explicit pick that cannot run must not end green.
    if raw.lower() != "auto" and skipped:
        print(f"error: no runnable test for {', '.join(skipped)}", file=sys.stderr)
        return 1
    return 0


def cmd_report(a: argparse.Namespace) -> int:
    root = ET.parse(a.junit).getroot()
    rows: list[tuple[str, str, str]] = []
    for tc in root.iter("testcase"):
        bad = tc.find("failure") is not None or tc.find("error") is not None
        skipped = tc.find("skipped") is not None
        status = "FAIL" if bad else "SKIP" if skipped else "PASS"
        rows.append((status, tc.get("classname", ""), tc.get("name", "")))
    print(f"### Journey report{' for ' + a.journeys if a.journeys else ''}\n")
    print("One row per real-UI test, not per journey step: a test asserts its steps in one run.\n")
    print("| Result | Binary | Test |\n|---|---|---|")
    for st, cls, name in rows:
        print(f"| {st} | {cls} | {name} |")
    failed = sum(1 for r in rows if r[0] == "FAIL")
    print(f"\n{len(rows) - failed} of {len(rows)} passed.")
    return 1 if failed or not rows else 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("select")
    s.add_argument("--journeys", required=True)
    s.add_argument("--changed")
    s.add_argument("--journeys-dir", default=str(ROOT / "docs/journeys"))
    s.add_argument("--tests-dir", default=str(ROOT / "crates/e2e-tests/tests"))
    s.set_defaults(fn=cmd_select)
    r = sub.add_parser("report")
    r.add_argument("junit")
    r.add_argument("--journeys", default="")
    r.set_defaults(fn=cmd_report)
    a = ap.parse_args(argv)
    return a.fn(a)


if __name__ == "__main__":
    sys.exit(main())

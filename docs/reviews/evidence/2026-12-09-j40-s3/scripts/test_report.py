#!/usr/bin/env python3
"""Null-safety test for report.py.

For one probe value of each outcome (null, missing, {none}, {unmeasured}, empty), the test copies the saved
measurements, changes that one value, runs report.py on the copy and checks:
  - no Python traceback, and table.md and sweep.md are both written;
  - exit 1 with an UNFILED or MISSING line naming theme and page, or exit 0 where the rules leave it unmeasured
    or judge the row without a missing second cue under its bead.
The unchanged data must exit 0 and reproduce the tables published in the audit document.
Run: python3 test_report.py   (exit 0 when every case passes)
"""
import json, re, shutil, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
EVID = HERE.parent
DOC = EVID.parent.parent / "2026-12-09-j40-s3-contrast-audit.md"
THEMES = {"platevault-dark": "dark"}


def setk(th, k, v): return lambda d: d[th].__setitem__(k, v)
def delk(th, k): return lambda d: d[th].pop(k, None)
def bar(th, v): return lambda d: next(x for x in d[th] if x["tag"] == "TR").__setitem__("bar", v)
def ring(theme, r, v): return lambda d: next(o for o in d if o["theme"] == theme and o["r"] == r).__setitem__("ring", v)
def empty_sweep(theme, r):
    def f(d):
        o = next(o for o in d if o["theme"] == theme and o["r"] == r); o.update(els=0, pairs=0, fails=[]); o.pop("worst", None)
    return f
def loading_focus(th, **kv):
    def f(d):
        next(x for x in d["rows"] if x["theme"] == th and x["element"] == 'Button "Loading state"' and x["state"] == "focus").update(kv)
    return f

# (field, probe path:line, file, mutate, expected exit, stderr regex for exit 1, optional table.md regex)
CASES = []
for th, t in THEMES.items():
    CASES += [
        (f"{t} current-row bar null", "p8.mjs:11-12", "current.json", bar(th, None), 1, rf"^MISSING {t} Design system DataTable row .* bar current astro_plan-ztwu4", None),
        (f"{t} toggleBar null", "p7.mjs:16", "extra.json", setk(th, "toggleBar", None), 1, rf"^UNFILED {t} Design system Toggle `\[data-pressed\]` bar", None),
        # No border is the second cue's absence, not a measurement: the fill is judged alone and stays under its bead.
        (f"{t} segSelBorder missing", "p7.mjs:17-18", "extra.json", delk(th, "segSelBorder"), 0, None, rf"Segmented tab .*selected=true.* fill \| selected \| {t} .*\*\*fail\*\*, astro_plan-tjvkf"),
        (f"{t} primaryHover unmeasured", "p7.mjs:31", "extra.json", setk(th, "primaryHover", {"unmeasured": "element does not match :hover"}), 0, None, rf"Button `\[data-slot=button\]` default variant text \| hover \| {t} .*unmeasured"),
        (f"{t} radioOptionBorder none", "measure.js:51 via p12.mjs:12", "cues.json", setk(th, "radioOptionBorder", {"none": True}), 1, rf"^UNFILED {t} Settings > Appearance Theme option border", None),
        (f"{t} Home icons empty", "p9.mjs:6-11", "icons.json", lambda d, th=th: d[th].__setitem__("/", []), 1, rf"^UNFILED {t} Home Icon `svg`", None),
    ]
CASES += [
    ("dark Loading focus ring none (raw null, FAIL)", "audit.mjs:49", "rows.json", loading_focus("platevault-dark", fg="-", bg="-", ratio="-", raw=None, need="3:1", note="focus-visible but no outline or ring drawn on the element", **{"pass": "FAIL"}), 1, r'^UNFILED dark Design system Button "Loading state" focus', None),
    ("Latte Home ring none", "measure.js:43 via p11.mjs:15", "j40.json", ring("catppuccin-latte", "/", {"none": True}), 1, r"^UNFILED Catppuccin Latte Home Focus ring", None),
    ("Nord Home empty text sweep, ring passes", "p11.mjs:12", "j40.json", empty_sweep("nord", "/"), 1, r"^UNFILED Nord Home Text sweep", r"Home \| Text sweep \| default \| Nord .*\*\*fail\*\*"),
    ("Nord Home ring unmeasured", "p11.mjs:15", "j40.json", ring("nord", "/", {"unmeasured": "element does not match :focus-visible after focus()"}), 0, None, None),
]


def run(tmp):
    for f in ("table.md", "sweep.md", "table.json"): (tmp / f).unlink(missing_ok=True)
    p = subprocess.run([sys.executable, str(HERE / "report.py")], env={"CONTRAST_OUT": str(tmp), "PATH": "/usr/bin:/bin"}, capture_output=True, text=True)
    return p.returncode, p.stderr


def main():
    doc = DOC.read_text()
    results, bad = [], 0
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        for f in EVID.glob("*.json"): shutil.copy(f, tmp / f.name)
        code, err = run(tmp)
        same = all((tmp / f).read_text().strip() in doc for f in ("table.md", "sweep.md"))
        good = code == 0 and "Traceback" not in err and same
        results.append(("unchanged", "-", good, f"exit {code}, tables match the document: {same}")); bad += not good
        for name, src, fname, mut, want, err_re, table_re in CASES:
            case = tmp / "case"; shutil.rmtree(case, ignore_errors=True); shutil.copytree(tmp, case, ignore=shutil.ignore_patterns("case", "*.md", "table.json"))
            d = json.loads((case / fname).read_text()); mut(d); (case / fname).write_text(json.dumps(d))
            code, err = run(case)
            tables = (case / "table.md").exists() and (case / "sweep.md").exists()
            why = []
            if "Traceback" in err: why.append("traceback: " + err.strip().splitlines()[-1])
            if not tables: why.append("tables not written")
            if code != want: why.append(f"exit {code}, want {want}")
            if err_re and not re.search(err_re, err, re.M): why.append(f"no stderr line /{err_re}/")
            if want == 0 and re.search(r"^(UNFILED|MISSING) ", err, re.M): why.append("unexpected UNFILED/MISSING")
            if table_re and tables and not re.search(table_re, (case / "table.md").read_text()): why.append(f"no table row /{table_re}/")
            results.append((name, src, not why, "; ".join(why) or f"exit {code}")); bad += bool(why)
    for name, src, good, note in results: print(f'{"ok  " if good else "FAIL"} {name} ({src}): {note}')
    print(f"{len(results) - bad}/{len(results)} cases pass")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

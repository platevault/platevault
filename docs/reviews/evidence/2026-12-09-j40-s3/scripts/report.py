"""Build the audit tables from the probe JSON in the evidence folder (or CONTRAST_OUT).

Every verdict compares the unrounded ratio (`raw`) with the threshold; ratios are rounded for display only.
A row below its threshold is either a failure with a bead, or "not required" because a named second cue on the
same element passes. Each cue is a measurement in extra.json or cues.json, re-checked here against 3:1, so a token
change that breaks the cue turns the row back into a failure. A failing row that matches no bead and no cue stops
the script with exit code 1.
J40 focus rings in j40.json are checked against their raw threshold too.
A probe value that is null, missing, {none} or empty is a failed row with no measurement, never a crash: it prints
UNFILED (no bead) or MISSING (row has a bead) with theme and page, and the script exits 1 after writing the tables.
A probe value marked {unmeasured} stays unmeasured and does not stop the script. test_report.py checks one value of each kind.
Run: python3 report.py  ->  writes table.md, sweep.md, table.json next to the JSON.
"""
import json, os, re, sys
from collections import Counter
from pathlib import Path

OUT = Path(os.environ.get("CONTRAST_OUT", Path(__file__).resolve().parent.parent))
load = lambda n: json.loads((OUT / n).read_text())
d = load("rows.json"); rows, sweeps = d["rows"], d["sweeps"]
extra, cur, cues, icons = load("extra.json"), load("current.json"), load("cues.json"), load("icons.json")
T = lambda t: t.replace("platevault-", "")
num = lambda n: float(str(n).split(":")[0])
ok = lambda m: bool(m) and m.get("raw") is not None and m["raw"] >= num(m["need"])
fmt = lambda m: f'{m["fg"]} on {m["bg"]} {m["ratio"]}' if m and "fg" in m else "not measured"

def cue(theme, name):
    """A named second cue: (passes, text). Source data are measured, never assumed."""
    e, c = extra.get(theme) or {}, cues.get(theme) or {}
    m = {"radio option border": c.get("radioOptionBorder"), "selected-row checkbox": c.get("selectedRowCheckbox"),
         "pressed toggle bar": e.get("toggleBar"), "line tab bar": c.get("lineTabBar"),
         "selected segment border": e.get("segSelBorder"), "checkbox border": c.get("checkboxBorder"),
         "slider range on track": next((r for r in rows if r["theme"] == theme and r["element"] == "Slider" and r["pass"] == "pass" and "border" not in (r["note"] or "")), None),
         "later pip outline": next((r for r in rows if r["theme"] == theme and r["element"].startswith("Stage pip later") and "border" in (r["note"] or "")), None)}[name]
    if m and "raw" not in m: return False, f"{name}: no unrounded value"
    return ok(m), f"{name} {fmt(m)}" if m else f"{name}: not measured"

BEADS = [  # (theme or None, element regex, state, measured kind regex, bead)
    ("platevault-dark", r'^Button "Create Project"', "hover", r"px$", "astro_plan-gio17"),
    ("platevault-dark", r'^(Settings nav current|Status chip "Locations")', "default", r"^$", "astro_plan-jtxf8"),
]
TEXT_LABEL = r'^(Button|Toolbar button|Filter button|Row action button|Badge|Pill / chip|Count badge|Nav count badge|Status chip|Alert|Kbd|Select|Chip remove|Calendar night)'
def classify(r):
    if r["pass"] in ("pass", "n/a", "UNMEASURED"): return r["pass"], ""
    th, e, s, note = r["theme"], r["element"], r["state"], r["note"] or ""
    what = note.split(";")[0]
    for bt, er, bs, wr, bead in BEADS:
        if (bt is None or bt == th) and re.search(er, e) and s == bs and re.search(wr, what): return "FAIL", bead
    if s == "focus": return "FAIL", ""  # a focus ring has no second cue: a label or border identifies the control, not focus
    if r["need"] == "4.5:1": return "FAIL", ""  # text never has a second cue
    if s == "hover" and (re.search(TEXT_LABEL, e) or re.match(r"(Nav link|Settings nav link|Status bar item|Table row|Toggle)", e)):
        return "n/a", "hover tint; the resting state and the focus ring identify the control"
    if re.search(TEXT_LABEL, e): return "n/a", "text label identifies it (1.4.11 asks nothing of the fill or border)"
    named = [("Radio", "radio option border"), ("Table row selected", "selected-row checkbox"), ("Toggle", "pressed toggle bar"),
             ("Tab ", "line tab bar"), ("Checkbox", "checkbox border"), ("Slider", "slider range on track"), ("Stage pip later", "later pip outline")]
    for prefix, name in named:
        if e.startswith(prefix):
            good, txt = cue(th, name)
            if good: return "n/a", f"second cue passes: {txt}"
            return "FAIL", ("astro_plan-z4ibg" if name == "selected-row checkbox" and th == "platevault-dark" else "") + f" ({txt})"
    return "FAIL", ""

out = []
for r in rows:
    st, why = classify(r); out.append(dict(r, st=st, why=why))

def add(page, el, state, theme, m, need, bead_if_fail="", cue_ok=None):
    if m and m.get("unmeasured"):  # the probe could not reach the state
        out.append(dict(page=page, element=el, state=state, theme=theme, fg="-", bg="-", ratio="-", raw=None, need=f"{need}:1", note=m["unmeasured"], st="UNMEASURED", why=""))
        return
    if not m or m.get("raw") is None:  # null, missing or {none}: nothing was measured, which fails and stops the run
        note = "no measurement (nothing drawn)" if m and m.get("none") else "no measurement (probe returned nothing)"
        out.append(dict(page=page, element=el, state=state, theme=theme, fg="-", bg="-", ratio="-", raw=None, need=f"{need}:1", note=note, st="FAIL", why=bead_if_fail, missing=True))
        return
    st = "pass" if ok(m) else ("n/a" if cue_ok and cue_ok[0] else "FAIL")
    out.append(dict(page=page, element=el, state=state, theme=theme, fg=m["fg"], bg=m["bg"], ratio=m["ratio"], raw=m["raw"], need=f"{need}:1", note="",
                    st=st, why="" if st == "pass" else (f"second cue passes: {cue_ok[1]}" if st == "n/a" and cue_ok else bead_if_fail)))

for th in ["platevault-dark", "platevault-light"]:
    c = next((x for x in cur.get(th) or [] if x.get("tag") == "TR"), None) or {}  # no current row: both rows fail
    bar = c.get("bar")  # null when no inset shadow matches (p8.mjs): the bar row fails, the fill is judged alone
    add("Design system", "DataTable row `[data-slot=table-row][aria-current=true]` bar", "current", th, bar, 3, "astro_plan-ztwu4")
    add("Design system", "DataTable row `[data-slot=table-row][aria-current=true]` fill", "current", th, c.get("fill"), 3, "astro_plan-ztwu4", (ok(bar), "current-row bar " + fmt(bar)))
    e, cq = extra.get(th) or {}, cues.get(th) or {}
    add("Design system", "Segmented tab `[role=tab][aria-selected=false]` label", "default", th, e.get("segUnText"), 4.5, "astro_plan-wxb4t")
    border = e.get("segSelBorder")
    border = border if border and "fg" in border else None
    add("Design system", "Segmented tab `[role=tab][aria-selected=true]` fill", "selected", th, e.get("segSel"), 3, "astro_plan-tjvkf", (ok(border), "selected segment border " + fmt(border)) if border else None)
    if border: add("Design system", "Segmented tab `[role=tab][aria-selected=true]` border", "selected", th, border, 3, "astro_plan-tjvkf")
    add("Design system", "Toggle `[data-pressed]` bar", "selected", th, e.get("toggleBar"), 3)
    add("Design system", "Checkbox `[data-checked]` fill", "selected", th, e.get("cbChecked"), 3)
    add("Design system", "Checkbox check mark", "selected", th, e.get("cbCheckedMark"), 3)
    add("Design system", "Checkbox on a selected row `[data-selected] [data-checked]`", "selected", th, cq.get("selectedRowCheckbox"), 3, "astro_plan-z4ibg")
    add("Settings > Appearance", "Theme option border `[data-theme-option]` (checked)", "selected", th, cq.get("radioOptionBorder"), 3)
    add("Design system", "Button `[data-slot=button]` default variant text", "hover", th, e.get("primaryHover"), 4.5, "astro_plan-gio17")
    for route, page in {"/": "Home", "/sessions": "Sessions", "/settings/locations": "Settings > Locations"}.items():
        l = (icons.get(th) or {}).get(route)  # an empty or missing list means no icon was measured on the page
        w = l[0] if isinstance(l, list) and l and isinstance(l[0], dict) and "raw" in l[0] else None
        add(page, f'Icon `svg` (lowest of {len(l or [])} colour pairs, "{(w.get("ex") or "")[:24]}")' if w else "Icon `svg`", "default", th, w, 3)

# J40 focus rings (j40.json, p11.mjs): each measured ring is gated on its raw ratio. A passing ring adds no row;
# a failing one is a FAIL row with no bead, so it stops the script and names theme and page. An unmeasured ring
# (the element did not match :focus-visible) stays unmeasured and is skipped.
J40_THEME = {"nord": "Nord", "catppuccin-latte": "Catppuccin Latte", "solarized-light": "Solarized Light"}
for o in load("j40.json"):
    m = o.get("ring") or {}  # null or missing ring: fails like {none: true}
    page, theme = {"/": "Home", "/sessions": "Sessions"}.get(o.get("r"), o.get("r")), J40_THEME.get(o.get("theme"), o.get("theme"))
    if not o.get("worst"):  # an empty text sweep (p11.mjs) leaves no `worst`: measured nothing, a failed row like the sweep below
        out.append(dict(page=page, element="Text sweep", state="default", theme=theme, fg="-", bg="-", ratio="-", raw=None, need="4.5:1", note="no measurement (no text pair found)", st="FAIL", why="", missing=True))
    if m.get("unmeasured") or ok(m): continue
    if m.get("raw") is None:  # {none: true}, null or missing: no ring measured, which fails like a ring under 3:1
        out.append(dict(page=page, element="Focus ring", state="focus", theme=theme, fg="-", bg="-", ratio="-", raw=None, need="3:1", note="no ring drawn", st="FAIL", why=""))
        continue
    out.append(dict(page=page, element="Focus ring", state="focus", theme=theme, fg=m["fg"], bg=m["bg"], ratio=m["ratio"], raw=m["raw"], need=f'{m["need"]}:1', note="", st="FAIL", why=""))

# A page sweep that found no text pair (`min` absent, audit.mjs sweep()) measured nothing: a failed row, no bead.
for s in sweeps:
    if not s.get("min"):
        out.append(dict(page=s.get("page"), element="Text sweep", state="default", theme=s.get("theme"), fg="-", bg="-", ratio="-", raw=None, need="4.5:1", note="no measurement (no text pair found)", st="FAIL", why="", missing=True))

fails = [r for r in out if r["st"] == "FAIL"]
unfiled = [r for r in fails if not re.match(r"astro_plan-\w+", r["why"])]
for r in unfiled: print("UNFILED", T(r["theme"]), r["page"], r["element"], r["state"], r["fg"], r["bg"], r["ratio"], r["need"], r["note"], file=sys.stderr)
missing = [r for r in fails if r.get("missing") and r not in unfiled]  # filed under a bead, but the probe measured nothing
for r in missing: print("MISSING", T(r["theme"]), r["page"], r["element"], r["state"], r["why"], r["note"], file=sys.stderr)

def label(r):
    e = r["element"]; return e if "`" in e else e
lines = ["| Page | Element | State | Theme | Measured | fg | bg | Ratio | Need | Result |", "|---|---|---|---|---|---|---|---|---|---|"]
seen = set()
for r in sorted(out, key=lambda r: (r["page"], r["element"], r["state"], r["theme"])):
    k = (r["page"], re.sub(r'"[^"]*"', "", r["element"]).strip(), r["state"], r["theme"], r["fg"], r["bg"], r["need"])
    if k in seen: continue
    seen.add(k)
    what = (r["note"] or "").split(";")[0] or ("text" if r["need"] == "4.5:1" else "fill")
    res = {"FAIL": f'**fail**, {r["why"]}', "pass": "pass", "n/a": f'not required: {r["why"]}' if r["why"] else "n/a", "UNMEASURED": f'unmeasured: {r["note"]}'}[r["st"]]
    if r["need"] == "exempt": res = "exempt: inactive control"
    lines.append(f'| {r["page"]} | {label(r)} | {r["state"]} | {T(r["theme"])} | {what} | `{r["fg"]}` | `{r["bg"]}` | {r["ratio"]} | {r["need"]} | {res} |')
(OUT / "table.md").write_text("\n".join(lines) + "\n")
sw = ["| Page | Theme | Text elements | Colour pairs | Lowest pair | Ratio | Below 4.5:1 |", "|---|---|---|---|---|---|---|"]
for s in sweeps:
    m = s.get("min"); f = "; ".join(f'`{z["fg"]}` on `{z["bg"]}` {z["ratio"]} ("{z["ex"][:16]}")' for z in s.get("fails") or []) or "none"
    low, lr = (f'`{m["fg"]}` on `{m["bg"]}` ("{m["ex"][:20]}")', m["ratio"]) if m else ("no text measured", "-")
    sw.append(f'| {s.get("page")} | {T(s.get("theme") or "")} | {s.get("elements")} | {s.get("pairs")} | {low} | {lr} | {f} |')
(OUT / "sweep.md").write_text("\n".join(sw) + "\n")
(OUT / "table.json").write_text(json.dumps(out, indent=1))
print(len(out), "rows", dict(Counter(r["st"] for r in out)), "fail beads", dict(Counter(r["why"].split()[0] for r in fails if r["why"])))
cls = {"text": lambda r: r["need"] == "4.5:1" or "px" in (r["note"] or "").split(";")[0], "icon": lambda r: r["element"].startswith("Icon"), "default": lambda r: r["state"] == "default", "hover": lambda r: r["state"] == "hover", "focus ring": lambda r: r["state"] == "focus" and r["st"] != "UNMEASURED", "disabled": lambda r: r["state"] == "disabled", "current/selected": lambda r: r["state"] in ("current", "selected") or "Table row selected" in r["element"], "chips": lambda r: "chip" in r["element"].lower(), "badges": lambda r: "adge" in r["element"], "pips": lambda r: "pip" in r["element"], "links": lambda r: r["element"].startswith("Link"), "status colours": lambda r: "status" in r["element"].lower()}
print("coverage", {k: [sum(1 for r in out if f(r) and r["theme"].endswith(th)) for th in ("dark", "light")] for k, f in cls.items()})
sys.exit(1 if unfiled or missing else 0)

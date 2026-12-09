import json, re
d = json.load(open("rows.json")); rows = d["rows"]; sweeps = d["sweeps"]
x = json.load(open("extra.json")); cur = json.load(open("current.json"))
T = lambda t: t.replace("platevault-", "")
B = {"A": "astro_plan-gio17", "B": "astro_plan-jtxf8", "C": "astro_plan-ztwu4", "D": "astro_plan-wxb4t", "E": "astro_plan-tjvkf"}
def classify(r):
    if r["pass"] != "FAIL": return r["pass"], ""
    e, s, n = r["element"], r["state"], r["note"]
    if e.startswith('Button "Create Project"') and r["need"] == "4.5:1": return "FAIL", B["A"]
    if (e.startswith("Settings nav current") or e.startswith('Status chip "Locations"')) and T(r["theme"]) == "dark": return "FAIL", B["B"]
    if s == "focus": return "pass", "ring drawn inside the current row; adjacent colour is the fill (vs inner)"
    if s == "hover": return "n/a", "hover tint; hover is never the only cue"
    if "Radio" in e: return "n/a", "checked radio also shows the option border in --ring (6.95 dark, 4.79 light)"
    if "Checkbox" in e: return "n/a", "the checkbox border carries the boundary (border row passes)"
    if "pip later" in e: return "n/a", "later pip is outline only; the outline passes"
    if "Table row selected" in e: return "n/a", "the row's checked checkbox shows selection (3.08 dark, 4.84 light)"
    if "Toggle" in e: return "n/a", "pressed state shows a 2px bar (6.27 dark, 4.57 light); the border passes"
    if "Slider" in e: return "n/a", "the range against the track (3.00 dark, 4.88 light) and the thumb border carry the value"
    if e.startswith("Tab "): return "n/a", "line tabs: the selected tab has a 2px bar in --foreground"
    return "n/a", "text label identifies it; a fill or border is not needed (1.4.11)"
out = []
seen = set()
for r in rows:
    st, why = classify(r)
    key = (r["page"], re.sub(r'"[^"]*"', "", r["element"]).strip(), r["state"], r["theme"], r["fg"], r["bg"], r["need"])
    if key in seen: continue
    seen.add(key)
    what = r["note"].split(";")[0] if r["note"] else ""
    kind = "text" if r["need"] in ("4.5:1",) or (r["need"] == "exempt" and "1.4.3" in r["note"]) else ("ring" if what.startswith(("outline", "ring")) else ("border" if what.startswith("border") else ("text" if "px" in what and "border" not in what else "fill")))
    if r["need"] == "3:1" and what.endswith("px") and not what.startswith(("outline", "ring", "border")): kind = "text (large)"
    out.append(dict(r, st=st, why=why, kind=kind))
# extra measured rows for C, D, E and the verified passes
def add(page, el, state, theme, fg, bg, ratio, need, st, why, kind):
    out.append(dict(page=page, element=el, state=state, theme="platevault-" + theme, fg=fg, bg=bg, ratio=ratio, need=need, st=st, why=why, kind=kind))
for th in ["dark", "light"]:
    c = [r for r in cur["platevault-" + th] if r["tag"] == "TR"][0]
    add("Design system", "DataTable row `[data-slot=table-row][aria-current=true]` bar", "current", th, c["bar"]["fg"], c["bar"]["bg"], c["bar"]["ratio"], "3:1", "FAIL" if c["bar"]["ratio"] < 3 else "pass", B["C"] if c["bar"]["ratio"] < 3 else "", "bar")
    add("Design system", "DataTable row `[data-slot=table-row][aria-current=true]` fill", "current", th, c["fill"]["fg"], c["fill"]["bg"], c["fill"]["ratio"], "3:1", "n/a" if th == "light" else "FAIL", "light: the bar passes" if th == "light" else B["C"], "fill")
    e = x["platevault-" + th]
    add("Design system", "Segmented tab `[role=tab][aria-selected=false]` label", "default", th, e["segUnText"]["fg"], e["segUnText"]["bg"], e["segUnText"]["ratio"], "4.5:1", "FAIL" if e["segUnText"]["ratio"] < 4.5 else "pass", B["D"] if e["segUnText"]["ratio"] < 4.5 else "", "text")
    add("Design system", "Segmented tab `[role=tab][aria-selected=true]` fill", "selected", th, e["segSel"]["fg"], e["segSel"]["bg"], e["segSel"]["ratio"], "3:1", "FAIL" if th == "light" else "n/a", B["E"] if th == "light" else "dark: the selected segment's border passes (4.21)", "fill")
    if th == "dark": add("Design system", "Segmented tab `[role=tab][aria-selected=true]` border", "selected", th, e["segSelBorder"]["fg"], e["segSelBorder"]["bg"], e["segSelBorder"]["ratio"], "3:1", "pass", "", "border")
    add("Design system", "Toggle `[data-slot=toggle-group-item][data-pressed]` bar", "selected", th, e["toggleBar"]["fg"], e["toggleBar"]["bg"], e["toggleBar"]["ratio"], "3:1", "pass", "", "bar")
    add("Design system", "Checkbox `[data-slot=checkbox][data-checked]` fill", "selected", th, e["cbChecked"]["fg"], e["cbChecked"]["bg"], e["cbChecked"]["ratio"], "3:1", "pass", "", "fill")
    add("Design system", "Checkbox check mark", "selected", th, e["cbCheckedMark"]["fg"], e["cbCheckedMark"]["bg"], e["cbCheckedMark"]["ratio"], "3:1", "pass", "", "icon")
    add("Design system", "Button `[data-slot=button]` default variant text", "hover", th, e["primaryHover"]["fg"], e["primaryHover"]["bg"], e["primaryHover"]["ratio"], "4.5:1", "FAIL" if e["primaryHover"]["ratio"] < 4.5 else "pass", B["A"] if e["primaryHover"]["ratio"] < 4.5 else "", "text")
ic = json.load(open("icons.json"))
for th in ["dark", "light"]:
    for route, l in ic["platevault-" + th].items():
        if not isinstance(l, list) or not l or not isinstance(l[0], dict): continue
        w = l[0]; add({"/": "Home", "/sessions": "Sessions", "/settings/locations": "Settings > Locations"}[route], f'Icon `svg` (lowest of {len(l)} colour pairs, "{w["ex"][:24]}")', "default", th, w["fg"], w["bg"], w["ratio"], "3:1", "pass" if w["ratio"] >= 3 else "FAIL", "", "icon")
json.dump(out, open("table.json", "w"), indent=1)
sel = {"Nav link": "`[data-nav-link]`", "Nav link current": "`[data-nav-link][aria-current=page]`", "Nav count badge": "`[data-count-badge]`", "Toolbar button": "`[data-chrome] [data-slot=button]`", "Status bar item": "`footer button`", "Search input": "`main [data-slot=input]`", "Filter button": "`main [data-slot=button]`", "Table row": "`[data-slot=table-row][data-row]`", "Availability status": "`[data-status^=availability]`", "Search placeholder": "`[data-slot=input]::placeholder`", "Settings nav link": "`main [data-nav-link]`", "Settings nav current": "`main [data-nav-link][aria-current=page]`", "Status chip": "`main [data-status]`", "Radio": "`[data-slot=radio-group-item]`", "Switch": "`[data-slot=switch]`", "Select": "`[data-slot=select-trigger]`", "Select trigger": "`[data-slot=select-trigger]`", "Row action button": "`main [data-slot=button]`", "Button": "`[data-slot=button]`", "Link": "`main a[data-slot]`", "Badge": "`[data-slot=badge]`", "Pill / chip": "`[data-pill]`", "Chip remove": "`[data-chip-remove]`", "Count badge": "`[data-count-badge]`", "Stage pip done": "`[data-pip][data-state=done]`", "Stage pip current": "`[data-pip][data-state=current]`", "Stage pip later": "`[data-pip][data-state=later]`", "Goal bar segment": "`[data-goal-bar] [data-segment]`", "Table row selected": "`[data-slot=table-row][data-selected]`", "Table row current": "`[data-current]`", "Step": "`[data-step-strip] [data-step]`", "Calendar night": "`a[data-night]`", "Checkbox": "`[data-slot=checkbox]`", "Toggle": "`[data-slot=toggle-group-item]`", "Tab": "`[role=tab]`", "Input": "`[data-slot=input]`", "Slider": "`[data-slot=slider-*]`", "Alert": "`[data-slot=alert]`", "Kbd": "`[data-slot=kbd]`"}
def label(r):
    e = r["element"]
    if "`" in e: return e
    m = re.match(r'^(.*?)(?: "([^"]*)")?$', e); base, txt = m.group(1), m.group(2)
    s = sel.get(base, ""); return f'{base} {s}' + (f' "{txt[:22]}"' if txt else "")
order = {"FAIL": 0, "pass": 1, "n/a": 2}
lines = ["| Page | Element | State | Theme | Measured | fg | bg | Ratio | Need | Result |", "|---|---|---|---|---|---|---|---|---|---|"]
for r in sorted(out, key=lambda r: (r["page"], label(r), r["state"], r["theme"])):
    res = {"FAIL": f'**fail**, {r["why"]}', "pass": "pass" + (f' ({r["why"]})' if r["why"] else ""), "n/a": f'not required: {r["why"]}' if r["why"] else "n/a"}[r["st"]]
    if r["need"] == "exempt": res = "exempt: inactive control"
    lines.append(f'| {r["page"]} | {label(r)} | {r["state"]} | {T(r["theme"])} | {r["kind"]} | `{r["fg"]}` | `{r["bg"]}` | {r["ratio"]} | {r["need"]} | {res} |')
open("table.md", "w").write("\n".join(lines) + "\n")
sw = ["| Page | Theme | Text elements | Colour pairs | Lowest pair | Ratio | Below 4.5:1 |", "|---|---|---|---|---|---|---|"]
for s in sweeps:
    m = s["min"]; f = "; ".join(f'`{z["fg"]}` on `{z["bg"]}` {z["ratio"]} ("{z["ex"][:16]}")' for z in s["fails"]) or "none"
    sw.append(f'| {s["page"]} | {T(s["theme"])} | {s["elements"]} | {s["pairs"]} | `{m["fg"]}` on `{m["bg"]}` ("{m["ex"][:20]}") | {m["ratio"]} | {f} |')
open("sweep.md", "w").write("\n".join(sw) + "\n")
from collections import Counter
print(len(out), Counter(r["st"] for r in out), Counter((r["st"], r["why"]) for r in out if r["st"] == "FAIL"))
# coverage per state class
cls = {"text": lambda r: r["kind"].startswith("text"), "icon": lambda r: r["kind"] == "icon", "default": lambda r: r["state"] == "default", "hover": lambda r: r["state"] == "hover", "focus ring": lambda r: r["state"] == "focus" and r["kind"] == "ring", "disabled": lambda r: r["state"] == "disabled", "current/selected row": lambda r: ("row" in r["element"].lower() and r["state"] in ("current", "selected")) or "Table row selected" in r["element"] or "Table row current" in r["element"], "chips": lambda r: "chip" in r["element"].lower() or "Pill" in r["element"], "badges": lambda r: "adge" in r["element"], "pips": lambda r: "pip" in r["element"], "links": lambda r: r["element"].startswith("Link"), "status colours": lambda r: "status" in r["element"].lower()}
for k, f in cls.items(): print(k, {th: sum(1 for r in out if f(r) and r["theme"].endswith(th)) for th in ["dark", "light"]})

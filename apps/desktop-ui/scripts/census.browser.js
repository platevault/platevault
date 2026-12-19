// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Rendered census over `#main`, run by scripts/census.mjs after route load.
 * The per-route policy is scripts/census-budget-baseline.json.
 * It reads React dev fibers for Button roles and the owner names in rawBy and handRolledBy, so evaluate
 * this in the page's main world by injecting a script element.
 *
 * Columns (budgets in §4 and §7.4):
 *   btn / combos   Button elements / distinct variant×size combinations
 *   dt / raw       DataTable tables / any other <table>
 *   sort / headers sortable data headers / all data headers with text
 *   ttl            visible `title=` attributes (ttlTruncation: those on truncated text, the T2 exception)
 *   tip            glyph tips: HelpTip (helpTip) and NoteMarker (noteMarker)
 *   pill           pills rendered as a link or a button
 *   handRolled     <button>/[role=button] that is no Button, primitive part, pill, glyph tip or DataTable control
 *   menus          menu triggers (aria-haspopup=menu)
 *   overflowX      px the document scrolls sideways
 *   rowMisalign    side-by-side columns of a two-column page (data-detail-columns, unless marked data-columns-free) whose last boxes end more than 1 px apart
 *   cards          Home and Target detail only: emptyCenters (the empty text's centre from the card's, per axis), each Box's header height and title top, how far its lowest full-width background ends above its inner bottom (surfaceGap), and how far each empty state sits from the centre of the room under its headers (emptyOffsets), and how far each table's opaque wrapper ends below the table (tableGaps)
 * DataTable marks non-data headers with data-column-kind="selection", "action", or "static".
 * Missing data-column-kind and data-column-kind="data" mark columns as data and count for sort.
 */
window.__censusResult = (() => {
  const main = document.querySelector("#main")
  if (!main) return { route: location.hash.slice(1) || "/", error: "no #main" }

  const visible = (el) => el.getClientRects().length > 0
  const text = (el) => (el.getAttribute("aria-label") || el.innerText || "").replace(/\s+/g, " ").trim().slice(0, 60)
  const fiberOf = (el) => {
    const key = Object.keys(el).find((k) => k.startsWith("__reactFiber$"))
    return key ? el[key] : null
  }
  /** The nearest component above a DOM node with this name. */
  const componentAbove = (el, name) => {
    for (let fiber = fiberOf(el), depth = 0; fiber && depth < 40; fiber = fiber.return, depth += 1) {
      if (typeof fiber.type === "function" && fiber.type.name === name) return fiber
    }
    return null
  }
  /** The component whose render created this DOM node. */
  const ownerName = (el) => {
    const owner = fiberOf(el)?._debugOwner
    return typeof owner?.type === "function" ? owner.type.name : null
  }
  const role = (el) => {
    const props = componentAbove(el, "Button")?.memoizedProps
    return props ? `${props.variant ?? "default"}/${props.size ?? "default"}` : "unknown"
  }
  const tally = (values) => values.reduce((acc, v) => ({ ...acc, [v]: (acc[v] ?? 0) + 1 }), {})
  const classOf = (el) => (typeof el.className === "string" ? el.className : el.getAttribute("class") ?? "")

  const buttons = [...main.querySelectorAll("[data-slot=button]")].filter(visible)
  const combos = tally(buttons.map(role))
  const header = main.querySelector("header")
  const headerActions = header ? [...header.querySelectorAll("[data-slot=button]")].filter(visible).map((el) => `${text(el)} (${role(el)})`) : []

  const tables = [...main.querySelectorAll("table")].filter(visible)
  // DataTable ownership is the data-datatable mark its table carries, so a minified build counts the same as dev.
  const dataTables = tables.filter((t) => t.hasAttribute("data-datatable"))
  const rawTables = tables.filter((t) => !dataTables.includes(t))
  const headerCells = [...main.querySelectorAll("thead th")].filter((th) => visible(th) && th.innerText.trim())
  const dataHeaders = headerCells.filter((th) => !th.hasAttribute("data-column-kind") || th.dataset.columnKind === "data")
  const sortable = dataHeaders.filter((th) => th.hasAttribute("aria-sort") || th.querySelector("button:not([role=checkbox])"))

  const titled = [...main.querySelectorAll("[title]")].filter((el) => visible(el) && el.getAttribute("title").trim())
  const truncates = (el) => /(^|\s)(truncate|line-clamp-\d)(\s|$)/.test(classOf(el))

  const isTip = (el) => el.matches("button[aria-describedby]") && classOf(el).includes("before:absolute") && classOf(el).includes("rounded-full")
  const tips = [...main.querySelectorAll("button[aria-describedby]")].filter((el) => visible(el) && isTip(el))
  const isPill = (el) => el.hasAttribute("data-pill") || ["rounded-full", "ring-inset", "h-5"].every((c) => classOf(el).split(/\s+/).includes(c))
  const controls = [...main.querySelectorAll("a, button, [role=button], [role=link]")].filter(visible)
  const pills = controls.filter(isPill)
  const handRolled = [...main.querySelectorAll("button, [role=button]")].filter(
    (el) => visible(el) && !el.hasAttribute("data-slot") && !el.closest("[data-slot=button]") && !isTip(el) && !isPill(el) && ownerName(el) !== "DataTable",
  )
  const doc = document.documentElement
  // Columns that start on one line beside each other share a row; their last boxes must end on one line too.
  const rows = []
  for (const grid of main.querySelectorAll("[data-detail-columns]:not([data-columns-free])")) {
    const columns = [...grid.children].filter(visible).map((column) => {
      // A grid whose cells are the boxes themselves (Home) makes each box its own column.
      const boxes = column.matches("[data-slot=box]") ? [column] : [...column.querySelectorAll(":scope > [data-slot=box]")].filter(visible)
      const r = column.getBoundingClientRect()
      return { top: r.top, left: r.left, bottom: boxes.at(-1)?.getBoundingClientRect().bottom ?? r.bottom, ids: boxes.map((b) => b.getAttribute("aria-labelledby")?.replace(/-title$/, "") ?? "box") }
    })
    for (const column of columns) {
      const row = rows.find((g) => g.grid === grid && Math.abs(g.top - column.top) <= 1)
      if (row) row.columns.push(column)
      else rows.push({ grid, top: column.top, columns: [column] })
    }
  }
  const sideBySide = rows.filter((row) => row.columns.length > 1)
  const misaligned = sideBySide.filter((row) => {
    const bottoms = row.columns.map((c) => c.bottom)
    return Math.max(...bottoms) - Math.min(...bottoms) > 1
  })
  // Home's cards: a card taller than its content stays one surface, with its empty state centred in it.
  const route = location.hash.slice(1) || "/"
  const opaque = (el) => !/^(transparent|rgba\(0, 0, 0, 0\))$|\/\s*0\)$/.test(getComputedStyle(el).backgroundColor)
  const px = (n) => Math.round(n * 100) / 100
  // Out-of-flow boxes (absolute, fixed), or boxes inside one, take no room in their parent's flow: they are never a sibling or a reference edge.
  const flowless = (el) => /^(absolute|fixed)$/.test(getComputedStyle(el).position)
  const outOfFlow = (el, stop) => {
    for (let node = el; node && node !== stop; node = node.parentElement) if (flowless(node)) return true
    return false
  }
  // emptyOffsets reads an offset only where layout boxes define it, and reports { unmeasured: reason } anywhere else, which the home rule fails.
  // A rect is its layout box when nothing from it up to the card transforms, zooms, scrolls or insets it. The empty state's own
  // transform or inset is the displacement being measured, so it is exempt. The empty state must be in flow in boxes that stack their
  // children top to bottom, or absolute with a positioned, unfiltered, uncontained, non-grid containing block inside the card; a fixed
  // one is never measured.
  const moves = (s) => ["transform", "translate", "rotate", "scale", "offsetPath"].some((k) => s[k] && s[k] !== "none") || (s.zoom && s.zoom !== "1")
  const insets = (s) => ["top", "right", "bottom", "left"].filter((k) => s[k] !== "auto" && parseFloat(s[k]) !== 0)
  const scrolls = (s) => /auto|scroll|hidden/.test(s.overflowX + s.overflowY)
  // shortcut: a sticky box with only top or left insets of 0 or less is at rest when its scroller is unscrolled, which holds while its
  // normal position lies inside that scroller; upgrade if a card ever pulls a sticky box above its scroller with a negative margin.
  const stickyAtRest = (node, s) => {
    if (["bottom", "right"].some((k) => s[k] !== "auto") || ["top", "left"].some((k) => parseFloat(s[k]) > 0)) return false
    for (let a = node.parentElement; a; a = a.parentElement) if (scrolls(getComputedStyle(a))) return a.scrollTop === 0 && a.scrollLeft === 0
    return window.scrollX === 0 && window.scrollY === 0
  }
  /** Why el's rect is not its layout box, or null when it is. Above the card only a scale matters: it shrinks every reading. */
  const notLayout = (el, box, self = null) => {
    for (let node = el; node; node = node.parentElement) {
      const s = getComputedStyle(node)
      if (node !== self && moves(s)) return "transformed box"
      if (node !== self && s.position === "relative" && insets(s).length > 0) return "inset relative box"
      if (node !== self && s.position === "sticky" && !stickyAtRest(node, s)) return "stuck sticky box"
      if (node !== el && (node.scrollTop !== 0 || node.scrollLeft !== 0)) return "scrolled box"
      if (node === box) {
        for (let up = box.parentElement; up; up = up.parentElement) if (moves(getComputedStyle(up))) return "transformed box around the card"
        return null
      }
    }
    return "outside the card"
  }
  // A box whose in-flow children stack top to bottom in DOM order, one per line. A block container (a table cell included) or a flex
  // column, with no reverse, wrap, columns, order, float or inline-level child; a table row with one cell; a row group of rows; a
  // table of header, body then footer groups. Only there is every earlier sibling above the empty state's branch and every later one below.
  const stacks = (node) => {
    const s = getComputedStyle(node)
    if (s.writingMode !== "horizontal-tb" || s.columnCount !== "auto" || s.columnWidth !== "auto") return "vertical or multicolumn box"
    const kids = [...node.children].filter((child) => !flowless(child) && getComputedStyle(child).display !== "none").map((child) => getComputedStyle(child))
    if (s.display === "table-row") return kids.length === 1 && kids[0].display === "table-cell" ? null : "table row with more than one cell"
    if (/^table-(row|header|footer)-group$/.test(s.display)) return kids.every((c) => c.display === "table-row") ? null : "row group with a non-row child"
    if (s.display === "table") {
      const rank = { "table-header-group": 0, "table-row-group": 1, "table-row": 1, "table-footer-group": 2 }
      const ranks = kids.map((c) => rank[c.display] ?? -1)
      return ranks.every((n, i) => n >= 0 && (i === 0 || n >= ranks[i - 1])) ? null : "table groups out of order"
    }
    const flow = /^(block|flow-root|list-item|table-cell)$/.test(s.display) || (s.display === "flex" && s.flexDirection === "column" && s.flexWrap === "nowrap")
    if (!flow) return `${s.display} ${s.flexDirection} box`
    for (const c of kids) {
      if (c.order !== "0" || c.float !== "none") return "reordered or floated child"
      if (/^(inline|contents|table-)/.test(c.display)) return `${c.display} child`
    }
    return null
  }
  // Anything besides position that makes a box the containing block of an absolute descendant.
  const holdsAbsolute = (s) =>
    s.filter !== "none" ||
    (s.backdropFilter ?? "none") !== "none" ||
    s.perspective !== "none" ||
    /layout|paint|strict|content/.test(s.contain) ||
    /size/.test(s.containerType ?? "") ||
    /transform|perspective|filter|translate|rotate|scale|contain|offset/.test(s.willChange) ||
    (s.contentVisibility ?? "visible") !== "visible"
  const mid = (top, bottom) => (top + bottom) / 2
  const emptyOffset = (empty, { box, inner }) => {
    const position = getComputedStyle(empty).position
    if (position === "fixed") return { unmeasured: "fixed empty state" }
    const own = notLayout(empty, box, empty)
    if (own) return { unmeasured: own }
    const e = empty.getBoundingClientRect()
    if (position === "absolute") {
      // Centred in its containing block's padding box, with no sibling or header taking room from it.
      for (let node = empty.parentElement; node; node = node.parentElement) {
        const s = getComputedStyle(node)
        if (holdsAbsolute(s)) return { unmeasured: "filtered or contained containing block" }
        if (s.position !== "static") {
          if (/^inline|^contents$/.test(s.display)) return { unmeasured: "inline containing block" }
          if (/grid/.test(s.display)) return { unmeasured: "grid containing block" }
          const b = node.getBoundingClientRect()
          return px(Math.abs(mid(e.top, e.bottom) - mid(b.top + parseFloat(s.borderTopWidth), b.bottom - parseFloat(s.borderBottomWidth))))
        }
        if (node === box) break
      }
      return { unmeasured: "containing block outside the card" }
    }
    if (outOfFlow(empty.parentElement, box)) return { unmeasured: "inside an out-of-flow box" }
    // In flow: the room is what every box from its parent up to the card leaves it. At each level the box must stack its children;
    // its content box bounds the room, its earlier in-flow children (the card's header, Tonight's darkness and Moon list) end it
    // above and its later ones (a notice under the table) below.
    const above = []
    const below = []
    const levels = []
    for (let child = empty; child !== box; child = child.parentElement) {
      const level = child.parentElement
      const flat = stacks(level)
      if (flat) return { unmeasured: `room does not stack top to bottom: ${flat}` }
      levels.push(level)
      const kids = [...level.children].filter((el) => visible(el) && !flowless(el))
      const at = kids.indexOf(child)
      above.push(...kids.slice(0, at))
      below.push(...kids.slice(at + 1))
    }
    for (const el of [...above, ...below]) {
      const reason = notLayout(el, box)
      if (reason) return { unmeasured: `${reason} above or below it` }
    }
    const edges = levels.map((level) => {
      const b = level.getBoundingClientRect()
      const s = getComputedStyle(level)
      return { top: b.top + parseFloat(s.borderTopWidth) + parseFloat(s.paddingTop), bottom: b.bottom - parseFloat(s.borderBottomWidth) - parseFloat(s.paddingBottom) }
    })
    const top = Math.max(...edges.map((x) => x.top), ...above.map((el) => el.getBoundingClientRect().bottom))
    const bottom = Math.min(inner.bottom, ...edges.map((x) => x.bottom), ...below.map((el) => el.getBoundingClientRect().top))
    return px(Math.abs(mid(e.top, e.bottom) - mid(top, bottom)))
  }
  const cards =
    route !== "/" && !route.startsWith("/targets/")
      ? []
      : [...main.querySelectorAll("[data-slot=box]")].filter(visible).map((box) => {
          const r = box.getBoundingClientRect()
          const style = getComputedStyle(box)
          const inner = { left: r.left + parseFloat(style.borderLeftWidth), right: r.right - parseFloat(style.borderRightWidth), bottom: r.bottom - parseFloat(style.borderBottomWidth) }
          const header = box.querySelector(":scope > [data-chrome]")
          const body = box.querySelector(":scope > [data-box-body]") ?? box.lastElementChild
          const surfaces = [...body.querySelectorAll("*")].filter((el) => {
            const b = el.getBoundingClientRect()
            return visible(el) && opaque(el) && b.left <= inner.left + 1 && b.right >= inner.right - 1
          })
          const lowest = Math.max(...surfaces.map((el) => el.getBoundingClientRect().bottom), -Infinity)
          const emptyOffsets = [...box.querySelectorAll("[data-slot=empty]")].filter(visible).map((empty) => emptyOffset(empty, { box, r, inner, header, body }))
          // Each empty state's text against the visible card: how far its centre sits from the room's centre, per axis.
          // A table's lone full-width state cell counts too, so an empty table that draws no empty state is measured, not skipped.
          const emptyCenters = [...box.querySelectorAll("[data-slot=empty], tbody > tr:only-child > td[colspan]")].filter(visible).map((empty) => {
            const range = document.createRange()
            range.selectNodeContents(empty)
            const t = range.getBoundingClientRect()
            const above = [header, ...box.querySelectorAll("thead")].filter((el) => el && !outOfFlow(el, box) && el.getBoundingClientRect().bottom <= t.top + 1)
            const top = Math.max(r.top, ...above.map((el) => el.getBoundingClientRect().bottom))
            return { dx: px(Math.abs((t.left + t.right) / 2 - (inner.left + inner.right) / 2)), dy: px(Math.abs((t.top + t.bottom) / 2 - (top + inner.bottom) / 2)) }
          })
          // How far each table's opaque wrapper (inside the card) runs past the table's own bottom.
          const tableGaps = [...body.querySelectorAll("table")].filter(visible).map((table) => {
            const t = table.getBoundingClientRect()
            let wrapper = 0
            for (let el = table.parentElement; el && el !== box; el = el.parentElement) if (opaque(el)) wrapper = Math.max(wrapper, el.getBoundingClientRect().bottom)
            return wrapper === 0 ? 0 : px(wrapper - t.bottom)
          })
          return {
            id: box.getAttribute("aria-labelledby")?.replace(/-title$/, "") ?? "box",
            top: px(r.top),
            left: px(r.left),
            right: px(r.right),
            bottom: px(r.bottom),
            tableGaps,
            titleTop: px(box.querySelector("h2, h3, h4")?.getBoundingClientRect().top ?? r.top),
            header: px(header?.getBoundingClientRect().height ?? 0),
            surfaceGap: lowest === -Infinity ? 0 : px(inner.bottom - lowest),
            emptyOffsets,
            emptyCenters,
          }
        })

  return {
    route: location.hash.slice(1) || "/",
    h1: main.querySelector("h1")?.innerText.trim() ?? null,
    btn: buttons.length,
    combos: Object.keys(combos).length,
    combosByRole: combos,
    headerActions,
    dt: dataTables.length,
    raw: rawTables.length,
    rawBy: tally(rawTables.map((t) => ownerName(t) ?? "unknown")),
    sort: sortable.length,
    headers: headerCells.length,
    dataHeaders: dataHeaders.length,
    ttl: titled.length,
    ttlTruncation: titled.filter(truncates).length,
    tip: tips.length,
    helpTip: tips.filter((el) => el.querySelector("svg")).length,
    noteMarker: tips.filter((el) => !el.querySelector("svg")).length,
    pill: pills.length,
    handRolled: handRolled.length,
    handRolledBy: tally(handRolled.map((el) => ownerName(el) ?? "unknown")),
    menus: [...main.querySelectorAll("[aria-haspopup=menu]")].filter(visible).length,
    overflowX: Math.max(0, doc.scrollWidth - doc.clientWidth),
    rows: sideBySide.map((row) => row.columns.map((c) => `${c.ids.join("+")}@${Math.round(c.bottom)}`).join(" | ")),
    rowMisalign: misaligned.length,
    cards,
    pageErrors: window.__censusPageErrors ?? [],
  }
})()

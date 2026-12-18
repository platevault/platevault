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
  // The edges of the containing block a box is measured against: the content edge for an in-flow box, the padding edge for an out-of-flow one (its containing block is the nearest positioned ancestor's padding box).
  const containingEdges = (el, stop) => {
    let block = el.parentElement
    if (flowless(el)) while (block && block !== stop && getComputedStyle(block).position === "static") block = block.parentElement
    block = block ?? stop
    const b = block.getBoundingClientRect()
    const s = getComputedStyle(block)
    const inFlow = !flowless(el)
    return {
      top: b.top + parseFloat(s.borderTopWidth) + (inFlow ? parseFloat(s.paddingTop) : 0),
      bottom: b.bottom - parseFloat(s.borderBottomWidth) - (inFlow ? parseFloat(s.paddingBottom) : 0),
    }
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
          const emptyOffsets = [...box.querySelectorAll("[data-slot=empty]")].filter(visible).map((empty) => {
            const e = empty.getBoundingClientRect()
            const above = [header, ...box.querySelectorAll("thead")].filter((el) => el && !outOfFlow(el, box) && el.getBoundingClientRect().bottom <= e.top + 1)
            const top = Math.max(r.top, ...above.map((el) => el.getBoundingClientRect().bottom))
            // An out-of-flow empty state centres in its own containing block, with no sibling or header taking room from it.
            if (outOfFlow(empty, box)) {
              const own = containingEdges(empty, box)
              return px(Math.abs((e.top + e.bottom) / 2 - (own.top + own.bottom) / 2))
            }
            // A block above the empty state in normal flow and in its column (Tonight's darkness and Moon list) takes room too: the state centres in what is left.
            // Out-of-flow siblings (absolute, fixed) and blocks in another column take none, and the room stays inside the containing block's content box.
            const inColumn = (el) => {
              const b = el.getBoundingClientRect()
              return b.right > e.left + 1 && b.left < e.right - 1 && b.bottom <= e.top + 1 && !outOfFlow(el, box)
            }
            const before = []
            for (let el = empty; el && el !== box; el = el.parentElement) for (let s = el.previousElementSibling; s; s = s.previousElementSibling) if (visible(s) && inColumn(s)) before.push(s)
            const content = containingEdges(empty, box)
            const roomTop = Math.max(top, content.top, ...before.map((el) => el.getBoundingClientRect().bottom))
            // The room ends at the containing block's content box, or where the body's next in-flow block (a notice under the table) starts.
            const holder = [...body.children].find((child) => child.contains(empty))
            const after = holder ? [...body.children].slice([...body.children].indexOf(holder) + 1).filter((el) => visible(el) && !outOfFlow(el, box)) : []
            const bottom = Math.min(inner.bottom, content.bottom, ...after.map((el) => el.getBoundingClientRect().top))
            return px(Math.abs((e.top + e.bottom) / 2 - (roomTop + bottom) / 2))
          })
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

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
 *   cards          Home and Target detail only: emptyCenters (the empty text's centre from its room's, per axis), each Box's header height and title top, how far its lowest full-width background ends above its inner bottom (surfaceGap), and how far each empty state sits from the centre of its room (emptyOffsets), and how far each table's opaque wrapper ends below the table (tableGaps)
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
  // A DataTable of fewer than two rows renders plain headers (nothing to sort), so its headers are outside the P4 sort rule.
  const sortableTable = (table) => !table?.hasAttribute("data-datatable") || table.querySelectorAll(":scope > tbody > tr[data-row]").length > 1
  const headerCells = [...main.querySelectorAll("thead th")].filter((th) => visible(th) && th.innerText.trim())
  const dataHeaders = headerCells.filter((th) => (!th.hasAttribute("data-column-kind") || th.dataset.columnKind === "data") && sortableTable(th.closest("table")))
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
  // Home's emptyOffsets and Target's emptyCenters read against one room: the element itself when it is marked, the marked box
  // directly inside it (an empty table's state cell wraps its room), else the nearest [data-census-room] around it, which the
  // component marks (a Box body, the space under Tonight's sky list).
  // A reading is the signed raw distance from the room's content-box centre (negative is above or left). It holds only when the room
  // and every box above it up to the card have no transform, zoom or scroll offset, and nothing around the card transforms or zooms.
  // Anything else reads { unmeasured: reason }, which fails the census at every viewport: no room, a room that is not a block, flex or
  // grid box, a fixed empty state, an absolute one its room does not contain, or one in an open
  // dialog or popover (the top layer, not the card).
  const identity = (s) =>
    (s.transform === "none" || new DOMMatrixReadOnly(s.transform).isIdentity) &&
    ["translate", "rotate", "scale", "offsetPath"].every((k) => !s[k] || s[k] === "none") &&
    (!s.zoom || s.zoom === "1" || s.zoom === "normal")
  /** Why a rect inside from is not in the card's layout space, or null. Scroll counts up to the card; transform and zoom up to the root. */
  const warped = (from, box) => {
    let inCard = true
    for (let node = from; node; node = node.parentElement) {
      if (!identity(getComputedStyle(node))) return inCard ? "transformed or zoomed box" : "transformed or zoomed box around the card"
      if (inCard && (node.scrollTop !== 0 || node.scrollLeft !== 0)) return "scrolled box"
      if (node === box) inCard = false
    }
    return null
  }
  const topLayer = (el) => {
    if (el.closest("dialog[open]")) return true
    try {
      return Boolean(el.closest(":popover-open"))
    } catch {
      return false
    }
  }
  /** The room's content box in client coordinates: its client area (inside borders and scrollbars) less padding. */
  const contentBox = (room) => {
    const b = room.getBoundingClientRect()
    const s = getComputedStyle(room)
    const left = b.left + room.clientLeft + parseFloat(s.paddingLeft)
    const top = b.top + room.clientTop + parseFloat(s.paddingTop)
    return {
      left,
      right: left + room.clientWidth - parseFloat(s.paddingLeft) - parseFloat(s.paddingRight),
      top,
      bottom: top + room.clientHeight - parseFloat(s.paddingTop) - parseFloat(s.paddingBottom),
    }
  }
  // shortcut: a whitelist of room boxes whose client area is their real content area. Inline, table-cell, contents and list-item
  // rooms read unmeasured; widen it only with a browser control. A collapsed-border cell reports half its border as clientLeft, so a
  // table's empty state uses a block wrapper inside the cell as its room: that box has its own borders, and border-collapse (which
  // Tailwind's preflight sets on every table, and which every descendant inherits) does not move it.
  const MEASURABLE = new Set(["block", "flex", "grid"])
  const mid = (low, high) => (low + high) / 2
  /** The content box of el's room, or { unmeasured }. Home and Target both measure through this one path. */
  const roomOf = (el, box) => {
    if (topLayer(el)) return { unmeasured: "inside an open dialog or popover" }
    if (getComputedStyle(el).position === "fixed") return { unmeasured: "fixed empty state" }
    const room = el.matches("[data-census-room]") ? el : (el.querySelector(":scope > [data-census-room]") ?? el.parentElement?.closest("[data-census-room]"))
    if (!room || !box.contains(room)) return { unmeasured: "no data-census-room around it in the card" }
    if (!MEASURABLE.has(getComputedStyle(room).display) || room.getClientRects().length === 0) return { unmeasured: `room display ${getComputedStyle(room).display} is not block, flex or grid` }
    // An absolute empty state centres in its containing block, so that block must be the room itself, and not a grid (whose area would
    // be): its offset parent is the room, and no box between them contains absolute boxes by filter, contain, perspective or will-change.
    const holds = (s) => !identity(s) || [s.filter, s.backdropFilter ?? "none", s.perspective, s.contain].some((v) => v !== "none") || s.willChange !== "auto"
    const between = []
    for (let node = el.parentElement; node && node !== room && node !== el; node = node.parentElement) between.push(node)
    if (el !== room && getComputedStyle(el).position === "absolute" && (el.offsetParent !== room || /grid/.test(getComputedStyle(room).display) || between.some((node) => holds(getComputedStyle(node))))) return { unmeasured: "absolute, contained by a box other than its room" }
    const reason = warped(room, box)
    return reason ? { unmeasured: reason } : { content: contentBox(room) }
  }
  /** emptyOffsets: the empty state's box against its room, down. */
  const emptyOffset = (empty, box) => {
    const room = roomOf(empty, box)
    if (room.unmeasured) return room
    const e = empty.getBoundingClientRect()
    return mid(e.top, e.bottom) - mid(room.content.top, room.content.bottom)
  }
  /** emptyCenters: the state's text against the same room, across and down. */
  const emptyCentre = (empty, box) => {
    const room = roomOf(empty, box)
    if (room.unmeasured) return room
    const range = document.createRange()
    range.selectNodeContents(empty)
    const t = range.getBoundingClientRect()
    return { dx: mid(t.left, t.right) - mid(room.content.left, room.content.right), dy: mid(t.top, t.bottom) - mid(room.content.top, room.content.bottom) }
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
          const emptyOffsets = [...box.querySelectorAll("[data-slot=empty]")].filter(visible).map((empty) => emptyOffset(empty, box))
          // Each empty state's text against its room, per axis. A table's lone full-width state cell counts too, so an empty table
          // that draws no empty state is measured, not skipped.
          const emptyCenters = [...box.querySelectorAll("[data-slot=empty], tbody > tr:only-child > td[colspan]")].filter(visible).map((empty) => emptyCentre(empty, box))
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

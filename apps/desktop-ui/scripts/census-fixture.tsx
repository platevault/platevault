import { createElement } from "react"
import { createRoot } from "react-dom/client"
function Button({ children, variant = "default", size = "default" }: { children?: React.ReactNode; variant?: string; size?: string }) {
  return createElement("button", { "data-slot": "button", "data-variant": variant, "data-size": size }, children)
}

// The census recognises a DataTable by this mark on its table, as the real component's forwards it.
function DataTable({ children, style }: { children?: React.ReactNode; style?: React.CSSProperties }) {
  return createElement("table", { "data-datatable": "", style }, children)
}

function FixtureHead() {
  return createElement("thead", null,
    createElement("tr", { style: { height: 44 } },
      createElement("th", { "aria-sort": "ascending", style: { padding: 0 } }, "Name"),
      createElement("th", { "data-column-kind": "selection", style: { padding: 0 } }, "Select"),
      createElement("th", { "data-column-kind": "action", style: { padding: 0 } }, "Actions"),
      createElement("th", { "data-column-kind": "static", style: { padding: 0 } }, "Preview"),
    ),
  )
}

function CentreCard({ id, shift, table = false, floating = false, text = false, place }: { id: string; shift: number; table?: boolean; floating?: boolean; text?: boolean; place?: "transformed" | "fixed" | "unmarked" }) {
  // Each card marks the empty state's room with data-census-room, a flex:1 box under the list, as the components do.
  // An absolute sibling reaching 4px below the list: out of flow and outside the room, so it takes no room from the empty state.
  // table makes that sibling the fixture's DataTable, absolute with a 44px header and two rows (so its headers sort): its thead is out of the room too.
  // floating makes the empty state itself absolute, filling its room. text puts the list as a bare text line, outside the room.
  // place puts the room under a transformed box, the empty state fixed to the viewport, or the room unmarked.
  const overlay = table
    ? createElement(DataTable, { style: { position: "absolute", top: 0, left: 0, borderSpacing: 0 } }, createElement(FixtureHead),
        createElement("tbody", null, createElement(Row, null, createElement("td", null, "a")), createElement(Row, null, createElement("td", null, "b"))))
    : createElement("div", { style: { position: "absolute", top: 0, left: 0, width: 12, height: 44 } })
  const shifted = { display: "flex", alignItems: "center", justifyContent: "center", transform: `translateY(${shift}px)` }
  const emptyStyle =
    place === "fixed"
      ? { ...shifted, position: "fixed", top: 0, left: 0, width: 120, height: 20 }
      : floating
        ? { ...shifted, position: "absolute", top: 0, right: 0, bottom: 0, left: 0 }
        : { ...shifted, flex: 1 }
  const room = createElement(
    "div",
    { "data-census-room": place === "unmarked" ? undefined : "", style: { position: "relative", display: "flex", flex: 1, flexDirection: "column" } },
    createElement("div", { "data-slot": "empty", style: emptyStyle }, "Empty"),
  )
  return createElement(
    "div",
    { "data-slot": "box", "aria-labelledby": `${id}-title`, style: { display: "flex", flexDirection: "column", height: 300, width: 400, border: "1px solid #666" } },
    createElement("div", { "data-chrome": "", style: { height: 32 } }, createElement("span", { id: `${id}-title` }, id)),
    createElement(
      "div",
      { "data-box-body": "", style: { position: "relative", display: "flex", flex: 1, flexDirection: "column" } },
      text ? "List" : createElement("div", { style: { height: 40 } }, "List"),
      overlay,
      place === "transformed" ? createElement("div", { style: { display: "flex", flex: 1, flexDirection: "column", transform: "translateX(1px)" } }, room) : room,
    ),
  )
}

function Row({ children, detail }: { children?: React.ReactNode; detail?: boolean }) {
  return createElement("tr", detail ? null : { "data-row": "" }, children)
}

// One session row with its detail row holding a file table: neither table has two rows of its own to sort.
function NestedFixture() {
  return createElement(
    "main",
    { id: "main", "aria-label": "Census fixture" },
    createElement(DataTable, null,
      createElement("thead", null, createElement("tr", null, createElement("th", null, "Session"))),
      createElement("tbody", null,
        createElement(Row, null, createElement("td", null, "S1")),
        createElement(Row, { detail: true },
          createElement("td", null,
            createElement(DataTable, null,
              createElement("thead", null, createElement("tr", null, createElement("th", null, "File"))),
              createElement("tbody", null, createElement(Row, null, createElement("td", null, "f.fit"))),
            ),
          ),
        ),
      ),
    ),
  )
}

function CensusFixture() {
  if (location.search === "?nested") return createElement(NestedFixture)
  return createElement(
    "main",
    { id: "main", "aria-label": "Census fixture" },
    createElement(CentreCard, { id: "fixture-centred", shift: 0 }),
    createElement(CentreCard, { id: "fixture-displaced", shift: 4 }),
    createElement(CentreCard, { id: "fixture-table-header", shift: 4, table: true }),
    createElement(CentreCard, { id: "fixture-floating", shift: 4, floating: true }),
    createElement(CentreCard, { id: "fixture-text", shift: 4, text: true }),
    createElement(CentreCard, { id: "fixture-transformed", shift: 4, place: "transformed" }),
    createElement(CentreCard, { id: "fixture-fixed", shift: 4, place: "fixed" }),
    createElement(CentreCard, { id: "fixture-unmarked", shift: 4, place: "unmarked" }),
    createElement("header", null, createElement(Button, { variant: "default", size: "sm" }, "Open library")),
    createElement("p", null, "Fixture page for exercising the rendered census before app routes exist."),
  )
}

createRoot(document.getElementById("root")!).render(createElement(CensusFixture))


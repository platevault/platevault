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

function CentreCard({ id, shift, table = false, floating = false }: { id: string; shift: number; table?: boolean; floating?: boolean }) {
  // An absolute sibling reaching 4px below the list: out of flow, so it takes no room from the empty state.
  // table makes that sibling the fixture's DataTable, absolute with a 44px header: its thead is out of flow too.
  // floating makes the empty state itself absolute, to be measured against its own containing block.
  const overlay = table
    ? createElement(DataTable, { style: { position: "absolute", top: 0, left: 0, borderSpacing: 0 } }, createElement(FixtureHead))
    : createElement("div", { style: { position: "absolute", top: 0, left: 0, width: 12, height: 44 } })
  const emptyStyle = floating
    ? { position: "absolute", top: 0, right: 0, bottom: 0, left: 0, display: "flex", alignItems: "center", justifyContent: "center", transform: `translateY(${shift}px)` }
    : { flex: 1, display: "flex", alignItems: "center", justifyContent: "center", transform: `translateY(${shift}px)` }
  return createElement(
    "div",
    { "data-slot": "box", "aria-labelledby": `${id}-title`, style: { display: "flex", flexDirection: "column", height: 300, width: 400, border: "1px solid #666" } },
    createElement("div", { "data-chrome": "", style: { height: 32 } }, createElement("span", { id: `${id}-title` }, id)),
    createElement(
      "div",
      { "data-box-body": "", style: { position: "relative", display: "flex", flex: 1, flexDirection: "column" } },
      createElement("div", { style: { height: 40 } }, "List"),
      overlay,
      createElement("div", { "data-slot": "empty", style: emptyStyle }, "Empty"),
    ),
  )
}

function CensusFixture() {
  return createElement(
    "main",
    { id: "main", "aria-label": "Census fixture" },
    createElement(CentreCard, { id: "fixture-centred", shift: 0 }),
    createElement(CentreCard, { id: "fixture-displaced", shift: 4 }),
    createElement(CentreCard, { id: "fixture-table-header", shift: 4, table: true }),
    createElement(CentreCard, { id: "fixture-floating", shift: 4, floating: true }),
    createElement("header", null, createElement(Button, { variant: "default", size: "sm" }, "Open library")),
    createElement("p", null, "Fixture page for exercising the rendered census before app routes exist."),
  )
}

createRoot(document.getElementById("root")!).render(createElement(CensusFixture))


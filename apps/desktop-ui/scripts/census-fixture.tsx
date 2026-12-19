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

function CentreCard({ id, shift, table = false, floating = false, place }: { id: string; shift: number; table?: boolean; floating?: boolean; place?: "transformed" | "fixed" }) {
  // An absolute sibling reaching 4px below the list: out of flow, so it takes no room from the empty state.
  // table makes that sibling the fixture's DataTable, absolute with a 44px header: its thead is out of flow too.
  // floating makes the empty state itself absolute, to be measured against its own containing block.
  // place puts it where no layout box defines its offset: absolute under a transformed box, or fixed to the viewport.
  const overlay = table
    ? createElement(DataTable, { style: { position: "absolute", top: 0, left: 0, borderSpacing: 0 } }, createElement(FixtureHead))
    : createElement("div", { style: { position: "absolute", top: 0, left: 0, width: 12, height: 44 } })
  const shifted = { display: "flex", alignItems: "center", justifyContent: "center", transform: `translateY(${shift}px)` }
  const emptyStyle =
    place === "fixed"
      ? { ...shifted, position: "fixed", top: 0, left: 0, width: 120, height: 20 }
      : floating || place === "transformed"
        ? { ...shifted, position: "absolute", top: 0, right: 0, bottom: 0, left: 0 }
        : { ...shifted, flex: 1 }
  const empty = createElement("div", { "data-slot": "empty", style: emptyStyle }, "Empty")
  return createElement(
    "div",
    { "data-slot": "box", "aria-labelledby": `${id}-title`, style: { display: "flex", flexDirection: "column", height: 300, width: 400, border: "1px solid #666" } },
    createElement("div", { "data-chrome": "", style: { height: 32 } }, createElement("span", { id: `${id}-title` }, id)),
    createElement(
      "div",
      { "data-box-body": "", style: { position: "relative", display: "flex", flex: 1, flexDirection: "column" } },
      createElement("div", { style: { height: 40 } }, "List"),
      overlay,
      place === "transformed"
        ? createElement("div", { style: { height: 120, transform: "translateX(1px)" } }, createElement("div", null, empty))
        : empty,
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
    createElement(CentreCard, { id: "fixture-transformed", shift: 4, place: "transformed" }),
    createElement(CentreCard, { id: "fixture-fixed", shift: 4, place: "fixed" }),
    createElement("header", null, createElement(Button, { variant: "default", size: "sm" }, "Open library")),
    createElement("p", null, "Fixture page for exercising the rendered census before app routes exist."),
  )
}

createRoot(document.getElementById("root")!).render(createElement(CensusFixture))


import { createElement } from "react"
import { createRoot } from "react-dom/client"
function Button({ children, variant = "default", size = "default" }: { children?: React.ReactNode; variant?: string; size?: string }) {
  return createElement("button", { "data-slot": "button", "data-variant": variant, "data-size": size }, children)
}

// The census recognises a DataTable by this mark on its table, as the real component's forwards it.
function DataTable({ children }: { children?: React.ReactNode }) {
  return createElement("table", { "data-datatable": "" }, children)
}

function CentreCard({ id, shift }: { id: string; shift: number }) {
  // An absolute sibling reaching 4px below the list: out of flow, so it takes no room from the empty state.
  return createElement(
    "div",
    { "data-slot": "box", "aria-labelledby": `${id}-title`, style: { display: "flex", flexDirection: "column", height: 300, width: 400, border: "1px solid #666" } },
    createElement("div", { "data-chrome": "", style: { height: 32 } }, createElement("span", { id: `${id}-title` }, id)),
    createElement(
      "div",
      { "data-box-body": "", style: { position: "relative", display: "flex", flex: 1, flexDirection: "column" } },
      createElement("div", { style: { height: 40 } }, "List"),
      createElement("div", { style: { position: "absolute", top: 0, left: 0, width: 12, height: 44 } }),
      createElement("div", { "data-slot": "empty", style: { flex: 1, display: "flex", alignItems: "center", justifyContent: "center", transform: `translateY(${shift}px)` } }, "Empty"),
    ),
  )
}

function CensusFixture() {
  return createElement(
    "main",
    { id: "main", "aria-label": "Census fixture" },
    createElement(CentreCard, { id: "fixture-centred", shift: 0 }),
    createElement(CentreCard, { id: "fixture-displaced", shift: 4 }),
    createElement("header", null, createElement(Button, { variant: "default", size: "sm" }, "Open library")),
    createElement("section", null,
      createElement(DataTable, null,
        createElement("thead", null,
          createElement("tr", null,
            createElement("th", { "aria-sort": "ascending" }, "Name"),
            createElement("th", { "data-column-kind": "selection" }, "Select"),
            createElement("th", { "data-column-kind": "action" }, "Actions"),
            createElement("th", { "data-column-kind": "static" }, "Preview"),
          ),
        ),
      ),
    ),
    createElement("p", null, "Fixture page for exercising the rendered census before app routes exist."),
  )
}

createRoot(document.getElementById("root")!).render(createElement(CensusFixture))


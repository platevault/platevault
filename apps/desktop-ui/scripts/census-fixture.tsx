import { createElement } from "react"
import { createRoot } from "react-dom/client"
function Button({ children, variant = "default", size = "default" }: { children?: React.ReactNode; variant?: string; size?: string }) {
  return createElement("button", { "data-slot": "button", "data-variant": variant, "data-size": size }, children)
}

// The census recognises a DataTable by this mark on its table, as the real component's forwards it.
function DataTable({ children }: { children?: React.ReactNode }) {
  return createElement("table", { "data-datatable": "" }, children)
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
        createElement("tbody", null,
          createElement(Row, null, createElement("td", null, "a")),
          createElement(Row, null, createElement("td", null, "b")),
        ),
      ),
    ),
    createElement("p", null, "Fixture page for exercising the rendered census before app routes exist."),
  )
}

createRoot(document.getElementById("root")!).render(createElement(CensusFixture))


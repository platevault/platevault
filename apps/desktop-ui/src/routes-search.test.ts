/**
 * The app router's search contract end to end (spec 020 FR-005): every URL
 * the app links to today still opens its route with its keys, an unknown key
 * or a bad value leaves the URL, and the Import sheet's keys stay on every
 * page. The pages are not drawn: only the router resolves each URL.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { describe, expect, it } from "vitest"
import { createAppRouter } from "@/routes"

async function open(href: string) {
  const router = createAppRouter(createMemoryHistory({ initialEntries: ["/"] }))
  await router.load()
  await router.navigate({ href })
  const { location, matches } = router.state
  return { pathname: location.pathname, search: location.search as Record<string, unknown>, route: matches.at(-1)?.routeId }
}

/** Every URL the app builds today (links, redirects, status-bar counters), its route and the search it keeps. */
const URLS: readonly [href: string, route: string, search: Record<string, string>][] = [
  ["/", "/app/", {}],
  ["/design-system?review=s1&reviewStep=target", "/app/design-system", { review: "s1", reviewStep: "target" }],
  ["/sessions?filter=needs-target", "/app/sessions", { filter: "needs-target" }],
  ["/sessions?filter=needs-review&issues=with-issues&q=m42&group=night", "/app/sessions", { filter: "needs-review", issues: "with-issues", q: "m42", group: "night" }],
  ["/sessions?issues=with-issues&severity=warning&library=1", "/app/sessions", { issues: "with-issues", severity: "warning", library: "1" }],
  ["/sessions?pending=1", "/app/sessions", { pending: "1" }],
  ["/sessions/s1?step=target", "/app/sessions/$sessionId", { step: "target" }],
  ["/sessions/s1?step=rig", "/app/sessions/$sessionId", { step: "rig" }],
  ["/sessions/s1?step=review", "/app/sessions/$sessionId", { step: "review" }],
  ["/projects?issues=with-issues", "/app/projects", { issues: "with-issues" }],
  ["/projects?new=open&target=t1&targetName=M%2031", "/app/projects", { new: "open", target: "t1", targetName: "M 31" }],
  ["/projects?new=open&target=t1&targetName=M%2031&rig=r1", "/app/projects", { new: "open", target: "t1", targetName: "M 31", rig: "r1" }],
  ["/projects/p1?stage=view&apply=open", "/app/projects/$projectId", { stage: "view", apply: "open" }],
  ["/projects/p1?stage=calibrate", "/app/projects/$projectId", { stage: "calibrate" }],
  ["/projects/p1?stage=wrap-up", "/app/projects/$projectId", { stage: "wrap-up" }],
  ["/projects/p1?duplicate=open&issues=with-issues&site=s1", "/app/projects/$projectId", { duplicate: "open", issues: "with-issues", site: "s1" }],
  ["/targets?project=p1&rig=project&site=s1", "/app/targets", { project: "p1", rig: "project", site: "s1" }],
  ["/targets?q=m31&lookup=1", "/app/targets", { q: "m31", lookup: "1" }],
  ["/targets?view=planned&night=2026-12-11", "/app/targets", { view: "planned", night: "2026-12-11" }],
  ["/targets?mode=browse&cat=messier%2Cngc&good=Ha%2COIII&fav=no", "/app/targets", { mode: "browse", cat: "messier,ngc", good: "Ha,OIII", fav: "no" }],
  ["/targets?preset=fits_nicely&sort=-img_time&saved=sp1&rig=rig-1", "/app/targets", { preset: "fits_nicely", sort: "-img_time", saved: "sp1", rig: "rig-1" }],
  ["/targets/t1?site=s1&night=2026-12-11&rig=project&project=p1&q=m", "/app/targets/$targetId", { site: "s1", night: "2026-12-11", rig: "project", project: "p1", q: "m" }],
  ["/activity?issues=with-issues", "/app/activity", { issues: "with-issues" }],
  ["/settings/locations?locationId=l1", "/app/settings/locations", { locationId: "l1" }],
  ["/settings/locations?issues=with-issues", "/app/settings/locations", { issues: "with-issues" }],
  ["/settings/locations?add=captures", "/app/settings/locations", { add: "captures" }],
  ...["appearance", "help", "equipment", "matching", "naming", "sites", "targets", "goal-templates", "applications", "about"].map(
    (section): [string, string, Record<string, string>] => [`/settings/${section}`, `/app/settings/${section}`, {}],
  ),
  ["/setup", "/setup", {}],
]

describe("every URL the app links to still opens", () => {
  it.each(URLS)("%s", async (href, route, search) => {
    const at = await open(href)
    expect(at.route).toBe(route)
    expect(at.search).toEqual(search)
  })

  it("follows the redirects: bare /settings, the old setup steps and /import", async () => {
    expect(await open("/settings")).toMatchObject({ pathname: "/settings/appearance", search: {} })
    expect(await open("/setup/locations")).toMatchObject({ pathname: "/setup", search: {} })
    expect(await open("/import?step=run&import=i1")).toMatchObject({ pathname: "/", search: { sheet: "import", importId: "i1", importStep: "run" } })
    expect(await open("/import?location=l1")).toMatchObject({ pathname: "/", search: { sheet: "import", importLocation: "l1" } })
  })
})

describe("each route drops what it does not declare", () => {
  it("drops an unknown key and keeps the typed one", async () => {
    expect((await open("/targets?q=m31&unknown=x")).search).toEqual({ q: "m31" })
    expect((await open("/sessions/s1?step=review&tab=2")).search).toEqual({ step: "review" })
    expect((await open("/setup?anything=1")).search).toEqual({})
  })

  it("drops a typed key's bad value", async () => {
    expect((await open("/sessions/s1?step=bogus")).search).toEqual({})
    expect((await open("/targets?fav=maybe&preset=nope&q=m31")).search).toEqual({ q: "m31" })
    expect((await open("/projects/p1?stage=elsewhere&apply=yes")).search).toEqual({})
    expect((await open("/targets?night=not-a-date&sort=bogus&cat=nope&good=X&q=m31")).search).toEqual({ q: "m31" })
    expect((await open("/targets/t1?night=2027-02-29&site=s1")).search).toEqual({ site: "s1" })
    expect((await open("/targets/t1?night=2028-02-29")).search).toEqual({ night: "2028-02-29" })
    expect((await open("/settings/locations?sheet=import&importStep=bogus")).search).toEqual({ sheet: "import" })
    expect(await open("/import?step=bogus&import=i1")).toMatchObject({ pathname: "/", search: { sheet: "import", importId: "i1" } })
  })

  it("keeps the Import sheet's keys over any page, Setup's included", async () => {
    const sheet = { sheet: "import", importId: "i1", importStep: "run", importLocation: "l1" }
    expect((await open("/settings/locations?sheet=import&importId=i1&importStep=run&importLocation=l1&junk=1")).search).toEqual(sheet)
    expect((await open("/setup?sheet=import&importId=i1&importStep=run&importLocation=l1")).search).toEqual(sheet)
    expect((await open("/targets/t1?site=s1&sheet=import&importId=i1&importStep=run&importLocation=l1")).search).toEqual({ site: "s1", ...sheet })
  })
})

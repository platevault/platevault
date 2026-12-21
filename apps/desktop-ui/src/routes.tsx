/**
 * The route table (shell-owned). The router alone composes pages: a feature
 * exports its page components and the shell registers them here, so a
 * feature never imports another (I6). Session intake receives the review
 * workspace through `SessionIntakeProps` (app/shell-contract.ts) from this
 * file, never from the review feature.
 *
 * Only built pages are registered. The source list, go-to keys, palette and
 * status-bar links follow the registered routes (app/navigation.ts), so a
 * page lights up its row, key and links by adding its route here. Paths
 * follow HARNESS-V5-IA § Screens: `/`, `/projects`, `/projects/$projectId`,
 * `/targets`, `/targets/$targetId`, `/sessions`, `/sessions/$sessionId`
 * (`?step=` is session intake), `/sessions/$sessionId/duplicates` (its
 * Duplicates review), `/calibration`, `/activity`,
 * `/settings/<section>` and `/setup`. Bare `/settings` opens the
 * first section: the source-list row and `G ,` open that path.
 * An owning page filters its rows to those with issues on
 * `?issues=with-issues` (the status-bar counters' links).
 * `/import` draws no page: it opens the Import sheet over the page the
 * user was on (features/library/import-sheet.tsx), so every link to it
 * keeps working and the page behind keeps its state.
 *
 * Every app page hangs off the one app window (`AppShell`), and so does the
 * catch-all not-found route, so moving between them never remounts the
 * window or its status bar. First-run setup is the one exception: its page
 * hangs off the root (`framelessPages`) and draws its own SetupFrame,
 * with no source list, toolbar or status bar. Hash history keeps the static
 * build portable inside the Tauri webview. Each route accepts only the
 * search keys lib/route-contract.ts declares for it; the app router runs in
 * strict search mode, so any other key, or a value that does not parse,
 * leaves the URL. A page that reads a new key declares it there.
 */
import { type AnyRoute, type AnyRouter, createHashHistory, createRootRoute, createRoute, createRouter, lazyRouteComponent, redirect, type RouterHistory } from "@tanstack/react-router"
import type { JSX } from "react"
import { AppShell, NotFoundPage, RootLayout, RouteErrorPage, ShellErrorPage } from "@/app/shell"
import { HomePage } from "@/features/library/home-page"
import { ImportSheet, importSheetRedirect } from "@/features/library/import-sheet"
import { CalibrationPage } from "@/features/library/calibration-page"
import { SessionPage } from "@/features/library/session-page"
import { SessionsPage } from "@/features/library/sessions-page"
import { DuplicatesReviewPage } from "@/features/library/duplicates-review"
import { SessionReview } from "@/features/review/review-workspace"
import { SessionUnknownFilters } from "@/features/settings/session-unknown-filters"
import { ProjectPage } from "@/features/projects/project-page"
import { DeveloperModeCheck } from "@/features/settings/developer-mode"
import { NewProjectDialog } from "@/features/projects/new-project-dialog"
import { ProjectsPage } from "@/features/projects/projects-page"
import { TargetPage } from "@/features/targets/target"
import { TargetsPage } from "@/features/targets/targets"
import { ActivityPage } from "@/features/settings/activity-page"
import { AboutPage } from "@/features/settings/about-page"
import { SoftwareUpdatePage } from "@/features/settings/software-update-page"
import { AppearancePage } from "@/features/settings/appearance-page"
import { ApplicationsPage } from "@/features/settings/applications-page"
import { EquipmentPage } from "@/features/settings/equipment-page"
import { GoalTemplatesPage } from "@/features/settings/goal-templates-page"
import { HelpPage } from "@/features/settings/help-page"
import { SettingsLayout } from "@/features/settings/layout"
import { LocationsPage } from "@/features/settings/locations-page"
import { MatchingPage } from "@/features/settings/matching-page"
import { NamingPage } from "@/features/settings/naming-page"
import { SetupPage } from "@/features/settings/setup-pages"
import { SitesPage } from "@/features/settings/sites-page"
import { TargetLookupPage } from "@/features/settings/target-lookup-page"
import { overlaySearch, type RoutePath, routeSearch, stringifySearch, stringSearch } from "@/lib/route-contract"


/** Pages that draw their own frame: they hang off the root, outside the app window. */
type FramelessPages = (root: AnyRoute) => AnyRoute[]

/** What the root draws over every page, Setup's included, such as the Import sheet. */
type Overlay = () => JSX.Element

/**
 * Whether the URL already holds a kept search value. A list (`?rig=`) is written as the key once per
 * value, so a list of one reads back as a single value: it is the same URL, and redirecting to it loops.
 */
function sameValue(read: unknown, kept: unknown): boolean {
  if (!Array.isArray(kept)) return read === kept
  const values = Array.isArray(read) ? read : [read]
  return values.length === kept.length && values.every((v, i) => v === kept[i])
}

/** The shell's root and app-window routes around `pages`, the routes that hang off the window, then the catch-all not-found route; `frameless` pages hang off the root itself. With `strictSearch`, a URL whose search holds a key or value its route does not accept is replaced by the one it does. */
function shellRouteTree(pages: (appWindow: AnyRoute) => AnyRoute[], frameless: FramelessPages, Overlay?: Overlay, strictSearch = false) {
  // The overlay sits at the root, so it also opens over the frameless pages (Setup).
  const layout = Overlay
    ? () => (
        <>
          <RootLayout />
          <Overlay />
        </>
      )
    : RootLayout
  const root = createRootRoute({
    component: layout,
    errorComponent: ShellErrorPage,
    validateSearch: overlaySearch,
    beforeLoad: ({ matches, location, cause }) => {
      if (!strictSearch || cause === "preload") return
      // The deepest match's strict search holds only what every route on the path accepted.
      const kept: Record<string, unknown> = matches.at(-1)?._strictSearch ?? {}
      const search: Record<string, unknown> = location.search
      const same = Object.keys(search).length === Object.keys(kept).length && Object.entries(kept).every(([key, value]) => sameValue(search[key], value))
      if (!same) throw redirect({ to: location.pathname, search: kept, hash: location.hash, state: location.state, replace: true, resetScroll: false })
    },
  })
  const appWindow = createRoute({ getParentRoute: () => root, id: "app", component: AppShell, errorComponent: ShellErrorPage, notFoundComponent: NotFoundPage })
  const notFound = createRoute({ getParentRoute: () => appWindow, path: "$", component: NotFoundPage })
  return root.addChildren([...frameless(root), appWindow.addChildren([...pages(appWindow), notFound])])
}

/** The shell's router over `pages`; the app passes its built pages, a test its own. */
export function createShellRouter(history: RouterHistory, pages: (appWindow: AnyRoute) => AnyRoute[], frameless: FramelessPages = () => [], overlay?: Overlay, options: { strictSearch?: boolean } = {}) {
  return createRouter({ routeTree: shellRouteTree(pages, frameless, overlay, options.strictSearch), history, scrollRestoration: true, defaultErrorComponent: RouteErrorPage, stringifySearch, search: { strict: options.strictSearch ?? false } })
}

type SectionOf<P> = P extends `/settings${infer Section extends `/${string}`}` ? Section : never
/** A Settings section's path under `/settings`, as the route contract names it. */
type SettingsSection = SectionOf<RoutePath>

/** Settings: the section list beside the open section; bare `/settings` opens the first section. */
function settingsPages(appWindow: AnyRoute): AnyRoute {
  const settings = createRoute({ getParentRoute: () => appWindow, path: "/settings", component: SettingsLayout, validateSearch: routeSearch("/settings") })
  const section = (path: SettingsSection, component: () => JSX.Element) => createRoute({ getParentRoute: () => settings, path, component, validateSearch: routeSearch(`/settings${path}` as const) })
  return settings.addChildren([
    createRoute({ getParentRoute: () => settings, path: "/", beforeLoad: () => { throw redirect({ to: "/settings/appearance", replace: true }) } }),
    section("/appearance", AppearancePage),
    section("/help", HelpPage),
    section("/locations", LocationsPage),
    section("/equipment", EquipmentPage),
    section("/matching", MatchingPage),
    section("/naming", NamingPage),
    section("/sites", SitesPage),
    section("/targets", TargetLookupPage),
    section("/goal-templates", GoalTemplatesPage),
    section("/applications", ApplicationsPage),
    section("/updates", SoftwareUpdatePage),
    section("/about", AboutPage),
  ])
}

/** First-run setup (LIB-FR-01, LIB-FR-31, D-W172): one page at `/setup`; the former step paths redirect to it. */
function setupPages(root: AnyRoute): AnyRoute[] {
  return [
    createRoute({ getParentRoute: () => root, path: "/setup", component: SetupPage, validateSearch: routeSearch("/setup") }),
    ...["/setup/locations", "/setup/index"].map((path) => createRoute({ getParentRoute: () => root, path, beforeLoad: () => { throw redirect({ to: "/setup", replace: true }) } })),
  ]
}

/** `/import`: no page of its own; it opens the Import sheet over the page the router last showed (`behind`). */
export function importRoute(appWindow: AnyRoute, behind: () => AnyRouter["state"]["resolvedLocation"]): AnyRoute {
  return createRoute({
    getParentRoute: () => appWindow,
    path: "/import",
    validateSearch: routeSearch("/import"),
    beforeLoad: ({ search, cause }) => {
      if (cause === "preload") return
      const page = behind()
      throw importSheetRedirect(stringSearch(search), page ? { pathname: page.pathname, search: stringSearch(page.search) } : undefined)
    },
  })
}

/** The built pages; `/import` opens its sheet over the page `behind` returns. */
/** Sessions, with the Projects feature's New Project sheet handed in for Add to Project (features do not import each other). */
function SessionsWithNewProject() {
  return <SessionsPage newProject={NewProjectDialog} />
}

/** The design-system reference is a developer surface: it is registered, and its code bundled, only in a dev build. */
function designSystemRoutes(appWindow: AnyRoute): AnyRoute[] {
  if (!import.meta.env.DEV) return []
  const component = lazyRouteComponent(() => import("@/app/catalogue/design-system-page"), "DesignSystemPage")
  return [createRoute({ getParentRoute: () => appWindow, path: "/design-system", component, validateSearch: routeSearch("/design-system") })]
}

function appPages(appWindow: AnyRoute, behind: () => AnyRouter["state"]["resolvedLocation"]): AnyRoute[] {
  return [
    ...designSystemRoutes(appWindow),
    createRoute({ getParentRoute: () => appWindow, path: "/", component: HomePage, validateSearch: routeSearch("/") }),
    createRoute({ getParentRoute: () => appWindow, path: "/sessions", component: SessionsWithNewProject, validateSearch: routeSearch("/sessions") }),
    createRoute({ getParentRoute: () => appWindow, path: "/sessions/$sessionId", component: () => <SessionPage review={SessionReview} unknownFilters={SessionUnknownFilters} />, validateSearch: routeSearch("/sessions/$sessionId") }),
    createRoute({ getParentRoute: () => appWindow, path: "/sessions/$sessionId/duplicates", component: DuplicatesReviewPage, validateSearch: routeSearch("/sessions/$sessionId/duplicates") }),
    importRoute(appWindow, behind),
    createRoute({ getParentRoute: () => appWindow, path: "/projects", component: ProjectsPage, validateSearch: routeSearch("/projects") }),
    createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: () => <ProjectPage developerMode={DeveloperModeCheck} />, validateSearch: routeSearch("/projects/$projectId") }),
    createRoute({ getParentRoute: () => appWindow, path: "/targets", component: TargetsPage, validateSearch: routeSearch("/targets") }),
    createRoute({ getParentRoute: () => appWindow, path: "/targets/$targetId", component: TargetPage, validateSearch: routeSearch("/targets/$targetId") }),
    createRoute({ getParentRoute: () => appWindow, path: "/calibration", component: CalibrationPage, validateSearch: routeSearch("/calibration") }),
    createRoute({ getParentRoute: () => appWindow, path: "/activity", component: ActivityPage, validateSearch: routeSearch("/activity") }),
    // FR-042: pages the palette does not list; their old paths land on the page that holds the content.
    createRoute({ getParentRoute: () => appWindow, path: "/plan", beforeLoad: () => { throw redirect({ to: "/targets", replace: true }) } }),
    createRoute({ getParentRoute: () => appWindow, path: "/storage", beforeLoad: () => { throw redirect({ to: "/settings/locations", replace: true }) } }),
    settingsPages(appWindow),
  ]
}

/** The app's router; tests pass a memory history. */
export function createAppRouter(history: RouterHistory = createHashHistory()) {
  const router: AnyRouter = createShellRouter(history, (appWindow) => appPages(appWindow, () => router.state.resolvedLocation), setupPages, ImportSheet, { strictSearch: true })
  return router as ReturnType<typeof createShellRouter>
}

export type AppRouter = ReturnType<typeof createAppRouter>

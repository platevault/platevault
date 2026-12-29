/**
 * S3 Project (`/projects/$projectId`; 065 PRJ-FR-07): one page per tab,
 * Sessions · Calibrate · View · Output. Every tab shares the
 * header: the path, the lifecycle badge, Apply… as the one primary while the
 * Project is open, and the Project ▾ menu (Edit…, Duplicate…, Wrap up…, `wrap-up.tsx`). A Closing,
 * Closed or Archived Project is locked for good (PRJ-FR-32): Edit… stays in
 * the menu, unavailable with "Project closed · Duplicate ▸", the notice slot
 * names when it closed, and Duplicate… continues it on the current pins.
 *
 * Search keys: `?stage=` picks the tab (Sessions by default); the old
 * `?stage=wrap-up` redirects to the Project page; `?apply=open` opens the Apply sheet on the View tab;
 * `?duplicate=open` opens Duplicate… once and leaves the URL;
 * `?issues=with-issues` (the status-bar counters' link) opens the Project,
 * whose own issues are in the Project ▾ menu with Dismiss and Restore.
 * Planner opens Targets with `?project=`, this Project's rigs and the picked
 * planning site. The Planning box sits above the tabs on every tab.
 *
 * Moving to another Project remounts the page under its id, so no selection,
 * draft or open sheet carries from one Project to the next (astro-plan-409cm.9).
 */
import { useQuery } from "@tanstack/react-query"
import { useNavigate, useParams, useSearch } from "@tanstack/react-router"
import { Copy, FolderKanban, History, Pencil, RefreshCw, Telescope } from "lucide-react"
import { type ReactNode, useEffect, useRef, useState } from "react"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { ProjectPageProps } from "@/app/shell-contract"
import type { Action } from "@/components/app/contracts"
import { DetailSkeleton, EmptyState, type PageNotice } from "@/components/app/feedback"
import type { PathItem } from "@/components/app/page"
import { StatusBadge } from "@/components/app/status"
import type { ObjectMenu, PageViews } from "@/components/templates/parts"
import { withIssueItems } from "@/components/app/issue-actions"
import { formatDateTime } from "@/lib/format"
import { usePlanningSite } from "@/components/domain/planning-site"
import { useProjectIssues } from "./issues"
import { CalibrateTab } from "./calibrate-tab"
import { DuplicateProjectDialog } from "./duplicate-dialog"
import { ProjectDetailsDialog } from "./details-dialog"
import { OutputTab } from "./output-tab"
import { PlanningLead } from "./planning-box"
import { useCloseRun } from "./close-run"
import { applyMissing, closedSnapshotQuery, inputsQuery, isLocked, type ProjectHeader, useProjectHeader, useProjectRecord } from "./queries"
import { SessionsTab } from "./sessions-tab"
import { ViewTab } from "./view-tab"
import { useWrapUp, type WrapUpChrome } from "./wrap-up"

export const PROJECT_TABS = ["sessions", "calibrate", "view", "output"] as const
type ProjectTabId = (typeof PROJECT_TABS)[number]

type Search = Record<string, string | undefined>

function tabOf(stage: string | undefined): ProjectTabId {
  return PROJECT_TABS.find((id) => id === stage) ?? "sessions"
}

/** The header every tab of the Project shares. */
interface ProjectChrome {
  path: PathItem[]
  status: ReactNode
  actions: Action[]
  menu: ObjectMenu
  notice: PageNotice | null
  views: PageViews
}

/** What each tab body receives: the Project's header, the shared chrome and the page's search keys. */
export interface ProjectTabProps {
  header: ProjectHeader
  chrome: ProjectChrome
  search: Search
  /** Settings' Developer Mode row, from the router. */
  developerMode?: ProjectPageProps["developerMode"]
}

export function ProjectPage({ developerMode }: ProjectPageProps = {}) {
  const { projectId = "" } = useParams({ strict: false }) as { projectId?: string }
  // Keyed by id: a different Project is a fresh page, never the last one's state (astro-plan-409cm.9).
  return <ProjectRoute key={projectId} projectId={projectId} developerMode={developerMode} />
}

function ProjectRoute({ projectId, developerMode }: { projectId: string } & ProjectPageProps) {
  const m = useMessages()
  const search = useSearch({ strict: false }) as Search
  const { header, error, refetch } = useProjectHeader(projectId)
  if (error) {
    const retry: Action = { id: "retry-project", label: m.verb_retry(), run: async () => void (await refetch()) }
    return <EmptyState icon={FolderKanban} title={m.projects_read_failed()} titleAs="h1" action={<ActionButton action={retry} />} />
  }
  if (header === undefined) return <DetailSkeleton label={m.common_loading()} />
  if (header === null) return <EmptyState icon={FolderKanban} title={m.project_missing_title()} titleAs="h1" action={null} />
  return <ProjectView header={header} search={search} developerMode={developerMode} />
}

function ProjectView({ header, search, developerMode }: { header: ProjectHeader; search: Search } & ProjectPageProps) {
  const navigate = useNavigate()
  const tab = tabOf(search.stage)
  const [editing, setEditing] = useState(false)
  const [duplicating, setDuplicating] = useState(false)
  const tabChosen = useRef(false)
  const wrapUp = useWrapUp(header)
  const chrome = useProjectChrome(header, tab, wrapUp, {
    edit: () => setEditing(true),
    duplicate: () => setDuplicating(true),
    tabChosen: () => {
      tabChosen.current = true
    },
  })
  // Each tab is its own page, so a tab switch replaces the tab list the user just used: focus moves to the new list's
  // selected tab (WCAG 2.4.3).
  useEffect(() => {
    if (!tabChosen.current) return
    tabChosen.current = false
    // One frame later: focusing in this commit reaches the tab before the tab list has indexed it, and the list then
    // highlights no tab, so none keeps a Tab stop (J42 S13).
    const frame = requestAnimationFrame(() => selectedTab(chrome.views.label)?.focus())
    return () => cancelAnimationFrame(frame)
  }, [tab, chrome.views.label])
  // `?duplicate=open` (the locked Edit…'s blocker link) opens Duplicate… once and leaves the URL.
  const duplicateLinked = search.duplicate === "open"
  useEffect(() => {
    if (!duplicateLinked) return
    setDuplicating(true)
    void navigate({ to: "/projects/$projectId", params: { projectId: header.id }, search: withoutKey(search, "duplicate"), replace: true })
  }, [duplicateLinked, header.id, navigate, search])
  // The Wrap up stage is gone (D-W180): an old link lands on the Project page.
  const wrapUpLinked = search.stage === "wrap-up"
  useEffect(() => {
    if (!wrapUpLinked) return
    void navigate({ to: "/projects/$projectId", params: { projectId: header.id }, search: {}, replace: true })
  }, [wrapUpLinked, header.id, navigate])

  const props: ProjectTabProps = { header, chrome, search, developerMode }
  return (
    <>
      <TabBody tab={tab} {...props} />
      {wrapUp.dialogs}
      <ProjectDetailsDialog header={header} open={editing} onOpenChange={setEditing} />
      <DuplicateProjectDialog header={header} open={duplicating} onOpenChange={setDuplicating} />
    </>
  )
}

function TabBody({ tab, ...props }: ProjectTabProps & { tab: ProjectTabId }) {
  switch (tab) {
    case "calibrate":
      return <CalibrateTab {...props} />
    case "view":
      return <ViewTab {...props} />
    case "output":
      return <OutputTab {...props} />
    case "sessions":
      return <SessionsTab {...props} />
  }
}

function withoutKey(search: Search, key: string): Search {
  const { [key]: _, ...rest } = search
  return rest
}

/** The selected tab of the tab list named `label`. */
function selectedTab(label: string): HTMLElement | null {
  const list = [...document.querySelectorAll<HTMLElement>('[role="tablist"]')].find((l) => l.getAttribute("aria-label") === label)
  return list?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]') ?? null
}

function useProjectChrome(header: ProjectHeader, tab: ProjectTabId, wrapUp: WrapUpChrome, dialogs: { edit: () => void; duplicate: () => void; tabChosen: () => void }): ProjectChrome {
  const m = useMessages()
  const navigate = useNavigate()
  const record = useProjectRecord(header.id)
  const issues = useProjectIssues()
  const locked = isLocked(header.lifecycle)
  // The Project reads Closing from the moment Archive and close is sent, not when the run settles.
  const lifecycle = useCloseRun(header.id)?.phase === "running" ? "closing" : header.lifecycle
  const inputs = useQuery(inputsQuery(header.id))
  const snapshot = useQuery({ ...closedSnapshotQuery(header.id), enabled: locked })
  const planningSite = usePlanningSite()
  const duplicateLink = { to: "/projects/$projectId", params: { projectId: header.id }, search: { duplicate: "open" } }
  const editLabel = m.project_edit()
  const edit: Action = {
    id: "edit",
    label: editLabel,
    icon: Pencil,
    opensDialog: true,
    unavailable: locked
      ? { action: m.actions_blocked({ action: editLabel }), reason: m.project_closed_edit_reason({ closed: m.project_closed(), duplicate: m.project_duplicate() }), blockers: [{ label: m.project_duplicate(), link: duplicateLink }] }
      : record.state === "unavailable"
        ? { action: m.actions_blocked({ action: editLabel }), reason: m.project_record_unavailable(), blockers: [] }
        : record.state === "failed"
          ? { action: m.actions_blocked({ action: editLabel }), reason: m.project_record_failed(), blockers: [] }
          : undefined,
    run: dialogs.edit,
  }
  const duplicate: Action = { id: "duplicate", label: m.project_duplicate(), icon: Copy, opensDialog: true, run: dialogs.duplicate }
  const missingApply = applyMissing(m, header, inputs.data?.desired.sessions.length)
  const apply: Action = {
    id: "apply",
    label: m.project_apply(),
    icon: RefreshCw,
    kind: "primary",
    opensDialog: true,
    unavailable: missingApply ? { action: m.actions_blocked({ action: m.project_apply() }), reason: missingApply, blockers: [] } : undefined,
    run: () => void navigate({ to: "/projects/$projectId", params: { projectId: header.id }, search: { stage: "view", apply: "open" } }),
  }
  // Open in Planner (PRJ-FR-07, J29 S12): the Planned view of Targets scoped to this Project, planning for its rigs at the picked planning site.
  const planner: Action = {
    id: "planner",
    label: m.project_planner(),
    icon: Telescope,
    run: () => void navigate({ to: "/targets", search: { project: header.id, rig: "project", view: "planned", ...(planningSite ? { site: planningSite } : {}) } }),
  }
  const history: Action = { id: "history", label: m.activity_history(), icon: History, run: () => void navigate({ to: "/activity", search: { project: header.id } }) }
  const closedAt = snapshot.data?.takenAt ?? null
  const desired = inputs.data?.desired
  const tabs: PageViews["items"] = [
    { id: "sessions", label: m.project_tab_sessions(), count: desired?.sessions.length },
    { id: "calibrate", label: m.project_tab_calibrate() },
    { id: "view", label: m.project_tab_view(), count: inputs.data && inputs.data.pending.length > 0 ? inputs.data.pending.length : undefined },
    { id: "output", label: m.project_tab_output() },
  ]
  return {
    path: [{ label: m.nav_projects(), link: { to: "/projects" } }],
    status: <StatusBadge kind="project" value={lifecycle} />,
    actions: locked ? [] : [planner, apply],
    menu: {
      label: m.project_noun(),
      items: withIssueItems(m, [edit, ...(record.state === "failed" ? [{ id: "retry-record", label: m.verb_retry(), run: async () => void (await record.retry()) }] : []), duplicate, history, ...(wrapUp.item ? [wrapUp.item] : [])], issues.of(header.id), issues.callbacks),
    },
    notice: locked
      ? {
          tone: "info",
          title: closedAt ? m.project_closed_notice({ date: formatDateTime(closedAt) }) : m.project_closed(),
          actions: (
            <>
              <ActionButton action={duplicate} />
              <ActionButton action={history} />
            </>
          ),
        }
      : null,
    views: {
      label: m.project_views(),
      value: tab,
      items: tabs,
      lead: (
        <>
          {wrapUp.lead}
          <PlanningLead header={header} />
        </>
      ),
      onChange: (id) => {
        dialogs.tabChosen()
        void navigate({ to: "/projects/$projectId", params: { projectId: header.id }, search: id === "sessions" ? {} : { stage: id } })
      },
    },
  }
}

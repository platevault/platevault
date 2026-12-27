/**
 * StepPage (L3 template; plan §3.4, §5). The one host of every staged flow
 * with three or more steps or with persistent state: setup, import, session
 * intake, calibration processes, runs, run groups and Wrap up (F9; two-step
 * tasks use FormDialog `steps`).
 *
 * - Header: the path, the title, its StatusBadge and the object menu ("Run ▾"
 *   with Reopen…, Move to Trash…). No header buttons: Proceed in the footer
 *   is the page's one primary (F1), and step operations sit in the step's
 *   own toolbar (F8).
 * - `strip={false}` drops the step strip for a flow of one step, such as
 *   first-run setup's single page; the footer still carries Proceed.
 * - Optional view tabs (`views`: the Project's "Runs · Wrap up") under the
 *   header; the strip, the region and the footer are the panel of the view.
 * - StepStrip under the header, StepFooter fixed at the bottom of the step
 *   pane, and one step region between them. Strip, footer and region keep
 *   their heights on every step, so a step change moves nothing.
 * - The region scrolls, pads its content and spaces its blocks with the
 *   PageBody rhythm, so a step never wraps blocks just to space them. With
 *   `fill` it is a full-height column with no padding, no rhythm and no
 *   scroll: the step's root takes `flex-1 min-h-0` and scrolls inside
 *   itself (the review Workspace). A fill body's status line (the
 *   Workspace's) joins the StepFooter through `useStepFooterSlot`, so the
 *   page keeps one footer.
 * - The step on screen is `viewing` (the route's `$step`). Steps link to
 *   `flow.linkFor`; a flow on local state passes `onSelectStep` instead.
 *   The order rule (C3) is the flow's: read `stepEditable(flow, viewing)` to
 *   make the region read-only.
 */
import { createContext, type ReactNode, useContext, useState } from "react"
import type { StepFlow } from "@/components/app/contracts"
import type { PageNotice } from "@/components/app/feedback"
import { PageHeader, type PathItem } from "@/components/app/page"
import { FieldBlockersProvider } from "@/components/app/field-blockers-context"
import { StepFooter, StepStrip } from "@/components/app/step-flow"
import { headerActions, headerBar, type ObjectMenu, type PageViews, ViewTabs } from "./parts"

const FooterSlot = createContext<HTMLElement | null>(null)

/** Where a `fill` step body puts its status line: a place in the StepFooter. Null outside a fill region. */
export function useStepFooterSlot(): HTMLElement | null {
  return useContext(FooterSlot)
}

export interface StepPageProps {
  path?: PathItem[]
  title: string
  /** 1 for a route's page; 2 for a catalogue specimen. */
  level?: 1 | 2
  status?: ReactNode
  menu?: ObjectMenu
  flow: StepFlow
  /** The step on screen; default the flow's current step. */
  viewing?: string
  /** A flow on local state: the strip's steps become buttons that call this. */
  onSelectStep?: (stepId: string) => void
  /** Names the step strip: "Run steps". Default "Steps". */
  stepsLabel?: string
  /** Draw the step strip. Default true; false for a flow of one step, which has no step header. */
  strip?: boolean
  notice?: PageNotice | null
  /** View tabs under the header ("Runs · Wrap up"); the step flow is the view on screen. */
  views?: PageViews
  /**
   * The step's body fills the region and scrolls itself: no padding, no rhythm, no region scroll. Its root
   * takes `flex-1 min-h-0` in the region's flex column. Default: the region scrolls and pads.
   */
  fill?: boolean
  /** The viewed step's one region: a toolbar and a DataTable, or Field rows. */
  step: ReactNode
}

export function StepPage({ path, title, level = 1, status, menu, flow, viewing = flow.current, onSelectStep, stepsLabel, strip = true, notice, views, fill = false, step }: StepPageProps) {
  const viewed = flow.steps.find((item) => item.id === viewing)
  const [slot, setSlot] = useState<HTMLElement | null>(null)
  return (
    <div data-template="step" className="flex min-h-0 flex-1 flex-col">
      <PageHeader level={level} path={path} title={title} meta={status} actions={headerActions([], menu)} notice={notice} className={headerBar(level)} />
      <ViewTabs views={views}>
        {strip ? <StepStrip flow={flow} viewing={viewing} onSelect={onSelectStep} label={stepsLabel} /> : null}
        <section
          aria-label={viewed?.label}
          data-step-region={fill ? "fill" : ""}
          className={fill ? "flex min-h-0 flex-1 flex-col overflow-hidden" : "min-h-0 flex-1 space-y-5 overflow-y-auto px-5 py-4"}
        >
          <FieldBlockersProvider blockers={viewing === flow.current ? viewed?.gate?.blockers : undefined}>
            <FooterSlot value={fill ? slot : null}>{step}</FooterSlot>
          </FieldBlockersProvider>
        </section>
        <StepFooter flow={flow} viewing={viewing} status={fill ? <div ref={setSlot} className="flex min-w-0 flex-[1_1_100%] items-center" data-step-footer-status="" /> : undefined} />
      </ViewTabs>
    </div>
  )
}

/**
 * The sidebar Help menu: PlateVault website, GitHub repository, Report a bug.
 * One footer row in the source list's own look; each item opens in the system
 * browser (`help-links.ts`, `api/open-external.ts`).
 */
import { useQuery } from "@tanstack/react-query"
import { Bug, CircleHelp, ExternalLink } from "lucide-react"
import { appVersion } from "@/api/app-info"
import { openExternal } from "@/api/open-external"
import { useMessages } from "@/app/preferences"
import { navRowClass } from "./nav-list"
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu"
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip"
import { bugReportUrl, REPO_URL, WEBSITE_URL } from "./help-links"

export function HelpMenu({ collapsed }: { collapsed: boolean }) {
  const m = useMessages()
  const version = useQuery({ queryKey: ["app", "version"], queryFn: appVersion, staleTime: Number.POSITIVE_INFINITY })
  const open = (url: string) => void openExternal(url).catch(() => {})
  const trigger = (
    <DropdownMenuTrigger render={<button type="button" className={navRowClass({ collapsed })} aria-label={collapsed ? m.help_menu() : undefined} data-help-menu="" />}>
      <CircleHelp aria-hidden="true" className="size-4 shrink-0" />
      {collapsed ? null : <span className="min-w-0 flex-1 truncate text-left">{m.help_menu()}</span>}
    </DropdownMenuTrigger>
  )
  return (
    <DropdownMenu>
      {collapsed ? (
        <Tooltip>
          <TooltipTrigger render={trigger} />
          <TooltipContent side="right">{m.help_menu()}</TooltipContent>
        </Tooltip>
      ) : (
        trigger
      )}
      <DropdownMenuContent side="right" align="end" className="w-52">
        <DropdownMenuItem onClick={() => open(WEBSITE_URL)}>
          <ExternalLink aria-hidden="true" />
          {m.help_website()}
        </DropdownMenuItem>
        <DropdownMenuItem onClick={() => open(REPO_URL)}>
          <ExternalLink aria-hidden="true" />
          {m.help_github()}
        </DropdownMenuItem>
        <DropdownMenuItem onClick={() => open(bugReportUrl(version.data ?? null, navigator.userAgent))}>
          <Bug aria-hidden="true" />
          {m.help_report_bug()}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

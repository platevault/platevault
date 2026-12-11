/**
 * Settings › Software update (J17 S1-S4; spec 051 US10, FR-029..FR-032): the
 * update flow the library host runs (`library_update_*`,
 * apps/desktop/src-tauri/src/commands/library_update.rs), shown and steered
 * here. The host checks, downloads, verifies the signature and installs; this
 * page only reads its status and passes on the user's choice.
 *
 * - Status: `library_update_status`, then each `update:status` push, which
 *   carries the whole status. A push can be lost, so the page reads the status
 *   again once its listener attaches and after each action.
 * - Check for updates never downloads. A found release shows its version and
 *   notes and offers Install now, behind a prompt that PlateVault restarts,
 *   and Install on quit. A failed step names its reason and keeps the way to
 *   retry.
 * - A build with no usable updater answers `provider_unavailable`; the page
 *   says updates are unavailable and offers no check.
 * - Check for updates automatically and Include release candidates are
 *   library preferences (`library_change_preference`).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useCallback, useState } from "react"
import { appVersion } from "@/api/app-info"
import { UPDATE_OFFER_EVENT, UPDATE_STATUS_EVENT, useLibraryEvent } from "@/api/events"
import { failureOf, library, type PreferenceChange, type PreferencesView, type UpdateFailure, type UpdateOffer, type UpdatePhase, type UpdateStatus } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton, onSuccess, useAction } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { Notice, UnknownValue, toast } from "@/components/app/feedback"
import { SwitchField } from "@/components/app/fields"
import { failureMessage } from "@/components/app/run-result"
import { SettingsRow, SettingsSection } from "@/components/app/settings"
import { SettingsPage } from "@/components/templates/settings-page"
import type { Messages } from "@/lib/i18n"
import { Read } from "./parts"

const STATUS_KEY = libraryKey("libraryUpdateStatus")
const PREFERENCES_KEY = libraryKey("libraryPreferences")

/** Phases from which the user may choose Install now (and, before it is set, Install on quit). */
const INSTALLABLE: ReadonlySet<UpdatePhase> = new Set(["available", "download-failed", "install-failed", "install-on-quit"])

/** Why a step failed, in the reader's language; the host's English detail stays in its log. */
export function updateFailureText(m: Messages, failure: UpdateFailure | null): string {
  switch (failure?.code) {
    case undefined:
      return m.update_error_unknown()
    case "network":
      return m.update_error_network()
    case "manifest":
      return m.update_error_manifest()
    case "signature":
      return m.update_error_signature()
    case "identity":
      return m.update_error_identity()
    case "app-replaced":
      return failure.keptAt.length === 0 ? m.update_error_app_replaced() : m.update_error_app_replaced_kept({ path: failure.keptAt.join(", ") })
    case "permission":
      return m.update_error_permission()
    case "install":
      return m.update_error_install()
    case "file-system":
      return m.update_error_file_system()
    case "unsupported":
      return m.update_error_unsupported()
    case "previous-app-not-restored":
      return m.update_error_previous_app_not_restored({ path: failure.keptAt })
  }
}

/** The status line for `status`. */
export function updateStatusText(m: Messages, status: UpdateStatus): string {
  const version = status.version ?? ""
  switch (status.phase) {
    case "idle":
      return m.updates_not_checked()
    case "checking":
      return m.updates_checking()
    case "up-to-date":
      return m.updates_up_to_date()
    case "check-failed":
      return m.updates_check_failed({ message: updateFailureText(m, status.error) })
    case "available":
      return m.updates_available({ version })
    case "downloading":
      return m.updates_downloading({ version })
    case "download-failed":
      return m.updates_download_failed({ message: updateFailureText(m, status.error) })
    case "installing":
      return m.updates_installing({ version })
    case "install-failed":
      return m.updates_install_failed({ message: updateFailureText(m, status.error) })
    case "install-on-quit":
      return m.updates_queued({ version })
  }
}

/** The actions `status` offers: a check before a release is found or after a failed check, the two install choices once one is. */
function updateActions(m: Messages, status: UpdateStatus, includeCandidates: boolean | undefined, reread: () => void): Action[] {
  const after = (pending: ReturnType<Action["run"]>) => onSuccess(pending, reread)
  const actions: Action[] = []
  // A check needs the stored release-candidate choice: guessing it could report "latest" after a stable-only check.
  if (includeCandidates !== undefined && (status.phase === "idle" || status.phase === "up-to-date" || status.phase === "check-failed")) {
    actions.push({
      id: "update-check",
      label: status.phase === "check-failed" ? m.apps_check_again() : m.updates_check_action(),
      run: () => after(library.libraryUpdateCheck(includeCandidates)),
    })
  }
  if (INSTALLABLE.has(status.phase)) {
    const version = status.version ?? ""
    actions.push({
      id: "update-install-now",
      label: m.updates_install_now_action(),
      kind: "primary",
      confirm: { title: m.updates_restart_title({ version }), summary: m.updates_restart_summary(), confirm: { label: m.updates_restart_confirm_action() } },
      run: () => after(library.libraryUpdateInstallNow()),
    })
    if (status.phase !== "install-on-quit") {
      actions.push({ id: "update-install-on-quit", label: m.updates_install_on_quit_action(), run: () => after(library.libraryUpdateInstallOnQuit()) })
    }
  }
  return actions
}

function UpdateStatusRow({ status, includeCandidates }: { status: UpdateStatus; includeCandidates: boolean | undefined }) {
  const m = useMessages()
  const client = useQueryClient()
  const runner = useAction()
  const reread = () => void client.invalidateQueries({ queryKey: STATUS_KEY })
  const actions = updateActions(m, status, includeCandidates, reread)
  return (
    <>
      <SettingsRow label={m.updates_status_label()}>
        <span role="status">{updateStatusText(m, status)}</span>
        {actions.map((action) => (
          <ActionButton key={action.id} action={action} runner={runner} />
        ))}
        {runner.feedback}
        {runner.dialog}
      </SettingsRow>
      {status.body && status.phase !== "up-to-date" ? (
        <SettingsRow label={m.updates_notes()}>
          <div>
            {status.body.split("\n").map((line, index) => (
              <p key={index}>{line}</p>
            ))}
          </div>
        </SettingsRow>
      ) : null}
    </>
  )
}

function PreferenceSwitch({ field, label, help, view }: { field: "automaticUpdateChecks" | "releaseCandidates"; label: string; help: string; view: PreferencesView }) {
  const m = useMessages()
  const client = useQueryClient()
  const change = async (enabled: boolean) => {
    const sent: PreferenceChange = { field, enabled }
    const result = await library.libraryChangePreference(sent)
    if (result.ok) client.setQueryData(PREFERENCES_KEY, result.data)
    else toast({ message: failureMessage(m, result.failure) })
  }
  return <SwitchField label={label} description={help} checked={view.preferences[field]} onChange={(enabled) => void change(enabled)} />
}

export function SoftwareUpdatePage() {
  const m = useMessages()
  const client = useQueryClient()
  const statusQuery = useQuery(libraryQuery("libraryUpdateStatus"))
  const preferences = useQuery(libraryQuery("libraryPreferences"))
  const version = useQuery({ queryKey: ["app", "version"], queryFn: appVersion, staleTime: Number.POSITIVE_INFINITY })
  const push = useCallback((status: UpdateStatus) => client.setQueryData(STATUS_KEY, status), [client])
  const attached = useCallback(() => void client.invalidateQueries({ queryKey: STATUS_KEY }), [client])
  useLibraryEvent(UPDATE_STATUS_EVENT, push, attached)
  const unavailable = failureOf(statusQuery.error)
  const noUpdater = unavailable?.source === "library" && unavailable.error.code === "provider_unavailable"
  const includeCandidates = preferences.data?.preferences.releaseCandidates
  return (
    <SettingsPage title={m.settings_updates()}>
      <SettingsSection title={m.settings_updates()}>
        <SettingsRow label={m.about_version()}>
          {version.data ?? <UnknownValue reason={m.settings_about_version_unknown()} />}
        </SettingsRow>
        {noUpdater ? (
          <SettingsRow label={m.updates_status_label()}>
            <Notice tone="info" title={m.updates_unavailable()} />
          </SettingsRow>
        ) : (
          <Read query={statusQuery} label={m.updates_status_label()}>
            {(status) => <UpdateStatusRow status={status} includeCandidates={includeCandidates} />}
          </Read>
        )}
        {preferences.data ? (
          <>
            <PreferenceSwitch field="automaticUpdateChecks" label={m.updates_automatic()} help={m.updates_automatic_help()} view={preferences.data} />
            <PreferenceSwitch field="releaseCandidates" label={m.updates_candidates()} help={m.updates_candidates_help()} view={preferences.data} />
          </>
        ) : null}
      </SettingsSection>
    </SettingsPage>
  )
}

const OFFER_KEY = libraryKey("libraryUpdateOffer")
const OFFERED: ReadonlySet<UpdatePhase> = new Set(["available", "download-failed", "install-failed"])

/**
 * The in-app update offer (J17 S1), shown above any page when the host
 * chose the in-app channel: the version, its notes, Install now, Install on
 * quit and Later. Later hides it for this window load only; it installs
 * nothing. A system-notification offer shows nothing here.
 */
export function UpdateOfferNotice() {
  const m = useMessages()
  const client = useQueryClient()
  const runner = useAction()
  const [dismissed, setDismissed] = useState<string | null>(null)
  const statusQuery = useQuery(libraryQuery("libraryUpdateStatus"))
  const offerQuery = useQuery(libraryQuery("libraryUpdateOffer"))
  const pushStatus = useCallback(
    (status: UpdateStatus) => {
      client.setQueryData(STATUS_KEY, status)
      void client.invalidateQueries({ queryKey: OFFER_KEY })
    },
    [client],
  )
  const pushOffer = useCallback((offer: UpdateOffer) => client.setQueryData(OFFER_KEY, offer), [client])
  const attached = useCallback(() => void client.invalidateQueries({ queryKey: OFFER_KEY }), [client])
  useLibraryEvent(UPDATE_STATUS_EVENT, pushStatus, attached)
  useLibraryEvent(UPDATE_OFFER_EVENT, pushOffer)
  const status = statusQuery.data
  const offer = offerQuery.data
  if (!status || !offer || offer.channel !== "in-app" || !offer.version) return null
  if (!OFFERED.has(status.phase) || status.version !== offer.version || dismissed === offer.version) return null
  const version = offer.version
  const reread = () => void client.invalidateQueries({ queryKey: STATUS_KEY })
  const actions: Action[] = [...updateActions(m, status, undefined, reread), { id: "update-later", label: m.updates_later_action(), run: async () => setDismissed(version) }]
  return (
    <Notice
      tone="info"
      title={updateStatusText(m, status)}
      className="mx-4 mt-3"
      actions={actions.map((action) => (
        <ActionButton key={action.id} action={action} runner={runner} />
      ))}
    >
      {status.body ? status.body.split("\n").map((line, index) => <p key={index}>{line}</p>) : null}
      {runner.feedback}
      {runner.dialog}
    </Notice>
  )
}

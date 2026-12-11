/**
 * The launch handshake with the library host (spec 057, `library_shell::splash`).
 *
 * - The library window announces boot-ready once its first frame is painted;
 *   the host then shows it and closes the splash.
 * - The splash follows the startup stages the host reports. It asks for the
 *   current stage once its listener is attached, so a stage reported before
 *   the splash loaded still reaches it.
 *
 * Outside the desktop shell there is no host: nothing is announced and no
 * stage arrives.
 */
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event"
import { BOOT_READY_EVENT, inShell, STARTUP_STATUS_EVENT, STARTUP_STATUS_REQUEST_EVENT, type StartupStage } from "./ipc"

export type { StartupStage }

/** Tell the host the interface is ready. Call once the first page has rendered; a task, not an animation frame, so a hidden window still sends it. */
export function announceBootReady(): void {
  if (!inShell()) return
  setTimeout(() => {
    emit(BOOT_READY_EVENT).catch((error: unknown) => {
      // The host's fallback still shows the window; the user waits longer.
      console.error("PlateVault could not announce boot-ready", error)
    })
  }, 0)
}

/** Follow the startup stages; resolves the function that stops following them. */
export async function followStartupStatus(handler: (stage: StartupStage) => void): Promise<UnlistenFn> {
  if (!inShell()) return () => {}
  const unlisten = await listen<StartupStage>(STARTUP_STATUS_EVENT, (message) => handler(message.payload))
  try {
    await emit(STARTUP_STATUS_REQUEST_EVENT)
  } catch (error) {
    unlisten()
    throw error
  }
  return unlisten
}

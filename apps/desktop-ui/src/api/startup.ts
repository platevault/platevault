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
import { emit, } from "@tauri-apps/api/event"
import { BOOT_READY_EVENT, inShell, } from "./ipc"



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


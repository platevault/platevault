/**
 * Import hashing progress (STO-IMP-FR-06): while a preview or a recheck reads
 * the source, the library emits `import_hashing` for each file it hashes, and
 * the dialog shows the pass's count and bytes. A pass the source dropped out
 * of keeps its last count beside the disconnected source; Check again after
 * the remount reads the files again and counts from the start.
 *
 * The event only feeds the line; the preview and status reads stay the truth.
 */
import { useCallback, useState } from "react"
import { IMPORT_HASHING_EVENT, type ImportHashProgress } from "@/api/ipc"
import { useLibraryEvent } from "@/api/events"
import { useMessages } from "@/app/preferences"
import { formatBytes, formatCount } from "@/lib/format"

/** The pass being read (`running`), or the last one, for the import it belongs to (`null` before a preview has one). */
export interface Hashing {
  for: string | null
  running: boolean
  progress: ImportHashProgress | null
}

/** Track hashing progress; `track` runs a preview or recheck call as one pass. */
export function useImportHashing() {
  const [hashing, setHashing] = useState<Hashing | null>(null)
  useLibraryEvent(IMPORT_HASHING_EVENT, (progress) =>
    setHashing((current) => (current?.running && current.for === progress.importId ? { ...current, progress } : current)),
  )
  const track = useCallback(async <T,>(importId: string | null, call: () => Promise<T>, settledFor?: (result: T) => string | null): Promise<T> => {
    setHashing({ for: importId, running: true, progress: null })
    try {
      const result = await call()
      setHashing((current) => current && { ...current, running: false, for: settledFor ? settledFor(result) : current.for })
      return result
    } catch (error) {
      setHashing((current) => current && { ...current, running: false })
      throw error
    }
  }, [])
  return { hashing, track }
}

/** The pass's count and bytes: live while it runs, and kept when the source dropped out of it. */
export function HashingLine({ hashing, importId, sourceOffline }: { hashing: Hashing | null; importId: string | null; sourceOffline: boolean }) {
  const m = useMessages()
  const progress = hashing?.for === importId ? hashing.progress : null
  if (!hashing || !progress) return null
  const cut = !hashing.running && sourceOffline && progress.hashed < progress.total
  if (!hashing.running && !cut) return null
  const values = { done: formatCount(progress.hashed), total: formatCount(progress.total), bytes: formatBytes(progress.hashedBytes), size: formatBytes(progress.totalBytes) }
  return (
    <p role="status" aria-live="polite">
      {cut ? m.import_hashing_stopped(values) : m.import_hashing(values)}
    </p>
  )
}

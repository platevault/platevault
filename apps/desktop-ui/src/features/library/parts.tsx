/**
 * Shared parts of the Home area's pages.
 */
import { failureOf } from "@/api/ipc"
import { readFailureMessage } from "@/components/app/run-result"
import type { Messages } from "@/lib/i18n"

/** A failed read, worded for a table's error row: the library's code from the catalogue, or the transport failure. */
export function readError(m: Messages, error: unknown): string {
  const failure = failureOf(error)
  return failure ? readFailureMessage(m, failure) : m.home_read_failed()
}

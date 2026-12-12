/**
 * What a rig dialog's own writes changed, field by field, so an undo puts back
 * only those (PLAN-EQ-FR-06). Each owned field keeps the value this dialog last
 * committed and the value its first write replaced. Every write and every read
 * of the rig updates it: a field saved since as another value is another
 * editor's, so the dialog lets it go, and an undo never writes over it.
 */

/** Per field: the value this dialog last committed, and the value it replaced. */
export type Owned<R> = Partial<{ [F in keyof R]: { committed: R[F]; replaced: R[F] } }>

/**
 * The rig as read now: each owned field that no longer holds what this dialog
 * committed is let go. `yielded` names those another editor changed; a field
 * back at the value it replaced needs no undo and is let go quietly.
 */
export function afterRead<R, F extends keyof R>(owned: Owned<R>, fields: readonly F[], saved: R): { owned: Owned<R>; yielded: F[] } {
  const next: Owned<R> = {}
  const yielded: F[] = []
  for (const field of fields) {
    const own = owned[field]
    if (!own) continue
    if (saved[field] === own.committed) next[field] = own
    else if (saved[field] !== own.replaced) yielded.push(field)
  }
  return { owned: next, yielded }
}

/** A write of this dialog from `from` (the rig it went over) to `to` (its reply): each field it changed is owned. */
export function afterWrite<R, F extends keyof R>(owned: Owned<R>, fields: readonly F[], from: R, to: R): { owned: Owned<R>; yielded: F[] } {
  const read = afterRead(owned, fields, from)
  const next = read.owned
  for (const field of fields) {
    if (from[field] === to[field]) continue
    const held = next[field]
    const replaced = held ? held.replaced : from[field]
    if (replaced === to[field]) delete next[field]
    else next[field] = { committed: to[field], replaced }
  }
  return { owned: next, yielded: read.yielded }
}

/** The undo over `current`, after `afterRead`: each owned field put back, every other field as saved now. */
export function undoOf<R>(owned: Owned<R>, fields: readonly (keyof R)[], current: R): R {
  const undo = { ...current }
  for (const field of fields) {
    const own = owned[field]
    if (own) undo[field] = own.replaced
  }
  return undo
}

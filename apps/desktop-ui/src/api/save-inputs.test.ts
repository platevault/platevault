// @vitest-environment node
import { describe, expect, it } from "vitest"
import type { Reducer, ReducerSaveInput, SiteInput } from "./ipc"

/**
 * True when `null` is assignable to `T`. Rust reads these fields as a bare
 * `f64`, and serde refuses `null` for one (`invalid type: null, expected
 * f64`), so the bindings must not accept it.
 */
type TakesNull<T> = null extends T ? true : false

// `tsc` (pnpm typecheck) fails on these lines once a binding takes `null` again.
const reducerSaveFactor: TakesNull<ReducerSaveInput["factor"]> = false
const reducerFactor: TakesNull<Reducer["factor"]> = false
const siteLatitude: TakesNull<SiteInput["latitudeDeg"]> = false
const siteLongitude: TakesNull<SiteInput["longitudeDeg"]> = false

describe("save inputs", () => {
  it("never take null for a number Rust requires", () => {
    expect([reducerSaveFactor, reducerFactor, siteLatitude, siteLongitude]).toEqual([false, false, false, false])
  })
})

/** The installed bridge: read-only, answers its calls. The build gate is e2e-bridge.build.test.ts. */
import { createMemoryHistory } from "@tanstack/react-router"
import { describe, expect, it } from "vitest"
import { createAppRouter } from "@/routes"
import { installE2eBridge, type PvE2eBridge } from "./index"

type Host = { __PV_E2E__?: PvE2eBridge }

async function installed(path = "/activity") {
  const router = createAppRouter(createMemoryHistory({ initialEntries: [path] }))
  await router.load()
  const host: Host = {}
  installE2eBridge(router, host)
  return { host, router }
}

describe("the installed bridge", () => {
  it("installs once, read-only, and reports and changes the router's location", async () => {
    const { host, router } = await installed()
    const bridge = host.__PV_E2E__
    expect(bridge?.version).toBe(1)
    expect(bridge?.location().pathname).toBe("/activity")
    expect(() => installE2eBridge(router, host)).toThrow()
    expect(() => {
      host.__PV_E2E__ = undefined
    }).toThrow()
    await bridge?.navigate("/projects")
    expect(bridge?.location().pathname).toBe("/projects")
  })

  it("rejects a command the library does not register", async () => {
    const { host } = await installed("/")
    await expect(host.__PV_E2E__?.invoke("library_no_such_command")).rejects.toThrow(/unknown library command/)
  })
})

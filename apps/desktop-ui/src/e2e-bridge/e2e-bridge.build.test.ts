// @vitest-environment node
/**
 * The bridge's gate: a build without VITE_PV_E2E=1 holds no trace of it, and a
 * build with it does (so the scan can fail). Node environment: esbuild cannot run under jsdom.
 */
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { build } from "vite"
import { describe, expect, it } from "vitest"
const ROOT = resolve(import.meta.dirname, "../..")
const BUILD_MS = 180_000

function filesUnder(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name)
    return statSync(path).isDirectory() ? filesUnder(path) : [path]
  })
}

/** Every built file that names the bridge, for a build with `flag` as VITE_PV_E2E. */
async function buildHits(flag: string | undefined): Promise<string[]> {
  const outDir = mkdtempSync(join(tmpdir(), "pv-e2e-gate-"))
  const before = process.env.VITE_PV_E2E
  if (flag === undefined) delete process.env.VITE_PV_E2E
  else process.env.VITE_PV_E2E = flag
  try {
    await build({ root: ROOT, logLevel: "silent", build: { outDir, emptyOutDir: true, minify: true, write: true } })
    const files = filesUnder(outDir)
    expect(files.length).toBeGreaterThan(0)
    return files.filter((f) => /\.(js|html)$/.test(f) && readFileSync(f, "utf8").includes("__PV_E2E__")).map((f) => f.slice(outDir.length + 1))
  } finally {
    if (before === undefined) delete process.env.VITE_PV_E2E
    else process.env.VITE_PV_E2E = before
    rmSync(outDir, { recursive: true })
  }
}

describe("the __PV_E2E__ gate", () => {
  it("a production build (no VITE_PV_E2E, or any value but 1) contains no bridge", async () => {
    expect(await buildHits(undefined)).toEqual([])
    expect(await buildHits("0")).toEqual([])
  }, BUILD_MS * 2)

  it("a VITE_PV_E2E=1 build contains it, so the scan above can fail", async () => {
    expect((await buildHits("1")).length).toBeGreaterThan(0)
  }, BUILD_MS)
})


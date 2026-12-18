import { describe, expect, it } from "vitest"
import type { Asset_Serialize, Location, NativePathWire } from "@/api/ipc"
import { joinPath, sessionRevealTarget } from "./session-folders"

const unix = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const windows = (display: string): NativePathWire => ({ encoding: "windows-utf16", payload: Array.from(display, (c) => c.charCodeAt(0)), display })

describe("joinPath", () => {
  it("joins on native bytes, multi-byte names included", () => {
    const path = joinPath(unix("/Astro/Café/"), unix("Nébuleuse/2026-09-12/a.fits"))
    expect(path.display).toBe("/Astro/Café/Nébuleuse/2026-09-12/a.fits")
    expect(new TextDecoder().decode(new Uint8Array(path.payload))).toBe(path.display)
  })

  it("joins Windows paths on UTF-16 units with a backslash", () => {
    const path = joinPath(windows("D:\\Astro"), windows("NGC 7000\\night 1\\a.fits"))
    expect(path.display).toBe("D:\\Astro\\NGC 7000\\night 1\\a.fits")
    expect(String.fromCharCode(...path.payload)).toBe(path.display)
  })

  it("keeps a backslash in a Unix name as part of the name", () => {
    expect(joinPath(unix("/Astro"), unix("dir/a\\b.fits")).display).toBe("/Astro/dir/a\\b.fits")
  })

  it("trims a trailing separator of either kind from a Windows root, and keeps a root of /", () => {
    expect(joinPath(windows("D:/Astro/"), windows("a.fits")).display).toBe("D:/Astro\\a.fits")
    expect(joinPath(unix("/"), unix("n/a.fits")).display).toBe("/n/a.fits")
  })
})

const root = unix("/Astro")
const frame = (id: string, relative: string, availability = "available", locationId = "L1") => ({ id, locationId, relativePath: unix(relative), availability }) as unknown as Asset_Serialize
const location = (availability = "available", id = "L1") => ({ id, path: root, availability }) as unknown as Location

describe("sessionRevealTarget", () => {
  it("is the first frame's file, whatever the others hold", () => {
    expect(sessionRevealTarget([frame("1", "n/a.fits"), frame("2", "o/b.fits")], [location()])?.display).toBe("/Astro/n/a.fits")
  })

  it("is a top-level frame file under the root", () => {
    expect(sessionRevealTarget([frame("1", "a.fits")], [location()])?.display).toBe("/Astro/a.fits")
  })

  it("skips a retired frame, and a missing first frame falls back to the owning root", () => {
    expect(sessionRevealTarget([frame("1", "m/c.fits", "retired"), frame("2", "n/a.fits", "missing")], [location()])).toBe(root)
  })

  it("is null without frames or for an unknown location", () => {
    expect(sessionRevealTarget([], [location()])).toBeNull()
    expect(sessionRevealTarget([frame("1", "n/a.fits", "available", "L9")], [location()])).toBeNull()
  })

  it("is null for a root known offline, retired or in identity conflict", () => {
    for (const availability of ["offline", "identity_conflict", "retired"]) {
      expect(sessionRevealTarget([frame("1", "n/a.fits")], [location(availability)])).toBeNull()
    }
  })

  it("is null for a retired root that still reads available", () => {
    const retired = { id: "L1", path: root, availability: "available", lifecycle: "retired" } as unknown as Location
    expect(sessionRevealTarget([frame("1", "n/a.fits")], [retired])).toBeNull()
  })

  it("keeps a root that is unreadable or missing: the reveal reports it", () => {
    for (const availability of ["unreadable", "missing"]) {
      expect(sessionRevealTarget([frame("1", "n/a.fits")], [location(availability)])).not.toBeNull()
    }
  })
})

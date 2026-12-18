import { describe, expect, it } from "vitest"
import type { Asset_Serialize, Location, NativePathWire } from "@/api/ipc"
import { folderOf, sessionFolder } from "./session-folders"

const unix = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const windows = (display: string): NativePathWire => ({ encoding: "windows-utf16", payload: Array.from(display, (c) => c.charCodeAt(0)), display })

describe("folderOf", () => {
  it("joins the folder part on native bytes, multi-byte names included", () => {
    const folder = folderOf(unix("/Astro/Café/"), unix("Nébuleuse/2026-09-12/a.fits"))
    expect(folder.display).toBe("/Astro/Café/Nébuleuse/2026-09-12")
    expect(new TextDecoder().decode(new Uint8Array(folder.payload))).toBe(folder.display)
  })

  it("joins Windows paths on UTF-16 units with a backslash", () => {
    const folder = folderOf(windows("D:\\Astro"), windows("NGC 7000\\night 1\\a.fits"))
    expect(folder.display).toBe("D:\\Astro\\NGC 7000\\night 1")
    expect(String.fromCharCode(...folder.payload)).toBe(folder.display)
  })

  it("returns the root for a top-level frame", () => {
    const root = unix("/Astro")
    expect(folderOf(root, unix("a.fits"))).toBe(root)
  })

  it("treats a backslash in a Unix name as part of the name", () => {
    expect(folderOf(unix("/Astro"), unix("dir/a\\b.fits")).display).toBe("/Astro/dir")
  })

  it("trims a trailing separator of either kind from a Windows root, and keeps a root of /", () => {
    expect(folderOf(windows("D:/Astro/"), windows("n\\a.fits")).display).toBe("D:/Astro\\n")
    expect(folderOf(unix("/"), unix("n/a.fits")).display).toBe("/n")
  })
})

const root = unix("/Astro")
const frame = (id: string, relative: string, availability = "available", locationId = "L1") => ({ id, locationId, relativePath: unix(relative), availability }) as unknown as Asset_Serialize
const location = (availability = "available", id = "L1") => ({ id, path: root, availability }) as unknown as Location

describe("sessionFolder", () => {
  it("is the first frame's folder, whatever the others hold", () => {
    expect(sessionFolder([frame("1", "n/a.fits"), frame("2", "o/b.fits")], [location()])?.display).toBe("/Astro/n")
  })

  it("is the owning root for a top-level frame", () => {
    expect(sessionFolder([frame("1", "a.fits")], [location()])).toBe(root)
  })

  it("skips a retired frame, and a missing frame still names its folder", () => {
    expect(sessionFolder([frame("1", "m/c.fits", "retired"), frame("2", "n/a.fits", "missing")], [location()])?.display).toBe("/Astro/n")
  })

  it("is null without frames or for an unknown location", () => {
    expect(sessionFolder([], [location()])).toBeNull()
    expect(sessionFolder([frame("1", "n/a.fits", "available", "L9")], [location()])).toBeNull()
  })

  it("is null for a root known offline, retired or in identity conflict", () => {
    for (const availability of ["offline", "identity_conflict", "retired"]) {
      expect(sessionFolder([frame("1", "n/a.fits")], [location(availability)])).toBeNull()
    }
  })

  it("is null for a retired root that still reads available", () => {
    const retired = { id: "L1", path: root, availability: "available", lifecycle: "retired" } as unknown as Location
    expect(sessionFolder([frame("1", "n/a.fits")], [retired])).toBeNull()
  })

  it("keeps a root that is unreadable or missing: the open reports it", () => {
    for (const availability of ["unreadable", "missing"]) {
      expect(sessionFolder([frame("1", "n/a.fits")], [location(availability)])).not.toBeNull()
    }
  })
})

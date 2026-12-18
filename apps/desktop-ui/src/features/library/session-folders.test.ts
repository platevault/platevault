import { describe, expect, it } from "vitest"
import type { Asset_Serialize, Location, NativePathWire } from "@/api/ipc"
import { folderOf, sessionFolders } from "./session-folders"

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
const location = { id: "L1", path: root } as unknown as Location

describe("sessionFolders", () => {
  it("lists each distinct folder once, skipping retired frames and unknown locations", () => {
    const folders = sessionFolders([frame("1", "n/a.fits"), frame("2", "n/b.fits"), frame("3", "m/c.fits", "retired"), frame("4", "k/d.fits", "available", "L9"), frame("5", "o/e.fits")], [location])
    expect(folders.map((f) => f.display)).toEqual(["/Astro/n", "/Astro/o"])
  })

  it("keeps two folders whose names decode alike apart", () => {
    const odd = (byte: number): NativePathWire => ({ encoding: "unix-bytes", payload: [byte, 47, 97], display: "\uFFFD/a" })
    const folders = sessionFolders([{ id: "1", locationId: "L1", relativePath: odd(0xff), availability: "available" }, { id: "2", locationId: "L1", relativePath: odd(0xfe), availability: "available" }] as unknown as Asset_Serialize[], [location])
    expect(folders).toHaveLength(2)
  })
})

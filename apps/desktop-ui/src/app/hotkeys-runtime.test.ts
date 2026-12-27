import { renderHook } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { HOTKEYS } from "./hotkeys"
import { cancelGoSequence, isSingleKey, matches, matchesChord, useHotkey, useHotkeyDispatcher } from "./hotkeys-runtime"
import { setSingleKeyShortcuts } from "./preferences"

function key(init: KeyboardEventInit & { key: string }): KeyboardEvent {
  return new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init })
}

function press(init: KeyboardEventInit & { key: string }): KeyboardEvent {
  const event = key(init)
  window.dispatchEvent(event)
  return event
}

afterEach(() => {
  cancelGoSequence()
  setSingleKeyShortcuts(true)
})

describe("matchesChord", () => {
  it("takes Mod as Ctrl or Cmd and refuses a missing or extra modifier", () => {
    expect(matchesChord(key({ key: "k", ctrlKey: true }), ["Mod", "K"])).toBe(true)
    expect(matchesChord(key({ key: "k", metaKey: true }), ["Mod", "K"])).toBe(true)
    expect(matchesChord(key({ key: "k" }), ["Mod", "K"])).toBe(false)
    expect(matchesChord(key({ key: "k", ctrlKey: true, altKey: true }), ["Mod", "K"])).toBe(false)
    expect(matchesChord(key({ key: "k", ctrlKey: true }), ["K"])).toBe(false)
  })

  it("reads a letter's Shift but not the Shift a symbol needs", () => {
    expect(matchesChord(key({ key: "P", shiftKey: true }), ["Shift", "P"])).toBe(true)
    expect(matchesChord(key({ key: "p" }), ["Shift", "P"])).toBe(false)
    expect(matchesChord(key({ key: "P", shiftKey: true }), ["P"])).toBe(false)
    expect(matchesChord(key({ key: "?", shiftKey: true }), ["?"])).toBe(true)
  })

  it("matches a digit range and the named keys", () => {
    expect(matchesChord(key({ key: "5", ctrlKey: true }), ["Ctrl", "1-9"])).toBe(true)
    expect(matchesChord(key({ key: "0", ctrlKey: true }), ["Ctrl", "1-9"])).toBe(false)
    expect(matchesChord(key({ key: "Enter", metaKey: true }), ["Mod", "↩"])).toBe(true)
    expect(matchesChord(key({ key: "Escape" }), ["Esc"])).toBe(true)
  })

  it("derives the single-key flag from the chord", () => {
    expect(isSingleKey(["?"])).toBe(true)
    expect(isSingleKey(["↩"])).toBe(false)
    expect(isSingleKey(["Mod", "G"])).toBe(false)
  })

  it("names the entries a widget handles itself", () => {
    expect(matches("review.pick", key({ key: "p" }))).toBe(true)
    expect(matches("review.pick", key({ key: "x" }))).toBe(false)
  })

  it("has no dispatch entry whose chord a modifier-free letter could fire: G alone is Review's good, not a go-to", () => {
    const letters = HOTKEYS.filter((hotkey) => hotkey.owner === "dispatch").flatMap((hotkey) => hotkey.keys.filter((chord) => isSingleKey(chord) && /[a-z]/i.test(chord[0]!)))
    expect(letters).toEqual([])
  })
})

describe("the dispatcher", () => {
  function mount(goTo = { has: (k: string) => k === "p", open: vi.fn() }) {
    const help = vi.fn()
    const palette = vi.fn()
    const view = renderHook(() => {
      useHotkey("help", help)
      useHotkey("palette", palette)
      useHotkeyDispatcher(goTo)
    })
    return { help, palette, goTo, ...view }
  }

  it("cancels the WebView's Ctrl+G (Find Next) and opens the page the next key names", () => {
    const { goTo, unmount } = mount()
    const leader = press({ key: "g", ctrlKey: true })
    expect(leader.defaultPrevented).toBe(true)
    const second = press({ key: "p" })
    expect(second.defaultPrevented).toBe(true)
    expect(goTo.open).toHaveBeenCalledWith("p")
    unmount()
  })

  it("does not take a bare G as a leader", () => {
    const { goTo, unmount } = mount()
    expect(press({ key: "g" }).defaultPrevented).toBe(false)
    press({ key: "p" })
    expect(goTo.open).not.toHaveBeenCalled()
    unmount()
  })

  it("keeps go-to on with single-key shortcuts off, and silences the single keys", () => {
    const { goTo, help, unmount } = mount()
    setSingleKeyShortcuts(false)
    press({ key: "?", shiftKey: true })
    expect(help).not.toHaveBeenCalled()
    press({ key: "g", ctrlKey: true })
    press({ key: "p" })
    expect(goTo.open).toHaveBeenCalledTimes(1)
    unmount()
  })

  it("runs a single key with the setting on, and never from a text field", () => {
    const { help, unmount } = mount()
    press({ key: "?", shiftKey: true })
    expect(help).toHaveBeenCalledTimes(1)
    const field = document.createElement("input")
    document.body.append(field)
    field.dispatchEvent(key({ key: "?", shiftKey: true }))
    field.remove()
    expect(help).toHaveBeenCalledTimes(1)
    unmount()
  })

  it("leaves the key alone when a handler reports it did nothing", () => {
    const view = renderHook(() => {
      useHotkey("help", () => false)
      useHotkeyDispatcher({ has: () => false, open: () => {} })
    })
    expect(press({ key: "?", shiftKey: true }).defaultPrevented).toBe(false)
    view.unmount()
  })

  it("opens the palette even while a modal surface is open", () => {
    const { palette, help, unmount } = mount()
    const modal = document.createElement("div")
    modal.setAttribute("aria-modal", "true")
    document.body.append(modal)
    press({ key: "k", ctrlKey: true })
    press({ key: "?", shiftKey: true })
    modal.remove()
    expect(palette).toHaveBeenCalledTimes(1)
    expect(help).not.toHaveBeenCalled()
    unmount()
  })
})

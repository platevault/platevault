/** The popup ref wrapper must hand the caller's ref back on unmount (React 19 runs its cleanup, not a null call). */
import { render } from "@testing-library/react"
import { createRef } from "react"
import { describe, expect, it, vi } from "vitest"
import { Dialog, DialogContent, DialogTitle } from "./dialog"

function Mounted({ popupRef }: { popupRef: React.Ref<HTMLDivElement> }) {
  return (
    <Dialog open>
      <DialogContent ref={popupRef}>
        <DialogTitle>t</DialogTitle>
      </DialogContent>
    </Dialog>
  )
}

describe("DialogContent caller ref", () => {
  it("clears an object ref on unmount", () => {
    const ref = createRef<HTMLDivElement>()
    const { unmount } = render(<Mounted popupRef={ref} />)
    expect(ref.current).not.toBeNull()
    unmount()
    expect(ref.current).toBeNull()
  })

  it("calls a callback ref with null on unmount when it returns no cleanup", () => {
    const cb = vi.fn()
    const { unmount } = render(<Mounted popupRef={cb} />)
    expect(cb).toHaveBeenLastCalledWith(expect.any(HTMLDivElement))
    unmount()
    expect(cb).toHaveBeenLastCalledWith(null)
  })

  it("runs a callback ref's own cleanup on unmount", () => {
    const cleanup = vi.fn()
    const { unmount } = render(<Mounted popupRef={() => cleanup} />)
    unmount()
    expect(cleanup).toHaveBeenCalledTimes(1)
  })
})

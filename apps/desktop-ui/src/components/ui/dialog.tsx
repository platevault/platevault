import * as React from "react"
import { Dialog as DialogPrimitive } from "@base-ui/react/dialog"
import { cn } from "cn"

import { useMessages } from "@/app/preferences"
import { Button } from "@/components/ui/button"
import { useCloseUnmountFallback } from "@/components/ui/use-close-unmount-fallback"
import { XIcon } from "lucide-react"

/**
 * Dialog widths (plan §3.1 `dialog.w-sm|md|lg`): 24rem for short forms, 32rem
 * for confirms and most forms, 42rem for file lists and tables. Below `sm` a
 * dialog takes the viewport less its margin. U1's tokens give the same widths
 * as `max-w-dialog-*`; once they land, this map is the one place to switch.
 */
const DIALOG_WIDTH = { sm: "sm:max-w-sm", md: "sm:max-w-lg", lg: "sm:max-w-2xl" } as const

type DialogSize = keyof typeof DIALOG_WIDTH

/** Unmounts on close even when a background tab pauses the exit animation (see useCloseUnmountFallback). */
function Dialog({ open, defaultOpen, onOpenChange, onOpenChangeComplete, actionsRef, ...props }: DialogPrimitive.Root.Props) {
  const closeProps = useCloseUnmountFallback({ open, defaultOpen, onOpenChange, onOpenChangeComplete, actionsRef })
  return <DialogPrimitive.Root data-slot="dialog" {...props} {...closeProps} />
}

function DialogTrigger({ ...props }: DialogPrimitive.Trigger.Props) {
  return <DialogPrimitive.Trigger data-slot="dialog-trigger" {...props} />
}

function DialogPortal({ ...props }: DialogPrimitive.Portal.Props) {
  return <DialogPrimitive.Portal data-slot="dialog-portal" {...props} />
}

function DialogClose({ ...props }: DialogPrimitive.Close.Props) {
  return <DialogPrimitive.Close data-slot="dialog-close" {...props} />
}

function DialogOverlay({
  className,
  ...props
}: DialogPrimitive.Backdrop.Props) {
  return (
    <DialogPrimitive.Backdrop
      data-slot="dialog-overlay"
      className={cn(
        "fixed inset-0 isolate z-50 bg-black/50 duration-100 data-open:animate-in data-open:fade-in-0 data-closed:animate-out data-closed:fade-out-0",
        className
      )}
      {...props}
    />
  )
}

const TABBABLE = 'a[href],button,input,select,textarea,summary,[contenteditable="true"],[tabindex]'

/**
 * A control the browser can focus: `display:none` and `visibility:hidden` ones are not Tab stops.
 * shortcut: without `checkVisibility` (jsdom, older webviews) only the control's own computed style is read, so an ancestor's `display:none` is missed; upgrade when every target has `checkVisibility`.
 */
function isRendered(el: HTMLElement) {
  if (typeof el.checkVisibility === "function") return el.checkVisibility({ visibilityProperty: true })
  const { display, visibility } = getComputedStyle(el)
  return display !== "none" && visibility !== "hidden"
}

/**
 * Keeps Tab and Shift+Tab inside the dialog (WCAG 2.4.3). Base UI's focus guards alone let focus
 * fall through to the page behind in Chromium (J16 S6), so wrap at the ends here.
 * shortcut: verified in Chromium with a mocked Tauri only; the native webview (WebKitGTK/WebView2) is unverified.
 */
function trapTab(event: KeyboardEvent, popup: HTMLElement) {
  if (event.key !== "Tab") return
  const stops = Array.from(popup.querySelectorAll<HTMLElement>(TABBABLE)).filter(
    (el) => el.tabIndex >= 0 && !el.hasAttribute("disabled") && !el.closest("[inert],[hidden]") && isRendered(el)
  )
  const first = stops[0]
  const last = stops[stops.length - 1]
  const active = document.activeElement
  if (!first || !last) {
    event.preventDefault()
    popup.focus()
  } else if (event.shiftKey && (active === first || active === popup || !popup.contains(active))) {
    event.preventDefault()
    last.focus()
  } else if (!event.shiftKey && (active === last || !popup.contains(active))) {
    event.preventDefault()
    first.focus()
  }
}

/** A ref for the popup that installs `trapTab`; it also forwards the caller's ref. */
function useTabTrap(forwarded: React.Ref<HTMLDivElement> | undefined) {
  return React.useCallback(
    (node: HTMLDivElement | null) => {
      // React 19 runs the returned cleanup instead of calling this ref with null, so undo the caller's ref there too.
      let callerCleanup: void | (() => void)
      if (typeof forwarded === "function") callerCleanup = forwarded(node)
      else if (forwarded) (forwarded as React.RefObject<HTMLDivElement | null>).current = node
      const onKeyDown = (event: KeyboardEvent) => trapTab(event, node as HTMLDivElement)
      node?.addEventListener("keydown", onKeyDown, true)
      return () => {
        node?.removeEventListener("keydown", onKeyDown, true)
        if (typeof forwarded === "function") {
          if (typeof callerCleanup === "function") callerCleanup()
          else forwarded(null)
        } else if (forwarded) (forwarded as React.RefObject<HTMLDivElement | null>).current = null
      }
    },
    [forwarded]
  )
}

function DialogContent({
  className,
  children,
  showCloseButton = true,
  size = "sm",
  ...props
}: DialogPrimitive.Popup.Props & {
  showCloseButton?: boolean
  /** The width from DIALOG_WIDTH; default `sm`. */
  size?: DialogSize
}) {
  const m = useMessages()
  const { ref, ...rest } = props
  const popupRef = useTabTrap(ref)
  return (
    <DialogPortal>
      <DialogOverlay />
      <DialogPrimitive.Popup
        data-slot="dialog-content"
        // Base UI traps focus and makes the outside inert but sets no aria-modal; say it for assistive technology.
        aria-modal="true"
        className={cn(
          // Never taller than the viewport inside its safe area: a tall dialog scrolls inside itself and its footer stays reachable.
          // scroll-padding keeps a focused control from being scrolled under the sticky footer (WCAG 2.4.11).
          "fixed top-1/2 left-1/2 z-50 grid max-h-[calc(100dvh_-_2rem_-_env(safe-area-inset-top)_-_env(safe-area-inset-bottom))] w-full max-w-[calc(100%-2rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-y-auto overscroll-contain rounded-xl bg-popover p-4 text-sm text-popover-foreground ring-1 ring-foreground/10 duration-100 outline-none has-data-[slot=dialog-footer]:scroll-pb-20 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95",
          DIALOG_WIDTH[size],
          className
        )}
        {...rest}
        ref={popupRef}
      >
        {children}
        {showCloseButton && (
          <DialogPrimitive.Close
            data-slot="dialog-close"
            render={
              <Button
                variant="ghost"
                className="absolute top-2 right-2"
                size="icon-sm"
              />
            }
          >
            <XIcon
            />
            <span className="sr-only">{m.verb_close()}</span>
          </DialogPrimitive.Close>
        )}
      </DialogPrimitive.Popup>
    </DialogPortal>
  )
}

function DialogHeader({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="dialog-header"
      className={cn("flex flex-col gap-2", className)}
      {...props}
    />
  )
}

/**
 * The footer's layout: sticky, flush and filled. It decides no button order.
 * Dialogs render the L2 `DialogFooter` (components/app/form-dialog.tsx),
 * which puts Cancel first and the action last on every OS (C1).
 */
function DialogFooter({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="dialog-footer"
      className={cn(
        // Sticky in a scrolling dialog. `-bottom-4` offsets the content padding (sticky respects it), so the footer sits flush;
        // a footer with `m-0` in an unpadded dialog passes `bottom-0`. The opaque fill equals muted at 50% over the popover,
        // so the look is unchanged and scrolled content never shows through.
        "sticky -bottom-4 -mx-4 -mb-4 flex flex-col-reverse gap-2 rounded-b-xl border-t bg-[color-mix(in_srgb,var(--muted)_50%,var(--popover))] p-4 sm:flex-row sm:justify-end",
        className
      )}
      {...props}
    />
  )
}

function DialogTitle({ className, ...props }: DialogPrimitive.Title.Props) {
  return (
    <DialogPrimitive.Title
      data-slot="dialog-title"
      className={cn(
        "text-base leading-none font-medium",
        className
      )}
      {...props}
    />
  )
}

function DialogDescription({
  className,
  ...props
}: DialogPrimitive.Description.Props) {
  return (
    <DialogPrimitive.Description
      data-slot="dialog-description"
      className={cn(
        "text-sm text-muted-foreground *:[a]:underline *:[a]:underline-offset-3 *:[a]:hover:text-foreground",
        className
      )}
      {...props}
    />
  )
}

export {
  DIALOG_WIDTH,
  type DialogSize,
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
}

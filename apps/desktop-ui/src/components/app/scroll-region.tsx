// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import type { ReactNode } from "react"

/**
 * A bounded vertical scroll region: a long `scroll="none"` table inside it
 * windows against this element and scrolls here, leaving what follows it
 * reachable. Focusable so the keyboard can scroll it.
 */
export function ScrollRegion({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div role="region" aria-label={label} tabIndex={0} data-slot="scroll-region" className="min-h-0 shrink-0" style={{ overflowY: "auto", maxHeight: "40vh" }}>
      {children}
    </div>
  )
}

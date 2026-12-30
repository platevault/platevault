// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { useEffect, useState } from 'react';

// Every Sheet, Dialog and AlertDialog popup in components/ui sets aria-modal.
// The walk tooltip never does (VC-002), so it cannot match itself.
const MODAL_SELECTOR = '[aria-modal="true"]';

/** True while any modal dialog or sheet is mounted in the document. */
export function useModalOpen(): boolean {
  const [open, setOpen] = useState(
    () => document.querySelector(MODAL_SELECTOR) !== null,
  );
  useEffect(() => {
    const sync = () => setOpen(document.querySelector(MODAL_SELECTOR) !== null);
    sync();
    const observer = new MutationObserver(sync);
    observer.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['aria-modal'],
    });
    return () => observer.disconnect();
  }, []);
  return open;
}

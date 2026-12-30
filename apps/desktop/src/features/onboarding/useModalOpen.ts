// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { useEffect, useState } from 'react';

// The app's own dialogs (components/Modal.tsx, CommandPalette) are bare Base UI
// popups: role="dialog" with no aria-modal. Hand-rolled modals set aria-modal.
// The walk tooltip is role="region" and sets neither, so it cannot match itself.
const MODAL_SELECTOR =
  '[aria-modal="true"],[role="dialog"],[role="alertdialog"]';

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
      attributeFilter: ['aria-modal', 'role'],
    });
    return () => observer.disconnect();
  }, []);
  return open;
}

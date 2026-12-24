// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Reveal-in-OS helper.
 *
 * Wraps the Tauri `native_reveal` IPC command that opens the user's file
 * browser at a given path with the target item selected.
 *
 * When running outside Tauri (mocks / browser-only builds), logs to the
 * console and returns a stub response.
 */

import { commands } from '@/bindings';
import { unwrap } from '@/api/ipc';
import { errMessage, isContractError } from '@/lib/errors';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/** Valid entity kinds for audit correlation (must match Rust EntityKind enum). */
type EntityKind =
  | 'inbox_item'
  | 'inventory_row'
  | 'project_manifest'
  | 'master_calibration'
  | 'registered_source'
  | 'other';

/** Context passed alongside the reveal request for audit correlation. */
export interface RevealContext {
  entityKind?: EntityKind;
  entityId?: string;
}

/** Result of a reveal operation. */
export interface RevealResult {
  revealed: boolean;
  selection: string;
}

/** Error shape for reveal failures. */
interface RevealError {
  code: string;
  message: string;
  path: string;
}

// ---------------------------------------------------------------------------
// Error class
// ---------------------------------------------------------------------------

class RevealError_impl extends Error implements RevealError {
  code: string;
  path: string;
  constructor(code: string, message: string, path: string) {
    super(message);
    this.name = 'RevealError';
    this.code = code;
    this.path = path;
  }
}

// ---------------------------------------------------------------------------
// isTauri helper
// ---------------------------------------------------------------------------

function isTauri(): boolean {
  return import.meta.env.VITE_USE_MOCKS !== 'true';
}

// ---------------------------------------------------------------------------
// Core function
// ---------------------------------------------------------------------------

/**
 * Open the OS file browser at `path` with the target selected.
 *
 * @param path  Absolute path to reveal.
 * @param ctx   Optional audit context (entity kind + id).
 */
export async function revealInOs(
  path: string,
  ctx?: RevealContext,
): Promise<RevealResult> {
  if (!isTauri()) {
    console.info('[reveal-stub]', path, ctx);
    return { revealed: true, selection: 'target' };
  }

  const requestId = crypto.randomUUID();

  try {
    return unwrap(
      await commands.nativeReveal({
        requestId,
        path,
        entityKind: ctx?.entityKind ?? null,
        entityId: ctx?.entityId ?? null,
      }),
    );
  } catch (err: unknown) {
    const code = isContractError(err) ? err.code : '';
    // errMessage() routes a ContractError through the catalog (FR-009) rather
    // than leaking its raw `.message` diagnostic to the user.
    const message = errMessage(err);
    if (
      code === 'path.not_exists' ||
      message.includes('not found') ||
      message.includes('does not exist')
    ) {
      throw new RevealError_impl(
        'path.not_exists',
        `Path does not exist: ${path}`,
        path,
      );
    }
    throw new RevealError_impl('os.command_failed', message, path);
  }
}

// ---------------------------------------------------------------------------
// Clipboard helper (for "Copy path" action on errors)
// ---------------------------------------------------------------------------

/** Copy text to clipboard. Returns `true` on success. */
export async function copyToClipboard(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

// ---------------------------------------------------------------------------
// React hook (T025)
// ---------------------------------------------------------------------------

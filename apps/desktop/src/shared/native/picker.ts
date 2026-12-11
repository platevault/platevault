// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Native filesystem picker helpers.
 *
 * Wraps Tauri IPC commands (`native_directory_pick`, `native_file_pick`) with
 * last-path persistence and React hooks for loading/error state.
 *
 * When running outside Tauri (VITE_USE_MOCKS or browser-only builds), falls
 * back to `window.prompt`.
 */

import { dirname } from 'pathe';
import { commands } from '@/bindings';
import { unwrap } from '@/api/ipc';
import { errMessage } from '@/lib/errors';
import { m } from '@/lib/i18n';
import { useAsyncAction } from './useAsyncAction';
import type {
  DirectoryPickResponse,
  FilePickResponse_Serialize,
} from '@/bindings/index';
import { createPersistedState } from '@/data/persisted-state';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/** Result of a directory pick operation. */
export interface DirectoryPickResult {
  path: string | null;
  cancelled: boolean;
}

/** A file-type filter for the native file picker. */
export interface FileFilter {
  name: string;
  extensions: string[];
  /** Marks the All files row, the only row whose extensions may be `['*']` (D-004-1). */
  allFiles?: boolean;
}

/** Result of a file pick operation. */
export interface FilePickResult {
  path: string | null;
  selectedFilter: string | null;
  cancelled: boolean;
}

/** Affordance kinds for last-path persistence (per FR-014). */
export type LastPathKind =
  | 'raw'
  | 'calibration'
  | 'project'
  | 'inbox'
  | 'master_calibration'
  | 'catalog_import'
  | 'export';

/** Error shape returned when a picker invocation fails (non-cancellation). */
export interface PickerError {
  code: string;
  message: string;
}

// ---------------------------------------------------------------------------
// Canonical calibration file filters (from data-model.md)
// ---------------------------------------------------------------------------

// Call-time function, not a module-level const, so the filter names re-read
// the active locale (spec 046 #8) instead of freezing it at import.
export function calibrationFileFilters(): FileFilter[] {
  return [
    {
      name: m.picker_filter_all_supported(),
      extensions: ['xisf', 'fits', 'fit', 'fts', 'tif', 'tiff'],
    },
    { name: 'FITS', extensions: ['fit', 'fits', 'fts'] },
    { name: 'XISF', extensions: ['xisf'] },
    { name: 'TIFF', extensions: ['tif', 'tiff'] },
    // The server knows this row by `allFiles`, not by its translated name (D-004-1).
    {
      name: m.picker_filter_all_files(),
      extensions: ['*'],
      allFiles: true,
    },
  ];
}

// ---------------------------------------------------------------------------
// Last-path persistence helpers (T012) — SQLite-backed via ui_state scope
// ---------------------------------------------------------------------------

// One PersistedState instance per affordance kind, created lazily. These are
// module-level so multiple picker calls share the same instance and don't
// register duplicate scope entries.
const lastPathStates = new Map<
  LastPathKind,
  ReturnType<typeof createPersistedState<string | null>>
>();

function lastPathState(
  kind: LastPathKind,
): ReturnType<typeof createPersistedState<string | null>> {
  let s = lastPathStates.get(kind);
  if (!s) {
    s = createPersistedState<string | null>(
      'ui_state',
      `uiState.lastPath.${kind}`,
      {
        default: null,
      },
    );
    lastPathStates.set(kind, s);
  }
  return s;
}

/**
 * Read the last-used path for a given affordance kind.
 * Returns `undefined` if no stored path exists.
 */
export function getLastPath(kind: LastPathKind): string | undefined {
  return lastPathState(kind).get() ?? undefined;
}

/**
 * Store the parent directory of the selected path as the last-used path for
 * the given affordance kind.
 */
export function setLastPath(kind: LastPathKind, selectedPath: string): void {
  const parent = parentDir(selectedPath);
  lastPathState(kind).set(parent);
}

/**
 * Extract the parent directory from a path (cross-platform).
 *
 * Uses `pathe.dirname`, which normalizes Windows backslashes to forward slashes
 * and handles drive letters, UNC paths, and trailing separators. For a path
 * with no separators (a bare segment) we return it unchanged, preserving the
 * prior behavior where the last-path persistence stores the input as-is rather
 * than `pathe`'s "." dirname.
 */
function parentDir(filePath: string): string {
  const parent = dirname(filePath);
  // `dirname('bare')` returns '.' — keep the prior round-trip behavior.
  return parent === '.' ? filePath : parent;
}

// ---------------------------------------------------------------------------
// Selected-filter persistence (T021) — SQLite-backed via ui_state scope
// ---------------------------------------------------------------------------

const selectedFilterState = createPersistedState(
  'ui_state',
  'uiState.selectedFilter',
  { default: null as string | null },
);

/**
 * Persist the selected file-type filter alongside the last pick, so
 * downstream forms can read the user's preference.
 */
export function setSelectedFilter(filterName: string): void {
  selectedFilterState.set(filterName);
}

/** Read the last-selected file-type filter, if any. */
export function getSelectedFilter(): string | undefined {
  return selectedFilterState.get() ?? undefined;
}

// ---------------------------------------------------------------------------
// isTauri helper
// ---------------------------------------------------------------------------

/**
 * Returns `true` when running inside Tauri, `false` for browser-only builds.
 * Uses `VITE_USE_MOCKS` as the authoritative signal -- when mocks are active,
 * we are not inside a real Tauri webview.
 */
function isTauri(): boolean {
  return import.meta.env.VITE_USE_MOCKS !== 'true';
}

// ---------------------------------------------------------------------------
// Core pick functions
// ---------------------------------------------------------------------------

/**
 * Open the OS-native directory picker.
 *
 * @param defaultPath  Initial directory the dialog opens in.  When omitted,
 *   the last-used path for the affordance `kind` (if provided) is used.
 * @param kind  Affordance kind for last-path persistence.
 */
export async function pickDirectory(
  defaultPath?: string,
  kind?: LastPathKind,
): Promise<DirectoryPickResult> {
  const resolvedDefault = defaultPath ?? (kind ? getLastPath(kind) : undefined);

  if (!isTauri()) {
    // Browser-only fallback
    const path = window.prompt(
      m.picker_prompt_folder_path(),
      resolvedDefault ?? '',
    );
    if (!path) return { path: null, cancelled: true };
    if (kind) setLastPath(kind, path);
    return { path, cancelled: false };
  }

  const requestId = crypto.randomUUID();

  let result: DirectoryPickResponse;
  try {
    result = unwrap(
      await commands.nativeDirectoryPick({
        requestId,
        defaultPath: resolvedDefault ?? null,
      }),
    );
  } catch (err: unknown) {
    // errMessage() routes a ContractError through the catalog (FR-009) rather
    // than leaking its raw `.message` diagnostic to the user.
    const message = errMessage(err);
    if (message.includes('cancelled') || message.includes('canceled')) {
      return { path: null, cancelled: true };
    }
    throw new PickerError_impl('picker.directory_failed', message);
  }

  if (result.cancelled || result.path === null) {
    return { path: null, cancelled: true };
  }

  if (kind) setLastPath(kind, result.path);
  return { path: result.path, cancelled: false };
}

/**
 * Open the OS-native file picker with type filters.
 *
 * @param filters     File type filters shown in the dialog.
 * @param defaultPath Initial directory the dialog opens in.
 * @param kind        Affordance kind for last-path persistence.
 */
export async function pickFile(
  filters: FileFilter[],
  defaultPath?: string,
  kind?: LastPathKind,
): Promise<FilePickResult> {
  const resolvedDefault = defaultPath ?? (kind ? getLastPath(kind) : undefined);

  if (!isTauri()) {
    // Browser-only fallback
    const path = window.prompt(
      m.picker_prompt_file_path(),
      resolvedDefault ?? '',
    );
    if (!path) return { path: null, selectedFilter: null, cancelled: true };
    if (kind) setLastPath(kind, path);
    return { path, selectedFilter: null, cancelled: false };
  }

  const requestId = crypto.randomUUID();

  let result: FilePickResponse_Serialize;
  try {
    result = unwrap(
      await commands.nativeFilePick({
        requestId,
        filters,
        defaultPath: resolvedDefault ?? null,
      }),
    );
  } catch (err: unknown) {
    // errMessage() routes a ContractError through the catalog (FR-009) rather
    // than leaking its raw `.message` diagnostic to the user.
    const message = errMessage(err);
    if (message.includes('cancelled') || message.includes('canceled')) {
      return { path: null, selectedFilter: null, cancelled: true };
    }
    throw new PickerError_impl('picker.file_failed', message);
  }

  if (result.cancelled || result.path === null) {
    return { path: null, selectedFilter: null, cancelled: true };
  }

  if (kind) setLastPath(kind, result.path);
  if (result.selectedFilter) setSelectedFilter(result.selectedFilter);
  return {
    path: result.path,
    selectedFilter: result.selectedFilter ?? null,
    cancelled: false,
  };
}

// ---------------------------------------------------------------------------
// Error class (kept private, exposed via PickerError interface)
// ---------------------------------------------------------------------------

class PickerError_impl extends Error implements PickerError {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = 'PickerError';
    this.code = code;
  }
}

/** Type guard for picker errors. */
export function isPickerError(err: unknown): err is PickerError {
  return err instanceof PickerError_impl;
}

// ---------------------------------------------------------------------------
// React hooks (T011, T018)
// ---------------------------------------------------------------------------

export interface UseDirectoryPickerReturn {
  pick: (
    defaultPath?: string,
    kind?: LastPathKind,
  ) => Promise<DirectoryPickResult>;
  loading: boolean;
  error: PickerError | null;
  clearError: () => void;
}

/**
 * React hook wrapping `pickDirectory` with loading state and error handling.
 * Cancellation does NOT set the error state.
 */
export function useDirectoryPicker(): UseDirectoryPickerReturn {
  const { run, loading, error, clearError } = useAsyncAction<
    [defaultPath?: string, kind?: LastPathKind],
    DirectoryPickResult,
    PickerError
  >(
    pickDirectory,
    (err) =>
      isPickerError(err)
        ? err
        : { code: 'picker.unknown', message: errMessage(err) },
    { path: null, cancelled: false },
  );

  return { pick: run, loading, error, clearError };
}

export interface UseFilePickerReturn {
  pick: (
    filters: FileFilter[],
    defaultPath?: string,
    kind?: LastPathKind,
  ) => Promise<FilePickResult>;
  loading: boolean;
  error: PickerError | null;
  clearError: () => void;
}

/**
 * React hook wrapping `pickFile` with loading state and error handling.
 * Cancellation does NOT set the error state.
 */
export function useFilePicker(): UseFilePickerReturn {
  const { run, loading, error, clearError } = useAsyncAction<
    [filters: FileFilter[], defaultPath?: string, kind?: LastPathKind],
    FilePickResult,
    PickerError
  >(
    pickFile,
    (err) =>
      isPickerError(err)
        ? err
        : { code: 'picker.unknown', message: errMessage(err) },
    { path: null, selectedFilter: null, cancelled: false },
  );

  return { pick: run, loading, error, clearError };
}

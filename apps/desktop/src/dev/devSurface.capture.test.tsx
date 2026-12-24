// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * T073 — the dev export goes to a chosen absolute path (FR-030): a relative
 * path causes path.write.denied. Recording-proxy capture is covered by
 * recorder.test.ts.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { resetRecorder } from './recorder';

const {
  mockPickDirectory,
  mockSettingsGet,
  mockDevContractsList,
  mockDevCallsList,
  mockDevExport,
} = vi.hoisted(() => ({
  mockPickDirectory: vi.fn(),
  mockSettingsGet: vi.fn(),
  mockDevContractsList: vi.fn(),
  mockDevCallsList: vi.fn(),
  mockDevExport: vi.fn(),
}));

vi.mock('@/shared/native/picker', () => ({
  pickDirectory: mockPickDirectory,
}));

// Mirrors ContractsPage.test.tsx's adapter: raw payload -> generated
// `{ status: 'ok', data }` Result the real `unwrap` consumes.
vi.mock('@/bindings/index', () => ({
  commands: {
    settingsGet: (...a: unknown[]) =>
      Promise.resolve(mockSettingsGet(...a)).then((data) => ({
        status: 'ok',
        data,
      })),
    devContractsList: (...a: unknown[]) =>
      Promise.resolve(mockDevContractsList(...a)).then((data) => ({
        status: 'ok',
        data,
      })),
    devCallsList: (...a: unknown[]) =>
      Promise.resolve(mockDevCallsList(...a)).then((data) => ({
        status: 'ok',
        data,
      })),
    devExport: (...a: unknown[]) =>
      Promise.resolve(mockDevExport(...a)).then((data) => ({
        status: 'ok',
        data,
      })),
  },
}));

beforeEach(() => {
  resetRecorder();
  vi.clearAllMocks();
  mockSettingsGet.mockResolvedValue({
    scope: 'advanced',
    values: { devMode: true },
  });
  mockDevContractsList.mockResolvedValue({ contracts: [] });
  mockDevCallsList.mockResolvedValue({ calls: [] });
  mockDevExport.mockResolvedValue({
    writtenPath: '/exported.json',
    callCount: 0,
    contractCount: 0,
  });
});

describe('T073: recording proxy auto-capture', () => {
  it('dev_export requires absolute output path (relative triggers path.write.denied)', async () => {
    // Exercises ContractsPage.handleExport (T075 / FR-030): it always builds
    // outputPath from pickDirectory()'s result, which the native OS picker
    // guarantees is absolute — never a bare filename like
    // "123-dev-export.json" that the Rust side would reject with
    // path.write.denied.
    const { ContractsPage } = await import('./ContractsPage');
    mockPickDirectory.mockResolvedValue({
      path: '/tmp/exports',
      cancelled: false,
    });

    render(<ContractsPage />);
    const exportButton = await screen.findByRole('button', {
      name: /export/i,
    });
    fireEvent.click(exportButton);

    await waitFor(() => {
      expect(mockDevExport).toHaveBeenCalledTimes(1);
    });
    const { outputPath } = mockDevExport.mock.calls[0][0] as {
      outputPath: string;
    };
    expect(outputPath.startsWith('/')).toBe(true);
    expect(outputPath).toMatch(/^\/tmp\/exports\/\d+-dev-export\.json$/);
  });

  it('dev_export builds an absolute Windows-style path when the picker returns a drive path', async () => {
    const { ContractsPage } = await import('./ContractsPage');
    mockPickDirectory.mockResolvedValue({
      path: 'C:\\Users\\astro\\exports',
      cancelled: false,
    });

    render(<ContractsPage />);
    const exportButton = await screen.findByRole('button', {
      name: /export/i,
    });
    fireEvent.click(exportButton);

    await waitFor(() => {
      expect(mockDevExport).toHaveBeenCalledTimes(1);
    });
    const { outputPath } = mockDevExport.mock.calls[0][0] as {
      outputPath: string;
    };
    expect(outputPath).toMatch(/^[A-Za-z]:[/\\]/);
    expect(outputPath).toMatch(
      /^C:\\Users\\astro\\exports\\\d+-dev-export\.json$/,
    );
  });
});

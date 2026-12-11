// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
/**
 * ManifestsAccordion export-copy — spec 024 FR-005 / T3.5.
 * The copy command runs only after the user picks a folder AND confirms.
 */

import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';

const { mockList, mockExport, mockOpen, mockAddToast } = vi.hoisted(() => ({
  mockList: vi.fn(),
  mockExport: vi.fn(),
  mockOpen: vi.fn(),
  mockAddToast: vi.fn(),
}));

vi.mock('@/bindings/index', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/bindings/index')>();
  return {
    ...original,
    commands: {
      ...original.commands,
      manifestList: mockList,
      manifestExportCopy: mockExport,
    },
  };
});
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: mockOpen }));
vi.mock('@/shared/toast', () => ({ addToast: mockAddToast }));

import { ManifestsAccordion } from './ManifestsAccordion';

const SUMMARY = {
  id: 'man-001',
  reason: 'created' as const,
  timestamp: '2026-04-12T18:01:00Z',
  path: 'notes/manifest-2026-04-12-180100-created.md',
  hasBody: true,
};

async function renderReady() {
  render(<ManifestsAccordion projectId="p1" />);
  return screen.findByTestId('manifest-export-man-001');
}

describe('ManifestsAccordion — export copy', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockList.mockResolvedValue({
      status: 'ok',
      data: { manifests: [SUMMARY], nextCursor: null },
    });
  });

  it('never calls export when the folder picker is cancelled', async () => {
    mockOpen.mockResolvedValue(null);
    fireEvent.click(await renderReady());
    await waitFor(() => expect(mockOpen).toHaveBeenCalled());
    expect(screen.queryByTestId('manifest-export-confirm')).toBeNull();
    expect(mockExport).not.toHaveBeenCalled();
  });

  it('never calls export when the review dialog is cancelled', async () => {
    mockOpen.mockResolvedValue('/dest');
    fireEvent.click(await renderReady());
    const dialog = await screen.findByTestId('manifest-export-confirm');
    expect(dialog).toHaveTextContent('manifest-2026-04-12-180100-created.md');
    expect(dialog).toHaveTextContent('/dest');
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(mockExport).not.toHaveBeenCalled();
  });

  it('exports after confirm and toasts the written path', async () => {
    mockOpen.mockResolvedValue('/dest');
    mockExport.mockResolvedValue({
      status: 'ok',
      data: { path: '/dest/manifest.md' },
    });
    fireEvent.click(await renderReady());
    fireEvent.click(
      await screen.findByTestId('manifest-export-confirm-confirm-btn'),
    );
    await waitFor(() =>
      expect(mockExport).toHaveBeenCalledWith({
        manifestId: 'man-001',
        destinationDir: '/dest',
      }),
    );
    await waitFor(() => expect(mockAddToast).toHaveBeenCalled());
  });

  it('shows the error in the dialog when the file already exists', async () => {
    mockOpen.mockResolvedValue('/dest');
    mockExport.mockResolvedValue({
      status: 'error',
      error: { code: 'manifest.export_exists', message: 'exists' },
    });
    fireEvent.click(await renderReady());
    fireEvent.click(
      await screen.findByTestId('manifest-export-confirm-confirm-btn'),
    );
    expect(await screen.findByText(/already exists/)).toBeInTheDocument();
  });
});

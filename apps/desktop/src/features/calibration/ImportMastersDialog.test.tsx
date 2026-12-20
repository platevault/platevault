// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
/** ImportMastersDialog — CAL-FR-13 pick, preview states, confirm. */

import {
  render as rtlRender,
  screen,
  waitFor,
  fireEvent,
} from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactElement } from 'react';
import { ImportMastersDialog } from './ImportMastersDialog';

const path = (name: string) => ({
  encoding: 'unix-bytes' as const,
  payload: [],
  display: `/in/${name}`,
});

const row = (name: string, status: object, extra: object = {}) => ({
  path: path(name),
  fileName: name,
  kind: 'dark',
  camera: 'ASI294',
  gain: 120,
  offset: 30,
  setTemperatureC: 0,
  exposureSeconds: 300,
  status,
  chooseCamera: [],
  ...extra,
});

const commands = vi.hoisted(() => ({
  libraryListLocations: vi.fn(),
  calibrationImportMastersPick: vi.fn(),
  calibrationImportMastersPreview: vi.fn(),
  calibrationImportMastersConfirm: vi.fn(),
}));
vi.mock('@/bindings/library-index', () => ({ commands }));

function render(ui: ReactElement) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return rtlRender(ui, {
    wrapper: ({ children }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    ),
  });
}

describe('ImportMastersDialog', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    commands.libraryListLocations.mockResolvedValue({
      status: 'ok',
      data: [
        {
          location: {
            id: 'loc-1',
            name: 'Cal',
            role: 'calibration',
            lifecycle: 'active',
          },
          failure: null,
        },
      ],
    });
    commands.calibrationImportMastersPick.mockResolvedValue({
      status: 'ok',
      data: [path('a.fits'), path('b.fits'), path('c.fits'), path('d.jpg')],
    });
    commands.calibrationImportMastersPreview.mockResolvedValue({
      status: 'ok',
      data: [
        row('a.fits', { status: 'new' }),
        row('b.fits', { status: 'new_version', masterId: 'm1' }),
        row('c.fits', { status: 'duplicate', masterId: 'm2' }),
        row(
          'd.jpg',
          { status: 'not_master', reason: 'not_an_image' },
          { kind: null },
        ),
      ],
    });
    commands.calibrationImportMastersConfirm.mockResolvedValue({
      status: 'ok',
      data: [
        {
          path: path('a.fits'),
          outcome: { outcome: 'imported', masterId: 'm3' },
        },
      ],
    });
  });

  it('shows the four match states and confirms only importable rows', async () => {
    render(<ImportMastersDialog open onClose={vi.fn()} masters={[]} />);
    fireEvent.click(await screen.findByText('Pick files…'));
    await screen.findByTestId('import-masters-row-0');
    expect(screen.getByText('New')).toBeInTheDocument();
    expect(screen.getByText('New version of m1')).toBeInTheDocument();
    expect(screen.getByText(/^Duplicate/)).toBeInTheDocument();
    expect(screen.getByText(/^Not imported: not a FITS/)).toBeInTheDocument();

    const confirmBtn = screen.getByTestId('import-masters-confirm');
    await waitFor(() => expect(confirmBtn).toBeEnabled());
    fireEvent.click(confirmBtn);

    await waitFor(() =>
      expect(commands.calibrationImportMastersConfirm).toHaveBeenCalledWith(
        'loc-1',
        [
          { path: path('a.fits'), cameraId: null },
          { path: path('b.fits'), cameraId: null },
        ],
      ),
    );
    expect(
      await screen.findByText(/Imported as a new master/),
    ).toBeInTheDocument();
  });

  it('writes nothing when the pick is cancelled', async () => {
    commands.calibrationImportMastersPick.mockResolvedValue({
      status: 'ok',
      data: [],
    });
    render(<ImportMastersDialog open onClose={vi.fn()} masters={[]} />);
    fireEvent.click(await screen.findByText('Pick files…'));
    await waitFor(() =>
      expect(commands.calibrationImportMastersPick).toHaveBeenCalled(),
    );
    expect(commands.calibrationImportMastersPreview).not.toHaveBeenCalled();
  });

  it('ticks every row again after picking other files', async () => {
    render(<ImportMastersDialog open onClose={vi.fn()} masters={[]} />);
    fireEvent.click(await screen.findByText('Pick files…'));
    const box = await screen.findByLabelText('Import a.fits');
    fireEvent.click(box);
    expect(box).not.toBeChecked();

    commands.calibrationImportMastersPreview.mockResolvedValueOnce({
      status: 'ok',
      data: [
        row('e.fits', { status: 'new' }),
        row('f.fits', { status: 'new' }),
      ],
    });
    fireEvent.click(await screen.findByText('Pick other files…'));
    const e = await screen.findByLabelText('Import e.fits');
    expect(e).toBeChecked();
    expect(screen.getByLabelText('Import f.fits')).toBeChecked();
    expect(screen.getByTestId('import-masters-confirm')).toHaveTextContent('2');
  });

  it('keeps the selection and allows a retry after a confirm failure', async () => {
    commands.calibrationImportMastersConfirm.mockResolvedValueOnce({
      status: 'error',
      error: { message: 'boom' },
    });
    render(<ImportMastersDialog open onClose={vi.fn()} masters={[]} />);
    fireEvent.click(await screen.findByText('Pick files…'));
    fireEvent.click(await screen.findByLabelText('Import a.fits'));
    const confirmBtn = screen.getByTestId('import-masters-confirm');
    await waitFor(() => expect(confirmBtn).toBeEnabled());
    fireEvent.click(confirmBtn);
    await waitFor(() =>
      expect(commands.calibrationImportMastersConfirm).toHaveBeenCalledTimes(1),
    );
    await waitFor(() =>
      expect(screen.getByTestId('import-masters-confirm')).toBeEnabled(),
    );
    expect(screen.getByLabelText('Import a.fits')).not.toBeChecked();
    fireEvent.click(screen.getByTestId('import-masters-confirm'));
    await waitFor(() =>
      expect(commands.calibrationImportMastersConfirm).toHaveBeenCalledTimes(2),
    );
  });

  it('blocks confirm until a camera is chosen, then re-previews with it', async () => {
    commands.calibrationImportMastersPick.mockResolvedValue({
      status: 'ok',
      data: [path('a.fits')],
    });
    commands.calibrationImportMastersPreview.mockResolvedValueOnce({
      status: 'ok',
      data: [
        row(
          'a.fits',
          { status: 'new' },
          {
            chooseCamera: [
              { cameraId: 'c1', name: 'Rig A' },
              { cameraId: 'c2', name: 'Rig B' },
            ],
          },
        ),
      ],
    });
    render(<ImportMastersDialog open onClose={vi.fn()} masters={[]} />);
    fireEvent.click(await screen.findByText('Pick files…'));
    const select = await screen.findByLabelText('Camera for a.fits');
    expect(screen.getByTestId('import-masters-confirm')).toBeDisabled();

    commands.calibrationImportMastersPreview.mockResolvedValueOnce({
      status: 'ok',
      data: [row('a.fits', { status: 'new' })],
    });
    fireEvent.change(select, { target: { value: 'c2' } });
    await waitFor(() =>
      expect(commands.calibrationImportMastersPreview).toHaveBeenLastCalledWith(
        [{ path: path('a.fits'), cameraId: 'c2' }],
      ),
    );
    await waitFor(() =>
      expect(screen.getByTestId('import-masters-confirm')).toBeEnabled(),
    );
  });
});

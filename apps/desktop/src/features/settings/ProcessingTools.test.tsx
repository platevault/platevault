// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
/**
 * ProcessingTools pane — path-edit side effects (#656, #825) and toggle
 * rejection handling.
 *
 * Covers:
 *   1. Editing a disabled tool's path preserves `enabled: false` instead of
 *      hardcoding `enabled: true` on every save.
 *   2. A rejected path save (e.g. non-absolute path) surfaces inline instead
 *      of being lost as an unhandled promise rejection, and does not leave a
 *      stale Available/Missing pill implying the save succeeded.
 *   3. A rejected toggle reverts `enabled` to its original value and renders
 *      the inline error banner.
 *   4. A successful retry after a failed toggle clears the stale error banner.
 */
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';

const { mockList, mockUpdate, mockValidate } = vi.hoisted(() => ({
  mockList: vi.fn(),
  mockUpdate: vi.fn(),
  mockValidate: vi.fn(),
}));

vi.mock('./settingsIpc', () => ({
  toolProfileList: mockList,
  toolUpdate: mockUpdate,
  toolValidatePath: mockValidate,
  toolDiscover: vi.fn().mockResolvedValue({ entries: [] }),
}));

import { ProcessingTools } from './ProcessingTools';

const SIRIL = {
  id: 'siril',
  name: 'Siril',
  executablePath: 'C:\\Siril\\siril.exe',
  enabled: false,
  configured: true,
  available: true,
  autoDetected: false,
};

beforeEach(() => {
  vi.clearAllMocks();
  mockList.mockResolvedValue({ tools: [SIRIL] });
  mockValidate.mockResolvedValue({ valid: true });
});

describe('ProcessingTools — path-edit side effects', () => {
  it('preserves a disabled tool as disabled when its path is edited (#656)', async () => {
    mockUpdate.mockResolvedValue({
      ...SIRIL,
      executablePath: 'C:\\new\\siril.exe',
    });
    render(<ProcessingTools />);

    const input = await screen.findByLabelText('Executable path for Siril');
    fireEvent.change(input, { target: { value: 'C:\\new\\siril.exe' } });
    fireEvent.blur(input);

    await waitFor(() => expect(mockUpdate).toHaveBeenCalled());
    expect(mockUpdate).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'siril', enabled: false }),
    );
  });

  it('saves the path exactly as typed, a trailing space included (r11)', async () => {
    mockUpdate.mockResolvedValue({ ...SIRIL, executablePath: '/opt/siril ' });
    render(<ProcessingTools />);

    const input = await screen.findByLabelText('Executable path for Siril');
    fireEvent.change(input, { target: { value: '/opt/siril ' } });
    fireEvent.blur(input);

    await waitFor(() => expect(mockUpdate).toHaveBeenCalled());
    expect(mockUpdate).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'siril', path: '/opt/siril ' }),
    );
    expect(mockValidate).toHaveBeenCalledWith('/opt/siril ');
  });

  it('never writes a field the user did not change (r13)', async () => {
    render(<ProcessingTools />);

    const input = await screen.findByLabelText('Executable path for Siril');
    fireEvent.focus(input);
    fireEvent.blur(input);
    fireEvent.keyDown(input, { key: 'Enter' });

    await new Promise((r) => setTimeout(r, 0));
    expect(mockUpdate).not.toHaveBeenCalled();
  });

  it('shows a stored path with a line break read-only and never rewrites it (r13)', async () => {
    const stored = '/opt/odd\nname/siril';
    mockList.mockResolvedValue({
      tools: [{ ...SIRIL, executablePath: stored }],
    });
    render(<ProcessingTools />);

    const input = await screen.findByLabelText('Executable path for Siril');
    fireEvent.focus(input);
    fireEvent.blur(input);
    fireEvent.keyDown(input, { key: 'Enter' });

    await new Promise((r) => setTimeout(r, 0));
    expect(mockUpdate).not.toHaveBeenCalled();
    expect(input).toHaveAttribute('readonly');
    expect(input).toHaveValue(JSON.stringify(stored));
    expect(screen.getByRole('alert')).toHaveAttribute(
      'data-code',
      'tool.path_multiline',
    );
  });

  it('clears the saved path when the field is emptied (r12)', async () => {
    mockUpdate.mockResolvedValue({
      ...SIRIL,
      executablePath: null,
      configured: false,
    });
    render(<ProcessingTools />);

    const input = await screen.findByLabelText('Executable path for Siril');
    fireEvent.change(input, { target: { value: '' } });
    fireEvent.blur(input);

    await waitFor(() => expect(mockUpdate).toHaveBeenCalled());
    expect(mockUpdate).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'siril', path: '' }),
    );
  });

  it('a toggle leaves the saved path untouched (r12)', async () => {
    mockUpdate.mockResolvedValue({ ...SIRIL, enabled: true });
    render(<ProcessingTools />);

    fireEvent.click(
      await screen.findByRole('checkbox', { name: 'Enable Siril' }),
    );

    await waitFor(() => expect(mockUpdate).toHaveBeenCalled());
    expect(mockUpdate).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'siril', path: null, enabled: true }),
    );
  });

  it('surfaces a rejected path save inline instead of an unhandled rejection (#825)', async () => {
    mockUpdate.mockRejectedValue(
      new Error("executable_path for 'siril' must be absolute; got 'x'"),
    );
    render(<ProcessingTools />);

    const input = await screen.findByLabelText('Executable path for Siril');
    fireEvent.change(input, { target: { value: 'x' } });
    fireEvent.blur(input);

    expect(
      await screen.findByText(
        "Could not save the path for Siril: executable_path for 'siril' must be absolute; got 'x'",
      ),
    ).toBeInTheDocument();
    // The stale "Available" pill from the last successful load must not be
    // left standing as if the rejected save had succeeded.
    expect(mockValidate).not.toHaveBeenCalled();
  });

  it('reverts enabled state and shows error banner when toggle update is rejected', async () => {
    mockUpdate.mockRejectedValue(new Error('toggle failed'));
    render(<ProcessingTools />);

    const toggle = await screen.findByRole('checkbox', {
      name: 'Enable Siril',
    });
    // SIRIL starts disabled (enabled: false); clicking should attempt to enable.
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);

    // Error banner must appear with the rejection message.
    await waitFor(() =>
      expect(screen.getByRole('alert')).toHaveTextContent('toggle failed'),
    );
    // Toggle must revert to its original unchecked state.
    expect(toggle).not.toBeChecked();
  });

  it('clears a stale toggle error banner when the retry succeeds', async () => {
    mockUpdate
      .mockRejectedValueOnce(new Error('toggle failed'))
      .mockResolvedValueOnce({ ...SIRIL, enabled: true });
    render(<ProcessingTools />);

    const toggle = await screen.findByRole('checkbox', {
      name: 'Enable Siril',
    });
    // First click — rejected, banner appears.
    fireEvent.click(toggle);
    await waitFor(() => expect(screen.getByRole('alert')).toBeInTheDocument());
    // Second click — succeeds; banner must clear.
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(screen.queryByRole('alert')).not.toBeInTheDocument(),
    );
    expect(toggle).toBeChecked();
  });
});

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
/**
 * Spec 024 FR-006: onboarding a folder that already holds
 * `notes/manifest-*.md` files names them on the review step and asks how to
 * treat them before Create is allowed. The real StepReview renders here.
 */

import {
  render,
  screen,
  fireEvent,
  waitFor,
  act,
} from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';

// ── Mocks ─────────────────────────────────────────────────────────────────────

const { mockNavigate } = vi.hoisted(() => ({
  mockNavigate: vi.fn().mockReturnValue(undefined),
}));
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => mockNavigate,
  useSearch: () => ({}),
}));

vi.mock('@/features/projects/store', () => ({
  callCreateProject: vi.fn(),
}));

vi.mock('@/shared/toast', () => ({
  addToast: vi.fn(),
}));

// The live duplicate-name pre-check (WP-008-B, ported from CreateProjectDialog)
// calls commands.projectsList directly; #776/#599 (real StepViews/StepReview
// data) call commands.sessionsList directly.
const { mockListProjects, mockSessionsList, mockDetect } = vi.hoisted(() => ({
  mockListProjects: vi.fn(),
  mockSessionsList: vi.fn(),
  mockDetect: vi.fn(),
}));
vi.mock('@/bindings/index', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/bindings/index')>();
  return {
    ...original,
    commands: {
      ...original.commands,
      projectsList: mockListProjects,
      sessionsList: mockSessionsList,
      manifestDetectExisting: mockDetect,
    },
  };
});

// Stub child wizard steps so we only test the WizardPage orchestration.
// The real StepName also renders a WP-008-B `serverError` prop (name/tool
// create errors); the stub surfaces it the same way so orchestration tests
// can assert it lands on this step without pulling in RHF/zod.
vi.mock('./StepName', () => ({
  StepName: ({
    onChange,
    serverError,
  }: {
    onChange: (d: { name: string; workflowProfile: string }) => void;
    serverError?: { field: 'name' | 'tool'; message: string } | null;
  }) => (
    <div data-testid="step-name">
      <input
        aria-label="Project name"
        onChange={(e) =>
          onChange({ name: e.target.value, workflowProfile: 'pixinsight' })
        }
      />
      {serverError && <span role="alert">{serverError.message}</span>}
    </div>
  ),
}));

vi.mock('./StepSources', () => ({
  StepSources: ({
    onChange,
  }: {
    onChange: (d: { selectedSessionIds: string[] }) => void;
  }) => (
    <div data-testid="step-sources">
      <button
        onClick={() =>
          onChange({ selectedSessionIds: ['sess-001', 'sess-002'] })
        }
      >
        Select sessions
      </button>
    </div>
  ),
}));

vi.mock('./StepCalibration', () => ({
  StepCalibration: ({ onChange }: { onChange: (d: unknown) => void }) => (
    <div data-testid="step-calibration">
      <button
        onClick={() =>
          onChange({
            flatMappings: {},
            sharedDarkId: 'dark-001',
            sharedBiasId: '',
            sharedDarkFlatId: '',
          })
        }
      >
        Select dark master
      </button>
    </div>
  ),
}));

vi.mock('./StepViews', () => ({
  StepViews: () => <div data-testid="step-views" />,
}));

vi.mock('./StepLayout', () => ({
  StepLayout: () => <div data-testid="step-layout" />,
}));

vi.mock('@/ui', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/ui')>();
  return {
    ...actual,
    WizardShell: ({
      children,
      summary,
    }: {
      children: React.ReactNode;
      summary?: React.ReactNode;
    }) => (
      <div data-testid="wizard-shell">
        <div data-testid="wizard-summary">{summary}</div>
        <div data-testid="wizard-content">{children}</div>
      </div>
    ),
    Btn: ({
      children,
      onClick,
      disabled,
      'data-testid': testid,
    }: React.ButtonHTMLAttributes<HTMLButtonElement> & {
      'data-testid'?: string;
    }) => (
      <button onClick={onClick} disabled={disabled} data-testid={testid}>
        {children}
      </button>
    ),
  };
});

import type React from 'react';

import { WizardPage } from './WizardPage';
import { callCreateProject } from '@/features/projects/store';

const mockCallCreateProject = vi.mocked(callCreateProject);

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.removeItem('alm-project-wizard-draft');
  mockListProjects.mockResolvedValue({ status: 'ok', data: [] });
  mockSessionsList.mockResolvedValue({ status: 'ok', data: [] });
  mockDetect.mockResolvedValue({ status: 'ok', data: found([]) });
  mockCallCreateProject.mockResolvedValue({
    projectId: 'proj-new-001',
    lifecycle: 'setup_incomplete',
    planId: null,
    channels: [],
    auditId: 'audit-001',
    createdAt: '2026-06-17T00:00:00Z',
  });
});

function renderWizard() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <WizardPage />
    </QueryClientProvider>,
  );
}

async function advanceToReview() {
  fireEvent.change(screen.getByLabelText('Project name'), {
    target: { value: 'NGC 7000 HOO' },
  });
  fireEvent.click(screen.getByText(/Next: sources/i));
  await waitFor(() =>
    expect(screen.getByTestId('step-sources')).toBeInTheDocument(),
  );
  fireEvent.click(screen.getByText('Select sessions'));
  await waitFor(() => expect(screen.getByText('2 sess')).toBeInTheDocument());
  fireEvent.click(screen.getByText(/Next: calibration/i));
  fireEvent.click(screen.getByText(/Next: source views/i));
  fireEvent.click(screen.getByText(/Next: naming/i));
  fireEvent.click(screen.getByText(/Next: review/i));
  await waitFor(() =>
    expect(screen.getByTestId('wizard-create-btn')).toBeInTheDocument(),
  );
}

const FOUND = ['notes/manifest-2026-01-01.md', 'notes/manifest-2026-02-01.md'];

function found(
  files: string[],
  skipped: Array<{ name: string; id: string }> = [],
) {
  return {
    files,
    skipped: skipped.map((s) => ({ code: 'name_not_utf8' as const, ...s })),
  };
}

// Two raw names that display the same: `manifest-<FE>.md` and
// `manifest-<FF>.md`. Only the ids (hex of the raw bytes) differ.
const SKIPPED_FE = {
  name: 'manifest-\uFFFD.md',
  id: '6d616e69666573742dfe2e6d64',
};
const SKIPPED_FF = {
  name: 'manifest-\uFFFD.md',
  id: '6d616e69666573742dff2e6d64',
};

describe('FR-006: existing manifests in the project folder', () => {
  it('probes the same path the wizard will create', async () => {
    renderWizard();
    await advanceToReview();
    await waitFor(() =>
      expect(mockDetect).toHaveBeenCalledWith({ path: 'ngc-7000-hoo' }),
    );
  });

  it('names each found file and holds Create until the user chooses', async () => {
    mockDetect.mockResolvedValue({ status: 'ok', data: found(FOUND) });
    renderWizard();
    await advanceToReview();

    const prompt = await screen.findByTestId('wizard-existing-manifests');
    for (const f of FOUND) expect(prompt).toHaveTextContent(f);
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
    expect(screen.getByTestId('wizard-manifests-keep')).toBeInTheDocument();
    expect(screen.getByTestId('wizard-manifests-inspect')).toBeInTheDocument();
  });

  it('keeping them enables Create and creates the project', async () => {
    mockDetect.mockResolvedValue({ status: 'ok', data: found(FOUND) });
    renderWizard();
    await advanceToReview();

    fireEvent.click(await screen.findByTestId('wizard-manifests-keep'));
    expect(screen.getByTestId('wizard-create-btn')).toBeEnabled();
    await act(async () => {
      fireEvent.click(screen.getByTestId('wizard-create-btn'));
    });
    await waitFor(() => expect(mockCallCreateProject).toHaveBeenCalledTimes(1));
  });

  it('choosing to check the folder first leaves without creating', async () => {
    mockDetect.mockResolvedValue({ status: 'ok', data: found(FOUND) });
    renderWizard();
    await advanceToReview();

    fireEvent.click(await screen.findByTestId('wizard-manifests-inspect'));
    expect(mockNavigate).toHaveBeenCalledWith({ to: '/projects' });
    expect(mockCallCreateProject).not.toHaveBeenCalled();
  });

  it('shows no prompt and allows Create when the folder has none', async () => {
    renderWizard();
    await advanceToReview();

    await waitFor(() =>
      expect(screen.getByTestId('wizard-create-btn')).toBeEnabled(),
    );
    expect(screen.queryByTestId('wizard-existing-manifests')).toBeNull();
  });

  it('checks the folder again each time Review is opened', async () => {
    renderWizard();
    await advanceToReview();
    await waitFor(() =>
      expect(screen.getByTestId('wizard-create-btn')).toBeEnabled(),
    );

    mockDetect.mockResolvedValue({ status: 'ok', data: found(FOUND) });
    fireEvent.click(screen.getByText('← Back'));
    fireEvent.click(screen.getByText(/Next: review/i));

    const prompt = await screen.findByTestId('wizard-existing-manifests');
    expect(prompt).toHaveTextContent(FOUND[0]);
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
  });

  it('a Keep covers only the list the user reviewed', async () => {
    mockDetect.mockResolvedValue({ status: 'ok', data: found([FOUND[0]]) });
    renderWizard();
    await advanceToReview();
    fireEvent.click(await screen.findByTestId('wizard-manifests-keep'));
    expect(screen.getByTestId('wizard-create-btn')).toBeEnabled();

    mockDetect.mockResolvedValue({ status: 'ok', data: found(FOUND) });
    fireEvent.click(screen.getByText('← Back'));
    fireEvent.click(screen.getByText(/Next: review/i));

    const prompt = await screen.findByTestId('wizard-existing-manifests');
    await waitFor(() => expect(prompt).toHaveTextContent(FOUND[1]));
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
    expect(screen.getByTestId('wizard-manifests-keep')).toBeInTheDocument();

    mockDetect.mockResolvedValue({ status: 'ok', data: found([FOUND[0]]) });
    fireEvent.click(screen.getByText('← Back'));
    fireEvent.click(screen.getByText(/Next: review/i));
    await waitFor(() => expect(mockDetect).toHaveBeenCalledTimes(3));
    await screen.findByTestId('wizard-manifests-keep');
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
  });

  it('does not take a check still pending from an earlier visit as the answer', async () => {
    let finishFirst: (v: unknown) => void = () => {};
    mockDetect.mockReturnValueOnce(
      new Promise((r) => {
        finishFirst = r;
      }),
    );
    mockDetect.mockReturnValue(new Promise(() => {}));
    renderWizard();
    await advanceToReview();
    await waitFor(() => expect(mockDetect).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByText('← Back'));
    fireEvent.click(screen.getByText(/Next: review/i));
    await waitFor(() => expect(mockDetect).toHaveBeenCalledTimes(2));
    await act(async () => {
      finishFirst({ status: 'ok', data: found([]) });
    });

    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
  });

  it('a reopened wizard does not take an older pending check as the answer', async () => {
    let finishFirst: (v: unknown) => void = () => {};
    mockDetect.mockReturnValueOnce(
      new Promise((r) => {
        finishFirst = r;
      }),
    );
    mockDetect.mockReturnValue(new Promise(() => {}));
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
    });
    const ui = (
      <QueryClientProvider client={queryClient}>
        <WizardPage />
      </QueryClientProvider>
    );
    const first = render(ui);
    await advanceToReview();
    await waitFor(() => expect(mockDetect).toHaveBeenCalledTimes(1));
    first.unmount();

    render(ui);
    await advanceToReview();
    await waitFor(() => expect(mockDetect).toHaveBeenCalledTimes(2));
    await act(async () => {
      finishFirst({ status: 'ok', data: found([]) });
    });

    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
  });

  it('holds Create while the folder check is still running', async () => {
    mockDetect.mockReturnValue(new Promise(() => {}));
    renderWizard();
    await advanceToReview();

    await waitFor(() => expect(mockDetect).toHaveBeenCalled());
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
  });

  it('holds Create after a failed check until a retry succeeds', async () => {
    mockDetect.mockResolvedValueOnce({
      status: 'error',
      error: { code: 'internal', message: 'notes: permission denied' },
    });
    renderWizard();
    await advanceToReview();

    const alert = await screen.findByTestId('wizard-manifests-error');
    expect(alert).toHaveTextContent('notes: permission denied');
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();

    fireEvent.click(screen.getByTestId('wizard-manifests-retry'));
    await waitFor(() =>
      expect(screen.getByTestId('wizard-create-btn')).toBeEnabled(),
    );
    expect(screen.queryByTestId('wizard-manifests-error')).toBeNull();
  });

  it('names files it could not list by name and holds Create until Keep', async () => {
    mockDetect.mockResolvedValue({
      status: 'ok',
      data: found([], [SKIPPED_FE, SKIPPED_FF]),
    });
    renderWizard();
    await advanceToReview();

    const skipped = await screen.findByTestId('wizard-manifests-skipped');
    expect(skipped.querySelectorAll('li')).toHaveLength(2);
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
    fireEvent.click(screen.getByTestId('wizard-manifests-keep'));
    expect(screen.getByTestId('wizard-create-btn')).toBeEnabled();
  });

  it('a Keep does not cover a skipped file that only displays the same', async () => {
    mockDetect.mockResolvedValue({
      status: 'ok',
      data: found([], [SKIPPED_FE]),
    });
    renderWizard();
    await advanceToReview();
    fireEvent.click(await screen.findByTestId('wizard-manifests-keep'));
    expect(screen.getByTestId('wizard-create-btn')).toBeEnabled();

    // The file is replaced by one whose name differs in one invalid byte.
    mockDetect.mockResolvedValue({
      status: 'ok',
      data: found([], [SKIPPED_FF]),
    });
    fireEvent.click(screen.getByText('← Back'));
    fireEvent.click(screen.getByText(/Next: review/i));
    await waitFor(() => expect(mockDetect).toHaveBeenCalledTimes(2));

    await screen.findByTestId('wizard-manifests-keep');
    expect(screen.getByTestId('wizard-create-btn')).toBeDisabled();
  });
});

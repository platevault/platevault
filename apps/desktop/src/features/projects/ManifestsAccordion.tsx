// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * ManifestsAccordion — spec 024 T1.7 / T2.2 / T2.3 / T3.4.
 *
 * Renders the "Manifests" accordion section in the project detail drawer.
 *
 * Behaviour:
 * - Loads manifest summaries via `project.manifest.list` on mount.
 * - Empty state when the project has no manifests yet.
 * - Each row shows reason label + formatted timestamp. Clicking a row loads
 *   the full body via `project.manifest.get` and shows an expandable panel.
 * - The Reveal button on each row calls `project.manifest.reveal_in_os`
 *   and shows an error toast on failure (tooltip = shared platform-native
 *   revealLabel()).
 */

import { useState, useEffect, useCallback } from 'react';
import { Section, Btn } from '@/ui';
import { ConfirmModal } from '@/components/ConfirmModal';
import { addToast } from '@/shared/toast';
import {
  listManifests,
  getManifest,
  revealManifestInOs,
  exportManifestCopy,
  manifestReasonLabel,
  formatManifestTimestamp,
} from './manifests';
import type { ManifestSummaryDto } from './manifests';
import type { ManifestBodyDto_Serialize as ManifestBodyDto } from '@/bindings/index';
import { m } from '@/lib/i18n';
import { revealLabel } from '@/lib/reveal-label';

interface PendingExport {
  manifest: ManifestSummaryDto;
  folder: string;
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

// ── Props ─────────────────────────────────────────────────────────────────────

export interface ManifestsAccordionProps {
  projectId: string;
  /** Whether the collapsible section starts open. Default true. */
  defaultOpen?: boolean;
}

// ── Component ─────────────────────────────────────────────────────────────────

export function ManifestsAccordion({
  projectId,
  defaultOpen = true,
}: ManifestsAccordionProps) {
  const [manifests, setManifests] = useState<ManifestSummaryDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [fetchError, setFetchError] = useState<string | null>(null);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [bodyMap, setBodyMap] = useState<Record<string, ManifestBodyDto>>({});
  const [bodyLoading, setBodyLoading] = useState<string | null>(null);
  const [revealWorking, setRevealWorking] = useState<string | null>(null);

  const [pendingExport, setPendingExport] = useState<PendingExport | null>(
    null,
  );
  const [exporting, setExporting] = useState(false);
  const [exportError, setExportError] = useState<string | null>(null);

  // Step 1: pick a destination folder. Cancelling the picker writes nothing.
  const handleExportStart = useCallback(
    async (manifest: ManifestSummaryDto) => {
      let folder: string | string[] | null = null;
      try {
        const { open } = await import('@tauri-apps/plugin-dialog');
        folder = await open({
          directory: true,
          multiple: false,
          title: m.projects_manifests_export_pick_title(),
        });
      } catch {
        folder = null;
      }
      if (typeof folder !== 'string' || folder === '') return;
      setExportError(null);
      setPendingExport({ manifest, folder });
    },
    [],
  );

  // Step 2: the user reviewed file name + destination and confirmed.
  const handleExportConfirm = useCallback(async () => {
    if (!pendingExport) return;
    setExporting(true);
    setExportError(null);
    try {
      const resp = await exportManifestCopy({
        manifestId: pendingExport.manifest.id,
        destinationDir: pendingExport.folder,
      });
      addToast({
        message: m.projects_manifests_export_done({ path: resp.path }),
        variant: 'success',
      });
      setPendingExport(null);
    } catch (err: unknown) {
      const e = err as { code?: string; message?: string } | string;
      const code = typeof e === 'object' && e !== null ? e.code : undefined;
      const msg = typeof e === 'string' ? e : (e?.message ?? 'unknown');
      setExportError(
        code === 'manifest.export_exists'
          ? m.projects_manifests_export_exists()
          : m.projects_manifests_export_failed({ error: msg }),
      );
    } finally {
      setExporting(false);
    }
  }, [pendingExport]);

  // Load manifest list on mount / when projectId changes.
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setFetchError(null);
    listManifests({ projectId, limit: 50 })
      .then((resp) => {
        if (!cancelled) setManifests(resp.manifests ?? []);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          const msg =
            typeof err === 'string'
              ? err
              : ((err as Error)?.message ?? 'unknown');
          setFetchError(msg);
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [projectId]);

  // Toggle expanded row; load body on first expand.
  const handleToggle = useCallback(
    async (id: string) => {
      if (expandedId === id) {
        setExpandedId(null);
        return;
      }
      setExpandedId(id);
      if (bodyMap[id]) return; // already loaded
      setBodyLoading(id);
      try {
        const resp = await getManifest({ manifestId: id });
        setBodyMap((prev) => ({ ...prev, [id]: resp.manifest.body }));
      } catch (err: unknown) {
        const msg =
          typeof err === 'string'
            ? err
            : ((err as Error)?.message ?? 'unknown');
        addToast({
          message: m.projects_manifests_load_body_failed({ error: msg }),
          variant: 'error',
        });
      } finally {
        setBodyLoading(null);
      }
    },
    [expandedId, bodyMap],
  );

  // Reveal manifest file in OS file manager.
  const handleReveal = useCallback(async (manifest: ManifestSummaryDto) => {
    setRevealWorking(manifest.id);
    try {
      await revealManifestInOs({ path: manifest.path });
    } catch {
      addToast({ message: m.common_reveal_error(), variant: 'error' });
    } finally {
      setRevealWorking(null);
    }
  }, []);

  if (loading) {
    return (
      <Section
        data-testid="manifests-accordion"
        title={m.projects_manifests_title()}
        defaultOpen={defaultOpen}
      >
        <div data-testid="manifests-loading" className="pv-manifests__status">
          {m.common_loading()}
        </div>
      </Section>
    );
  }

  if (fetchError) {
    return (
      <Section
        data-testid="manifests-accordion"
        title={m.projects_manifests_title()}
        defaultOpen={defaultOpen}
      >
        <div
          data-testid="manifests-error"
          className="pv-manifests__status--error"
        >
          {m.projects_manifests_load_error()}
        </div>
      </Section>
    );
  }

  return (
    <Section
      data-testid="manifests-accordion"
      title={m.projects_manifests_title()}
      count={manifests.length}
      defaultOpen={defaultOpen}
    >
      {manifests.length === 0 ? (
        <div data-testid="manifests-empty" className="pv-manifests__status">
          {m.projects_manifests_empty()}
        </div>
      ) : (
        <div data-testid="manifests-list">
          {manifests.map((manifest) => (
            <div key={manifest.id} className="pv-manifests__item">
              {/* Row header */}
              <div className="pv-manifests__row-header">
                <button
                  data-testid={`manifest-row-${manifest.id}`}
                  onClick={() => void handleToggle(manifest.id)}
                  className="pv-manifests__toggle-btn"
                  aria-expanded={expandedId === manifest.id}
                >
                  <span className="pv-manifests__reason-label">
                    {manifestReasonLabel(manifest.reason)}
                  </span>
                  <span className="pv-manifests__timestamp">
                    {formatManifestTimestamp(manifest.timestamp)}
                  </span>
                </button>
                <Btn
                  size="sm"
                  variant="ghost"
                  disabled={revealWorking === manifest.id}
                  onClick={() => void handleReveal(manifest)}
                  data-testid={`manifest-reveal-${manifest.id}`}
                  title={revealLabel()}
                >
                  {m.projects_manifests_reveal_btn()}
                </Btn>
                <Btn
                  size="sm"
                  variant="ghost"
                  disabled={exporting}
                  onClick={() => void handleExportStart(manifest)}
                  data-testid={`manifest-export-${manifest.id}`}
                >
                  {m.projects_manifests_export_btn()}
                </Btn>
              </div>

              {/* Expanded body */}
              {expandedId === manifest.id && (
                <div
                  data-testid={`manifest-body-${manifest.id}`}
                  className="pv-manifests__body-panel"
                >
                  {bodyLoading === manifest.id ? (
                    <span>{m.projects_manifests_body_loading()}</span>
                  ) : bodyMap[manifest.id] ? (
                    <div>
                      <div>
                        <strong>
                          {m.projects_manifests_lifecycle_label()}
                        </strong>{' '}
                        {bodyMap[manifest.id].lifecycleState}
                      </div>
                      {bodyMap[manifest.id].workflowProfile && (
                        <div>
                          <strong>
                            {m.projects_manifests_workflow_label()}
                          </strong>{' '}
                          {bodyMap[manifest.id].workflowProfile}
                        </div>
                      )}
                      {bodyMap[manifest.id].notes && (
                        <div className="pv-manifests__notes-block">
                          <strong>{m.projects_manifests_notes_label()}</strong>
                          <div className="pv-manifests__notes-content">
                            {bodyMap[manifest.id].notes}
                          </div>
                        </div>
                      )}
                      <div className="pv-manifests__path">{manifest.path}</div>
                    </div>
                  ) : null}
                </div>
              )}
            </div>
          ))}
        </div>
      )}
      <ConfirmModal
        open={pendingExport !== null}
        onClose={() => setPendingExport(null)}
        title={m.projects_manifests_export_title()}
        message={
          pendingExport
            ? m.projects_manifests_export_message({
                file: baseName(pendingExport.manifest.path),
                folder: pendingExport.folder,
              })
            : ''
        }
        actionLabel={m.projects_manifests_export_confirm()}
        actionVariant="danger"
        busy={exporting}
        error={exportError}
        onConfirm={() => void handleExportConfirm()}
        data-testid="manifest-export-confirm"
      />
    </Section>
  );
}

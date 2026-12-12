// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * #599 (Constitution-II): this step used to render a static `NGC7000_HOO/`
 * fixture plan + disk tree regardless of the project actually being created
 * — "reviewing the plan" meant reviewing fiction. The backend has no
 * plan-preview endpoint (the scaffolding plan is generated and, for
 * mkdir-only plans, auto-applied at `projects.create` time), so this step
 * now shows only facts the wizard actually knows pre-create — the real
 * selections from steps 1-5 — plus the fixed, always-identical top-level
 * layout every project gets. The itemized junction/copy plan itself remains
 * reviewable after creation via the project's audit trail, per Constitution
 * II ("every filesystem plan MUST be represented as a reviewable plan").
 */

import { m } from '@/lib/i18n';
import { Pill, Box, Btn } from '@/ui';

export interface StepReviewState {
  name: string;
  path: string;
  profileLabel: string;
  targetLabel: string | null;
  sessionCount: number;
  frameCount: number;
  masterCount: number;
  viewStrategy: string;
}

/**
 * Spec 024 FR-006: `notes/manifest-*.md` files already in the project folder,
 * and the user's answer on how to treat them.
 */
export interface StepReviewExistingManifests {
  files: string[];
  /**
   * Display names of matching files that have no exact text name; never used
   * as a key or identity.
   */
  skipped: string[];
  /** Set when the folder could not be checked; Create stays blocked. */
  error: string | null;
  onRetry: () => void;
  kept: boolean;
  onKeep: () => void;
  onInspect: () => void;
}

export interface StepReviewProps {
  wizardState: StepReviewState;
  existingManifests?: StepReviewExistingManifests;
}

export function StepReview({
  wizardState,
  existingManifests,
}: StepReviewProps) {
  const {
    name,
    path,
    profileLabel,
    targetLabel,
    sessionCount,
    frameCount,
    masterCount,
    viewStrategy,
  } = wizardState;

  return (
    <div className="pv-wizard-review" data-testid="step-review">
      {/* ── Green success banner ── */}
      <div className="pv-wizard-review__banner">
        <div className="pv-wizard-review__banner-row">
          <span className="pv-wizard-review__banner-icon">&#10003;</span>
          <div className="pv-wizard-review__banner-text">
            <strong>{m.projects_wizard_review_no_destructive()}</strong>{' '}
            {m.projects_wizard_review_safe_desc()}
          </div>
        </div>
      </div>

      {existingManifests?.error != null && (
        <div role="alert" data-testid="wizard-manifests-error">
          <Box title={m.projects_wizard_existing_manifests_error_title()}>
            <p>{existingManifests.error}</p>
            <Btn
              size="sm"
              onClick={existingManifests.onRetry}
              data-testid="wizard-manifests-retry"
            >
              {m.settings_advanced_updates_check_retry()}
            </Btn>
          </Box>
        </div>
      )}

      {existingManifests &&
        existingManifests.files.length + existingManifests.skipped.length >
          0 && (
          <div data-testid="wizard-existing-manifests">
            <Box title={m.projects_wizard_existing_manifests_title()}>
              <p>{m.projects_wizard_existing_manifests_desc()}</p>
              <ul className="pv-mono">
                {existingManifests.files.map((f) => (
                  <li key={f}>{f}</li>
                ))}
              </ul>
              {existingManifests.skipped.length > 0 && (
                <div data-testid="wizard-manifests-skipped">
                  <p>{m.projects_wizard_existing_manifests_skipped()}</p>
                  <ul className="pv-mono">
                    {existingManifests.skipped.map((name, i) => (
                      // Display names may repeat, so the position is the key.
                      <li key={i}>{name}</li>
                    ))}
                  </ul>
                </div>
              )}
              {existingManifests.kept ? (
                <p>{m.projects_wizard_existing_manifests_kept()}</p>
              ) : (
                <div className="pv-wizard-review__manifest-actions">
                  <Btn
                    variant="primary"
                    size="sm"
                    onClick={existingManifests.onKeep}
                    data-testid="wizard-manifests-keep"
                  >
                    {m.projects_wizard_existing_manifests_keep()}
                  </Btn>
                  <Btn
                    size="sm"
                    onClick={existingManifests.onInspect}
                    data-testid="wizard-manifests-inspect"
                  >
                    {m.projects_wizard_existing_manifests_inspect()}
                  </Btn>
                </div>
              )}
            </Box>
          </div>
        )}

      <div className="pv-wizard-review__grid">
        {/* Left: real selections summary */}
        <Box title={m.projects_wizard_review_summary_title()}>
          <table className="pv-simple-table">
            <tbody>
              <tr>
                <td>{m.projects_name_label()}</td>
                <td className="pv-mono">{name}</td>
              </tr>
              <tr>
                <td>{m.projects_wizard_col_destination()}</td>
                <td className="pv-mono">{path}</td>
              </tr>
              <tr>
                <td>{m.projects_wizard_workflow_label()}</td>
                <td>{profileLabel}</td>
              </tr>
              <tr>
                <td>{m.projects_create_target_label()}</td>
                <td>
                  {targetLabel ?? (
                    <span className="pv-wizard-review__source-none">
                      &mdash;
                    </span>
                  )}
                </td>
              </tr>
              <tr>
                <td>{m.projects_wizard_summary_lights_label()}</td>
                <td>
                  {m.projects_wizard_review_sources_summary({
                    sessions: sessionCount,
                    frames: frameCount,
                  })}
                </td>
              </tr>
              <tr>
                <td>{m.projects_wizard_shared_calib_title()}</td>
                <td>
                  {m.projects_wizard_views_item_count({ count: masterCount })}
                </td>
              </tr>
              <tr>
                <td>{m.projects_wizard_strategy_title()}</td>
                <td>
                  <Pill variant="ok">{viewStrategy}</Pill>
                </td>
              </tr>
            </tbody>
          </table>
        </Box>

        {/* Right column */}
        <div className="pv-wizard-review__right">
          {/* Always-identical top-level layout every project gets. */}
          <Box title={m.projects_wizard_disk_title()}>
            <pre className="pv-mono pv-wizard-review__disk-tree">
              {
                // eslint-disable-next-line alm/no-user-string -- ASCII directory-tree preview (folder names, not translatable prose); `path` is the real derived project path (#599)
                `${path}/
├── .alm/
│   └── project.json
├── sources/
│   ├── manifests/
│   └── views/
├── processing/
├── outputs/
└── notes/`
              }
            </pre>
            <div className="pv-wizard-review__disk-tree-note">
              {m.projects_wizard_review_plan_note()}
            </div>
          </Box>

          {/* After creating */}
          <Box title={m.projects_wizard_after_title()}>
            <ol className="pv-wizard-review__after-list">
              <li>
                {m.projects_wizard_lifecycle_label()}{' '}
                <span className="pv-mono">
                  {m.projects_wizard_lifecycle_setup()}
                </span>{' '}
                &rarr;{' '}
                <span className="pv-mono">
                  {m.projects_wizard_lifecycle_prepared()}
                </span>
              </li>
              <li>
                {m.projects_wizard_open_in_wbpp()}{' '}
                <span className="pv-mono">
                  {m.projects_wizard_open_in_wbpp_target({ path })}
                </span>{' '}
                {m.projects_wizard_open_in_wbpp_app()}
              </li>
              <li>{m.projects_wizard_after_process()}</li>
              <li>{m.projects_wizard_after_record()}</li>
            </ol>
          </Box>
        </div>
      </div>
    </div>
  );
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * ManualRelationDialog — form for creating a manual relation proposal.
 *
 * Spec 062 US2: "The application allows an explicit manual relation with
 * missing evidence disclosed." FR-026 specifies that missing reliable
 * footprint/orientation must be disclosed via missingEvidenceCodes.
 *
 * Guard from contract:
 *  - reviewReason must contain non-whitespace text
 *  - a same-target or existing-association scope with a typed ID
 *  - missingEvidenceCodes must enumerate every unavailable measurement
 *  - at least one of proposedMembership / edges / lineage is non-empty
 *
 * FR-095: modal focus enters at the review-reason heading.
 * FR-094: missing evidence shown with text + icon.
 */

import { useState, useRef, type FormEvent } from 'react';
import { Modal } from '@/components';
import { Btn, Banner } from '@/ui';
import { m } from '@/lib/i18n';
import { isUuidV7, uuidV7 } from '@/lib/uuidV7';
import {
  useMatchingSettings,
  useRelationProposalManualCreate,
} from './useGroupsStore';
import type {
  ProposalKind,
  ManualRelationReview,
  SourceRevisionRef,
} from './groupsTypes';

// Missing evidence codes as defined in the spec contracts. The frontend
// presents these as labelled checkboxes so users explicitly acknowledge each
// missing measurement.
const KNOWN_MISSING_EVIDENCE_CODES: Array<{
  code: string;
  label: () => string;
}> = [
  {
    code: 'footprint.unavailable',
    label: () => m.missing_evidence_footprint(),
  },
  {
    code: 'orientation.unavailable',
    label: () => m.missing_evidence_orientation(),
  },
  { code: 'parity.unknown', label: () => m.missing_evidence_parity() },
  { code: 'geometry.unresolved', label: () => m.missing_evidence_geometry() },
];

// The dialog collects sessions and a source panel revision only, so it offers
// the relations those describe. Merges, mosaics and splits also need lineage
// or edges, which it cannot collect.
type PanelScopeKind = 'same_target' | 'existing_cross_target';

const RELATION_KINDS: Array<{
  value: Exclude<ProposalKind, 'manual_relation'>;
  label: () => string;
}> = [
  { value: 'panel_add', label: () => m.proposal_kind_panel_add() },
  { value: 'panel_replace', label: () => m.proposal_kind_panel_replace() },
];

export interface ManualRelationDialogProps {
  open: boolean;
  onClose: () => void;
  /** Panel group or session IDs to use as subjects. */
  defaultSubjectIds?: string[];
  /** The panel revisions the relation starts from (ID, revision, number). */
  sourceRevisionRefs?: SourceRevisionRef[];
}

export function ManualRelationDialog({
  open,
  onClose,
  defaultSubjectIds,
  sourceRevisionRefs = [],
}: ManualRelationDialogProps) {
  const create = useRelationProposalManualCreate();
  // The evidence is measured under the accepted settings revision; the backend
  // refuses the proposal as stale when that revision has moved.
  const settings = useMatchingSettings();

  const [relationKind, setRelationKind] =
    useState<Exclude<ProposalKind, 'manual_relation'>>('panel_add');
  const [reviewReason, setReviewReason] = useState('');
  // A panel relation keeps its source panel's scope, so a new association
  // (which only a mosaic can create) is not offered.
  const [targetScopeKind, setTargetScopeKind] =
    useState<PanelScopeKind>('same_target');
  const [canonicalTargetId, setCanonicalTargetId] = useState('');
  const [missingCodes, setMissingCodes] = useState<Set<string>>(new Set());
  const [submitError, setSubmitError] = useState<string | null>(null);

  const headingRef = useRef<HTMLHeadingElement | null>(null);
  const reasonRef = useRef<HTMLTextAreaElement | null>(null);

  const subjectIds = defaultSubjectIds ?? [];
  // The dialog sends no measurements, so each one is missing and must be
  // acknowledged before the backend accepts the proposal.
  const allMissingAcknowledged = KNOWN_MISSING_EVIDENCE_CODES.every(
    ({ code }) => missingCodes.has(code),
  );
  const trimmedReason = reviewReason.trim();

  // The scope decodes in Rust: a typed ID.
  const scopeValid = isUuidV7(canonicalTargetId.trim());

  const canSubmit =
    trimmedReason.length > 0 &&
    scopeValid &&
    sourceRevisionRefs.length > 0 &&
    subjectIds.length > 0 &&
    allMissingAcknowledged &&
    settings.data != null;

  function buildTargetScope(): ManualRelationReview['targetScope'] {
    if (targetScopeKind === 'same_target') {
      return {
        kind: 'same_target',
        canonicalTargetId: canonicalTargetId.trim(),
      };
    }
    return {
      kind: 'existing_cross_target',
      crossTargetAssociationId: canonicalTargetId.trim(),
    };
  }

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!canSubmit) return;
    setSubmitError(null);

    const subjectRefs = subjectIds.map((id) => ({
      entityType: 'session',
      entityId: id,
    }));

    try {
      await create.mutateAsync({
        relationKind,
        sourceRevisionRefs,
        subjectRefs,
        proposedMembershipRefs: subjectRefs,
        targetScope: buildTargetScope(),
        evidence: {
          evidenceId: uuidV7(),
          targetCompatibility:
            targetScopeKind === 'same_target'
              ? 'same_target'
              : 'reviewed_cross_target',
          allowedResidualRotationRangesDeg: [],
          parity: missingCodes.has('parity.unknown') ? 'unknown' : 'unknown',
          acquisitionGeometry: missingCodes.has('geometry.unresolved')
            ? 'unknown'
            : 'unknown',
          equipment: 'unknown',
          missingEvidenceCodes: [...missingCodes],
          thresholdSnapshot: [],
        },
        reviewReason: trimmedReason,
        expectedMatchingSettingsRevision: settings.data?.revision ?? 0,
        mutationContext: { commandId: uuidV7() },
      });
      onClose();
      // Reset form
      setReviewReason('');
      setMissingCodes(new Set());
      setCanonicalTargetId('');
    } catch {
      setSubmitError(m.manual_relation_submit_error());
    }
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={m.manual_relation_open_btn()}
      initialFocus={headingRef}
      size="md"
      data-testid="manual-relation-dialog"
      footer={
        <div className="pv-modal__actions">
          <Btn variant="ghost" onClick={onClose} disabled={create.isPending}>
            {m.common_cancel()}
          </Btn>
          <Btn
            variant="primary"
            type="submit"
            form="manual-relation-form"
            disabled={!canSubmit || create.isPending}
            data-testid="manual-relation-submit"
          >
            {create.isPending
              ? m.common_saving()
              : m.manual_relation_submit_btn()}
          </Btn>
        </div>
      }
    >
      <h2 ref={headingRef} className="pv-modal__section-heading" tabIndex={-1}>
        {m.manual_relation_open_btn()}
      </h2>

      {submitError && (
        <Banner variant="danger" role="alert" aria-live="assertive">
          {submitError}
        </Banner>
      )}

      <form id="manual-relation-form" onSubmit={(e) => void handleSubmit(e)}>
        {/* Relation kind */}
        <div className="pv-form-section">
          <label htmlFor="manual-relation-kind" className="pv-field-label">
            {m.manual_relation_kind_label()}
          </label>
          <select
            id="manual-relation-kind"
            className="pv-input"
            value={relationKind}
            onChange={(e) =>
              setRelationKind(
                e.target.value as Exclude<ProposalKind, 'manual_relation'>,
              )
            }
          >
            {RELATION_KINDS.map((k) => (
              <option key={k.value} value={k.value}>
                {k.label()}
              </option>
            ))}
          </select>
        </div>

        {/* Review reason — required, non-whitespace */}
        <div className="pv-form-section">
          <label htmlFor="review-reason" className="pv-field-label">
            {m.proposal_manual_reason_label()}
            <span className="pv-field-required" aria-hidden="true">
              {' '}
              *
            </span>
          </label>
          <textarea
            id="review-reason"
            ref={reasonRef}
            className="pv-input pv-input--textarea"
            aria-label={m.proposal_manual_reason_label()}
            value={reviewReason}
            onChange={(e) => setReviewReason(e.target.value)}
            rows={3}
            required
            aria-required="true"
            data-testid="manual-relation-reason"
          />
        </div>

        {/* Target scope */}
        <div className="pv-form-section">
          <fieldset className="pv-fieldset">
            <legend className="pv-field-label">
              {m.proposal_manual_target_scope_label()}
            </legend>
            {(['same_target', 'existing_cross_target'] as const).map((kind) => (
              <label key={kind} className="pv-radio-label">
                <input
                  type="radio"
                  name="target-scope"
                  value={kind}
                  checked={targetScopeKind === kind}
                  onChange={() => setTargetScopeKind(kind)}
                  aria-label={
                    kind === 'same_target'
                      ? m.manual_relation_scope_same()
                      : m.manual_relation_scope_existing_cross()
                  }
                />
                {kind === 'same_target'
                  ? m.manual_relation_scope_same()
                  : m.manual_relation_scope_existing_cross()}
              </label>
            ))}
          </fieldset>
          <div>
            <label htmlFor="target-id" className="pv-field-label">
              {targetScopeKind === 'same_target'
                ? m.manual_relation_target_id_label()
                : m.manual_relation_association_id_label()}
            </label>
            <input
              id="target-id"
              type="text"
              className="pv-input"
              value={canonicalTargetId}
              onChange={(e) => setCanonicalTargetId(e.target.value)}
              aria-label={
                targetScopeKind === 'same_target'
                  ? m.manual_relation_target_id_label()
                  : m.manual_relation_association_id_label()
              }
            />
          </div>
        </div>

        {/* Missing evidence disclosure — FR-026 */}
        <div className="pv-form-section">
          <fieldset className="pv-fieldset">
            <legend className="pv-field-label">
              {m.evidence_missing_codes_label()}
            </legend>
            {KNOWN_MISSING_EVIDENCE_CODES.map(({ code, label }) => (
              <label key={code} className="pv-check-label">
                <input
                  type="checkbox"
                  checked={missingCodes.has(code)}
                  aria-label={label()}
                  onChange={(e) => {
                    const next = new Set(missingCodes);
                    if (e.target.checked) next.add(code);
                    else next.delete(code);
                    setMissingCodes(next);
                  }}
                  data-testid={`missing-evidence-${code}`}
                />{' '}
                <code>{code}</code>: {label()}
              </label>
            ))}
          </fieldset>
        </div>
      </form>
    </Modal>
  );
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Feature-local TypeScript types for the spec-062 sessions/groups/proposals
 * surface. These mirror the DTOs in
 * `specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`
 * and `contracts/matching-settings.md`.
 *
 * When node .20 wires the Tauri commands and generates bindings, the types
 * below should be replaced by the generated `@/bindings/index` imports in
 * `sessionsGroupsIpc.ts`. Keep the shapes in sync with the contract until then.
 */

// ── Shared primitives ──────────────────────────────────────────────────────────

/** Mirrors Rust `ContractRange<T>` (`shared.rs`): both bounds carry an inclusive flag. */
interface ContractRange<T> {
  min: T;
  max: T;
  minInclusive: boolean;
  maxInclusive: boolean;
}

// ── Session DTOs ───────────────────────────────────────────────────────────────

// ── Panel group DTOs ────────────────────────────────────────────────────────────

// ── Mosaic DTOs ────────────────────────────────────────────────────────────────

export interface MosaicEdge {
  edgeId: string;
  leftPanelRevisionId: string;
  rightPanelRevisionId: string;
  overlapPercent: number;
  residualSkyRotationDeg: number;
  /** Required on input; only the read record (`MosaicEdgeRecord`) may omit it. */
  allowedResidualRotationRangesDeg: Array<ContractRange<number>>;
  parityMatch: boolean;
  acquisitionGeometryCompatible: boolean;
  evidenceId: string;
  stale: boolean;
  invalidationReasonCode?: string;
  appliedReclassificationPlanRevisionId?: string;
}

// ── Relation proposal DTOs ─────────────────────────────────────────────────────

export type ProposalKind =
  | 'panel_add'
  | 'panel_replace'
  | 'panel_split'
  | 'panel_merge'
  | 'mosaic_create'
  | 'mosaic_edge'
  | 'mosaic_split'
  | 'mosaic_merge'
  | 'manual_relation';

export type ProposalState =
  | 'pending'
  | 'accepted'
  | 'rejected'
  | 'superseded'
  | 'stale';

interface ThresholdMeasurement {
  key: string;
  measuredValue: number;
  unit: string;
  comparison: 'lt' | 'lte' | 'eq' | 'gte' | 'gt';
  thresholdValue: number;
  outcome: 'pass' | 'fail';
}

export interface RelationEvidence {
  evidenceId: string;
  targetCompatibility: 'same_target' | 'reviewed_cross_target' | 'incompatible';
  footprintCoveragePercent?: number;
  centerSeparationPercent?: number;
  residualSkyRotationDeg?: number;
  allowedResidualRotationRangesDeg: Array<ContractRange<number>>;
  parity: 'match' | 'mismatch' | 'unknown';
  acquisitionGeometry: 'compatible' | 'incompatible' | 'unknown';
  equipment: 'compatible' | 'incompatible' | 'unknown';
  missingEvidenceCodes: string[];
  thresholdSnapshot: ThresholdMeasurement[];
}

interface ProposalDecision {
  decision: 'accepted' | 'rejected' | 'corrected';
  decidedAt: string;
  reason: string;
  auditId: string;
}

export interface ManualRelationReview {
  relationKind: Exclude<ProposalKind, 'manual_relation'>;
  reviewReason: string;
  targetScope:
    | { kind: 'same_target'; canonicalTargetId: string }
    | { kind: 'existing_cross_target'; crossTargetAssociationId: string }
    | {
        kind: 'new_reviewed_cross_target';
        canonicalTargetIds: string[];
        purpose: string;
      };
  missingEvidenceCodes: string[];
}

export interface RelationProposal {
  proposalId: string;
  proposalRevision: number;
  kind: ProposalKind;
  state: ProposalState;
  sourceRevisionCount: number;
  subjectCount: number;
  proposedMembershipCount: number;
  proposedEdgeCount: number;
  proposedLineageCount: number;
  evidence: RelationEvidence;
  matchingSettingsRevision: number;
  basisFingerprint: string;
  createdAt: string;
  createdBy: string;
  manualRelation?: ManualRelationReview;
  decision?: ProposalDecision;
  supersededByProposalId?: string;
}

// ── Pagination ─────────────────────────────────────────────────────────────────

/**
 * Contract `Page<T>`. A page carries exactly one of `snapshotId` or
 * `watermark`; the watermark is opaque text, never a number.
 */
export interface Page<T> {
  items: T[];
  snapshotId?: string;
  watermark?: string;
  nextCursor?: string;
}

// ── Matching settings DTOs ─────────────────────────────────────────────────────

interface GeometryThresholds {
  coverageMinPercent: number;
  centerSeparationMaxPercent: number;
  rotationMaxDeg: number;
}

export interface MatchingSettings {
  revision: number;
  sameSession: GeometryThresholds;
  sibling: GeometryThresholds;
  mosaic: {
    overlapMinPercent: number;
    overlapMaxPercent: number;
    residualSkyRotationCapDeg: number;
  };
  darkThermal: {
    moderateDeg: number;
    severeDeg: number;
  };
  calibrationAge: Array<{
    cameraId: string;
    kind: 'dark' | 'bias';
    freshThroughDays: number;
    redAfterDays: number;
  }>;
  flatOrientation: {
    normalThroughDeg: number;
    redAboveDeg: number;
  };
  flatAge: {
    redAfterNights: number;
  };
  updatedAt: string;
  updatedBy: string;
}

type SettingsIssueSeverity = 'yellow' | 'red';

export interface SettingsIssue {
  code: string;
  severity: SettingsIssueSeverity;
  fieldPaths: string[];
  values: Array<{ fieldPath: string; value: number }>;
  messageKey: string;
}

export interface SettingsValidation {
  valid: boolean;
  issues: SettingsIssue[];
  effective: MatchingSettings;
}

// ── Hard bounds and defaults (FR-027 through FR-034) ──────────────────────────

export const MATCHING_SETTINGS_BOUNDS = {
  sameSession: {
    coverageMinPercent: { min: 90, max: 99.5, default: 95, yellowBelow: 93 },
    centerSeparationMaxPercent: {
      min: 0.5,
      max: 5,
      default: 2,
      yellowAbove: 3,
    },
    rotationMaxDeg: { min: 0.25, max: 3, default: 1, yellowAbove: 2 },
  },
  sibling: {
    coverageMinPercent: { min: 80, max: 95, default: 90, yellowBelow: 85 },
    centerSeparationMaxPercent: {
      min: 2,
      max: 15,
      default: 5,
      yellowAbove: 10,
    },
    rotationMaxDeg: { min: 1, max: 15, default: 5, yellowAbove: 10 },
  },
  mosaic: {
    overlapMinPercent: { min: 1, max: 20, default: 5, yellowBelow: 3 },
    overlapMaxPercent: { min: 20, max: 60, default: 40, yellowAbove: 50 },
  },
  darkThermal: {
    moderateDeg: { min: 0.1, max: 2, default: 0.5, yellowAbove: 1 },
    severeDeg: { min: 0.5, max: 5, default: 2, yellowAbove: 3 },
  },
  flatOrientation: {
    normalThroughDeg: { min: 0.5, max: 5, default: 2, yellowAbove: 3 },
    redAboveDeg: { min: 0, max: 15, default: 5, yellowAbove: 8 },
  },
  flatAge: {
    redAfterNights: { min: 7, max: 365, default: 7, yellowAbove: 90 },
  },
} as const;

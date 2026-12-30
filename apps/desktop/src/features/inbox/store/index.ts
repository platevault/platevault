// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Inbox store barrel — re-exports all sub-modules so existing `./store`
 * imports resolve without changes.
 */

export {
  inboxClassifyQueryKey,
  useInboxClassification,
  useInboxPlanBreakdowns,
  useInboxList,
  useInboxItemMetadata,
  useConeSearchSuggestions,
} from './queries';
export type {
  InboxBreakdownTarget,
  InboxClassifyResponse,
  InboxListItem,
  InboxSourceGroupListItem,
  ConeSearchSuggestion,
  ConeSearchCandidateTarget,
  ConeSearchConfidence,
} from './queries';

export {
  normalizeConfirmError,
  useInboxConfirm,
  useInboxClassifySourceGroup,
} from './confirm';

export {
  useInboxPlanApplyAll,
  useInboxPlanCancel,
  useOpenInboxPlans,
  useApplySelectedInboxPlans,
  useInboxStats,
} from './plans';
export type {
  InboxOpenPlan,
  InboxPlanAction,
  InboxStatsResponse,
  InboxStatsPerType,
} from './plans';

export {
  activeRescanRoots,
  mergeRescanRoots,
  useInboxRescan,
  useConeSearchConfirm,
} from './scan';

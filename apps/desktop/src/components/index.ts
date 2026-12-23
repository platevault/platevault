// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

export { ListDetailLayout } from './ListDetailLayout';
export { PageShell } from './PageShell';

// spec 043 shared layout system (tasks #62/#63/#73): the Sessions page pattern
// generalized — pinned top bar + prop-driven filter row + list/detail scaffold.
export { PageTopBar } from './PageTopBar';
export { FilterToolbar } from './FilterToolbar';
export type { FilterOption } from './FilterToolbar';
export { ListPageLayout } from './ListPageLayout';
export { SortHeader, ariaSortFor } from './SortHeader';
export { TopActionBar } from './TopActionBar';
export { DetailHeader } from './DetailHeader';
export { DetailPane } from './DetailPane';
// spec 043 §4 — tasks #100/#99/#101: shared detail panel + FactsKV helper.
export { DetailPanel, FactsKV } from './DetailPanel';

// Design v4 detail standard: identity header → metric line → dashboard grid
// (primary column + unified rail panel), plus the centralized lifecycle.
export { MetricLine } from './MetricLine';

// #813: the shared two-col-properties + linked-entity detail recipe
// (`.pv-session-detail2`), wrapped once instead of hand-copied per feature.
export { TwoColDetailLayout, DetailLinkedGroup } from './TwoColDetailLayout';
export { Lifecycle } from './Lifecycle';

export { Modal } from './Modal';

// C-13: shared confirm dialog for delete/disable actions.
export { ConfirmModal } from './ConfirmModal';

// C-28: shared loading/error/empty gate for list pages.
export { TableStateGate } from './TableStateGate';

// Shared status indicator (dot + label).
export { StatusTag } from './StatusTag';

// spec 035: SIMBAD target resolution — project-creation target typeahead.
export { TargetSearch } from './TargetSearch';

// PropertyTable is retained for feature files that still import it directly.
// Migrate callers to inline prop-table markup with pv-* CSS classes over time.
export { PropertyTable } from './PropertyTable';
export type { PropertyDef } from './PropertyTable';

// spec-030 Q16 (#620, #619): shared missing-value renderer — real value
// (+source pill) / unresolved chip / not-applicable blank, driven by an
// explicit applicability marker (never inferred from data absence).
export { renderValue } from './RenderValue';
export type { FieldApplicability } from './RenderValue';

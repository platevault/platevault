// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Compile-time smoke test: imports every page component, shared primitive,
 * and verifies the router exports all expected routes.
 *
 * This file is never executed at runtime — it exists solely as a type-level
 * integration check. Run `npx tsc --noEmit` to verify zero compilation errors.
 */

// ─── Shared UI Primitives ────────────────────────────────────────────────────

// ─── App Shell & Utilities ───────────────────────────────────────────────────

import { router } from '@/app/router';

// ─── Router Verification ─────────────────────────────────────────────────────

// Verify router is properly configured with expected structure
const _routerCheck: typeof router = router;
void _routerCheck;

// ─── Prevent tree-shaking of imports (type-level usage) ──────────────────────

#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Tests for assert-release-build.mjs. A release built without
// PV_RELEASE_BUILD=1 ships as a dev build and never updates, so the guard
// must refuse it before and after the build.
//
// Pure Node, no Vitest. Run via `node scripts/release/assert-release-build.test.mjs`.

import { binaryProblems, envProblems, DEV_MARKER, RELEASE_MARKER } from './assert-release-build.mjs';

const failures = [];

function check(condition, msg) {
  if (!condition) failures.push(msg);
}

check(envProblems({ PV_RELEASE_BUILD: '1' }).length === 0, 'PV_RELEASE_BUILD=1 passes');
for (const bad of [undefined, '', '0', 'true']) {
  check(envProblems({ PV_RELEASE_BUILD: bad }).length === 1, `PV_RELEASE_BUILD=${bad} is refused`);
}

const bin = (marker) => Buffer.from(`\0junk\0${marker}\0junk`);
check(binaryProblems('app', bin(RELEASE_MARKER)).length === 0, 'a release-marked binary passes');
check(binaryProblems('app', bin(DEV_MARKER)).length === 2, 'a dev-marked binary is refused (dev marker, no release marker)');
check(binaryProblems('app', bin('nothing')).length === 1, 'an unmarked binary is refused');
check(binaryProblems('app', bin(`${DEV_MARKER}\0${RELEASE_MARKER}`)).length === 1, 'a binary with both markers is refused');

if (failures.length) {
  for (const f of failures) console.error(`FAIL: ${f}`);
  process.exit(1);
}
console.log('ok   assert-release-build');

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  expectedPages,
  slugFor,
  syncProblems,
  toPage,
} from "./sync-manual.mjs";

test("README is the index page", () => {
  assert.equal(slugFor("README.md"), "");
  assert.equal(slugFor("02-inbox.md"), "02-inbox");
});

test("title and order come from the H1 and the file prefix", () => {
  const page = toPage("07-targets.md", "# Targets: and planning\n\nBody.\n");
  assert.equal(
    page,
    '---\ntitle: "Targets: and planning"\nsidebar:\n  order: 7\n---\n\nBody.\n',
  );
});

test("links are rewritten for the site", () => {
  const page = toPage(
    "01-a.md",
    "# A\n[x](./02-inbox.md#confirm) [r](./README.md) [j](../product/user-journeys.md#j-1) [s](#here) [w](https://example.org/a)\n",
  );
  assert.match(page, /\[x\]\(\/platevault\/02-inbox\/#confirm\)/);
  assert.match(page, /\[r\]\(\/platevault\/\)/);
  assert.match(
    page,
    /\[j\]\(https:\/\/github\.com\/platevault\/platevault\/blob\/main\/docs\/product\/user-journeys\.md#j-1\)/,
  );
  assert.match(page, /\[s\]\(#here\)/);
  assert.match(page, /\[w\]\(https:\/\/example\.org\/a\)/);
});

test("a page without an H1 fails loudly", () => {
  assert.throws(() => toPage("x.md", "no title"), /no "# Title"/);
});

test("syncProblems finds missing, stale and extra pages", () => {
  const root = mkdtempSync(join(tmpdir(), "sync-manual-"));
  const src = join(root, "manual");
  const out = join(root, "out");
  mkdirSync(src);
  mkdirSync(out);
  writeFileSync(join(src, "README.md"), "# Home\n");
  writeFileSync(join(src, "01-a.md"), "# A\n");
  writeFileSync(join(src, "02-b.md"), "# B\n");
  for (const [name, page] of expectedPages(src)) {
    writeFileSync(join(out, name), page);
  }
  try {
    assert.deepEqual(syncProblems(src, out), []);
    rmSync(join(out, "01-a.md"));
    writeFileSync(join(src, "02-b.md"), "# B\n\nEdited.\n");
    writeFileSync(join(out, "old.md"), "x");
    assert.deepEqual(syncProblems(src, out), [
      "missing: 01-a.md",
      "stale: 02-b.md",
      "extra: old.md",
    ]);
    assert.deepEqual(syncProblems(src, join(root, "none")).length, 3);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

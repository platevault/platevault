// Tests for sync-manual.mjs.
import assert from "node:assert/strict";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  expectedPages,
  slugFor,
  sync,
  syncProblems,
  toPage,
} from "./sync-manual.mjs";

test("README is the index page", () => {
  assert.equal(slugFor("README.md"), "");
  assert.equal(slugFor("02-Inbox.md"), "02-inbox");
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
    "# A\n[x](./02-inbox.md#confirm) [y](18-equipment.md) [r](./README.md) [j](../product/user-journeys.md#j-1) [s](#here) [w](https://example.org/a)\n![shot](images/01-a.png)\n",
  );
  assert.match(page, /\[x\]\(\/manual\/02-inbox\/#confirm\)/);
  assert.match(page, /\[y\]\(\/manual\/18-equipment\/\)/);
  assert.match(page, /\[r\]\(\/manual\/\)/);
  assert.match(
    page,
    /\[j\]\(https:\/\/github\.com\/platevault\/platevault\/blob\/main\/docs\/product\/user-journeys\.md#j-1\)/,
  );
  assert.match(page, /\[s\]\(#here\)/);
  assert.match(page, /\[w\]\(https:\/\/example\.org\/a\)/);
  assert.match(page, /!\[shot\]\(images\/01-a\.png\)/);
});

test("a page without an H1 fails loudly", () => {
  assert.throws(() => toPage("x.md", "no title"), /no "# Title"/);
});

test("a missing source folder fails loudly", () => {
  assert.throws(() => expectedPages(join(tmpdir(), "no-such-manual")), /does not exist/);
});

test("sync writes pages and images; syncProblems finds missing, stale and extra pages", () => {
  const root = mkdtempSync(join(tmpdir(), "sync-manual-"));
  const src = join(root, "manual");
  const out = join(root, "out");
  mkdirSync(join(src, "images"), { recursive: true });
  writeFileSync(join(src, "README.md"), "# Home\n");
  writeFileSync(join(src, "01-a.md"), "# A\n");
  writeFileSync(join(src, "02-b.md"), "# B\n");
  writeFileSync(join(src, "images", "01-a.png"), "not really a png");
  try {
    assert.equal(sync(src, out), 3);
    assert.ok(existsSync(join(out, "index.md")));
    assert.equal(readFileSync(join(out, "images", "01-a.png"), "utf8"), "not really a png");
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

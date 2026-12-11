import assert from "node:assert/strict";
import { test } from "node:test";
import { slugFor, toPage } from "./sync-manual.mjs";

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

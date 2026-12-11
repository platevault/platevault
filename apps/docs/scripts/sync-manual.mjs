// Copies docs/manual into src/content/docs for Starlight.
//
// docs/manual stays the only tracked copy; the output directory is gitignored
// and rebuilt on every dev and build run. The copy step adds what Starlight
// needs and the manual does not carry:
// - frontmatter: the title from the page's first H1, and sidebar.order from
//   the 01-12 file prefix (README becomes the index page, order 0);
// - links: ./NN-page.md#anchor becomes /<base>/nn-page/#anchor, and links
//   that leave docs/manual point at the file on GitHub.
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, posix } from "node:path";
import { fileURLToPath } from "node:url";

export const BASE = "/platevault";
const REPO_BLOB = "https://github.com/platevault/platevault/blob/main/docs";

const here = dirname(fileURLToPath(import.meta.url));
const manualDir = join(here, "../../../docs/manual");
const outDir = join(here, "../src/content/docs");

/** The site slug for a manual file name: README.md is the index page. */
export function slugFor(file) {
  return file === "README.md" ? "" : file.replace(/\.md$/, "").toLowerCase();
}

function rewriteLink(target) {
  if (/^[a-z]+:|^#|^\//i.test(target)) return target;
  const [path, anchor] = target.split("#");
  const hash = anchor === undefined ? "" : `#${anchor}`;
  const normal = posix.normalize(posix.join("manual", path));
  if (normal.startsWith("manual/") && normal.endsWith(".md")) {
    const slug = slugFor(normal.slice("manual/".length));
    return `${BASE}/${slug ? `${slug}/` : ""}${hash}`;
  }
  // Outside the manual (for example ../product/user-journeys.md).
  return `${REPO_BLOB}/${normal}${hash}`;
}

/** Turns one manual file into a Starlight page. */
export function toPage(file, source) {
  const h1 = source.match(/^# (.+)\n+/m);
  if (!h1) throw new Error(`${file}: no "# Title" line`);
  const body = source
    .replace(h1[0], "")
    .replace(/\]\(([^)\s]+)\)/g, (_, t) => `](${rewriteLink(t)})`);
  const prefix = file.match(/^(\d+)-/);
  const order = prefix ? Number(prefix[1]) : 0;
  const title = JSON.stringify(h1[1].trim());
  return `---\ntitle: ${title}\nsidebar:\n  order: ${order}\n---\n\n${body}`;
}

/** The pages a sync writes: output file name -> content. */
export function expectedPages(dir = manualDir) {
  const pages = new Map();
  for (const file of readdirSync(dir).filter((f) => f.endsWith(".md"))) {
    const name = file === "README.md" ? "index.md" : file.toLowerCase();
    pages.set(name, toPage(file, readFileSync(join(dir, file), "utf8")));
  }
  return pages;
}

/**
 * Compares the synced pages with docs/manual. Returns one line per missing,
 * extra or stale page; an empty list means the copy is current.
 */
export function syncProblems(src = manualDir, out = outDir) {
  const want = expectedPages(src);
  const have = existsSync(out)
    ? readdirSync(out).filter((f) => f.endsWith(".md"))
    : [];
  const problems = [];
  for (const [name, page] of want) {
    if (!have.includes(name)) problems.push(`missing: ${name}`);
    else if (readFileSync(join(out, name), "utf8") !== page)
      problems.push(`stale: ${name}`);
  }
  for (const name of have) {
    if (!want.has(name)) problems.push(`extra: ${name}`);
  }
  return problems;
}

function sync() {
  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });
  const pages = expectedPages();
  for (const [name, page] of pages) writeFileSync(join(outDir, name), page);
  console.log(`sync-manual: ${pages.size} pages from docs/manual`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) sync();

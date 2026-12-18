// Copies docs/manual into src/content/docs/manual for Starlight.
//
// docs/manual stays the only tracked copy; the output directory is gitignored
// and rebuilt on every dev and build run. The copy adds what Starlight
// needs and the manual does not carry:
// - frontmatter: the title from the page's first H1, and sidebar.order from
//   the NN- file prefix (README becomes the manual index, order 0);
// - links: ./NN-page.md#anchor becomes /manual/nn-page/#anchor, links that
//   leave docs/manual point at the file on GitHub, and other relative links
//   (images/...) stay as they are;
// - images: docs/manual/images/ is copied next to the pages.
// The site's own pages (the splash page, src/content/docs/index.mdx) live
// outside the output directory.
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, posix } from "node:path";
import { fileURLToPath } from "node:url";

export const BASE = "/manual";
const REPO_BLOB = "https://github.com/platevault/platevault/blob/main/docs";

const here = dirname(fileURLToPath(import.meta.url));
// MANUAL_DIR overrides the source folder, for a local check against another
// copy of the manual.
export const manualDir =
  process.env.MANUAL_DIR ?? join(here, "../../../docs/manual");
export const outDir = join(here, "../src/content/docs/manual");

/** The site slug for a manual file name: README.md is the index page. */
export function slugFor(file) {
  return file === "README.md" ? "" : file.replace(/\.md$/, "").toLowerCase();
}

function rewriteLink(target) {
  if (/^[a-z]+:|^#|^\//i.test(target)) return target;
  const [path, anchor] = target.split("#");
  const hash = anchor === undefined ? "" : `#${anchor}`;
  const normal = posix.normalize(posix.join("manual", path));
  if (!normal.startsWith("manual/")) {
    // Outside the manual (for example ../product/user-journeys.md).
    return `${REPO_BLOB}/${normal}${hash}`;
  }
  if (normal.endsWith(".md")) {
    const slug = slugFor(normal.slice("manual/".length));
    return `${BASE}/${slug ? `${slug}/` : ""}${hash}`;
  }
  // Inside the manual but not a page, such as images/02-setup.png.
  return target;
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
  if (!existsSync(dir)) {
    throw new Error(`${dir} does not exist: no manual to copy`);
  }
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

/** Rebuilds `out` from `src`: pages plus the images/ folder. */
export function sync(src = manualDir, out = outDir) {
  const pages = expectedPages(src);
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  for (const [name, page] of pages) writeFileSync(join(out, name), page);
  const images = join(src, "images");
  if (existsSync(images)) cpSync(images, join(out, "images"), { recursive: true });
  return pages.size;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  console.log(`sync-manual: ${sync()} pages from docs/manual`);
}

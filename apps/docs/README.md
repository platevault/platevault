# PlateVault docs site

The user manual as a website, built with [Astro Starlight](https://starlight.astro.build/).
It is published to GitHub Pages at <https://platevault.github.io/platevault/>.

The pages come from `docs/manual` at the repository root. That folder is the
only copy you edit. `scripts/sync-manual.mjs` copies it into
`src/content/docs/` (gitignored) before each dev or build run. The copy adds a
title from each page's first `#` heading, a sidebar position from the `01-`
to `12-` file prefix, and site URLs for the links.

## Run

From the repository root:

```sh
pnpm install
pnpm --filter @platevault/docs dev
```

The dev server copies the manual once at start. Restart it after you edit
`docs/manual`.

## Build

```sh
pnpm --filter @platevault/docs build
pnpm --filter @platevault/docs preview
```

The build fails on a broken internal link or heading anchor
(`starlight-links-validator`). It also fails when `src/content/docs/` does not
match `docs/manual` (a page missing, extra or stale), so a bare `astro build`
run without `pnpm sync` cannot ship old pages. Output goes to `dist/`.

`pnpm --filter @platevault/docs test` tests the copy step.

## Add a page

1. Add `docs/manual/NN-name.md`, where `NN` is its place in the sidebar.
2. Start it with one `# Title` line. Do not add frontmatter.
3. Link other pages as `./NN-name.md#heading`, as GitHub renders them.
4. Run the build and fix any link it reports.

## Deploy

`.github/workflows/docs.yml` builds on pull requests that touch `apps/docs` or
`docs/manual`, and deploys to GitHub Pages on pushes to `main`.

# PlateVault docs site

The PlateVault website, built with [Astro Starlight](https://starlight.astro.build/).
GitHub Pages serves it at <https://platevault.github.io/>.

The site has two parts:

- The home page, `src/content/docs/index.mdx`. Its styles are in
  `src/styles/`. Its scripts are in `src/components/`.
- The manual under `/manual/`. It comes from `docs/manual` at the repository
  root. That folder is the only copy you edit.

`scripts/sync-manual.mjs` copies `docs/manual` into `src/content/docs/manual/`
(gitignored) before each dev or build run. The copy step:

- Takes each page's title from its first `#` heading.
- Sets each page's sidebar position from its `NN-` file prefix.
- Makes `README.md` the manual's index page.
- Rewrites relative Markdown links between manual pages to site URLs, and links that leave the
  manual to the file on GitHub.
- Copies `docs/manual/images/`.

## Run

From the repository root:

```sh
pnpm install
pnpm --filter @platevault/docs dev
```

The dev server copies the manual once at start. After you edit
`docs/manual`, restart it.

## Build

```sh
pnpm --filter @platevault/docs build
pnpm --filter @platevault/docs preview
```

The build fails on a broken internal link or heading anchor
(`starlight-links-validator`). The package build copies the manual first. A
bare `astro build` fails when `src/content/docs/manual/` does not match the
manual source: a page missing, extra or stale. Then run `pnpm --filter @platevault/docs sync`. Output
goes to `dist/`.

To build from another copy of the manual, set `MANUAL_DIR` to its folder.

`pnpm --filter @platevault/docs test` tests the copy step.

## Add a manual page

1. Add `docs/manual/NN-name.md`, where `NN` is its place in the sidebar.
2. Start it with one `# Title` line. Do not add frontmatter.
3. Link other pages as `./NN-name.md#heading`, as GitHub renders them.
4. Put images in `docs/manual/images/` and link them as `images/name.png`.
5. Run the build and fix any link it reports.

## Publish

`.github/workflows/docs.yml` builds the site on pull requests that touch
these paths:

- `apps/docs/`
- `docs/manual/`
- `pnpm-lock.yaml`
- the workflow file

It also publishes on pushes to `main` that touch those paths, and on manual
runs from `main`. It pushes the built site to the `gh-pages` branch of
`platevault/platevault.github.io` with the `DOCS_DEPLOY_KEY` secret. GitHub
Pages serves that branch.

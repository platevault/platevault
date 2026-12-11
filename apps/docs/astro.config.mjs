import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import starlightLinksValidator from "starlight-links-validator";
import { syncProblems } from "./scripts/sync-manual.mjs";

// The build fails when src/content/docs does not match docs/manual, so a
// plain `astro build` cannot ship missing or stale pages. Run `pnpm sync`.
const syncCheck = {
  name: "sync-manual-check",
  hooks: {
    "astro:config:setup": ({ command }) => {
      if (command !== "build") return;
      const problems = syncProblems();
      if (problems.length > 0) {
        throw new Error(
          `src/content/docs is out of sync with docs/manual; run \`pnpm sync\`.\n${problems.join("\n")}`,
        );
      }
    },
  },
};

export default defineConfig({
  site: "https://platevault.github.io",
  base: "/platevault",
  integrations: [
    syncCheck,
    starlight({
      title: "PlateVault",
      // en-GB only for now. Add locales here when translations exist.
      locales: { root: { label: "English", lang: "en-GB" } },
      // The build fails on a broken internal link or anchor.
      plugins: [starlightLinksValidator()],
      // No sidebar config: Starlight lists every page, ordered by the
      // sidebar.order that sync-manual.mjs sets from the 01-12 file prefix.
    }),
  ],
});

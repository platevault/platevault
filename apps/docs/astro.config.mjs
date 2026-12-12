import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import starlightLinksValidator from "starlight-links-validator";
import { syncProblems } from "./scripts/sync-manual.mjs";

// The build fails when src/content/docs/manual does not match docs/manual,
// so a plain `astro build` cannot ship missing or stale pages. Run `pnpm sync`.
const syncCheck = {
  name: "sync-manual-check",
  hooks: {
    "astro:config:setup": ({ command }) => {
      if (command !== "build") return;
      const problems = syncProblems();
      if (problems.length > 0) {
        throw new Error(
          `src/content/docs/manual is out of sync with docs/manual; run \`pnpm sync\`.\n${problems.join("\n")}`,
        );
      }
    },
  },
};

// Published to the platevault/platevault.github.io repository, which Pages
// serves at the org root, so base is "/".
export default defineConfig({
  site: "https://platevault.github.io",
  base: "/",
  integrations: [
    syncCheck,
    starlight({
      title: "PlateVault",
      description:
        "PlateVault is a desktop app that catalogues astrophotography frames as sessions, collects them in projects and prepares them for PixInsight WBPP or Siril.",
      // en-GB only for now. Add locales here when translations exist.
      locales: { root: { label: "English", lang: "en-GB" } },
      // The build fails on a broken internal link or anchor.
      plugins: [starlightLinksValidator()],
      favicon: "/favicon.svg",
      customCss: [
        "@fontsource-variable/inter/index.css",
        "@fontsource-variable/space-grotesk/index.css",
        "./src/styles/foundation.css",
        "./src/styles/theme.css",
        "./src/styles/landing.css",
      ],
      head: [
        // Sets data-scrolled once the page leaves the top, so the glass
        // header's bottom border can intensify.
        {
          tag: "script",
          content:
            "const s=()=>document.documentElement.toggleAttribute('data-scrolled',window.scrollY>4);addEventListener('scroll',s,{passive:true});addEventListener('DOMContentLoaded',s);s();",
        },
        // The 16px favicon; Starlight's `favicon` option takes one file.
        {
          tag: "link",
          attrs: { rel: "icon", type: "image/svg+xml", sizes: "16x16", href: "/favicon-16.svg" },
        },
        {
          tag: "meta",
          attrs: { property: "og:image", content: "https://platevault.github.io/og-image.png" },
        },
        { tag: "meta", attrs: { property: "og:image:width", content: "1200" } },
        { tag: "meta", attrs: { property: "og:image:height", content: "630" } },
        { tag: "meta", attrs: { name: "twitter:card", content: "summary_large_image" } },
        {
          tag: "meta",
          attrs: { name: "twitter:image", content: "https://platevault.github.io/og-image.png" },
        },
      ],
      social: [
        { icon: "github", label: "GitHub", href: "https://github.com/platevault/platevault" },
      ],
      // The manual's pages, titled by their first heading and ordered by the
      // NN- file prefix that sync-manual.mjs turns into sidebar.order.
      sidebar: [{ label: "Manual", items: [{ autogenerate: { directory: "manual" } }] }],
    }),
  ],
});

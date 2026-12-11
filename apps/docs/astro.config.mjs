import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import starlightLinksValidator from "starlight-links-validator";

export default defineConfig({
  site: "https://platevault.github.io",
  base: "/platevault",
  integrations: [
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

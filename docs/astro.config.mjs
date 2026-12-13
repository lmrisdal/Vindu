// @ts-check
import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";

// https://astro.build/config
export default defineConfig({
  site: "https://lmrisdal.github.io",
  base: "/Vindu",
  // MDX in this Astro version doesn't pick up the GFM default, so tables
  // don't render without this.
  markdown: { gfm: true },
  integrations: [
    starlight({
      title: "Vindu",
      logo: { src: "./src/assets/icon.svg" },
      favicon: "/favicon.svg",
      customCss: ["./src/custom.css"],
      components: {
        Header: "./src/components/Header.astro",
      },
      social: [{ icon: "github", label: "GitHub", href: "https://github.com/lmrisdal/Vindu" }],
      sidebar: [
        {
          label: "Getting Started",
          items: [
            { label: "Introduction", slug: "getting-started/introduction" },
            { label: "Installation", slug: "getting-started/installation" },
            { label: "Your First Config", slug: "getting-started/first-config" },
          ],
        },
        {
          label: "Guides",
          items: [
            { label: "Splitting the Config", slug: "guides/splitting-config" },
            { label: "Setting Up WSL", slug: "guides/wsl" },
            { label: "Removing Preinstalled Apps", slug: "guides/debloat" },
            { label: "Installing Windows", slug: "guides/install-media" },
            { label: "Writing a Module", slug: "guides/modules" },
          ],
        },
        {
          label: "Reference",
          items: [
            { label: "Command Line", slug: "reference/cli" },
            { label: "Config File", slug: "reference/config-file" },
            { label: "Settings", collapsed: false, autogenerate: { directory: "reference/settings" } },
            { label: "Programs", collapsed: false, autogenerate: { directory: "reference/programs" } },
            { label: "Tweaks", slug: "reference/tweaks" },
            { label: "WSL", slug: "reference/wsl" },
            { label: "Install", slug: "reference/install" },
          ],
        },
      ],
    }),
  ],
});

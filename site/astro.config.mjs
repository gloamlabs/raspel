import { defineConfig } from "astro/config";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import { remarkDocHeader, rehypeRepoLinks } from "./src/lib/markdown.mjs";
import { rehypeRaspel } from "./src/lib/raspel-syntax.mjs";

// raspel.org is the primary destination. raspel.dev is reserved for developer tooling.
export default defineConfig({
  site: "https://raspel.org",
  trailingSlash: "ignore",
  devToolbar: { enabled: false },
  build: { format: "directory" },
  markdown: {
    syntaxHighlight: false,
    remarkPlugins: [remarkMath, remarkDocHeader],
    rehypePlugins: [[rehypeKatex, { strict: false, output: "html" }], rehypeRepoLinks, rehypeRaspel],
  },
  vite: {
    // The site reads examples, docs and the compiler guide from the repository at build time.
    server: { fs: { allow: [".."] } },
    // Never inline scripts, so the content security policy can stay at script-src 'self'.
    build: { assetsInlineLimit: 0 },
  },
});

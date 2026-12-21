// Markdown plugins for rendering the repository's docs on the site.
// The docs stay the source of truth: the site reads them from ../docs and ../compiler at build time.
import path from "node:path";
import { fileURLToPath } from "node:url";
import { visit } from "unist-util-visit";

const REPO = "https://github.com/gloamlabs/raspel";
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");

// Repository files that have a page on the site.
export const SITE_PAGES = {
  "docs/alpha.md": "/docs/alpha/",
  "docs/type-effects.md": "/docs/type-effects/",
  "docs/symbolic.md": "/docs/symbolic/",
  "docs/persistent.md": "/docs/persistent/",
  "docs/adaptive.md": "/docs/adaptive/",
  "docs/runtime.md": "/docs/runtime/",
  "docs/persistent-specialization.md": "/docs/persistent-specialization/",
  "docs/capabilities.md": "/docs/capabilities/",
  "docs/wasm.md": "/docs/wasm/",
  "docs/process-isolation.md": "/docs/process-isolation/",
  "docs/effects.md": "/docs/effects/",
  "docs/native.md": "/docs/native/",
  "docs/known-guards.md": "/docs/known-guards/",
  "docs/checker.md": "/docs/checker/",
  "compiler/README.md": "/docs/compiler/",
};

/** Drop the document's H1 and the "Design note NN ·" prefix; the page header shows both. */
export function remarkDocHeader() {
  return (tree) => {
    const i = tree.children.findIndex((n) => n.type === "heading" && n.depth === 1);
    if (i < 0) return;
    tree.children.splice(i, 1);
    const p = tree.children[i];
    if (p?.type !== "paragraph") return;
    const [first, second] = p.children;
    if (first?.type === "strong" && /^Design note \d+$/.test(first.children?.[0]?.value ?? "")) {
      p.children.shift();
      if (second?.type === "text") second.value = second.value.replace(/^\s*·\s*/, "");
    }
  };
}

/** Rewrite relative links: docs with a site page stay on the site, other files go to GitHub. */
export function rehypeRepoLinks() {
  return (tree, file) => {
    const source = file.path ? path.relative(ROOT, file.path) : "";
    const dir = path.posix.dirname(source.split(path.sep).join("/"));
    visit(tree, "element", (node) => {
      if (node.tagName !== "a" || typeof node.properties?.href !== "string") return;
      const href = node.properties.href;
      if (/^[a-z]+:/i.test(href) || href.startsWith("#") || href.startsWith("/")) {
        if (/^https?:/i.test(href)) node.properties.rel = ["noopener"];
        return;
      }
      const [target, hash = ""] = href.split("#");
      const resolved = path.posix.normalize(path.posix.join(dir, target));
      const frag = hash ? `#${hash}` : "";
      node.properties.href = SITE_PAGES[resolved]
        ? SITE_PAGES[resolved] + frag
        : `${REPO}/blob/main/${resolved}${frag}`;
    });
  };
}

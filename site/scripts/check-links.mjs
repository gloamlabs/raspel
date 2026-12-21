// Check every internal link and asset reference in the built site.
// Run after `npm run build`. Exits with status 1 if anything points at a missing file.
import { readFileSync, existsSync, readdirSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const dist = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../dist");
if (!existsSync(dist)) {
  console.error("No dist/ directory. Run `npm run build` first.");
  process.exit(1);
}

const pages = [];
const walk = (dir) => {
  for (const name of readdirSync(dir)) {
    const p = path.join(dir, name);
    if (statSync(p).isDirectory()) walk(p);
    else if (name.endsWith(".html")) pages.push(p);
  }
};
walk(dist);

const resolve = (from, ref) => {
  const clean = ref.split("#")[0].split("?")[0];
  if (!clean) return null;
  const abs = clean.startsWith("/") ? path.join(dist, clean) : path.resolve(path.dirname(from), clean);
  if (existsSync(abs) && statSync(abs).isFile()) return abs;
  if (existsSync(path.join(abs, "index.html"))) return path.join(abs, "index.html");
  return undefined;
};

let checked = 0;
const missing = [];
const ids = new Map();
const idsOf = (file) => {
  if (!ids.has(file)) ids.set(file, new Set([...readFileSync(file, "utf8").matchAll(/\sid="([^"]+)"/g)].map((m) => m[1])));
  return ids.get(file);
};

for (const page of pages) {
  const html = readFileSync(page, "utf8");
  for (const [, attr, ref] of html.matchAll(/\s(href|src)="([^"]+)"/g)) {
    if (/^(https?:|mailto:|data:)/.test(ref)) continue;
    checked++;
    const target = ref.startsWith("#") ? page : resolve(page, ref);
    if (target === null) continue;
    if (!target) { missing.push(`${path.relative(dist, page)}: ${attr}="${ref}"`); continue; }
    const hash = ref.split("#")[1];
    if (hash && target.endsWith(".html") && !idsOf(target).has(decodeURIComponent(hash))) {
      missing.push(`${path.relative(dist, page)}: ${attr}="${ref}" (no #${hash})`);
    }
  }
}

console.log(`${pages.length} pages, ${checked} internal references checked.`);
if (missing.length) {
  console.error(`${missing.length} broken:\n  ${missing.join("\n  ")}`);
  process.exit(1);
}
console.log("No broken internal links.");

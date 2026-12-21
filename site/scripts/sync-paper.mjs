// Copy the whitepaper PDF into the site and record its metadata.
// Usage: node scripts/sync-paper.mjs [path/to/raspel.pdf]   (default: ../paper/whitepaper/raspel.pdf)
// Requires poppler (pdfinfo, pdftoppm). Commit public/paper/* and src/data/paper.json afterwards.
import { execFileSync } from "node:child_process";
import { copyFileSync, readFileSync, statSync, writeFileSync, renameSync } from "node:fs";
import { createHash } from "node:crypto";
import path from "node:path";

const site = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const src = path.resolve(process.argv[2] ?? path.join(site, "../paper/whitepaper/raspel.pdf"));
const pdf = path.join(site, "public/paper/raspel-whitepaper.pdf");
copyFileSync(src, pdf);

const info = Object.fromEntries(
  execFileSync("pdfinfo", [pdf], { encoding: "utf8" })
    .split("\n").filter(Boolean)
    .map((l) => [l.slice(0, l.indexOf(":")).trim(), l.slice(l.indexOf(":") + 1).trim()]),
);
execFileSync("pdftoppm", ["-png", "-r", "110", "-f", "1", "-l", "1", "-singlefile", pdf, path.join(site, "public/paper/cover")]);

const bytes = statSync(pdf).size;
const data = {
  file: "/paper/raspel-whitepaper.pdf",
  cover: "/paper/cover.png",
  title: info.Title,
  subject: info.Subject,
  author: info.Author,
  pages: Number(info.Pages),
  bytes,
  sha256: createHash("sha256").update(readFileSync(pdf)).digest("hex"),
};
writeFileSync(path.join(site, "src/data/paper.json"), JSON.stringify(data, null, 2) + "\n");
console.log(`${data.title} · ${data.pages} pages · ${(bytes / 1024).toFixed(0)} KB`);

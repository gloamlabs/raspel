# raspel.org

The Raspel website: a homepage, the docs and the whitepaper. Static, built with Astro.

raspel.org is the primary destination. raspel.dev is reserved for developer tooling and redirects to raspel.org for now.

## Run it

```sh
npm --prefix site install
npm --prefix site run dev
```

Then open http://localhost:4321.

## Build and check

```sh
npm --prefix site run build
npm --prefix site run check:links
```

`build` writes `site/dist/`. `check:links` reads every built page and fails on any internal link or asset that points nowhere.

## Deploys

The Vercel project is connected to this repository. A merge to `main` deploys raspel.org; a push to a `design/*` branch gets a preview link on its pull request. Other branches never build.

A build also runs only when the push touched `site/`, `docs/`, `examples/` or `compiler/README.md`, so compiler-only commits skip it. The project builds from `site/` with `npm ci` and `npm run build`, and `vercel.json` here sets the headers.

## Where the content comes from

The site renders the repository; it does not copy it.

- Docs are read from `docs/*.md` and `compiler/README.md` at build time. Add a page by listing it in `src/lib/docs.ts` and `src/lib/markdown.mjs`.
- The homepage examples are read from `examples/capabilities/`.
- The recorded run on the homepage (`src/lib/recorded.ts`) is output from `raspelc` on that example with synthetic inputs. Re-record it if the compiler's output changes. The commands are in the quickstart on the homepage.
- The whitepaper is copied from `paper/whitepaper/raspel.pdf` by `node site/scripts/sync-paper.mjs`, which also renders the cover and records pages, size and SHA-256 in `src/data/paper.json`.

## Design rules

IBM Plex Sans only, no monospace. Neutral surfaces. Blue means permitted and vermilion means denied; neither is decoration. Raspel code is coloured by token (violet keywords, teal types, amber numbers, green strings) from `src/lib/raspel-syntax.mjs`, which the homepage and the docs share; docs fences are coloured only when they hold Raspel. Light and dark follow the system until a visitor picks one with the toggle. All motion respects reduced-motion settings, and every page reads without JavaScript.

## Security

`vercel.json` sets a content security policy with `script-src 'self'`. Keep scripts in files: Astro is configured never to inline them, and the theme bootstrap lives in `public/theme.js`.

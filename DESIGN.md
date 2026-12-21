# Raspel design system

Identity and editorial design by Duke · [Gloam Labs](https://github.com/gloamlabs)

How the Raspel identity is built, why it looks the way it does, and how to change it. Every asset is generated from the Python sources in `brand/src/` and `diagrams/src/`, using only the standard library. Nothing is drawn by hand.

## The idea: the cut

*Raspel* is German for a rasp: a coarse file graded by how finely its teeth cut. Raspel the language grades information the same way. A view is a partition of the possible worlds, and learning makes the partition finer. One more cut is one more distinction an observer can draw.

The identity is that single idea, made literal.

- **The symbol** is three rows of stock, each cut finer than the one above: one cell, then two, then four. This is the refinement chain `B ⪯ H₁ ⪯ H₂` from the paper's occupancy example.
- **The bottom row is real data.** Its four widths are the world masses `10 : 6 : 6 : 10` from `examples/noisy.rsp` (transcripts yes/yes, yes/no, no/yes, no/no out of 32). The left cell is vermilion because it is the witness: the transcript where the coalition's posterior lift reaches 9/5 and breaks its 3/2 ceiling.
- **The wordmark is cut too.** Letters are drawn as a monoline stencil, and a few joints carry a kerf, a narrow cut, where the stroke would otherwise close.

No padlocks, shields, keys, circuit traces, gradients or hexagons. Privacy here is a measurement, not a vault.

## Three directions, one chosen

All three are drawn in [`brand/explorations/directions.svg`](brand/explorations/directions.svg).

| | Direction | Idea | Verdict |
|---|---|---|---|
| I | **The Cut** | Stock cut into finer cells; partition refinement as the mark | **Chosen.** It is the mathematics itself, it scales from favicon to banner, and it doubles as the diagram language. |
| II | The Class | Equivalence-class brackets `[ω]` as the mark | Rejected. Elegant to mathematicians, opaque to everyone else, and close to existing math-notation logos. |
| III | The Field | A grid of rasp teeth | Rejected. Reads as texture or a QR fragment, and loses the "finer means more known" story. |

## Symbol construction

Source: `brand/src/marks.py`. Drawing: [`brand/construction.svg`](brand/construction.svg).

| Parameter | Value | Note |
|---|---|---|
| Unit square | 120 | the symbol is 120 × 120 |
| Row height | 32 | three rows |
| Row gap | 12 | |
| Cell gap (kerf) | 12 | equals row gap, so every cut reads the same |
| Row 3 masses | 10, 6, 6, 10 | from `noisy.rsp`; widths are proportional |
| Witness | left cell of row 3 | vermilion in color versions, ink in one-color versions |

Rules:

- Clear space on every side is one row height (32 units at 120).
- Minimum size: 16 px for the symbol. Below 24 px use `favicon.svg`, which cuts the last row into equal quarters so the kerfs survive rasterization.
- In the horizontal lockup the symbol's height equals the wordmark's ascender-to-baseline (94 units at x-height 64), top aligned to the ascender, bottom on the baseline, with a 40-unit gap.
- Never recolor the witness cell blue, rotate the mark, or reorder the rows. Finer is always lower.

## Wordmark

Custom lettering, not a typeface. Lowercase `raspel`, monoline stroke.

| Parameter | Value |
|---|---|
| x-height | 64 |
| Stroke | 14 |
| Kerf | 6 |
| Tracking | 15 |
| Ascender / descender | −30 / 94 |
| Bowls | rounded rectangles, radius 18 |

Partial kerfs: the `r` arm is detached from its stem, `a` is cut at the top joint, `p` at the bottom joint, `e` at the crossbar. `s` and `l` are uncut, so the word still reads at a glance. An earlier version cut the `a` stem off entirely; it read as "oı" and was dropped.

Letter paths live in `LETTERS` in `brand/src/marks.py`. Edit a path there and rebuild; every lockup, the banner and the social card update together.

## Color

Source: `brand/src/tokens.py`. Swatches: [`brand/palette.svg`](brand/palette.svg).

The palette borrows from a machine shop. Layout blue is the dye machinists brush onto metal before scribing it, so the marked lines show. In Raspel it marks what an observer is **permitted** to see. Vermilion is reserved for a **witness**: the world where a policy fails.

| Token | Light | Dark | Use |
|---|---|---|---|
| Ink | `#121418` | `#F4F2EC` (Paper) | text, cells, rules |
| Graphite | `#23272E` | | secondary ink |
| Steel | `#666E7A` | `#98A0AB` | labels, captions, proposed elements |
| Ash | `#C9CCD1` | | hairlines |
| Paper | `#F4F2EC` | | warm background |
| Night | | `#0D0F12` | dark background |
| Mute | `#E6E3DB` | `#1C2026` | the unshaded part of a cell |
| Layout blue | `#2E4BE0` | `#7D8DFF` | permitted view, accent, probability share |
| Blue tint | `#DDE2FB` | `#1E2550` | permitted regions |
| Witness vermilion | `#E8462B` | `#FF6B4F` | witness cells and outlines |
| Witness text | `#C4381F` | `#FF6B4F` | small witness labels and values |

Rules:

1. Vermilion appears **once per figure** and only on a failing world, cell or value. It is never decorative. If nothing fails, nothing is vermilion.
2. Blue means permitted, or probability mass. Never use it for "secret".
3. No gradients. Shading is a flat share of a cell (blue width = posterior probability).
4. Dark mode swaps ink and paper and lifts blue and vermilion for contrast. It is not an inversion.
5. Text meets WCAG 2.x contrast: 4.5:1 for labels and body, 3:1 for marks and outlines. Small vermilion text uses Witness text, not the mark color. `python3 brand/src/contrast.py` checks every pairing in both modes and fails the build if one drops below its ratio.

## Typography

Specimen: [`brand/typography.svg`](brand/typography.svg).

| Role | Face | Why |
|---|---|---|
| Text and mathematics | **Concrete Roman** with **AMS Euler** | The pairing Knuth and Zapf made for *Concrete Mathematics*: upright, calligraphic math that sits with a sturdy text face. It marks Raspel as a mathematical project without the default Computer Modern look. |
| Headings, labels, values, code | **IBM Plex Sans** | Engineered, neutral, open-licensed, wide weight range. |

**No monospace anywhere.** Code samples, model files, checker output and numeric values are set in Plex Sans. In long-form documents, code is set proportionally in the literate-programming tradition and model tables are typeset as tables, not aligned text. The one exception we cannot control is GitHub's renderer: fenced code blocks in `README.md` display in the reader's monospace font.

SVG assets do not embed fonts. Where Plex or Concrete is not installed, text falls back to Helvetica Neue, Helvetica or Arial (sans) and Iowan Old Style or Georgia (serif). Layouts are checked with the fallbacks, since that is what most GitHub readers see. The symbol, wordmark and lockups are paths and never fall back.

On the web, IBM Plex Sans is self-hosted and carries interface and body text. Concrete and Euler stay with the paper and the mathematical figures.

## Diagram language

Specimen: [`brand/diagram-language-light.svg`](brand/diagram-language-light.svg) and the dark version.

| Element | Drawn as | Meaning |
|---|---|---|
| World | dot | one possible world |
| Actual world | blue dot | the world that happened |
| Cell | worlds joined by a solid bar | worlds an observer cannot tell apart |
| Kerf | gap in a bar | a new distinction |
| Permitted | blue tint | inside the allowed view |
| Witness | vermilion outline | where a policy fails (once per figure) |
| Probability | width, blue share | mass of a transcript, posterior of a value |
| Status | solid / dashed / dotted | implemented / proposed / open |

The status convention is load-bearing. In the architecture diagram, what ships is solid and what remains open, and so is not claimed, is dotted. In long-form documents, results carry status labels such as *Established*, *Proved*, *Tested*, *Implemented*, *Proposed*, *Conjecture* and *Open*. Readers should always be able to tell what exists from what is planned.

Every number in every diagram is taken from real checker output for the example files. The architecture diagram follows [`compiler/README.md`](compiler/README.md) and the design notes in [`docs/`](docs). If an example or a component changes, update the source and rebuild.

## Light and dark on GitHub

Each README image has a light and a dark SVG, switched with `<picture>` and `prefers-color-scheme`:

```html
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="diagrams/replay-dark.svg">
  <img alt="…" src="diagrams/replay-light.svg">
</picture>
```

SVGs carry their own background, so they also read correctly when opened directly.

## Files

| Path | What |
|---|---|
| `brand/logo/raspel-symbol-{light,dark}.svg` | symbol, color |
| `brand/logo/raspel-symbol-mono-{light,dark}.svg` | symbol, one color |
| `brand/logo/raspel-wordmark-{light,dark}.svg` | wordmark |
| `brand/logo/raspel-lockup-{light,dark}.svg` | horizontal lockup |
| `brand/logo/raspel-lockup-stacked-{light,dark}.svg` | stacked lockup |
| `brand/logo/raspel-tile.svg`, `favicon.svg` | app tile, favicon |
| `brand/construction.svg`, `palette.svg`, `typography.svg` | specification boards |
| `brand/diagram-language-{light,dark}.svg` | diagram grammar |
| `brand/explorations/directions.svg` | the three directions |
| `assets/banner-{light,dark}.svg` | repository banner, 1600 × 560 |
| `assets/social-preview.{svg,png}` | social card, 1280 × 640 |
| `brand/social/x-avatar-{dark,light}.{svg,png}` | X profile picture, 400 × 400; the symbol sits inside the circle crop |
| `brand/social/x-header-{dark,light}.{svg,png}` | X header, 1500 × 500; text stays clear of the avatar at lower left |
| `diagrams/*-{light,dark}.svg` | replay, release, lattice, composition, architecture |
| `brand/src/tokens.py`, `marks.py` | color, type and geometry |
| `brand/src/build_brand.py`, `diagrams/src/build_diagrams.py` | generators |
| `brand/src/contrast.py` | contrast check |

## Rebuilding

Requirements: Python 3.9+ (standard library only). The PNG social card also needs Google Chrome or Chromium.

```sh
make -C brand          # contrast check, logos, boards, banners, diagrams
make -C brand check    # contrast check only
make -C brand png      # social card and X images (install IBM Plex Sans first)
```

Change geometry in `brand/src/marks.py`, color and fonts in `brand/src/tokens.py`, and diagram content in `diagrams/src/build_diagrams.py`. Upload `assets/social-preview.png` as the repository's social preview in GitHub settings.

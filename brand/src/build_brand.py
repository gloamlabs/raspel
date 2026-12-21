"""Generate every Raspel brand asset. Run from the package root:

    python3 brand/src/build_brand.py
"""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).parent))
from tokens import *  # noqa: E402,F401
from marks import (symbol, symbol_cells, wordmark, wordmark_width, svg, UNIT,  # noqa: E402
                   WM_TOP, WM_BOTTOM, MASSES)

ROOT = Path(__file__).resolve().parents[2]
LOGO = ROOT / "brand/logo"
ASSETS = ROOT / "assets"


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    print("wrote", path.relative_to(ROOT))


def text(x, y, s, size, fill, family=SANS, weight=400, anchor="start", spacing=0, extra=""):
    ls = f' letter-spacing="{spacing}"' if spacing else ""
    return (f'<text x="{x}" y="{y}" font-family="{family}" font-size="{size}" font-weight="{weight}" '
            f'fill="{fill}" text-anchor="{anchor}"{ls}{extra}>{s}</text>')


# ---------------------------------------------------------------- logo files
def logos():
    for mode, t in (("light", LIGHT), ("dark", DARK)):
        write(LOGO / f"raspel-symbol-{mode}.svg",
              svg(UNIT, UNIT, symbol(0, 0, UNIT, t["ink"], t["witness"]),
                  "Raspel symbol", "Three rows of stock cut progressively finer; one witness cell."))
        write(LOGO / f"raspel-symbol-mono-{mode}.svg",
              svg(UNIT, UNIT, symbol(0, 0, UNIT, t["ink"]), "Raspel symbol, one color"))
        ww = wordmark_width()
        h = WM_BOTTOM - WM_TOP
        write(LOGO / f"raspel-wordmark-{mode}.svg",
              svg(ww, h, wordmark(0, -WM_TOP, 64, t["ink"]), "Raspel wordmark"))
        # Horizontal lockup: symbol height = ascender-to-baseline of the wordmark.
        xh = 64
        sym = xh + 30                     # 94: ascender top to baseline
        gap = 40
        W = sym + gap + ww
        H = WM_BOTTOM - WM_TOP
        body = symbol(0, 0, sym, t["ink"], t["witness"]) + wordmark(sym + gap, 30, xh, t["ink"])
        write(LOGO / f"raspel-lockup-{mode}.svg", svg(W, H, body, "Raspel"))
        # Stacked lockup.
        W2 = max(ww, 160)
        body = symbol((W2 - 160) / 2, 0, 160, t["ink"], t["witness"]) + wordmark((W2 - ww) / 2, 230, 64, t["ink"])
        write(LOGO / f"raspel-lockup-stacked-{mode}.svg", svg(W2, 230 + 94, body, "Raspel"))
    # App tile and favicon.
    tile = (f'<rect width="512" height="512" rx="96" fill="{GRAPHITE}"/>'
            + symbol(136, 136, 240, "#ECEAE4", WITNESS_DARK_MODE))
    write(LOGO / "raspel-tile.svg", svg(512, 512, tile, "Raspel app tile"))
    # Favicon: at 16 px the row-3 masses collapse, so use equal quarters.
    fav = [f'<rect width="64" height="64" rx="12" fill="{GRAPHITE}"/>',
           f'<rect x="12" y="12" width="40" height="10" fill="#ECEAE4"/>',
           f'<rect x="12" y="27" width="18" height="10" fill="#ECEAE4"/>',
           f'<rect x="34" y="27" width="18" height="10" fill="#ECEAE4"/>',
           f'<rect x="12" y="42" width="8" height="10" fill="{WITNESS_DARK_MODE}"/>',
           f'<rect x="22" y="42" width="8" height="10" fill="#ECEAE4"/>',
           f'<rect x="34" y="42" width="8" height="10" fill="#ECEAE4"/>',
           f'<rect x="44" y="42" width="8" height="10" fill="#ECEAE4"/>']
    write(LOGO / "favicon.svg", svg(64, 64, "".join(fav), "Raspel favicon"))


# ---------------------------------------------------------------- banner
def chain(x0, y0, width, t, labels=True, row_h=40, gap=36):
    """Data-true refinement chain for examples/noisy.rsp.

    Bar width = transcript mass. Blue share = posterior probability of home.
    """
    rows = [
        [(32, 16, "50%")],
        [(16, 12, "75%"), (16, 4, "25%")],
        [(10, 9, "90%"), (6, 3, "50%"), (6, 3, "50%"), (10, 1, "10%")],
    ]
    names = ["B", "H\u2081 = B \u2228 first", "H\u2082 = H\u2081 \u2228 second"]
    counts = ["m = 1", "m = 2", "m = 4"]
    k = 10
    out = []
    for r, row in enumerate(rows):
        y = y0 + r * (row_h + gap)
        n = len(row)
        unit = (width - k * (n - 1)) / 32
        x = x0
        for i, (mass, home, pct) in enumerate(row):
            w = mass * unit
            frac = home / mass
            out.append(f'<rect x="{x:.1f}" y="{y}" width="{w:.1f}" height="{row_h}" fill="{t["mute"]}"/>')
            out.append(f'<rect x="{x:.1f}" y="{y}" width="{w * frac:.1f}" height="{row_h}" fill="{t["blue"]}"/>')
            if r == 2 and i == 0:
                out.append(f'<rect x="{x - 4:.1f}" y="{y - 4}" width="{w + 8:.1f}" height="{row_h + 8}" '
                           f'fill="none" stroke="{t["witness"]}" stroke-width="3"/>')
            out.append(text(f"{x:.1f}", y + row_h + 17, pct, 13, t["ink2"], MONO, 500))
            x += w + k
        if labels:
            out.append(text(x0 + width + 28, y + row_h / 2 - 2, names[r], 19, t["ink"], MATH, 400,
                            extra=' font-style="italic"'))
            out.append(text(x0 + width + 28, y + row_h / 2 + 20, counts[r], 14, t["ink2"], MONO))
    return "".join(out)


def banner():
    W, H = 1600, 560
    for mode, t in (("light", LIGHT), ("dark", DARK)):
        b = [f'<rect width="{W}" height="{H}" fill="{t["bg"]}"/>']
        b.append(text(96, 92, "RASPEL \u00b7 RESEARCH PREVIEW", 15, t["ink2"], MONO, 500, spacing=3))
        # Symbol spans ascender top to baseline of the wordmark.
        xh, top = 80, 138
        sym = xh * 94 / 64
        b.append(symbol(96, top, sym, t["ink"], t["witness"]))
        b.append(wordmark(96 + sym + xh * 0.6, top + xh * 30 / 64, xh, t["ink"]))
        b.append(text(96, 352, "A privacy-native programming language", 36, t["ink"], SANS, 500))
        b.append(text(96, 398, "for humans and AI agents.", 36, t["ink"], SANS, 500))
        b.append(text(96, 470, "Disclosure is a resource. Every release is checked against", 18, t["ink2"], SANS))
        b.append(text(96, 498, "what each observer, and each coalition, could already infer.", 18, t["ink2"], SANS))
        b.append(f'<line x1="830" y1="70" x2="830" y2="{H - 70}" stroke="{t["rule"]}" stroke-width="1"/>')
        b.append(text(890, 108, "ONE PROTECTED FACT, TWO READINGS", 13, t["ink2"], MONO, 500, spacing=2))
        b.append(chain(890, 140, 420, t))
        b.append(text(890, 452, "bar width = probability of the transcript", 13, t["ink2"], MONO))
        b.append(text(890, 474, "blue share = Pr(home | transcript)", 13, t["ink2"], MONO))
        b.append(f'<rect x="890" y="492" width="14" height="14" fill="none" stroke="{t["witness"]}" stroke-width="3"/>')
        b.append(text(914, 504, "witness: lift 9/5 exceeds max_lift home 3/2", 13, t["witness_text"], MONO, 500))
        write(ASSETS / f"banner-{mode}.svg",
              svg(W, H, "".join(b), "Raspel: a privacy-native programming language for humans and AI agents",
                  "Wordmark and a refinement chain for two sensor readings."))
    # Social preview, 1280 x 640, dark.
    t = DARK
    s = [f'<rect width="1280" height="640" fill="{t["bg"]}"/>',
         symbol(160, 214, 140, t["ink"], t["witness"]),
         wordmark(160 + 140 + 52, 214 + 13, 82, t["ink"]),
         text(160, 470, "A privacy-native programming language for humans and AI agents.", 30, t["ink"], SANS, 500),
         text(160, 520, "github.com/gloamlabs/raspel  \u00b7  raspel.org", 20, t["ink2"], MONO)]
    write(ASSETS / "social-preview.svg", svg(1280, 640, "".join(s), "Raspel"))


# ---------------------------------------------------------------- boards
def construction():
    W, H = 1400, 760
    t = LIGHT
    b = [f'<rect width="{W}" height="{H}" fill="{t["bg"]}"/>',
         text(80, 90, "SYMBOL CONSTRUCTION", 14, t["ink2"], MONO, 500, spacing=3),
         text(80, 130, "The cut: a refinement chain on a 120-unit square", 30, t["ink"], SANS, 500)]
    s, x0, y0 = 3.6, 80, 190
    # grid
    for i in range(0, 121, 12):
        b.append(f'<line x1="{x0 + i * s}" y1="{y0}" x2="{x0 + i * s}" y2="{y0 + 120 * s}" stroke="{t["rule"]}" stroke-width="0.6"/>')
        b.append(f'<line x1="{x0}" y1="{y0 + i * s}" x2="{x0 + 120 * s}" y2="{y0 + i * s}" stroke="{t["rule"]}" stroke-width="0.6"/>')
    b.append(symbol(x0, y0, 120 * s, t["ink"], t["witness"]))
    for cx, cy, w, h, role in symbol_cells():
        if cy > 80:
            b.append(text(x0 + (cx + w / 2) * s, y0 + (cy + h) * s + 28, f"{w:.2f}", 13, t["ink2"], MONO, anchor="middle"))
    notes = [
        ("Rows", "32 units of stock, 12-unit gaps. Three rows, three histories."),
        ("Kerf", "Every cut is 12 units wide, the same in both directions."),
        ("Row 1", "Baseline B. One cell: nothing distinguished. m = 1."),
        ("Row 2", "H\u2081 = B \u2228 first. Two cells of equal mass. m = 2."),
        ("Row 3", "H\u2082 = H\u2081 \u2228 second. Widths follow the masses"),
        ("", "10 : 6 : 6 : 10 of the four transcripts in noisy.rsp."),
        ("Witness", "The 10/32 cell where Pr(home) = 9/10 and lift = 9/5,"),
        ("", "over the declared limit of 3/2. Vermilion marks it."),
        ("Mono", "The witness may take the ink color. Geometry never changes."),
        ("Minimum", "16 px uses the favicon cut: equal quarters, same rows."),
    ]
    y = 220
    for k, v in notes:
        if k:
            b.append(text(640, y, k.upper(), 13, t["blue"], MONO, 600, spacing=2))
        b.append(text(760, y, v, 17, t["ink"], SANS))
        y += 40
    write(ROOT / "brand/construction.svg", svg(W, H, "".join(b), "Raspel symbol construction"))


def palette():
    W, H = 1400, 820
    t = LIGHT
    b = [f'<rect width="{W}" height="{H}" fill="{t["bg"]}"/>',
         text(80, 90, "COLOR", 14, t["ink2"], MONO, 500, spacing=3),
         text(80, 130, "Graphite hides. Layout blue permits. Vermilion witnesses.", 30, t["ink"], SANS, 500)]
    rows = [
        [("Ink", INK, "text, marks"), ("Graphite", GRAPHITE, "dark surface"), ("Iron", IRON, "dark rules"),
         ("Steel", STEEL, "secondary text"), ("Ash", ASH, "light rules"), ("Paper", PAPER, "light surface"),
         ("Night", NIGHT, "dark page")],
        [("Layout blue", BLUE, "permitted view"), ("Blue, dark mode", BLUE_DARK_MODE, "on Night"),
         ("Blue tint", BLUE_TINT, "allowed region"), ("Blue tint, dark", BLUE_TINT_DARK, "on Night"),
         ("Witness", WITNESS, "violations only"), ("Witness text", WITNESS_TEXT, "small text on Paper"),
         ("Witness, dark", WITNESS_DARK_MODE, "on Night")],
    ]
    y = 190
    for row in rows:
        x = 80
        for name, hexv, use in row:
            b.append(f'<rect x="{x}" y="{y}" width="160" height="160" fill="{hexv}" stroke="{ASH}" stroke-width="1"/>')
            b.append(text(x, y + 188, name, 16, t["ink"], SANS, 600))
            b.append(text(x, y + 210, hexv, 14, t["ink2"], MONO))
            b.append(text(x, y + 230, use, 14, t["ink2"], SANS))
            x += 180
        y += 290
    b.append(text(80, 770, "Rules: no gradients. Blue never decorates; it always means \u201cpermitted to be seen\u201d. "
                  "Vermilion appears once per figure at most. Every pairing is checked by brand/src/contrast.py.", 16, t["ink"], SANS))
    write(ROOT / "brand/palette.svg", svg(W, H, "".join(b), "Raspel color palette"))


def typography():
    W, H = 1400, 900
    t = LIGHT
    b = [f'<rect width="{W}" height="{H}" fill="{t["bg"]}"/>',
         text(80, 90, "TYPOGRAPHY", 14, t["ink2"], MONO, 500, spacing=3),
         wordmark(80, 150, 64, t["ink"]),
         text(620, 196, "Custom stencil wordmark. Drawn, not typeset.", 18, t["ink2"], SANS)]
    specs = [
        ("TEXT AND MATHEMATICS", "Concrete Roman + AMS Euler", SERIF,
         "A view is a function on worlds. Worlds with equal images are indistinguishable.", 26,
         "Knuth\u2019s Concrete with Zapf\u2019s Euler, the pairing of Concrete Mathematics. Whitepaper body and all formulas."),
        ("INTERFACE AND LABELS", "IBM Plex Sans", SANS,
         "Persistent disclosure \u00b7 Observer composition \u00b7 Posterior lift", 26,
         "Headings, diagram labels, captions. 400 and 500 weights; 600 for small caps labels."),
        ("CODE, VALUES AND LABELS", "IBM Plex Sans, no monospace", SANS,
         "coalition linked meter display budget 2", 24,
         "Code is set proportionally, as in literate programming: keywords 600, names 400. Tabular figures for numbers."),
    ]
    y = 300
    for label, name, fam, sample, size, note in specs:
        b.append(text(80, y, label, 13, t["blue"], MONO, 600, spacing=2))
        b.append(text(80, y + 34, name, 20, t["ink"], SANS, 600))
        b.append(text(80, y + 34 + size + 22, sample, size, t["ink"], fam))
        b.append(text(80, y + 34 + size + 58, note, 15, t["ink2"], SANS))
        y += 190
    write(ROOT / "brand/typography.svg", svg(W, H, "".join(b), "Raspel typography"))


def explorations():
    """Three directions considered before choosing The Cut."""
    W, H = 1500, 760
    t = LIGHT
    b = [f'<rect width="{W}" height="{H}" fill="{t["bg"]}"/>',
         text(80, 90, "EXPLORATION", 14, t["ink2"], MONO, 500, spacing=3),
         text(80, 130, "Three directions. One chosen.", 30, t["ink"], SANS, 500)]
    cols = [80, 560, 1040]
    # I. The Cut
    x = cols[0]
    b.append(f'<rect x="{x}" y="180" width="380" height="300" fill="{WHITE}" stroke="{t["blue"]}" stroke-width="3"/>')
    b.append(symbol(x + 130, 250, 120, t["ink"], t["witness"]))
    # II. The Class
    x = cols[1]
    b.append(f'<rect x="{x}" y="180" width="380" height="300" fill="{WHITE}" stroke="{ASH}"/>')
    sx, sy = x + 130, 250
    b.append(f'<path d="M{sx + 34} {sy} H{sx} V{sy + 120} H{sx + 34}" fill="none" stroke="{t["ink"]}" stroke-width="18"/>')
    b.append(f'<path d="M{sx + 86} {sy} H{sx + 120} V{sy + 120} H{sx + 86}" fill="none" stroke="{t["ink"]}" stroke-width="18"/>')
    b.append(f'<circle cx="{sx + 60}" cy="{sy + 60}" r="15" fill="{t["blue"]}"/>')
    # III. The Field
    x = cols[2]
    b.append(f'<rect x="{x}" y="180" width="380" height="300" fill="{WHITE}" stroke="{ASH}"/>')
    fx, fy = x + 130, 250
    for i in range(4):
        for j in range(4):
            cx = fx + 15 + j * 30 + (15 if i % 2 else 0) * 0
            cy = fy + 15 + i * 30
            if (i, j) == (2, 1):
                b.append(f'<path d="M{cx - 10} {cy + 9} L{cx + 10} {cy + 9} L{cx - 10} {cy - 11} Z" fill="{t["witness"]}"/>')
            else:
                b.append(f'<path d="M{cx - 10} {cy + 9} L{cx + 10} {cy + 9} L{cx - 10} {cy - 11} Z" fill="{t["ink"]}"/>')
    b.append(f'<rect x="{fx + 2}" y="{fy + 2}" width="56" height="116" fill="none" stroke="{t["blue"]}" stroke-width="3"/>')
    texts = [
        ("I \u00b7 THE CUT  (chosen)", ["A rasp is graded by its cut; a partition by its", "fineness. Three rows of stock cut finer: B, H\u2081, H\u2082.",
                                         "Widths are real masses from noisy.rsp. Industrial,", "data-true, and reads at 16 px."]),
        ("II \u00b7 THE CLASS", ["The equivalence class [\u03c9] as a mark. Pure notation,", "like Lean\u2019s \u2203\u2200. Rejected: brackets are the most",
                             "common developer-tool glyph, and it says nothing", "about budgets, history or probability."]),
        ("III \u00b7 THE FIELD", ["The face of a rasp: a field of punched teeth, each a", "possible world, with one cell enclosed. Rejected:",
                              "dot and tooth grids read as dice, Braille or texture,", "and lose the chain of refinement at small sizes."]),
    ]
    for (title, lines), x in zip(texts, cols):
        b.append(text(x, 530, title, 15, t["blue"] if "chosen" in title else t["ink"], MONO, 600, spacing=1))
        for k, line in enumerate(lines):
            b.append(text(x, 566 + 26 * k, line, 16, t["ink"], SANS))
    write(ROOT / "brand/explorations/directions.svg", svg(W, H, "".join(b), "Raspel identity explorations"))


def diagram_language():
    W, H = 1400, 980
    for mode, t in (("light", LIGHT), ("dark", DARK)):
        b = [f'<rect width="{W}" height="{H}" fill="{t["bg"]}"/>',
             text(80, 90, "DIAGRAM LANGUAGE", 14, t["ink2"], MONO, 500, spacing=3),
             text(80, 130, "Eight marks for drawing what an observer can know", 30, t["ink"], SANS, 500)]
        items = []
        # 1 world
        items.append(("World", "A possible case \u03c9 \u2208 \u03a9. Filled dot, 6 px radius.",
                      f'<circle cx="40" cy="40" r="7" fill="{t["ink"]}"/><circle cx="80" cy="40" r="7" fill="{t["ink"]}"/>'))
        items.append(("Actual world", "The world that obtains, when shown. Blue dot.",
                      f'<circle cx="40" cy="40" r="7" fill="{t["blue"]}"/><circle cx="80" cy="40" r="7" fill="{t["ink"]}"/>'))
        items.append(("Cell", "An equivalence class [\u03c9]_H. Its worlds are joined by a solid bar.",
                      f'<circle cx="30" cy="30" r="7" fill="{t["ink"]}"/><circle cx="60" cy="30" r="7" fill="{t["ink"]}"/>'
                      f'<circle cx="100" cy="30" r="7" fill="{t["ink"]}"/>'
                      f'<rect x="20" y="48" width="50" height="10" fill="{t["ink"]}"/><rect x="90" y="48" width="20" height="10" fill="{t["ink"]}"/>'))
        items.append(("Kerf", "A new distinction. A 12-unit gap where a cell was cut.",
                      f'<rect x="10" y="30" width="50" height="22" fill="{t["ink"]}"/><rect x="72" y="30" width="50" height="22" fill="{t["ink"]}"/>'
                      f'<line x1="66" y1="18" x2="66" y2="64" stroke="{t["blue"]}" stroke-width="2" stroke-dasharray="3 3"/>'))
        items.append(("Permitted", "Distinctions a policy allows. Blue tint behind cells.",
                      f'<rect x="10" y="20" width="112" height="42" fill="{t["tint"]}"/><rect x="18" y="30" width="44" height="22" fill="{t["ink"]}"/>'
                      f'<rect x="70" y="30" width="44" height="22" fill="{t["ink"]}"/>'))
        items.append(("Witness", "A world or cell proving a violation. Vermilion, once per figure.",
                      f'<rect x="10" y="30" width="50" height="22" fill="{t["ink"]}"/><rect x="72" y="30" width="50" height="22" fill="none" stroke="{t["witness"]}" stroke-width="3"/>'))
        items.append(("Probability", "Width is mass. Blue share is a posterior.",
                      f'<rect x="10" y="30" width="112" height="22" fill="{t["mute"]}"/><rect x="10" y="30" width="84" height="22" fill="{t["blue"]}"/>'))
        items.append(("Status", "Solid: implemented. Dashed: proposed. Dotted: open problem.",
                      f'<line x1="10" y1="24" x2="122" y2="24" stroke="{t["ink"]}" stroke-width="2"/>'
                      f'<line x1="10" y1="42" x2="122" y2="42" stroke="{t["ink"]}" stroke-width="2" stroke-dasharray="8 6"/>'
                      f'<line x1="10" y1="60" x2="122" y2="60" stroke="{t["ink"]}" stroke-width="2" stroke-dasharray="2 5"/>'))
        for k, (name, desc, art) in enumerate(items):
            col, row = k % 2, k // 2
            x, y = 80 + col * 640, 190 + row * 180
            b.append(f'<rect x="{x}" y="{y}" width="150" height="90" fill="{t["surface"]}" stroke="{t["rule"]}"/>')
            b.append(f'<g transform="translate({x + 9} {y + 4})">{art}</g>')
            b.append(text(x + 180, y + 34, name, 20, t["ink"], SANS, 600))
            b.append(text(x + 180, y + 64, desc, 16, t["ink2"], SANS))
        b.append(text(80, 930, "Order arrows point toward more information (up or right). "
                      "Math labels in Concrete italic; values and labels in Plex Sans.", 16, t["ink2"], SANS))
        write(ROOT / f"brand/diagram-language-{mode}.svg", svg(W, H, "".join(b), "Raspel diagram language"))


# ---------------------------------------------------------------- social profiles
def social():
    """X profile picture (400 x 400, shown as a circle) and header (1500 x 500)."""
    out = ROOT / "brand/social"
    for mode, t in (("dark", DARK), ("light", LIGHT)):
        ink = PAPER if mode == "dark" else INK
        # Avatar: the symbol inside the circle crop with room to breathe.
        size = 184
        body = f'<rect width="400" height="400" fill="{t["bg"]}"/>' + symbol((400 - size) / 2, (400 - size) / 2, size, ink, t["witness"])
        write(out / f"x-avatar-{mode}.svg", svg(400, 400, body, "Raspel"))
        # Header: the sentence on the left, the stock running off the right edge.
        # Desktop places the avatar over the lower left; mobile trims top and bottom.
        b = [f'<rect width="1500" height="500" fill="{t["bg"]}"/>']
        for i, line in enumerate(("A privacy-native", "programming language", "for humans and AI agents.")):
            b.append(text(120, 168 + 68 * i, line, 56, ink, SANS, 500))
        x0, x1, rh, gap = 980, 1500, 64, 24
        w = x1 - x0
        y = 104
        b.append(f'<rect x="{x0}" y="{y}" width="{w}" height="{rh}" fill="{ink}"/>')
        y += rh + gap
        half = (w - gap) / 2
        b.append(f'<rect x="{x0}" y="{y}" width="{half:.2f}" height="{rh}" fill="{ink}"/>')
        b.append(f'<rect x="{x0 + half + gap:.2f}" y="{y}" width="{half:.2f}" height="{rh}" fill="{ink}"/>')
        y += rh + gap
        unit = (w - 3 * gap) / 32
        x = x0
        for i, m in enumerate((10, 6, 6, 10)):
            fill = t["witness"] if i == 0 else ink
            b.append(f'<rect x="{x:.2f}" y="{y}" width="{m * unit:.2f}" height="{rh}" fill="{fill}"/>')
            x += m * unit + gap
        write(out / f"x-header-{mode}.svg", svg(1500, 500, "".join(b), "Raspel",
                                                  "A privacy-native programming language for humans and AI agents."))


if __name__ == "__main__":
    logos()
    banner()
    construction()
    palette()
    typography()
    explorations()
    diagram_language()
    social()

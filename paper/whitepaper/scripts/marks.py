"""Geometry of the Raspel symbol and wordmark.

THE CUT. A rasp is graded by its cut: coarse, bastard, second, smooth.
A partition is graded the same way: coarser or finer. The symbol is a
refinement chain drawn as three rows of stock, each cut finer than the one
above it.

  row 1  B        one cell        m = 1   (0 bits)
  row 2  H1       two cells       m = 2   (1 bit)
  row 3  H2       four cells      m = 4   (2 bits)

Cell widths in row 3 are the masses of the four transcripts in the paper's
occupancy example (examples/noisy.rsp): 10 : 6 : 6 : 10 out of 32. The left
cell, where confidence reaches 9/10 and the lift 9/5 exceeds the 3/2 limit,
is the witness and is drawn in vermilion.
"""

UNIT = 120          # symbol square
ROW = 32            # row height
VGAP = 12           # gap between rows
HGAP = 12           # kerf between cells
MASSES = (10, 6, 6, 10)


def symbol_cells():
    """Return (x, y, w, h, role) rectangles in a 120 x 120 square."""
    cells = [(0, 0, UNIT, ROW, "cell")]
    half = (UNIT - HGAP) / 2
    y2 = ROW + VGAP
    cells += [(0, y2, half, ROW, "cell"), (half + HGAP, y2, half, ROW, "cell")]
    y3 = 2 * (ROW + VGAP)
    inner = half - HGAP
    left = inner * MASSES[0] / (MASSES[0] + MASSES[1])
    right = inner - left
    x = 0
    for i, w in enumerate((left, right, right, left)):
        cells.append((x, y3, w, ROW, "witness" if i == 0 else "cell"))
        x += w + HGAP
        if i == 1:
            x = half + HGAP
    return cells


def symbol(x, y, size, ink, witness=None, ident=None):
    """An SVG group for the symbol. witness=None draws it in one color."""
    s = size / UNIT
    rects = []
    for cx, cy, w, h, role in symbol_cells():
        fill = witness if (role == "witness" and witness) else ink
        rects.append(f'<rect x="{cx:.2f}" y="{cy:.2f}" width="{w:.2f}" height="{h:.2f}" fill="{fill}"/>')
    idattr = f' id="{ident}"' if ident else ""
    return (f'<g{idattr} transform="translate({x:.2f} {y:.2f}) scale({s:.5f})">'
            + "".join(rects) + "</g>")


# Wordmark: monoline stencil letters on a 14-unit stroke. Bowls are machined
# rounded rectangles. A 6-unit kerf separates every bowl from its stem, the
# same cut that separates cells in the symbol. x-height 64, ascender 30,
# descender 30. Coordinates are stroke centerlines.
STROKE = 14
KERF = 6
TRACK = 15

LETTERS = {
    # r: the arm is cut free of the stem.
    "r": (51, ["M7 0 V64", "M20 7 H31 Q44 7 44 20"]),
    # a: bowl joins the stem at the foot; the kerf opens at the top joint.
    "a": (64, ["M44 7 H25 A18 18 0 0 0 7 25 V39 A18 18 0 0 0 25 57 H50", "M57 0 V64"]),
    # s: no joint, no kerf.
    "s": (51, ["M46 7 H19.5 A12.5 12.5 0 0 0 7 19.5 A12.5 12.5 0 0 0 19.5 32 H31.5 "
               "A12.5 12.5 0 0 1 44 44.5 A12.5 12.5 0 0 1 31.5 57 H5"]),
    # p: bowl joins the stem at the top; the kerf opens at the bottom joint.
    "p": (64, ["M7 0 V94", "M14 7 H39 A18 18 0 0 1 57 25 V39 A18 18 0 0 1 39 57 H20"]),
    # e: the crossbar is cut free of the bowl.
    "e": (64, ["M20 32 H57 V25 A18 18 0 0 0 39 7 H25 A18 18 0 0 0 7 25 V39 A18 18 0 0 0 25 57 H54"]),
    # l: stem with a machined foot.
    "l": (31, ["M7 -30 V43 A14 14 0 0 0 21 57 H31"]),
}
WORD = "raspel"


def wordmark_width():
    return sum(LETTERS[c][0] for c in WORD) + TRACK * (len(WORD) - 1)


# Vertical extent of the wordmark in its own units (ascender top to descender).
WM_TOP, WM_BOTTOM = -30, 94


def wordmark(x, y, xheight, ink, ident=None):
    """Group for the wordmark; (x, y) is the left end of the x-height top."""
    s = xheight / 64
    parts, pen = [], 0
    for c in WORD:
        width, paths = LETTERS[c]
        for d in paths:
            parts.append(f'<path transform="translate({pen} 0)" d="{d}"/>')
        pen += width + TRACK
    idattr = f' id="{ident}"' if ident else ""
    return (f'<g{idattr} transform="translate({x:.2f} {y:.2f}) scale({s:.5f})" fill="none" '
            f'stroke="{ink}" stroke-width="{STROKE}" stroke-linecap="butt" stroke-linejoin="miter">'
            + "".join(parts) + "</g>")


def svg(w, h, body, title, desc="", bg=None):
    rect = f'<rect width="{w}" height="{h}" fill="{bg}"/>' if bg else ""
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" '
            f'role="img" aria-labelledby="t d"><title id="t">{title}</title><desc id="d">{desc}</desc>'
            f'{rect}{body}</svg>\n')

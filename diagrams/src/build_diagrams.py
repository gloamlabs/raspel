"""Generate the README diagrams in light and dark variants.

    python3 diagrams/src/build_diagrams.py

Every number drawn here comes from the reference checker or the paper:
examples/noisy.rsp and examples/schedule.rsp. The architecture diagram follows\ncompiler/README.md and the design notes in docs/.
"""
from itertools import combinations
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "brand/src"))
from tokens import LIGHT, DARK, SANS, MONO, MATH  # noqa: E402
from marks import svg  # noqa: E402

OUT = ROOT / "diagrams"


def T(x, y, s, size, fill, fam=SANS, weight=400, anchor="start", spacing=0, italic=False):
    ls = f' letter-spacing="{spacing}"' if spacing else ""
    it = ' font-style="italic"' if italic else ""
    return (f'<text x="{x:.1f}" y="{y:.1f}" font-family="{fam}" font-size="{size}" font-weight="{weight}" '
            f'fill="{fill}" text-anchor="{anchor}"{ls}{it}>{s}</text>')


def save(name, w, h, build, title, desc):
    for mode, t in (("light", LIGHT), ("dark", DARK)):
        body = f'<rect width="{w}" height="{h}" fill="{t["bg"]}"/>' + build(t)
        path = OUT / f"{name}-{mode}.svg"
        path.write_text(svg(w, h, body, title, desc), encoding="utf-8")
        print("wrote", path.relative_to(ROOT))


def header(t, kicker, title):
    return T(56, 64, kicker, 13, t["ink2"], MONO, 500, spacing=2.5) + T(56, 100, title, 26, t["ink"], SANS, 500)


# ------------------------------------------------------------ partitions
def set_partitions(items):
    if not items:
        yield []
        return
    first, rest = items[0], items[1:]
    for p in set_partitions(rest):
        for i in range(len(p)):
            yield p[:i] + [[first] + p[i]] + p[i + 1:]
        yield [[first]] + p


POS = {"a": (0, 0), "b": (1, 0), "c": (0, 1), "d": (1, 1)}   # rows: building, cols: shift


def glyph(cx, cy, part, t, s=22, color=None, dot=5.5):
    """Partition glyph: 2x2 worlds; worlds in one cell are joined by a bar."""
    color = color or t["ink"]
    out = []
    pt = {k: (cx + (x - .5) * s, cy + (y - .5) * s) for k, (x, y) in POS.items()}
    order = ["a", "b", "d", "c"]  # ring order, so 3- and 4-blocks draw as paths
    for block in part:
        if len(block) < 2:
            continue
        members = [k for k in order if k in block]
        if len(members) == 2 and set(members) in ({"a", "d"}, {"b", "c"}):
            seq = members
        elif len(members) == 4:
            seq = ["a", "b", "d", "c", "a"]
        elif len(members) == 3:
            # path through the ring skipping the missing world
            missing = (set(order) - set(members)).pop()
            i = order.index(missing)
            seq = [order[(i + k) % 4] for k in (1, 2, 3)]
        else:
            seq = members
        d = "M" + " L".join(f"{pt[k][0]:.1f} {pt[k][1]:.1f}" for k in seq)
        out.append(f'<path d="{d}" fill="none" stroke="{color}" stroke-width="{dot * 1.5:.1f}" '
                   f'stroke-linecap="round" stroke-linejoin="round"/>')
    for k, (x, y) in pt.items():
        out.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{dot}" fill="{color}"/>')
    return "".join(out)


def lattice(t):
    W = 1200
    parts = list(set_partitions(list("abcd")))
    key = lambda p: tuple(sorted(tuple(sorted(b)) for b in p))
    by_rank = {}
    for p in parts:
        by_rank.setdefault(len(p), []).append(p)
    # Order within ranks so the highlighted nodes sit near the middle.
    special = {key([["a", "b"], ["c", "d"]]): "building", key([["a", "c"], ["b", "d"]]): "shift"}
    ys = {4: 190, 3: 330, 2: 500, 1: 640}
    pos = {}
    for r, ps in by_rank.items():
        ps.sort(key=lambda p: (key(p) not in special, key(p)))
        if r == 2:
            # put building and shift in positions 2 and 4
            sp = [p for p in ps if key(p) in special]
            rest = [p for p in ps if key(p) not in special]
            ps = rest[:2] + [sp[0]] + rest[2:3] + [sp[1]] + rest[3:]
        n = len(ps)
        gap = 150
        x0 = W / 2 - gap * (n - 1) / 2
        for i, p in enumerate(ps):
            pos[key(p)] = (x0 + i * gap, ys[r], p)

    def finer(p, q):  # p covers q: q is obtained by merging two blocks of p
        if len(p) != len(q) + 1:
            return False
        for b1, b2 in combinations(p, 2):
            merged = [b for b in p if b not in (b1, b2)] + [b1 + b2]
            if key(merged) == key(q):
                return True
        return False

    out = [header(t, "THE INFORMATION LATTICE", "Every partition of four worlds, ordered by what it distinguishes")]
    hi = {key([["a", "b"], ["c", "d"]]), key([["a", "c"], ["b", "d"]]), key([["a"], ["b"], ["c"], ["d"]]),
          key([["a", "b", "c", "d"]])}
    for k1, (x1, y1, p) in pos.items():
        for k2, (x2, y2, q) in pos.items():
            if finer(p, q):
                on = k1 in hi and k2 in hi or (k1 == key([["a"], ["b"], ["c"], ["d"]]) and False)
                out.append(f'<line x1="{x1:.1f}" y1="{y1 + 26}" x2="{x2:.1f}" y2="{y2 - 26}" '
                           f'stroke="{t["rule"]}" stroke-width="1.2"/>')
    # Highlight paths: building, shift up to identity through 3-block partitions; down to constant.
    top = key([["a"], ["b"], ["c"], ["d"]])
    bot = key([["a", "b", "c", "d"]])
    for name in ("building", "shift"):
        k = [kk for kk, v in special.items() if v == name][0]
        x, y, _ = pos[k]
        tx, ty, _ = pos[top]
        bx, by, _ = pos[bot]
        out.append(f'<path d="M{x:.1f} {y - 26} C{x:.1f} {y - 150} {tx:.1f} {ty + 150} {tx:.1f} {ty + 26}" '
                   f'fill="none" stroke="{t["blue"]}" stroke-width="2" stroke-dasharray="6 5"/>')
        out.append(f'<line x1="{x:.1f}" y1="{y + 26}" x2="{bx:.1f}" y2="{by - 26}" stroke="{t["blue"]}" '
                   f'stroke-width="2" stroke-dasharray="6 5"/>')
    for k, (x, y, p) in pos.items():
        is_hi = k in hi
        out.append(f'<rect x="{x - 30:.1f}" y="{y - 26}" width="60" height="52" rx="4" fill="{t["surface"]}" '
                   f'stroke="{t["blue"] if is_hi else t["rule"]}" stroke-width="{2 if is_hi else 1}"/>')
        out.append(glyph(x, y, p, t, color=t["ink"]))
    lab = {
        top: ("identity: every world distinguished", "building \u2228 shift"),
        bot: ("constant: nothing distinguished", "building \u2227 shift"),
    }
    for k, (a, b) in lab.items():
        x, y, _ = pos[k]
        out.append(T(x + 50, y - 4, b, 17, t["blue"], MATH, italic=True))
        out.append(T(x + 50, y + 18, a, 13, t["ink2"], MONO))
    for k, name in special.items():
        x, y, _ = pos[k]
        out.append(T(x, y + 50, name, 14, t["blue"], MONO, 600, anchor="middle"))
    # rank labels
    for r, y in ys.items():
        out.append(T(56, y + 5, f"{r} cell{'s' if r > 1 else ''}", 13, t["ink2"], MONO))
    out.append(T(1144, 190 + 5, "more information", 13, t["ink2"], MONO, anchor="end"))
    out.append(f'<line x1="1150" y1="630" x2="1150" y2="210" stroke="{t["ink2"]}" stroke-width="1.2"/>'
               f'<path d="M1144 220 L1150 208 L1156 220" fill="none" stroke="{t["ink2"]}" stroke-width="1.2"/>')
    out.append(T(56, 720, "Worlds a b / c d are drawn in a square: rows are buildings, columns are shifts. Worlds in one cell are joined.",
                 14, t["ink2"], SANS))
    out.append(T(56, 744, "A coalition that learns both the building and the shift moves to the top: their join. "
                 "The greatest repair two views share is their meet.", 14, t["ink2"], SANS))
    return "".join(out)


# ------------------------------------------------------------ replay vs fresh
def replay(t):
    out = [header(t, "PERSISTENT DISCLOSURE", "A replay adds nothing. A fresh reading cuts again.")]
    rows = [
        ("B", "baseline", [(32, 16)], "1", "0", "1"),
        ("H\u2081 = B \u2228 first", "meter receives the first reading", [(16, 12), (16, 4)], "2", "0.189", "3/2"),
        ("H\u2081 \u2228 first = H\u2081", "the same record again: no new kerf", [(16, 12), (16, 4)], "2", "0.189", "3/2"),
        ("H\u2082 = H\u2081 \u2228 second", "a fresh reading, pooled by the coalition", [(10, 9), (6, 3), (6, 3), (10, 1)], "4", "0.332", "9/5"),
    ]
    x0, width, rh, step = 56, 560, 34, 92
    cols = [(935, "transcripts"), (1035, "info, bits"), (1125, "max lift")]
    for x, name in cols:
        out.append(T(x, 150, name.upper(), 11, t["ink2"], MONO, 600, spacing=1, anchor="middle"))
    for r, (name, note, cells, m, info, lift) in enumerate(rows):
        y = 172 + r * step
        n = len(cells)
        unit = (width - 10 * (n - 1)) / 32
        x = x0
        for i, (mass, home) in enumerate(cells):
            w = mass * unit
            out.append(f'<rect x="{x:.1f}" y="{y}" width="{w:.1f}" height="{rh}" fill="{t["mute"]}"/>')
            out.append(f'<rect x="{x:.1f}" y="{y}" width="{w * home / mass:.1f}" height="{rh}" fill="{t["blue"]}"/>')
            if r == 3 and i in (0, 3):
                out.append(f'<rect x="{x - 3:.1f}" y="{y - 3}" width="{w + 6:.1f}" height="{rh + 6}" fill="none" '
                           f'stroke="{t["witness"]}" stroke-width="2.5"/>')
            pct = round(100 * home / mass)
            out.append(T(x, y + rh + 16, f"{pct}%", 12, t["ink2"], MONO))
            x += w + 10
        out.append(T(x0 + width + 24, y + 14, name, 17, t["ink"], MATH, italic=True))
        out.append(T(x0 + width + 24, y + 34, note, 12, t["ink2"], MONO))
        for (cx, _), val in zip(cols, (m, info, lift)):
            col = t["witness"] if (r == 3 and val == "9/5") else t["ink"]
            out.append(T(cx, y + 24, val, 18, col, MONO, 500, anchor="middle"))
    out.append(f'<line x1="56" y1="560" x2="1144" y2="560" stroke="{t["rule"]}"/>')
    out.append(T(56, 590, "Bar width is the probability of a transcript; the blue share is Pr(home | transcript). "
                 "The coalition limit is max_lift home 3/2.", 14, t["ink2"], SANS))
    out.append(T(56, 614, "The outlined cells reach 9/10 confidence, a lift of 9/5. One-guess accuracy stays at 3/4 "
                 "on every row after the baseline.", 14, t["ink2"], SANS))
    return "".join(out)


# ------------------------------------------------------------ composition
def composition(t):
    out = [header(t, "OBSERVER COMPOSITION", "Two permitted answers, one forbidden conclusion")]
    team = {"a": "design", "b": "support", "c": "support", "d": "design"}
    panels = [
        ("facilities learns the building", [["a", "b"], ["c", "d"]], "both teams possible in every cell"),
        ("scheduler learns the shift", [["a", "c"], ["b", "d"]], "both teams possible in every cell"),
        ("the coalition pools both", [["a"], ["b"], ["c"], ["d"]], "each cell holds a single team"),
    ]
    s = 118
    for i, (title, part, verdict) in enumerate(panels):
        px = 56 + i * 370
        out.append(T(px, 160, title, 15, t["ink"], SANS, 600))
        cx, cy = px + 130, 300
        pts = {k: (cx + (x - .5) * s, cy + (y - .5) * s) for k, (x, y) in POS.items()}
        for block in part:
            xs = [pts[k][0] for k in block]
            ys = [pts[k][1] for k in block]
            pad = 44
            out.append(f'<rect x="{min(xs) - pad:.1f}" y="{min(ys) - pad + 8:.1f}" width="{max(xs) - min(xs) + 2 * pad:.1f}" '
                       f'height="{max(ys) - min(ys) + 2 * pad - 16:.1f}" rx="10" fill="{t["tint"]}" '
                       f'stroke="{t["blue"]}" stroke-width="1.5"/>')
        for k, (x, y) in pts.items():
            fill = t["ink"] if team[k] == "design" else t["surface"]
            out.append(f'<circle cx="{x:.1f}" cy="{y - 6:.1f}" r="9" fill="{fill}" stroke="{t["ink"]}" stroke-width="2.2"/>')
            out.append(T(x, y + 22, f"{k} \u00b7 {team[k]}", 12, t["ink2"], MONO, anchor="middle"))
        col = t["witness"] if i == 2 else t["ink2"]
        out.append(T(px, 438, verdict, 13, col, MONO, 500))
        if i == 2:
            out.append(T(px, 460, "preserve team fails at a", 13, t["witness_text"], MONO, 600))
    # legend
    out.append(f'<circle cx="64" cy="514" r="8" fill="{t["ink"]}"/>')
    out.append(T(80, 519, "design", 13, t["ink2"], MONO))
    out.append(f'<circle cx="164" cy="514" r="8" fill="{t["surface"]}" stroke="{t["ink"]}" stroke-width="2.2"/>')
    out.append(T(180, 519, "support", 13, t["ink2"], MONO))
    out.append(T(56, 562, "Raspel intersects worlds, then reads the target: the pooled cell of w is [w]_facilities \u2229 [w]_scheduler.",
                 14, t["ink"], SANS))
    out.append(T(56, 586, "Intersecting the lists of possible teams instead gives {design, support} \u2229 {design, support}"
                 " and misses the disclosure.", 14, t["ink2"], SANS))
    return "".join(out)


# ------------------------------------------------------------ release verdict
def release(t):
    out = [header(t, "THE RELEASE JUDGMENT", "One proposal, every scope, one commit")]
    # proposal box
    out.append(f'<rect x="56" y="150" width="280" height="96" fill="{t["surface"]}" stroke="{t["rule"]}"/>')
    out.append(T(72, 178, "PROPOSAL", 12, t["ink2"], MONO, 600, spacing=1.5))
    out.append(T(72, 206, "step second display", 16, t["ink"], MONO, 500))
    out.append(T(72, 230, "view E = second, R = {display}", 13, t["ink2"], MONO))
    out.append(f'<line x1="336" y1="198" x2="372" y2="198" stroke="{t["ink2"]}" stroke-width="1.5"/>'
               f'<path d="M364 192 L374 198 L364 204" fill="none" stroke="{t["ink2"]}" stroke-width="1.5"/>')
    out.append(f'<rect x="376" y="150" width="270" height="96" fill="{t["surface"]}" stroke="{t["rule"]}"/>')
    out.append(T(392, 178, "CANDIDATE STORE", 12, t["ink2"], MONO, 600, spacing=1.5))
    out.append(T(392, 206, "\u03c3\u2032(display) = \u03c3(display) \u2228 E", 15, t["ink"], MATH, italic=True))
    out.append(T(392, 230, "groups derived by pooling", 13, t["ink2"], MONO))
    # matrix
    rules = ["allow", "budget", "preserve home", "max_lift home 3/2"]
    scopes = [("meter", ["\u2713", "1/1 bit", "\u2713", "3/2"]),
              ("display", ["\u2713", "1/1 bit", "\u2713", "3/2"]),
              ("linked", ["\u2713", "2/2 bits", "\u2713", "9/5"])]
    mx, my = 56, 300
    cw = [160, 150, 150, 170, 230]
    out.append(T(mx, my, "SCOPE", 12, t["ink2"], MONO, 600, spacing=1.5))
    x = mx + cw[0]
    for i, r in enumerate(rules):
        out.append(T(x, my, r.upper(), 12, t["ink2"], MONO, 600, spacing=1))
        x += cw[i + 1]
    for j, (scope, vals) in enumerate(scopes):
        y = my + 26 + j * 52
        out.append(f'<line x1="{mx}" y1="{y}" x2="{mx + 830}" y2="{y}" stroke="{t["rule"]}"/>')
        out.append(T(mx, y + 32, scope, 17, t["ink"], MONO, 500))
        x = mx + cw[0]
        for i, v in enumerate(vals):
            bad = scope == "linked" and i == 3
            if bad:
                out.append(f'<rect x="{x - 10}" y="{y + 10}" width="126" height="32" fill="none" stroke="{t["witness"]}" stroke-width="2.5"/>')
            out.append(T(x, y + 32, v, 17, t["witness_text"] if bad else t["ink"], MONO, 600 if bad else 400))
            x += cw[i + 1]
    y = my + 26 + 3 * 52
    out.append(f'<line x1="{mx}" y1="{y}" x2="{mx + 830}" y2="{y}" stroke="{t["rule"]}"/>')
    # outcome
    ox = 960
    out.append(f'<rect x="{ox}" y="300" width="184" height="80" fill="{t["surface"]}" stroke="{t["rule"]}" stroke-dasharray="6 5"/>')
    out.append(T(ox + 16, 330, "COMMIT \u03c3\u2032", 13, t["ink2"], MONO, 600, spacing=1))
    out.append(T(ox + 16, 356, "only if every cell", 12, t["ink2"], MONO))
    out.append(T(ox + 16, 372, "of the matrix passes", 12, t["ink2"], MONO))
    out.append(f'<rect x="{ox}" y="400" width="184" height="80" fill="{t["surface"]}" stroke="{t["witness"]}" stroke-width="2"/>')
    out.append(T(ox + 16, 430, "KEEP \u03c3", 13, t["witness_text"], MONO, 600, spacing=1))
    out.append(T(ox + 16, 456, "REJECTED | state", 12, t["ink"], MONO))
    out.append(T(ox + 16, 472, "unchanged, exit 1", 12, t["ink"], MONO))
    out.append(T(56, 540, "Values are the checker\u2019s output for examples/noisy.rsp after step first meter. "
                 "Every individual limit holds; the pooled reader would reach lift 9/5.", 14, t["ink2"], SANS))
    out.append(T(56, 564, "Witness world a: two positive readings, Pr(home) rises from 1/2 to 9/10. "
                 "Updates are serialized in one SQLite transaction.", 14, t["ink2"], SANS))
    return "".join(out)


# ------------------------------------------------------------ architecture
def architecture(t):
    out = [header(t, "ARCHITECTURE", "A finite reference model and a symbolic compiler")]

    def box(x, y, w, h, title, lines, style="solid", accent=False):
        dash = {"solid": "", "dashed": ' stroke-dasharray="7 5"', "dotted": ' stroke-dasharray="2 4"'}[style]
        stroke = t["blue"] if accent else t["ink2"] if style != "solid" else t["rule"]
        fill = t["bg"] if style == "dotted" else t["surface"]
        s = [f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}" stroke="{stroke}" stroke-width="1.5"{dash}/>',
             T(x + 14, y + 26, title, 14, t["ink"], SANS, 600)]
        for i, line in enumerate(lines):
            s.append(T(x + 14, y + 48 + 18 * i, line, 12, t["ink2"], MONO))
        return "".join(s)

    def arrow(x1, y1, x2, y2):
        return (f'<line x1="{x1}" y1="{y1}" x2="{x2 - 8}" y2="{y2}" stroke="{t["ink2"]}" stroke-width="1.4"/>'
                f'<path d="M{x2 - 9} {y2 - 5} L{x2} {y2} L{x2 - 9} {y2 + 5}" fill="none" stroke="{t["ink2"]}" stroke-width="1.4"/>')

    xs, w = (56, 336, 616, 896), 248
    out.append(T(56, 150, "PYTHON \u00b7 FINITE REFERENCE MODEL", 12, t["ink2"], MONO, 600, spacing=1.5))
    y, h = 168, 100
    out.append(box(xs[0], y, w, h, "Finite model", [".rsp and .flow tables", "worlds, weights, views"]))
    out.append(box(xs[1], y, w, h, "Exact checker", ["check.py, raspel.py", "risk.py: weighted lift"]))
    out.append(box(xs[2], y, w, h, "Session store", ["SQLite, serialized steps", "commit or keep the state"]))
    out.append(box(xs[3], y, w, h, "Finite compiler", ["raspelc.py over all cases", "local native simulator"]))
    for i in range(3):
        out.append(arrow(xs[i] + w, y + h / 2, xs[i + 1], y + h / 2))

    out.append(T(56, 312, "RUST \u00b7 RASPELC", 12, t["blue"], MONO, 600, spacing=1.5))
    y, h = 330, 118
    out.append(box(xs[0], y, w, h, "Program and policy", [".ras source", ".rpl predicates", "observers, grants"]))
    out.append(box(xs[1], y, w, h, "Typed register graph", ["parse, type, inline", "shared by the solver", "and the runtime"]))
    out.append(box(xs[2], y, w, h, "Symbolic checks", ["Z3 over every legal input", "sessions, adaptive questions", "capabilities and budgets"], accent=True))
    out.append(box(xs[3], y, w, h, "Local runtime", ["prepare, commit, read", "grants and revocation", "local plaintext mailboxes"]))
    for i in range(3):
        out.append(arrow(xs[i] + w, y + h / 2, xs[i + 1], y + h / 2))

    y2 = 476
    out.append(box(xs[3], y2, w, 100, "Wasm backends", ["experimental, import-free", "in process or a macOS worker", "cross-checked against Rust"]))
    out.append(f'<line x1="{xs[3] + w / 2}" y1="{y + h}" x2="{xs[3] + w / 2}" y2="{y2}" stroke="{t["ink2"]}" stroke-width="1.4"/>')
    out.append(box(xs[1], y2, w * 2 + 32, 100, "Open: outside the current guarantee",
                   ["network isolation and recipient authentication", "timing, hostile hosts, storage rollback"], style="dotted"))
    out.append(T(56, 612, "Solid: in the repository today. Dotted: open, not claimed today. Both layers check authority, budgets and"
                 " preservation; the finite model also checks weighted lift.", 14, t["ink2"], SANS))
    out.append(T(56, 636, "Use synthetic data with the local runtime: it stores inputs and messages in plaintext.", 14, t["ink2"], SANS))
    return "".join(out)


if __name__ == "__main__":
    save("lattice", 1200, 770, lattice, "The partition lattice on four worlds",
         "Fifteen partitions ordered by refinement, with building, shift, their join and their meet highlighted.")
    save("replay", 1200, 640, replay, "Replay versus fresh observation",
         "Refinement chain for examples/noisy.rsp showing that a replay adds no distinction.")
    save("composition", 1200, 610, composition, "Observer composition",
         "Building and shift each preserve the team; pooled they reveal it.")
    save("release", 1200, 590, release, "The release judgment",
         "A proposal is checked against every scope before a single commit.")
    save("architecture", 1200, 670, architecture, "Raspel architecture",
         "The Python finite reference model and the Rust compiler, symbolic checker and local runtime.")

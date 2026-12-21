"""Write the whitepaper's TikZ figures into paper/whitepaper/figures/.

    python3 paper/whitepaper/scripts/make_figures.py

The symbol and wordmark use the same geometry as brand/src/marks.py.
Colors are xcolor names defined in raspel.tex (rink, rsteel, rash, rblue,
rtint, rwitness, rmute).
"""
from itertools import combinations
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[3]
# Prefer the identity sources when present; fall back to the vendored copy.
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "brand/src"))
from marks import symbol_cells, LETTERS, WORD, TRACK, STROKE  # noqa: E402

OUT = ROOT / "paper/whitepaper/figures"
OUT.mkdir(parents=True, exist_ok=True)


def write(name, body):
    (OUT / name).write_text(body + "\n", encoding="utf-8")
    print("wrote", (OUT / name).relative_to(ROOT))


# --------------------------------------------------------------- identity
def identity():
    # Symbol, 1 unit = 0.1 mm via scale; y down.
    rects = []
    for x, y, w, h, role in symbol_cells():
        col = "rwitness" if role == "witness" else "rink"
        rects.append(f"\\fill[{col}] ({x:.2f},{y:.2f}) rectangle ({x + w:.2f},{y + h:.2f});")
    write("symbol.tex", "\\begin{tikzpicture}[yscale=-1,x=\\rsym,y=\\rsym]\n" + "\n".join(rects) + "\n\\end{tikzpicture}")
    paths, pen = [], 0
    for c in WORD:
        width, ds = LETTERS[c]
        for d in ds:
            paths.append(f"\\draw[shift={{({pen},0)}}] svg {{{d}}};")
        pen += width + TRACK
    write("wordmark.tex", "\\begin{tikzpicture}[x=1pt,y=1pt,yscale=-1,scale=\\rwmscale,line width=" + str(STROKE)
          + "\\rwm,line cap=butt,line join=miter,draw=rink]\n" + "\n".join(paths) + "\n\\end{tikzpicture}")


# --------------------------------------------------------------- chain
def chain():
    rows = [
        ("$B$", [(32, 16)], "$m=1$"),
        ("$H_1=B\\vee\\mathit{first}$", [(16, 12), (16, 4)], "$m=2$"),
        ("$H_1\\vee\\mathit{first}=H_1$", [(16, 12), (16, 4)], "$m=2$"),
        ("$H_2=H_1\\vee\\mathit{second}$", [(10, 9), (6, 3), (6, 3), (10, 1)], "$m=4$"),
    ]
    W, rh, step, k = 8.0, 0.42, 1.02, 0.12
    out = ["\\begin{tikzpicture}[font=\\sffamily\\footnotesize]"]
    for r, (name, cells, m) in enumerate(rows):
        y = -r * step
        unit = (W - k * (len(cells) - 1)) / 32
        x = 0
        for i, (mass, home) in enumerate(cells):
            w = mass * unit
            out.append(f"\\fill[rmute] ({x:.3f},{y:.3f}) rectangle ++({w:.3f},{rh});")
            out.append(f"\\fill[rblue] ({x:.3f},{y:.3f}) rectangle ++({w * home / mass:.3f},{rh});")
            if r == 3 and i in (0, 3):
                out.append(f"\\draw[rwitness,line width=1pt] ({x - .04:.3f},{y - .04:.3f}) rectangle ++({w + .08:.3f},{rh + .08});")
            out.append(f"\\node[anchor=north west,inner sep=1pt,text=rsteel] at ({x:.3f},{y - .1:.3f}) {{{round(100 * home / mass)}\\%}};")
            x += w + k
        out.append(f"\\node[anchor=west,font=\\small] at ({W + .3:.2f},{y + rh / 2 + .08:.3f}) {{{name}}};")
        out.append(f"\\node[anchor=west,text=rsteel] at ({W + .3:.2f},{y + rh / 2 - .25:.3f}) {{{m}}};")
    out.append("\\end{tikzpicture}")
    write("chain.tex", "\n".join(out))


# --------------------------------------------------------------- tree
def tree():
    out = ["\\begin{tikzpicture}[font=\\sffamily\\small,x=1cm,y=1cm,",
           "  nd/.style={draw=rink,line width=.6pt,fill=white,minimum width=1.3cm,minimum height=.6cm,inner sep=2pt},",
           "  hot/.style={nd,draw=rwitness,line width=1.2pt,text=rwitness},",
           "  lab/.style={text=rsteel,font=\\sffamily\\footnotesize,fill=white,inner sep=1pt}]",
           "\\node[nd] (p) at (0,0) {50\\%};",
           "\\node[nd] (y) at (3.6,1.5) {75\\%};",
           "\\node[nd] (n) at (3.6,-1.5) {25\\%};",
           "\\node[hot] (yy) at (7.4,2.25) {90\\%};",
           "\\node[nd] (yn) at (7.4,.75) {50\\%};",
           "\\node[nd] (ny) at (7.4,-.75) {50\\%};",
           "\\node[hot] (nn) at (7.4,-2.25) {10\\%};",
           "\\foreach \\a/\\b/\\l in {p/y/yes,p/n/no,y/yy/yes,y/yn/no,n/ny/yes,n/nn/no}",
           "  \\draw[rsteel,line width=.6pt] (\\a) -- node[lab,midway] {\\l} (\\b);",
           "\\foreach \\n/\\m in {yy/{5/16},yn/{3/16},ny/{3/16},nn/{5/16}}",
           "  \\node[anchor=west,text=rsteel] at ($(\\n.east)+(.5,0)$) {$\\m$};",
           "\\node[text=rsteel,font=\\sffamily\\scriptsize\\bfseries] at (0,3.1) {PRIOR};",
           "\\node[text=rsteel,font=\\sffamily\\scriptsize\\bfseries] at (3.6,3.1) {ONE READING};",
           "\\node[text=rsteel,font=\\sffamily\\scriptsize\\bfseries] at (7.4,3.1) {TWO READINGS};",
           "\\node[text=rsteel,font=\\sffamily\\scriptsize\\bfseries] at (9.3,3.1) {MASS};",
           "\\end{tikzpicture}"]
    write("tree.tex", "\n".join(out))


# --------------------------------------------------------------- lattice
def set_partitions(items):
    if not items:
        yield []
        return
    first, rest = items[0], items[1:]
    for p in set_partitions(rest):
        for i in range(len(p)):
            yield p[:i] + [[first] + p[i]] + p[i + 1:]
        yield [[first]] + p


POS = {"a": (0, 1), "b": (1, 1), "c": (0, 0), "d": (1, 0)}


def glyph(cx, cy, part, s=0.32, color="rink"):
    pt = {k: (cx + (x - .5) * s, cy + (y - .5) * s) for k, (x, y) in POS.items()}
    order = ["a", "b", "d", "c"]
    out = []
    for block in part:
        if len(block) < 2:
            continue
        members = [k for k in order if k in block]
        if len(members) == 4:
            seq = ["a", "b", "d", "c", "a"]
        elif len(members) == 3:
            missing = (set(order) - set(members)).pop()
            i = order.index(missing)
            seq = [order[(i + j) % 4] for j in (1, 2, 3)]
        else:
            seq = members
        d = " -- ".join(f"({pt[k][0]:.3f},{pt[k][1]:.3f})" for k in seq)
        out.append(f"\\draw[{color},line width=2.4pt,line cap=round,line join=round] {d};")
    for k, (x, y) in pt.items():
        out.append(f"\\fill[{color}] ({x:.3f},{y:.3f}) circle (1.6pt);")
    return "\n".join(out)


def lattice():
    key = lambda p: tuple(sorted(tuple(sorted(b)) for b in p))
    parts = list(set_partitions(list("abcd")))
    by = {}
    for p in parts:
        by.setdefault(len(p), []).append(p)
    special = {key([["a", "b"], ["c", "d"]]): "building", key([["a", "c"], ["b", "d"]]): "shift"}
    ys = {4: 6.0, 3: 4.0, 2: 2.0, 1: 0.0}
    pos = {}
    for r, ps in by.items():
        ps.sort(key=key)
        if r == 2:
            sp = [p for p in ps if key(p) in special]
            rest = [p for p in ps if key(p) not in special]
            ps = rest[:2] + [sp[0]] + rest[2:3] + [sp[1]] + rest[3:]
        n = len(ps)
        gap = 1.9
        for i, p in enumerate(ps):
            pos[key(p)] = ((i - (n - 1) / 2) * gap, ys[r], p)
    top, bot = key([["a"], ["b"], ["c"], ["d"]]), key([["a", "b", "c", "d"]])
    hi = set(special) | {top, bot}

    def covers(p, q):
        if len(p) != len(q) + 1:
            return False
        for b1, b2 in combinations(p, 2):
            if key([b for b in p if b not in (b1, b2)] + [b1 + b2]) == key(q):
                return True
        return False

    out = ["\\begin{tikzpicture}[font=\\sffamily\\footnotesize]"]
    for k1, (x1, y1, p) in pos.items():
        for k2, (x2, y2, q) in pos.items():
            if covers(p, q):
                out.append(f"\\draw[rash,line width=.5pt] ({x1:.2f},{y1 - .38:.2f}) -- ({x2:.2f},{y2 + .38:.2f});")
    for k, (x, y, p) in pos.items():
        h = k in hi
        out.append(f"\\filldraw[fill=white,draw={'rblue' if h else 'rash'},line width={'1pt' if h else '.5pt'}] "
                   f"({x - .38:.2f},{y - .36:.2f}) rectangle ({x + .38:.2f},{y + .36:.2f});")
        out.append(glyph(x, y, p))
    for k, name in special.items():
        x, y, _ = pos[k]
        out.append(f"\\node[text=rblue,font=\\sffamily\\footnotesize\\bfseries] at ({x:.2f},{y - .62:.2f}) {{{name}}};")
    x, y, _ = pos[top]
    out.append(f"\\node[anchor=west,text=rblue] at ({x + .55:.2f},{y + .12:.2f}) {{$\\mathit{{building}}\\vee\\mathit{{shift}}$}};")
    out.append(f"\\node[anchor=west,text=rsteel] at ({x + .55:.2f},{y - .22:.2f}) {{identity}};")
    x, y, _ = pos[bot]
    out.append(f"\\node[anchor=west,text=rblue] at ({x + .55:.2f},{y + .12:.2f}) {{$\\mathit{{building}}\\wedge\\mathit{{shift}}$}};")
    out.append(f"\\node[anchor=west,text=rsteel] at ({x + .55:.2f},{y - .22:.2f}) {{constant}};")
    for r, y in ys.items():
        out.append(f"\\node[anchor=east,text=rsteel] at (-7.2,{y:.2f}) {{{r} {'cells' if r > 1 else 'cell'}}};")
    out.append("\\end{tikzpicture}")
    write("lattice.tex", "\n".join(out))


# --------------------------------------------------------------- composition
def composition():
    team = {"a": "design", "b": "support", "c": "support", "d": "design"}
    panels = [("facilities: building", [["a", "b"], ["c", "d"]]),
              ("scheduler: shift", [["a", "c"], ["b", "d"]]),
              ("coalition: both", [["a"], ["b"], ["c"], ["d"]])]
    s = 1.3
    out = ["\\begin{tikzpicture}[font=\\sffamily\\footnotesize]"]
    for i, (title, part) in enumerate(panels):
        ox = i * 4.6
        out.append(f"\\node[anchor=west,font=\\sffamily\\small\\bfseries] at ({ox - .9:.2f},{s + .9:.2f}) {{{title}}};")
        pts = {k: (ox + x * s, y * s) for k, (x, y) in POS.items()}
        for block in part:
            xs = [pts[k][0] for k in block]
            ys_ = [pts[k][1] for k in block]
            out.append(f"\\filldraw[fill=rtint,draw=rblue,line width=.8pt,rounded corners=4pt] "
                       f"({min(xs) - .55:.2f},{min(ys_) - .5:.2f}) rectangle ({max(xs) + .55:.2f},{max(ys_) + .45:.2f});")
        for k, (x, y) in pts.items():
            fill = "rink" if team[k] == "design" else "white"
            out.append(f"\\filldraw[fill={fill},draw=rink,line width=1pt] ({x:.2f},{y + .1:.2f}) circle (.13);")
            out.append(f"\\node[text=rsteel,font=\\sffamily\\scriptsize] at ({x:.2f},{y - .25:.2f}) {{{k}\\,$\\cdot$\\,{team[k]}}};")
        verdict = "each cell: one team" if i == 2 else "each cell: both teams"
        col = "rwitness" if i == 2 else "rsteel"
        out.append(f"\\node[anchor=west,text={col}] at ({ox - .9:.2f},-1.05) {{{verdict}}};")
    out.append("\\end{tikzpicture}")
    write("composition.tex", "\n".join(out))


# --------------------------------------------------------------- release judgment
def release():
    out = r"""\begin{tikzpicture}[font=\sffamily\small,
  box/.style={draw=rink,line width=.6pt,fill=white,align=left,inner sep=6pt,text width=3.4cm},
  ok/.style={box,draw=rblue},
  bad/.style={box,draw=rwitness,line width=1pt},
  arr/.style={-{Stealth[length=5pt]},rsteel,line width=.7pt}]
\node[box] (s) at (0,0) {\textbf{Store} $\sigma$\\[2pt]\footnotesize individual histories};
\node[box] (c) at (6,0) {\textbf{Candidate} $\sigma'$\\[2pt]\footnotesize $\sigma'(i)=\sigma(i)\vee E$, $i\in R$};
\node[box,text width=4.2cm] (k) at (11.6,0) {\textbf{Check every scope} $Q$\\[2pt]\footnotesize $J\preceq B\vee A$, $m(J\mid B)\le 2^k$,\\ $\mathcal{V}_J=\mathcal{V}_B$, $L(S;J\mid B)\le r$};
\node[ok] (a) at (8.8,-2.6) {\textbf{Accept}: install $\sigma'$};
\node[bad] (r) at (14.2,-2.6) {\textbf{Reject}: keep $\sigma$};
\draw[arr] (s) -- node[above,font=\sffamily\footnotesize,text=rsteel] {proposal $(E,R)$} (c);
\draw[arr] (c) -- (k);
\draw[arr] (k.south) ++(-1,0) |- node[pos=.25,left,font=\sffamily\footnotesize,text=rsteel] {all pass} (a.east);
\draw[arr] (k.south) ++(1,0) -- node[right,font=\sffamily\footnotesize,text=rsteel] {any fails} (r.north -| 12.6,0);
\draw[arr] (a.west) -| (s.south);
\draw[arr,dashed] (r.south) -- ++(0,-.5) -| ([xshift=-6pt]s.south);
\end{tikzpicture}"""
    write("release.tex", out)


# --------------------------------------------------------------- architecture
def architecture():
    out = r"""\begin{tikzpicture}[font=\sffamily\small,
  b/.style={draw=rink,line width=.6pt,fill=white,align=left,inner sep=5pt,text width=2.9cm,minimum height=1.55cm},
  hot/.style={b,draw=rblue,line width=1pt},
  p/.style={b,dashed,draw=rsteel},
  arr/.style={-{Stealth[length=5pt]},rsteel,line width=.7pt}]
\node[anchor=west,text=rblue,font=\sffamily\scriptsize\bfseries] at (-1.6,1.25) {IMPLEMENTED: 0.3 REFERENCE CHECKER};
\node[b]   (m) at (0,0)   {\textbf{Model}\\\footnotesize worlds, weights, views, scopes};
\node[b]   (q) at (3.7,0) {\textbf{Parser}\\\footnotesize declarations, parse\_model};
\node[hot] (j) at (7.4,0) {\textbf{Release judgment}\\\footnotesize join, branches, split, eliminated, measure};
\node[b]   (st) at (11.1,0) {\textbf{Session store}\\\footnotesize SQLite, serialized};
\draw[arr] (m) -- (q); \draw[arr] (q) -- (j); \draw[arr] (j) -- (st);
\node[anchor=west,text=rsteel,font=\sffamily\scriptsize\bfseries] at (-1.6,-1.75) {PROPOSED: COMPILER DIRECTION, NOT IMPLEMENTED};
\node[p] (src) at (0,-3) {\textbf{Source}\\\footnotesize functions, effects, observer types};
\node[p] (inf) at (3.7,-3) {\textbf{View inference}\\\footnotesize summary $U$ finer than transcript $X$};
\node[p] (cc) at (7.4,-3) {\textbf{Contract check}\\\footnotesize same judgment on $U$};
\node[p] (rt) at (11.1,-3) {\textbf{Runtime boundary}\\\footnotesize tools, network, wallets};
\draw[arr,dashed] (src) -- (inf); \draw[arr,dashed] (inf) -- (cc); \draw[arr,dashed] (cc) -- (rt);
\draw[rblue,line width=.7pt,dotted] (j.south) -- node[right,font=\sffamily\scriptsize,text=rblue] {oracle} (cc.north);
\end{tikzpicture}"""
    write("architecture.tex", out)


if __name__ == "__main__":
    identity()
    chain()
    tree()
    lattice()
    composition()
    release()
    architecture()

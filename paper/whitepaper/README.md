# Raspel whitepaper

`raspel.tex` is the technical whitepaper for the finite 0.3 model: worlds, views as partitions, budgets, histories, coalitions and the reference checker. It is edition 0.3, revision 1, and it is under engineering review. Do not publish it before that review is done.

The Rust compiler, runtime and native backend are newer than this edition. Their design notes in [`docs/`](../../docs) are the current description; the paper says so where it touches them.

## Status of claims

Every result in the paper carries a status chip: established, prior work, proved, tested, implemented in 0.3, proposed, conjecture or open. Revision 1 adds two more, revised and shown false. The changes in revision 1 are listed in the paper's last appendix and in section E of [`MATH-REVIEW.md`](MATH-REVIEW.md).

## Build

Needs [Tectonic](https://tectonic-typesetting.github.io/) and Python 3.9 or later.

```sh
python3 paper/whitepaper/scripts/make_figures.py   # rewrite the TikZ figures
cd paper/whitepaper && tectonic -X compile raspel.tex
```

The figures use the same geometry as the identity in `brand/src/marks.py`. A copy of that file sits in `scripts/` so the paper builds without the identity sources.

## Files

| File | What it is |
|---|---|
| `raspel.tex` | The paper |
| `references.bib` | Bibliography |
| `figures/` | Generated TikZ figures |
| `scripts/make_figures.py` | Writes `figures/` |
| `raspel.pdf` | The built paper, for review |
| `MATH-REVIEW.md` | Every check made against the 0.3 note, and the revision 1 findings |

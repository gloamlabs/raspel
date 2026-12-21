# Math review notes

Prepared alongside the whitepaper for the Raspel authors. Every derivation in `paper/foundations.md` (edition 0.3) was checked against `check.py`, `raspel.py` and `risk.py`, and every number in it was recomputed. The test suite passes (33 tests, Python 3.9.6).

**No error was found in a theorem or a proof.** The items below are notation, hypotheses that are used but not stated, attribution wording, and repository issues. None of them changes a definition. The whitepaper handles each one as described and flags its own additions with a "New in this edition" chip.

## A. Hypotheses used but not stated

| # | Where | Issue | Suggested fix | Whitepaper |
|---|---|---|---|---|
| A1 | Theorem 5 (prefix safety), base case | The base case needs every lift ceiling `r ≥ 1`, since the initial lift is exactly 1. The parser enforces it (`max_lift` rejects ratios below one), but the theorem statement does not say so. Budgets also need `k ≥ 0`, which the grammar gives. | Add "with every lift ceiling at least one" to the statement. | Stated in Definition 5 and Theorem 5. |
| A2 | §14 and §17.3, "observer-independent schedule" | The property the proofs need is that the sequence of proposals does not depend on the actual world. "Observer-independent" reads as something else. | Say "world-independent (data-independent) schedule". | Assumption A3. |
| A3 | §14, private rejections | The verdict of the release judgment depends only on the model, the store and the proposal, never on the actual world. So a visible verdict is a constant view and leaks nothing about the world. It can still leak information about the schedule, for example that a coalition partner already received a release. The note's assumption ("rejections are private") is sufficient but stronger than needed, and the remaining risk (schedule leakage) is not named. | Add a remark. | Remark 1, marked new. |

## B. Notation collisions

The same letter names two objects in a few places. Definitions are unaffected; readers can be misled.

| Symbol in 0.3 | Used for | Also used for | Whitepaper uses |
|---|---|---|---|
| `C` | a coalition (§6) | the baseline cell (§8–11) and an `H` cell (§3) | `G` for a coalition |
| `V` | a view (§2) | vulnerability `V(S∣H)` (§10.2) | `𝕍(S∣H)` |
| `D` | a history cell | relative entropy `D(·‖·)` (§10.1) | `D_KL(·‖·)` |
| `T` | cumulative cost `T(H)` (§5) | a transcript (§7.1, §17.3) | `X` for a transcript |
| `S'` | an arbitrary view (§7.1) | `S` is a target | `Q` |
| `b(h)` | baseline cell in README | `b(E∣H)` is log branch count | `C` |

The whitepaper's Appendix A gives this crosswalk.

## C. Wording and attribution

1. **"Bayes vulnerability [9]".** Smith (2009) defines *vulnerability*. The name *Bayes vulnerability* comes later, in the g-leakage line of work (Alvim et al. 2012; Alvim et al. 2020, *The Science of Quantitative Information Flow*). Suggest citing Smith for the quantity and Alvim et al. for the name. The whitepaper does this.
2. **KL direction in §10.1.** The note says "the KL divergence from the prior to the posterior in the convention D(posterior ‖ prior)". The convention is stated, so this is correct, but "from the prior to the posterior" alone reads the other way in much of the literature. Suggest "the relative entropy of the posterior with respect to the prior".
3. **Pointwise maximal leakage [11].** Checked: Saeidian et al. define `ℓ(X→y) = log max_x P(x∣y)/P(x)`. Under the conditional prior inside a baseline cell this is the log of Raspel's per-transcript lift. The claim is correct as written.
4. **§17.3 coarsening argument.** The informal argument (if a finer summary `U` is accepted, the actual transcript `T ⪯ U` is accepted) is correct for all four clauses. The whitepaper states and proves it as Proposition 4, since it is the soundness obligation for the proposed compiler.
5. **Stanford Encyclopedia entry [6].** The reference gives no author. The whitepaper's bibliography lists it under the encyclopedia's name. Please add the entry's authors before publication.

## D. Repository issues (outside the mathematics)

1. `README.md` links `paper/README.md` twice (lines 62 and 178, "paper build" and "Rebuild the paper"). The file does not exist.
2. `docs/checker.md` says to regenerate the paper with ReportLab 4.4.10 installed via `python3 paper/render.py`. `paper/requirements.txt` and `paper/figures.py` are untracked in the working tree, so a fresh clone cannot rebuild the paper yet.
3. There is no `LICENSE` file. The new README says a license has not been chosen.
4. Evaluation counts (3,375, 50,625, 210, …) are combinations enumerated inside tests, not test counts. The suite has 33 tests. The note is correct; the new README and paper keep the distinction explicit because readers conflate the two.

## E. Numbers recomputed

| Quantity | Value | Checked by |
|---|---|---|
| One reading: posterior, lift | 3/4, 3/2 | hand, `risk.measure` |
| Two fresh readings: posterior, lift | 9/10, 9/5 | hand, `raspel.py step` (rejects, witness `a`) |
| Information, one / two readings | 0.188722 / 0.331878 bits | `risk.measure` |
| One-guess success, both cases | 3/4 | hand (10/16 · 9/10 + 6/16 · 1/2) |
| Rare badge information | 0.011408 bits (binary entropy of 1/1000) | `risk.measure` |
| Rare badge lift | 1000 | `risk.measure` |
| Wallet totals | 1, log₂3 ≈ 1.585 | `raspel.py step` |
| Schedule example | rejected by `preserve team` at `a` | `raspel.py step` |
| `repair.flow` | step 1.585, deny NW/NE and budget, suggest `0 0 1 1` | `check.py` |
| Partitions of 4 worlds | 15; 15³ = 3,375; 15⁴ = 50,625 | arithmetic |

## F. Added in the whitepaper, for review

These are new and should be checked by the authors before they are relied on.

- **Remark 1** (verdicts are world-independent). Short argument, in §13.
- **Proposition 4** (acceptance is monotone under coarsening). Proof covers all four clauses.
- **Section 15** (type-and-effect design). Marked *Proposed*. The SEND and IF rules are a sketch; **Conjecture 1** (effect soundness for a first-order fragment) is unproven, and the IF rule's treatment of control-flow disclosure is deliberately conservative.
- **Open problems 1–6.** Framing only.

## E. Revision 1: engineering review of the whitepaper

Engineering reviewed the whitepaper itself, and a second reviewer read it independently. Their findings are corrected in place in revision 1 and marked "Revised" or "Shown false".

| # | Where | Finding | Correction |
|---|---|---|---|
| E1 | §15, IF rule and Conjecture 1 | `if s then send o "A" else send o "B"`: both constant sends induce the one-cell partition, so the rule predicts 0 bits while the transcript reveals `s`. Conjecture 1 is false as stated. | IF charges the condition to every observer in either branch's recipient set; constant sends add their recipient; omissions and termination are observations; pure conditionals keep labels. The revised conjecture stays unproved. Remark "The first IF rule was unsound" gives the counterexample. |
| E2 | Assumption A3, Remark 1 | "Except through declared views" lets a hidden flag choose between an allowed and a prohibited proposal; a visible verdict then reveals the flag. | A3 requires a world-independent schedule, or decisions in the transcript. Remark 1 proves the constant-verdict claim by induction and states the counterexample. |
| E3 | Proposition 4 | Hypotheses implicit; easy to misuse for adaptive requests. | Common baseline included in both views, same finite domain and positive measure; a sentence excludes adaptive requests. |
| E4 | §8, assumptions as axioms | "None survives their failure unchanged" overstates; the branching bound needs neither the store nor the schedule assumption. | Reworded. |
| E5 | §10, weights | Rescaling by zero or a negative integer is not allowed. | "Positive integer". |
| E6 | §10, Bayes and shared cause | Conditioning on zero-probability values or outputs is undefined. | Sum over values of positive prior; output of positive probability; conditional factor defined only on positive paths. |
| E7 | Example 7 and Appendix models | The rare badge was described as a thousand equal cases; the file has two worlds weighted 1 and 999. | Described as two weighted worlds, with the equivalent expansion noted. |
| E8 | Bibliography | The SEP entry was attributed to the encyclopedia. | Authors: Rendsvig, Symons and Wang. |
| E9 | §16 | The 33-test count is historical. | Labelled as the 0.3 suite; current tests are not counted. |

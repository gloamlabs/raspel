# Running the Raspel checker

[Back to Raspel](../README.md)

Run commands from the repository root.

## Run two processes against one history

Python 3.9+ and its standard library are enough. Run the following from the repository root in a POSIX shell. Each command starts a new process. Use a fresh directory each time you want to start a new experiment.

```sh
session=$(mktemp -d)
python3 raspel.py init examples/schedule.rsp "$session/schedule.sqlite"
python3 raspel.py step "$session/schedule.sqlite" building facilities
python3 raspel.py step "$session/schedule.sqlite" shift scheduler
python3 raspel.py status "$session/schedule.sqlite"
```

Facilities learns the building. The scheduler proposes learning the shift. Both individual policies allow the proposal. A reader who combines the records would learn the team, so the second step returns status 1. The status command confirms that only the first observation was recorded.

```text
shared | step 1.000 | total 2.000/2 bits | delta 1.000 | DENY preserve team failed: at a, support is ruled out
REJECTED | state unchanged
```

## Write a model

```text
worlds        a       b       c       d
view building north   north   south   south
view shift    day     night   day     night
view team     design  support support design

observer facilities budget 1
  allow building
  preserve team
observer scheduler budget 1
  allow shift
  preserve team
coalition shared facilities scheduler budget 2
  allow building shift
  preserve team
```

Each world is a feasible case. The columns must refer to the same cases for every recipient. An observer may start with one or more `knows` views. The default is a single undivided group of worlds. A `coalition` pools the baselines and histories of at least two distinct, previously declared observers. Declare every group you want checked. Only individual observers can receive a step.

Each release must pass every applicable check for the declared observers and groups.

| Rule | Requirement |
| --- | --- |
| `allow` | Worlds agreeing on baseline and permitted views must stay indistinguishable. Without an allowance only already known distinctions can pass. |
| `budget` | In each initial cell, the number of possible transcripts must stay at or below two raised to the integer budget. |
| `preserve` | Every originally possible value of each listed target must remain possible. To preserve pairs, declare one view of the pairs. This rule does not bound changes in probabilities. |
| `max_lift` | Bound each target posterior relative to its probability in the initial cell. The limit is an integer or a rational such as `3/2`, at least one. |
| `max_lift_robust` | Check the lift limit under every [allowed perturbation of the weights](robust-lift.md). |

The report gives the worst split of a current cell as `step`, the worst cumulative cost from the original baseline as `total`, and the increase in that total as `delta`. All three are measured in bits. A step can have positive cost with zero delta. Logs are for display. The budget decision uses integer counts.

## Weighted observations

Add `weights` after `worlds` with one positive integer per world to specify relative probabilities. All observers use this same measure, conditioned on their own starting knowledge. A lift policy requires explicit weights. Risk comparisons use exact fractions. The reported information is conditional mutual information in bits. The reported guess probabilities are optimal one-guess accuracy before and after the proposal.

In [the occupancy model](../examples/noisy.rsp), each noisy reading raises the probability of someone being home from 50% to 75% when positive. Two independent positive readings raise it to 90%. Both possibilities remain feasible and the two-bit branch cap passes. The linked group's lift of 9/5 exceeds 3/2. Replaying the first record does not draw a fresh sample.

```sh
python3 raspel.py init examples/noisy.rsp "$session/home.sqlite"
python3 raspel.py step "$session/home.sqlite" first meter
python3 raspel.py step "$session/home.sqlite" first meter
python3 raspel.py step "$session/home.sqlite" second display
```

The last proposal is denied. For the corresponding [typed program](../examples/programs/occupancy.ras), see the [compiler guide](../compiler/README.md). The finite compiler starts at the model baseline on each invocation, independently of these session files. The Rust [symbolic session checker](persistent.md) handles deterministic programs across calls using a separate history format.

## More experiments

Using the same temporary directory, run each group separately. The last step in each group is intentionally denied.

```sh
python3 raspel.py init examples/wallet.rsp "$session/wallet.sqlite"
python3 raspel.py step "$session/wallet.sqlite" adult app_a
python3 raspel.py step "$session/wallet.sqlite" adult app_a
python3 raspel.py step "$session/wallet.sqlite" at_least_21 app_b
```

The duplicate is free. Two linked age thresholds produce three possible answer pairs. The public reader has a one-bit budget.

```sh
python3 raspel.py init examples/sensor.rsp "$session/sensor.sqlite"
python3 raspel.py step "$session/sensor.sqlite" yesterday dashboard
python3 raspel.py step "$session/sensor.sqlite" yesterday dashboard
python3 raspel.py step "$session/sensor.sqlite" today dashboard
```

The same sensor at different times can reveal different facts. Each world here is a two-day trace. The model must include all feasible traces.

## State and limits

The session checker simulates proposals. It never sends data. It stores the original model and current partition labels for each individual in one local SQLite file. Group histories are derived. `init` refuses to overwrite a file. `step DATABASE VIEW RECIPIENT [RECIPIENT ...]` checks all scopes within a single write transaction. The process returns 0 on acceptance, 1 on rejection and 2 on an input or storage error. Denial leaves all participants unchanged.

Protect the database and diagnostics. They may contain sensitive labels. This experiment assumes a trusted database, complete observer lists and no observable side effects of rejections. Copies, restored snapshots, unmodeled communications and external sends are outside its guarantee. There is no automatic account linking, chain integration or distributed enforcement.

## Original one-shot checker

The earlier `.flow` format keeps the full proposal inside a file and can suggest local repairs for an authority violation. The session format uses `.rsp` files and supplies events on the command line. These formats are experimental.

Use Python 3.9 or newer. The checker and tests need only the standard library.

```sh
python3 check.py examples/dispatch.flow examples/uneven.flow
python3 check.py examples/deny.flow examples/repair.flow
python3 -m unittest discover -s tests -v
```

The first command passes. The second intentionally exits with status 1. Invalid input or an unreadable file gives status 2.

```text
worlds        NW NE SW SE
view zone     N  N  S  S
view gate     A  B  C  C

observer courier budget 1
  allow zone
  reveal gate
```

A northern courier can distinguish NW from NE by the gate code. The checker rejects the release and suggests classes `0 0 1 1`. Map A and B to one label and C to another before sending anything. In this example that preserves the authorized zone and satisfies the one-bit limit.

## What a public wallet reveals

Run `python3 check.py examples/linked-wallet.flow`. The final check intentionally fails. Two applications publish yes/no answers for the same person at the same reference date. A public reader can link both answers to one wallet in this model.

| Possible age | At least 18 | At least 21 |
| --- | --- | --- |
| Under 18 | No | No |
| 18 through 20 | Yes | No |
| 21 or older | Yes | Yes |

Each answer alone has two possibilities. Repeating the first answer still gives only two distinct transcripts. Publishing both answers creates three, so the joint cost is log2(3), about 1.585 bits. Both questions are authorized. Their combination exceeds the one-bit budget.

**Keep the original baseline.** Moving the first answer into `knows` and granting a new one-bit budget measures only what the second answer adds. That check passes. To enforce a cumulative limit across transactions, carry both the initial view and the releases forward. An observer's current knowledge alone cannot tell us how much of the original budget was spent.

This example assumes explicit results and a known link. It holds other observations constant. A protocol that publishes successful proofs only needs a separate model for absent transactions and what an observer can infer from them. The checker does not inspect a chain or infer wallet links.

## Reading a program

- `worlds` lists distinct possible inputs. Each `view` supplies one label per world in that order. The finite compiler binds input types before checking knowledge, permissions or retention. For an `Int` input, `01` and `1` denote one value. For a `Text` input they denote two IDs.
- Standalone tables can declare `view x:Int 01 1`, `view flag:Bool true false` or `view x:Text 01 1`. Use the bare name in rules such as `knows x`. The type must agree with any program input. Without a type, ambiguous decimal spellings in the same column stop the check. If a saved session has an ambiguous column, preserve its history and resolve the intended type before continuing. Never reset a disclosure budget to work around an error.
- `observer NAME budget B` starts an independent check with a nonnegative integer limit in bits.
- `knows` declares the initial view. `allow` declares the additional distinctions permitted. Both default to no distinctions. Place them before the first release.
- `reveal` lists proposed observations in order. The checker tests each prefix and stops at the first denial for that observer. For this original format, supply the pooled observations explicitly. Comments begin with `#`.

The step cost measures the largest number of new branches in any current cell, in log base two. The joint cost measures the whole transcript relative to the initial view. Decisions use integer counts. If two worlds agree on everything known and allowed, a release must also keep them together, even when the budget has room.

## Scope of the original checker

The checker assumes complete deterministic observations over a finite set. It cannot discover missing worlds, omitted side channels, or undeclared previous releases. It does not send data or enforce a running application. The suggested classes are local to one observer and may discard information the application needs. Treat the output as a development diagnostic with potentially sensitive world labels.

The core draws on [quantitative information flow](https://www.cambridge.org/core/journals/mathematical-structures-in-computer-science/article/abs/algebraic-foundations-for-quantitative-information-flow/B5AA66320F6695C262BE5F064A8D7F5D), [knowledge-based policies](https://www.cs.umd.edu/~mwh/papers/mardziel11beliefTR.html) and [Anosy](https://arxiv.org/abs/2203.12069). The [finite compiler](../compiler/README.md) infers output views for conditionals and pure functions and checks them against these rules.

To regenerate the paper with ReportLab 4.4.10 installed, run `python3 paper/render.py`.

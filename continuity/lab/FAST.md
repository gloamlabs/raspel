# Returning as soon as a disclosure quorum is ready

A trusted client wants to answer a question without waiting for a witness
that can hear the request and choose which response to withhold. The
[scheduler](../src/quorum/fast.rs) changes when work starts and when the
client stops waiting. It uses the existing ballots, authenticated records,
compare-and-set operations and cumulative disclosure policy.

## Try it

Call `with_fast_quorums()` on a `QuorumHistory` or `PredicateHistory` before
admission. The native bridge also accepts `RASPEL_FAST_QUORUM=1` in the
trusted host's environment. Browser requests cannot select the scheduler.
The default scheduler is unchanged. Explicit enrollment uses the original
full-roster collection even in fast mode.

## Why three quick reads alone are insufficient

Suppose witnesses A, B and C answer before D. A scheduler that permanently
chooses those three now depends on all three for every subsequent write.
C can acknowledge the prepare write and silently store the final accept
without replying. The caller has only two acknowledgments even if D is
healthy and a few milliseconds behind.

The fast client keeps D's read in flight. It starts a ballot after the
first three usable predecessors. D may join later if its authenticated
promise is lower than the selected ballot and its conditional write
succeeds. If D already promised this ballot or a higher one, the client
skips D. No client may overwrite a newer promise to get a faster result.

1. **Read.** Authenticate and decode before counting a record. Apply the
   per-position regression check. A cached record can supply an expected
   head, never an acknowledgment. A missing slot cannot create a new
   history during admission.
2. **Prepare.** Issue conditional promises to eligible positions. Freeze
   the first quorum of successful promises. Select its greatest accepted
   ballot and apply the checked transition exactly once.
3. **Accept.** Send that single proposal to the prepared positions.
   Late promises can receive the same proposal, encrypted separately per
   position. They cannot change the adopted parent or the decision.
   Return on the first quorum of distinct, successful accept writes.
4. **Recover.** Every other outcome with insufficient votes is unavailable.
   Late writes may still persist. The next caller must honor any adopted
   charge, including a charge whose original caller observed no answer.

The reply channel belongs to one attempt. A position has at most one
outstanding operation. Its pending deadline survives a change of phase.
A busy worker cannot be replaced or given another operation until it
returns. A reply to an abandoned attempt has no route into a later attempt.
The optional cache retains only accept records acknowledged before return.

## Safety argument

Let P be the frozen prepare set of a new proposal c, and A the accept set
of any lower authorized proposal b. For n = 3f + 1 and q = 2f + 1,

    |P ∩ A| ≥ |P| + |A| − n ≥ 2q − n = f + 1.

At most f positions may ever behave arbitrarily within the history. At
least one member of this intersection is correct. It accepted b before
promising c, since a promise at c would prevent that lower acceptance.
It preserves an accepted ballot at least as high as b. The highest accepted
ballot in P therefore preserves b by the [ordering argument](../QUORUM.md).
A future proposal must in turn intersect the actual accept set of c.
Its members can differ from P. This argument requires one immutable
proposal per ballot, even when a later reply contains another history.

The [bounded model](../tests/quorum_model.rs) permits correct members to
promise after a proposal is fixed. Such promises can enable acceptances but
can no longer modify the proposal. With three racing ballots, the search
covers 45,420 labeled states for 3 of 4 and 29,688,320 labeled states for
5 of 7, using symmetry reduction. Reducing either threshold by one must
produce a counterexample. This model abstracts away the Rust implementation,
cryptography, disks and transport.

## What still takes time

If only two of four positions reply in the accept phase, the client must
wait for a possible third vote or fail closed at the deadline. Silence
is indistinguishable from delay before that deadline. Races, outdated
cache entries, busy workers and higher promises may cause unavailability
even when enough machines are running. The caller gets no automatic retry.
A denial needs the same quorum as approval. A block supplies neither.

The guarantee covers the [existing threat model](../QUORUM.md). The host
controls input identity, recipient routing and delivery. The faster schedule
changes traffic timing and which positions receive work. Neither schedule
hides participation or timing. The diagnostic masks are private to the host
and describe processed responses only. A missing bit cannot identify a liar.

## Matched comparison

From `continuity/`, use the [lab prerequisites](BYZANTINE.md#reproduction).

```sh
cargo test --locked --release --features fault-lab
cargo build --release --locked --features fault-lab --bins
RASPEL_LAB=fast python3 lab/regions.py local
cargo build --release --locked --bins
```

The [hosted workflow](../../.github/workflows/regions.yml) selects the fast
comparison on `test/byzantine`. Both schedulers run inside the same bridge
binary, with the same four workers, the same 1 MiB capacity and the same
five-second RPC and six-second phase deadlines. Each scheduler uses its own
new synthetic history in every rotation. The baseline goes first in slots
0 and 2, the fast scheduler in 1 and 3. Each of the 80 decisions starts a
fresh bridge process. No encrypted cache is enabled.

The [schedule](fast.py) independently assigns the dishonest role to each
position. After a stale-majority and corruption test, the fixture holds
one response for seven seconds in each phase. The read and prepare cases
ask for an exact repeat. The accept case asks a conflicting question.
The final fault combines an unacknowledged acceptance for a new subject
with an offline honest member. The caller must block, then deny a different
question and allow an exact repeat after recovery.

Times start before bridge launch and end at process exit. Enrollment, fault
configuration and draining the previous relay stream between tests are
outside the timer. These numbers describe latency for isolated decisions.
They cannot predict sustained throughput or latency for back-to-back calls
on a busy connection. Worker logs confirm fixture actions. A scheduled
fault may finish after the client returns.

```sh
gh run view "$RUN_ID" --attempt "$ATTEMPT" --log | python3 lab/check_fast.py
```

## Recorded runs

### Three-region placement

[Attempt 1](https://github.com/gloamlabs/raspel/actions/runs/51137156123/attempts/1)
at `3145462` completed all 80 expected decisions and 88 fault events.
Slots 2 and 3 both ran in Azure northcentralus. The checker rejected the
placement and we kept the [measurements](fast-three-regions.json) separate.
All five cleanup steps succeeded and no temporary artifacts remained.
Checks against edited copies of this log rejected a changed verdict,
a missing event, a different record size, a missing shutdown, a switched
scheduler and an unconfirmed control.

[Attempt 2](https://github.com/gloamlabs/raspel/actions/runs/51137156123/attempts/2)
stopped after 30 correct decisions. The next history failed the lab's
check for exactly three enrollment streams per worker. All slots logged
their first three streams. An outstanding fourth-position request from
the prior trial could enter the new count. The log did not identify the
exact extra request. No timing from this attempt contributes to the table.
All five cleanups succeeded and temporary artifacts were removed.

The updated harness waits on the per-witness relay lock and a WebSocket
ping response after each trial, outside the measured interval. This lets
pending streams drain before switching fault modes or resetting counters.
It retains the exact enrollment check and logs counts on failure. The
Rust binary and quorum rules are unchanged.

### Incomplete four-region trial

[The first run with the drain step](https://github.com/gloamlabs/raspel/actions/runs/51140225395/attempts/1)
placed the witnesses in us-west-2, centralus, northcentralus and eastus.
The baseline returned BLOCK after 11,238.7 ms for the withheld accept
case. We expected DENY. No answer was delivered, but the baseline failed
the availability check. The logs do not establish the cause. This attempt
stopped at call 7, before the fast scheduler ran. Its measurements are
excluded from the paired comparison. All cleanup steps succeeded and
the temporary artifacts were removed.

### Four regions with one unconfirmed event

[Attempt 2](https://github.com/gloamlabs/raspel/actions/runs/51140225395/attempts/2)
used Azure westus2, eastus, westus and northcentralus with the client in AWS
us-east-1. All 80 decisions matched. The strict checker rejected the run
because worker 1 logged only 21 of its 22 expected events. The fast
withheld-accept fixture was activated, but the witness did not log an
acceptance before the next fault began. Early completion could explain
this result. The logs cannot establish the cause. The separate
withheld-accept-plus-outage event was confirmed.

We kept the [raw observations](fast-results.json) separate. Dropping
both timings for the unconfirmed pair leaves three matched pairs for the
withheld accept and four for each other case. All five jobs and cleanup
steps completed and the temporary artifacts were removed.

### Second four-region comparison

[Attempt 3](https://github.com/gloamlabs/raspel/actions/runs/51140225395/attempts/3)
at the same revision placed the witnesses in AWS us-west-2 and Azure
westcentralus, westus3 and southcentralus. The client shared the Oregon
region with slot 0 on a different worker. All 80 verdicts matched.
Worker 0 had no confirmed fast prepare or fast accept delay. Worker 2
had no confirmed fast accept delay. That leaves 85 of 88 fixture events.
The strict checker rejected this trace too. All five jobs cleaned up
successfully and temporary artifacts were removed.

### Matched observations from attempts 2 and 3

The [data](fast-results.json) contain all 160 calls. We compared the
same case and witness position within each attempt. We removed both
scheduler timings for each of the four unconfirmed injections, leaving
76 pairs. The [paired analysis](matched.py) checks states and events
between successive fixture commands, separately from the strict pass
criterion. These are exploratory results. Exclusion can bias the
timings because a fast decision may finish before a spare stores a write.

| Case | Pairs | Baseline median, ms | Fast median, ms | Baseline ÷ fast |
| --- | ---: | ---: | ---: | ---: |
| Lying acknowledgment | 8 | 1705.45 | 1825.25 | 0.93× |
| One current honest copy | 8 | 2169.95 | 2258.50 | 0.96× |
| Invalid plus outage | 8 | 669.20 | 588.15 | 1.14× |
| Healthy repeat | 8 | 2242.65 | 1643.55 | 1.36× |
| Withheld read | 8 | 6858.65 | 1974.90 | 3.47× |
| Withheld prepare | 7 | 6937.70 | 2108.80 | 3.29× |
| Withheld accept | 5 | 6991.30 | 2465.50 | 2.84× |
| Withheld accept plus outage | 8 | 6843.35 | 6785.20 | 1.01× |
| Changed after recovery | 8 | 2580.30 | 2038.55 | 1.27× |
| Repeat after recovery | 8 | 1968.05 | 1670.00 | 1.18× |

The largest improvement came from removing an unnecessary read timeout.
The baseline was faster for the false acknowledgment and stale-majority
cases. With two timely accept votes the system still had to wait for
a possible third response. All 16 combined outage trials blocked and all
16 changed requests after recovery were denied.

To reproduce the paired comparison from this directory while the logs
remain available, run

```sh
tmp=$(mktemp -d)
for attempt in 2 3; do
    gh run view 51140225395 --attempt "$attempt" --log > "$tmp/$attempt.log"
done
python3 matched.py "$tmp/2.log" "$tmp/3.log"
```

The runner logs occasionally label every step of a job as UNKNOWN STEP.
The log reader uses the runner provisioner group and exact test command
group to identify those sections. No missing event is inferred.

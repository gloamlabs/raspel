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

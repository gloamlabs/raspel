# Disclosure quorums

A wallet asks whether 5,000 remains after paying a fee of 100. A later request changes the fee to 101. Each question is individually safe under the [example policy](../examples/fees/fees.rpl). Together, a yes and a no reveal that the balance is exactly 5,100. A device failure between the questions must never erase the first answer.

`QuorumHistory` orders **permission to disclose** across trusted clients. Each client verifies the candidate and computes its cumulative disclosure locally. Independent witnesses store randomized ciphertexts and apply conditional updates. They never execute the private program or vote on its meaning.

This is an experimental, permissioned protocol for fixed inputs. It has no public ledger, transferable quorum certificate, membership changes or guarantee against a compromised client. The ordering argument has a machine-checked abstraction. Its connection to the implementation remains informal. This implementation has not had an independent audit.

## Try it

From the repository root run

```sh
cargo run --manifest-path continuity/Cargo.toml --locked --example quorum
cargo test --manifest-path continuity/Cargo.toml --locked --test quorum
```

The [demo](examples/quorum.rs) uses four synthetic SQLite databases. The first release reaches witnesses 0, 1 and 2. Witness 0 then loses its copy, witness 1 goes offline and witness 3 returns empty. Only witness 2 remembers the disclosure among the three reachable witnesses. The second release is denied. With only two online the client blocks. A safe repeat succeeds after reconnection.

The [tests](tests/quorum.rs) also exercise a real cluster of four local stdio child processes, late writes, missing acknowledgments, different outage sets, forged revisions, hung transports, dishonest acknowledgments and replay. Separate processes on one computer share a failure domain. Deployments require independent operators and storage.

## Deriving the threshold

Let n be the fixed membership, f the maximum number of Byzantine members over the lifetime of a history and q the required votes. Every two quorums overlap in at least 2q − n members. To force an honest intersection require 2q − n > f. To make progress with f silent members require q ≤ n − f. Combining those inequalities gives n > 3f. We use the smallest roster and quorum that satisfy both.

| Members n = 3f + 1 | Required q = 2f + 1 | Fault bound f | Minimum intersection |
|---:|---:|---:|---:|
| 4 | 3 | 1 | 2 |
| 7 | 5 | 2 | 3 |
| 10 | 7 | 3 | 4 |
| 13 | 9 | 4 | 5 |
| 16 | 11 | 5 | 6 |

**Safety** requires at most f members ever behave arbitrarily, including losing or restoring accepted state. Other witnesses may be temporarily unreachable, provided their state survives. **Progress** requires a stable timely quorum through all phases, working storage and randomness, and eventual freedom from competing writers. For four members, one liar plus one silent member can stop progress. One liar plus one silent member cannot force an unsafe release under these assumptions. Membership and thresholds never shrink during an outage.

The design draws on [Malkhi and Reiter's Byzantine quorum systems](https://people.cs.umass.edu/~arun/cs691ee/reading/BQS97.pdf) for authenticated data held by faulty storage and [Lamport's Paxos Made Simple](https://lamport.azurewebsites.net/pubs/paxos-simple.pdf) for promises and adoption. Raspel's trusted proposers extend a cumulative disclosure partition. It does not implement general-purpose Byzantine state machine replication.

## One transition

A **ballot** orders attempts across devices. It contains a 64-bit counter and a fresh 192-bit random tie breaker. Ballot uniqueness depends on trustworthy OS randomness across devices and restores. A **logical revision** counts transitions on the adopted history, including denials and possibly unused charges. A **physical revision** counts successful writes at one witness. Physical revisions can differ across witnesses. Neither revision selects a winner.

1. **Read.** By default, contact the whole roster. With the optional encrypted cache, read only the missing positions. Authenticate each record before interpreting its contents. A missing slot is an empty participant only if this client has never observed a head at that position. Exclude [regressions](#when-a-witness-contradicts-itself). Malformed responses, failed requests and timeouts contribute no vote. Require at least q usable replies. Enrollment refuses an observed accepted history. Ordinary admission requires an existing accepted history.
2. **Prepare.** Pick a ballot above every authenticated promise read. At each member, conditionally replace the exact observed head with a fresh encryption of that promise and the member's previous accepted ballot and checkpoint. Empty slots use create-only insertion. If the read was stale the compare-and-set fails. Require q successful writes. Only those members participate in the next phase.
3. **Adopt and check.** Among the promises used to form the proposal select the greatest authenticated **accepted ballot**. A single such record can carry the only surviving evidence of a prior release in this quorum. Check the independently verified candidate against that checkpoint using [partition composition](../proof/COMPOSITION.md). On refusal retain the old partition. Explicit enrollment alone may start without an accepted value.
4. **Accept.** Encrypt the resulting checkpoint separately for each prepared member. Replace only the exact promise head, including its nonce. A concurrent higher promise invalidates that write. Require q acknowledgments for this attempt before returning a decision. Only an approved join returns the borrowed, verified Wasm bytes to the trusted host.

No majority vote over decrypted values occurs. An accepted proposal with lost acknowledgments can be adopted even when the original requester received no approval. Recovery may therefore consume unused budget. Rechecking a candidate does not replay earlier programs. A returning member catches up through the same two conditional writes.

## Why two approved histories cannot fork

Let K(b) be the partition in a proposal at ballot b. Write K₂ ⪰ K₁ if K₂ preserves every distinction in K₁ for every tracked observer and coalition. A join refines K or leaves it unchanged. A refusal retains K.

Fix a ballot b acknowledged by an accept quorum. Consider any higher ballot c for which a trusted client produced an accept record, even one that failed to reach quorum. The prepare quorum for c and the accept quorum for b share at least one correct witness w.

* Witness w must have accepted b before promising c. Otherwise the promise at c would have changed the head and prevented that acceptance of b.
* Consequently the accepted ballot retained by w at prepare time lies in [b, c). Later promises never discard the last accepted value. Every correct conditional write strictly raises the promise or accepts the just-promised ballot.
* The client at c selects the maximum authenticated accepted ballot from its successful prepare set. Its selected ballot d therefore satisfies b ≤ d < c. A liar can replay a real unconfirmed proposal. Client-only authentication binds it to this roster, slot and session. Trusted clients produce accepted records only after a prepare quorum, so the same argument applies to d.
* By induction over ballots, K(d) ⪰ K(b), and the verified transition gives K(c) ⪰ K(d). Unique ballots and one intended value per ballot exclude conflicting equal-ballot proposals.

Two approvals are thus ordered by refinement even when their responses arrive out of order. This covers deterministic answers on the same fixed data. Actual execution, slot routing, input identity, side channels and all access paths remain host responsibilities.

## Ordering beyond three ballots

Run `python3 continuity/model/check.py` with Z3 installed. The [Horn clauses](model/ordering.smt2) express three obligations without a roster-size or ballot-count cutoff. Positive integers model the order of any finite sequence of distinct ballots. Pick any lower decision b, higher proposal c and one arbitrary fact established by b.

1. Count distinct votes. If every common voter were faulty, the union of the two successful sets would exceed the roster.
2. Choose a correct common voter. Its promise and acceptance transitions record the value reported at c even when the acknowledgment at b arrives late. Whenever both events occur, the reported acceptance is at least b and below c.
3. Follow the selected predecessor. It must rank at least as high as that report. Give all earlier proposals below b permission to lack the chosen fact. An authenticated proposal at b includes it, and every later proposal inherits the selected predecessor's facts. The model asks whether a proposal above b can ever lack the fact.

Z3 reports `unsat` for the combined bad state. Five negative controls must each produce `sat` by shortening either quorum, losing a prior acceptance, selecting stale history or discarding an inherited fact. CI rejects timeouts and unknown answers.

This proves properties of the abstract rules only. It relies on distinct authenticated members, unique ballots, durable conditional writes, trusted proposers, a correct monotone join and a fixed fault set. It does not prove the Rust code implements those rules, prove the cryptography, establish progress or model side channels. The separate bounded explorer below exercises competing proposals and actual voter combinations.

## Bounded check of the ordering argument

The [executable model](tests/quorum_model.rs) explores three ordered ballots with one or two arbitrary witnesses. Faulty members may acknowledge every write, hide state or replay any previously issued lower proposal. The model enumerates successful prepares and accepts by correct members in any order. Each proposal adds a distinct symbolic fact. For each lower ballot that can collect a quorum, every higher issued proposal must contain its entire ancestry.

| Votes in each phase | Arbitrary members | Symmetry classes checked | Labeled states represented |
|---|---:|---:|---:|
| 3 of 4 | 1 | 5,965 | 31,308 |
| 5 of 7 | 2 | 182,881 | 14,828,160 |

The checker groups states that differ only by renaming correct witnesses. Each witness carries its whole voting history across all three ballots when renamed. This preserves which members were present in both quorums. Counting distinct permutations of each class recovers the number of labeled states represented. For four witnesses the test also explores all labeled states directly and checks that the totals agree.

No ancestry violation appeared in either bounded model. Reducing just the prepare threshold by one produced a counterexample, as did reducing just the accept threshold. The [Rust integration test](tests/quorum.rs) simulates seven members with two dishonest witnesses. When the reachable members change, four stale records and a single current one still lead to denial of the incompatible answer.

The model abstracts away failed writes, deadlines and cryptography. These results cover a finite abstraction. They do not establish correctness of unbounded executions or the RPC implementation.

```sh
cargo test --manifest-path continuity/Cargo.toml --locked --test quorum_model -- --nocapture
```

## Using the Rust API

Provision one independent [credential and authenticated transport](README.md#host-integration) per member. Save the ordered credentials outside the rollback domain before the first release. All devices must use those same bindings. The constructor accepts 4 through 16 members in the sizes listed above. It rejects duplicate database IDs, handles or encryption keys. The operator must ensure independent placement and pin the server identities.

```rust
use raspel_continuity::{Candidate, QuorumHistory, Witness};
use std::time::Duration;

// endpoints is a Vec<Box<dyn Witness + Send>> in the pinned key order.
let mut history = QuorumHistory::new(&keys, "wallet", endpoints, Duration::from_secs(5))?;
let candidate = Candidate::verify(policy, expected_source, &module, &proof)?;
// Use history.start(&candidate) only for explicit first enrollment.
let charged = history.admit(&candidate)?;
execute_on_bound_inputs_and_route_declared_slots(charged.module())?;
```

Each client permits one outstanding RPC per member. A round waits for responses or its deadline. When an RPC outlives that deadline, later rounds skip the busy position until the call finishes. This avoids repeatedly waiting behind a stalled transport. Every skipped position counts as unavailable, and the threshold stays fixed. Responses are attributed to the pinned position through a fresh local channel per round. Each transport must independently authenticate both peers, preserve integrity and secrecy, restrict write access to trusted proposers and enforce I/O deadlines. The [stdio protocol](src/wire.rs) alone supplies no transport authentication. A hung system call can retain a worker until the transport closes. A late write can still consume budget, but its response cannot vote in another round.

On any error withhold execution. On `NoQuorum` retry admission with a new ballot after connectivity or contention improves. Reconnect failed transports using the identical roster. Never generate fresh credentials, lower the threshold or switch to another history mode. A partially completed first enrollment can leave a charge. Investigate missing history separately. There is no migration from single, paired or browser-only sessions in this release.

The [wire replay test](tests/quorum.rs) substitutes the prepare acknowledgment's request ID, revision and nonce one at a time after the accept write completes. Each mismatch invalidates the stream and contributes no vote. After reconnection the stored charge still counts. These checks catch replayed or misdirected replies. A dishonest member can still echo the expected fields without writing anything, which is why the protocol requires an honest quorum intersection.

### Reconnect one member

After a broken stream, the host can authenticate a new connection to the same pinned authority and attach it to the existing session.

```rust
history.reconnect(pinned_database_id, Box::new(raspel_continuity::Channel::new(reader, writer)))?;
let charged = history.admit(&candidate)?;
```

Use the database ID saved at provisioning. Verify the remote server identity before passing the stream to Raspel. The reconnect call only installs a transport. It has no network handshake or vote of its own. An unknown ID returns `Invalid`. An outstanding RPC, even one whose caller has timed out, returns `Unavailable` until the transport finishes or closes. A failed replacement leaves the old worker in place.

The roster, threshold, handles and keys stay fixed. Only the reconnected member's cached ciphertext is discarded, forcing a read on the next attempt. That member can contribute a vote only after a live conditional write. A stale database can catch up under the normal quorum rules. No interrupted operation is automatically replayed. The [process test](tests/quorum.rs) stops two witnesses, recovers one in place, and checks that the recovered quorum still denies an incompatible answer.

### Reuse encrypted predecessors

For a long-lived client with little write contention, enable the cache when creating the session.

```rust
let mut history = QuorumHistory::new(&keys, "wallet", endpoints, timeout)?
    .with_encrypted_cache();
```

After a successful accept quorum the client keeps its own encrypted outgoing records for the acknowledging positions, at most one per member in memory. This applies to both approvals and denials. The next admission consumes these records, authenticates them again and reads any missing positions normally. Enrollment always performs the full read. No cached record grants permission to execute.

A cached record predicts an earlier head. A successful prepare still requires a live conditional write against its exact revision and nonce. For a correct member that succeeds, the cached predecessor must have remained current until the write. The same promise and intersection argument applies. A concurrent writer can invalidate enough predictions to produce `NoQuorum`. An unsuccessful round discards all predictions. The next attempt reads the full roster. Clients that frequently contend may prefer the default mode.

The memory cost is about 1 MiB per member. Witnesses can see when a read is skipped and infer reuse of a session. Both decision paths preserve the same two padded writes and both require fresh prepare and accept quorums. The cache is opt-in and needs no changes to the server or database.

## Privacy and cost

Each witness sees its own stable random handle, database identifier, local revision and nonce, request types, traffic volume and timing. Distinct random keys, nonces and handles prevent direct ciphertext matching across witnesses. Operators can still correlate connections and timing. Malicious behavior can cause outages or conservative overcharging. The protocol does not hide participation, provide anonymity or make the host constant-time.

The client uses the existing [XChaCha20-Poly1305 implementation](https://docs.rs/chacha20poly1305/0.10.1/chacha20poly1305/) under a separate quorum domain. Associated data locally binds the ordered database IDs and handles, member index, session ID and physical revision. The ciphertext includes the promised and accepted ballots, logical revision and checkpoint. The 72-byte header leaves **1,048,504 bytes** for a summary. A larger join is refused. When storage succeeds, both approval and denial use the same sequence of padded writes. Invalid candidates and unavailable quorums can stop earlier.

By default, each reachable, initialized witness transfers one read and two writes of 1,048,596 ciphertext bytes apiece per normal attempt. Four healthy witnesses transfer about 12 MiB plus framing. Storage is one current record per member per handle. The verifier retains the existing bounds on symbolic regions and composition work. This version favors simple traffic padding over bandwidth efficiency.

### Measure admission traffic and latency

The [synthetic benchmark](examples/quorum_bench.rs) runs the RPC codec over local Unix sockets with one temporary SQLite database per member. It counts actual bytes in each direction at the client, including RPC framing. Every reachable member must transfer the same number of bytes in each direction across both outcomes. The timer covers `admit`, including encryption, the communication rounds and SQLite commits. Setup, certificate generation, independent verification, enrollment and a warm-up pair are excluded.

```sh
cd continuity
cargo run --locked --release --example quorum_bench -- 20 4
cargo run --locked --release --example quorum_bench -- 20 7
cargo run --locked --release --example quorum_bench -- 20 4 --cached
cargo run --locked --release --example quorum_bench -- 20 7 --cached
```

The first argument is the number of measured pairs and the second is the roster size. Each pair repeats the safe query and attempts the incompatible query in alternating order. The harness verifies the decision and checks the logical revision on approvals. CI runs one pair per mode and checks the exact byte counts against the RPC format without imposing timing thresholds.

One local comparison on an Apple M5 Pro running macOS with Rust 1.97.1, release build, all members healthy, 20 samples per row. The values are nearest-rank percentiles. Bytes are totals per admission across the roster. The cache is warm for every measured cached admission.

| Votes | Cache | Decision | Sent bytes | Received bytes | p50 ms | p95 ms |
|---|---|---|---:|---:|---:|---:|
| 3 of 4 | Off | Allow | 8,390,504 | 4,195,224 | 109.149 | 120.050 |
| 3 of 4 | Off | Deny | 8,390,504 | 4,195,224 | 104.933 | 117.910 |
| 3 of 4 | On | Allow | 8,390,096 | 560 | 110.051 | 122.930 |
| 3 of 4 | On | Deny | 8,390,096 | 560 | 104.175 | 119.897 |
| 5 of 7 | Off | Allow | 14,683,382 | 7,341,642 | 222.850 | 284.958 |
| 5 of 7 | Off | Deny | 14,683,382 | 7,341,642 | 235.328 | 282.300 |
| 5 of 7 | On | Allow | 14,682,668 | 980 | 207.100 | 239.287 |
| 5 of 7 | On | Deny | 14,682,668 | 980 | 213.771 | 229.011 |

Four warm entries removed one round and reduced traffic from 12,585,728 to 8,390,656 bytes per admission, about one third. Local median approval latency was slightly higher with four witnesses and lower with seven. The bandwidth reduction does not guarantee a latency improvement.

This measures a single host and filesystem. WAN latency, transport encryption, contention and operator failures are outside the experiment. Equal byte counts do not imply indistinguishable timing. Small sample counts make the tail estimates sensitive to individual runs.

### Client processing cost

The client can authenticate or encrypt independent records in parallel. When at least two processors are available, the calling thread and one scoped helper each process part of the batch. Results retain their original positions. Both parts finish before the next RPC phase starts. The same authenticated record format, padding and vote thresholds apply. The witness transport workers still receive only opaque records. A failure to start the helper blocks the operation.

A second comparison used the same machine, compiler, fixture and sample count as above. It compared the serial client at `bf39620` with the two-thread implementation, both with a warm cache. The four-member run measured parallel first and the seven-member run measured serial first. Each cell shows p50 / p95 in milliseconds.

| Votes | Decision | Serial | Two threads |
|---|---|---:|---:|
| 3 of 4 | Allow | 101.073 / 111.934 | 92.995 / 100.078 |
| 3 of 4 | Deny | 99.980 / 114.319 | 94.961 / 103.802 |
| 5 of 7 | Allow | 211.851 / 242.865 | 192.894 / 227.911 |
| 5 of 7 | Deny | 211.103 / 231.146 | 199.874 / 228.228 |

Wire counts were unchanged. This experiment measures elapsed time for one client. It does not establish lower CPU usage or higher throughput under concurrent load.

## When a witness contradicts itself

There are three separate questions for each position.

1. **Authenticity.** Can the trusted client authenticate this record for the exact roster, position, history and physical revision? A modified ciphertext supplies no predecessor.
2. **Continuity.** Has this client already seen evidence inconsistent with the reply? A previously valid record can still be old.
3. **Agreement.** Which positions actually acknowledged this attempt? A correctly formed acknowledgment can come from a witness that discarded the write.

The client now remembers one head per position, including successful writes
from a round that fell short of a quorum. Let the remembered head at i be
Fᵢ = (r, n), the physical revision and nonce. With no previous head the
client may accept an authenticated record or an empty slot. Once Fᵢ exists,
the only usable responses are that same head or an authenticated record at
a greater physical revision. An empty slot, an older head or a different
nonce at r is a regression. Failed authentication never moves Fᵢ. An
acknowledged conditional write supplies the exact outgoing head even when
another position fails. Timeouts supply no evidence of absence.

This rule can only remove a candidate vote. It never promotes a head to an
accepted ballot. A correct append-only store cannot regress, so under the
model the additional check excludes only positions that violated the
storage contract. Reported contradictions can also result from operator
mistakes. The check neither identifies intent nor proves misbehavior to
third parties.

The [Rust implementation](src/quorum.rs) uses fixed-size masks for usable
predecessors, prepare acknowledgments and accept acknowledgments. Each bit
is one pinned position. Every phase needs at least 2f + 1 distinct bits.
Only prepared positions receive accept writes. The trusted host can inspect
`QuorumHistory::last_report()` or `PredicateHistory::last_report()` for
these masks, invalid records and regressions. They describe the most recent
transition attempted. A failure before a transition starts does not reset
the previous report. Keep this metadata local. Only the actual admission
result can authorize disclosure.

The head memory lasts for the lifetime of the Rust history, including
transport replacement. It is independent of the optional encrypted cache.
It does not persist across process restart. A fresh client, including each
one-request native bridge invocation, still relies on the original honest
intersection and ballot adoption rules. A false acknowledgment that is never
contradicted may remain undetectable.

### A stale majority with one honest current record

Suppose W0 lies, W1 and W2 store a charge, and W3 is offline. The first
accept set is {0,1,2}. W1 then goes offline and W3 returns. A new client
reaches {0,2,3}. W0 and W3 have only enrollment. The client must follow
W2's higher accepted ballot even though two records agree on the older
state. If the same client already saw W0 acknowledge the charge, W0's
contradiction can instead leave only two usable positions. The safe outcome
then is unavailability. Neither path permits the incompatible disclosure.

An absent acknowledgment after storage is an ambiguous result. A later
client may have to honor the charge even if the earlier caller received
nothing. A timeout never authorizes a release or justifies a smaller quorum.
See the [fault experiment](lab/BYZANTINE.md) for the synthetic schedules.

## Fast admission

The [opt-in scheduler](lab/FAST.md) starts the next phase as soon as it
has a validated quorum. Spare positions can still catch up. The first
prepare quorum fixes one proposal for the entire ballot. Every approval
and every policy denial requires a full accept quorum.

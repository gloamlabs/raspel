# Faulty witnesses over authenticated connections

The experiment asks whether a dishonest storage member can make a second
client forget a prior disclosure. It uses the Rust bridge, TLS
codec, SQLite store and predicate policy. A separate [Rust fixture](fault.rs)
implements the same witness trait. Only the opt-in `fault-lab` build creates
that executable. The test adapter selects a fixed fault at process startup.
There is no fault command in the production protocol.

## Assumptions

There are four pinned positions, three required votes per phase and at most
one faulty position over the entire lifetime of each history. Correct members
preserve linearizable conditional writes through service restarts. Trusted
clients keep the roster, input binding and private keys fixed. Each new
experiment uses new synthetic handles and keys so that each position can take
its turn as the sole liar. Moving the fault from one member to another within one history
would violate the fault bound.

The [ordering argument](../QUORUM.md) applies to trusted clients with
Byzantine storage. The experiment tests selected executions and cannot
establish the assumptions or prove an arbitrary implementation secure.

## One rotation

Call the liar L. Positions A, B, C follow L in cyclic order. All four first
enroll the same empty history. The table uses a new bridge process for each
decision. In the extra probe between the first two rows, a single Rust
client also makes two calls through the same pinned roster.

| Situation | Expected result | Reason |
| --- | --- | --- |
| C offline, L acknowledges without storing | ALLOW | A and B durably remember the first allowed predicate |
| C returns, A offline, L replays enrollment | DENY | B carries the only current accepted history among L, B, C |
| A still offline, L changes a ciphertext byte | BLOCK | Only two predecessors validate |
| A returns, L still corrupts its record | DENY | Three valid members retain the charge |
| L pretends its slot is empty and acknowledges without storing | DENY | A missing slot cannot reset a history |
| L persists the promise and withholds its response | ALLOW | Three timely members authorize an exact repeat |
| A offline, L persists acceptance for a fresh subject but withholds the response | BLOCK | Two timely accept acknowledgments cannot authorize delivery |
| All return, a changed predicate for that fresh subject | DENY | The earlier unacknowledged acceptance still counts |
| Exact repeat after recovery | ALLOW | Recovery retains the charged predicate |

**Long-lived probe.** With C still offline after the first row, the Rust
client charges a separate synthetic subject. L claims both writes succeeded.
On the next read L again supplies its authentic enrollment record. This
contradicts its acknowledgment. The client must report precisely L in the
regression mask, retain only A and B as usable predecessors and return
`NoQuorum` before prepare. The next fresh client has no remembered head
and must use the highest accepted ballot returned by the prepare quorum.

**Response semantics.** DENY is a bound negative policy answer. BLOCK
means that no answer was authorized. A missing acknowledgment does not
prove that a write failed. The withholding fixture waits seven seconds
after SQLite reports success. The bridge's normal RPC deadline is five
seconds. One slow member can still impose latency. Timings include network
and relay overhead.

## Reproduction

Use Python 3.10 or later, OpenSSL 3 or later and `websockets==15.0.1`
in a disposable virtual environment. From `continuity/` run

```sh
cargo test --locked
cargo build --locked --release --bins --features fault-lab
RASPEL_LAB=byzantine python3 lab/regions.py local
```

The default local build pads each snapshot to 1 MiB. To reproduce the
compact fixture used on hosted runners, run the following commands.

```sh
RASPEL_LAB_4K=1 cargo build --locked --release --bins --features fault-lab
RASPEL_LAB=byzantine python3 lab/regions.py local
cargo build --locked --release --bins --features fault-lab
cargo build --locked --release --bins
```

The compact fixture requires both compile-time switches. It pads every
snapshot to 4096 bytes and uses 4116 bytes of ciphertext per record.
It has a smaller capacity and separate wire magic, ALPN and authenticated
domains. The quorum rule, encryption and RPC deadlines are unchanged.
The final two commands restore the default binaries. A compact run cannot
validate full-size throughput, latency or availability.

The [original runner workflow](https://github.com/gloamlabs/raspel/blob/a1e778f/.github/workflows/regions.yml) selected this suite on `test/byzantine`. The branch now runs the [paired scheduler benchmark](FAST.md). Use the [network lab instructions](../NETWORK.md)
for the trust boundary and placement limitations. Public relay metadata
and synthetic certificate pins are temporary. Private keys stay on their
respective machines. The relay sees connection metadata and can interrupt a test.

Check all five job conclusions and cleanup steps, then inspect the logs.
Set `PROFILE` to `default` or `compact` for the corresponding build.

```sh
gh run view "$RUN_ID" --attempt "$ATTEMPT" --log | python3 lab/check_faults.py --profile "$PROFILE"
```

The checker compares all 36 fresh-client decisions, the four long-lived
probes, the worker-side sequence of 68 fault events and the stop and
restart controls. It requires distinct witness worker IDs and distinct
region labels. Verify geographic locations in provider tables. A provider
assigns the runners anew each time. The fixture logs provide test evidence. They cannot prove that a remote
operator behaved honestly.

## Four-region measurements

### Default records

The [full-size run](https://github.com/gloamlabs/raspel/actions/runs/51124352404/attempts/1)
on 22 December 2026 at `a1e778f` used the default 1 MiB capacity and
1,048,596-byte ciphertexts. The client was in Azure westus3 (Phoenix).
GitHub assigned each witness a distinct worker ID and
[Azure region](https://learn.microsoft.com/en-us/azure/reliability/regions-list).

| Faulty position in its own rotation | Region | Location | Decisions matched | Replay excluded before prepare |
| --- | --- | --- | --- | --- |
| 0 | northcentralus | Illinois | 9/9 | Yes |
| 1 | centralus | Iowa | 9/9 | Yes |
| 2 | westus2 | Washington | 9/9 | Yes |
| 3 | eastus | Virginia | 9/9 | Yes |

The [36 observed decisions](byzantine-default.json) include 12 approvals,
16 policy denials and 8 blocks. All four long-lived probes excluded the
correct replaying position before writing. Independent fixture logs
matched the 68 expected events. With only one current honest copy
reachable, the fresh client denied the incompatible predicate in every
rotation. A withheld prepare delayed an approved repeat to 6.43–6.97 s.
A withheld accept with one other witness offline blocked the caller in
6.29–6.84 s. After recovery the changed request was denied four times
out of four and every exact repeat was allowed. Each range spans four
trials and includes relay costs. These are controlled faults in services
running in distinct regions under the same CI provider.

All five jobs and their cleanup steps succeeded. The temporary artifacts
were removed after verification.

```sh
gh run view 51124352404 --attempt 1 --log | python3 lab/check_faults.py --profile default
```

### Compact records

On 22 December 2026 the [compact run](https://github.com/gloamlabs/raspel/actions/runs/51123332798/attempts/1)
at `b626a8d` passed on four distinct witness workers. The client ran in
[AWS us-east-1](https://docs.aws.amazon.com/global-infrastructure/latest/regions/aws-regions.html).
The [Azure region list](https://learn.microsoft.com/en-us/azure/reliability/regions-list)
maps the worker labels to the following locations.

| Faulty position in its own rotation | Region | Location | Decisions matched | Replay excluded before prepare |
| --- | --- | --- | --- | --- |
| 0 | eastus | Virginia | 9/9 | Yes |
| 1 | westus | California | 9/9 | Yes |
| 2 | westus2 | Washington | 9/9 | Yes |
| 3 | canadacentral | Toronto | 9/9 | Yes |

The [individual observations](byzantine-compact.json) include 12 approvals,
16 policy denials and 8 unavailable decisions. In all four rotations the
single current honest copy prevented a conflicting release. With a prepare response withheld,
approving an exact repeat took 6.35–6.79 seconds. Withholding an accept response during an outage produced no
authorization in 6.33–6.75 seconds. These are ranges over four calls per
case including setup and relay costs. No attempt was made to disable a
cloud region. The experiment used synthetic data on shared CI infrastructure.

All five jobs and cleanup steps succeeded. The temporary public artifacts
were removed. The verifier also rejected seven independently edited copies
of the log with a changed verdict, missing event, wrong probe, duplicate
worker, duplicate region, wrong ciphertext size or absent stop confirmation.

```sh
gh run view 51123332798 --attempt 1 --log | python3 lab/check_faults.py --profile compact
```

## Transport and failure reporting

The [first run](https://github.com/gloamlabs/raspel/actions/runs/51116453221)
could not resolve the ephemeral Cloudflare hostnames. The
[second run](https://github.com/gloamlabs/raspel/actions/runs/51117390694)
also failed its relay checks. Both stopped before enrollment. Neither
produced a disclosure verdict. The remaining client jobs were canceled
after the witness setup steps failed.

The initial replacement used [localhost.run](https://localhost.run/docs/free-tier)
to relay WebSocket connections to a fixed local adapter. The runner
accepts a new SSH host key on first use and supplies no SSH identity.
The relay is outside the trusted storage boundary. Its TLS termination
cannot supply the pinned client credentials for the inner Rust connection.
The control channel is only for this synthetic trial. Do not use public
test relays as production infrastructure.

The [first localhost.run attempt](https://github.com/gloamlabs/raspel/actions/runs/51118497900)
selected the relay dashboard URL from the provider's greeting. Preflight
returned HTTP 200 instead of upgrading to WebSockets. The client never
enrolled. The next attempt restricted the parser and client to allocated
`lhr.life` hostnames.

A [subsequent setup run](https://github.com/gloamlabs/raspel/actions/runs/51119753593)
expected a single label under `lhr.life` and failed before enrollment.
A subsequent change accepted the provider's `app.lhr.life` format and
matched the explicit tunnel allocation line.

All four endpoints in the [next run](https://github.com/gloamlabs/raspel/actions/runs/51120500540)
were reachable. The bridge nevertheless returned unavailable during
enrollment, before fault injection. The test now holds one outer WebSocket
open per position. Each RPC still opens a new mutually authenticated TLS
connection to the witness. The adapter serializes requests on each outer
connection, drains both stream directions through explicit end markers
and closes an incomplete carrier. It never retries a write.

The [persistent connection](https://github.com/gloamlabs/raspel/actions/runs/51121432035)
and [compact fixture](https://github.com/gloamlabs/raspel/actions/runs/51122296450)
both reached all four localhost.run endpoints. Both lost availability about
five seconds into enrollment. Neither exercised the fault schedule. The
logs do not establish which part of the relay path caused the timeout.

The current workflow uses a [Pinggy TCP tunnel](https://pinggy.io/docs/tcp_tunnels/)
per witness. The server and client authenticate the outer WebSocket
connection with their disposable per-position test CA and credentials.
The relay cannot read the control commands. Each request inside the
connection still uses a separate Rust TLS session with exact leaf pins.
The SSH client accepts the relay host key on first use, offers no local
identity, and forwards only the test adapter. The temporary relay is a
shared dependency for availability.

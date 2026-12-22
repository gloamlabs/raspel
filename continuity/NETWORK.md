# Authenticated witness transport

Run the four-process test with `cargo test --locked --test network` from this directory. Each witness has a different temporary SQLite database, port, CA and pair of endpoint certificates. It uses TCP loopback. All four share the same computer and failure domain.

## Provisioning a private network

Build with `cargo build --locked --release --bin raspel-witness`. Use independently managed hosts and storage for separate votes. Restrict access to the client network. This reference listener has four workers, a ten-second socket deadline and no rate limiter. A flood can make it unavailable.

1. In an owner-only directory on each host, run `raspel-witness init /absolute/path/store.db` once. Transfer the printed 32-byte database ID to the client over a trusted channel. Never restore or duplicate this database under its existing ID.
2. Provision separate TLS identities per position. Use a dedicated CA to sign two different end-entity certificates directly, with appropriate server and client purposes and a server subject alternative name. On each end place the CA certificate in `ca.der`, its own certificate in `cert.der`, its private key in `key.der` (unencrypted PKCS#8) and the exact opposite certificate in `peer.der`. Use binary DER files in a protected directory. Keep the CA key offline. Verify pins out of band. A change of endpoint identity requires deliberate reprovisioning.
3. On each host bind only the intended interface, for example `raspel-witness serve-tls /absolute/path/store.db 10.0.0.11:7443 /absolute/path/server-identity`. The process prints the bound socket address once. Existing stdio mode remains separate.
4. In the Rust client use `raspel_continuity::tls::Remote::new(addr, "w1.example.org", client_identity_dir, Duration::from_secs(8))?` as the boxed witness in the matching position of [QuorumHistory](QUORUM.md). Supply a literal socket address and the expected certificate name. Use a longer phase timeout. Keep the quorum credentials and client TLS keys off the witnesses. All trusted devices must use exactly the same roster, binding and history.

## Failure behavior

Each load or conditional write opens a new TLS 1.3 connection with mutual certificate validation, exact leaf matching before RPC, and ALPN `raspel-witness/1`. Session resumption is disabled. One deadline covers TCP connect, TLS and partial socket I/O. The storage commit can outlive the caller. A missing response is never a vote and a write with unknown outcome is never automatically retried. The next attempt connects afresh and uses the existing quorum recovery rules.

The listener accepts a single client certificate per instance. The client still trusts the mapping from independently operated witnesses to roster positions. TLS cannot establish operator independence, prevent storage rollback, or hide IP addresses, timing and connection counts. The padded record sizes in the [local benchmark](QUORUM.md#measure-admission-traffic-and-latency) exclude TCP, handshakes and TLS framing. Do not use those numbers as network latency or traffic measurements.

## Disposable network lab

The [lab](lab/network.py) exercises the native messaging bridge against four TLS
witnesses. It uses fresh synthetic subjects, per-witness credentials, and empty
SQLite stores. It never needs a provider token or live wallet data.

For a quick process test, run these commands from `continuity/` with Python
3.10+ and OpenSSL 3+ on PATH.

```sh
cargo build --release --locked --bins
python3 lab/network.py
```

The [network workflow](../.github/workflows/witness-network.yml) also boots
four x86-64 QEMU guests on a disposable Ubuntu runner. Each gets a separate
Linux kernel, memory-backed filesystem, one TLS server identity and a point-to-point
TAP link. The client stays on the host. There is no guest default route.
For a manual run, use the workflow commands on a fresh Ubuntu 24.04 VM
with passwordless sudo, an unused 192.0.2.0/28 range and a writable
`RUNNER_TEMP`. The guest test requires permission to create TAP devices and
manage traffic control on them. Use a disposable host in case the test is killed
before cleanup.

Each JSON line reports one observed result. ALLOW means a bound positive
answer, DENY a bound policy rejection, and BLOCK an unavailable bridge with
no answer. All three outcomes are checked separately. The final checks also
require the two racing requests to converge on a single consistent winner.
The lab exercises these conditions.

- Stop one service and then two, rotate the available quorum and restart.
- Drop all outbound packets on one and then two guest links. In the local
  process test, stall TCP forwarding instead.
- Give two clients disjoint pairs through separate byte relays. Heal the split
  and check that a changed predicate is still denied.
- Delay guest traffic and inject 10% packet loss with Linux netem. Check the
  kernel drop counters. The process test only delays connections.
- Restore one guest to its initial ramdisk and stop a different witness.
  The remaining history must still prevent a changed disclosure.
- Race two predicates on a fresh subject and retry both in fresh clients.

The local relays never terminate TLS. All guests share one runner and one
operator. These tests cover selected failures and recovery schedules. They
cannot establish geographic independence, real WAN performance, durability
through a full fleet reset or safety under arbitrary faults.

## Separate hosted runners

The [inter-runner workflow](../.github/workflows/regions.yml) runs four
witnesses and one native bridge on separate standard GitHub-hosted runners.
It exercises real network paths and controlled loss of witness services.
GitHub selects the regions. A successful workflow alone cannot establish
geographic separation.

Each runner generates fresh keys. The jobs exchange public certificates, random
database IDs, temporary relay addresses and digests of one-use test commands
through artifacts scoped to the workflow run and attempt. Artifacts expire
after one day. Trust includes the repository, CI and artifact service.
Each witness receives WebSocket frames through a temporary relay to a
fixed loopback adapter. The original outage runs used Cloudflare Quick
Tunnels. The [Byzantine lab](lab/BYZANTINE.md) uses a temporary Pinggy TCP
relay and mutually authenticated outer TLS. The adapter forwards the
Rust RPC stream without terminating its inner pinned TLS connection.
It accepts only a predetermined sequence of one-use lab controls and a
separate exit token. Relay providers can see endpoint metadata, timing and
lengths and can interrupt traffic. Earlier HTTP relays could also see
control traffic. This fixture uses only synthetic histories and disposable
identities.

For the [fast quorum comparison](lab/FAST.md) use `lab/check_fast.py`.
The commands below apply to the outage suite.

The outage suite checks the original predicate and a changed predicate, stops each witness
in turn, then stops the first two simultaneously. It checks the policy again
during staggered recovery. Witness restarts reopen that job's SQLite file.
The final phase permanently ends job 2 and then job 3. The client checks the
GitHub Jobs API for completed teardown before each set of requests. It keeps
its original roster and tries both previously seen and fresh subjects. The
test covers loss of these endpoints. It does not simulate loss of an entire
cloud provider's control plane or a regional storage failure.

For a local rehearsal with the release binaries built, install
`websockets==15.0.1` in a temporary Python environment and run
`python3 lab/regions.py local` from `continuity/`. To check a completed
workflow, inspect its status, then run the following command.

```sh
gh run view "$RUN_ID" --log | python3 lab/placement.py
```

Check that all jobs passed, including teardown, and map the four witness
locations using the named providers' region tables. Two providers may use
different labels for the same metropolitan area. Exclude the client from
the region count. Results include relay overhead and the path through the
client, so they are unsuitable as direct inter-region latency benchmarks.

### Recorded runs on the test branch

The [first service run](https://github.com/gloamlabs/raspel/actions/runs/51063725884)
at `6aa1c3b` passed 14 checks. In roster order, GitHub reported Azure West US 2,
East US 2, Central US and South Central US. These correspond to Washington,
Virginia, Iowa and Texas in [Microsoft's region list](https://learn.microsoft.com/en-us/azure/reliability/regions-list).
The separate client also ran in West US 2. Use `placement.py --service-only`
to check this version of the experiment.

The [first attempt at full job loss](https://github.com/gloamlabs/raspel/actions/runs/51064506878)
at `865c4c0` failed before enrollment. The readiness probe timed out on
slot 0, so the run supplied no disclosure results. The replacement probe
requires the remote adapter to connect to the local witness listener and
acknowledge readiness. The subsequent authenticated enrollment checks pins.

The [instrumented retry](https://github.com/gloamlabs/raspel/actions/runs/51065228038)
at `578934b` recorded repeated DNS lookup failures on the client for slot 1.
It also stopped before enrollment. The workflow now creates the relay during
compilation, checks name resolution before publishing addresses and gives
the client a longer readiness window. The bridge's RPC and quorum deadlines
are unchanged.

[Attempt 1 of the full test](https://github.com/gloamlabs/raspel/actions/runs/51065906987/attempts/1)
at `2371324` passed the 19 decision checks across three Azure regions.
The placement check correctly failed because slots 0 and 1 both ran in
East US. After the North Central US job finished, the client retained the
old denial, committed a new subject and rejected a different predicate for
that subject. After West US 3 also finished, both a repeat and a fresh request
returned BLOCK. Use `gh run view 51065906987 --attempt 1 --log` for this run.

[Attempt 2 of the full test](https://github.com/gloamlabs/raspel/actions/runs/51065906987/attempts/2)
at the same revision passed all 19 checks with four distinct witness worker
IDs and four distinct regions. GitHub assigned the [AWS](https://docs.aws.amazon.com/global-infrastructure/latest/regions/aws-regions.html)
and [Azure](https://learn.microsoft.com/en-us/azure/reliability/regions-list)
locations below.

| Role | Provider and region | Location |
| --- | --- | --- |
| Witness 0 | AWS us-west-2 | Oregon |
| Witness 1 | Azure westus3 | Phoenix, Arizona |
| Witness 2 | Azure northcentralus | Illinois |
| Witness 3 | Azure westcentralus | Wyoming |
| Client | Azure southcentralus | Texas |

The Illinois job completed at 13:16:29 UTC on 22 December 2026. The client
confirmed completion, checked a prior denial, admitted a fresh subject and
denied its changed predicate. The Wyoming job completed at 13:16:41 UTC.
After confirmation, the remaining pair returned no authorization for either
a repeat or a new subject. All five cleanup steps succeeded. Temporary
artifacts were removed after each attempt.

```sh
gh run view 51065906987 --attempt 2 --log | python3 lab/placement.py
```

The [recorded observations](lab/observations.json) contain the measured
client times and verdicts from this attempt. These are individual trials
through temporary relays. No cloud region itself was taken offline.

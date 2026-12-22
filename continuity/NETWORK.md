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

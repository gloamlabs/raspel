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

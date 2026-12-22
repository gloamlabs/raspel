# Witnessed Boolean questions

`PredicateHistory` enforces a narrow policy. Any fixed subject can appear in only one distinct question across all readers. An exact repeat may reorder the same subjects. A different question, strict subset, superset or partial overlap is refused. An unrelated group can still be accepted. This assumes stable canonical IDs for fixed facts. It cannot tell whether the application encoded the right fact or released the right answer.

The reference desktop companion uses the same [two voting phases](QUORUM.md) as the certificate client. Its encrypted frame stores disjoint groups. Each consists of a count byte, a 32-byte question digest and 1–32 sorted, distinct 32-byte subject digests. For each approved extension, old groups are unchanged and every new group is disjoint from the old table. Consequently every allowed transcript per subject is determined by one Boolean answer, provided the answer itself is stable. This rule does not account for metadata, other outputs, changing balances or external knowledge.

The table starts with a five-byte format tag. It never evicts old entries. When a new group would exceed the fixed frame limit the prior table survives and the operation is denied. The host receives the digests in plaintext. They can be linkable or guessable. Witnesses receive the usual padded ciphertext. Membership, timing, network metadata and request frequency remain observable.

## Set up a dedicated test roster

Use only fresh subjects before the first disclosure. Prior browser histories cannot be imported. Do not switch the mode, roster or credentials after a release. Use a different credential set from certificate sessions.

1. Follow [Network provisioning](NETWORK.md) for each independent witness. Build both binaries with `cargo build --manifest-path continuity/Cargo.toml --locked --release --bins`.
2. In a protected local directory create a UTF-8 file named `members`. Each line contains a socket address, one space and its expected server name, for example `10.0.0.11:7443 w1.example.org`. Use 4, 7, 10, 13 or 16 entries in a fixed order. Each numbered subdirectory starting at `0` contains its own client identity files from the network guide and a binary `session.bin`. Write exactly the 96 bytes of `Credentials::generate(database_id)?.as_secret_bytes()` once, with owner-only access. Use each server's independently authenticated database ID. Save the same credentials and pins on every authorized client before enrollment. Never put this directory in a browser profile or on a witness.
3. Set `RASPEL_ROSTER` to the absolute path of that directory. Run `raspel-bridge --enroll` once from a trusted shell. A failed or ambiguous enrollment requires investigation. Ordinary requests require an existing history. They cannot create a new one.
4. A trusted extension may use [Chrome native messaging](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging) to run `raspel-bridge` with this fixed environment. Restrict the manifest to that extension ID, validate the requesting page origin and reject subframes. Do not expose a local HTTP API. Never pass page-supplied arguments to the binary.

A single request is a native-endian 32-bit byte length followed by at most 4096 bytes of JSON. It contains only `version` (1), a fresh `nonce`, `subjects` and `predicate`. The nonce and each digest are 64 lowercase hexadecimal characters. The response echoes version and nonce with a Boolean `allowed`. The nonce correlates requests. The extension and native host must both be trusted. All errors, missing or stale responses and timeouts block sharing.

The [browser adapter](../sdk/src/witness.ts) requests a witnessed commit before calling the existing local worker. Both must approve. A denial cannot seed a fresh browser with the wrong question. A failed local commit or lost response can conservatively charge an unused disclosure. Never clear either history to recover.

## Reproduce

Run `cargo test --manifest-path continuity/Cargo.toml --locked --test network`. The test starts a fresh native process per decision with temporary credentials and four TLS processes on one host. It covers explicit enrollment, exact repeats, overlapping groups, a disjoint group after a refusal, one unavailable witness and loss of quorum. The browser SDK tests separately exercise response matching and storage.

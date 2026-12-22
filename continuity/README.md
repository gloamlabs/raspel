# Rollback-resistant disclosure history

An observer remembers answers after a laptop restores a backup. The verifier must account for those answers too. This native Rust crate adds an optional online admission step to [certificate composition](../proof/COMPOSITION.md). It covers deterministic RSPP v1 modules under a fixed policy, fixed subjects and the same input values.

**Choose the trust model before enrollment.** In single and paired mode at least one fixed, independently administered witness must durably retain every acknowledged update for the entire lifetime of the history. [Quorum mode](QUORUM.md) instead requires 2f + 1 votes from a fixed roster of 3f + 1, with at most f Byzantine witnesses. The trusted host must use the same provisioned credentials, witness set, scope and input binding on every device. This is a research preview. No witness is deployed by installing the library.

For authenticated TCP connections, see [mutual TLS and endpoint provisioning](NETWORK.md).

## Run the experiment

From the repository root with Rust and a C toolchain for bundled SQLite, run

```sh
cargo test --locked --manifest-path continuity/Cargo.toml
cargo run --locked --manifest-path continuity/Cargo.toml --example fees
```

The [demo](examples/fees.rs) uses two temporary databases on one machine to model separate witnesses. Both modules are independently certified and verified. The questions ask whether a balance after fees of 100 and 101 respectively still covers 5,000. A yes followed by a no identifies exactly 5,100. The policy requires at least two possible balances for every answer pattern. No actual balance is supplied.

| Event | Result | Witness revisions |
|---|---|---|
| Enroll with a constant answer | Accepted | 1, 1 |
| Ask about fee 100 | Accepted | 2, 2 |
| Restore the client and try to enroll again | Conflict | 2, 2 |
| Ask about fee 101 | Denied | 3, 3 |
| Repeat fee 100 | Accepted | 4, 4 |
| Restore the first witness from its initial backup and ask about fee 101 | Blocked | 1, 4 |

The final step deliberately violates the storage rules for one witness. Two local files under one backup policy give no protection against restoring both. The compiler is a development dependency for synthetic fixtures. Normal builds use the independent verifier.

## Why one copy must survive

Consider two executions. In the first, no disclosure occurred after checkpoint C. In the second, an answer went out and every bit the verifier can read was restored to C. The next request looks identical in both executions. Any verifier that allows it in the first world with probability p will also allow it in the second with probability p. A signature, encrypted file or local chain of hashes can authenticate C in both worlds. Freshness requires some information outside the restored state.

There are three supported configurations.

* `History` uses one trusted witness. Restoring a client backup cannot change that witness's head. Restoring the sole witness can erase history.
* `PairedHistory` requires two separate witnesses on every operation. At least one fixed member must remain correct throughout. Both must acknowledge the same logical transition before the host can execute. The verifier blocks on a missing head, a different revision, or different authenticated checkpoint bytes. Revisions alone would miss two histories with the same length.
* [`QuorumHistory`](QUORUM.md) supports 4, 7, 10, 13 or 16 independent members. Overlapping quorums carry forward accepted disclosures. A stale minority can catch up without replaying old programs.

Choose the configuration once. Never switch to a fresh scope, replace a credential, fall back to one witness, mix local and witnessed histories, or permit an offline release on failure. The reference implementation has no automatic migration from prior local sessions. Start before the first disclosure.

## Single and paired mode

For the quorum protocol, its separate safety argument and failure model, see [Disclosure quorums](QUORUM.md).

### The invariant

Write K for the partition of legal inputs retained by the current summary, separately for each observer and coalition. Let Q be the partition established by an independently verified candidate. Joining the two partitions distinguishes inputs whenever either transcript does. The verifier checks every required budget and support floor on the joint partition.

1. Provision once. Enrollment inserts the first encrypted summary at revision 1 only if the handle is absent. Admission never creates missing state.
2. Read and authenticate the witness records locally. With two witnesses require equal revisions and byte-identical plaintext checkpoints. Each record has its own nonce and ciphertext.
3. Compute K' = K ∨ Q using `after_trusted_snapshot`. If composition fails, retain K and refuse execution. In either case prepare a fresh padded encryption of the resulting state.
4. Each witness atomically replaces its current record only when the handle, revision and previous nonce match the read. The new revision must be exactly the old revision plus one, bounded by the signed 64-bit maximum. A response must match the request and committed head.
5. Return the verified module to the trusted host only after every required commit succeeds and the join passed. A stale read loses at the conditional write. On conflict re-read and recheck the entire new candidate against the latest head.

**Safety argument.** Pick the fixed correct witness. Its successful conditional writes are totally ordered. Initially the first admitted module is covered by its summary. At every subsequent write a verified join preserves every prior distinction, or a refusal keeps the previous summary. A competing writer from the same predecessor cannot also commit there. Every returned approval has a successful write at this witness. By induction its latest partition therefore covers every approved disclosure, including approvals charged but never delivered. The proof relies on a trusted host that alone can authorize execution and on the correctness of the verifier and witness contract. This is an informal argument, without a mechanized proof or independent audit.

**Failure cost.** A crash after commit, a lost reply or a partial paired write can charge an unused disclosure. The paired writes are sequential. There is no distributed atomic commit. An interruption between them can permanently block progress. A read overlapping another writer can also see transient disagreement. A fresh attempt may succeed once both copies agree. Never compensate by undoing a charge, picking the larger counter, or copying one branch over another. The only supported repair is the narrow case below.

### Finish an interrupted update

Writes always go to the left witness first. If it is **exactly one revision ahead**, the trusted host can explicitly call `session.finish_interrupted(&mut a, &mut b, &candidate)`. The verifier replays a single verified candidate against the right checkpoint. It requires the reconstructed result to match the left plaintext byte for byte, then conditionally advances the right witness using its observed revision and nonce. A failed join can match only an unchanged summary. Equivalent candidates may yield the same summary. This checks a safe transition, without identifying the original program.

The repair preserves the invariant even if the left copy is stale. The right copy can only gain distinctions or stay unchanged, and its conditional write prevents overwriting a concurrent advance. The operation issues **no execution approval**. The next admission reads and checks both sides again. Missing enrollment, larger gaps, a right witness ahead, equal revisions with different states, and unmatched transitions all stay blocked. The extra read and one-sided write can reveal recovery activity.

## Host integration

```rust
// x and y are independently generated credentials loaded from trusted storage.
// a and b are authenticated channels to separately pinned authorities.
let session = PairedHistory::new(&x, &y, "wallet")?;
let c = Candidate::verify(policy, expected_program, &module, &proof)?;
// Use session.start(&mut a, &mut b, &c) only for explicit first enrollment.
let committed = session.admit(&mut a, &mut b, &c)?;
execute_on_pinned_inputs_and_route_only_declared_slots(committed.module())?;
```

The host owns all input binding, routing and execution. It must keep raw module bytes and private inputs away from untrusted code and use the returned approval for this request only. The library does not sandbox the host. A malicious host can run bytes directly or create another identity.

On each authority build the binary and provision a **new** database once. Use a canonical absolute path in a private directory on a local filesystem without symlinks. The init command prints only a public random database identifier.

```sh
cargo build --release --locked --manifest-path continuity/Cargo.toml --bin raspel-witness
continuity/target/release/raspel-witness init /srv/raspel/authority.db
# The following command serves one already authenticated binary stream.
continuity/target/release/raspel-witness serve /srv/raspel/authority.db
```

* Pin each public database ID and server identity independently. Generate each credential with `Credentials::generate(id)` on the client. Save its 96 bytes from `as_secret_bytes()` in a protected store **before** enrollment. Reload with `Credentials::from_trusted_store`. Never send these bytes to a witness or put them in a command line. Preserve the ordered pair across devices. A lost binding must stop releases.
* Use `Channel::new(reader, writer)` over an authenticated, confidential, ordered connection with deadlines, for example a pinned SSH forced command restricted to the trusted host. The stdio protocol supplies framing and correlation only. It provides no network authentication or per-handle access control. Isolate the database per trust domain, restrict the server command and do not expose raw stdio over TCP. Discard the channel on transport failure.
* SQLite uses [immediate transactions](https://www.sqlite.org/lang_transaction.html), the DELETE journal and [EXTRA synchronization](https://www.sqlite.org/pragma.html#pragma_synchronous). Durability depends on locking and storage honoring flushes. Keep live databases out of client backups. Do not clone, restore, or run independent replicas under one identifier. The public ID detects accidental replacement with a fresh database. It cannot detect a restored copy with the same ID.

## What a witness learns

The client uses [RustCrypto XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/0.10.1/chacha20poly1305/) with a separate random key per witness and fresh 24-byte OS-random nonces. Associated data binds the protocol version, database, handle, revision and, in paired mode, peer database and handle. It stays local. The encrypted payload contains a four-byte length, the summary and zero padding to the 1 MiB summary limit. Each ciphertext including tag is 1,048,596 bytes. A normal admission transfers one such payload in each direction per witness. Each witness retains only its latest logical record per handle.

Policy, session name, partitions, source, private inputs and answers stay off the wire. Each witness sees an opaque stable handle, operation type, revision, nonces, client connection metadata, timing and frequency. Even a joint denial writes a freshly sealed copy of the unchanged summary. This equalizes successful and refused composition traffic by size and operation count when storage succeeds. Invalid artifacts can fail before contacting the service. Timing, retries and subsequent actions can reveal information. The protocol provides neither anonymity nor constant-time end-to-end execution.

Independent credentials and encryption avoid a common handle or ciphertext across witnesses. Traffic correlation remains possible. Protect client secrets, random number generation and the running verifier against rollback or compromise. Restoring all witnesses, rotating which witness forgets history, compromised credentials, changing secret values, bypassing the gate, and disclosure through other channels remain outside the guarantee. The browser SDK's IndexedDB sessions still have their [local storage limitations](../sdk/README.md#compose-certified-modules).

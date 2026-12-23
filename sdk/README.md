# Raspel browser SDK

Run the Rust checker in a dedicated Web Worker. Choose [signed machine proofs](../docs/local-machine.md) for arithmetic on fixed inputs, [bounded sessions](../docs/bounded-memory.md) for supported transitions, or independent affine proofs over mathematical integers. Raspel checks **all possible answers** before the host discloses anything. The verifier takes no actual wallet balance. There is no remote solver or Z3 dependency in this build.

## Build from the checkout

Requires Rust, Node.js 20 or newer and npm. This package is local to the repository.

```sh
rustup target add wasm32-unknown-unknown
cd sdk
npm ci --ignore-scripts
npm run build
npx playwright install chromium webkit
npm test
```

Serve `dist/worker.js` and `dist/raspel.wasm` together in the same directory on your application origin. Import `dist/index.js` as an ES module or install the built checkout as a local path dependency. TypeScript declarations are included. Allow same-origin workers, same-origin asset fetches and Wasm compilation in your content security policy. Test on localhost or HTTPS.

## Signed arithmetic on fixed inputs

```ts
import { Raspel, type MachineSession } from "@raspel/browser"

const sdk = new Raspel("/raspel/worker.js")
const fees: MachineSession = {
  id: "fee-example",
  policy: `input balance: Int;
    assume balance >= 0 && balance <= 10000;
    observer shop budget 2;
    allow shop balance - 100 >= 5000;
    allow shop balance - 101 >= 5000;
    retain shop 2 values of balance;`,
}
const first = "input balance: Int; reveal balance - 100 >= 5000 to shop;"
const second = "input balance: Int; reveal balance - 101 >= 5000 to shop;"

// Independent analysis only. This reads and writes no history.
console.log(await sdk.verifyMachine(fees.policy, second)) // true

// Create once before the first release. Resume with admitMachine on reload.
if (await sdk.createMachine(fees) !== true) throw new Error("Invalid baseline")
if (await sdk.admitMachine(fees, first) !== true) throw new Error("Refused")
console.log(await sdk.admitMachine(fees, second)) // false
```

Only 5,100 cents produces yes followed by no. The second quote could identify the exact balance, so the joint proof refuses it for every customer. The same checker rejects `(x + 1) - 1` for an unrestricted signed input because the first addition can overflow. Write large literals as decimal source text to avoid JavaScript number rounding.

Machine sessions store the exact policy and accepted source in IndexedDB. Keep private values out of both. The full frame is limited to 64 KiB and 64 accepted programs, including repeats. When a limit is reached, block release and preserve the existing history. Never switch to a one-shot check or reset the ID to get around a refusal. The host must bind all related disclosures to one history and enforce the checked operation. See the [proof and limits](../docs/local-machine.md).

## A disclosure across two days

```ts
import { Raspel, type Session } from "@raspel/browser"

const sdk = new Raspel("/raspel/worker.js")
const wallet: Session = {
  id: "example-wallet",
  policy: `input balance: Int;
    assume balance >= 0 && balance <= 5;
    observer shop budget 2;
    allow shop balance >= 2;
    allow shop balance >= 3;
    retain shop 2 values of balance;`,
  transition: "assume next_balance >= prev_balance;",
}
const two = "input balance: Int; reveal balance >= 2 to shop;"
const three = "input balance: Int; reveal balance >= 3 to shop;"

// Provision once. Resume with the same configuration on subsequent visits.
if (await sdk.create(wallet) !== true) throw new Error("Invalid baseline")
if (await sdk.admit(wallet, two) !== true) throw new Error("Refused")
if (await sdk.advance(wallet) !== true) throw new Error("Cannot advance")
console.log(await sdk.admit(wallet, three)) // false
console.log(await sdk.admit(wallet, two))   // true
```

If yesterday's answer was yes and today's answer to the second question were no, both balances would have to equal 2. The policy requires at least two possible values per day. The checker rejects that question for everyone. The host must deliver an answer only for the exact approved program, inputs and transition model.

| Operation | Effect |
| --- | --- |
| `verify(config, program)` | Independent check from a new baseline. Does not consult or update saved history. |
| `create(session)` | Validate and initialize a new session. Refuses to replace an existing ID. |
| `admit(session, program)` | Recheck a candidate against the saved summary and commit only on success. |
| `advance(session)` | Apply the pinned transition and preserve prior disclosure obligations. |
| `admitPredicate({ subjects, predicate })` | Atomically register one distinct Boolean question per subject for a single audience of all readers. |

**Await the result. Only `true` authorizes continuation.** Block the disclosure on `false` and on every exception. Never create a new session as a fallback. Changed policy or transition text, missing saved histories for admit or advance, unsupported input domains, worker failures and storage errors reject the promise.

## What the browser remembers

For a policy with budget b, each prior-knowledge class permits at most 2^b distinct observable transcripts. A new answer splits the existing classes. The bounded proof tracks which states remain possible in each class, which distinctions are authorized, and the support obligations for earlier epochs. Equal future obligations can be represented once while keeping their multiplicities. [The Rust implementation](../compiler/src/runtime/bounded.rs) stores a proof summary in the CLI snapshot format. It does not keep a release log or actual answers.

Each request loads Wasm before opening a [read-write IndexedDB transaction](https://www.w3.org/TR/IndexedDB-3/#transaction-scheduling). The worker reads all affected rows, computes synchronously, stages the updates, then writes the entire batch. An approval is delivered only after transaction completion. Two tabs sharing storage therefore cannot both spend the same remaining budget. A crash after commit and before delivery may conservatively charge an unused approval. There is no automatic retry of an epoch advance.

The special predicate method treats a different question as an independent Boolean fact. One question has at most two possible transcripts, two independent questions have four. One bit therefore permits the first and exact repeats. The SDK also binds the full sorted subject set. A partial overlap blocks the entire batch. This deliberately conservative rule can reject a weaker follow-up. The trusted host must supply stable opaque subject IDs and canonical predicate IDs for fixed facts. This convenience method initializes unseen subjects on first use. General sessions require explicit creation.

## Boundaries

- The transition API uses the bounded fragment with Bool and Int inputs, up to 512 candidate regions, one wide integer axis, a 1 MiB proof summary and 64 KiB per source field. A predicate request covers 1–32 unique subjects. Storage increases with the number of sessions and subjects. For general SMT proofs use the [Rust API](../examples/embedding/README.md).
- Sessions belong to one origin and browser storage partition. They are not shared across devices, profiles, private windows or other origins. [Browser eviction](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria), clearing site data and rollback can lose history. The app owns continuity and must protect the IDs, checker assets, policy and storage. This is not tamper-resistant storage.
- Policy, machine program and transition source text, session IDs, predicate IDs, subject IDs and proof summaries are readable by same-origin scripts. Keep secrets out of them. A digest can still be linkable or guessable.
- The host controls the actual output. The SDK does not execute proposed programs, intercept unrelated browser traffic, check cryptographic proofs or enforce what a different application releases.

## Check a receipt and a balance question

`verifyNested` checks a complete sequence of comparisons on [nested sums](../docs/nested-sums.md) in the worker. Supply the full admitted history plus the proposed question. It uses mathematical integers and leaves saved sessions untouched.

```ts
const inputs = "input payment: Int; input rest: Int;"
const rules = inputs + `
  assume payment >= 0 && rest >= 0 && payment + rest <= 1000000000;
  observer lender budget 2;
  allow lender payment >= 30000;
  allow lender payment + rest >= 33000;
  retain lender 5000 values of payment;`
const first = inputs + "reveal payment >= 30000 to lender;"
const both = first + "reveal payment + rest >= 33000 to lender;"
await sdk.verifyNested(rules, first) // true
await sdk.verifyNested(rules, both)  // false
```

The rejected question could narrow the payment to 3,000 possible amounts. Unsupported policies or exhausted proof limits reject the promise. Only an explicit `true` passes the check.

## Check overlapping sums

Use `verifySums` to check a complete transcript of [overlapping reports](../docs/overlapping-sums.md) with mathematical integers. This also accepts nested sums. It does not read or update stored sessions.

```ts
const fields = "input bonus: Int; input fees: Int; input base: Int;"
const reports = fields + `
  assume bonus >= 0 && bonus <= 10000;
  assume fees >= 0 && fees <= 1000000000;
  assume base >= 0 && base <= 1000000000;
  observer reviewer budget 2;
  allow reviewer bonus + base >= 30000;
  allow reviewer base + fees >= 23000;
  retain reviewer 5000 values of base;`
const earlier = fields + "reveal bonus + base >= 30000 to reviewer;"
const next = earlier + "reveal base + fees >= 23000 to reviewer;"
await sdk.verifySums(reports, earlier) // true
await sdk.verifySums(reports, next)    // false
```

A failed proof returns false. An unsupported case or exhausted resource limit rejects the promise. Only an explicit true permits proceeding.

## Check a complete payroll trace

`verifyAffine` checks an independent [affine proof](../docs/private-arithmetic.md) over unrestricted mathematical integers in the same WebAssembly worker. Include the full history in the proposed program. This method never reads or updates IndexedDB.

```ts
const inputs = "input base: Int; input extra: Int; input bonus: Int;"
const rules = inputs + `observer finance budget unlimited;
  allow finance base + extra + bonus;
  allow finance base + extra;
  retain finance 2 values of bonus;`
const first = inputs + "reveal base + extra + bonus to finance;"
const both = first + "reveal base + extra to finance;"
await sdk.verifyAffine(rules, first) // true
await sdk.verifyAffine(rules, both)  // false
```

A rejected promise means the proof failed to complete. Block sharing on either an error or a false result. Hosts must serialize their own complete histories for this method. Use the bounded session API above for supported persistent threshold policies.

## Verify a compiled module

Use the standalone checker for [proof-carrying Wasm](../proof/README.md). Serve `proof.js`, `proof-worker.js` and `proof.wasm` from a trusted origin. The verifier worker loads only the independent proof checker. A project bundler can pass an explicit same-origin worker URL as the fifth argument.

```ts
import { verifiedModule } from "@raspel/browser/proof"

async function loadQuote(
  trustedPolicy: string, expectedSource: string,
  wasm: Uint8Array, proof: Uint8Array,
) {
  const module = await verifiedModule(trustedPolicy, expectedSource, wasm, proof)
  return WebAssembly.instantiate(module)
}
```

The returned module was compiled from the exact byte snapshot that passed verification. A rejected promise blocks execution. Never retry by directly compiling the original bytes. Never obtain the trusted policy, source or verifier from the untrusted artifact.

For the fee example `evaluate(5100n)` returns `[1n, 1n, 1n]` for validity, presence and answer. Keep the full tuple in the trusted host. Send only the authorized slot to its declared recipient. This call checks one complete program and does not charge IndexedDB. For separate certified releases over the same inputs use the session methods below from the first disclosure.

## Verify symbolic probability

`verifiedModule` also accepts [RSPP v2 proofs](../proof/PROBABILITY.md) for uniform and positive integer density policies. For multiple releases, the session methods below also accept RSPP v2. They [recompute the joint probability bound](../proof/MEASURED-COMPOSITION.md) under the pinned policy. A standalone check leaves session history unchanged.

For unbounded natural counts, the browser path is stateless. In Rust, use `Summary::verify_analysis` for composition. In a browser, `verifyLiftAnalysis(trustedPolicy, expectedSource, proof)` from `@raspel/browser/proof` checks an RSPA v1 certificate. Await the promise. Success returns no executable or permission to run one. Any error means the bound is unverified. Try both paths in the [local browser demo](../proof/PROBABILITY.md#run-the-browser-demo).

## Check a temporal plan

Use `verifyTemporalPlan` to preflight a complete [RSPT schedule](../proof/TEMPORAL.md) locally. Pin the policy, kernel and sources in the trusted application. Supply integer offsets and inclusive bounds as `bigint` in policy input order. Branch weights are positive unsigned 32-bit numbers.

```ts
import { verifyTemporalPlan } from "@raspel/browser/proof"

await verifyTemporalPlan(walletPolicy, [
  { from: [[0n, 4n]], branches: [{ by: [0n], weight: 1 }, { by: [1n], weight: 1 }] },
  { from: [[5n, 5n]], branches: [{ by: [0n], weight: 2 }] },
], [
  { kind: "release", program: sourceTwo, wasm: moduleTwo },
  { kind: "advance" },
  { kind: "release", program: sourceFour, wasm: moduleFour },
], planProof)
```

For two or more consecutive silent ticks use `{ kind: "advanceBy", ticks: 1_000_000_000n }` and the matching v2 proof. The count must be an unsigned 64-bit `bigint`. Up to 4,096 records fit the format. The checker skips only complete periods of a verified repeating state. Distinct histories may exhaust the work or storage limits and block admission.

To allow [certified conservative compression](../proof/COMPRESSION.md), pin `{ kind: "advanceCompressed", ticks: 1_000_000_000n }` and a matching RSPT v3 proof. The count must be a positive unsigned 64-bit `bigint`. The worker constructs and verifies the bounds locally. A bound may block a release that exact history would allow. Future records retain the bounds. Use ordinary updates throughout the schedule when exact verification is required.

For [adaptive precision](../proof/REFINEMENT.md), use `{ kind: "advanceAdaptive", ticks: 3n }` with an RSPT v4 proof. The positive u64 tick count is pinned. The verifier can recompute up to 64 recent ticks without further widening if a lift check fails. Earlier disclosures remain covered even when they predate the replay window. An inconclusive check rejects the promise.

For [selective precision](../proof/SELECTIVE.md), use `{ kind: "advanceSelective", ticks: 3n }` with an RSPT v5 proof. This mode retries lift failures by replaying the affected groups of historical tables. The worker checks every rule on the combined result. Modes and counts are part of the expected schedule. The browser demo at `refinement.html` compares the three modes on one fixed policy.

The promise resolves to `undefined` on success. It returns no executable and leaves IndexedDB unchanged. Keep execution and persistent admission in the trusted host. Errors, wrong worker responses and timeouts must block release. The browser transport caps the combined policy, kernel, expected sources, modules and proof at 1 MiB.

To try the interactive example, run these commands from the repository root after installing SDK dependencies and the Rust Wasm target.

```sh
out=$(mktemp -d)/temporal
./examples/lift/temporal/build.sh "$out"
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$out"
```

Open [the wallet example](http://127.0.0.1:8765). Check 4, then 3. Each standalone certificate passes. Only the first schedule passes with the previous answer included.

Open [Can the shop see this signal?](http://127.0.0.1:8765/refinement.html) to compare v3 and v4. Try two ticks, then three. Both methods must block at two ticks. The adaptive plan passes at three.

Try [One billion updates, ten rows](http://127.0.0.1:8765/compression.html) to explore the endpoint bound. Check the single answer, then verify both answers against the same one-bit budget.

Open [Six billion updates later](http://127.0.0.1:8765/rotation.html) on the same server. Each button checks a separate RSPT v2 plan for a counter cycling through six values. The two releases are identical in every plan. Adding one tick to six billion makes a pair of negative answers identify the starting value.

## Compose certified modules

Use a stable, host-controlled ID and a pinned policy for one fixed set of inputs. The policy and expected source come from the trusted application. The two binaries may come from an untrusted producer.

```ts
import { startCertifiedSession, admitCertifiedModule } from "@raspel/browser/proof"

const session = { id: "wallet", policy }

// Provision once. The first approval creates and charges the session.
const first = await startCertifiedSession(session, sourceA, wasmA, proofA)

// Later, including after reload. A rejection must block the release.
const next = await admitCertifiedModule(session, sourceB, wasmB, proofB)
```

Both calls return a compiled `WebAssembly.Module` only after the checkpoint commits. The dedicated worker verifies and compiles the new byte snapshot, then composes its summary with the latest IndexedDB state inside one read-write transaction. The caller owns input binding and recipient routing. The [fee example](../proof/COMPOSITION.md) deliberately rejects the second call.

Keep this mode separate from source-based sessions. Missing or incompatible history, duplicate creation, changed policy, bad certificates, storage failures, exhausted proof limits and unsafe joins reject the promise. Never fall back to independent verification. The browser stores the policy, ID, symbolic regions and per-scope class labels. Same-origin scripts can read or modify these records. IndexedDB supplies local transaction ordering within one storage partition. It cannot prevent history deletion, rollback or separate devices starting independent histories. The [native witness client](../continuity/README.md) is a separate Rust admission path. The browser SDK does not use it.

## Optional desktop witness for Boolean questions

For new histories only, provision the [Rust companion](../continuity/PREDICATES.md) and a trusted Chrome extension before the first release. The worker and extension must both approve. Pin the extension ID in the application build. Pass only canonical 32-byte digests encoded as lowercase hex. No other SDK operation uses this transport.

```ts
import { admitWitnessedPredicate } from "@raspel/browser/witness"

if (await admitWitnessedPredicate(sdk, { subjects, predicate }, pinnedExtensionId) !== true) {
  throw new Error("Disclosure refused")
}
```

Block on exceptions. Never fall back to local-only mode. A lost response or local failure after quorum commit can charge an unused question. This mode relies on a trusted application, companion and extension. A browser alone cannot reach the witnesses. Existing local histories cannot be automatically migrated.

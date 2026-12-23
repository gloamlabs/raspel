import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { createServer } from "node:http"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { test } from "node:test"
import { chromium, webkit } from "playwright"

const read = path => readFileSync(new URL(path, import.meta.url))
const wallet = {
  id: "wallet",
  policy: read("../../examples/transitions/wallet.rpl").toString(),
  transition: read("../../examples/transitions/top-up.rpt").toString(),
}
const [two, three] = [2, 3].map(n => read("../../examples/transitions/at-least-" + n + ".ras").toString())
const coalition = {
  id: "joint",
  policy: read("../../examples/symbolic/eligibility.rpl").toString(),
  transition: "assume next_age == prev_age;",
}
const a = read("../../examples/session/adult.ras").toString()
const b = read("../../examples/session/over21.ras").toString()
const assets = new Map([
  ["/", ["text/html", "<!doctype html><title>Raspel</title>"]],
  ["/proof.js", ["text/javascript", read("../dist/proof.js")]],
  ["/proof-worker.js", ["text/javascript", read("../dist/proof-worker.js")]],
  ["/proof.wasm", ["application/wasm", read("../dist/proof.wasm")]],
  ["/witness.js", ["text/javascript", read("../dist/witness.js")]],
  ["/index.js", ["text/javascript", read("../dist/index.js")]],
  ["/worker.js", ["text/javascript", read("../dist/worker.js")]],
  ["/abort-proof.js", ["text/javascript", `
    IDBObjectStore.prototype.put = () => { throw new DOMException("storage failure", "QuotaExceededError") }
    import "./proof-worker.js"
  `]],
  ["/stale-worker.js", ["text/javascript", `
    self.onmessage = async ({ data }) => self.postMessage(await WebAssembly.compile(data.bytes))
  `]],
  ["/wrong-profile.js", ["text/javascript", `
    self.onmessage = () => self.postMessage({ verified: "analysis" })
  `]],
  ["/abort.js", ["text/javascript", `
    const put = IDBObjectStore.prototype.put
    let writes = 0
    IDBObjectStore.prototype.put = function (...args) {
      if (args[1] === "session/fault" || ++writes === 2) throw new DOMException("simulated quota failure", "QuotaExceededError")
      return put.apply(this, args)
    }
    import "./worker.js"
  `]],
  ["/raspel.wasm", ["application/wasm", read("../dist/raspel.wasm")]],
])
test("standalone module has no network, storage or solver imports", () => {
  for (const name of ["/raspel.wasm", "/proof.wasm"]) {
    assert.deepEqual(WebAssembly.Module.imports(new WebAssembly.Module(assets.get(name)[1])), [])
  }
})

async function machineChecker() {
  const { instance } = await WebAssembly.instantiate(assets.get("/raspel.wasm")[1], {})
  const core = instance.exports
  return (rules, program) => {
    const policy = Buffer.from(rules), source = Buffer.from(program)
    const buf = Buffer.concat([policy, source])
    const ptr = core.prepare(buf.length)
    assert.ok(ptr > 0)
    new Uint8Array(core.memory.buffer).set(buf, ptr)
    const n = core.step(4, policy.length, 0, source.length)
    assert.ok(n >= 0, rules + program)
    if (!n) return false
    assert.equal(Buffer.from(core.memory.buffer, core.result(), n).toString(), "machine")
    return true
  }
}

test("compiled machine checker agrees with BigInt near both signed limits", async () => {
  const check = await machineChecker()
  const lo = -(1n << 63n), hi = (1n << 63n) - 1n
  const fits = n => n >= lo && n <= hi
  const inputs = "input x: Int; input y: Int; input flag: Bool;"
  const points = [lo, lo + 1n, -7n, -1n, 0n, 1n, 7n, hi - 1n, hi]
  for (const x of points) for (const y of points) for (const k of [-3n, -1n, 0n, 2n, hi]) {
    const delta = x - y, product = delta * k
    // BigInt truncates toward zero. Raspel rounds down.
    const floor = product / 3n - (product % 3n < 0n ? 1n : 0n)
    const sum = floor + y
    const safe = [delta, product, sum].every(fits)
    // Check the exact result as a zero-disclosure constant on this domain.
    const policy = inputs + ` assume x==${x} && y==${y}; observer a budget 0;`
    const source = inputs + ` reveal ((x-y)*${k}/3 + y == ${safe ? sum : 0n}) || flag to a;`
    assert.equal(check(policy, source), safe, policy + source)
  }
})

test("masked disclosures agree with exhaustive finite observation classes", async () => {
  const check = await machineChecker()
  const inputs = "input x: Int; input b: Bool;"
  const worlds = [-2, -1, 0, 1, 2].flatMap(x => [false, true].map(b => ({ x, b })))
  const facts = [
    ["true", () => true], ["b", w => w.b], ["x>=0", w => w.x >= 0], ["x", w => w.x],
  ]
  const distinct = (rows, key) => new Set(rows.map(key)).size
  for (const [prior, known] of facts) for (const [grant, allowed] of facts) {
    for (const [guard, enabled] of facts.slice(0, 3)) {
      // Absence is a different observation from a present zero.
      const trace = w => enabled(w) ? Math.floor(w.x / 2) : null
      const program = inputs + ` reveal x/2 to r when ${guard};`
      for (const bits of [0, 1, 2]) for (const rule of ["", "retain r 2 values of x;", "preserve r b;"]) {
        const policy = inputs + ` assume x>=-2 && x<=2; observer r budget ${bits};
          knows r ${prior}; allow r ${grant}; ${rule}`
        const expected = worlds.every(w => {
          const base = worlds.filter(v => known(w) === known(v))
          const cell = base.filter(v => trace(w) === trace(v))
          return base.every(v => allowed(w) !== allowed(v) || trace(w) === trace(v))
            && distinct(base, trace) <= 2 ** bits
            && (!rule.startsWith("retain") || distinct(cell, v => v.x) >= 2)
            && (!rule.startsWith("preserve") || distinct(cell, v => v.b) === distinct(base, v => v.b))
        })
        assert.equal(check(policy, program), expected, policy + program)
      }
    }
  }
})

function certifiedExample(program, mode = "", policy = "") {
  const tmp = mkdtempSync(join(tmpdir(), "raspel-proof-"))
  try {
    const dir = join(tmp, "bundle")
    const source = join(tmp, "step.ras")
    const contract = mode ? join(tmp, "policy.rpl") : "../examples/fees/fees.rpl"
    if (mode) writeFileSync(contract, policy)
    writeFileSync(source, program)
    execFileSync("cargo", ["run", "--locked", "--quiet", "--manifest-path", "../compiler/Cargo.toml",
      "--", "certify", ...(mode ? [mode] : []), contract, source, "-o", dir],
      { cwd: new URL("../", import.meta.url), env: { ...process.env, RASPEL_Z3: join(tmp, "no-z3") } })
    if (mode === "--analysis") return [...readFileSync(join(dir, "program.rproof"))]
    return ["program.wasm", "program.rproof"].map(file => [...readFileSync(join(dir, file))])
  } finally { rmSync(tmp, { recursive: true, force: true }) }
}
const first = read("../../examples/fees/first.ras").toString()
const second = read("../../examples/fees/second.ras").toString()
const neutral = "input balance: Int; reveal true to shop;"
const bundle = certifiedExample(first)
const certificates = [bundle, certifiedExample(second), certifiedExample(neutral)]
const programs = [first, second, neutral]

const balanceRules = read("../../examples/lift/balance.rpl").toString()
const balanceStep = read("../../examples/lift/balance.ras").toString()
const tailRules = read("../../examples/lift/tail.rpl").toString().replace("1999999", "2000000")
const tailStep = read("../../examples/lift/tail.ras").toString()
const quotes = read("../../examples/lift/composition/balance.rpl").toString()
const quotePrograms = ["reveal true to shop;", "reveal balance >= 49 to shop;", "reveal balance >= 50 to shop;"]
  .map(step => "input balance: Int; " + step)
const quotePairs = quotePrograms.map(step => certifiedExample(step, "--lift", quotes))
const probability = {
  balanceRules, balanceStep, tailRules, tailStep,
  pair: certifiedExample(balanceStep, "--lift", balanceRules),
  analysis: certifiedExample(tailStep, "--analysis", tailRules),
}

function temporalExample() {
  const tmp = mkdtempSync(join(tmpdir(), "raspel-temporal-"))
  try {
    const dir = join(tmp, "bundle")
    execFileSync("cargo", ["run", "--locked", "--quiet", "--manifest-path", "../compiler/Cargo.toml",
      "--example", "temporal", "--", dir], { cwd: new URL("../", import.meta.url) })
    execFileSync("cargo", ["run", "--locked", "--quiet", "--manifest-path", "../compiler/Cargo.toml",
      "--example", "bounded_temporal", "--", join(dir, "long")], { cwd: new URL("../", import.meta.url) })
    execFileSync("cargo", ["run", "--locked", "--quiet", "--manifest-path", "../compiler/Cargo.toml",
      "--example", "refinement", "--", join(dir, "adaptive")], { cwd: new URL("../", import.meta.url) })
    const file = name => [...readFileSync(join(dir, name))]
    const source = name => readFileSync(join(dir, "adaptive", name), "utf8")
    return {
      adaptive: {
        policy: source("policy.rpl"), silent: source("silent.ras"), signal: source("signal.ras"),
        start: file("adaptive/silent.wasm"), end: file("adaptive/signal.wasm"),
        selective: file("adaptive/selective.rproof"), selectiveEarly: file("adaptive/selective-early.rproof"),
        selectiveLong: file("adaptive/selective-long.rproof"),
        safe: file("adaptive/safe.rproof"), early: file("adaptive/early.rproof"),
        long: file("adaptive/long.rproof"), coarse: file("adaptive/coarse.rproof"),
      },
      long: {
        policy: readFileSync(join(dir, "long/policy.rpl"), "utf8"),
        source: readFileSync(join(dir, "long/silent.ras"), "utf8"),
        sticky: file("long/sticky.rproof"),
        bit: readFileSync(join(dir, "long/bit.ras"), "utf8"), bitWasm: file("long/bit.wasm"),
        once: file("long/once.rproof"), twice: file("long/twice.rproof"),
        rotations: Array.from({ length: 6 }, (_, i) => file(`long/rotation-${i}.rproof`)),
        wasm: file("long/silent.wasm"), run: file("long/run.rproof"), steps: file("long/steps.rproof"),
      },
      policy: read("../../examples/lift/temporal/wallet.rpl").toString(),
      two: read("../../examples/transitions/at-least-2.ras").toString(),
      three: read("../../examples/transitions/at-least-3.ras").toString(),
      four: read("../../examples/lift/temporal/at-least-4.ras").toString(),
      a: file("two.wasm"), b: file("four.wasm"), c: file("three.wasm"),
      proof: file("wallet.rproof"), followup: file("three.rproof"), rejected: file("rejected.rproof"),
    }
  } finally { rmSync(tmp, { recursive: true, force: true }) }
}
const plan = temporalExample()

for (const engine of [chromium, webkit]) {
  test(engine.name() + " local admission and recovery", async t => {
    const server = createServer((req, res) => {
      const asset = assets.get(req.url)
      if (!asset) return res.writeHead(404).end()
      res.writeHead(200, { "Content-Type": asset[0],
        "Content-Security-Policy": "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'" })
      res.end(asset[1])
    })
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve))
    t.after(() => server.close())
    const origin = "http://127.0.0.1:" + server.address().port
    const profile = mkdtempSync(join(tmpdir(), "raspel-profile-"))
    let context = await engine.launchPersistentContext(profile)
    t.after(async () => {
      await context.close()
      rmSync(profile, { force: true, recursive: true })
    })
    const external = []
    context.on("request", request => {
      if (new URL(request.url()).origin !== origin || request.method() !== "GET") external.push(request.url())
    })
    const [left, right] = await Promise.all([context.newPage(), context.newPage()])
    await Promise.all([left.goto(origin), right.goto(origin)])
    const call = (page, method, ...args) => page.evaluate(async ({ method, args }) => {
      const { Raspel } = await import("/index.js")
      return new Raspel("/worker.js")[method](...args)
    }, { method, args })
    const ok = true, no = false
    const fees = { id: "fees", policy: read("../../examples/fees/fees.rpl").toString() }
    const adaptive = await left.evaluate(async p => {
      const { verifyTemporalPlan } = await import("/proof.js")
      const states = Array.from({ length: 8 }, (_, i) => [i >> 2, (i >> 1) & 1, i & 1])
      const kernel = states.map(state => ({
        from: state.map(x => [BigInt(x), BigInt(x)]),
        branches: states.map(dest => ({
          by: dest.map((v, i) => BigInt(v - state[i])),
          weight: 4 + (2 * state[2] - 1) * (2 * dest[0] - 1 + 2 * (2 * dest[2] - 1)),
        })),
      }))
      const run = async (proof, ticks, kind = "advanceAdaptive") => {
        const steps = [
          { kind: "release", program: p.silent, wasm: new Uint8Array(p.start) },
          { kind, ticks },
          { kind: "release", program: p.signal, wasm: new Uint8Array(p.end) },
        ]
        return verifyTemporalPlan(p.policy, kernel, steps, new Uint8Array(proof)).then(() => true, () => false)
      }
      return [
        await run(p.selective, 3n, "advanceSelective"),
        await run(p.selectiveLong, 1_000_000_000n, "advanceSelective"),
        await run(p.selectiveEarly, 2n, "advanceSelective"),
        await run(p.selective, 3n), await run(p.safe, 3n, "advanceSelective"),
        await run(p.selective, 0n, "advanceSelective"),
        await run(p.safe, 3n), await run(p.long, 1_000_000_000n),
        await run(p.early, 2n), await run(p.coarse, 3n, "advanceCompressed"),
        await run(p.safe, 3n, "advanceCompressed"), await run(p.safe, 2n),
        await run(p.safe, 0n), await run(p.safe, 3n + (1n << 64n)), await run(p.safe, 3),
      ]
    }, plan.adaptive)
    assert.deepEqual(adaptive, [
      true, true, false, false, false, false,
      true, true, false, false, false, false, false, false, false,
    ])
    const temporal = await left.evaluate(async p => {
      const { verifyTemporalPlan, verifiedModule } = await import("/proof.js")
      const kernel = [
        { from: [[0n,4n]], branches: [{ by: [0n], weight: 1 }, { by: [1n], weight: 1 }] },
        { from: [[5n,5n]], branches: [{ by: [0n], weight: 2 }] },
      ]
      const a = { kind: "release", program: p.two, wasm: new Uint8Array(p.a) }
      const b = { kind: "release", program: p.four, wasm: new Uint8Array(p.b) }
      const c = { kind: "release", program: p.three, wasm: new Uint8Array(p.c) }
      const advance = { kind: "advance" }
      const steps = [a, advance, b]
      const proof = new Uint8Array(p.proof)
      const valid = await verifyTemporalPlan(p.policy, kernel, steps, proof)
      await verifiedModule(p.policy, c.program, c.wasm, new Uint8Array(p.followup))
      // Replace the final record with the standalone certificate for 3.
      // Its policy, program and Wasm are authentic, but the sequence is unsafe.
      const forged = new Uint8Array(p.rejected)
      const refresh = [0n, 1n].map(x => ({
        from: [[x,x]], branches: [0n,1n].map(y => ({by: [y - x], weight: 1})),
      }))
      const first = { kind: "release", program: p.long.source, wasm: new Uint8Array(p.long.wasm) }
      const run = (ticks, bytes = p.long.run) => verifyTemporalPlan(p.long.policy, refresh,
        [first, { kind: "advanceBy", ticks }], new Uint8Array(bytes))
      await run(1000000000n)
      const sticky = [0n, 1n].map(x => ({
        from: [[x, x]], branches: [{ by: [0n], weight: 3 }, { by: [1n - 2n*x], weight: 1 }],
      }))
      const compressed = (ticks, kind = "advanceCompressed", bytes = p.long.sticky) =>
        verifyTemporalPlan(p.long.policy, sticky, [first, { kind, ticks }], new Uint8Array(bytes))
      await compressed(1_000_000_000n)
      const show = { kind: "release", program: p.long.bit, wasm: new Uint8Array(p.long.bitWasm) }
      const once = [first, { kind: "advanceCompressed", ticks: 1_000_000_000n }, show]
      const twice = [...once, { kind: "advanceCompressed", ticks: 1n }, show]
      await verifyTemporalPlan(p.long.policy, sticky, once, new Uint8Array(p.long.once))
      const tampered = p.long.sticky.slice()
      tampered[4] = 2
      await verifyTemporalPlan(p.long.policy, refresh, [first, ...Array(65).fill(advance)],
        new Uint8Array(p.long.steps))
      const rotation = [
        { from: [[0n,4n]], branches: [{ by: [1n], weight: 3 }] },
        { from: [[5n,5n]], branches: [{ by: [-5n], weight: 3 }] },
      ]
      const rotated = []
      for (const [offset, bytes] of p.long.rotations.entries()) {
        const tick = { kind: "advanceBy", ticks: 6_000_000_000n + BigInt(offset) }
        rotated.push(await verifyTemporalPlan(p.policy, rotation, [a,tick,a], new Uint8Array(bytes))
          .then(() => true, () => false))
      }
      const attempts = [
        verifyTemporalPlan(p.long.policy, sticky, twice, new Uint8Array(p.long.twice)),
        compressed(1_000_000_000n, "advanceBy"), compressed(0n), compressed(999_999_999n),
        compressed(1_000_000_000n, "advanceCompressed", tampered),
        run(1000000001n), run(1000000000n + (1n << 64n)), run(-1n),
        run(1000000000), run(1000000000n, p.long.run.slice(0, -1)),
        verifyTemporalPlan(p.policy, kernel, [a,advance,c], forged),
        verifyTemporalPlan(p.policy, kernel, [a,b,advance], proof),
        verifyTemporalPlan(p.policy, kernel, [a,advance,{ ...b, wasm: c.wasm }], proof),
        verifyTemporalPlan(p.policy, kernel, steps, proof.slice(0, -1)),
        verifyTemporalPlan(p.policy, kernel, steps, proof, "/wrong-profile.js"),
        verifyTemporalPlan(p.policy, kernel.slice(1), steps, proof),
        verifyTemporalPlan(p.policy, [{...kernel[0], from: [[0n,4n + (1n<<64n)]]},kernel[1]], steps, proof),
        verifyTemporalPlan(p.policy, [{...kernel[0], branches: [{ by:[0n], weight: 1.5 }]}], steps, proof),
        verifyTemporalPlan(p.policy, kernel, steps, new Uint8Array(p.followup)),
      ]
      return { analysis: valid === undefined, rotated, denied: await Promise.all(attempts.map(
        attempt => attempt.then(() => false, () => true))) }
    }, plan)
    assert.deepEqual(temporal, {
      analysis: true, rotated: [true,false,true,true,true,false], denied: Array(19).fill(true),
    })
    const lift = await left.evaluate(async ({balanceRules, balanceStep, tailRules, tailStep, pair, analysis}) => {
      const { verifiedModule, verifyLiftAnalysis, startCertifiedSession } = await import("/proof.js")
      const [bytes, tree] = pair.map(v => new Uint8Array(v))
      const tail = new Uint8Array(analysis)
      const executable = await verifiedModule(balanceRules, balanceStep, bytes, tree)
      const instance = await WebAssembly.instantiate(executable)
      const decisions = [0n, 1n << 62n].map(x => instance.exports.evaluate(x).map(Number))
      const only = await verifyLiftAnalysis(tailRules, tailStep, tail)
      // Even with the expected policy and embedded header both changed,
      // the same valid cover cannot establish a tighter probability bound.
      const tighter = balanceRules.replace("shop 4 1/2", "shop 3 1/2")
      const edited = tree.slice()
      edited.set(new TextEncoder().encode(tighter), 9)
      const wrongModule = bytes.slice()
      wrongModule[wrongModule.length - 1] ^= 1
      const attempts = [
        verifiedModule(tighter, balanceStep, bytes, edited),
        verifiedModule(balanceRules, balanceStep, wrongModule, tree),
        verifiedModule(balanceRules, balanceStep, bytes, tree.slice(0, -1)),
        verifiedModule(tailRules, tailStep, bytes, tail),
        verifyLiftAnalysis(balanceRules, balanceStep, tree),
        verifyLiftAnalysis(tailRules, tailStep, tail.slice(0, -1)),
        verifyLiftAnalysis(tailRules, tailStep, tail, "/stale-worker.js"),
        startCertifiedSession({ id: "measured", policy: tailRules }, tailStep, bytes, tail),
      ]
      const rejected = await Promise.all(attempts.map(p => p.then(() => false, () => true)))
      return { decisions, analysisOnly: only === undefined, rejected }
    }, probability)
    assert.deepEqual(lift.decisions, [[1,1,0],[1,1,1]])
    assert.equal(lift.analysisOnly, true)
    assert.deepEqual(lift.rejected, Array(8).fill(true))
    // Session admission checks the union of disclosures before returning a module.
    const quote = (page, i, start = false, worker) => page.evaluate(
      async ({ policy, step, pair, start, worker }) => {
        const api = await import("/proof.js")
        const op = start ? api.startCertifiedSession : api.admitCertifiedModule
        const [module, proof] = pair.map(bytes => new Uint8Array(bytes))
        const verified = await op({ id: "measured", policy }, step, module, proof, worker)
        return (await WebAssembly.instantiate(verified)).exports.evaluate(49n).map(Number)
      }, { policy: quotes, step: quotePrograms[i], pair: quotePairs[i], start, worker })
    await assert.rejects(quote(left, 1))
    assert.deepEqual(await quote(left, 0, true), [1,1,1])
    await assert.rejects(quote(right, 1, true))
    await assert.rejects(quote(left, 1, false, "/abort-proof.js"))
    const concurrent = await Promise.allSettled([quote(left, 1), quote(right, 2)])
    assert.equal(concurrent.filter(r => r.status === "fulfilled").length, 1)
    const acceptedQuote = concurrent[0].status === "fulfilled" ? 1 : 2
    await assert.rejects(quote(left, 3 - acceptedQuote))
    assert.deepEqual(await quote(right, acceptedQuote), [1,1,2 - acceptedQuote])
    const checked = await left.evaluate(async ({ policy, first, second, bundle }) => {
      const { verifiedModule } = await import("/proof.js")
      const [wasm, proof] = bundle.map(bytes => new Uint8Array(bytes))
      const pending = verifiedModule(policy, first, wasm, proof)
      wasm.fill(0)
      const module = await pending
      const instance = await WebAssembly.instantiate(module)
      const outputs = [-1n, 5099n, 5100n, 10001n].map(x => instance.exports.evaluate(x).map(Number))
      const original = new Uint8Array(bundle[0])
      const rejected = await Promise.all([
        verifiedModule(policy, first, wasm, proof),
        verifiedModule(policy, first, original, proof.slice(0, -1)),
        verifiedModule(policy, second, original, proof),
        verifiedModule(policy + " ", first, original, proof),
      ].map(p => p.then(() => false, () => true)))
      return { outputs, rejected }
    }, { policy: fees.policy, first, second, bundle })
    assert.deepEqual(checked.outputs, [[0,0,0], [1,1,0], [1,1,1], [0,0,0]])
    assert.deepEqual(checked.rejected, [true,true,true,true])
    const admit = (page, index, start = false, worker, session = "certs") => page.evaluate(
      async ({ policy, program, pair, start, worker, session }) => {
        const api = await import("/proof.js")
        const [bytes, proof] = pair.map(data => new Uint8Array(data))
        const op = start ? api.startCertifiedSession : api.admitCertifiedModule
        const module = await op({ id: session, policy }, program, bytes, proof, worker)
        return (await WebAssembly.instantiate(module)).exports.evaluate(5100n).map(Number)
      }, { policy: fees.policy, program: programs[index], pair: certificates[index], start, worker, session })
    const saved = page => page.evaluate(async () => {
      return new Promise((resolve, reject) => {
        const open = indexedDB.open("raspel.browser", 1)
        open.onsuccess = () => {
          const read = open.result.transaction("sessions").objectStore("sessions").get("session/certs")
          read.onsuccess = () => { resolve([...read.result.frame]); open.result.close() }
          read.onerror = reject
        }
      })
    })
    await assert.rejects(admit(left, 0))
    await assert.rejects(admit(left, 0, true, "/stale-worker.js"))
    assert.deepEqual(await admit(left, 2, true), [1,1,1])
    await assert.rejects(admit(left, 0, true))
    await assert.rejects(call(left, "createMachine", { ...fees, id: "certs" }))
    const baseline = await saved(left)
    await assert.rejects(admit(left, 0, false, "/abort-proof.js"))
    assert.deepEqual(await saved(right), baseline)
    const race = await Promise.allSettled([admit(left, 0), admit(right, 1)])
    assert.equal(race.filter(r => r.status === "fulfilled").length, 1)
    const win = race[0].status === "fulfilled" ? 0 : 1
    const checkpoint = await saved(left)
    assert.equal(Buffer.from(checkpoint).includes(programs[win]), false)
    assert.deepEqual(await admit(right, win), [1,1,1-win])
    await left.reload()
    await assert.rejects(admit(left, 1-win))
    assert.deepEqual(await saved(right), checkpoint)
    const words = "input x: Int; observer r budget 64; allow r x;"
    const query = expr => "input x: Int; reveal " + expr + " to r;"
    assert.equal(await call(left, "verifyMachine", words, query("x / 3")), ok)
    assert.equal(await call(left, "verifyMachine", words, query("(x+1)-1")), no)
    assert.equal(await call(left, "verifyMachine", words, query("x - x")), ok)
    assert.equal(await call(left, "verifyMachine", words, query("x * -1")), no)
    await assert.rejects(call(left, "verifyMachine", words, query("x / -1")))
    await assert.rejects(call(left, "verifyMachine", words, query("x*x")))
    await assert.rejects(call(left, "verifyMachine", words + "assume x > 0 && x < 0;", query("x")))
    assert.equal(await call(left, "verifyMachine", fees.policy, first), ok)
    assert.equal(await call(left, "verifyMachine", fees.policy, second), ok)
    await assert.rejects(call(left, "createMachine", wallet))
    await assert.rejects(call(left, "admitMachine", fees, first))
    const fault = { ...fees, id: "fault" }
    assert.equal(await call(left, "createMachine", fault), ok)
    await assert.rejects(left.evaluate(async ({ fault, first }) => {
      const { Raspel } = await import("/index.js")
      return new Raspel("/abort.js").admitMachine(fault, first)
    }, { fault, first }))
    assert.equal(await call(right, "admitMachine", fault, second), ok)
    assert.equal(await call(left, "createMachine", fees), ok)
    await assert.rejects(call(left, "createMachine", fees))
    await assert.rejects(call(left, "create", { ...wallet, id: fees.id }))
    const attempts = await Promise.all([call(left, "admitMachine", fees, first),
      call(right, "admitMachine", fees, second)])
    assert.deepEqual([...attempts].sort(), [no, ok])
    const accepted = attempts[0] ? first : second
    const refused = attempts[0] ? second : first
    await left.reload()
    await assert.rejects(call(left, "admitMachine", { ...fees, policy: fees.policy + " " }, accepted))
    await assert.rejects(call(left, "admitMachine", fees, "bad source"))
    assert.equal(await call(left, "admitMachine", fees, refused), no)
    assert.equal(await call(right, "admitMachine", fees, accepted), ok)
    const inputs = "input x: Int; input y: Int; input z: Int;"
    const rules = inputs + "observer team budget unlimited; allow team x+y+z; allow team x+y; retain team 2 values of z;"
    const total = inputs + "reveal x+y+z to team;"
    const reports = read("../../examples/overlap/reports.rpl").toString()
    const joint = read("../../examples/overlap/both.ras").toString()
    assert.equal(await call(left, "verifySums", reports, joint), no)
    assert.equal(await call(left, "verifySums", reports, joint.replace("23000", "25000")), ok)
    await assert.rejects(call(left, "verifyNested", reports, joint))
    await assert.rejects(call(left, "verifySums", reports, "malformed"))
    const cycle = inputs + "assume x>=0 && x<=2 && y>=0 && y<=2 && z>=0 && z<=2;" +
      "observer r budget 3; allow r x; allow r y; allow r z; retain r 2 values of x;"
    const triangles = inputs + "reveal x+y==2 to r; reveal y+z==2 to r; reveal z+x==2 to r;"
    assert.equal(await call(left, "verifySums", cycle, triangles), no)
    assert.equal(await call(left, "verifySums", cycle.replace("2 values", "1 values"), triangles), ok)
    await assert.rejects(call(left, "verifySums", cycle.replaceAll("<=2", "<=500"), triangles))
    const receiptPolicy = read("../../examples/receipts/lender.rpl").toString()
    const receiptProgram = read("../../examples/receipts/both.ras").toString()
    assert.equal(await call(left, "verifyNested", receiptPolicy, receiptProgram), no)
    assert.equal(await call(left, "verifyNested", receiptPolicy, receiptProgram.replace("33000", "35000")), ok)
    await assert.rejects(call(left, "verifyNested", rules, total))
    await assert.rejects(call(left, "verifyNested", receiptPolicy, "malformed"))
    assert.equal(await call(left, "verifyAffine", rules, total), ok)
    assert.equal(await call(left, "verifyAffine", rules, total + "reveal x+y to team;"), no)
    await assert.rejects(call(left, "verifyAffine", rules + "assume x >= 0;", total))
    await assert.rejects(call(left, "verifyAffine", rules, inputs + "reveal x*y to team;"))
    assert.equal(await call(left, "verify", coalition, a), ok)
    assert.equal(await call(left, "verify", coalition, b), ok)
    await assert.rejects(call(left, "admit", coalition, a), /could not verify/)
    assert.equal(await call(left, "create", coalition), ok)
    const pair = await Promise.all([call(left, "admit", coalition, a), call(right, "admit", coalition, b)])
    assert.deepEqual([...pair].sort(), [no, ok])
    const [winner, loser] = pair[0] === ok ? [a, b] : [b, a]
    await left.reload()
    await assert.rejects(call(left, "create", coalition))
    await assert.rejects(call(left, "admit", { ...coalition, policy: coalition.policy + " " }, loser))
    await assert.rejects(call(left, "admit", { ...coalition, transition: "assume true;" }, loser))
    await assert.rejects(call(left, "admit", coalition, "nonsense"))
    assert.equal(await call(left, "admit", coalition, loser), no)
    assert.equal(await call(left, "admit", coalition, winner), ok)
    await assert.rejects(call(left, "verify", { ...wallet, policy: "input x: Text; observer a budget 1;" }, a))
    await assert.rejects(call(left, "admit", coalition, "a".repeat(65537)))
    assert.equal(await call(left, "create", wallet), ok)
    assert.equal(await call(right, "admit", wallet, two), ok)
    assert.equal(await call(left, "advance", wallet), ok)
    await right.reload()
    assert.equal(await call(right, "admit", wallet, three), no)
    assert.equal(await call(right, "admit", wallet, two), ok)
    // Exercise the real local worker and a controlled extension boundary.
    const companion = await context.newPage()
    await companion.goto(origin)
    const results = await companion.evaluate(async () => {
      const { Raspel } = await import("/index.js")
      const { admitWitnessedPredicate } = await import("/witness.js")
      const local = new Raspel("/worker.js")
      const id = "a".repeat(32)
      const config = { subjects: ["1".repeat(64)], predicate: "2".repeat(64), secret: "ignored" }
      const requests = []
      let mode = "allow"
      const runtime = { async sendMessage(extensionId, request) {
        if (extensionId !== id) throw new Error("wrong companion")
        requests.push(request)
        if (mode === "offline") throw new Error("offline")
        return { version: 1, nonce: mode === "stale" ? requests[0].nonce : request.nonce,
          allowed: mode === "invalid" ? "false" : mode !== "deny" }
      } }
      if (!globalThis.chrome) globalThis.chrome = {}
      Object.defineProperty(globalThis.chrome, "runtime", { value: runtime })
      const attempt = async (input = config) => {
        try { return await admitWitnessedPredicate(local, input, id) } catch { return "blocked" }
      }
      const pending = attempt()
      config.subjects[0] = "4".repeat(64)
      const outcomes = [await pending]
      config.subjects[0] = "1".repeat(64)
      for (mode of ["deny", "offline", "invalid", "stale"]) outcomes.push(await attempt())
      mode = "allow"
      outcomes.push(await attempt({ ...config, predicate: "3".repeat(64) }))
      outcomes.push(await attempt({ ...config, subjects: ["bad"] }))
      return { outcomes, requests }
    })
    assert.deepEqual(results.outcomes, [true, false, "blocked", "blocked", "blocked", false, "blocked"])
    assert.equal(results.requests.length, 6)
    assert.equal(new Set(results.requests.map(r => r.nonce)).size, 6)
    for (const req of results.requests) {
      assert.deepEqual(Object.keys(req).sort(), ["nonce", "predicate", "subjects", "version"])
      assert.deepEqual(req.subjects, ["1".repeat(64)])
      assert.match(req.nonce, /^[0-9a-f]{64}$/)
    }
    await companion.close()
    const charge = (page, subjects, predicate) => call(page, "admitPredicate", { subjects, predicate })
    assert.equal(await charge(left, ["a", "b"], "p"), ok)
    assert.equal(await charge(right, ["b", "a"], "p"), ok)
    assert.equal(await charge(right, ["b"], "p"), no)
    assert.equal(await charge(right, ["b", "c"], "p"), no)
    assert.equal(await charge(right, ["c", "b"], "q"), no)
    assert.equal(await charge(left, ["c"], "different"), ok)
    await assert.rejects(charge(left, ["d", "d"], "p"))
    await assert.rejects(charge(left, [], "p"))
    assert.deepEqual((await Promise.all([
      charge(left, ["z", "x"], "one"), charge(right, ["x", "y"], "two"),
    ])).sort(), [no, ok])
    // The first write is already queued when the second fails.
    await assert.rejects(left.evaluate(async () => {
      const { Raspel } = await import("/index.js")
      return new Raspel("/abort.js").admitPredicate({ subjects: ["u", "v"], predicate: "p" })
    }))
    assert.equal(await charge(right, ["u", "v"], "q"), ok)
    await right.evaluate(async () => {
      const open = indexedDB.open("raspel.browser")
      await new Promise((resolve, reject) => {
        open.onsuccess = () => {
          const tx = open.result.transaction("sessions", "readwrite")
          tx.objectStore("sessions").put({ key: "session/joint", version: 1, tag: "", frame: "broken" }, "session/joint")
          tx.oncomplete = resolve
          tx.onabort = reject
          open.result.close()
        }
      })
    })
    await assert.rejects(call(left, "admit", coalition, winner))
    await assert.rejects(left.evaluate(async () => {
      const { Raspel } = await import("/index.js")
      return new Raspel("/missing.js").create({ id: "missing" })
    }))
    assert.deepEqual(external, [])
    await context.close()
    context = await engine.launchPersistentContext(profile)
    const reopened = await context.newPage()
    await reopened.goto(origin)
    await assert.rejects(quote(reopened, 3 - acceptedQuote))
    assert.deepEqual(await quote(reopened, acceptedQuote), [1,1,2 - acceptedQuote])
    await assert.rejects(admit(reopened, 1-win))
    assert.deepEqual(await admit(reopened, win), [1,1,1-win])
    assert.deepEqual(await saved(reopened), checkpoint)
    assert.equal(await call(reopened, "admitMachine", fees, refused), no)
    assert.equal(await call(reopened, "admit", wallet, three), no)
    assert.equal(await charge(reopened, ["a", "b"], "other"), no)
    assert.equal(await charge(reopened, ["a", "b"], "p"), ok)
  })
}

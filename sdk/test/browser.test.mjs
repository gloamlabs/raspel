import assert from "node:assert/strict"
import { createServer } from "node:http"
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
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
  ["/index.js", ["text/javascript", read("../dist/index.js")]],
  ["/worker.js", ["text/javascript", read("../dist/worker.js")]],
  ["/abort.js", ["text/javascript", `
    const put = IDBObjectStore.prototype.put
    let writes = 0
    IDBObjectStore.prototype.put = function (...args) {
      if (++writes === 2) throw new DOMException("simulated quota failure", "QuotaExceededError")
      return put.apply(this, args)
    }
    import "./worker.js"
  `]],
  ["/raspel.wasm", ["application/wasm", read("../dist/raspel.wasm")]],
])
test("standalone module has no network, storage or solver imports", () => {
  assert.deepEqual(WebAssembly.Module.imports(new WebAssembly.Module(assets.get("/raspel.wasm")[1])), [])
})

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
    const inputs = "input x: Int; input y: Int; input z: Int;"
    const rules = inputs + "observer team budget unlimited; allow team x+y+z; allow team x+y; retain team 2 values of z;"
    const total = inputs + "reveal x+y+z to team;"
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
    assert.equal(await call(reopened, "admit", wallet, three), no)
    assert.equal(await charge(reopened, ["a", "b"], "other"), no)
    assert.equal(await charge(reopened, ["a", "b"], "p"), ok)
  })
}

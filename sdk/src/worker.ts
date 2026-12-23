import type { Policy, Request } from "./index.js"

type Verdict = "verified" | "denied"
type Core = {
  memory: WebAssembly.Memory
  prepare: (length: number) => number
  step: (mode: number, policy: number, edge: number, source: number) => number
  result: () => number
}
const encoder = new TextEncoder()
const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })
function requireValid(ok: unknown): asserts ok {
  if (!ok) throw new Error("Invalid Raspel request or session")
}
function field(value: string, limit = 65536): Uint8Array {
  requireValid(typeof value === "string" && value.length <= limit)
  const bytes = encoder.encode(value)
  requireValid(bytes.length <= limit && decoder.decode(bytes) === value)
  return bytes
}

// The Wasm module has no host imports. No asynchronous work may intervene
// between reading a snapshot and staging the next one inside a transaction.
async function load() {
  const response = await fetch(new URL("./raspel.wasm", import.meta.url), {
    credentials: "omit", mode: "same-origin", redirect: "error",
  })
  requireValid(response.ok)
  const { instance } = await WebAssembly.instantiate(await response.arrayBuffer(), {})
  const core = instance.exports as unknown as Core
  return (mode: 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8, config: Policy, source: string, snapshot = ""): string | null => {
    const rules = field(config.policy)
    const edge = field(config.transition)
    const program = field(source)
    const saved = field(snapshot, 1_180_000)
    const ptr = core.prepare(rules.length + edge.length + program.length + saved.length)
    requireValid(ptr > 0)
    const bytes = new Uint8Array(core.memory.buffer)
    let offset = ptr
    for (const part of [rules, edge, program, saved]) {
      bytes.set(part, offset)
      offset += part.length
    }
    const n = core.step(mode, rules.length, edge.length, program.length)
    requireValid(n >= 0 && n <= 1_180_000)
    return n ? decoder.decode(new Uint8Array(core.memory.buffer, core.result(), n)) : null
  }
}
type Check = Awaited<ReturnType<typeof load>>
type Row = { version: 1, key: string, tag: string, frame: string }
const storeName = "sessions"
function open(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open("raspel.browser", 1)
    request.onupgradeneeded = () => request.result.createObjectStore(storeName)
    request.onerror = request.onblocked = () => reject(new Error("Storage unavailable"))
    request.onsuccess = () => resolve(request.result)
  })
}

// Keep every read, proof and write for the batch in one serialized transaction.
// Stage in JS until all proofs succeed. A denial must not charge earlier keys.
async function update(keys: string[], propose: (old?: Row) => Pick<Row, "tag" | "frame"> | null): Promise<Verdict> {
  const db = await open()
  try {
    return await new Promise<Verdict>((resolve, reject) => {
      const tx = db.transaction(storeName, "readwrite", { durability: "strict" })
      const store = tx.objectStore(storeName)
      let verdict: Verdict | undefined
      const fail = () => reject(new Error("Disclosure history unavailable"))
      tx.onabort = fail
      tx.oncomplete = () => verdict ? resolve(verdict) : fail()
      const staged: Row[] = []
      let pending = keys.length
      for (const key of keys) {
        const read = store.getAll(IDBKeyRange.only(key))
        read.onsuccess = () => {
          if (verdict === "denied") return
          try {
            const old = read.result[0] as Row | undefined
            if (read.result.length) {
              requireValid(old && old.version === 1 && old.key === key &&
                typeof old.tag === "string" && typeof old.frame === "string" && old.frame.length)
            }
            const next = propose(old)
            if (!next) { verdict = "denied"; return }
            staged.push({ version: 1, key, ...next })
            if (--pending === 0) {
              for (const row of staged) store.put(row, row.key)
              verdict = "verified"
            }
          } catch {
            tx.abort()
          }
        }
      }
    })
  } finally { db.close() }
}

function identity(id: string): string {
  requireValid(field(id, 512).length > 0)
  return id
}

// The first predicate and any different predicate may be independent facts.
// Their joint observation has four possible transcripts. A one-bit budget
// permits the first and exact repeats. A different predicate never commits.
const oneBit = {
  policy: "input original: Bool; input other: Bool; observer readers budget 1; allow readers original; allow readers other;",
  transition: "assume next_original == prev_original && next_other == prev_other;",
}
function question(variable: "original" | "other") {
  return "input " + variable + ": Bool; reveal " + variable + " to readers;"
}

function run(check: Check, request: Request): Verdict | Promise<Verdict> {
  switch (request.op) {
    case "machine":
    case "sums":
    case "nested":
    case "affine": {
      const mode = { machine: 4, nested: 7, sums: 8, affine: 3 } as const
      const proof = check(mode[request.op],
        { policy: request.policy, transition: "" }, request.program)
      requireValid(proof === null || proof === request.op)
      return proof === request.op ? "verified" : "denied"
    }
    case "createMachine":
    case "admitMachine": {
      requireValid(!("transition" in request.config))
      const config = { policy: request.config.policy, transition: "" }
      return update(["session/" + identity(request.config.id)], old => {
        const tag = "machine-v1"
        requireValid(request.op === "createMachine" ? !old : old && old.tag === tag)
        const frame = request.op === "createMachine"
          ? check(5, config, "")
          : check(6, config, request.program, old?.frame)
        return frame ? { tag, frame } : null
      })
    }
    case "verify": return check(1, request.config, request.program) ? "verified" : "denied"
    case "create":
    case "advance":
    case "admit": {
      const { config, op } = request
      return update(["session/" + identity(config.id)], old => {
        requireValid(op === "create" ? !old : old && old.tag === "")
        const frame = check(op === "create" ? 0 : op === "admit" ? 1 : 2,
          config, op === "admit" ? request.program : "", old?.frame)
        return frame ? { tag: "", frame } : null
      })
    }
    case "predicate": {
      const { subjects, predicate } = request.config
      requireValid(Array.isArray(subjects) && subjects.length > 0 && subjects.length <= 32)
      const keys = Array.from(subjects, s => "predicate/" + identity(s))
      requireValid(new Set(keys).size === keys.length)
      // Bind the exact set even when the caller supplies only a question id.
      const tag = JSON.stringify([identity(predicate), keys.sort()])
      return update(keys, old => {
        if (old) requireValid(old.tag.length > 0)
        const changed = old && tag !== old.tag
        const frame = check(1, oneBit, question(changed ? "other" : "original"), old?.frame)
        // Never rebind a subject, even if an inconsistent frame was restored.
        return frame && !changed ? { tag, frame } : null
      })
    }
    default: throw new Error("Unknown operation")
  }
}

self.onmessage = async ({ data }: MessageEvent<Request>) => {
  try { self.postMessage(await run(await load(), data)) }
  catch { self.postMessage("error") }
}

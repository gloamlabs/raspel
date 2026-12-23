export {}

type Checker = {
  memory: WebAssembly.Memory
  prepare: (size: number) => number
  candidate: (policy: number, source: number, wasm: number) => number
  compose: (name: number, mode: number) => number
  result: () => number
  temporal: (policy: number, request: number) => number
  analysis: (policy: number, source: number) => number
  accept: (policy: number, source: number, wasm: number) => number
}

function textField(value: string): Uint8Array {
  const bytes = new TextEncoder().encode(value)
  if (bytes.length > 32768 || new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes) !== value) {
    throw new Error("Invalid source")
  }
  return bytes
}

const tag = "certificate-v1"
const maxFrame = 1048576

// The same object store and key namespace as other Raspel sessions. A
// different mode cannot silently reset this history under the same ID.
async function commit(checker: Checker, id: string, action: "start" | "admit"): Promise<void> {
  if (typeof id !== "string" || !id) throw new Error()
  const name = textField(id)
  if (name.length > 512) throw new Error()
  const key = "session/" + id
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const open = indexedDB.open("raspel.browser", 1)
    open.onupgradeneeded = () => open.result.createObjectStore("sessions")
    open.onerror = open.onblocked = () => reject(new Error())
    open.onsuccess = () => resolve(open.result)
  })
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction("sessions", "readwrite", { durability: "strict" })
      const store = tx.objectStore("sessions")
      let staged = false
      tx.onabort = () => reject(new Error())
      tx.oncomplete = () => staged ? resolve() : reject(new Error())
      const read = store.getAll(IDBKeyRange.only(key))
      read.onsuccess = () => {
        try {
          const previous = read.result[0]
          let old = new Uint8Array()
          if (action === "start") {
            if (read.result.length) throw new Error()
          } else {
            if (previous?.key !== key || previous.version !== 1 || previous.tag !== tag ||
                !(previous.frame instanceof Uint8Array) || !previous.frame.length ||
                previous.frame.length > maxFrame) throw new Error()
            old = previous.frame
          }
          const ptr = checker.prepare(name.length + old.length)
          if (ptr <= 0) throw new Error()
          const input = new Uint8Array(checker.memory.buffer)
          input.set(name, ptr)
          input.set(old, ptr + name.length)
          const n = checker.compose(name.length, action === "start" ? 0 : 1)
          if (!(n > 0 && n <= maxFrame)) throw new Error()
          const frame = new Uint8Array(checker.memory.buffer, checker.result(), n).slice()
          store.put({ key, version: 1, tag, frame }, key)
          staged = true
        } catch { tx.abort() }
      }
    })
  } finally { db.close() }
}

self.onmessage = async ({ data }) => {
  try {
    const response = await fetch(new URL("./proof.wasm", import.meta.url), {
      credentials: "omit", mode: "same-origin", redirect: "error",
    })
    if (!response.ok) throw new Error()
    const { instance } = await WebAssembly.instantiate(await response.arrayBuffer(), {})
    const checker = instance.exports as unknown as Checker
    const rules = textField(data.policy)
    const source = textField(data.program)
    const module = new Uint8Array(data.bytes)
    const proof = new Uint8Array(data.certificate)
    let offset = checker.prepare(rules.length + source.length + module.length + proof.length)
    if (offset <= 0) throw new Error()
    const memory = new Uint8Array(checker.memory.buffer)
    for (const field of [rules, source, module, proof]) {
      memory.set(field, offset)
      offset += field.length
    }
    const action = data.action ?? "verify"
    if (action === "temporal") {
      if (source.length !== 0 || checker.temporal(rules.length, module.length) !== 1) throw new Error()
      self.postMessage({ verified: "temporal" })
    } else if (action === "analysis") {
      if (module.length !== 0 || checker.analysis(rules.length, source.length) !== 1) throw new Error()
      self.postMessage({ verified: "analysis" })
    } else if (action === "verify") {
      if (checker.accept(rules.length, source.length, module.length) !== 1) throw new Error()
      self.postMessage(await WebAssembly.compile(module))
    } else {
      if (action !== "start" && action !== "admit") throw new Error()
      if (checker.candidate(rules.length, source.length, module.length) !== 1) throw new Error()
      const compiled = await WebAssembly.compile(module)
      await commit(checker, data.id, action)
      self.postMessage({ committed: action, module: compiled })
    }
  } catch { self.postMessage(null) }
}

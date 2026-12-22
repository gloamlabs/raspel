export {}

type Checker = {
  memory: WebAssembly.Memory
  prepare: (size: number) => number
  accept: (policy: number, source: number, wasm: number) => number
}

function textField(value: string): Uint8Array {
  const bytes = new TextEncoder().encode(value)
  if (bytes.length > 32768 || new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes) !== value) {
    throw new Error("Invalid source")
  }
  return bytes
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
    if (checker.accept(rules.length, source.length, module.length) !== 1) throw new Error()
    // Compile exactly the checked snapshot. The worker never runs the guest.
    self.postMessage(await WebAssembly.compile(module))
  } catch { self.postMessage(null) }
}

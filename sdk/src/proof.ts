// The dedicated verifier has no dependency on the Raspel compiler or its worker.
export function verifiedModule(
  policy: string, program: string, wasm: Uint8Array, proof: Uint8Array,
  workerUrl: URL | string = new URL("./proof-worker.js", import.meta.url),
): Promise<WebAssembly.Module> {
  return new Promise((resolve, reject) => {
    const url = new URL(workerUrl, location.href)
    if (url.origin !== location.origin || !/^https?:$/.test(url.protocol) ||
        typeof policy !== "string" || typeof program !== "string" ||
        policy.length > 32768 || program.length > 32768 ||
        !(wasm instanceof Uint8Array) || !(proof instanceof Uint8Array) ||
        wasm.byteLength > 131072 || proof.byteLength > 131072) {
      throw new Error("Invalid Raspel proof request")
    }
    const worker = new Worker(url, { type: "module" })
    const finish = (module?: WebAssembly.Module) => {
      worker.terminate()
      clearTimeout(timer)
      if (module instanceof WebAssembly.Module) resolve(module)
      else reject(new Error("Raspel could not verify the module"))
    }
    const timer = setTimeout(() => finish(), 15000)
    worker.onmessage = ({ data }) => finish(data)
    worker.onerror = worker.onmessageerror = () => finish()
    try {
      // Snapshot even views backed by shared memory. No caller-owned view
      // is read again between validation and compilation.
      const bytes = new Uint8Array(wasm)
      const certificate = new Uint8Array(proof)
      worker.postMessage({ policy, program, bytes, certificate }, [bytes.buffer, certificate.buffer])
    } catch { finish() }
  })
}

// The dedicated verifier has no dependency on the Raspel compiler or its worker.
export interface CertificateSession {
  readonly id: string
  readonly policy: string
  readonly transition?: never
}

/** One independent certificate. No session is read or updated. */
export function verifiedModule(
  policy: string, program: string, wasm: Uint8Array, proof: Uint8Array, workerUrl?: URL | string,
): Promise<WebAssembly.Module> {
  return request("verify", { policy, id: "" }, program, wasm, proof, workerUrl)
}

/** Provision once by committing the first verified disclosure under a fresh ID. */
export function startCertifiedSession(
  session: CertificateSession, program: string, wasm: Uint8Array, proof: Uint8Array, workerUrl?: URL | string,
): Promise<WebAssembly.Module> {
  return request("start", session, program, wasm, proof, workerUrl)
}

/** Verify, compose and commit before returning the exact executable module. */
export function admitCertifiedModule(
  session: CertificateSession, program: string, wasm: Uint8Array, proof: Uint8Array, workerUrl?: URL | string,
): Promise<WebAssembly.Module> {
  return request("admit", session, program, wasm, proof, workerUrl)
}

function request(
  action: "verify" | "start" | "admit", session: CertificateSession,
  program: string, wasm: Uint8Array, proof: Uint8Array,
  workerUrl: URL | string = new URL("./proof-worker.js", import.meta.url),
): Promise<WebAssembly.Module> {
  return new Promise((resolve, reject) => {
    const { policy, id } = session
    const url = new URL(workerUrl, location.href)
    if (url.origin !== location.origin || !/^https?:$/.test(url.protocol) ||
        typeof policy !== "string" || typeof program !== "string" ||
        "transition" in session || typeof id !== "string" || id.length > 512 ||
        (action !== "verify" && !id) || policy.length > 32768 || program.length > 32768 ||
        !(wasm instanceof Uint8Array) || !(proof instanceof Uint8Array) ||
        wasm.byteLength > 131072 || proof.byteLength > 131072) {
      throw new Error("Invalid Raspel proof request")
    }
    const worker = new Worker(url, { type: "module" })
    const finish = (module?: WebAssembly.Module) => {
      worker.terminate()
      clearTimeout(timer)
      if (module instanceof WebAssembly.Module) resolve(module)
      else reject(new Error("Raspel could not verify or commit the module"))
    }
    const timer = setTimeout(() => finish(), 15000)
    // A previously cached stateless worker can only return a bare module.
    worker.onmessage = ({ data }) => finish(action === "verify" ? data :
      data?.committed === action ? data.module : undefined)
    worker.onerror = worker.onmessageerror = () => finish()
    try {
      const bytes = new Uint8Array(wasm)
      const certificate = new Uint8Array(proof)
      worker.postMessage({ action, id, policy, program, bytes, certificate }, [bytes.buffer, certificate.buffer])
    } catch { finish() }
  })
}

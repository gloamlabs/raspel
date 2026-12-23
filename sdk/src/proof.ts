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

/** Replay an infinite-count proof. Resolves without returning executable code. */
export function verifyLiftAnalysis(
  policy: string, program: string, proof: Uint8Array, workerUrl?: URL | string,
): Promise<void> {
  return request("analysis", { policy, id: "" }, program, new Uint8Array(), proof, workerUrl)
}

type Arguments = [session: CertificateSession, program: string, wasm: Uint8Array,
  proof: Uint8Array, workerUrl?: URL | string]
function request(action: "analysis" | "temporal", ...args: Arguments): Promise<void>
function request(action: "verify" | "start" | "admit", ...args: Arguments): Promise<WebAssembly.Module>
function request(
  action: "verify" | "start" | "admit" | "analysis" | "temporal", session: CertificateSession,
  program: string, wasm: Uint8Array, proof: Uint8Array,
  workerUrl: URL | string = new URL("./proof-worker.js", import.meta.url),
): Promise<WebAssembly.Module | void> {
  return new Promise((resolve, reject) => {
    const { policy, id } = session
    const preflight = action === "analysis" || action === "temporal"
    const cap = action === "temporal" ? 1048576 : 131072
    const url = new URL(workerUrl, location.href)
    if (url.origin !== location.origin || !/^https?:$/.test(url.protocol) ||
        typeof policy !== "string" || typeof program !== "string" ||
        "transition" in session || typeof id !== "string" || id.length > 512 ||
        ((action === "start" || action === "admit") && !id) || policy.length > 32768 || program.length > 32768 ||
        !(wasm instanceof Uint8Array) || !(proof instanceof Uint8Array) ||
        wasm.byteLength > cap || proof.byteLength > cap) {
      throw new Error("Invalid Raspel proof request")
    }
    const worker = new Worker(url, { type: "module" })
    const finish = (result?: unknown) => {
      worker.terminate()
      clearTimeout(timer)
      if (preflight && result === action) resolve()
      else if (!preflight && result instanceof WebAssembly.Module) resolve(result)
      else reject(new Error("Raspel could not verify or commit the module"))
    }
    const timer = setTimeout(() => finish(), 15000)
    // A previously cached stateless worker can only return a bare module.
    worker.onmessage = ({ data }) => finish(preflight ? data?.verified : action === "verify" ? data :
      data?.committed === action ? data.module : undefined)
    worker.onerror = worker.onmessageerror = () => finish()
    try {
      const bytes = new Uint8Array(wasm)
      const certificate = new Uint8Array(proof)
      worker.postMessage({ action, id, policy, program, bytes, certificate }, [bytes.buffer, certificate.buffer])
    } catch { finish() }
  })
}

export interface TransitionRow {
  readonly from: readonly (readonly [bigint, bigint])[]
  readonly branches: readonly { readonly by: readonly bigint[], readonly weight: number }[]
}

export type TemporalStep = { readonly kind: "advance" } |
  { readonly kind: "advanceBy", readonly ticks: bigint } |
  { readonly kind: "advanceCompressed", readonly ticks: bigint } |
  { readonly kind: "advanceSelective", readonly ticks: bigint } |
  { readonly kind: "advanceAdaptive", readonly ticks: bigint } |
  { readonly kind: "release", readonly program: string, readonly wasm: Uint8Array }

/** Check a complete, pinned schedule without running code or updating storage. */
export async function verifyTemporalPlan(
  policy: string, kernel: readonly TransitionRow[], steps: readonly TemporalStep[],
  proof: Uint8Array, workerUrl?: URL | string,
): Promise<void> {
  const invalid = () => { throw new Error("Invalid Raspel temporal plan") }
  if (typeof policy !== "string" || policy.length > 32768 ||
      !(proof instanceof Uint8Array) || proof.byteLength > 1048576 ||
      !Array.isArray(kernel) || !kernel.length || kernel.length > 1024 ||
      !Array.isArray(steps) || !steps.length || steps.length > 4096) invalid()
  // The verifier buffer is shared by the expected schedule and the proof.
  const buf = new Uint8Array(1048576)
  const view = new DataView(buf.buffer)
  let pos = 0
  const byte = (value: number) => { view.setUint8(pos++, value) }
  const word = (value: number) => {
    if (!Number.isInteger(value) || value < 0 || value > 0xffffffff) invalid()
    view.setUint32(pos, value, true)
    pos += 4
  }
  const signed = (value: bigint) => {
    if (typeof value !== "bigint" || BigInt.asIntN(64, value) !== value) invalid()
    view.setBigInt64(pos, value, true)
    pos += 8
  }
  const field = (data: Uint8Array) => {
    word(data.length)
    buf.set(data, pos)
    pos += data.length
  }
  word(kernel.length)
  let remaining = 4096
  for (const row of kernel) {
    if (!Array.isArray(row.from) || row.from.length > 16 || !Array.isArray(row.branches) ||
        !row.branches.length || row.branches.length > remaining) invalid()
    remaining -= row.branches.length
    byte(row.from.length)
    for (const range of row.from) {
      if (!Array.isArray(range) || range.length !== 2) invalid()
      signed(range[0])
      signed(range[1])
    }
    word(row.branches.length)
    for (const branch of row.branches) {
      if (!Array.isArray(branch.by) || branch.by.length !== row.from.length) invalid()
      word(branch.weight)
      for (const delta of branch.by) signed(delta)
    }
  }
  if (steps.length > 64) {
    byte(0)
    word(steps.length)
  } else byte(steps.length)
  const encode = new TextEncoder()
  const decode = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })
  for (const step of steps) {
    if (step.kind === "advance") { byte(0); continue }
    if (step.kind === "advanceBy" || step.kind === "advanceCompressed" ||
        step.kind === "advanceAdaptive" || step.kind === "advanceSelective") {
      const tag = { advanceBy: 2, advanceCompressed: 3, advanceAdaptive: 4, advanceSelective: 5 }[step.kind]
      const ticks = step.ticks
      if (typeof ticks !== "bigint" || ticks < (tag === 2 ? 2n : 1n) || ticks > 0xffffffffffffffffn) invalid()
      byte(tag)
      view.setBigUint64(pos, ticks, true)
      pos += 8
      continue
    }
    if (step.kind !== "release" || typeof step.program !== "string" || step.program.length > 32768 ||
        !(step.wasm instanceof Uint8Array) || step.wasm.length > 131072) invalid()
    const source = encode.encode(step.program)
    if (decode.decode(source) !== step.program || source.length > 32768) invalid()
    byte(1)
    field(source)
    field(step.wasm)
  }
  if (pos + encode.encode(policy).length + proof.byteLength > buf.length) invalid()
  return request("temporal", { policy, id: "" }, "", buf.subarray(0, pos), proof, workerUrl)
}

// The worker owns all storage and proof state. No release is authorized
// until its transaction has completed.
export interface Policy {
  readonly policy: string
  readonly transition: string
}
export interface Session extends Policy {
  readonly id: string
}
export interface MachineSession {
  readonly transition?: never
  readonly id: string
  readonly policy: string
}
export interface Predicate {
  /** Stable opaque identities for every subject in the same predicate. */
  readonly subjects: readonly string[]
  /** Stable identity of the exact question, including its parameters. The SDK also binds the subject set. */
  readonly predicate: string
}
export type Request =
  | { op: "createMachine", config: MachineSession }
  | { op: "admitMachine", config: MachineSession, program: string }
  | { op: "affine" | "machine" | "nested" | "sums", policy: string, program: string }
  | { op: "verify", config: Policy, program: string }
  | { op: "create" | "advance", config: Session }
  | { op: "admit", config: Session, program: string }
  | { op: "predicate", config: Predicate }

export class Raspel {
  readonly #url: string

  /** Serve worker.js and raspel.wasm together on the page's origin. */
  constructor(workerUrl: string | URL) {
    const url = new URL(workerUrl, location.href)
    if (url.origin !== location.origin || !/^https?:$/.test(url.protocol)) {
      throw new Error("Raspel requires a same-origin worker")
    }
    this.#url = url.href
  }

  /** An independent proof. Does not authorize against saved history. */
  verify(config: Policy, program: string): Promise<boolean> {
    return this.#run({ op: "verify", config, program })
  }

  /** One proof over unrestricted mathematical integers. Include every previous
   * release in the program. This method never reads or updates saved sessions. */
  verifyAffine(policy: string, program: string): Promise<boolean> {
    return this.#run({ op: "affine", policy, program })
  }

  /** Complete trace over bounded nested sums. Mathematical integers only.
   * This method never reads or updates saved sessions. */
  verifyNested(policy: string, program: string): Promise<boolean> {
    return this.#run({ op: "nested", policy, program })
  }

  /** Full fixed-input trace of bounded sum comparisons with supported overlaps.
   * Mathematical integers only. Supply all prior questions on every call. */
  verifySums(policy: string, program: string): Promise<boolean> {
    return this.#run({ op: "sums", policy, program })
  }

  /** Independent signed 64-bit proof of every intermediate and release. */
  verifyMachine(policy: string, program: string): Promise<boolean> {
    return this.#run({ op: "machine", policy, program })
  }

  /** Pin a fixed-input policy and validate its baseline before any release. */
  createMachine(config: MachineSession): Promise<boolean> {
    return this.#run({ op: "createMachine", config })
  }

  /** Check and durably commit the complete history in one transaction. */
  admitMachine(config: MachineSession, program: string): Promise<boolean> {
    return this.#run({ op: "admitMachine", config, program })
  }

  /** Create exactly once. An existing id is never overwritten. */
  create(config: Session): Promise<boolean> {
    return this.#run({ op: "create", config })
  }

  /** Atomically charge the proposed program against a saved session. */
  admit(config: Session, program: string): Promise<boolean> {
    return this.#run({ op: "admit", config, program })
  }

  /** Advance an existing session along its pinned transition. */
  advance(config: Session): Promise<boolean> {
    return this.#run({ op: "advance", config })
  }

  /** At most one distinct Boolean question per subject across all readers.
   * Registers unseen subjects on first use. Replays must match exactly. */
  admitPredicate(config: Predicate): Promise<boolean> {
    return this.#run({ op: "predicate", config })
  }

  #run(request: Request): Promise<boolean> {
    return new Promise((resolve, reject) => {
      const worker = new Worker(this.#url, { type: "module" })
      const fail = () => {
        clearTimeout(timer)
        worker.terminate()
        reject(new Error("Raspel could not verify or save this disclosure"))
      }
      const timer = setTimeout(fail, 15_000)
      worker.onerror = fail
      worker.onmessageerror = fail
      worker.onmessage = ({ data }) => {
        if (data !== "verified" && data !== "denied") return fail()
        clearTimeout(timer)
        worker.terminate()
        // A denied string would be truthy in an ordinary JavaScript guard.
        resolve(data === "verified")
      }
      try { worker.postMessage(request) } catch { fail() }
    })
  }
}

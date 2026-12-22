/** Optional desktop bridge for an already provisioned, shared predicate history.
 * Pin the extension ID in the trusted host. Never take it from a requester.
 * A failed local commit can leave a conservative charge at the witnesses. */
interface Predicate {
  readonly subjects: readonly string[]
  readonly predicate: string
}
interface Runtime {
  sendMessage(id: string, request: unknown): Promise<unknown>
}

function digest(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{64}$/.test(value)
}

export async function admitWitnessedPredicate(
  local: { admitPredicate(config: Predicate): Promise<boolean> },
  config: Predicate,
  extensionId: string,
): Promise<boolean> {
  const runtime = (globalThis as { chrome?: { runtime?: Runtime } }).chrome?.runtime
  const { subjects: input, predicate } = config
  if (typeof extensionId !== "string" || !/^[a-p]{32}$/.test(extensionId) ||
      !runtime?.sendMessage || !Array.isArray(input) || !input.length || input.length > 32 ||
      !digest(predicate)) throw new Error("Invalid or unavailable Raspel bridge")
  const subjects = Array.from(input)
  if (!subjects.every(digest) || new Set(subjects).size !== subjects.length) {
    throw new Error("Invalid Raspel subjects")
  }
  // Snapshot once, and pass only the intended digests to the companion.
  const nonce = Array.from(crypto.getRandomValues(new Uint8Array(32)),
    byte => byte.toString(16).padStart(2, "0")).join("")
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    const reply = await Promise.race([
      runtime.sendMessage(extensionId, { version: 1, nonce, subjects: subjects.slice(), predicate }),
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error("Raspel witness timeout")), 25000)
      }),
    ]) as { version?: unknown, nonce?: unknown, allowed?: unknown } | null
    if (reply?.version !== 1 || reply.nonce !== nonce || typeof reply.allowed !== "boolean") {
      throw new Error("Missing or mismatched Raspel decision")
    }
    // On a restored browser a denied question must never become the new
    // local baseline. Only a committed quorum decision may reach IndexedDB.
    if (!reply.allowed) return false
  } finally {
    clearTimeout(timer)
  }
  return await local.admitPredicate({ subjects, predicate }) === true
}

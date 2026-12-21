// The docs shown on the site, in reading order. Content comes from the repository's Markdown.
export interface DocEntry {
  slug: string;
  file: string;
  title: string;
  note?: string;
  /** Number of the design note this page supplements; such pages carry no number of their own. */
  supplement?: string;
  summary: string;
  group: "Guides" | "Design notes";
}

export const DOCS: DocEntry[] = [
  { slug: "alpha", file: "docs/alpha.md", title: "Developer alpha", group: "Guides",
    summary: "Build the Rust compiler, compile a program and check what two apps learn across runs." },
  { slug: "compiler", file: "compiler/README.md", title: "Compiler guide", group: "Guides",
    summary: "Prove, build, check sessions and run the local runtime with raspelc." },
  { slug: "checker", file: "docs/checker.md", title: "Finite checker", group: "Guides",
    summary: "The Python reference model: worlds, views, budgets and weighted lift." },
  { slug: "type-effects", file: "docs/type-effects.md", note: "01", title: "Type and effect calculus", group: "Design notes",
    summary: "How a type system can summarize what a program reveals." },
  { slug: "symbolic", file: "docs/symbolic.md", note: "02", title: "Symbolic disclosure", group: "Design notes",
    summary: "Z3 checks authority and budgets over every legal input." },
  { slug: "persistent", file: "docs/persistent.md", note: "03", title: "Persistent disclosure", group: "Design notes",
    summary: "Histories across runs, and when a step can be safely forgotten." },
  { slug: "adaptive", file: "docs/adaptive.md", note: "04", title: "Adaptive disclosure", group: "Design notes",
    summary: "Follow-up questions, guards, stopping and silence." },
  { slug: "runtime", file: "docs/runtime.md", note: "05", title: "Runtime enforcement", group: "Design notes",
    summary: "Prepare, commit and read verified releases on fixed inputs." },
  { slug: "persistent-specialization", file: "docs/persistent-specialization.md", supplement: "05", title: "Persistent specialization", group: "Design notes",
    summary: "Reuse proven disclosure history across runs in the Rust runtime." },
  { slug: "capabilities", file: "docs/capabilities.md", note: "06", title: "Capabilities", group: "Design notes",
    summary: "Grants, parent budgets, confinement and revocation." },
  { slug: "wasm", file: "docs/wasm.md", note: "07", title: "WebAssembly evaluation", group: "Design notes",
    summary: "An import-free Wasm backend cross-checked against Rust." },
  { slug: "process-isolation", file: "docs/process-isolation.md", note: "08", title: "Process isolation", group: "Design notes",
    summary: "Wasm validation and execution in one-shot macOS workers." },
  { slug: "effects", file: "docs/effects.md", note: "09", title: "External effects", group: "Design notes",
    summary: "Disclosure budgets and attempt limits for physical actions." },
  { slug: "native", file: "docs/native.md", note: "10", title: "Native compilation", group: "Design notes",
    summary: "LLVM objects, and optimizations proved to keep every answer." },
  { slug: "known-guards", file: "docs/known-guards.md", supplement: "10", title: "Known guards", group: "Design notes",
    summary: "Specialize native release paths only when every scope already knows the guard." },
];

/** The number shown beside a doc in lists. */
export const listLabel = (d: DocEntry) => d.note ?? (d.supplement ? "" : "Guide");

/** The line above a doc's title. */
export const kicker = (d: DocEntry) =>
  d.note ? `Design note ${d.note}` : d.supplement ? `Supplement to design note ${d.supplement}` : "Guide";

export const REPO = "https://github.com/gloamlabs/raspel";

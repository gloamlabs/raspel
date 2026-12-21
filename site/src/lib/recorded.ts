// Output recorded from raspelc 0.1.0 on examples/capabilities, synthetic inputs only.
// Reproduce with the commands on the homepage's quickstart; the strings below are verbatim.
export const RUN = [
  { cmd: "printf '100\\n20\\ntrue\\n' | raspelc runtime init --require-capabilities checkout.rpl $d",
    out: "INITIALIZED | fixed inputs, local plaintext storage", tone: "" },
  { cmd: "raspelc runtime run $d order coverage.ras --grant coverage", out: "COMMITTED order", tone: "ok" },
  { cmd: "raspelc runtime read $d order merchant", out: "\"covered\"", tone: "" },
  { cmd: "raspelc runtime run $d extra loyalty.ras --grant loyalty", out: "DENIED | no release committed", tone: "no" },
];

// One line of `raspelc session step --measure` output on loyalty.ras, after coverage.ras was accepted
// (session init checkout.rpl). It explains the denial. Re-recorded on main at 309508b.
export const WHY = "DENY checkout | budget 1 bits: 3 distinct transcripts in one baseline cell";

// Raspel syntax colouring, shared by the homepage code card and the docs.
// The keyword list follows the parsers in compiler/src/main.rs (programs) and compiler/src/policy.rs (policies).
// Blue and vermilion stay reserved for permitted and denied, so no token uses them.

export const KEYWORDS = new Set([
  // programs
  "input", "let", "fn", "if", "else", "reveal", "request", "emit", "to", "via", "by", "when",
  // policies
  "assume", "observer", "coalition", "capability", "from", "budget", "datagram",
  "allow", "knows", "preserve", "max_lift", "weights",
]);
export const TYPES = new Set(["Int", "Bool", "Text"]);
export const CONSTANTS = new Set(["true", "false"]);

// Statements a Raspel program or policy can open with. Used to recognise Raspel in plain docs fences.
const OPENERS = new Set(["input", "let", "fn", "reveal", "request", "emit", "assume", "observer", "coalition", "capability", "allow", "preserve", "knows", "#", "//"]);

const TOKEN = /("(?:[^"\\]|\\.)*")|((?:\/\/|#).*$)|(\d+(?:\.\d+)?)|([A-Za-z_][A-Za-z0-9_]*)|(\s+)|(>=|<=|==|!=|&&|\|\||->|[-+*/%<>=!;:,.{}()[\]])|(.)/g;

/** Split one line into [class, text] pairs. Class is "" for plain names and whitespace. */
export function tokenize(line) {
  const out = [];
  for (const m of line.matchAll(TOKEN)) {
    const [text, str, com, num, word, , op] = m;
    if (str) out.push(["t-str", text]);
    else if (com) out.push(["t-com", text]);
    else if (num) out.push(["t-num", text]);
    else if (word) out.push([KEYWORDS.has(word) ? "t-kw" : TYPES.has(word) ? "t-ty" : CONSTANTS.has(word) ? "t-num" : "", text]);
    else if (op) out.push(["t-op", text]);
    else out.push(["", text]);
  }
  return out;
}

/** A docs fence is Raspel when its first statement opens like Raspel and it has statement ends. */
export function looksLikeRaspel(source) {
  const first = source.split("\n").map((l) => l.trim()).find(Boolean) ?? "";
  const head = first.startsWith("#") ? "#" : first.startsWith("//") ? "//" : first.split(/[\s:(]/)[0];
  return OPENERS.has(head) && /;\s*$/m.test(source);
}

const escape = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** One line as HTML spans, for components. */
export function lineToHtml(line) {
  return tokenize(line).map(([c, t]) => (c ? `<span class="${c}">${escape(t)}</span>` : escape(t))).join("") || "\u200b";
}

/** Rehype plugin: colour docs fences that hold Raspel. Other fences (shell, output, diagrams) stay plain. */
export function rehypeRaspel() {
  return (tree) => {
    const walk = (node) => {
      if (node.type === "element" && node.tagName === "pre") {
        const code = node.children?.find((c) => c.type === "element" && c.tagName === "code");
        const lang = [].concat(code?.properties?.className ?? []).join(" ");
        const text = code ? textOf(code) : "";
        const tagged = /language-(ras|rpl|raspel)\b/.test(lang);
        if (code && (tagged || (/language-text\b|^$/.test(lang) && looksLikeRaspel(text)))) {
          const children = [];
          text.replace(/\n$/, "").split("\n").forEach((line, i) => {
            if (i) children.push({ type: "text", value: "\n" });
            for (const [c, t] of tokenize(line)) {
              children.push(c ? { type: "element", tagName: "span", properties: { className: [c] }, children: [{ type: "text", value: t }] } : { type: "text", value: t });
            }
          });
          code.children = children;
          node.properties = { ...node.properties, className: [...[].concat(node.properties?.className ?? []), "raspel"] };
        }
        return;
      }
      node.children?.forEach(walk);
    };
    walk(tree);
  };
}

function textOf(node) {
  if (node.type === "text") return node.value;
  return (node.children ?? []).map(textOf).join("");
}

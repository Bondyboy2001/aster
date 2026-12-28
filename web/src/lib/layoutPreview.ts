const hidden = new Set(["Page-Header", "Page-Footer", "Blank-Page", "Image", "Figure", "Picture", "Diagram"]);

function markdown(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent ?? "";
  if (!(node instanceof Element)) return "";
  const tag = node.localName;
  if (tag === "script" || tag === "style" || tag === "img") return "";
  if (tag === "math") {
    const delimiter = node.getAttribute("display") === "block" ? "$$" : "$";
    return delimiter + node.textContent.trim() + delimiter;
  }
  if (node instanceof HTMLTableElement) {
    const rows = Array.from(node.rows, row =>
      Array.from(row.cells, cell => markdown(cell).trim().replace(/\|/g, "\\|").replace(/\s+/g, " ")));
    if (!rows[0]?.length) return "";
    rows.splice(1, 0, rows[0].map(() => "---"));
    return rows.map(row => "| " + row.join(" | ") + " |").join("\n") + "\n\n";
  }
  if (tag === "pre") return "\n\n```\n" + node.textContent + "\n```\n\n";
  const body = Array.from(node.childNodes, markdown).join("");
  if (/^h[1-6]$/.test(tag)) return "#".repeat(Number(tag[1])) + " " + body + "\n\n";
  switch (tag) {
    case "p": case "div": case "ul": case "ol": return body.trim() + "\n\n";
    case "br": return "  \n";
    case "li": return (node.parentElement?.localName === "ol" ? "1. " : "- ") + body.trim() + "\n";
    case "b": case "strong": return body && "**" + body + "**";
    case "i": case "em": return body && "*" + body + "*";
    case "code": return body && "`" + body + "`";
    default: return body;
  }
}

let scratch: HTMLTemplateElement | null = null;

export function layoutPreview(raw: string): string | undefined {
  let start = 0;
  while (start < raw.length && raw.charCodeAt(start) <= 32) start++;
  if (start === raw.length) return undefined;
  const first = raw.charCodeAt(start);
  if (first < 128 && first !== 60 && first !== 96) return undefined;
  let html = (start ? raw.slice(start) : raw).trimStart().replace(/^```(?:html)?\s*\n\s*/i, "");
  if (html.length <= 4 && "<div".startsWith(html.toLowerCase())) return "";
  if (html.startsWith("<|")) {
    html = html.replace(/<\|([A-Za-z-]+)\|>/g, (_, label) =>
      label === "box" ? "" : `</div><div data-label="${label}">`)
      .replace(/<\|\d+\|>|<\|[^>]*$/g, "");
  } else if (!/^<div\s+(?:data-|[^>]*$)/i.test(html)) {
    return undefined;
  }
  // An inert template closes unfinished elements for this frame. Only the
  // extracted Markdown ever goes through the reader's normal renderer.
  if (!scratch || scratch.ownerDocument !== document) scratch = document.createElement("template");
  scratch.innerHTML = html.replace(/<\/?$/, "");
  const blocks: string[] = [];
  for (const block of scratch.content.children) {
    const label = block.getAttribute("data-label");
    if (!label || hidden.has(label)) continue;
    const text = markdown(block).trim();
    if (text) blocks.push(label === "Section-Header" && !text.startsWith("#") ? "# " + text : text);
  }
  return blocks.join("\n\n");
}

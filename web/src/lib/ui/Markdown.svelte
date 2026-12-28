<script lang="ts">
  // One page's markdown, drawn (KaTeX maths, tables, figures) in the notes'
  // serif; while it streams, redrawn at most once a frame.
  import { onMount, untrack } from "svelte";
  import type { BlockBox } from "../api";
  import { FOUND_MS } from "../view";
  import { renderPage, streamingSplit, streamingText } from "../markdown";

  type Box = BlockBox["box"];

  let {
    text,
    figBase,
    page,
    boxes = [],
    streaming = false,
    at = null,
    onbox,
    onedit,
  }: {
    text: string;
    figBase: string | null;
    page: number;
    boxes?: readonly BlockBox[];
    streaming?: boolean;
    /** Where to open a page: the block holding this line of its markdown. */
    at?: { page: number; line: number } | null;
    onbox?: (box: Box | null) => void;
    /** A block was double-clicked: edit from its first line. */
    onedit?: (line: number) => void;
  } = $props();

  let host: HTMLDivElement;
  let frame = 0;
  let streamTimer: ReturnType<typeof setTimeout> | null = null;
  let lastStreamDraw = 0;
  const STREAM_THROTTLE_MS = 90;
  type Drawn = { text: string; figBase: string | null; page: number; boxes: readonly BlockBox[]; streaming: boolean };
  let next: Drawn = { text: "", figBase: null, page: 0, boxes: [], streaming: false };
  let shown: Drawn = { text: "\u0000", figBase: null, page: -1, boxes: [], streaming: false };
  let pointed: Element | null = null;
  /** Settled streaming prefix already appended as DOM children of `host`. */
  let settledText = "";
  let settledNodes = 0;
  let lastClean = "";

  let tpl: HTMLTemplateElement | null = null;
  function appendHtml(html: string) {
    if (!html) return;
    if (!tpl || tpl.ownerDocument !== document) tpl = document.createElement("template");
    tpl.innerHTML = html;
    host.append(tpl.content);
  }

  function draw() {
    frame = 0;
    if (!host) return;
    const d = next;
    if (d.text === shown.text && d.figBase === shown.figBase && d.page === shown.page && d.boxes === shown.boxes && d.streaming === shown.streaming) return;
    const newPage = d.page !== shown.page;
    if (!d.text) {
      if (host.hasChildNodes()) host.textContent = "";
      settledText = "";
      settledNodes = 0;
      lastClean = "";
    } else if (d.streaming) {
      // The raw reply streams with each block's label and box: shown without them.
      const clean = streamingText(d.text);
      const sameStream = !newPage && shown.streaming && d.figBase === shown.figBase;
      if (sameStream && clean === lastClean) {
        lastStreamDraw = performance.now();
        shown = d;
        return;
      }
      lastClean = clean;
      const canAppend = sameStream && clean.startsWith(settledText);
      if (!canAppend) {
        if (host.hasChildNodes()) host.textContent = "";
        settledText = "";
        settledNodes = 0;
      } else {
        while (host.childNodes.length > settledNodes) host.lastChild!.remove();
      }
      const tailOffset = settledText.length;
      const relSplit = streamingSplit(tailOffset ? clean.slice(tailOffset) : clean);
      if (relSplit > 0) {
        const split = tailOffset + relSplit;
        appendHtml(renderPage(clean.slice(tailOffset, split), d.figBase, undefined, false));
        settledText = clean.slice(0, split);
        settledNodes = host.childNodes.length;
      }
      const tail = clean.slice(settledText.length);
      if (tail.trim()) appendHtml(renderPage(tail, d.figBase, undefined, false));
      lastStreamDraw = performance.now();
    } else {
      settledText = "";
      settledNodes = 0;
      lastClean = "";
      host.innerHTML = renderPage(d.text, d.figBase, d.boxes);
    }
    shown = d;
    if (pointed) point(null);
    if (newPage) {
      host.scrollTop = 0;
      if (at?.page === d.page) reveal(at.line, false);
    }
  }

  function blocks(): [HTMLElement, number][] {
    return [...host.querySelectorAll<HTMLElement>(":scope > [data-line]")].map((el) => [el, Number(el.dataset.line)]);
  }

  /** Bring the block holding `line` into view, a little below the top;
   *  `flash` marks it for a moment. */
  export function reveal(line: number, flash = true) {
    if (!host) return;
    const hit = blocks()
      .filter(([, l]) => l <= line)
      .at(-1)?.[0];
    if (!hit) return;
    host.scrollTop += hit.getBoundingClientRect().top - host.getBoundingClientRect().top - 24;
    if (!flash) return;
    hit.classList.remove("found");
    void hit.offsetWidth;
    hit.classList.add("found");
    // Not on animationend: with reduced motion there is no animation.
    setTimeout(() => hit.classList.remove("found"), FOUND_MS);
  }

  $effect(() => {
    next = { text, figBase, page, boxes, streaming };
    if (streaming && text.length > 512 && page === shown.page && shown.streaming && host?.hasChildNodes()) {
      const wait = STREAM_THROTTLE_MS - (performance.now() - lastStreamDraw);
      if (wait > 0) {
        if (!streamTimer) {
          streamTimer = setTimeout(() => {
            streamTimer = null;
            if (!frame) frame = requestAnimationFrame(draw);
          }, wait);
        }
        return;
      }
    }
    if (streamTimer) {
      clearTimeout(streamTimer);
      streamTimer = null;
    }
    // A cached page can arrive just after the frame that cleared the previous one.
    if (!streaming && figBase) {
      if (frame) cancelAnimationFrame(frame);
      untrack(draw);
    } else if (!frame) frame = requestAnimationFrame(draw);
  });

  function point(el: Element | null) {
    if (el === pointed) return;
    pointed?.classList.remove("pointed");
    pointed = el;
    el?.classList.add("pointed");
    const box = el?.getAttribute("data-box")?.split(",").map(Number);
    onbox?.(box?.length === 4 && box.every(Number.isFinite) ? (box as Box) : null);
  }

  function key(e: KeyboardEvent) {
    if (!onedit || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    if (e.key !== "Enter" && e.key !== "F2") return;
    e.preventDefault();
    const top = host.getBoundingClientRect().top;
    const line = blocks().find(([el]) => el.getBoundingClientRect().bottom > top)?.[1] ?? 0;
    onedit(line);
  }

  onMount(() => () => {
    cancelAnimationFrame(frame);
    frame = 0;
    if (streamTimer) clearTimeout(streamTimer);
    streamTimer = null;
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  class={["markdown", { streaming }]}
  style:--found="{FOUND_MS}ms"
  role="document"
  aria-label="Markdown"
  tabindex="0"
  bind:this={host}
  onpointerover={(e) => point((e.target as Element).closest?.("[data-box]") ?? null)}
  onpointerleave={() => point(null)}
  onkeydown={key}
  ondblclick={(e) => {
    const block = (e.target as Element).closest?.("[data-line]");
    if (block?.parentElement === host && onedit) onedit(Number(block.getAttribute("data-line")));
  }}
></div>

<style>
  .markdown {
    height: 100%;
    overflow: auto;
    padding: 30px 7% 40px;
    font-family: var(--font-notes);
    font-size: clamp(16px, 1.3vw, 18px);
    line-height: 1.62;
    user-select: text;
    overflow-wrap: break-word;
    scrollbar-width: thin;
    scrollbar-color: var(--bg-active) transparent;
  }
  .markdown:focus-visible {
    outline-offset: -2px;
  }
  /* Streaming: a plum caret after the last words. */
  .markdown.streaming :global(> :last-child::after) {
    content: "";
    display: inline-block;
    width: 2px;
    height: 1.05em;
    margin-left: 3px;
    vertical-align: -0.15em;
    background: var(--accent);
    animation: blink 1s steps(2) infinite;
  }
  @keyframes blink {
    50% {
      opacity: 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .markdown.streaming :global(> :last-child::after) {
      animation: none;
    }
  }
  .markdown :global(> :first-child) {
    margin-top: 0;
  }
  /* Every block that came from a box on the page (its wash when pointed at eases in). */
  .markdown :global([data-box]) {
    border-radius: 4px;
    transition: background 0.12s;
  }
  /* The block a click on the PDF found: a passing plum wash. */
  .markdown :global(.found) {
    animation: found var(--found) ease-out;
  }
  @keyframes found {
    from {
      background: color-mix(in srgb, var(--accent) 16%, transparent);
      box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 16%, transparent);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .markdown :global(.found) {
      animation: none;
      background: color-mix(in srgb, var(--accent) 7%, transparent);
    }
  }
  .markdown :global(.pointed) {
    background: color-mix(in srgb, var(--accent) 7%, transparent);
    box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 7%, transparent);
  }
  .markdown :global(h1),
  .markdown :global(h2),
  .markdown :global(h3),
  .markdown :global(h4) {
    font-family:var(--font-ui);
    line-height: 1.25;
    margin: 1.15em 0 0.45em;
    font-weight: 600;
  }
  .markdown :global(h1) {
    font-size: 1.6em;
  }
  .markdown :global(h2) {
    font-size: 1.44em;
  }
  .markdown :global(h3) {
    font-size: 1.125em;
  }
  .markdown :global(p) {
    margin: 0 0 0.9em;
  }
  .markdown :global(.katex-display) {
    margin: 1.1em 0;
    padding: 0.8em;
    border-radius: 6px;
    background: color-mix(in srgb, var(--accent-soft) 50%, var(--bg));
    color:var(--accent);
  }
  .markdown :global(img) {
    display: block;
    max-width: 100%;
    margin: 0.6em auto;
    border-radius: 4px;
  }
  .markdown :global(code) {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    padding: 0.1em 0.3em;
    border-radius: 4px;
    background: var(--code-bg);
    font-size: 0.88em;
  }
  .markdown :global(pre) {
    padding: 10px 12px;
    border-radius: 6px;
    background: var(--code-bg);
    overflow-x: auto;
  }
  .markdown :global(pre code) {
    padding: 0;
    background: none;
  }
  .markdown :global(table) {
    border-collapse: collapse;
    margin: 0.8em 0;
    font-size: 0.92em;
    display: block;
    overflow-x: auto;
  }
  /* Cells apart by tint, not rules. */
  .markdown :global(th),
  .markdown :global(td) {
    padding: 5px 10px;
    text-align: left;
    vertical-align: top;
  }
  .markdown :global(th) {
    background: var(--bg-alt);
    font-weight: 600;
  }
  .markdown :global(tr:nth-child(even) td) {
    background: color-mix(in srgb, var(--bg-alt) 55%, transparent);
  }
  .markdown :global(blockquote) {
    margin: 0 0 0.85em;
    padding: 2px 14px;
    border-radius: 6px;
    background: var(--bg-alt);
    color: var(--fg-muted);
  }
  .markdown :global(hr) {
    height: 0;
    margin: 1.4em 0;
    border: 0;
  }
  .markdown :global(a) {
    color: var(--accent);
  }
  /* A display formula wider than the pane scrolls on its own. */
  .markdown :global(.math-display) {
    display: block;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: thin;
  }
</style>

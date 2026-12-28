<script lang="ts">
  import { onMount } from "svelte";
  import type { Engine } from "../api";
  import { converters, type Converter } from "../direct";
  import PdfPane from "./PdfPane.svelte";

  type Sample = { page: number; code: string[][]; equations: string[] };
  type Reading = {
    md: string;
    matches: number[];
    lines: number | null;
    plain: number | null;
    tree: boolean | null;
    join: boolean | null;
    boundary: boolean | null;
    truncated: boolean;
  };
  type Row = {
    engine: Engine | Converter;
    prose: number;
    score: number;
    paper: number;
    book: number;
    lines: number;
    plain: number;
    math: number;
    boundary: number;
    trees: number;
    joins: number;
    seconds: number;
    warm: number;
    trials: { pages: Reading[]; score: number }[];
  };
  let { label }: { label: (id: Engine) => string } = $props();
  const name = (id: Engine | Converter) =>
    id in converters ? converters[id as Converter] + " · local" : label(id as Engine);
  let localOnly = $state(false);
  let data = $state.raw<{ samples: Sample[]; rows: Row[] }>();
  let rows = $derived((data?.rows ?? []).filter(r => !localOnly || r.engine in converters));
  let message = $state("Loading results…");
  let selected = $state(0);
  let trial = $state(0);
  let index = $state(2);
  let inspect = $state(false);
  let reference = $state(false);
  let pdf = $state<ReturnType<typeof PdfPane>>();
  let sample = $derived(data?.samples[index]);
  let run = $derived(data?.rows[selected]?.trials[trial]);
  let page = $derived(run?.pages[index]);
  const pct = (n: number) => (100 * n).toFixed(1) + "%";
  const exactGroups = (row: Row) =>
    row.trials.flatMap((t) => t.pages.flatMap((p) => p.matches)).filter((m) => m === 1).length;
  const groups = ["Overview", "Equations", "Python"] as const;
  type Group = (typeof groups)[number];
  const columns = {
    Overview: ["score", "paper", "book", "prose", "boundary", "seconds", "speed"],
    Equations: ["paper", "math", "exact", "speed"],
    Python: ["book", "plain", "lines", "joins", "trees"],
  } as const;
  type Metric = (typeof columns)[Group][number];
  const names: Record<Metric, string> = {
    score: "Overall",
    prose: "Word recall",
    seconds: "Seconds",
    paper: "Paper",
    book: "Textbook",
    boundary: "Page breaks",
    speed: "Pages/min",
    math: "Math similarity",
    exact: "Full matches",
    plain: "Code text",
    lines: "Fenced + indented",
    joins: "Exact joins",
    trees: "Matching trees",
  };
  let group = $state<Group>("Overview");
  let sort = $state<Metric>("score");
  let descending = $state(true);
  function value(row: Row, k: Metric) {
    if (k === "speed") return 2160 / row.warm;
    if (k === "exact") return exactGroups(row);
    return row[k];
  }
  function format(row: Row, k: Metric) {
    const n = value(row, k);
    if (k === "seconds") return n.toFixed(2);
    if (k === "speed") return n.toFixed(1);
    if (k === "exact") return n + "/90";
    if (k === "joins" || k === "trees") return Math.round(n * 9) + "/9";
    return (100 * n).toFixed(k === "math" ? 2 : 1) + "%";
  }
  let ranked = $derived([...rows].sort((a, b) => (descending ? -1 : 1) * (value(a, sort) - value(b, sort))));
  const highlights = [
    ["score", "Best overall"],
    ["paper", "Best paper score"],
    ["lines", "Best code formatting"],
  ] as const;
  function openRow(row: Row) {
    if (!data) return;
    selected = data.rows.indexOf(row);
    index = group === "Python" ? 20 : 2;
    reference = false;
    inspect = true;
  }
  const title = (i: number) => (i < 14 ? "AEVB · p. " + (i + 1) : "Think Python · p. " + (i + 147));
  $effect(() => {
    pdf?.goTo(index + 1);
  });
  function download() {
    if (!run || !data) return;
    const paper = index < 14;
    const md = (paper ? run.pages.slice(0, 14) : run.pages.slice(14)).map((p) => p.md).join("\n\n");
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([md], { type: "text/markdown" }));
    a.download = (paper ? "AEVB" : "Think-Python-17-18") + "-" + data.rows[selected].engine + "-" + (trial + 1) + ".md";
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }
  onMount(() => {
    fetch("/api/benchmark/study?published=true")
      .then((r) => r.json())
      .then((d) => {
        if (d?.rows?.length) {
          data = d;
          localOnly = new URLSearchParams(location.search).has("local") && d.rows.some((r: Row) => r.engine in converters);
        }
        else {
          message = "No finished trials. See benchmark/README.md for dataset setup.";
        }
      })
      .catch(() => (message = "Could not load the paper and textbook study."));
  });
</script>

{#if data && sample && page && run}
  {#if !inspect}
    <div class="results">
      <div class="intro">
        <h2>Paper + textbook</h2>
        <p>{rows.length} engines · 36 pages · 3 passes · {rows.length * 108} page reads</p>
      </div>
      <p>Auto-Encoding Variational Bayes · 14 pages &nbsp; / &nbsp; Think Python, 2e · chapters 17–18, pp. 161–182</p>
      <div class="leaders">
        {#each highlights as [key, caption]}
          {const winner = $derived(rows.reduce((a, b) => (a[key] >= b[key] ? a : b)))}
          <div><small>{caption}</small><strong>{name(winner.engine)}</strong> <span>{format(winner, key)}</span></div>
        {/each}
      </div>
      <div class="tabs">
        {#each groups as g}
          <button
            aria-pressed={group === g}
            onclick={() => {
              group = g;
              sort = columns[g][0];
              descending = true;
            }}
          >
            {g}
          </button>
        {/each}
        {#if data.rows.some(r => r.engine in converters)}
          <button aria-pressed={localOnly} onclick={() => localOnly = !localOnly}>Local only</button>
        {/if}
        <span>
          {group === "Overview"
            ? "Select an engine to inspect pages"
            : group === "Equations"
              ? "30 equation groups per pass"
              : "233 listing lines · 3 split examples"}
        </span>
      </div>
      <div class="grid">
        <table>
          <thead>
            <tr>
              <th>Engine</th>
              {#each columns[group] as k}
                <th aria-sort={sort === k ? (descending ? "descending" : "ascending") : "none"}>
                  <button
                    onclick={() => {
                      descending = sort === k ? !descending : true;
                      sort = k;
                    }}
                  >
                    {names[k]}{sort === k ? (descending ? " ↓" : " ↑") : ""}
                  </button>
                </th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each ranked as row, i}
              <tr>
                <td><button class="name" onclick={() => openRow(row)}><span>{i + 1}</span>{name(row.engine)}</button></td>
                {#each columns[group] as k}
                  <td class={{ focus: sort === k }}>
                    {#if k === columns[group][0]}<div class="metric">
                        <div class="track"><div style:width={row[k] * 100 + "%"}></div></div>
                        <strong>{format(row, k)}</strong>
                      </div>
                    {:else}{format(row, k)}{/if}
                  </td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <details>
        <summary>How the scores work</summary>
        <p>
          Each document contributes half. Both include 30% ordered word recall and 10% retention of words on both sides of
          each page break. Local converters process the whole PDF and return page chunks.
        </p>
        <p>
          The paper adds 60% similarity to the authors’ LaTeX. Only KaTeX-compatible math counts. Normalized string
          similarity can miss changes in grouping or meaning. Full matches count normalized equation groups across all
          passes.
        </p>
        <p>
          The book adds 20% listing text, 30% exact fenced lines with indentation and 10% for split listings. Half of that
          checks exact lines and half checks that the joined Python has the same syntax tree. Joins count all three passes.
          Seconds shows mean elapsed time per 36 pages. Pages/min excludes cloud warmup. Local runs include process startup. Word recall uses embedded PDF text as the reference.
        </p>
      </details>
    </div>
  {:else}
    <div class="bar">
      <button onclick={() => (inspect = false)}>← Results</button>
      <select aria-label="Engine" bind:value={selected}>
        {#each data.rows as row, i}<option value={i}>{name(row.engine)}</option>{/each}
      </select>
      <select aria-label="Pass" bind:value={trial}>
        {#each data.rows[selected].trials as t, i}<option value={i}>Pass {i + 1} · {pct(t.score)}</option>{/each}
      </select>
      <button onclick={() => (index = index < 14 ? 20 : 2)}>{index < 14 ? "Split example" : "Equations"}</button>
      <button aria-label="Previous page" disabled={!index} onclick={() => index--}>←</button>
      <select aria-label="Source page" bind:value={index}>
        {#each data.samples as s, i}<option value={i}>
            {title(i)}{s.equations.length
              ? " · math"
              : run.pages[i].join !== null
                ? " · split code"
                : s.code.length
                  ? " · code"
                  : ""}
          </option>{/each}
      </select>
      <button aria-label="Next page" disabled={index === 35} onclick={() => index++}>→</button>
      <button onclick={() => (reference = !reference)}>{reference ? "Show Markdown" : "Source checks"}</button>
      <button onclick={download}>Download {index < 14 ? "paper" : "chapters"} .md</button>
    </div>
    <div class="compare">
      <div class="paper"><PdfPane bind:this={pdf} url="/api/benchmark/source?published=true" onpage={() => {}} /></div>
      {#key [index, trial, selected, reference].join("-")}
        <div class="output">
          <p>
            {title(index)}
            {page.truncated ? " · Truncated" : ""}
            {#if page.matches.length}
              · Math {pct(page.matches.reduce((a, b) => a + b, 0) / page.matches.length)}{/if}
            {#if page.lines !== null && page.plain !== null}
              · Text {pct(page.plain)} · Fenced + indented {pct(page.lines)}{/if}
            {#if page.join !== null}
              · {page.join ? "Exact join" : "Join differs"} · {page.tree
                ? "Python tree matches"
                : "Python tree differs"}{/if}
          </p>
          {#if reference}
            {#each sample.equations as eq, i}<p>Group {i + 1} · {pct(page.matches[i])}</p>
              <pre>{eq}</pre>{/each}
            {#each sample.code as block}<pre>{block.join("\n")}</pre>{/each}
            {#if !sample.equations.length && !sample.code.length}<p>Prose and page continuity only.</p>{/if}
          {:else}<pre>{page.md || "No output"}</pre>{/if}
          {#if page.boundary !== null}
            <p>{title(index + 1)} · {page.boundary ? "Page break retained" : "Check page break"}</p>
            {#if reference}{#each data.samples[index + 1].code as block}<pre>{block.join("\n")}</pre>{/each}
              {#each data.samples[index + 1].equations as eq}<pre>{eq}</pre>{/each}
            {:else}<pre>{run.pages[index + 1].md || "No output"}</pre>{/if}
          {/if}
        </div>
      {/key}
    </div>
  {/if}
{:else}<p>{message}</p>{/if}

<style>
  .results,
  .bar,
  .compare {
    margin-inline: clamp(14px, 3vw, 50px);
  }
  .results {
    padding-bottom: 24px;
    max-width: 1180px;
    width: calc(100% - clamp(28px, 6vw, 100px));
    margin: 0 auto;
  }
  .intro,
  .tabs,
  .metric {
    display: flex;
    align-items: center;
    gap: 16px;
  }
  .intro {
    justify-content: space-between;
    flex-wrap: wrap;
    margin-top: 14px;
    gap: 4px;
  }
  .intro p,
  .intro h2 {
    margin: 0;
  }
  .leaders {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    background: var(--bg-alt);
    border-radius: 10px;
    margin: 18px 0 16px;
    padding: 16px 0;
  }
  .leaders div {
    padding: 0 22px;
  }
  .leaders div + div {
    border-left: 1px solid var(--border);
  }
  small {
    display: block;
    color: var(--fg-muted);
    font-size: 12px;
    margin-bottom: 4px;
  }
  .leaders strong,
  .leaders span {
    font-size: 16px;
    letter-spacing: -0.3px;
  }
  .leaders span {
    color: var(--accent);
    margin-left: 6px;
    font-weight: 600;
  }
  .tabs {
    border-bottom: 1px solid var(--border);
    gap: 22px;
  }
  .tabs span {
    margin-left: auto;
    font-size: 12px;
    color: var(--fg-muted);
  }
  :global(.bench) .results button {
    background: transparent;
    border: 0;
    border-radius: 0;
    padding: 6px 0;
  }
  :global(.bench) .results .tabs button {
    border-bottom: 2px solid transparent;
    color: var(--fg-muted);
    padding: 9px 0;
  }
  .results .tabs button[aria-pressed="true"] {
    border-color: var(--accent);
    color: var(--accent);
    font-weight: 600;
  }
  :global(.bench) .results button.name {
    justify-content: flex-start;
    width: 100%;
    gap: 14px;
  }
  .name span {
    color: var(--fg-muted);
    width: 20px;
    text-align: center;
  }
  .results .name:hover,
  .focus,
  th[aria-sort]:not([aria-sort="none"]) {
    color: var(--accent);
  }
  .metric {
    justify-content: flex-end;
    gap: 12px;
  }
  .metric strong {
    min-width: 50px;
  }
  .track {
    width: clamp(60px, 10vw, 140px);
    height: 6px;
    border-radius: 4px;
    background: var(--bg-active);
  }
  .track div {
    height: 100%;
    border-radius: inherit;
    background: color-mix(in srgb, var(--accent) 53%, white);
  }
  .results .tabs button[aria-pressed="true"] {
    border-bottom-color: var(--accent);
  }
  tr:first-child .track div {
    background: var(--accent);
  }
  .grid {
    overflow: auto;
    margin-bottom: 14px;
  }
  @media (max-width: 800px) {
    .leaders div {
      padding: 0 10px;
    }
    .leaders strong,
    .leaders span {
      display: block;
      font-size: 13px;
      margin: 0;
    }
    .tabs span,
    .track {
      display: none;
    }
    .leaders {
      grid-template-columns: repeat(3, minmax(0, 1fr));
      overflow-wrap: anywhere;
    }
  }
  .results,
  .output {
    overflow: auto;
    min-height: 0;
  }
  h2 {
    font-size: 20px;
    margin: 16px 0 8px;
  }
  p,
  summary {
    font-size: 13px;
    line-height: 1.55;
    color: var(--fg-muted);
    margin: 6px 0;
  }
  summary {
    cursor: pointer;
    color: var(--accent);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 13px;
    font-variant-numeric: tabular-nums;
    margin: 0;
  }
  td,
  th {
    border-bottom: 1px solid var(--border);
    text-align: right;
    padding: 5px 8px;
    white-space: nowrap;
  }
  th {
    font-weight: 500;
    color: var(--fg-muted);
  }
  td:first-child,
  th:first-child {
    text-align: left;
    padding-left: 0;
  }
  tr:hover {
    background: var(--bg-alt);
  }
  .bar {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
    padding: 10px 0;
  }
  .compare {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 14px;
    flex: 1;
    min-height: 0;
  }
  .paper {
    position: relative;
    min-height: 0;
    background: var(--desk);
  }
  .output {
    padding: 0 12px;
  }
  pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: 13px/1.6 monospace;
  }
  .output p {
    border-bottom: 1px solid var(--border);
    padding: 8px 0;
    color: var(--accent);
  }
</style>

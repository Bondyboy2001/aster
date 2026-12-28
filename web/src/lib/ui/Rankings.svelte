<script lang="ts">
  import {
    defaults,
    dimensions,
    fixed,
    metricNames,
    percent,
    seconds,
    type Entry,
    type Sample,
    type Study,
    type summarize,
    type Weights,
  } from "../benchmark";
  import type { Engine } from "../api";
  import Icon from "./Icon.svelte";
  type Board = ReturnType<typeof summarize>;
  let {
    board,
    samples,
    label,
    study,
    weights = $bindable(),
    persist,
    open,
    failures,
  }: {
    board: Board;
    samples: Sample[];
    study: Study;
    label: (e: Engine) => string;
    weights: Weights;
    persist: () => Promise<void>;
    open: (entry: Entry) => void;
    failures: (e: Engine) => void;
  } = $props();
  const quality = [
    ["score", "Score"],
    ["spread", "SD"],
    ...dimensions.map((k) => [k, metricNames[k]]),
    ["flagged", "Review"],
    ["median", "Time / p."],
  ];
  const speed = [
    ["complete", "Complete"],
    ["failed", "Failed"],
    ["retries", "Retries / p."],
    ["truncation", "Cut off"],
    ["warmup", "First warm-up"],
    ["median", "Time / p."],
    ["ppm", "Pages / min"],
    ["cost", "$ / 1k"],
  ];
  const details = [
    ["reviewed", "Reviewed"],
    ["corrections", "Need correction"],
    ...Object.keys(metricNames)
      .filter((k) => !dimensions.some((d) => d === k))
      .map((k) => [k, metricNames[k]]),
  ];
  const modes = ["Quality", "Performance", "Metrics"];
  let mode = $state("Quality");
  let columns = $derived(mode === "Quality" ? quality : mode === "Performance" ? speed : details);
  let sort = $state("score");
  let descending = $state(true);
  let tuning = $state(false);
  let total = $derived(Object.values(weights).reduce((a, b) => a + b, 0));
  function number(r: Board[number], k: string): number {
    return r.metrics[k] ?? r.detail[k] ?? Number(r[k as keyof typeof r]);
  }
  const lower = [
    "corrections",
    "cer",
    "wer",
    "extra",
    "missing",
    "median",
    "cost",
    "warmup",
    "flagged",
    "failed",
    "truncation",
    "retries",
    "spread",
  ];
  function sortBy(k: string) {
    descending = k === sort ? !descending : !lower.includes(k);
    sort = k;
  }
  let sorted = $derived(
    [...board].sort((a, b) => {
      if (sort === "model") return label(a.engine).localeCompare(label(b.engine)) * (descending ? -1 : 1);
      const x = number(a, sort),
        y = number(b, sort);
      if (!Number.isFinite(x) || !Number.isFinite(y)) return Number(Number.isFinite(y)) - Number(Number.isFinite(x));
      return (x - y) * (descending ? -1 : 1);
    }),
  );
  function fmt(n: number, k: string) {
    if (["median", "warmup"].includes(k)) return seconds(n);
    if (k === "cost") return Number.isFinite(n) ? "$" + fixed(n, 2) : "—";
    if (k === "failed") return fixed(n, 0);
    if (k === "ppm") return fixed(n);
    if (["flagged", "truncation", "complete", "retries", "reviewed", "corrections"].includes(k)) return percent(n);
    return fixed(n * 100, k === "spread" ? 2 : 1);
  }
  let count = $derived(board.reduce((n, r) => n + r.entries.length, 0));
  let graded = $derived(samples.filter((s) => s.reference.trim()).length);
</script>

<div class="wrap">
  <div class="title">
    <div>
      <h2>{study.doc ? "My dataset" : "Technical textbook study"}</h2>
      <div class="muted">
        {samples.length} pages · {graded} with references · {board.length} models · {count.toLocaleString()} readings
      </div>
    </div>
    <div class="actions">
      <div class="modes">
        {#each modes as m}<button
            class={{ active: mode === m }}
            onclick={() => {
              mode = m;
              sort = m === "Performance" ? "ppm" : m === "Metrics" ? "formula" : "score";
              descending = true;
            }}
          >
            {m}
          </button>{/each}
      </div>
      <button aria-expanded={tuning} onclick={() => (tuning = !tuning)}>
        Weights <Icon name="chevron-down" size={14} />
      </button>
    </div>
  </div>
  {#if tuning}
    <div class="tune">
      {#each dimensions as k}
        <label>
          <span>{metricNames[k]} <b>{total ? Math.round((weights[k] / total) * 100) : 0}%</b></span><input
            type="range"
            min="0"
            max="60"
            step="1"
            bind:value={weights[k]}
            onchange={() => void persist()}
          />
        </label>
      {/each}
      <button
        onclick={() => {
          weights = { ...defaults };
          void persist();
        }}
      >
        Reset
      </button>
    </div>
    {#if !total}<p>Set at least one nonzero weight to rank models.</p>{/if}
  {/if}
  {#if board.length}
    <div class="table">
      <table>
        <thead>
          <tr>
            {#each [["model", "Model"], ...columns] as [key, name]}
              <th aria-sort={key === sort ? (descending ? "descending" : "ascending") : "none"}>
                <button onclick={() => sortBy(key)}>{name}{key === sort ? (descending ? " ↓" : " ↑") : ""}</button>
              </th>
            {/each}
            <th></th>
          </tr>
        </thead>
        <tbody>
          {#each sorted as row, i}
            <tr class={{ best: mode === "Quality" && board[0] === row && Number.isFinite(row.score) }}>
              <td>
                <button class="name" disabled={!row.entries.length} onclick={() => open(row.entries[0])}>
                  <span>{i + 1}</span>{label(row.engine)}
                </button>
              </td>
              {#each columns as [key]}
                {const n = $derived(number(row, key))}
                <td
                  class={{ score: key === "score" }}
                  title={key === "spread" ? "Standard deviation across runs in score points" : undefined}
                >
                  {#if key === "flagged" && Number.isFinite(n)}
                    <button class="review" onclick={() => failures(row.engine)}>{fmt(n, key)}</button>
                  {:else if key === "score" && Number.isFinite(n)}
                    <span class="meter"><i style:width={n * 100 + "%"}></i></span>{fmt(n, key)}
                  {:else}{fmt(n, key)}{/if}
                </td>
              {/each}
              <td>
                <button
                  class="arrow"
                  aria-label={"Compare " + label(row.engine)}
                  disabled={!row.entries.length}
                  onclick={() => open(row.entries[0])}
                >
                  <Icon name="chevron-right" />
                </button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if mode === "Quality"}
      <p>
        Scores out of 100. SD shows variation across runs. Review is the share of graded readings flagged for inspection,
        including any manual decisions.
      </p>
    {:else if mode === "Performance"}
      <p>
        First warm-up includes the initial health check. Time per page is the median model time. Throughput, retries and cost
        use the full set across runs, even with a category selected.
      </p>
      <p>{study.costNote ?? "No attributable billing data for this run."}</p>
    {:else}
      <p>
        Raw measures out of 100, before penalties. Reviewed counts readings with manual decisions. Need correction is the
        percentage of those marked for correction. Lower is better for error rates and missing or extra words. A dash means
        no applicable reference.
      </p>
    {/if}
    {#each study.trials.filter((t) => t.error) as t}<p class="failed">
        {label(t.engine)} · Run {t.trial} · {t.error}
      </p>{/each}
  {:else}
    <p>Add a reference in Dataset, then choose New run to benchmark the selected pages.</p>
  {/if}
  <details>
    <summary>Method and limitations</summary>
    {#if !study.doc}<p>
        These are 150 typeset exercises from shared Markdown and LaTeX source, including ten simulated scans. Several
        exercise families share templates. Switch to Textbook review to inspect the separate 20 published pages.
      </p>{/if}
    <p>
      Each run averages the applicable pages for each dimension, then combines those averages using your weights. The score
      is the mean across runs. Missing output or truncation scores zero. A changed identifier, token, indentation, missing
      equation, sign, exponent, number, repeated passage, significant text loss or extra text, figure count mismatch or wrong
      table cell caps the affected dimension at 50.
    </p>
    <p>
      Maths combines normalised LaTeX, rendered symbol overlap and KaTeX parsing. Code uses tokens, indentation and syntax
      parsing for supported complete examples. Pseudocode has no syntax check. Text uses character and word edit distances.
      Layout checks order and relative heading levels. Tables compare cells and row sizes. Figures use count and bounding-box
      overlap where available. Markdown checks delimiters, fences and heading levels.
    </p>
    <p>
      Formatting variants may trigger a flag. A clean parse cannot prove mathematical equivalence. Manual decisions affect
      the review queue only. Changes to weights, references and custom results stay in this browser.
    </p>
  </details>
</div>

<style>
  .wrap {
    overflow: auto;
    padding: 28px clamp(14px, 3vw, 50px) 40px;
  }
  .title,
  .actions,
  .modes,
  .tune,
  label span {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }
  .title,
  label span {
    justify-content: space-between;
  }
  h2 {
    font-size: 19px;
    letter-spacing: -0.4px;
    margin: 0 0 4px;
  }
  .muted,
  p {
    color: var(--fg-muted);
    line-height: 1.6;
  }
  .modes {
    padding: 3px;
    gap: 2px;
    background: var(--bg-alt);
    border-radius: 8px;
  }
  .wrap .modes button {
    background: none;
    border: none;
    padding: 6px 11px;
    color: var(--fg-muted);
  }
  .wrap .modes button.active {
    color: var(--accent);
    background: white;
    box-shadow: 0 1px 3px var(--border);
  }
  .tune {
    background: var(--bg-alt);
    padding: 16px;
    margin-top: 20px;
    border-radius: 10px;
    gap: 20px;
  }
  label {
    flex: 1;
    min-width: 132px;
    font-size: 12px;
  }
  label b {
    color: var(--accent);
  }
  .wrap .tune input {
    width: 100%;
    padding: 0;
    accent-color: var(--accent);
  }
  .table {
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 11px;
    margin: 24px 0 12px;
  }
  table {
    width: 100%;
    border-spacing: 0;
    white-space: nowrap;
    text-align: right;
  }
  th {
    color: var(--fg-muted);
    font-size: 12px;
    background: var(--bg-alt);
  }
  th:first-child,
  td:first-child {
    text-align: left;
    position: sticky;
    left: 0;
    z-index: 1;
  }
  td:first-child {
    background: var(--bg);
  }
  th,
  td {
    padding: 0 11px;
  }
  td {
    height: 49px;
    border-top: 1px solid var(--border);
  }
  .wrap table button {
    background: none;
    border: none;
    padding: 10px 0;
    border-radius: 0;
  }
  .wrap table .name {
    font-weight: 600;
    gap: 14px;
  }
  .name span {
    font-weight: 400;
    color: var(--fg-muted);
    width: 19px;
    text-align: right;
  }
  .wrap table .review,
  .score,
  .best .name {
    color: var(--accent-strong);
  }
  .score {
    font-weight: 650;
  }
  .meter {
    display: inline-block;
    width: 52px;
    height: 5px;
    background: var(--border);
    vertical-align: middle;
    margin-right: 10px;
    border-radius: 5px;
    overflow: hidden;
  }
  i {
    display: block;
    height: 100%;
    background: var(--accent);
    border-radius: 5px;
  }
  .best,
  .best td:first-child {
    background: color-mix(in srgb, var(--accent-soft) 48%, white);
  }
  tr:hover td {
    background: var(--bg-alt);
  }
  .arrow {
    color: var(--fg-muted);
  }
  details {
    margin-top: 20px;
    max-width: 860px;
  }
  summary {
    color: var(--accent);
    cursor: pointer;
    font-weight: 550;
  }
</style>

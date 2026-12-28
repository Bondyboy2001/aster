<script lang="ts">
  import { get, set } from "idb-keyval";
  import type { OcrApp } from "../state/ocr.svelte";
  import { errorMessage, type Engine } from "../api";
  import {
    defaults,
    flagged,
    grade,
    scores,
    summarize,
    type Entry,
    type Study,
    type Sample,
    type Reading,
  } from "../benchmark";
  import Published from "./Published.svelte";
  import Rankings from "./Rankings.svelte";
  import Inspect from "./Inspect.svelte";
  import BenchmarkRun from "./BenchmarkRun.svelte";
  import Icon from "./Icon.svelte";

  let { app, selected }: { app: OcrApp; selected: string | null } = $props();
  let original = $state.raw<Study>();
  let edited = $state.raw<Study>();
  let custom = $state.raw<Study>();
  let reviewing = $state(false);
  let study = $derived(reviewing ? custom : undefined);
  let weights = $state({ ...defaults });
  let category = $state("");
  const views = ["Leaderboard", "Compare", "Failures", "Dataset"] as const;
  let view = $state<(typeof views)[number]>("Leaderboard");
  let model = $state<Engine>();
  let page = $state(1);
  let trial = $state(1);
  let error = $state("");
  let ready = $state(false);
  let saving = $state(false);
  let panel = $state(false);
  let adding = $state(false);
  let running = $state(false);
  let status = $state("");
  let issue = $state("");
  let failedModel = $state("");
  let visible = $state(50);
  let samples = $derived(study?.samples.filter((s) => !category || s.category === category) ?? []);
  let board = $derived(summarize(study?.trials ?? [], samples, weights, study?.cost).sort((a, b) => b.score - a.score));
  let current = $derived(board.find((r) => r.engine === model) ?? board[0]);
  let sample = $derived(samples.find((s) => s.page === page) ?? samples[0]);
  let active = $derived(current?.entries.find((e) => e.trial.trial === trial && e.sample.page === sample?.page));
  let flags = $derived.by(() => {
    if (view !== "Failures") return [];
    return board
      .flatMap((r) => r.entries)
      .filter((e) => flagged(e.reading))
      .map((e) => ({ ...e, score: scores([e.reading], weights).score }))
      .sort((a, b) => (a.score || 0) - (b.score || 0));
  });
  let filtered = $derived(
    flags.filter((e) => (!failedModel || failedModel === e.trial.engine) && (!issue || e.reading.issues?.includes(issue))),
  );
  const label = (id: Engine) => app.engines.find((e) => e.id === id)?.label ?? id;
  const storageKey = "aster-bench-v2";
  let loading = $state(false);
  async function toggleRun() {
    adding = false;
    if (ready) {
      panel = !panel;
      return;
    }
    loading = true;

    try {
      const response = await fetch("/api/benchmark/study");
      if (!response.ok) throw new Error("Could not load the study.");
      original = (await response.json()) ?? undefined;
      const saved = await get<{ edited?: Study; custom?: Study; weights: typeof defaults }>(storageKey);
      if (saved) {
        custom = saved.custom;
        if (
          saved.edited?.trials[0]?.started === original?.trials[0]?.started &&
          saved.edited?.trials.length === original?.trials.length
        )
          edited = saved.edited;
        weights = saved.weights;
      }
      ready = true;
      panel = true;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      loading = false;
    }
  }

  async function persist() {
    try {
      await set(storageKey, JSON.parse(JSON.stringify({ edited, custom, weights })));
    } catch (e) {
      error = "Browser could not save changes. " + errorMessage(e);
    }
  }
  function reviewRun() {
    reviewing = true;
    category = "";
    model = undefined;
    page = 1;
    trial = 1;
    issue = failedModel = "";
    visible = 50;
    view = "Leaderboard";
  }
  function open(entry: Entry) {
    page = entry.sample.page;
    model = entry.trial.engine;
    trial = entry.trial.trial;
    view = "Compare";
  }
  async function revise(next: Sample) {
    if (!study) return;
    saving = true;
    error = "";
    try {
      const entries = study.trials.flatMap((t) => t.pages.filter((p) => p.page === next.page));
      const results = next.reference.trim() ? await grade(entries.map((reading) => ({ sample: next, reading }))) : [];
      let n = 0;
      const updated = {
        ...study,
        samples: study.samples.map((s) => (s.page === next.page ? next : s)),
        trials: study.trials.map((t) => ({
          ...t,
          pages: t.pages.map((p) => (p.page === next.page ? { ...p, review: undefined, ...results[n++] } : p)),
        })),
      };
      custom = updated;
      category = "";
      page = next.page;
      await persist();
    } catch (e) {
      error = errorMessage(e);
    } finally {
      saving = false;
    }
  }
  function decide(value: Reading["review"]) {
    if (!study || !active) return;
    const target = active.reading;
    const updated = {
      ...study,
      trials: study.trials.map((t) => ({ ...t, pages: t.pages.map((p) => (p === target ? { ...p, review: value } : p)) })),
    };
    custom = updated;
    void persist();
  }
  function publish(data: Study) {
    custom = data;
    reviewRun();
    panel = false;
    void persist();
  }
  function addSample(doc: string, n: number) {
    if (!custom || custom.doc !== doc) custom = { doc, samples: [], trials: [] };
    if (!custom.samples.some((s) => s.page === n)) {
      custom = {
        ...custom,
        samples: [
          ...custom.samples,
          {
            page: n,
            title: (app.doc(doc)?.name ?? "Document") + " · " + n,
            category: "Custom",
            origin: "Manual",
            reference: "",
          },
        ],
      };
    }
    reviewRun();
    page = n;
    view = "Dataset";
    panel = false;
    void persist();
  }
</script>

<div class="bench">
  <div class={["top", { published: !reviewing }]}>
    <h1>Benchmark</h1>
    {#if reviewing}<button disabled={saving} onclick={() => (reviewing = false)}>← Back to benchmark</button>{/if}
    <div class="space"></div>
    {#if running}<span aria-live="polite">{status}</span>{/if}
    <button class="primary" disabled={loading || saving} onclick={toggleRun}>
      <Icon name={running ? "scan-text" : "plus"} />{running ? "Run progress" : loading ? "Loading…" : "New run"}
    </button>
  </div>
  {#if error}<div class="alert" role="alert">{error}<button onclick={() => (error = "")}>Dismiss</button></div>{/if}
  {#if panel || running}
    <BenchmarkRun
      {app}
      {selected}
      {original}
      {custom}
      {edited}
      bind:adding
      bind:running
      bind:status
      bind:panel
      {publish}
      {addSample}
    />
  {/if}
  {#if !reviewing}
    <Published {label} />
  {:else if ready && study}
    <div class="sub">
      {#each views as v}
        <button
          disabled={saving}
          class={{ chosen: view === v }}
          aria-current={view === v ? "page" : undefined}
          onclick={() => (view = v)}
        >
          {v}
        </button>
      {/each}
      <div class="space"></div>
      <select
        aria-label="Category"
        disabled={saving}
        bind:value={category}
        onchange={() => {
          visible = 50;
          issue = "";
        }}
      >
        <option value="">All categories</option>
        {#each [...new Set(study.samples.map((s) => s.category))] as c}<option value={c}>{c}</option>{/each}
      </select>
    </div>
    {#if view === "Leaderboard"}
      <Rankings
        {board}
        {samples}
        {label}
        {study}
        bind:weights
        {persist}
        {open}
        failures={(id) => {
          failedModel = id;
          issue = "";
          view = "Failures";
        }}
      />
    {:else if view === "Failures"}
      <div class="scroll">
        <div class="bar">
          <h2>{filtered.length} flagged readings</h2>
          <select aria-label="Filter model" bind:value={failedModel}>
            <option value="">All models</option>
            {#each board as r}<option value={r.engine}>{label(r.engine)}</option>{/each}
          </select>
          <select aria-label="Filter problem" bind:value={issue}>
            <option value="">All issues</option>
            {#each [...new Set(flags.flatMap((e) => e.reading.issues ?? []))].sort() as i}<option value={i}>
                {i}
              </option>{/each}
          </select>
        </div>
        <p>Lowest scores first. Open a reading to inspect the difference and record your decision.</p>
        {#each filtered.slice(0, visible) as e}
          <button class="failure" onclick={() => open(e)}>
            <strong>{Number.isFinite(e.score) ? (100 * e.score).toFixed(1) : "—"}</strong>
            <span>{label(e.trial.engine)} · Run {e.trial.trial}</span>
            <span>{e.sample.page} · {e.sample.title}</span>
            <span>{e.reading.issues?.join(" · ") || "Marked for correction"}</span>
            <Icon name="chevron-right" />
          </button>
        {:else}<p>No flagged readings match these filters.</p>{/each}
        {#if visible < filtered.length}<button onclick={() => (visible += 50)}>Show 50 more</button>{/if}
      </div>
    {:else if sample}
      <Inspect
        {app}
        {study}
        {samples}
        {sample}
        {active}
        {current}
        {board}
        {label}
        {saving}
        {revise}
        {decide}
        editing={view === "Dataset"}
        bind:page
        bind:model
        bind:trial
        add={() => {
          adding = true;
          panel = true;
        }}
      />
    {/if}
  {:else if !ready}<p class="loading">Loading results…</p>{/if}
</div>

<style>
  .bench {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    background: var(--bg);
    font-variant-numeric: tabular-nums;
  }
  .top,
  .sub,
  .bar,
  .alert {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 12px;
  }
  .top,
  .sub {
    padding: 0 clamp(14px, 3vw, 50px);
  }
  .top {
    padding-top: 17px;
    padding-bottom: 12px;
  }
  .top.published {
    padding-inline: max(clamp(14px, 3vw, 50px), calc((100% - 1180px) / 2));
  }
  .sub {
    gap: 22px;
    border-bottom: 1px solid var(--border);
  }
  .space {
    flex: 1;
  }
  h1 {
    font-size: 23px;
    letter-spacing: -0.7px;
    margin: 0 6px 0 0;
  }
  h2 {
    font-size: 18px;
  }
  .bench :global(:is(button, input, select, textarea)) {
    font: inherit;
    color: inherit;
    border: 1px solid var(--border);
    border-radius: 7px;
    background: var(--bg);
    padding: 7px 11px;
    min-width: 0;
  }
  .bench :global(:is(button, select)) {
    cursor: pointer;
  }
  .bench :global(button) {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    font-weight: 500;
  }
  .bench :global(button:hover:not(:disabled)) {
    background: var(--bg-hover);
  }
  .bench :global(button:disabled) {
    opacity: 0.55;
    cursor: default;
  }
  .bench :global(button.primary) {
    color: white;
    background: var(--accent);
    border-color: transparent;
  }
  .bench :global(button.primary:hover:not(:disabled)) {
    background: var(--accent-strong);
  }
  .bench .sub button {
    border: none;
    border-radius: 0;
    border-bottom: 2px solid transparent;
    padding: 12px 1px;
    color: var(--fg-muted);
  }
  .bench .sub .chosen {
    color: var(--accent);
    border-color: var(--accent);
  }
  .sub select {
    margin: 4px 0;
  }
  .scroll {
    overflow: auto;
    padding: 14px 3vw 40px;
  }
  .bench .failure {
    display: grid;
    grid-template-columns: 54px 170px 1fr 1.6fr 20px;
    gap: 10px;
    width: 100%;
    text-align: left;
    border: none;
    border-radius: 0;
    border-bottom: 1px solid var(--border);
    padding: 15px 6px;
  }
  .failure strong,
  .alert {
    color: var(--danger);
  }
  .failure span:nth-child(4),
  p {
    color: var(--fg-muted);
    font-weight: 400;
  }
  .alert,
  .loading {
    margin: 8px 3vw;
  }
  @media (max-width: 760px) {
    .sub {
      gap: 10px;
    }
    .sub select {
      max-width: 135px;
    }
    .bench .failure {
      grid-template-columns: 1fr 2fr;
    }
  }
</style>

<script lang="ts">
  import { diffWordsWithSpace } from "diff";
  import { fileUrl, type Engine } from "../api";
  import type { OcrApp } from "../state/ocr.svelte";
  import { metricNames, percent, type Entry, type Sample, type Study, type Reading, type summarize } from "../benchmark";
  import PdfPane from "./PdfPane.svelte";
  import Icon from "./Icon.svelte";
  type Board = ReturnType<typeof summarize>;
  let {
    app,
    study,
    samples,
    sample,
    active,
    current,
    board,
    label,
    saving,
    revise,
    decide,
    editing,
    page = $bindable(),
    model = $bindable(),
    trial = $bindable(),
    add,
    reset,
  }: {
    app: OcrApp;
    study: Study;
    samples: Sample[];
    sample: Sample;
    active?: Entry;
    current?: Board[number];
    board: Board;
    label: (e: Engine) => string;
    saving: boolean;
    revise: (s: Sample) => Promise<void>;
    decide: (value: Reading["review"]) => void;
    editing: boolean;
    page: number;
    model?: Engine;
    trial: number;
    add: () => void;
    reset?: () => void;
  } = $props();
  let pdf = $state<ReturnType<typeof PdfPane>>();
  let draft = $state<Sample>();
  let diff = $state(true);
  let crop = $state(false);
  let showMetrics = $state(false);
  let reading = $derived(active?.reading);
  let index = $derived(samples.indexOf(sample));
  let changes = $derived(
    !editing && diff && sample.reference && reading
      ? diffWordsWithSpace(sample.reference, reading.md, { timeout: 120 })
      : undefined,
  );
  let url = $derived(study.doc && study.doc !== "study" ? fileUrl(study.doc) : "/api/benchmark/source");
  let actual = $derived(
    reading?.boxes?.find((b) => reading?.md.split("\n").slice(b.line, b.end).join("").includes("](fig")),
  );
  $effect(() => {
    draft = { ...sample };
  });
  $effect(() => {
    pdf?.goTo(sample.page);
  });
  $effect(() => {
    pdf?.outline(crop ? (actual?.box ?? null) : null);
  });
  function move(dir: number) {
    const next = samples[index + dir];
    if (next) page = next.page;
  }
</script>

<div class="inspect">
  <div class="controls">
    <button aria-label="Previous sample" disabled={saving || index <= 0} onclick={() => move(-1)}>
      <Icon name="chevron-left" />
    </button>
    <select aria-label="Page" disabled={saving} value={sample.page} onchange={(e) => (page = Number(e.currentTarget.value))}>
      {#each samples as s}<option value={s.page}>{s.page} · {s.title}</option>{/each}
    </select>
    <button aria-label="Next sample" disabled={saving || index >= samples.length - 1} onclick={() => move(1)}>
      <Icon name="chevron-right" />
    </button>
    {#if editing}
      <span>{index + 1} of {samples.length} · {sample.origin}</span>
      <div class="space"></div>
      {#if reset}<button
          disabled={saving}
          onclick={() => {
            if (confirm("Discard all edited references and review decisions for this study?")) reset?.();
          }}
        >
          Restore study
        </button>{/if}
      <button onclick={add} disabled={saving}><Icon name="plus" />Add PDF page</button>
    {:else}
      <select
        aria-label="Model"
        value={current?.engine}
        onchange={(e) => {
          model = e.currentTarget.value as Engine;
          trial = 1;
        }}
      >
        {#each board as row}<option value={row.engine}>{label(row.engine)}</option>{/each}
      </select>
      <select aria-label="Run" bind:value={trial}>
        {#each current?.runs ?? [] as t}<option value={t.trial}>Run {t.trial}</option>{/each}
      </select>
      <div class="space"></div>
      {#if actual}<label><input type="checkbox" bind:checked={crop} /> Crop</label>{/if}
      <label><input type="checkbox" bind:checked={diff} /> Highlight differences</label>
    {/if}
  </div>
  <div class={["panels", { editing }]}>
    <div class="pane">
      <div class="heading">Source PDF <span>{sample.category}</span></div>
      <div class="pdf">
        {#key url}
          {#if !study.doc || study.doc === "study" || app.doc(study.doc)}<PdfPane bind:this={pdf} {url} onpage={() => {}} />
          {:else}PDF removed from Reader{/if}
        {/key}
      </div>
    </div>
    {#if editing && draft}
      <div class="pane">
        <div class="heading">Ground truth <span>Markdown</span></div>
        <div class="editor">
          <label>Title<input bind:value={draft.title} /></label>
          <label>Category<input list="categories" bind:value={draft.category} /></label>
          <datalist id="categories">
            {#each [...new Set(study.samples.map((s) => s.category))] as c}<option value={c}></option>{/each}
          </datalist>
          <textarea
            aria-label="Reference Markdown"
            spellcheck="false"
            bind:value={draft.reference}
            placeholder="Enter the correct Markdown for this page, including fenced code and LaTeX."></textarea>
          <div class="controls">
            <span>Saved in this browser</span>
            <div class="space"></div>
            <button disabled={saving} onclick={() => (draft = { ...sample })}>Revert</button>
            <button
              class="primary"
              disabled={saving || !draft.title.trim() || !draft.category.trim() || !draft.reference.trim()}
              onclick={() => draft && revise({ ...draft, origin: "Manual" })}
            >
              {saving ? "Scoring…" : "Save & rescore"}
            </button>
          </div>
        </div>
      </div>
    {:else}
      {#key active}
        <div class="pane">
          <div class="heading">Reference <span>{sample.origin}</span></div>
          <pre>{#if changes}{#each changes as c}{#if c.removed}<del>{c.value}</del
                  >{:else if !c.added}{c.value}{/if}{/each}{:else}{sample.reference ||
                "Add reference Markdown in Dataset to score this page."}{/if}</pre>
        </div>
        <div class="pane">
          <div class="heading">
            {current ? label(current.engine) : "Model"}
            <span>{reading?.truncated ? "Cut off" : reading?.ms ? (reading.ms / 1000).toFixed(2) + "s" : ""}</span>
          </div>
          <pre>{#if changes && reading?.md}{#each changes as c}{#if c.added}<ins>{c.value}</ins
                  >{:else if !c.removed}{c.value}{/if}{/each}{:else}{reading?.md || "No output for this page."}{/if}</pre>
        </div>
      {/key}
    {/if}
  </div>
  {#if !editing && reading}
    <div class="controls bottom">
      <span class={{ warning: reading.issues?.length }}>
        {reading.issues?.join(" · ") || (reading.metrics ? "No automatic flags" : "No graded reference")}
      </span>
      <div class="space"></div>
      {#if reading.metrics}<button onclick={() => (showMetrics = !showMetrics)}>
          Metrics <Icon name="chevron-down" size={13} />
        </button>{/if}
      <button
        class={{ marked: reading.review === "accept" }}
        onclick={() => decide(reading?.review === "accept" ? undefined : "accept")}
      >
        Accept
      </button>
      <button class={{ marked: reading.review === "fix" }} onclick={() => decide(reading?.review === "fix" ? undefined : "fix")}>
        Needs correction
      </button>
    </div>
    {#if showMetrics && reading.metrics}<div class="metrics">
        {#each Object.entries(reading.metrics) as [k, v]}<span>
            {metricNames[k] ?? k} <strong>{percent(v)}</strong>
          </span>{/each}
      </div>{/if}
  {/if}
</div>

<style>
  .inspect,
  .pane,
  .editor {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    flex: 1;
  }
  .inspect {
    background: var(--bg-alt);
  }
  .controls,
  .metrics,
  .heading {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 9px;
    padding: 12px 18px;
  }
  .space {
    flex: 1;
  }
  .controls span,
  .heading span {
    color: var(--fg-muted);
    font-size: 12px;
    font-weight: 400;
  }
  .controls select {
    max-width: 340px;
  }
  .controls input {
    accent-color: var(--accent);
    vertical-align: middle;
  }
  .panels {
    display: grid;
    grid-template-columns: 1fr 1fr 1fr;
    gap: 12px;
    padding: 0 16px 12px;
    flex: 1;
    min-height: 0;
  }
  .panels.editing {
    grid-template-columns: 1fr 1fr;
  }
  .pane {
    border: 1px solid var(--border);
    border-radius: 9px;
    overflow: hidden;
    background: var(--paper);
  }
  .heading {
    border-bottom: 1px solid var(--border);
    font-weight: 600;
    justify-content: space-between;
    padding: 10px 14px;
  }
  .pdf {
    position: relative;
    flex: 1;
    background: var(--desk);
  }
  pre,
  .inspect .editor textarea {
    font:
      12.5px/1.65 ui-monospace,
      monospace;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    overflow: auto;
    margin: 0;
    padding: 18px;
    flex: 1;
    resize: none;
  }
  del,
  ins {
    text-decoration: none;
    white-space: pre-wrap;
  }
  del {
    background: #ffe0dd;
    color: #8a2525;
  }
  ins {
    background: #daf2dd;
    color: #19542b;
  }
  .editor {
    gap: 10px;
    padding: 14px;
  }
  .editor label {
    display: grid;
    grid-template-columns: 85px 1fr;
    align-items: center;
  }
  .editor .controls {
    padding: 0;
  }
  .bottom,
  .metrics {
    background: var(--bg);
    border-top: 1px solid var(--border);
  }
  .metrics {
    gap: 18px;
    font-size: 12px;
  }
  .bottom span {
    max-width: 60%;
  }
  .bottom .warning {
    color: var(--warn);
  }
  .controls button.marked {
    color: var(--accent);
    background: var(--accent-soft);
  }
  @media (max-width: 950px) {
    .panels {
      grid-template-columns: 1fr 1fr;
      grid-template-rows: 1fr 1fr;
    }
    .panels:not(.editing) .pane:first-child {
      grid-column: 1/-1;
    }
    .panels.editing {
      grid-template-rows: 1fr;
    }
  }
  @media (max-width: 650px) {
    .inspect {
      overflow: auto;
      display: block;
    }
    .panels,
    .panels.editing {
      grid-template-columns: 1fr;
      grid-template-rows: repeat(3, 65vh);
    }
    .panels.editing {
      grid-template-rows: 65vh 75vh;
    }
  }
</style>

<script lang="ts">
  import { onMount } from "svelte";
  import { errorMessage, type Engine, type OcrPage } from "../api";
  import { grade, ranges, type Sample, type Study, type Trial, type Reading } from "../benchmark";
  import type { OcrApp } from "../state/ocr.svelte";
  let {
    app,
    selected,
    original,
    custom,
    edited,
    adding = $bindable(),
    running = $bindable(),
    panel = $bindable(),
    status = $bindable(),
    publish,
    addSample,
  }: {
    app: OcrApp;
    selected: string | null;
    original?: Study;
    custom?: Study;
    edited?: Study;
    adding: boolean;
    running: boolean;
    panel: boolean;
    status: string;
    publish: (study: Study) => void;
    addSample: (doc: string, n: number) => void;
  } = $props();
  let dialog: HTMLDialogElement;
  let docId = $state("");
  let input = $state("");
  let chosen = $state<Engine[]>([]);
  let repeats = $state(3);
  let controller: AbortController;
  let problems = $state<string[]>([]);
  let done = $state(0);

  let gradesPending = $state(false);
  const id = $derived(docId || custom?.doc || selected || app.docs[0]?.id || "study");
  let doc = $derived(app.doc(id));
  const known = $derived(custom?.doc === id ? custom : undefined);
  const max = $derived(id === "study" ? 150 : (doc?.pages ?? 0));
  let pages = $derived(ranges(input, max, id === "study" ? 150 : 20));
  let refs = $derived(
    pages.map(
      (n) =>
        known?.samples.find((s) => s.page === n) ??
        (id === "study" ? (edited ?? original)?.samples.find((s) => s.page === n) : undefined),
    ),
  );
  let count = $derived(chosen.length * pages.length * repeats);
  let available = $derived(app.engines.filter((e) => e.connected));
  onMount(() => {
    chosen = available.map((e) => e.id);
    input = adding ? "1" : known?.samples.map((s) => s.page).join(",") || "1";
    return () => controller?.abort();
  });
  $effect(() => {
    if (panel) dialog?.showModal();
    else dialog?.close();
  });
  function replacing() {
    return !custom || confirm("Replace My dataset in this browser? The controlled study and Reader are kept.");
  }
  async function run() {
    if (!count || running || !replacing()) return;
    const doc = id;
    const samples: Sample[] = pages.map(
      (n, i) =>
        refs[i] ?? {
          page: n,
          title: (app.doc(doc)?.name ?? "PDF") + " · " + n,
          category: "Custom",
          origin: "Manual",
          reference: "",
        },
    );
    const trials: Trial[] = [];
    controller = new AbortController();
    problems = [];
    done = 0;
    running = true;
    status = "Starting models…";
    const signal = controller.signal;
    try {
      await Promise.all(
        chosen.map(async (engine) => {
          for (let trial = 1; trial <= repeats && !signal.aborted; trial++) {
            const started = new Date().toISOString();
            const begin = performance.now();
            const result: Trial = { started, engine, trial, warmup: null, retries: 0, elapsed: 0, failed: 0, pages: [] };
            let output: OcrPage[] = [];
            try {
              const r = await fetch(`/api/docs/${doc}/benchmark`, {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ pages, engine }),
                signal,
              });
              const data = await r.json();
              if (!r.ok) throw new Error(data.message);
              output = data;
              result.warmup = Number(r.headers.get("x-warmup-ms")) / 1000;
              result.retries = Number(r.headers.get("x-retries"));
            } catch (e) {
              if (signal.aborted) return;
              result.error = errorMessage(e);
              problems.push(engine + ": " + result.error);
            }
            result.elapsed = (performance.now() - begin) / 1000;
            result.pages = pages.map(
              (page) => output.find((p) => p.page === page) ?? { page, md: "", truncated: false, ms: 0 },
            );
            result.failed = pages.length - output.length;
            trials.push(result);
            done += pages.length;
            status = done + " / " + count + " reads";
          }
        }),
      );
      if (signal.aborted) {
        status = "Stopped";
        panel = false;
        return;
      }
      gradesPending = true;
      status = "Scoring results…";
      const pairs: { sample: Sample; reading: Reading }[] = trials
        .flatMap((t) => t.pages.map((reading, i) => ({ reading, sample: samples[i] })))
        .filter((x) => x.sample.reference.trim());
      try {
        const grades = await grade(pairs);
        pairs.forEach((p, i) => Object.assign(p.reading, grades[i]));
      } catch (e) {
        for (const t of trials) t.error = "Grading unavailable. " + errorMessage(e);
      }
      trials.sort((a, b) => a.trial - b.trial);
      publish({ doc, samples, trials });
    } finally {
      gradesPending = false;
      running = false;
    }
  }
</script>

<dialog
  bind:this={dialog}
  oncancel={(e) => {
    e.preventDefault();
    panel = false;
  }}
>
  <div class="heading">
    <h2>{running ? "Benchmarking" : adding ? "Add a page" : "New benchmark"}</h2>
    <button onclick={() => (panel = false)}>{running ? "Hide" : "Close"}</button>
  </div>
  {#if running}
    <p>{status}</p>
    <progress max={count} value={done}></progress>
    <p>Keep this tab open. Each model reports when it finishes a pass.</p>
    {#each problems as problem}<p class="failed">{problem}</p>{/each}
    <button disabled={gradesPending} onclick={() => controller.abort()}>Stop run</button>
  {:else}
    <form
      onsubmit={(e) => {
        e.preventDefault();
        if (adding) {
          if (pages.length === 1 && (!custom || custom.doc === id || replacing())) addSample(id, pages[0]);
        } else void run();
      }}
    >
      {#if custom && !adding}<button type="button" onclick={() => custom && publish(custom)}>Review last run</button>{/if}
      <label>
        Source PDF
        <select
          value={id}
          onchange={(e) => {
            docId = e.currentTarget.value;
            input = "1";
          }}
        >
          {#if original}<option value="study">Controlled study · 150 pages</option>{/if}
          {#each app.docs as d}<option value={d.id}>{d.name}</option>{/each}
        </select>
      </label>
      <label>{adding ? "Page number" : "Pages or ranges"} <input bind:value={input} placeholder="1, 4, 7–10" /></label>
      {#if !pages.length}<small class="failed">
          Enter pages between 1 and {max}, up to {id === "study" ? 150 : 20} per run.
        </small>{/if}
      {#if !adding}
        <label>
          Repeated passes<select bind:value={repeats}>
            <option value={3}>3 · Compare consistency</option><option value={1}>1 · Single pass</option>
          </select>
        </label>
        <fieldset>
          <legend>Connected models</legend>
          {#each available as e}<label><input type="checkbox" value={e.id} bind:group={chosen} />{e.label}</label>{/each}
        </fieldset>
        <small>
          {refs.filter((s) => s?.reference.trim()).length} of {pages.length} pages have a reference. You can add answers in Dataset
          after the run. Each fresh read uses Modal credit. Results replace My dataset in this browser.
        </small>
      {/if}
      <div class="heading">
        <button type="button" onclick={() => (adding = !adding)}>{adding ? "Back to run" : "Add a reference"}</button>
        {#if adding}<button class="primary" disabled={pages.length !== 1}>Open editor</button>
        {:else}<button class="primary" disabled={!count}>Run {count.toLocaleString()} reads</button>{/if}
      </div>
    </form>
  {/if}
</dialog>

<style>
  dialog {
    padding: 22px;
    border-radius: 14px;
    border: 1px solid var(--border);
    box-shadow: var(--shadow-menu);
    color: var(--fg);
    width: min(465px, 92vw);
  }
  dialog::backdrop {
    background: rgb(35 25 20 / 0.32);
  }
  form,
  label {
    display: grid;
    gap: 7px;
  }
  form {
    gap: 16px;
  }
  h2 {
    font-size: 18px;
    margin: 0;
  }
  .heading {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
  }
  dialog > .heading {
    margin-bottom: 20px;
  }
  fieldset {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 13px;
  }
  fieldset label {
    display: flex;
    align-items: center;
  }
  input,
  progress {
    accent-color: var(--accent);
  }
  progress {
    width: 100%;
  }
  small {
    color: var(--fg-muted);
    font-size: 12px;
  }
</style>

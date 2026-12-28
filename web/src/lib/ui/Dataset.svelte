<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { get, set } from "idb-keyval";
  import type { OcrApp } from "../state/ocr.svelte";
  import { errorMessage, type Engine } from "../api";
  import { grade, scores, defaults, type Sample, type Reading } from "../benchmark";
  let { app, selected }: { app: OcrApp; selected: string | null } = $props();
  type Reference = Sample & { doc: string; group: string };
  type Score = { engine: Engine; count: number; score: number; flags: number };
  const key = "aster.personal.references.v1";
  let refs = $state.raw<Reference[]>([]);
  let id = $state(untrack(() => selected ?? app.docs[0]?.id ?? ""));
  let n = $state(1);
  let reference = $state("");
  let group = $state("My PDFs");
  let filter = $state("");
  let error = $state("");
  let busy = $state(true);
  let result = $state.raw<Score[]>([]);
  const doc = $derived(app.doc(id));
  const groups = $derived([...new Set(refs.map((r) => r.group))]);
  const items = $derived(refs.filter((r) => !filter || r.group === filter));
  const valid = $derived(doc && Number.isInteger(n) && n > 0 && n <= doc.pages);
  const existing = $derived(refs.find((r) => r.group === group.trim() && r.doc === id && r.page === n));
  const label = (engine: Engine) => app.engines.find((e) => e.id === engine)?.label ?? engine;

  async function act(work: () => Promise<void>) {
    busy = true;
    error = "";
    try {
      await work();
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }
  onMount(() => {
    void act(async () => {
      refs = (await get<Reference[]>(key)) ?? [];
    });
  });
  async function persist(next: Reference[]) {
    await set(key, next);
    refs = next;
    result = [];
    if (filter && !next.some((r) => r.group === filter)) filter = "";
  }
  function save() {
    if (!doc || !valid || !reference.trim() || !group.trim()) return;
    if (new TextEncoder().encode(reference).length > 100000) {
      error = "Reference exceeds 100 KB.";
      return;
    }
    const record = { doc: id, page: n, group: group.trim(), reference, title: doc.name, category: "Personal", origin: "Manual" };
    if (existing && existing.reference !== reference && !confirm("Replace this page’s saved reference?")) return;
    void act(async () => {
      await persist([...refs.filter((r) => r !== existing), record]);
      filter = record.group;
      reference = "";
    });
  }
  async function replay() {
    result = [];
    const pairs: { engine: Engine; sample: Reference; reading: Reading }[] = [];
    const live = items.filter((sample) => app.doc(sample.doc));
    for (let i = 0; i < live.length; i += 4) {
      const batch = live.slice(i, i + 4);
      const results = await Promise.all(batch.map((s) => app.reader.readings(s.doc, s.page)));
      results.forEach((readings, index) => {
        for (const [engine, reading] of readings) pairs.push({ engine, sample: batch[index], reading });
      });
    }
    if (!pairs.length) throw Error("No cached model readings for this selection. Convert a reference page in Reader first.");
    const grouped = new Map<Engine, Reading[]>();
    for (let i = 0; i < pairs.length; i += 16) {
      const chunk = pairs.slice(i, i + 16);
      const grades = await grade(chunk);
      chunk.forEach(({ engine, reading }, index) => {
        const list = grouped.get(engine) ?? [];
        list.push({ ...reading, ...grades[index] });
        grouped.set(engine, list);
      });
    }
    result = [...grouped]
      .map(([engine, rows]) => ({
        engine,
        count: rows.length,
        score: scores(rows, defaults).score,
        flags: rows.filter((r) => r.issues?.length).length,
      }))
      .sort((a, b) => b.count - a.count || b.score - a.score);
  }
</script>

<h3>Personal OCR benchmark</h3>
<p>
  Keep verified Markdown from different PDFs in named sets in this browser. Scoring uses original cached readings, excluding manual edits. No OCR
  requests are sent.
</p>
<fieldset disabled={busy}>
  <div class="line">
    <input class="grow" aria-label="Set name" bind:value={group} placeholder="Set name" list="groups" />
    <datalist id="groups">
      {#each groups as g}<option value={g}></option>{/each}
    </datalist>
    <select
      class="grow"
      aria-label="Reference PDF"
      bind:value={id}
      onchange={() => {
        n = 1;
        reference = "";
      }}
    >
      {#each app.docs as d}<option value={d.id}>{d.name}</option>{/each}
    </select>
    <input aria-label="Reference page" type="number" min="1" max={doc?.pages} bind:value={n} onchange={() => (reference = "")} />
  </div>
  <textarea aria-label="Verified Markdown" placeholder="Paste a verified reference or load and correct a page…" rows="5" bind:value={reference}
  ></textarea>
  <div class="line">
    <button
      disabled={!valid}
      onclick={() =>
        act(async () => {
          const p = await app.reader.page(id, n);
          if (!p) throw Error("This page has not been converted.");
          reference = p.md;
        })}
    >
      Load reader text
    </button>
    <button class="primary" disabled={!valid || !reference.trim() || !group.trim()} onclick={save}>
      {existing ? "Update reference" : "Save reference"}
    </button>
  </div>
  <div class="line">
    <select class="grow" aria-label="Reference set" bind:value={filter} onchange={() => (result = [])}>
      <option value="">All sets · {refs.length} references</option>
      {#each groups as g}<option value={g}>{g}</option>{/each}
    </select><button disabled={!items.length} onclick={() => act(replay)}>Score cached readings</button>
  </div>
  {#if result.length}
    <p>Sorted by coverage, then score. Compare models on the same pages.</p>
    <table>
      <thead><tr><th>Model</th><th>Readings</th><th>Flagged</th><th>Score /100</th></tr></thead><tbody>
        {#each result as r}<tr>
            <td>{label(r.engine)}</td><td>{r.count}/{items.length}</td><td>{r.flags}</td><td>
              {Number.isFinite(r.score) ? (100 * r.score).toFixed(2) : "—"}
            </td>
          </tr>{/each}
      </tbody>
    </table>
  {/if}
  {#each items as r}
    <div class="line">
      <span class="grow">{r.title} · p{r.page}<small>{r.group}{app.doc(r.doc) ? "" : " · PDF removed"}</small></span>
      <button
        onclick={() => {
          id = r.doc;
          n = r.page;
          group = r.group;
          reference = r.reference;
        }}
      >
        Edit
      </button>
      <button
        onclick={() => {
          if (confirm("Remove this reference?")) void act(() => persist(refs.filter((x) => x !== r)));
        }}
      >
        Remove
      </button>
    </div>
  {/each}
</fieldset>
{#if busy}<p role="status">Working locally…</p>{/if}
{#if error}<p role="alert">{error}</p>{/if}

<style>
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    min-width: 0;
  }
  input[type="number"] {
    width: 75px;
  }
  textarea {
    width: 100%;
    resize: vertical;
    font-family: monospace;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-variant-numeric: tabular-nums;
  }
  td,
  th {
    padding: 8px;
    text-align: right;
    border-bottom: 1px solid var(--border);
  }
  td:first-child,
  th:first-child {
    text-align: left;
  }
</style>

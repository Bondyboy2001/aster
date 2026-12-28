<script lang="ts">
  import { onDestroy } from "svelte";
  import { errorMessage, type Schedule, type StorageStats } from "../api";
  import { estimate, usd } from "../cost";
  import type { OcrApp } from "../state/ocr.svelte";
  import Dataset from "./Dataset.svelte";

  let { app, selected }: { app: OcrApp; selected: string | null } = $props();
  const tabs = ["Batch", "Cache", "My references"] as const;
  let tab = $state<(typeof tabs)[number]>("Batch");
  let dialog: HTMLDialogElement;
  let picks = $state<string[]>([]);
  let later = $state("");
  let stats = $state<StorageStats>();
  let schedules = $state<[string, Schedule][]>([]);
  let timer: ReturnType<typeof setInterval> | undefined;
  let error = $state("");
  let notice = $state("");
  let busy = $state(false);
  const eligible = $derived(app.docs.filter((d) => !d.running && d.pages > d.done));
  const chosen = $derived(eligible.filter((d) => picks.includes(d.id)));
  const total = $derived(chosen.reduce((sum, d) => sum + d.pages - d.done, 0));
  const amount = $derived(app.engine ? chosen.reduce((sum, d) => sum + estimate(app.engine!.id, d.pages - d.done, null).session, 0) : 0);
  const size = (n: number) => (n >= 1048576 ? (n / 1048576).toFixed(2) + " MiB" : n >= 1024 ? (n / 1024).toFixed(1) + " KiB" : n + " B");
  function stop() {
    clearInterval(timer);
  }
  onDestroy(stop);
  async function refresh() {
    const list = await app.reader.schedules();
    schedules = list;
    await app.refreshBatch();
  }
  async function action(fn: () => Promise<void>) {
    if (busy) return;
    busy = true;
    notice = "";
    error = "";
    try {
      await fn();
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }
  function visit(name: typeof tab) {
    tab = name;
    notice = "";
    error = "";
    if (tab === "Cache")
      void action(async () => {
        stats = await app.reader.storage();
      });
    if (tab === "Batch") void action(refresh);
  }
  let warm = $state<[boolean,boolean]>();
  async function warming(enabled?:boolean) {
    try {warm = await app.reader.warming(enabled);}
    catch(e){error=errorMessage(e);}
  }
  export function open() {
    void warming();
    dialog.showModal();
    picks = [];
    later = "";
    visit("Batch");
    timer = setInterval(() => {
      if (!busy && tab === "Batch") void refresh().catch((e) => (error = errorMessage(e)));
    }, 2000);
  }
  function submit() {
    void action(async () => {
      if (!app.engine || !total) return;
      const at = later ? Math.ceil(new Date(later).getTime() / 1000) : 0;
      if (later && (!Number.isFinite(at) || at <= Date.now() / 1000)) throw Error("Choose a future time or clear the date to start now.");
      const pages = await app.reader.batch(
        chosen.map((d) => d.id),
        { at, engine: app.engine.id },
      );
      notice = pages ? `${pages} pages queued · ${app.engine.label}` : "No unread pages remain.";
      picks = [];
      later = "";
      await refresh();
    });
  }
  function clearUnused() {
    if (
      !stats?.unused ||
      !confirm(`Delete ${size(stats.unused)} of cached OCR and figures for removed PDFs? Adding them again may require paid OCR.`)
    )
      return;
    void action(async () => {
      stats = await app.reader.storage(true);
      notice = `Freed ${size(stats.reclaimed)}.`;
    });
  }
</script>


<dialog bind:this={dialog} aria-label="Library" onclose={stop}>
  <header>
    {#each tabs as t}
      <button aria-pressed={t === tab} disabled={busy} onclick={() => visit(t)}>{t}</button>
    {/each}
    <button class="close" aria-label="Close library" onclick={() => dialog.close()}>×</button>
  </header>
  <section>
    {#if tab === "Batch"}
      {#if warm}
        <label class="line"><input type="checkbox" checked={warm[0]} disabled={warm[1] || busy} onchange={(e)=>warming(e.currentTarget.checked)}/> Warm the selected model on PDF import</label>
        <p>{warm[1]?"Disabled by ASTER_PREWARM=0.":"Prewarming can start a paid session even before conversion. Turn it off for local text extraction."}</p>
      {/if}
      {#if schedules.length}
        <h3>Queued and running</h3>
        {#each schedules as [id, s]}
          {const doc = $derived(app.doc(id))}
          {const model = $derived(app.engines.find((e) => e.id === s.engine)?.label)}
          <div class="line">
            <div class="grow">
              {doc?.name}<small>
                {model} · {s.engine !== app.engine?.id
                  ? "Waiting for model selection"
                  : s.at * 1000 > Date.now()
                    ? new Date(s.at * 1000).toLocaleString()
                    : `${doc?.done ?? 0} of ${doc?.pages ?? 0} pages`}
              </small>
            </div>
            <button
              disabled={busy}
              onclick={() =>
                action(async () => {
                  await app.reader.stop(id);
                  await refresh();
                })}
            >
              Stop
            </button>
          </div>
        {/each}
      {/if}
      <div class="line">
        <h3 class="grow">Convert unread pages</h3>
        {#if eligible.length}<button onclick={() => (picks = chosen.length === eligible.length ? [] : eligible.map((d) => d.id))}>
            {chosen.length === eligible.length ? "Clear selection" : "Select all"}
          </button>{/if}
      </div>
      {#each eligible as doc}
        <label class="line">
          <input type="checkbox" value={doc.id} bind:group={picks} /><span class="grow">{doc.name}</span><small>
            {doc.pages - doc.done} unread
          </small>
        </label>
      {:else}<p>No documents with unread pages are waiting.</p>{/each}
      <div class="line">
        <label for="later">Start</label><input id="later" aria-label="Start time" type="datetime-local" step="1" bind:value={later} /><button
          onclick={() => (later = "")}
        >
          Now
        </button>
      </div>
      <p>Leave the time blank to start now. Scheduled jobs wait for Aster and the selected model. The browser can close.</p>
      <div class="line">
        <span class="grow">{app.engine?.label} · {total} pages · ≈ {usd(amount)} on Modal</span><button
          class="primary"
          disabled={busy || !total || !app.engine?.connected}
          onclick={submit}
        >
          {later ? "Schedule batch" : "Start batch"}
        </button>
      </div>
      {#if !app.engine?.connected}<p>Connect the selected model in Reader first.</p>{/if}
    {:else if tab === "Cache"}
      <h3>OCR storage</h3>
      {#if stats}
        <div class="line"><span class="grow">{stats.entries} cached readings and crops</span><b>{size(stats.bytes)}</b></div>
        <div class="line"><span class="grow">Unused by any PDF in the library</span><b>{size(stats.unused)}</b></div>
        <p>Cleanup removes OCR and figures for removed PDFs. It keeps shared pages, current documents, manual edits and exported notes.</p>
        <div class="line">
          <button disabled={busy} onclick={() => visit("Cache")}>Refresh</button><button
            class="danger"
            disabled={busy || !stats.unused}
            onclick={clearUnused}
          >
            Clear unused cache
          </button>
        </div>
      {/if}
    {:else}
      <Dataset {app} {selected} />
    {/if}
    {#if busy}<p role="status">Updating…</p>{/if}
    {#if notice}<p role="status">{notice}</p>{/if}
    {#if error}<p role="alert">{error}</p>{/if}
  </section>
</dialog>

<style>
  dialog {
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: 16px;
    box-shadow: var(--shadow-menu);
    padding: 0;
    width: min(630px, 95vw);
    max-height: 85vh;
    text-align: left;
  }
  dialog::backdrop {
    background: #24192350;
  }
  header,
  dialog :global(.line) {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
  }
  header {
    padding: 10px 16px;
    position: sticky;
    top: 0;
    background: var(--bg);
    border-bottom: 1px solid var(--border);
    z-index: 1;
  }
  section {
    padding: 14px 22px 22px;
  }
  dialog :global(.line) {
    margin: 10px 0;
  }
  dialog :global(.grow) {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  dialog :global(button),
  dialog :global(select),
  dialog :global(textarea),
  dialog :global(input:not([type="checkbox"])) {
    background: var(--bg);
    font: inherit;
    color: inherit;
    border: 1px solid var(--border);
    border-radius: 7px;
    padding: 8px 10px;
    max-width: 100%;
  }
  dialog :global(button) {
    font-weight: 500;
    cursor: pointer;
  }
  header button {
    border-color: transparent;
  }
  dialog :global(button:hover) {
    background: var(--bg-hover);
  }
  header button[aria-pressed="true"] {
    background: var(--accent-soft);
    color: var(--accent);
  }
  dialog :global(.primary) {
    background: var(--accent);
    color: white;
  }
  dialog :global(button:disabled) {
    opacity: 0.48;
    cursor: default;
  }
  .close {
    margin-left: auto;
    font-size: 19px;
  }
  dialog :global(p),
  dialog :global(small) {
    display: block;
    color: var(--fg-muted);
    font-size: 12px;
  }
  dialog :global(h3) {
    font-size: 15px;
    margin: 10px 0;
  }
  dialog :global([role="alert"]),
  dialog .danger {
    color: var(--danger);
  }
  input {
    accent-color: var(--accent);
  }
</style>

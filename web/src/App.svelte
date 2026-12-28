<script lang="ts">
  // The whole page: the open document (or Add PDF), toasts and the question
  // dialog. The spec is docs/design.md.
  import { onMount } from "svelte";
  import { Api } from "./lib/api";
  import { receiveHandoff } from "./lib/handoff";
  import { lastDoc, setLastDoc } from "./lib/place";
  import { OcrApp } from "./lib/state/ocr.svelte";
  import { Ui } from "./lib/state/ui.svelte";
  import { loadPdfjs } from "./lib/pdfjs";
  import Choice from "./lib/ui/Choice.svelte";
  import Icon from "./lib/ui/Icon.svelte";
  import Documents from "./lib/ui/Documents.svelte";
  import Empty from "./lib/ui/Empty.svelte";
  import ModalCredits from "./lib/ui/ModalCredits.svelte";
  import Toasts from "./lib/ui/Toasts.svelte";
  import { tabTitle } from "./lib/view";

  let creditCents = $state<number | null>(null);
  const ui = new Ui();
  const app = new OcrApp(new Api(), ui.choose, ui.notify, ui.fail);

  let bench = $state(location.hash === "#benchmark");
  let benchmark = $state.raw<Promise<typeof import("./lib/ui/Benchmark.svelte")>>();
  let reader = $state.raw<Promise<typeof import("./lib/ui/DocView.svelte")>>();
  const last = lastDoc();

  function prepareReader() {
    reader ??= import("./lib/ui/DocView.svelte");
    void reader.catch(() => {});
    void loadPdfjs().catch(() => {});
  }
  let selected = $state<string | null>(null);
  let dragging = $state(false);
  /** The documents have been listed (or couldn't be); until then nothing
   *  shows, so Add PDF doesn't flash on every load. */
  let ready = $state(false);
  /** The open document's job ended while the tab was hidden. */
  let finishedUnseen = $state(false);
  let picker = $state<HTMLInputElement | null>(null);
  /** Drag enters and leaves fire for every child: count them. */
  let depth = 0;

  const doc = $derived(selected ? app.doc(selected) : undefined);

  $effect(() => {
    if (bench) benchmark ??= import("./lib/ui/Benchmark.svelte");
    else if (doc || (!ready && last)) prepareReader();
  });

  onMount(() => {
    void app
      .init()
      .then(() => {
        if (selected || !app.docs.length) return;
        selected = last && app.doc(last) ? last : app.docs[0].id;
      })
      .finally(() => (ready = true));
    const stopHandoff = receiveHandoff({
      onLoading: (name) => ui.notify(`Opening ${name}…`),
      onFile: (file) => void add([file]),
      onError: (message) => ui.fail(message),
    });
    const seen = () => {
      if (!document.hidden) finishedUnseen = false;
    };
    document.addEventListener("visibilitychange", seen);
    return () => {
      stopHandoff();
      document.removeEventListener("visibilitychange", seen);
      app.dispose();
    };
  });

  $effect(() => {
    if (selected) setLastDoc(selected);
  });

  // A tick in the tab once a job ends out of sight, until the tab is looked at.
  let wasRunning = false;
  $effect(() => {
    const running = !!doc?.running;
    if (wasRunning && !running && document.hidden) finishedUnseen = true;
    wasRunning = running;
  });
  $effect(() => {
    document.title = bench ? "Benchmark · Aster" : tabTitle(app.docs, selected, finishedUnseen);
  });

  async function add(files: FileList | File[] | null | undefined) {
    if (!files?.length) return;
    if (!bench) prepareReader();
    const added = await app.add([...files]);
    if (added) selected = added.id;
  }

  async function remove(id: string) {
    if (!(await app.remove(id))) return;
    if (selected === id) selected = app.docs[0]?.id ?? null;
  }

  const hasFiles = (e: DragEvent) => [...(e.dataTransfer?.types ?? [])].includes("Files");
</script>

<svelte:window
  onhashchange={() => {
    bench = location.hash === "#benchmark";
  }}
  ondragenter={(e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    depth++;
    dragging = true;
  }}
  ondragover={(e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
  }}
  ondragleave={(e) => {
    if (!hasFiles(e)) return;
    depth = Math.max(0, depth - 1);
    if (!depth) dragging = false;
  }}
  ondrop={(e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    depth = 0;
    dragging = false;
    void add(e.dataTransfer?.files);
  }}
/>

<div class="shell">
  <aside class="rail" aria-label="Sidebar">
    <div class="brand"><img src="/favicon.svg" alt="" />Aster</div>
    <nav aria-label="Workspace">
      <a href="#reader" aria-current={!bench ? "page" : undefined}><Icon name="files" />Reader</a>
      <a href="#benchmark" aria-current={bench ? "page" : undefined}><Icon name="chart" />Benchmark</a>
    </nav>
    {#if doc && !bench}
      <Documents {app} {selected} onselect={(id) => (selected = id)}
        onremove={remove} onadd={() => picker?.click()} />
    {/if}
    <ModalCredits bind:creditCents />
  </aside>
  {#if benchmark}
    <div class="workspace" hidden={!bench}>
      {#await benchmark then { default: Benchmark }}
        <Benchmark {app} {selected} />
      {:catch}
        <p role="alert">Couldn't load the benchmark. Reload to try again.</p>
      {/await}
    </div>
  {/if}
  <div class="app workspace" hidden={bench}>
    {#if doc}
      {#if reader}
        {#await reader then { default: DocView }}
          {#key doc.id}
            <DocView {creditCents} active={!bench} {app} {ui} id={doc.id} />
          {/key}
        {:catch}
          <p role="alert">Couldn't load the reader. Reload to try again.</p>
        {/await}
      {/if}
    {:else if ready}
      <Empty onadd={() => picker?.click()} />
    {/if}
  </div>
</div>
<input
  class="picker"
  type="file"
  accept="application/pdf,.pdf"
  multiple
  aria-label="PDF file"
  bind:this={picker}
  onchange={(e) => {
    const input = e.currentTarget;
    void add([...(input.files ?? [])]).finally(() => (input.value = ""));
  }}
/>

{#if dragging}<div class="drop" aria-hidden="true"></div>{/if}
<Choice {ui} />
<Toasts {ui} />

<style>
  .shell { display:grid; grid-template-columns:222px minmax(0,1fr); height:100%; }
  .rail { background:var(--bg-alt); border-right:1px solid var(--border); padding:24px 16px; overflow:auto; scrollbar-width:thin; }
  .brand { display:flex; align-items:center; gap:8px; font:bold 26px Georgia; letter-spacing:-1px; margin:0 8px 28px; }
  .brand img { width:34px; }
  nav { display:grid; gap:4px; }
  nav a { display:flex; align-items:center; gap:10px; padding:10px 12px; border-radius:8px; color:var(--fg-muted); text-decoration:none; font-weight:550; font-size:14px; }
  nav a:hover { background:var(--bg-hover); }
  nav a[aria-current] { color:var(--accent); background:var(--accent-soft); }
  .workspace { min-height:0; min-width:0; background:var(--bg); overflow:auto; }
  .app { display:grid; grid-template-areas:"stage"; grid-template-columns:minmax(0,1fr); grid-template-rows:minmax(0,1fr); }
  .workspace[hidden] { display:none; }
  @media(max-width:960px) {
    .shell { display:flex; flex-direction:column; }
    .rail { display:flex; flex-wrap:wrap; align-items:center; padding:6px 10px; gap:4px; border-bottom:1px solid var(--border); max-height:35vh; flex:none; }
    .brand { margin:0 auto 0 0; font-size:20px; gap:4px; }
    .brand img { width:25px; }
    nav { display:flex; }
    nav a { padding:7px; font-size:12px; gap:4px; }
    .workspace { flex:1; }
  }
  .picker {
    display: none;
  }
  .drop {
    position: fixed;
    inset: 8px;
    z-index: 60;
    border-radius: 14px;
    background: color-mix(in srgb, var(--accent) 7%, transparent);
    box-shadow: inset 0 0 0 2px color-mix(in srgb, var(--accent) 55%, transparent);
    pointer-events: none;
  }
</style>

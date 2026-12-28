<script lang="ts">
  // The PDF page and its markdown share the document toolbar and page actions.
  import { onMount, tick, untrack } from "svelte";
  import { errorMessage, fileUrl, type BlockBox, type Engine } from "../api";
  import "katex/dist/katex.min.css";
  import { joinPages, renderPage } from "../markdown";
  import { lastPage, setLastPage } from "../place";
  import type { OcrApp } from "../state/ocr.svelte";
  import type { Ui } from "../state/ui.svelte";
  import { doneShare, folderName, pageTime, pagesChoice, parseRange, progress, refusal, spanLabel, timeLeftWords, type Scope } from "../view";
  import { source, issues } from "../review";
  import type { OcrPage } from "../api";
  import { SvelteMap } from "svelte/reactivity";
  let ReaderTools = $state.raw<typeof import("./ReaderTools.svelte").default>();
  let tools=$state.raw<{open(name:"Find"|"Check"|"Export"):void;visible():boolean}>();
  const findings = new SvelteMap<number,string[]>();
  async function openTools(tab:"Find"|"Check"|"Export"="Find"){
    try {
      ReaderTools ??= (await import("./ReaderTools.svelte")).default;
      await tick();
      tools?.open(tab);
    } catch(e){ui.fail(errorMessage(e));}
  }
  import RunCost from "./RunCost.svelte";
  import { estimate, pagesToRead } from "../cost";
  import Connect from "./Connect.svelte";
  import Dropdown from "./Dropdown.svelte";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import PdfPane from "./PdfPane.svelte";

  let {
    app,
    ui,
    id,
    creditCents,
    active = true,
  }: {
    app: OcrApp;
    ui: Ui;
    id: string;
    creditCents: number | null;
    active?: boolean;
  } = $props();
  // The document doesn't change while this view shows it (App keys on it).
  const docId = untrack(() => id);
  const states = untrack(() => app.pagesOf(docId));

  /** The server counted the PDF's pages when it was added. */
  const total = $derived(app.doc(docId)?.pages ?? 0);
  /** The page it was on last time (the PDF turns there once loaded). */
  const startPage = untrack(() => Math.max(1, Math.min(lastPage(docId), total || 1)));
  let current = $state(startPage);
  let scope = $state<Scope>("all");
  let range = $state("");
  let scopeOpen = $state(false);
  let rangeInput = $state<HTMLInputElement | null>(null);
  let pdf = $state<ReturnType<typeof PdfPane> | null>(null);
  let md = $state<ReturnType<typeof Markdown> | null>(null);
  /** The box a click on the PDF ringed, until it fades with the block's mark. */
  /** Where the markdown opens next: the block an edit ended in. */
  let at = $state<{ page: number; line: number } | null>(null);
  /** The page count as a field, while a page number is being typed. */
  let going = $state<string | null>(null);
  let goField = $state<HTMLInputElement | null>(null);
  /** The pages' width over height (US letter until the PDF says). */
  let pdfReady = $state(false);
  let resumeValidation: (()=>void)|undefined;
  let aspect = $state(17 / 22);

  const doc = $derived(app.doc(docId));
  /** The markdown being edited, and what it was. */
  let editing = $state<{ page: number; text: string; from: string } | null>(null);
  let editor = $state<HTMLTextAreaElement | null>(null);
  const currentState = $derived(states.get(current));
  const loading = $derived(currentState?.state === "done" && !currentState.figBase);
  const shown = $derived(loading ? undefined : currentState);
  const status = $derived(app.status);
  const waitingLabel = $derived(
    shown?.state === "pending" || shown?.state === "running"
      ? status.state === "warming"
        ? "Starting the server…"
        : shown.state === "pending"
          ? "Queued…"
          : `Converting page ${current}…`
      : null,
  );
  const needsConnect = $derived(status.state === "notConnected" || refusal(status) !== null);
  const busy = $derived(app.busy(docId));
  const engine = $derived(app.engine);
  const pageModel = $derived(
    shown?.state === "done"
      ? shown.figBase?.endsWith("/text/")
        ? "PDF text"
        : app.engineLabel(shown.engine) || null
      : null,
  );
  const savedElsewhere = $derived(
    !busy && doc && doc.done === 0
      ? (doc.conversions?.find((c) => c.engine !== engine?.id) ?? null)
      : null,
  );
  const canReadAgain = $derived(engine?.readAgain ?? false);
  // Single pass over `states` (no intermediate array spreads on 500-page books).
  const summary = $derived.by(() => {
    let anyRunning = false;
    let anyDone = false;
    const redo: number[] = [];
    for (const [n, p] of states) {
      if (p.state === "running") anyRunning = true;
      else if (p.state === "done") {
        anyDone = true;
        if (canReadAgain && p.truncated) redo.push(n);
      } else if (p.state === "failed") {
        redo.push(n);
      }
    }
    redo.sort((a, b) => a - b);
    return { anyRunning, anyDone, redo };
  });
  const working = $derived(status.state === "warming" || summary.anyRunning);
  const anyDone = $derived(summary.anyDone);
  const canSave = $derived(total > 0 && (!needsConnect || anyDone));
  const engineItems = $derived(
    app.engines.map((e) => ({
      id: e.id,
      label: e.id==="chandra" ? "Chandra · Quality" : e.label,
      muted: !e.connected,
      tip: e.connected ? e.about : `${e.about} Not connected yet.`,
    })).sort((a, b) => a.label.localeCompare(b.label, "en", { sensitivity: "base" })),
  );
  const redo = $derived(summary.redo);
  /** The Pages choice in effect: all pages once nothing is left to redo. */
  const choice = $derived(pagesChoice({ scope, range, current, total, redo }));
  const folder = $derived(app.settings?.outputDir ? folderName(app.settings.outputDir) : "the output folder");
  /** With the Pages choice on a range, Save makes a note of just those pages. */
  const saveTip = $derived(`Save ${choice.part ? `${spanLabel(...choice.part).toLowerCase()} ` : ""}to ${folder} ⌘S`);
  const saveLabel = $derived(/obsidian|\/vault(?:\/Books)?\/?$/i.test(app.settings?.outputDir ?? "") ? "Save to Orchid" : `Save to ${folder}`);
  /** A page typed in the count, if it is one. */
  const goTarget = $derived.by(() => {
    const span = going === null ? null : parseRange(going, total);
    return span && span[0] === span[1] ? span[0] : null;
  });
  $effect(() => {
    const target = goTarget;
    untrack(() => app.prepareJump(docId, target));
  });
  const EMPTY_BOXES: readonly BlockBox[] = [];
  let switching = $state(false);
  const selection = $derived(!busy && !switching && !needsConnect ? choice.pages : null);
  const count = $derived(doc ? progress(doc) : { done: 0, total: 0 });
  /** Under the meter while something is under way: the server waking, or
   *  how far the job has got and about how long it has left. */
  const note = $derived.by(() => {
    if (status.state === "warming") return "Starting the server";
    if (!doc?.job) return null;
    const estimateForJob = engine && estimate(engine.id, count.total, null);
    const predicted = estimateForJob?.learned && count.total ? 1000 * estimateForJob.duration * (count.total-count.done) / count.total : null;
    const left = app.timeLeft(docId) ?? predicted;
    return `${count.done} of ${count.total} pages${left === null ? "" : ` · ${timeLeftWords(left)}`}`;
  });

  // While the server wakes (minutes, from cold), how long it has been.
  let now = $state(Date.now());
  $effect(() => {
    if (app.warmingSince === null) return;
    now = Date.now();
    const tick = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(tick);
  });
  const warmedFor = $derived(app.warmingSince === null ? null : Math.max(0, Math.floor((now - app.warmingSince) / 1000)));
  const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;

  onMount(() => {
    let closed=false;
    const pending = new Map<number,OcrPage>();
    let running=false;
    async function validate() {
      if(running || !pdfReady) return;
      running=true;
      try {
        while (pending.size && !closed) {
          const row=pending.values().next().value!;
          pending.delete(row.page);
          const ref=await source(pdf!.documentProxy(),row.page);
          if(!closed && !pending.has(row.page)) findings.set(row.page,issues(row,ref));
        }
      } catch {if(!closed) ui.fail("Live validation paused. Run Check to retry.");}
      finally {running=false;}
    }
    resumeValidation=()=>{if(pending.size)void validate()};
    app.validate=(id,row)=>{
      if(id!==docId || closed) return;
      pending.set(row.page,row);
      void validate();
    };
    if (!doc?.done) {
      void import("./ReaderTools.svelte").then(({default: component}) => {
        if (!closed) ReaderTools = component;
      }).catch(() => {});
    }
    void app.open(docId, startPage);
    if (startPage > 1) pdf?.goTo(startPage);
    return () => {closed=true;app.validate=undefined;pending.clear();app.close(docId);};
  });

  $effect(()=>{
    const n=current, row=shown;
    if(row?.state!=="done" || !row.figBase || !pdfReady) return;
    const timer=setTimeout(()=>{
      if(!pdfReady || !pdf) return;
      app.validate?.(docId,{page:n,md:row.md,figBase:row.figBase!,edited:row.edited,truncated:row.truncated,boxes:row.boxes,ms:row.ms??0,tokens:row.tokens??0});
    },350);
    return ()=>clearTimeout(timer);
  });

  // Prepare one neighbour per idle turn. Changing pages cancels obsolete work.
  $effect(() => {
    if (typeof requestIdleCallback !== "function" || shown?.state !== "done") return;
    const neighbours = app.nearby(docId,current).map(n=>states.get(n));
    let handle: number;
    function prepare() {
      const p = neighbours.shift();
      if (p?.state === "done" && p.figBase) renderPage(p.md, p.figBase, p.boxes);
      if (neighbours.length) handle = requestIdleCallback(prepare);
    }
    handle = requestIdleCallback(prepare);
    return () => cancelIdleCallback(handle);
  });

  function onpage(n: number) {
    if (n === current) return;
    // Turning the page keeps an edit under way.
    if (editing && editing.page !== n) void finishEdit();
    at = null;
    current = n;
    setLastPage(docId, n);
    app.focus(docId, n);
  }

  const turn = (n: number) => pdf?.goTo(n);

  async function openGo() {
    going = String(current);
    await tick();
    goField?.select();
  }

  function goKey(e: KeyboardEvent) {
    if (e.key === "Enter") {
      e.preventDefault();
      if (goTarget === null) return;
      turn(goTarget);
      going = null;
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      going = null;
    }
  }

  function pickScope(id: Scope) {
    scope = id;
    if (id === "range") {
      // Range starts as the page showing to the end of the next ten.
      if (!range && total) range = `${current}–${Math.min(total, current + 9)}`;
      void tick().then(() => rangeInput?.select());
    }
    // The first page to redo, to see what it was.
    if (id === "redo" && redo.length && !redo.includes(current)) turn(redo[0]);
  }

  /** Run `pages`, or the Pages choice's. */
  async function run(pages?: number[]) {
    if (needsConnect) return;
    const again = !pages && choice.again;
    pages ??= choice.pages ?? [];
    if (!pages.length) return;
    scopeOpen = false;
    if (editing) {
      await finishEdit();
      if (editing) return;
    }
    // The runner fills its slots before a separate focus request can reach it.
    const at = pages.indexOf(current);
    if (at > 0) pages = [current, ...pages.slice(0, at), ...pages.slice(at + 1)];
    if (!(await app.run(docId, pages, again))) return;
    // Also promote a page already waiting in an existing job.
    if (pages.includes(current)) app.focus(docId, current);
  }

  /** This page's markdown to the clipboard. */
  async function copyPage() {
    if (shown?.state !== "done") return;
    try {
      await navigator.clipboard.writeText(joinPages([[current, shown]], (b) => new URL(b, location.href).href));
      ui.notify(`Copied page ${current}.`);
    } catch (e) {
      ui.fail(errorMessage(e));
    }
  }

  /** Converted pages' markdown to the clipboard as one text (respecting a
   *  chosen range, matching Save), without front matter. */
  async function copyAll() {
    const part = choice.part;
    try {
      const done = await app.copyPages(docId, part);
      if (!done.length) return;
      await navigator.clipboard.writeText(joinPages(done, (b) => new URL(b, location.href).href));
      if (part) {
        const span = part[1] - part[0] + 1;
        ui.notify(done.length < span ? `Copied ${done.length} of ${span} pages.` : `Copied ${spanLabel(...part).toLowerCase()}.`);
      } else {
        ui.notify(done.length < total ? `Copied ${done.length} of ${total} pages.` : total === 1 ? "Copied." : `Copied all ${total} pages.`);
      }
    } catch (e) {
      ui.fail(errorMessage(e));
    }
  }

  /** Edit the page's markdown from `line` (a block double-clicked). */
  async function startEdit(line: number) {
    if (shown?.state !== "done") return;
    editing = { page: current, text: shown.md, from: shown.md };
    await tick();
    if (!editor) return;
    editor.focus();
    showLine(editor, line);
  }

  /** Put the caret at the start of `line` and scroll the editor so that line
   *  sits near its top. */
  function showLine(t: HTMLTextAreaElement, line: number) {
    const lines = t.value.split("\n");
    const offset = lines.slice(0, line).reduce((n, l) => n + l.length + 1, 0);
    t.setSelectionRange(offset, offset);
    // How far down the line is: the text before it in a hidden copy of the
    // editor (same width and type), whose last row is the line itself.
    const copy = t.cloneNode() as HTMLTextAreaElement;
    copy.value = t.value.slice(0, offset);
    Object.assign(copy.style, { position: "absolute", top: "0", left: "0", height: "0", visibility: "hidden" });
    t.after(copy);
    const style = getComputedStyle(t);
    const top = copy.scrollHeight - parseFloat(style.paddingBottom) - parseFloat(style.lineHeight);
    copy.remove();
    t.scrollTop = Math.max(0, top - 24);
  }

  const caretLine = (t: HTMLTextAreaElement | null) => (t ? t.value.slice(0, t.selectionStart).split("\n").length - 1 : 0);

  /** Keep the edit (if anything changed). */
  async function finishEdit() {
    const e = editing;
    if (!e) return;
    // The markdown opens where the caret was.
    at = { page: e.page, line: caretLine(editor) };
    editing = null;
    if (e.text === e.from) return;
    if (!(await app.editPage(docId, e.page, e.text)) && current === e.page) editing = e;
  }

  /** Leave the edit, asking first if anything changed. */
  async function cancelEdit() {
    const e = editing;
    if (!e) return;
    const line = caretLine(editor);
    if (e.text !== e.from && (await ui.choose({ title: "Discard your changes?", ok: "Discard", danger: true })) !== "ok") return;
    if (editing !== e) return;
    at = { page: e.page, line };
    editing = null;
  }

  async function readAgain() {
    if (shown?.state !== "done") return;
    if (await app.run(docId, [current], true)) app.focus(docId, current);
  }

  /** A click on the PDF at (x, y) of 1000: the block there, in the
   *  markdown (or, while editing, the caret to its first line). */
  function pointAt(x: number, y: number) {
    if (shown?.state !== "done") return;
    const area = ({ box: [x1, y1, x2, y2] }: BlockBox) => Math.abs((x2 - x1) * (y2 - y1));
    const hit = shown.boxes
      .filter(({ box: [x1, y1, x2, y2] }) => x >= Math.min(x1, x2) && x <= Math.max(x1, x2) && y >= Math.min(y1, y2) && y <= Math.max(y1, y2))
      .sort((a, b) => area(a) - area(b))[0];
    if (!hit) return;
    pdf?.flash(hit.box);
    if (editing && editor) {
      editor.focus();
      showLine(editor, hit.line);
    } else md?.reveal(hit.line);
  }

  async function save() {
    if (editing) await finishEdit();
    if (canSave) void app.save(docId, choice.part);
  }

  function editKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      void cancelEdit();
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void finishEdit();
    }
  }

  async function pickEngine(id: Engine) {
    if (id === engine?.id || switching) return;
    if (editing) {
      await finishEdit();
      if (editing) return;
    }
    switching = true;
    await app.useEngine(id);
    switching = false;
  }

  /** Where the keys belong to what has focus. */
  const TYPING = "input, textarea, select, [role=menu]";

  /** ⌘S saves, ⌘↩ runs; ← and → turn pages, unless something else wants the keys. */
  function key(e: KeyboardEvent) {
    if (!active || tools?.visible() || document.querySelector("dialog[open]")) return;
    if (!editing && !ui.question && (e.metaKey || e.ctrlKey) && e.key.toLowerCase()==="f") {
      e.preventDefault();
      openTools();
      return;
    }
    // A question in the app's dialog takes the keys.
    if (ui.question) return;
    const t = e.target as Element | null;
    const mod = (e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey;
    if(!editing && !t?.closest?.(TYPING) && e.altKey && e.key==="ArrowRight"){
      e.preventDefault();
      const flagged=[...findings].filter(([,reasons])=>reasons.length).map(([n])=>n).sort((a,b)=>a-b);
      if(flagged.length) turn(flagged.find(n=>n>current)??flagged[0]);
      else void openTools("Check");
      return;
    }
    if (mod && e.key.toLowerCase() === "s") {
      // Never the browser's Save Page As.
      e.preventDefault();
      void save();
      return;
    }
    if (mod && e.key === "Enter") {
      if (e.defaultPrevented || t?.closest?.(TYPING)) return;
      e.preventDefault();
      void run();
      return;
    }
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || e.defaultPrevented) return;
    if (t?.closest?.(TYPING)) return;
    e.preventDefault();
    turn(current + (e.key === "ArrowLeft" ? -1 : 1));
  }
</script>

<svelte:window onkeydown={key} />

{#if ReaderTools}<ReaderTools {findings} bind:this={tools} {app} id={docId} {current} selection={choice.pages ?? []} pdf={()=>pdf!.documentProxy()} {turn} />{/if}
<main class="stage" aria-label="Page">
  <section class="lead" aria-label="Document">
    <strong class="filename" title={doc?.name}>{doc?.name}</strong>
    <nav class="pager" aria-label="Page turner">
      <button class="icon-button" aria-label="Previous page" data-tip="Previous page" disabled={current <= 1} onclick={() => turn(current - 1)}><Icon name="chevron-left" /></button>
      {#if going !== null}
        <label class="count going" aria-invalid={goTarget === null}>
          Page
          <input
            class="goto"
            aria-label="Go to page"
            inputmode="numeric"
            spellcheck="false"
            autocomplete="off"
            size="4"
            bind:this={goField}
            bind:value={going}
            onkeydown={goKey}
            onblur={() => (going = null)}
          />
          of {total}
        </label>
      {:else}
        <button class="count" title="Go to page" disabled={!total} onclick={openGo}>{total ? `Page ${current} of ${total}` : ""}</button>
      {/if}
      <button class="icon-button" aria-label="Next page" data-tip="Next page" disabled={current >= total} onclick={() => turn(current + 1)}><Icon name="chevron-right" /></button>
    </nav>
    {#if status.state === "unreachable" || warmedFor !== null}
      <div class="status">
        <strong class="filename" title={doc?.name}>{doc?.name}</strong>
  <nav class="pager" aria-label="Page turner">
    <button class="icon-button" aria-label="Previous page" data-tip="Previous page" disabled={current <= 1} onclick={() => turn(current - 1)}><Icon name="chevron-left" /></button>
    {#if going !== null}
      <label class="count going" aria-invalid={goTarget === null}>
        Page
        <input
          class="goto"
          aria-label="Go to page"
          inputmode="numeric"
          spellcheck="false"
          autocomplete="off"
          size="4"
          bind:this={goField}
          bind:value={going}
          onkeydown={goKey}
          onblur={() => (going = null)}
        />
        of {total}
      </label>
    {:else}
      <button class="count" title="Go to page" disabled={!total} onclick={openGo}>{total ? `Page ${current} of ${total}` : ""}</button>
    {/if}
    <button class="icon-button" aria-label="Next page" data-tip="Next page" disabled={current >= total} onclick={() => turn(current + 1)}><Icon name="chevron-right" /></button>
  </nav>
    {#if status.state === "unreachable"}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <span class="unreachable tip-wrap" role="img" tabindex="0" aria-label="Server unreachable: {status.message}" data-tip={status.message}><Icon name="cloud-off" /></span>
        {:else}
          <span class="warming" role="timer" aria-label="Starting the server" title="Starting the server">{clock(warmedFor ?? 0)}</span>
        {/if}
      </div>
    {/if}
    <div class="choices">
      <Dropdown icon="cpu" name="Model" searchLabel="Search models" tip={engine?.about} label={engine?.label ?? ""} items={engineItems} value={engine?.id ?? ""} onpick={pickEngine} />
      <Dropdown icon="files" name="Pages" tip="Pages to convert" label={choice.label} items={choice.items} value={choice.scope} onpick={pickScope} keepOpen={(id) => id === "range"} bind:open={scopeOpen}>
        {#snippet after(id)}
          {#if id === "range" && scope === "range"}
            <input
              class="range"
              aria-label="Range"
              aria-invalid={!choice.hasPages}
              spellcheck="false"
              autocomplete="off"
              size="5"
              bind:this={rangeInput}
              bind:value={range}
              onkeydown={(e) => e.key === "Enter" && choice.hasPages && run()}
            />
          {/if}
        {/snippet}
      </Dropdown>
    </div>
    <button class="btn soft export" disabled={!!editing || busy || !anyDone} onclick={() => openTools("Export")}>Export</button>
    <div class="runs" role="toolbar" aria-label="Convert">
      <button class="row run" aria-label="Run" disabled={!choice.hasPages || needsConnect} onclick={() => run()}><Icon name="play" />Run</button>
      {#if engine && selection?.length}
        <RunCost {engine} {creditCents} selected={selection.length} pages={pagesToRead(selection, states, choice.again)} />
      {/if}
      {#if busy}
        <button class="icon-button stop tip-end" aria-label="Stop" data-tip="Stop" onclick={() => app.stop(docId)}><Icon name="stop" /></button>
      {/if}
    </div>
    <div
      class={["meter", { working }]}
      role="progressbar"
      aria-label={working ? (status.state === "warming" ? "Warming up" : "Converting") : "Pages done"}
      aria-valuemin={0}
      aria-valuemax={count.total}
      aria-valuenow={count.done}
      title={note ?? `${count.done} of ${count.total} pages done`}
    >
      <i style:width="{doneShare(count) * 100}%"></i>
    </div>
    {#if note}<p class="note">{note}</p>{/if}
  </section>

  <div class="desk">
    <div class="pair" style:--aspect={aspect}>
      <div class="pane">
        <div class="side">
          <strong>Original PDF</strong>
          <button class="icon-button" aria-label="Zoom out" onclick={() => pdf?.zoomBy(-0.25)}>−</button>
          {pdf?.zoomPercent() ?? 100}%
          <button class="icon-button" aria-label="Zoom in" onclick={() => pdf?.zoomBy(0.25)}>+</button>
        </div>
        <div class="canvas">
          <div class="sheet pdf">
            <PdfPane
              url={fileUrl(docId)}
              nearby={(n)=>app.nearby(docId,n)}
              {onpage}
              onload={(a) => {aspect = a;pdfReady=true;resumeValidation?.()}}
              onerror={(m) => ui.fail(m)}
              onpoint={pointAt}
              bind:this={pdf}
            />
          </div>
        </div>
      </div>
      <div class="pane">
        <div class="side">
          <strong>Markdown</strong>
          {#if !editing}
            Preview
            <button class="btn soft" disabled={shown?.state !== "done"} onclick={() => startEdit(0)}>Edit</button>
          {:else}
            <button class="btn soft" onclick={finishEdit}>Done editing</button>
            <button class="btn" onclick={cancelEdit}>Cancel editing</button>
          {/if}
        </div>
        <div class="sheet md">
          {#if needsConnect && !shown}
            <div class="connect">
              <Connect {app} />
              {#if savedElsewhere}
                <button
                  class="saved-model"
                  disabled={switching || app.converting}
                  title={app.converting ? "Finish or stop the active run to switch models" : `Switch to ${app.engineLabel(savedElsewhere.engine)}`}
                  onclick={() => pickEngine(savedElsewhere.engine)}
                >
                  Saved with {app.engineLabel(savedElsewhere.engine)} ({savedElsewhere.done}/{total})
                </button>
              {/if}
            </div>
          {:else if editing && editing.page === current}
            <textarea class="editor" aria-label="Markdown of page {current}" spellcheck="false" bind:this={editor} bind:value={editing.text} onkeydown={editKey}></textarea>
          {:else}
            <Markdown
              text={shown?.md ?? ""}
              figBase={shown?.state === "done" ? shown.figBase : null}
              boxes={shown?.state === "done" ? shown.boxes : EMPTY_BOXES}
              page={current}
              streaming={shown?.state === "running"}
              {at}
              onbox={(b) => pdf?.outline(b)}
              onedit={startEdit}
              bind:this={md}
            />
            {#if waitingLabel}
              <div class="waiting" role="status" aria-live="polite">
                <span class="pulse" aria-hidden="true"></span>
                <span>{waitingLabel}</span>
              </div>
            {:else if !loading && (!shown || shown.state === "failed")}
              <div class="convert">
                <button class="btn soft" onclick={() => run([current])}><Icon name="play" /><span>{shown?.state === "failed" ? "Try again" : "Convert this page"}</span></button>
                {#if savedElsewhere && !shown}
                  <button
                    class="saved-model"
                    disabled={switching || app.converting}
                    title={app.converting ? "Finish or stop the active run to switch models" : `Switch to ${app.engineLabel(savedElsewhere.engine)}`}
                    onclick={() => pickEngine(savedElsewhere.engine)}
                  >
                    Saved with {app.engineLabel(savedElsewhere.engine)} ({savedElsewhere.done}/{total})
                  </button>
                {/if}
              </div>
            {/if}
          {/if}
        </div>
      </div>
    </div>
  </div>

  <section class="page" aria-label="This page">
    <div class="label">
      <span>Page {current}</span>
      {#if pageModel}<span class="model-tag" title="Converted with {pageModel}">{pageModel}</span>{/if}
      {#if shown?.state === "failed"}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <span class="icon failed tip-wrap" role="img" tabindex="0" aria-label="Page failed: {shown.error ?? ''}" data-tip={shown.error ?? "Failed"}><Icon name="circle-alert" size={14} /></span>
      {:else if shown?.state === "done" && shown.truncated}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <span class="icon warn tip-wrap" role="img" tabindex="0" aria-label="Cut short" data-tip="The page ran past the model's limit, so its end is missing. Read it again to try once more."
          ><Icon name="triangle-alert" size={14} /></span
        >
      {/if}
      {#if shown?.state === "done" && shown.ms !== null}<span class="time" title={shown.tokens ? `${shown.tokens.toLocaleString()} tokens` : "Page time"}>{pageTime(shown.ms)}</span>{/if}
    </div>
    {#if !needsConnect || shown?.state==="done"}
      {#if shown?.state === "done"}
        {#if !editing}
          {#if shown.edited}<button class="row" onclick={() => app.revertPage(docId, current)}><Icon name="undo" />Back to the OCR</button>{/if}
          {#if canReadAgain}<button class="row" onclick={readAgain}><Icon name="rotate-cw" />Read again</button>{/if}
          <button class="row" onclick={copyPage}><Icon name="copy" />Copy this page</button>
        {/if}
      {/if}
      {#if anyDone && !editing}<button class="row" onclick={copyAll}><Icon name="files" />{choice.part ? `Copy ${spanLabel(...choice.part).toLowerCase()}` : "Copy all markdown"}</button>{/if}
    {/if}
    <button class="row save tip-end" data-tip={saveTip} disabled={!canSave} onclick={save}><Icon name="save" />{saveLabel}</button>
  </section>

</main>

<style>
  .stage { display:flex; flex-direction:column; min-width:0; min-height:0; }
  .lead, .choices, .page, .side { display:flex; align-items:center; gap:10px; }
  .lead, .page { flex-wrap:wrap; padding:10px 20px; gap:4px 12px; }
  .lead { position:relative; border-bottom:1px solid var(--border); min-height:62px; }
  .filename { flex:1 1 130px; white-space:nowrap; text-overflow:ellipsis; overflow:hidden; font-size:14px; }
  .choices { flex-wrap:wrap; min-width:0; }
  .choices :global(.dropdown:last-child .menu) { left:auto; right:0; }
  .export { background:var(--accent-soft); padding:0 16px; height:34px; }
  .page { border-top:1px solid var(--border); gap:4px; }
  .page [data-tip]::after { top:auto; bottom:calc(100% + 6px); }
  .page .label { margin-right:auto; }
  .desk { flex:1; min-height:0; }
  .pair { display:grid; height:100%; grid-template-columns:repeat(2,minmax(0,1fr)); }
  .pane { display:flex; flex-direction:column; min-height:0; }
  .pane:first-child { background:var(--desk); border-right:1px solid var(--border); }
  .side { flex:none; height:52px; padding:0 20px; color:var(--fg-muted); border-bottom:1px solid var(--border); font-variant-numeric:tabular-nums; }
  .side strong { margin-right:auto; color:var(--fg); font-size:14px; }
  .canvas { flex:1; min-height:0; container-type:size; margin:18px; }
  .sheet { position:relative; overflow:hidden; }
  .pdf { width:min(100cqw,100cqh * var(--aspect)); aspect-ratio:var(--aspect); margin:auto; background:var(--paper); box-shadow:var(--shadow-sheet); }
  .md { flex:1; overflow:auto; }
  .waiting {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    color: var(--fg-muted);
    font-size: 13px;
    font-weight: 500;
    pointer-events: none;
  }
  :global(.markdown:not(:empty)) + .waiting {
    display: none;
  }
  .waiting .pulse {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent);
    animation: pulse 1.4s ease-in-out infinite;
  }
  @keyframes pulse {
    0%, 100% {
      opacity: 0.28;
      transform: scale(0.85);
    }
    50% {
      opacity: 0.9;
      transform: scale(1);
    }
  }
  .sheet.md {
    background: var(--bg);
  }
  .connect {
    width: min(22rem, 100%);
    margin: 12vh auto 0;
    padding: 0 1.5rem;
  }
  /* A page with nothing yet: one way to get it, in the middle of the markdown sheet. */
  .convert {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    pointer-events: none;
  }
  .convert .btn,
  .convert .saved-model {
    pointer-events: auto;
  }
  .saved-model {
    border: 0;
    padding: 4px 10px;
    border-radius: 999px;
    background: var(--bg-alt);
    color: var(--fg-muted);
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
    transition: background 0.12s, color 0.12s;
  }
  .saved-model:hover:not(:disabled) {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .saved-model:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .editor {
    display: block;
    width: 100%;
    height: 100%;
    padding: 26px 30px 40px;
    border: 0;
    background: var(--bg);
    color: var(--fg);
    font: 13px/1.6 ui-monospace, "SF Mono", Menlo, monospace;
    resize: none;
    outline: none;
    scrollbar-width: thin;
  }
  .pager {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: center;
    gap: 4px;
    height: 36px;
  }
  /* Page n of N: a quiet button that becomes a field for a page number. */
  .count {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    min-width: 96px;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: 7px;
    background: none;
    color: var(--fg-muted);
    font-weight: 500;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    cursor: pointer;
  }
  button.count:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--fg);
  }
  button.count:active:not(:disabled) {
    background: var(--bg-active);
  }
  button.count:disabled {
    cursor: default;
  }
  .count.going {
    color: var(--fg);
    cursor: text;
  }
  .goto {
    width: 52px;
    height: 26px;
    padding: 0 6px;
    border: 0;
    border-radius: 6px;
    background: var(--bg);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    text-align: center;
    outline: none;
    box-shadow: 0 0 0 2px var(--accent);
  }
  .going[aria-invalid="true"] .goto {
    box-shadow: 0 0 0 2px var(--danger);
  }

  .status {
    display: flex;
    align-items: center;
    height: var(--row-h);
  }
  .unreachable {
    position: relative;
    display: flex;
    color: var(--danger);
  }
  .warming {
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .runs { display:flex; align-items:center; gap:6px; }
  .runs .row.run { order:1; background:var(--accent); color:var(--on-accent); padding:0 16px; height:34px; font-weight:600; }
  .runs .row.run:hover:not(:disabled) { background:var(--accent-strong); }
  .runs .row.run :global(svg) { color:inherit; }
  .range {
    width: 64px;
    height: 26px;
    margin-right: 4px;
    padding: 0 8px;
    border: 0;
    border-radius: 6px;
    background: var(--bg-alt);
    font-variant-numeric: tabular-nums;
    text-align: center;
    outline: none;
  }
  .range:hover {
    background: var(--bg-active);
  }
  .range:focus {
    box-shadow: 0 0 0 2px var(--accent);
  }
  .range[aria-invalid="true"] {
    box-shadow: 0 0 0 2px var(--danger);
  }
  /* Pages done, as a rounded bar in a soft plum; while working, a brighter
     sliver sweeps along it too. */
  .meter {
    position:absolute;
    inset:auto 0 0;
    height:3px;
    overflow: hidden;
    border-radius: 3px;
    background: color-mix(in srgb, var(--fg) 8%, transparent);
  }
  .meter i {
    display: block;
    height: 100%;
    border-radius: 3px;
    background: color-mix(in srgb, var(--accent) 55%, var(--bg));
    transition: width 0.3s;
  }
  .note {
    margin:0 0 0 auto;
    color: var(--fg-muted);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }
  .meter.working::after {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: 0;
    width: 26%;
    background: linear-gradient(90deg, transparent, color-mix(in srgb, var(--accent) 55%, transparent), transparent);
    animation: sweep 2s ease-in-out infinite;
  }
  @keyframes sweep {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(400%);
    }
  }
  .label {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 28px;
    color: var(--fg-muted);
    font-size: 12px;
    font-weight: 600;
  }
  .label .time {
    margin-left: auto;
    font-size: 13px;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .model-tag {
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--bg-alt);
    color: var(--fg-muted);
    font-size: 11px;
    font-weight: 550;
  }
  .icon {
    position: relative;
    display: flex;
  }
  .warn {
    color: var(--warn);
  }
  .row {
    position:relative;
    display:flex;
    align-items:center;
    gap:6px;
    max-width:100%;
    overflow-wrap:anywhere;
    min-height:var(--row-h);
    padding: 0 var(--row-inset);
    border: 0;
    border-radius: 8px;
    background: none;
    color: var(--fg);
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition: background 0.12s;
  }
  .row :global(svg) {
    color: var(--fg-muted);
  }
  .row:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  .row:active:not(:disabled) {
    background: var(--bg-active);
  }
  .row:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .row.save,
  .row.save :global(svg) {
    color: var(--accent);
  }
  .row.save {
    font-weight: 600;
  }
  @media(max-width:700px) {
    .stage { overflow:auto; }
    .lead,.page { padding:8px 12px; flex:none; }
    .desk { flex:none; }
    .choices { position:relative; flex-basis:100%; justify-content:space-between; }
    .choices :global(.dropdown:last-child) { position:static; }
    .pair { display:block; }
    .canvas { flex:none; container-type:normal; }
    .pdf { width:100%; }
    .md { flex:none; height:70vh; }
    .side { padding:0 12px; }
  }
  @media (prefers-reduced-motion: reduce) {
    .meter.working::after {
      width: 40%;
      animation: none;
    }
    .waiting .pulse {
      opacity: 0.65;
      animation: none;
    }
  }
</style>

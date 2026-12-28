<script lang="ts">
  import Templates from "./Templates.svelte";
  let template = $state<string>();
  import { tick, onDestroy } from "svelte";
  import { diffWordsWithSpace } from "diff";
  import type { PDFDocumentProxy } from "pdfjs-dist";
  import { errorMessage, type Engine, type OcrPage } from "../api";
  import {
    better,
    embeddedProse,
    continuations,
    align,
    joinedLines,
    chapters,
    issues,
    joins,
    outline,
    search,
    source,
    type Chapter,
    type Region,
  } from "../review";
  import { estimate, usd } from "../cost";
  import type { OcrApp } from "../state/ocr.svelte";

  let {
    app,
    id,
    current,
    findings,
    selection,
    pdf,
    turn,
  }: {
    app: OcrApp;
    id: string;
    current: number;
    findings: Map<number, string[]>;
    selection: number[];
    pdf: () => PDFDocumentProxy;
    turn: (n: number) => void;
  } = $props();

  const tabs = ["Find", "Check", "Compare", "Region", "Convert", "PDF text", "History", "Export"] as const;
  type Tab = (typeof tabs)[number];
  let tab = $state<Tab>("Find");
  let dialog: HTMLDialogElement;
  let field = $state<HTMLInputElement>()!;
  let canvas = $state<HTMLCanvasElement>()!;
  let query = $state("");
  let message = $state("");
  let error = $state("");
  let working = $state(false);
  let cancelled = false;
  let rows = $state.raw<OcrPage[]>([]);
  let page = $state(1);
  let base = $state<Engine>("lightOn");
  let model = $state<Engine>("chandra");
  let choices = $state<Record<number, Engine>>({});
  let result = $state.raw<OcrPage | null>(null);
  let flags = $state.raw<{ page: number; reasons: string[] }[]>([]);
  let plan = $state.raw<number[]>([]);
  let breaks = $state<Chapter[]>([]);
  let pairs = $state<ReturnType<typeof joins>>([]);
  let split = $state(true);
  let box = $state<Region | undefined>();
  let origin: number[] | undefined;
  const total = $derived(app.doc(id)?.pages ?? 0);
  const title = $derived(app.doc(id)?.name.replace(/\.pdf$/i, "") ?? "Notes");
  const original = $derived(rows.find((p) => p.page === page));
  const matches = $derived(search(rows, query));
  const connected = $derived(app.engines.filter((e) => e.connected));
  let preset = $state("quality");
  let native = $state.raw<{ page: number; text: string }[]>([]);
  let versions = $state.raw<{ md: string; origin: string; at: number }[]>([]);
  let cleanup = $state(false);
  let sourceLinks = $state(false);
  let prose = $state<ReturnType<typeof continuations>>([]);
  let reviewOnly = $state(false);
  let retry = $state<Engine>("chandra");
  const flagged = $derived(new Set(flags.map((f) => f.page)));
  const retryable = $derived(rows.filter((p) => flagged.has(p.page) && !p.edited && (choices[p.page] ?? base) !== retry));
  const economy = $derived(
    connected
      .filter((e) => estimate(e.id, plan.length, null).hasStartup)
      .sort((a, b) => estimate(a.id, plan.length, null).session - estimate(b.id, plan.length, null).session)[0]?.id,
  );
  const selectedModel = $derived<Engine | undefined>(preset === "quality" ? "chandra" : preset === "fast" ? "surya" : economy);
  const grid = $derived.by(() => {
    const done = new Set(rows.map((p) => p.page));
    return Array.from({ length: total }, (_, i) => ({
      n: i + 1,
      state: flagged.has(i + 1) ? "Review" : done.has(i + 1) ? "Checked" : "Unread",
    }));
  });
  const currentModel = $derived(choices[page] ?? base);
  const label = (e: Engine) => app.engines.find((m) => m.id === e)?.label ?? e;
  const changes = $derived(result && tab === "Compare" ? diffWordsWithSpace(original?.md ?? "", result.md, { timeout: 250 }) : null);

  export function visible() {
    return dialog.open;
  }
  onDestroy(() => {
    cancelled = true;
  });
  let searchRequest = 0;
  function release() {
    searchRequest++;
    rows = [];
    result = null;
    flags = [];
    plan = [];
    pairs = [];
    breaks = [];
    native = [];
    versions = [];
    prose = [];
    tab = "Find";
    origin = undefined;
  }
  function close() {
    cancelled = true;
    dialog.close();
    if (!working) release();
  }
  function jump(n: number) {
    close();
    turn(n);
  }
  async function perform(fn: () => Promise<void>) {
    if (working) return;
    working = true;
    error = "";
    message = "";
    cancelled = false;
    try {
      await fn();
    } catch (e) {
      error = errorMessage(e);
      message = "";
    } finally {
      working = false;
      if (!dialog.open) release();
    }
  }
  export function open(name: Tab = "Find") {
    if (working) return;
    page = current;
    base = app.engine?.id ?? "lightOn";
    rows = [];
    choices = {};
    query = "";
    dialog.showModal();
    void activate(name);
  }
  async function activate(name: Tab) {
    if (working) return;
    const request = ++searchRequest;
    if (name === "Find") {
      tab = name;
      rows = [];
      error = message = "";
      await tick();
      if (request !== searchRequest || !dialog.open) return;
      field.focus();
      try {
        const loaded = await app.reader.pages(id);
        if (request === searchRequest) rows = loaded;
      } catch (e) {
        if (request === searchRequest) error = errorMessage(e);
      }
      return;
    }
    await perform(async () => {
      tab = name;
      result = null;
      box = undefined;
      flags = [];
      plan = [];
      breaks = [];
      pairs = [];
      if (name === "Region") await tick();
      if (name === "Compare" || name === "Region") {
        const [pins, p] = await Promise.all([app.reader.choices(id), app.reader.page(id, page)]);
        choices = pins;
        rows = p ? [p] : [];
        model =
          name === "Region"
            ? currentModel
            : (connected.find((e) => e.id === "chandra" && e.id !== currentModel)?.id ??
              connected.find((e) => e.id !== currentModel)?.id ??
              base);
        if (name === "Region") {
          const sheet = await pdf().getPage(page);
          const viewport = sheet.getViewport({ scale: 1100 / sheet.getViewport({ scale: 1 }).width });
          canvas.width = viewport.width;
          canvas.height = viewport.height;
          await sheet.render({ canvas, viewport, annotationMode: 0 }).promise;
        }
        return;
      }
      if (name === "History") {
        versions = (await app.reader.history(id, page)).reverse();
        return;
      }
      if (name === "Convert" || name === "PDF text") {
        const done = app.pagesOf(id);
        plan = selection.filter((n) => done.get(n)?.state !== "done");
        native = [];
        if (!plan.length) {
          message = "All selected pages are converted.";
          return;
        }
        if (name === "Convert") {
          preset = "quality";
          return;
        }
        const local: typeof native = [];
        for (let i = 0; i < plan.length; i += 4) {
          if (cancelled) return;
          const batch = plan.slice(i, i + 4);
          message = `Checking PDF text · ${i + batch.length} of ${plan.length}`;
          const refs = await Promise.all(batch.map((n) => source(pdf(), n)));
          refs.forEach((ref, index) => {
            const text = embeddedProse(ref);
            if (text) local.push({ page: batch[index], text });
          });
        }
        if (cancelled) return;
        native = local;
        message = native.length ? "" : "No suitable prose found. Use Run to read these pages.";
        return;
      }
      rows = await app.reader.pages(id);
      if (name === "Check") {
        choices = await app.reader.choices(id);
        reviewOnly = false;
        retry = connected.some((e) => e.id === "chandra") ? "chandra" : (connected[0]?.id ?? base);
        const found: typeof flags = [];
        let empty = 0;
        for (const row of rows) {
          if (cancelled) return;
          message = `Checking page ${row.page} of ${total}`;
          const ref = await source(pdf(), row.page);
          if (!ref.text.trim()) empty++;
          const reasons = issues(row, ref);
          findings.set(row.page, reasons);
          if (reasons.length) found.push({ page: row.page, reasons });
        }
        flags = found;
        message = `${found.length} flagged · ${rows.length} checked · ${total - rows.length} unconverted · ${empty} without PDF text`;
      }
      if (name === "Export") {
        template = undefined;
        cleanup = false;
        sourceLinks = false;
        prose = continuations(rows);
        breaks = chapters(await outline(pdf()), rows, title);
        const candidates = joins(rows);
        for (const pair of candidates) {
          if (cancelled) return;
          const a = await source(pdf(), pair.page);
          const b = await source(pdf(), pair.page + 1);
          align(pair, a.indents, b.indents);
        }
        pairs = candidates;
        split = breaks.length > 1;
      }
    });
  }
  async function secondPass() {
    await perform(async () => {
      const todo = retryable;
      let tried = 0,
        accepted = 0;
      for (const row of todo) {
        if (cancelled) break;
        const ref = await source(pdf(), row.page);
        if (cancelled) break;
        message = `Rechecking ${++tried} of ${todo.length}`;
        const other = await app.reader.alternative(id, row.page, retry);
        if (cancelled) break;
        const reasons = issues(other, ref);
        if (!better(other, reasons, issues(row, ref))) continue;
        const current = await app.reader.page(id, row.page);
        if (cancelled || current?.edited || current?.md !== row.md) continue;
        await app.accept(id, row.page, retry, base);
        accepted++;
        choices[row.page] = retry;
        rows = rows.map((p) => (p.page === row.page ? other : p));
        findings.set(row.page, reasons);
        flags = flags.flatMap((f) => (f.page !== row.page ? [f] : reasons.length ? [{ page: f.page, reasons }] : []));
      }
      message = `${cancelled ? "Stopped" : "Finished"} · ${accepted} replaced from ${tried} checked · ${flags.length} flagged`;
    });
  }
  async function extract() {
    await perform(async () => {
      const targets = native;
      let count = 0;
      for (const item of targets) {
        if (cancelled) break;
        await app.extract(id, item.page, item.text);
        count++;
      }
      native = native.slice(count);
      plan = plan.filter((n) => app.pagesOf(id).get(n)?.state !== "done");
      message = `Saved PDF text for ${count} ${count === 1 ? "page" : "pages"} · ${plan.length} unread`;
    });
  }
  async function convert() {
    const engine = selectedModel;
    if (!engine || !connected.some((e) => e.id === engine)) return;
    await perform(async () => {
      const pages = plan.filter(n => app.pagesOf(id).get(n)?.state !== "done");
      if (!pages.length) return close();
      const at = pages.indexOf(current);
      if (at > 0) pages.unshift(...pages.splice(at, 1));
      if (await app.run(id, pages, false, engine)) close();
      else error = "Could not start conversion. Check the model connection and current jobs.";
    });
  }
  function read() {
    void perform(async () => {
      message = "Reading…";
      result = await app.reader.alternative(id, page, model, tab === "Region" ? box : undefined);
      message = result.truncated ? "Output cut short" : result.md.trim() ? "" : "No text detected.";
    });
  }
  function point(e: PointerEvent) {
    const rect = canvas.getBoundingClientRect();
    const unit = (n: number) => Math.max(0, Math.min(1000, Math.round(n * 1000)));
    return [unit((e.clientX - rect.left) / rect.width), unit((e.clientY - rect.top) / rect.height)];
  }
  function drag(e: PointerEvent) {
    if (!origin || working) return;
    const [x, y] = point(e);
    box = [Math.min(origin[0], x), Math.min(origin[1], y), Math.max(origin[0], x), Math.max(origin[1], y)];
  }
  async function save() {
    await perform(async () => {
      const sections = split ? $state.snapshot(breaks) : [{ page: 1, title }];
      const paths = [];
      if (
        !sections.length ||
        sections[0].page !== 1 ||
        sections.some((h, i) => !h.title.trim() || !Number.isInteger(h.page) || h.page > total || (i > 0 && h.page <= sections[i - 1].page))
      )
        throw Error("Start at page 1 and enter increasing page numbers and titles.");
      if ([...prose, ...pairs].some((p) => p.enabled && sections.some((h) => h.page === p.page + 1)))
        throw Error("A join crosses a chapter boundary. Adjust the chapter or uncheck the join.");
      if (pairs.some((p) => p.enabled && (!Number.isInteger(p.indent) || p.indent < 0 || p.indent > 32)))
        throw Error("Enter an indentation from 0 to 32.");
      for (const [i, h] of sections.entries()) {
        if (cancelled) return;
        const end = (sections[i + 1]?.page ?? total + 1) - 1;
        const selected = pairs.filter((p) => p.enabled && p.page >= h.page && p.page <= end);
        const name = split ? `${title} - ${String(i + 1).padStart(2, "0")} ${h.title}` : title;
        const note = await app.reader.exportNote(
          id,
          [h.page, end],
          name,
          Object.fromEntries(selected.map((p) => [p.page, { indent: p.indent, columns: p.columns }])),
          template,
          { cleanup, sourceLinks, continuations: prose.filter((p) => p.enabled && p.page >= h.page && p.page < end).map((p) => p.page) },
        );
        paths.push(note.path);
        message = paths.join("\n");
      }
    });
  }
</script>

<dialog
  bind:this={dialog}
  aria-label="Document tools"
  oncancel={(e) => {
    e.preventDefault();
    close();
  }}
>
  <header>
    {#each tabs as name}
      <button disabled={working} aria-pressed={tab === name} onclick={() => activate(name)}>{name}</button>
    {/each}
    <button class="close" onclick={close} aria-label="Close tools">×</button>
  </header>
  <section>
    {#if tab === "Find"}
      <input
        class="query"
        bind:this={field}
        bind:value={query}
        placeholder="Find in converted pages"
        aria-label="Find in converted pages"
        onkeydown={(e) => {
          if (e.key === "Enter" && matches[0]) jump(matches[0].page);
        }}
      />
      <p>{matches.length} matching pages · {rows.length} converted</p>
      {#each matches as hit}
        <button class="line" onclick={() => jump(hit.page)}>
          <b>{hit.page}</b><span>{hit.before}<mark>{hit.match}</mark>{hit.after}</span>
        </button>
      {/each}
    {:else if tab === "Check"}
      <h3>Check against the PDF</h3>
      <p>Differences may come from formatting. Scanned pages receive Markdown checks only.</p>
      {#if !working || flags.length}
        <h3>Page overview</h3>
        <p>✓ Checked · ! Review · – Unread · Option + → jumps to the next flagged page.</p>
        <label><input type="checkbox" bind:checked={reviewOnly} /> Review only</label>
        <div class="overview">
          {#each grid as cell}
            {#if !reviewOnly || cell.state === "Review"}
              <button
                class={{ flagged: cell.state === "Review" }}
                disabled={working}
                title={findings.get(cell.n)?.join(" · ") || cell.state}
                aria-label={`Page ${cell.n} · ${cell.state}`}
                onclick={() => jump(cell.n)}
              >
                {cell.n}
                {cell.state === "Review" ? "!" : cell.state === "Checked" ? "✓" : "–"}
              </button>
            {/if}
          {/each}
        </div>
        {#if flags.length && connected.length}
          <h3>Smart second pass</h3>
          <p>
            Skip edited pages and pages already read by this model. Automatically use a complete alternative only if it has fewer warnings.
            Review replacements in History.
          </p>
          <div class="bar">
            <select aria-label="Second pass model" disabled={working} bind:value={retry}>
              {#each connected as e}<option value={e.id}>{e.label}</option>{/each}
            </select>
            <button class="primary" disabled={working || !retryable.length} onclick={secondPass}>
              Retry {retryable.length} flagged {retryable.length === 1 ? "page" : "pages"}
            </button>
            <span>≈ {usd(estimate(retry, retryable.length, null).session)} on Modal before cache hits</span>
          </div>
        {/if}
      {/if}
      {#each flags as f}
        <button class="line" onclick={() => jump(f.page)}><b>{f.page}</b>{f.reasons.join(" · ")}</button>
      {/each}
    {:else if tab === "Compare" || tab === "Region"}
      <div class="bar">
        <b>Page {page}</b>
        <select aria-label="Reading model" disabled={working} bind:value={model} onchange={() => (result = null)}>
          {#each connected as e}<option value={e.id}>{e.label}</option>{/each}
        </select>
        <button
          class="primary"
          disabled={working ||
            !connected.some((e) => e.id === model) ||
            (tab === "Region" && (!box || box[2] - box[0] < 5 || box[3] - box[1] < 5))}
          onclick={read}
        >
          {tab === "Compare" ? "Read alternative" : "Read selection"}
        </button>
      </div>
      <p>
        Uncached reads use Modal. {tab === "Region"
          ? "Drag over the PDF to select a region."
          : "Your current reading stays in place until you accept a result."}
      </p>
      {#if tab === "Region"}
        <div class="columns">
          <div class="crop">
            <canvas
              bind:this={canvas}
              aria-label="Select a region"
              onpointerdown={(e) => {
                if (working) return;
                canvas.setPointerCapture(e.pointerId);
                origin = point(e);
                box = undefined;
                result = null;
              }}
              onpointermove={drag}
              onpointerup={(e) => {
                drag(e);
                origin = undefined;
              }}
              onpointercancel={() => (origin = undefined)}
            ></canvas>
            {#if box}<i
                style:left={box[0] / 10 + "%"}
                style:top={box[1] / 10 + "%"}
                style:width={(box[2] - box[0]) / 10 + "%"}
                style:height={(box[3] - box[1]) / 10 + "%"}
              ></i>{/if}
          </div>
          <div>
            {#if result}<button
                onclick={() =>
                  perform(async () => {
                    await navigator.clipboard.writeText(result!.md);
                    message = "Copied";
                  })}
              >
                Copy Markdown
              </button>
              <pre>{result.md}</pre>{/if}
          </div>
        </div>
      {:else}
        <div class="columns">
          <div>
            <b>{label(currentModel)} {original?.edited ? "· edited" : ""}</b>
            <pre>{#if changes}{#each changes as c}{#if !c.added}<span class={{ removed: c.removed }}>{c.value}</span
                    >{/if}{/each}{:else}{original?.md ?? "No reading yet"}{/if}</pre>
          </div>
          <div>
            <b>{label(model)}</b>
            <pre>{#if changes}{#each changes as c}{#if !c.removed}<span class={{ added: c.added }}>{c.value}</span>{/if}{/each}{:else}{result?.md ??
                  ""}{/if}</pre>
          </div>
        </div>
        {#if original?.edited}<p>Manual edit protected. Revert the edit to accept a different reading.</p>{/if}
        {#if result}<button
            class="primary"
            disabled={working || original?.edited || !result.md.trim()}
            onclick={() =>
              perform(async () => {
                await app.accept(id, page, model, base);
                close();
              })}
          >
            Use {label(model)}
          </button>{/if}
      {/if}
    {:else if tab === "History"}
      <h3>Page {page} · Previous versions</h3>
      <p>Restore earlier Markdown as an edit. The current text is kept in history. Figures use the current reading.</p>
      {#each versions as v}
        <details>
          <summary>{v.origin} · {new Date(v.at).toLocaleString()}</summary>
          <pre>{v.md}</pre>
          <button
            disabled={working}
            onclick={() =>
              perform(async () => {
                if (await app.editPage(id, page, v.md)) close();
                else throw Error("Could not restore this version.");
              })}
          >
            Restore Markdown
          </button>
        </details>
      {:else}{#if !working}<p>No earlier versions for this page.</p>{/if}{/each}
    {:else if tab === "Convert"}
      <h3>One model for all unread pages</h3>
      {#if plan.length}
        <select aria-label="Conversion preset" bind:value={preset} disabled={working}>
          <option value="quality">Quality · Chandra</option>
          <option value="fast">Fast · Surya</option>
          <option value="economy" disabled={!economy}>Economy · lowest estimated session cost</option>
        </select>
        {#if selectedModel}
          <p>
            {label(selectedModel)} · {plan.length}
            {plan.length === 1 ? "page" : "pages"} · ≈ {usd(estimate(selectedModel, plan.length, null).session)} on Modal including startup and idle
            time
          </p>
          <p>
            Existing readings and edits stay in place. Conversion continues in the background even if you close this tab.
          </p>
          {#if !connected.some((e) => e.id === selectedModel)}
            <p>Connect {label(selectedModel)} in the Model menu first.</p>
          {:else if !working}
            <button class="primary" onclick={convert}>Convert {plan.length} {plan.length === 1 ? "page" : "pages"}</button>
          {/if}
        {/if}
      {/if}
    {:else if tab === "PDF text"}
      {#if native.length}
        <h3>Local PDF text · {native.length} prose candidates</h3>
        <p>Skip OCR for these pages. Preview the text first. Formatting, figures and columns may be lost. Other pages remain unread.</p>
        {#each native as item}
          <details>
            <summary>Page {item.page}</summary>
            <pre>{item.text}</pre>
          </details>
        {/each}
        <button disabled={working} onclick={extract}>Use PDF text for {native.length} {native.length === 1 ? "page" : "pages"}</button>
      {/if}
    {:else}
      <fieldset disabled={working}>
        <h3>Export Markdown</h3>
        <Templates bind:template />
        <label><input type="checkbox" bind:checked={sourceLinks} /> Link each page to the local source PDF</label>
        <label><input type="checkbox" bind:checked={cleanup} /> Remove repeated headers and footers</label>
        <p>
          Cleanup looks for short first and last lines repeated on two thirds of a section of at least three pages. Source links include the
          local PDF path. These changes affect export only.
        </p>
        {#each prose as item}
          <label><input type="checkbox" bind:checked={item.enabled} /> Join paragraph on pages {item.page}–{item.page + 1}</label>
          <p>{item.preview}</p>
        {/each}
        <p>Save new notes in {app.settings?.outputDir}. Existing files are preserved.</p>
        <label><input type="checkbox" bind:checked={split} /> Split into chapters</label>
        {#if split}
          {#each breaks as h, i}
            <div class="bar">
              <input type="number" min="1" max={total} disabled={i === 0} aria-label="Start page" bind:value={h.page} /><input
                aria-label="Chapter name"
                bind:value={h.title}
              />{#if i}<button onclick={() => breaks.splice(i, 1)}>Remove</button>{/if}
            </div>
          {/each}
          <button onclick={() => breaks.push({ page: total, title: "New chapter" })}>Add chapter</button>
        {/if}
        <h3>Join split code blocks · {pairs.length} candidates</h3>
        {#each pairs as pair}
          <label><input type="checkbox" bind:checked={pair.enabled} /> Join pages {pair.page}–{pair.page + 1}</label>
          <label> Add spaces <input type="number" min="0" max="32" bind:value={pair.indent} /></label>
          {#if pair.columns}<p>Indentation from the PDF</p>{/if}
          <pre>{joinedLines(pair, 0).join("\n")}{"\n"}<span class="added">{joinedLines(pair, 1).join("\n")}</span></pre>
        {/each}
        {#if rows.length !== total}<p>Convert all pages before exporting chapters.</p>{/if}
        <button class="primary" disabled={working || rows.length !== total} onclick={save}>
          Export {split ? breaks.length + " chapters" : "one note"}
        </button>
      </fieldset>
    {/if}
    {#if message}<p role="status">{message}</p>{/if}
    {#if working && (tab === "PDF text" || tab === "Check")}<button onclick={() => (cancelled = true)}>Stop</button>{/if}
    {#if error}<p role="alert">{error}</p>{/if}
  </section>
</dialog>

<style>
  .overview {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(70px, 1fr));
    gap: 4px;
    max-height: 220px;
    overflow: auto;
    margin: 12px 0;
  }
  .overview button {
    background: var(--bg-hover);
    font-variant-numeric: tabular-nums;
  }
  .overview .flagged {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 650;
  }
  details {
    margin: 8px 0;
  }
  summary {
    cursor: pointer;
    padding: 6px 0;
  }
  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    min-width: 0;
  }
  dialog {
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: 16px;
    box-shadow: var(--shadow-menu);
    padding: 0;
    width: min(860px, 95vw);
    max-height: 88vh;
  }
  dialog::backdrop {
    background: #24192350;
  }
  header,
  .bar {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  header {
    padding: 12px 16px;
    border-bottom: 1px solid var(--border);
    background: var(--bg);
    position: sticky;
    top: 0;
    z-index: 1;
  }
  section {
    padding: 20px 24px;
  }
  input,
  button,
  select {
    font: inherit;
    border: 1px solid var(--border);
    border-radius: 7px;
    background: var(--bg);
    padding: 8px 11px;
  }
  input[type="number"] {
    width: 74px;
  }
  button {
    cursor: pointer;
    border-color: transparent;
    font-weight: 500;
  }
  button:hover {
    background: var(--bg-hover);
  }
  button[aria-pressed="true"],
  mark {
    background: var(--accent-soft);
    color: var(--accent);
  }
  button.primary {
    background: var(--accent);
    color: white;
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .close {
    margin-left: auto;
    font-size: 19px;
    padding: 2px 10px;
  }
  .query {
    width: 100%;
    font-size: 16px;
  }
  h3 {
    font-size: 15px;
    margin: 12px 0;
  }
  .line {
    display: flex;
    width: 100%;
    text-align: left;
    gap: 16px;
    overflow-wrap: anywhere;
  }
  .line b {
    color: var(--accent);
    min-width: 36px;
  }
  p {
    color: var(--fg-muted);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  p[role="alert"] {
    color: var(--danger);
  }
  .columns {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 16px;
    align-items: start;
  }
  pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    padding: 12px;
    background: var(--bg-alt);
    border-radius: 8px;
    max-height: 48vh;
    overflow: auto;
  }
  .removed {
    background: #ffdcdc;
  }
  .added {
    background: #d5efdb;
  }
  .crop {
    position: relative;
    line-height: 0;
    box-shadow: var(--shadow-sheet);
  }
  canvas {
    width: 100%;
    touch-action: none;
    cursor: crosshair;
  }
  i {
    position: absolute;
    border: 2px solid var(--accent);
    background: #86306f20;
    pointer-events: none;
  }
  .bar {
    margin: 8px 0;
  }
  .bar input:not([type="number"]) {
    flex: 1;
  }
</style>

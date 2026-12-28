<script lang="ts">
  // Every PDF, in the sidebar; those converting first, as the
  // list doubles as the queue.
  import type { OcrApp } from "../state/ocr.svelte";
  import { docDisplay, docState, docTitle } from "../view";
  import Icon from "./Icon.svelte";

  let {
    app,
    selected,
    onselect,
    onremove,
    onadd,
  }: {
    app: OcrApp;
    selected: string | null;
    onselect: (id: string) => void;
    onremove: (id: string) => void;
    onadd: () => void;
  } = $props();

  let list = $state<HTMLUListElement | null>(null);
  const TIPS = { running: "Converting", done: "Done", partial: "Part done", none: "Not started" } as const;
  /** Converting first, each group in the list's own order (newest first). */
  const docs = $derived([...app.docs.filter((d) => d.running), ...app.docs.filter((d) => !d.running)]);

  function key(e: KeyboardEvent) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const rows = [...(list?.querySelectorAll<HTMLElement>(".doc") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (at < 0) return;
    e.preventDefault();
    rows[(at + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length].focus();
  }
</script>

<section class="documents" aria-label="Documents">
  <div class="label">
    Documents
  </div>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <ul bind:this={list} onkeydown={key}>
    {#each docs as doc (doc.id)}
      {const state = $derived(docState(doc))}
      {const failed = $derived(doc.failed)}
      {const info = $derived(docDisplay(doc, app.settings?.engine))}
      {const model = $derived(app.engineLabel(info.engine))}
      {const countTip = $derived(doc.job
        ? "Pages done of those converting"
        : doc.conversions?.length
          ? `Saved with ${doc.conversions.map((c) => `${app.engineLabel(c.engine)} (${c.done}/${doc.pages})`).join(", ")}`
          : "Pages done")}
      <li class={{ selected: doc.id === selected }}>
        <button class="doc" title={doc.name} aria-current={doc.id === selected ? "true" : undefined}
          onpointerdown={(e) => { if (e.button === 0 && e.pointerType === "mouse") app.prepareOpen(doc.id); }}
          onclick={() => onselect(doc.id)}
        >
          <span class="st {state}" role="img" aria-label={TIPS[state]} title={TIPS[state]}>
            {#if state === "running"}<span class="spinner"></span>
            {:else if state === "done"}<span class="dot"></span>
            {:else if state === "partial"}<Icon name="circle-half" />
            {:else}<Icon name="circle" />{/if}
          </span>
          <span class="name">{docTitle(doc.name)}</span>
          <span class="count" title={countTip}>
            {#if failed}<span class="failed" role="img" aria-label="{failed} failed" title={failed === 1 ? "1 page failed" : `${failed} pages failed`}><Icon name="circle-alert" size={13} />{failed}</span>{/if}
            <span>{info.done}/{info.total}</span>
            {#if model}<span class="model">{model}</span>{/if}
          </span>
        </button>
        <span class="actions">
          {#if doc.running}
            <button class="icon-button stop tip-end" aria-label="Stop {doc.name}" data-tip="Stop" onclick={() => app.stop(doc.id)}><Icon name="stop" /></button>
          {/if}
          <button class="icon-button delete tip-end" aria-label="Delete {doc.name}" data-tip="Delete" onclick={() => onremove(doc.id)}><Icon name="trash" /></button>
        </span>
      </li>
    {/each}
  </ul>
  <button class="btn soft add" onclick={onadd}><Icon name="plus" />Add PDF</button>
</section>

<style>
  .label {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 28px;
    color: var(--fg-muted);
    font-size: 12px;
    font-weight: 600;
  }
  .documents { margin-top:22px; padding:16px 8px 0; border-top:1px solid var(--border); }
  .add { margin:10px -8px 0; width:calc(100% + 16px); justify-content:center; background:var(--accent-soft); height:36px; }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    position: relative;
    margin: 0 calc(-1 * var(--row-inset));
    border-radius: 8px;
  }
  li:hover {
    background: var(--bg-hover);
  }
  li.selected {
    background: var(--accent-soft); color:var(--accent);
  }
  .doc {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 16px;
    align-items: center;
    gap: 3px;
    width: 100%;
    min-height:60px; padding-block:9px;
    padding-inline: 12px;
    border: 0;
    border-radius: 8px;
    background: none;
    text-align: left;
    cursor: pointer;
  }
  .doc:focus-visible {
    outline-offset: -2px;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .selected .name {
    font-weight: 600;
  }
  .st {
    grid-area:2 / 2;
    display: flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 16px;
    color: var(--fg-muted);
  }
  .dot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--ok);
  }
  .count {
    grid-area:2 / 1; font-size:12px;
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .model {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    opacity: 0.85;
  }
  .model::before {
    content: "· ";
  }

  .failed {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    font-weight: 600;
  }
  /* Delete (and Stop) show over the count while the row is under the pointer. */
  .actions {
    position: absolute;
    bottom: 0;
    right: 0;
    display: flex;
    opacity: 0;
  }
  li:hover .actions,
  .actions:focus-within {
    opacity: 1;
  }
  li:hover .st,
  li:has(.actions :focus-visible) .st {
    visibility: hidden;
  }
  .icon-button.delete:hover:not(:disabled) {
    color: var(--danger);
  }
  @media(max-width:960px) {
    .documents { order:3; width:100%; min-width:0; display:flex; align-items:center; margin:0; padding:3px 0 0; gap:6px; }
    .label { display:none; }
    ul { display:flex; overflow:auto; flex:1; }
    li { margin:0; flex:0 0 158px; }
    .doc { min-height:48px; padding:4px 8px; }
    .add { margin:0; width:auto; }
  }
</style>

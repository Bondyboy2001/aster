<script lang="ts" generics="T extends string">
  // A choice as a text button with a small chevron, opening a menu with a
  // tick on the chosen item (never segmented pills). Opens with the chosen
  // item focused; arrows move, Escape closes. An item can keep the menu open
  // (Range, whose field sits beside it). A row of the inspector: the icon,
  // then what it reads.
  import { tick, type Snippet } from "svelte";
  import Icon, { type IconName } from "./Icon.svelte";

  let {
    name,
    label,
    icon,
    tip,
    searchLabel,
    items,
    value,
    onpick,
    keepOpen = () => false,
    after,
    open = $bindable(false),
  }: {
    /** The button's and the menu's accessible name. */
    name: string;
    /** What the button reads. */
    label: string;
    icon: IconName;
    tip?: string;
    searchLabel?: string;
    items: readonly { id: T; label: string; muted?: boolean; tip?: string }[];
    /** `""` while nothing is chosen yet: no item carries the tick. */
    value: T | "";
    onpick: (id: T) => void;
    keepOpen?: (id: T) => boolean;
    /** Drawn after an item, inside its row. */
    after?: Snippet<[T]>;
    open?: boolean;
  } = $props();

  let wrap = $state<HTMLDivElement | null>(null);
  let menu = $state<HTMLDivElement | null>(null);
  let button = $state<HTMLButtonElement | null>(null);

  let search = $state<HTMLInputElement | null>(null);
  let query = $state("");
  const needle = $derived(query.trim().toLowerCase());
  const matches = $derived(needle ? items.filter((item) => item.label.toLowerCase().includes(needle)) : items);

  function toggle() {
    query = "";
    open = !open;
    if (open) void tick().then(() => {
      if (search) search.focus();
      else menu?.querySelector<HTMLButtonElement>("[aria-checked=true]")?.focus();
    });
  }

  function pick(id: T) {
    onpick(id);
    if (keepOpen(id)) return;
    open = false;
    button?.focus();
  }

  function key(e: KeyboardEvent) {
    const items = [...(menu?.querySelectorAll<HTMLButtonElement>("[role=menuitemradio]") ?? [])];
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "Escape") {
      open = false;
      button?.focus();
    } else if (search && e.target === search) {
      if (e.isComposing) return;
      if (e.key === "ArrowDown") items[0]?.focus();
      else if (e.key === "ArrowUp") items.at(-1)?.focus();
      else if (e.key === "Enter") items[0]?.click();
      else return;
    } else if (search && at === 0 && e.key === "ArrowUp") search.focus();
    else if (at >= 0 && e.key === "ArrowDown") items[(at + 1) % items.length]?.focus();
    else if (at >= 0 && e.key === "ArrowUp") items[(at - 1 + items.length) % items.length]?.focus();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<svelte:window onpointerdown={(e) => open && !wrap?.contains(e.target as Node) && (open = false)} />

<div class="dropdown" bind:this={wrap}>
  <button class="btn quiet" aria-label={name} title={tip} aria-haspopup="menu" aria-expanded={open} bind:this={button} onclick={toggle}>
    <span class="icon"><Icon name={icon} /></span>
    <span class="label">{label}</span><span class="chev"><Icon name="chevron-down" size={14} /></span>
  </button>
  {#if open}
    <div class="menu">
      {#if searchLabel}
        <input type="search" aria-label={searchLabel} placeholder={searchLabel} bind:this={search} bind:value={query} onkeydown={key} />
      {/if}
      <!-- svelte-ignore a11y_interactive_supports_focus -->
      <div class={{ results: searchLabel }} role="menu" aria-label={name} bind:this={menu} onkeydown={key}>
        {#each matches as item (item.id)}
          <div class="mrow">
            <button role="menuitemradio" class={{ muted: item.muted }} title={item.tip} aria-checked={value === item.id} onclick={() => pick(item.id)}>
              <span class="tick"><Icon name="check" size={15} /></span>{item.label}
            </button>
            {@render after?.(item.id)}
          </div>
        {/each}
      </div>
      {#if searchLabel && !matches.length}
        <div class="empty" role="status">No models found</div>
      {/if}
    </div>
  {/if}
</div>

<style>
  /* A choice: plain text and a chevron, no tray. */
  /* A row of the inspector: its icon lines up with the rows' icons above
     and below. */
  .btn.quiet {
    height: var(--row-h);
    margin-left: calc(-1 * var(--row-inset));
    padding: 0 var(--row-inset);
    gap: var(--row-gap);
  }
  .btn.quiet:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  .btn.quiet:active:not(:disabled),
  .btn.quiet[aria-expanded="true"] {
    background: var(--bg-active);
  }
  .btn .chev {
    display: flex;
    color: var(--fg-muted);
    transition: transform 0.15s;
  }
  .btn[aria-expanded="true"] .chev {
    transform: rotate(180deg);
  }

  /* A menu: a raised card; a tick marks the chosen item. */
  .menu {
    position: absolute;
    top: calc(100% + 6px);
    left: 0;
    z-index: 30;
    min-width: 196px;
    padding: 5px;
    border-radius: 10px;
    background: var(--bg);
    box-shadow: var(--shadow-menu);
  }
  input {
    box-sizing: border-box;
    width: calc(100% - 8px);
    margin: 4px 4px 8px;
    padding: 6px 9px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  .results {
    max-height: min(330px, 40vh);
    overflow-y: auto;
    overscroll-behavior: contain;
  }
  .empty {
    padding: 8px 12px;
    color: var(--fg-muted);
  }
  .menu .mrow {
    display: flex;
    align-items: center;
    gap: 6px;
    border-radius: 7px;
  }
  .menu [role="menuitemradio"] {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 10px 0 6px;
    border: 0;
    border-radius: 7px;
    background: none;
    text-align: left;
    white-space: nowrap;
    cursor: pointer;
  }
  .menu [role="menuitemradio"]:hover,
  .menu [role="menuitemradio"]:focus-visible {
    outline: none;
    background: var(--bg-hover);
  }
  .menu [role="menuitemradio"] .tick {
    display: flex;
    visibility: hidden;
    color: var(--accent);
  }
  .menu [role="menuitemradio"].muted {
    color: var(--fg-muted);
  }
  .menu [role="menuitemradio"][aria-checked="true"] {
    font-weight: 600;
  }
  .menu [role="menuitemradio"][aria-checked="true"] .tick {
    visibility: visible;
  }

  .dropdown {
    position: relative;
    flex-shrink: 0;
  }
  .label {
    font-variant-numeric: tabular-nums;
  }
  .icon {
    display: flex;
    color: var(--fg-muted);
  }
  .chev {
    margin-left: -6px;
  }
</style>

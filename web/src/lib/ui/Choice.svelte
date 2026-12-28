<script lang="ts">
  // The app's own question dialog (never `window.confirm`).
  import type { Ui } from "../state/ui.svelte";

  let { ui }: { ui: Ui } = $props();
  const q = $derived(ui.question);
  let dialog = $state<HTMLDivElement | null>(null);
  let okButton = $state<HTMLButtonElement | null>(null);

  $effect(() => {
    if (!q || !okButton) return;
    const prev = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    okButton.focus();
    return () => {
      if (prev?.isConnected) prev.focus();
    };
  });

  function key(e: KeyboardEvent) {
    if (!q) return;
    if (e.key === "Escape") {
      e.preventDefault();
      q.answer(null);
      return;
    }
    if (e.key !== "Tab" || !dialog) return;
    const buttons = [...dialog.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    if (!buttons.length) return;
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = e.shiftKey ? (at <= 0 ? buttons.length - 1 : at - 1) : (at + 1) % buttons.length;
    e.preventDefault();
    buttons[next].focus();
  }
</script>

<svelte:window onkeydown={key} />

{#if q}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="backdrop" onclick={(e) => e.target === e.currentTarget && q.answer(null)}>
    <div class="dialog" role="alertdialog" aria-modal="true" aria-labelledby="choice-title" bind:this={dialog}>
      <h2 id="choice-title">{q.title}</h2>
      <div class="actions">
        <button class="text-button" onclick={() => q.answer(null)}>Cancel</button>
        {#if q.alt}<button class="text-button" onclick={() => q.answer("alt")}>{q.alt}</button>{/if}
        <button class={["text-button", { primary: !q.danger, danger: q.danger }]} bind:this={okButton} onclick={() => q.answer("ok")}>{q.ok}</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 80;
    display: grid;
    place-items: start center;
    padding-top: 22vh;
    background: color-mix(in srgb, #000 22%, transparent);
  }
  .dialog {
    /* As wide as its buttons need, within the window. */
    width: fit-content;
    min-width: min(26rem, calc(100vw - 32px));
    max-width: min(34rem, calc(100vw - 32px));
    padding: 18px 18px 14px;
    border-radius: 12px;
    background: var(--bg);
    box-shadow:
      0 0 0 1px var(--border),
      0 20px 50px var(--shadow);
  }
  h2 {
    margin: 0 0 18px;
    font-size: 14px;
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
</style>

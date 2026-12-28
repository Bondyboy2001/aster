<script lang="ts">
  // Passing messages. Extra words (a saved note's path, say) are the tooltip;
  // a toast with a link (the note in Orchid) opens it when clicked.
  import type { Ui } from "../state/ui.svelte";

  let { ui }: { ui: Ui } = $props();
</script>

<div class="toasts" role="status" aria-live="polite">
  {#each ui.toasts as toast (toast.id)}
    {#if toast.href}
      <a class="toast link" href={toast.href} title={toast.tip} onclick={() => ui.dismiss(toast.id)}>{toast.text}<span class="open">Open</span></a>
    {:else}
      <button class={["toast", { error: toast.error }]} title={toast.tip} onclick={() => ui.dismiss(toast.id)}>{toast.text}</button>
    {/if}
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    right: 16px;
    bottom: 16px;
    z-index: 70;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 8px;
    max-width: min(28rem, calc(100vw - 32px));
  }
  .toast {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px 10px 12px;
    border: 0;
    border-radius: 10px;
    background: var(--bg-alt);
    color: var(--fg);
    font-size: 13.5px;
    font-weight: 500;
    line-height: 1.4;
    text-align: left;
    box-shadow:
      0 0 0 1px var(--border),
      0 12px 32px var(--shadow);
    cursor: pointer;
    animation: toast-in 180ms ease-out;
  }
  .toast::before {
    content: "";
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .error::before {
    background: var(--danger);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--danger) 14%, var(--bg));
  }
  .toast:hover {
    background: var(--bg-active);
  }
  .link {
    text-decoration: none;
  }
  .open {
    margin-left: 4px;
    color: var(--accent);
    font-weight: 600;
  }
  @keyframes toast-in {
    from {
      opacity: 0;
      transform: translateY(8px);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .toast {
      animation: none;
    }
  }
</style>

<script lang="ts">
  // No document open: one button to add a PDF (dropping one anywhere works too).
  import Icon from "./Icon.svelte";

  let { onadd }: { onadd: () => void } = $props();
</script>

<div class="empty">
  <button class="target" onclick={onadd} title="Or drop a PDF anywhere">
    <Icon name="scan-text" size={30} />
    <span>Add PDF</span>
  </button>
</div>

<style>
  .empty {
    grid-area: stage;
    display: grid;
    place-items: center;
  }
  .target {
    display: grid;
    justify-items: center;
    gap: 10px;
    width: 220px;
    padding: 34px 0 28px;
    border: 0;
    border-radius: 14px;
    background: var(--bg);
    box-shadow: var(--shadow-sheet);
    color: var(--fg-muted);
    font-weight: 600;
    font-size: 14px;
    cursor: pointer;
  }
  .target:hover {
    color: var(--accent);
    background: color-mix(in srgb, var(--accent) 6%, var(--bg));
  }
  .target:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
</style>

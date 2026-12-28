<script lang="ts">
  // The OCR server's address and key. Connect has the Rust server check them
  // and save them (the key never comes back to the page); a refusal shows as
  // an icon whose tooltip says why.
  import { errorMessage } from "../api";
  import type { OcrApp } from "../state/ocr.svelte";
  import { refusal } from "../view";
  import Icon from "./Icon.svelte";

  let { app }: { app: OcrApp } = $props();
  let url = $state("");
  let key = $state("");
  let busy = $state(false);
  let error = $state<string | null>(null);
  const refused = $derived(refusal(app.status));

  async function connect(e: SubmitEvent) {
    e.preventDefault();
    if (busy || !url.trim() || !key.trim()) return;
    busy = true;
    error = null;
    try {
      await app.connect(url.trim(), key.trim());
      key = "";
    } catch (err) {
      error = errorMessage(err);
    } finally {
      busy = false;
    }
  }
</script>

<form class="connect" aria-label="Connect" onsubmit={connect}>
  <label>
    <span>URL</span>
    <input class="field" type="url" bind:value={url} spellcheck="false" autocomplete="off" autocapitalize="off" />
  </label>
  <label>
    <span>Key</span>
    <input class="field" type="password" bind:value={key} autocomplete="off" />
  </label>
  <div class="actions">
    {#if error ?? refused}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <span class="failed tip-wrap tip-end" role="img" tabindex="0" aria-label="Couldn't connect: {error ?? refused}" data-tip={error ?? refused}><Icon name="circle-alert" /></span>
    {/if}
    <button class="text-button primary" type="submit" disabled={busy || !url.trim() || !key.trim()}>Connect</button>
  </div>
</form>

<style>
  .connect {
    display: grid;
    gap: 12px;
  }
  label {
    display: grid;
    gap: 5px;
    color: var(--fg-muted);
    font-size: 12px;
    font-weight: 550;
  }
  .actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 2px;
  }
  .failed {
    position: relative;
    display: flex;
  }
</style>

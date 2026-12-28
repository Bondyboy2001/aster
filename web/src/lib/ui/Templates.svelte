<script lang="ts">
  import { onMount } from "svelte";
  import { get, set } from "idb-keyval";
  import { errorMessage } from "../api";
  let { template = $bindable() }: { template?: string } = $props();
  const key = "aster.export.templates.v1";
  const presets = [
    { name: "Plain Markdown", body: "{{content}}" },
    { name: "Study notes", body: "{{metadata}}\n\n# {{title}}\n\nSource · {{source}} · pp. {{pages}}\n\n{{content}}\n\n## Questions\n" },
  ];
  let custom = $state.raw<typeof presets>([]);
  let choice = $state("");
  let name = $state("");
  let error = $state("");
  let pending = $state(false);
  const options = $derived([...presets, ...custom]);
  onMount(() => {
    void get<typeof presets>(key)
      .then((data) => (custom = data ?? []))
      .catch((e) => (error = errorMessage(e)));
  });
  async function write(remove: boolean) {
    const title = name.trim();
    if (!template || !title) return;
    if (presets.some((p) => p.name === title)) {
      error = "Choose a different name from the built-in templates.";
      return;
    }
    if (!remove && template.split("{{content}}").length !== 2) {
      error = "Include {{content}} exactly once.";
      return;
    }
    const next = custom.filter((t) => t.name !== title);
    if (next.length < custom.length && !confirm(remove ? "Delete this template?" : "Update this template?")) return;
    if (!remove) next.push({ name: title, body: template });
    pending = true;
    try {
      await set(key, next);
      custom = next;
      choice = remove ? "" : title;
      if (remove) {
        name = "";
        template = undefined;
      }
      error = "";
    } catch (e) {
      error = errorMessage(e);
    } finally {
      pending = false;
    }
  }
</script>

<div>
  <label>
    Template
    <select
      bind:value={choice}
      disabled={pending}
      onchange={(e) => {
        const value = e.currentTarget.value;
        const picked = options.find((t) => t.name === value);
        template = value ? (picked?.body ?? "{{metadata}}\n\n{{content}}") : undefined;
        name = custom.find((t) => t.name === value)?.name ?? "";
        error = "";
      }}
    >
      <option value="">Aster default</option>
      {#each options as t}<option value={t.name}>{t.name}</option>{/each}
      <option value=":new">New template…</option>
    </select>
  </label>
  {#if template !== undefined}
    <textarea aria-label="Markdown template" bind:value={template} rows="6" maxlength="16384"></textarea>
    <p>Include {"{{content}}"} once. Optional fields are {"{{metadata}}, {{title}}, {{source}}, {{model}} and {{pages}}"}.</p>
    <input aria-label="Template name" bind:value={name} placeholder="Template name" />
    <button disabled={pending || !name.trim() || name.trim() === ":new"} onclick={() => write(false)}>Save template</button>
    {#if custom.some((t) => t.name === name)}<button disabled={pending} onclick={() => write(true)}>Delete template</button>{/if}
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
</div>

<style>
  div {
    margin: 16px 0;
  }
  select,
  input,
  textarea,
  button {
    font: inherit;
    padding: 7px 10px;
    border: 1px solid var(--border);
    border-radius: 7px;
    background: var(--bg);
    margin: 3px;
  }
  textarea {
    display: block;
    width: 100%;
    font-family: monospace;
    resize: vertical;
  }
  button {
    cursor: pointer;
  }
  p {
    color: var(--fg-muted);
    font-size: 12px;
  }
</style>

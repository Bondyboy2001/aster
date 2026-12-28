<script lang="ts">
  import { onMount } from "svelte";

  let { creditCents = $bindable() }: { creditCents: number | null } = $props();
  type Billing = { allowance: number; used: number; billed: number; checkedAt: number };
  let data = $state<Billing | null>(null);
  let unavailable = $state(false);
  let pending = false;
  let last = 0;
  const money = (cents: number) => "$" + (cents / 100).toFixed(2);
  const left = $derived(data ? Math.max(0, data.allowance - data.used) : 0);

  $effect(() => { creditCents = data ? left : null; });

  onMount(() => {
    const controller = new AbortController();
    async function update() {
      if (document.hidden || pending || Date.now() - last < 60_000) return;
      pending = true;
      last = Date.now();
      try {
        const response = await fetch("/api/billing", { signal: controller.signal });
        if (!response.ok) throw new Error();
        data = await response.json();
        unavailable = !data;
      } catch {
        unavailable = true;
        data = null;
      } finally {
        pending = false;
      }
    }
    void update();
    const timer = setInterval(update, 120_000);
    document.addEventListener("visibilitychange", update);
    return () => {
      clearInterval(timer);
      controller.abort();
      document.removeEventListener("visibilitychange", update);
    };
  });
</script>

<div class="credits">
  <button popovertarget="modal-credits" title="Modal credits this month" class={{ low: data && left <= data.allowance / 10 }}>
    Modal <strong>{data ? "≈" + money(left) : "—"}</strong>
  </button>
  <section id="modal-credits" popover="auto" aria-label="Modal credits">
    <h2>Modal · This month</h2>
    {#if data}
      <div>Estimated credits left <strong>{money(left)}</strong></div>
      <progress aria-label="Remaining monthly credits" value={left} max={Math.max(1, data.allowance)}></progress>
      <div>Monthly allowance <span>{money(data.allowance)}</span></div>
      <div>Credits used <span>{money(data.used)}</span></div>
      <div>Billed so far <span>{money(data.billed)}</span></div>
      <p>Workspace total checked at {new Date(data.checkedAt * 1000).toLocaleTimeString([], {hour:"2-digit", minute:"2-digit"})}. Usage can take time to appear.</p>
    {:else}
      <p>{unavailable ? "Billing unavailable. Check the Modal CLI connection." : "Checking credits…"}</p>
    {/if}
    <a href="https://modal.com/settings/usage" target="_blank" rel="noreferrer">Open Modal billing ↗</a>
  </section>
</div>

<style>
  .credits { margin-top:22px; padding-top:16px; border-top:1px solid var(--border); font-size:12px; font-variant-numeric:tabular-nums; }
  button { border:0; background:transparent; cursor:pointer; display:flex; gap:6px; align-items:center; height:30px; padding:0 8px; color:var(--fg-muted); border-radius:6px; }
  button:hover, .credits:has(:popover-open) button { background:var(--bg-hover); }
  strong { color:var(--accent); font-weight:600; }
  .low strong { color:var(--danger); }
  section { position:fixed; inset:auto auto 16px 14px; margin:0; padding:16px; width:min(260px, 90vw); color:var(--fg); background:var(--bg); border:1px solid var(--border); border-radius:10px; box-shadow:var(--shadow-menu); }
  h2 { font-size:14px; margin:0 0 12px; }
  section div { display:flex; justify-content:space-between; margin:5px 0; }
  progress { width:100%; height:6px; accent-color:var(--accent); margin:2px 0 8px; }
  p { color:var(--fg-muted); margin:12px 0; }
  a { color:var(--accent); }
  @media(max-width:960px) { .credits { margin:0; padding:0; border:0; } }
</style>

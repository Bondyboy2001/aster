<script lang="ts">
  import Icon from "./Icon.svelte";
  import type { EngineInfo } from "../api";
  import { estimate, usd } from "../cost";

  let { engine, selected, pages, creditCents }: {
    engine: EngineInfo;
    selected: number;
    pages: number;
    creditCents: number | null;
  } = $props();
  const cost = $derived(estimate(engine.id, pages, creditCents));
  const cached = $derived(selected - pages);
  const count = (n: number) => n.toLocaleString("en-US") + (n === 1 ? " page" : " pages");
</script>

<button class="estimate" popovertarget="run-cost" title="Estimated Modal cost and page capacity">
  <span>{pages ? count(pages) : "All cached"}</span>
  <strong>{pages ? (cost.active < 0.01 ? "" : "≈ ") + usd(cost.active) : "$0.00"}</strong>
  <Icon name="chevron-down" size={12} />
</button>
<section id="run-cost" popover="auto" aria-label="Estimated Modal cost">
  <h2>{engine.label} · Estimate</h2>
  <div>{count(selected)} selected <span>{cached} cached</span></div>
  <div>{count(pages)} to convert <strong>{usd(cost.active)}</strong></div>
  {#if pages}
    <div>Conversion time <span>≈ {Math.ceil(cost.duration)} s</span></div>
    <div>With {cost.hasStartup ? "startup and " : ""}idle time <span>{usd(cost.session)}</span></div>
  {/if}
  {#if cost.capacity !== null}
    <p>Remaining credits cover about <strong>{count(cost.capacity)}</strong> in one batch.</p>
  {/if}
  <p>Based on {cost.learned ? "recent runs on this browser" : cost.smallSample ? "a three-page test" : "Aster benchmarks"}. {cost.workers > 1 ? `Assumes ${cost.workers} A10G workers.` : `One ${cost.cpu ? "CPU" : "A10G"} worker.`} Includes {cost.idleSeconds < 60 ? `${cost.idleSeconds} seconds` : `${cost.idleSeconds / 60} minutes`} of idle time per worker. {cost.hasStartup ? "Startup varies." : "Startup cost unknown and excluded."} Complex pages and retries can cost more.</p>
</section>

<style>
  .estimate { display:flex; align-items:center; gap:6px; font-size:12px; font-variant-numeric:tabular-nums; color:var(--fg-muted); border:0; padding:5px 6px; margin-right:-6px; margin-left:10px; flex-shrink:0; border-radius:5px; background:none; cursor:pointer; }
  .estimate:hover, .estimate:focus-visible { background:var(--bg-hover); }
  strong { font-weight:600; color:var(--fg); }
  section { position:fixed; inset:min(210px, 25vh) 16px auto auto; margin:0; padding:16px; width:min(270px, 90vw); max-height:70vh; overflow:auto; font-size:12px; background:var(--bg); color:var(--fg); border:1px solid var(--border); border-radius:10px; box-shadow:var(--shadow-menu); font-variant-numeric:tabular-nums; }
  h2 { font-size:14px; margin:0 0 12px; }
  div { display:flex; justify-content:space-between; margin:5px 0; }
  p { margin:12px 0 0; color:var(--fg-muted); line-height:1.5; }
</style>

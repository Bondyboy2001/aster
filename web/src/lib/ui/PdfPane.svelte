<script lang="ts" module>
  /** Zoomed in at most this many times the fitted size. */
  const MAX_ZOOM = 5;
  /** How long after the last pinch tick before pdf.js re-renders at the new scale. */
  const COMMIT_MS = 150;
</script>

<script lang="ts">
  // The PDF, read-only, one page at a time fitted to its sheet. Pinching zooms
  // in; zoomed, the page scrolls, and a double-click fits it again.
  import { onMount } from "svelte";
  import { errorMessage } from "../api";
  import { loadPdfjs } from "../pdfjs";
  import { FOUND_MS } from "../view";

  type Viewer = import("pdfjs-dist/web/pdf_viewer.mjs").PDFViewer;
  type DocProxy = import("pdfjs-dist").PDFDocumentProxy;

  let {
    url,
    nearby,
    onpage,
    onload,
    onerror,
    onpoint,
  }: {
    url: string;
    nearby?: (n:number)=>number[];
    onpage: (page: number) => void;
    /** The page was clicked at (x, y), each out of 1000. */
    onpoint?: (x: number, y: number) => void;
    /** The PDF has loaded: its first page's width over height. */
    onload?: (aspect: number) => void;
    onerror?: (message: string) => void;
  } = $props();

  let container: HTMLDivElement;
  let viewerEl: HTMLDivElement;
  let viewer: Viewer | null = null;
  let pdfDoc: DocProxy | null = null;
  export function documentProxy() {
    if (!pdfDoc) throw new Error("Wait for the PDF to finish opening.");
    return pdfDoc;
  }
  let pages = 0;
  /** Pages already warmed in the pdf.js worker (byte ranges + operator list). */
  const prefetched = new Set<number>();
  /** A page asked for before the PDF was ready. */
  let later: number | null = null;
  /** Bigger than fitted: the page scrolls. */
  let zoomed = $state(false);
  /** The page's scale when fitted to the sheet. */
  let fitted = 1;
  let percent = $state(100);

  export function zoomPercent() {
    return percent;
  }

  export function zoomBy(step: number) {
    if (!viewer) return;
    const rect = container.getBoundingClientRect();
    previewZoom(viewer.currentScale + step * fitted, rect.left + rect.width / 2, rect.top + rect.height / 2);
    commitPinch();
  }
  /** The box outlined, out of 1000 of the page, and where it is drawn. */
  let box: Box | null = null;
  let ring = $state<{ left: number; top: number; width: number; height: number } | null>(null);

  type Box = readonly [number, number, number, number];

  /** Live pinch-zoom preview: GPU-scaled `.pdfViewer`, committed to pdf.js
   *  once the gesture settles so we don't re-rasterise on every wheel tick. */
  let pinch: {
    baseScale: number;
    liveScale: number;
    originX: number;
    originY: number;
    baseW: number;
    baseH: number;
    cw: number;
    ch: number;
    rectLeft: number;
    rectTop: number;
    tx: number;
    ty: number;
  } | null = null;
  let pinchRaf = 0;
  let commitTimer: ReturnType<typeof setTimeout> | null = null;

  /** Turn to page `n` (1-based); before the PDF is ready, once it is. */
  export function goTo(n: number) {
    if (!viewer || !pages) later = n;
    else if (n >= 1 && n <= pages) viewer.currentPageNumber = n;
  }

  let fading: ReturnType<typeof setTimeout> | null = null;
  let placeRaf = 0;
  function schedulePlace() {
    if (placeRaf) return;
    placeRaf = requestAnimationFrame(() => {
      placeRaf = 0;
      place();
    });
  }

  /** Ring `b` (x1, y1, x2, y2 out of 1000) on the page showing; null clears it. */
  export function outline(b: Box | null) {
    if (fading) clearTimeout(fading);
    fading = null;
    box = b;
    place();
  }

  /** Ring `b` for as long as the markdown marks its block. */
  export function flash(b: Box) {
    outline(b);
    fading = setTimeout(() => outline(null), FOUND_MS);
  }

  const pageShowing = () => (viewer ? container.querySelector<HTMLElement>(`.page[data-page-number="${viewer.currentPageNumber}"]`) : null);

  /** Where the ring goes: over the box on the page as it is drawn now. */
  function place() {
    const page = box ? pageShowing() : null;
    if (!box || !page) {
      ring = null;
      return;
    }
    const at = page.getBoundingClientRect();
    const host = container.getBoundingClientRect();
    const [x1, y1, x2, y2] = box;
    const x = (v: number) => (Math.min(1000, Math.max(0, v)) / 1000) * at.width;
    const y = (v: number) => (Math.min(1000, Math.max(0, v)) / 1000) * at.height;
    ring = {
      left: at.left - host.left + x(Math.min(x1, x2)),
      top: at.top - host.top + y(Math.min(y1, y2)),
      width: Math.abs(x(x2) - x(x1)),
      height: Math.abs(y(y2) - y(y1)),
    };
  }

  /** Fit the page to the sheet, while the sheet is showing and not zoomed. */
  function fit() {
    if (!viewer || !pages || container.clientWidth <= 0 || container.clientHeight <= 0) return;
    if (pinch) commitPinch();
    if (!zoomed) {
      viewer.currentScaleValue = "page-fit";
      fitted = viewer.currentScale;
    }
    place();
  }

  function unzoom() {
    cancelPinch();
    percent = 100;
    zoomed = false;
    fit();
  }

  function cancelPinch() {
    if (commitTimer) {
      clearTimeout(commitTimer);
      commitTimer = null;
    }
    if (pinchRaf) {
      cancelAnimationFrame(pinchRaf);
      pinchRaf = 0;
    }
    pinch = null;
    if (viewerEl) {
      viewerEl.style.transform = "";
      viewerEl.style.transformOrigin = "";
      viewerEl.style.willChange = "";
    }
  }

  function startPinch() {
    if (!viewer || !viewerEl) return null;
    const rect = container.getBoundingClientRect();
    const elRect = viewerEl.getBoundingClientRect();
    pinch = {
      baseScale: viewer.currentScale,
      liveScale: viewer.currentScale,
      originX: elRect.left - rect.left,
      originY: elRect.top - rect.top,
      baseW: elRect.width,
      baseH: elRect.height,
      cw: container.clientWidth,
      ch: container.clientHeight,
      rectLeft: rect.left,
      rectTop: rect.top,
      tx: 0,
      ty: 0,
    };
    viewerEl.style.transformOrigin = "0 0";
    viewerEl.style.willChange = "transform";
    return pinch;
  }

  function applyPinch() {
    pinchRaf = 0;
    if (!pinch || !viewerEl) return;
    const k = pinch.liveScale / pinch.baseScale;
    viewerEl.style.transform = `translate3d(${pinch.tx}px, ${pinch.ty}px, 0) scale(${k})`;
    if (box) place();
  }

  function scheduleCommit() {
    if (commitTimer) clearTimeout(commitTimer);
    commitTimer = setTimeout(commitPinch, COMMIT_MS);
  }

  /** Commit the live GPU transform into pdf.js so it re-renders sharply once. */
  function commitPinch() {
    if (commitTimer) {
      clearTimeout(commitTimer);
      commitTimer = null;
    }
    if (pinchRaf) {
      cancelAnimationFrame(pinchRaf);
      pinchRaf = 0;
    }
    const p = pinch;
    pinch = null;
    if (!p || !viewer || !viewerEl) return;
    const finalLeft = p.originX + p.tx;
    const finalTop = p.originY + p.ty;
    viewerEl.style.transform = "";
    viewerEl.style.transformOrigin = "";
    viewerEl.style.willChange = "";
    const to = p.liveScale;
    const wasZoomed = zoomed;
    zoomed = to > fitted * 1.01;
    percent = zoomed ? Math.round(100 * to / fitted) : 100;
    if (zoomed) {
      if (Math.abs(to / viewer.currentScale - 1) >= 0.001) {
        viewer.currentScale = to;
      }
      container.scrollLeft = Math.max(0, -finalLeft);
      container.scrollTop = Math.max(0, -finalTop);
    } else if (wasZoomed || Math.abs(viewer.currentScale / fitted - 1) >= 0.001) {
      viewer.currentScaleValue = "page-fit";
    }
    place();
  }

  /** Smoothly preview scaling to `scale` around (`clientX`, `clientY`) using a
   *  composited CSS transform, committing to pdf.js once the pinch pauses. */
  function previewZoom(scale: number, clientX: number, clientY: number) {
    if (!viewer) return;
    const p = pinch ?? startPinch();
    if (!p) return;
    const to = Math.min(fitted * MAX_ZOOM, Math.max(fitted, scale));
    const prevK = p.liveScale / p.baseScale;
    const nextK = to / p.baseScale;
    if (Math.abs(nextK / prevK - 1) < 0.0005) {
      scheduleCommit();
      return;
    }
    const px = clientX - p.rectLeft;
    const py = clientY - p.rectTop;
    const vx = (px - p.originX - p.tx) / prevK;
    const vy = (py - p.originY - p.ty) / prevK;
    let left = px - nextK * vx;
    let top = py - nextK * vy;
    const w = p.baseW * nextK;
    const h = p.baseH * nextK;
    left = w <= p.cw ? (p.cw - w) / 2 : Math.min(0, Math.max(p.cw - w, left));
    top = h <= p.ch ? (p.ch - h) / 2 : Math.min(0, Math.max(p.ch - h, top));
    p.liveScale = to;
    p.tx = left - p.originX;
    p.ty = top - p.originY;
    if (!pinchRaf) {
      pinchRaf = requestAnimationFrame(applyPinch);
    }
    scheduleCommit();
  }

  /** A click on the page showing (not the end of a text selection). */
  function click(e: MouseEvent) {
    if (!viewer || !onpoint || e.detail > 1 || !window.getSelection()?.isCollapsed) return;
    const page = pageShowing();
    if (!page) return;
    const at = page.getBoundingClientRect();
    const x = (e.clientX - at.left) / at.width;
    const y = (e.clientY - at.top) / at.height;
    if (x >= 0 && x <= 1 && y >= 0 && y <= 1) onpoint(x * 1000, y * 1000);
  }

  // Safari's pinch (its own gesture events).
  let gestureFrom = 1;
  type Pinch = UIEvent & { scale: number; clientX: number; clientY: number };
  function pinchStart(e: Event) {
    e.preventDefault();
    gestureFrom = pinch ? pinch.liveScale : (viewer?.currentScale ?? 1);
  }
  function pinchChange(e: Event) {
    e.preventDefault();
    const g = e as Pinch;
    previewZoom(gestureFrom * g.scale, g.clientX, g.clientY);
  }
  function pinchEnd(e: Event) {
    e.preventDefault();
    commitPinch();
  }

  // A trackpad's pinch elsewhere comes as the wheel with Ctrl.
  function wheel(e: WheelEvent) {
    if (!viewer) return;
    if (!e.ctrlKey) {
      if (pinch) commitPinch();
      return;
    }
    e.preventDefault();
    const current = pinch ? pinch.liveScale : viewer.currentScale;
    previewZoom(current * Math.exp(-e.deltaY * 0.01), e.clientX, e.clientY);
  }

  onMount(() => {
    let closed = false;
    let destroy: (() => void) | null = null;
    let detachTextglide: (() => void) | null = null;
    void (async () => {
      try {
        const { lib, viewer: V, worker, textglide } = await loadPdfjs();
        if (closed) return;
        const eventBus = new V.EventBus();
        const linkService = new V.PDFLinkService({ eventBus });
        const pdfViewer = new V.PDFSinglePageViewer({
          container,
          eventBus,
          linkService,
          removePageBorders: true,
          annotationEditorMode: lib.AnnotationEditorType.DISABLE,
        });
        linkService.setViewer(pdfViewer);
        detachTextglide = textglide.attachTextglide(pdfViewer).detach;
        eventBus.on("pagesinit", () => {
          pages = pdfViewer.pagesCount;
          fit();
          if (later !== null && later >= 1 && later <= pages && later !== pdfViewer.currentPageNumber) pdfViewer.currentPageNumber = later;
          later = null;
          onpage(pdfViewer.currentPageNumber);
        });
        eventBus.on("pagechanging", (e: { pageNumber: number }) => {
          cancelPinch();
          box = null;
          ring = null;
          onpage(e.pageNumber);
        });
        eventBus.on("pagerendered", () => {
          place();
          if (!pdfDoc) return;
          const cur = pdfViewer.currentPageNumber;
          for (const n of nearby?.(cur) ?? [cur + 1, cur - 1]) {
            if (n >= 1 && n <= pages && !prefetched.has(n)) {
              prefetched.add(n);
              void pdfDoc
                .getPage(n)
                .then((p) => p.getOperatorList())
                .catch(() => prefetched.delete(n));
            }
          }
        });
        // Stream via HTTP Range requests (supported by /api/docs/:id/file) so
        // large textbooks open page 1 immediately without buffering the whole
        // PDF in JS memory.
        const task = lib.getDocument({ url, worker, disableAutoFetch: true, disableStream: false });
        destroy = () => void task.destroy();
        const doc = await task.promise;
        if (closed) return;
        const first = (await doc.getPage(1)).getViewport({ scale: 1 });
        if (closed) return;
        pdfDoc = doc;
        viewer = pdfViewer;
        pdfViewer.setDocument(doc);
        linkService.setDocument(doc);
        onload?.(first.width / first.height);
      } catch (e) {
        if (!closed) onerror?.(errorMessage(e));
      }
    })();

    // Fit again when the sheet is resized (or shown), once a frame at most.
    let frame = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fit);
    });
    observer.observe(container);
    container.addEventListener("wheel", wheel, { passive: false });
    container.addEventListener("gesturestart", pinchStart);
    container.addEventListener("gesturechange", pinchChange);
    container.addEventListener("gestureend", pinchEnd);
    return () => {
      container.removeEventListener("wheel", wheel);
      container.removeEventListener("gesturestart", pinchStart);
      container.removeEventListener("gesturechange", pinchChange);
      container.removeEventListener("gestureend", pinchEnd);
      cancelPinch();
      cancelAnimationFrame(placeRaf);
      if (fading) clearTimeout(fading);
      closed = true;
      cancelAnimationFrame(frame);
      observer.disconnect();
      detachTextglide?.();
      detachTextglide = null;
      viewer = null;
      pdfDoc = null;
      prefetched.clear();
      destroy?.();
    };
  });
</script>

<div class="pdf-view">
  <!-- pdf.js needs an absolutely placed, scrolling container. -->
  <!-- A click finds the block there in the markdown: a pointer shortcut for what hovering the markdown shows. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
  <div class={["container", { zoomed }]} bind:this={container} tabindex="0" aria-label="PDF" role="document" onclick={click} ondblclick={unzoom} onscroll={() => box && schedulePlace()}>
    <div class="pdfViewer" bind:this={viewerEl}></div>
  </div>
  {#if ring}
    <div class="ring" aria-hidden="true" style:left="{ring.left}px" style:top="{ring.top}px" style:width="{ring.width}px" style:height="{ring.height}px"></div>
  {/if}
</div>

<style>
  .pdf-view {
    position: absolute;
    inset: 0;
    --textglide-color: var(--accent);
    --textglide-opacity: 0.22;
    --textglide-bar-color: var(--accent);
  }
  .container {
    position: absolute;
    inset: 0;
    display: flex;
    overflow: hidden;
    outline: none;
  }
  .container.zoomed {
    overflow: auto;
    scrollbar-width: thin;
  }
  /* Where the block pointed at in the markdown is on the page. */
  .ring {
    position: absolute;
    z-index: 2;
    margin: -3px;
    padding: 3px;
    box-sizing: content-box;
    border-radius: 4px;
    background: color-mix(in srgb, var(--accent) 12%, transparent);
    box-shadow: 0 0 0 1.5px var(--accent);
    pointer-events: none;
  }
  .container :global(.pdfViewer) {
    margin: auto;
  }
  .container :global(.pdfViewer .page) {
    margin: 0 auto;
  }
</style>

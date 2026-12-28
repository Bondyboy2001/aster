// Receive a PDF handed over by another tab (such as Lilac) that opened Aster
// with `?import=1` via `window.open` and transfers the PDF bytes over
// `postMessage`.

interface HandoffCallbacks {
  onLoading?: (name: string) => void;
  onFile: (file: File) => void;
  onError: (message: string) => void;
}

interface HandoffMessage {
  type?: unknown;
  name?: unknown;
  bytes?: unknown;
  message?: unknown;
}

const IMPORT_PARAM = "import";

function pdfFilename(raw: unknown): string {
  const trimmed = typeof raw === "string" ? raw.trim() : "";
  const base = trimmed || "document.pdf";
  return base.toLowerCase().endsWith(".pdf") ? base : `${base}.pdf`;
}

/** If this tab was opened with `?import=1` by an opener window, signal readiness
 *  and listen once for the transferred PDF. Returns a cleanup function. */
export function receiveHandoff(callbacks: HandoffCallbacks, win: Window = window): () => void {
  const url = new URL(win.location.href);
  if (url.searchParams.get(IMPORT_PARAM) !== "1") return () => {};

  // Drop `?import=1` right away so reloading the tab doesn't re-enter import mode.
  url.searchParams.delete(IMPORT_PARAM);
  const clean = url.pathname + (url.search ? url.search : "") + url.hash;
  win.history.replaceState(null, "", clean);

  const opener = win.opener as Window | null;
  if (!opener) return () => {};

  let done = false;
  const stop = () => {
    if (done) return;
    done = true;
    win.removeEventListener("message", onMessage);
  };

  const onMessage = (e: MessageEvent) => {
    if (done || e.source !== opener) return;
    const data = e.data as HandoffMessage | null;
    if (!data || typeof data !== "object") return;

    if (data.type === "aster-loading") {
      if (typeof data.name === "string" && data.name.trim()) callbacks.onLoading?.(data.name.trim());
      return;
    }

    if (data.type === "aster-import") {
      const { bytes } = data;
      if (!(bytes instanceof ArrayBuffer) && !(bytes instanceof Uint8Array)) return;
      stop();
      const buf = bytes instanceof Uint8Array ? bytes.slice().buffer : bytes;
      callbacks.onFile(new File([buf], pdfFilename(data.name), { type: "application/pdf" }));
      return;
    }

    if (data.type === "aster-import-error") {
      stop();
      const msg = typeof data.message === "string" && data.message.trim() ? data.message.trim() : "Couldn't open PDF";
      callbacks.onError(msg);
    }
  };

  win.addEventListener("message", onMessage);
  opener.postMessage({ type: "aster-ready" }, "*");
  return stop;
}

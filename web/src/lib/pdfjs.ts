// pdf.js (it's large), loaded alongside the reader when a PDF is expected, with its worker and the viewer's styles kept inside
// `.pdf-view`. Every document shares the one worker: pdf.js would otherwise
// start a worker (its 1.3 MB script) for each document opened and end it
// when the document closes.
//
// The stylesheet is a trimmed subset of pdfjs-dist 6.3.289's
// web/pdf_viewer.css: PdfPane.svelte uses PDFSinglePageViewer with the
// annotation editor disabled and never opens the pdf.js sidebar, dialogs,
// signature UI or XFA forms, so the rules for those components are dropped
// (`web/scripts/gen-pdfjs-css.mjs` regenerates the subset;
// it keeps `.pdfViewer`, `.page`, `.canvasWrapper`, `.textLayer` and its
// selection rules, `.annotationLayer`, and the forced-colors groups).
// 21854 B raw / 6438 B gz instead of 224972 B / 40682 B gz.
import workerSrc from "pdfjs-dist/build/pdf.worker.min.mjs?url";

type Lib = typeof import("./pdf-core");
type Viewer = Pick<typeof import("pdfjs-dist/web/pdf_viewer.mjs"), "EventBus" | "PDFSinglePageViewer" | "PDFLinkService">;
type Textglide = Pick<typeof import("textglide"), "attachTextglide">;

let loading: Promise<{ lib: Lib; viewer: Viewer; worker: InstanceType<Lib["PDFWorker"]>; textglide: Textglide }> | null = null;

export function loadPdfjs() {
  loading ??= (async () => {
    const cssPromise = import("./pdfjs-viewer.css?raw");
    const textglideCssPromise = import("textglide/styles.css?inline");
    const textglidePromise = import("textglide");
    const lib = await import("./pdf-core");
    lib.GlobalWorkerOptions.workerSrc = workerSrc;
    const worker = new lib.PDFWorker();
    const [viewer, css, textglideCss, textglide] = await Promise.all([
      import("./viewer"),
      cssPromise,
      textglideCssPromise,
      textglidePromise,
    ]);
    const style = document.createElement("style");
    style.dataset.pdfjs = "";
    // Scoped: the sheet's global rules (`:root` variables…) would restyle the app.
    const scoped = `${css.default}\n${textglideCss.default}`.replaceAll(":root", ":scope");
    style.textContent = `@scope (.pdf-view) {\n${scoped}\n}`;
    document.head.append(style);
    return { lib, viewer, worker, textglide };
  })();
  // A failed load (a chunk gone after a rebuild) is tried again next time.
  loading.catch(() => (loading = null));
  return loading;
}

/// <reference types="vitest/config" />
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig, type Plugin } from "vite";

/** KaTeX's stylesheet lists each font as woff2, woff and ttf; every browser
 *  we care about loads woff2, so drop the others (about 800 kB). */
const katexWoff2Only: Plugin = {
  name: "katex-woff2-only",
  enforce: "pre",
  transform(code, id) {
    if (!id.includes("katex") || !id.split("?")[0].endsWith(".css")) return;
    return code.replace(/,\s*url\([^)]*\.(?:woff|ttf)\)\s*format\("(?:woff|truetype)"\)/g, "");
  },
};

/** Where the Rust server listens (the dev server forwards `/api` to it). */
const API = process.env.ASTER_API ?? "http://127.0.0.1:7070";

// The ESM reader imports three exports. The legacy viewer global retains every
// toolbar, history, search and scripting class even when none is imported.
const viewerModule: Plugin = {
  name: "pdfjs-viewer-esm",
  transform(code, id) {
    if (id.endsWith("/pdfjs-dist/build/pdf.mjs")) return code.replace(/^globalThis\.pdfjsLib = \{[^{}]*\};/m, "");
    if (id.endsWith("/pdfjs-dist/web/pdf_viewer.mjs"))
      return code
        .replace(/^globalThis\.pdfjsViewer = \{[^{}]*\};/m, "")
        .replace(/^const (\{[^{}]*\}) = globalThis\.pdfjsLib;/m, 'import $1 from "pdfjs-dist";');
  },
};

// Intern glyph dimensions and store consecutive code points as runs.
const fontMetrics: Plugin = {
  name: "katex-metrics",
  transform(code, id) {
    if (!id.endsWith("/katex/dist/katex.mjs")) return;
    return code.replace(/^var fontMetricsData = (\{[\s\S]*?^\});/m, (_, json) => {
      const fonts: Record<string, Record<string, number[]>> = JSON.parse(json);
      const numbers = new Map<number, number>();
      const table = new Map<string, number>();
      const data = Object.entries(fonts).map(([font, chars]) => {
        const runs: number[][] = [];
        let previous = -2;
        for (const [key, values] of Object.entries(chars)) {
          if (values.length !== 5) throw Error("Unexpected KaTeX dimensions");
          const tuple = values
            .map((value) => {
              if (!numbers.has(value)) numbers.set(value, numbers.size);
              return numbers.get(value);
            })
            .join(",");
          if (!table.has(tuple)) table.set(tuple, table.size);
          if (Number(key) !== previous + 1) runs.push([Number(key)]);
          runs.at(-1)!.push(table.get(tuple)!);
          previous = Number(key);
        }
        return [font, runs];
      });
      return `const dimensions=${JSON.stringify([...numbers.keys()])};
        const flat=[${[...table.keys()]}].map(i=>dimensions[i]);
        const tuples=[];
        for(let i=0;i<flat.length;i+=5) tuples.push(flat.slice(i,i+5));
        const fontMetricsData={};
        for (const [font,runs] of ${JSON.stringify(data)}) {
          const chars=fontMetricsData[font]={};
          for (const [start,...ids] of runs) ids.forEach((id,i)=>chars[start+i]=tuples[id]);
        }`;
    });
  },
};
export default defineConfig({
  plugins: [svelte(), katexWoff2Only, viewerModule, fontMetrics],
  // pdf.js is large and ships its own module build; leave it as it is.
  optimizeDeps: { exclude: ["pdfjs-dist"] },
  // Tests use Svelte's client runtime (reactive $state), not the SSR build.
  resolve: process.env.VITEST ? { conditions: ["browser"] } : undefined,
  server: {
    port: 5173,
    proxy: { "/api": { target: API, changeOrigin: false } },
  },
  build: { outDir: "dist", target: "safari17", chunkSizeWarningLimit: 2000, reportCompressedSize: false },
  test: {
    // Plain Node: setting up jsdom was most of a run, and only place.test.ts
    // needs a DOM (localStorage); it asks for jsdom itself.
    environment: "node",
    include: ["src/**/*.test.ts"],
    // Threads: the default forks pool doesn't run under Bun (check.sh).
    pool: "threads",
    // Keep transformed modules between runs (in node_modules/.vitest-cache),
    // so a rerun doesn't compile every file again.
    fsModuleCache: true,
  },
});

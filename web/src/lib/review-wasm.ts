import initReview from "./review.wasm?init";

export type ReviewWasm = {
  memory: WebAssembly.Memory;
  reserve(len: number): number;
  out_ptr(): number;
  out_len(): number;
  numeric(len: number): number;
  compare(refLen: number, len: number): number;
  safe_html(len: number): number;
  scan_issues(refLen: number, totalLen: number, isCode: number): number;
};

export const encoder = new TextEncoder();
export const decoder = new TextDecoder();

let wasm: ReviewWasm | null = null;

export const reviewReady = initReview()
  .then(({ exports }) => {
    wasm = exports as unknown as ReviewWasm;
    return true;
  })
  .catch(() => false);

export function getWasm(): ReviewWasm | null {
  return wasm;
}

export function encodeSingle(w: ReviewWasm, s: string): number {
  const maxBytes = s.length * 3;
  const ptr = w.reserve(maxBytes);
  if (!ptr) return -1;
  return encoder.encodeInto(s, new Uint8Array(w.memory.buffer, ptr, maxBytes)).written;
}

export function encodePair(w: ReviewWasm, a: string, b: string): { lenA: number; total: number } | null {
  const maxBytes = (a.length + b.length) * 3;
  const ptr = w.reserve(maxBytes);
  if (!ptr) return null;
  const buf = new Uint8Array(w.memory.buffer, ptr, maxBytes);
  const ra = encoder.encodeInto(a, buf);
  const rb = encoder.encodeInto(b, buf.subarray(ra.written));
  return { lenA: ra.written, total: ra.written + rb.written };
}

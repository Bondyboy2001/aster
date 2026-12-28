import { describe, expect, it, vi } from "vitest";
import { receiveHandoff } from "./handoff";

function makeFakeWindow(href: string, opener: { postMessage: ReturnType<typeof vi.fn> } | null) {
  const listeners = new Set<(e: MessageEvent) => void>();
  const replaceState = vi.fn();
  const win = {
    location: { href },
    history: { replaceState },
    opener,
    addEventListener: vi.fn((type: string, fn: (e: MessageEvent) => void) => {
      if (type === "message") listeners.add(fn);
    }),
    removeEventListener: vi.fn((type: string, fn: (e: MessageEvent) => void) => {
      if (type === "message") listeners.delete(fn);
    }),
  };
  const dispatch = (source: unknown, data: unknown) => {
    for (const fn of [...listeners]) fn({ source, data } as MessageEvent);
  };
  return { win: win as unknown as Window, replaceState, dispatch, listeners };
}

describe("receiveHandoff", () => {
  it("does nothing without ?import=1", () => {
    const opener = { postMessage: vi.fn() };
    const { win, replaceState } = makeFakeWindow("http://localhost:7070/", opener);
    const onFile = vi.fn();
    receiveHandoff({ onFile, onError: vi.fn() }, win);
    expect(opener.postMessage).not.toHaveBeenCalled();
    expect(replaceState).not.toHaveBeenCalled();
  });

  it("cleans ?import=1, signals readiness, and receives a PDF from opener", async () => {
    const opener = { postMessage: vi.fn() };
    const { win, replaceState, dispatch, listeners } = makeFakeWindow("http://localhost:7070/?import=1", opener);
    const onLoading = vi.fn();
    const onFile = vi.fn();
    const onError = vi.fn();

    receiveHandoff({ onLoading, onFile, onError }, win);

    expect(replaceState).toHaveBeenCalledWith(null, "", "/");
    expect(opener.postMessage).toHaveBeenCalledWith({ type: "aster-ready" }, "*");

    // Messages from other sources are ignored.
    dispatch({}, { type: "aster-import", name: "evil.pdf", bytes: new Uint8Array([1, 2]).buffer });
    expect(onFile).not.toHaveBeenCalled();

    dispatch(opener, { type: "aster-loading", name: "Notes.pdf" });
    expect(onLoading).toHaveBeenCalledWith("Notes.pdf");

    const bytes = new Uint8Array([0x25, 0x50, 0x44, 0x46]).buffer;
    dispatch(opener, { type: "aster-import", name: "Notes", bytes });
    expect(onFile).toHaveBeenCalledTimes(1);
    const file = onFile.mock.calls[0][0] as File;
    expect(file.name).toBe("Notes.pdf");
    expect(file.type).toBe("application/pdf");
    expect(new Uint8Array(await file.arrayBuffer())).toEqual(new Uint8Array([0x25, 0x50, 0x44, 0x46]));
    expect(listeners.size).toBe(0);
    expect(onError).not.toHaveBeenCalled();
  });

  it("surfaces opener errors and stops listening", () => {
    const opener = { postMessage: vi.fn() };
    const { win, dispatch, listeners } = makeFakeWindow("http://localhost:7070/?import=1", opener);
    const onError = vi.fn();

    receiveHandoff({ onFile: vi.fn(), onError }, win);
    dispatch(opener, { type: "aster-import-error", message: "Download failed" });

    expect(onError).toHaveBeenCalledWith("Download failed");
    expect(listeners.size).toBe(0);
  });
});

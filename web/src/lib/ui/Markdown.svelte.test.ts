// @vitest-environment jsdom
import { flushSync, mount, unmount } from "svelte";
import { expect, it, vi } from "vitest";
import Markdown from "./Markdown.svelte";

it("renders a completed jump immediately and cancels the pending loading frame", async () => {
  const request = vi.fn(() => 42);
  const cancel = vi.fn();
  vi.stubGlobal("requestAnimationFrame", request);
  vi.stubGlobal("cancelAnimationFrame", cancel);
  const target = document.createElement("div");
  const props = $state<{ page: number; text: string; figBase: string | null; streaming: boolean }>({
    page: 1, text: "# First", figBase: "/fig/1/", streaming: false,
  });
  const component = mount(Markdown, { target, props });
  try {
    flushSync();
    expect(target.querySelector("h1")?.textContent).toBe("First");
    flushSync(() => {
      props.page = 500;
      props.text = "";
      props.figBase = null;
    });
    expect(request).toHaveBeenCalledTimes(1);
    flushSync(() => {
      props.text = "# Destination";
      props.figBase = "/fig/500/";
    });
    expect(cancel).toHaveBeenCalledWith(42);
    expect(target.querySelector("h1")?.textContent).toBe("Destination");
    flushSync(() => {
      props.streaming = true;
      props.text = "# Partial";
    });
    expect(request).toHaveBeenCalledTimes(2);
    expect(target.querySelector("h1")?.textContent).toBe("Destination");
  } finally {
    await unmount(component);
    vi.unstubAllGlobals();
  }
});

it("keeps host empty while hidden streaming markup arrives, then draws on the first visible text", async () => {
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => frames.push(cb));
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  const flushFrame = () => frames.splice(0).forEach((cb) => cb(performance.now()));
  const target = document.createElement("div");
  const props = $state<{ page: number; text: string; figBase: string | null; streaming: boolean }>({
    page: 2,
    text: '<div data-bbox="0 0 10 10" data-label="Page-Header">2</div>',
    figBase: null,
    streaming: true,
  });
  const component = mount(Markdown, { target, props });
  try {
    flushSync();
    flushFrame();
    const host = target.querySelector(".markdown")!;
    expect(host.hasChildNodes()).toBe(false);

    // Even past 512 bytes of hidden markup, the first visible token draws without 90ms throttle.
    flushSync(() => {
      props.text += `<div data-label="Image">${"x".repeat(600)}</div>`;
    });
    flushFrame();
    expect(host.hasChildNodes()).toBe(false);

    flushSync(() => {
      props.text += '<div data-label="Text"><p>Hello</p></div>';
    });
    expect(frames.length).toBe(1);
    flushFrame();
    expect(host.textContent?.trim()).toBe("Hello");
  } finally {
    await unmount(component);
    vi.unstubAllGlobals();
  }
});

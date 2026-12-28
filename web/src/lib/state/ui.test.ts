import { describe, expect, it } from "vitest";
import { Ui } from "./ui.svelte";

describe("the question dialog", () => {
  it("goes once answered", async () => {
    const ui = new Ui();
    const answer = ui.choose({ title: "Delete Rough paths.pdf?", ok: "Delete", danger: true });
    expect(ui.question?.title).toBe("Delete Rough paths.pdf?");
    ui.question!.answer("ok");
    expect(ui.question).toBeNull();
    await expect(answer).resolves.toBe("ok");
  });

  it("a new question dismisses the one showing", async () => {
    const ui = new Ui();
    const first = ui.choose({ title: "One", ok: "OK" });
    const second = ui.choose({ title: "Two", ok: "OK" });
    await expect(first).resolves.toBeNull();
    expect(ui.question?.title).toBe("Two");
    ui.question!.answer(null);
    await expect(second).resolves.toBeNull();
    expect(ui.question).toBeNull();
  });
});

describe("toasts", () => {
  it("marks an error as one", () => {
    const ui = new Ui();
    ui.notify("Saved.", "/notes/a.md");
    ui.fail("Disk full");
    expect(ui.toasts.map(({ text, error }) => ({ text, error }))).toEqual([
      { text: "Saved.", error: undefined },
      { text: "Disk full", error: true },
    ]);
  });
});

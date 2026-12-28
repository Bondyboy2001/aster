// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { forget, lastDoc, lastPage, setLastDoc, setLastPage } from "./place";

beforeEach(() => localStorage.clear());

describe("place", () => {
  it("remembers the document open last and each document's page", () => {
    expect(lastDoc()).toBeNull();
    expect(lastPage("a")).toBe(1);
    setLastDoc("a");
    setLastPage("a", 40);
    setLastPage("b", 3);
    expect(lastDoc()).toBe("a");
    expect(lastPage("a")).toBe(40);
    expect(lastPage("b")).toBe(3);
  });

  it("forgets a deleted document", () => {
    setLastDoc("a");
    setLastPage("a", 40);
    setLastPage("b", 3);
    forget("a");
    expect(lastDoc()).toBeNull();
    expect(lastPage("a")).toBe(1);
    expect(lastPage("b")).toBe(3);
  });

  it("copes with junk in storage", () => {
    localStorage.setItem("aster:place", "{not json");
    expect(lastDoc()).toBeNull();
    localStorage.setItem("aster:place", JSON.stringify({ doc: 3, pages: { a: -2, b: "x" } }));
    expect(lastDoc()).toBeNull();
    expect(lastPage("a")).toBe(1);
    expect(lastPage("b")).toBe(1);
  });
});

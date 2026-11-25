import { beforeEach, describe, expect, it, vi } from "vitest";

let selection: typeof import("./selection");

beforeEach(async () => {
  vi.resetModules();
  selection = await import("./selection");
});

describe("selection store", () => {
  it("starts empty", () => {
    expect(selection.selected().size).toBe(0);
  });

  it("toggles ids on and off", () => {
    selection.toggle("a");
    expect([...selection.selected()]).toEqual(["a"]);
    selection.toggle("b");
    expect([...selection.selected()].sort()).toEqual(["a", "b"]);
    selection.toggle("a");
    expect([...selection.selected()]).toEqual(["b"]);
  });

  it("sets many ids at once", () => {
    selection.setMany(["a", "b", "c"], true);
    expect([...selection.selected()].sort()).toEqual(["a", "b", "c"]);
    selection.setMany(["b", "missing"], false);
    expect([...selection.selected()].sort()).toEqual(["a", "c"]);
  });

  it("clears every id", () => {
    selection.setMany(["a", "b"], true);
    selection.clear();
    expect(selection.selected().size).toBe(0);
  });

  it("prunes ids that no longer exist", () => {
    selection.setMany(["a", "b", "c"], true);
    selection.prune(new Set(["a", "c"]));
    expect([...selection.selected()].sort()).toEqual(["a", "c"]);
  });

  it("keeps the same set when nothing is pruned", () => {
    selection.setMany(["a", "b"], true);
    const before = selection.selected();
    selection.prune(new Set(["a", "b"]));
    expect(selection.selected()).toBe(before);
  });
});

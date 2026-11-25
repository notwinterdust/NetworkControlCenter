import { beforeEach, describe, expect, it, vi } from "vitest";

let ui: typeof import("./ui");

beforeEach(async () => {
  vi.resetModules();
  ui = await import("./ui");
});

describe("ui store", () => {
  it("stores the filter text", () => {
    ui.setFilterText("fire");
    expect(ui.filterText()).toBe("fire");
  });

  it("starts sorted by descending download rate", () => {
    expect(ui.sort()).toEqual({ column: "down", dir: "desc" });
  });

  it("flips the direction when the same column is clicked", () => {
    ui.setSort("down");
    expect(ui.sort()).toEqual({ column: "down", dir: "asc" });
    ui.setSort("down");
    expect(ui.sort()).toEqual({ column: "down", dir: "desc" });
  });

  it("starts ascending for name and descending for other columns", () => {
    ui.setSort("name");
    expect(ui.sort()).toEqual({ column: "name", dir: "asc" });
    ui.setSort("pid");
    expect(ui.sort()).toEqual({ column: "pid", dir: "desc" });
    ui.setSort("name");
    expect(ui.sort()).toEqual({ column: "name", dir: "asc" });
  });

  it("keeps at most five notices", () => {
    for (let i = 0; i < 7; i += 1) {
      ui.pushNotice({ level: "info", message: `notice ${i}`, ts_ms: i });
    }
    expect(ui.notices().map((notice) => notice.message)).toEqual([
      "notice 2",
      "notice 3",
      "notice 4",
      "notice 5",
      "notice 6",
    ]);
  });

  it("dismisses a notice by index", () => {
    ui.pushNotice({ level: "info", message: "a", ts_ms: 1 });
    ui.pushNotice({ level: "warning", message: "b", ts_ms: 2 });
    ui.dismissNotice(0);
    expect(ui.notices().map((notice) => notice.message)).toEqual(["b"]);
  });

  it("runs a command with the busy flag set", async () => {
    let resolve!: (value: string) => void;
    const pending = new Promise<string>((done) => {
      resolve = done;
    });

    const run = ui.runCommand(() => pending);
    expect(ui.busy()).toBe(true);

    resolve("done");
    await expect(run).resolves.toBe("done");
    expect(ui.busy()).toBe(false);
  });

  it("reports command failures as an error notice", async () => {
    const result = await ui.runCommand(() => {
      throw { code: "permission_denied", message: "not allowed" };
    });

    expect(result).toBeUndefined();
    expect(ui.busy()).toBe(false);
    expect(ui.notices()).toHaveLength(1);
    expect(ui.notices()[0]).toMatchObject({
      level: "error",
      message: "permission_denied: not allowed",
    });
  });

  it("wraps non-structured errors as internal", async () => {
    await ui.runCommand(() => {
      throw new Error("boom");
    });

    expect(ui.notices()[0]?.message).toBe("internal: Error: boom");
  });
});

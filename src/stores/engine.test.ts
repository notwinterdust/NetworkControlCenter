import { beforeEach, describe, expect, it, vi } from "vitest";

import { processView, snapshot } from "../test/fixtures";

let engine: typeof import("./engine");
let selection: typeof import("./selection");

beforeEach(async () => {
  vi.resetModules();
  engine = await import("./engine");
  selection = await import("./selection");
  selection.clear();
});

describe("engine store", () => {
  it("starts with no data and a connecting link", () => {
    expect(engine.state.connection).toEqual({ kind: "connecting" });
    expect(engine.state.seq).toBe(-1);
    expect(engine.state.processes).toEqual([]);
    expect(engine.state.settings).toBeNull();
  });

  it("applies a snapshot", () => {
    const process = processView({ id: "p1", pid: 11, name: "curl" });
    engine.applySnapshot(
      snapshot({
        seq: 4,
        processes: [process],
        rules: [],
        safe_mode: true,
      }),
    );

    expect(engine.state.seq).toBe(4);
    expect(engine.state.processes).toEqual([process]);
    expect(engine.state.safeMode).toBe(true);
    expect(engine.state.daemon?.mode).toBe("daemon");
  });

  it("ignores stale or duplicated snapshots", () => {
    engine.applySnapshot(
      snapshot({ seq: 4, processes: [processView({ id: "p1", name: "kept" })] }),
    );
    engine.applySnapshot(
      snapshot({ seq: 3, processes: [processView({ id: "p2", name: "stale" })] }),
    );
    engine.applySnapshot(
      snapshot({ seq: 4, processes: [processView({ id: "p3", name: "duplicate" })] }),
    );

    expect(engine.state.seq).toBe(4);
    expect(engine.state.processes.map((p) => p.name)).toEqual(["kept"]);
  });

  it("always accepts sequence zero", () => {
    engine.applySnapshot(snapshot({ seq: 4 }));
    engine.applySnapshot(snapshot({ seq: 0, safe_mode: true }));

    expect(engine.state.seq).toBe(0);
    expect(engine.state.safeMode).toBe(true);
  });

  it("prunes selections for exited processes", () => {
    engine.applySnapshot(
      snapshot({
        seq: 1,
        processes: [processView({ id: "keep" }), processView({ id: "gone" })],
      }),
    );
    selection.setMany(["keep", "gone"], true);

    engine.applySnapshot(
      snapshot({ seq: 2, processes: [processView({ id: "keep" })] }),
    );

    expect([...selection.selected()]).toEqual(["keep"]);
  });

  it("records connection state", () => {
    engine.setConnection({ kind: "connected" });
    expect(engine.state.connection).toEqual({ kind: "connected" });

    engine.setConnection({
      kind: "version_mismatch",
      daemon_protocol: 1,
      app_protocol: 2,
    });
    expect(engine.state.connection).toEqual({
      kind: "version_mismatch",
      daemon_protocol: 1,
      app_protocol: 2,
    });
  });
});

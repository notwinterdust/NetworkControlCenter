import { describe, expect, it } from "vitest";

import { processView } from "../test/fixtures";
import { filterProcesses } from "./filter";

const list = [
  processView({ id: "1:1", pid: 10, name: "Firefox", exe: "/usr/lib/firefox" }),
  processView({ id: "2:1", pid: 20, name: "curl", exe: null }),
  processView({ id: "3:1", pid: 30, name: "node", exe: "/usr/bin/node" }),
];

describe("filterProcesses", () => {
  it("returns the same list for empty or whitespace-only input", () => {
    expect(filterProcesses(list, "")).toBe(list);
    expect(filterProcesses(list, "   ")).toBe(list);
  });

  it("matches names case-insensitively", () => {
    expect(filterProcesses(list, "FIRE").map((p) => p.pid)).toEqual([10]);
  });

  it("matches executable paths", () => {
    expect(filterProcesses(list, "/usr/bin/").map((p) => p.pid)).toEqual([30]);
  });

  it("matches pid digits", () => {
    expect(filterProcesses(list, "20").map((p) => p.pid)).toEqual([20]);
  });

  it("tolerates a missing executable path", () => {
    expect(filterProcesses(list, "curl").map((p) => p.pid)).toEqual([20]);
  });

  it("returns an empty list when nothing matches", () => {
    expect(filterProcesses(list, "does-not-exist")).toEqual([]);
  });

  it("supports multi-token AND matching and negation", () => {
    expect(filterProcesses(list, "/usr/ -firefox").map((p) => p.pid)).toEqual([30]);
    expect(filterProcesses(list, "node pid:30").map((p) => p.pid)).toEqual([30]);
  });

  it("supports stateFilter", () => {
    const withTraffic = [
      processView({ id: "1:1", pid: 10, name: "a", down_bytes_per_sec: 100 }),
      processView({ id: "2:1", pid: 20, name: "b", block_state: { kind: "blocked" } }),
    ];
    expect(filterProcesses(withTraffic, "", "active").map((p) => p.pid)).toEqual([10]);
    expect(filterProcesses(withTraffic, "", "blocked").map((p) => p.pid)).toEqual([20]);
    expect(filterProcesses(withTraffic, "", "allowed").map((p) => p.pid)).toEqual([10]);
  });
});

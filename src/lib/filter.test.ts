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
});

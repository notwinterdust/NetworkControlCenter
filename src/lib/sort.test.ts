import { describe, expect, it } from "vitest";

import { processView } from "../test/fixtures";
import { sortProcesses } from "./sort";

describe("sortProcesses", () => {
  it("sorts by name case-insensitively", () => {
    const list = [
      processView({ id: "b", pid: 2, name: "bravo" }),
      processView({ id: "a", pid: 1, name: "Alpha" }),
    ];
    expect(
      sortProcesses(list, { column: "name", dir: "asc" }).map((p) => p.name),
    ).toEqual(["Alpha", "bravo"]);
  });

  it("sorts entries without an executable last for equal names", () => {
    const list = [
      processView({ id: "a", pid: 1, name: "same", exe: null }),
      processView({ id: "b", pid: 2, name: "same", exe: "/bin/same" }),
    ];
    expect(
      sortProcesses(list, { column: "name", dir: "asc" }).map((p) => p.id),
    ).toEqual(["b", "a"]);
  });

  it("sorts numeric columns in both directions", () => {
    const list = [
      processView({ id: "a", pid: 1, up_bytes_per_sec: 30, down_bytes_per_sec: 5 }),
      processView({ id: "b", pid: 2, up_bytes_per_sec: 10, down_bytes_per_sec: 20 }),
      processView({ id: "c", pid: 3, up_bytes_per_sec: 20, down_bytes_per_sec: 10 }),
    ];
    expect(
      sortProcesses(list, { column: "up", dir: "asc" }).map((p) => p.id),
    ).toEqual(["b", "c", "a"]);
    expect(
      sortProcesses(list, { column: "down", dir: "desc" }).map((p) => p.id),
    ).toEqual(["b", "c", "a"]);
  });

  it("sorts totals by their own fields", () => {
    const list = [
      processView({ id: "a", pid: 1, total_up_bytes: 1, total_down_bytes: 30 }),
      processView({ id: "b", pid: 2, total_up_bytes: 20, total_down_bytes: 10 }),
    ];
    expect(
      sortProcesses(list, { column: "total_up", dir: "desc" }).map((p) => p.id),
    ).toEqual(["b", "a"]);
    expect(
      sortProcesses(list, { column: "total_down", dir: "desc" }).map((p) => p.id),
    ).toEqual(["a", "b"]);
  });

  it("ranks block states allowed < pending < blocked < failed", () => {
    const list = [
      processView({ id: "failed", pid: 1, block_state: { kind: "failed", message: "x" } }),
      processView({ id: "blocked", pid: 2, block_state: { kind: "blocked" } }),
      processView({ id: "allowed", pid: 3, block_state: { kind: "allowed" } }),
      processView({ id: "pending", pid: 4, block_state: { kind: "pending" } }),
    ];
    expect(
      sortProcesses(list, { column: "state", dir: "asc" }).map((p) => p.id),
    ).toEqual(["allowed", "pending", "blocked", "failed"]);
  });

  it("breaks ties by pid ascending even when descending", () => {
    const list = [
      processView({ id: "high", pid: 9, name: "same", exe: "/bin/same" }),
      processView({ id: "low", pid: 2, name: "same", exe: "/bin/same" }),
    ];
    expect(
      sortProcesses(list, { column: "name", dir: "desc" }).map((p) => p.id),
    ).toEqual(["low", "high"]);
  });

  it("does not mutate the input list", () => {
    const list = [
      processView({ id: "a", pid: 2 }),
      processView({ id: "b", pid: 1 }),
    ];
    const copy = [...list];
    sortProcesses(list, { column: "pid", dir: "asc" });
    expect(list).toEqual(copy);
  });
});

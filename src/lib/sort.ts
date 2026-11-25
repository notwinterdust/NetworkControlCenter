import type { ProcessView } from "../bindings/ProcessView";

export type SortColumn = "name" | "pid" | "up" | "down" | "total_up" | "total_down" | "state";

export interface SortSpec {
  column: SortColumn;
  dir: "asc" | "desc";
}

const STATE_RANK: Record<ProcessView["block_state"]["kind"], number> = {
  allowed: 0,
  pending: 1,
  blocked: 2,
  failed: 3,
};

function compare(a: ProcessView, b: ProcessView, column: SortColumn): number {
  switch (column) {
    case "name": {
      const byName = a.name.localeCompare(b.name, undefined, { sensitivity: "base" });
      if (byName !== 0) {
        return byName;
      }
      // Equal names: entries without an executable path sort last.
      if (a.exe === null && b.exe !== null) {
        return 1;
      }
      if (a.exe !== null && b.exe === null) {
        return -1;
      }
      return 0;
    }
    case "pid":
      return a.pid - b.pid;
    case "up":
      return a.up_bytes_per_sec - b.up_bytes_per_sec;
    case "down":
      return a.down_bytes_per_sec - b.down_bytes_per_sec;
    case "total_up":
      return a.total_up_bytes - b.total_up_bytes;
    case "total_down":
      return a.total_down_bytes - b.total_down_bytes;
    case "state":
      return STATE_RANK[a.block_state.kind] - STATE_RANK[b.block_state.kind];
  }
}

export function sortProcesses(list: ProcessView[], spec: SortSpec): ProcessView[] {
  const factor = spec.dir === "asc" ? 1 : -1;
  const sorted = [...list];
  sorted.sort((a, b) => {
    const primary = compare(a, b, spec.column);
    if (primary !== 0) {
      return primary * factor;
    }
    return a.pid - b.pid;
  });
  return sorted;
}

import type { ProcessView } from "../bindings/ProcessView";

export type StateFilter = "all" | "active" | "blocked" | "allowed";

function matchesToken(p: ProcessView, token: string): boolean {
  if (token.startsWith("pid:")) {
    const q = token.slice(4);
    return q === "" || String(p.pid).includes(q);
  }
  if (token.startsWith("state:")) {
    const q = token.slice(6);
    return p.block_state.kind === q;
  }
  if (token === "active") {
    return p.up_bytes_per_sec > 0 || p.down_bytes_per_sec > 0;
  }
  const haystack = `${p.name} ${p.exe ?? ""} ${p.pid} ${p.block_state.kind}`.toLowerCase();
  return haystack.includes(token);
}

export function filterProcesses(
  list: ProcessView[],
  text: string,
  stateFilter: StateFilter = "all",
): ProcessView[] {
  const trimmed = text.trim().toLowerCase();
  if (trimmed === "" && stateFilter === "all") {
    return list;
  }
  const tokens = trimmed === "" ? [] : trimmed.split(/\s+/);

  return list.filter((p) => {
    if (stateFilter === "active" && p.up_bytes_per_sec === 0 && p.down_bytes_per_sec === 0) {
      return false;
    }
    if (stateFilter === "blocked" && p.block_state.kind !== "blocked") {
      return false;
    }
    if (stateFilter === "allowed" && p.block_state.kind !== "allowed") {
      return false;
    }
    for (const raw of tokens) {
      if ((raw.startsWith("!") || raw.startsWith("-")) && raw.length > 1) {
        if (matchesToken(p, raw.slice(1))) return false;
      } else if (!matchesToken(p, raw)) {
        return false;
      }
    }
    return true;
  });
}

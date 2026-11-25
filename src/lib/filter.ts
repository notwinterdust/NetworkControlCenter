import type { ProcessView } from "../bindings/ProcessView";

export function filterProcesses(list: ProcessView[], text: string): ProcessView[] {
  const needle = text.trim().toLowerCase();
  if (needle === "") {
    return list;
  }
  return list.filter((p) => `${p.name} ${p.exe ?? ""} ${p.pid}`.toLowerCase().includes(needle));
}

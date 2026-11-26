import { createSignal } from "solid-js";

import type { Notice } from "../bindings/Notice";
import type { StateFilter } from "../lib/filter";
import type { SortColumn, SortSpec } from "../lib/sort";
import { describe, toApiError } from "../api/errors";

export type UiNotice = Notice;

const MAX_NOTICES = 5;

const [filterText, setFilterTextSignal] = createSignal("");
const [stateFilter, setStateFilterSignal] = createSignal<StateFilter>("all");
const [sort, setSortSignal] = createSignal<SortSpec>({ column: "down", dir: "desc" });
const [notices, setNotices] = createSignal<UiNotice[]>([]);
const [busy, setBusy] = createSignal(false);

export { filterText, stateFilter, sort, notices, busy };

export function setFilterText(value: string): void {
  setFilterTextSignal(value);
}

export function setStateFilter(value: StateFilter): void {
  setStateFilterSignal(value);
}

/** Same column flips the direction; a new column starts ascending for `name`, descending otherwise. */
export function setSort(column: SortColumn): void {
  setSortSignal((prev) => {
    if (prev.column === column) {
      return { column, dir: prev.dir === "asc" ? "desc" : "asc" };
    }
    return { column, dir: column === "name" ? "asc" : "desc" };
  });
}

export function pushNotice(notice: Notice): void {
  setNotices((prev) => {
    const next = [...prev, notice];
    return next.length > MAX_NOTICES ? next.slice(next.length - MAX_NOTICES) : next;
  });
}

export function dismissNotice(index: number): void {
  setNotices((prev) => prev.filter((_, i) => i !== index));
}

/**
 * Runs a command with the busy flag set, reporting failures as a notice.
 * Every button handler goes through this helper.
 */
export async function runCommand<T>(fn: () => Promise<T>): Promise<T | undefined> {
  setBusy(true);
  try {
    return await fn();
  } catch (e) {
    pushNotice({ level: "error", message: describe(toApiError(e)), ts_ms: Date.now() });
    return undefined;
  } finally {
    setBusy(false);
  }
}

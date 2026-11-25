import { createSignal } from "solid-js";

const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set<string>());

/** Ids (`ProcessView.id`) of the currently selected processes. */
export { selected };

export function toggle(id: string): void {
  setSelected((prev) => {
    const next = new Set(prev);
    if (next.has(id)) {
      next.delete(id);
    } else {
      next.add(id);
    }
    return next;
  });
}

export function setMany(ids: string[], on: boolean): void {
  setSelected((prev) => {
    const next = new Set(prev);
    for (const id of ids) {
      if (on) {
        next.add(id);
      } else {
        next.delete(id);
      }
    }
    return next;
  });
}

export function clear(): void {
  setSelected(new Set<string>());
}

/** Drops selected ids that no longer exist, so exited processes are never kept. */
export function prune(existingIds: Set<string>): void {
  setSelected((prev) => {
    let changed = false;
    const next = new Set<string>();
    for (const id of prev) {
      if (existingIds.has(id)) {
        next.add(id);
      } else {
        changed = true;
      }
    }
    return changed ? next : prev;
  });
}

import { For, Show, createEffect } from "solid-js";

import { filterProcesses } from "../lib/filter";
import { sortProcesses, type SortColumn } from "../lib/sort";
import { state } from "../stores/engine";
import { selected, setMany } from "../stores/selection";
import { filterText, setSort, sort, stateFilter } from "../stores/ui";
import { ProcessRow } from "./ProcessRow";

const HEADERS: ReadonlyArray<{ column: SortColumn; label: string }> = [
  { column: "name", label: "Name" },
  { column: "pid", label: "PID" },
  { column: "up", label: "Up" },
  { column: "down", label: "Down" },
  { column: "total_up", label: "Total up" },
  { column: "total_down", label: "Total down" },
  { column: "state", label: "State" },
];

export function ProcessTable() {
  let headCheckbox: HTMLInputElement | undefined;

  const visible = () =>
    sortProcesses(filterProcesses(state.processes, filterText(), stateFilter()), sort());
  const allSelected = () => {
    const list = visible();
    return list.length > 0 && list.every((p) => selected().has(p.id));
  };
  const someSelected = () => visible().some((p) => selected().has(p.id)) && !allSelected();

  createEffect(() => {
    if (headCheckbox !== undefined) {
      headCheckbox.indeterminate = someSelected();
    }
  });

  const toggleAll = (checked: boolean) => {
    setMany(
      visible().map((p) => p.id),
      checked,
    );
  };

  return (
    <>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>
                <input
                  ref={(el) => {
                    headCheckbox = el;
                  }}
                  type="checkbox"
                  checked={allSelected()}
                  onChange={(event) => toggleAll(event.currentTarget.checked)}
                />
              </th>
              <For each={HEADERS}>
                {(header) => (
                  <th>
                    <button type="button" onClick={() => setSort(header.column)}>
                      {header.label}
                    </button>
                  </th>
                )}
              </For>
            </tr>
          </thead>
          <tbody>
            <For each={visible()}>{(p) => <ProcessRow p={p} />}</For>
          </tbody>
        </table>
        <Show when={visible().length === 0}>
          <p class="empty-state">No processes match.</p>
        </Show>
      </div>
    </>
  );
}

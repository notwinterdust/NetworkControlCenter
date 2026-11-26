import { Show } from "solid-js";

import type { StateFilter } from "../lib/filter";
import { filterText, setFilterText, setStateFilter, stateFilter } from "../stores/ui";

export function FilterInput() {
  return (
    <div class="filter-group">
      <div class="filter-box">
        <input
          type="search"
          placeholder="Filter: name, path, pid, -exclude, state:blocked, active"
          value={filterText()}
          onInput={(event) => setFilterText(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && filterText() !== "") {
              setFilterText("");
            }
          }}
        />
        <Show when={filterText() !== ""}>
          <button
            type="button"
            class="filter-clear"
            title="Clear filter (Esc)"
            onClick={() => setFilterText("")}
          >
            x
          </button>
        </Show>
      </div>
      <select
        aria-label="Filter by state"
        value={stateFilter()}
        onChange={(event) => setStateFilter(event.currentTarget.value as StateFilter)}
      >
        <option value="all">All states</option>
        <option value="active">Active traffic</option>
        <option value="blocked">Blocked only</option>
        <option value="allowed">Allowed only</option>
      </select>
    </div>
  );
}

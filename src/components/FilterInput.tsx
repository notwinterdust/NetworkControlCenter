import { filterText, setFilterText } from "../stores/ui";

export function FilterInput() {
  return (
    <input
      type="search"
      placeholder="Filter by name, path or PID"
      value={filterText()}
      onInput={(event) => setFilterText(event.currentTarget.value)}
    />
  );
}

import { createSignal } from "solid-js";

import { blockProcesses, unblockProcesses } from "../api/commands";
import type { ApiError } from "../bindings/ApiError";
import type { BatchResult } from "../bindings/BatchResult";
import { toKey } from "../lib/keys";
import { state } from "../stores/engine";
import { clear, selected } from "../stores/selection";
import { busy, pushNotice, runCommand } from "../stores/ui";

export function BulkActionBar() {
  const [includeDescendants, setIncludeDescendants] = createSignal(true);

  const selectedViews = () => state.processes.filter((p) => selected().has(p.id));
  const disabled = () => selected().size === 0 || busy() || state.connection.kind !== "connected";

  const handleBatch = (result: BatchResult) => {
    const failures: ApiError[] = result.items.flatMap((item) =>
      item.outcome.kind === "failed" ? [item.outcome.error] : [],
    );
    if (failures.length > 0) {
      const first = failures[0];
      pushNotice({
        level: "warning",
        message: `${failures.length} of ${result.items.length} failed: ${first.message}`,
        ts_ms: Date.now(),
      });
      return;
    }
    clear();
  };

  const block = async () => {
    const keys = selectedViews().map(toKey);
    const result = await runCommand(() =>
      blockProcesses({ keys, include_descendants: includeDescendants() }),
    );
    if (result !== undefined) {
      handleBatch(result);
    }
  };

  const unblock = async () => {
    const keys = selectedViews().map(toKey);
    const result = await runCommand(() => unblockProcesses({ keys }));
    if (result !== undefined) {
      handleBatch(result);
    }
  };

  return (
    <section>
      <span>{selected().size} selected</span>
      <button type="button" disabled={disabled()} onClick={block}>
        Block selected
      </button>
      <button type="button" disabled={disabled()} onClick={unblock}>
        Unblock selected
      </button>
      <label>
        <input
          type="checkbox"
          checked={includeDescendants()}
          onChange={(event) => setIncludeDescendants(event.currentTarget.checked)}
        />
        Include child processes
      </label>
      <button type="button" disabled={selected().size === 0} onClick={clear}>
        Clear selection
      </button>
    </section>
  );
}

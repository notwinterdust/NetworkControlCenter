import { open } from "@tauri-apps/plugin-dialog";
import { createSignal } from "solid-js";

import { addExecutableRule } from "../api/commands";
import type { PathMatchMode } from "../bindings/PathMatchMode";
import { busy, runCommand } from "../stores/ui";

const NOTE_MAX = 200;

function fileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1];
}

export function AddExecutableRuleForm() {
  const [path, setPath] = createSignal("");
  const [mode, setMode] = createSignal<PathMatchMode>("exact_path");
  const [includeDescendants, setIncludeDescendants] = createSignal(true);
  const [note, setNote] = createSignal("");

  const browse = async () => {
    const picked = await open({ multiple: false, directory: false });
    if (typeof picked === "string") {
      setPath(mode() === "file_name" ? fileName(picked) : picked);
    }
  };

  const add = async () => {
    const value = path().trim();
    if (value === "") return;
    const trimmedNote = note().trim();
    const created = await runCommand(() =>
      addExecutableRule({
        path: value,
        mode: mode(),
        include_descendants: includeDescendants(),
        note: trimmedNote === "" ? null : trimmedNote,
      }),
    );
    if (created !== undefined) {
      setPath("");
      setNote("");
      setIncludeDescendants(true);
    }
  };

  return (
    <fieldset>
      <legend>Add executable rule</legend>

      {/* Title row */}
      <div class="add-rule-title">Add Executable Rule</div>

      {/* Grid form */}
      <div class="add-rule-grid">
        <label>Path</label>
        <input
          type="text"
          value={path()}
          placeholder="/usr/bin/app"
          onInput={(e) => setPath(e.currentTarget.value)}
        />

        <label>Match</label>
        <select value={mode()} onChange={(e) => setMode(e.currentTarget.value as PathMatchMode)}>
          <option value="exact_path">exact path</option>
          <option value="file_name">file name</option>
        </select>

        <label>Note</label>
        <input
          type="text"
          maxLength={NOTE_MAX}
          placeholder="optional"
          value={note()}
          onInput={(e) => setNote(e.currentTarget.value)}
        />
      </div>

      {/* Action row */}
      <div class="add-rule-actions">
        <div class="add-rule-checks">
          <label>
            <input
              type="checkbox"
              checked={includeDescendants()}
              onChange={(e) => setIncludeDescendants(e.currentTarget.checked)}
            />
            Include children
          </label>
        </div>
        <button type="button" onClick={() => void browse()}>Browse</button>
        <button type="button" disabled={path().trim() === "" || busy()} onClick={() => void add()}>
          Add rule
        </button>
      </div>
    </fieldset>
  );
}

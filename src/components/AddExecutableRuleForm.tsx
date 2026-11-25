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
    if (value === "") {
      return;
    }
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
      <label>
        Path or file name:{" "}
        <input type="text" value={path()} onInput={(event) => setPath(event.currentTarget.value)} />
      </label>{" "}
      <button type="button" onClick={() => void browse()}>
        Browse
      </button>{" "}
      <label>
        Match:{" "}
        <select value={mode()} onChange={(event) => setMode(event.currentTarget.value as PathMatchMode)}>
          <option value="exact_path">exact_path</option>
          <option value="file_name">file_name</option>
        </select>
      </label>{" "}
      <label>
        <input
          type="checkbox"
          checked={includeDescendants()}
          onChange={(event) => setIncludeDescendants(event.currentTarget.checked)}
        />
        Include children
      </label>{" "}
      <label>
        Note:{" "}
        <input
          type="text"
          maxLength={NOTE_MAX}
          value={note()}
          onInput={(event) => setNote(event.currentTarget.value)}
        />
      </label>{" "}
      <button type="button" disabled={path().trim() === "" || busy()} onClick={() => void add()}>
        Add
      </button>
    </fieldset>
  );
}

import type { ProcessView } from "../bindings/ProcessView";
import { formatBytes, formatRate } from "../lib/format";
import { reasonLabel } from "../lib/keys";
import { state } from "../stores/engine";
import { selected, toggle } from "../stores/selection";

export function ProcessRow(props: { p: ProcessView }) {
  const checked = () => selected().has(props.p.id);

  const stateCell = () => {
    const block = props.p.block_state;
    switch (block.kind) {
      case "allowed":
        return "Allowed";
      case "pending":
        return "Blocking...";
      case "blocked":
        return (
          <>
            Blocked{" "}
            <small>{props.p.reasons.map((reason) => reasonLabel(reason, state.rules)).join(", ")}</small>
          </>
        );
      case "failed":
        return `Failed: ${block.message}`;
    }
  };

  const stateClass = () => {
    switch (props.p.block_state.kind) {
      case "allowed": return "state-allowed";
      case "pending": return "state-pending";
      case "blocked": return "state-blocked";
      case "failed":  return "state-failed";
    }
  };

  const handleRowClick = (e: MouseEvent) => {
    // If the click landed directly on the checkbox let its own onChange handle it
    if ((e.target as HTMLElement).tagName === "INPUT") return;
    toggle(props.p.id);
  };

  return (
    <tr class={checked() ? "selected" : ""} onClick={handleRowClick} style="cursor:pointer">
      <td>
        <input type="checkbox" checked={checked()} onChange={() => toggle(props.p.id)} />
      </td>
      <td title={props.p.exe ?? ""}>{props.p.name}</td>
      <td>{props.p.pid}</td>
      <td>{formatRate(props.p.up_bytes_per_sec)}</td>
      <td>{formatRate(props.p.down_bytes_per_sec)}</td>
      <td>{formatBytes(props.p.total_up_bytes)}</td>
      <td>{formatBytes(props.p.total_down_bytes)}</td>
      <td class={stateClass()}>{stateCell()}</td>
    </tr>
  );
}

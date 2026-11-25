import { For, Show } from "solid-js";

import { setInterface } from "../api/commands";
import type { InterfaceSelection } from "../bindings/InterfaceSelection";
import { state } from "../stores/engine";
import { busy, runCommand } from "../stores/ui";

const ALL = "__all__";

export function InterfaceSelect() {
  const disabled = () =>
    state.capabilities?.per_interface_traffic !== true ||
    state.connection.kind !== "connected" ||
    busy();

  const visible = () => state.interfaces.filter((iface) => iface.kind !== "loopback");

  const currentValue = () => {
    const selection = state.settings?.interface;
    if (selection === undefined || selection.kind === "all") {
      return ALL;
    }
    return selection.id;
  };

  /** The configured interface id when it is no longer reported by the backend. */
  const missingId = (): string | undefined => {
    const selection = state.settings?.interface;
    if (selection?.kind !== "one") {
      return undefined;
    }
    return state.interfaces.some((iface) => iface.id === selection.id) ? undefined : selection.id;
  };

  const onChange = (raw: string) => {
    const selection: InterfaceSelection = raw === ALL ? { kind: "all" } : { kind: "one", id: raw };
    void runCommand(() => setInterface({ selection }));
  };

  return (
    <label>
      Interface:{" "}
      <select disabled={disabled()} value={currentValue()} onChange={(event) => onChange(event.currentTarget.value)}>
        <option value={ALL}>All interfaces</option>
        <For each={visible()}>{(iface) => <option value={iface.id}>{iface.display_name}</option>}</For>
        <Show when={missingId()}>{(id) => <option value={id()}>{`${id()} (missing)`}</option>}</Show>
      </select>
    </label>
  );
}

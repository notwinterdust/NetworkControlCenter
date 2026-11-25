import { setGlobalBlock } from "../api/commands";
import { state } from "../stores/engine";
import { runCommand } from "../stores/ui";

const CONFIRM_MESSAGE =
  "Block all network traffic on this machine? It will revert in 30 s unless you confirm.";

export function GlobalToggle() {
  const disabled = () => state.capabilities?.enforcement_supported !== true;

  const onChange = (checked: boolean) => {
    if (checked) {
      if (!window.confirm(CONFIRM_MESSAGE)) {
        return;
      }
      void runCommand(() => setGlobalBlock({ enabled: true, confirm_within_secs: 30 }));
    } else {
      void runCommand(() => setGlobalBlock({ enabled: false, confirm_within_secs: null }));
    }
  };

  return (
    <label>
      <input
        type="checkbox"
        checked={state.global.enabled}
        disabled={disabled()}
        onChange={(event) => onChange(event.currentTarget.checked)}
      />
      Block ALL network on this machine
    </label>
  );
}

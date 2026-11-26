import { Show, createSignal, onCleanup } from "solid-js";

import { confirmGlobal, setGlobalBlock } from "../api/commands";
import { formatDeadline } from "../lib/format";
import { state } from "../stores/engine";
import { runCommand } from "../stores/ui";

export function GlobalConfirmDialog() {
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => clearInterval(timer));

  const deadline = () => state.global.pending_confirm_deadline_ms;

  const keep = () => {
    void runCommand(() => confirmGlobal());
  };

  const revert = () => {
    void runCommand(() => setGlobalBlock({ enabled: false, confirm_within_secs: null }));
  };

  return (
    <Show when={deadline()}>
      {(target) => (
        <dialog open>
          <p>
            Network is blocked. Keep it blocked? Reverting in {formatDeadline(target(), now())}
          </p>
          <div class="dialog-actions">
            <button type="button" onClick={revert}>
              Revert now
            </button>
            <button type="button" onClick={keep}>
              Keep blocked
            </button>
          </div>
        </dialog>
      )}
    </Show>
  );
}

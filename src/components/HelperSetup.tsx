import { helperInstall } from "../api/commands";
import { state } from "../stores/engine";
import { busy, runCommand } from "../stores/ui";

export function HelperSetup() {
  const updating = () => state.connection.kind === "version_mismatch";

  const install = () => {
    void runCommand(() => helperInstall());
  };

  return (
    <section class="helper-setup">
      <h2>Helper Service</h2>
      <p>
        The privileged helper service performs the actual blocking. Install it to enable enforcement on this
        machine.
      </p>
      <div class="helper-setup-actions">
        <button type="button" disabled={busy()} onClick={install}>
          {updating() ? "Update helper" : "Install helper"}
        </button>
        <button type="button" disabled={busy()} onClick={() => {}}>
          Retry
        </button>
      </div>
    </section>
  );
}

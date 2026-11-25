import { helperInstall } from "../api/commands";
import { state } from "../stores/engine";
import { busy, runCommand } from "../stores/ui";

export function HelperSetup() {
  const updating = () => state.connection.kind === "version_mismatch";

  const install = () => {
    void runCommand(() => helperInstall());
  };

  return (
    <section>
      <h2>Helper</h2>
      <p>
        The privileged helper service performs the actual blocking. Install it to enable enforcement on this
        machine.
      </p>
      <button type="button" disabled={busy()} onClick={install}>
        {updating() ? "Update helper" : "Install helper"}
      </button>
      <button type="button" disabled={busy()} onClick={() => {}}>
        Retry
      </button>
    </section>
  );
}

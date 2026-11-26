import { Show } from "solid-js";

import type { ConnectionState } from "../bindings/ConnectionState";
import { state } from "../stores/engine";

function bannerText(connection: ConnectionState): string | null {
  switch (connection.kind) {
    case "connected":
      return null;
    case "connecting":
      return "Connecting to helper...";
    case "disconnected":
      return "Disconnected from helper. Retrying...";
    case "auth_denied":
      return "This user is not allowed to talk to the helper. Re-run helper install.";
    case "version_mismatch":
      return "Helper version differs from the app. Update the helper.";
    case "helper_missing":
      return "Helper not installed or not running.";
  }
}

export function ConnectionBanner() {
  return (
    <Show when={bannerText(state.connection)}>
      {(text) => <p role="status" class="connection-banner">{text()}</p>}
    </Show>
  );
}

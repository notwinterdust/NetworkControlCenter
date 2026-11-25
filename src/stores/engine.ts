import { createStore, reconcile } from "solid-js/store";

import type { ConnectionState } from "../bindings/ConnectionState";
import type { DaemonInfo } from "../bindings/DaemonInfo";
import type { GlobalStatus } from "../bindings/GlobalStatus";
import type { InterfaceInfo } from "../bindings/InterfaceInfo";
import type { PlatformCapabilities } from "../bindings/PlatformCapabilities";
import type { ProcessView } from "../bindings/ProcessView";
import type { Rule } from "../bindings/Rule";
import type { Settings } from "../bindings/Settings";
import type { Snapshot } from "../bindings/Snapshot";
import { prune } from "./selection";

export interface EngineState {
  connection: ConnectionState;
  seq: number;
  processes: ProcessView[];
  interfaces: InterfaceInfo[];
  rules: Rule[];
  settings: Settings | null;
  global: GlobalStatus;
  capabilities: PlatformCapabilities | null;
  daemon: DaemonInfo | null;
  safeMode: boolean;
}

const [state, setState] = createStore<EngineState>({
  connection: { kind: "connecting" },
  seq: -1,
  processes: [],
  interfaces: [],
  rules: [],
  settings: null,
  global: { enabled: false, pending_confirm_deadline_ms: null },
  capabilities: null,
  daemon: null,
  safeMode: false,
});

export { state };

/** Applies a pushed snapshot, ignoring stale ones (out of order or duplicated). */
export function applySnapshot(snapshot: Snapshot): void {
  if (snapshot.seq <= state.seq && snapshot.seq !== 0) {
    return;
  }
  setState({
    seq: snapshot.seq,
    settings: snapshot.settings,
    global: snapshot.global,
    capabilities: snapshot.capabilities,
    daemon: snapshot.daemon,
    safeMode: snapshot.safe_mode,
  });
  setState("processes", reconcile(snapshot.processes, { key: "id" }));
  setState("interfaces", reconcile(snapshot.interfaces, { key: "id" }));
  setState("rules", reconcile(snapshot.rules, { key: "id" }));
  prune(new Set(snapshot.processes.map((p) => p.id)));
}

/**
 * Records the connection state. When the link is not `connected` the UI keeps
 * the last snapshot visible but disabled.
 */
export function setConnection(connection: ConnectionState): void {
  setState("connection", connection);
}

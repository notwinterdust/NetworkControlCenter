import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { ConnectionState } from "../bindings/ConnectionState";
import type { Notice } from "../bindings/Notice";
import type { Snapshot } from "../bindings/Snapshot";
import { connectionState, getSnapshot } from "./commands";
import { applySnapshot, setConnection } from "../stores/engine";
import { pushNotice } from "../stores/ui";

const EVENT_STATE = "engine://state";
const EVENT_NOTICE = "engine://notice";
const EVENT_CONNECTION = "engine://connection";

/**
 * Subscribes to all engine events and performs the first paint.
 * Called exactly once from `index.tsx` before render.
 */
export async function startListening(): Promise<UnlistenFn> {
  const unlisteners = await Promise.all([
    listen<Snapshot>(EVENT_STATE, (event) => {
      applySnapshot(event.payload);
    }),
    listen<Notice>(EVENT_NOTICE, (event) => {
      pushNotice(event.payload);
    }),
    listen<ConnectionState>(EVENT_CONNECTION, (event) => {
      setConnection(event.payload);
    }),
  ]);

  const connection = await connectionState();
  setConnection(connection);
  if (connection.kind === "connected") {
    applySnapshot(await getSnapshot());
  }

  return () => {
    for (const unlisten of unlisteners) {
      unlisten();
    }
  };
}

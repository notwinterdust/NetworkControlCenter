import { Show } from "solid-js";

import { BulkActionBar } from "./components/BulkActionBar";
import { ConnectionBanner } from "./components/ConnectionBanner";
import { GlobalConfirmDialog } from "./components/GlobalConfirmDialog";
import { HelperSetup } from "./components/HelperSetup";
import { NoticeList } from "./components/NoticeList";
import { ProcessTable } from "./components/ProcessTable";
import { RateLimitPane } from "./components/RateLimitPane";
import { RulesPanel } from "./components/RulesPanel";
import { Toolbar } from "./components/Toolbar";
import { state } from "./stores/engine";

function App() {
  const helperBroken = () =>
    state.connection.kind === "helper_missing" || state.connection.kind === "version_mismatch";

  return (
    <main>
      <ConnectionBanner />
      <NoticeList />
      <Show
        when={helperBroken()}
        fallback={
          <div class="workspace">
            {/* Pane 1 — Process list */}
            <div class="pane pane-processes">
              <div class="pane-titlebar">Processes</div>
              <Toolbar />
              <ProcessTable />
              <BulkActionBar />
            </div>

            {/* Pane 2 — Rate limit editor */}
            <div class="pane pane-ratelimit">
              <div class="pane-titlebar">Bandwidth Limits</div>
              <RateLimitPane />
            </div>

            {/* Pane 3 — Rules */}
            <div class="pane pane-rules">
              <div class="pane-titlebar">Rules</div>
              <RulesPanel />
            </div>
          </div>
        }
      >
        <HelperSetup />
      </Show>
      <GlobalConfirmDialog />
    </main>
  );
}

export default App;

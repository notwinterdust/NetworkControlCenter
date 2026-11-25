import { Show } from "solid-js";

import { BulkActionBar } from "./components/BulkActionBar";
import { ConnectionBanner } from "./components/ConnectionBanner";
import { GlobalConfirmDialog } from "./components/GlobalConfirmDialog";
import { HelperSetup } from "./components/HelperSetup";
import { NoticeList } from "./components/NoticeList";
import { ProcessTable } from "./components/ProcessTable";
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
          <>
            <Toolbar />
            <ProcessTable />
            <BulkActionBar />
            <RulesPanel />
          </>
        }
      >
        <HelperSetup />
      </Show>
      <GlobalConfirmDialog />
    </main>
  );
}

export default App;

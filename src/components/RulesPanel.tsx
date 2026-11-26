import { resetEnforcement } from "../api/commands";
import { busy, runCommand } from "../stores/ui";
import { AddExecutableRuleForm } from "./AddExecutableRuleForm";
import { RuleList } from "./RuleList";

const CONFIRM_MESSAGE = "Remove all enforcement rules and unblock every process?";

export function RulesPanel() {
  const reset = () => {
    if (!window.confirm(CONFIRM_MESSAGE)) return;
    void runCommand(() => resetEnforcement());
  };

  return (
    <section class="rules-panel">
      <div class="rules-header">
        <h2>Active rules</h2>
        <button type="button" class="danger" disabled={busy()} onClick={reset}>
          Remove all
        </button>
      </div>
      <div class="rules-table-wrap">
        <RuleList />
      </div>
      <div class="rules-add-form">
        <AddExecutableRuleForm />
      </div>
    </section>
  );
}

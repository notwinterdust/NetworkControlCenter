import { resetEnforcement } from "../api/commands";
import { busy, runCommand } from "../stores/ui";
import { AddExecutableRuleForm } from "./AddExecutableRuleForm";
import { RuleList } from "./RuleList";

const CONFIRM_MESSAGE = "Remove all enforcement rules and unblock every process?";

export function RulesPanel() {
  const reset = () => {
    if (!window.confirm(CONFIRM_MESSAGE)) {
      return;
    }
    void runCommand(() => resetEnforcement());
  };

  return (
    <section>
      <h2>Rules</h2>
      <RuleList />
      <AddExecutableRuleForm />
      <button type="button" disabled={busy()} onClick={reset}>
        Remove all enforcement (panic)
      </button>
    </section>
  );
}

import { For, Show } from "solid-js";

import { removeRule, setRuleEnabled } from "../api/commands";
import type { Rule } from "../bindings/Rule";
import { state } from "../stores/engine";
import { runCommand } from "../stores/ui";

function typeText(rule: Rule): string {
  switch (rule.scope.kind) {
    case "global":
      return "Global";
    case "executable":
      return "Executable";
    case "process":
      return "Process";
  }
}

function targetText(rule: Rule): string {
  switch (rule.scope.kind) {
    case "global":
      return "Whole machine";
    case "executable":
      return `${rule.scope.pattern.path} (${rule.scope.pattern.mode})`;
    case "process":
      return String(rule.scope.key.pid);
  }
}

export function RuleList() {
  return (
    <Show when={state.rules.length > 0} fallback={<p class="empty-state">No rules.</p>}>
      <table>
        <thead>
          <tr>
            <th>Type</th>
            <th>Target</th>
            <th>Children</th>
            <th>Enabled</th>
            <th>Note</th>
            <th>Action</th>
          </tr>
        </thead>
        <tbody>
          <For each={state.rules}>
            {(rule) => (
              <tr>
                <td>{typeText(rule)}</td>
                <td>{targetText(rule)}</td>
                <td>{rule.include_descendants ? "yes" : "no"}</td>
                <td>
                  <input
                    type="checkbox"
                    checked={rule.enabled}
                    disabled={rule.scope.kind === "process"}
                    onChange={(event) => {
                      const enabled = event.currentTarget.checked;
                      void runCommand(() => setRuleEnabled({ id: rule.id, enabled }));
                    }}
                  />
                </td>
                <td>{rule.note ?? "-"}</td>
                <td>
                  <button
                    type="button"
                    onClick={() => {
                      void runCommand(() => removeRule({ id: rule.id }));
                    }}
                  >
                    Remove
                  </button>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </Show>
  );
}

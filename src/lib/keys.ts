import type { BlockReason } from "../bindings/BlockReason";
import type { ProcessKey } from "../bindings/ProcessKey";
import type { ProcessView } from "../bindings/ProcessView";
import type { Rule } from "../bindings/Rule";

export function toKey(p: ProcessView): ProcessKey {
  return { pid: p.pid, start_time: p.start_time };
}

export function reasonLabel(r: BlockReason, rules: Rule[]): string {
  const rule = rules.find((item) => item.id === r.rule_id);
  let label: string;
  if (rule === undefined) {
    label = "Unknown rule";
  } else {
    switch (rule.scope.kind) {
      case "global":
        label = "Global rule";
        break;
      case "executable":
        label = `Rule: ${rule.scope.pattern.path}`;
        break;
      case "process":
        label = "Blocked manually";
        break;
    }
  }
  return r.inherited ? `Inherited: ${label}` : label;
}

import { describe, expect, it } from "vitest";

import type { Rule } from "../bindings/Rule";
import { processView } from "../test/fixtures";
import { reasonLabel, toKey } from "./keys";

function rule(overrides: Partial<Rule>): Rule {
  return {
    id: "rule-1",
    scope: { kind: "global" },
    action: "block",
    enabled: true,
    include_descendants: true,
    note: null,
    created_at_ms: 0,
    ...overrides,
  };
}

describe("toKey", () => {
  it("keeps the pid and start time", () => {
    expect(toKey(processView({ pid: 42, start_time: 1234 }))).toEqual({
      pid: 42,
      start_time: 1234,
    });
  });
});

describe("reasonLabel", () => {
  it("labels a global rule", () => {
    const rules = [rule({ id: "g", scope: { kind: "global" } })];
    expect(reasonLabel({ rule_id: "g", inherited: false }, rules)).toBe("Global rule");
  });

  it("labels an executable rule with its path", () => {
    const rules = [
      rule({
        id: "e",
        scope: {
          kind: "executable",
          pattern: { path: "/usr/bin/curl", mode: "exact_path" },
        },
      }),
    ];
    expect(reasonLabel({ rule_id: "e", inherited: false }, rules)).toBe(
      "Rule: /usr/bin/curl",
    );
  });

  it("labels a manually blocked process", () => {
    const rules = [
      rule({
        id: "p",
        scope: { kind: "process", key: { pid: 7, start_time: 8 } },
      }),
    ];
    expect(reasonLabel({ rule_id: "p", inherited: false }, rules)).toBe(
      "Blocked manually",
    );
  });

  it("marks inherited reasons", () => {
    const rules = [rule({ id: "g", scope: { kind: "global" } })];
    expect(reasonLabel({ rule_id: "g", inherited: true }, rules)).toBe(
      "Inherited: Global rule",
    );
  });

  it("falls back to an unknown-rule label", () => {
    expect(reasonLabel({ rule_id: "missing", inherited: false }, [])).toBe(
      "Unknown rule",
    );
    expect(reasonLabel({ rule_id: "missing", inherited: true }, [])).toBe(
      "Inherited: Unknown rule",
    );
  });
});

import type { ProcessView } from "../bindings/ProcessView";
import type { Snapshot } from "../bindings/Snapshot";

export function processView(overrides: Partial<ProcessView> = {}): ProcessView {
  return {
    id: "1:1",
    pid: 1,
    start_time: 1,
    ppid: 0,
    name: "alpha",
    exe: "/usr/bin/alpha",
    up_bytes_per_sec: 0,
    down_bytes_per_sec: 0,
    total_up_bytes: 0,
    total_down_bytes: 0,
    block_state: { kind: "allowed" },
    reasons: [],
    ...overrides,
  };
}

export function snapshot(overrides: Partial<Snapshot> = {}): Snapshot {
  return {
    seq: 1,
    ts_ms: 1_000,
    processes: [],
    interfaces: [],
    rules: [],
    settings: {
      interface: { kind: "all" },
      tick_ms: 1000,
      global_rate_limit: { up_kbps: null, down_kbps: null },
    },
    global: { enabled: false, pending_confirm_deadline_ms: null },
    capabilities: {
      block_granularity: "pid",
      enforcement_supported: true,
      traffic_supported: true,
      per_interface_traffic: true,
      prearm_exe_rules: true,
      realtime_spawn: false,
      notes: [],
    },
    daemon: {
      version: "0.1.0",
      protocol_version: 1,
      os: "linux",
      started_at_ms: 0,
      mode: "daemon",
    },
    safe_mode: false,
    ...overrides,
  };
}

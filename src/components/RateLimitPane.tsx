import { createEffect, createSignal, For, Show } from "solid-js";

import { setGlobalRateLimit } from "../api/commands";
import { state } from "../stores/engine";
import { selected } from "../stores/selection";
import { busy, pushNotice, runCommand } from "../stores/ui";

type LimitScope = "global" | "processes";

function parseKbps(raw: string): number | null | "invalid" {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  const n = Number(trimmed);
  if (!Number.isFinite(n) || n < 0 || !Number.isInteger(n)) return "invalid";
  return n;
}

/**
 * Pane 2 — Bandwidth / rate-limit editor.
 *
 * Supports limiting the whole machine (enforced via nftables `limit rate`)
 * or inspecting/configuring limits for selected processes (backend planned).
 */
export function RateLimitPane() {
  const [scope, setScope] = createSignal<LimitScope>("global");
  const [upLimit, setUpLimit] = createSignal("");
  const [downLimit, setDownLimit] = createSignal("");
  const [dirty, setDirty] = createSignal(false);

  // Sync inputs from backend settings only when not actively editing.
  createEffect(() => {
    if (scope() === "global" && !dirty()) {
      const lim = state.settings?.global_rate_limit;
      setUpLimit(lim?.up_kbps != null ? String(lim.up_kbps) : "");
      setDownLimit(lim?.down_kbps != null ? String(lim.down_kbps) : "");
    }
  });

  const selCount = () => selected().size;
  const selViews = () => state.processes.filter((p) => selected().has(p.id));

  const selLabel = () => {
    const views = selViews();
    if (views.length === 0) return null;
    if (views.length === 1) return views[0].name;
    return `${views[0].name} +${views.length - 1} more`;
  };

  const globalActiveText = () => {
    const lim = state.settings?.global_rate_limit;
    if (!lim || (lim.up_kbps == null && lim.down_kbps == null)) {
      return "Unlimited";
    }
    const up = lim.up_kbps != null ? `Up ${lim.up_kbps} KB/s` : "Up unlimited";
    const down = lim.down_kbps != null ? `Down ${lim.down_kbps} KB/s` : "Down unlimited";
    return `${up} / ${down}`;
  };

  const apply = () => {
    const up = parseKbps(upLimit());
    const down = parseKbps(downLimit());
    if (up === "invalid") {
      pushNotice({
        level: "error",
        message: "Upload limit must be a non-negative integer (KB/s).",
        ts_ms: Date.now(),
      });
      return;
    }
    if (down === "invalid") {
      pushNotice({
        level: "error",
        message: "Download limit must be a non-negative integer (KB/s).",
        ts_ms: Date.now(),
      });
      return;
    }

    if (scope() === "global") {
      void runCommand(() =>
        setGlobalRateLimit({ limit: { up_kbps: up, down_kbps: down } }),
      ).then((res) => {
        if (res !== undefined) setDirty(false);
      });
      return;
    }

    pushNotice({
      level: "warning",
      message: "Per-process rate limiting is not yet implemented in the backend. Use Whole machine.",
      ts_ms: Date.now(),
    });
  };

  const clearLimits = () => {
    setUpLimit("");
    setDownLimit("");
    setDirty(false);
    if (scope() === "global") {
      void runCommand(() =>
        setGlobalRateLimit({ limit: { up_kbps: null, down_kbps: null } }),
      );
      return;
    }
    pushNotice({
      level: "warning",
      message: "Per-process rate limiting is not yet implemented in the backend.",
      ts_ms: Date.now(),
    });
  };

  const disabled = () =>
    busy() ||
    state.connection.kind !== "connected" ||
    (scope() === "processes" && selCount() === 0);

  return (
    <div class="ratelimit-pane">
      {/* Scope selector */}
      <div class="ratelimit-scope">
        <button
          type="button"
          class={scope() === "global" ? "active" : ""}
          onClick={() => {
            setDirty(false);
            setScope("global");
          }}
        >
          Whole machine
        </button>
        <button
          type="button"
          class={scope() === "processes" ? "active" : ""}
          onClick={() => {
            setScope("processes");
            setDirty(false);
            setUpLimit("");
            setDownLimit("");
          }}
        >
          Selected ({selCount()})
        </button>
      </div>

      <Show
        when={scope() === "global" || selCount() > 0}
        fallback={
          <div class="ratelimit-empty">
            Select one or more processes
            <br />
            or switch to Whole machine.
          </div>
        }
      >
        {/* Target info */}
        <div class="ratelimit-selection-info">
          <Show
            when={scope() === "global"}
            fallback={
              <>
                <span class="sel-name">{selLabel()}</span>
                <span class="sel-count">
                  {selCount()} process{selCount() !== 1 ? "es" : ""} selected
                </span>
              </>
            }
          >
            <span class="sel-name">Whole machine</span>
            <span class="sel-count">{globalActiveText()}</span>
          </Show>
        </div>

        {/* Controls */}
        <div class="ratelimit-body">
          <div>
            <div class="ratelimit-section-title">Upload</div>
            <div class="ratelimit-row">
              <label>Limit</label>
              <input
                type="number"
                min="0"
                step="1"
                placeholder="unlimited"
                value={upLimit()}
                disabled={disabled()}
                onInput={(e) => {
                  setDirty(true);
                  setUpLimit(e.currentTarget.value);
                }}
              />
              <span class="unit">KB/s</span>
            </div>
          </div>

          <div>
            <div class="ratelimit-section-title">Download</div>
            <div class="ratelimit-row">
              <label>Limit</label>
              <input
                type="number"
                min="0"
                step="1"
                placeholder="unlimited"
                value={downLimit()}
                disabled={disabled()}
                onInput={(e) => {
                  setDirty(true);
                  setDownLimit(e.currentTarget.value);
                }}
              />
              <span class="unit">KB/s</span>
            </div>
          </div>

          <Show when={scope() === "processes" && selViews().length > 1}>
            <div>
              <div class="ratelimit-section-title">Selection</div>
              <For each={selViews()}>
                {(p) => (
                  <div class="ratelimit-row" style="margin-bottom:2px">
                    <span style="font-family:var(--font-mono);font-size:11px;color:var(--text-dim);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1">
                      {p.name}
                    </span>
                    <span style="font-family:var(--font-mono);font-size:11px;color:var(--text-muted)">
                      {p.pid}
                    </span>
                  </div>
                )}
              </For>
            </div>
          </Show>
        </div>

        {/* Footer actions */}
        <div class="ratelimit-footer">
          <button type="button" disabled={disabled()} onClick={apply}>
            Apply limits
          </button>
          <button type="button" disabled={disabled()} onClick={clearLimits}>
            Clear limits
          </button>
          <Show when={scope() === "processes"}>
            <div class="ratelimit-badge">per-process: planned</div>
          </Show>
        </div>
      </Show>
    </div>
  );
}

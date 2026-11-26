import { invoke } from "@tauri-apps/api/core";

import type { AddExecutableRuleRequest } from "../bindings/AddExecutableRuleRequest";
import type { AppInfo } from "../bindings/AppInfo";
import type { BatchResult } from "../bindings/BatchResult";
import type { BlockRequest } from "../bindings/BlockRequest";
import type { ConnectionState } from "../bindings/ConnectionState";
import type { GlobalStatus } from "../bindings/GlobalStatus";
import type { HelperStatusDto } from "../bindings/HelperStatusDto";
import type { InterfaceInfo } from "../bindings/InterfaceInfo";
import type { Rule } from "../bindings/Rule";
import type { RuleIdRequest } from "../bindings/RuleIdRequest";
import type { SetGlobalBlockRequest } from "../bindings/SetGlobalBlockRequest";
import type { SetGlobalRateLimitRequest } from "../bindings/SetGlobalRateLimitRequest";
import type { SetInterfaceRequest } from "../bindings/SetInterfaceRequest";
import type { SetRuleEnabledRequest } from "../bindings/SetRuleEnabledRequest";
import type { Settings } from "../bindings/Settings";
import type { SettingsPatch } from "../bindings/SettingsPatch";
import type { Snapshot } from "../bindings/Snapshot";
import type { UnblockRequest } from "../bindings/UnblockRequest";
import { toApiError } from "./errors";

async function call<T>(name: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(name, args);
  } catch (e) {
    throw toApiError(e);
  }
}

export function getSnapshot(): Promise<Snapshot> {
  return call<Snapshot>("get_snapshot");
}

export function blockProcesses(request: BlockRequest): Promise<BatchResult> {
  return call<BatchResult>("block_processes", { request });
}

export function unblockProcesses(request: UnblockRequest): Promise<BatchResult> {
  return call<BatchResult>("unblock_processes", { request });
}

export function addExecutableRule(request: AddExecutableRuleRequest): Promise<Rule> {
  return call<Rule>("add_executable_rule", { request });
}

export function removeRule(request: RuleIdRequest): Promise<void> {
  return call<void>("remove_rule", { request });
}

export function setRuleEnabled(request: SetRuleEnabledRequest): Promise<Rule> {
  return call<Rule>("set_rule_enabled", { request });
}

export function setGlobalBlock(request: SetGlobalBlockRequest): Promise<GlobalStatus> {
  return call<GlobalStatus>("set_global_block", { request });
}

export function confirmGlobal(): Promise<GlobalStatus> {
  return call<GlobalStatus>("confirm_global");
}

export function setInterface(request: SetInterfaceRequest): Promise<Settings> {
  return call<Settings>("set_interface", { request });
}

export function updateSettings(request: SettingsPatch): Promise<Settings> {
  return call<Settings>("update_settings", { request });
}

export function setGlobalRateLimit(request: SetGlobalRateLimitRequest): Promise<Settings> {
  return call<Settings>("set_global_rate_limit", { request });
}

export function listInterfaces(): Promise<InterfaceInfo[]> {
  return call<InterfaceInfo[]>("list_interfaces");
}

export function resetEnforcement(): Promise<void> {
  return call<void>("reset_enforcement");
}

export function connectionState(): Promise<ConnectionState> {
  return call<ConnectionState>("connection_state");
}

export function helperStatus(): Promise<HelperStatusDto> {
  return call<HelperStatusDto>("helper_status");
}

export function helperInstall(): Promise<void> {
  return call<void>("helper_install");
}

export function helperUninstall(): Promise<void> {
  return call<void>("helper_uninstall");
}

export function appInfo(): Promise<AppInfo> {
  return call<AppInfo>("app_info");
}

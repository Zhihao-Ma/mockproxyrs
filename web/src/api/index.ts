/**
 * Copyright 2024 mazao
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

/**
 * 领域 API 层
 *
 * 所有 Tauri 命令调用都收敛在这里；组件与 stores 只 import `@/api`。
 */

import { ElMessage } from "element-plus";
import { createChannelAdapter, invokeCommand } from "./tauri";
import {
  normalizeControlError,
  type ControlError,
} from "./errors";
import type {
  AddVariantOptions,
  BankProfileView,
  CallbackResult,
  ChangeEvent,
  CloneScenarioInput,
  ConflictReport,
  CreateRuleParams,
  CreateScenarioInput,
  CreateServiceInput,
  DeleteScenarioInput,
  DeleteScenarioResult,
  EventExport,
  EventFilter,
  EventPage,
  EventQuery,
  EventToRuleInput,
  ExportResult,
  ExportScope,
  FaultConfig,
  ImportConfigInput,
  ImportReport,
  KeyRefView,
  KeyTestResult,
  McpStatusView,
  MockResponseSpec,
  MockRule,
  MockServiceDetail,
  NacosConnectionView,
  NacosStatusResponse,
  NacosTestResult,
  RequestEvent,
  ResponseKind,
  ResponseVariant,
  RuleConversionPreview,
  RuleGroupDeleteResult,
  RuleGroupSummary,
  RuntimeStatusView,
  Scenario,
  ScenarioActivateResult,
  StartupStatus,
  TestKeyRefInput,
  TriggerCallbackInput,
  UpdateRuleParams,
  UpdateServiceInput,
  UpdateVariantOptions,
  UpgradeNotice,
  UpsertKeyRefInput,
  UpsertNacosConnectionInput,
  UpsertProfileInput,
  AppSettingsView,
  SettingsPatch,
} from "@/types";

export {
  normalizeControlError,
  controlErrorMessage,
  isErrorCode,
  isRevisionConflict,
  type ControlError,
} from "./errors";

// ==================== 统一请求与冲突处理 ====================

type RevisionConflictHandler = (error: ControlError) => void | Promise<void>;

const conflictHandlers = new Set<RevisionConflictHandler>();

/**
 * 注册 REVISION_CONFLICT 回调：请求层统一提示后调用，由调用方重新加载最新数据。
 * 返回取消注册函数。
 */
export function onRevisionConflict(handler: RevisionConflictHandler): () => void {
  conflictHandlers.add(handler);
  return () => {
    conflictHandlers.delete(handler);
  };
}

/**
 * 统一请求封装
 *
 * 失败时把后端 ControlError 对象（或字符串）归一化，用 error.message 弹出提示并原样抛出；
 * REVISION_CONFLICT 使用「已被其他操作更新，已重新加载」文案，并触发已注册的重载回调。
 */
async function request<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invokeCommand<T>(command, args);
  } catch (raw) {
    const error = normalizeControlError(raw);
    if (error.code === "REVISION_CONFLICT") {
      ElMessage({ message: "已被其他操作更新，已重新加载", type: "warning" });
      for (const handler of conflictHandlers) {
        try {
          await handler(error);
        } catch {
          // 重载失败已由各自的 request 提示
        }
      }
    } else {
      ElMessage({ message: error.message, type: "error" });
    }
    throw error;
  }
}

// ==================== 应用 / 启动 ====================

export function getStartupStatus(): Promise<StartupStatus> {
  return request<StartupStatus>("get_startup_status");
}

/** 启动时检查版本更新；失败静默（不弹 toast） */
export async function checkAppUpdate(): Promise<UpgradeNotice | null> {
  return invokeCommand<UpgradeNotice | null>("check_app_update");
}

export function getRuntimeStatus(): Promise<RuntimeStatusView> {
  return request<RuntimeStatusView>("get_runtime_status");
}

// ==================== 服务管理 ====================

export function listServices(): Promise<MockServiceDetail[]> {
  return request<MockServiceDetail[]>("list_services");
}

export function getService(id: string): Promise<MockServiceDetail | null> {
  return request<MockServiceDetail | null>("get_service", { id });
}

export function createService(input: CreateServiceInput): Promise<MockServiceDetail> {
  return request<MockServiceDetail>("create_service", { input });
}

export function updateService(serviceId: string, patch: UpdateServiceInput): Promise<MockServiceDetail> {
  return request<MockServiceDetail>("update_service", { serviceId, patch });
}

export function deleteService(id: string, expectedRevision?: number | null): Promise<void> {
  return request<void>("delete_service", { id, expectedRevision: expectedRevision ?? null });
}

export function startService(id: string): Promise<MockServiceDetail> {
  return request<MockServiceDetail>("start_service", { id });
}

export function stopService(id: string): Promise<MockServiceDetail> {
  return request<MockServiceDetail>("stop_service", { id });
}

export function restartService(id: string): Promise<MockServiceDetail> {
  return request<MockServiceDetail>("restart_service", { id });
}

/** 兼容接口：删除服务的所有规则 */
export function deleteRulesByService(serviceId: string): Promise<void> {
  return request<void>("delete_rules_by_service", { serviceId });
}

// ==================== 规则管理 ====================

export function listRules(serviceId: string): Promise<MockRule[]> {
  return request<MockRule[]>("list_rules", { serviceId });
}

export function getRule(id: string): Promise<MockRule> {
  return request<MockRule>("get_rule", { id });
}

export function createRule(serviceId: string, params: CreateRuleParams): Promise<MockRule> {
  return request<MockRule>("create_rule", { serviceId, params });
}

export function updateRule(id: string, params: UpdateRuleParams): Promise<MockRule> {
  return request<MockRule>("update_rule", { id, params });
}

export function setRuleEnabled(
  id: string,
  enabled: boolean,
  expectedRevision?: number | null,
): Promise<MockRule> {
  return request<MockRule>("set_rule_enabled", {
    id,
    enabled,
    expectedRevision: expectedRevision ?? null,
  });
}

export function setRuleMode(
  id: string,
  mode: string,
  expectedRevision?: number | null,
): Promise<MockRule> {
  return request<MockRule>("set_rule_mode", {
    id,
    mode,
    expectedRevision: expectedRevision ?? null,
  });
}

export function setRuleFault(
  id: string,
  fault: FaultConfig | null,
  expectedRevision?: number | null,
): Promise<MockRule> {
  return request<MockRule>("set_rule_fault", {
    id,
    fault,
    expectedRevision: expectedRevision ?? null,
  });
}

export function deleteRule(id: string, expectedRevision?: number | null): Promise<void> {
  return request<void>("delete_rule", { id, expectedRevision: expectedRevision ?? null });
}

// ==================== 规则分组 / 批量启停 / 冲突分析 ====================

export function listRuleGroups(serviceId: string): Promise<RuleGroupSummary[]> {
  return request<RuleGroupSummary[]>("list_rule_groups", { serviceId });
}

export function addRuleGroup(
  serviceId: string,
  name?: string | null,
): Promise<RuleGroupSummary> {
  return request<RuleGroupSummary>("add_rule_group", {
    serviceId,
    name: name ?? null,
  });
}

export function renameRuleGroup(
  id: string,
  name: string | null,
): Promise<RuleGroupSummary> {
  return request<RuleGroupSummary>("rename_rule_group", { id, name: name ?? null });
}

export function deleteRuleGroup(
  id: string,
  deleteRules = false,
): Promise<RuleGroupDeleteResult> {
  return request<RuleGroupDeleteResult>("delete_rule_group", {
    id,
    deleteRules,
  });
}

/** 设置规则归属；groupId 传 null 移出到未分组 */
export function setRuleGroup(ruleId: string, groupId: string | null): Promise<MockRule> {
  return request<MockRule>("set_rule_group", {
    ruleId,
    groupId: groupId ?? null,
  });
}

/** 批量启用/禁用分组内全部规则，返回受影响的 ruleIds */
export function setGroupRulesEnabled(groupId: string, enabled: boolean): Promise<string[]> {
  return request<string[]>("set_group_rules_enabled", { groupId, enabled });
}

/** 批量启用/禁用服务下全部规则（不受筛选影响），返回受影响的 ruleIds */
export function setAllRulesEnabled(serviceId: string, enabled: boolean): Promise<string[]> {
  return request<string[]>("set_all_rules_enabled", { serviceId, enabled });
}

export function analyzeRuleConflicts(serviceId: string): Promise<ConflictReport> {
  return request<ConflictReport>("analyze_rule_conflicts", { serviceId });
}

/** 校验 JS 脚本语法（仅诊断，不弹 toast） */
export async function validateScript(script: string): Promise<void> {
  try {
    await invokeCommand<void>("validate_script", { script });
  } catch (raw) {
    throw normalizeControlError(raw).message;
  }
}

// ==================== 响应变体 ====================

export function listResponseVariants(ruleId: string): Promise<ResponseVariant[]> {
  return request<ResponseVariant[]>("list_response_variants", { ruleId });
}

export function addResponseVariant(
  ruleId: string,
  name: string,
  options: AddVariantOptions = {},
): Promise<MockRule> {
  return request<MockRule>("add_response_variant", {
    ruleId,
    name,
    response: options.response ?? null,
    kind: options.kind ?? null,
    content: options.content ?? null,
    activate: options.activate ?? true,
    expectedRevision: options.expectedRevision ?? null,
  });
}

export function updateResponseVariant(
  variantId: string,
  options: UpdateVariantOptions,
): Promise<MockRule> {
  return request<MockRule>("update_response_variant", {
    variantId,
    ruleId: options.ruleId ?? null,
    name: options.name ?? null,
    response: options.response ?? null,
    kind: options.kind ?? null,
    content: options.content ?? null,
    expectedRevision: options.expectedRevision ?? null,
  });
}

export function renameResponseVariant(
  ruleId: string,
  variantId: string,
  name: string,
): Promise<MockRule> {
  return request<MockRule>("rename_response_variant", { ruleId, variantId, name });
}

export function selectResponseVariant(
  ruleId: string,
  variantId: string | null,
  expectedRevision?: number | null,
): Promise<MockRule> {
  return request<MockRule>("select_response_variant", {
    ruleId,
    variantId,
    expectedRevision: expectedRevision ?? null,
  });
}

export function deleteResponseVariant(
  variantId: string,
  ruleId: string,
  expectedRevision?: number | null,
): Promise<MockRule> {
  return request<MockRule>("delete_response_variant", {
    variantId,
    ruleId,
    expectedRevision: expectedRevision ?? null,
  });
}

// ==================== 场景管理 ====================

export function listScenarios(serviceId: string): Promise<Scenario[]> {
  return request<Scenario[]>("list_scenarios", { serviceId });
}

export function createScenario(input: CreateScenarioInput): Promise<Scenario> {
  return request<Scenario>("create_scenario", { input });
}

export function renameScenario(
  scenarioId: string,
  name: string,
  expectedRevision?: number | null,
): Promise<Scenario> {
  return request<Scenario>("rename_scenario", {
    scenarioId,
    name,
    expectedRevision: expectedRevision ?? null,
  });
}

export function deleteScenario(input: DeleteScenarioInput): Promise<DeleteScenarioResult> {
  return request<DeleteScenarioResult>("delete_scenario", { input });
}

export function activateScenario(
  serviceId: string,
  scenarioId: string,
  expectedRevision?: number | null,
): Promise<ScenarioActivateResult> {
  return request<ScenarioActivateResult>("activate_scenario", {
    serviceId,
    scenarioId,
    expectedRevision: expectedRevision ?? null,
  });
}

export function cloneScenario(input: CloneScenarioInput): Promise<Scenario> {
  return request<Scenario>("clone_scenario", { input });
}

// ==================== 事件 ====================

export function queryEvents(query: EventQuery): Promise<EventPage> {
  return request<EventPage>("query_events", { query });
}

export function countEvents(filter: EventFilter): Promise<number> {
  return request<number>("count_events", { filter });
}

export function getEvent(id: string): Promise<RequestEvent> {
  return request<RequestEvent>("get_event", { id });
}

export function clearEvents(filter?: EventFilter | null, all?: boolean): Promise<number> {
  return request<number>("clear_events", {
    filter: filter ?? null,
    all: all ?? null,
  });
}

export function exportEvents(
  filter?: EventFilter | null,
  limit?: number | null,
  cursor?: string | null,
): Promise<EventExport> {
  return request<EventExport>("export_events", {
    filter: filter ?? null,
    limit: limit ?? null,
    cursor: cursor ?? null,
  });
}

export function eventToRule(input: EventToRuleInput): Promise<RuleConversionPreview> {
  return request<RuleConversionPreview>("event_to_rule", { input });
}

// ==================== 导入导出 ====================

export function exportConfig(
  scope?: ExportScope | null,
  format: "yaml" | "json" = "yaml",
): Promise<ExportResult> {
  return request<ExportResult>("export_config", {
    scope: scope ?? null,
    format,
  });
}

export function importConfig(input: ImportConfigInput): Promise<ImportReport> {
  return request<ImportReport>("import_config", { input });
}

/** P1：HAR 导入（当前构建返回 NOT_IMPLEMENTED） */
export function importHar(): Promise<void> {
  return request<void>("import_har");
}

// ==================== Profile / KeyRef ====================

export function listProfiles(): Promise<BankProfileView[]> {
  return request<BankProfileView[]>("list_profiles");
}

export function upsertProfile(input: UpsertProfileInput): Promise<BankProfileView> {
  return request<BankProfileView>("upsert_profile", { input });
}

export function deleteProfile(profileId: string, force = false): Promise<void> {
  return request<void>("delete_profile", { profileId, force });
}

export function listKeyRefs(profileId: string): Promise<KeyRefView[]> {
  return request<KeyRefView[]>("list_key_refs", { profileId });
}

export function upsertKeyRef(input: UpsertKeyRefInput): Promise<KeyRefView> {
  return request<KeyRefView>("upsert_key_ref", { input });
}

export function deleteKeyRef(keyRefId: string): Promise<void> {
  return request<void>("delete_key_ref", { keyRefId });
}

export function testKeyRef(input: TestKeyRefInput): Promise<KeyTestResult> {
  return request<KeyTestResult>("test_key_ref", { input });
}

export function triggerCallback(input: TriggerCallbackInput): Promise<CallbackResult> {
  return request<CallbackResult>("trigger_callback", { input });
}

// ==================== Nacos ====================

export function listNacosConnections(): Promise<NacosConnectionView[]> {
  return request<NacosConnectionView[]>("list_nacos_connections");
}

export function upsertNacosConnection(
  input: UpsertNacosConnectionInput,
): Promise<NacosConnectionView> {
  return request<NacosConnectionView>("upsert_nacos_connection", { input });
}

export function deleteNacosConnection(connectionId: string): Promise<void> {
  return request<void>("delete_nacos_connection", { connectionId });
}

export function testNacosConnection(connectionId: string): Promise<NacosTestResult> {
  return request<NacosTestResult>("test_nacos_connection", { connectionId });
}

export function getNacosStatus(serviceId?: string | null): Promise<NacosStatusResponse> {
  return request<NacosStatusResponse>("get_nacos_status", {
    serviceId: serviceId ?? null,
  });
}

export function retryNacosRegistration(serviceId: string): Promise<void> {
  return request<void>("retry_nacos_registration", { serviceId });
}

// ==================== 设置 / 兼容迁移 ====================

export function getSettings(): Promise<AppSettingsView> {
  return request<AppSettingsView>("get_settings");
}

export function updateSettings(patch: SettingsPatch): Promise<AppSettingsView> {
  return request<AppSettingsView>("update_settings", { patch });
}

export function importLegacyMcpPrefs(
  port?: number | null,
  autoStart?: boolean | null,
): Promise<McpStatusView> {
  return request<McpStatusView>("import_legacy_mcp_prefs", {
    port: port ?? null,
    autoStart: autoStart ?? null,
  });
}

// ==================== MCP 服务器 ====================

export function getMcpStatus(): Promise<McpStatusView> {
  return request<McpStatusView>("get_mcp_status");
}

export function startMcpServer(port?: number | null): Promise<McpStatusView> {
  return request<McpStatusView>("start_mcp_server", { port: port ?? null });
}

export function stopMcpServer(): Promise<McpStatusView> {
  return request<McpStatusView>("stop_mcp_server");
}

// ==================== 事件通道 / 变更订阅 ====================

/** 创建实时事件通道（网络监控页） */
export async function createChannel(onMessage: (event: RequestEvent) => void): Promise<void> {
  const channel = createChannelAdapter<RequestEvent>(onMessage);
  await request<void>("create_channel", { onEvent: channel });
}

/** 销毁实时事件通道 */
export function destroyChannel(): Promise<void> {
  return request<void>("destroy_channel");
}

/** 订阅规则/场景/服务/设置变更事件（应用常驻） */
export async function subscribeRuleChanges(onChange: (event: ChangeEvent) => void): Promise<void> {
  const channel = createChannelAdapter<ChangeEvent>(onChange);
  await request<void>("subscribe_rule_changes", { onChange: channel });
}

// `ResponseKind`/`MockResponseSpec` 等类型在调用方函数签名中通过 @/types 使用；
// 这里保留类型导出以避免调用方重复 import 时出现循环依赖。
export type {
  AddVariantOptions,
  UpdateVariantOptions,
  ResponseKind,
  MockResponseSpec,
  ResponseVariant,
};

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
 * API 接口层
 *
 * 封装所有 Tauri 命令调用，提供类型安全的 API 接口。
 * 所有错误会通过 ElMessage 显示，并重新抛出。
 */

import { invoke } from "@tauri-apps/api/core";
import { Channel } from "@tauri-apps/api/core";
import { ElMessage } from "element-plus";
import type {
  McpStatus,
  MockServiceDetail,
  MockRule,
  ResponseKind,
  RuleChangeEvent,
  ServiceStatus,
  ResponseEvent,
  CreateServiceParams,
  UpdateServiceParams,
  CreateRuleParams,
  UpdateRuleParams,
  UpgradeNotice,
  RuleGroupSummary,
  RuleGroupDeleteResult,
  ConflictReport,
} from "@/types";

/**
 * 统一请求封装
 *
 * 调用 Tauri 命令，自动处理错误并显示提示。
 */
async function request<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    ElMessage({
      message: String(error),
      type: "error",
    });
    throw error;
  }
}

// ==================== 服务管理 ====================

/** 获取所有服务（含运行状态） */
export function listServices(): Promise<MockServiceDetail[]> {
  return request<MockServiceDetail[]>("list_services");
}

/** 获取服务状态列表 */
export function listServiceStatus(): Promise<ServiceStatus[]> {
  return request<ServiceStatus[]>("list_service_status");
}

/** 获取单个服务 */
export function getService(id: string): Promise<MockServiceDetail | null> {
  return request<MockServiceDetail | null>("get_service", { id });
}

/** 添加服务 */
export function addService(params: CreateServiceParams): Promise<string> {
  return request<string>("add_service", { ...params });
}

/** 更新服务 */
export function updateService(params: UpdateServiceParams): Promise<void> {
  return request<void>("update_service", { ...params });
}

/** 删除服务 */
export function deleteService(id: string): Promise<void> {
  return request<void>("delete_service", { id });
}

/** 启动服务 */
export function startService(id: string): Promise<void> {
  return request<void>("start_service", { id });
}

/** 停止服务 */
export function stopService(id: string): Promise<void> {
  return request<void>("stop_service", { id });
}

// ==================== 规则管理 ====================

/** 获取服务的规则列表 */
export function listRules(serviceId: string): Promise<MockRule[]> {
  return request<MockRule[]>("list_rules", { serviceId });
}

/** 获取单条规则（含响应集与激活项） */
export function getRule(id: string): Promise<MockRule | null> {
  return request<MockRule | null>("get_rule", { id });
}

/** 添加规则 */
export function addRule(params: CreateRuleParams): Promise<string> {
  return request<string>("add_rule", { params });
}

/** 更新规则（只改传入的字段） */
export function updateRule(params: UpdateRuleParams): Promise<void> {
  return request<void>("update_rule", { params });
}

/** 删除规则 */
export function deleteRule(id: string): Promise<void> {
  return request<void>("delete_rule", { id });
}

/** 删除服务的所有规则 */
export function deleteRulesByService(serviceId: string): Promise<void> {
  return request<void>("delete_rules_by_service", { serviceId });
}

// ==================== 规则分组与批量操作 ====================

export function listRuleGroups(serviceId: string): Promise<RuleGroupSummary[]> {
  return request<RuleGroupSummary[]>("list_rule_groups", { serviceId });
}

export function addRuleGroup(serviceId: string, name?: string | null): Promise<RuleGroupSummary> {
  return request<RuleGroupSummary>("add_rule_group", { serviceId, name: name ?? null });
}

export function renameRuleGroup(id: string, name: string | null): Promise<RuleGroupSummary> {
  return request<RuleGroupSummary>("rename_rule_group", { id, name });
}

export function deleteRuleGroup(id: string, deleteRules = false): Promise<RuleGroupDeleteResult> {
  return request<RuleGroupDeleteResult>("delete_rule_group", { id, deleteRules });
}

export function setRuleGroup(ruleId: string, groupId: string | null): Promise<MockRule> {
  return request<MockRule>("set_rule_group", { ruleId, groupId });
}

export function setGroupRulesEnabled(groupId: string, enabled: boolean): Promise<string[]> {
  return request<string[]>("set_group_rules_enabled", { groupId, enabled });
}

export function setAllRulesEnabled(serviceId: string, enabled: boolean): Promise<string[]> {
  return request<string[]>("set_all_rules_enabled", { serviceId, enabled });
}

export function analyzeRuleConflicts(serviceId: string): Promise<ConflictReport> {
  return request<ConflictReport>("analyze_rule_conflicts", { serviceId });
}

// ==================== 响应变体 ====================
// 每个操作返回后端仓库中的最新完整规则，调用方应用它而不是信任本地状态。

/** 新增响应变体（追加到末尾），kind 缺省为 static，activate 缺省为 true */
export function addVariant(
  ruleId: string,
  name: string,
  mockResponse: string,
  kind: ResponseKind = "static",
  activate = true,
): Promise<MockRule> {
  return request<MockRule>("add_variant", { ruleId, name, mockResponse, kind, activate });
}

/** 重命名响应变体 */
export function renameVariant(ruleId: string, variantId: string, name: string): Promise<MockRule> {
  return request<MockRule>("rename_variant", { ruleId, variantId, name });
}
/**
 * 更新响应变体的类型与内容（单一内容槽：切类型的同时内容被替换）
 */
export function updateVariant(
  ruleId: string,
  variantId: string,
  kind: ResponseKind,
  mockResponse: string,
): Promise<MockRule> {
  return request<MockRule>("update_variant", { ruleId, variantId, kind, mockResponse });
}

/** 切换激活的响应变体；variantId 为 null 表示取消激活（回退到规则本身的 mockResponse） */
export function selectVariant(ruleId: string, variantId: string | null): Promise<MockRule> {
  return request<MockRule>("select_variant", { ruleId, variantId });
}

/** 删除响应变体 */
export function deleteVariant(ruleId: string, variantId: string): Promise<MockRule> {
  return request<MockRule>("delete_variant", { ruleId, variantId });
}

/** 校验 JS 脚本语法（仅诊断，不弹 toast） */
export async function validateScript(script: string): Promise<void> {
  await invoke<void>("validate_script", { script });
}

// ==================== 事件通道 ====================

/** 创建事件通道 */
export async function createChannel(onMessage: (event: ResponseEvent) => void): Promise<void> {
  const channel = new Channel<ResponseEvent>();
  channel.onmessage = onMessage;
  await request<void>("create_channel", { onEvent: channel });
}

/** 销毁事件通道 */
export function destroyChannel(): Promise<void> {
  return request<void>("destroy_channel");
}

/**
 * 订阅规则变更事件（应用启动后常驻，不随网络监控录制开关）
 *
 * 规则被任一入口改动时回调；与上面的响应事件通道分开。
 */
export async function subscribeRuleChanges(onChange: (event: RuleChangeEvent) => void): Promise<void> {
  const channel = new Channel<RuleChangeEvent>();
  channel.onmessage = onChange;
  await request<void>("subscribe_rule_changes", { onChange: channel });
}

// ==================== 应用 ====================

/**
 * 启动时检查版本更新：升级后返回提示（含当前版本的更新说明），首次启动或版本未变返回 null。
 *
 * 直接走 invoke 而不经 request：检测失败不该在启动时弹错误提示。
 */
export function checkAppUpdate(): Promise<UpgradeNotice | null> {
  return invoke<UpgradeNotice | null>("check_app_update");
}

// ==================== MCP 服务器 ====================

/** 获取 MCP 服务器状态 */
export function getMcpStatus(): Promise<McpStatus> {
  return request<McpStatus>("get_mcp_status");
}

/** 启动 MCP 服务器（端口缺省时由后端使用默认端口） */
export function startMcpServer(port?: number): Promise<McpStatus> {
  return request<McpStatus>("start_mcp_server", { port: port ?? null });
}

/** 停止 MCP 服务器 */
export function stopMcpServer(): Promise<void> {
  return request<void>("stop_mcp_server");
}

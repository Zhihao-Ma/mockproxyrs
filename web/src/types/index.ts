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
 * M1 领域类型定义
 *
 * 与 Rust 后端（serde rename_all = "camelCase"）一一对应。
 */

// ==================== 通用枚举 ====================

export type ServiceState = "stopped" | "starting" | "running" | "stopping" | "error";

export type Method = "ALL" | "GET" | "POST" | "PUT" | "DELETE" | "PATCH" | "HEAD" | "OPTIONS";

export type RuleMode = "mock" | "forward" | "record" | "mock_and_record";

export type RuleSource = "manual" | "recorded" | "har" | "openapi";

export type ResponseKind = "static" | "script";

export type Charset = "utf-8" | "gbk" | "gb18030";

export type BodyEncoding = "text" | "base64";

export interface HeaderEntry {
  name: string;
  value: string;
}

// ==================== 响应模型 ====================

/** 统一的结构化响应定义（默认响应与响应变体共用） */
export interface MockResponseSpec {
  kind: ResponseKind;
  status: number;
  headers: HeaderEntry[];
  contentType: string | null;
  charset: Charset | null;
  bodyEncoding: BodyEncoding;
  body: string;
}

/** 响应变体（响应集管理）；kind/content 为后端派生的只读字段 */
export interface ResponseVariant {
  id: string;
  ruleId: string;
  name: string;
  position: number;
  response: MockResponseSpec;
  /** 派生只读：response.kind */
  kind: ResponseKind;
  /** 派生只读：response.body */
  content: string;
  /** 所属服务当前 revision */
  revision: number;
}

// ==================== 规则 / 场景 ====================

export type ConditionOp = "equals" | "exists";

export interface FieldCondition {
  name: string;
  op: ConditionOp;
  value?: string | null;
}

export interface RuleConditions {
  headers: FieldCondition[];
  query: FieldCondition[];
}

export interface StatusErrorFault {
  type: "status_error";
  status: number;
  headers: HeaderEntry[];
  contentType: string | null;
  charset: Charset | null;
  body?: string | null;
}

export interface TimeoutFault {
  type: "timeout";
  delayMs: number;
}

export interface ConnectionResetFault {
  type: "connection_reset";
  delayMs: number;
}

export interface MalformedFault {
  type: "malformed";
  status: number;
  contentType: string;
  body: string;
}

export interface TruncatedFault {
  type: "truncated";
  status: number;
  contentType: string;
  body: string;
  declaredContentLength: number;
}

export type FaultConfig =
  | StatusErrorFault
  | TimeoutFault
  | ConnectionResetFault
  | MalformedFault
  | TruncatedFault;

export type FaultType = FaultConfig["type"] | "none";

export interface MockRule {
  id: string;
  serviceId: string;
  scenarioId: string;
  /** 所属规则分组；null 表示未分组（仅影响展示与组织，不影响匹配） */
  groupId: string | null;
  name: string | null;
  urlPattern: string;
  isRegex: boolean;
  method: Method;
  priority: number;
  enabled: boolean;
  mode: RuleMode;
  delayMs: number | null;
  conditions: RuleConditions;
  fault: FaultConfig | null;
  response: MockResponseSpec;
  responseVariants: ResponseVariant[];
  selectedVariantId: string | null;
  source: RuleSource;
  /** 旧版 forward_and_record 迁移标记：为 true 时必须先 setRuleMode 才能启用 */
  requiresModeChoice: boolean;
  /** 所属服务当前 revision */
  revision: number;
  createdAt: number;
  updatedAtMs: number;
  /** 后端派生只读兼容字段：rule.response.body */
  mockResponse?: string;
  /** 后端派生只读兼容字段：rule.response.kind === "script" */
  useScript?: boolean;
}

export interface RuleGroupSummary {
  id: string;
  serviceId: string;
  name: string | null;
  createdAt: number;
  ruleCount: number;
  enabledCount: number;
}

/** delete_rule_group 的返回值（与 ruleGroupDeleted 事件同构） */
export interface RuleGroupDeleteResult {
  groupId: string;
  serviceId: string;
  deleteRules: boolean;
  ruleIds: string[];
}

export interface Scenario {
  id: string;
  serviceId: string;
  name: string;
  isDefault: boolean;
  isActive: boolean;
  createdAtMs: number;
  updatedAtMs: number;
  ruleCount?: number;
  /** 所属服务当前 revision */
  revision: number;
}

export type ScenarioDeletePolicy =
  | { type: "reject_if_not_empty" }
  | { type: "delete_rules" }
  | { type: "move_rules_to"; targetScenarioId: string };

export interface CreateScenarioInput {
  serviceId: string;
  name: string;
  expectedRevision?: number | null;
}

export interface CloneScenarioInput {
  sourceScenarioId: string;
  name: string;
  includeRules?: boolean;
  expectedRevision?: number | null;
}

export interface DeleteScenarioInput {
  scenarioId: string;
  policy?: ScenarioDeletePolicy;
  activateDefault?: boolean;
  dryRun?: boolean;
  expectedRevision?: number | null;
}

export interface ScenarioDeletePreview {
  scenarioId: string;
  scenarioName: string;
  ruleCount: number;
  isActive: boolean;
  fallbackToDefault: boolean;
  targetScenarioId: string | null;
}

export interface DeleteScenarioResult {
  deleted: boolean;
  scenarioId: string;
  deletedRules: number;
  movedRules: number;
  fallbackToDefault: boolean;
  preview?: ScenarioDeletePreview;
}

export interface ScenarioActivateResult {
  serviceId: string;
  activeScenarioId: string;
  revision: number;
}

// ==================== 服务 ====================

export type UpstreamConfig =
  | { type: "none" }
  | { type: "fixed"; url: string }
  | {
      type: "nacos";
      connectionId: string;
      serviceName: string;
      namespace?: string | null;
      group?: string | null;
      healthyOnly: boolean;
      cacheTtlMs: number;
    };

export interface NacosRegisterConfig {
  enabled: boolean;
  connectionId: string;
  serviceName: string;
  namespace?: string | null;
  group?: string | null;
  advertiseIp: string;
  metadata: Record<string, string>;
  allowSharedTarget: boolean;
}

export interface RedactionConfig {
  headers?: string[] | null;
  bodyJsonPaths: string[];
  bodyRegexes: string[];
  rawMode?: boolean | null;
}

export interface MockServiceDetail {
  id: string;
  key: string;
  name: string;
  listenAddr: string;
  /** 旧字段兼容：仅 upstream=fixed 时的 URL */
  targetUrl: string;
  profileId: string | null;
  upstream: UpstreamConfig;
  tlsVerify: boolean;
  connectTimeoutMs: number;
  readTimeoutMs: number;
  nacosRegister: NacosRegisterConfig | null;
  redaction: RedactionConfig | null;
  revision: number;
  running: boolean;
  state: ServiceState;
  boundAddr: string | null;
  lastError: string | null;
  nacosRegistration: NacosRegistrationState | null;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface CreateServiceInput {
  id?: string;
  key?: string;
  name: string;
  listenAddr: string;
  targetUrl?: string;
  upstream?: UpstreamConfig;
  profileId?: string | null;
  tlsVerify?: boolean;
  connectTimeoutMs?: number;
  readTimeoutMs?: number;
  nacosRegister?: NacosRegisterConfig | null;
  redaction?: RedactionConfig | null;
}

export interface UpdateServiceInput {
  key?: string;
  name?: string;
  listenAddr?: string;
  upstream?: UpstreamConfig;
  profileId?: string | null;
  clearProfile?: boolean;
  tlsVerify?: boolean;
  connectTimeoutMs?: number;
  readTimeoutMs?: number;
  nacosRegister?: NacosRegisterConfig | null;
  clearNacosRegister?: boolean;
  redaction?: RedactionConfig | null;
  clearRedaction?: boolean;
  expectedRevision?: number | null;
}

// ==================== 规则输入 ====================

/** create_rule 的 params（camelCase；与 parse_rule_fields 对应） */
export interface CreateRuleParams {
  scenarioId?: string;
  /** 仅创建时生效；null/缺省为未分组 */
  groupId?: string | null;
  name?: string | null;
  urlPattern: string;
  isRegex?: boolean;
  method?: Method;
  enabled?: boolean;
  mode?: RuleMode;
  priority?: number;
  delayMs?: number | null;
  conditions?: RuleConditions;
  fault?: FaultConfig | null;
  response?: MockResponseSpec;
  /** 兼容旧字段：不可与 response 同时发送 */
  mockResponse?: string;
  useScript?: boolean;
  source?: RuleSource;
  expectedRevision?: number | null;
}

/** update_rule 的 params（部分更新；name/delayMs/fault 传 null 表示清除） */
export interface UpdateRuleParams {
  scenarioId?: string;
  name?: string | null;
  urlPattern?: string;
  isRegex?: boolean;
  method?: Method;
  enabled?: boolean;
  mode?: RuleMode;
  priority?: number;
  delayMs?: number | null;
  conditions?: RuleConditions;
  fault?: FaultConfig | null;
  response?: MockResponseSpec;
  /** 兼容旧字段：不可与 response 同时发送 */
  mockResponse?: string;
  useScript?: boolean;
  source?: RuleSource;
  expectedRevision?: number | null;
}

// ==================== 变体输入 ====================

/** add_response_variant 参数：response 与 kind/content 二选一（不可同时发送） */
export interface AddVariantOptions {
  response?: MockResponseSpec | null;
  kind?: ResponseKind | null;
  content?: string | null;
  activate?: boolean;
  expectedRevision?: number | null;
}

/** update_response_variant 参数 */
export interface UpdateVariantOptions {
  ruleId?: string | null;
  name?: string | null;
  response?: MockResponseSpec | null;
  kind?: ResponseKind | null;
  content?: string | null;
  expectedRevision?: number | null;
}

// ==================== 规则冲突分析 ====================

export type ConflictSeverity = "error" | "warning" | "info";

export type ConflictType = "exactDuplicate" | "regexDuplicate" | "exactShadowsRegex";

export interface ConflictRuleRef {
  ruleId: string;
  name: string | null;
  urlPattern: string;
  method: Method;
  isRegex: boolean;
  groupId: string | null;
  groupName: string | null;
  /** name 非空取 name，否则 urlPattern */
  label: string;
}

export interface RuleConflict {
  conflictType: ConflictType;
  severity: ConflictSeverity;
  message: string;
  /** 冲突会同时命中的具体请求方法集合 */
  methods: Method[];
  /** 参与冲突的全部规则明细（后端已按优先级降序） */
  rules: ConflictRuleRef[];
  /** 按确定性全序实际生效的规则 id（同场景、同条件下） */
  winRuleId: string | null;
  /** 冲突所属场景（跨场景不判定冲突） */
  scenarioId: string;
  /** 参与规则均带相同的非空条件：仅在条件满足时同时命中 */
  conditional: boolean;
}

export interface ConflictReport {
  serviceId: string;
  conflicts: RuleConflict[];
}

// ==================== 事件 ====================

export type EventDirection = "inbound" | "callback";

export interface RequestEvent {
  id: string;
  requestId: string;
  direction: EventDirection;
  serviceId: string;
  serviceName: string;
  profileId: string | null;
  scenarioId: string | null;
  scenarioName: string | null;
  matchedRuleId: string | null;
  matchedRuleName: string | null;
  matchedVariantId: string | null;
  mode: RuleMode | null;
  isMock: boolean;
  forwarded: boolean;
  method: string;
  url: string;
  path: string;
  query: string;
  requestHeaders: HeaderEntry[];
  requestBody: string | null;
  requestBodyEncoding: BodyEncoding;
  requestBodyCharset: Charset | null;
  requestBodyTruncated: boolean;
  requestBodyOmitted: boolean;
  responseStatus: number | null;
  responseHeaders: HeaderEntry[];
  responseBody: string | null;
  responseBodyEncoding: BodyEncoding;
  responseBodyCharset: Charset | null;
  responseBodyTruncated: boolean;
  responseBodyOmitted: boolean;
  responseSource: string | null;
  upstreamAddress: string | null;
  upstreamStatus: number | null;
  upstreamDurationMs: number | null;
  upstreamError: string | null;
  totalDurationMs: number;
  faultType: string | null;
  errorCode: string | null;
  errorMessage: string | null;
  matchReason: string | null;
  unmatchedReason: string | null;
  isRecording: boolean;
  redacted: boolean;
  schemaVersion: number;
  createdAtMs: number;
  completedAtMs: number;
}

export interface EventFilter {
  serviceId?: string | null;
  ruleId?: string | null;
  mode?: RuleMode | null;
  status?: number | null;
  isRecording?: boolean | null;
  direction?: EventDirection | null;
  unmatchedReason?: string | null;
  fromMs?: number | null;
  toMs?: number | null;
}

export interface EventQuery extends EventFilter {
  cursor?: string | null;
  limit?: number | null;
}

export interface EventPage {
  items: RequestEvent[];
  nextCursor: string | null;
  hasMore: boolean;
  total: number;
}

export interface EventStats {
  queued: number;
  queuedBytes: number;
  dropped: number;
  persisted: number;
  storeErrors: number;
}

export interface EventExport {
  schemaVersion: number;
  exportedAt: number;
  count: number;
  nextCursor: string | null;
  items: RequestEvent[];
}

export type EventRuleTarget =
  | {
      type: "new_rule";
      name?: string | null;
      urlPattern?: string | null;
      method?: string | null;
      priority?: number | null;
    }
  | { type: "variant"; ruleId: string; variantName?: string | null };

export interface EventToRuleInput {
  eventId: string;
  serviceId?: string | null;
  scenarioId?: string | null;
  target: EventRuleTarget;
  confirmTruncated?: boolean;
  apply?: boolean;
  expectedRevision?: number | null;
}

export interface RuleConversionPreview {
  eventId: string;
  response: MockResponseSpec;
  ruleDraft?: MockRule | null;
  warnings: string[];
  applied: boolean;
  rule?: MockRule | null;
}

// ==================== 应用 / 设置 / MCP ====================

export interface StartupError {
  code: string;
  message: string;
  dataDir: string;
  dbPath: string;
}

export interface StartupStatus {
  ok: boolean;
  dataDir: string;
  error: StartupError | null;
}

export interface McpStatusView {
  running: boolean;
  port: number | null;
  url: string | null;
  autoStart: boolean;
  lastError: string | null;
  toolCount: number;
}

export interface RuntimeStatusView {
  version: string;
  dataDir: string;
  servicesTotal: number;
  servicesRunning: number;
  nacosRegistrations: number;
  events: EventStats;
  mcp: McpStatusView;
}

export interface LimitsSettings {
  maxRequestBytes: number;
  maxResponseBytes: number;
  eventMaxBodyBytes: number;
  eventMaxRedactionBytes: number;
  eventRetentionDays: number;
  eventMaxCount: number;
  scriptTimeoutMs: number;
  scriptMaxConcurrency: number;
  scriptQueueTimeoutMs: number;
  upstreamConnectTimeoutMs: number;
  upstreamReadTimeoutMs: number;
  redactionRawMode: boolean;
  redactionRawModeAcknowledged: boolean;
}

export type BodyRedactionKind = "json_path" | "regex";

export interface BodyRedactionRule {
  serviceId?: string | null;
  kind: BodyRedactionKind;
  pattern: string;
  replacement: string;
}

export interface RedactionSettings {
  sensitiveHeaders: string[];
  bodyRules: BodyRedactionRule[];
  rawMode: boolean;
  rawModeAcknowledged: boolean;
}

export interface ScenarioOverrideSettings {
  enabled: boolean;
  headerName: string;
}

export interface AppSettingsView {
  limits: LimitsSettings;
  redaction: RedactionSettings;
  scenarioOverride: ScenarioOverrideSettings;
  mcpAutoStart: boolean;
  mcpPort: number;
}

export interface SettingsPatch {
  limits?: LimitsSettings;
  redaction?: RedactionSettings;
  scenarioOverride?: ScenarioOverrideSettings;
  mcpAutoStart?: boolean;
  mcpPort?: number;
}

// ==================== Profile / KeyRef / 回调 ====================

export type KeyType =
  | "pem_private_key"
  | "pem_public_key"
  | "pkcs12"
  | "symmetric_key"
  | "raw_secret";

export type CallbackTrigger =
  | { type: "manual" }
  | { type: "on_rule_match"; ruleId: string };

export interface CallbackTemplate {
  id: string;
  name: string;
  url: string;
  method: string;
  headers: HeaderEntry[];
  bodyTemplate?: string | null;
  bodyScript?: string | null;
  delayMs: number;
  timeoutMs: number;
  trigger: CallbackTrigger;
}

export interface KeyRefView {
  id: string;
  profileId: string;
  name: string;
  keyType: KeyType;
  algorithmHint?: string | null;
  fingerprint?: string | null;
  algorithmSupport: string[];
  secretPresent: boolean;
  createdAtMs: number;
}

export interface BankProfileView {
  id: string;
  key: string;
  name: string;
  description?: string | null;
  defaultCharset: Charset;
  callbacks: CallbackTemplate[];
  keyRefs: KeyRefView[];
  servicesUsing: string[];
  createdAtMs: number;
  updatedAtMs: number;
}

export interface KeyMaterialInput {
  format: string;
  value: string;
  password?: string | null;
}

export interface UpsertProfileInput {
  id?: string;
  key: string;
  name: string;
  description?: string | null;
  defaultCharset?: Charset | null;
  callbacks?: CallbackTemplate[] | null;
  expectedRevision?: number | null;
}

export interface UpsertKeyRefInput {
  id?: string;
  profileId: string;
  name: string;
  keyType: KeyType;
  algorithmHint?: string | null;
  material?: KeyMaterialInput | null;
  replace?: boolean;
}

export interface TestKeyRefInput {
  keyRefId: string;
  algorithm: string;
  data?: string;
  dataEncoding?: string | null;
  signature?: string | null;
  signatureEncoding?: string | null;
  iv?: string | null;
  ivEncoding?: string | null;
  outputEncoding?: string | null;
}

export interface KeyTestResult {
  ok: boolean;
  verified?: boolean | null;
  output?: string | null;
  message?: string | null;
}

export interface TriggerCallbackInput {
  profileId: string;
  callbackId: string;
  context?: unknown;
}

export interface CallbackResult {
  ok: boolean;
  status?: number | null;
  durationMs: number;
  body?: string | null;
  message?: string | null;
}

// ==================== Nacos ====================

export type NacosEnvironment = "dev" | "test" | "prod" | "unknown";

export type NacosAuthMode = "none" | "username_password" | "access_token";

export interface NacosConnectionView {
  id: string;
  key: string;
  name: string;
  serverAddr: string;
  namespace: string;
  groupName: string;
  environment: NacosEnvironment;
  authMode: NacosAuthMode;
  username: string | null;
  hasPassword: boolean;
  passwordEnv: string | null;
  accessTokenEnv: string | null;
  tlsVerify: boolean;
  timeoutMs: number;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface UpsertNacosConnectionInput {
  id?: string;
  key: string;
  name: string;
  serverAddr: string;
  namespace?: string | null;
  groupName?: string | null;
  environment?: NacosEnvironment;
  authMode?: NacosAuthMode;
  username?: string | null;
  password?: string | null;
  passwordEnv?: string | null;
  accessToken?: string | null;
  accessTokenEnv?: string | null;
  tlsVerify?: boolean;
  timeoutMs?: number;
}

export interface RegisterTarget {
  connectionId: string;
  serviceName: string;
  namespace: string;
  group: string;
  ip: string;
  port: number;
  metadata: Record<string, string>;
}

export type NacosRegistrationState =
  | { state: "disabled" }
  | { state: "pending"; target?: RegisterTarget | null }
  | { state: "registering"; target: RegisterTarget }
  | {
      state: "registered";
      target: RegisterTarget;
      registeredAtMs: number;
      lastHeartbeatOkMs: number;
      heartbeatDegraded: boolean;
    }
  | {
      state: "retrying";
      target: RegisterTarget;
      attempts: number;
      nextRetryAtMs: number;
      lastError: string;
    }
  | { state: "deregistering"; target: RegisterTarget }
  | { state: "error"; target?: RegisterTarget | null; code: string; message: string };

export interface NacosTestResult {
  ok: boolean;
  latencyMs: number;
  message?: string | null;
}

export interface NacosStatusResponse {
  connections: NacosConnectionView[];
  registrations: Record<string, NacosRegistrationState>;
  test?: NacosTestResult | null;
}

// ==================== 导入导出 ====================

export type ImportFormat = "yaml" | "json";

export interface ExportScope {
  kind: "all" | "service" | "profile" | string;
  id?: string | null;
}

export interface ImportIssue {
  severity: string;
  code: string;
  path: string;
  message: string;
}

export interface ExportResult {
  schemaVersion: number;
  format: ImportFormat;
  content: string;
  warnings: ImportIssue[];
}

export interface ImportConfigInput {
  format?: ImportFormat;
  content: string;
  dryRun?: boolean;
  prune?: boolean;
}

export interface ImportAction {
  action: string;
  entity: string;
  path: string;
  id?: string | null;
  key?: string | null;
}

export interface ImportPlan {
  actions: ImportAction[];
  warnings: ImportIssue[];
  errors: ImportIssue[];
  passwordRequired?: boolean;
  keyRefSecretRequired?: boolean;
}

export interface ImportApplyResult {
  servicesCreated: number;
  servicesUpdated: number;
  scenariosUpserted: number;
  rulesCreated: number;
  rulesUpdated: number;
  variantsUpserted: number;
  profilesUpserted: number;
  connectionsUpserted: number;
  prunedRules: number;
  prunedVariants: number;
  affectedServices: string[];
}

export interface ImportReport {
  dryRun: boolean;
  plan: ImportPlan;
  applied?: ImportApplyResult | null;
  warnings: ImportIssue[];
  errors: ImportIssue[];
}

// ==================== 变更事件 ====================

/** subscribe_rule_changes 推送的变更事件（type 为区分标签） */
export type ChangeEvent =
  | { type: "ruleUpdated"; rule: MockRule; revision: number }
  | { type: "ruleDeleted"; ruleId: string; serviceId: string; revision: number }
  | {
      type: "batchEnabled";
      serviceId: string;
      ruleIds: string[];
      enabled: boolean;
      revision: number;
    }
  | { type: "rulesCleared"; serviceId: string; revision: number }
  | { type: "ruleGroupCreated"; group: RuleGroupSummary }
  | { type: "ruleGroupUpdated"; group: RuleGroupSummary }
  | {
      type: "ruleGroupDeleted";
      groupId: string;
      serviceId: string;
      deleteRules: boolean;
      ruleIds: string[];
      revision: number;
    }
  | { type: "scenarioChanged"; serviceId: string; scenarios: Scenario[]; revision: number }
  | { type: "serviceStateChanged"; service: MockServiceDetail }
  | { type: "serviceDeleted"; serviceId: string }
  | { type: "settingsChanged"; settings: AppSettingsView }
  | { type: "profilesChanged" }
  | { type: "nacosStateChanged"; serviceId: string | null; connectionId: string | null }
  | { type: "nacosRegistration"; serviceId: string; registration: NacosRegistrationState }
  | { type: "mcpStateChanged"; running: boolean; port: number; error: string | null }
  | { type: "eventsCleared"; deleted: number };

/** 旧名称兼容 */
export type RuleChangeEvent = ChangeEvent;

// ==================== 版本更新提示 ====================

/**
 * 版本更新提示（应用升级后首次启动时后端返回）
 *
 * notes 为 CHANGELOG 中当前版本的小节（Markdown）；没有对应小节时为 null。
 */
export interface UpgradeNotice {
  /** 上次启动时的版本号 */
  from: string;
  /** 当前版本号 */
  to: string;
  notes: string | null;
}

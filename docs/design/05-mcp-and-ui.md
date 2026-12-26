# 05 MCP 控制面与桌面 UI 设计

版本：v0.3（2026-12-21，评审轮次 2 修订）

本文覆盖 MCP-01~10、UI-01~09、ARC-04，以及 M1 新工具 schema/兼容/覆盖矩阵和前端 API 适配边界。

## 1. MCP 服务器生命周期与默认启动（MCP-02）

### 1.1 后端生命周期

- 新增 `core::mcp::McpManager`（由 `ControlService` 持有，Tauri `AppState` 不再单独持有 `mcp_server`）：
  ```rust
  pub struct McpManager {
      server: tokio::sync::Mutex<Option<McpHttpServer>>,
      settings: Arc<SettingsService>,
      control: Weak<ControlService>, // 只持 Weak，打破 ControlService->McpManager->Server->Tools->ControlService 环
      last_error: RwLock<Option<String>>,
  }
  impl McpManager {
      pub fn attach(&self, control: Weak<ControlService>);
      pub async fn start_with_port(&self, port: u16) -> Result<McpStatusView>;
      pub async fn stop(&self) -> Result<McpStatusView>;
      pub async fn restart(&self, port: u16) -> Result<McpStatusView>;
      pub async fn status(&self) -> McpStatusView; // running/port/url/autoStart/lastError
      pub async fn boot(&self) -> McpStatusView;   // 应用启动时调用
  }
  ```
- **所有权**：`ControlService` 拥有 `Arc<McpManager>`；`McpManager` 持 `Weak<ControlService>` 与 `tokio::sync::Mutex<Option<McpHttpServer>>`（`start` 放入、`stop` 取走 drop）；`McpHttpServer` 持 `Arc<McpTools>`；`McpTools` 只持 `Weak<ControlService>`；工具调用时 `Weak::upgrade()`，失败返回 `STARTUP_FAILED`/`INTERNAL_ERROR` 错误。不会有强引用环；单测断言强引用计数与 drop 行为。
- **启动顺序（`desktop/src-tauri/src/setup.rs`）**：
  1. 初始化日志/数据目录（优先级固定为 `--data-dir` > `MOCKPROXYRS_DATA_DIR` > 默认目录，见 00 §3.3）→ `SqliteRepository::new`（执行 001~012 迁移，含旧数据迁移标记与规则分组）；打开/迁移/quick_check 失败**不得 panic**，进入 `AppState::Failed(StartupError)` 错误页并可查询 `get_startup_status`；成功则构造 `ControlService`（含 EventService worker、NacosManager、SettingsService）；
  2. 读取 `app_setting` 中 `mcp.port`（缺省 release 27120 / dev 27121，合并 v0.5 dev 隔离；debug 旧库存量 27120 自动迁移为 27121）与 `mcp.autoStart`（缺省 **true**）；启动失败状态（数据库/目录不可用）不启动 MCP；
  3. 若 `mcp.autoStart` 为 true（含缺省），**不等待前端页面/侧边栏**，立即调用 `McpManager::start_with_port(port)`（异步启动；bind 失败记录 `last_error` 并广播 `McpStateChanged`，不阻断应用启动）；
  4. 启动 `EventService` 订阅/广播、`NacosManager` reconcile、应用退出 hook。
- 绑定地址固定 `127.0.0.1:<port>`；`McpHttpServer::start` 只接受 loopback 地址（非回环地址直接返回参数错误，不提供 UI 配置项）。
- 端口冲突/启动失败：`McpStatusView { running:false, port:None, autoStart, lastError: Some("MCP_PORT_IN_USE: ...") }`；UI 弹窗/状态区显示错误；不影响应用其他功能；用户可修改端口后重试（修改端口时若运行中先 stop 再 start，失败保持失败状态）。
- 应用退出：`McpManager::stop()` 发送关闭信号并释放端口（不阻塞超过 1s）；`McpHttpServer` 当前 accept/connection 逻辑保留，但增加 Host/Origin 校验与错误响应。

### 1.2 旧 localStorage 偏好迁移

旧版本 `web/src/stores/mcp.ts` 使用 `localStorage["mockproxyrs:mcp"]`（`{port, autoStart}`，`autoStart` 旧默认 false）。迁移策略：

1. 后端 DB `app_setting` 无 `mcp.prefsMigrated` 时，前端 `App.vue` 挂载时（不依赖侧边栏）调用一次 Tauri command `import_legacy_mcp_prefs({ port?: number, autoStart?: boolean })`，参数来自旧 localStorage key；
2. 若 localStorage 不存在（全新安装或无旧配置）：前端传 `{ }`；后端写 `mcp.prefsMigrated=true`，保留默认 `mcp.autoStart=true`、`mcp.port` 为当前构建默认（release 27120 / dev 27121）（若 MCP 已按默认启动则保持）；
3. 若旧 key 存在：后端写 `mcp.port`/`mcp.autoStart`；若旧 `autoStart=false`：**停止当前已启动的 MCP**（保证旧用户显式关闭保留关闭）；若旧 `autoStart=true` 且端口不同：重启到旧端口；然后 `mcp.prefsMigrated=true`；
4. 前端迁移成功后删除旧 localStorage key；此后 MCP 偏好唯一来源为 DB `app_setting`，`stores/mcp.ts` 不再读写 localStorage；UI 修改自动启动/端口通过 `update_settings`/`set_mcp_settings` 写入 DB；
5. 该命令幂等：`mcp.prefsMigrated=true` 后再调用直接返回当前状态。因为后端在迁移命令前可能已默认启动一次，旧用户 `autoStart=false` 场景会出现短暂本机启动然后停止；设计接受该短暂状态，并在日志记录迁移来源（localhost 仅本机）。

### 1.3 工具层改造

- `McpTools` 只持 `Weak<ControlService>`（不持 `Arc`，避免引用环）；`call()` 内仅做参数解析/参数级校验/`upgrade()`/调用控制层/DTO 转换；不再直接写 repository/RuleStore。
- `ToolResult` 保留 `isError`；业务错误文本为：
  ```json
  {"code":"VALIDATION_FAILED","message":"...","details":{...}}
  ```
  键为 `code/message/details`（camelCase 字段名可固定小写 `code/message/details`，便于 Agent/日志）；`details` 不得包含秘密。
- 参数级错误（缺失必填、类型错误、未知工具、未知参数、非法枚举）返回 JSON-RPC `-32602`；业务校验/执行失败（资源不存在、冲突、Nacos 注册失败、脚本验证失败等）返回 `isError:true` 结果。`forward_and_record` 作为已移除字段在参数解析阶段返回可读协议错误（优先 `isError`? 设计：工具 schema 不含它，但 handler 显式检测并返回 `isError:true`、JSON `{"code":"LEGACY_FIELD_REMOVED",...}`，方便旧 Agent 读取迁移提示；未知参数同样处理需谨慎：统一未知参数返回 -32602，但 `forward_and_record` 特殊转成 isError 迁移提示）。

## 2. 传输安全（MCP-06）

`core::mcp::server::handle` 在读取 body 前校验：

1. **只监听 127.0.0.1**：`McpHttpServer::start_loopback(port)` 内部绑定 `127.0.0.1:port`；若调用方传非 loopback 地址返回 `InvalidAddress`，无配置项可绕开；
2. **Host 校验**：HTTP/1.1 请求必须有 `Host`；允许值为 `127.0.0.1:<port>`、`localhost:<port>`、`[::1]:<port>`（端口必须等于实际监听端口；无端口时只有当 port=80 不适用，故要求显式端口；大小写不敏感）；其他 Host 返回 HTTP 403 `FORBIDDEN_HOST`（JSON `{code,message}`）；缺失 Host 返回 400；
3. **Origin 校验**：若存在 `Origin`，仅允许 `http://127.0.0.1:<any-port>`、`http://localhost:<any-port>`、`http://[::1]:<any-port>`（浏览器本地页面/工具）；其他 Origin 返回 403 `FORBIDDEN_ORIGIN`；无 Origin（CLI/MCP 客户端）允许；`Origin: null` 拒绝；
4. **方法/路径**：仅 `POST /mcp`（兼容 `/`）与 `DELETE`；其他 405；请求体上限 32 MiB（沿用），超限 413；
5. **日志**：MCP 请求日志记录工具名/耗时/是否错误，不记录参数中的 secret（upsert_key_ref/upsert_nacos_connection 的参数在日志层脱敏）与返回秘密；不记录 env 变量值；
6. **事件/导出安全投影**：`query_events/get_event/count_events/export_events` 始终返回安全投影（03 §1.4）；即使 `rawMode` 开启，也不经 MCP 返回 raw body/敏感头；M1 无 `allowRaw` 绕过；Nacos/KeyRef secret 永不经工具返回；
7. **测试**：非回环访问失败、非法 Host/Origin 403、正常 `127.0.0.1:port` / `localhost:port` 可访问；至少与一个目标客户端（Claude Code/Cursor/Delta）验证 HTTP 与 stdio 接入；rawMode 开启但 MCP 查询无明文安全测试。

## 3. 现有 13 个工具兼容（MCP-01/03）

保持工具名与基本参数名不变：`list_services`、`list_rules`、`get_rule`、`create_rule`、`update_rule`、`set_rule_enabled`、`delete_rule`、`list_response_variants`、`add_response_variant`、`rename_response_variant`、`update_response_variant`、`select_response_variant`、`delete_response_variant`。

兼容规则：

| 项 | 处理 |
|---|---|
| `list_services` | 返回旧字段 `id/name/listenAddr/targetUrl/running` + 新字段 `key/profileId/upstream/state/boundAddr/nacosRegistration/revision`；`targetUrl` 为 fixed URL（非 fixed 为空串） |
| `list_rules/get_rule/create_rule/update_rule/变体工具` | 返回完整 MockRule（含 canonical `response`、`responseVariants[].response`、`scenarioId/priority/mode/conditions/fault/source/requiresModeChoice`、当前 `revision`；派生旧字段 `mockResponse/useScript` 和变体 `kind/content` 只读输出） |
| `create_rule/update_rule` 旧参数 | `mock_response`/`use_script`/`delay_ms`/`enabled`/`method`/`url_pattern`/`is_regex`/`name` 继续接受；新参数 `scenario_id` 或 `scenario_name`、`priority`、`mode`、`conditions`、`fault`、`response`、`source`、`expected_revision?` |
| `create_rule` 响应 | `response` 与旧字段互斥（`RESPONSE_CONFLICT`）；仅旧字段按默认 spec 创建并显式 `charset=Some(utf-8)`；无 response/旧字段时默认静态空响应（200/text/body ""） |
| `update_rule` 部分兼容（评审阻塞 5） | `response` **全量替换 + 缺省补默认**（不保留旧 response 未提供字段）；仅 `mock_response` **只改现有 `response.body`，保留原 kind/status/headers/contentType/charset/bodyEncoding**（脚本规则不静默变静态）；仅 `use_script` 只改 `response.kind`，保留 body 等；同时 old 两字段改 kind+body，保留其他字段；`response` 与任何旧字段同时传 → `RESPONSE_CONFLICT` |
| `forward_and_record` | 不再出现在 schema；显式传入返回 `isError` + `LEGACY_FIELD_REMOVED`，提示使用 `mode`；不得静默忽略 |
| 响应变体工具 | `list_response_variants` 每项必须返回 canonical `response` **和**派生 `kind/content`；`add_response_variant` 接受 `response` 或旧 `content`/`kind`（互斥）；`update_response_variant` schema 中 `content` 在提供 `response` 时可省略（`content`/`kind` 均可选），仅 `content` 只改现有 `response.body` 保留原 kind/其他字段，仅 `kind` 只改 kind，`response` 与 `content`/`kind` 同传 → `RESPONSE_CONFLICT` |
| disabled 规则 | `set_rule_enabled`/`update_rule` 新语义：禁用规则不参与匹配；`instructions`/工具描述同步更新（旧描述“禁用仍遮住后续”移除） |
| `mode`/迁移标记（CMP-05） | 若 `requiresModeChoice=true`，`set_rule_enabled(enabled=true)` 或 `update_rule(enabled=true)` 未带 `mode` 字段时返回 `RULE_REQUIRES_MODE_CHOICE`；`update_rule` 显式传 `mode`（patch 中存在该字段）或调用 `set_rule_mode` 清除标记并写审计日志。**不提供 `confirmModeChoice` / 任何绕过参数** |
| 结构化响应 charset | `response.charset` 可为 null（推导）或 `utf-8/gbk/gb18030`；`contentType` 含 charset 与显式 `charset` 冲突保存返回 `INVALID_RESPONSE`；`contentType` 含 GBK 而省略 charset 时按 GBK 解析；状态 1xx 作为最终响应返回 `INVALID_RESPONSE` |
| 并发编辑 | 所有 mutation 工具都可带 `expected_revision?`（整数）；与当前服务 revision 不符返回 `REVISION_CONFLICT`（details 含当前 revision）；不传时由服务端 per-service 写锁串行化，仍返回最新 revision |
| `instructions` | 更新为 v0.4.0 模型 + M1 语义：移除 forward_and_record、旧禁用/优先级/覆盖说法；加入 mode、scenario、structured response/charset、crypto/charset API、Nacos 护栏、事件查询/计数/安全投影；测试校验关键词且禁止旧关键词（如 `forwardAndRecord` 只允许出现在“已移除”说明中或完全不出现） |

## 4. M1 新增 MCP 工具与 schema

所有工具的 argument 名使用 snake_case（与现有工具一致）；返回值为 camelCase JSON。公共参数片段：

```json
// ResponseSpec（作为 response 参数/返回的一部分；所有字段可省略，按默认补齐）
{
  "type": "object",
  "required": [],
  "properties": {
    "kind": {"type":"string","enum":["static","script"],"default":"static"},
    "status": {"type":"integer","minimum":100,"maximum":599,"default":200,"description":"语法范围 100~599；M1 最终响应拒绝 1xx（INVALID_RESPONSE），实际 200~599"},
    "headers": {"type":"array","default":[],"items":{"type":"object","required":["name","value"],"properties":{"name":{"type":"string"},"value":{"type":"string"}}}},
    "contentType": {"type":["string","null"],"default":null,"description":"含 charset 时参与统一解析；与显式 charset 冲突 -> INVALID_RESPONSE"},
    "charset": {"type":["string","null"],"enum":["utf-8","gbk","gb18030",null],"default":null,"description":"null=推导：contentType charset > profile.defaultCharset > utf-8"},
    "bodyEncoding": {"type":"string","enum":["text","base64"],"default":"text"},
    "body": {"type":"string","default":""}
  },
  "additionalProperties": false
}
```

> **response 默认值语义（评审轮次 2 第 3 项）**：`response` 提供时按“**全量替换 + 缺省补默认**”处理——所有字段可省略，省略值固定为 `kind=static`、`status=200`、`headers=[]`、`contentType=null`、`charset=null`（走有效 charset 推导）、`bodyEncoding=text`、`body=""`；`create_rule`/`update_rule`/`add_response_variant`/`update_response_variant` 均如此，**不保留旧 response 的未提供字段**（仅旧字段局部更新路径除外，见 §3）。旧字段 `mock_response/use_script` / 变体 `content/kind` 仍接受但按局部兼容规则处理（§3）；`response` 与任何旧字段同时出现 → `RESPONSE_CONFLICT`。所有 mutation 工具公共可选参数 `expected_revision`（MCP-04）。

### 4.1 工具清单（M1 新增，共 42 个，其中 P0 36 + P1 6）

| 分组 | 工具 | 优先级 | 主要参数 | 返回/用途 |
|---|---|---|---|---|
| 服务 | `get_service` | P0 | `service_id` | ServiceView（含 state/boundAddr/nacosRegistration/revision） |
| 服务 | `create_service` | P0 | `key`(必填) `name` `listen_addr` `upstream?` `profile_id?` `redaction?` `tls_verify?` `connect_timeout_ms?` `read_timeout_ms?` `nacos_register?` | ServiceView |
| 服务 | `update_service` | P0 | `service_id` + 可改字段（listen_addr/name/key?/upstream/redaction/.../nacos_register）+ `expected_revision?` | ServiceView（运行中热更新/必要时重启）；`key` 修改冲突校验 |
| 服务 | `delete_service` | P0 | `service_id`, `expected_revision?` | `{ok,id}`（运行中先停止/注销） |
| 服务 | `start_service` / `stop_service` | P0 | `service_id` | ServiceView |
| 服务 | `restart_service` | P0 | `service_id`, `expected_revision?` | ServiceView（停止+注销+释放端口 → bind → 注册；RUN-01） |
| 规则 | `set_rule_mode` | P0 | `rule_id`, `mode: mock, forward, record, mock_and_record`, `expected_revision?` | MockRule（清除迁移标记；无 confirm 绕过） |
| 规则 | `set_rule_fault` | P0 | `rule_id`, `fault: FaultConfig 或 null`, `expected_revision?` | MockRule（null 清除） |
| 规则 | `explain_match` | P1 | `service_id`, `method`, `url`, `headers?`, `query?` | `{matchedRuleId?,tier?,reason,candidates?}`（事件已含 matchReason/unmatchedReason） |
| 场景 | `list_scenarios` | P0 | `service_id` | Scenario[]（含 isActive/isDefault/ruleCount） |
| 场景 | `create_scenario` | P0 | `service_id`, `name`, `expected_revision?` | Scenario |
| 场景 | `rename_scenario` | P0 | `scenario_id`, `name`, `expected_revision?` | Scenario |
| 场景 | `delete_scenario` | P0 | `scenario_id`, `rule_policy?: reject, delete, move`, `target_scenario_id?`, `activate_default?`, `dry_run?`, `expected_revision?` | 预览/删除结果（含规则数/回退） |
| 场景 | `activate_scenario` | P0 | `service_id`, `scenario_id`, `expected_revision?` | `{serviceId,activeScenarioId,revision}` |
| 场景 | `clone_scenario` | **P0** | `source_scenario_id`, `name`, `include_rules?`(default true), `expected_revision?` | Scenario（MCP-03 P0 要求场景复制；含规则/变体深复制） |
| 事件 | `query_events` | P0 | `service_id?`, `rule_id?`, `mode?`, `status?`, `is_recording?`, `direction?`, `unmatched_reason?`, `from_ms?`, `to_ms?`, `cursor?`, `limit?` | EventPage（items 安全投影；含 `total`） |
| 事件 | `count_events` | **P0** | 同 query 过滤字段（无 cursor/limit） | `{count}`（MCP-05 按条件计数；共享 SQL 过滤） |
| 事件 | `get_event` | P0 | `event_id` | RequestEvent（安全投影） |
| 事件 | `clear_events` | P0 | 过滤条件（同 query）且需 `all:true` 或至少一个过滤条件 | `{deleted: n}` |
| 事件 | `export_events` | P1 | 过滤条件（同 query）+ `limit?` + `cursor?` | 导出 JSON envelope（**始终安全投影**；REC-07） |
| 事件 | `convert_event_to_rule` | P0 | `event_id`, `apply?`(default false), `service_id?`, `scenario_id?`, `target`(new_rule 或 variant), `confirm_truncated?`, `expected_revision?` | 预览或 MockRule（保留 charset/encoding） |
| 导入导出 | `export_config` | P0 | `scope?` (`all`, `service`, `profile`), `id?`, `format?` (`yaml` default；P0 也支持 json) | `{schemaVersion,content,warnings}`（含 secret 扫描/脱敏警告） |
| 导入导出 | `import_config` | P0 | `format?` (`yaml` default / `json`), `content`, `dry_run?`(default **true**), `prune?`(default false) | ImportReport（plan/errors/warnings/applied?） |
| 导入导出 | `import_har` | P1 | `content`, `service_id`, `scenario_id?`, `dry_run?` | HarPreview/ImportReport |
| Nacos | `list_nacos_connections` | P0 | 无 | 连接列表（无密码/token，含 authMode/username/passwordEnv/accessTokenEnv 名称、hasPassword/hasAccessToken） |
| Nacos | `upsert_nacos_connection` | P0 | `id?`, `key`, `name`, `server_addr`, `namespace?`, `group_name?`, `environment`(dev,test,prod,unknown), `auth_mode`(none, username_password, access_token), `username?`, `password?`(write-only), `password_env?`, `access_token?`(write-only), `access_token_env?`, `tls_verify?`, `timeout_ms?` | 连接视图；凭证只写不回显；secretRef/env 互斥 |
| Nacos | `delete_nacos_connection` | P0 | `connection_id` | `{ok}`；被服务引用时拒绝 |
| Nacos | `test_nacos_connection` | P0 | `connection_id` | NacosTestResult |
| Nacos | `get_nacos_status` | P0 | `service_id?` | 连接状态 + 服务注册状态（Retrying/Registered 等，含 lastError；无秘密） |
| Nacos | `retry_nacos_registration` | P0 | `service_id` | `{ok}`/状态 |
| Profile/密钥 | `list_profiles` / `upsert_profile` / `delete_profile` | P0 | profile 元数据（key/name/description/default_charset/callbacks?）；`delete_profile` 支持 `force?` | ProfileView（无 secret） |
| Profile/密钥 | `list_key_refs` | P0 | `profile_id` | KeyRefView[]（无 secret） |
| Profile/密钥 | `upsert_key_ref` | P0 | `profile_id`, `name`, `key_type`, `algorithm_hint?`, `material:{format, value, password?}`，顶层 `replace?`；format=`pem|pem_public|pkcs12|raw_base64|raw_hex|raw_utf8` | KeyRefView（只写 secret；支持类型/格式/长度校验见 02 §7.1-7.2） |
| Profile/密钥 | `delete_key_ref` | P0 | `key_ref_id` | `{ok}`；默认允许删除（脚本运行时将报 `KEY_REF_NOT_FOUND`），UI 需二次确认；若被当前 Profile 脚本引用，返回 warning `KEY_REF_IN_USE`（不阻止删除但需记录） |
| Profile/密钥 | `test_key_ref` | P0 | `key_ref_id`, `algorithm`, `data`, `data_encoding?`, `signature?`, `signature_encoding?`, `iv?`, `iv_encoding?` | `{ok, verified?}`/签名/加解密测试结果（不返回私钥） |
| 回调 | `trigger_callback` | P1 | `profile_id`, `callback_id`, `context?` | CallbackResult（事件记录） |
| 健康 | `get_runtime_status` | P0 | 无 | 应用版本/MCP（running/port/autoStart/lastError）/dataDir/服务统计与运行状态/Nacos 摘要/事件队列统计 |
| 设置 | `get_settings` / `update_settings` | P1 | 允许键白名单（redaction 非 raw、event 限制、script 超时等）；MCP 端口/autoStart 不经 MCP 修改（避免自断） | 设置视图（不含秘密） |

> 计数核对：现有 13 + 新增 42（P0：36；P1：`explain_match`、`export_events`、`import_har`、`trigger_callback`、`get_settings`、`update_settings` 共 6 个）。`clone_scenario` 按 MCP-03 P0 要求从 P1 升为 P0；`get_settings/update_settings` 保留 P1 并在交付说明标注；实现时若合并工具（如 `set_rule_fault` 并入 `update_rule`）必须保留覆盖矩阵映射。

### 4.2 关键工具 schema 细节

**`create_service` / `update_service` / `restart_service`**：`key` 必须匹配 `^[a-zA-Z0-9][a-zA-Z0-9._-]{1,63}$`（唯一）；`listenAddr` 解析 SocketAddr；`upstream` 三态；`redaction` 与 01 §2.1 一致；`nacosRegister` 字段与 01 §2.1 一致，`advertiseIp` 必填；返回完整 ServiceView（含 `revision`、`nacosRegistration`）。`restart_service` 固定语义见 00 §3.3（停止先注销、释放端口、重新 bind、再注册；bind 失败置 Error）。

**`update_response_variant` / `list_response_variants` schema（评审阻塞 5）**：

```json
// update_response_variant 的参数（全部可选，至少提供要改的字段之一；response 与 content/kind 互斥）
{
  "response_variant_id": "v-...",
  "name": "可选",
  "response": { /* MockResponseSpec；提供时全量替换 + 缺省补默认，不保留旧 response 字段 */ },
  "content": "可选；仅提供时只改现有 response.body，保留原 kind/其他字段",
  "kind": "可选；static|script；仅改 response.kind",
  "expected_revision": 0
}
// list_response_variants 的每项返回：
{
  "id": "v-...", "ruleId": "r-...", "name": "...", "position": 0,
  "response": { /* canonical MockResponseSpec */ },
  "kind": "static|script", "content": "派生只读兼容字段（= response.body）",
  "revision": 0
}
```

- `response` 与 `content`/`kind` 同传 → `RESPONSE_CONFLICT`；`content` 在提供 `response` 时可省略；`add_response_variant` 的 `response` 与旧 `content`/`kind` 同样互斥（旧字段映射同 create_rule）；`list_response_variants` 必须返回 canonical `response` 与派生 `kind/content`。

**revision DTO 约定（评审轮次 2 第 7 项）**：`ServiceView`、`RuleView`、`ScenarioView`、`VariantView` 均输出 owning service 的 `revision: u64`（不要求每个子实体持久化独立 revision）；所有 mutation 接受可选 `expected_revision`；冲突返回 `REVISION_CONFLICT`，`details` 包含 `currentRevision` 与当前对象快照（至少当前 revision + 资源 id），不静默覆盖旧状态。规则/场景/变体列表与单条 get 的 revision 必须同源且一致（01 §2.1）。

**`create_rule` / `update_rule` 新增字段与兼容**：
- `scenario_id` 或 `scenario_name`（二选一；缺省 default）；
- `priority`（i32，默认 0）；`mode`（mock|forward|record|mock_and_record，默认 mock；新建时默认 mock）；
- `conditions`：`{"headers":[{"name":"x-tenant","op":"equals","value":"a"}],"query":[...]}`；
- `fault`：01 §2.2 的 tagged object 或 null；
- `response`：见公共片段；`source` 允许 `manual|recorded|har|openapi`（M1 工具创建默认 manual；录制转换由专用工具设置）；
- `create_rule` 必须至少提供 `url_pattern`，可选 `response` 或旧 `mock_response/use_script`；`update_rule` 只更新传入字段（`delay_ms:null`/`fault:null`/`conditions:null` 清空对应字段）；旧字段只改其对应槽位（§3 表）；`response` 与旧字段同传 `RESPONSE_CONFLICT`；
- 所有 mutation 接受 `expected_revision?`；不匹配 `REVISION_CONFLICT`。

**`query_events` / `count_events` / `get_event` 返回（评审阻塞 9/10）**：
- `query_events` 返回 `{items:[RequestEvent...], nextCursor, hasMore, total}`；`items` 与 `get_event` 都经过 `mcp_safe_view`（03 §1.4）：无论 `rawMode` 是否开启，raw 存储事件 body 为 null 且 `*Omitted=true`、`redacted=true`，敏感头始终掩码；Nacos/KeyRef secret 永不出现；`requestHeaders`/`responseHeaders` 返回**有序 `HeaderEntry[]`**（保留重复头如 Set-Cookie），不得压平成对象。
- `count_events` 返回 `{count}`，过滤条件与 `query_events` 完全一致（`service_id/rule_id/mode/status/is_recording/direction/unmatched_reason/from_ms/to_ms`），复用同一 SQL 条件；**`mode=none` 映射 SQL `mode IS NULL`**；`query_events` 的 `total` 与 `count_events` 在同一数据快照上一致（同事务查询）。
- `get_event` 不存在 `EVENT_NOT_FOUND`；非法过滤/游标 `EVENT_QUERY_INVALID`。

**`export_events`（P1）**：过滤条件 + `limit?`（默认 1000，最大 10000）+ `cursor?`；返回 `{"schemaVersion":1,"exportedAt":"<epochMs>","count":n,"nextCursor":...,"items":[...]}`；每项安全投影，raw 存储事件 body 省略；不提供 raw 选项（03 §1.6）。

**`upsert_nacos_connection`（评审非阻塞）**：
- `auth_mode=none` 时拒绝 username/password/accessToken 字段（`VALIDATION_FAILED`）；`username_password` 需要 `username` + 凭证源；`access_token` 不需要 username/password，使用 `access_token`/`access_token_env`；
- `password`/`access_token` 只写：写入 SecretStore 并清空对应 env 字段；`password_env`/`access_token_env` 只存变量名并删除旧 SecretStore 文件；同一类凭证的 secret 与 env 同时传 → `VALIDATION_FAILED`；`password_env` 与 `password` 同理；
- 更新时省略凭证字段保留现有来源；切换 `auth_mode` 必须显式提供新模式的凭证或已有可用凭证，否则返回 `NACOS_CREDENTIALS_MISSING`（保存可成功但 test/register 报错，UI/工具给 warning）；
- 返回视图只含 `authMode/username/passwordEnv/accessTokenEnv/hasPassword/hasAccessToken`，永不含 password/accessToken 值；`environment=prod` 允许保存连接但注册被阻断；`namespace/group` 是连接默认值。

**`upsert_key_ref`（评审阻塞 1/11）**：
- `key_type` ∈ `pem_private_key|pem_public_key|pkcs12|symmetric_key|raw_secret`；`material.format` ∈ `pem|pem_public|pkcs12|raw_base64|raw_hex|raw_utf8`；`material.value` 按 format 解析；`material.password` 只写（仅 `pkcs12` 使用，`pem` 私钥必须未加密，加密 PEM 返回 `UNSUPPORTED_KEY_FORMAT`）；
- 校验长度/算法提示：`AES-128-CBC`=16 bytes、`AES-256-CBC`=32 bytes（`symmetric_key` 必填 algorithmHint）；`HMAC-SHA256` 非空（<16 bytes warning）；`raw_secret` 1..=4096 bytes；`pkcs12` 仅支持纯 Rust 算法矩阵（02 §7.2），不支持 → `UNSUPPORTED_KEY_FORMAT`/`INVALID_PKCS12`，不回退 OpenSSL；
- 返回 `{id,profileId,name,keyType,algorithmHint,fingerprint,algorithmSupport,createdAt}`；不返回 material/password；`replace` 缺省 false 时同名/同 id 更新需显式 replace（否则 `ALREADY_EXISTS`）。

**`convert_event_to_rule`**：`target` JSON：`{"type":"new_rule","name?":"...","url_pattern?":"...","method?":"POST","priority?":0}` 或 `{"type":"variant","rule_id":"...","variant_name?":"..."}`；`apply=false` 仅返回 `{preview:{response,ruleDraft},warnings}`；`apply=true` 落库并返回 MockRule；先经 `mcp_safe_view`（raw 存储事件 body 省略 → `EVENT_BODY_TRUNCATED`，不把明文写入规则），响应保留事件 encoding/charset（03 §1.5）。

**`import_config` / `export_config`**：`import_config.format` 支持 `yaml|json`（P0，同一 schema）；`dry_run` 默认 true；`run_apply` 需显式 `dry_run=false`；`export_config` 支持 `format?`（yaml 默认，json P0）。完整字段见 03 §3.1；Nacos `upstream=nacos`、`redaction`、`authMode/username/passwordEnv/accessTokenEnv` 均 round-trip；secret 扫描警告/错误符合 03 §3.1。

**`clone_scenario`（P0）**：`source_scenario_id`、`name`、`include_rules?`（默认 true）；返回新 Scenario（含 `revision`）；`include_rules=true` 深复制规则/变体并生成新 id/createdAtMs，同时建立 `oldVariantId -> newVariantId` 映射并重映射 `selectedVariantId`（找不到对应变体或源未选中则置 null）；`include_rules=false` 新场景无规则；名称冲突 `SCENARIO_NAME_CONFLICT`。

**`explain_match`（P1）**：返回 `{matchedRuleId?,tier?,reason,matchReason?,unmatchedReason?,candidates?}`；M1 即使未实现该 P1 工具，事件字段 `matchReason/unmatchedReason` 也覆盖 MCP-05 最低可观测要求。

### 4.3 FR ↔ MCP 工具覆盖矩阵（M1，与 4.1 一致）

| 需求 | 工具 |
|---|---|
| RUN-01/02/04, NAC-02/03 服务生命周期与配置 | `list_services`, `get_service`, `create_service`, `update_service`, `delete_service`, `start_service`, `stop_service`, `restart_service`, `get_runtime_status` |
| MAT-01~07 规则匹配 | `list_rules`, `get_rule`, `create_rule`, `update_rule`, `set_rule_enabled`, `set_rule_mode`, `delete_rule`, `explain_match`(P1)；事件 `matchReason/unmatchedReason` |
| RSP-01/02/07/08 结构化响应/响应集 | `create_rule/update_rule` 的 `response`，`list_response_variants`, `add_response_variant`, `rename_response_variant`, `update_response_variant`, `select_response_variant`, `delete_response_variant` |
| RSP-04/05 故障 | `set_rule_fault`（或 `update_rule.fault`） |
| RSP-09/10 银行 Profile/KeyRef | `list_profiles`, `upsert_profile`, `delete_profile`, `list_key_refs`, `upsert_key_ref`, `delete_key_ref`, `test_key_ref`；服务 `create/update` 的 `profile_id` |
| RSP-11 回调 P1 | `trigger_callback` |
| REC-01~07 事件/录制/脱敏/导出 | `query_events`, `count_events`, `get_event`, `clear_events`, `export_events`(P1), `convert_event_to_rule` |
| SCN-01~04 场景 | `list_scenarios`, `create_scenario`, `rename_scenario`, `delete_scenario`, `activate_scenario`, `clone_scenario`（P0；SCN-03 header 覆盖为 P1，无专用工具，随服务/设置配置） |
| IMP-01~05 导入导出/HAR | `export_config`, `import_config`（yaml/json，dry_run/apply）, `import_har`(P1) |
| NAC-01/04/05/07 Nacos 配置/状态/重试 | `list_nacos_connections`, `upsert_nacos_connection`, `delete_nacos_connection`, `test_nacos_connection`, `get_nacos_status`, `retry_nacos_registration`；服务配置中的 `nacos_register/upstream` |
| MCP-01~10 / RUN-03 状态 | `get_runtime_status`；MCP 生命周期由 `McpManager` 自身驱动，不经工具自停/自改端口；`get_settings`/`update_settings`(P1，明确例外，不阻塞 MCP-03 P0) |

## 5. instructions 与 stdio 桥接

### 5.1 `initialize.instructions` 更新

保留现有“流程→数据模型→脚本 API→约定”结构，改为 M1 语义，至少包含：

- 数据模型：MockRule 新字段（scenarioId/priority/mode/conditions/fault/response/responseVariants/selectedVariantId/source/requiresModeChoice）；`response` 的 `MockResponseSpec` JSON 形状；说明旧字段仅兼容输入/输出、建议用 `response`；
- 匹配：优先级降序、6 档顺序、created_at 降序（较新者优先）/id 降序决胜、禁用不参与、重复条件允许保存并由 list_rule_conflicts 提示、条件 P1；不再包含“正则无优先级”“禁用遮住后续”“同 key 覆盖”；
- 模式：`mock/forward/record/mock_and_record`；明确 `forward_and_record` 已移除（只能作为迁移说明出现，不能出现在工具参数示例）；
- 脚本 API：旧 request 字段 + `bodyBase64/charset/defaultResponse` + 新返回形态 + `crypto` 原型表（P0 RSA/HMAC/AES/Base64/Hex + `encodeCharset/decodeCharset`；AES-CBC 必填 IV + PKCS#7；SM 如启用）；密钥引用不可读回；
- 响应 charset：`contentType` charset 与显式 charset 冲突报 `INVALID_RESPONSE`；未指定时按 profile.defaultCharset/utf-8 推导；1xx 最终响应拒绝；
- 场景/事件/导入导出/Nacos 护栏/错误码（`isError` JSON 结构、协议错误区分）；事件工具始终返回安全投影（raw 模式也不返回明文）；`count_events`/`restart_service`/`clone_scenario` 可用；迁移规则必须显式选择 mode，没有绕过参数；
- 工具版本/变更提示（升级后重新 tools/list）。

- 测试：`test_instructions_document_script_api_and_current_model` 扩展断言新关键词（`mode`, `response`, `bodyBase64`, `encodeCharset`, `decodeCharset`, `crypto`, `Scenario`, `scenario`, `Nacos`, `count_events`, `restart_service`, `REMOVED` 等）并断言旧语义句子及已删除的绕过字段名不出现在 instructions/tools schema；工具 descriptions 同步更新（尤其 `enabled`/`url_pattern`/`forward_and_record`/raw 安全说明）。

### 5.2 stdio 桥接

- `mcp-bridge` 保留 `mockproxyrs-mcp [--port <port>]`（默认与同构建模式桌面一致：release 27120 / debug 27121）与 JSON-RPC 行协议；继续通过 `UpstreamClient`/HTTP 转发 `POST /mcp`；**不持有规则状态**；增加 Host 头（`Host: 127.0.0.1:<port>`）以通过 MCP Host 校验；HTTP 非 2xx（含 403 Host/Origin）回 JSON-RPC 错误并附可读信息；桌面未启动/连接失败返回 `BRIDGE_ERROR` 可读提示；构建/配置文档更新（workspace member、二进制路径）。
- 现有桥接测试保留并增加 Host/Origin 拒绝场景（桥接正常通过）。

## 6. 桌面 UI 信息架构

现有路由（`/proxy` 服务规则页、`/network` 网络监控）保留；新增/扩展页面与组件：

### 6.1 侧边栏 / 服务管理 / 启动错误

- 应用启动失败（数据目录/DB 损坏/迁移失败）时，`App.vue` 先调用 `get_startup_status`，展示阻塞式错误页：错误码（`DATABASE_CORRUPT` 等）、dataDir/data.db 路径、恢复建议（恢复备份/检查权限/使用 `--data-dir` 或 `MOCKPROXYRS_DATA_DIR` 切换目录），不渲染正常业务页；不得自动删除数据库。
- 服务列表显示：运行状态（stopped/starting/running/error 四态 + Nacos 注册状态点/提示）；创建/编辑服务弹窗扩展：`key`（自动由名称生成，可编辑，稳定）、listenAddr、upstream 类型（none/fixed URL/nacos：选择 connection/service/namespace/group/healthyOnly/cacheTtlMs）、profile 选择、redaction 追加规则、TLS 校验/超时高级项、Nacos 注册（默认关闭，enable 时展开 connection/serviceName/namespace/group/advertiseIp/metadata/allowSharedTarget）；共享默认目标需强警示确认弹窗；保存/启动前端校验；
- 服务运行中修改端口：提示将重启（先注销旧实例再绑定）；服务卡片显示 `boundAddr`、Nacos 状态/错误、**重启按钮（调用 `restart_service`）**、重试注册按钮；重启/停止/启动共享同一生命周期语义（RUN-01），端口占用/bind 失败显示 Error 与错误码。
- 保存带 `expected_revision`；遇到 `REVISION_CONFLICT` 时显示“已被其他操作更新”并重新加载最新规则，不用旧表单覆盖。

### 6.2 规则页（`/proxy`）

- 顶部服务配置卡：上述字段摘要（key/upstream/profile/Nacos 状态）；当前激活场景 badge + 场景切换下拉（≤2 次点击）+ “场景管理”入口；
- 规则编辑：
  - 方法扩展为 ALL/GET/POST/PUT/DELETE/PATCH/HEAD/OPTIONS；
  - `priority` 数字输入、`mode` 选择（mock/forward/record/mock_and_record）；移除旧 `forward_and_record` 字段（旧行为由 `mock_and_record` 提供）；
  - `requiresModeChoice` 规则显示黄色 banner：“旧版转发并记录规则已停用，请选择处理模式后再启用”（提供 Mock / Mock 并记录 / 录制 / 转发），选择后调用 `set_rule_mode` 并清除标记（无 `confirmModeChoice` 快捷绕过）；
  - 结构化响应编辑器：status（提示最终响应 200~599，1xx 被拒）、headers 键值列表（可增删、禁止保留头/非法控制字符前端校验+后端校验提示）、contentType（可含 charset）、charset（“自动推导”/UTF-8/GBK/GB18030；显示解析后的有效 charset 与 Profile 默认值）、bodyEncoding（text/base64，base64 提供辅助/提示）、body 编辑器（JSON 格式化/脚本 CodeMirror）；当 contentType charset 与显式 charset 冲突时前端提示并阻止保存；默认响应与响应集 tab 共用 `ResponseEditor` 组件；
  - 延迟/故障配置（fault 类型/参数）、条件（P1 折叠区）；来源标签（manual/recorded/har）；
  - 脚本编辑器保持现有校验按钮；帮助弹窗更新新 API（crypto/bodyBase64/defaultResponse、旧响应说明）；
- 规则 tab 上下文菜单增加“复制规则/移动到场景”（P1）；错误用后端结构化 message 提示。

### 6.3 场景管理

- 新增场景管理抽屉/弹窗：场景列表（default 标记、激活标记、规则数）、创建/重命名/删除/激活、复制（UI 入口 P1；控制层/MCP `clone_scenario` 为 P0，含/不含规则）；删除显示影响预览（规则数/是否激活/回退 default），支持策略选择（拒绝/删除/移动到目标）；激活变更后规则页/监控页立即反映。
- SCN-03 按 Header 覆盖场景为 P1：设置页提供 `scenarioOverride.enabled/headerName`（默认关闭）；未实现时显示“P1 未启用”并保持关闭，不默认开启。

### 6.4 网络监控页（`/network`）

- 数据源改为 `EventService`：`queryEvents` 历史 + `subscribe_events` 实时；保留现有简洁界面但新增：
  - 过滤器：服务、规则、mode（mock/forward/record/mock_and_record）、状态码、未命中原因 `unmatchedReason`、时间范围、仅录制 `isRecording`；分页/加载更多；顶部显示 `total` 与 `count_events` 结果；
  - 详情抽屉/区域：请求/响应头体（**头按有序 `HeaderEntry[]` 展示，保留重复头如多个 Set-Cookie**；脱敏/截断/omitted/raw 标记，显示 bodyCharset/encoding）、匹配规则/场景/响应变体、`matchReason/unmatchedReason`、上游状态/地址/耗时、总耗时、错误/故障类型、requestId；
  - 操作：清空事件（确认）、从事件创建规则或应用到响应集（预览、保留 delay/其他字段、截断/omitted 事件警告、保留 charset/encoding）、跳转规则、导出事件（P1，始终安全投影）；
  - 顶部录制开关改名/语义为“暂停/继续实时刷新”（事件始终记录；按钮不影响持久化）；显示事件队列条数/字节/丢弃/存储错误计数（如 >0 提示）；
  - 空状态/加载失败可操作；大 body 折叠/格式化 JSON（沿用现有 `prettyJson`）；MCP 工具返回安全投影，UI 本地 raw 模式仅按用户显式确认显示并经脱敏标记。

### 6.5 设置页（新增路由/弹窗）

- 通用：事件保留天数/最大条数/事件体上限/脱敏完整 body 上限（maxRedactionBytes）/队列条数/字节上限、请求/响应大小上限、脚本超时/并发、默认上游超时；显示只读 `dataDir` 与备份提示（`VACUUM INTO`，`secrets/` 单独备份）；
- 脱敏：全局敏感头列表（内置默认项只读展示 + 追加项）、Body JSON 路径/正则规则编辑（增删/校验）、raw 模式开关（默认关闭；开启弹二次确认/风险说明，保存后事件标记 raw）；服务级 redaction 只追加不削弱内置默认；
- MCP：端口、自动启动（DB 持久化，默认开启）、运行状态/最后错误、HTTP/stdio 配置复制（与 McpDialog 共用；弹窗仍可从侧边栏打开）；
- Nacos 连接管理：列表/新增/编辑/删除/测试；environment、authMode（none/username_password/access_token）、username、凭证来源（本地密钥/环境变量名，互斥）、password/accessToken 输入（只写、不回显、占位显示“已设置（本地密钥）”或“已设置（环境变量 NAME）”）、`passwordEnv`/`accessTokenEnv`、namespace/group、tlsVerify、timeout；显示连接状态/警告；不显示任何凭证值；
- 银行 Profile 与密钥引用：Profile 列表/创建/编辑/删除、defaultCharset（说明响应 charset 回退规则）、回调模板（P1）；KeyRef 列表/新增（文件选择/粘贴 PEM/PKCS12 或 raw_base64/raw_hex/raw_utf8 文本、password 只写）、类型（PEM 私钥/公钥、PKCS12、对称密钥、原始密钥）/algorithmHint、fingerprint、测试签名/加解密按钮、删除（确认）；UI 明确展示纯 Rust 支持矩阵（02 §7.2：PEM 私钥仅未加密 PKCS#8/PKCS#1；PKCS12 仅支持 PBES2/AES 与 PBE-SHA1-3DES；RC2/RC4/JKS 与加密 PEM 提示不支持并引导转换），无任何 secret 回显；
- 导入导出：范围选择（全部/服务/Profile）、导出下载 YAML/JSON（secret 扫描 warning）、导入上传/粘贴 YAML/JSON → dry-run 报告（diff/错误/警告/待补凭证）→ 确认应用（prune 开关/二次确认）；HAR 导入（P1）上传/预览/选择；事件导出（P1）在监控页；
- 所有页面禁用裸 API 调用，只调 `web/src/api`。

### 6.6 前端 API 适配边界（ARC-04）

- `web/src/api/` 是唯一允许 `import ... from "@tauri-apps/api"` 的目录；建议拆为：
  ```
  web/src/api/
    index.ts          // 统一导出领域 API（保持现有函数名 + 新增）
    tauri.ts          // 唯一 Tauri invoke/Channel 适配器
    errors.ts         // ControlError 解析/ElMessage 策略
  ```
  组件与 Pinia stores 只 import `@/api`，不直接 import Tauri；`web/src/types/index.ts` 更新为 canonical 模型并保留旧字段可选类型兼容；`RequestEvent.requestHeaders/responseHeaders` 类型为有序 `HeaderEntry[]`（不是 `Record<string,string>`），`MockRule`/`Scenario`/`Variant` DTO 含 owning service `revision`，`MockResponseSpec` 字段可省略并按默认补齐。
- 新增领域 API 函数：启动状态（`getStartupStatus`）、服务（create/update/delete/start/stop/**restart**/get/view）、场景（list/create/rename/delete/activate/clone）、事件（query/**count**/get/clear/**export**/eventToRule/applyEventToVariant）、设置（get/update/importLegacyMcpPrefs）、Nacos（connections/test/status/retry）、Profile/KeyRef、导入导出（yaml/json）、fault、runtime status；所有写操作返回完整对象并携带 revision，依赖 `ChangeEvent` 本地刷新（与现有 RuleChange 一致）；mutation 带 `expectedRevision` 捕获 `REVISION_CONFLICT`。
- 未来 M2/M3：只需替换 `tauri.ts` 为 HTTP/SSE 客户端，实现同一 `Api` interface；页面/store 不感知 Tauri。审计命令：`grep -rn '@tauri-apps' web/src` 只应命中 `web/src/api/tauri.ts`。

### 6.7 接入文档与示例（IMP-05，P0 交付物）

- `docs/guides/third-party-base-url.md`：第三方接口通过 dev/test 配置覆盖 base URL（不改源码）的完整示例：Spring Boot `application-dev.yml` 中 Feign `url`/自定义 `Client`、`@LoadBalanced` RestTemplate 与 `WebClient` 的 base URL 覆盖、常见银行 SDK 可配置 endpoint 的写法与不可配置域名时的限制/代理方案；前端 Vite `server.proxy`/`VITE_API_BASE_URL` 示例。明确 M1 只覆盖 HTTP/HTTPS endpoint 可配的客户端，SDK 写死 HTTPS/mTLS/非 HTTP 通道不在 M1。
- `docs/guides/nacos-local.md`：个人/本地 Nacos 2.3.0 + Spring Boot 2.7/JDK8 接入步骤（namespace/group 隔离、`advertise_ip`、注册/发现分离、鉴权与 env 凭证、NAS 约束与备选拓扑），链接 04 全文。
- 同步更新 `README.md`、`CHANGELOG.md`、MCP `initialize.instructions`（引用这两份指南）；`scripts/check-docs.sh` 检查文件存在、关键示例标题与禁止的旧语义关键词。

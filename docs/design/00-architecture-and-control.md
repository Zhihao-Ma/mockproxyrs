# 00 增量架构与控制层设计

版本：v0.3（2026-12-21，评审轮次 2 修订）

基线：v0.4.0 main `40ed1f7`。输入：`docs/requirements/01-m1-desktop-backend-and-nacos.md` v0.6。本文只设计 M1；不引入 Server/HTTP Admin/SSE/流式协议。

## 1. 现状与改造目标

### 1.1 v0.4.0 现状（改造起点）

- `core::domain` 只有 `MockService`（id/name/listen_addr/target_url）、`MockRule`（含 `forward_and_record`、`mock_response/use_script`、响应集 `kind/content`）、`ResponseEvent`。
- `core::proxy::RuleStore` 是规则/响应集写入与运行服务同步的共享入口；但服务生命周期、事件查询、设置、Nacos、导入导出都散落在 Tauri command 或不存在。
- `core::proxy::ProxyServer` 自己完成 TCP bind + accept + 处理；`start_service` spawn 后立刻标记 running（未等待 bind 成功）；`handle_request` 把匹配器/规则分开锁、读全量请求体、上游失败统一 500、静态响应硬编码 200 JSON chunked、无事件持久化/脱敏。
- `core::mock::ScriptEngine` 是共享单 `Runtime`，`with_limited_context` 每次设置全局 interrupt handler（并发请求互相覆盖）；只有同步 JS，无原始字节/密码学 host API。
- `core::mcp` 有 13 个工具 + stdio 桥接，底层只依赖 `RuleStore`；MCP 启停经由 Tauri command，偏好由前端 localStorage + 侧边栏挂载 `init()` 触发；`instructions` 描述旧语义（forward_and_record、禁用规则参与匹配等）。
- `desktop` 的 `AppState` 持有 `repository/services/script_engine/event_channel/rule_change_channel/mcp_server`；所有业务操作在 `commands/mock.rs`、`commands/mcp.rs` 内实现。
- SQLite 已有迁移 001~008；`mock_response_variant` 已是独立表，`006` 丢弃过旧 JSON 变体数据（测试版），`007` 合并脚本/静态单内容槽。

### 1.2 目标与硬边界

- **一个内核**：`core` 内含 domain / repository / control / proxy / mock / mcp / event；桌面端、MCP、未来 Server 共用。
- **控制层唯一语义来源**：Tauri IPC 与 MCP 工具只做参数/错误/事件通道适配，不实现业务规则。
- **保持可服务端化**：控制层不依赖 Tauri；事件管道用 transport-neutral broadcast；前端 `@tauri-apps/api` 只出现在 `web/src/api/`；YAML/schema 可跨外壳复用。
- **不越界**：`server` 仍是空壳；不提供 HTTP 管理面/SSE/远程 MCP；不做流式/WS/gRPC/跨进程状态/回调持久化队列/入口 TLS。

## 2. 目标模块结构

```
core/src/
  domain/                 # 纯数据模型 + 校验辅助（不依赖数据库/运行时）
    service.rs            # MockService, UpstreamConfig, NacosRegisterConfig, RedactionConfig
    rule.rs               # MockRule, Method, RuleMode, RuleConditions, FaultConfig
    response.rs           # MockResponseSpec, ResponseKind, HeaderEntry, Charset, BodyEncoding
    scenario.rs           # Scenario
    event.rs              # RequestEvent, EventQuery/EventPage, CallbackEvent
    profile.rs            # BankProfile, KeyRefMeta, CallbackTemplate
    nacos.rs              # NacosConnection, NacosRegistrationState, NacosTarget
    settings.rs           # AppSettings schema/defaults
  repository/             # MockRepository/EventRepository/SettingsRepository/ProfileRepository
                          #   NacosRepository + SqliteRepository + migrations SQL
  control/                # 外壳无关控制层
    mod.rs                # ControlService facade + ControlError/ErrorCode
    rule_service.rs       # RuleStore 演进后的规则/场景/响应集写入 + per-service 写锁/revision/snapshot CAS
    runtime.rs            # ServiceRuntimeManager + ProxyRuntimeConfig/状态机 + restart
    events.rs             # EventService（capture 唯一脱敏/截断点、有界队列、持久化/广播/计数/导出/录制转规则）
    settings.rs           # SettingsService（含 MCP 偏好与迁移）
    transfer.rs           # TransferService（YAML export/import/HAR）
    profile.rs            # ProfileService + SecretStore + KeyRef runtime cache
    nacos/
      mod.rs              # NacosManager + reconcile 状态机 + 隔离护栏
      api.rs              # NacosNamingApi trait + V1HttpApi
      auth.rs             # login/token 刷新
      discovery.rs        # 上游发现/缓存/轮询/排除
      guard.rs            # namespace/group/environment 护栏
  proxy/
    mod.rs                # ProxyServer 重构为 bind + runtime
    snapshot.rs           # RuleSnapshot / CompiledRule
    matcher.rs            # MAT-01~07 纯函数匹配
    server.rs             # accept loop + request pipeline（调用 runtime components）
    upstream.rs           # URL join、TLS policy、超时、错误映射、Nacos 实例选择
    response.rs           # 响应构建、Header/framing/charset/HEAD
    fault.rs              # 故障注入执行
  mock/
    pool.rs               # ScriptRuntimePool（独立 Runtime/Context、并发隔离）
    context.rs            # RequestContext（含 raw bytes/headers/query/charset）
    executor.rs           # 脚本执行/响应归一（charset 统一解析）
    crypto.rs             # host crypto/charset API 与 KeyRef 解析桥（纯 Rust）
  mcp/                    # JSON-RPC/HTTP 传输 + McpTools（底层改调 ControlService）
  event/                  # EventBus/broadcast、RuleChangeEmitter 兼容层
```

桌面前端只保留：

```
desktop/src-tauri/src/
  state.rs                # AppState { startup: StartupState(Ready{control}|Failed(StartupError)), data_dir }
  setup.rs                # 启动顺序：DB迁移 → Settings → MCP 自动启动 → Event worker
  commands/               # 薄适配：参数转换/错误序列化/Channel 订阅；不直接写 repository
```

## 3. 控制层对象与服务职责

### 3.1 `ControlService`（facade）

```rust
pub struct ControlService {
    pub rules: Arc<RuleService>,          // 原 RuleStore 扩展
    pub runtime: Arc<ServiceRuntimeManager>,
    pub events: Arc<EventService>,
    pub settings: Arc<SettingsService>,
    pub transfer: Arc<TransferService>,
    pub profiles: Arc<ProfileService>,
    pub nacos: Arc<NacosManager>,
    pub mcp: Arc<McpManager>,              // McpManager 只持 Weak<ControlService>，避免引用环
}

impl ControlService {
    pub async fn create_service(&self, input: CreateServiceInput) -> Result<ServiceView>;
    pub async fn update_service(&self, id: &str, patch: UpdateServiceInput) -> Result<ServiceView>;
    pub async fn delete_service(&self, id: &str) -> Result<()>;
    pub async fn start_service(&self, id: &str) -> Result<ServiceView>;
    pub async fn stop_service(&self, id: &str) -> Result<ServiceView>;
    pub async fn restart_service(&self, id: &str) -> Result<ServiceView>; // 停止(注销+释放端口) → bind → 注册
    pub async fn list_services(&self) -> Result<Vec<ServiceView>>;
    pub async fn get_service(&self, id: &str) -> Result<ServiceView>;

    pub async fn list_rules(&self, service_id: &str) -> Result<Vec<MockRule>>;
    pub async fn create_rule(&self, input: CreateRuleInput) -> Result<MockRule>;
    pub async fn update_rule(&self, id: &str, patch: RulePatch) -> Result<MockRule>; // 可带 expected_revision
    pub async fn delete_rule(&self, id: &str, expected_revision: Option<u64>) -> Result<()>;
    pub async fn add_variant(&self, input: AddVariantInput) -> Result<MockRule>;
    pub async fn update_variant(&self, input: UpdateVariantInput) -> Result<MockRule>;
    pub async fn select_variant(&self, rule_id: &str, variant_id: Option<&str>) -> Result<MockRule>;
    pub async fn delete_variant(&self, rule_id: &str, variant_id: &str) -> Result<MockRule>;

    pub async fn list_scenarios(&self, service_id: &str) -> Result<Vec<Scenario>>;
    pub async fn create_scenario(&self, input: CreateScenarioInput) -> Result<Scenario>;
    pub async fn rename_scenario(&self, id: &str, name: &str) -> Result<Scenario>;
    pub async fn delete_scenario(&self, input: DeleteScenarioInput) -> Result<DeleteScenarioResult>;
    pub async fn activate_scenario(&self, service_id: &str, scenario_id: &str) -> Result<Scenario>;
    pub async fn clone_scenario(&self, input: CloneScenarioInput) -> Result<Scenario>; // P0：MCP-03 要求场景复制

    pub async fn query_events(&self, query: EventQuery) -> Result<EventPage>;
    pub async fn count_events(&self, filter: EventFilter) -> Result<u64>;
    pub async fn get_event(&self, id: &str) -> Result<RequestEvent>;
    pub async fn clear_events(&self, filter: EventFilter) -> Result<u64>;
    pub async fn export_events(&self, input: ExportEventsInput) -> Result<ExportEventsResult>; // P1；始终脱敏安全视图
    pub async fn event_to_rule(&self, input: EventToRuleInput) -> Result<RuleConversionPreview>;
    pub async fn apply_event_to_variant(&self, input: EventToVariantInput) -> Result<MockRule>;

    pub async fn export_config(&self, scope: ExportScope, format: ImportFormat) -> Result<ExportResult>; // YAML/JSON v1；含 secret 扫描/脱敏警告
    pub async fn import_config(&self, input: ImportConfigInput) -> Result<ImportReport>; // YAML/JSON 共用 schema，P0
    pub async fn import_har(&self, input: HarImportInput) -> Result<ImportPlan>; // P1

    pub async fn list_profiles(&self) -> Result<Vec<BankProfileView>>;
    pub async fn upsert_profile(&self, input: UpsertProfileInput) -> Result<BankProfileView>;
    pub async fn delete_profile(&self, id: &str) -> Result<()>;
    pub async fn upsert_key_ref(&self, input: UpsertKeyRefInput) -> Result<KeyRefView>; // 写入 secret 一次
    pub async fn delete_key_ref(&self, id: &str) -> Result<()>;
    pub async fn test_key_ref(&self, input: TestKeyRefInput) -> Result<KeyTestResult>;
    pub async fn trigger_callback(&self, input: TriggerCallbackInput) -> Result<CallbackResult>; // P1

    pub async fn test_nacos_connection(&self, id: &str) -> Result<NacosTestResult>;
    pub async fn get_nacos_status(&self) -> Result<NacosStatusView>;
    pub async fn retry_nacos_registration(&self, service_id: &str) -> Result<()>;

    pub async fn get_runtime_status(&self) -> Result<RuntimeStatusView>; // 健康/就绪/服务/MCP/事件队列
    pub async fn get_settings(&self) -> Result<AppSettingsView>;
    pub async fn update_settings(&self, patch: SettingsPatch) -> Result<AppSettingsView>;
}
```

约束：

- 所有写操作先做领域校验（错误码见 §6），再在 **per-service 写锁** 内读最新状态、校验可选 `expected_revision`（不匹配返回 `REVISION_CONFLICT`）、在一个 repository 写事务内保存并递增 `mock_service.revision`，然后构建 snapshot 并 CAS 交换到运行时（新 revision 必须大于当前 snapshot revision），最后广播 `RuleChangeEvent`/状态事件；MCP 与 UI 并发编辑不会用旧快照覆盖新状态（MCP-04）。
- 跨子系统失败不得留下半保存的业务数据（运行时/Nacos 异步状态以 `ServiceView` 暴露）。
- `McpTools`/`McpManager` 对 `ControlService` 只持 `Weak`，工具调用时 upgrade；不存在 `ControlService -> McpManager -> McpHttpServer -> McpTools -> ControlService` 强引用环（见 §5.2）。

### 3.2 `RuleService`（原 `RuleStore` 演进）

- 保留规则/响应变体/场景 CRUD，改为从 `ControlService` 取验证器、snapshot builder、runtime；不再直接暴露 `running_services` map 给 Tauri。
- **并发写模型（MCP-04）**：每个 service 一个 `tokio::sync::Mutex<()>` 写锁（与 lifecycle lock 分开但按固定顺序获取：service 写锁 → lifecycle lock 仅在需要时）；所有规则/场景/变体/服务配置写操作在同一写锁内完成“重读 → 校验 expected_revision → DB 事务 + revision+1 → snapshot 构建/交换 → 广播”。`MockService.revision` 是服务级乐观版本；`ServiceView`、规则列表、场景列表、响应变体列表与所有 mutation 返回携带所属服务的当前 revision（字段 `revision`）；MCP mutation 工具接受可选 `expected_revision`；UI 保存时带当前 revision；冲突返回 `REVISION_CONFLICT` 并附当前 revision 与对象，不静默覆盖。
- 每次写入成功后：
  1. 事务返回新 revision，并重载该服务全部规则/场景；
  2. `RuleSnapshot::build(active_scenario, rules, revision)`；
  3. 如果服务运行中，通过 `ServiceRuntimeManager::swap_snapshot(service_id, expected_revision, snapshot)` 原子替换；运行时只接受 `new.revision > current.revision` 的快照，旧 revision 直接拒绝并返回 `REVISION_CONFLICT`（防异步乱序旧快照覆盖）；
  4. 广播 `RuleChangeEvent::Updated/Deleted/ScenarioChanged/ServiceStateChanged`（保留旧事件变体兼容）。
- 旧 `RuleStore::new(repository, services, rule_changes)` 仅作为测试/过渡适配器保留一个 M1 周期，生产路径改为 `RuleService::new(repo, runtime, events)`；设计评审通过后可直接移除旧构造器（测试同步改造）。

### 3.3 `ServiceRuntimeManager` 服务生命周期

```rust
pub enum ServiceRuntimeState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Error { code: ErrorCode, message: String },
}

pub struct RunningService {
    pub service_id: String,
    pub bound_addr: SocketAddr,
    pub runtime: Arc<ProxyRuntime>,      // snapshot/config/event sink
    pub shutdown: watch::Sender<bool>,
    pub join: JoinHandle<()>,
    pub revision: u64,
}

pub struct ServiceRuntimeManager {
    repo: Arc<dyn MockRepository>,
    events: Arc<EventService>,
    nacos: Arc<NacosManager>,
    running: RwLock<HashMap<String, Arc<RunningService>>>,
    states: RwLock<HashMap<String, ServiceRuntimeState>>,
    lifecycle_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    broadcast: broadcast::Sender<RuntimeEvent>,
}
```

**启动序列（P0）**：

1. 获取 service lifecycle 锁；若已运行返回 `SERVICE_ALREADY_RUNNING`。
2. 读服务/规则/场景；验证 listen_addr、upstream、profile、Nacos 护栏（若注册启用：护栏校验、advertise_ip、服务名唯一、connection 存在、environment 非 prod/unknown）。
3. 状态置 `Starting`，构造 `ProxyRuntime`（含 RuleSnapshot、UpstreamClient、ScriptRuntimePool、EventSink、ProfileContext）。
4. `TcpListener::bind(listen_addr)` 成功后才继续；失败：状态 `Error{SERVICE_BIND_FAILED}`，不注册 Nacos，返回错误。
5. 取实际 `local_addr`（支持 `:0` 测试），spawn accept loop，状态置 `Running`，记录 RunningService。
6. 广播 `RuntimeEvent::ServiceStateChanged`；若注册启用，向 `NacosManager` 提交 desired registration（异步 reconcile，不阻塞 start 返回；状态在 ServiceView 中可见 Pending/Registering）。
7. 返回 `ServiceView`（含 boundAddr、state、nacosRegistrationState）。

**停止序列（P0）**：

1. 获取 lifecycle 锁；若未运行返回 `SERVICE_NOT_RUNNING`；状态置 `Stopping`。
2. 若存在 Nacos 注册（Registered/Pending/Retrying）：取消 reconcile/heartbeat，调用 `NacosManager::deregister(service_id, timeout 2s)`；注销失败记录 `lastNacosError` 但不阻塞本地停止（释放端口优先），状态事件带提示。
3. 发送 shutdown signal，等待 accept loop join（有界 2s；超时 abort 并记录）。
4. 从 running map 移除，状态置 `Stopped`，广播状态事件；返回 ServiceView。

**修改序列（P0）**：

- `update_service` 对运行中服务分三类：
  - **可热更新字段**：name、upstream、tlsVerify、timeouts、profileId、redaction、nacosRegister（目标变化）→ 写库后更新 `RunningService.runtime` 配置并触发 snapshot/上游 client 重建；Nacos 目标变化由 reconcile 执行“先注销旧实例，再注册新实例”。
  - **listen_addr 变化**：按“停止旧（含注销）→ 写库 → 启动新（bind/注册）”顺序执行；旧端口释放/旧实例注销先于新实例注册；新 bind 失败置 Error，不回滚 DB（用户可见并可修正）。
  - **非运行中**：仅写库；下次启动生效。
- `delete_service`：运行中先走停止序列，再删除数据库（级联规则/场景/变体）及该服务的 Nacos desired 状态；不允许运行中直接删除造成监听悬挂。

**重启序列（RUN-01，P0）**：`restart_service(id)` 在同一个 lifecycle 锁内执行；若服务处于 Stopped 则等价于 start，若处于 Running/Error 则先执行完整停止序列（含 Nacos 注销、取消心跳、释放端口、等待 accept loop 退出），再重新 `TcpListener::bind`，bind 成功后置 Running 并按配置注册 Nacos；任一步失败状态置 `Error` 并返回结构化错误（`SERVICE_BIND_FAILED`/`PORT_IN_USE` 等），不会保留“旧端口已关但状态仍 Running”的状态。停止阶段 Nacos 注销失败（2s 超时）记录 `lastNacosError`/warning，但继续释放端口并重启；新注册按同一 `(namespace,group,serviceName,ip,port)` 幂等覆盖旧临时实例，同时后台尽力重试旧目标注销（若目标未变化则无需清理）。Tauri command、MCP `restart_service`、UI 服务卡片“重启”按钮共用此方法；测试覆盖端口占用失败、注销失败仍重启、重启已停止服务、重启后 Nacos 状态恢复。

**启动时恢复（P0）**：应用启动时服务默认不自动 start（保持现有手动启动行为；需求未要求开机自动启动服务）。Nacos reconcile 只对运行中且注册启用的服务生效；应用退出时 `shutdown_all()` 并行执行停止序列（先注销，带总超时 5s），再关闭 MCP/事件 worker。

**启动失败与数据目录（RUN-02，P0）**：

- 数据目录解析优先级固定为：`--data-dir <path>` CLI 参数 > 环境变量 `MOCKPROXYRS_DATA_DIR` > 平台默认 `dirs::data_local_dir()/mockproxyrs`（release；debug 构建合并 v0.5 后为 `mockproxyrs-dev` 以隔离 dev/release；Windows `%LOCALAPPDATA%`，macOS `~/Library/Application Support`，Linux `~/.local/share`）。相对路径按进程当前工作目录解析并记录绝对路径；空字符串视为未设置。单实例判定先于数据目录创建、日志、SQLite 与任何端口绑定（合并 v0.5 single_instance）。
- 所有持久化/运行时文件统一位于该目录：`data.db`（及 `-wal`/`-shm`）、`logs/`、`secrets/`；导出文件默认写到用户选择路径（应用创建时权限 0600）。默认目录保持与 v0.4.0 相同，旧用户升级无需迁移；用户主动切换到自定义目录时不会自动搬移旧数据，需按文档在退出应用后迁移（建议 `VACUUM INTO` 生成一致性备份）。
- `SqliteRepository::new` 不再在启动路径 `.expect` panic：打开、迁移、`PRAGMA quick_check`/`foreign_key_check` 失败映射为 `StartupError { code: DATABASE_INIT_FAILED | DATABASE_CORRUPT | MIGRATION_FAILED, data_dir, db_path, message }`。Tauri 仍创建主窗口并管理 `AppState::Failed(StartupError)`；`get_startup_status` 返回错误，前端显示阻塞式错误页（路径、错误码、恢复建议：恢复备份/检查权限/重建空库），所有控制 command 返回 `STARTUP_FAILED`，MCP 不自动启动；不得自动删除/覆盖损坏库。
- 权限与备份基线：Unix 下 dataDir 0700，数据库/WAL/SHM、`secrets/*`、日志文件、应用创建的导出文件 0600；Windows 使用用户目录 ACL（尽力而为）。在线备份用 SQLite `VACUUM INTO '<backup>'`（或停机时先 `PRAGMA wal_checkpoint(TRUNCATE)` 再复制 `data.db`）；`secrets/` 需单独备份，且不与导出 YAML 混放。

### 3.4 `EventService`

- 自管有界队列（**条数 + 总字节预算**）、SQLite 批量持久化、保留策略、查询/计数/清空/导出、broadcast 总线、录制转规则（详见 03）。
- **唯一脱敏/截断点**：代理只构造 `EventDraft` 并**同步**调用 `EventService::capture(draft)`（内部 `try_push`，不 async、不 await 存储/推送）。`capture` 在入队前统一完成：charset/encoding 归类、按 `events.maxRedactionBytes` 安全上限应用 `Redactor`、按 `events.maxBodyBytes` 截断并标记、计算事件字节预算并入队；worker 只做批量持久化与 broadcast，不再执行 Redactor/截断（消除 02/03 旧时序矛盾）。
- **同步队列锁（评审轮次 2 第 6 项）**：队列由 `std::sync::Mutex<QueueState>`（或 `parking_lot::Mutex`）保护**短临界区**，使用 `tokio::sync::Notify::notify_one()` 同步唤醒 worker；`capture` 不持有锁跨 await、不使用 `tokio::sync::Mutex`、不 await 持久化/推送；worker 异步等待 Notify 后取出批次。临界区只做预算检查/丢最旧/入队/计数，红化与截断在锁外或入队前完成，不阻塞其他请求。
- 队列默认 `maxCount=4096`、`maxBytes=64 MiB`；入队时超限从队头丢弃最旧事件并累加 `dropped_events`，单事件超预算也计数丢弃；`event_stats()` 暴露 `queued/queued_bytes/dropped/persisted/store_errors`。慢存储/失败存储不回压代理；队列只携带截断后的内容（`rawMode=true` 时可能短暂携带已确认的原始预览，见 03 §1.4 安全边界）。
- `query_events/get_event/count_events/clear_events/export_events` 均走 `ControlService::events`；**MCP 调用返回安全投影**：无论 `rawMode` 是否开启，都不返回已存储的 raw 明文（headers 重新脱敏、raw 存储事件的 body 省略），M1 不提供 `allowRaw`。
- `ControlService::events` 暴露查询/计数/清空/导出/转换；Tauri Channel 与 MCP 只订阅/调用。

### 3.5 `SettingsService`

- 表 `app_setting(key, value_json, updated_at_ms)`；强类型 `AppSettings`，未知 key 保留。
- 默认值：`mcp.autoStart=true`、`mcp.port=27120`、`events.retentionDays=7`、`events.maxCount=10000`、`events.maxBodyBytes=1048576`、`events.maxRedactionBytes=8388608`、`events.queueMaxCount=4096`、`events.queueMaxBytes=67108864`、`request.maxBytes=10485760`、`response.maxBytes=52428800`、`script.timeoutMs=1000`、`script.poolSize=min(4, cpu)`、`script.queueTimeoutMs=1000`、`upstream.connectTimeoutMs=5000`、`upstream.readTimeoutMs=30000`、`redaction.rawMode=false`、`redaction.headers=[authorization, proxy-authorization, cookie, set-cookie, x-api-key, x-auth-token]`、`scenarioOverride={enabled:false, headerName:"X-Mock-Scenario"}`（P1，见 03 §2）。
- `dataDir` 是运行时/设置初始化输入而非数据库设置：`SettingsService` 同时暴露 `dataDir` 只读路径用于诊断/备份提示；数据目录优先级与损坏 DB 的启动失败状态见 §3.3。
- MCP 偏好迁移：见 05 §1；设置读写不自动启动服务、不包含秘密（Nacos 连接/KeyRef 是独立表 + SecretStore）。

### 3.6 `TransferService` / `ProfileService` / `NacosManager`

- `TransferService`：YAML/JSON v1 export/import plan/apply/HAR 转换，只通过 `MockRepository`/`ProfileService`/`NacosRepository` 接口；详见 03。
- `ProfileService`：BankProfile/KeyRef 元数据 + SecretStore + 运行时解析缓存；脚本通过 `KeyRef` 使用密钥；详见 02 §7。
- `NacosManager`：连接认证、注册/心跳/注销、动态 reconcile、上游发现缓存、隔离护栏；详见 04。

## 4. 事件/变更广播与前端适配

统一广播类型（core，transport-neutral）：

```rust
#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ChangeEvent {
    RuleUpdated { rule: MockRule },
    RuleDeleted { rule_id: String, service_id: String },
    ScenarioChanged { service_id: String, scenarios: Vec<Scenario> },
    ServiceStateChanged { service: ServiceView },
    EventCreated(RequestEvent),            // capture 后事件（redacted/raw 标记；本地 UI 订阅；MCP 安全投影见 03 §1.4）
    McpStateChanged { status: McpStatusView },
    NacosStateChanged { service_id: String, registration: NacosRegistrationState },
}
```

- Tauri 适配器实现 `ChangeEventSink`：订阅 broadcast，按 Channel 类型发给前端（现有 `RuleChangeEvent` 的 `updated/deleted/serviceRunning` 变体保留兼容；新前端逐步切到 `ChangeEvent`）。
- 所有控制层操作完成后发布 `ChangeEvent`；MCP 工具调用和桌面 UI 立即看到同一状态。
- 事件流（RequestEvent）走 `EventService` 的独立 broadcast，未来 M3 Server 只需换成 SSE 订阅器；不在 M1 暴露 HTTP 管理面。

## 5. Tauri 与 MCP 薄适配

### 5.1 Tauri command 映射

- `AppState` 精简为 `{ startup: StartupState, data_dir }`，其中 `StartupState` 为 `Ready { control: Arc<ControlService> }` 或 `Failed(StartupError)`；`commands/mock.rs` 拆为 `commands/service.rs`、`commands/rules.rs`、`commands/scenarios.rs`、`commands/events.rs`、`commands/profiles.rs`、`commands/transfer.rs`、`commands/settings.rs`（可保留旧 command 名称作为兼容包装）。
- 新增/更新 command：`get_startup_status`、`restart_service`、`count_events`、`export_events`（P1）；`start_service`/`stop_service`/`restart_service` 调用 `ControlService`，不再 spawn 后立即 map insert。
- 所有 command 返回 `Result<T, ControlError>`（Tauri 2 可序列化错误对象）；旧前端 `request()` 取 `error.message` 弹 toast；兼容旧 `MockServiceDetail`/`MockRule` 字段的 DTO 适配在 command 层。
- `create_channel` 保留命令行与 Channel 参数，改为订阅 `EventService` broadcast；`subscribe_rule_changes` 改为订阅 `ChangeEvent` 并映射旧事件类型；`destroy_channel` 注销订阅。
- `StartupState::Failed` 时前端在 `App.vue` 先调用 `get_startup_status` 渲染错误页，其他 command 统一返回 `STARTUP_FAILED`。

### 5.2 MCP 适配

- **所有权（打破引用环，评审轮次 2 第 5 项）**：`ControlService` 拥有 `Arc<McpManager>`；`McpManager` 只持 `Weak<ControlService>` 与 `tokio::sync::Mutex<Option<McpHttpServer>>`（`start` 构造后放入，`stop` 取走并 drop；需要共享只读状态时用 `Arc`，不把 server 外借）；`McpHttpServer` 拥有 `Arc<McpTools>`；`McpTools` 只持 `Weak<ControlService>`（调用时 `upgrade()`，失败返回 `STARTUP_FAILED`/`INTERNAL_ERROR` 的可读业务错误）。`Arc<ControlService>` 的构造顺序：先构造其他服务与 `McpManager`，再包装成 `Arc<ControlService>`，随后 `control.mcp.attach(Arc::downgrade(&control))` 并 `boot()`。不存在强引用环；测试对 `Weak` upgrade/drop 做断言。
- 工具层只解析参数、做 schema 级校验、调用 ControlService、转换 DTO/错误；不直接写 repository。
- 协议错误（JSON-RPC -32700/-32600/-32601/-32602）与业务 `isError:true` 区分保持现有约定；业务 `isError` 文本改为结构化 JSON 字符串 `{"code":"...","message":"...","details":...}`（旧客户端仍能作为文本读取）。
- 工具 schema/兼容/矩阵/安全投影见 05。

## 6. 错误模型

### 6.1 类型

```rust
#[derive(Debug, Clone, Serialize)]
pub struct ControlError {
    pub code: ErrorCode,          // 稳定字符串枚举（serde rename_all=SCREAMING_SNAKE_CASE）
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    pub retryable: bool,
}
```

- Tauri 返回 `ControlError`；MCP `isError` 返回其 JSON 字符串；代理 HTTP 错误体使用独立代理错误 schema（见 02 §3.4）。
- `MockproxyrsError` 保留用于内部 IO/DB/解析错误，并由 `From`/转换函数映射到 `ControlError`；不要让内部错误字符串直接暴露敏感路径/密钥。

### 6.2 稳定错误码（设计基线）

| 类别 | 错误码 | 触发/含义 |
|---|---|---|
| 通用 | `VALIDATION_FAILED` | 综合校验失败，details 给出字段错误 |
| 通用 | `NOT_FOUND` / `ALREADY_EXISTS` / `CONFLICT` / `REVISION_CONFLICT` | 资源不存在/重复/状态冲突；`REVISION_CONFLICT` 表示 `expected_revision` 与当前服务 revision 不一致（MCP-04） |
| 通用 | `DATABASE_ERROR` / `INTERNAL_ERROR` | 存储/未知内部错误 |
| 启动/数据目录 | `STARTUP_FAILED`、`DATABASE_INIT_FAILED`、`DATABASE_CORRUPT`、`MIGRATION_FAILED` | 数据目录不可用、损坏 DB、迁移失败；不 panic，进入可展示启动错误状态（RUN-02） |
| 服务 | `SERVICE_NOT_FOUND`、`SERVICE_ALREADY_RUNNING`、`SERVICE_NOT_RUNNING`、`SERVICE_BIND_FAILED`、`PORT_IN_USE`、`DUPLICATE_SERVICE_KEY`、`INVALID_ADDRESS`、`INVALID_UPSTREAM` | 服务 CRUD/生命周期/重启 |
| 规则 | `RULE_NOT_FOUND`、`RULE_GROUP_NOT_FOUND`、`INVALID_REGEX`、`INVALID_METHOD`、`INVALID_HEADER`、`INVALID_RESPONSE`、`RESPONSE_CONFLICT`、`INVALID_CONDITION`、`INVALID_FAULT`、`RULE_REQUIRES_MODE_CHOICE`、`LEGACY_FIELD_REMOVED` | 规则/响应/迁移；`INVALID_RESPONSE` 也用于 Content-Type charset 冲突/1xx 最终响应 |
| 规则分组 | `RULE_GROUP_NOT_FOUND`、`VALIDATION_FAILED`（跨服务分组等） | 规则分组 CRUD/归属/批量启停（合并 v0.5；原 `DUPLICATE_RULE` 已随非阻断冲突校验移除） |
| 变体/场景 | `VARIANT_NOT_FOUND`、`SCENARIO_NOT_FOUND`、`DEFAULT_SCENARIO_IMMUTABLE`、`SCENARIO_NOT_EMPTY`、`SCENARIO_ACTIVE_DELETE_REQUIRES_FALLBACK`、`SCENARIO_NAME_CONFLICT` | 响应集/场景 |
| 事件 | `EVENT_NOT_FOUND`、`EVENT_BODY_TRUNCATED`（details 可带 `omitted=true`）、`EVENT_QUERY_INVALID` | 事件查询/计数/导出/录制转规则 |
| 代理错误（02 §3.4） | `NO_ROUTE`、`UPSTREAM_UNREACHABLE`、`UPSTREAM_TIMEOUT`、`UPSTREAM_RESPONSE_TOO_LARGE`、`BODY_TOO_LARGE`、`INVALID_BASE64`、`FAULT_TIMEOUT`、`NACOS_NO_UPSTREAM_INSTANCE`、`NACOS_UPSTREAM_UNAVAILABLE` | HTTP 代理响应错误体（`code` 为 HTTP 状态码，`error` 为这些稳定码） |
| 导入导出 | `IMPORT_PARSE_ERROR`、`UNSUPPORTED_SCHEMA_VERSION`、`IMPORT_VALIDATION_FAILED`、`IMPORT_CONFLICT`、`SECRET_FIELD_FORBIDDEN`、`HAR_PARSE_ERROR` | YAML/JSON/HAR |
| 银行/密钥 | `PROFILE_NOT_FOUND`、`PROFILE_IN_USE`、`KEY_REF_NOT_FOUND`、`KEY_REF_IN_USE`、`KEY_REF_SECRET_REQUIRED`、`SECRET_NOT_FOUND`、`UNSUPPORTED_ALGORITHM`、`UNSUPPORTED_KEY_FORMAT`、`INVALID_PKCS12`、`CRYPTO_FAILED`、`CALLBACK_FAILED` | Profile/KeyRef/回调；`UNSUPPORTED_KEY_FORMAT` 表示纯 Rust 解析支持矩阵之外的算法/格式 |
| Nacos | `NACOS_CONNECTION_NOT_FOUND`、`NACOS_CONNECTION_IN_USE`、`NACOS_CREDENTIALS_MISSING`、`NACOS_AUTH_FAILED`、`NACOS_UNREACHABLE`、`NACOS_TIMEOUT`、`NACOS_REGISTER_FAILED`、`NACOS_DEREGISTER_FAILED`、`NACOS_SHARED_TARGET_CONFIRMATION_REQUIRED`、`NACOS_PRODUCTION_BLOCKED`、`NACOS_ENVIRONMENT_UNVERIFIED`、`NACOS_SERVICE_NAME_CONFLICT`、`NACOS_INVALID_ADVERTISE_IP`、`NACOS_NO_UPSTREAM_INSTANCE`、`NACOS_UPSTREAM_UNAVAILABLE`、`NACOS_STALE_CACHE`（warning/事件） | 04 节 |
| MCP/安全 | `MCP_ALREADY_RUNNING`、`MCP_NOT_RUNNING`、`MCP_PORT_IN_USE`、`FORBIDDEN_HOST`、`FORBIDDEN_ORIGIN` | 05 节 |
| 脚本 | `INVALID_SCRIPT`、`SCRIPT_TIMEOUT`、`SCRIPT_ERROR`、`SCRIPT_BUSY`、`BODY_TOO_LARGE`、`INVALID_ARGUMENT` | 02 节；`INVALID_ARGUMENT` 用于 crypto API 参数（IV 缺失/长度、未知编码等） |

## 7. ARC-01~06 对照

| ARC | 设计落地 | 验收方式 |
|---|---|---|
| ARC-01 | `ControlService` 集中控制；Tauri/MCP 薄适配；AppState 仅持 startup/data_dir | `core::control` 无 Tauri 依赖单测覆盖服务/规则/场景/事件/导入导出/Nacos 状态/MCP 状态（T-ARC-01） |
| ARC-02 | domain/repository/proxy/mock/control 不依赖 Tauri/前端类型；JSON 模型为唯一跨外壳格式 | 依赖检查（workspace `cargo tree`/grep）、core 无 tauri import（T-ARC-02） |
| ARC-03 | 控制操作返回结构化 `ControlError`/DTO；工具/UI 共用同一方法 | 控制层操作清单 + MCP 工具映射矩阵（05；T-ARC-03） |
| ARC-04 | `web/src/api/` 是唯一 import `@tauri-apps/api` 的位置；组件/store 只调 API 函数 | `grep -rn '@tauri-apps' web/src` 仅 api；前端 build（T-ARC-04） |
| ARC-05 | EventService broadcast、SettingsService DB、Nacos 模块独立、MCP 启动由后端设置驱动 | 无 Tauri 集成测试、MCP 冷启动测试、事件/设置存储替换点设计审查（T-ARC-05） |
| ARC-06 | 明确 M2/M3 扩展点，M1 仅保留 MCP 回环端口 | 设计评审确认；无 server/HTTP admin 代码（T-ARC-06） |

## 8. 实现顺序与兼容策略

1. S0 先落 domain/migrations/repository（迁移 009~011；含 NOT NULL/FK 重建、dataDir/启动失败状态、SQLite PRAGMA）并完成**纯 Rust PKCS12/PEM + rustls + CI 三平台构建 spike**；保持现有 Tauri command 编译通过（旧 DTO 映射）。
2. 引入 ControlService/RuleService/ServiceRuntimeManager/EventService/Settings，并逐个迁走 Tauri command；MCP 最后切到 ControlService；per-service 写锁/revision 与 restart_service 先于 MCP 工具上线。
3. 代理 runtime 重构与脚本池/响应模型并行推进（02）；**Response charset 统一解析**和事件 capture 单点脱敏/截断先于运行时接入；上游 TLS 切 rustls 并剔除 hop-by-hop 响应头。
4. 导入导出/场景/Nacos/Profile 依次接入，所有新接口统一错误码；Nacos 按 04 冻结的 grouped serviceName 契约实现。
5. MCP 工具（含 restart/count/clone 等）与安全投影；UI 适配。
6. 旧 `RuleStore` 测试适配后删除旧构造器；不保留第二条语义路径。

## 9. 风险与边界

- 不实现后台自动启动 MockService（保持手动 start；Nacos 注册随 service start）；不实现服务跨进程/守护。
- 不暴露控制层 HTTP API；MCP 的 HTTP 端口仅本机回环，属 M1 例外（MCP-01）。
- 任何“未来 server 需要的能力”不得在 M1 偷跑；本设计只保证接口/数据/广播可复用。
- 数据目录/数据库损坏时应用可展示错误页而非崩溃；M1 不提供自动修复/自动重建数据库。
- 所有密钥解析与上游 TLS 不依赖系统 OpenSSL：纯 Rust 包 + 三平台 CI（见 02 §4.3/§7.2、06 §1/§6）。

# 设计文档：桌面应用单实例、规则分组与规则冲突校验

| 项目 | 内容 |
| --- | --- |
| 文档状态 | 已评审通过并完成实现（后端二轮/前端三轮评审无 Blocker；对应需求 `docs/requirements/single-instance-and-rule-groups.md`，D1～D17 已确认） |
| 日期 | 2026-12-24 |
| 范围 | 单实例（M1）、规则分组（M2～M4）、冲突校验 MVP（M5）与匹配确定性前置改造 |

本文描述实现方案，供设计评审与后续开发使用。需求口径以需求文档为准；文中「当前」指 v0.4.0 代码基线。

## 1. 总体方案

- **单实例**：不引入新 crate，使用 `std::fs::File::try_lock`（OS 文件锁，进程崩溃自动释放）+ 本机回环 TCP 激活通道实现。单实例判定放在 `desktop/src-tauri/src/lib.rs::run()` 最开始，早于日志、SQLite、脚本引擎与任何端口绑定。
- **规则分组**：在 `core` 增加 `RuleGroup` 与 `MockRule.group_id`，分组归属独立写入（不通过整条规则保存覆盖）；增加分组 CRUD/移动/批量启停的仓库、`RuleStore`、IPC 与 MCP 工具；规则写入顺序键 `created_at` 纳入领域模型，供匹配器、冲突分析器与列表排序共用。
- **匹配优先级改造（D12）**：未启用规则不再参与匹配；重复精确规则、多条正则命中均按「创建时间较新者优先」确定性排序；匹配器与冲突分析器共用同一排序比较器；所有会改动规则集合/启用状态/URL/方法的写入后，重建 `RuleMatcher` 一次（消除当前增量索引维护问题）。
- **冲突校验 MVP**：`core` 新增 conflict 模块（纯函数分析器），经 `RuleStore` 暴露给 IPC 与 MCP；只分析已启用规则（C1/C2 必报，C4 低优先级可选信息，C5 不报，C6 不适用，C3 留待二期运行时多命中检测）。报告直接携带冲突规则明细与生效规则 id，前端提供总览条、行内标记与一键定位。

```mermaid
flowchart LR
    UI[Vue proxy 页面] -->|IPC invoke| CMD[desktop commands]
    MCP[MCP tools] --> STORE[RuleStore]
    CMD --> STORE
    STORE --> REPO[SqliteRepository]
    STORE --> PROXY[运行中 ProxyServer]
    STORE --> EVT[RuleChangeEvent 通道]
    STORE --> CONFLICT[conflict 分析器]
    PROXY --> MATCH[RuleMatcher 确定性匹配]
    CONFLICT --> MATCH
    UI <-->|事件 Channel 刷新| EVT
```

---

## 2. 单实例设计（M1）

### 2.1 方案选择

| 方案 | 评估 |
| --- | --- |
| 官方 `tauri-plugin-single-instance` | 需新增依赖并联网拉取；其初始化发生在 Tauri Builder 阶段，而当前日志/DB 初始化在 Builder 之前，需要整体调整启动顺序；本次不采用。 |
| 自定义 OS 文件锁 + 回环 TCP 激活（采用） | 只用标准库；互斥锁在 `run()` 最早期获取，满足 SI-04；文件锁由 OS 在进程退出/崩溃时自动释放（SI-07）；回环 TCP 用于向主实例发送激活请求，跨 Windows/macOS/Linux。 |

### 2.2 锁目录、数据目录与开发版隔离

- **单实例锁与激活地址文件不放在应用数据目录**（否则第二实例需要先 `create_dir_all(data_dir)`，违反 SI-04）：
  - 锁目录：`dirs::runtime_dir()`（Linux XDG_RUNTIME_DIR）或系统临时目录 `std::env::temp_dir()`（macOS/Windows 均为当前用户目录，已存在）；**不新建目录**。
  - 文件名包含用户作用域与应用 key：`mockproxyrs-<user>-<release|dev>.lock` / `.addr`（Linux 回退 `/tmp` 时包含 `USER` 等用户标识并设 0600 权限）；Unix 上 `apply` 文件权限 0600，目录不是新建的。
  - 锁文件只创建/打开（`create(true).read(true).write(true)`，**不 truncate**），运行期间不删除（Unix `flock` 删除文件会破坏互斥）；进程退出后由 OS 释放锁，残留文件下次会被复用/覆盖地址。
- 应用数据目录：release 为 `dirs::data_local_dir()/mockproxyrs`，debug 为 `dirs::data_local_dir()/mockproxyrs-dev`（`cfg!(debug_assertions)`）。**仅在主实例获取锁成功后才 `create_dir_all(data_dir)`**，然后才初始化日志/SQLite/脚本引擎/窗口。第二实例不得触达该目录。
- 激活地址文件 `*.addr`：内容为 `port` 与随机 token（两行文本），先写同目录临时文件再重命名替换（Unix 原子，Windows 目标存在时先删除再重命名并处理短暂失败重试），权限 0600。
- dev 默认 MCP 端口隔离：
  - `core` 的 `DEFAULT_MCP_PORT` 按 `cfg!(debug_assertions)` 取 `27121`（dev）/ `27120`（release）；`mcp-bridge` 直接使用该常量（debug 构建同步为 27121），README 说明 dev 端口差异；
  - 前端 `web/src/stores/mcp.ts` 使用 dev 独立 `PREFS_KEY`（如 `mockproxyrs:mcp:dev`）且 `DEFAULT_PORT = import.meta.env.DEV ? 27121 : 27120`，避免读到 dev 旧 localStorage 中保存的 27120；复制给客户端的配置使用 `store.prefs.port`。
- Tauri 窗口配置显式加 `"label": "main"`，聚焦时通过 `get_webview_window("main")` 获取。

### 2.3 启动 / 重复启动流程与状态机

```mermaid
sequenceDiagram
    participant A as 第一个实例
    participant FS as runtime_dir / *.lock + *.addr
    participant B as 第二个实例
    A->>FS: 1. open(*.lock) + try_lock() 成功（不创建 data_dir）
    A->>FS: 2. bind(127.0.0.1:0) 并原子写 *.addr（port + token, 0600）
    A->>A: 3. 启动 accept 线程（校验 token -> 更新统一 ActivationState -> 回复 OK）
    A->>A: 4. create_dir_all(data_dir) -> 日志/DB/脚本引擎/AppState/窗口
    B->>FS: 1. open(*.lock) + try_lock() 失败(WouldBlock)
    B->>FS: 2. 读取 *.addr（原子文件 + 重试）
    B->>A: 3. 发送 "ACTIVATE <token>\n"，等待 "OK\n" 应答
    A->>A: 4. 更新 ActivationState（窗口未就绪则 pending=true），再回复 OK
    B->>B: 5. 收到 OK -> return/exit(0)，未初始化日志/DB/data_dir/端口/前端
    A->>A: 5. show/unminimize/set_focus 主窗口（pending 时在 setup 注册 handle 后执行）
```

**第二实例激活失败时的状态机（防止 A 退出后无人运行）**：

1. 每次尝试都重新对同一锁文件 `try_lock()`；若成功（说明 A 已退出/崩溃且未释放到别处）→ 转为主实例继续启动，不再重试连接。
2. 若仍被占用（WouldBlock）→ 重新读取 `*.addr`，连接并在超时（如 1s）内发送 `ACTIVATE <token>`、读取 `OK`。
   - 连接成功但 token 不匹配、无应答、读到半截/非 `OK` → 视为本次失败；
   - 只有收到主实例回应 `OK` 才 `exit(0)`。
3. 总时限约 3 秒内循环 1→2；仍无法激活且无法获得锁 → 输出错误到 stderr 并以非 0 退出，**不能静默成功退出**（避免 A 在 B 判定后立即退出导致 0 实例）。

### 2.4 模块职责与接口（拟）

新增 `desktop/src-tauri/src/single_instance.rs`：

- `pub fn try_acquire_or_activate(runtime_dir: &Path) -> Result<PrimaryInstance, AcquireError>`（或返回 enum 让 `run()` 区分 `Primary` / `ActivatedElsewhere` / `Failed(err)`）：
  - 打开锁文件并 `File::try_lock()`；
  - 成功 → `TcpListener::bind("127.0.0.1:0")`、生成 UUID token、原子写 `*.addr`、启动 accept 线程；
  - `WouldBlock` → 按 2.3 状态机尝试激活/重抢锁，收到 OK 返回 `ActivatedElsewhere`（`run()` 直接 return/exit 0），抢到锁则成为主实例；
  - 其它锁错误（非 WouldBlock）→ 输出 stderr 并返回失败（不静默降级为第二实例，不写日志）。
- **统一激活状态**：单个 `Mutex<ActivationState { app: Option<AppHandle>, pending: bool, stopping: bool }>`，避免 `AtomicBool + Mutex` 的 lost-wakeup：
  - 关闭主窗口 `CloseRequested` / `RunEvent::ExitRequested` 时先置 `stopping=true`；accept 线程在锁内检查到 `stopping` 时拒绝新激活（不回 `OK`），避免主实例退出前回复 `OK` 导致 0 实例；
  - accept 线程收到合法 token → 锁 state：若 `app` 存在立即调用 `focus_main_window`（成功与否不阻塞应答），否则置 `pending=true` → 解锁后向连接写 `OK\n`；
  - Tauri `.setup` 注册 `app.handle().clone()` → 锁 state：写入 app，若 pending 为真清 pending 并聚焦主窗口；
  - 聚焦：`window.show()`、`window.unminimize()`、`window.set_focus()`；窗口尚未创建时只保留 pending。
- **accept 线程**：非阻塞或带读超时；单连接限制读取长度（如最多 256 字节，超长关闭）和超时；仅接受 `ACTIVATE <token>\n`；`PrimaryInstance` 持有 stop 标记、监听地址与线程句柄，Drop 时置 stop、自连/唤醒并 join，释放端口后再释放锁文件；guard 必须存活到进程结束（存入 `OnceLock`/`Box::leak`）。
- **第二实例连接失败**：按 2.3 重试；不得以任何形式打开 data_dir、初始化日志/DB/脚本引擎、绑定代理/MCP 端口或加载前端。
- **关闭主窗口 = 退出应用（SI-08）**：显式处理主窗口 `CloseRequested`（`api.prevent_close()` 后 `app.exit(0)` 或等价 `RunEvent::ExitRequested`），不依赖“最后一个窗口销毁”的默认行为，保证未来多窗口（SI-09）下关闭主窗口仍退出应用、释放代理/MCP 端口与锁。

**启动顺序调整**：`run()` 中计算 `runtime_dir` 与 `data_dir`（按 debug 后缀）→ `try_acquire_or_activate(&runtime_dir)`（不创建 data_dir）→ 若已由其它实例激活则 return → 主实例 `create_dir_all(data_dir)` → `init_log` → `SqliteRepository::new` → `ScriptEngine` → `AppState` → Builder `.setup(register_app)` + `on_window_event` 关闭退出处理。

### 2.5 测试与验收（M1）

- 单元测试 `single_instance.rs`（使用临时 runtime 目录）：
  - 同目录第二次获取返回已激活/失败，且首个 guard 收到激活回调（用 channel 断言），随后收到 `OK`；
  - token 错误、空内容、超长行、无应答/半截应答都不会触发激活且第二方不认为成功；
  - 激活失败且锁仍被持有时最终以错误结束（非静默成功）；
  - 锁被释放/主实例退出后，第二方重新抢锁成功成为主实例；
  - 旧/半截 `*.addr` 不会让第二方误连，重试后能读完整；
  - 并发多个第二实例同时尝试时最终只有一个主实例，其余收到 OK 退出；
  - drop guard 后 accept 线程停止并释放端口，锁可被重新获取；
  - **零副作用断言**：第二实例尝试后，目标 `data_dir` 仍不存在（未创建目录、日志、数据库、last_version）。
- 编译/手工验证项：
  - 连续启动两次只出现一个进程/窗口，第二次启动后第一个窗口恢复并置前；
  - 开启自动 MCP 后重复启动无端口冲突；
  - 强杀首个实例后可重新启动；主实例在第二实例激活前退出时第二实例能接管启动；
  - dev 与 release 各自数据目录/默认 MCP 端口互不干扰，两个 dev 构建只允许一个；dev 在已保存旧偏好场景仍使用 27121；
  - 各平台关闭主窗口后进程退出、端口/锁释放、再次启动正常（SI-08）。

---

## 3. 核心层设计（M2、M5 前置）

### 3.1 领域模型变更（`core/src/domain/mock_config.rs`）

新增 `RuleGroup` 与分组摘要：

```rust
pub struct RuleGroup {
    pub id: String,
    pub service_id: String,
    pub name: Option<String>, // trim 后空 -> None（展示「未命名分组」）
    pub created_at: i64,      // 毫秒时间戳（用于展示/排序展示）
}

pub struct RuleGroupSummary {
    // 用于 list/create/rename/事件与 IPC/MCP 返回；计数字段由 SQL 聚合派生
    pub id: String, pub service_id: String, pub name: Option<String>,
    pub created_at: i64, pub rule_count: i64, pub enabled_count: i64,
}
```

- `MockRule` 新增字段：
  - `pub group_id: Option<String>`（serde 默认 None）；
  - `pub created_at: i64`（serde 默认 0；用于排序与匹配优先级）。
- **创建顺序由数据库插入事务分配**（解决跨重启/时钟回拨）：每次插入新规则/分组时在写锁 + 事务内计算 `created_at = max(now_ms, COALESCE(MAX(created_at), 0) + 1)`（可对 `mock_rule` 与 `mock_rule_group` 各自 MAX；旧数据保留 004 回填的 rowid 值），更新已有规则/分组**不改变** `created_at`。`MockRule::new` / `RuleGroup::new` 将 `created_at=0`、`group_id=None`；仓库 insert 时分配并回读真实值（`RuleStore::save_rule` 等返回重载后的完整对象）。
- 排序比较器统一：列表 SQL 保持 `created_at DESC, rowid DESC`（需求 4.1.3 已确认；分组为 `created_at DESC, rowid DESC`）；匹配器/冲突分析器使用 `(created_at DESC, id DESC)` tie-break（新插入 created_at 已严格递增，tie 只可能出现在手工/旧数据；`id` 仅作稳定 tie-break，不代替创建顺序）。
- 迁移 009 补充 `UPDATE mock_rule SET created_at = rowid WHERE created_at IS NULL`；读取时 `COALESCE(created_at, rowid)` 兜底。
- `MockRuleDTO` 增加 `group_id: Option<String>`（仅 `add_rule` 创建时可用；更新规则字段仍不触碰分组归属）。
- `UpdateRuleParams` 保持不包含 `group_id`；分组移动走独立接口。
- 现有相等断言测试因 DB 分配 created_at 需调整：CRUD 测试改为比较关键字段/回读值，或构造后使用回读对象；存储层测试断言 created_at 在更新后不变。

### 3.2 数据库迁移 `009_add_rule_groups.sql`（本仓实现顺延为 `012_add_rule_groups.sql`，见文末附录）

```sql
CREATE TABLE mock_rule_group (
    id         TEXT PRIMARY KEY,
    service_id TEXT NOT NULL REFERENCES mock_service(id) ON DELETE CASCADE,
    name       TEXT,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_mock_rule_group_service
    ON mock_rule_group(service_id, created_at DESC);

ALTER TABLE mock_rule ADD COLUMN group_id TEXT REFERENCES mock_rule_group(id) ON DELETE SET NULL;

CREATE INDEX idx_mock_rule_group_id ON mock_rule(group_id, created_at DESC);

UPDATE mock_rule SET created_at = rowid WHERE created_at IS NULL;
```

- **外键约束实际默认开启**：当前 bundled SQLite 带 `SQLITE_DEFAULT_FOREIGN_KEYS=1`（现有 `test_delete_rule_cascades_variants` 验证了级联）；实现时在连接池初始化（`SqliteConnectionManager::with_init`）**显式执行 `PRAGMA foreign_keys = ON`** 并加断言测试，不再依赖编译默认值。
- 删除语义基于外键 + 单事务：
  - `delete_rule_group(delete_rules=false)`：事务内 `UPDATE mock_rule SET group_id = NULL WHERE group_id = ?` 后 `DELETE FROM mock_rule_group WHERE id = ?`（与 `ON DELETE SET NULL` 等价，显式保证不依赖开关顺序）；
  - `delete_rule_group(delete_rules=true)`：事务内先 `DELETE FROM mock_rule WHERE group_id = ?`（变体随 `ON DELETE CASCADE` 删除），再 `DELETE FROM mock_rule_group WHERE id = ?`；不能先删分组（SET NULL 会把规则移出）；
  - `delete_service`：改为仓库内**单事务**删除（按 变体/规则 → 分组 → 服务，或直接 `DELETE FROM mock_service` 依赖级联），命令层不再分三次调用仓库；断言无孤儿规则/分组/变体；
  - `delete_rules_by_service`（清空规则保留分组）：事务内删除该服务规则（变体级联），分组不动，返回被删 rule id 列表。
- `save_rule` 的 INSERT 增加 `group_id` 与 `created_at`（created_at 由 DB 按 3.1 分配；插入时 `group_id` 非空需校验分组存在且属于同一服务，否则返回业务错误），`ON CONFLICT(id) DO UPDATE` **不更新** `group_id` 与 `created_at`，保证更新规则字段/旧快照保存不覆盖分组归属或创建顺序。

### 3.3 仓库方法（`MockRepository` / `SqliteRepository`）

新增 / 修改：

```rust
// 分组
async fn list_rule_groups(&self, service_id: &str) -> Result<Vec<RuleGroupSummary>>; // GROUP BY 聚合 rule_count/enabled_count
async fn get_rule_group(&self, id: &str) -> Result<Option<RuleGroup>>;
async fn get_rule_group_summary(&self, id: &str) -> Result<Option<RuleGroupSummary>>;
async fn create_rule_group(&self, group: &RuleGroup) -> Result<RuleGroupSummary>; // 分配 created_at 并回读摘要
async fn rename_rule_group(&self, id: &str, name: Option<&str>) -> Result<RuleGroupSummary>; // 不存在的分组 NotFound
// 删除分组：同一事务返回 (service_id, 受影响规则 id)，避免命令/事件层二次读取与 TOCTOU
async fn delete_rule_group(&self, id: &str, delete_rules: bool) -> Result<(String, Vec<String>)>;

// 归属（只更新 group_id，不碰规则其它列；分组不存在/跨服务返回业务错误）
async fn set_rule_group(&self, rule_id: &str, group_id: Option<&str>) -> Result<()>;

// 批量启停（事务内先 SELECT ids 再 UPDATE）
async fn set_rules_enabled_by_group(&self, group_id: &str, enabled: bool) -> Result<Vec<String>>;
async fn set_rules_enabled_by_service(&self, service_id: &str, enabled: bool) -> Result<Vec<String>>;

// 清空规则保留分组（事务）
async fn delete_rules_by_service(&self, service_id: &str) -> Result<Vec<String>>;

// 轻量冲突快照：同一读事务中只取冲突分析所需元数据（id/name/urlPattern/method/isRegex/enabled/groupId/createdAt）+ 分组
async fn conflict_snapshot(&self, service_id: &str) -> Result<(Vec<RuleMeta>, Vec<RuleGroup>)>;
```

- 所有写入继续走现有 `write_lock` 串行；批量方法返回受影响 rule id 列表；单事务保证无部分成功。
- **删除服务**：仓库 `delete_service` 自己完成单事务删除（规则/变体/分组/服务），IPC 命令不再分次调用；`delete_rules_by_service`（清空）**不删除分组**（D7）。
- **错误语义**（IPC 与 MCP 一致）：服务不存在：`create_rule_group` / `set_service_rules_enabled` / `delete_rules_by_service` / `analyze_rule_conflicts` 返回 `NotFound`；分组不存在：`rename_rule_group` / `delete_rule_group` / `set_group_rules_enabled` 返回 `NotFound`（重复删除同样 NotFound，与 `delete_rule` 一致）；`set_rule_group`：规则不存在或组不存在 → `NotFound`，组属于其它服务 → 业务校验错误（新增/复用统一错误类型，不依赖外键错误文本）。
- 规则列表/单条查询 SELECT 增加 `group_id, created_at`，行映射同步；排序保持 `created_at DESC, rowid DESC`。
- `RuleMeta`（轻量结构）供冲突快照使用，不含 `mock_response`/响应变体，避免每次冲突刷新搬运大响应体；快照在同一读事务中读取规则与分组，保证一致性。

### 3.4 事件契约（`core/src/event/types.rs`）

扩展 `RuleChangeEvent`（serde tag `type` camelCase）：

| 事件 | 载荷 | 触发时机 |
| --- | --- | --- |
| `updated`（已有） | `{ rule: MockRule }`（含 groupId/createdAt） | 规则字段更新、单条移动分组（set_rule_group 后 publish） |
| `deleted`（已有） | `{ ruleId, serviceId }` | 删除单条规则 |
| `batchEnabled`（新增） | `{ serviceId, ruleIds, enabled }`（本仓实现额外带 `revision`） | 分组批量启停、标题全部启停（一条事件） |
| `rulesCleared`（新增） | `{ serviceId }`（本仓实现额外带 `revision`，仍不携带 `ruleIds`） | 清空规则（`delete_rules_by_service`；保留分组；一条轻量事件，不携带可能很大的 ruleIds） |
| `ruleGroupCreated`（新增） | `{ group: RuleGroupSummary }` | 新建分组（返回摘要含计数 0/0） |
| `ruleGroupUpdated`（新增） | `{ group: RuleGroupSummary }` | 重命名分组（返回摘要含当前计数） |
| `ruleGroupDeleted`（新增） | `{ groupId, serviceId, deleteRules, ruleIds }`（本仓实现额外带 `revision`） | 删除分组（两种语义）的唯一事件；前端据此移除分组并迁移或删除本地规则；`deleteRules=true` 时不再另发批量删除事件 |
| `serviceRunning`（已有） | `{ serviceId, running }` | 服务启停 |

- 批量事件不携带完整 `MockRule`（避免响应体/变体全文造成 N 倍负载），前端按 `ruleIds` 补丁更新。
- 批量操作只推送一条批量事件（D17），不在循环中逐条 `publish`。

### 3.5 `RuleStore` 方法（IPC 与 MCP 共用）

```rust
list_rule_groups(service_id) -> Vec<RuleGroupSummary>
create_rule_group(service_id, name: Option<String>) -> RuleGroupSummary   // 校验服务存在，emit ruleGroupCreated
rename_rule_group(id, name: Option<String>) -> RuleGroupSummary           // emit ruleGroupUpdated
delete_rule_group(id, delete_rules: bool) -> RuleGroupDeleteResult        // 事务 + 运行中服务同步（删除规则或清组）+ emit ruleGroupDeleted
set_rule_group(rule_id, group_id: Option<&str>) -> MockRule               // 独立更新 group_id；本仓 M1 快照不读取 groupId，不重建快照/不更新内存元数据（见文末附录）+ emit Updated
set_group_rules_enabled(group_id, enabled) -> Vec<String>                 // 单次事务 + 运行中服务批量更新/重建匹配器一次 + emit batchEnabled
set_service_rules_enabled(service_id, enabled) -> Vec<String>             // 同上，作用于服务全部规则
delete_rules_by_service(service_id) -> Vec<String>                        // 事务删除规则保留分组；运行中整表重建快照 + emit rulesCleared { serviceId, revision }（空清空不发事件）
analyze_rule_conflicts(service_id) -> ConflictReport                      // conflict_snapshot（规则元数据+分组） -> core 分析器
```

- `RuleGroupDeleteResult = { groupId, serviceId, deleteRules, ruleIds }`，命令返回值与 `ruleGroupDeleted` 事件载荷一致；前端用同一个幂等函数应用。
- `set_rule_group` 不走 `publish` 的匹配器重建路径：DB 只更新 group_id → `ProxyServer` 仅更新规则 map 中的规则元数据（不重建 matcher，匹配不受影响）→ emit `Updated`（携带完整最新规则，前端只合并元数据）。
- `delete_rules_by_service` 返回受影响 ruleIds（供测试/运行中同步），事件 `rulesCleared` 只带 `serviceId`（避免大载荷）。
- 删除分组保留规则时：运行中代理不需要重建匹配器（规则本身不变），发一条 `ruleGroupDeleted { deleteRules:false, ruleIds }`；前端据此移除分组并把本地规则 `groupId` 置 null。
- 删除分组并删除规则时：运行中代理批量移除规则并重建一次匹配器，只发一条 `ruleGroupDeleted { deleteRules:true, ruleIds }`（前端据此移除分组与规则；不再另发批量删除事件）。
- 清空规则走 `RuleStore::delete_rules_by_service`：清空运行中规则（保留分组），只发一条 `rulesCleared { serviceId }`；IPC 命令 `delete_rules_by_service` 改为调用该方法，前端收到事件或命令成功后清空本地该服务规则（幂等）。
- 分组/服务批量启停同步运行中代理后只重建一次匹配器（`ProxyServer` 新增 `set_rules_enabled_batch(&[String], bool)` 与 `remove_rules(&[String])`）。

### 3.6 匹配器与代理改造（D12）

`core/src/proxy/matcher.rs` 与 `server.rs`：

- `RuleMatcher::build(rules: &HashMap<String, MockRule>)`：
  - 只处理 `rule.enabled == true` 的规则（未启用规则完全不参与匹配）；
  - 精确规则：key `(url_pattern, method)`，若同 key 多条，按比较器 `(created_at DESC, id DESC)` 取「较新」一条放入 `exact_match_map`（替换非确定性覆盖）；
  - 正则规则：编译成功且启用的规则收集到 `Vec<CompiledRule>`，按 `(created_at DESC, id DESC)` 排序（替换 HashMap 随机遍历）；无效正则忽略；
  - `match_rule` 顺序保持：精确 path（具体方法先于 ALL）→ 精确完整 URL（具体方法先于 ALL）→ 正则列表按排序命中即停（方法匹配用 `Method::matches`）。
- `ProxyServer`：
  - 固定锁顺序：**先 `rules.write()`，再 `matcher.write()`**（与请求处理 `rules.read()` → `matcher.read()` 一致）；禁止反向加锁；
  - `add_rule` / `update_rule` / `delete_rule` 在持有 `rules.write()` 时从规则表重建 `RuleMatcher::build(&rules)`，再写锁替换 matcher；删除现有增量 index 维护代码，修复方法变更旧 key 残留、重复 key 删除误删问题；
  - 新增批量方法 `set_rules_enabled_batch(ids, enabled)`、`remove_rules(ids)`：同样在 `rules.write()` 临界区内修改 rules map 后重建并替换 matcher 一次；
  - 本仓 M1 合并实现：`RuleSnapshot` 不读取 groupId，分组元数据更新（`set_rule_group`、保留规则的删除分组）直接跳过快照重建；需要同步的只有 UI 事件。
  - `delete_all_rules` 清空 rules 与 matcher（锁顺序相同）；
  - 补并发测试：并发请求读取 + 批量启停/重建无死锁、结果一致。
- 现有 matcher/server 测试更新：`test_disabled_rule` 改为断言未启用规则不命中；新增确定性测试（精确重复较新胜、正则重复/重叠较新胜、精确优先、path 优先于 query、具体方法优先 ALL、未启用跳过）。
- README 的匹配语义说明、MCP instructions 与工具描述中「未启用规则仍参与匹配并遮住后面的规则」全部改为「未启用规则不参与匹配」；补充重复/正则重叠按创建时间较新者优先。

### 3.7 冲突分析器（`core/src/conflict.rs`）

公开类型（serde camelCase）：

```rust
pub enum ConflictSeverity { Error, Warning, Info }
pub enum ConflictType { ExactDuplicate, RegexDuplicate, ExactShadowsRegex }

pub struct ConflictRuleRef {
    pub rule_id: String, pub name: Option<String>,
    pub url_pattern: String, pub method: Method, pub is_regex: bool,
    pub group_id: Option<String>, pub group_name: Option<String>,
    pub label: String, // name 非空取 name，否则 url_pattern
}

pub struct RuleConflict {
    pub conflict_type: ConflictType,
    pub severity: ConflictSeverity,
    pub message: String,
    pub methods: Vec<Method>,        // 冲突会同时命中的具体请求方法集合
    pub rules: Vec<ConflictRuleRef>, // 参与冲突的全部规则明细
    pub win_rule_id: Option<String>, // 按确定性优先级实际生效的规则（在该 methods 下）
}

pub struct ConflictReport { pub service_id: String, pub conflicts: Vec<RuleConflict> }

pub fn analyze_rule_conflicts(service_id: &str, rules: &[RuleMeta], groups: &[RuleGroup]) -> ConflictReport
```

分析规则（只收集 `enabled == true` 的规则，与运行时一致；`RuleMeta` 来自 `conflict_snapshot` 同一读事务）：

- **C1 ExactDuplicate（Error）**：精确规则按 `(url_pattern, method)` 分组，组内 ≥2 条 → 每组一条冲突，`methods` 为冲突会同时命中的具体请求方法集合（`method=ALL` 展开为 GET/POST/PUT/DELETE，具体方法为 `[method]`）；`winRuleId` 为 `(created_at DESC, id DESC)` 最大者；rules 含全部参与规则明细（含分组名）。
- **C2 RegexDuplicate（Error）**：按正则 `url_pattern` 分组，对每个具体请求方法 M ∈ {GET, POST, PUT, DELETE} 求参与集合 = 同 pattern 且 `method==M || method==ALL` 的已启用正则规则；集合大小 ≥2 才生成冲突。不同 M 得到相同参与集合时合并为一条冲突（`methods` 记录这些 M），`winRuleId` 在该集合上按 `(created_at DESC, id DESC)` 取最大者（例：A=GET t3、B=ALL t2、C=ALL t4 → 一条冲突参与者 [A,B,C]，methods=[GET]，winner=C；POST/PUT/DELETE 集合 [B,C] 另成一条/按集合去重，winner=C）。不再按两两对生成错误赢家。
- **C4 ExactShadowsRegex（Info）**：先在已启用精确规则上构建与运行时相同的有效精确索引（`(urlPattern, method)` 取每个 key 的赢家），再对每个已启用正则规则 R、每个具体方法 M（R 匹配 M，即 method==M 或 ALL）与每个路径精确 pattern P（不含 `?`）：若存在有效精确规则 `E = exactMap[(P,M)] ?? exactMap[(P,ALL)]` 且 `R.regex.is_match(P)`，生成 Info 冲突（按 `(E.id, R.id)` 去重并合并 methods），`winRuleId=E.id`（精确优先）。**不把每条精确规则都标为赢家**；含 query 的精确规则确定性遮挡不在 Info 中报告（Q4 保持现状，仅在文档/instructions 说明）。
- **C5** 不生成；**C6/C3** 不生成（C6 因未启用规则被跳过而消失；C3 留待 M6 运行时多命中检测）。
- 编译失败的正则被忽略（可后续补充独立「无效规则」校验）。
- 单元测试覆盖：C1；C2 三条规则（GET t3 + ALL t2 + ALL t4）的参与集合与 winner；C2 同 pattern 同方法；C4 重复精确规则只用有效赢家；C5 不报；未启用规则排除；ALL/具体方法组合；规则明细/分组名完整；`methods` 字段正确。性能为 O(n log n) + O(方法数 × 规则数) + O(exact×regex)；只在保存/事件后防抖调用。

### 3.8 MCP 工具（`core/src/mcp/tools.rs` 与 instructions）

- 现有工具更新：`list_rules`/`get_rule` 返回 `groupId`/`createdAt`；`create_rule` 增加可选 `group_id`；`update_rule` 不触碰分组；`enabled` 描述与 instructions 中「未启用规则仍参与匹配/正则无序」的旧描述全部更新（含 protocol.rs 中对这些关键词的测试断言）。
- 新增工具（参数 snake_case，返回字段沿用 camelCase）：
  - `list_rule_groups(service_id)` → `RuleGroupSummary[]`（含 `ruleCount/enabledCount`，来自聚合 SQL）；只读列表与 `list_rules` 保持一致，服务不存在返回空数组；写操作与 `analyze_rule_conflicts` 对不存在的服务返回 `NotFound`；
  - `create_rule_group(service_id, name?)` → `RuleGroupSummary`；
  - `rename_rule_group(group_id, name)`（`name` 必填且允许 null/空串表示清除为未命名，避免缺参与清除歧义）→ `RuleGroupSummary`；
  - `delete_rule_group(group_id, delete_rules?=false)` → `RuleGroupDeleteResult`（`{ groupId, serviceId, deleteRules, ruleIds }`）；重复删除 NotFound；
  - `set_rule_group(rule_id, group_id)`（`group_id` 必填、允许 null 表示移出分组，缺参为协议错误）→ 更新后的规则；
  - `set_rule_group_enabled(group_id, enabled)` → `{ ok, groupId, serviceId, enabled, ruleIds }`；
  - `set_service_rules_enabled(service_id, enabled)` → `{ ok, serviceId, enabled, ruleIds }`；
  - `list_rule_conflicts(service_id)` → `ConflictReport`（服务不存在 NotFound）。
- 所有工具复用 `RuleStore` 同步/事件/校验路径；错误语义与仓库/3.3 一致；工具定义与 instructions 同步补充分组/冲突能力与新的匹配语义。

---

## 4. 桌面 IPC 命令（`desktop/src-tauri/src/commands/mock.rs`）

新增并注册到 `lib.rs`：

- `list_rule_groups(service_id) -> Vec<RuleGroupSummary>`
- `add_rule_group(service_id, name: Option<String>) -> RuleGroupSummary`
- `rename_rule_group(id, name: Option<String>) -> RuleGroupSummary`
- `delete_rule_group(id, delete_rules: bool) -> RuleGroupDeleteResult`
- `set_rule_group(rule_id, group_id: Option<String>) -> MockRule`
- `set_group_rules_enabled(group_id, enabled: bool) -> Vec<String>`
- `set_all_rules_enabled(service_id, enabled: bool) -> Vec<String>`
- `analyze_rule_conflicts(service_id) -> ConflictReport`

同时：`add_rule` 将 `params.group_id` 写入新规则；`delete_service` 调用仓库单事务删除（规则/变体/分组/服务，不重复分次调用）；`delete_rules_by_service` 通过 `RuleStore` 清空规则并保留分组（发 `rulesCleared`）；`list_rules` 返回新字段（自动随领域模型序列化）。

---

## 5. 前端设计（M3、M4、M5 UI）

涉及文件：`web/src/types/index.ts`、`web/src/api/index.ts`、`web/src/views/proxy/index.vue`、新增 `web/src/components/TriStateSwitch.vue`、`web/src/stores/mcp.ts`（dev 默认端口）。

### 5.1 类型与 API 封装

- `MockRule` 增加 `groupId: string | null`、`createdAt: number`；新增 `RuleGroupSummary { id, serviceId, name: string | null, createdAt: number, ruleCount: number, enabledCount: number }`（列表/创建/重命名/事件统一使用；前端分组计数以本地 rules 实时派生为主，摘要计数可作为初始值参考）。
- `RuleChangeEvent` 联合类型增加：`batchEnabled`、`rulesCleared`、`ruleGroupCreated`、`ruleGroupUpdated`、`ruleGroupDeleted`（与后端事件表一致；`deleteRuleGroup` 返回 `RuleGroupDeleteResult` 与事件同构）。
- 冲突类型：`ConflictSeverity`、`ConflictType`、`ConflictRuleRef`、`RuleConflict`、`ConflictReport`（与 3.7 字段一致）。
- API 封装新增：`listRuleGroups`、`addRuleGroup`、`renameRuleGroup`、`deleteRuleGroup`、`setRuleGroup`、`setGroupRulesEnabled`、`setAllRulesEnabled`、`analyzeRuleConflicts`；`CreateRuleParams` 增加 `groupId?`。

### 5.2 `proxy/index.vue` 状态模型

新增响应式状态：

| 状态 | 说明 |
| --- | --- |
| `groups: Ref<RuleGroupSummary[]>` | 由 `listRuleGroups` 加载，后端已按创建时间倒序；创建/重命名/删除事件同步（计数以本地 rules 派生为主） |
| `selectedGroupId: Ref<string \| null>` / `selectedRuleKey: Ref<string \| null>` | 唯一选中项（分组或规则，互斥）；规则用 `_key`（未保存草稿也有 key） |
| `sidebarGroupCollapsed: Record<string, boolean>` | 侧边栏分组折叠（默认展开，不持久化） |
| `mainGroupCollapsed: Record<string, boolean>` | 规则页分组区块折叠（key 为分组 id 或未分组哨兵 `__ungrouped__`，默认展开） |
| `filterMode: Ref<\"all\" \| \"current\">` | 规则页筛选，默认 `all` |
| `dragState` | `{ draggingRuleKey, dropTarget: { kind: \"group\", id } \| { kind: \"ungrouped\" } \| null }` |
| `conflictReport: Ref<ConflictReport \| null>`、`conflictDialogVisible` | 冲突报告与总览弹窗 |
| `renamingGroupId`、`groupRenameDraft` | 分组就地重命名（新建后自动进入 + 右键重命名） |
| `pendingBatchKeys: Set<string>` | 分组开关（`group:<id>`）与服务总开关（`service:<id>`）的批量操作中标记，防重复点击 |
| `deletingRuleIds: Set<string>` | 本地发起的单条删除中的规则 id 集合，用于区分外部删除事件，避免本地删除回显误报警告 |
| `loadGeneration: number` / `conflictRequestSeq: number` | 服务加载代次与冲突请求代次，丢弃过期异步结果 |
| `highlightedRuleKeys: Set<string>` | 「在全部规则中查看」等多目标高亮集合 |

**纯函数 / 合并辅助**（组件内实现，便于单测抽离）：

- `resolveGroupKey(groupId): string | null`：`groupId` 存在且能在 `groups` 中找到 → 原 id；否则视为未分组（返回 `null`）。`rulesByGroup`、`currentScope`、`visibleSections`、分组渲染**统一使用该函数**，未知 id 不再两处口径不一。
- `rulesByGroup`：按 `rules` 现有顺序（创建时间倒序）过滤；未保存草稿也可以有 `groupId`（D5 在选中真实分组时新建的草稿），但参与分组计数/批量开关/删除确认的只算**已保存规则（`rule.id` 非空）**；草稿仅用于展示。
- `sidebarRows`：依次为每个分组（分组行 + 未折叠时的组内规则行），最后追加未分组规则行；未分组规则始终在所有分组之后。
- `currentScope`：`selectedGroupId` 有效 → 该分组；否则 `selectedRuleKey` 对应规则的 `resolveGroupKey(rule.groupId)` → 对应分组或 `__ungrouped__`；无有效选中 → `null`。
- `visibleSections`：`filterMode === \"all\"` 时为全部分组 +（仅当存在未分组规则时）未分组区块（无规则且无分组时显示页面空态，不凭空显示未分组）；`filterMode === \"current\"` 时仅当前 scope 对应分组/未分组区块（可为空并显示空态）。
- `reconcileSelection()`：在删除规则/批量清空/删除分组/切换服务后统一调用；校验 `selectedGroupId` 与 `selectedRuleKey` 是否仍存在，清理失效选中；不依赖 `watch(currentScope)` 的瞬时 `null`（加载期间加 `loadGeneration`/`isLoading` 守卫，避免误回退）。仅当筛选为 `current` 且**确认**选中项被删除/清空时才切回 `all`。
- `mergeRuleMetadata(local, server)`：只合并 `groupId`（以及不可变 `createdAt`）并同步 `_snapshot` 对应字段；**不调用** `applyServerRule` 全量覆盖。`applyServerRule` 仅在本地不脏时使用。
- `applyBatchEnabled(serviceId, ruleIds, enabled)`：命令返回值与 `batchEnabled` 事件共用的幂等函数：按 id 更新本地规则的 `enabled` 与 `_snapshot.enabled`（不碰其它字段，不把规则标脏），草稿不在 ruleIds 中。
- `applyGroupDeleted(result)`：命令返回值与 `ruleGroupDeleted` 事件共用的幂等函数：移除分组并清理 `mainGroupCollapsed`/`sidebarGroupCollapsed` 对应 key；若 `deleteRules=true` 先移除 `ruleIds` 对应本地规则并清理它们的 `collapsed` 条目；**随后无条件把所有仍存在的本地规则（含未保存草稿）中 `groupId === 被删分组` 的条目归一为 `null`，并同步其 `_snapshot.groupId`（草稿 `_snapshot` 为 null 则无需同步）**；然后 `reconcileSelection()`。
- `selectAndLocateRule(ruleIdOrKey)`（程序定位入口）：按 `r.id === id || r._key === id` 查找 `RuleVM`，用 `_key` 设置 `selectedRuleKey`、清空 `selectedGroupId`；若 `filterMode===current` 由 scope 自动切视图；**无论当前分组是否折叠都展开侧边栏分组、规则页分组区块与规则卡片**；等待 `nextTick` 并确认 DOM 存在后滚动高亮；左侧选中项同时 `scrollIntoView({ block: \"nearest\" })`。目标不存在返回 `false` 由调用方提示/刷新。**冲突定位、网络跳转统一走此函数**，不得把服务器 ruleId 直接写入 `selectedRuleKey` 或调用仅按 id 查 DOM 的旧函数。
- `handleNavClick(rule)`（侧边栏点击入口，保留展开/收起语义但解决折叠分组死操作）：
  1. 点击前记录 `wasExpanded = !isCollapsed(rule)` 与 `wasVisibleBefore = wasExpanded && isRuleInViewport(rule)`（分组折叠时 DOM 不存在，自然为 false）；
  2. 设置 `selectedRuleKey=rule._key`、`selectedGroupId=null`；若 `filterMode===current` 由 scope 跟随选择；若规则所属 `mainGroupCollapsed[sectionKey]` 为 true 则先置 false；**只要选中项变化导致筛选作用域变化，或分组折叠状态发生变化（包括原本 mainGroupCollapsed 为 false 但因 filterMode 切换才进入 DOM 的情况），都 `await nextTick()`**，保证目标进入 DOM；
  3. 若 `wasExpanded && wasVisibleBefore` → 沿用「已展开且在视口内 → 收起」语义；否则：卡片已展开则保持展开仅滚动定位，卡片已收起则 `expandRule` 后再 `nextTick` 滚动高亮（复用 `scrollToAndHighlight`，返回是否找到 DOM 元素）。

### 5.3 规则列表（侧边栏）交互

- 标题行：`规则列表` 右侧增加 `+` 按钮（`addGroup`）：调用 `addRuleGroup(serviceId)` → 后端返回/事件到达后按 id **upsert** 到 `groups`（避免响应与事件乱序产生重复）并保持 `createdAt DESC, id DESC` 排序 → 选中该分组、展开侧边栏分组、进入就地重命名（输入框占位「未命名分组」，Enter/blur 提交，Esc 取消保留未命名）。本地 IPC 很快，采用「等待创建成功后再显示分组」；失败不留下幽灵分组并 toast。创建期间不会出现重命名请求发往临时 id 的问题；就地重命名期间收到 `ruleGroupUpdated` 只更新 `groups` 中名称，不覆盖正在编辑的 `groupRenameDraft`；提交失败则 toast 并恢复原名称。
- 分组行：折叠箭头 + 名称（`name ?? \"未命名分组\"`，接入截断测量与 tooltip）+ 已保存规则数量；点击切换 `sidebarGroupCollapsed` 并设为当前选中分组；右键菜单：`重命名`（进入就地重命名）、非空时 `删除分组（保留规则）` 与危险项 `删除分组并删除规则`（空分组只显示 `删除分组`）。分组行 `tabindex=0`，支持 `Shift+F10`/ContextMenu 键打开同一菜单。
- 删除确认：保留规则文案「组内 N 条已保存规则将移至未分组，不会被删除」（N 只统计持久化规则）；删除规则文案注明「将同时删除组内 N 条已保存规则，此操作不可撤销」；调用 API 后拿到 `RuleGroupDeleteResult`，调用 `applyGroupDeleted`（与事件幂等）；删除期间可禁用菜单重复触发。`deleteRules=false` 时选中该组规则的选中项保留并随归为未分组继续有效；`deleteRules=true` 时被删规则清空选中；若被删分组是当前选中则清空。
- 规则行：点击走统一 `handleNavClick`（见 5.2：折叠分组下也能先展开规则页分组再定位/展开；保留原展开/收起语义），同时设置 `selectedRuleKey`；`selected` 样式独立于展开态；右键菜单增加 `移动到分组` 子菜单（`未分组` + 全部分组，当前归属带勾选/标记），未保存草稿不显示移动项；规则行 `tabindex=0`，支持 `Shift+F10`/ContextMenu 键打开菜单（满足 RG-L-09 键盘可达性）。
- 右键菜单模型扩展：`MenuItem { label, danger?, disabled?, checked?, children?, run? }`；子菜单支持鼠标 hover/点击展开、键盘 ArrowRight/ArrowLeft 进出、ArrowUp/Down 移动、Enter/Space 执行、Escape 关闭并恢复焦点，带 `role=\"menu\"`/`role=\"menuitem\"`、`aria-haspopup`/`aria-expanded`；长分组列表设最大高度滚动，菜单靠近窗口边缘时翻转/限制位置；点击父项只展开子菜单不触发 `closeContextMenu`；点击外部/滚动关闭。
  - **打开与初始焦点**：鼠标右键以 `(clientX, clientY)` 为锚点并限制在视口内；键盘 `Shift+F10`/ContextMenu 以触发元素 `getBoundingClientRect()` 左下角为锚点（不是 0,0）；`nextTick` 后聚焦菜单容器/第一个可用菜单项（roving tabindex），方向键与 Enter/Escape 在菜单焦点下生效；子菜单打开后焦点进入首个子项，ArrowLeft 返回父项；Escape 关闭后焦点恢复到触发的规则/分组行。
- 拖拽（HTML5 DnD，中心化事件处理）：
  - 仅已保存规则可 `draggable`（未保存草稿不可拖）；`dragstart` 记录 `draggingRuleKey`，设置 `dataTransfer.effectAllowed = \"move\"` 并调用 `dataTransfer.setData(\"text/plain\", rule._key)`（兼容 WebKit/Firefox）；
  - **落点归属**：侧边栏模板把每个分组渲染为完整 section 容器（分组标题 + 展开时的规则行 + 空态/组内留白），`data-drop-group-id` 放在**整个分组 section 容器**上，覆盖分组标题、内容区、空态与底部空白；组内规则行不再重复声明；未分组规则直接在 `.rule-nav__body` 中；窗口级 `dragover`/`drop` 对 `event.target` 做 `Element`/`closest` 空值保护，优先找最近 `[data-drop-group-id]`，只有不在任何分组 section 内且位于 `.rule-nav__body` 内时视为「未分组」落点（未分组规则行本身也接受作为未分组落点，与空白区语义一致）；
  - **窗口级 dragover**：合法落点（侧边栏内分组 section 或空白）`preventDefault`、`dropEffect=\"move\"` 并高亮对应 section/底部区域；侧边栏之外或非法目标不阻止 drop、`dropEffect=\"none\"`，保证浏览器显示禁止/取消指针（覆盖 WKWebView/WebView2 差异）；
  - drop：与当前归属（按 `resolveGroupKey` 解析）相同不发请求；否则调用 `setRuleGroup(rule.id, targetGroupId | null)`，成功后用 `mergeRuleMetadata` 只更新 `groupId`/`_snapshot.groupId`（不得覆盖未保存编辑）、**设置 `selectedRuleKey=rule._key`/清空 `selectedGroupId`（RG-L-08：选中项保持/变为被拖规则）**、只展开侧边栏目标分组（不修改规则页 `mainGroupCollapsed`）；失败保持原归属；`dragend` 清理状态并设置短暂 `suppressClick`，在 `handleNavClick` 中忽略拖拽后的误点击；
  - 拖拽源变淡样式可在 `requestAnimationFrame`/下一帧添加以避免不影响拖拽快照。
- 侧边栏与规则页的分组折叠状态独立；每次加载服务时默认展开分组、规则卡片收起；`setupTruncationWatcher` 监听加入 `groups`、两套折叠记录、`renamingGroupId`、`renamingKey`、`filterMode` 与 script 范围变化，确保新增分组/折叠/筛选后 URL 与名称截断重新测量。

### 5.4 Mock 规则页交互

- 卡片头部操作区：在「全部展开/收起」图标按钮左侧加入筛选下拉（`el-dropdown` 或等价控件，选项：`展示全部` / `仅展示当前分组`，默认 `展示全部`）；无有效选中项时「仅展示当前分组」项禁用，并在下拉中显示一行不可点提示「请先在规则列表选择分组或规则」；切换筛选/选中/折叠不触发冲突 IPC。
- 草稿 `groupId` 写入第二道防线：`saveRule` 的 `addRule` 分支发送 `groupId: resolveGroupKey(rule.groupId)`（而非直接信任本地旧值），防止分组删除后仍有旧值；分组删除时已按 `applyGroupDeleted` 统一清理草稿的 `groupId`。
- 分组区块：
  - 分组标题行：折叠箭头 + 名称 + 已保存规则 `enabled/total` 计数（如 `2/5 启用`）+ 三态批量开关（`TriStateSwitch`，`aria-label` 如「分组 X 批量启用」）+ 冲突标记（若有，可聚焦、带 `aria-label`）；点击箭头/标题切换 `mainGroupCollapsed[key]`（不改变侧边栏选中）；开关/标记/重命名输入等交互区 `@click.stop`/`@keydown.stop`，避免触发折叠；
  - 未分组隐式区块：标题行不可重命名/删除、无分组批量开关，仅折叠箭头 + 名称「未分组」+ 计数；仅当存在未分组规则或当前 scope 为 `__ungrouped__` 时展示（后者为空态）；
  - 规则卡片沿用现有模板与所有事件，移到嵌套 sections 循环内，使用 `ruleIndex(rule)` 取在 `rules` 中的索引（保持 `saveRule/delete` 等现有逻辑）；
  - 空分组/空筛选结果显示空态（分组空态「该分组暂无规则」）；
  - `addNewRule`：仅在 `filterMode===\"current\"` 且 `selectedGroupId` 为有效分组时给草稿设置 `groupId`（D5），否则 `null`；补 `createdAt: Date.now()`；草稿不计入分组计数/三态/删除确认的 N。
- 三态组件 `TriStateSwitch.vue`：
  - 使用原生 `<button type=\"button\" role=\"switch\">`，props `checked`、`indeterminate`、`disabled?`、`ariaLabel`；`aria-checked` 为 `true/false/\"mixed\"`；禁用时 `disabled`；原生按钮自动处理 Enter/Space（不重复绑定 keydown）；emit `change(next: boolean)`；渲染开关轨道/滑块与部分启用短横样式，主题变量适配；
  - 聚合规则（分组：已保存规则；标题：全部本地规则含草稿）：`enabledCount === total && total > 0` → checked；`0 < enabledCount < total` → indeterminate；`enabledCount === 0` → unchecked；空分组/无规则 → 禁用 unchecked；
  - 点击行为：当前 checked → 发 `false`；否则 → 发 `true`；分组开关调用 `setGroupRulesEnabled(groupId, next)`，标题开关调用 `setAllRulesEnabled(serviceId, next)`；
  - **操作中保护**：按 `group:<id>` / `service:<id>` 维护 `pendingBatchKeys`，请求期间对应开关 `disabled` 且拒绝重复点击；不做乐观更新（开关保持操作前状态），成功后用 `applyBatchEnabled(ruleIds, next)` 更新（命令返回体和 `batchEnabled` 事件同一幂等函数，不重复刷新冲突，由防抖合并为一次）；失败时保持原状态、清除 pending、toast 错误（后端事务保证不变更，如有不确定可重新拉取该服务规则并仅合并 enabled）；
  - 标题开关包含草稿：除服务端批量命令外，本地草稿同步 `enabled`；若草稿已有 URL 则沿用现有 `saveRule` 创建路径保存（失败按现有规则保存错误处理），草稿最终状态以后端/本地为准清晰记录。
- 全部展开/收起：
  - `visibleRuleList = visibleSections.flatMap(s => s.rules)`；按钮在 `visibleRuleList.length === 0` 时禁用（含仅显示空分组时）；
  - `allExpanded` = 所有可见分组区块展开且所有可见规则卡片展开（无可见规则时为 false）；
  - `expandAll`：`visibleSections` 内分组置展开、其规则卡片置展开；`collapseAll`：当前可见分组与规则卡片均置收起；只作用于可见范围，不修改隐藏 scope 与侧边栏状态；
  - 手动折叠单个分组只改 `mainGroupCollapsed`，保留组内规则卡片状态。
- `handleClearRules`：确认文案补充「分组会保留」；调用 API 后按 `rulesCleared` 事件/成功结果统一清空本地该服务 rules 与规则折叠状态、保留 `groups`，调用 `reconcileSelection()`（若筛选 current 且 scope 失效则回退 all）。

### 5.5 事件处理与网络跳转

- `onRuleChange` 扩展（合并规则统一遵循 B1）：
  - `updated`：先按规则存在性处理（若 `id` 不在本地数组且非本端 pending 新建，追加并按 createdAt 排序；保持现有 pending 认领逻辑）。本地 `isDirty(local)` 为 false → `applyServerRule` 全量回填；为 true → 只调用 `mergeRuleMetadata(local, server)` 合并 `groupId`/`createdAt`，**不覆盖未保存的 URL/方法/响应等字段**；
  - `deleted`：**无论本地是否脏都移除该规则**（若脏且该 id 不在本地 `deletingRuleIds` 集合中才提示 `ElMessage.warning(\"该规则已在其它入口删除，未保存的修改已丢失\")`；本地点击删除时在调用 API 前把 id 加入 `deletingRuleIds`，API 完成/失败后移除，避免自己的删除回显触发误报），清理 collapse 状态并 `reconcileSelection()`；
  - `batchEnabled`：调用 `applyBatchEnabled(serviceId, ruleIds, enabled)`（只补丁 enabled 与快照 enabled），调度冲突刷新；
  - `rulesCleared`：清空本地该服务 rules、规则折叠状态与选中项，`reconcileSelection()`，调度冲突刷新；
  - `ruleGroupCreated/Updated`：按 id upsert 到 `groups` 并保持排序；重命名中的组不被事件覆盖草稿；
  - `ruleGroupDeleted`：调用 `applyGroupDeleted(payload)`（与命令返回同构、幂等）；`deleteRules=true` 移除规则（不因脏保留），`false` 将本地同组规则 groupId 置 null 并保留选中；`reconcileSelection()`，调度冲突刷新；
  - 影响规则集合/字段/启用/分组归属/分组名的变更后调用 `scheduleAnalyzeConflicts()`；仅切换筛选、选中、折叠不调用。
- 冲突刷新 `scheduleAnalyzeConflicts()`：`conflictRequestSeq++` 生成请求代次，约 200ms 防抖后调用 `analyzeRuleConflicts(form.id)`；响应仅在 `seq === conflictRequestSeq && report.serviceId === form.id` 时应用，切换服务清空 `conflictReport`/关闭/重置弹窗并递增代次；报告刷新时弹窗列表自动更新（合并后不再存在的目标无法定位时关闭弹窗并提示）。
- 网络跳转与路由监听（方案 A）：
  - 使用单一 `watch(() => [route.query.id, route.query.ruleId])` + `loadGeneration`：只改 `ruleId`（同服务）不重新拉取规则/分组，只调用 `selectAndLocateRule(ruleId)`；`id` 变化才 `loadService`（递增 `loadGeneration`，异步回来先校验代次，防止慢请求覆盖新服务）；`route.query` 加载前有草稿的服务切换沿用现有行为（直接替换本地规则，不新增切换确认）；
  - `loadService(id)` 并行/顺序加载 `groups` + `rules` 后：若 `ruleId` 存在，调用 `selectAndLocateRule(ruleId)`（保留当前 `filterMode`：若为 current 则由选中项切换显示目标分组/未分组；若为 all 则保持全部分组展示并展开定位）；目标找不到时 `ElMessage.warning(\"规则不存在或已删除\")`；
  - 普通服务切换（无 `ruleId`）重置 `filterMode=\"all\"`、清空选中与折叠状态；
  - 侧边栏点击：选中分组只改变 `selectedGroupId`（不改变规则页分组折叠状态，仅在 `filterMode===current` 时视图自然切换到该分组）；点击规则统一走 5.2 的 `handleNavClick` 逻辑：若规则页对应分组区块折叠（或筛选切换导致目标不在 DOM）先展开分组并等待渲染，再按「已展开且可见→收起，否则展开/保持展开并滚动高亮」处理；不再出现折叠分组下的死操作，也不因普通筛选切换静默改变折叠状态（只有用户点击规则/程序定位才确保目标分组展开）。
- 服务切换加载期间 `reconcileSelection` 不触发，`watch(currentScope)` 不再直接承担回退职责。

### 5.6 冲突提示 UI

- 位置与行为：
  - Mock 规则卡片内容上方（标题下）：当非 info 冲突（C1/C2）数量 > 0 时显示提示条「发现 N 处规则冲突」+「查看」按钮；点击打开冲突弹窗（`el-dialog`）；
  - 冲突弹窗：列出每条冲突的类型/级别、`message`、参与规则明细（使用报告中的 name/urlPattern/method/isRegex/groupName/label，不二次请求）、实际生效规则（`winRuleId`）标记、每条规则旁的「定位」按钮；C4 Info 单独分组展示（默认折叠/不打扰，不计入总览 N）；若有多条规则，提供「在全部规则中查看」：`filterMode=\"all\"`，记录 `highlightedRuleKeys` 为所有参与规则的 `_key`，展开各自侧边栏/规则页分组与规则卡片，`nextTick` 后滚动到第一条并给全部目标加短暂高亮 class（多个 `_key`，不依赖单个 `scrollToAndHighlight`）；
  - 一键定位：点击「定位」/规则名：关闭弹窗 → `selectAndLocateRule(ruleId)`（内部按 id 找 `_key`，处理筛选/分组折叠/规则卡片展开，等待 DOM 后滚动高亮），目标缺失时关闭/刷新弹窗并提示；
  - 行内标记：`conflictCountsByRuleId`（非 info）显示在规则卡片头部/收起行、侧边栏规则行（可聚焦按钮/图标带 `aria-label` 与文字说明严重级别，不只靠颜色）；分组标题显示涉及本组的冲突条数（同一条冲突内多条规则同组只计一次），tooltip/无障碍文本说明口径；
  - 报告与本地规则状态不同步（规则刚被删）时：提示并触发 `scheduleAnalyzeConflicts()`，不崩溃，弹窗刷新后自动移除失效项。
- 刷新触发：服务加载完成、规则保存/删除成功、启停、批量启停、分组移动、分组重命名/删除、清空规则、收到规则/分组事件；统一经 `scheduleAnalyzeConflicts` 防抖 + 请求代次，避免批量操作多次计算（D17）。
- **C4 Info 入口**：总览条只统计非 info 冲突；若主冲突为 0 但 Info 冲突 > 0，在 Mock 规则卡片标题附近提供低干扰的「冲突提示（N）」文字按钮打开同一冲突弹窗（Info 单独折叠分组），保证 C4 可选提示可被发现而不打扰主界面。

### 5.7 MCP 设置与单实例相关前端变更

- `web/src/stores/mcp.ts`：dev 使用独立 `PREFS_KEY`（`import.meta.env.DEV ? \"mockproxyrs:mcp:dev\" : \"mockproxyrs:mcp\"`）且 `DEFAULT_PORT = import.meta.env.DEV ? 27121 : 27120`；dev 不读取旧 key 中可能保存的 27120 端口（旧 key 忽略；如后续需要可只迁移 `autoStart` 布尔值，但本次不迁移端口）；`loadPrefs` 的默认值与 2.2/2.5/6.1 保持一致。复制给客户端的 HTTP/stdio 配置继续使用 `store.prefs.port`（dev 即 27121）。
- 单实例本身无前端改动；MCP 自动启动只由唯一主实例的前端触发。

---

## 6. 验证与实施顺序

### 6.1 验证计划

**开发前确认（设计评审二轮闭环）**：单实例锁目录/激活状态机、SQLite 外键与单事务删除、DB 分配 created_at、事件契约（`rulesCleared` + `ruleGroupDeleted`）、C2/C4 赢家算法、冲突轻量快照与请求序号、前端 dirty 合并与定位 helper 均已在上述设计中修订；实现按 6.2 顺序执行。

- **Rust**：`cargo fmt --check`、`cargo test --workspace`（至少 `-p mockproxyrs-core`；desktop crate 单实例单测可运行则运行）。
  - core 新测试：matcher 确定性/跳过未启用/优先级/并发请求+批量启停无死锁；conflict 分析 C1/C2（含三条规则参与集合与 winner）/C4（重复精确规则只用有效赢家）/C5/排除未启用/winRuleId/明细与 methods；repository 显式 `PRAGMA foreign_keys=ON` 断言、migration 009 从 v8 结构升级、分组 CRUD/两种删除/清空保留分组/批量启停、delete_service 单事务无孤儿、created_at 跨重启/时钟回拨/更新不变/排序；RuleStore 事件与运行中代理同步（批量只一条事件、一次重建；清空规则发 `rulesCleared` 且保留分组）；MCP 新旧工具、错误语义与 instructions（更新旧匹配语义断言）。
  - desktop 单实例测试：锁互斥、token 校验与 `OK` 握手、激活失败重抢锁、旧/半截 addr、并发第二实例、guard Drop 停止线程释放端口、第二实例零副作用断言。
- **前端**：`npm --prefix web install`（若依赖未缓存需联网）→ `npm --prefix web run build`（含 `vue-tsc --noEmit`）。类型检查必须通过；重点检查 `proxy/index.vue` 拆分 sections 后的模板类型与事件字段。
- **手工验证清单**（交付用户前尽量自测）：
  - 单实例：重复启动、最小化聚焦、MCP 自动启动无冲突、强杀后重启、主实例退出时第二实例接管、dev/release 并存（包括 dev 旧偏好仍用 27121）、两个 dev 仅一个、关闭主窗口退出（SI-08）及端口/锁释放；
  - 分组：新建/右键重命名、两个删除选项（保留/删除规则，确认无孤儿/变体）、拖拽进组/出组/列表空白=未分组/列表外禁止指针、右键移动到分组（含键盘 Shift+F10）、未保存编辑时拖拽不丢字段、展开收起、筛选与选中联动、三层展开收起、三态批量开关与标题全启用（含快速连点/失败/草稿）、分组创建/重命名事件乱序、空分组/未分组展示、清空规则保留分组、服务切换与带 ruleId 跳转；
  - 冲突：重复精确/正则同模式提示、多规则集合 winner 正确、未启用规则不提示、定位跳转（含本会话新建规则、分组折叠/筛选/跨分组）、冲突刷新请求序号与弹窗刷新、批量操作后刷新一次、MCP 工具与界面一致；
  - 回归：响应集、规则命名、网络跳转、MCP 全部工具、服务启停、升级提示、服务切换加载竞态（快速连续切换）。

### 6.2 实施顺序

1. M1 单实例模块 + 启动顺序 + dev 隔离 + 单元测试。
2. core 领域/迁移 009/仓库/RuleStore 事件与批量同步；matcher 确定性改造（D12）与匹配器/冲突分析器测试。
3. 冲突分析器 + RuleStore analyze + IPC/MCP 工具与 instructions 更新。
4. desktop IPC 命令注册（含单条/批量/分组/冲突）。
5. 前端类型/API → 侧边栏分组/拖拽/右键/选择 → 规则页分组/筛选/展开收起/三态开关/批量命令 → 网络跳转 → 冲突 UI。
6. 前端类型检查与构建、workspace 测试、手工/静态验证；修复后的回归验证。

### 6.3 风险与注意

- `MockRule` 新增 `created_at`/`group_id` 后，现有相等断言、JSON 测试需同步更新；所有构造统一走 `MockRule::new` 以保证创建时间单调。
- 单实例回环激活端口为动态端口，读取 `instance.addr` 需重试；文件锁 `try_lock` API 在 macOS/Linux/Windows 行为需在 CI/本机各测一次；Windows 上删除/重命名已存在文件注意失败重试。
- 前端 `proxy/index.vue` 改动大，分步实施并保持现有规则编辑/响应集逻辑不变；分组筛选和展开状态只放组件内（不持久化）。
- 冲突分析报告包含敏感 Mock 数据吗？只含规则元信息（名称/URL/方法/分组/规则 id），不含响应内容；使用轻量 `RuleMeta` 快照查询。
- 不新增 crates；`std::fs::File::try_lock` 需要 Rust 1.89+，当前工具链 1.100+ 可用；建议在 workspace `Cargo.toml` 增加 `rust-version`（或确认最低工具链）并记录在 README。
- SQLite 外键：实现时显式 `PRAGMA foreign_keys = ON`，所有删除/清空/分组删除测试验证无孤儿且事件数量正确；不要依赖 bundled SQLite 默认值。
- 若实现中发现 `std::fs::File::try_lock` 在目标平台/工具链限制不符，再评估引入 `tauri-plugin-single-instance` 并回去评审。

---

## 附：合并到本仓 M1 基线时的实现差异（2026-12-25）

> 本设计基于 v0.4.0 无场景/无 priority 的代码基线；合并进本仓 M1（`ControlService`/`RuleSnapshot`/`priority`/场景/结构化响应）时做了如下对齐，实现与验证以本节与 `docs/verification/merge-v0.5.md` 为准：

1. **迁移编号与列名**：规则分组迁移顺延为 `012_add_rule_groups.sql`（本仓已有 009–011）；分组表时间列沿用 `created_at_ms`，领域字段仍序列化为 `createdAt`；存量规则未分组。
2. **匹配与冲突全序**：`priority` 降序 → 6 档匹配档位 → `created_at` 降序（较新者优先）→ `id` 降序；`proxy::matcher::MatchRankKey` 为唯一实现，冲突分析器直接复用（C2 的 GET/ALL 等档位差、C4 的 priority 覆盖均按该全序判定）。
3. **冲突边界（M1 语义）**：仅在同一 `scenario_id` 且条件指纹相同的已启用规则之间判定冲突（跨场景/条件不同不竞争、不误报）；`RuleConflict` 额外带 `scenarioId` 与 `conditional`（带条件规则提示“满足条件时”）；`methods` 覆盖 7 个具体方法（GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS）；重复匹配条件不再拒绝保存（M1 原 `DUPLICATE_RULE` 移除），改由冲突提示非阻断呈现。
4. **写入/事件**：规则插入由 SQLite 事务单调分配 `created_at`（忽略调用方时钟，更新不改）；`save_rule` 插入时校验分组存在且同服务；`set_rule_group` 与“删除分组（保留规则）”不重建运行中快照；分组 CRUD/批量/清空映射到 `ControlService`，批量与清空为单事务 + 单次快照刷新 + 一条事件（`batchEnabled`/`rulesCleared` 等事件额外携带 `revision`；`rulesCleared` 不携带 `ruleIds`）。
5. **单实例作用域**：锁/激活文件按「用户 + 规范化的数据目录哈希」命名（不再只用 dev/release 标识）：dev/release 默认目录不同可并存，同一数据目录（含 dev/release 指向同一 `--data-dir`）互斥，`--data-dir`/`MOCKPROXYRS_DATA_DIR` 恢复路径可用。
6. **dev 端口迁移（M1 DB 偏好）**：本仓 MCP 偏好存于 DB；debug 构建启动时若存量 `mcp.port == 27120`（旧默认）自动迁移为 27121；前端 dev 使用独立 localStorage key 仅用于旧偏好迁移。
7. **范围**：分组导入导出、嵌套分组、运行时多命中检测（C3）仍为需求明确的非目标；版本号/release bump（0.5.0-beta.1）与 `bump-version.sh` 属发布流程，未随功能合并。

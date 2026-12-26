# 01 领域模型、存储迁移与确定性匹配

版本：v0.3（2026-12-21，评审轮次 2 修订）

本文定义 M1 的持久化模型、迁移 SQL、Repository 接口、RSP-08 单一响应模型和 MAT-01~07 匹配算法。所有 JSON 字段 camelCase；SQLite 布尔用 `0/1`。

## 1. 设计原则

1. **旧库只向前迁移**：保留 v0.4.0 可读数据；`forward_and_record` 不静默沿用，旧规则禁用 + 标记需选择模式。
2. **单一响应模型**：`MockResponseSpec` 是唯一持久化/执行/导出模型；旧 `mock_response/use_script/kind/content` 只在输入适配与迁移阶段读取。
3. **业务键与内部 ID 分离**：`MockService.key` 是可读稳定键（YAML/控制层/导出引用），`id` 保留内部主键/UUID 兼容。
4. **规则冲突可预测**：匹配完全由优先级 + 档位 + `created_at`（降序，较新者优先）+ id（降序）决定，禁用规则不参与；合并 v0.5 后重复条件允许保存，由冲突分析（同场景 + 同条件指纹内）非阻断提示。
5. **可服务端化**：所有 schema/JSON 模型不依赖桌面内存结构，导出/导入可跨外壳。

## 2. 领域模型（Rust 结构基线）

### 2.1 Service / Upstream / Nacos / Redaction

```rust
pub struct MockService {
    pub id: String,                         // 内部 UUID（兼容旧 id）
    pub key: String,                        // 稳定业务键，唯一；旧数据迁移=id，允许改名
    pub name: String,
    pub listen_addr: String,
    pub profile_id: Option<String>,         // 可选银行 Profile
    pub upstream: UpstreamConfig,
    pub tls_verify: bool,                   // 默认 true
    pub connect_timeout_ms: u64,            // 默认 5000
    pub read_timeout_ms: u64,               // 默认 30000
    pub nacos_register: Option<NacosRegisterConfig>,
    pub redaction: Option<RedactionConfig>, // 按服务追加全局脱敏规则（不能削弱内置默认头脱敏）
    pub revision: u64,                      // 服务级写版本：任何规则/场景/变体/配置变更+1；用于 MCP-04 CAS
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    // 兼容视图（不持久化为新模型）：target_url 由 upstream fixed 映射；见 §5
}

#[serde(tag = "type", rename_all = "snake_case")]
pub enum UpstreamConfig {
    None,
    Fixed { url: String },
    Nacos {
        connection_id: String,
        service_name: String,
        namespace: Option<String>,          // 覆盖 connection 默认
        group: Option<String>,
        healthy_only: bool,                 // 默认 true
        cache_ttl_ms: u64,                  // 默认 5000
    },
}

pub struct NacosRegisterConfig {
    pub enabled: bool,                      // 默认 false
    pub connection_id: String,
    pub service_name: String,               // 默认可用 service.key 填充
    pub namespace: Option<String>,
    pub group: Option<String>,
    pub advertise_ip: String,               // 不允许 0.0.0.0 / 空；默认 127.0.0.1（界面提示同机/跨机区别）
    pub metadata: BTreeMap<String, String>, // 强制包含 mockproxy=true；用户不可覆盖为 false
    pub allow_shared_target: bool,          // 默认 false；共享默认 namespace/group 必须显式 true
}

pub struct RedactionConfig {
    pub headers: Option<Vec<String>>,       // None/Some([])=不追加；Some(list)=在全局默认敏感头之外追加（不能移除内置默认头）
    pub body_json_paths: Vec<String>,       // 如 ["$.data.cardNo", "$.user.phone"]
    pub body_regexes: Vec<String>,
    pub raw_mode: Option<bool>,             // None=继承全局；true 仍需全局 raw 确认；false=该服务关闭 raw（不能绕过全局确认）
}
```

`MockServiceDetail` 作为旧 Tauri DTO 保留：`targetUrl` = fixed.url（无则空串），`running` = runtime running，新增 `serviceKey/state/nacosRegistration/upstream` 等字段。

**revision DTO 规则（评审轮次 2 第 7 项）**：

- 权威版本是服务级 `MockService.revision`（009 表 `revision INTEGER NOT NULL DEFAULT 0`）；任何服务配置、规则、场景、响应变体的写事务在同一事务内将所属服务的 revision +1。
- `MockRule`/`Scenario`/`MockResponseVariant` 持久化表**不保存独立 revision 列**；所有 API/MCP 返回 DTO（`ServiceView`、`RuleView`、`ScenarioView`、`VariantView`）均带 `revision: u64`，值等于 owning service 当前 revision（同一响应内各 DTO 的 revision 一致）。
- 所有 mutation 输入（`create/update/delete/set_enabled/set_mode/set_fault/activate/rename/clone/...`）支持可选 `expected_revision: u64?`；与服务当前 revision 不一致时返回 `REVISION_CONFLICT`，`details` 含 `currentRevision` 与当前资源快照（或至少当前 revision + 读取该资源所需 id），不静默覆盖旧状态。
- 规则/场景/变体写操作的 per-service 写锁、事务 revision 递增、snapshot CAS（只接受更高 revision）见 00 §3.2；响应 DTO 在事务提交后以新 revision 构造。

### 2.2 Rule / Scenario / Conditions / Fault

```rust
pub enum Method { All, Get, Post, Put, Delete, Patch, Head, Options }
// serde UPPERCASE；解析大小写不敏感；新写入非法值拒绝

pub enum RuleMode { Mock, Forward, Record, MockAndRecord } // serde snake_case（mock/forward/record/mock_and_record）；移除 forward_and_record 字段

pub struct MockRule {
    pub id: String,
    pub service_id: String,
    pub scenario_id: String,               // 必填且属于同服务；DB NOT NULL + FK
    pub name: Option<String>,
    pub url_pattern: String,
    pub is_regex: bool,
    pub method: Method,
    pub priority: i32,                     // 默认 0，数值越大越优先
    pub enabled: bool,
    pub mode: RuleMode,
    pub delay_ms: Option<u64>,
    pub conditions: RuleConditions,        // 默认空（MAT-06 P1）
    pub fault: Option<FaultConfig>,
    pub response: MockResponseSpec,        // 默认响应（统一模型）
    pub response_variants: Vec<MockResponseVariant>,
    pub selected_variant_id: Option<String>,
    pub source: RuleSource,                // manual|recorded|har|openapi
    pub requires_mode_choice: bool,        // 旧 forward_and_record 迁移标记
    pub created_at_ms: i64,                // 统一 Unix epoch 毫秒；旧创建时间在迁移时按 §3 规则换算
    pub updated_at_ms: i64,
}

pub struct MockResponseVariant {
    pub id: String,
    pub rule_id: String,
    pub name: String,
    pub response: MockResponseSpec,        // 取代 kind+content
    pub position: i64,                     // 响应集展示/回退顺序
}

pub struct RuleConditions {
    pub headers: Vec<FieldCondition>,      // ALL 关系；空=不限制
    pub query: Vec<FieldCondition>,
}
pub struct FieldCondition {
    pub name: String,
    pub op: ConditionOp,                   // equals | exists
    pub value: Option<String>,
}

#[serde(tag = "type", rename_all = "snake_case")]
pub enum FaultConfig {
    StatusError { status: u16, headers: Vec<HeaderEntry>, content_type: Option<String>, charset: Option<Charset>, body: Option<String> },
    Timeout { delay_ms: u64 },
    ConnectionReset { delay_ms: u64 },
    Malformed { status: u16, content_type: String, body: String },   // P1
    Truncated { status: u16, content_type: String, body: String, declared_content_length: u64 }, // P1
}

pub struct Scenario {
    pub id: String,                        // 默认场景 "scn:<service_id>:default"，新场景 UUID
    pub service_id: String,
    pub name: String,                      // default 保留名
    pub is_default: bool,
    pub is_active: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}
```

校验规则：

- `scenario_id` 必须属于同 service；`default` 场景不可删除、不可重命名；每个 service 恰好一个 default、一个 active（事务保证）；
- `url_pattern`：非正则时不能为空；正则保存前 `Regex::new` 校验（可设置大小上限，如 64 KiB）；
- `status`：语法范围 100~599，但 M1 单响应模型**拒绝最终 1xx（100~199）**，保存/脚本返回 1xx 报 `INVALID_RESPONSE`（见 02 §3.1 与 RSP-01 对齐说明）；可执行最终状态实际为 200~599；204/304 不允许非空 body；
- Header 名称合法且非保留用于 framing 的头；Header 值不得含 CR/LF/NUL 或其他 C0 控制字符（HTAB 除外），否则 `INVALID_HEADER`；`charset` 为 `Option<Charset>`；base64 校验通过；
- `mode` 为 `mock|forward|record|mock_and_record`；`fault` 按类型校验（`StatusError.status` 同最终响应 200~599，1xx 拒绝）；`conditions` 的 op/name 合法；
- 重复匹配条件（同场景 + 同 `is_regex`/`url_pattern` + 同 method + 同 conditions 归一化指纹）在合并 v0.5 规则分组/冲突校验后**不再拒绝保存**（原 `DUPLICATE_RULE` 已移除），改由冲突分析（`list_rule_conflicts` / 界面冲突提示）非阻断展示，匹配按 MAT-03 决胜。

### 2.3 Response（RSP-08）

```rust
pub enum ResponseKind { Static, Script }
pub enum BodyEncoding { Text, Base64 }
pub enum Charset { Utf8, Gbk, Gb18030 } // serde "utf-8" | "gbk" | "gb18030"

pub struct HeaderEntry { pub name: String, pub value: String }

pub struct MockResponseSpec {
    pub kind: ResponseKind,                 // 默认 static
    pub status: u16,                        // 默认 200；语法 100~599，最终响应须 200~599（拒绝 1xx）
    pub headers: Vec<HeaderEntry>,          // 不允许 hop-by-hop/framing/Content-Type（Content-Type 由字段单独管理）
    pub content_type: Option<String>,       // None => 按默认规则推导；可含 charset 参数
    pub charset: Option<Charset>,           // None => 推导：contentType charset > profile.defaultCharset > utf-8
    pub body_encoding: BodyEncoding,        // 默认 text；base64 时 body 为 base64 原始字节
    pub body: String,                       // static: 响应体文本/base64；script: JS 函数体源码
}
```

**charset 与 Content-Type 的统一解析（评审阻塞 4）**：

1. 解析 `content_type` 中的 `charset=` 参数（大小写不敏感、支持引号）；取值仅接受 `utf-8|gbk|gb18030`（兼容别名 `UTF8`/`GB2312` 规范化为对应值），未知/非法 charset 保存报 `INVALID_RESPONSE`。
2. 若 `charset`（显式）与 `content_type` 内 charset 同时存在且规范化后不一致 → 保存/脚本响应归一校验报 `INVALID_RESPONSE`（details 指明字段冲突），不得原样发送。
3. 解析优先级：`content_type` 内 charset（无显式冲突时）→ 显式 `charset` → 关联 Profile 的 `defaultCharset` → `utf-8`。`Profile.defaultCharset` 只作为缺省来源，不覆盖显式值。
4. 文本响应（`body_encoding=text` 或脚本返回字符串 body）发送时：若 `content_type` 无 charset 且非 None，构建器追加 `; charset=<规范值>`；若 `content_type=None`，默认 `application/json;charset=<UTF-8|GBK|GB18030>`（`utf-8` 时保持兼容写法 `UTF-8`）。保证响应头声明的 charset 与实际编码字节一致。
5. 原始字节响应（`body_encoding=base64` 或脚本 `bodyBase64`）：不重新编码、不追加 charset；`charset` 仅作元数据/冲突校验；若 `content_type` 自带 charset，按原样发送。
6. 脚本返回的 `contentType`/`charset` 走同一解析与冲突校验；脚本返回 headers 中的 `content-type` 先归一化到 `contentType`，与显式 `contentType` 冲突报 `INVALID_HEADER`/`INVALID_RESPONSE`。

其他语义：

- **静态**：`body_encoding=text` 时按解析后的有效 charset 编码为字节；`base64` 时解码为原始字节，不重新编码。
- **脚本**：`body` 为 JS 函数体源码；`status/headers/content_type/charset` 作为脚本的默认响应元数据（脚本省略的字段沿用这些默认值并走同一 charset 解析）；脚本返回完整对象时覆盖；脚本返回简写时 body 按 Unicode 字符串 JSON/原文处理，编码用解析后的有效 charset。
- **保留 Header**：`headers` 中不允许 `content-type`（由 `content_type` 管理）、`content-length`/`transfer-encoding`/`connection`/`keep-alive`/`proxy-authenticate`/`proxy-authorization`/`te`/`trailer`/`upgrade`（保存时拒绝 `INVALID_HEADER`，旧数据迁移时自动过滤并记录迁移警告）；Header 值含 CR/LF/NUL 或其他 C0 控制字符（HTAB 除外）拒绝 `INVALID_HEADER`。
- **响应选择**：`selected_variant_id` 指向存在变体则用该变体 `response`，否则用默认 `response`；选中的变体删除/置空后回退默认。
- **旧字段输出兼容**：`MockRule` JSON 输出可包含派生只读字段 `mockResponse`/`useScript`（= response.body / kind==script）与变体 `kind/content`，它们不由数据库单独存储，不允许与新字段同时写入（见 §4 映射表）。

### 2.4 Event / Profile / KeyRef / Nacos 模型（简要）

完整字段语义、索引与事件编码规则见 03/04；核心：

```rust
pub struct RequestEvent {
  pub schema_version: u8,                  // 当前 1；事件 JSON/导出均带 schemaVersion:1
  pub id: String, pub request_id: String, pub direction: EventDirection,
  pub service_id: String, pub service_name: String, pub profile_id: Option<String>,
  pub scenario_id: Option<String>, pub scenario_name: Option<String>,
  pub matched_rule_id: Option<String>, pub matched_rule_name: Option<String>, pub matched_variant_id: Option<String>,
  pub match_reason: Option<String>,        // 命中时：EXACT_PATH_METHOD 等（01 §6.2）
  pub unmatched_reason: Option<String>,    // 未命中时：NO_RULES|METHOD_NOT_MATCHED|PATH_NOT_MATCHED|CONDITIONS_NOT_MATCHED|INVALID_REGEX|UNKNOWN
  pub mode: Option<RuleMode>, pub is_mock: bool, pub forwarded: bool,
  pub method: String, pub url: String, pub path: String, pub query: String,
  pub request_headers: Vec<HeaderEntry>,   // 有序 name+value 列表；保留重复头（如 Cookie/Set-Cookie）
  pub request_body: Option<String>,
  pub request_body_encoding: BodyEncoding, pub request_body_charset: Option<Charset>,
  pub request_body_truncated: bool, pub request_body_omitted: bool,
  pub response_status: Option<u16>, pub response_headers: Vec<HeaderEntry>, // 有序、保留重复头（Set-Cookie 等）
  pub response_body: Option<String>,
  pub response_body_encoding: BodyEncoding, pub response_body_charset: Option<Charset>,
  pub response_body_truncated: bool, pub response_body_omitted: bool,
  pub response_source: Option<String>, pub upstream_address: Option<String>, pub upstream_status: Option<u16>,
  pub upstream_duration_ms: Option<u64>, pub upstream_error: Option<String>, pub total_duration_ms: u64,
  pub fault_type: Option<String>, pub error_code: Option<String>, pub error_message: Option<String>,
  pub is_recording: bool, pub redacted: bool, pub created_at_ms: i64, pub completed_at_ms: i64
}

pub struct BankProfile { pub id: String, pub key: String, pub name: String, pub description: Option<String>, pub default_charset: Charset, pub callbacks_json: Vec<CallbackTemplate>, pub created_at_ms: i64, pub updated_at_ms: i64 }

pub enum KeyType { PemPrivateKey, PemPublicKey, Pkcs12, SymmetricKey, RawSecret }
pub struct KeyRefMeta { pub id: String, pub profile_id: String, pub name: String, pub key_type: KeyType, pub algorithm_hint: Option<String>, pub secret_ref: String, pub fingerprint: Option<String>, pub created_at_ms: i64 }

pub enum NacosAuthMode { None, UsernamePassword, AccessToken }
pub struct NacosConnection {
  pub id: String, pub key: String, pub name: String, pub server_addr: String,
  pub namespace: String, pub group_name: String, pub environment: NacosEnvironment,
  pub auth_mode: NacosAuthMode,
  pub username: Option<String>,
  pub password_secret_ref: Option<String>,   // 与 password_env 互斥；运行时若历史数据同时存在则 secretRef 优先并告警
  pub password_env: Option<String>,          // 环境变量名（非值），如 NACOS_PASSWORD
  pub access_token_secret_ref: Option<String>, // auth_mode=access_token 时与 access_token_env 互斥
  pub access_token_env: Option<String>,      // 环境变量名（非值），如 NACOS_ACCESS_TOKEN
  pub tls_verify: bool, pub timeout_ms: u64, pub created_at_ms: i64, pub updated_at_ms: i64
}
```

## 3. SQLite 迁移设计

迁移继续放在 `core/src/repository/migrations/sql/`，承接 008 顺序新增；使用 bundled SQLite（含 JSON1）及 `rusqlite_migration`。迁移只向前；不删旧表以外数据，旧变体数据（006 已丢弃的 JSON）不复原。

**迁移执行与完整性基线（评审非阻塞项）**：

- 迁移在专用连接上执行：迁移前 `PRAGMA foreign_keys=OFF`（避免重建父/子表时触发级联/约束），每个迁移事务执行（`rusqlite_migration`）；全部成功后在同连接执行 `PRAGMA foreign_key_check`，无违规后再开启 `PRAGMA foreign_keys=ON`；失败映射 `MIGRATION_FAILED`，不继续启动控制层。
- 正常连接池每个连接通过 `SqliteConnectionManager::with_init` 执行：`PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;`；文件数据库额外 `PRAGMA journal_mode=WAL;`（内存测试库跳过 WAL）。不能只在启动时设置一次。
- SQLite 不支持 `ALTER COLUMN ... NOT NULL`，所以 009/010 用“新建表 → 复制 → 删除旧表 → rename”的 12 步重建方式，使 `mock_service.service_key`、`mock_rule.scenario_id`、`mock_rule.response_json`、`mock_response_variant.response_json` 均为 `NOT NULL`（必要时加 FK）。索引在重建后重建。
- **时间戳单位统一**：`created_at_ms`/`updated_at_ms` 全部为 Unix epoch 毫秒（`i64`）；新写入用 `now_ms()`。v0.4.0 的 `mock_rule.created_at` 是迁移 004 用 `rowid` 回填的顺序值，不是真实时间；010 将其映射为 `migrationNowMs - (maxLegacy - legacyOrder)`（保持旧相对顺序且不晚于迁移时刻），并丢弃旧列；旧 `mock_service` 无时间列，统一给 `migrationNowMs`。事件/setting/场景均只使用 epoch ms。**旧规则的真实创建时间不可恢复**，UI 对迁移数据不展示“真实创建时间”文案。
- **WAL 备份**：在线一致性备份用 `VACUUM INTO '<backup.db>'`（SQLite 3.27+；不能直接复制运行中的 `data.db` 而忽略 WAL）；停机备份先 `PRAGMA wal_checkpoint(TRUNCATE)`，再复制 `data.db`（此时可只复制主文件）；`secrets/` 独立备份且与导出文件分开放置。备份/DB/WAL/SHM 权限按 00 §3.3 矩阵（Unix 0600，dataDir 0700）。

### 3.1 `009_m1_service_extend.sql`

```sql
-- 009：重建 mock_service（service_key NOT NULL + UNIQUE），新增结构化配置与写版本
CREATE TABLE mock_service_new (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    listen_addr TEXT NOT NULL,
    target_url TEXT NOT NULL,                 -- 旧列保留为只读兼容；新逻辑写 upstream_json
    service_key TEXT NOT NULL,
    profile_id TEXT,
    upstream_json TEXT NOT NULL DEFAULT '{"type":"none"}',
    tls_verify INTEGER NOT NULL DEFAULT 1,
    connect_timeout_ms INTEGER NOT NULL DEFAULT 5000,
    read_timeout_ms INTEGER NOT NULL DEFAULT 30000,
    nacos_register_json TEXT,
    redaction_json TEXT,
    revision INTEGER NOT NULL DEFAULT 0,      -- 服务级写版本（MCP-04）
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO mock_service_new (
    id, name, listen_addr, target_url, service_key, profile_id, upstream_json,
    tls_verify, connect_timeout_ms, read_timeout_ms, nacos_register_json,
    redaction_json, revision, created_at_ms, updated_at_ms
)
SELECT
    id, name, listen_addr, target_url,
    id,                                       -- 旧数据 service_key=id，后续可改名
    NULL,
    CASE WHEN target_url IS NULL OR trim(target_url) = '' THEN '{"type":"none"}'
         ELSE json_object('type','fixed','url',target_url) END,
    1, 5000, 30000, NULL, NULL, 0,
    CAST(strftime('%s','now') AS INTEGER) * 1000,
    CAST(strftime('%s','now') AS INTEGER) * 1000
FROM mock_service;

DROP TABLE mock_service;
ALTER TABLE mock_service_new RENAME TO mock_service;
CREATE UNIQUE INDEX uq_mock_service_service_key ON mock_service(service_key);
```

> 旧 `target_url` 保留作为只读兼容（新写入时 fixed 同步填、非 fixed 填空串，但不再以它作为运行时依据）。迁移前不存在 service_key 冲突（每个旧 id 唯一）。

### 3.2 `010_m1_scenario_and_rule_rebuild.sql`

```sql
-- 010：场景表；重建 mock_rule / mock_response_variant，保证 NOT NULL + FK
CREATE TABLE mock_scenario (
    id TEXT PRIMARY KEY,
    service_id TEXT NOT NULL REFERENCES mock_service(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(service_id, name)
);
CREATE UNIQUE INDEX uq_mock_scenario_default ON mock_scenario(service_id) WHERE is_default = 1;
CREATE UNIQUE INDEX uq_mock_scenario_active ON mock_scenario(service_id) WHERE is_active = 1;
CREATE INDEX idx_mock_scenario_service ON mock_scenario(service_id);

INSERT INTO mock_scenario (id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms)
SELECT 'scn:' || id || ':default', id, 'default', 1, 1, created_at_ms, updated_at_ms
FROM mock_service;

CREATE TABLE mock_rule_new (
    id TEXT PRIMARY KEY,
    service_id TEXT NOT NULL REFERENCES mock_service(id) ON DELETE CASCADE,
    scenario_id TEXT NOT NULL REFERENCES mock_scenario(id) ON DELETE RESTRICT,
    name TEXT,
    url_pattern TEXT NOT NULL,
    is_regex INTEGER NOT NULL DEFAULT 0,
    method TEXT NOT NULL DEFAULT 'ALL',
    enabled INTEGER NOT NULL DEFAULT 1,
    priority INTEGER NOT NULL DEFAULT 0,
    mode TEXT NOT NULL DEFAULT 'mock' CHECK (mode IN ('mock','forward','record','mock_and_record')),
    delay_ms INTEGER,
    conditions_json TEXT NOT NULL DEFAULT '{}',
    fault_json TEXT,
    response_json TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('manual','recorded','har','openapi')),
    requires_mode_choice INTEGER NOT NULL DEFAULT 0,
    selected_variant_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

-- legacy created_at 实际是 rowid；映射为 migrationNow - (maxLegacy - legacyOrder)，保持相对顺序
INSERT INTO mock_rule_new (
    id, service_id, scenario_id, name, url_pattern, is_regex, method, enabled,
    priority, mode, delay_ms, conditions_json, fault_json, response_json, source,
    requires_mode_choice, selected_variant_id, created_at_ms, updated_at_ms
)
SELECT
    r.id,
    r.service_id,
    'scn:' || r.service_id || ':default',
    r.name,
    r.url_pattern,
    r.is_regex,
    r.method,
    CASE WHEN r.forward_and_record = 1 THEN 0 ELSE r.enabled END,
    0,
    'mock',
    r.delay_ms,
    '{}',
    NULL,
    json_object(
        'kind', CASE WHEN r.use_script = 1 THEN 'script' ELSE 'static' END,
        'status', 200,
        'headers', json('[]'),
        'contentType', NULL,
        'charset', 'utf-8',
        'bodyEncoding', 'text',
        'body', COALESCE(r.mock_response, '')
    ),
    'manual',
    CASE WHEN r.forward_and_record = 1 THEN 1 ELSE 0 END,
    r.selected_variant_id,
    CAST(strftime('%s','now') AS INTEGER) * 1000
        - (SELECT COALESCE(MAX(COALESCE(created_at, 0)), 0) FROM mock_rule)
        + COALESCE(r.created_at, 0),
    CAST(strftime('%s','now') AS INTEGER) * 1000
        - (SELECT COALESCE(MAX(COALESCE(created_at, 0)), 0) FROM mock_rule)
        + COALESCE(r.created_at, 0)
FROM mock_rule r;

CREATE TABLE mock_response_variant_new (
    id TEXT PRIMARY KEY,
    rule_id TEXT NOT NULL REFERENCES mock_rule_new(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    response_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO mock_response_variant_new (id, rule_id, name, position, response_json, updated_at_ms)
SELECT
    v.id,
    v.rule_id,
    v.name,
    v.position,
    json_object(
        'kind', CASE WHEN v.kind = 'script' THEN 'script' ELSE 'static' END,
        'status', 200,
        'headers', json('[]'),
        'contentType', NULL,
        'charset', 'utf-8',
        'bodyEncoding', 'text',
        'body', COALESCE(v.content, '')
    ),
    CAST(strftime('%s','now') AS INTEGER) * 1000
FROM mock_response_variant v;

DROP TABLE mock_response_variant;
DROP TABLE mock_rule;
ALTER TABLE mock_rule_new RENAME TO mock_rule;
ALTER TABLE mock_response_variant_new RENAME TO mock_response_variant;
CREATE INDEX idx_mock_rule_service_scenario ON mock_rule(service_id, scenario_id, enabled);
CREATE INDEX idx_mock_rule_priority ON mock_rule(service_id, scenario_id, priority DESC, created_at_ms ASC, id ASC);
CREATE INDEX idx_mock_response_variant_rule_id ON mock_response_variant(rule_id, position);
```

说明：

- `mock_response_variant_new.rule_id` 的 FK 指向 `mock_rule_new`；迁移结束后 `mock_rule_new` rename 为 `mock_rule`，SQLite 会随表重命名更新 FK 引用（迁移连接关闭 `foreign_keys` 进行重建，完成后 `foreign_key_check` 验证）。
- `scenario_id` 在 DB 层 `NOT NULL` + FK `ON DELETE RESTRICT`：删除场景必须先由 `delete_scenario` 事务按策略删除/迁移规则，不能留下悬挂规则。
- 旧 `forward_and_record=1` 的规则统一 `enabled=0, mode='mock', requires_mode_choice=1`（CMP-05）；旧脚本/静态响应进入 `response_json`；旧 200 JSON 语义保持（显式 `charset:"utf-8"` 以保持旧行为）。
- 若实际构建环境不支持某些 12 步重建（如 SQLite 版本差异），可用等价重建脚本但最终 schema/约束必须一致，且必须通过 `foreign_key_check` 与迁移测试。

### 3.3 `011_m1_events_settings_profiles_nacos.sql`

```sql
CREATE TABLE request_event (
    id TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL DEFAULT 1,
    request_id TEXT NOT NULL,
    direction TEXT NOT NULL DEFAULT 'inbound',
    service_id TEXT NOT NULL,
    service_name TEXT NOT NULL,
    profile_id TEXT,
    scenario_id TEXT,
    scenario_name TEXT,
    matched_rule_id TEXT,
    matched_rule_name TEXT,
    matched_variant_id TEXT,
    match_reason TEXT,
    unmatched_reason TEXT,
    mode TEXT,
    is_mock INTEGER NOT NULL DEFAULT 0,
    forwarded INTEGER NOT NULL DEFAULT 0,
    method TEXT NOT NULL,
    url TEXT NOT NULL,
    path TEXT NOT NULL,
    query TEXT NOT NULL DEFAULT '',
    request_headers_json TEXT NOT NULL DEFAULT '[]',   -- 有序 HeaderEntry[]
    request_body TEXT,
    request_body_encoding TEXT NOT NULL DEFAULT 'text',
    request_body_charset TEXT,
    request_body_truncated INTEGER NOT NULL DEFAULT 0,
    request_body_omitted INTEGER NOT NULL DEFAULT 0,
    response_status INTEGER,
    response_headers_json TEXT NOT NULL DEFAULT '[]',  -- 有序 HeaderEntry[]（保留重复 Set-Cookie）
    response_body TEXT,
    response_body_encoding TEXT NOT NULL DEFAULT 'text',
    response_body_charset TEXT,
    response_body_truncated INTEGER NOT NULL DEFAULT 0,
    response_body_omitted INTEGER NOT NULL DEFAULT 0,
    response_source TEXT,
    upstream_address TEXT,
    upstream_status INTEGER,
    upstream_duration_ms INTEGER,
    upstream_error TEXT,
    total_duration_ms INTEGER NOT NULL DEFAULT 0,
    fault_type TEXT,
    error_code TEXT,
    error_message TEXT,
    is_recording INTEGER NOT NULL DEFAULT 0,
    redacted INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
    completed_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_request_event_service_time ON request_event(service_id, created_at_ms DESC, id DESC);
CREATE INDEX idx_request_event_rule ON request_event(matched_rule_id);
CREATE INDEX idx_request_event_time ON request_event(created_at_ms DESC, id DESC);
CREATE INDEX idx_request_event_recording ON request_event(is_recording, created_at_ms DESC);

CREATE TABLE app_setting (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE nacos_connection (
    id TEXT PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    server_addr TEXT NOT NULL,
    namespace TEXT NOT NULL DEFAULT 'public',
    group_name TEXT NOT NULL DEFAULT 'DEFAULT_GROUP',
    environment TEXT NOT NULL DEFAULT 'unknown',
    auth_mode TEXT NOT NULL DEFAULT 'none' CHECK (auth_mode IN ('none','username_password','access_token')),
    username TEXT,
    password_secret_ref TEXT,
    password_env TEXT,
    access_token_secret_ref TEXT,
    access_token_env TEXT,
    tls_verify INTEGER NOT NULL DEFAULT 1,
    timeout_ms INTEGER NOT NULL DEFAULT 3000,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE bank_profile (
    id TEXT PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    description TEXT,
    default_charset TEXT NOT NULL DEFAULT 'utf-8',
    callbacks_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE key_ref (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES bank_profile(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    key_type TEXT NOT NULL CHECK (key_type IN ('pem_private_key','pem_public_key','pkcs12','symmetric_key','raw_secret')),
    algorithm_hint TEXT,
    secret_ref TEXT NOT NULL,
    fingerprint TEXT,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(profile_id, name)
);
```

> `mock_service.profile_id` 在 009 创建，011 不重复添加；Profile 删除由 `ProfileService` 拒绝被引用服务（事务内检查）。`request_event.service_id` 不设 FK（服务删除后事件仍可查询；保留 service_name 快照）。`request_body_charset`/`response_body_charset` 为 `'utf-8'|'gbk'|'gb18030'` 或 NULL；`*_omitted=1` 表示因超限/无法安全脱敏而未保留 body（`body` 为 NULL）。事件 JSON 序列化必须输出 `schemaVersion: 1`（DB 列与字段同源）。

## 4. RSP-08 旧字段/旧 MCP 参数映射

### 4.1 数据库/领域映射

| 旧字段/旧结构 | 新模型 | 规则 |
|---|---|---|
| `mock_rule.forward_and_record=1` | `enabled=0`, `mode='mock'`, `requires_mode_choice=1` | 禁用 + 标记；UI/发布说明提示选择 `mock`/`record`/`forward`/`mock_and_record`；不得直接启用；旧 `forward_and_record` 字段不再存在（需要旧行为时显式选择 `mock_and_record`） |
| `mock_rule.mock_response` + `use_script=false` | `response={kind:static,status:200,headers:[],contentType:None,charset:"utf-8",bodyEncoding:"text",body:<旧值>}` | 保持旧 200 JSON 兼容 |
| `mock_rule.mock_response` + `use_script=true` | `response={kind:script,status:200,headers:[],contentType:None,charset:"utf-8",bodyEncoding:"text",body:<脚本>}` | 脚本源进 `response.body`；执行语义不变 |
| `mock_response_variant.kind/content` | `response={kind,status:200,headers:[],contentType:None,charset:"utf-8",bodyEncoding:"text",body:content}` | 变体响应集兼容 |
| `mock_service.target_url` | `upstream={type:"fixed",url:target_url}`（非空）或 `none`（空） | `target_url` 保留兼容只读列 |

### 4.2 MCP/控制 API 输入兼容（同一规则，评审阻塞 5）

**统一原则**：`response` 是**全量替换**；旧字段是**局部兼容更新**，只能修改它对应的槽位，不得重置其他字段；`response` 与任何旧响应字段同时出现 → `RESPONSE_CONFLICT`（同时包含 `mock_response`/`use_script`/变体 `content`/`kind` 均算）。严格 schema 拒绝未知字段；`forward_and_record` 显式传入 → `LEGACY_FIELD_REMOVED`。

| 操作 | 输入组合 | 语义 |
|---|---|---|
| `create_rule` | `response` | 使用完整 `MockResponseSpec`；字段均可省略，省略按默认补齐（kind=static、status=200、headers=[]、contentType=null、charset=null、bodyEncoding=text、body=""），再做统一 charset 校验 |
| `create_rule` | 仅旧字段（`mock_response` 和/或 `use_script`） | 映射为默认 spec：status 200、headers []、contentType null、**charset=Some(utf-8)**（保持旧 200 JSON/脚本语义）、bodyEncoding text；body=`mock_response`，kind 由 `use_script` 决定（缺省 static） |
| `create_rule` | 无 `response` 且无旧字段 | 使用默认静态空响应（200/text/body ""），不报错（与旧默认空 mock_response 兼容） |
| `update_rule` | `response` | **全量替换**规则默认响应并按缺省补默认（kind=static,status=200,headers=[],contentType=null,charset=null,bodyEncoding=text,body=""）；**不保留旧 response 的未提供字段**；其余规则字段不变 |
| `update_rule` | 仅 `mock_response` | **只替换现有 `response.body`**，保留现有 `kind/status/headers/contentType/charset/bodyEncoding`（脚本规则仍是 script，不静默变静态） |
| `update_rule` | 仅 `use_script` | **只改现有 `response.kind`**（true=script/false=static），保留现有 body/status/headers/contentType/charset/bodyEncoding |
| `update_rule` | `mock_response` + `use_script` | 旧完整形式：同时设置 body 与 kind，但保留现有 status/headers/contentType/charset/bodyEncoding |
| `add_response_variant` | `response` 或旧 `content`/`kind` | 互斥；旧字段映射同 create；未提供 body 时为空串；name 必填 |
| `update_response_variant` | `response` | **全量替换 + 缺省补默认**（同 update_rule）；`content` 不是必填（schema 中 `content`/`kind` 均可选）；不保留旧 response 的未提供字段 |
| `update_response_variant` | 仅 `content` | **只改现有 `response.body`**，保留原 kind 与其他字段（评审明确要求） |
| `update_response_variant` | 仅 `kind` | 只改 `response.kind`，保留 body 与其他字段；`content`+`kind` 按旧完整形式同时改 |
| 任一写入 | `response` + 旧字段 | `RESPONSE_CONFLICT`，DB 不变 |

输出兼容：

- 规则/变体 DTO 始终返回 canonical `response`（`responseVariants[].response`）；同时可选派生只读旧字段 `mockResponse/useScript`（= response.body / kind==script）和变体 `kind/content`，它们只读、不参与写回。
- `list_response_variants` 必须逐项返回 `response` 新结构**并**返回派生 `kind/content`（旧客户端兼容）；旧 `content`/`kind` 字段不作为写回输入优先级。
- `charset` 新 spec 可选（`null` 表示按 Content-Type/Profile/default 推导）；旧字段创建/迁移时显式 `Some(utf-8)` 以保持旧行为。

`forward_and_record` 与迁移模式选择：

- 不再出现在工具 schema；旧客户端显式传入返回 `LEGACY_FIELD_REMOVED`，提示使用 `mode`；不得静默忽略。
- 新增 `mock_and_record` 模式（`013_add_mock_and_record_mode.sql` 扩展 CHECK）：同步转发真实上游并记录真实响应，但返回给客户端的仍是规则 Mock 响应（静态/脚本）；无上游或上游失败时客户端仍返回 Mock，事件记录 `NO_ROUTE`/上游错误。事件标记 `is_mock=true`、`forwarded=true`、`is_recording=true`，`response_*` 记录真实上游响应以便查看/转规则。
- `mode` 与 `requires_mode_choice`：带迁移标记的规则在**未显式选择模式**时不得启用。`set_rule_enabled(enabled=true)` 或 `update_rule(enabled=true)` 未传 `mode` 返回 `RULE_REQUIRES_MODE_CHOICE`；`update_rule` 的 patch 中显式包含 `mode` 字段才清除标记（即使值等于占位值 `mock`）；`set_rule_mode(rule_id, mode)` 始终清除标记并记审计日志（rule_id/mode/source）。**不提供 `confirmModeChoice` 或任何绕过字段**（评审非阻塞项）。
- 输出不出现 `forwardAndRecord`。

## 5. Repository 接口

现有 `MockRepository` 扩展并拆出独立 trait；`SqliteRepository` 同时实现。连接池每个连接通过 `with_init` 设置 `PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;`，文件 DB 设置 `PRAGMA journal_mode=WAL`；迁移连接按 §3 使用 `foreign_keys=OFF` 重建并在结束时 `foreign_key_check`。所有写操作在 repository `write_lock`/事务内串行，并在同一事务中递增 `mock_service.revision`；方法返回新 revision（或由 `ControlService` 在事务后读取），供 per-service 写锁/CAS 使用。

```rust
#[async_trait]
pub trait MockRepository: Send + Sync {
    async fn list_services(&self) -> Result<Vec<MockService>>;
    async fn get_service(&self, id: &str) -> Result<Option<MockService>>;
    async fn get_service_by_key(&self, key: &str) -> Result<Option<MockService>>;
    async fn save_service(&self, service: &MockService) -> Result<()>;
    async fn delete_service(&self, id: &str) -> Result<()>;
    async fn get_service_revision(&self, id: &str) -> Result<u64>;

    async fn list_scenarios(&self, service_id: &str) -> Result<Vec<Scenario>>;
    async fn get_scenario(&self, id: &str) -> Result<Option<Scenario>>;
    async fn save_scenario(&self, scenario: &Scenario) -> Result<()>;
    async fn delete_scenario(&self, id: &str, policy: ScenarioDeletePolicy) -> Result<ScenarioDeleteOutcome>;
    async fn set_active_scenario(&self, service_id: &str, scenario_id: &str) -> Result<()>;

    async fn list_rules(&self, service_id: &str) -> Result<Vec<MockRule>>;
    async fn get_rule(&self, id: &str) -> Result<Option<MockRule>>;
    async fn save_rule(&self, rule: &MockRule) -> Result<()>;       // 规则列，不触碰变体
    async fn delete_rule(&self, id: &str) -> Result<()>;
    async fn delete_rules_by_service(&self, service_id: &str) -> Result<()>;

    async fn add_variant(&self, variant: &MockResponseVariant) -> Result<()>;
    async fn rename_variant(&self, id: &str, name: &str) -> Result<()>;
    async fn update_variant(&self, variant: &MockResponseVariant) -> Result<()>;
    async fn delete_variant(&self, id: &str) -> Result<()>;
    async fn set_selected_variant(&self, rule_id: &str, variant_id: Option<&str>) -> Result<()>;

    async fn apply_import_plan(&self, plan: &ImportPlan) -> Result<ImportApplyResult>; // 单事务
}

#[async_trait]
pub trait EventRepository: Send + Sync {
    async fn insert_events_batch(&self, events: &[RequestEvent]) -> Result<()>;
    async fn query_events(&self, query: &EventQuery) -> Result<EventPage>;
    async fn count_events(&self, filter: &EventFilter) -> Result<u64>;
    async fn get_event(&self, id: &str) -> Result<Option<RequestEvent>>;
    async fn clear_events(&self, filter: &EventFilter) -> Result<u64>;
    async fn purge_events(&self, retention: &EventRetention) -> Result<u64>;
    async fn event_stats(&self) -> Result<EventStats>;
}

#[async_trait]
pub trait SettingsRepository: Send + Sync {
    async fn get_setting(&self, key: &str) -> Result<Option<serde_json::Value>>;
    async fn set_setting(&self, key: &str, value: &serde_json::Value) -> Result<()>;
    async fn list_settings(&self) -> Result<BTreeMap<String, serde_json::Value>>;
}

#[async_trait]
pub trait ProfileRepository: Send + Sync {
    async fn list_profiles(&self) -> Result<Vec<BankProfile>>;
    async fn get_profile(&self, id: &str) -> Result<Option<BankProfile>>;
    async fn save_profile(&self, profile: &BankProfile) -> Result<()>;
    async fn delete_profile(&self, id: &str) -> Result<()>;
    async fn list_key_refs(&self, profile_id: &str) -> Result<Vec<KeyRefMeta>>;
    async fn get_key_ref(&self, id: &str) -> Result<Option<KeyRefMeta>>;
    async fn save_key_ref(&self, key: &KeyRefMeta) -> Result<()>;
    async fn delete_key_ref(&self, id: &str) -> Result<()>;
}

#[async_trait]
pub trait NacosRepository: Send + Sync {
    async fn list_connections(&self) -> Result<Vec<NacosConnection>>;
    async fn get_connection(&self, id: &str) -> Result<Option<NacosConnection>>;
    async fn save_connection(&self, conn: &NacosConnection) -> Result<()>;
    async fn delete_connection(&self, id: &str) -> Result<()>;
}
```

- `SqliteRepository` 对写操作沿用 `write_lock`/事务；`delete_scenario` 的规则策略（拒绝/删除/迁移到目标）和 `set_active_scenario` 在一次事务内完成。
- `apply_import_plan` 由 TransferService 构造（含 create/update/prune 列表），事务内按依赖顺序执行（profiles→nacos connections→services→scenarios→rules→variants）；任一失败回滚。
- `mock_response_variant` 的 `position` 保持现有顺序列；变体列表按 `position ASC, rowid ASC`。
- `EventFilter.mode` 的 `none` 特殊值映射为 SQL `mode IS NULL`（无规则/未命中事件）；实现不得把字符串 `none` 当作普通 `RuleMode` 存储值；`EventQuery`/`count_events` 共用此映射（03 §1.3）。

## 6. 确定性匹配（MAT-01~07）

### 6.1 快照构建

```rust
pub struct RuleSnapshot {
    pub service_id: String,
    pub active_scenario_id: String,
    pub revision: u64,
    pub rules: Vec<CompiledRule>, // 仅 active scenario + enabled=true；按匹配序排序或每次排序
}
pub struct CompiledRule {
    pub rule: Arc<MockRule>,
    pub regex: Option<Regex>,
    pub tier: MatchTier,          // 由 is_regex/精确路径 vs 完整 URL 决定；method 细分在匹配时计算
    pub conditions: RuleConditions,
}
```

快照只包含 `enabled=true` 且属于 active scenario 的规则；未命中启用规则时按上游/404 处理（disabled 不参与、不遮挡）。所有规则变更/场景切换/导入后由 `RuleService` 重建 snapshot 并原子替换；运行中请求在开始时 clone `Arc<RuleSnapshot>`，保证整个请求使用一致版本。

### 6.2 匹配顺序（MAT-03）

对请求 `(method, url)`：

1. 解析 `path = url.split('?').next()`，`full_url = url`，请求方法大写后与 `rule.method` 匹配（`ALL` 匹配任意方法；其余大小写不敏感精确）。
2. 按以下全序对候选规则排序（数值越小越优先）：
   - `priority` **降序**；
   - 匹配档位：
     1. 精确路径（`is_regex=false` 且 pattern == path） + 精确方法；
     2. 精确路径 + method=ALL；
     3. 精确完整 URL（pattern == url） + 精确方法；
     4. 精确完整 URL + method=ALL；
     5. 正则（`is_regex=true` 且正则对 path 部分匹配） + 精确方法；
     6. 正则 + method=ALL；
   - `created_at`（DB 列 `created_at_ms`）**降序**（较新者优先，合并自 v0.5 D12）；
   - `id` 字典序**降序**。
3. 依序检查 `conditions`（P1）：全部 Header/Query 条件 AND 满足才命中；不满足继续下一候选（条件属于规则匹配的一部分，不改变档位优先级）。
4. 第一个命中的规则生效，记录 `match_reason`（`EXACT_PATH_METHOD`/`EXACT_PATH_ALL`/`EXACT_FULL_URL_METHOD`/`EXACT_FULL_URL_ALL`/`REGEX_METHOD`/`REGEX_ALL` 之一）；无命中返回 `MatchResult::Unmatched { reason }`，事件持久化 `unmatched_reason`，取值固定为 `NO_RULES`（active 场景无启用规则）、`METHOD_NOT_MATCHED`（有路径候选但方法不匹配）、`PATH_NOT_MATCHED`（无路径候选）、`CONDITIONS_NOT_MATCHED`（命中路径/方法但条件不满足）、`INVALID_REGEX`（旧库存在无法编译的正则候选）、`UNKNOWN`。`explain_match`（P1）返回更详细的候选列表，但事件字段保证 M1 Agent 可判断未命中原因（MCP-05）。

> 精确实现在小规则量（单服务通常 < 1000 条）下可直接遍历排序后的快照；`RuleSnapshot` 可按 `(is_regex, method)` 分桶，但**语义必须与上述全序一致**。禁用规则在构建快照时已排除；旧库无效正则规则跳过匹配并在 UI 显示警告，不得使整个服务崩溃。`RuleSnapshot.revision` 等于构建时服务 revision，运行时 CAS 交换只接受更高 revision（MCP-04）。

### 6.3 条件匹配（MAT-06 P1）

- Header 名大小写不敏感，取值大小写敏感；同名多值请求头用 `,` 拼接或按现有 header map（设计：请求头扫描为 `BTreeMap<String, Vec<String>>`，`equals` 比较任一值或拼接值？为可预测，规定 Header 同名多值按 `, ` 连接后比较；多数场景用单值）。
- Query 使用现有 percent-decode 解析后的 map；`equals` 比较解码后的单个值（重复 key 取第一个或失败？规定存在多个同名参数时 `equals` 需至少一个匹配，`exists` 任意存在即可）。
- 规范校验：`op=equals` 必须有 `value`；`op=exists` 的 `value` 必须为空；name 非空；正则不在条件中使用（M1 仅 equals/exists）。

### 6.4 冲突与兼容（MAT-07）

- 合并 v0.5 后重复匹配条件不再拒绝保存：C1 精确重复 / C2 正则同模式重复由 `core/src/conflict.rs` 的 `analyze_rule_conflicts` 输出非阻断报告（含参与规则明细与 `winRuleId`）；匹配按 6.2 全序稳定决胜。
- `update_rule` 改 method/pattern/conditions 时仍做字段合法性校验；旧 matcher 索引残留问题由“整体重建 snapshot”根治（不再维护增量 HashMap 索引）。

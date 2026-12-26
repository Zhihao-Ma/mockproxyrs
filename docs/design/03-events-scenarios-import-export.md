# 03 事件、场景与导入导出设计

版本：v0.3（2026-12-21，评审轮次 2 修订）

本文覆盖 REC-01~07、SCN-01~04、IMP-01~05、NFR-SEC/DATA 以及 UI-02/03/05 的数据与控制行为。

## 1. 事件（RequestEvent）与事件管道

### 1.1 事件模型与字符集/编码规则

字段清单见 01 §2.4；新增/明确的字段：

| 字段 | 说明 |
|---|---|
| `schema_version`（JSON `schemaVersion`） | 固定 `1`；DB 列与 JSON 输出同源，事件导出 envelope 同样带 `schemaVersion:1` |
| `id` / `request_id` | 事件唯一 ID（UUID）/请求链路 ID（与代理日志一致） |
| `direction` | `inbound`（代理请求）或 `callback`（P1 主动回调） |
| `service_id/name`、`profile_id` | 服务快照；服务删除后事件仍保留 |
| `scenario_id/name`、`matched_rule_id/name`、`matched_variant_id` | 匹配结果；未命中为 null（`mode` 为 null/`none`） |
| `match_reason` | 命中时固定枚举：`EXACT_PATH_METHOD` / `EXACT_PATH_ALL` / `EXACT_FULL_URL_METHOD` / `EXACT_FULL_URL_ALL` / `REGEX_METHOD` / `REGEX_ALL` |
| `unmatched_reason` | 未命中时固定枚举：`NO_RULES` / `METHOD_NOT_MATCHED` / `PATH_NOT_MATCHED` / `CONDITIONS_NOT_MATCHED` / `INVALID_REGEX` / `UNKNOWN`（01 §6.2；MCP-05 可观测） |
| `mode`、`is_mock`、`forwarded` | `mock/forward/record/mock_and_record`；无命中但有上游时 `mode=forward`、`forwarded=true`。`mock_and_record` 事件同时 `is_mock=true`、`forwarded=true`、`is_recording=true`；客户端实际收到 Mock，事件 `response_*` 保存采集到的真实上游响应（`response_source=upstream|error`），供查看/转规则 |
| `method/url/path/query` | 原始请求摘要 |
| `request_headers/response_headers` | 有序 `HeaderEntry[]`（`{name,value}` 列表，保留重复头、顺序与**收到的原始头名拼写/值**，如多个 `Set-Cookie`/`Cookie`）；脱敏/匹配按头名大小写不敏感掩码，值为 `***`；合同测试断言重复头数量/顺序/值 round-trip 稳定 |
| `request_body_encoding` / `response_body_encoding` | `text`（UTF-8 文本）或 `base64`（原始字节的 base64） |
| `request_body_charset` / `response_body_charset` | 从 Content-Type 解析的有效字符集 `utf-8|gbk|gb18030` 或 null（未知/不支持/二进制）；**非 UTF-8 响应必须保留** |
| `request_body` / `response_body` | 已脱敏、截断后的字符串或 base64；`*_truncated` 表示超过 `events.maxBodyBytes` 截断；`*_omitted` 表示因超过 `events.maxRedactionBytes`/无法安全脱敏而未保留 body（此时 body=null） |
| `response_status/source` | 返回给客户端的状态；`source = static/script/upstream/error/fault`。例外：`mode=mock_and_record` 时 `response_status/headers/body` 记录的是真实上游响应或上游错误（客户端实际返回的 Mock 响应不写入事件） |
| `upstream_address/status/duration/error` | 上游结果摘要；Nacos 时含选中实例 ip:port；不记录上游原始敏感头 |
| `total_duration_ms`、`created_at_ms/completed_at_ms` | 耗时与 epoch ms 时间 |
| `fault_type`、`error_code/message` | 故障/错误码；message 已清理不含密钥 |
| `is_recording` | `mode=record` 或 `mode=mock_and_record` 的录制事件 |
| `redacted` | 存储事件是否已应用默认脱敏（raw 模式为 false 并明确标记；MCP 安全投影另见 §1.4） |

**body 捕获编码规则（评审阻塞 3）**：捕获层在脱敏前解析请求/响应 `Content-Type` charset，并按以下规则生成事件字段：

1. Content-Type charset 仅识别 `utf-8|gbk|gb18030`（别名规范化）；未知/不支持 → charset=null。
2. 若声明 charset 为 `gbk`/`gb18030`，或 body 不是合法 UTF-8，或内容为二进制（Content-Type 非文本/JSON/XML/表单或解码失败）→ `body_encoding=base64`，`body` 为**原始字节 base64**，`*_body_charset` 保留解析到的 charset（如 GBK；二进制可为 null）。字节可无损重建。
3. 若 body 为空/仅空白或合法 UTF-8 且 charset 为 null/utf-8 → `body_encoding=text`，`body` 为 UTF-8 字符串，`*_body_charset=Some(utf-8)`。
4. 脱敏对 base64+charset 的文本 body 需要解码时，按 charset 解码为文本执行 JSON 路径/正则替换，再按同一 charset 编码回 base64；解码失败且配置了 body 脱敏规则时置 `*_omitted=true, body=null`（宁可缺少 body 也不泄漏未脱敏内容）。
5. 事件转规则必须使用上述 encoding+charset 重建原始字节（§1.5），不得固定 utf-8。

### 1.2 EventService 架构（唯一脱敏/截断归属与内存有界，评审阻塞 2）

```
ProxyRuntime --EventService::capture(EventDraft)--> [capture 同步路径]
  1. 解析 request/response charset，按 §1.1 归类 encoding/omitted/truncated
  2. Redactor::apply(event, service_redaction, raw_mode)  // 唯一脱敏点
  3. 按 events.maxBodyBytes 截断 body 并标记 truncated（base64 时按原始字节截断）
  4. 计算事件字节预算 -> BoundedEventQueue
       (VecDeque; cap maxCount=4096 AND total bytes maxBytes=64 MiB)
  5. 满时丢最旧（或单事件超预算丢弃），dropped_events += 1，不 await
        | (Notify worker)
        v
EventService worker (batch 50 / 100ms)   // 不再执行 Redactor/截断
  1. EventRepository::insert_events_batch
  2. broadcast::Sender<RequestEvent> -> Tauri Channel / future SSE
  3. metrics: queued, queued_bytes, dropped, persisted, store_errors
```

- **唯一归属**：脱敏与截断都在 `EventService::capture`（代理调用、入队前）完成；worker 只持久化/广播/统计。02 与 03 旧版本中“代理已脱敏、worker 又 Redactor”的矛盾以本节为准。`Redactor` 不持有异步资源，`capture` 不 await 存储/网络/UI。
- **大 body 安全上限**：`events.maxRedactionBytes`（默认 8 MiB）是完整 body 参与脱敏的上限；`events.maxBodyBytes`（默认 1 MiB）是最终入队/持久化上限。body ≤ maxRedactionBytes 时先完整脱敏再截断到 maxBodyBytes；超过 maxRedactionBytes 时不解析/不捕获 body（`body=null, *_omitted=true, *_truncated=true`），避免截断后的 JSON 无法应用路径脱敏而泄漏前缀中的敏感字段。truncated/omitted 原因写入事件/日志。
- **队列内存有界（评审轮次 2 第 6 项）**：使用 **同步** `std::sync::Mutex<QueueState>`（或 `parking_lot::Mutex`）保护短临界区，`tokio::sync::Notify::notify_one()` 同步唤醒 worker；`capture` 是同步函数，**不持有锁跨 await、不 await 持久化/推送**；`QueuedEvent` 为 capture 产出的 `RequestEvent` + 预算大小。同时受 `events.queueMaxCount=4096` 与 `events.queueMaxBytes=64 MiB` 限制；每次入队先按近似字节（headers+body+固定开销）检查，超限循环 `pop_front()` 丢最旧并累加 `dropped_events`，再 push；单事件大于总预算时直接丢弃并计数。代理从不等待队列/存储。
- **批处理**：worker 每次最多取 50 条或等待 100ms（先到者）；SQLite 写入失败时记录 `store_errors` 并按批丢弃（不回压代理）；`event_stats()` 暴露 `queued/queued_bytes/dropped/persisted/store_errors/raw_mode`。
- **实时与历史同语义**：持久化与 broadcast 使用同一个已脱敏/截断后的 `RequestEvent`；`query_events` 从 SQLite 读取，`subscribe_events` 由 `EventService` broadcast 供给；Tauri `create_channel` 只订阅前端，不决定采集（事件始终采集）。
- **保留策略**：默认 `retentionDays=7` 且 `maxCount=10000`（先到者）；后台每 60s 清理一次（启动后先跑一次）：`DELETE FROM request_event WHERE created_at_ms < now - retentionDays`，再按 `created_at_ms ASC, id ASC` 从旧到新删到 count ≤ maxCount；清理不阻塞代理；`clear_events` 支持过滤条件返回删除数，仅清事件不影响规则/场景。
- **结束**：应用退出时 worker 尽量 flush（有界等待 500ms），失败不阻塞退出。
- **raw 数据内存边界**：只有用户显式开启 `redaction.rawMode`（确认记录）时，capture 跳过脱敏；队列中可能短暂存在最多 `queueMaxBytes` 的未脱敏 headers/body（每事件 body 仍受 maxBodyBytes 截断），并在持久化后出现在本地 DB/UI（标记 `redacted=false`）。MCP/事件导出永不返回 raw（见 §1.4）；未开启 rawMode 时队列不携带 secrets（配置了 body 规则且解码失败时 body omitted）。

### 1.3 查询/过滤/分页/计数

```rust
pub struct EventQuery {
    pub service_id: Option<String>,
    pub rule_id: Option<String>,
    pub mode: Option<String>,              // mock|forward|record|mock_and_record|none
    pub status: Option<u16>,
    pub is_recording: Option<bool>,
    pub direction: Option<EventDirection>,
    pub unmatched_reason: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub cursor: Option<String>,            // "<created_at_ms>:<id>"，默认首页 None
    pub limit: Option<u32>,                // 默认 50，最大 200
}
pub struct EventPage { pub items: Vec<RequestEvent>, pub next_cursor: Option<String>, pub has_more: bool, pub total: u64 }
```

- 排序固定 `created_at_ms DESC, id DESC`；cursor 用于稳定翻页；空结果 `next_cursor=None`；非法 cursor/limit 返回 `EVENT_QUERY_INVALID`。
- `EventQuery.mode` 取 `mock|forward|record|mock_and_record|none`；**`none` 映射为 SQL `mode IS NULL`**（无规则/未命中事件），不是存储值；其余值精确匹配对应 mode。`EventFilter` 与 `count_events` 共用同一映射。
- `EventFilter` 使用与 `EventQuery` 相同的过滤字段（不含分页）；`count_events(filter)` 与 `query_events` 共享同一 SQL 条件（评审阻塞 9，MCP-05/`count_events` 工具）；`EventPage.total` 用同一条件计数（事件上限 1 万，成本可接受）。
- 事件详情按 `id`；不存在返回 `EVENT_NOT_FOUND`。
- 事件删除：`clear_events(filter)` 事务删除匹配行；清空事件不影响规则/场景/MCP 状态；MCP 清空必须提供 `all:true` 或至少一个过滤条件（防误清）。

### 1.4 脱敏、raw 模式与 MCP 安全投影（REC-05，评审阻塞 10）

`Redactor` 规则来源：全局设置 + `MockService.redaction` 追加：

- **Headers**：内置默认列表（大小写不敏感）`authorization, proxy-authorization, cookie, set-cookie, x-api-key, x-auth-token` **始终生效**；服务 `redaction.headers` 为 `Some(list)` 时只做追加（不能移除内置默认）；按有序 `HeaderEntry[]` **逐项**掩码，名称大小写不敏感、存在值时替换为 `***`、保留头名/重复项/顺序；`response_headers` 同样处理（多个 Set-Cookie 逐项脱敏）。
- **Body**：JSON 路径 `$.a.b[0].c`（对象键与数组下标；非法路径保存校验失败）匹配值替换 `"***"`；正则替换（`pattern` 或 `pattern=>replacement`，默认 `***`）；非 JSON 不执行路径规则；base64+charset 文本先按 charset 解码再脱敏并回编码（解码失败 → omitted）。
- **执行时机**：唯一在 `EventService::capture` 入队前执行（§1.2）；代理日志独立使用 Redactor 的 header/secret 掩码（不记录 body）；录制转规则先经 `mcp_safe_view` 使用事件中的脱敏副本（REC-03/05），重复头保持有序/重复结构，不得压平成 map。
- **raw 模式**：全局 `redaction.rawMode` 默认 false；开启需 UI 明确警告 + 二次确认，写入设置时要求 `rawModeAcknowledged=true` 并记录时间/来源；服务级 `raw_mode` 的生效规则：effective raw = 全局 `redaction.rawMode`（必须已确认）且服务 `raw_mode != Some(false)`；`None` 继承全局，`Some(true)` 仍要求全局开启，`Some(false)` 可关闭该服务的 raw。开启时存储事件保留原始 headers/body（受 maxBodyBytes 截断），`redacted=false` 并在 UI 显著标记；事件始终不包含 Nacos/KeyRef secret（这些从设计上不进入事件）。
- **MCP 安全投影（M1 不支持 MCP 读 raw）**：
  - `query_events`/`get_event`/`count_events` 经 MCP 调用时，一律返回 `EventService::mcp_safe_view(event)`，**无论全局 rawMode 是否开启**：
    - 始终对有序 headers 列表逐项重新应用内置默认敏感头脱敏（头名大小写不敏感；保留重复项与顺序），再按服务配置追加规则；
    - 若存储事件 `redacted=true`：返回已脱敏 body（再跑一次幂等脱敏）；
    - 若存储事件 `redacted=false`（raw 模式存储）：**body 置 null、`*_omitted=true`、`redacted=true`**，不返回原始秘密；保留状态/规则/耗时/错误等可观测字段；`*_body_charset/encoding` 保留。
  - M1 不提供 `allowRaw`/任何绕过参数；`export_events` 同样使用安全投影。
  - `console.log`/日志/错误消息继续经 `redact_text`；Nacos/KeyRef secret 永不经事件/工具返回。
- **测试**：rawMode 开启后，事件/UI 可见标记但 MCP `query_events`/`get_event` 不含明文 body/敏感头；关闭 raw 时同样；导出事件无 raw。

### 1.5 录制转规则 / 应用到响应集（REC-02/03）

- `mode=record` 命中规则时：转发真实上游并原样返回；事件 `is_recording=true`（候选录制结果；响应体/头按 §1.1 捕获编码，非 UTF-8/二进制使用 base64+charset，受事件大小限制）。
- `ControlService::event_to_rule(input)`：
  ```rust
  pub struct EventToRuleInput {
      pub event_id: String,
      pub service_id: Option<String>,       // 默认事件服务
      pub scenario_id: Option<String>,      // 默认事件场景或 default
      pub target: EventRuleTarget,          // NewRule { name, url_pattern?, method?, priority? } | Variant { rule_id, variant_name }
      pub confirm_truncated: bool,          // 默认 false
  }
  ```
  1. 加载事件并先经 **安全投影** `mcp_safe_view`（§1.4）：headers 重新脱敏；raw 存储事件 body 置空/omitted，禁止把 raw 明文写入规则/响应集。必须为 inbound 且有完整响应（`response_status`/body）；`response_body_omitted=true` 时无论 `confirm_truncated` 为何均拒绝（`EVENT_BODY_TRUNCATED` details `omitted=true`，提示关闭 raw 模式重新录制）；`response_body_truncated=true` 且 `confirm_truncated=false` → `EVENT_BODY_TRUNCATED`（避免静默不完整回放）；
  2. 用事件的 `url/path`（默认 path）、method 创建匹配；默认 `source=recorded`；`mode=mock`、`enabled=true`（新规则）或保持目标规则其他设置（应用到变体时保留 delay/fault/conditions/priority）；
  3. **保留编码、charset 与重复头（评审轮次 2 第 5 项）**：将事件 status/有序 headers/body 转为 `MockResponseSpec`：
     - `response_body_encoding=base64` → `body_encoding=base64`、`body=原base64`、`charset=response_body_charset`（如 GBK/GB18030，可 null）；重建的字节与录制字节完全一致；
     - `response_body_encoding=text` → `body_encoding=text`、`body=事件文本`、`charset=response_body_charset.unwrap_or(Utf8)`；
     - 从有序 `response_headers` 提取 `Content-Type` 放入 `content_type`（保留 `charset=GBK` 等参数；取第一个 Content-Type，若重复且值不一致则 warning/校验）；过滤 hop-by-hop/Content-Length/Transfer-Encoding/Connection 声明头后，将其余头**按原顺序、保留重复项**写入 `MockResponseSpec.headers`（例如多个 `Set-Cookie` 绝不合并）；
     - 校验 contentType charset 与 `charset` 一致（不一致按 01 §2.3 `INVALID_RESPONSE`，但录制事件按 §1.1 应已一致/可推导）；`charset=None` 仅当事件 charset null 且 contentType 无 charset 时按 Profile 默认；
  4. 返回预览（不写库）或在 `apply=true` 时通过 ControlService 写入并刷新 snapshot；重复匹配条件不再拒绝保存（合并 v0.5），保存后由冲突分析提示；
  5. 响应变体应用：写入/替换指定变体的 `response`，保留规则其他字段，立即刷新。
- **端到端要求**：`Content-Type: application/xml;charset=GBK` 的录制事件 → 转规则 → 停上游回放，响应头 charset、实际 GBK 字节、状态码与原响应一致（06 `T-REC-03` / AC-15）；GB18030 同理；重复 `Set-Cookie` 录制→转规则→回放保持数量、顺序和值等价（06 `T-REC-03`）。
- 录制事件与普通事件一样受保留策略；需要长期回放应在清理前转规则或导出（M1 不做独立录制库）。

### 1.6 事件导出（REC-07，P1）

- `ControlService::export_events(ExportEventsInput) -> ExportEventsResult`；MCP 工具 `export_events`（P1）；UI 网络监控页导出按钮（P1）。输入：`EventFilter` + `limit?`（默认 1000，最大 10000）+ `cursor?`；输出稳定 JSON envelope：
  ```json
  {"schemaVersion":1,"exportedAt":"<epochMs>","count":2,"nextCursor":null,"items":[RequestEvent...]}
  ```
- 排序固定 `created_at_ms DESC, id DESC`；按同一 `EventFilter` 过滤；超过 limit 返回 `nextCursor`；非法过滤/limit 报 `EVENT_QUERY_INVALID`。
- **始终安全投影**：每项通过 `mcp_safe_view`（§1.4）导出——已脱敏事件保留脱敏副本，raw 模式存储的事件 body 省略（`omitted=true, redacted=true`）；不提供 raw 导出选项；Nacos/KeyRef secret 永不出现。因此无论 rawMode 开关，导出文件均无明文敏感数据。
- 导出不落盘（返回内容给调用方/UI 下载）；调用方自行保存时 UI 以 0600 权限创建文件（00 §3.3）。P1 未完成时在交付说明标注延期，不影响 P0 验收。

## 2. 场景管理（SCN-01~04）

- 模型/约束见 01 §2.2；默认场景 `id="scn:<service_id>:default"`、`name="default"`、`is_default=true`，服务创建事务中自动创建并激活。
- **唯一激活**：`activate_scenario(service_id, scenario_id)` 在一个 SQLite 事务中把该服务所有场景 `is_active=0`，目标置 1；校验目标属于该服务；成功后 RuleService 重建 snapshot（只保留激活场景规则）并广播 `ScenarioChanged`；切换后新请求立即使用新快照，进行中请求继续旧快照。
- **创建/重命名**：同服务 name 唯一；禁止把非 default 改名为 `default`；default 不可重命名/删除（`DEFAULT_SCENARIO_IMMUTABLE`）。
- **删除**：
  ```rust
  pub enum ScenarioDeletePolicy { RejectIfNotEmpty, DeleteRules, MoveRulesTo { target_scenario_id: String } }
  ```
  - 默认 `RejectIfNotEmpty`：有规则返回 `SCENARIO_NOT_EMPTY`，details 含规则数量；`DeleteRules` 先删规则；`MoveRulesTo` 目标必须同服务且非自身，事务内改 `scenario_id`；
  - 删除激活场景：要求 `activate_default=true`（或事务自动回退 default 并返回 `fallback_to_default=true`；设计采用**要求显式确认**，未确认返回 `SCENARIO_ACTIVE_DELETE_REQUIRES_FALLBACK`；UI 预览并勾选后传 `activate_default=true`，事务先激活 default 再删）；
  - 删除前 UI/MCP `preview_delete_scenario`（或 delete 的 `dryRun=true`）返回影响规则数/是否激活/回退目标。
- **复制场景（SCN-04 P1；MCP-03 P0 要求可复制）**：控制层与 MCP 工具 `clone_scenario(source_scenario_id, name, include_rules=true)` **P0 实现**（满足 MCP-03“场景列表/创建/激活/复制”）；桌面 UI 的复制入口为 P1，未完成时交付说明列为 P1 例外。事务深复制规则/变体（新 id，保留 match/priority/mode/fault/conditions/response/source，生成新 `created_at_ms`）；**建立 `oldVariantId -> newVariantId` 映射，若源规则 `selectedVariantId` 在映射中则新规则重映射到新 id，否则置 null（源未选中/找不到对应变体不得保留悬挂旧 id）；`include_rules=false` 时新场景无规则且不携带 selectedVariantId**；不复制事件；名称冲突报 `SCENARIO_NAME_CONFLICT`；不复制 `requires_mode_choice` 的未确认状态（若源规则带标记，复制保留标记与 disabled，不自动启用）。
- **按 Header 覆盖场景（SCN-03 P1）**：设置项固定为 `scenarioOverride: { enabled: false, headerName: "X-Mock-Scenario" }`（SettingsService 默认值，见 00 §3.5）；默认关闭。开启时请求头存在且非空则用于本次匹配（只影响该请求，不改变持久化 active）；不存在的场景名返回 400 `SCENARIO_NOT_FOUND` 并记事件；该控制头默认不转发上游（在 hop-by-hop/内部控制头剔除列表中）；并发请求各自独立。**P1 未实现时设置保持/忽略为关闭并在交付说明标注延期，不默认开启，也不静默改变匹配语义。**

## 3. 导入导出（IMP-01~05）

### 3.1 YAML schema v1（`docs/design` 设计基线；M1 与未来 Server 共用）

文件结构（camelCase，严格字段校验，未知顶层/实体字段报错；禁止 secret 字段）：该 schema 不包含任何桌面专属字段/类型，未来 M3 Server 的 HTTP 管理面和 CLI 可直接复用同一 schema 与导入导出逻辑。

```yaml
schemaVersion: 1
kind: mockproxyrs.config
profiles:
  - key: bank-a
    name: 银行 A（合成样例）
    description: JSON + RSA 模板
    defaultCharset: utf-8
    callbacks: []                # P1；结构见 02 §8.2
    keyRefs:                     # 仅元数据；不含私钥/证书/密码，导入后需重新上传 secret
      - name: bank-a-signing-key
        keyType: pem_private_key
        algorithmHint: RSA_PKCS1_SHA256
nacosConnections:               # 仅非敏感连接信息；绝不导出 password/accessToken 值或本地 secretRef
  - key: local-nacos
    name: 本机隔离 Nacos
    serverAddr: http://<nacos-host>:8848/nacos
    namespace: mock-personal
    groupName: MOCK_PERSONAL
    environment: dev             # dev|test|prod|unknown
    authMode: username_password  # none|username_password|access_token
    username: nacos              # 非敏感；可省略
    passwordEnv: NACOS_PASSWORD  # 可选：环境变量名（非值）；与本地 secretRef 二选一；导入时若未设置则 warning
    accessTokenEnv: null         # authMode=access_token 时填环境变量名（非值）；与本地 accessToken secretRef 二选一
    tlsVerify: true
    timeoutMs: 3000
  - key: real-nacos
    name: 真实环境发现连接（仅用于 upstream 发现）
    serverAddr: http://<nacos-host>:8848/nacos
    namespace: dev-real
    groupName: DEFAULT_GROUP
    environment: dev
    authMode: username_password
    username: nacos
    passwordEnv: REAL_NACOS_PASSWORD
    tlsVerify: true
    timeoutMs: 3000
services:
  - key: bank-a-service          # 稳定业务键
    name: 银行 A 挡板
    listenAddr: 127.0.0.1:18081
    profileKey: bank-a           # 可选；引用 profiles.key
    upstream:
      type: fixed                 # none|fixed|nacos
      url: https://sandbox.bank-a.example
    tlsVerify: true
    connectTimeoutMs: 5000
    readTimeoutMs: 30000
    redaction:                    # 可选；服务级追加，不能削弱内置敏感头脱敏
      headers: []                 # 追加敏感头名；不写则沿用全局
      bodyJsonPaths: ["$.data.cardNo"]
      bodyRegexes: []
      rawMode: null               # null/false；true 仍需全局 raw 确认，服务不能单独开启
    nacosRegister:
      enabled: false
      connectionKey: local-nacos
      serviceName: order-service
      namespace: mock-personal
      group: MOCK_PERSONAL
      advertiseIp: 10.0.0.21
      metadata:
        mockproxy: "true"
      allowSharedTarget: false
    scenarios:
      - name: default
        isActive: true
        rules:
          - id: 7e7a...             # 稳定 ID；缺省则新建
            name: 查询余额
            match:
              type: path            # path|fullUrl|regex
              pattern: /api/balance
              method: POST
              conditions: {}        # P1；如 {headers: [...], query: [...]}
            priority: 10
            enabled: true
            mode: mock              # mock|forward|record|mock_and_record
            delayMs: 0
            fault: null             # 结构见 01
            response:
              kind: static          # static|script
              status: 200
              headers:
                - name: X-Bank-Code
                  value: "0000"
              contentType: application/json;charset=UTF-8
              charset: utf-8
              bodyEncoding: text
              body: '{"code":"0000"}'
            responseVariants:
              - id: v1
                name: 余额不足
                response:
                  kind: static
                  status: 200
                  headers: []
                  charset: utf-8
                  bodyEncoding: text
                  body: '{"code":"1001"}'
            selectedVariantId: null
            source: manual
      - name: 失败场景
        isActive: false
        rules: []
  # upstream 三态完整 schema（round-trip）：none；fixed+url；nacos+以下字段：
  # connectionKey, serviceName, namespace?, group?, healthyOnly?, cacheTtlMs?（示例见 order-service）
  - key: order-service
    name: 订单服务（Nacos 上游示例）
    listenAddr: 127.0.0.1:18082
    upstream:
      type: nacos
      connectionKey: real-nacos
      serviceName: order-service
      namespace: dev-real
      group: DEFAULT_GROUP
      healthyOnly: true
      cacheTtlMs: 5000
    tlsVerify: true
    connectTimeoutMs: 5000
    readTimeoutMs: 30000
    scenarios:
      - name: default
        isActive: true
        rules: []
```

- `match.type` 映射到内部 `is_regex/url_pattern`：非正则模式 `pattern` 含 `?` → `fullUrl`，否则 `path`；`regex` → `is_regex=true`。**语义说明**：path 匹配 `url.split('?')[0]`，fullUrl 匹配完整 `url`；当 URL 无 query 时 `path == fullUrl`，两种写法匹配等价；含 query 时由是否含 `?` 区分，不新增字段。导出时按 `is_regex` 与 `url_pattern` 是否含 `?` 推导 type，round-trip 稳定。测试覆盖无 query path/fullUrl 等价及含 query 的区分。
- **upstream union（IMP-01/02，评审阻塞 6）**：
  - `type: none` → `UpstreamConfig::None`
  - `type: fixed` + `url` → `Fixed { url }`（拒绝其他字段）
  - `type: nacos` → `Nacos { connection_key, service_name, namespace?, group?, healthy_only?, cache_ttl_ms? }`；YAML 导出使用 `connectionKey`（稳定业务键），导入时解析同文件或现有 `nacosConnections.key` → 内部 `connection_id`；找不到连接 → `IMPORT_VALIDATION_FAILED`（上游发现必须有连接）；`healthyOnly` 缺省 true、`cacheTtlMs` 缺省 5000，导出始终写全字段以保证 round-trip。
- **redaction**：`services[].redaction` 导出/导入 `headers?`、`bodyJsonPaths`、`bodyRegexes`、`rawMode?`；缺省 `None`/空；`rawMode=true` 导出时加 warning（不会自动开启全局 raw；导入后仍受全局确认约束）。
- **导出格式**：`export_config` 同时支持 `format: yaml`（默认）与 `format: json`（均 P0），导出/导入共用同一 schema、稳定排序与 secret 扫描；YAML 仍为默认可读格式（IMP-01/02）。
- 导出字段：`id`（规则/变体稳定 ID，用于 upsert）、`name`、`match`、`priority`、`enabled`、`mode`、`delayMs`、`conditions`、`fault`、`response`、`responseVariants`、`selectedVariantId`、`source`；不导出 `requiresModeChoice` 的内部占位值——若存在该标记规则，导出返回 `RULE_REQUIRES_MODE_CHOICE` 并列出规则，要求先选择 mode（避免在 YAML 中固化未确认语义）。
- Nacos 非敏感映射导出：`nacosConnections` 导出 `key/name/serverAddr/namespace/groupName/environment/authMode/username/passwordEnv/accessTokenEnv/tlsVerify/timeoutMs`（`passwordEnv`/`accessTokenEnv` 可省略或为 null 表示未设置）；`nacosRegister` 导出 `connectionKey/serviceName/namespace/group/advertiseIp/metadata/allowSharedTarget`；**绝不导出** `password`/`accessToken` 值、本地 `*_secret_ref`、token；导入时若连接不存在或缺少凭据，返回 `passwordRequired=true` 并在 `ImportReport.warnings` 列出待补凭据（如 `NACOS_CREDENTIALS_MISSING`，环境变量名可见，值不输出）、服务注册保持 disabled 直到补充凭据；若 YAML/JSON 含 `password`/`accessToken`/`token`/`secretRef` 等字段直接 `SECRET_FIELD_FORBIDDEN`。
- **导出 secret 扫描（评审阻塞 6）**：`export_config` 对所有字符串字段统一扫描：
  1. 规则/变体响应 `headers`、回调 `headers` 中名称命中内置敏感头（Authorization/Cookie/X-Api-Key/Set-Cookie 等）且值非空 → 导出值替换为 `***` 并给 `warning: SECRET_HEADER_REDACTED`（带 path）；
  2. 上游/回调 URL 以及 `nacosConnections[].serverAddr` 含 userinfo（`scheme://user:pass@host`）→ 拒绝导出 `SECRET_FIELD_FORBIDDEN`（要求先移除；给出 path，不输出值）；`NacosConnection.serverAddr` 保存校验也禁止 userinfo；
  3. 所有脚本/body/模板/callback body 中出现私钥 PEM 头、JWT（`eyJ...`）、`Bearer ` 后面 token、常见 AK/SK 模式 → 拒绝导出 `SECRET_FIELD_FORBIDDEN`（带 path，不输出匹配值）；
  4. 扫描 warning/error 均不得回显疑似 secret 的值。
  扫描仅降低误导出风险，不替代用户自查；默认响应 body 若是真实业务数据（如录制内容）不做自动脱敏，但导出事件历史本就不在配置导出范围。
- **导入格式**：`format: yaml | json` 均为 P0（IMP-02 明确要求 YAML/JSON）；JSON 使用与 YAML 完全相同的 camelCase schema、严格未知字段校验、相同 dry-run/校验/原子 apply/prune；解析入口分别为 `serde_yaml`/`serde_json`，错误映射 `IMPORT_PARSE_ERROR`。
- KeyRef 不导出 secret；Profile 导出 `keyRefs` 元数据（`name/keyType/algorithmHint/fingerprint`），密钥材料/密码字段禁入；导入时按 `(profileKey,name)` 创建或匹配 KeyRef 元数据，无 secret 时返回 `KEY_REF_SECRET_REQUIRED` warning，需在 UI/`upsert_key_ref` 重新上传 secret 后才能执行签名；脚本中的 `keyRef` 名称保持不变。
- 稳定排序：服务按 `key` 升序；场景 default 在前、其余按 name 升序；规则按 `(priority DESC, match.type, match.method, match.pattern, id)` 升序；变体按 `(name, id)` 升序；headers 保持用户在响应中的顺序（round-trip 稳定）；Nacos connections 按 key，profiles 按 key。

### 3.2 dry-run / apply / upsert / prune

```rust
pub enum ImportFormat { Yaml, Json } // 两者均 P0
pub struct ImportConfigInput {
    pub format: ImportFormat,        // yaml | json（同一 schema；默认 yaml）
    pub content: String,
    pub dry_run: bool,               // true 返回 plan 不写库
    pub prune: bool,                 // 默认 false
}
pub struct ImportReport {
    pub dry_run: bool,
    pub plan: ImportPlan,            // actions: create/update/unchanged/delete/warnings/errors
    pub applied: Option<ImportApplyResult>,
    pub warnings: Vec<ImportIssue>,
    pub errors: Vec<ImportIssue>,    // 有 error 时不得 apply
}
```

流程：

1. 解析（`serde_yaml` 或 `serde_json`，由 `format` 决定；版本 !==1 → `UNSUPPORTED_SCHEMA_VERSION`；未知字段/secret 字段 → 错误；解析错误定位行列 `IMPORT_PARSE_ERROR`）。JSON 与 YAML 共用同一 schema/校验/plan/apply 路径，不单独维护第二套 JSON 语义。
2. 全量校验：必填/引用（profileKey、connectionKey、scenario target、selectedVariantId）、正则/脚本语法（ScriptRuntimePool::validate，使用临时 runtime）、状态/头/charset/base64/conditions/fault；重复匹配条件（同服务+场景）和 YAML 内部 ID/key 冲突 → `IMPORT_VALIDATION_FAILED`/`IMPORT_CONFLICT`，逐条给出路径（如 `services[0].scenarios[1].rules[2].match.pattern` / `services[0].upstream.connectionKey` / `nacosConnections[0].passwordEnv`）。
3. 计算 `ImportPlan`：
   - service 按 `key` upsert（新 key 生成新内部 id；已有 key 更新）；
   - scenario 按 `(serviceKey,name)`；default 必须存在（缺失自动创建默认场景或报错？设计：缺省自动创建 default；显式 default 校验 isDefault 一致）；
   - rule 按 `id`（若提供且存在且属于同一服务/场景则 update；若 id 存在但服务不同报冲突；无 id 则 create）；若同匹配条件已存在且不是同一 id → 冲突错误（避免静默覆盖）；
   - variant 按 `id`（存在且属于该规则 update；否则 create；`selectedVariantId` 校验归属）；
   - `prune=true`：仅删除导入服务中未出现的规则/响应变体（以及未出现的非 default 场景？设计：删除导入服务内未出现的非 default 场景及其规则？为安全，prune 仅删未出现的规则/变体，场景不自动删（除非显式 `pruneScenarios` P1）；文档明确范围）；未导入的服务不删除；
   - 预览返回每个实体的 action 和字段 diff 摘要（不返回秘密）；报告包含 `passwordRequired`/`keyRefSecretRequired`（仅布尔/路径/环境变量名）。
- **apply 约束**：`UpstreamConfig::Nacos` 引用解析后的 connection 必须存在；`nacosConnections` upsert 不得删除被服务引用的连接（冲突 `IMPORT_CONFLICT`）；`redaction`、`authMode`/`username`/`passwordEnv`/`accessTokenEnv` 与设备无关可 round-trip，本地 secretRef 不属于导出数据。
4. `dry_run=true` 结束；否则 `MockRepository::apply_import_plan` 单事务应用；失败回滚并返回错误（无半应用）；成功后 `RuleService` 刷新受影响服务 snapshot，`ServiceRuntimeManager` 热更新配置/触发 Nacos reconcile；运行时错误（如端口 bind）在各服务状态/报告中列出，不回滚 DB 事务。
5. 报告包含 apply 后的 warnings（如 Nacos 连接缺凭据、KeyRef 需补 secret、legacy duplicate 等）。

### 3.3 HAR 导入（IMP-04 P1）

- 输入 HAR JSON（`log.entries[]`）：取 `request.method/url/headers/postData.text|params`、`response.status/headers/content.text|encoding`；生成候选 `RuleDraft`（默认 path 精确匹配、method、MockResponseSpec 静态响应）；响应 `content.encoding=base64` 时 bodyEncoding=base64；若响应 `Content-Type` 带 GBK/GB18030 或 `content.text` 非 UTF-8，按 base64+charset 保留字节（与 §1.1 同一编码规则），否则 text+utf-8；Content-Type（含 charset）放入 `response.contentType`；跳过/脱敏 Authorization/Cookie/Set-Cookie；过滤 `Content-Encoding` 与实际 body 不一致的项并给 warning。
- 返回 `HarPreview`（可勾选条目、选择目标服务/场景/覆盖策略）；确认后转成 `ImportPlan` 走同一 apply 流程（source=`har`，不静默覆盖同匹配规则；冲突报 `IMPORT_CONFLICT` 或需显式覆盖）。
- 不支持 HAR 中 WebSocket/流式事件；非 HTTP 条目跳过并列 warning。

## 4. NFR 与验收对应

- NFR-DATA-01：事件默认 7 天/10000 条、体捕获 1 MiB、请求 10 MiB、响应 50 MiB；事件保留/截断标记见 §1；清空事件不影响规则。
- AC-02/03/06/07/15 的事件、录制、脱敏、导入导出、银行回调验收见 06 测试映射。

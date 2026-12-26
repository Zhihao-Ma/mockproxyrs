# 02 代理运行时、脚本与银行类 Profile 设计

版本：v0.3（2026-12-21，评审轮次 2 修订）

本文定义 M1 的请求处理链路、响应保真、上游转发、故障注入、脚本并发隔离、原始字节/密码学 host API、银行 Profile/KeyRef/SecretStore 与基础回调（P1）。数据库模型见 01，事件与导入导出见 03，Nacos 发现见 04。

## 1. 代理运行时结构

`ProxyServer` 拆成「绑定」与「运行时」：

```rust
pub struct BoundProxyServer {
    pub bound_addr: SocketAddr,
    pub shutdown: watch::Sender<bool>,
    pub join: JoinHandle<()>,
}

pub struct ProxyRuntime {
    pub service_id: String,
    pub config: Arc<RuntimeConfig>,              // 服务配置/超时/TLS/profile/redaction
    pub snapshot: Arc<RwLock<Arc<RuleSnapshot>>>, // 规则快照（写锁内 CAS 替换 Arc，请求开始时 clone）
    pub upstream: Arc<UpstreamClient>,           // rustls 纯 Rust TLS policy 缓存
    pub scripts: Arc<ScriptRuntimePool>,
    pub events: Arc<EventService>,               // 只暴露 capture/EventSink（唯一脱敏/截断/入队点）
    pub profiles: Arc<ProfileService>,
    pub nacos_discovery: Option<Arc<NacosDiscovery>>,
}

// 先 bind，成功后再由 ServiceRuntimeManager 置 Running 并注册 Nacos
pub async fn bind_proxy(
    cfg: Arc<RuntimeConfig>,
    snapshot: Arc<RuleSnapshot>,
    deps: ProxyDeps,
) -> Result<BoundProxyServer>;
```

`RuntimeConfig` 包含 `service_id/key/name/listen_addr`、`upstream`、`tls_verify`、`connect_timeout_ms`、`read_timeout_ms`、`profile_id`、`redaction`、全局限制副本。运行中上游/TLS/超时/profile/脱敏变化通过 `ServiceRuntimeManager` 替换 `Arc<RuntimeConfig>`（用 `RwLock<Arc<RuntimeConfig>>`，每个请求开始时 clone Arc）；规则/场景变化只替换 `Arc<RuleSnapshot>`（同样 `RwLock<Arc<...>>` 内短锁替换）。

## 2. 请求处理链路

按以下固定顺序执行（每步失败都记录事件，除非连接在解析前已断开）：

1. **连接接受**：hyper HTTP/1.1；生成 `request_id = Uuid::new_v4()`；启动计时。
2. **请求采集**：读取请求行/方法/原始 URI；采集 headers 为 `BTreeMap<String, Vec<String>>`（保留重复头）；读取 body（有上限 `request.maxBytes`，默认 10 MiB）为 `Bytes`。
3. **请求体大小**：超限立即返回 413 `BODY_TOO_LARGE` 结构化错误并记录事件（不匹配规则、不读上游）。
4. **原始上下文构造**：保留 `raw_body: Bytes`，派生 `body_text`（按 Content-Type charset 或 UTF-8 lossy 显示）、`query`（percent-decode）、`path`。
5. **匹配**：取 `snapshot = runtime.snapshot.load_full()`；`matcher::match_request(method, url, &headers, &query, &snapshot)`（01 §6）；得到 `MatchResult`（rule + tier + reason）。
6. **规则生效判断**：只有 snapshot 内启用且 active scenario 的规则会命中；无命中 → 按 upstream 执行 `forward`（有 upstream）或 404 `NO_ROUTE`（无 upstream）。
7. **延迟**：命中规则 `delay_ms` 先 sleep（Mock/Forward/Record/MockAndRecord/故障均生效；可用测试时钟）；客户端断开时尽快中止（`tokio::select` 连接关闭可选；M1 至少不阻塞其他请求）。
8. **故障注入**：若规则 `fault` 存在，执行 `fault::execute`（§5）；故障优先于正常响应/上游；记录 `fault_type` 与事件。
9. **模式分支**：
   - `mock`：解析生效响应（`effective_response`：选中变体或默认）+ 脚本/静态构建（§3）；不访问上游。
   - `forward`：调用上游（§4），原样返回真实响应；事件记录 `forwarded=true`。
   - `record`：同 forward 请求真实上游并原样返回；事件 `is_recording=true`，保存可转规则的完整响应副本（受大小/脱敏限制）；非 UTF-8/二进制响应按 base64+charset 保留原始字节。
   - `mock_and_record`：先按 mock 构建客户端响应（静态/脚本），再同步转发真实上游并记录真实响应；客户端仍收到 Mock 响应，上游无配置或转发失败时也返回 Mock（事件记录 `NO_ROUTE`/`UPSTREAM_*`）。事件标记 `mode=mock_and_record`、`is_mock=true`、`forwarded=true`、`is_recording=true`；`response_*` 保存真实上游响应（供查看/`convert_event_to_rule`，`response_source=upstream|error`）。
   - 无命中但有 upstream：等价 `forward`；无命中且无 upstream：404。
10. **返回响应**：按 §3 构建/发送，服务器管理 framing；记录最终响应头/体摘要；上游响应先剔除 hop-by-hop 响应头。
11. **事件**：组装 `EventDraft`（含原始 body 字节、解析出的 request/response charset、match_reason/unmatched_reason），同步交给 `EventService::capture`；**由 capture 在入队前唯一完成脱敏、截断/省略与有界入队**（不 await 持久化/推送，代理主链路不执行第二次 Redactor）；记录结构化日志（含 request_id，不含秘密）；若需要回调（P1）异步触发，不阻塞响应。

> 重要：读完整请求体后再匹配是 M1 既有约束（流式不在 M1），但请求体上限保证内存有界；响应也整体缓冲并受 `response.maxBytes`（默认 50 MiB）限制。

## 3. 结构化响应与 framing（RSP-01/06/07）

### 3.1 静态响应与统一 charset 解析

1. 取出 `MockResponseSpec`；校验已在保存时完成；运行时再做防御校验（不 panic）。
2. **统一解析 `(effectiveStatusCode, effectiveContentType, effectiveCharset)`**（与 01 §2.3 一致）：
   - 最终状态码必须为 **200~599**；语法范围 100~599 中 1xx 为 interim response，M1 单响应模型不能表达“1xx + 最终响应”，保存/脚本返回 1xx 一律 `INVALID_RESPONSE`（与 RSP-01 对齐说明见 §3.4）；`204/304` 不允许非空 body，保存拒绝，旧数据运行时忽略 body 并事件警告。
   - `contentType` 内的 `charset=` 先解析并规范化（只接受 `utf-8|gbk|gb18030`；`UTF8`/`GB2312` 别名规范化）；若与显式 `charset` 同时存在且不一致 → `INVALID_RESPONSE`，绝不发送声明 GBK 实际 UTF-8 的响应。
   - 有效 charset 优先级：`contentType` charset → 显式 `charset` → 所属 `Profile.defaultCharset` → `utf-8`。
   - 文本响应：若 `contentType` 非 None 且未带 charset，发送时追加 `; charset=<规范值>`；`contentType=None` 时默认 `application/json;charset=<UTF-8|GBK|GB18030>`（UTF-8 保持旧兼容写法 `UTF-8`）。
   - 原始字节响应（`bodyEncoding=base64`）：不重编码、不追加 charset；若 contentType 自带 charset 原样发送；显式 charset 与 contentType charset 冲突仍拒绝。
   - 脚本返回 `contentType`/`charset` 与静态响应走同一解析器；headers 内 `content-type` 归一化到 `contentType`，冲突报 `INVALID_HEADER`/`INVALID_RESPONSE` 并返回 500。
3. 计算 body 字节：
   - `body_encoding=Text`：按 `effectiveCharset` 严格 encode（`encoding_rs`；存在不可映射字符 → 500 `INVALID_RESPONSE` 并记事件，不做静默替换）。
   - `Base64`：严格 base64 decode；非法返回 500 `INVALID_BASE64`。
4. 组装响应头：先写 `headers`（保持顺序、允许重复如 Set-Cookie），保存/运行时拒绝保留头与非法值（CR/LF/NUL/其他 C0 控制字符，HTAB 除外）；设置规范化后的 `Content-Type`；不写 `Transfer-Encoding`，不写 `Content-Length`（交给 hyper 根据 `Full<Bytes>` 自动计算）。
5. `HEAD`：命中规则仍按 GET/对应响应计算 headers/Content-Length，但不发送 body（等效 body 字节数保留在 Content-Length，除状态/规则明确无 body）；使用显式构建空 body + 手动 Content-Length 并测试。
6. `OPTIONS`：正常走方法与规则匹配；无规则按转发/404；不自动注入 CORS 头（用户可在 headers 配置）。

### 3.2 脚本响应

- 运行脚本得到 `ScriptResponse { status, headers, content_type?, charset?, body: Bytes | text }`；归一规则：
  1. 返回非对象或无 `status` 的对象：视为简写响应，body 为字符串原样或对象 JSON.stringify，status=规则响应默认 status，headers/content_type/charset 取规则 `MockResponseSpec` 的默认元数据（保持旧行为：旧规则默认 200 + JSON UTF-8）。
  2. 返回含 `status` 的对象：完整响应；未提供的 `headers/content_type/charset` 用规则默认元数据并走 §3.1 统一解析；`bodyBase64` 存在时作为原始字节，优先级高于 `body`；`body` 非字符串时按旧逻辑 stringify（对象 JSON）。
  3. 状态码 200~599（1xx 拒绝 `INVALID_RESPONSE`）；非法报 `SCRIPT_ERROR`/`INVALID_RESPONSE` → 500。
- 脚本返回 headers 也必须过滤保留头并拒绝非法 header/Header 值（错误 500 `INVALID_HEADER`，事件含 script error）；**旧脚本在 `headers` 中返回 `content-type` 时归一化到 `content_type`**（若同时显式返回 `contentType` 且值不一致则报 `INVALID_HEADER`/`INVALID_RESPONSE`）；`headers` 接受对象或 `[{name,value}]`（重复头）两种形态，内部统一规范化。
- 脚本返回字符串 body + `contentType` 无 charset 时，由 §3.1 解析器追加有效 charset（包括 `Profile.defaultCharset`）；脚本返回 `bodyBase64` 时原样发送，不重新编码或追加 charset。

### 3.3 字节与字符集

- 新增 `encoding_rs` 依赖（纯 Rust）。`Charset::Utf8/Gbk/Gb18030` 对应 `UTF_8/GBK/GB18030`；响应字节返回原样，不做换行/JSON 重排。
- 请求体 `request.body`（JS 兼容字段）仍为按 UTF-8 lossy 文本；为签名/验签提供 `request.bodyBase64`（精确原始字节）与 `request.charset`（从 `Content-Type` 解析，未知/不支持时 null）。脚本用 `crypto.decodeCharset({data: request.bodyBase64, dataEncoding:"base64", charset:"gbk"})` 严格解码；用 `crypto.encodeCharset(...)` 将构造的 XML/字段编码为 GBK/GB18030 原始字节，再对 base64 字节做 HMAC/加密/签名。
- **字符集 API 约定**：`decodeCharset` 严格解码，非法/不可映射字节报 `CRYPTO_FAILED`（不静默替换）；`encodeCharset` 遇不可映射字符报 `CRYPTO_FAILED`。文本经“解码→修改→编码”只有在原字节是该字符集合法表示时才能往返等价；签名/验签/加解密必须直接使用原始字节或重新编码后的字节，禁止经 UTF-8 字符串隐式转换。
- 事件/日志展示才做解码；转发/验签/回包使用原始字节。事件捕获层保存 `request_body_charset/response_body_charset`；非 UTF-8/二进制 body 优先按 base64 + charset 保存（03 §1.1/§1.5）。
- `Profile.defaultCharset` 的生效位置就是本节/§3.1 的响应有效 charset 缺省来源；不会覆盖 Content-Type 或显式 `MockResponseSpec.charset`。

### 3.4 错误响应 schema

所有代理生成的错误（非用户 Mock 响应、非上游直接响应）统一：

```json
{
  "code": 504,
  "error": "UPSTREAM_TIMEOUT",
  "message": "Upstream request timed out after 30000ms",
  "requestId": "uuid"
}
```

- `code` 为 HTTP 状态码（兼容旧数值字段），`error` 为稳定错误码字符串，`message` 可读且不含密钥/Token，`requestId` 可查事件；可选 `details` 对象（不包含敏感数据）。`Content-Type: application/json;charset=UTF-8`。
- 映射：无路由/无上游且无命中 → **404 `NO_ROUTE`**；请求体超限 → **413 `BODY_TOO_LARGE`**；上游 DNS/连接失败/TLS 校验失败 → **502 `UPSTREAM_UNREACHABLE`**；上游超时 → **504 `UPSTREAM_TIMEOUT`**；上游响应超上限 → **502 `UPSTREAM_RESPONSE_TOO_LARGE`**；Nacos 无真实实例 → **503 `NACOS_NO_UPSTREAM_INSTANCE`**；Nacos 不可用且无缓存/失败且超过 stale → **503 `NACOS_UPSTREAM_UNAVAILABLE`**；脚本错误/超时/无效响应 → **500 `SCRIPT_ERROR`/`SCRIPT_TIMEOUT`/`INVALID_RESPONSE`**；内部错误 → **500 `INTERNAL_ERROR`**；任务队列满 → **503 `SCRIPT_BUSY`**；crypto 参数/编码错误 → 500 `INVALID_ARGUMENT`；**RSP-10 密钥/算法错误映射（评审轮次 2 非阻塞）**：`KEY_REF_NOT_FOUND`、`SECRET_NOT_FOUND`、`UNSUPPORTED_ALGORITHM`、`CRYPTO_FAILED`、`INVALID_PKCS12`/`UNSUPPORTED_KEY_FORMAT` 全部映射为**结构化 500 代理错误体**（`{code:500,error:<稳定错误码>,message,requestId}`；不包含密钥材料/口令/内部路径）；对应事件 `error_code` 记录稳定错误码、`error_message` 为可读摘要（无密钥），`response_source=error`；脚本捕获/未捕获路径均不得把密钥或原始明文写入错误体/日志/事件。不再出现“上游失败返回 500”或“上游失败回退 Mock”的旧行为。
- **RSP-01 的 100–599 范围对齐说明**：`status` 字段语法校验允许 100–599，但 HTTP/1.1 的 1xx 是 interim 响应，M1 单响应模型不支持“先发 1xx 再发最终响应”；因此 1xx 作为最终响应保存/运行时明确拒绝 `INVALID_RESPONSE`，实际可发送最终状态为 200–599（含 204/304 空 body 约束）。该限制写入 UI/工具说明与测试；未来若支持 1xx interim 另行设计多响应模型。

## 4. 上游转发（UP-01~06）

### 4.1 URL 拼接

使用 `url::Url`（新增 `url` 依赖）解析固定 upstream 或 Nacos 实例构造的 base：

- 固定 upstream 允许 `http://host[:port][/base]` 或 `https://...`；拒绝带 query/fragment 的 base（验证错误）；保留 base path。
- 拼接：`base_path.trim_end_matches('/') + incoming_path`，若结果为空则 `/`；incoming 的 query 原样接在 `?` 后；保留 percent-encoding，不重复编码；例如 base `http://h/api` + `/users?x=1` → `http://h/api/users?x=1`；base `http://h/` + `/users` → `http://h/users`。
- `Host` 设为上游 URL 的 host[:port]；不转发原始 Host（避免虚拟主机/签名问题；若未来需要保留原始 Host 可配置，M1 不做）。

### 4.2 Header 处理

- 请求方向删除 hop-by-hop 及 `Connection` 列表声明的头：`connection`, `keep-alive`, `proxy-authenticate`, `proxy-authorization`, `te`, `trailer`, `transfer-encoding`, `upgrade`；不转发 `Content-Length`（由 hyper 重新计算）。
- **响应方向也必须剔除 hop-by-hop 响应头**：从上游响应头移除上述 hop-by-hop 集合与 `Connection` 头中声明的头，再移除 `Content-Length`（由 hyper 根据实际 body 重新计算）；保留端到端头（Content-Type/Content-Encoding/自定义签名头等）。否则将上游 framing 头透传给客户端造成响应走私/分帧错误。
- 保留端到端头（Authorization/Cookie/自定义签名头等）；保留重复头；`X-Forwarded-For/Proto/Host` 仅 P1 配置开启时追加。
- 请求体用已读 `Bytes` 的 `Full` 重建；`Host` 按上游设置；请求方法/路径/query 原样。
- Mock/脚本响应头同样拒绝/过滤保留头与非法字符（CR/LF/NUL/其他 C0 控制字符，HTAB 除外）；`Set-Cookie` 等重复头保持顺序。

### 4.3 TLS、超时与大小

- **纯 Rust TLS**：`UpstreamClient` 改用 `rustls` + `tokio-rustls`（workspace 已有版本族；新增 `hyper-rustls` 或自建 hyper connector）+ `webpki-roots` 根证书，不再使用 `native-tls`/`hyper-tls`/系统 OpenSSL。按服务 TLS policy 缓存（keyed by `verify: bool`）；默认 `tls_verify=true` 校验证书链与主机名；为 false 时显式使用接受任意证书的 verifier 并在 UI/配置警示。M1 不做客户端证书/mTLS。
- 连接超时：用 `tokio::time::timeout(connect_timeout_ms)` 包住请求发送/建连；总读取超时：用 `read_timeout_ms` 包住响应 body 采集（避免半开连接永久占用）；超时映射 504。
- 请求读取受 `request.maxBytes`（413）；响应采集使用有界流式收集（逐帧检查累计字节 ≤ `response.maxBytes`；超限丢弃连接/返回 502 `UPSTREAM_RESPONSE_TOO_LARGE`）；即使 hyper 是 `Incoming`，也需用 `Limited`/手动帧收集，不能无界 `collect`。
- 响应 gzip/deflate：透传返回原始字节和原 `Content-Encoding`；事件预览需要解码时用正确 gzip/zlib 解码并标记，解码失败保留原 body 截断/标记；不能把解码后的 body 当作真实响应发送。
- 上游响应返回前按 §4.2 剔除 hop-by-hop/连接级头；1xx 上游 interim 响应由 hyper 处理，不进入 MockResponseSpec 流程；最终上游响应可为 2xx–5xx。

### 4.4 Nacos 上游

- `UpstreamConfig::Nacos` 由 `NacosDiscovery` 解析为 `UpstreamTarget { scheme: http|https, host, port, instanceId }`；见 04 §5。
- 每次请求可以选择新实例（缓存 TTL 内轮询）；若连接失败且存在其他候选，可重试下一个候选一次（仅连接错误，不重试超时/已发送 body 的失败；防止重复副作用）；事件记录 `upstream_address`。
- 绝不选择 `metadata.mockproxy=true` 或自身 `ip:port` 的实例；选择后仍做最终自排除断言；**查询成功但过滤后为空**（含只有自身/mock 实例）立即 503 `NACOS_NO_UPSTREAM_INSTANCE` 且不使用 stale；**查询失败**仅在缓存非空且未超 `stale_max_ms` 时使用 stale（事件 warning `NACOS_STALE_CACHE`），否则 503 `NACOS_UPSTREAM_UNAVAILABLE`（详见 04 §6）。

## 5. 故障注入（RSP-04/05）

`FaultConfig` 见 01；执行优先级：规则 `delay_ms` 后、正常响应/上游前（字段类型决定）：

| 类型 | P | 行为 | 事件 |
|---|---|---|---|
| `StatusError` | P0 | 返回配置的 status/headers/content-type/charset/body（结构化响应，同样过滤保留头）；不访问上游 | `fault_type=status_error`, `response_source=fault` |
| `Timeout` | P0 | 等待 `delay_ms` 后**不写 HTTP 响应直接断开连接**（调用方观察超时/连接中断；用自定义 `Body` 首帧返回错误或服务返回连接错误实现；确保连接关闭而非发送 200） | `fault_type=timeout`, `error_code=FAULT_TIMEOUT` |
| `ConnectionReset` | P0 | 可选的 `delay_ms` 后立即关闭连接，不发任何字节 | `fault_type=connection_reset` |
| `Malformed` | P1 | 返回声明的 Content-Type 与非合法 JSON/XML body | `fault_type=malformed` |
| `Truncated` | P1 | 声明 `Content-Length > 实际发送字节` 后关闭连接 | `fault_type=truncated` |

- 实现注意：hyper 1 的 `service_fn` 需返回 `Result<Response<ProxyBody>, Infallible/ProxyError>`；用自定义 `ProxyBody` 类型支持 `Full<Bytes>` 与 `Body::Error` 两种状态；`Timeout`/`ConnectionReset` 走 `Body` error 或返回连接错误，并在测试中确认客户端看到超时/EOF/连接重置而非完整响应。
- 故障不影响其他并发请求/进程；故障执行前/后均记录事件（`fault_type`）。故障优先级高于 mock/forward/record/mock_and_record（mock_and_record 故障时同样不转发/不返回 Mock）；`StatusError` 与普通结构化响应共用构建器。

## 6. 脚本运行时与并发隔离（RSP-03）

### 6.1 Runtime 池

```rust
pub struct ScriptRuntimePool {
    workers: Mutex<Vec<ScriptWorker>>,       // 空闲 worker
    permits: Semaphore,                      // 最大并发 = script.poolSize（默认 min(4,cpu)）
    config: ScriptPoolConfig,                // timeout=1000ms、queueTimeout=1000ms、memory=16MiB、stack=1MiB
}
struct ScriptWorker { runtime: rquickjs::Runtime }

impl ScriptRuntimePool {
    pub async fn execute(&self, req: RequestContext, script: String, ctx: ScriptHostContext) -> Result<ScriptResponse>;
    pub fn validate(&self, script: &str) -> Result<()>; // 独立临时 runtime，只做语法校验
}
```

执行协议：

1. `tokio::time::timeout(queue_timeout, permits.acquire())`；超时/无许可 → `SCRIPT_BUSY`（503，事件记录）。
2. 取一个空闲 worker（无则创建新 `Runtime` 并设置 memory/stack limit）；**每个 worker 同一时刻只被一个请求占用**。
3. 在 `spawn_blocking` 中：为该 worker 的 `Runtime` 设置**本次执行专属**的 interrupt handler（记录 `started_at` + 本次 timeout 配置；不再共享全局 handler）；创建全新 `Context`（每次请求新 context，避免 JS 全局状态泄漏）；注入 `request`、`console`、`crypto`、`defaultResponse`；eval 包装后的脚本；归一化响应。
4. 清除该 runtime 的 interrupt handler；成功则归还 worker；超时/运行时内部错误/panic 则丢弃并重建该 worker（防止被中断的 runtime 状态污染后续请求）；释放 permit。
5. 脚本超时只影响当前请求（500 `SCRIPT_TIMEOUT`+事件）；正常请求不受影响。

### 6.2 Script API（兼容 + 扩展）

原有全局 `request.method/url/path/body/headers/query` 和 `console.log/error` 保留；新增：

- `request.bodyBase64`：请求体原始字节的 base64（精确验签/解密用）。
- `request.charset`：从 `Content-Type` 解析到的 `utf-8|gbk|gb18030` 或 `null`（未知/不支持为 null）。
- `request.headers`：小写键对象（兼容）；`request.headerValues`（P1）可选数组，M1 保留单值映射。
- `defaultResponse`：只读对象，包含规则响应的 `status/headers/contentType/charset` 默认值（`charset` 为解析后的有效值）；脚本完整返回时可参考。
- `console.log/error`：输出进入日志前经过 `Redactor::redact_text`（已知敏感头/配置的敏感值掩码）；不得打印 key 材料（host API 返回错误不包含）。
- `crypto` 对象（见 §7.3）：`digest/hmac/sign/verify/encrypt/decrypt/base64Encode/base64Decode/hexEncode/hexDecode/encodeCharset/decodeCharset`。

返回响应：

- 兼容旧两种形态（任意非 undefined 值；或 `{status, headers, body}`）。
- 新增/完整形态：`{status?, headers?, contentType?, charset?, body?, bodyBase64?}`；`bodyBase64` 优先级高于 `body`；`headers` 为对象（键值字符串）或 `[{name,value}]`（重复头）；未提供的元数据取 `defaultResponse`；`charset` 仅对字符串 `body` 编码生效。
- 脚本返回 `undefined`、非法状态码、非法 header、非法 base64 → `SCRIPT_ERROR`/`INVALID_RESPONSE`（500，事件带错误信息，不泄漏请求敏感头）。

### 6.3 请求上下文（Rust）

```rust
pub struct RequestContext {
    pub request_id: String,
    pub method: String,
    pub url: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,       // 小写键；多值按兼容规则聚合
    pub body: String,                             // UTF-8 lossy（旧兼容）
    pub body_raw: Bytes,                          // 原始字节（不外泄到日志）
    pub charset: Option<Charset>,
    pub profile_id: Option<String>,
}
```

## 7. 密码学 host API 与 KeyRef（RSP-10）

> 评审阻塞 1/11 修复：增加对称/原始密钥类型与 raw 格式，明确 AES-CBC IV/PKCS#7/密钥长度，新增字符集编解码 host API，统一 Profile.defaultCharset 作用，给出两个合成模板与测试向量落点；全部使用纯 Rust 解析/密码学，不依赖系统 OpenSSL。

### 7.1 KeyRef / SecretStore / Profile

- `BankProfile`：`key/name/description/default_charset/callbacks_json`。`default_charset` 是 `MockResponseSpec`/脚本响应的缺省 charset（优先级见 01 §2.3 / 02 §3.1：显式 Content-Type charset 冲突校验 → contentType charset → 显式 charset → profile.defaultCharset → utf-8）；Profile 切换只影响新请求/未显式 charset 的响应，已有显式 charset 的规则不漂移。
- `KeyRef`：`id/profile_id/name/key_type/algorithm_hint/secret_ref/fingerprint`；私钥/证书/口令只存在 `SecretStore`，数据库只存元数据与引用。
- `KeyType`：
  - `PemPrivateKey`：未加密 PEM 私钥（PKCS#8 或 PKCS#1 RSA）；`format=pem`；加密 PEM 在 M1 返回 `UNSUPPORTED_KEY_FORMAT`（提示先转未加密 PEM 或使用 PKCS#12）。
  - `PemPublicKey`：SPKI 公钥或 X.509 证书（提取公钥）；`format=pem_public`。
  - `Pkcs12`：PKCS#12/PFX 容器；`format=pkcs12`，`password` 必填（可以为空串，按 NUL 语义尝试）。
  - `SymmetricKey`：AES/HMAC 对称密钥；`format=raw_base64|raw_hex|raw_utf8`；`algorithm_hint` 必填且校验长度：`AES-128-CBC`=16 bytes、`AES-256-CBC`=32 bytes、`HMAC-SHA256`=1..=4096 bytes（非空；<16 bytes 返回 warning 但不拒绝以兼容银行短密钥）。
  - `RawSecret`：任意原始密钥/口令材料（如 pre-shared key）；`format=raw_base64|raw_hex|raw_utf8`；1..=4096 bytes；`algorithm_hint` 可空或 `HMAC-SHA256`/`RAW`。
  - `JKS`：M1 不支持（`UNSUPPORTED_KEY_FORMAT`，提示转 PEM/PKCS12）。
- `UpsertKeyRefInput`：
  ```json
  {
    "profile_id": "prof-...",
    "name": "rsa-signing-private",
    "key_type": "pem_private_key|pem_public_key|pkcs12|symmetric_key|raw_secret",
    "algorithm_hint": "RSA_PKCS1_SHA256",
    "material": {
      "format": "pem|pem_public|pkcs12|raw_base64|raw_hex|raw_utf8",
      "value": "<PEM text / base64 / hex / utf8 text>",
      "password": "<write-only; optional for pem/pkcs12>"
    },
    "replace": false
  }
  ```
  - 写入后**只返回 KeyRefView**（id/profileId/name/keyType/algorithmHint/fingerprint/algorithmSupport），绝不返回 material/password；`password` 仅在内存中使用并 `zeroize`，不写日志/事件/DB/YAML/MCP 返回；重复 upsert 需显式 `replace=true`。
  - `fingerprint` = SHA-256(规范化密钥字节) 的 hex（PEM 取 DER 私钥/公钥；PKCS12 取解析出的私钥 DER；raw 取原始字节），仅用于识别，不泄露密钥。
  - 校验失败错误：格式/算法不支持 `UNSUPPORTED_KEY_FORMAT`；PKCS12 MAC/口令/结构错误 `INVALID_PKCS12`；长度/algorithm_hint 不合法 `VALIDATION_FAILED`；未知密钥引用 `KEY_REF_NOT_FOUND`。
- `SecretStore` trait（`core::control::profile`）：
  ```rust
  #[async_trait]
  pub trait SecretStore: Send + Sync {
      async fn put(&self, secret_ref: &str, bytes: &[u8]) -> Result<()>;
      async fn get(&self, secret_ref: &str) -> Result<Vec<u8>>;
      async fn delete(&self, secret_ref: &str) -> Result<()>;
  }
  ```
  默认 `FileSecretStore`：`data_dir/secrets/<uuid>.bin`，目录 0700、文件 0600（Unix），临时文件 + rename 原子写，不写日志；Windows 位于用户目录并使用用户 ACL（尽力而为）；`secret_ref` 为随机 UUID，不暴露原始文件名。
- 解析/缓存：`ProfileService::resolve_key(key_ref_name, profile_id)` 校验 keyRef 属于 service.profile_id 对应的 Profile；`mock_service.profile_id=None` 的服务不能使用 crypto 签名/密钥操作（避免全局密钥作用域不清晰）；解析 PEM/PKCS12 为内部密钥对象（`rsa::RsaPrivateKey`/对称 key 字节），缓存于内存并随 keyRef 删除/更新失效；进程内存中密钥使用 `zeroize` 清零，不写入事件/日志/错误。
- **脚本引用规则**：`crypto.*` 的 `keyRef` 参数是 KeyRef **名称**（同一 Profile 内唯一），不是内部 UUID；管理工具/UI 用 `key_ref_id` 管理；Profile YAML 导出只含元数据/名称，导入后需重新提供 secret（`KEY_REF_SECRET_REQUIRED`）。

### 7.2 纯 Rust 解析/密码学依赖与 PKCS12/PFX 支持矩阵

- **禁止**在 core 的密钥解析/密码学/TLS 路径使用系统 OpenSSL（不再把 `openssl` 作为 PKCS12/证书解析依赖，也不使用 `native-tls`/`hyper-tls`；上游 TLS 改 rustls，见 §4.3）。
- 依赖选型（workspace 统一锁定版本，S0 spike 后固化）：
  - PEM/DER/PKCS#8/SPKI/X.509：`pem-rfc7468`/`pkcs8`/`spki`/`x509-cert`/`rsa`。
  - PKCS#12/PFX：首选纯 Rust `purecrypto::pkcs12`（支持 MAC 校验、PBES2 + AES-CBC、PBE-SHA1-3DES，且内置解析工作上限）；若采用 RustCrypto `pkcs12` + `pkcs5`/`aes`/`cbc`/`des` 组合，S0 必须用固定 fixtures 证明同等矩阵；**不链接 OpenSSL**。
  - 密码学：`sha1`、`sha2`、`hmac`、`aes`、`cbc`、`rsa`、`rand`、`base64`、`hex`、`zeroize`；SM2/SM3/SM4 crates 为 P1 可选 feature。
  - 字符集：`encoding_rs`。
- **P0 支持矩阵（UI-09 与此一致并可测试；S0 固定 fixtures 验证）**：

| 容器/格式 | P0 支持 | 不支持时的行为 |
|---|---|---|
| PEM 私钥 | 未加密 PKCS#8/PKCS#1 RSA | 加密 PEM 返回 `UNSUPPORTED_KEY_FORMAT`，提示转未加密 PEM 或使用 PKCS#12 |
| PEM 公钥/证书 | SPKI、X.509 证书取公钥 | `VALIDATION_FAILED`/`UNSUPPORTED_KEY_FORMAT` |
| PKCS#12/PFX | MAC 校验 + PBES2（PBKDF2-HMAC-SHA1/SHA256 + AES-128/256-CBC）+ PBE-SHA1-3DES；限制 KDF 迭代/总工作量防 DoS | 明确 `UNSUPPORTED_KEY_FORMAT`（RC2/RC4/未知算法），提示用 PBES2 重新导出或转 PEM；**不回退系统 OpenSSL** |
| raw 密钥 | `raw_base64`/`raw_hex`/`raw_utf8` | 格式/长度错误 `VALIDATION_FAILED` |
| JKS | 不支持（M1 Out of Scope） | `UNSUPPORTED_KEY_FORMAT` |

- **跨平台 CI 验证**：Linux/macOS/Windows 三平台运行 `cargo test -p mockproxyrs-core crypto`（含纯 Rust PKCS12 固定 fixtures、PEM、AES/RSA 向量）；`cargo tree -p mockproxyrs-core` 断言无 `openssl`/`native-tls`；Tauri 构建矩阵在 06 §1。若选定 crate 无法在三平台满足上述矩阵，S0 阻塞并由设计评审调整支持矩阵/依赖，不得静默缩小或引入系统 OpenSSL。

### 7.3 Host API 形状（JS）

所有二进制输入/输出避免 JS 字节数组性能问题：输入用 `dataEncoding`（`utf8|base64|hex`）指定字符串如何转为字节；二进制输出使用 `outputEncoding`（`base64|hex`，默认 base64；仅文本解码函数可 `utf8`）。`utf8` 输入按 UTF-8 编码 JS 字符串；`utf8` 输出为严格 UTF-8 解码，非法字节报 `CRYPTO_FAILED`。

```js
// 摘要/HMAC
crypto.digest({ algorithm: "SHA-256"|"SHA-1", data, dataEncoding?, outputEncoding? })
  // -> string（outputEncoding 默认 hex；仅 base64|hex）

crypto.hmac({ algorithm: "HMAC-SHA256", keyRef, data, dataEncoding?, outputEncoding? })
  // -> string（默认 base64；keyRef 指向 SymmetricKey/RawSecret）

// 非对称签名/验签
crypto.sign({ keyRef, algorithm: "RSA_PKCS1_SHA256"|"RSA_PKCS1_SHA1", data, dataEncoding?, outputEncoding? })
  // -> signature string（默认 base64）；keyRef 须为私钥
crypto.verify({ keyRef, algorithm, data, dataEncoding?, signature, signatureEncoding? })
  // -> boolean；keyRef 须为公钥（或私钥派生公钥时也允许，但推荐公钥）

// 非对称加解密（PKCS#1 v1.5）
crypto.encrypt({ keyRef, algorithm: "RSA_PKCS1_ENCRYPT", data, dataEncoding?, outputEncoding? })
  // -> ciphertext string（默认 base64）；keyRef 须为公钥
crypto.decrypt({ keyRef, algorithm: "RSA_PKCS1_ENCRYPT", data, dataEncoding?, outputEncoding? })
  // -> plaintext string（outputEncoding 默认 base64；可 utf8/hex）；keyRef 须为私钥

// 对称 AES-CBC（PKCS#7）
crypto.encrypt({ keyRef, algorithm: "AES-128-CBC"|"AES-256-CBC", data, dataEncoding?,
                 iv, ivEncoding?, outputEncoding? })
crypto.decrypt({ keyRef, algorithm: "AES-128-CBC"|"AES-256-CBC", data, dataEncoding?,
                 iv, ivEncoding?, outputEncoding? })
  // -> string（默认 base64；decrypt 可 outputEncoding:"utf8"）
  // iv 必填（16 bytes），ivEncoding 默认 base64，可 hex；没有缺省 IV/all-zero 回退
  // padding 固定 PKCS#7；密钥长度由 algorithm 校验（16/32 bytes）；解密 padding/长度错误 -> CRYPTO_FAILED

// Base64/Hex 与字符集
crypto.base64Encode({ data, dataEncoding? })         // 任意字节 -> base64 string
crypto.base64Decode({ text, outputEncoding? })       // base64 -> 字节再编码；outputEncoding 默认 utf8（严格），可 base64/hex
crypto.hexEncode({ data, dataEncoding? })
crypto.hexDecode({ text, outputEncoding? })          // outputEncoding 默认 utf8（严格），可 base64/hex
crypto.encodeCharset({ text, charset: "utf-8"|"gbk"|"gb18030", outputEncoding? }) // 默认 base64；不可映射字符报错
crypto.decodeCharset({ data, dataEncoding: "base64"|"hex", charset })            // 严格解码为 JS string；非法字节报错
```

- **AES-CBC 约定（评审阻塞 1）**：`AES-128-CBC` 密钥必须 16 bytes，`AES-256-CBC` 必须 32 bytes；`iv` 必须显式提供且恰好 16 bytes（`ivEncoding` base64 默认或 hex）；padding 始终 PKCS#7；缺少 IV/长度错误 → `INVALID_ARGUMENT`；解密 padding 无效 → `CRYPTO_FAILED`（不泄漏细节）。不提供固定/全零缺省 IV；银行协议如需“IV=key 后 16 字节/全零”，由脚本显式计算并显式传入，以便测试向量可复现。
- **字符集 API 约定**：`encodeCharset` 返回按目标字符集编码后的字节表示（默认 base64），`decodeCharset` 严格解码；只覆盖 UTF-8/GBK/GB18030。二进制/字符串往返约定：签名/验签/加解密直接使用 base64/hex 原始字节；仅当需要字段文本处理时 decode，修改后用同一 charset encode 回字节。`request.bodyBase64` + `request.charset` + `decodeCharset` 可读取 GBK/GB18030 请求 XML；响应 XML 文本可用 `encodeCharset` 得到 GBK 字节再计算 HMAC（见模板 B）。
- **算法与密钥类型校验**：`hmac` 只接受 `SymmetricKey`/`RawSecret`；AES 只接受 `SymmetricKey` 且长度匹配；RSA sign/decrypt 只接受私钥（`PemPrivateKey`/`Pkcs12`）；verify/encrypt 接受 `PemPublicKey`（或私钥派生公钥）；`algorithm_hint` 与调用 algorithm 不一致时返回 `UNSUPPORTED_ALGORITHM`（或 `VALIDATION_FAILED`），错误不包含密钥材料。
- P0 算法：Hash SHA-256/SHA-1；HMAC-SHA256；Base64/Hex；AES-128/256-CBC(PKCS#7)；RSA PKCS#1 v1.5 签名/验签（SHA-256/SHA-1）与加密/解密（PKCS#1 v1.5）；UTF-8/GBK/GB18030 编解码。
- P1/条件：SM2/SM3/SM4 默认 P1（Q11 已按一般处理关闭；真实银行需要时提升）；P1 可扩展 AES-GCM、RSA-PSS、AES key wrap、ECDSA 等。
- **测试向量与模板落点**：`docs/design/templates/profile-a/`（JSON + RSA/SHA-256 签名验签 + AES-CBC 加解密）与 `docs/design/templates/profile-b/`（XML + GBK + HMAC-SHA256），各含：`service.yaml`（可直接导入的 Profile/服务/规则模板，脚本内联）、`script.js`（同源可读版本）、`vectors.json`（请求原始字节、签名/密文/期望响应字段、错误场景）、测试用合成密钥（`keys/`，明确 test-only，不得用于真实环境）；总说明见 `docs/design/templates/README.md`。标准测试向量另覆盖 SHA-256/HMAC-SHA256/Base64/Hex、AES-CBC NIST、RSA PKCS#1 签名验签与加解密、UTF-8/GBK/GB18030 编解码、以及 PKCS12 支持/不支持算法 fixtures；SM 算法在 P1 时补国密标准向量。

### 7.4 签名时机（基于最终字节）

- **响应签名/加密**：脚本必须自己构造最终 body（文本或 base64）并计算签名/密文，放入 headers 或响应 envelope；响应构建器只做 `MockResponseSpec` 的编码/组装，不再修改 body 字节或重排 headers（不改 JSON 格式化、不添加 BOM/换行）。文本响应若由构建器按 `charset` 编码，脚本必须用 `encodeCharset` 对**相同文本+相同 charset**得到字节再算签名，以保证签名即最终字节（模板 B 展示）；或脚本直接返回 `bodyBase64` 与签名头，构建器不重编码（模板 A 展示加密 envelope）。
- **请求验签/解密**：脚本使用 `request.bodyBase64`（原始字节）+ `request.charset` / `decodeCharset`；host 不自动修改请求体；验证在脚本内完成（mock 模式）；forward/record 模式不自动验签；mock_and_record 的上游转发不自动验签（返回给客户端的 Mock 脚本仍可自行验签/解密）。
- 协议细节（字段排序、分隔符、证书链、XML 规范化、SM 算法参数）全部由银行 Profile 的脚本实现，core 不内置任何银行字段假设。
- 两个合成模板的脚本（`docs/design/templates/profile-a/script.js`、`profile-b/script.js`）展示：`request.bodyBase64` + `decodeCharset` 读取 GBK XML、`encodeCharset` 回编 GBK 再 HMAC、AES-CBC 显式 IV、RSA 签名基于最终 base64 字节，以及模板 A/B 的精确测试向量。
- **确定性 IV 边界**：Profile A 的 `SHA-256("response:"+timestamp)` 派生 IV 仅为了使 `vectors.json` 可逐字节复现；不得作为真实银行协议的默认 IV 方案。真实 Profile 必须按协议使用 CSPRNG 随机 IV 或协议约定 IV，并按银行规范配合 MAC/签名（见 templates/README.md）。

## 8. 银行 Profile 与回调（RSP-09/11）

### 8.1 Profile 生命周期

- `ProfileService` 管理 `BankProfile` 与 `KeyRef` 元数据；`MockService.profile_id` 关联；服务/规则/场景/响应集/脚本/KeyRef 作为 Profile 导出/导入的逻辑单元（导出不含密钥）。
- `Profile.default_charset` 是响应 charset 的缺省来源（01 §2.3 / 02 §3.1）；`Profile` 变更后未显式 charset 的规则在新请求按新默认解析，显式 charset 不变；运行时构建响应时重新解析。
- 删除被服务引用的 Profile：默认拒绝 `PROFILE_IN_USE`（details 列出服务）；需先将服务解绑或 `force=true` 解绑。删除 Profile 同时删除其 KeyRef 元数据及 SecretStore 文件（事务/失败重试说明）。
- 同一桌面实例可并存多 Profile；不同 Profile 的 keyRef 不能跨用；Profile 切换不影响其他服务。
- Profile 导出/导入走 YAML/JSON v1 的 `profiles` 块（03 §3.1）：只含 `keyRefs` 元数据（name/keyType/algorithmHint/fingerprint），不含密钥 material/password；导入后需通过 UI/MCP 提供 secret，`KEY_REF_SECRET_REQUIRED` warning。

### 8.2 基础主动回调（RSP-11 P1）

```rust
pub struct CallbackTemplate {
    pub id: String,
    pub name: String,
    pub url: String,                         // 禁止 URL userinfo；只允许 http/https
    pub method: String,                      // 默认 POST
    pub headers: Vec<HeaderEntry>,           // 保存/执行时校验名称/值（拒绝 CR/LF/C0 控制字符）
    pub body_template: Option<String>,       // 模板或脚本二选一
    pub body_script: Option<String>,
    pub delay_ms: u64,
    pub timeout_ms: u64,
    pub trigger: CallbackTrigger,            // Manual | OnRuleMatch { rule_id }
}
```

- 存储于 `bank_profile.callbacks_json`；手动触发通过 `ControlService::trigger_callback`（UI/MCP）；`OnRuleMatch` 默认关闭，仅在命中指定规则后异步 spawn 触发（不阻塞主响应，失败只记事件）。
- 回调使用同一上游 HTTP 客户端（rustls/超时/大小限制）；脚本/模板上下文包含触发请求/规则的最小元数据（不含敏感头，除非 Profile 明确要求并经过脱敏）；可使用 `crypto`/keyRef 签名（在回调脚本中构造签名头）。
- 记录为 `request_event`（`direction='callback'`、`service_id`、`profile_id`、url/method/status/error/duration，默认脱敏）；事件查询可见；无持久化队列/重试/死信/集群调度（M1 Out of Scope）。
- **导出安全扫描**：回调 `headers`/`body_template`/`body_script` 与规则/响应 headers 在 `export_config` 时统一走 03 §3.1 的 secret 扫描（敏感头值脱敏、URL userinfo 剔除、疑似硬编码 Token/私钥禁止导出）；不得把回调签名密钥写进模板。

## 9. 请求 ID 与日志

- 每个请求生成 UUID v4 `request_id`；事件、代理错误体、日志都带 `request_id`；不强制在响应头注入（避免影响业务响应签名；可用于调试的配置留待后续）。
- 结构化日志（JSON 或 key=value）：`request_id`, `service_id`, `rule_id`, `scenario_id`, `mode`, `status`, `upstream_status`, `duration_ms`, `fault_type`, `error_code`；**不记录** Authorization/Cookie/Nacos 凭据/KeyRef secret/请求响应体明文（脚本 console 也过 redactor）；仅记录必要摘要/大小/截断标记。
- 日志级别：正常请求 info（可配置关闭），错误 warn/error；Nacos 重连/心跳失败限频避免刷屏。
- 日志文件与 dataDir 权限按 00 §3.3（Unix 0700/0600）；日志中禁止输出环境变量值（如 Nacos `passwordEnv`/`accessTokenEnv` 的内容）。

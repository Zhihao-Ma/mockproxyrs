# 04 Nacos 2.3.0 本地接入与 NAS 验证设计

版本：v0.3（2026-12-21，评审轮次 2 修订）

本文覆盖 NAC-01~08、NFR-REL-03、AC-08/AC-11，以及个人/本地隔离环境下的 Nacos 注册、发现、护栏和 NAS 验证方案。不实现共享 Nacos 的 Spring Cloud LoadBalancer starter/Gateway 方案（M3）。

## 1. 连接模型与 HTTP 客户端

### 1.1 连接配置（含环境变量/accessToken 凭证，评审非阻塞）

`NacosConnection`（表 `nacos_connection`，见 01 §3.3）：

- `server_addr`：一个或多个 Nacos 地址（逗号分隔，元素可写 `http://host:8848` 或 `http://host:8848/nacos`；统一规范化为带 `/nacos` 的 base URL）；M1 支持单地址与简单多地址故障转移（按列表顺序尝试，失败换下一个）；保存及导出校验**禁止 URL userinfo**（`http://user:pass@host` 直接拒绝/导出拒绝）。
- `namespace`（默认 `public`，空串等同 `public`）、`group_name`（默认 `DEFAULT_GROUP`）：连接的默认目标；每个服务注册/发现可显式覆盖 namespace/group。
- `environment`: `dev | test | prod | unknown`（默认 `unknown`）；`prod` 注册硬阻断，`unknown` 阻断注册直到分类。
- `auth_mode`：`none | username_password | access_token`。
- `username`（非敏感，可导出/显示）；凭证**来源二选一**：
  - 用户名密码模式：`password_secret_ref`（本地 SecretStore 引用）或 `password_env`（环境变量名），互斥；
  - accessToken 预配置模式：`access_token_secret_ref`（本地 SecretStore 引用）或 `access_token_env`（环境变量名），互斥；**不调用登录接口**，直接作为 `accessToken` 使用；
  - `auth_mode=none` 不接受任何凭证字段（`VALIDATION_FAILED`）。
- **凭证优先级/解析**：新建/更新时校验 secretRef 与 env 不能同时设置；若历史/手工 DB 同时存在，运行时 `secretRef` 优先于 env，并记录 warning（不含值）。env 变量名必须是合法环境变量标识（`^[A-Za-z_][A-Za-z0-9_]*$`）；读取时变量缺失 → `NACOS_CREDENTIALS_MISSING`（details 只含变量名与连接 key，不含值）；secretRef 指向的 SecretStore 文件缺失 → `SECRET_NOT_FOUND`/`NACOS_CREDENTIALS_MISSING`。切换到 env 来源时删除旧 SecretStore 文件并清空 secretRef；用 `password`/`accessToken` 写入（MCP/UI）则转为 SecretStore 并清空对应 env 字段。
- **安全边界**：password/accessToken 值只在内存用于登录/请求，`zeroize` 处理；不落库、不写日志、不进事件、不导出 YAML、不经任何 MCP/UI 返回值；UI 仅显示 `已设置（本地密钥）`/`已设置（环境变量 NAME）`/未设置与 `hasPassword`/`hasAccessToken` 布尔；日志只记录连接 key、地址、auth_mode 与错误类别。
- `tls_verify`（默认 true）、`timeout_ms`（默认 3000）。

**注册与发现可分离**：一个 `MockService` 的 `nacosRegister.connectionId` 与 `upstream.connectionId` 可指向不同 `NacosConnection`（不同地址/namespace/group），也可指向同一连接并分别覆盖 namespace/group。凭证只在连接上配置。

### 1.2 HTTP 实现选型（D-08）

- 使用 workspace 已有 hyper HTTP 客户端 + 新增 `url`（表单编码用 `url::form_urlencoded`/`serde_urlencoded` 或 `url`）；不引入 Nacos Java SDK/gRPC。
- 使用 Nacos 2.3.0 官方明确兼容的 **1.x OpenAPI 实例接口**（路径前缀 `{base}` = `http(s)://host:8848/nacos`）；端点/参数/解析封装在 `NacosNamingApi` trait，必要时可替换为 v2 envelope 适配器，不影响上层状态机。
- **契约已冻结（基于 Nacos 2.3.0 源码 `InstanceController`/`ServiceNameFilter`，见 §3）**：v1 InstanceController 要求 `serviceName` 为 `group@@service` 形式；`ServiceNameFilter` 对已含 `@@` 的 `serviceName` 不再加前缀。因此所有实例 API 统一发送 grouped `serviceName` 并省略 `groupName`。契约已按源码固定，不再留待 NAS 决定；NAS 用于验收心跳 15s/30s 健康与鉴权，若失败按实现缺陷修复，不改契约基线。

## 2. 鉴权（NAC-01/07）

### 2.1 登录与 token 刷新

- `auth_mode=none`：不登录，不带 `accessToken`，适用于未开启鉴权的 Nacos（只在本机/回环/自动化验证环境，NAS 默认开启鉴权）。
- `auth_mode=username_password`：
  - 凭证来源按 §1.1 解析（`password_secret_ref` > `password_env`，正常情况下二选一）；缺失 → `NACOS_CREDENTIALS_MISSING`，不发起登录。
  - `POST {base}/v1/auth/login`，`Content-Type: application/x-www-form-urlencoded`，body `username=...&password=...`（密码只在内存，不写日志/URL）；
  - 成功响应（HTTP 200 JSON）：`{"accessToken":"...","tokenTtl":18000,"globalAdmin":true}`；
  - 失败：HTTP 403/401 或非 JSON 错误文本 → `NACOS_AUTH_FAILED`（message 不包含密码/token；details 只含 HTTP 状态与 Nacos message）；
  - 后续请求在 URL query 加 `accessToken=<token>`（不放在会打日志的 URL 字符串中：日志只打去掉 query 的 endpoint）；
  - 过期策略：内存记录 `expires_at = now + token_ttl`（tokenTtl 秒）；在 `now >= expires_at - min(300s, tokenTtl/3)` 时主动刷新；
  - 请求返回 HTTP 401/403 或 Nacos 鉴权错误文本时，使 token 失效、重新登录并**重试原请求一次**；二次失败返回 `NACOS_AUTH_FAILED`；
  - 刷新失败不影响已注册实例的本地代理；心跳任务进入退避重试并展示 `NacosRegistrationState::Retrying { last_error }`。
- `auth_mode=access_token`（**P1 便利项**；评审非阻塞项）：
  - **NAC-07 的“token 过期自动刷新”验收只针对 `username_password` 模式**；`access_token` 预配置模式不刷新（无 TTL 信息），不调用 `/v1/auth/login`；
  - 预配置 accessToken 从 `access_token_secret_ref` > `access_token_env` 解析；缺失 → `NACOS_CREDENTIALS_MISSING`；
  - 请求带该 token；收到 401/403/鉴权错误 → `NACOS_AUTH_FAILED`（details 提示“预配置 accessToken 已失效/无 TTL，不会自动刷新；请重新配置 token 或改用 username_password 模式”），**不重试登录**、不把 token 写入日志/错误；
  - 若同时配置了 username/password（不允许保存；历史数据仅按 auth_mode 忽略并 warning），access_token 模式不退回用户名密码登录；
  - 验收：M1 P0 验证 `username_password` 登录/过期刷新/401 重试；`access_token` 作为 P1 明确列在 06 §6 P1 延期清单（或按自动化记录验证不刷新/明确错误），不阻塞 NAC-07 P0。
- 并发请求共享 token：`NacosConnectionRuntime` 内 `RwLock<Option<TokenState>>` + `Mutex<()>` 登录串行化，避免风暴重复登录。

### 2.2 请求/响应适配

- `NacosNamingApi` 统一处理：HTTP 超时（`timeout_ms`）、连接失败、非 2xx、plain `ok`/`true`、JSON envelope `{code,message,data}`；`code != 0` 映射为 `NacosError { nacos_code, message }`；错误不包含 token/password/env 值。
- 所有请求带 `User-Agent: mockproxyrs/<version>`；`Accept: application/json`；form 参数用 `application/x-www-form-urlencoded`。
- 日志/错误中的 endpoint 去掉 query 中的 `accessToken`；请求体/表单不记录。

## 3. Nacos OpenAPI 端点（v1 兼容基线；契约冻结）

以下端点均相对于 `{base}=http(s)://<host>:8848/nacos`；参数经 URL 编码；开启鉴权时均追加 `accessToken`。**统一规则**：所有 `/v1/ns/instance*` 请求的 `serviceName` 使用 `NacosServiceKey::grouped_name()` = `<group>@@<service>`（如 `MOCK_PERSONAL@@b-service`），**省略 `groupName` 参数**；`namespaceId` 仅在 namespace 非 `public` 时发送（`public` 省略，让服务端使用默认 namespace）。这与 Nacos 2.3.0 `ServiceNameFilter`（只对不含 `@@` 的 serviceName 加 group 前缀）和 `InstanceController`（`NamingUtils.checkServiceNameFormat` 要求 grouped）一致。服务配置校验仍禁止用户输入含 `@@` 的 serviceName（04 §5）。

### 3.1 注册临时实例

- `POST {base}/v1/ns/instance`，form（`groupName` 省略）：
  - `serviceName=<group>@@<service>`（必填，grouped）
  - `namespaceId=<namespace>`（仅非 public）
  - `ip=<advertise_ip>`（必填）
  - `port=<bound_port>`（必填；取实际 bind 端口）
  - `clusterName=DEFAULT`
  - `weight=1`
  - `enabled=true`、`healthy=true`、`ephemeral=true`
  - `metadata=<JSON 字符串>`：必含 `mockproxy="true"`，合并用户 metadata（用户不能把 mockproxy 覆盖为非 true）
- 成功响应：HTTP 2xx + 文本 `ok`（或 JSON `code=0,data=true`）；其他解析为错误（`NACOS_REGISTER_FAILED`）。

### 3.2 注销实例

- `DELETE {base}/v1/ns/instance`，参数：`serviceName=<group>@@<service>`（grouped，省略 `groupName`）、`namespaceId`（仅非 public）、`ip`、`port`、`clusterName=DEFAULT`、`ephemeral=true`。
- 成功：HTTP 2xx + `ok`；实例不存在（404/错误文本含 not found）视为幂等成功并记录 warning。

### 3.3 心跳

- 间隔：首次使用 5 秒；注册/心跳响应返回 `clientBeatInterval`（毫秒）时采用并限制在 3000–30000 ms；注册成功后启动心跳；发送失败不立即注销，连续失败 3 次或收到 404/instance not found 时进入重注册/重试。
- `PUT {base}/v1/ns/instance/beat`，query/form 参数：`serviceName=<group>@@<service>`（grouped，**省略 `groupName`**）、`namespaceId`（仅非 public）、`ip`、`port`、`beat=<JSON>`。
- `beat` JSON（`serviceName` 必须与 URL 中完全一致，均为 grouped）：
  ```json
  {
    "cluster": "DEFAULT",
    "ip": "<advertise_ip>",
    "port": 18081,
    "weight": 1,
    "metadata": {"mockproxy": "true"},
    "scheduled": true,
    "ephemeral": true,
    "serviceName": "<group>@@<service>",
    "namespaceId": "<namespace>"
  }
  ```
  （契约固定：URL 的 `namespaceId` 仅在非 public 时携带；`beat` JSON 的 `namespaceId` 始终写解析后的实际 namespace 值——public 时写 `"public"`，非 public 时与 URL 相同。）
- 成功判定：HTTP 2xx 且响应为 JSON 且包含 `clientBeatInterval`（Nacos v1 `code` 可能为 10200 等非零业务码，不按 `code != 0` 判失败）；否则按失败计数/退避。
- **验收**：注册后等待 ≥ 3 个心跳周期（15s），`instance/list?serviceName=<group>@@<service>&healthyOnly=true` 仍返回该实例；30s 后仍健康。若 15s/30s 被摘除，按实现缺陷修复 `NacosNamingApi`（不得只依赖初次注册）。该验收验证契约实现，不改变上述冻结契约。

### 3.4 查询实例列表（上游发现）

- `GET {base}/v1/ns/instance/list?serviceName=<group>@@<service>&healthyOnly=true`（grouped，省略 `groupName`；`namespaceId` 仅非 public）。
- 响应 JSON（v1）：
  ```json
  {"name":"MOCK_PERSONAL@@b-service","groupName":"MOCK_PERSONAL","hosts":[{"ip":"10.0.0.2","port":18080,"weight":1.0,"healthy":true,"enabled":true,"ephemeral":true,"clusterName":"DEFAULT","serviceName":"MOCK_PERSONAL@@b-service","metadata":{}}],"cacheMillis":10000}
  ```
  （若 Nacos 返回 v2 envelope `{code,message,data:{hosts:...}}`，适配器解包 `data`。）
- 解析 hosts：保留 `ip/port/weight/healthy/enabled/ephemeral/metadata`；`hosts` 缺失/空视为空列表（HTTP 成功但空列表，按 §6 立即 503，不使用 stale）。

### 3.5 连接测试/只读探活

- `GET {base}/v1/ns/operator/metrics`（带 token）；HTTP 200 且可解析（或 plain 状态）即连接成功；返回 `NacosTestResult { ok, server_status?, latency_ms, message? }`；不创建/修改服务。若该端点不可用，降级尝试 `GET {base}/v1/console/namespaces`（只读）或登录成功作为 min 检查；测试结果不输出 token/password。

## 4. 注册生命周期与动态 reconcile（NAC-02/03/07）

### 4.1 状态机

```rust
pub enum NacosRegistrationState {
    Disabled,
    Pending { target: RegisterTarget },
    Registering { target: RegisterTarget },
    Registered { target: RegisterTarget, registered_at_ms: i64, last_heartbeat_ok_ms: i64, heartbeat_degraded: bool },
    Retrying { target: RegisterTarget, attempts: u32, next_retry_at_ms: i64, last_error: String },
    Deregistering { target: RegisterTarget },
    Error { target: Option<RegisterTarget>, code: String, message: String },
}
```

- 每个 `MockService` 一个串行 reconcile 任务/锁；desired 状态由“服务运行中 + `nacosRegister.enabled=true` + 护栏校验通过 + 连接存在 + 凭证可解析”决定。
- **注册前**：服务必须已 bind 成功且状态 Running；注册使用实际 `bound_addr.port()` 与配置 `advertise_ip`；先校验护栏（§5）并解析凭证；凭证缺失 → `Error { code: NACOS_CREDENTIALS_MISSING }`/`Retrying`（不发起注册请求，可读错误显示环境变量名/本地密钥缺失）。
- **重启服务（RUN-01）**：`restart_service` 先走停止序列（取消心跳 → 注销 → 释放端口），再重新 bind → Running → 再次注册；日志/状态事件体现两次转换；旧实例注销失败不阻塞本地重启，但需保留 warning 并尽力重试。
- **转换**：
  - `Disabled -> Pending`: 服务启动且注册启用（或运行中打开注册）；
  - `Pending -> Registering -> Registered`: POST 注册成功，启动心跳 task；失败 -> `Retrying{attempts=1}`；
  - `Registered -> Retrying`: 心跳连续失败 3 次 / token 刷新失败 / Nacos 报错；`Retrying` 按退避（1s,2s,4s,8s,16s,30s 上限，±10% jitter）重试注册或心跳，成功后回 Registered；
  - `Registered -> Deregistering -> Disabled`: 服务停止/注册关闭/删除/修改服务名或端口；先 stop heartbeat，再 DELETE；注销失败重试 1 次（短超时），失败记录 `last_error` 但本地停止流程继续（避免阻塞端口释放），状态保留 Error/warning 供 UI 查看；
  - `Registered -> Deregistering -> Registering`: 修改 metadata 时默认 deregister+register（确保旧 metadata 清理；不依赖未冻结的 modify 行为/版本差异）；修改 port/serviceName/namespace/group/connection 必须注销旧实例后再注册新实例；服务重启（restart_service）同此路径；
  - `Pending/Retrying -> Disabled`: 服务停止或关闭注册，取消任务，必要时注销已可能注册的旧实例；
  - 连接删除/环境变为 prod：取消并注销该连接下已注册实例，后续注册拒绝。
- **故障隔离**：所有 Nacos HTTP/心跳/reconcile 在独立任务中运行；超时/异常不抛到代理请求路径；Nacos 不可用时本地 Mock/非 Nacos 转发仍工作（NFR-REL-03）；状态和最后错误通过 `ServiceView.nacosRegistration`/`ChangeEvent` 可见。
- **advertise_ip 校验**：必须为合法 IP 字面量（IPv4/IPv6），拒绝 `0.0.0.0`/`::`/组播/广播；默认 `127.0.0.1`；若 `listen_addr` 非回环且 `advertise_ip` 为回环，UI/状态给出“仅同机可达”警告；跨机/容器场景必须配置调用方可达 IP。
- **应用退出**：`shutdown_all()` 先并发/串行对所有 Registered/Pending 实例执行注销（总超时 5s），再停监听和 MCP；注销失败仅日志/状态，不阻塞退出。

### 4.2 reconcile 触发点

- service start/stop/restart/update/delete；
- Nacos connection 保存/删除/测试后；
- 应用启动（对运行中服务重新计算 desired）；
- 失败退避定时器；
- 手动 `retry_nacos_registration(service_id)`（UI “重试”/MCP）。

## 5. 隔离护栏（NAC-04）

校验在 `ControlService` 保存服务/启动服务/导入 YAML/MCP 工具统一执行，不可绕过：

1. `nacosRegister.enabled` 默认 false；启用必须显式提供 `connectionId`、`serviceName`、`advertiseIp`；
2. 计算有效 `namespace = register.namespace.unwrap_or(connection.namespace)`、`group = register.group.unwrap_or(connection.group_name)`；
3. `connection.environment == prod` → 硬拒绝 `NACOS_PRODUCTION_BLOCKED`（即使 allowSharedTarget=true）；`unknown` → `NACOS_ENVIRONMENT_UNVERIFIED`；只允许 `dev/test`；
4. 显式配置与共享默认目标（评审非阻塞项）：`register.namespace/group` 显式设置，或 connection 已显式设置非默认 `namespace/group`，**均算显式配置**；但只有最终有效目标是共享默认值（`namespace` 为空/`public` 或 `group` 为空/`DEFAULT_GROUP`）时，才必须 `allow_shared_target=true`（UI 强警示弹窗 + 显式勾选，MCP 必须显式传 `allowSharedTarget: true` 且返回 warning）；否则 `NACOS_SHARED_TARGET_CONFIRMATION_REQUIRED`。若 connection 显式设为 `mock-personal` 或 register 显式覆盖为非默认值，直接按非共享目标处理（仍要求 environment=dev/test 与 prod 阻断）；
5. 映射约束：一个 Nacos `(connectionId,namespace,group,serviceName)` 同时只能映射一个启用注册的 MockService（错误 `NACOS_SERVICE_NAME_CONFLICT`，details 列冲突服务）；一个 MockService 只能监听一个端口/serviceName；
6. 服务名/metadata 校验：serviceName 非空、长度上限（如 255）、不能含 `@@`（防止与 Nacos grouped name 混淆）；metadata 由系统强制 `mockproxy=true`；
7. UI 在服务配置和服务列表展示当前 Nacos 地址/namespace/group/serviceName/advertise_ip 与状态；文档和界面均提示共享 Nacos 混部风险；
8. 注册目标与发现目标分离；不要把真实实例与 mockproxy 注册进调用方个人 namespace（见 §6 拓扑与风险说明）。

## 6. 上游发现与负载均衡（NAC-05）

```rust
pub struct NacosDiscovery {
    connection_id: String,
    target: NacosServiceKey,        // namespace/group/service
    client: Arc<NacosConnectionRuntime>,
    cache: RwLock<Option<CachedInstances>>,
    rr: AtomicUsize,
    ttl_ms: u64,                    // 默认 5000
    stale_max_ms: u64,              // 默认 30000
}
pub struct Instance { pub ip: String, pub port: u16, pub weight: f64, pub healthy: bool, pub enabled: bool, pub metadata: BTreeMap<String,String>, pub instance_id: Option<String> }
```

流程（评审非阻塞：区分“查询成功但列表为空”与“查询失败”；成功空列表永不使用 stale）：

1. 若缓存存在且 `now - fetched_at <= ttl_ms` 且缓存为非空列表，直接使用；否则 GET instance/list（`healthyOnly=true`，grouped serviceName，§3.4）。
2. **查询成功**（HTTP 2xx 且解析出 hosts）时过滤：`healthy==true && enabled==true && weight>0`；排除 metadata 中 `mockproxy` 值为 `true`（大小写不敏感）；排除自身（比较 `(ip,port)` 与当前服务 `advertise_ip`+`bound_port`；以及 `instance_id` 若含自身标识）。
3. **查询成功但过滤后为空**（包括返回空 hosts、或所有实例均为 mockproxy/自身/不健康）→ 更新缓存为空，**立即**返回 503 `NACOS_NO_UPSTREAM_INSTANCE`；**不使用 stale 缓存**（旧实例可能已下线/被替换，不能用旧数据绕过最新空结果）。
4. **查询失败**（网络不可达、超时、鉴权失败、HTTP 非 2xx、响应无法解析）：若存在非空缓存且 `now - fetched_at <= stale_max_ms`（默认 30s）→ 使用 stale 缓存并记 warning/事件 `NACOS_STALE_CACHE`；无可用缓存或已超过 `stale_max_ms` → 503 `NACOS_UPSTREAM_UNAVAILABLE`。
5. 负载均衡：`rr.fetch_add(1) % candidates.len()` 选择（按 `(ip,port)` 排序后固定索引，避免列表顺序变动导致不稳定；权重仅过滤/记录，M1 不做加权）；连接失败且候选 >1 时可换下一个实例重试一次（仅连接错误；不重试超时/已发送请求的错误）；
6. 结果 `UpstreamTarget { scheme: "http"（若 metadata secure=true 可 https，M1 仅 HTTP 默认）, host: ip, port, instance_id }`；事件记录 `upstream_address`；
7. 自排除断言：即使 metadata 缺失，也排除自身 IP+port；若发现 Nacos 返回的唯一实例是自身，按“查询成功但过滤后为空”处理 503 `NACOS_NO_UPSTREAM_INSTANCE`，绝不转发给自己。

**拓扑建议（评审轮次 2 第 2 项）**：个人场景中调用方服务 A 的 Nacos discovery 配置指向个人 `mock-personal`；mockproxy 注册到同一（调用方）个人环境；mockproxy 的 upstream 发现使用独立的 `real-nacos` 连接指向真实服务 B 所在的 `dev-real`（注册与发现分离）；**A 在其个人 discovery 域中看不到 `dev-real` 的 B**，不要把真实 B 注入调用方个人 namespace（否则调用方 LoadBalancer 仍会轮询到真实 B 绕过 Mock）。因此：A 在 mockproxy 未启动/未注册时应得到无实例/503（个人隔离预期），真实 B 的可见性/转发由 mockproxy 的 upstream discovery 单独验证。若业务确实需要 A 在 mockproxy 不可用时直连真实 B，则 A 必须改用独立 discovery 配置指向 `dev-real`，且 mockproxy 也必须注册到该同一发现域（不能同时让 A 只看个人域）。共享环境必须混部时留 M3 的 LoadBalancer 元数据过滤方案。

## 7. NAS 隔离验证部署方案

所有验证文件/数据只放 NAS 的 `/home/dev`（不写系统目录/不碰 `/data`）；使用受限 `dev` 账号 + rootless Docker（无 sudo）；端口均 >1024。

### 7.1 目录与资源

```
/home/dev/projects/mockproxyrs-verify/
  docker-compose.nacos.yml
  .env                       # 不提交/不入库，存放 Nacos token/测试密码
  nacos-data/                # 绑定卷（权限 700）
  demo-a/ demo-b/            # Spring Boot 2.7.18 示例
  logs/
```

- 资源上限：Nacos 容器 `mem_limit: 1g`、JVM `-Xms256m -Xmx768m`；Boot A/B 各 256–384m；2 vCPU/7.6 GiB 下按需启停，避免同时跑多套。
- 镜像：`nacos/nacos-server:v2.3.0`；Docker Hub 直连不可用，使用已验证镜像源 `docker.m.daocloud.io`（或其他现场可用镜像源）；Maven/JDK8 构建用容器镜像；宿主机不装 Java/Maven。
- 端口：Nacos `8848`（HTTP OpenAPI）与 `9848`（Nacos 2.x 客户端 gRPC）发布到 NAS 宿主可达地址；`9849` 仅集群用，单机可不发布；Boot B `18080`、mockproxy `18081`、Boot A `8080`。

### 7.2 Nacos 2.3.0 容器（示意）

```yaml
services:
  nacos:
    image: docker.m.daocloud.io/nacos/nacos-server:v2.3.0
    container_name: mockproxy-nacos
    environment:
      - MODE=standalone
      - NACOS_AUTH_ENABLE=true
      - NACOS_AUTH_TOKEN=${NACOS_AUTH_TOKEN}          # base64 强随机 key，.env 提供
      - NACOS_AUTH_IDENTITY_KEY=${NACOS_AUTH_IDENTITY_KEY}
      - NACOS_AUTH_IDENTITY_VALUE=${NACOS_AUTH_IDENTITY_VALUE}
      - JVM_XMS=256m
      - JVM_XMX=768m
      - JVM_XMN=128m
    ports:
      - "8848:8848"
      - "9848:9848"
    volumes:
      - ./nacos-data:/home/nacos/data
    mem_limit: 1g
    restart: unless-stopped
```

- 等价的 `application.properties` 配置项：`nacos.core.auth.enabled=true`、`nacos.core.auth.plugin.nacos.token.secret.key`、`nacos.core.auth.server.identity.key/value`；具体镜像环境变量映射以 NAS 实测的 `v2.3.0` 镜像为准（启动后检查 Nacos 日志/登录接口）。
- Nacos 首次启动后，使用管理员账号（初始 `nacos/nacos`，验证环境可改专用测试密码，密码不入仓库）创建两个 namespace：
  - `dev-real`（真实环境，group `DEFAULT_GROUP`）
  - `mock-personal`（个人隔离环境，group `MOCK_PERSONAL`）
  验证也可通过 OpenAPI/控制台完成；不得使用共享公司 Nacos 或生产 namespace。

### 7.3 Spring Boot 2.7/JDK8 验证组合与拓扑

- 版本基线：**Spring Boot 2.7.18 + Spring Cloud 2021.0.9 + Spring Cloud Alibaba 2021.0.6.2 + JDK 8**；Nacos server 2.3.0（SCA 2021.0.6.2 内置 nacos-client 2.2.0；NAS 启动时记录实际兼容结果，若出现客户端兼容问题则记录并评估覆盖 nacos-client 2.3.0，不改变 Boot 2.7/JDK8 用户基线）。
- **真实服务 B**（`b-service`）：注册到 `namespace=dev-real`、`group=DEFAULT_GROUP`，监听 `18080`；返回一个可区分真实/Mock 的 JSON（如 `{"source":"real-b"}`）。
- **调用方 A**（`a-service`）：注册到 `namespace=mock-personal`、`group=MOCK_PERSONAL`，监听 `8080`；`@FeignClient(name="b-service")`（Spring Cloud LoadBalancer）调用 B，不改业务源码；只改 `application-*.yml` 的 Nacos discovery namespace/group 与 credentials；A 的 discovery 域为个人域，不包含 `dev-real` 的真实 B。
- **mockproxy 桌面端**：
  - service `b-service` 监听 `18081`（桌面本机）；`upstream={"type":"nacos","connectionId":"real-nacos","namespace":"dev-real","group":"DEFAULT_GROUP","serviceName":"b-service"}`；注册连接指向 `mock-personal`/`MOCK_PERSONAL`/`b-service`，`advertise_ip` = NAS 能访问到的 Mac 局域网 IP；
  - `advertise_ip` 禁止 `0.0.0.0`；若 A 与 mockproxy 同机/同本机则 `127.0.0.1`，若 A 在 NAS 容器内则必须使用 Mac 的 LAN IP（如 `10.0.0.x`），且 NAS→Mac 18081 可达。
- 拓扑图：

```mermaid
flowchart LR
  A["a-service\n(mock-personal / MOCK_PERSONAL)"] -->|"Feign LoadBalancer: b-service"| M["mockproxy desktop\nlisten 18081 / advertise_ip:18081"]
  M -->|"upstream Nacos discovery: dev-real / DEFAULT_GROUP"| B["b-service 真实实例\nNAS 18080"]
  A -.->|"注册服务 a-service"| N["Nacos 2.3.0 NAS\n8848 / 9848，鉴权开启"]
  M -.->|"注册 mockproxy 实例\nnamespace=mock-personal / MOCK_PERSONAL"| N
  B -.->|"注册真实实例\nnamespace=dev-real / DEFAULT_GROUP"| N
```

- **网络可达性验证（实现前/验证前做）**：
  1. Mac 能访问 NAS Nacos 开放端口（`curl http://<nas>:8848/nacos/...` 或登录接口）；
  2. **NAS/容器能反向访问 Mac 的 `advertise_ip:18081`**（在 NAS 上用 `curl` 从 `dev` 用户/临时容器访问 `http://<mac-ip>:18081`）；若防火墙/网络隔离不通，方案 B：将 A/B Spring Boot 示例跑在 Mac 本机（Nacos 仍在 NAS 或本机），`advertise_ip=127.0.0.1`；或做端口转发/VPN；记录采用哪一种。
- 演示场景（评审轮次 2 第 2 项修正）：
  1. **个人隔离预期**：mockproxy 未启动/未注册时，A 在 `mock-personal` 调 `b-service` 得到无实例/503/LoadBalancer 无可用实例错误（A 看不到 `dev-real` 的真实 B）；记录该结果，验证个人 namespace 隔离与限制；
  2. **mockproxy upstream 发现真实 B**：单独查看 mockproxy 的 `real-nacos` 连接/发现状态（或通过 `get_nacos_status`/内部诊断），确认 `dev-real/DEFAULT_GROUP` 中存在真实 B；当 mockproxy 未命中规则或处于 forward/record 时，mockproxy 从真实环境发现并转发到真实 B（事件 `upstream_address`/`source=upstream` 或 `real-b` 可区分）；
  3. mockproxy 启动并注册 `b-service` 到个人环境后，A 在 `mock-personal` 调 B 命中 Mock 规则（`source=mock`）；
  4. 断开真实 B / 无真实实例：mockproxy 的 `real-nacos` 发现为空，forward/record/未命中返回 503 `NACOS_NO_UPSTREAM_INSTANCE` 且不自循环；A 侧仍按 Mock 规则或 503 预期；
  5. 停止 mockproxy 后实例注销（或心跳停止后被摘除），A 在个人域不再看到 mockproxy 实例（回到无实例/503）；
  6. 运行中新增/停止服务、修改 serviceName/port 时旧实例清理后新实例注册；`restart_service` 先注销/释放端口再 bind/注册，状态与实例列表符合预期；
  7. **可选直连场景**：仅当 A 的 discovery 配置另指向 `dev-real` 且 mockproxy 也注册到同一发现域时，A 未命中/无 mockproxy 才可能直连真实 B；在默认个人域拓扑下不得把“A 未启 mockproxy 走真实 B”作为预期。
- 拓扑约束图注：A → mockproxy（个人域）；mockproxy → 真实 B（其独立 `real-nacos` 发现域）；A 不直接连接 `dev-real`。若需要 A 直连真实 B，必须按场景 7 调整 A 的 discovery 域并同步 mockproxy 注册域，不能把真实 B 注入 `mock-personal`。

### 7.4 鉴权两种模式的验证边界

- **NAS（默认）**：开启 Nacos 鉴权（`auth_mode=username_password`）；这是 NAS 验证的主路径，覆盖登录/token 过期刷新/401 重试/错误密码失败；另验证 `passwordEnv` 环境变量凭证（不在配置/日志/导出中出现值）；`auth_mode=access_token` 为 P1 便利项，不刷新（401/过期返回明确错误并提示改用 username_password/重新配置 token），只在自动化/可选联调记录中验证，不阻塞 NAC-07 P0。
- **未开启鉴权模式**：仅在本机回环（Mac 上 `127.0.0.1:8848:8848` 容器）或隔离的自动化测试中验证 `auth_mode=none`；不得在 NAS 上以未鉴权+`0.0.0.0:8848` 暴露。
- 两模式都需要验证记录；NAS 环境不跑未鉴权公开端口。

### 7.5 验收证据（NAS）

- Nacos 控制台/API 快照：`dev-real` 中只有真实 B；`mock-personal` 中有 mockproxy 的 `b-service` 实例且 metadata `mockproxy=true`；
- **个人隔离证据**：mockproxy 未启动/未注册时，A 在 `mock-personal` 调 `b-service` 得到无实例/503（不是 `source=real-b`）；A 的 discovery 配置确实指向 `mock-personal`；
- **mockproxy upstream 发现证据**：mockproxy 的 `real-nacos` 连接读取 `dev-real/DEFAULT_GROUP` 能看到真实 B；mockproxy 未命中/forward/record 时事件 `upstream_address`/`source=real-b`/`upstream` 证明由 mockproxy 转发到真实 B（不要求 A 直连）；
- A 的 Feign 调用日志：命中 Mock（`source=mock`）与无实例/503 的隔离证据；若采用可选直连拓扑，单独记录 A 指向 `dev-real` 且 mockproxy 同域注册的证据（默认个人域拓扑不将 A 直连真实 B 作为预期）；
- mockproxy 事件（`upstream_address`、`mode`、规则命中、Nacos 状态）；
- 心跳持续 15s/30s 健康；注销/重启恢复；Nacos 不可用时非 Nacos 功能正常；
- 所有容器/文件只在 `/home/dev`，内存限制设置；鉴权开启；无 sudo 使用。

## 8. 风险与未决

- Nacos 2.3.0 v1 实例 API 契约已按 2.3.0 源码冻结（grouped `serviceName`、省略 `groupName`、beat JSON 与 URL 一致）；NAS 仍需验收 15s/30s 心跳健康，若失败按实现缺陷修复 `NacosNamingApi`，不把契约退回到“以实测为准”的未定状态。Nacos 2.3.0 镜像源/鉴权环境变量映射以 NAS 启动检查为准。
- SCA 2021.0.6.2 对 Boot 2.7.18 的兼容性以 NAS 启动验证为准；若需微调版本，在验证记录中记录版本。
- accessToken 预配置模式为 P1 便利项：无 tokenTtl，无法主动刷新；过期/401 只能返回 `NACOS_AUTH_FAILED` 并提示用户更新 token/env 或改用 username_password，不自动重新登录；NAC-07 的自动刷新验收只针对 username_password 模式。
- 真实银行/共享环境隔离不在 M1；个人 namespace 依赖可见性限制见 03/需求风险表。

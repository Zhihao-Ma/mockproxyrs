# M1 设计文档索引

版本：v0.3（2026-12-21，评审轮次 2 修订；状态：有条件通过已修订，待实现）

本目录是 mockproxyrs **M1（桌面端后端能力 + 银行类第三方 Profile + Nacos 2.3.0 本地接入 + MCP 迭代）** 的设计输入，基于需求文档 v0.6（`docs/requirements/01-m1-desktop-backend-and-nacos.md`）与代码基线 v0.4.0（main `40ed1f7`）。设计只覆盖 M1；M2（高阶 Agent 工作流/OpenAPI 契约）与 M3（Server/HTTP Admin/SSE）只保留可复用边界，不实现。

| 文档 | 内容 | 主要对应需求 |
|---|---|---|
| [00-architecture-and-control.md](./00-architecture-and-control.md) | 增量架构、模块边界、ControlService/ServiceRuntimeManager（含 restart/dataDir）/EventService/Settings/Transfer/Profile/Nacos、控制面错误模型、Tauri/MCP/前端适配与 ARC-01~06 | 需求 01 §0、§4.11、§7、§11；ARC、NFR-MAINT、可服务端化约束 |
| [01-domain-storage-and-matching.md](./01-domain-storage-and-matching.md) | 领域模型、RSP-08 单一响应模型与 charset 统一解析、旧数据映射/部分兼容、SQLite 迁移 SQL（NOT NULL/FK 重建）、Repository 接口、并发 revision、确定性匹配 MAT-01~07 | RSP-01/02/06/07/08、MAT-01~07、CMP-01~05、RUN-02/03、IMP schema |
| [02-proxy-runtime-and-bank-profile.md](./02-proxy-runtime-and-bank-profile.md) | 代理运行时、结构化响应/framing/HEAD/OPTIONS/charset、上游 URL/TLS(rustls)/超时/大小/错误码/hop-by-hop、故障注入、脚本运行时池、原始字节与纯 Rust 密码学/字符集 host API、银行 Profile/KeyRef/SecretStore/回调、两份合成模板说明 | RSP-03~11、UP-01~06、NFR-PERF/REL/SEC、银行 Profile、AC-10/15 |
| [03-events-scenarios-import-export.md](./03-events-scenarios-import-export.md) | RequestEvent（charset/match reason/schemaVersion）、capture 唯一脱敏/截断、count+bytes 有界队列、查询/计数/清空/导出、脱敏/raw 与 MCP 安全投影、录制转规则 charset、场景管理、YAML/JSON v1 导入导出/dry-run/原子/upsert/prune/secret 扫描、HAR P1 | REC-01~07、SCN-01~04、IMP-01~05、NFR-SEC/DATA、UI-02/03/05 |
| [04-nacos.md](./04-nacos.md) | Nacos 2.3.0 OpenAPI/鉴权（none/username_password/access_token、SecretStore/env）/注册/心跳（冻结 grouped serviceName 契约）/注销/动态 reconcile、上游发现（成功空列表 vs 失败 stale）/缓存/轮询/自排除/503、隔离护栏、注册/发现分离、NAS 验证部署 | NAC-01~08、UP-02、NFR-REL-03、AC-08/11 |
| [05-mcp-and-ui.md](./05-mcp-and-ui.md) | MCP 默认后端启动/settings 迁移、Weak 所有权、Host/Origin 安全、旧 13 工具兼容（部分更新/无 confirm 绕过）、42 个新工具 schema/覆盖矩阵、安全投影、instructions、stdio；UI 信息架构/启动错误页/API 适配边界 | MCP-01~10、UI-01~09、ARC-04、AC-13/14 |
| [06-testing-acceptance-and-rollout.md](./06-testing-acceptance-and-rollout.md) | 测试策略/环境/三平台 CI、测试 ID 与文件落点、AC-01~15 逐条证据、实现切片与交付物、风险与未决项 | 需求 01 §9~12、全部 P0/P1 验收 |
| [07-traceability.md](./07-traceability.md) | 需求 01 全部编号 → 设计章节 → 可引用测试 ID（`T-<需求编号>`）与文件落点追溯矩阵 | 需求 01 全部编号（RUN/UI/MAT/UP/RSP/REC/SCN/NAC/IMP/CMP/ARC/MCP/NFR/AC） |
| [08-performance-benchmark.md](./08-performance-benchmark.md) | 可执行性能基准方案（工具、并发模型、时长、P95 定义、脚本落点、结果模板） | NFR-PERF-01/02、AC-09/12 |
| [templates/](./templates/README.md) | 两个合成银行 Profile 模板（service.yaml/script.js/vectors.json/test-only keys） | RSP-09/10、AC-15 |

## 关键设计决策（ADR 摘要）

| # | 决策 | 理由 |
|---|---|---|
| D-01 | 新增 `core::control` 作为唯一控制面；`RuleStore` 保留为规则/场景/变体子服务并接入 `ServiceRuntimeManager`；Tauri command、MCP tool 都只做薄适配 | 满足 ARC-01~06，M2/M3 可直接复用，不把语义分叉到 UI/MCP |
| D-02 | 规则执行使用不可变 `RuleSnapshot` 原子替换，所有匹配/优先级/禁用/条件逻辑集中在 `matcher`；per-service 写锁 + service revision CAS 防旧快照覆盖 | 修复当前 matcher 与运行表一致性、HashMap 顺序不确定、UI/MCP 并发丢更新（MCP-04） |
| D-03 | 响应统一为 `MockResponseSpec`（kind/status/headers/contentType/charset?/bodyEncoding/body），旧字段只做输入映射/迁移与局部兼容更新，不做长期双写；Content-Type charset 显式冲突拒绝，Profile.defaultCharset 仅作缺省；最终响应拒绝 1xx | 满足 RSP-08/01 与评审阻塞 4/5；静态/脚本/响应集/UI/MCP/YAML 共用一个模型 |
| D-04 | 保留 `mock_service.target_url` 作为只读兼容列，新增 `upstream_json`；新逻辑只读写 `upstream` 模型 | SQLite 迁移可回退/兼容旧读，旧命令字段可继续映射 |
| D-05 | 银行场景按“每家一份 Profile + 脚本 + KeyRef”建模，不内置银行 SDK；P0 提供通用密码学原语+字符集 API+原始字节；SM2/SM3/SM4 与基础回调默认 P1；提供合成模板 A/B | 多家银行协议不统一，避免 core 被单一银行绑死；AC-15 用可执行 templates/vectors 验收 |
| D-06 | 事件由 `EventService::capture` 在入队前**唯一**完成脱敏、截断/省略与 count+bytes 双上限有界入队；worker 只批量持久化/broadcast；MCP/导出始终安全投影（raw 存储 body 省略），M1 无 allowRaw 绕过 | 修复 02/03 脱敏时序矛盾与内存风险；满足 REC-05/06、MCP-06 安全 |
| D-07 | SecretStore 使用本地文件引用存储（dataDir/secrets，0700/0600，原子写，内存 zeroize）；密钥解析、密码学与上游 TLS **纯 Rust**（PEM/PKCS#12 纯 Rust 矩阵 + rustls），不依赖系统 OpenSSL；JS 仅拿 keyRef | 满足 NFR-SEC-04 与跨平台构建（评审阻塞 11）；不给 QuickJS 暴露私钥明文，也不把密钥写进 YAML/事件/日志 |
| D-08 | Nacos 客户端使用 v1 OpenAPI，按 2.3.0 源码**冻结**契约：所有实例 API `serviceName=<group>@@<service>`、省略 `groupName`、beat URL/JSON grouped 一致；鉴权支持 none/username_password/access_token（SecretStore/env）；成功空列表立即 503，失败才允许 stale | v1 与 Nacos 2.3.0 兼容且避免 beat 分组已知坑；成功空列表不能用旧缓存绕过最新下线（NAC-05） |
| D-09 | MCP 默认启动由 Tauri `setup` + `SettingsService` 持久化驱动，不依赖前端 localStorage/UI；旧 localStorage 偏好一次性迁移；McpManager/McpTools 只持 `Weak<ControlService>` | 满足 MCP-02/ARC-05；无 UI 也能启动，打破强引用环 |
| D-10 | 不实现 Server/HTTP Admin/SSE/流式/WS/gRPC/跨进程状态/回调持久化队列/入口 TLS；这些只在接口边界留扩展点 | 严守 M1 范围，避免设计与实现蔓延到 M2/M3 |
| D-11 | 数据目录优先级 `--data-dir` > `MOCKPROXYRS_DATA_DIR` > 平台默认；启动/迁移失败进入可展示 `StartupError`/错误页而非 panic；服务生命周期增加 `restart_service`（停止注销→bind→注册） | 满足 RUN-01/02 与评审阻塞 7/8；数据/密钥/日志统一目录与权限/备份基线 |
| D-12 | 测试用例统一用 `T-<需求编号>` 可引用 ID，06 §2.1 给出测试文件落点，07 逐项映射；性能基准独立为 08 并提供脚本/loadgen/结果模板 | 评审要求可执行、可验收追溯（非阻塞项） |

## 术语与约定

- 需求编号（RUN/UI/MAT/UP/RSP/REC/SCN/NAC/IMP/CMP/ARC/MCP/NFR/AC）沿用 `docs/requirements/01-m1-desktop-backend-and-nacos.md`。
- 测试 ID 统一为 `T-<需求编号>`（如 `T-RSP-10`、`T-NFR-COMP-01`、`T-AC-15`）；测试集/文件落点见 [06 §2.1](./06-testing-acceptance-and-rollout.md#21-测试用例-id-与文件落点)。
- 时间戳统一为 Unix epoch 毫秒（`i64`）；数据库布尔值用 `0/1`，Rust/JSON 用 `bool`。
- JSON/序列化统一 camelCase；YAML 字段也使用 camelCase（与现有前端/API 一致），schema 版本为 `schemaVersion: 1`。
- 除特别说明外，设计中的“P0/P1”与需求优先级一致；P1 未完成不影响 M1 P0 验收，但必须在交付说明列出。
- “安全投影”指 `mcp_safe_view`：即使 `rawMode` 开启，也重新脱敏 headers，并对 raw 存储事件省略 body（`redacted=true, *Omitted=true`），不提供 MCP 读 raw 的绕过参数。
- “冻结契约”指已按 Nacos 2.3.0 源码/当前设计固定请求形态，不再以 NAS 实测结果作为契约未定项；NAS 验收失败按实现缺陷修复。

## 评审记录

### 轮次 1（独立评审，对照需求 v0.6 + 现有代码）

**结论：不通过（11 个阻塞问题 + 16 条非阻塞建议）。** 本次修订升版为 v0.2，以下逐项落实；未修改功能代码、未运行项目构建/测试、未操作服务器（仅离线校验了文档内 YAML/JSON 语法与两个合成模板的脚本/向量一致性）。

#### 阻塞问题（11/11 已修订）

| # | 评审问题 | 修订摘要 | 落点 |
|---|---|---|---|
| B1 | RSP-10/AC-15 密码学与字符集 API 不足（缺对称/原始 KeyType、raw 格式、AES IV/PKCS#7/长度、GBK 编解码、Profile.defaultCharset 作用、两个模板与测试向量） | 增加 `SymmetricKey`/`RawSecret` 与 `raw_base64/raw_hex/raw_utf8`；明确长度/algorithmHint/AES 显式 16-byte IV/PKCS#7/密钥 16/32 bytes/无缺省 IV；新增 `crypto.encodeCharset/decodeCharset` 与严格往返约定；统一 effective charset 优先级；新增 `docs/design/templates/profile-a|b/` 实际 service.yaml、script.js、vectors.json、test keys 与 README | 01 §2.3/§2.4；02 §3.1/§3.3/§7.1-7.4；05 §4.2/§6.5；templates/ |
| B2 | 事件脱敏/截断时序矛盾、队列可能内存失控 | 唯一归属改为 `EventService::capture` 入队前；Redactor+truncate/omit+maxRedactionBytes 规则；worker 只持久化/广播；队列 count(4096)+bytes(64MiB) 双上限丢最旧并计数；raw 内存边界明确；补 burst/慢/失败存储/有界测试 | 00 §3.4；02 §2；03 §1.2/§1.4；06 §2.2 |
| B3 | RequestEvent 缺 charset，GBK 录制转规则失真 | 增加 `request_body_charset`/`response_body_charset`（DB+领域+事件）；非 UTF-8/二进制按 base64+charset 保存；`event_to_rule` 原样保留 encoding/charset/contentType；补 GBK/GB18030 端到端测试 | 01 §2.4/§3.3；03 §1.1/§1.5；06 §2.2 |
| B4 | Content-Type charset 与 MockResponseSpec.charset 不一致 | `charset` 改为 `Option<Charset>`；contentType charset 解析为实际来源，与显式冲突保存拒绝 `INVALID_RESPONSE`；未显式时按 contentType → Profile.defaultCharset → utf-8；文本响应自动追加/规范化 Content-Type；脚本走同一解析器；补冲突测试 | 01 §2.3；02 §3.1/§3.2；05 §3/§4.1；06 §2.2 |
| B5 | RSP-08 旧 MCP 字段“部分更新”未定义 | 明确 `response` 全量替换；仅 `mock_response` 保留 kind/其他字段只改 body，仅 `use_script` 只改 kind，旧两字段同时改 kind+body 保留其余；`update_response_variant` content 可省略、仅 content 改 body 保留 kind；`list_response_variants` 返回 canonical `response` + 派生兼容字段；冲突 `RESPONSE_CONFLICT`；补兼容测试 | 01 §4.2；05 §3/§4.2；06 §2.2 |
| B6 | IMP-01/02 YAML/JSON schema 不完整 | JSON 升为 P0 与 YAML 同 schema/dry-run/原子 apply；补 `UpstreamConfig::Nacos` round-trip、`MockService.redaction`、`nacosConnections.authMode/username/passwordEnv/accessTokenEnv`；导出 secret 扫描覆盖规则/回调 header、URL userinfo、脚本/body 疑似 Token/私钥（脱敏 warning 或 `SECRET_FIELD_FORBIDDEN`） | 03 §3.1/§3.2；05 §4；06 §2.2 |
| B7 | RUN-02 数据目录不可配置、损坏 DB `.expect` panic | 固定 dataDir 优先级（`--data-dir` > `MOCKPROXYRS_DATA_DIR` > 平台默认）；DB/logs/secrets/备份统一基于它；旧目录升级说明；`SqliteRepository::new` 失败映射 `StartupError`（`DATABASE_CORRUPT` 等），Tauri 保留窗口显示错误页、MCP 不启动、不自动删除 DB；补自定义目录/损坏 DB/旧库升级测试 | 00 §3.3/§3.5/§5.1；05 §1.1/§6.1；06 §1/§2.2 |
| B8 | RUN-01 缺服务重启 | 增加 `ControlService::restart_service`、Tauri command、MCP `restart_service`、UI 重启按钮；语义固定为停止（注销 Nacos、释放端口）→ bind → 注册；失败置 Error；停止注销失败仍本地重启并 warning；补 bind 失败/端口占用/注销失败/已停止重启测试 | 00 §3.1/§3.3；04 §4.1/§4.2；05 §4.1/§4.2/§6.1；06 §2.2 |
| B9 | MCP-05 缺按条件计数 | 增加 `count_events` MCP 工具 P0 + `EventRepository::count_events`；`EventQuery/EventPage` 增加共享过滤与 `total`；补按 service/rule/mode/status/time 计数测试 | 01 §5；03 §1.3；05 §4.1/§4.2；06 §2.2 |
| B10 | raw 模式经 MCP 事件查询泄露明文 | M1 不支持 MCP 读 raw：`query_events/get_event` 始终返回 `mcp_safe_view`；headers 重新脱敏，`redacted=false` 存储事件的 body 置 null/omitted/redacted=true；无 `allowRaw`；`export_events` 同样安全投影；补 rawMode 开启但 MCP 无明文安全测试 | 03 §1.4/§1.6；05 §2/§4.2；06 §2.2 |
| B11 | openssl 跨平台构建风险 | 不依赖系统 OpenSSL：上游 TLS 改 rustls + webpki-roots；密钥解析/PKCS12/密码学纯 Rust（支持矩阵：PEM/PKCS8/PKCS1、PKCS12 PBES2/AES 与 3DES 常见 PBE，不支持算法 `UNSUPPORTED_KEY_FORMAT`，JKS 不支持）；三平台 CI matrix + `cargo tree` 无 openssl/native-tls；UI-09 与此矩阵一致 | 02 §4.3/§7.2；05 §6.5；06 §1/§6；README D-07 |

#### 非阻塞建议（16/16 已处理）

| # | 建议 | 处理 | 落点 |
|---|---|---|---|
| N1 | NAC-01 补环境变量凭证与预配置 accessToken | 增加 `passwordEnv`/`accessTokenEnv`、`authMode=access_token`、secretRef/env 互斥与优先级、缺失错误 `NACOS_CREDENTIALS_MISSING`、掩码/不落日志/不导出；YAML round-trip 仅含非敏感用户名/env 名 | 01 §2.4/§3.3；03 §3.1；04 §1.1/§2.1；05 §4.2；06 §2.2 |
| N2 | Nacos 发现 stale 与 503 语义 | 查询成功但过滤后为空 → 立即 503 `NACOS_NO_UPSTREAM_INSTANCE` 不用 stale；查询失败 → 缓存非空且 ≤ stale_max(30s) 用 stale + warning，否则 503 `NACOS_UPSTREAM_UNAVAILABLE` | 04 §6；02 §3.4；06 §2.2 |
| N3 | 冻结 Nacos v1 beat 精确契约 | 所有实例 API grouped `serviceName=<group>@@<service>`、省略 `groupName`、namespaceId 仅非 public；beat URL/JSON serviceName 完全一致；成功判定含 `clientBeatInterval`；保留 15s/30s 健康验收但不再“以实测为准” | 04 §1.2/§3；04 §8；06 §2.2/§6 |
| N4 | MCP-03 P0 与 P1 边界（场景复制） | `clone_scenario` 升 P0（含 `include_rules`），MCP-03 覆盖矩阵同步；`get_settings/update_settings` 明确保留 P1 例外；工具计数更新为 42（P0 36 + P1 6） | 00 §3.1；03 §2；05 §4.1/§4.2/§4.3 |
| N5 | CMP-05 与 05 §3 confirmModeChoice 矛盾 | 删除 `confirmModeChoice`/`confirm_mode_choice`；仅 `set_rule_mode` 或 patch 中显式 `mode` 字段清除迁移标记并审计；`set_rule_enabled(true)`/无 mode update 返回 `RULE_REQUIRES_MODE_CHOICE` | 01 §4.2；05 §3/§4.1/§6.2；06 §2.2 |
| N6 | MCP-04 并发编辑丢数据 | per-service 写锁 + `mock_service.revision` 事务递增 + snapshot CAS（只接受更大 revision）+ mutation 可选 `expected_revision`，冲突 `REVISION_CONFLICT`；UI/MCP 并发测试 | 00 §3.1/§3.2；01 §2.1/§3.1/§5/§6；05 §3/§4；06 §2.2 |
| N7 | 未命中原因可观测 | RequestEvent 增加 `match_reason`/`unmatched_reason` 固定枚举，DB/事件/UI/MCP 可见；`explain_match` 保持 P1 | 01 §2.4/§6.2；03 §1.1；05 §6.4；06 §2.2 |
| N8 | McpManager 强引用环 | `McpManager` 与 `McpTools` 只持 `Weak<ControlService>`，`attach` 注入；工具调用 upgrade；明确所有权图与 drop/计数测试 | 00 §5.2；05 §1.1/§1.3；06 §2.1/§2.2 |
| N9 | REC-07 事件导出 P1 未设计 | 新 03 §1.6：`export_events`（过滤/limit/cursor、JSON envelope `schemaVersion:1`、始终安全投影、raw 存储省略 body、不提供 raw 选项）；MCP `export_events` P1、UI P1、`ControlService::export_events` | 00 §3.1/§3.4；03 §1.6；05 §4；06 §2.2 |
| N10 | 性能基准不可执行 | 新增 08：`bench/loadgen` Rust 负载生成器、`core/examples/m1_bench_proxy.rs`、`scripts/bench/run-m1-perf.sh`、P95 定义（hdrhistogram）、3 轮中位数、结果模板、CI 烟测 | 08 全文；06 §1/§2.2；07 |
| N11 | 数据/schema 完整性、时间戳、备份、权限 | 009/010 重建表保证 `service_key NOT NULL UNIQUE`、`scenario_id NOT NULL FK RESTRICT`、`response_json NOT NULL`；迁移后 `foreign_key_check`；连接池每连接 `foreign_keys=ON`；统一 epoch ms 并说明旧 rowid 映射；事件 `schemaVersion`；WAL 在线 `VACUUM INTO`/停机 checkpoint 备份；权限矩阵 0700/0600 | 00 §3.3；01 §3；03 §1.1/§1.6；06 §1/§2.2 |
| N12 | Header/响应保真（CRLF/hop-by-hop/1xx） | Header 值拒绝 CR/LF/NUL/C0 控制字符（HTAB 除外）；上游响应剔除 hop-by-hop/Connection 声明头并重算 Content-Length；明确拒绝最终 1xx 并给出与 RSP-01 100–599 的对齐说明/测试 | 01 §2.2/§2.3；02 §3.1/§3.4/§4.2；06 §2.2 |
| N13 | SCN-03/04 P1 状态不清 | `clone_scenario` 控制层/MCP P0（UI 复制入口 P1）；SCN-03 Header 覆盖明确 P1 + `scenarioOverride` 默认 disabled，未实现则交付说明延期且不默认开启 | 00 §3.5；03 §2；05 §6.3；06 §2.2 |
| N14 | IMP-05 业务接入文档缺失 | 明确交付 `docs/guides/third-party-base-url.md`（第三方 base URL 覆盖/Vite/Feign/SDK 限制）与 `docs/guides/nacos-local.md`（Nacos 接入），同步 README/MCP instructions；06 交付物与 07 IMP-05 映射 | 06 §7；07 IMP-05；05 §6 |
| N15 | 追溯矩阵无测试 ID/落点，部分编号无实质设计 | 06 §2.1 增加测试 ID 目录与文件落点；07 全表改用 `T-<需求编号>` + 文件/证据；REC-07/RUN-02/IMP-02/RSP-10/MCP-05/NFR-COMP-01 均有实质设计与测试 | 06 §2.1/§3/§4；07 全文 |
| N16 | Profile/导出安全与默认 charset 生效规则 | Profile.defaultCharset 优先级/生效位置落文；Profile 模板/脚本/vectors 落 templates；导出 secret 扫描覆盖规则/回调 headers、URL userinfo、脚本/body 疑似 Token/私钥；回调模板安全约束 | 01 §2.3；02 §7/§8；03 §3.1；templates/README.md |

### 轮次 2（独立复审，对照需求 v0.6 + v0.2 设计 + 现有代码）

**结论：有条件通过（0 阻塞；第 1 轮 11/11 阻塞已实质修复；8 项重要问题 + 非阻塞建议）。** 已按清单修订为 v0.3，未修改功能代码、未运行项目构建/测试、未操作服务器。

#### 重要问题（8/8 已修订）

| # | 复审问题 | 修订摘要 | 落点 |
|---|---|---|---|
| I1 | 07 追溯矩阵错引 / NFR-MAINT-01 未闭环 | 07 AC-02 改 `T-UP-02/T-REC-03/T-RSP-02`，AC-03/05/06/10/11/12/15 与 06 §3 精确对齐；03 §1.5 GBK 回放引用改 `T-REC-03`；06 §2.1 新增独立 `T-NFR-MAINT-01` 行（fmt/clippy/前端 lint+type-check+build/边界脚本/instructions+README 同步），删除 `T-NFR-COMP-02（T-NFR-MAINT-01）` 别名 | 06 §1/§2.1/§2.2/§4/§5/§7；07 全表；03 §1.5 |
| I2 | Nacos NAS 场景 1 与个人 namespace 拓扑矛盾 | 04 §6/§7.3/§7.5 与 06 AC-08 改为：A 在 `mock-personal`，mockproxy 未启动/未注册时 A 调 b-service 得到无实例/503（不直连 dev-real）；真实 B 可见性/转发由 mockproxy 的 `real-nacos` upstream discovery 单独验证（未命中/forward/record 事件证明）；若需 A 直连真实 B，A 另配 discovery 指向 `dev-real` 且 mockproxy 同发现域注册，禁止把 B 注入个人 namespace | 04 §6/§7.3/§7.5；06 §2.2/§3 AC-08 |
| I3 | MCP ResponseSpec schema 与 01 默认值语义冲突 | 05 ResponseSpec 去掉 `required`，所有字段可省略并声明默认（kind=static/status=200/headers=[]/contentType=null/charset=null/bodyEncoding=text/body=""）；`response` 提供时 create/update/variant 一律“全量替换 + 缺省补默认”，不保留旧 response 未提供字段；01 §4.2 同步；06 增补测试 | 05 §4 schema/§3/§4.2；01 §4.2；06 §2.2 |
| I4 | clone_scenario 的 selectedVariantId 重映射 | 03 §2/05 §4.2 明确建立 `oldVariantId -> newVariantId` 映射，源 selectedVariantId 在映射中则重映射，否则置 null；`include_rules=false` 不携带旧 selectedVariantId；06 补“含选中变体且 includeRules=true”测试 | 03 §2；05 §4.2；06 §2.2 |
| I5 | 事件头 BTreeMap 无法承载重复头 | 01 RequestEvent 头改为有序 `HeaderEntry[]`（name+value，保留重复/顺序）；03 §1.1/§1.4/§1.5 脱敏逐项按名大小写不敏感掩码，`event_to_rule` 从有序列表恢复响应头、过滤 hop-by-hop/CL/TE、Content-Type 归 content_type，保留 Set-Cookie 重复头；05 查询/UI 类型同步；06/07 补测试与设计引用 | 01 §2.4；03 §1.1/§1.4/§1.5；05 §4.2/§6.4；06 §2.2；07 REC-01/02/03 |
| I6 | capture 同步调用与 `tokio::sync::Mutex` 不自洽 | 00 §3.4/03 §1.2 改同步 `std::sync::Mutex`（或 `parking_lot::Mutex`）保护短临界区 + `Notify::notify_one()` 同步唤醒；capture 不持锁跨 await、不 await 存储/推送；06 补 burst/慢存储测试；08 新增 capture 高并发 RSS 场景与阈值（P=20×8MiB、队列≤64MiB、峰值上界与重复 burst 增长≤64MiB） | 00 §3.4；03 §1.2；06 §2.2；08 §2/§3/§5/§6 |
| I7 | MockRule/Scenario 返回 revision 但 01 模型无字段 | 01 §2.1 明确权威版本是服务级 `MockService.revision`（009 持久化，每次写事务+1）；规则/场景/变体持久表不存独立 revision，但 Service/Rule/Scenario/Variant DTO 统一输出 `revision`=owning service revision；mutation 接受 `expected_revision`，冲突 `REVISION_CONFLICT` 含 currentRevision+对象；00/05/06 同步 | 01 §2.1/§5；00 §3.2；05 §4.2；06 §2.2 |
| I8 | NFR-MAINT-01 的 CI 计划与测试落点 | 06 §1 新增质量门禁行；§2.1 独立 `T-NFR-MAINT-01` 行（.github/workflows/ci.yml + scripts/check-boundaries.sh + scripts/check-docs.sh + core/tests/schema_contract_m1.rs），覆盖 fmt/clippy/前端 lint+type-check+build/边界/instructions+README 同步；§4/§5/§7 与 07 统一 | 06 §1/§2.1/§4/§5/§7；07 NFR-MAINT/AC-12 |

#### 非阻塞项（一并落文）

| # | 项 | 处理 | 落点 |
|---|---|---|---|
| J1 | accessToken 不刷新 vs NAC-07 | 自动刷新仅针对 `username_password`；`access_token` 为 P1 便利项，401/过期明确报错并提示改用用户名密码/重新配置，不登录不刷新 | 04 §1.1/§2.1/§7.4/§8；06 §2.2/§6.1 |
| J2 | McpManager 所有权形状统一 | 统一为 ControlService 持 `Arc<McpManager>`，Manager 持 `Weak<ControlService>` + `tokio::sync::Mutex<Option<McpHttpServer>>`，Server 持 `Arc<McpTools>`，Tools 持 Weak<ControlService> | 00 §5.2；05 §1.1；06 §2.2 |
| J3 | EventQuery.mode=none | 明确映射 SQL `mode IS NULL`，query/count 共用；补测试 | 01 §5；03 §1.3；05 §4.2；06 §2.2 |
| J4 | RSP-10 错误映射 | `KEY_REF_NOT_FOUND`/`SECRET_NOT_FOUND`/`UNSUPPORTED_ALGORITHM`/`CRYPTO_FAILED`/`INVALID_PKCS12`/`UNSUPPORTED_KEY_FORMAT` 纳入结构化 500 代理错误与事件 error_code，无密钥材料 | 02 §3.4；06 §2.2；07 RSP-10/AC-15 |
| J5 | NAC-04 显式 namespace/group | connection 级非默认显式配置也算显式；仅最终有效值为 public/DEFAULT_GROUP 时走 allowSharedTarget 护栏，prod/unknown 仍阻断 | 04 §5；06 §2.2 |
| J6 | Nacos serverAddr userinfo | 保存校验禁止 userinfo；导出 secret 扫描纳入 `nacosConnections[].serverAddr`（拒绝 `http://user:pass@...`） | 03 §3.1；04 §1.1；06 §2.2 |
| J7 | YAML match.type 推导 | 非正则含 `?`→fullUrl，否则 path；无 query 时 path==fullUrl 语义等价、含 query 区分，不新增字段；补 round-trip/等价测试 | 03 §3.1；06 §2.2 |
| J8 | T-IMP-05 文件落点统一 | 06/07 均统一为 `scripts/check-docs.sh + docs/guides/third-party-base-url.md + docs/guides/nacos-local.md` | 06 §2.1；07 IMP-05 |
| J9 | Profile A 确定性 IV | templates/README 明确确定性 IV 仅用于合成向量复现，不得作为真实协议默认；真实模板用随机/协议约定 IV 并配 MAC/签名 | templates/README.md |
| J10 | 08 性能/内存 | 新增 capture 高并发 RSS 场景、参数、峰值公式与重复 burst 增长阈值，并接入 NFR-PERF-02 | 08 §2/§3/§5/§6；06 §2.2 |
| J11 | P1 延期清单 | 06 §6.1 固定列出 RSP-05、MAT-06、UP-06、SCN-03、SM2/3/4、RSP-11、IMP-04、REC-07、CMP-04、ARC-06、explain_match、export_events、import_har、trigger_callback、get/update_settings、access_token 等及验收口径；交付说明逐项核对，不得静默遗漏 | 06 §6.1/§7 |

### 版本记录

| 版本 | 日期 | 说明 |
|---|---|---|
| v0.1 | 2026-12-21 | 初版 M1 设计（基于需求 v0.6） |
| v0.2 | 2026-12-21 | 按独立评审轮次 1（11 阻塞 + 16 非阻塞）修订；新增 08 性能基准与 templates 合成银行模板；供复审 |
| v0.3 | 2026-12-21 | 按独立复审轮次 2（有条件通过：0 阻塞 + 8 重要问题 + 非阻塞）修订；补齐追溯/CI 质量门禁、Nacos 拓扑、ResponseSpec 默认、clone 变体重映射、有序 HeaderEntry、同步队列锁/RSS、revision DTO 与 P1 清单；供实现启动 |

## 需求 §11 设计覆盖对照

| 需求 01 §11 要求 | 设计位置 |
|---|---|
| 基于 v0.4.0（RuleStore、core/mcp、响应集、迁移 005~008）增量改造与模块边界 | [00 §2-§3](./00-architecture-and-control.md)、[01 §2-§3](./01-domain-storage-and-matching.md) |
| 控制层解耦、Tauri/MCP 薄适配、服务生命周期（含 restart）、错误模型、ARC-01~06 | [00 §3-§7](./00-architecture-and-control.md)、[05 §2](./05-mcp-and-ui.md) |
| 领域模型、SQLite 迁移（NOT NULL/FK）、移除 forward_and_record、旧字段映射/部分兼容、Repository 接口 | [01 §2-§5](./01-domain-storage-and-matching.md) |
| RSP-08 单一响应模型、charset 统一解析与旧 MCP/旧字段兼容映射 | [01 §2.3/§4](./01-domain-storage-and-matching.md)、[05 §3/§4](./05-mcp-and-ui.md) |
| 确定性匹配 MAT-01~07 | [01 §6](./01-domain-storage-and-matching.md) |
| 代理运行时、响应保真、上游、错误语义、故障、脚本并发隔离、纯 Rust 密码学/字符集/Profile/回调/templates | [02 全文](./02-proxy-runtime-and-bank-profile.md)、[templates/](./templates/README.md) |
| 事件、脱敏/raw 安全投影、录制转规则 charset、场景、YAML/JSON 导入导出/HAR、事件导出 | [03 全文](./03-events-scenarios-import-export.md) |
| Nacos 2.3.0 客户端/OpenAPI 冻结契约/鉴权（secret/env/accessToken）/生命周期(restart)/reconcile/发现/护栏/NAS 部署 | [04 全文](./04-nacos.md) |
| MCP 默认启动、安全、旧 13 工具兼容、42 新工具与 schema、覆盖矩阵、instructions、stdio；UI/API 边界 | [05 全文](./05-mcp-and-ui.md) |
| 测试计划、测试 ID/落点、AC-01~15 证据、追溯、实现切片、性能基准、风险/未决 | [06 全文](./06-testing-acceptance-and-rollout.md)、[07 追溯矩阵](./07-traceability.md)、[08 性能基准](./08-performance-benchmark.md) |

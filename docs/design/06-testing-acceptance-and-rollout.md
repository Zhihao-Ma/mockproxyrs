# 06 测试计划、验收映射与实现切片

版本：v0.3（2026-12-21，评审轮次 2 修订）

本文把需求 01 的 P0/P1、AC-01~15 映射到设计章节/测试 ID/测试落点/证据，并给出实现交付切片与风险。测试以“不依赖 Tauri 的控制层测试 + 桌面端/前端集成 + NAS Nacos 联调 + 三平台 CI”为主。

## 1. 测试环境与工具

| 类型 | 环境/工具 | 说明 |
|---|---|---|
| Rust 单元/集成 | `cargo test`（core 优先，不启 Tauri） | 使用 `SqliteRepository::in_memory()`/临时 dataDir、临时目录 SecretStore、tokio 测试时钟、内存/本地 mock upstream（hyper 测试服务）；`T-RUN/T-CMP/T-MAT/...` 文件落点见 §2.1 |
| 控制层无 Tauri | `core::control` 集成测试 | `ControlService` 全流程（服务/规则/场景/事件/导入导出/Nacos 状态/MCP 状态），断言无 `tauri` 依赖 |
| 数据目录/损坏 DB | 临时目录 + CLI/env 注入 + 损坏文件 fixtures | `--data-dir` > `MOCKPROXYRS_DATA_DIR` > 默认目录；损坏 DB 不 panic，返回 `DATABASE_*` 启动错误；WAL 备份/权限 |
| 跨平台 CI 构建 | `.github/workflows/ci.yml`（Linux/macOS/Windows matrix）+ Tauri 构建 matrix | 运行 core 全测、crypto fixtures、`cargo tree -p mockproxyrs-core` 断言无 `openssl`/`native-tls`；Tauri 前端 build；无系统 OpenSSL 安装步骤 |
| 质量门禁（NFR-MAINT-01） | `.github/workflows/ci.yml` + `scripts/check-boundaries.sh` + `scripts/check-docs.sh` + `core/tests/schema_contract_m1.rs` | `cargo fmt --all --check`；`cargo clippy --all-targets --all-features -- -D warnings`；前端 `npm run lint` / `type-check` / `build`；`@tauri-apps` 仅 api 层且 core 无 tauri 依赖；MCP `instructions`/README 同步测试；任一失败阻断合并 |
| 桌面端 | `cargo test`（desktop 可编译检查）+ 手工/自动化 UI 流程 | Tauri command 薄适配 smoke；不依赖真实窗口的测试下沉 core |
| 前端 | `npm run type-check` / `npm run build` + UI 验收清单 | 检查 `@tauri-apps` import 边界；关键页面手动流程记录到 `docs/verification/ui-m1.md` |
| MCP E2E | core 测试启动真实 `McpHttpServer` + HTTP 客户端；`mcp-bridge` 进程/函数测试 | HTTP + stdio；Host/Origin/错误码/工具 schema/安全投影/并发 revision/Weak 引用释放 |
| 安全/脱敏 | 合成敏感请求/响应 + 扫描输出 | 事件、Channel、日志文件、导出、MCP 结果全链路无明文；rawMode 开启时 MCP/导出仍无明文 |
| 性能基准 | 参考环境 4 vCPU/8 GiB；`bench/loadgen` + `core/examples/m1_bench_proxy.rs` + `scripts/bench/run-m1-perf.sh` | 方法/P95/结果模板见 [08-performance-benchmark.md](./08-performance-benchmark.md)；静态 Mock ≥300 RPS@50 并发/P95≤50ms；透传 100 RPS 额外 P95≤20ms |
| 银行密码学向量 | 标准测试向量 + `docs/design/templates/` 合成 Profile A/B | 纯 Rust RSA/HMAC/AES/Hash/Base64/Hex、PEM/PKCS12/raw；SM 如 P1 启用；模板 A/B `vectors.json` 为可复现验收样例 |
| NAS Nacos 联调 | NAS `dev` 受限账号 + rootless Docker；Nacos 2.3.0 + Boot 2.7.18/Cloud 2021.0.9/SCA 2021.0.6.2/JDK8 | 数据仅 `/home/dev`；容器内存限制；Nacos 鉴权开启；未鉴权模式仅本机回环/自动化；记录验证证据 |

测试数据与清理：每个测试使用独立临时 DB/数据目录/端口 0；NAS 验证容器/卷/进程有明确清理步骤，不写 `/home/dev` 之外。

## 2. 测试层次与重点

### 2.1 测试用例 ID 与文件落点

`T-<域>-<编号>` 是 07 追溯矩阵引用的测试用例 ID；实现时每个 ID 至少对应下表中的文件/用例名（可拆多个测试函数但 ID 保持一致，便于验收逐项勾选）。`T-AC-01`、`T-AC-02`、`T-AC-03`、`T-AC-04`、`T-AC-05`、`T-AC-06`、`T-AC-07`、`T-AC-08`、`T-AC-09`、`T-AC-10`、`T-AC-11`、`T-AC-12`、`T-AC-13`、`T-AC-14`、`T-AC-15` 是验收证据汇总，引用对应领域的 T-ID 与报告。

| 测试集 ID | 范围 | 文件落点（计划） |
|---|---|---|
| `T-RUN-01`、`T-RUN-03`、`T-RUN-04` | 服务生命周期、restart、并发写/revision、优雅退出、日志 | `core/tests/control_lifecycle_m1.rs` |
| `T-RUN-02` | dataDir 优先级、损坏 DB 启动错误、旧库重启恢复、WAL 备份、权限 | `core/tests/storage_startup_m1.rs` |
| `T-CMP-01`、`T-CMP-02`、`T-CMP-03`、`T-CMP-04`、`T-CMP-05` | 迁移 009~011、NOT NULL/FK/foreign_key_check、时间戳、旧字段/模式选择 | `core/tests/migration_m1.rs` |
| `T-MAT-01`、`T-MAT-02`、`T-MAT-03`、`T-MAT-04`、`T-MAT-05`、`T-MAT-06`、`T-MAT-07` | 匹配全序、禁用、冲突、条件 P1、match_reason/unmatched_reason | `core/tests/matching_m1.rs` |
| `T-UP-01`、`T-UP-02`、`T-UP-03`、`T-UP-04`、`T-UP-05`、`T-UP-06` | 上游 URL/Header/响应 hop-by-hop 剔除/TLS rustls/超时/大小/错误码/Nacos 实例选择 | `core/tests/upstream_m1.rs` |
| `T-RSP-01`、`T-RSP-02`、`T-RSP-04`、`T-RSP-05`、`T-RSP-06`、`T-RSP-07`、`T-RSP-08` | 结构化响应、charset 冲突、1xx 拒绝、HEAD/OPTIONS、故障、响应集、旧 MCP 部分更新映射 | `core/tests/proxy_response_m1.rs` |
| `T-RSP-03` | 脚本池并发/超时/上下文隔离/console 脱敏 | `core/tests/script_pool_m1.rs` |
| `T-RSP-09`、`T-RSP-10`、`T-RSP-11` | KeyType/raw/AES IV/PKCS#7/字符集、PKCS12 支持矩阵、模板 A/B 向量、回调 P1 | `core/tests/crypto_profile_m1.rs` + `docs/design/templates/*/vectors.json` |
| `T-REC-01`、`T-REC-02`、`T-REC-03`、`T-REC-04`、`T-REC-05`、`T-REC-06`、`T-REC-07` | 事件捕获编码/charset、队列 count+bytes、脱敏/raw、MCP 安全投影、录制转规则、count/export | `core/tests/events_m1.rs` |
| `T-SCN-01`、`T-SCN-02`、`T-SCN-03`、`T-SCN-04` | 场景 CRUD/激活/删除策略/P1 Header 覆盖（如实现）/clone P0 | `core/tests/scenarios_m1.rs` |
| `T-IMP-01`、`T-IMP-02`、`T-IMP-03`、`T-IMP-04` | YAML/JSON schema、Nacos upstream/redaction/auth round-trip、dry-run/原子/prune、secret 扫描、HAR P1 | `core/tests/import_export_m1.rs` |
| `T-IMP-05` | 第三方 base URL/Vite/Feign 接入指南、Nacos local 指南、README/instructions 同步 | `scripts/check-docs.sh` + `docs/guides/third-party-base-url.md` + `docs/guides/nacos-local.md` |
| `T-NAC-01`、`T-NAC-02`、`T-NAC-03`、`T-NAC-04`、`T-NAC-05`、`T-NAC-06`、`T-NAC-07` | 连接/凭证 env/accessToken/登录刷新、冻结 v1 契约（grouped serviceName/beat）、reconcile、restart、发现 stale/503、护栏 | `core/tests/nacos_unit_m1.rs`（mock HTTP 断言精确请求） |
| `T-NAC-08` | NAS Nacos 2.3.0 + Boot 2.7 demo、鉴权两种模式、15s/30s 健康、advertise 可达性 | `scripts/nas/verify-nacos.sh` + `docs/verification/nas-nacos-m1.md` |
| `T-MCP-01`、`T-MCP-02`、`T-MCP-03`、`T-MCP-04`、`T-MCP-05`、`T-MCP-06`、`T-MCP-07`、`T-MCP-08`、`T-MCP-09`、`T-MCP-10` | 默认启动/迁移、Host/Origin、旧 13 工具兼容、新 42 工具、并发 revision、raw 安全、stdio、Weak 引用释放 | `core/tests/mcp_e2e_m1.rs` |
| `T-UI-01`、`T-UI-02`、`T-UI-03`、`T-UI-04`、`T-UI-05`、`T-UI-06`、`T-UI-07`、`T-UI-08`、`T-UI-09`、`T-NFR-UX-01` | 规则/响应集/场景/监控/设置/启动错误页/导入导出/Profile/KeyRef 验收 | `web/tests/ui-m1.spec.ts`（能自动化的）+ `docs/verification/ui-m1.md` 清单 |
| `T-ARC-01`、`T-ARC-02`、`T-ARC-03`、`T-ARC-04`、`T-ARC-05`、`T-ARC-06` | 控制层无 Tauri、依赖边界、API 边界、MCP 生命周期 | `core/tests/architecture_m1.rs` + `scripts/check-boundaries.sh` |
| `T-NFR-SEC-01`、`T-NFR-SEC-02`、`T-NFR-SEC-03`、`T-NFR-SEC-04` | 脱敏全链路、TLS/凭证/KeyRef 无泄漏、MCP 回环、Nacos 隔离、MCP raw 安全 | `core/tests/security_m1.rs` |
| `T-NFR-REL-01`、`T-NFR-REL-02`、`T-NFR-REL-03` | 异常输入/上游/脚本/存储/端口/MCP 故障不崩溃、Nacos 故障隔离 | `core/tests/robustness_m1.rs` |
| `T-NFR-OBS-01` | requestId/状态/事件错误/排查信息日志 | `core/tests/observability_m1.rs` |
| `T-NFR-COMP-02` | schema 版本/旧库兼容/MCP 契约版本 | `core/tests/schema_contract_m1.rs` |
| `T-NFR-MAINT-01` | fmt/clippy、前端 lint/type-check/build、边界脚本（@tauri-apps 仅 api 层 & core 无 tauri 依赖）、instructions/README 同步 | `.github/workflows/ci.yml` + `scripts/check-boundaries.sh` + `scripts/check-docs.sh` + `core/tests/schema_contract_m1.rs` |
| `T-NFR-DATA-01` | 事件保留/体上限/清除不影响规则/备份 | `core/tests/events_m1.rs` + `storage_startup_m1.rs` |
| `T-NFR-PERF-01`、`T-NFR-PERF-02` | NFR-PERF-01/02 基准与内存/队列压力 | `scripts/bench/run-m1-perf.sh` + `docs/verification/perf-m1.md`；方法见 08 |
| `T-NFR-COMP-01` | 三平台构建/测试、无 OpenSSL 依赖断言 | `.github/workflows/ci.yml` |
| `T-AC-01`、`T-AC-02`、`T-AC-03`、`T-AC-04`、`T-AC-05`、`T-AC-06`、`T-AC-07`、`T-AC-08`、`T-AC-09`、`T-AC-10`、`T-AC-11`、`T-AC-12`、`T-AC-13`、`T-AC-14`、`T-AC-15` | AC-01~15 验收证据汇总（引用各领域 T-ID + verification 报告） | `docs/verification/ac-*.md`（由 T-CMP/T-RUN/T-MAT/T-RSP/T-REC/T-NAC/T-MCP/T-IMP/T-SCN/T-NFR 用例汇总） |

### 2.2 重点测试内容

1. **领域/校验测试**：`MockResponseSpec`/Header（CR/LF/C0 拒绝）/Charset/Content-Type charset 冲突/Base64/Conditions/Fault/Scenario 校验；RSP-08 冲突规则与部分更新；重复规则；旧字段映射；1xx 最终响应拒绝；204/304 空 body；**`response` 缺省字段补齐（kind=static/status=200/headers=[]/contentType=null/charset=null/bodyEncoding=text/body=""）及 `response` 全量替换不保留旧未提供字段**（create/update/variant）。
2. **迁移与存储测试**：构造 v0.4.0（迁移 001~008）旧库样本：
   - 迁移 009~011 后 `service_key NOT NULL UNIQUE`、`scenario_id NOT NULL + FK RESTRICT`、`response_json NOT NULL`、`foreign_key_check` 通过；连接池每个连接 `foreign_keys=ON`；
   - `forward_and_record=1`（含静态/脚本/变体）→ `enabled=0, mode='mock', requires_mode_choice=1`，无旧列；启用被拒绝 `RULE_REQUIRES_MODE_CHOICE`；显式 `mode`/`set_rule_mode` 后清除并审计；
   - 旧 `mock_response/use_script/kind/content` → `response_json` 正确（显式 charset utf-8），旧 200 JSON/脚本语义保持；旧 `created_at`（rowid）映射 epoch ms 且顺序保留；旧 `target_url` fixed/none；默认场景激活；旧响应集可读；
   - **dataDir**：CLI > env > 默认；自定义目录创建 DB/logs/secrets；损坏 DB（garbage bytes）启动返回 `DATABASE_CORRUPT`/错误页不 panic、不自动删除；旧库升级后重启数据/场景/设置保持；WAL 备份 `VACUUM INTO` 可恢复；Unix 权限 0700/0600。
3. **匹配测试（MAT-01~07）**：方法全集、精确 path/full URL/正则、priority 降序、6 档、created_at_ms/id 决胜、禁用不匹配、冲突拒绝、条件 P1 不满足继续下一候选；无序 HashMap 插入顺序不影响结果；`match_reason`/`unmatched_reason` 各枚举覆盖（含 `NO_RULES`/`METHOD_NOT_MATCHED`/`PATH_NOT_MATCHED`/`CONDITIONS_NOT_MATCHED`/`INVALID_REGEX`）。
4. **代理集成测试**：
   - 结构化状态/头（重复 Set-Cookie）/文本 XML/二进制 base64/空响应、HEAD/OPTIONS/PATCH；Content-Length/无非法 chunked；charset UTF-8/GBK/GB18030 原始字节验证；Content-Type charset 与显式 charset 冲突保存拒绝；contentType 含 GBK、省略 charset 时按 GBK 编码且响应头一致；Profile.defaultCharset 回退；脚本返回冲突 → 500；Header 值 CR/LF 拒绝；1xx 拒绝；
   - 上游 URL 拼接/尾斜杠/查询、请求 hop-by-hop 剔除、**上游响应 hop-by-hop 响应头剔除**、Host/Content-Length、gzip 透传原字节、TLS rustls 校验/显式关闭；
   - 上游失败：拒绝连接 502、超时 504、无路由 404、请求超限 413、响应超限 502、Nacos 无实例 503、脚本错误 500；结构 JSON 错误体；无 forward_and_record 回退；
   - 故障注入：statusError/timeout/connectionReset（P0）与 malformed/truncated（P1）；状态 1xx 故障拒绝；延迟计时。
5. **脚本并发测试**：pool 并发执行死循环/正常/抛异常/读原始字节/调用 crypto；验证超时只影响当前请求、正常请求不受干扰、runtime 重建、无跨请求 JS 全局/密钥污染；并发队列满 `SCRIPT_BUSY`。
6. **银行 Profile/密码学测试**：标准向量；KeyType 全类型（pem/pem_public/pkcs12/symmetric_key/raw_secret）与 raw_base64/raw_hex/raw_utf8 导入；AES-128/256-CBC 密钥长度/显式 IV/PKCS#7（缺 IV、错长度、坏 padding 错误）；HMAC 短密钥 warning；PKCS12 支持矩阵 fixture（PBES2/AES、PBE-SHA1-3DES）与不支持算法明确 `UNSUPPORTED_KEY_FORMAT`；`cargo tree` 无 OpenSSL；charset encode/decode strict；模板 A（JSON+RSA/SHA-256 验签/签名+AES-CBC）与模板 B（XML+GBK+HMAC-SHA256）`vectors.json` 逐字段/逐字节比对及错误签名分支；密钥隔离/不泄漏；`test_key_ref`；**缺 KeyRef/缺 secret/不支持算法/CRYPTO_FAILED 的代理错误映射**：返回结构化 500 `KEY_REF_NOT_FOUND`/`SECRET_NOT_FOUND`/`UNSUPPORTED_ALGORITHM`/`CRYPTO_FAILED`，事件 error_code 一致、错误体/日志/事件无密钥材料；RSP-11 P1（如启用）补回调验签/脱敏。
7. **事件测试**：capture 唯一脱敏/截断/入队（同步 `std::sync::Mutex` 短临界区、不 await 存储/推送）；并发 burst 同时超过 count(4096) 与 bytes(64MiB) → 丢最旧计数、代理请求不失败、内存有界；慢/失败存储（mock repository 延迟/错误）→ 请求不受影响、store_errors 计数；保留策略清理；查询过滤/分页/`total`/`count_events`/清空（**`mode=none` 映射 SQL `mode IS NULL`，query/count 一致性**）；实时广播与历史字段一致；默认脱敏头列表/追加/JSON 路径/正则；**有序 HeaderEntry[] 保留重复头（多个 Set-Cookie）并在脱敏/查询/详情/MCP 返回中保持有序重复**；raw 模式默认关+开启确认；**rawMode 开启后 MCP query/get 仍无明文 body/敏感头**；录制转规则保留 GBK/GB18030 base64+charset 与有序重复响应头（Set-Cookie 数量/顺序/值）并端到端回放；`response_body_charset` 保留；REC-07 `export_events` 始终安全投影。
8. **场景测试**：default 保护、唯一激活、激活后立即生效/进行中请求不切换、删除策略（拒绝/删除/移动）/激活场景回退；`clone_scenario` P0 含/不含规则深复制与 ID 新生成，**含选中变体且 `include_rules=true` 时按 oldVariantId→newVariantId 重映射 `selectedVariantId`，源未选中/找不到对应变体则 null**；`include_rules=false` 不携带旧 selectedVariantId；SCN-03 Header 覆盖若实现则测控制头不转发/不存在场景 400，否则交付说明标注 P1 延期且设置默认关闭。
9. **导入导出测试**：YAML v1 与 JSON 共用 schema、导出稳定排序/无 secret/往返等价；Nacos upstream（connectionKey/serviceName/namespace/group/healthyOnly/cacheTtlMs）round-trip；`MockService.redaction` round-trip；`nacosConnections` 的 authMode/username/passwordEnv/accessTokenEnv round-trip 且无凭证值；非法 schema/未知字段/secret 字段/非法正则/脚本/头/状态/base64 逐条定位；dry-run 不改库；apply 原子回滚；upsert 不误删；prune 范围；secret 扫描（敏感头脱敏 warning、规则/回调 Header、`nacosConnections[].serverAddr` 与上游/回调 URL userinfo 拒绝、脚本/body token 拒绝）；**match.type 推导：非正则含 `?` 为 fullUrl、否则 path；无 query 时 path/fullUrl 匹配等价，含 query 区分，round-trip 稳定**；HAR P1 预览/冲突/二进制/Content-Type charset。
10. **Nacos 测试（单元 mock HTTP + NAS 实测）**：
    - 精确断言冻结 v1 请求：所有 `/v1/ns/instance*` 的 `serviceName=<group>@@<service>`、无 `groupName`、`namespaceId` 仅非 public；beat URL 与 beat JSON serviceName 完全一致；成功响应 `clientBeatInterval`；register/deregister/list 参数；
    - 凭证：none/username_password（SecretStore/env）/access_token（secret/env）解析、互斥校验、环境变量缺失 `NACOS_CREDENTIALS_MISSING`、secretRef 优先告警、token TTL 刷新/401 重试/错误密码（**自动刷新只验收 username_password**）；access_token 为 P1 便利项、401/过期不登录不刷新并返回明确错误；日志/导出/错误无凭证值；
    - 拓扑与护栏：A 个人域 mockproxy 未注册时无实例/503（不直连 real）；mockproxy `real-nacos` upstream discovery 单独验证真实 B；`NAC-04` 连接级显式 namespace/group 算显式、共享默认值仍走 allowSharedTarget、prod/unknown 阻断；
    - 注册/心跳 15s/30s 健康/注销；reconcile 状态机（启动/停止/**restart**/改端口/改 serviceName/改 metadata/删除连接/退避 1→30s）；Nacos 故障时本地代理不受影响；
    - 发现：过滤 mockproxy=true/自身、轮询、缓存 TTL、**查询成功空列表 → 立即 503 `NACOS_NO_UPSTREAM_INSTANCE` 不用 stale**、**查询失败 → stale 未超 30s 使用并 warning，超时/无缓存 → 503 `NACOS_UPSTREAM_UNAVAILABLE`**；护栏（默认关/共享确认/prod 阻断/unknown 阻断/服务名冲突/advertise_ip 校验/服务名含 @@ 拒绝）。
11. **MCP 测试**：冷启动自动开启（无前端）、显式关闭保留、迁移旧 localStorage false、端口冲突 lastError、Weak 引用无环/drop 释放（Manager 持 Mutex<Option<McpHttpServer>>、Tools 持 Weak<ControlService>）、Host/Origin 403/非回环不可用；13 旧工具契约回归（含 `list_response_variants` canonical+派生、`update_rule` 仅旧字段保留 kind、`update_response_variant` content 可选与局部语义、RESPONSE_CONFLICT、requiresModeChoice 无 confirm 绕过）；**ResponseSpec schema 无必填字段、默认补齐、response 全量替换不保留旧未提供字段**；新 42 工具每个成功/参数错误/业务 isError（restart/count/clone P0、export_events P1）；`count_events` 按 service/rule/mode（含 none→IS NULL）/status/time 计数；**Service/Rule/Scenario/Variant DTO 输出 owning service revision、mutation expected_revision、REVISION_CONFLICT 含 currentRevision+对象**；并发 UI/MCP 写同一服务 revision 冲突且无旧快照覆盖；rawMode 开启 MCP 查询无明文；事件头有序 HeaderEntry[]；instructions 关键词/旧语义测试；stdio 桥接 Host 正常转发与失败提示。
12. **UI 验证**：启动错误页/dataDir；服务 restart 按钮与状态；规则/响应集结构化编辑（charset 自动推导/冲突、1xx 提示、CRLF header 校验、response 默认/全量替换语义）、场景切换/管理/复制 P1 标注、网络历史/过滤/unmatchedReason/详情（**头按有序 HeaderEntry[] 展示重复项**）/清空/转规则/导出 P1、服务 Nacos 配置/凭证 env/护栏、设置/脱敏/raw/队列统计/备份提示、导入导出 YAML/JSON dry-run、Profile/KeyRef 纯 Rust 支持矩阵、MCP 弹窗；API 边界 grep。
13. **架构/边界/CI/质量门禁测试（T-NFR-MAINT-01）**：`core::control` 无 Tauri；`web/src/api` 唯一 `@tauri-apps`；三平台 CI matrix；`cargo tree -p mockproxyrs-core` 无 `openssl`/`native-tls`；Tauri 构建；无 server/HTTP admin 代码；`scripts/check-boundaries.sh`；`cargo fmt --all --check`；`cargo clippy --all-targets --all-features -- -D warnings`；前端 `lint/type-check/build`；`instructions`/README 关键词与链接同步检查（`scripts/check-docs.sh` + `schema_contract_m1.rs`）。
14. **性能基准**：按 08 文档运行 `scripts/bench/run-m1-perf.sh`：静态 Mock（50 并发 60s，3 次中位数）≥300 RPS、P95≤50ms、0 错误；本机透传（100 RPS 60s）额外延迟 P95≤20ms（事件 `total-upstream` 与直连基线对比）；事件/脚本池压力下 RSS/队列有界（NFR-PERF-02）；**capture 高并发 RSS 场景（P=20×8MiB、慢存储 2s/batch、3 个相同 burst；队列≤64MiB/4096，RSS 峰值≤baseline+P×8MiB+64MiB+128MiB，重复 burst 峰值增长≤64MiB）**。结果归档 `docs/verification/perf-m1.md`。
15. **鲁棒性/安全/日志**：畸形 HTTP、非法正则、坏 DB、端口占用、MCP 启停异常、脚本死循环；安全扫描事件/Channel/日志/导出/MCP；结构化日志 requestId/错误码、无密钥/环境变量值。

## 3. AC-01~15 验收证据映射

| AC | 验收场景 | 测试/证据（T-ID 与报告） |
|---|---|---|
| AC-01 | 桌面端运行与升级 | T-CMP-01~05、T-RUN-02：旧库含 forward_and_record/旧响应集/rowid 时间迁移、dataDir/损坏 DB、多服务启停/端口占用错误可见、重启后场景/事件/MCP 偏好保持；发布说明/迁移提示截图（`docs/verification/ac-01.md`） |
| AC-02 | 第三方透传、录制、回放 | T-UP-02、T-REC-03、T-RSP-02：透传返回真实响应；record 事件 isRecording；`convert_event_to_rule` 保留 GBK/GB18030 base64+charset 与有序重复响应头（如多个 Set-Cookie），应用到规则/响应集后停上游回放字节/头（含重复头数量/顺序）/状态等价；UI/MCP 各一条 |
| AC-03 | 场景切换与故障注入 | T-SCN-02/03、T-RSP-04/05、T-MCP-05：场景激活后下一次请求生效且无需重启；UI/MCP 切换；statusError/timeout/connectionReset 客户端观察；事件记录场景/规则/fault/unmatchedReason |
| AC-04 | 结构化响应、方法与响应集 | T-RSP-01/06/07/08：PATCH/OPTIONS/HEAD、自定义状态/头/XML/二进制 base64/GBK 字节、Content-Length/framing、Content-Type charset 冲突、1xx 拒绝、CRLF 拒绝；响应集切换/回退；旧响应集迁移 |
| AC-05 | 确定性匹配 | T-MAT-01~07、T-RUN-03：随机/不同插入顺序重复运行同一规则集；同优先级/多正则/重复条件结果恒定；重复保存拒绝；禁用不遮挡；并发写 revision 不产生混序快照 |
| AC-06 | 脱敏与安全 | T-NFR-SEC-01~04、T-REC-05、T-MCP-06：合成 Authorization/Cookie/Set-Cookie/JSON 敏感字段/银行密钥：扫描事件、Tauri Channel、日志、导出 YAML/JSON、事件导出、MCP 结果均无明文；raw 默认关且开启需确认；**rawMode 开启 MCP/导出仍无明文**；Nacos/KeyRef secret 与环境变量值无泄漏 |
| AC-07 | 导入导出 | T-IMP-01~05：YAML 与 JSON 往返等价/稳定排序；上游 nacos/redaction/authMode 字段 round-trip；dry-run 错误定位不落库；apply 原子回滚；prune/upsert；secret 扫描；无 Nacos 凭据/Token/敏感数据 |
| AC-08 | Nacos 2.3.0 本地接入（NAS） | T-NAC-01~08：NAS 记录（Nacos 2.3.0、Boot 2.7.18/Cloud 2021.0.9/SCA 2021.0.6.2/JDK8）：A 在个人域，mockproxy 未启动/未注册时 A 调 b-service 得到无实例/503（不是直连 dev-real）；mockproxy 的 `real-nacos` upstream discovery 单独验证可见真实 B，未命中/forward/record 事件证明由 mockproxy 转发真实 B；mockproxy 注册个人域后 A 零代码命中 Mock；自排除/无实例 503、restart 注销再注册、动态新增/停止、冻结 grouped v1 beat 15s/30s 健康、NAS 鉴权开启主流程（password/SecretStore + passwordEnv）+ 本机回环鉴权关闭 + access_token（P1 便利项不刷新）按 §6.1 核对；数据仅 `/home/dev`、内存限制、advertise_ip 可达性结论；可选 A 直连真实 B 拓扑需单独记录且 mockproxy 同发现域注册 |
| AC-09 | 并发与稳定性 | T-RSP-03、T-REC-06、T-NFR-REL-01、T-RUN-03、T-NFR-PERF-02：并发脚本死循环/正常/异常 + 多类请求；超时精度/正常请求不受影响/不崩溃；慢/失败事件存储请求仍完成、丢弃/store_errors 计数可观测、队列 count+bytes 有界；capture 高并发 RSS 峰值/重复 burst 不增长（08） |
| AC-10 | 无上游与上游异常 | T-UP-02、T-RSP-04、T-REC-01：无上游无规则 404、拒绝连接 502、超时 504、请求超限 413、响应超限 502、脚本异常 500；结构错误体；无 forward_and_record 回退 |
| AC-11 | Nacos 隔离护栏与故障隔离 | T-NAC-04/05/07、T-NFR-SEC-03：未确认共享 default 被拒；prod 硬阻断；unknown 阻断；默认注册关；Nacos 断开本地非 Nacos Mock/转发正常、恢复后注册恢复；token 过期刷新/401 重试/access_token 不刷新；advertise_ip 校验 |
| AC-12 | 外壳解耦（ARC 验证） | T-ARC-01~06、T-NFR-COMP-01、T-NFR-MAINT-01：`core::control` 无 Tauri 测试；`web` `@tauri-apps` 仅 api 层；依赖检查/三平台构建；fmt/clippy/前端 lint/type-check/build/边界脚本/instructions/README 同步门禁；启动失败状态与 API 适配边界 |
| AC-13 | MCP 默认启动与工具覆盖 | T-MCP-01~10：冷启动无 UI 访问 MCP（127.0.0.1:27120）；HTTP + stdio；13 旧工具回归；42 新工具（restart/count/clone P0）成功/错误矩阵；变更即时生效；非回环不可达；Host/Origin 拒绝；私钥/证书/Token/环境变量值不可读回；instructions 测试 |
| AC-14 | Delta/Agent 无人工干预验证 | T-MCP-10：仅 MCP 完成创建/配置服务（含可选 Nacos）、规则/响应集/场景/故障 → 启动/重启 → 发请求 → 查询/计数事件断言（含 unmatchedReason）→ 清理/复位；全程无需点击 UI；结果可复现 |
| AC-15 | 银行类 Profile、签名与加解密 | T-RSP-09/10、T-REC-03/06：`docs/design/templates/profile-a`（JSON+RSA/SHA-256 签名验签+AES-CBC）与 `profile-b`（XML+GBK+HMAC-SHA256）vectors 逐字节通过；AES 显式 IV/PKCS#7、GBK 编解码往返、非法签名错误响应；两 Profile 互不串扰；导出/导入无密钥；事件/日志/UI/MCP 无密钥；RSP-11 P1 不作 P0 门槛；纯 Rust PKCS12 支持矩阵 fixture 通过；缺密钥/不支持算法/加解密失败返回结构化错误且不泄漏密钥 |

> 修正前映射说明：AC-04 原先误引用的密码学测试已移除；RSP-10 证据见 T-RSP-10（`core/tests/crypto_profile_m1.rs` + templates vectors）。

## 4. 需求编号 → 设计/测试追溯

| 需求域 | 设计章节 | 主测试集 |
|---|---|---|
| RUN-01~04 | 00 §3.3/§3.5/§5；02 §1/§9 | T-RUN-01~04 |
| UI-01~09 | 05 §6；02/03 交互字段 | T-UI-01~09（+ T-NFR-UX-01） |
| MAT-01~07 | 01 §6 | T-MAT-01~07 |
| UP-01~06 | 02 §4 | T-UP-01~06 |
| RSP-01~11 | 01 §2.3/§4；02 §3/§5-§8；templates | T-RSP-01~11（RSP-03 在 script_pool_m1.rs，RSP-09/10/11 在 crypto_profile_m1.rs + templates） |
| REC-01~07 | 03 §1 | T-REC-01~07 |
| SCN-01~04 | 03 §2 | T-SCN-01~04 |
| NAC-01~08 | 04 全文 | T-NAC-01~08 |
| IMP-01~05 | 03 §3 | T-IMP-01~05 |
| CMP-01~05 | 01 §3/§4；06 §2.2 | T-CMP-01~05 |
| ARC-01~06 | 00 §3/§5/§7 | T-ARC-01~06 |
| MCP-01~10 | 05 §1-§5 | T-MCP-01~10 |
| NFR-PERF-01/02 | 08 全文；02 §1/§6；03 §1.2 | T-NFR-PERF-01/02 |
| NFR-REL-01~03 | 00 §3.3/§6；02 §2/§4/§5/§6；04 §4/§6 | T-NFR-REL-01~03 |
| NFR-SEC-01~04 | 03 §1.4；02 §4.3/§7/§9；04 §1/§2/§5；05 §2 | T-NFR-SEC-01~04 |
| NFR-OBS-01 | 00 §4/§6；02 §9 | T-NFR-OBS-01 |
| NFR-UX-01 | 05 §6；03 §2 | T-UI-01~09、T-NFR-UX-01 |
| NFR-COMP-01/02 | 06 §1；05 §5.1；01 §3/§4；03 §3.1 | T-NFR-COMP-01、T-NFR-COMP-02 |
| NFR-MAINT-01 | 00 §2/§7；05 §5.1；06 §1/§2.1；07 | T-NFR-MAINT-01 |
| NFR-DATA-01 | 03 §1.2/§1.4；06 §1 | T-NFR-DATA-01 |

## 5. 实现切片与交付物（建议顺序）

每切片独立可编译/测试，合并前跑 `cargo test` + 前端 type-check；不把多条大改混在一起以利评审。

| 切片 | 内容/交付物 | 退出门槛 |
|---|---|---|
| S0 基础、存储与跨平台 spike | domain/迁移 009~011（NOT NULL/FK 重建、dataDir/启动失败状态、PRAGMA/WAL/备份）、Repository 扩展、旧数据迁移测试；**纯 Rust PKCS12/PEM + rustls + 三平台 CI matrix spike**（`cargo tree` 无 OpenSSL）；SecretStore 目录；建立 `cargo fmt --all --check`、`cargo clippy --all-targets --all-features -- -D warnings`、前端 lint+type-check+build、边界脚本、文档检查的 CI 门禁（T-NFR-MAINT-01） | 迁移/旧字段/foreign_key_check/损坏 DB 测试通过；PKCS12 支持矩阵 fixture 在三平台通过（若无法满足矩阵则阻塞并由设计评审调整，不引入系统 OpenSSL）；现有构建与质量门禁通过 |
| S1 控制层、规则/匹配与生命周期 | ControlService/RuleService/ServiceRuntimeManager（bind→running、stop/restart 先注销）/EventService/Settings 骨架；per-service 写锁/revision/CAS；RuleSnapshot+MAT-01~07；场景 CRUD/激活/clone P0；Tauri command 基础操作；前端 API 适配层 | 无 Tauri 控制层测试；MAT 确定性/冲突/禁用；restart/并发 revision 测试；场景测试；ARC-04 grep |
| S2 代理运行时/响应/上游/故障/事件基础 | Response builder（统一 charset/Content-Type/1xx/CRLF）、UpstreamClient（rustls/hop-by-hop 响应头/超时/大小/错误码）、故障注入、脚本池；EventService capture 唯一脱敏/截断/count+bytes 队列/查询/count/保留；录制转规则 charset；前端规则/监控基础 UI | AC-02/03/04/05/06/09/10 对应自动化测试；性能初测（08 工具可跑） |
| S3 导入导出、场景/事件增强与 UI 完整化 | TransferService YAML/JSON v1/dry-run/apply/prune/HAR(P1)、secret 扫描；设置页/脱敏/raw/队列统计/dataDir 提示；服务 Nacos 配置 UI/护栏；Profile/KeyRef UI 基础；事件导出 P1（如切内完成） | AC-07/12 测试；YAML/JSON 往返/秘密扫描；前端 build |
| S4 MCP 改造 | `McpTools` 切 Weak<ControlService>/ControlService；McpManager 默认启动/迁移/Host-Origin/无环；旧 13 兼容（部分更新/charset/无 confirm 绕过）；新 42 工具（restart/count/clone P0、event export P1）+ schema/覆盖矩阵；instructions/stdio；MCP 弹窗/设置持久化 | AC-13/14 自动化；Host/Origin 安全测试；并发 revision；raw 安全；stdio；工具契约测试 |
| S5 Nacos | NacosNamingApi 冻结 v1 契约（grouped serviceName/beat）/凭证（none/username_password/secret+env/access_token）/登录刷新；NacosManager reconcile/退避/restart 触发；NacosDiscovery 缓存/轮询/排除/成功空列表 503 vs 失败 stale；护栏；NAS compose/demo 文档与搭建 | AC-08/11 单元测试（精确请求断言）+ NAS 实测记录（鉴权开/关边界、access_token、15s/30s 心跳、`/home/dev`、内存、advertise_ip 可达性） |
| S6 银行 Profile/密码学/模板/基准与收尾 | ProfileService/SecretStore/KeyRef（全类型/raw/AES IV/PKCS12 纯 Rust 支持矩阵）、crypto+charset host API、合成 Profile A/B 模板与 vectors、RSP-11 回调 P1；`bench/loadgen`/benchmark 脚本与报告（含 08 RSS 峰值场景）；IMP-05 接入文档；性能/安全/兼容回归；README/CHANGELOG/发布说明；CI 最终跑 fmt/clippy/前端 lint+type-check+build/边界/文档检查（T-NFR-MAINT-01） | AC-15 测试/vectors；AC-01~15 全量回归证据；性能报告；P1 完成/延期清单；文档/模板/指南交付；T-NFR-MAINT-01 全绿 |

## 6. 风险与未决项

| 项 | 风险/说明 | 处理 |
|---|---|---|
| Q11 银行真实资料 | 用户确认暂按一般处理，不收集真实银行清单/协议/测试证书 | AC-15 用合成 Profile A/B + vectors；SM2/SM3/SM4 默认 P1；真实银行后续按 Profile 配置；如真实银行 SDK 写死 HTTPS/mTLS/专有加密，另行评估 |
| 纯 Rust PKCS12/PFX 算法覆盖 | 不同银行/工具生成的 PFX 可能用 RC2/RC4/legacy PBE；纯 Rust crate 支持矩阵可能有限 | S0 用纯 Rust fixtures 在三平台验证并锁定版本；支持矩阵写入 02 §7.2/UI-09；不支持算法明确 `UNSUPPORTED_KEY_FORMAT` 并提示转 PEM/PBES2，不回退系统 OpenSSL |
| 跨平台构建（NFR-COMP-01） | 依赖 OpenSSL/native-tls 在 Windows/macOS 构建差异大 | 上游 TLS 改 rustls；密钥解析/密码学纯 Rust；CI Linux/macOS/Windows matrix 跑 core/crypto/Tauri 构建；`cargo tree` 断言无 `openssl`/`native-tls`；若无法满足支持矩阵则 S0 阻塞并由设计评审调整，不引入系统 OpenSSL、不静默缩小 |
| Nacos 2.3.0 v1 实例 API 契约 | 旧设计对 grouped serviceName/beat 留有“实测为准”歧义 | 已按 2.3.0 源码冻结（grouped serviceName、省略 groupName、beat URL/JSON 一致、成功含 clientBeatInterval）；NAS 仍验收 15s/30s 健康，失败按实现缺陷修复；不退回未定契约 |
| SCA 2021.0.6.2 + Boot 2.7.18 兼容 | SCA 2021.x 官方表为 Boot 2.6.13，社区常用 2.7.18 | 以 NAS 实际启动为准；如不兼容微调 Boot/Cloud/SCA 小版本并记录，不改变 Boot 2.7/JDK8 用户基线 |
| NAS→Mac `advertise_ip` 反向可达 | 网络/防火墙可能导致 A 无法访问桌面 mockproxy | 实现前用 NAS curl 验证；不通则用 Mac 本机 demo + Nacos on NAS/本机或端口转发；AC-08 记录采用拓扑 |
| Nacos 未鉴权模式 | NAS 端口对外监听，禁止未鉴权暴露 | NAS 默认开启鉴权；未鉴权仅本机回环/隔离自动化验证，两模式均有记录 |
| 事件队列/存储 | 高并发事件 burst 或 SQLite 慢可能丢事件；raw 模式队列短暂持有敏感数据 | 队列 count(4096)+bytes(64MiB) 双上限丢最旧+计数；capture 单点脱敏/截断；worker 批量异步不回压；raw 需明确确认，队列内容受 maxBodyBytes 截断；MCP/导出安全投影；AC-09 验证 |
| 脚本池并发/性能 | QuickJS runtime 重建成本/并发上限 | 池化复用正常 runtime，异常/超时重建；默认 `min(4,cpu)` 可配置；压力测试与 `SCRIPT_BUSY` 可观测；不阻塞代理其他请求 |
| 密钥存储 | 本地文件 SecretStore 的安全上限依赖 OS 权限 | 目录 0700/文件 0600、随机 secret_ref、不回显、zeroize 内存；M1 不承诺硬件保护/系统 Keychain（可作为后续） |
| `forward_and_record` 迁移 | 旧规则行为改变 | CMP-05：禁用+标记+UI/发布说明提示；禁止 confirmModeChoice 绕过；迁移测试/全栈搜索确保无残留；导出拒绝未选择模式规则并提示 |
| MCP 默认启动迁移竞态 | 启动时先默认开启，旧 localStorage autoStart=false 后随即停止 | 仅本机回环短时存在；迁移幂等；日志记录；验收验证迁移后最终关闭且重启保持关闭 |
| 范围蔓延 | Server/HTTP Admin/SSE/流式/WS/gRPC/回调队列/入口 TLS 属 M2/M3/Backlog | 01 Out of Scope + 本设计边界；评审拒绝超范围实现 |

### 6.1 P1 延期清单与验收口径（最终交付逐项核对）

P1 不阻塞 M1 P0 验收，但**禁止静默遗漏**：最终交付说明必须逐项列出“已实现/延期”，已实现项必须通过对应 T-ID；延期项说明原因、影响与不阻碍 M1 P0 的边界。任何 P1 不得语义漂移或默认开启改变 P0 行为。

| P1 项 | 范围/延期口径 | 验收/T-ID（若实现） |
|---|---|---|
| RSP-05 畸形/截断响应模拟 | 不阻塞 P0 正常响应与故障 status/timeout/connectionReset；延期则 UI/工具明示不支持 | T-RSP-05 |
| MAT-06 Header/Query 条件 | 条件模型/存储已预留；P0 事件 `CONDITIONS_NOT_MATCHED` 可上报；延期则工具/UI 标注 P1 不支持 | T-MAT-06 |
| UP-06 X-Forwarded-* / 控制头策略 | 默认不追加；内部控制头剔除随 SCN-03 实现；延期则保持默认关闭 | T-UP-06 |
| SCN-03 Header 覆盖场景（含 UI） | 默认关闭且未实现时忽略设置；不得默认启用；UI 明示 P1 | T-SCN-03 |
| SM2/SM3/SM4 国密算法 | 通用 crypto/字符集 P0 可用；国密按需 P1（不阻塞 AC-15 合成模板 A/B） | T-RSP-10（国密向量，若启用）或 T-AC-15 |
| RSP-11 基础主动回调 | 不阻塞 P0；若启用需通过签名/事件/脱敏测试 | T-RSP-11 |
| IMP-04 HAR 导入 | 不阻塞 YAML/JSON P0；UI/MCP 工具标注 P1 | T-IMP-04 |
| REC-07 事件导出 | 不阻塞事件查询/计数/安全投影 P0；导出必须安全投影，不提供 raw | T-REC-07 |
| CMP-04 schema 版本化演进 | `schemaVersion:1` 与兼容策略设计已给出；迁移/演进工具与额外版本测试可按 P1 落地 | T-CMP-04 |
| ARC-06 服务端化后续清单 | 设计边界/不阻断评审可在实现完成时归档；不含 Server/Remote MCP 实现 | T-ARC-06 |
| `explain_match` | P1 工具；P0 事件 `matchReason/unmatchedReason` 已覆盖最低可观测 | T-MCP-05（及 `explain_match` 工具测试） |
| `export_events` | P1 工具（安全投影设计已固定；不阻塞查询/计数） | T-REC-07；MCP E2E |
| `import_har` / `trigger_callback` | P1 MCP 工具；未实现时 tools/list 不出现/交付说明标注 | T-IMP-04 / T-RSP-11 |
| `get_settings` / `update_settings` | P1 MCP 工具；MCP 端口/autoStart 永不经 MCP 修改；不阻塞 MCP-03 P0 | T-MCP-10（或设置工具单测） |
| Nacos `auth_mode=access_token` 预配置 token | P1 便利项；不刷新；NAC-07 P0 自动刷新仅验收 username_password；延期时明确提示用用户名密码/SecretStore | T-NAC-01（或 T-NAC-07 自动化记录） |

## 7. 交付完成定义（M1）

- 需求 01 §10 AC-01~15 全部 P0 通过；P1 项逐项核对 §6.1 清单（已实现/延期及原因），不得静默遗漏。
- 自动化测试/性能基准（08 + `docs/verification/perf-m1.md`）/迁移测试/损坏 DB/数据目录/安全脱敏/MCP E2E/银行 vectors/NAS Nacos 联调记录（含鉴权、心跳、自排除、动态注销、restart、网络可达性）归档。
- 三平台 CI（Linux/macOS/Windows）与 Tauri 构建通过；`cargo fmt --all --check`、`cargo clippy --all-targets --all-features -- -D warnings`、前端 lint/type-check/build、`@tauri-apps` import 边界、`scripts/check-boundaries.sh`、`cargo tree -p mockproxyrs-core` 无 OpenSSL/native-tls 全部通过（T-NFR-MAINT-01/T-NFR-COMP-01）；发布说明包含 breaking changes（forward_and_record 移除/禁用规则不匹配/错误码/TLS 校验/MCP 默认开启/1xx 拒绝等）。
- 交付物包含：`docs/design/templates/`（Profile A/B 模板/脚本/vectors/测试密钥）、`docs/guides/third-party-base-url.md`、`docs/guides/nacos-local.md`（IMP-05 接入文档）、`bench/loadgen`、`core/examples/m1_bench_proxy.rs`、`scripts/bench/run-m1-perf.sh`、`scripts/nas/verify-nacos.sh`、`scripts/check-boundaries.sh`、`scripts/check-docs.sh`、`README`/MCP instructions/CHANGELOG 同步。
- 无未处理的秘密/密钥/环境变量值落盘或泄漏。

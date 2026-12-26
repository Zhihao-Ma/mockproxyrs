# Mockproxyrs M1 验证报告与验收证据

- 日期：2026-12-22（Asia/Shanghai）
- 范围：M1（桌面端后端能力 + Nacos 2.3.0 本地/隔离环境接入 + MCP 默认启动），需求基线 `docs/requirements/01-m1-desktop-backend-and-nacos.md` v0.6，设计基线 `docs/design/` v0.3。
- 本报告中的命令均在本机（macOS arm64, Rust 1.100.1）实际执行；NAS 相关另有记录。
- 2026-12-25 合并远端 v0.5.0-beta.1 功能（单实例/规则分组/冲突校验）后的增量验证、语义对齐与评审修复见 `docs/verification/merge-v0.5.md`（当前 `cargo test --workspace`：112 passed / 0 failed / 2 ignored）。

## 0. 一键校验命令

```bash
cargo fmt --all --check                                  # 通过
cargo clippy --workspace --all-targets -- -D warnings    # 通过（0 error）
cargo test --workspace                                   # 85 passed, 0 failed, 2 ignored
(cd web && npm run build)                                # vue-tsc --noEmit && vite build 通过
bash scripts/check-docs.sh                               # PASS
bash scripts/check-boundaries.sh                         # PASS
```

真实环境用例（默认 `#[ignore]`，需显式运行，均已执行并通过）：

```bash
scripts/nas/verify-nacos.sh          # NAS Nacos 2.3.0（鉴权开启）：1 passed
scripts/nas/verify-nacos.sh --local  # 本机回环 auth-off Nacos（SSH 隧道映射）：1 passed
```

性能冒烟：

```bash
CONCURRENCY=50 DURATION=20 scripts/bench/run-m1-perf.sh   # 见 docs/verification/perf-m1.md
```

## 1. 自动化测试清单（`cargo test --workspace`：85 passed / 0 failed / 2 ignored）

| 测试目标 | 文件 | 数量 | 覆盖 |
| --- | --- | --- | --- |
| core 单元测试 | `core/src/**`（in-crate） | 57 | 领域模型、响应构建/校验、匹配 6 档、脱敏、事件队列、脚本引擎/执行器、crypto/charset、MCP 协议、Nacos 状态机、SQLite 仓库 |
| 代理运行时验收 | `core/tests/m1_proxy.rs` | 5 | 结构化响应/GBK/重复 Set-Cookie/HEAD Content-Length；确定性优先级/禁用/条件/`CONDITIONS_NOT_MATCHED`；场景激活+克隆变体 id 重映射；record 模式转发真实上游+GBK+重复头+转变体回放；故障注入（status_error/timeout/connection reset）与上游不可达 502/事件 |
| 事件/脱敏/导入导出/持久化/脚本 crypto | `core/tests/m1_events_transfer.rs` | 3 | 事件默认脱敏与 raw 模式确认、MCP 安全投影、导出安全投影、`mode=none` 计数、`count_events`/`clear_events`；YAML/JSON 导出导入 round-trip、dry-run、prune、`SECRET_FIELD_FORBIDDEN`、导出 secret 扫描、`UNSUPPORTED_SCHEMA_VERSION`；`REVISION_CONFLICT` `currentRevision`；文件库重启持久化；脚本 HMAC+GBK 响应；缺失 keyRef → 500 `KEY_REF_NOT_FOUND` |
| MCP 工具端到端 | `core/tests/m1_mcp.rs` | 5 | initialize instructions 关键字、tools/list ≥50 且无 `forward_and_record` schema；规则 response 全量替换/旧字段局部兼容/`RESPONSE_CONFLICT`/`LEGACY_FIELD_REMOVED`/未知参数 -32602；变体；场景/事件/转规则/清空；设置 rawMode 校验；Nacos 护栏经 MCP 生效；导入导出工具；`restart_service`；`RULE_REQUIRES_MODE_CHOICE` 流程；旧 `expected_revision` 冲突 |
| Nacos（本地桩 + 鉴权 + 发现） | `core/tests/m1_nacos_mcp.rs` | 4 | prod/unknown 阻断、共享目标确认、`NACOS_SERVICE_NAME_CONFLICT`、serverAddr userinfo/凭据字段校验；鉴权登录+分组 `GROUP@@service` 注册+心跳（5s）+停止注销、事件不含密码；发现排除 mockproxy/不健康实例、无实例 503 `NACOS_NO_UPSTREAM_INSTANCE`；账号鉴权 401 后重登重试一次 |
| 银行 Profile 模板（AC-15） | `core/tests/crypto_profile_m1.rs` | 1 | 导入 `docs/design/templates/profile-a|b/service.yaml` → 上传 KeyRef → 同时启动两服务 → A（JSON+RSA/SHA-256+AES-128-CBC）与 B（XML+GBK+HMAC-SHA256）逐字节验证请求/响应、验签、密文（CBC+PKCS7 确定性）、错误签名 401；导出不含私钥/对称密钥、只含引用名（`KEY_REF_SECRET_REQUIRED` warning）；事件/KeyRef 视图无密钥 |
| 迁移（AC-01/CMP-05） | `core/tests/m1_migration.rs` | 1 | 用 001–008 SQL 构造 v0.4 旧库（`forward_and_record=1`、旧脚本规则、旧脚本变体+选中），新版打开后：service key/upstream fixed、default 场景、旧规则 `requires_mode_choice`+禁用+mode mock+response 映射、旧变体映射 script/utf-8、选中变体保留；`set_rule_enabled` 被拒 → `set_rule_mode` 后可启用；重复打开幂等 |
| 并发与稳定性（AC-09） | `core/tests/m1_concurrency.rs` | 1 | 脚本超时/抛异常/正常并发隔离（3 死循环 + 2 异常 + 8 正常），正常全部 200 且数据正确，超时 500 `SCRIPT_TIMEOUT`、异常 500 `SCRIPT_ERROR`，总耗时不拖垮；30 并发×10 轮静态 Mock 无失败；`get_runtime_status` 事件统计可见 |
| 契约/文档同步 | `core/tests/schema_contract_m1.rs` | 5 | README/CHANGELOG/MCP instructions 与指南链接同步；`MockResponseSpec` camelCase+默认值；`RequestEvent` 字段与 `HeaderEntry[]` 数组；core 无 tauri、迁移文件存在、fresh repo 默认场景与 MCP 默认开启 |
| MCP stdio 桥 | `mcp-bridge/src/main.rs` | 3 | 端口解析、错误响应、对活 MCP 服务器转发（Host 头通过校验、tools/list、通知 202 空响应、失败返回 Err） |
| NAS 实机 Nacos 2.3.0（鉴权开） | `core/tests/nas_nacos_e2e.rs` | 1（ignored，已单独跑通） | 见 §3 与 `docs/verification/nas-nacos-m1.md` |
| 回环 Nacos auth-off | `core/tests/local_nacos_noauth_e2e.rs` | 1（ignored，已单独跑通） | 见 §3 |

附带记录：
- 性能冒烟（`docs/verification/perf-m1.md`）：50 并发 20s，静态 Mock **150,435 RPS**，P95 0.45ms，0 错误。
- 前端构建：`web/` 已按 M1 模型重构（类型/API 分层 `api/tauri.ts` 唯一 `@tauri-apps` 引用/规则与响应编辑器/场景对话框/网络监控事件流/设置页/启动错误页），`npm run build` 通过；`scripts/check-boundaries.sh` 验证 `@tauri-apps` 只在 `web/src/api/tauri.ts`。

## 2. 验收场景对照（AC-01 ~ AC-15）

| AC | 结论 | 证据 / 说明 |
| --- | --- | --- |
| AC-01 运行与升级 | 通过（自动） | `m1_migration.rs`（旧库迁移、legacy 提示/禁用/转换）、`schema_contract_m1.rs`（默认 MCP 偏好、启动状态）、服务 4 态模型与 `restart_service`（`m1_mcp.rs`）。**桌面 GUI 实际启动/重启未人工点击验证**（见 §4）。 |
| AC-02 透传/录制/回放 | 通过 | `m1_proxy.rs::record_mode_upstream_and_event_to_variant_replay_gbk_duplicate_cookies`（record 转发真实上游、GBK、重复 Set-Cookie、转变体、停上游回放等价响应）；`m1_events_transfer.rs`（转规则保留编码/头）。 |
| AC-03 场景切换与故障 | 通过 | `m1_proxy.rs::scenarios_activate_and_clone_remaps_variants`、`faults_and_upstream_errors`；`m1_mcp.rs` 场景工具。事件记录场景/规则/故障。 |
| AC-04 结构化响应/方法/响应集 | 通过 | `m1_proxy.rs::structured_response_headers_charset_and_head`（201、XML、GBK、重复头、HEAD Content-Length）；`m1_mcp.rs` 变体与冲突；`m1_events_transfer.rs` 响应校验拒绝非法状态/保留头/非法正则（单元测试 + import 校验）；旧响应集迁移见 `m1_migration.rs`。 |
| AC-05 确定性匹配 | 通过（合并 v0.5 后更新） | `m1_proxy.rs::deterministic_priority_disable_and_conditions`；`matcher` 单测（6 档、priority、非法正则不崩溃、`createdAt` 降序/id 降序决胜）；重复规则不再拒绝，改由 `conflict` 单测与 `m1_rule_groups_conflicts.rs` 覆盖。 |
| AC-06 脱敏与安全 | 通过 | `m1_events_transfer.rs`（默认头/body 脱敏、raw 模式需确认、MCP 安全投影永不返回明文、导出安全投影）；`crypto_profile_m1.rs`（私钥/对称密钥不进入导出/事件/KeyRef 视图）；`m1_nacos_mcp.rs`（连接视图不回显密码）。 |
| AC-07 导入导出 | 通过 | `m1_events_transfer.rs::config_yaml_json_roundtrip_and_secret_scan`（YAML/JSON round-trip、dry-run、secret 字段拒绝、导出 secret 扫描、schemaVersion 拒绝）；`m1_migration.rs`（legacy 字段处理）；`m1_mcp.rs` 导入导出工具。 |
| AC-08 Nacos 2.3.0 NAS | 通过 | `docs/verification/nas-nacos-m1.md`：A（Feign，零改动）命中 mockproxy、record 转发真实 B、自排除 503、停止注销、A 回到 503；auth-off 用回环 Nacos + 本地桩测试覆盖。 |
| AC-09 并发与稳定性 | 通过 | `m1_concurrency.rs`（并发脚本超时/异常/正常隔离、30 并发稳定、事件统计）；事件队列有界丢弃单测 `test_queue_bounded_drops_oldest`。 |
| AC-10 无上游/上游异常 | 通过 | `m1_proxy.rs::faults_and_upstream_errors`（无规则 404 `NO_ROUTE`、不可达 502 `UPSTREAM_UNREACHABLE`、故障注入）；`m1_nacos_mcp.rs`（无实例 503）；`m1_proxy.rs` 路径不匹配 404。上游读超时 504 有实现（`client.rs` 映射）但**未在集成测试中构造慢上游验证**（见 §4）。 |
| AC-11 Nacos 护栏与故障隔离 | 通过 | `m1_nacos_mcp.rs::nacos_guardrails_and_validation`（prod/unknown/共享目标/冲突/非法地址/凭据字段）；`nacos_auth_401_relogin_retry_once`（token 失效自动重登重试）；Nacos 不可达时本地 Mock/固定上游仍工作（Nacos 仅影响注册/发现，`m1_proxy.rs` 固定上游测试不依赖 Nacos）。 |
| AC-12 外壳解耦 | 通过 | `core` 无 tauri 依赖（`check-boundaries.sh` + cargo tree）；`ControlService` 集成测试全部直接调用（无 Tauri）；`web/src/api/tauri.ts` 唯一 `@tauri-apps` 引用；`desktop` 仅为薄命令包装。 |
| AC-13 MCP 默认启动与工具覆盖 | 通过（自动） | `settings` 默认 `mcp_auto_start=true` / 27120（`schema_contract_m1.rs`）；`McpManager::boot` 自动启动 + 端口占用 `lastError`；`mcp-bridge` Host 头转发测试；`m1_mcp.rs` 覆盖服务/规则/变体/场景/故障/事件/导入导出/Nacos/Profile/设置；`mcp/server.rs` Host/Origin 校验单测。桌面实际启动自动监听未做 GUI 验证（见 §4）。 |
| AC-14 Agent 无人工干预验证 | 通过（等价路径） | `m1_mcp.rs` 全流程通过 JSON-RPC `handle_message` 驱动真实 `ControlService`（创建服务/规则 → 启动 → 真实 HTTP 请求 → 查询/计数事件 → 转规则 → 清理/设置）。未通过实际 stdio 桥接 + 运行中的 Tauri 进程重跑同一闭环（见 §4）。 |
| AC-15 银行 Profile 模板 | 通过 | `crypto_profile_m1.rs` 逐字节按 `vectors.json` 验证两 Profile 并存、验签、AES 密文、HMAC/GBK、401；`docs/design/templates/` 提供模板、脚本、vectors、test-only 密钥；导出/事件/视图无密钥。 |

## 3. 真实环境验证摘要

### 3.1 NAS Nacos 2.3.0（鉴权开启）—— AC-08 主流程

见 [`nas-nacos-m1.md`](./nas-nacos-m1.md) 完整输出。摘要：注册 `b-service`（metadata `mockproxy=true`、`advertise_ip=192.168.5.128`）→ A 的 `GET /call-b` 返回 `source=mock-b` → 切 record 后返回 `source=real-b`（`upstreamAddress=192.168.5.8:18080`）→ 只有 mock 实例时 503 `NACOS_NO_UPSTREAM_INSTANCE` → 停止注销 → A 回到 503。全部 PASS。

### 3.2 Nacos 2.3.0（鉴权关闭）—— 本机回环

在 NAS 上启动 auth-off 的 Nacos 2.3.0 隔离容器（数据在 `/home/dev`、内存 1g、`NACOS_AUTH_ENABLE=false`，端口映射 18848→8848），用 `ssh -N -L 18848:127.0.0.1:18848 nas-dev` 映射到本机回环后运行：

```bash
LOCAL_NACOS_ADDR=http://127.0.0.1:18848/nacos \
  cargo test -p mockproxyrs-core --test local_nacos_noauth_e2e -- --ignored --nocapture
# test local_nacos_noauth_register_discover_deregister ... ok
```

覆盖：无鉴权连接测试、创建个人 namespace、注册 `b-service`（metadata `mockproxy=true`）、未鉴权 OpenAPI 查到实例、仅 mock 实例时 503 自排除、停止后实例消失。验证完成已删除该容器与临时数据目录。

## 4. 未完成项 / 已知限制（如实记录）

1. **PKCS#12 加密容器解密未实现**：`parse_pkcs12` 当前对加密 `.p12` 返回可操作错误 `UNSUPPORTED_KEY_FORMAT`（建议 `openssl pkcs12 -nodes` 转 PEM 用 `pem_private_key`）。AC-15/RSP-10 的 P0 验收（PEM RSA/AES/HMAC/GBK）已通过，但设计 02 §7.2 列出的 PKCS#12 PBES2/PBE-SHA1-3DES 支持属于**未交付项**。
2. **正式性能基准未全量执行**：只跑了 50 并发×20s 静态 Mock 冒烟（150k RPS、P95 0.45ms）；设计 08 的 3 轮×60s 中位数、透传额外延迟对比、脚本池压力与 RSS 峰值场景未跑。
3. **桌面 GUI 手工流程未执行**：本机未启动 Tauri 窗口做点击验证（启动错误页、设置页、场景对话框、规则编辑器等仅通过 `vue-tsc`/`vite build` 与代码审查）；`cargo check -p mockproxyrs` 通过但未做 `tauri build` 打包。
4. **上游读超时 504**：实现有映射，但没有针对慢上游的自动化用例（只测了不可达 502 与故障注入 timeout 断连）。
5. **AC-14 严格闭环**：已用 MCP JSON-RPC 处理器直接驱动控制层完成闭环，未走「运行中的桌面进程 + stdio 桥接脚本」版本。
6. **P1 项按设计暂缓**：HAR 导入（返回 `NOT_IMPLEMENTED`）、事件导出 UI 按钮、回调模板 UI（控制层/MCP 有 `trigger_callback` 实现）、`SCN-03` 按 Header 覆盖场景（设置项存在但标记 P1 未启用）、SM2/SM3/SM4、规则「复制/移动到场景」UI、KeyRef 文件选择上传（支持粘贴 PEM/Base64/Hex）。
7. **前端未实现的 UI 扩展筛选**：网络监控筛选仅服务/模式/状态/未命中原因；`ruleId`/时间范围/`isRecording`/direction 与「应用到响应集」按钮未做（`eventToRule` API 与 `variant` 目标在控制层已支持）。

## 5. 关键产物清单

- 设计：`docs/design/00~08`、`docs/design/templates/`（Profile A/B 模板、脚本、vectors、test-only 密钥）
- 指南：`docs/guides/third-party-base-url.md`、`docs/guides/nacos-local.md`
- 验证：本报告、`nas-env-report.md`、`nas-nacos-m1.md`、`perf-m1.md`
- 脚本：`scripts/check-docs.sh`、`scripts/check-boundaries.sh`、`scripts/bench/run-m1-perf.sh`、`scripts/nas/verify-nacos.sh`（及环境准备 `scripts/nas/*`）
- CI：`.github/workflows/ci.yml` 增加前端 type-check/build、`cargo clippy --workspace`、`cargo test --workspace`、文档/边界检查
- 代码：`core/src/{control,domain,event,proxy,mock,mcp,repository}`、`desktop/src-tauri/src/{lib,state,commands/*}`、`mcp-bridge/src/main.rs`、`web/src/**`

# M2 需求纲要：Agent 集成测试与 MCP 进阶（本地优先）

| 项目 | 内容 |
|---|---|
| 文档状态 | 纲要（待 M1 实现期间/之后另开子线程细化，**不作为当前设计输入**） |
| 版本 | 0.4 |
| 更新日期 | 2026-12-21 |
| 代码基线 | v0.4.0 已有 MCP 初版；M1 继续补齐工具并默认启动开启 |
| 关联文档 | [产品总览](./00-product-overview.md)、[M1 详细需求](./01-m1-desktop-backend-and-nacos.md)、[M3 Server 纲要](./03-m3-server-and-qa-outline.md)、[Backlog](./04-backlog.md) |

> **v0.2 调整**：最新代码已实现 MCP 初版（内置 Streamable HTTP + stdio 桥接、13 个规则/响应集工具、实时同步）；M1 会在现有基础上随能力逐步补齐 MCP 工具并**默认随应用启动开启**，让开发者与 Delta/Agent 可在无人干预下自测。M2 不再是“从零做 MCP”，而是基于 M1 MCP 能力做**Agent 自主集成测试工作流、契约门禁与高级测试控制工具**。

## 1. 目标与用户故事

- **目标**：让 AI coding agent 通过 MCP 控制本机 mockproxyrs：基于真实录制/HAR（以及 Backlog 中的 OpenAPI）配置 Mock 规则/场景/故障、运行集成测试、观察请求事件、定位失败并迭代，提升自主编码后的验证闭环与交付质量。
- **典型故事**：后端开发用 AI Agent 修改一个调用第三方/下游的业务服务；Agent 通过 MCP 导入已录制响应/契约，配置成功/失败/超时场景，运行集成测试，读取事件定位失败原因，修改代码并重跑至绿。
- **非目标**：M2 不要求部署到共享测试服务器、不做多用户权限/SSO、不做远程团队共享（M3）；不把 MCP 做成规则引擎的第二种实现；不重复 M1 已有的底层规则/响应集存储。

## 2. 现有 MCP 基线（v0.4.0，M1 保留并扩展）

- 传输：Streamable HTTP `POST /mcp` 仅监听 `127.0.0.1`（默认端口 27120，无 GET 服务端推送）+ `mockproxyrs-mcp` stdio 桥接。
- 协议：JSON-RPC 2.0 `initialize` / `ping` / `tools/list` / `tools/call`；协议版本 2024-11-05 / 2025-03-26 / 2025-06-18；带 `instructions`（当前需随 M1 新语义更新）。
- 已实现工具（13 个）：`list_services`、`list_rules`、`get_rule`、`create_rule`、`update_rule`、`set_rule_enabled`、`delete_rule`、`list_response_variants`、`add_response_variant`、`rename_response_variant`、`update_response_variant`、`select_response_variant`、`delete_response_variant`。
- 共享路径：桌面 IPC 与 MCP 共用 `RuleStore`，规则/响应集变更落库后立即同步运行中的代理服务并广播前端；MCP 配置弹窗可设置端口/启停/自动启动（M1 改为默认开启）。
- M1 将随能力补充：服务 CRUD/启停、场景、故障、结构化响应、事件查询/清空、导入导出、Nacos 状态、银行 Profile 与密钥引用配置（私钥不可读回）等工具（见 [M1 详细需求](./01-m1-desktop-backend-and-nacos.md)）。

## 3. M2 核心原则与护栏

1. **薄适配层**：MCP 基于 M1 控制服务/本地接口，不重复实现代理/规则/存储；控制层是唯一行为来源。
2. **契约来源可追溯**：规则/响应来源标记 `recorded | har | openapi | manual`；优先从真实录制/HAR/OpenAPI 生成，避免 AI 凭记忆编造第三方协议；支持响应 schema 校验（OpenAPI 导入与契约校验在 Backlog，若作为 M2 硬门禁需提前）。
3. **防自证循环与测试作弊**：禁止通过放宽 Mock、删除断言、跳过测试使测试变绿；关键规则/测试变更可 diff/审计/人工确认；契约测试或少量真实 E2E 作为外部锚点。
4. **隔离与清理**：每个 Agent 任务/测试会话使用独立的临时作用域（服务/场景/规则命名空间或临时实例），支持 reset/cleanup；避免污染开发者现有规则与事件；多个执行者无隔离不得并发写同一状态。
5. **最小权限与本地安全**：MCP 只监听本机回环（如需本地控制接口需防未授权进程访问）；不暴露公网；敏感数据默认脱敏，原始模式需显式权限与警告；破坏性操作（删除/覆盖/清空）支持确认或审批模式。
6. **高层工具优先**：声明式规则集应用（dry-run + diff + 幂等）优于大量细碎 CRUD 工具；返回结构化结果与可操作错误，降低 Agent 误用与上下文消耗。

## 4. 传输/进程模型评估（细化时确认）

- 现状已是桌面进程内置 HTTP + stdio 桥接；M2 评估是否仍需本地控制接口/多实例/并发任务隔离（同一时刻只能有一个进程写 SQLite，避免多进程状态分叉）。
- 若需要多 Agent 并行，评估“临时项目/命名空间作用域”或“独立临时实例”方案；不影响默认单实例使用。
- M1 已决定默认启动开启；M2 细化远程（仅 M3）/本地鉴权与工具白名单策略。

## 5. 高级能力与工具清单纲要（细化时确认）

| 工具/能力 | 用途 | 状态/备注 |
|---|---|---|
| `apply_ruleset` / `validate_ruleset` | 声明式应用服务/场景/规则/响应集 YAML，支持 dry-run/diff、幂等、回滚 | M2 高层工具；M1 可先提供导入导出/dry-run API 基础 |
| `import_har` / `record_from` / `import_openapi` | 从抓包/录制/契约生成规则 | HAR 在 M1 P1；OpenAPI 在 Backlog |
| `set_scenario` / `clone_scenario` / `list_scenarios` | 场景切换/复制/查询 | 基础在 M1；高阶场景管理在 M2 |
| `inject_fault` / `set_delay` | 配置/关闭超时、连接重置、5xx/429、延迟、畸形响应 | 基础在 M1；MCP 工具需覆盖 |
| `reset_state` / `reset_events` / `cleanup_scope` | 清空会话状态、事件、计数、任务作用域 | M1 至少支持事件清空；M2 做作用域隔离 |
| `get_events` / `verify_request` | 查询/验证请求是否到达、命中规则、次数、header/body 断言 | M1 基础事件查询/清空；M2 高层断言/verify |
| `explain_match` | 解释某请求为何命中/未命中规则 | M2 优先（降低 Agent 盲改） |
| `health` / `list_services` | 就绪检查、服务/Nacos 状态 | M1 已有/补齐 |

## 6. 验收场景纲要（细化时确认）

- Agent 演示仓库：给定业务服务 + 第三方/下游录制或契约，Agent 通过 MCP 生成规则/场景（成功/失败/超时），运行集成测试、读取事件、修正代码并重跑至绿；规则变更可 diff/审计。
- 契约真实性：从真实录制/HAR 生成的规则可直接回放；Agent 不能无痕把失败用例改成成功；敏感数据默认脱敏且不可读取原始密钥。
- 并发隔离：两个 Agent/测试会话同时操作不同作用域互不影响；reset/cleanup 后无残留规则/事件污染。
- 安全：未授权本地进程无法调用控制/管理接口（按最终设计）；破坏性操作有审批/审计；不能将 Mock 注册到生产 Nacos。
- M1 基线回归：默认启动开启、HTTP+stdio 接入与现有 13 工具兼容。

## 7. M2 特确认问题（另开子线程时回答）

1. 目标 AI Agent 客户端（Claude Desktop/Code/Codex/Cursor/Delta/其他）与接入方式偏好（当前本地 HTTP / stdio 桥接已可用，是否需要其他传输）？
2. 是否需要 MCP Resources/Prompts（规则 schema、示例模板、测试工作流提示）而不仅是 Tools？
3. 是否需要把 OpenAPI 导入与响应 schema 校验提前到 M2 作为防伪造契约的硬门禁？还是先用录制/HAR？
4. 破坏性操作是否默认需要人工审批？哪些操作必须审批（删除规则/清空事件/覆盖服务）？
5. 任务级隔离采用“临时项目/作用域”还是“临时规则副本/独立实例”？是否需要同时启动多个 mockproxy 实例？
6. 是否需要为 M2 设计 `verify_request` 断言 DSL/响应校验（schema）规范？

## 8. 变更记录

| 版本 | 日期 | 变更 |
|---|---|---|
| 0.1 | 2026-12-21 | 初版：根据“先桌面后端 + Agent，后 Server”的决定，将 MCP 细化为 M2 本地优先纲要 |
| 0.2 | 2026-12-21 | 对齐 v0.4.0-beta.8 MCP 初版已落地：M1 保留并持续扩展 MCP；M2 调整为 Agent 集成测试工作流、契约门禁与高级测试控制工具 |
| 0.3 | 2026-12-21 | 代码基线更新为已合入 main 的 v0.4.0；同步需求评审修正（不改 M2 纲要范围） |
| 0.4 | 2026-12-21 | 同步 M1 银行类第三方 Profile/签名辅助/密钥引用能力（私钥不可通过 MCP 读回） |

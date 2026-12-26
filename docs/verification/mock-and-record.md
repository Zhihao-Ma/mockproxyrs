# `mock_and_record` 模式验证记录

## 目标

在现有 `mock` / `forward` / `record` 三种模式之上新增第 4 种互斥模式 `mock_and_record`，
恢复旧版 `forward_and_record` 的核心能力：**客户端继续收到规则 Mock 响应，同时同步转发真实上游并记录真实响应**。
旧字段 `forward_and_record` 仍保持已移除（显式传入返回 `LEGACY_FIELD_REMOVED`），不作为新接口。

## 行为定义

| 场景 | 客户端收到 | 真实上游 | 事件 |
|---|---|---|---|
| `mock_and_record`，上游正常 | 规则 Mock（静态或脚本） | 被请求一次 | `mode=mock_and_record`、`is_mock=true`、`forwarded=true`、`is_recording=true`、`response_source=upstream`；`response_*` 为记录到的真实上游响应 |
| `mock_and_record`，无上游 | 规则 Mock | 不请求 | 同上但 `response_source=error`、`error_code=NO_ROUTE` |
| `mock_and_record`，上游失败/超时/Nacos 无实例 | 规则 Mock | 尝试后失败 | 同上，`response_source=error`、`error_code=UPSTREAM_*/NACOS_*`、`upstream_error` 保留原因 |
| `mock_and_record`，规则带故障 | 故障注入结果（不转发、不返回 Mock） | 不请求 | 与其他模式一致，故障优先 |
| Mock 构建失败（如脚本运行时错误） | 与 `mock` 模式一致的错误响应 | 仍执行转发并记录 | 事件记录真实上游结果 |

- 转发为同步执行（与旧版 `forward_and_record` 一致）：上游耗时计入本次请求耗时。
- 脚本 Mock 同样执行转发（修复旧版脚本规则不转发的问题）。
- 记录的真实响应可查看详情并通过 `convert_event_to_rule` 转为新规则或响应变体；`response_*` 在事件中代表真实上游记录，客户端实际收到的 Mock 不写入事件 body。
- 网络监控/事件筛选中新增 `Mock 并记录` 模式；来源列显示 `Mock+记录`，详情页提示“响应区为真实上游记录；客户端收到 Mock”。

## 实现落点

- 领域：`core/src/domain/rule.rs` 的 `RuleMode::MockAndRecord`，序列化为 `mock_and_record`。
- 迁移：`core/src/repository/migrations/sql/013_add_mock_and_record_mode.sql` 重建 `mock_rule` 扩展 mode CHECK 约束，保留全部列/数据/`group_id` 与索引。
- 代理：`core/src/proxy/server.rs` 抽出 `build_mock_outcome` / `execute_forward`，`handle_mock_and_record` 先构建 Mock，再转发并记录，最后返回 Mock；上游/无上游失败时仍返回 Mock。
- 控制面/MCP：`parse_mode`、`set_rule_mode` 接受 `mock_and_record`；`instructions` 更新；导入导出沿用 `RuleMode` 序列化自动携带该模式。
- 前端：`RuleMode` 类型、规则模式下拉/迁移规则 banner、网络监控模式筛选与标记、事件详情提示。

## 自动化验证

- `core/tests/m1_proxy.rs`：
  - `mock_and_record_returns_mock_while_recording_real_upstream`：客户端收到 Mock、上游被请求、事件记录真实响应并可转为变体；
  - `mock_and_record_script_mock_and_upstream_failures_fallback_to_mock`：脚本 Mock + 上游不可达 + 无上游三种情况均返回 Mock，事件记录 `UPSTREAM_UNREACHABLE`/`NO_ROUTE`。
- `core/tests/m1_migration.rs`：`migration_013_rebuilds_rule_table_and_preserves_group_and_data` 验证 012→013 重建保留规则数据/分组，并允许 `mock_and_record`。
- `core/tests/m1_events_transfer.rs`：YAML 导出/导入保留 `mode: mock_and_record`。
- `core/tests/m1_mcp.rs`：MCP `set_rule_mode` 接受 `mock_and_record`。
- `core/tests/schema_contract_m1.rs`：迁移清单包含 `013_add_mock_and_record_mode.sql`。

最终校验结果见本次交付说明（fmt / clippy / workspace tests / web build / check-docs / check-boundaries）。

## 手工 GUI 验证建议

1. 规则编辑选择「Mock 并记录（转发并返回 Mock）」，配置静态/脚本 Mock 与服务上游；发请求应看到 Mock 响应，同时网络监控出现 `Mock 并记录` 事件与 `Mock+记录` 来源标记。
2. 上游关闭或服务无上游时发请求，客户端仍收到 Mock；事件详情显示 `UPSTREAM_UNREACHABLE`/`NO_ROUTE`。
3. 对录制事件点击「转为规则/变体」，确认转出的规则响应是真实上游内容。
4. 切到 `forward`/`record`/`mock` 验证原行为未回归；旧迁移规则 banner 选择「Mock 并记录」后可启用。

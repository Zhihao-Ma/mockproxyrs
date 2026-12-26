# 远端 main（v0.5.0-beta.1）功能合并记录与验证

- 日期：2026-12-25（Asia/Shanghai）
- 来源：`origin/main` = `613596a`（tag `v0.5.0-beta.1`，功能提交 `930c03c feat: add single-instance lock, rule groups, and conflict checks`）
- 目标：把远端新功能（单实例、规则分组、规则冲突校验、匹配确定性 D12、dev/release 隔离）合并进本仓未发布的 M1 基线（`ControlService` / `RuleSnapshot` / `priority` / 场景 / 结构化响应 / 导入导出 / Nacos），保留 M1 能力不回退，前后端/IPC/MCP/事件契约一致。
- 需求与设计基线：`docs/requirements/single-instance-and-rule-groups.md`、`docs/design/single-instance-and-rule-groups.md`（文末附「合并到本仓 M1 基线时的实现差异」）。

## 1. 合并映射

| 远端功能/文件 | 本仓合并落点 | 说明 |
| --- | --- | --- |
| `core/src/conflict.rs` | 同名新文件 | 扩展为同场景隔离、同条件指纹分组、复用 `MatchRankKey` 全序；报告增加 `scenarioId` / `conditional`；方法集合覆盖 7 个具体方法 |
| `core/src/domain/mock_config.rs`（`RuleGroup` 等 + `MockRule.group_id/created_at`） | `core/src/domain/rule.rs` | M1 已将领域模型拆分到 `rule.rs`；新增 `RuleGroup`/`RuleGroupSummary`/`RuleGroupDeleteResult`/`normalize_group_name`，`MockRule` 增加 `group_id`、`created_at` 由仓库分配 |
| 迁移 `009_add_rule_groups.sql` | `012_add_rule_groups.sql` | 本仓已有 009–011；列名沿用 `created_at_ms`，领域序列化仍为 `createdAt` |
| `core/src/repository/{mod,sqlite}.rs` 分组/批量/冲突查询 | 同名文件 | 新增分组 CRUD、归属、批量启停、清空（返回删除 ids）、`conflict_snapshot`；`save_rule` 插入时分配单调 `created_at` 并校验分组归属；`update` 不覆盖 `group_id`；`list_rules` 改为 `created_at_ms DESC, rowid DESC` |
| `core/src/proxy/rule_store.rs` / `proxy/server.rs` 增量 matcher | `core/src/control/service.rs` + `runtime.refresh` + `proxy/matcher.rs` | 本仓为 `RuleSnapshot` 整体重建；分组元数据变更（`set_rule_group`、保留规则的删除分组）不再重建快照；批量/清空单事务 + 单次刷新 + 单条事件 |
| 匹配 D12（未启用跳过、同 key 较新者优先、多条正则确定顺序） | `core/src/proxy/matcher.rs` | 新增公开 `MatchRankKey`（`priority → 6 档 → created_at 降序 → id 降序`），匹配器与冲突分析器共用；禁用规则原本已跳过 |
| `core/src/event/types.rs` `RuleChangeEvent` 新事件 | `core/src/event/types.rs` `ChangeEvent` | 新增 `batchEnabled` / `rulesCleared` / `ruleGroupCreated/Updated/Deleted`；批量与清空事件额外带 `revision`；`rulesCleared` 不带 `ruleIds`（轻量） |
| `core/src/mcp/{tools,protocol}.rs` 8 个工具 + instructions | 同名文件 | `list_rule_groups/create_rule_group/rename_rule_group/delete_rule_group/set_rule_group/set_rule_group_enabled/set_service_rules_enabled/list_rule_conflicts`；`create_rule` 支持 `group_id`，`update_rule` 拒绝 `group_id` 参数（须走 `set_rule_group`）；`DEFAULT_MCP_PORT` dev 27121 / release 27120 |
| `desktop/src-tauri/src/single_instance.rs` | 同名新文件 | 锁按「用户 + 规范化数据目录哈希」作用域（不同 `--data-dir` 可并存、同一数据目录互斥；dev/release 默认目录不同可并存）；判定先于日志/DB/data_dir/端口/窗口；关闭主窗口退出并 graceful shutdown（停 MCP/代理/Nacos/事件） |
| `desktop/src-tauri/src/commands/mock.rs` 分组命令 | `commands/groups.rs` + `commands/service.rs` | 新增 8 个 IPC 命令；`delete_rules_by_service` 改走 `clear_service_rules` 批量路径；保留 M1 旧命令兼容包装 |
| `web/src/*` 分组/冲突/过滤/拖拽/TriState/MCP 端口 | 同名 M1 前端 | 在 M1 重构后的前端上重做：分组树、选中/筛选、三态批量、冲突总览/弹窗/行内标记/定位、pointer 拖拽、事件与路由跳转、dev `PREFS_KEY`/默认端口 27121 |
| 需求/设计文档、README、CHANGELOG | 已复制/更新 | 旧 `DUPLICATE_RULE`、固定 27120、009 迁移等过时描述已同步修订 |

## 2. 关键合并决策（M1 语义对齐）

1. **唯一全序**：`priority` 降序 → 6 档匹配档位 → `created_at` 降序（较新者优先，D12）→ `id` 降序。`proxy/matcher.rs::MatchRankKey` 为唯一实现，冲突分析器直接复用；C2 的 GET/ALL 档位差、C4 的 priority 覆盖均按此判定。
2. **冲突边界**：只在同一 `scenario_id` 且 `conditions` 指纹相同的已启用规则之间判定（运行时只匹配 active 场景且条件不满足会跳过；跨场景/条件不同不误报）；`RuleConflict` 带 `scenarioId`、`conditional`，带条件冲突提示“满足条件时”。
3. **重复匹配不再被拒绝**：移除 M1 的 `DUPLICATE_RULE` 保存拦截（与需求 5.4「冲突非阻断、可有意保留」冲突），改由 `list_rule_conflicts` / 界面冲突提示呈现；README/instructions/设计文档同步。
4. **created_at 单调分配**：插入事务内 `max(now, MAX+1)`（忽略调用方时钟，克隆/导入同毫秒也严格递增），更新保持不变；`MockRule::new` 不再写实时时钟；`list_rules` 用 `created_at_ms DESC, rowid DESC`。
5. **写入与事件**：分组 CRUD/归属/批量/清空统一走 `ControlService`；`update_rule` 不触碰归属；`save_rule` 仓库层也校验分组同服务；`set_rule_group` 与保留规则的删除分组不重建运行中快照；批量/清空单事务 + 单次快照刷新 + 单条轻量事件（空清空不产生事件/revision）。
6. **单实例作用域**：按「用户 + 数据目录」而非仅 dev/release 标识，使 `--data-dir`/`MOCKPROXYRS_DATA_DIR` 恢复路径可用并满足 SI-01；dev/release 默认目录天然隔离。
7. **dev 端口**：`DEFAULT_MCP_PORT = 27121`（debug）/`27120`（release）；本仓 MCP 偏好存 DB，debug 启动时把存量 `mcp.port == 27120` 迁移为 27121；前端 dev 使用独立 localStorage key（仅旧偏好迁移用）。
8. **范围外**：分组导入导出、嵌套分组、运行时多命中检测（C3）按需求不纳入；`bump-version.sh`/版本号（0.5.0-beta.1）/Windows wix 版本属发布流程，未合并，本仓版本保持 M1 基线。

## 3. 独立评审与再编码

合并完成后送独立评审（评审结论：暂不进入用户测试），按严重级别逐项修复并复验：

| 编号 | 问题 | 处理 |
| --- | --- | --- |
| B1 | 冲突分析未按场景隔离（跨场景误报、`winRuleId` 可能非实际生效）；场景切换不刷新 | `RuleMeta`/`conflict_snapshot` 增加 `scenario_id` 与条件指纹；按场景分别分析；`RuleConflict` 增加 `scenarioId`；前端 `onScenarioSelect`/`scenarioChanged` 刷新冲突并在弹窗显示场景；新增跨场景/克隆场景/条件测试 |
| B2 | 冲突胜负未用完整全序（C2 GET/ALL、C4 priority、错误 message） | 抽出并共用 `MatchRankKey`；C2 按具体方法计算档位与赢家；C4 仅当有效精确赢家在全序上确实先于正则才报；修正 message 与单测（C2 GET 胜 ALL；priority 覆盖档位；ALL 精确赢家；高 priority 正则不报 C4） |
| M1 | `created_at` 单调分配未生效（克隆/导入共用 now、同毫秒并列） | 插入路径一律由事务分配；`MockRule::new` 置 0；克隆/导入自动获得严格递增时间；新增同毫秒/克隆/更新不变测试；列表排序改 `rowid DESC` |
| M2 | 冲突忽略 `conditions` | 条件指纹作为冲突分组键；条件不同不报；同条件规则 `conditional=true` 且文案提示“满足条件时”；新增测试 |
| M3 | 单实例锁忽略 `--data-dir`，阻断启动失败页恢复路径 | 锁/激活文件按「用户 + 数据目录哈希」作用域；新增不同数据目录可并存、同数据目录互斥、判定不创建数据目录、并发仅一个主实例测试 |
| M4 | 前端 `applyRevision` 推进脏规则 revision，绕过乐观并发 | `applyRevision` 跳过 `isDirty` 规则；`refreshServiceQuietly` 应用服务 revision |
| m1/m2 | `rulesCleared` 携带全量 ruleIds；`shutdown` 未停 MCP | 事件改为 `{serviceId, revision}`；`ControlService::shutdown` 先 `mcp.stop()`；空清空无事件 |
| m3/m6/m7 | 分组命令/事件 revision 与刷新、快照重建 | 批量/删除事件带 revision；前端批量/删除/清空后 `refreshServiceQuietly` 应用 revision；元数据变更不重建快照 |
| m4 | 仓库层未校验跨服务分组 | `save_rule` 插入时校验分组存在且同服务（新增仓库层测试） |
| m8/m9 | 文档旧语义与 `cargo fmt` 失败 | 统一修订 00/01/03/05/README/CHANGELOG/verification 文档与错误码表；`cargo fmt --all` 通过 |
| m10/Nit | 测试缺口、冲突文案、新增规则默认分组口径、三态开关配色 | 补测试；文案改为“按匹配优先级当前生效”；`addNewRule` 在「仅展示当前分组」且当前范围是真实分组（含组内规则选中）时落入该分组；其余样式按 M1 既有风格 |

### 第二轮复审与修复

第一轮修复后复审仍指出 1 项 Blocker 与若干 Major/缺口，均已修复：

| 问题 | 处理 |
| --- | --- |
| 单实例 data-dir 规范化在「首次不存在 → 创建后」得到不同哈希（macOS `/var`→`/private/var`、Windows `\\\\?\\` 前缀），首次用新 `--data-dir` 可能起两个主实例 | `normalize_data_dir` 改为：词法绝对化（去 `.`/解析 `..`/去尾斜杠）后 canonicalize **最近的已存在祖先**，再把不存在的尾部拼回——目录创建前后结果一致；新增首次不存在→创建后仍命中同一锁、尾斜杠/`.`/`..`/相对路径别名测试 |
| `applyRevision` 跳过脏规则后，本端批量启停/保留规则的删除分组已合并进本地快照的脏规则 revision 不前进，随后保存误触发 `REVISION_CONFLICT` 重载丢编辑 | `applyBatchEnabled`/`applyGroupDeleted` 接收事件 `revision`，对已并入本地与快照的受影响规则推进 revision；批量/分组删除命令后补 `refreshServiceQuietly`；仅未合并的其它脏规则保持旧 revision 用于并发保护 |
| `apply_import_batch` 直接 INSERT 绕过 `created_at` 单调分配（多条导入同时间） | 导入批量内新规则逐条走 `allocate_created_at`（更新保留原值）；新增「导入 4 条规则 createdAt 严格递增、重复导入不变」测试 |
| MCP `clone_scenario(include_rules)` / `delete_scenario` / `import_config` 只发 `scenarioChanged`，前端规则列表不刷新 | 前端 `scenarioChanged` 触发 `refreshRulesFromServer()`：重拉规则/分组/场景并**保留本地脏规则**做合并（新增、upsert、移除服务端已删除的非草稿）；命令成功后同步刷新服务 revision |
| C4 未覆盖含 query 的完整 URL 精确规则 | 冲突分析对含 `?` 的精确规则以 path 部分匹配正则并纳入 C4（新增测试） |
| 文档描述漂移（`rulesCleared`/`ruleGroupDeleted` 的 `revision`、`set_rule_group` 不重建快照、刷新描述） | 同步更新设计文档与附录注记 |

## 4. 实际执行的校验（本机 macOS arm64, Rust 1.100.1）

```bash
cargo fmt --all --check                                  # 通过
cargo clippy --workspace --all-targets -- -D warnings    # 通过（仅 workspace manifest 的 unused dependency 提示）
cargo test --workspace                                   # 116 passed, 0 failed, 2 ignored（NAS/本机 Nacos 实机用例默认 ignored）
(cd web && npm run build)                                # vue-tsc --noEmit && vite build 通过（仅 chunk 体积告警）
bash scripts/check-docs.sh                               # PASS
bash scripts/check-boundaries.sh                         # PASS
git diff --check                                         # 通过
```

### 新增/更新的自动化覆盖

| 目标 | 数量 | 覆盖点 |
| --- | --- | --- |
| `core/src/conflict.rs` 单测 | 10 | C1/C2/C4 基础与赢家、跨场景不冲突+场景标注、条件指纹与 `conditional`、C2 档位/priority、C4 全序（含 priority 高正则、ALL 精确赢家）、priority 覆盖 created_at、C5、7 方法展开与组名、完整 URL 精确规则遮挡正则 |
| `core/src/proxy/matcher.rs` 单测 | 8 | 6 档、priority 覆盖档位、禁用跳过、条件、非法正则、精确重复较新者胜、多条正则较新者胜与 priority 覆盖 |
| `core/tests/m1_rule_groups_conflicts.rs` | 11 | 分组 CRUD/计数/排序/归属/跨服务拒绝、`update_rule` 不覆盖归属、两种删除、清空保留分组、批量单事件+运行时生效、MCP 8 工具与参数契约、冲突 C1/C2/C4+场景/条件隔离、`created_at` 单调与克隆顺序、仓库层跨服务分组校验、空清空无事件、dev 旧端口 27120→27121 迁移、导入多条规则 createdAt 严格递增且重复导入不改、事件/类型 camelCase |
| `desktop/src-tauri/src/single_instance.rs` 单测 | 8 | 第二实例激活与 pending、错误 token/半截地址不激活、stopping 拒绝与 drop 后接管、并发仅一个主实例（持锁重叠检测）、锁/地址文件释放、不同 data-dir 并存/同 data-dir 互斥、判定不创建 data-dir、首次不存在的 data-dir 创建前后同一作用域、尾斜杠/`.`/`..`/相对路径别名互斥 |
| `core/tests/m1_migration.rs` / `schema_contract_m1.rs` | 1 / 5 | 001–008 旧库升级并验证 012 分组表可用（建组/归组/清空保留分组）、迁移清单含 012、默认 MCP 端口断言改为 `DEFAULT_MCP_PORT` |
| 全量回归 | — | 既有 M1 集成测试（代理运行时/事件脱敏/导入导出/MCP/Nacos 桩/银行 Profile/迁移/并发/契约）全部通过 |

## 5. 未执行项 / 需人工 GUI 验证

- **无 GUI 环境未点击验证**：分组拖拽（pointer 事件）、右键子菜单、冲突弹窗布局/定位/在全部规则中查看、三态开关、筛选/展开收起组合、网络监控跳转、事件到达时序（命令返回与 `batchEnabled`/`rulesCleared` 事件先后）需在桌面端按需求清单人工确认。
- **单实例真机场景**：连续启动两次（正常/极短间隔）、最小化/隐藏后激活、强杀后重启、关闭主窗口退出（macOS/Windows/Linux）、dev 与 release 并存、两个 dev 仅一个、启动失败页按提示切换 `--data-dir` 恢复。
- **复审状态**：两轮独立评审的 Blocker/Major 已全部修复并复验；仍建议按下方清单做人工 GUI 验证。
- **未做**：`tauri build` 安装包打包、性能基准重跑（分组/冲突主流程改动未触及代理热路径；`analyze_rule_conflicts` 为按需 IPC）、C3 运行时多命中检测、分组导入导出（需求非目标）。

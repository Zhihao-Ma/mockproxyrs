# 更新日志

本文件记录每个版本的变更，同时是应用内「版本更新」弹窗的数据源：发布时 `bump-version.sh` 把 `[Unreleased]` 改为对应版本号，应用启动时按当前版本号抽取该小节展示。格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循[语义化版本](https://semver.org/lang/zh-CN/)。

## [Unreleased]

## [0.5.0-beta.2] - 2026-12-29

### 新增规则模式 `mock_and_record`（返回 Mock + 转发记录真实响应）
- 处理模式新增第 4 种 `mock_and_record`（界面「Mock 并记录」）：客户端仍收到规则 Mock 响应（静态或脚本），同时同步转发真实上游并把真实响应记录到事件（可查看、可转为规则/响应变体）
- 无上游或上游转发失败时客户端仍返回 Mock 响应；事件记录 `NO_ROUTE` / `UPSTREAM_*` 错误摘要。事件标记 `mode=mock_and_record`、`isMock=true`、`forwarded=true`、`isRecording=true`，`response_*` 为已采集的真实上游响应（供查看/转规则），`response_source=upstream|error`
- 旧字段 `forward_and_record` 仍保持已移除（显式传入返回 `LEGACY_FIELD_REMOVED`）；旧迁移规则可显式选择 `mock_and_record` 恢复旧行为；MCP、导入导出、事件筛选、网络监控与规则编辑界面同步支持
- 迁移 `013_add_mock_and_record_mode.sql` 重建 `mock_rule` 扩展 mode CHECK 约束（保留数据、group_id 与索引）

### 服务编辑弹窗简化（前端开发友好）
- 编辑服务默认只显示旧版三件套：服务名称、监听地址、目标地址（填写=固定上游、留空=仅 Mock，并恢复目标地址历史下拉）；服务 Key、Nacos 服务发现、Profile 与网络、Nacos 注册、服务级脱敏收进「高级设置」
- 「高级设置」位于弹窗 footer 左侧（右侧仍为取消/保存），默认收起；服务已有高级配置时自动展开，折叠态显示已配置高级项摘要 chip 可点击展开；保存校验命中隐藏字段时自动展开并提示
- 新建服务仍走侧边栏的简单表单，未受影响

### 合并自 v0.5.0-beta.1：单实例、规则分组与冲突校验
- **桌面单实例**：重复启动只唤起已有主窗口（不新建进程/窗口，不初始化日志、DB、脚本引擎或端口）；关闭主窗口即退出（含 macOS）并释放端口；单实例锁用 OS 文件锁实现，崩溃自动释放；锁按「用户 + 数据目录」作用域（不同 `--data-dir` 可并存，同一数据目录互斥）；dev 与 release 使用独立数据目录（`mockproxyrs-dev`）与默认 MCP 端口（dev 27121 / release 27120）
- **规则分组**：服务内分组 CRUD、规则归属独立写入（`set_rule_group`，`update_rule` 不覆盖 `groupId`）；侧边栏分组树 + 新建/重命名/两种删除/拖拽与右键移动；Mock 规则页按分组展示、「展示全部/仅展示当前分组」筛选、全部展开/收起（同时作用于分组与规则卡片）、分组三态批量启用与服务级「全部启用」；清空规则保留分组；删除分组保留规则或连带删除
- **冲突校验**：`core/conflict.rs` 纯函数分析已启用规则，与运行时一致：同场景隔离、同条件指纹分组、全序取赢家（C1 精确重复、C2 正则同模式重复为 error；C4 精确遮挡正则为 info；C5 不报；C3 留待运行时），经 IPC（`analyze_rule_conflicts`）与 MCP（`list_rule_conflicts`）暴露；非阻断，报告携带参与规则明细、`scenarioId`、`conditional` 与 `winRuleId`
- **匹配确定性统一**：`priority` 降序 → 6 档匹配顺序 → `createdAt` 降序（较新者优先）→ `id` 降序，匹配器与冲突分析器共用 `MatchRankKey`；`createdAt` 由插入事务单调分配；重复匹配条件不再以 `DUPLICATE_RULE` 拒绝保存，改为冲突提示
- **MCP 对齐**：新增分组/批量/冲突 8 个工具（`list_rule_groups`、`create_rule_group`、`rename_rule_group`、`delete_rule_group`、`set_rule_group`、`set_rule_group_enabled`、`set_service_rules_enabled`、`list_rule_conflicts`），`instructions` 同步
- **事件**：新增 `batchEnabled`、`rulesCleared`、`ruleGroupCreated/Updated/Deleted` 轻量事件；批量操作后端单事务 + 单次快照刷新 + 单条事件

### M1：后端联调能力（Spring Cloud + Nacos 2.3.0）
- **处理模式 `mode`**：用 `mock` / `forward` / `record` 取代 `forward_and_record`（后续在 Unreleased 中新增 `mock_and_record` 恢复“返回 Mock + 转发记录真实响应”能力）；旧数据迁移后带 `requiresModeChoice` 标记，选择模式前不能启用；MCP 显式传 `forward_and_record` 返回 `LEGACY_FIELD_REMOVED`
- **结构化响应**：状态码、响应头（保留重复、拒绝 hop-by-hop/非法头）、Content-Type、charset（UTF-8/GBK/GB18030）、`bodyEncoding`（text/base64）与 body 统一为 `MockResponseSpec`，默认响应与响应变体共用；旧 `mockResponse`/`useScript` 保持读写兼容（同时传新旧字段返回 `RESPONSE_CONFLICT`）
- **确定性匹配**：`priority` + 6 档匹配顺序 + 创建顺序决胜（较新者优先，合并 v0.5 后统一）；禁用规则不参与匹配；方法扩展 PATCH/HEAD/OPTIONS；Header/Query 条件
- **场景**：每服务 `default` + 自定义场景，激活切换立即生效并持久化；删除预览影响；`clone_scenario` 深复制规则与变体（重映射变体 id）
- **故障注入**：`status_error` / `timeout` / `connection_reset` 等；延迟独立于故障
- **事件与脱敏**：所有请求生成 `RequestEvent` 并持久化（保留 7 天/最多 10000 条可配）；异步有界队列不阻塞代理；默认脱敏 Authorization/Cookie/Set-Cookie 等敏感头与可配置 body 规则，raw 模式默认关闭且需确认；查询/计数/清空/导出/`convert_event_to_rule`；MCP 始终返回安全投影
- **脚本能力**：每请求独立 QuickJS 上下文与并发/超时隔离；新增 `request.bodyBase64`、charset 编解码、keyRef crypto host API（SHA-256/SHA-1、HMAC-SHA256、Base64/Hex、AES-128/256-CBC PKCS#7、RSA PKCS#1 SHA-256/SHA-1 签名验签与加密解密、randomBytes）
- **银行类 Profile 与 KeyRef**：Profile 默认字符集/回调模板、KeyRef（PEM 私钥/公钥、证书、对称密钥、raw secret、PKCS#12）只写不回显，导出仅引用名；模板与测试向量见 `docs/design/templates/`
- **Nacos 2.3.0 接入**：连接（鉴权开/关、环境变量凭证、TLS 校验）、实例注册/心跳/注销/断线重试、动态 reconcile；上游服务发现排除 `mockproxy=true` 与自身，无实例返回 503 `NACOS_NO_UPSTREAM_INSTANCE`；生产环境硬阻断、共享默认 namespace/group 需显式确认；注册/发现可分离配置
- **导入导出**：YAML/JSON 统一 schema v1，`dry_run` 预览、`prune`、secret 字段扫描与导出脱敏警告；`KEY_REF_SECRET_REQUIRED` 提示补传密钥
- **控制层与 MCP**：新增平台无关 `ControlService`（Tauri IPC 与 MCP 共用）；MCP 默认随应用启动（127.0.0.1:27120，DB 持久化偏好），Host/Origin 校验；工具覆盖服务生命周期、结构化响应、场景、故障、事件、导入导出、Nacos 状态、Profile/KeyRef、设置；`instructions` 更新
- **桌面端运行**：数据目录 `--data-dir`/`MOCKPROXYRS_DATA_DIR`/平台默认；启动失败（DB 损坏/迁移失败）结构化错误页；服务 4 态与 `boundAddr`/Nacos 状态展示；`restart_service`
- **接入文档**：`docs/guides/third-party-base-url.md`（Feign/RestTemplate/WebClient/SDK/Vite 覆盖 base URL）、`docs/guides/nacos-local.md`（Nacos 2.3.0 + Spring Boot 2.7 本地/NAS 接入）、`docs/verification/m1-verification-report.md`


## [0.4.0] - 2026-12-19

### 规则命名 / Rule Names
- 规则支持接口命名：接口名称仅作展示标签，不参与匹配。规则列表与收起态规则卡优先显示名称（收起态第二行以小字显示 URL）；右键规则列表项变为无边框输入框就地重命名（全选当前名称，回车或失焦提交，值未变不保存，Esc 取消，留空则清除并回退显示 URL）；右键配置页规则卡会展开该规则并聚焦接口名称输入框（同样全选）。展开态规则卡的「接口名称」与方法同一行，URL 单独一行。MCP 的 `create_rule` / `update_rule` 同步支持 `name`

  Rules can be named. The rule list and collapsed cards show the name first (collapsed cards keep the URL on a smaller second line). Right-click a rule in the list to rename it inline (borderless input, text selected, Enter or blur saves, unchanged values are not sent); right-click a rule card to expand it and focus the name field
- MCP 的 `create_rule` / `update_rule` 支持 `name`（空串或 null 清除名称）；展开态规则卡的「接口名称」与方法同一行，URL 单独一行

  MCP `create_rule` / `update_rule` accept `name` (empty string or null clears it); in the expanded rule card the name shares a row with the method, and the URL gets its own row

### 版本更新提示 / Version Update Notice
- 升级后首次启动展示从哪个版本更新到哪个版本及当前版本的变更内容；内容过长时在弹窗内部滚动（暂时仅中文）

  After upgrading, the first launch shows the previous and current version plus the current release notes; long notes scroll inside the dialog (Chinese only for now)
- 测试版之间升级也会提示：版本号写入应用，由 `bump-version.sh` 维护（测试版在版本文件中带 `-beta.N` 后缀）

  Beta-to-beta upgrades are noticed too: the version is embedded in the app and maintained by `bump-version.sh` (beta builds carry a `-beta.N` suffix)

### 响应集 / Response Sets
- 规则可保存多条命名响应，在 Mock 响应编辑器上方以 tab 展示，点击切换当前生效的响应；再点一次已激活的 tab 则取消激活，回到规则默认响应

  Rules can store multiple named responses, shown as tabs above the mock editor; click to switch, click the active tab again to fall back to the rule's default response
- **每条响应（含规则默认响应）可以是 JSON 或 JS 脚本**：编辑器右上角切换，脚本可按请求动态生成状态码 / 响应头 / 响应体。切换类型会清空当前内容（非空时先确认）

  Every response, including the rule's default, can be JSON or a JS script — switch at the top-right of the editor; scripts build status / headers / body from the request. Switching kind replaces the content (with a confirm when non-empty)
- tab 尾部「+」新增响应并自动激活；右键 tab 可重命名或删除；删除激活项后回到规则默认响应

  "+" appends a new response and activates it; right-click a tab to rename or delete; deleting the active one falls back to the rule's default response
- 网络监控的「应用」按钮写入实际生效的那条响应，并保留规则的延迟等其它设置

  The network monitor "apply" action writes to the effective response and preserves the rule's other settings

### 多页面 / 多入口同步 / Live Sync
- 通过 MCP 或其它窗口对规则、响应集的修改会实时同步到当前页面；正在编辑、尚未保存的规则不会被覆盖

  Edits made through MCP or another window appear live; rules with unsaved local edits are left alone
- 保存规则只发送改动的字段，不再整条覆盖——修复了页面持有旧快照时保存规则会把 MCP 新加的响应变体冲掉的问题

  Saving a rule now sends only the changed fields instead of overwriting the whole row; this fixes variants added via MCP being wiped when a page saved from a stale snapshot

### MCP 服务器 / MCP Server
- 内置 MCP（Model Context Protocol）服务器，AI 客户端可查询服务、对规则与响应集增删改查，变更对运行中的代理服务即时生效

  Built-in MCP server: AI clients can list services and manage rules & response sets; changes apply to running proxies immediately
- 侧边栏底部新增「MCP」入口：启停服务器、设置端口（默认 27120）、随应用自动启动、一键复制 HTTP / stdio 客户端配置，以及一段可直接发给 Agent 的接入指令

  New "MCP" entry in the sidebar: start/stop, port (default 27120), auto-start with the app, copy HTTP / stdio client config, or copy a ready-to-send prompt that lets an AI agent install it itself
- 服务端 instructions 补全了脚本 API（request 字段、return 形态、限制）、响应约定（Content-Type 固定、不校验 JSON）与 URL 匹配语义（精确相等非前缀、正则不锚定、未启用规则仍参与匹配）

  Server instructions now document the script API (request fields, return shapes, limits), response conventions (fixed Content-Type, no JSON validation) and URL matching (exact, not prefix; regex unanchored; disabled rules still match)
- 工具契约调整：`update_rule` 不再接受 `selected_variant_id`；变体工具的 `mock_response` 改为 `content` 并新增 `kind`；`select_response_variant` 的 `variant_id` 可为 null；新增 `rename_response_variant` / `update_response_variant`

  Tool contract changes: `update_rule` no longer takes `selected_variant_id`; variant tools use `content` + `kind` instead of `mock_response`; `select_response_variant` accepts null; new `rename_response_variant` / `update_response_variant`
- 新增 stdio 桥接程序 `mockproxyrs-mcp`（需自行 `cargo build -p mockproxyrs-mcp`），供只支持子进程方式的客户端使用

  New stdio bridge `mockproxyrs-mcp` (build with `cargo build -p mockproxyrs-mcp`) for clients that only support subprocess servers

### 规则列表 / Rule List
- 规则 URL 超长时改为开头省略，完整展示尾部；展开规则时 URL 输入框也定位到尾部

  Overlong rule URLs now ellipsize at the start, keeping the tail visible; expanding a rule scrolls its URL input to the end
- 收起态规则右侧新增删除图标，无需展开即可删除

  Collapsed rules have a delete icon on the right, so they can be removed without expanding
- 修复新建规则输入 URL 后列表出现重复条目的问题（规则变更回显被误认为另一端新建）

  Fixed a duplicate card appearing right after a new rule's URL was entered (the rule-change echo was mistaken for a rule created elsewhere)
- 修复窗口较宽时收起态规则的 URL 被推向右侧、左侧留出大段空白的问题

  Fixed a wide collapsed rule pushing its URL to the right with a large gap on the left
- 修复短 URL 在收起态仍显示省略号、并与 URL 开头重叠的问题（截断状态按每个展示位置独立判断，布局稳定后再测量）

  Fixed a short URL still showing an ellipsis overlapping its start in the collapsed row (truncation is now judged per location after layout settles)
- 修复未截断的规则名称/URL 仍显示省略号、并压在文字开头的问题

  Fixed the ellipsis being shown (over the first characters) even when the rule name/URL was not truncated
- 展开态规则点击头部空白处即可收起，不必点中箭头；开关与删除按钮不受影响

  Clicking anywhere on an expanded rule's header collapses it, not only the chevron; switches and delete keep acting on themselves

### 服务 / Services
- 服务列表的闪电图标区分运行状态：运行中实心、未启动空心，并在启动 / 停止后即时更新（其它入口的启停同样同步）

  The sidebar bolt icon now reflects running state (filled when running, outlined when stopped) and updates immediately after start/stop, including changes made elsewhere
- 服务配置的目标地址输入框默认展示尾部，聚焦时也定位到尾部

  The target URL field shows its tail by default and on focus

### 响应编辑器 / Response Editor
- 弹窗内新增「保存」按钮，并支持 Ctrl/⌘+S 保存，无需关闭弹窗即可持久化

  New 保存 button and Ctrl/⌘+S in the dialog to persist without closing it
- 修复 JSON 模式下「格式化」按钮文字丢失的问题

  Fixed the 格式化 button label going blank in JSON mode

### 代理 / Proxy
- 开启 Mock 且转发录制的规则，上游转发失败时改为返回 Mock 响应，不再返回 500 错误；未开启 Mock 的透传不受影响

  Rules with mock + forward-and-record now return the mock response when the upstream forward fails instead of a 500 error; plain passthrough without mock is unchanged

## [0.4.0-beta.8] - 2026-12-03

### 规则 / Rules
- 规则支持接口命名：接口名称仅作展示标签，不参与匹配。规则列表与收起态规则卡优先显示名称（收起态第二行以小字显示 URL）；右键规则列表项变为无边框输入框就地重命名（全选当前名称，回车或失焦提交，值未变不保存，Esc 取消，留空则清除并回退显示 URL）；右键配置页规则卡会展开该规则并聚焦接口名称输入框（同样全选）。展开态规则卡的「接口名称」与方法同一行，URL 单独一行。MCP 的 `create_rule` / `update_rule` 同步支持 `name`
- 修复未截断的规则名称/URL 仍显示省略号、并压在文字开头的问题

### 应用 / App
- 升级后首次启动弹出「版本更新」提示：显示从哪个版本更新到哪个版本，以及当前版本的变更内容（中文）；内容过长时在弹窗内部滚动
- 测试版与正式版使用同一套版本号流转：版本号写入应用，测试版之间升级也会提示；Windows MSI 安装包的版本号由 `bump-version.sh` 自动维护（MSI 只接受纯数字版本）

## [0.4.0-beta.7] - 2026-12-02

本节为截至该测试版的 0.4.0 全部变更。

### 响应集 / Response Sets
- 规则可保存多条命名响应，在 Mock 响应编辑器上方以 tab 展示，点击切换当前生效的响应；再点一次已激活的 tab 则取消激活，回到规则默认响应

  Rules can store multiple named responses, shown as tabs above the mock editor; click to switch, click the active tab again to fall back to the rule's default response
- **每条响应（含规则默认响应）可以是 JSON 或 JS 脚本**：编辑器右上角切换，脚本可按请求动态生成状态码 / 响应头 / 响应体。切换类型会清空当前内容（非空时先确认）

  Every response, including the rule's default, can be JSON or a JS script — switch at the top-right of the editor; scripts build status / headers / body from the request. Switching kind replaces the content (with a confirm when non-empty)
- tab 尾部「+」新增响应并自动激活；右键 tab 可重命名或删除；删除激活项后回到规则默认响应

  "+" appends a new response and activates it; right-click a tab to rename or delete; deleting the active one falls back to the rule's default response
- 网络监控的「应用」按钮写入实际生效的那条响应，并保留规则的延迟等其它设置

  The network monitor "apply" action writes to the effective response and preserves the rule's other settings

### 多页面 / 多入口同步 / Live Sync
- 通过 MCP 或其它窗口对规则、响应集的修改会实时同步到当前页面；正在编辑、尚未保存的规则不会被覆盖

  Edits made through MCP or another window appear live; rules with unsaved local edits are left alone
- 保存规则只发送改动的字段，不再整条覆盖——修复了页面持有旧快照时保存规则会把 MCP 新加的响应变体冲掉的问题

  Saving a rule now sends only the changed fields instead of overwriting the whole row; this fixes variants added via MCP being wiped when a page saved from a stale snapshot

### MCP 服务器 / MCP Server
- 内置 MCP（Model Context Protocol）服务器，AI 客户端可查询服务、对规则与响应集增删改查，变更对运行中的代理服务即时生效

  Built-in MCP server: AI clients can list services and manage rules & response sets; changes apply to running proxies immediately
- 侧边栏底部新增「MCP」入口：启停服务器、设置端口（默认 27120）、随应用自动启动、一键复制 HTTP / stdio 客户端配置，以及一段可直接发给 Agent 的接入指令

  New "MCP" entry in the sidebar: start/stop, port (default 27120), auto-start with the app, copy HTTP / stdio client config, or copy a ready-to-send prompt that lets an AI agent install it itself
- 服务端 instructions 补全了脚本 API（request 字段、return 形态、限制）、响应约定（Content-Type 固定、不校验 JSON）与 URL 匹配语义（精确相等非前缀、正则不锚定、未启用规则仍参与匹配）

  Server instructions now document the script API (request fields, return shapes, limits), response conventions (fixed Content-Type, no JSON validation) and URL matching (exact, not prefix; regex unanchored; disabled rules still match)
- 工具契约调整：`update_rule` 不再接受 `selected_variant_id`；变体工具的 `mock_response` 改为 `content` 并新增 `kind`；`select_response_variant` 的 `variant_id` 可为 null；新增 `rename_response_variant` / `update_response_variant`

  Tool contract changes: `update_rule` no longer takes `selected_variant_id`; variant tools use `content` + `kind` instead of `mock_response`; `select_response_variant` accepts null; new `rename_response_variant` / `update_response_variant`
- 新增 stdio 桥接程序 `mockproxyrs-mcp`（需自行 `cargo build -p mockproxyrs-mcp`），供只支持子进程方式的客户端使用

  New stdio bridge `mockproxyrs-mcp` (build with `cargo build -p mockproxyrs-mcp`) for clients that only support subprocess servers

### 规则列表 / Rule List
- 规则 URL 超长时改为开头省略，完整展示尾部；展开规则时 URL 输入框也定位到尾部

  Overlong rule URLs now ellipsize at the start, keeping the tail visible; expanding a rule scrolls its URL input to the end
- 收起态规则右侧新增删除图标，无需展开即可删除

  Collapsed rules have a delete icon on the right, so they can be removed without expanding
- 修复新建规则输入 URL 后列表出现重复条目的问题（规则变更回显被误认为另一端新建）

  Fixed a duplicate card appearing right after a new rule's URL was entered (the rule-change echo was mistaken for a rule created elsewhere)
- 修复窗口较宽时收起态规则的 URL 被推向右侧、左侧留出大段空白的问题

  Fixed a wide collapsed rule pushing its URL to the right with a large gap on the left
- 修复短 URL 在收起态仍显示省略号、并与 URL 开头重叠的问题（截断状态按每个展示位置独立判断，布局稳定后再测量）

  Fixed a short URL still showing an ellipsis overlapping its start in the collapsed row (truncation is now judged per location after layout settles)
- 展开态规则点击头部空白处即可收起，不必点中箭头；开关与删除按钮不受影响

  Clicking anywhere on an expanded rule's header collapses it, not only the chevron; switches and delete keep acting on themselves

### 服务 / Services
- 服务列表的闪电图标区分运行状态：运行中实心、未启动空心，并在启动 / 停止后即时更新（其它入口的启停同样同步）

  The sidebar bolt icon now reflects running state (filled when running, outlined when stopped) and updates immediately after start/stop, including changes made elsewhere
- 服务配置的目标地址输入框默认展示尾部，聚焦时也定位到尾部

  The target URL field shows its tail by default and on focus

### 响应编辑器 / Response Editor
- 弹窗内新增「保存」按钮，并支持 Ctrl/⌘+S 保存，无需关闭弹窗即可持久化

  New 保存 button and Ctrl/⌘+S in the dialog to persist without closing it
- 修复 JSON 模式下「格式化」按钮文字丢失的问题

  Fixed the 格式化 button label going blank in JSON mode

### 代理 / Proxy
- 开启 Mock 且转发录制的规则，上游转发失败时改为返回 Mock 响应，不再返回 500 错误；未开启 Mock 的透传不受影响

  Rules with mock + forward-and-record now return the mock response when the upstream forward fails instead of a 500 error; plain passthrough without mock is unchanged

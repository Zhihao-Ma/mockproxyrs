# 更新日志

本文件记录每个版本的变更，同时是应用内「版本更新」弹窗的数据源：发布时 `bump-version.sh` 把 `[Unreleased]` 改为对应版本号，应用启动时按当前版本号抽取该小节展示。格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循[语义化版本](https://semver.org/lang/zh-CN/)。

## [Unreleased]

## [0.5.0-beta.1] - 2026-12-25

### 单实例与开发隔离 / Single Instance & Dev Isolation
- 桌面应用改为单实例运行：重复启动会恢复并置前已有窗口，第二实例不初始化日志、数据库、脚本引擎、端口或窗口；关闭主窗口退出应用并释放代理/MCP 端口

  The desktop app now runs as a single instance: launching it again restores and focuses the existing window, while the second instance skips logging, database, script engine, ports, and window creation; closing the main window exits and releases proxy/MCP ports
- dev 与 release 使用独立数据目录和默认 MCP 端口（dev 27121、release 27120），可同时运行且不会因重复启动造成端口冲突；单实例锁由系统文件锁实现，进程崩溃后自动释放

  Dev and release builds use separate data directories and default MCP ports (dev 27121, release 27120), so they can run side by side without startup port conflicts; the single-instance lock uses an OS file lock that is released automatically if the process crashes

### 规则分组 / Rule Groups
- 规则列表支持分组：标题右侧 `+` 新建分组，右键重命名，分组可展开/收起；规则可拖拽进入或移出分组，拖到列表空白区移入未分组，右键规则提供「移动到分组」子菜单；未分组规则始终排在分组之后

  Rule groups in the rule list: use `+` next to the title to create a group, right-click to rename, expand/collapse groups, drag rules in or out, drop on empty list space to ungroup, or use the right-click "Move to group" submenu; ungrouped rules always appear after groups
- Mock 规则页按分组展示，支持「展示全部 / 仅展示当前分组」筛选；全部展开/收起同时作用于分组区块与规则卡片；网络录制页跳转可自动展开并定位目标规则

  The Mock Rules page now renders rules by group with an "All / Current group only" filter; Expand All / Collapse All applies to both group sections and rule cards; jumps from Network Recording expand and locate the target rule automatically
- 分组支持三态批量启用（全部启用 / 部分启用 / 全部禁用），标题「全部启用」对服务全部规则生效；清空规则保留分组；删除分组支持「删除分组（保留规则）」与「删除分组并删除规则」

  Groups use a tri-state batch switch (all enabled / partial / all disabled), and the header switch applies to all rules in the service; clearing rules keeps groups; deleting a group can either keep its rules (moved to Ungrouped) or delete them together
- MCP 同步支持完整分组与批量操作：`list_rule_groups`、`create_rule_group`、`rename_rule_group`、`delete_rule_group`、`set_rule_group`、`set_rule_group_enabled`、`set_service_rules_enabled`、`list_rule_conflicts`

  MCP now exposes matching group and batch tools: `list_rule_groups`, `create_rule_group`, `rename_rule_group`, `delete_rule_group`, `set_rule_group`, `set_rule_group_enabled`, `set_service_rules_enabled`, and `list_rule_conflicts`

### 规则匹配与冲突校验 / Matching & Conflicts
- 未启用规则不再参与匹配；同一匹配键的重复精确规则、多条同时命中的正则规则，统一按创建时间较新者生效（并列按 id），使匹配结果确定可复现

  Disabled rules no longer participate in matching; duplicate exact rules and overlapping regex matches now deterministically prefer the most recently created rule (tie-broken by id)
- 新增已启用规则冲突校验：提示精确规则重复、正则同模式重复与精确规则遮挡正则；报告包含参与规则明细与实际生效规则，界面提供总览、行内标记、冲突弹窗与一键定位

  Added conflict checks for enabled rules: exact duplicates, duplicate regex patterns, and exact rules shadowing regex rules; the report includes participating rule details and the effective winner, with an overview bar, inline badges, a conflict dialog, and one-click locate
- 修复规则拖拽在 Tauri WebView 下无响应的问题（改用指针事件实现）

  Fixed rule drag-and-drop not responding in Tauri WebView by using pointer events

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

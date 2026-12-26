# Mockproxyrs

一个轻量级的本地反向代理和 Mock 服务工具，帮助开发者快速搭建 API 模拟环境。

## 项目简介

Mockproxyrs 是一个跨平台的本地反向代理与 Mock 工具，前端开发和后端联调（Spring Cloud + Nacos 微服务）都能使用。核心逻辑是平台无关的 Rust 库 `core`，桌面端只做外壳。

### 工作方式

Mockproxyrs 在本机监听端口，把收到的请求按「服务 → 场景 → 规则」处理：命中规则按规则的处理模式（`mock` / `forward` / `record` / `mock_and_record`）返回结构化 Mock 响应、转发真实上游、转发并录制真实响应，或返回 Mock 同时转发并记录真实响应；未命中规则时透传到上游；没有上游时返回 404 结构化错误。使用时**主动把请求指向 Mockproxyrs 的监听地址**（改前端 API base URL、Feign `url` 配置，或把 mockproxy 注册为 Nacos 实例让调用方零改动）。

```mermaid
sequenceDiagram
    participant C as 客户端
    participant P as Mockproxyrs
    participant T as 真实上游（fixed URL / Nacos 发现）

    Note over C: API 地址指向 Mockproxyrs 或注册进 Nacos
    C->>P: 发起请求
    P->>P: 选择服务激活场景 → 按优先级匹配规则

    alt 命中规则 mode=mock
        P-->>C: 结构化 Mock 响应（状态码/头/编码/base64 或 JS 脚本）
    else 命中规则 mode=forward
        P->>T: 转发真实请求
        T-->>P: 真实响应
        P-->>C: 原样返回真实响应
    else 命中规则 mode=record
        P->>T: 转发真实请求
        T-->>P: 真实响应
        P-->>C: 原样返回真实响应
        P->>P: 保存录制事件，可在网络监控一键转规则/变体
    else 命中规则 mode=mock_and_record
        P->>T: 转发真实请求
        T-->>P: 真实响应
        P->>P: 记录真实响应（可转规则/变体）
        P-->>C: 仍返回规则 Mock 响应
    else 未命中规则（且服务有上游）
        P->>T: 透传请求
        T-->>P: 真实响应
        P-->>C: 原样返回真实响应
    else 未命中且无上游
        P-->>C: 404 结构化错误并记录事件
    end
```

### 应用截图

![网络监控](./screenshots/network.png)

![代理规则配置](./screenshots/proxy.png)


### 主要特性

- **本地反向代理** - 将请求转发到目标服务器（不拦截流量、不处理证书）
- **Mock 服务** - 根据规则返回自定义响应，无需真实后端
- **响应集** - 一条规则保存多条命名响应，一键切换当前生效的响应
- **规则匹配** - 支持路径、方法、多维度匹配
- **MCP 接入** - 内置 MCP 服务器，AI 客户端可直接对规则增删改查，变更即时生效
- **事件驱动** - 实时查看请求/响应事件流
- **数据持久化** - 使用 SQLite 存储 Mock 规则和配置

## 项目结构

```
mockproxyrs/
├── core/           # 核心库 (Rust)
│   ├── domain/     # 领域模型 (Mock规则、代理配置)
│   ├── proxy/      # 代理服务器以及mock实现
│   ├── mcp/        # MCP 服务器（协议、工具、HTTP 传输）
│   ├── event/      # 事件系统
│   └── repository/ # 数据存储层
├── desktop/        # 桌面应用 (Tauri 2)
├── mcp-bridge/     # MCP stdio 桥接程序 (mockproxyrs-mcp)
├── server/         # 独立服务器 (计划中)
├── web/            # Web 前端 (Vue 3)
└── package.json    # 根目录开发入口 (npm 脚本转发，无依赖)
```

## 技术栈

### 后端/核心
- **Rust** - 系统编程语言
- **Tokio** - 异步运行时
- **Hyper** - HTTP 服务器/客户端
- **SQLite** - 数据持久化

### 桌面应用
- **Tauri 2** - 跨平台桌面框架
- **Rust** - 原生后端

### Web 前端
- **Vue 3** - 渐进式 JavaScript 框架
- **TypeScript** - 类型安全
- **Element Plus** - UI 组件库
- **Pinia** - 状态管理
- **Vite** - 构建工具

## 快速开始

### 安装后运行环境
- Windows 10+ /macOS 10.15+ / 主流 Linux 发行版
- Windows 需预装或自动安装 WebView2 Runtime
- 无需额外数据库、运行时环境

### 环境要求

- Rust 1.70+
- Node.js 18+
- npm 或 pnpm

### 安装依赖

```bash
# 安装 Web 前端依赖
cd web && npm install

# 安装桌面应用依赖
cd desktop && npm install
```

> 根目录的 `package.json` 只是开发入口（把 `npm run dev` / `npm run build` 转发到 `desktop/`），本身没有依赖，**不需要**在根目录执行 `npm install`。

### 开发模式

在根目录执行：

```bash
# 启动桌面应用 (开发模式)
npm run dev
```

这将同时启动：
- Vite 开发服务器 (http://localhost:1420)
- Tauri 桌面窗口

### 构建

```bash
# 构建桌面应用
npm run build
```

构建产物位于 `desktop/src-tauri/target/release/bundle/` 目录。

以上命令等价于 `cd desktop && npm run tauri dev` / `cd desktop && npm run tauri build`（旧用法仍然有效）。前端由 Tauri 的 `beforeDevCommand` / `beforeBuildCommand` 自动启动和构建，无需单独执行。

## 核心模块说明

### core - 核心库

平台无关的核心功能实现，采用领域驱动设计：

**domain - 领域模型**
- `MockService` / `MockServiceDetail` - 服务配置：`key`、`listenAddr`、`upstream`（none / fixed URL / Nacos）、`profileId`、`nacosRegister`、脱敏配置、运行状态与 `boundAddr`
- `MockRule` - 规则：场景、优先级、方法（ALL/GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS）、`mode`（mock/forward/record/mock_and_record）、条件、延迟、故障注入、结构化 `response` 与响应变体
- `MockResponseSpec` - 统一响应模型：`status`、`headers`、`contentType`、`charset`（utf-8/gbk/gb18030）、`bodyEncoding`（text/base64）、`body`
- `Scenario` - 场景（每服务一个 `default`，同时只有一个激活场景）
- `RequestEvent` - 请求事件（含安全投影/脱敏/截断标记）
- `BankProfile` / `KeyRefMeta` - 银行类第三方 Profile 与密钥引用（密钥只存本地 secret store，不可读回）

**control - 控制层**
- `ControlService` - 桌面 IPC 与 MCP 共用的唯一控制门面：服务生命周期、规则/响应集/场景、事件查询、导入导出、Profile/KeyRef、Nacos、设置、MCP 状态；不依赖 Tauri，可在测试中直接使用

**proxy - 代理运行时**
- `ProxyServer` - 监听请求，按快照匹配规则，执行脚本/故障/转发/录制，并采集事件
- `RuleMatcher` / `RuleSnapshot` - 6 档确定性匹配（精确 path/method → 精确 path/ALL → 精确完整 URL → 正则），再按 `priority` 与创建顺序决胜
- `UpstreamClient` - 上游客户端（rustls 纯 Rust TLS），支持超时与证书校验开关，返回 502/504 等结构化错误

**mock - 脚本引擎**
- `ScriptEngine` - QuickJS 引擎，按请求隔离执行并带超时/并发控制
- `crypto` host API - SHA-256/SHA-1、HMAC-SHA256、Base64/Hex、AES-CBC/PKCS7、RSA PKCS#1 签名验签与加解密、UTF-8/GBK/GB18030 编解码；密钥仅通过 KeyRef 引用

**event - 事件系统**
- `EventService` - 异步有界队列 + 持久化 + 查询/计数/清空/导出 + 脱敏与安全投影 + 保留策略
- `ChangeEvent` - 规则/场景/服务/设置/Nacos/MCP 状态变更广播（Tauri Channel 与未来 SSE 共用）

**repository - 数据存储**
- `MockRepository` - 数据仓库 trait，定义服务/规则/场景/变体/事件/Profile/KeyRef/Nacos 连接/设置等 CRUD
- `SqliteRepository` - SQLite 实现，迁移 009–013 覆盖 M1 新模型、旧数据迁移、规则分组与 mock_and_record 模式

### desktop - 桌面应用

基于 Tauri 2 的跨平台桌面应用：

- 支持 macOS、Windows、Linux
- 原生系统集成

### web - Web 前端

Vue 3 单页应用：

- 响应式界面设计
- Mock 规则可视化管理
- 实时请求监控，支持一键新增、更新规则

## 功能配置说明

### 代理配置

一个 MockService 对应一个监听端口（一个 Nacos serviceName 对应一个 MockService）：

- **编辑服务弹窗**：基础区只保留服务名称、监听地址、目标地址（留空=仅 Mock，填写=固定上游，带目标地址历史）；服务 Key、Nacos 服务发现、Profile 与网络、Nacos 注册、服务级脱敏收进「高级设置」（默认收起，已有高级配置时自动展开并显示摘要）
- **服务标识 key**：稳定标识，YAML 导入导出/Nacos 注册用它做引用
- **监听地址 listenAddr**：如 `127.0.0.1:18081`（`port=0` 时由系统分配并在 `boundAddr` 显示）
- **上游 upstream**：`none`（纯 Mock）/ `fixed(url)`（固定目标）/ `nacos(connectionId, serviceName, namespace, group)`（从 Nacos 发现健康实例，自动排除 metadata `mockproxy=true` 的实例与自身）
- **Profile**：关联银行类第三方 Profile（默认字符集、密钥引用、可选回调）
- **Nacos 注册**：默认关闭；启用时把本服务以临时实例注册进个人/测试 namespace/group（metadata `mockproxy=true`）。生产环境（environment=prod）硬阻断，使用共享默认 namespace/group 需显式 `allowSharedTarget` 确认
- **脱敏**：服务级脱敏只追加规则，不削弱内置敏感头

### Mock 规则
- **接口名称**：可选，仅作展示，不参与匹配
- **规则分组**：规则列表标题右侧 `+` 新建分组；支持拖拽规则进/出分组、右键重命名或移动到分组；删除分组可选「保留规则（移至未分组）」或「同时删除组内规则」；Mock 规则页按分组展示，支持「展示全部 / 仅展示当前分组」筛选、分组三态批量启用、未分组区固定排在最后；清空规则保留分组
- **冲突校验**：同一场景、条件指纹相同的已启用规则存在精确重复、正则同模式重复时提示错误（非阻断，可有意保留；跨场景/条件不同不误报），精确规则按全序确实先于正则命中时作为低优先级提示；报告带参与规则明细、所属场景与实际生效规则，界面提供总览条、行内标记与一键定位。匹配/冲突的优先顺序统一为：`priority` 降序 → 6 档匹配顺序 → `createdAt` 降序（较新者优先）→ `id` 降序
- **启用**：禁用规则不参与匹配（不会遮住后续规则）
- **处理模式 mode**：`mock`（返回 Mock 响应）/ `forward`（转发上游原样返回）/ `record`（转发上游原样返回并录制可供转规则的响应）/ `mock_and_record`（返回规则 Mock 响应，同时同步转发真实上游并记录真实响应；无上游或上游失败时客户端仍收到 Mock，事件记录 NO_ROUTE/上游错误）。旧字段 `forward_and_record` 已移除（显式传入返回 `LEGACY_FIELD_REMOVED`），旧行为改用 `mock_and_record`；旧数据迁移仍带 `requiresModeChoice` 标记，需选择模式后才能启用
- **方法**：ALL / GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS
- **URL 匹配**：精确 path 或正则（开启正则后对 path 做部分匹配）
- **优先级 priority**：数字越大越优先
- **条件**：按 Header / Query 附加条件（P1 折叠区）
- **延迟与故障**：`delayMs`；故障类型 `status_error` / `timeout` / `connection_reset` 等
- **场景**：规则归属某一场景；切换服务激活场景立即生效，无需重启
- **结构化响应**：状态码（100–599）、响应头（保留重复头）、Content-Type、charset（UTF-8/GBK/GB18030）、bodyEncoding（text/base64）、body；默认响应与响应变体共用同一模型

#### 响应集与响应类型

一条规则可以保存多条命名响应（响应变体），在 Mock 响应编辑器上方以 tab 展示：
- 点击 tab 切换当前生效的响应，同一时间只有一条生效；再点一次已激活的 tab 则取消激活，回到规则本身的默认响应
- tab 条尾部的 `+` 新增一条响应（以当前内容为起点）并自动激活
- 右键 tab 可重命名或删除；删除激活项后回到规则本身的默认响应
- 没有任何响应变体时，使用规则本身的默认响应

每条响应（默认响应或变体）都有自己的类型，在编辑器右上角切换：
- **JSON**：静态响应体，原样返回
- **JS 脚本**：函数体，通过 `return { status, headers, body }` 按请求动态生成响应；编辑器提供语法校验与格式化，tab 上以 `JS` 标记脚本变体

每条响应只有一个内容槽：切换类型会清空当前内容（内容非空时先弹确认）。因此「成功 JSON / 失败 JSON / 按参数动态生成」可以作为同一条规则的三个变体并存，用 tab 切换。

变体独立于规则自身字段保存：编辑 URL、开关等不会动到响应集，通过 MCP 或其它页面改的变体也会实时同步到当前页面（正在编辑、尚未保存的规则除外）。

Mock 规则的 URL 匹配语义（确定性 6 档，命中即停）：
1. 精确 path + 精确方法
2. 精确 path + ALL
3. 精确完整 URL（含 query）+ 精确方法
4. 精确完整 URL + ALL
5. 正则（对 path 部分匹配）+ 精确方法
6. 正则 + ALL

同档内按 `priority` 降序，再按 `createdAt` 降序（较新者优先）/`id` 降序确定性决胜，结果恒定可复现；禁用规则不参与匹配；重复匹配条件允许保存，由 `list_rule_conflicts` / 规则页冲突提示非阻断展示。正则对 path 做部分匹配（`/api/users` 会命中 `/api/users/123`，要全路径请写 `^...$`）。

### 网络监控
每次经过代理的请求都会生成事件并持久化（默认保留 7 天且最多 10000 条），可按服务/规则/模式/状态码/时间/未命中原因过滤与分页。事件默认脱敏（Authorization/Cookie/Set-Cookie 等敏感头与可配置 JSON 字段/正则），原始模式默认关闭且需显式确认；MCP 返回始终是安全投影。

1. 录制模式下的事件可一键「从事件创建规则」或「应用到响应集」，保留状态码/头/body 字节、charset、encoding 与故障/延迟等字段
2. 命中规则的事件可直接跳转到规则页；未命中事件显示 `unmatchedReason`

### MCP（AI 接入）

桌面应用内置 MCP（Model Context Protocol）服务器，AI 客户端接入后可直接查询服务、对规则和响应集增删改查；
变更与界面上操作完全等价，对运行中的代理服务即时生效。

在侧边栏底部点击「MCP」打开配置面板：设置端口、启动/停止服务器、设置是否随应用自动启动，并复制客户端配置：

- **HTTP（推荐）**：适用于支持 Streamable HTTP 传输的客户端（如 Claude Code、Cursor），直连 `http://127.0.0.1:<端口>/mcp`（release 默认 27120，dev 构建默认 27121，数据目录与端口均隔离，可同时运行）
- **stdio（桥接）**：适用于只支持子进程方式拉起服务器的客户端。先构建桥接程序 `cargo build -p mockproxyrs-mcp`，
  客户端配置中的 `command` 指向产物路径 `target/debug/mockproxyrs-mcp`，它会将 stdio 的 JSON-RPC 转发到桌面应用的 HTTP 端点（debug 构建默认 27121）

M1 起 MCP 服务器**默认随应用启动**（DB 持久化偏好，默认端口见上，只监听 127.0.0.1），无需手工开启；端口被占用时状态中显示 `lastError`。桌面应用为单实例运行：重复启动只会唤起已有主窗口（不新建进程/窗口、不重复初始化日志/DB/端口），关闭主窗口即退出应用并释放代理与 MCP 端口（含 macOS）。

可用工具（按域分组，详见 `tools/list` 与 `initialize.instructions`）：
- 服务：`list_services`、`get_service`、`create_service`、`update_service`、`delete_service`、`start_service`、`stop_service`、`restart_service`
- 规则/响应集：`list_rules`、`get_rule`、`create_rule`、`update_rule`、`set_rule_enabled`、`set_rule_mode`、`set_rule_fault`、`delete_rule`、`list_response_variants`、`add_response_variant`、`update_response_variant`、`rename_response_variant`、`select_response_variant`、`delete_response_variant`（规则 DTO 含 `groupId`/`createdAt`；`create_rule` 可传 `group_id`；`update_rule` 不改分组归属）
- 规则分组与批量：`list_rule_groups`、`create_rule_group`、`rename_rule_group`、`delete_rule_group`（`delete_rules` 默认 false）、`set_rule_group`、`set_rule_group_enabled`、`set_service_rules_enabled`、`list_rule_conflicts`
- 场景：`list_scenarios`、`create_scenario`、`rename_scenario`、`delete_scenario`、`activate_scenario`、`clone_scenario`
- 事件：`query_events`、`count_events`、`get_event`、`clear_events`、`export_events`、`convert_event_to_rule`
- 导入导出：`export_config`、`import_config`（YAML/JSON）
- Nacos：`list_nacos_connections`、`upsert_nacos_connection`、`delete_nacos_connection`、`test_nacos_connection`、`get_nacos_status`、`retry_nacos_registration`
- Profile/密钥：`list_profiles`、`upsert_profile`、`delete_profile`、`list_key_refs`、`upsert_key_ref`、`delete_key_ref`、`test_key_ref`、`trigger_callback`
- 设置/运行时：`get_settings`、`update_settings`、`get_runtime_status`

## 接入文档

- [第三方接口通过配置覆盖 Base URL（Feign / RestTemplate / WebClient / SDK / Vite）](./docs/guides/third-party-base-url.md)
- [Nacos 2.3.0 本地接入与 Spring Boot 2.7 demo（含 NAS 隔离环境、鉴权、advertise_ip、故障隔离）](./docs/guides/nacos-local.md)
- [银行类 Profile 合成模板与测试向量（AC-15：RSA/SHA-256、XML+GBK+HMAC）](./docs/design/templates/README.md)
- [M1 验证报告与验收证据](./docs/verification/m1-verification-report.md)

## 开发指南

### 代码规范

- Rust 代码遵循 `cargo fmt` 格式化标准
- TypeScript/Vue 代码使用项目配置的 ESLint 规则

### 版本与发布

版本号写在五个文件里（`core/Cargo.toml`、`desktop/src-tauri/Cargo.toml`、`desktop/src-tauri/tauri.conf.json`、`web/package.json`、`desktop/package.json`），用 `bump-version.sh` 统一修改：

```bash
./bump-version.sh 0.4.0-beta.8   # 指定版本号（测试版也在版本文件里带 -beta.N 后缀）
./bump-version.sh patch           # 或 major / minor：在 X.Y.Z 上递增，得到正式版号
```

脚本会同时做三件事：

- 把 `CHANGELOG.md` 的 `[Unreleased]` 小节改名为该版本（应用内「版本更新」弹窗按版本号从这里抽取更新说明，每个版本发布前先把变更写进 `[Unreleased]`）
- 测试版在 `tauri.conf.json` 的 `bundle.windows.wix.version` 写入 `X.Y.Z.N`：Tauri 打 Windows MSI 时只接受纯数字版本号，`0.4.0-beta.8` 这样的预发布号会直接报错；正式版会移除该字段
- 更新 `Cargo.lock` 中 workspace 自有 crate 的版本

发布步骤：运行脚本 → 提交 → 在要发布的提交上打 `v<版本号>` tag 并推送。tag 带 `-` 后缀时 release workflow 会发布为 Pre-release。

## 许可证

[Apache License 2.0](LICENSE)

## 贡献

欢迎提交 Issue 和 Pull Request！

## 作者

mazao

# Mockproxyrs

一个轻量级的本地反向代理和 Mock 服务工具，帮助开发者快速搭建 API 模拟环境。

## 项目简介

Mockproxyrs 是一个跨平台的代理与 Mock 工具，采用模块化架构设计，目前仅支持桌面应用。核心功能使用 Rust 编写，确保高性能和内存安全。

### 工作方式

Mockproxyrs 在本机监听一个端口，把收到的请求按规则处理：命中 Mock 规则的返回预设响应，其余转发到目标地址并把响应原样返回。使用时需要**主动把请求指向 Mockproxyrs 的监听地址**（例如把前端项目的 API base URL 改成 `http://127.0.0.1:8080`）。

```mermaid
sequenceDiagram
    participant C as 客户端
    participant P as Mockproxyrs
    participant T as 目标服务器

    Note over C: API 地址指向 Mockproxyrs 的监听地址
    C->>P: 发起请求

    alt 命中 Mock 规则（按 URL + 方法匹配）
        P-->>C: 返回预设响应（JSON 或 JS 脚本生成）
    else 命中规则，且开启「转发并记录」
        P->>T: 转发真实请求
        T-->>P: 真实响应（记录到网络监控）
        P-->>C: 仍返回预设响应
    else 未命中规则
        P->>T: 透传请求
        T-->>P: 真实响应
        P-->>C: 原样返回真实响应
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
- `MockService` - Mock 服务配置，定义监听地址和目标地址
- `MockServiceDetail` - 服务详情，包含运行状态
- `MockRule` - Mock 规则，支持 URL 模式、正则匹配、启用/禁用、转发记录等
- `ServiceStatus` - 服务运行状态
- `ResponseEvent` - 响应事件，用于推送到前端展示

**proxy - 代理服务器**
- `ProxyServer` - 本地反向代理服务器，处理请求转发和 Mock 响应
- `RuleMatcher` - 规则匹配器，根据 URL 匹配 Mock 规则
- `RuleStore` - 规则与服务的统一存取入口：写仓库并同步到运行中的服务，IPC 命令与 MCP 共用
- `UpstreamClient` - 上游客户端，负责转发请求到目标服务器，支持http、https

**mcp - MCP 服务器**
- `McpTools` - 工具定义与执行（服务/规则/响应集的查询与增删改）
- `McpHttpServer` - Streamable HTTP 传输，随桌面应用运行在本机回环地址
- `handle_message` - JSON-RPC 消息分发，传输无关

**event - 事件系统**
- `EventEmitter` - 事件发射器 trait，由不同平台实现
- `NoopEmitter` - 空实现，用于测试或不需要事件推送的场景

**repository - 数据存储**
- `MockRepository` - 数据仓库 trait，定义服务与规则的 CRUD 接口
- `SqliteRepository` - SQLite 实现，支持数据持久化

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

代理服务支持以下配置项：

服务名称：用于区分
监听地址：代理服务的监听地址
目标地址：代理服务器监听后转发的目标地址


### Mock 规则
接口名称：可选，仅用于规则列表与规则卡的展示，不参与匹配；留空则显示 URL。右键规则列表项或收起态规则卡可重命名，展开态规则卡内也有「接口名称」输入框
规则分组：规则列表标题右侧 `+` 新建分组，支持拖拽规则进/出分组、右键重命名或移动分组、删除分组时可选择保留规则或同时删除组内规则；Mock 规则页按分组展示，支持「展示全部 / 仅展示当前分组」筛选、分组三态批量启用与已启用规则冲突提示定位
启用：是否启用规则，启用状态将返回mock响应，未启用直接请求目标地址并返回
转发并记录：启用状态下，开关打开将请求目标地址并记录真实响应然后返回mock响应
方法：请求方法get、post等
url匹配模式：路径，可含参数如：/api/data；开启正则模式则填写正则表达式
mock响应：启用状态将返回mock响应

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

Mock 规则的 URL 匹配语义（按优先级，命中即停）：
1. 非正则：请求 **path**（`?` 之前）与 urlPattern **完全相等**（不是前缀匹配，`/api/users` 不会命中 `/api/users/123`）；同一 urlPattern 下精确方法优先于 ALL
2. 非正则：含 query 的**完整 URL** 与 urlPattern 完全相等（如 `/api/users?id=1`）；精确方法优先于 ALL
3. 正则：对 path 做**部分匹配**（不锚定首尾，`/api/users` 会命中 `/api/users/123` 和 `/api/users-admin`，要全路径匹配请写 `^...$`）

确定性优先级：同一 urlPattern + method 的重复精确规则、多条同时命中的正则规则，统一按创建时间较新者生效（`createdAt` 大者胜，并列时 `id` 大者胜）；修改规则字段不改变 `createdAt`。`enabled=false` 的规则**不参与匹配**（既不命中也不遮挡其它规则）。

### 网络监控
录制功能将记录经过代理服务的真实响应以及mock响应。
1. 若有真实响应，应用按钮可以新增规则、更新规则，将规则mock响应设置为本次真实响应
2. 若有匹配中规则可以直接跳转到规则页

### MCP（AI 接入）

桌面应用内置 MCP（Model Context Protocol）服务器，AI 客户端接入后可直接查询服务、对规则和响应集增删改查；
变更与界面上操作完全等价，对运行中的代理服务即时生效。

在侧边栏底部点击「MCP」打开配置面板：设置端口、启动/停止服务器、设置是否随应用自动启动，并复制客户端配置：

- **HTTP（推荐）**：适用于支持 Streamable HTTP 传输的客户端（如 Claude Code、Cursor），直连 `http://127.0.0.1:<端口>/mcp`（release 默认 27120，dev 构建默认 27121，二者隔离以防同时运行时端口冲突）
- **stdio（桥接）**：适用于只支持子进程方式拉起服务器的客户端。先构建桥接程序 `cargo build -p mockproxyrs-mcp`，
  客户端配置中的 `command` 指向产物路径 `target/debug/mockproxyrs-mcp`，它会将 stdio 的 JSON-RPC 转发到桌面应用的 HTTP 端点（debug 构建同步默认 27121）

两种方式都要求桌面应用处于运行状态且已启动 MCP 服务器；服务器仅监听本机回环地址。桌面应用为单实例运行（重复启动会激活已有窗口），关闭主窗口即退出并释放 MCP/代理端口。

可用工具：`list_services`、`list_rules`、`get_rule`、`create_rule`、`update_rule`、`set_rule_enabled`、`delete_rule`、
`list_response_variants`、`add_response_variant`、`select_response_variant`、`delete_response_variant`，
以及规则分组与批量操作：`list_rule_groups`、`create_rule_group`、`rename_rule_group`、`delete_rule_group`、`set_rule_group`、`set_rule_group_enabled`、`set_service_rules_enabled`、`list_rule_conflicts`。
规则支持 `groupId` 归属与 `createdAt`；界面与 MCP 的能力保持一致（含删除分组时可选保留/连带删除规则）。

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

# M1 前端（web/）验证记录

- 日期：2026-12-22
- 范围：`web/` 前端对齐 M1 模型（设计 05 §6）。

## 已执行

| 检查 | 命令 | 结果 |
| --- | --- | --- |
| 类型检查 + 生产构建 | `cd web && npm run build`（`vue-tsc --noEmit && vite build`） | PASS（仅有 chunk 体积提示） |
| Tauri API 边界 | `bash scripts/check-boundaries.sh` | PASS（`@tauri-apps` 仅 `web/src/api/tauri.ts`） |
| API 命令覆盖审查 | 逐条对照 `desktop/src-tauri/src/commands/*.rs` 与 `web/src/api/index.ts` | 全部命令与参数名一致（camelCase） |

实现范围：类型模型（`types/index.ts`）、API 分层（`api/tauri.ts` / `api/errors.ts` / `api/index.ts`）、
MCP 偏好迁移（DB 持久化，不再用 localStorage）、启动状态错误页（`App.vue`）、
规则/响应集结构化编辑器（`ResponseEditor.vue`）、场景管理（`ScenariosDialog.vue`）、
服务配置编辑（`ServiceEditDialog.vue`，2026-12-25 改为「基础 + 高级设置」两档：基础区常显服务名称/监听地址/目标地址（含目标历史，对齐旧版）；服务 Key、Nacos 服务发现、Profile 与网络、Nacos 注册、服务级脱敏默认收起，footer 左侧「高级设置」展开；已有高级配置自动展开，折叠态显示摘要 chip，保存校验命中隐藏字段时自动展开定位）、网络监控事件流（`queryEvents`+`createChannel` 筛选/分页/清空/转规则）、
设置页（限制/脱敏/MCP/Nacos/Profile/KeyRef/导入导出）、MCP 弹窗新状态字段。

## 未执行（需人工在桌面端走一遍）

本机未启动 Tauri 窗口，以下交互流程仅通过构建与代码审查，未做点击验证：

1. 启动成功进入主界面 / 人为损坏 `data.db` 后出现启动错误页（错误码、dataDir/dataPath、恢复建议、不自动删库）。
2. 创建/编辑服务（基础区服务名称/监听地址/目标地址 + 目标历史；高级设置展开/收起、已有高级配置自动展开、摘要 chip、隐藏字段校验定位；key、upstream fixed/nacos、profile、Nacos 注册、共享目标强警示）、启动/停止/重启、Nacos 注册状态展示。
3. 规则：方法扩展、mode 切换、requiresModeChoice 横幅、结构化响应编辑器（状态/头/GBK/base64）、故障与延迟、响应集切换/新增/重命名/删除。
4. 场景：创建/重命名/删除影响预览/激活/复制，切换后规则页与监控页即时反映。
5. 网络监控：历史+实时事件、筛选/加载更多/清空、详情抽屉（有序头/编码/charset/截断/脱敏）、从事件创建规则。
6. 设置页：脱敏 raw 模式二次确认、MCP 端口/自动启动、Nacos 连接 CRUD+测试、Profile/KeyRef 上传+测试、导出下载/导入 dry-run/应用。
7. 旧 localStorage MCP 偏好首次迁移后删除旧 key。

> 这些流程的**控制层行为**已由 `core/tests/m1_*.rs` 与 `m1_mcp.rs` 自动化覆盖；未验证的是 Vue 交互与 Tauri IPC 绑定层。

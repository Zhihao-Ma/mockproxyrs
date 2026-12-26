<script setup lang="ts">
import { onMounted, ref } from "vue";
import Sidebar from "@/components/Sidebar.vue";
import Content from "@/components/Content.vue";
import UpgradeDialog from "@/components/UpgradeDialog.vue";
import { getStartupStatus, importLegacyMcpPrefs, normalizeControlError } from "@/api";
import { useMcpStore } from "@/stores";
import { PREFS_KEY } from "@/stores/mcp";
import type { StartupStatus } from "@/types";

const mcpStore = useMcpStore();
const booting = ref(true);
const startup = ref<StartupStatus | null>(null);

/** 旧 localStorage 偏好迁移（仅执行一次；后端幂等，成功后删除旧 key） */
async function migrateLegacyMcpPrefs() {
  const raw = localStorage.getItem(PREFS_KEY);
  let port: number | null = null;
  let autoStart: boolean | null = null;
  if (raw !== null) {
    try {
      const parsed = JSON.parse(raw) as { port?: unknown; autoStart?: unknown };
      if (typeof parsed.port === "number" && Number.isFinite(parsed.port)) port = parsed.port;
      if (typeof parsed.autoStart === "boolean") autoStart = parsed.autoStart;
    } catch {
      // 损坏的旧偏好：按无配置处理，仍标记已迁移
    }
  }
  try {
    await importLegacyMcpPrefs(port, autoStart);
    if (raw !== null) localStorage.removeItem(PREFS_KEY);
  } catch {
    // 迁移失败：保留旧 key，下次启动重试（错误已由 API 层提示）
  }
}

async function boot() {
  booting.value = true;
  try {
    const status = await getStartupStatus();
    startup.value = status;
    if (!status.ok) return;
    await migrateLegacyMcpPrefs();
    await mcpStore.init().catch(() => {});
  } catch (error) {
    const err = normalizeControlError(error);
    startup.value = {
      ok: false,
      dataDir: "",
      error: { code: err.code, message: err.message, dataDir: "", dbPath: "" },
    };
  } finally {
    booting.value = false;
  }
}

onMounted(boot);
</script>

<template>
  <div v-if="booting" class="boot-screen">
    <div class="boot-screen__title">Mockproxyrs</div>
    <div class="boot-screen__hint">正在初始化...</div>
  </div>

  <div v-else-if="startup && !startup.ok" class="startup-error">
    <div class="startup-error__card">
      <h1 class="startup-error__title">应用启动失败</h1>
      <p class="startup-error__subtitle">
        数据目录或数据库初始化失败，无法加载正常页面。应用不会自动删除数据库文件。
      </p>

      <dl class="startup-error__meta">
        <dt>错误码</dt>
        <dd><code>{{ startup.error?.code || "UNKNOWN" }}</code></dd>
        <dt>错误信息</dt>
        <dd>{{ startup.error?.message || "未知错误" }}</dd>
        <dt>数据目录</dt>
        <dd><code>{{ startup.error?.dataDir || startup.dataDir || "-" }}</code></dd>
        <dt>数据库路径</dt>
        <dd><code>{{ startup.error?.dbPath || "-" }}</code></dd>
      </dl>

      <div class="startup-error__hints">
        <div class="startup-error__hints-title">恢复建议</div>
        <ul>
          <li>从备份恢复数据目录中的数据库文件，或恢复损坏前的 <code>data.db</code>。</li>
          <li>检查数据目录与数据库文件的读写权限（目录建议 700，文件建议 600）。</li>
          <li>使用命令行参数 <code>--data-dir &lt;path&gt;</code> 或环境变量 <code>MOCKPROXYRS_DATA_DIR</code> 切换到其它数据目录启动。</li>
          <li>如提示迁移失败，请确认安装包版本与数据目录匹配，并保留原始数据库以便排查。</li>
        </ul>
      </div>

      <div class="startup-error__actions">
        <el-button type="primary" @click="boot">重试</el-button>
      </div>
    </div>
  </div>

  <div v-else class="app-container">
    <Sidebar />
    <Content />
    <UpgradeDialog />
  </div>
</template>

<style>
* {
  margin: 0;
  padding: 0;
  box-sizing: border-box;
}

body,
html,
#app {
  height: 100%;
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", "SF Pro Text", "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif;
  -webkit-font-smoothing: antialiased;
  -moz-osx-font-smoothing: grayscale;
  background: #f5f5f7;
}

.app-container {
  display: flex;
  height: 100vh;
  background: #f5f5f7;
}

.boot-screen {
  height: 100vh;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  background: #f5f5f7;
}

.boot-screen__title {
  font-size: 24px;
  font-weight: 700;
  color: #1d1d1f;
  letter-spacing: -0.5px;
}

.boot-screen__hint {
  font-size: 14px;
  color: #86868b;
}

.startup-error {
  height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  background: #f5f5f7;
  overflow: auto;
}

.startup-error__card {
  width: 680px;
  max-width: 100%;
  background: #fff;
  border-radius: 16px;
  padding: 32px;
  box-shadow: 0 8px 32px rgba(0, 0, 0, 0.08);
}

.startup-error__title {
  font-size: 24px;
  font-weight: 700;
  color: #1d1d1f;
  margin-bottom: 8px;
}

.startup-error__subtitle {
  font-size: 14px;
  color: #86868b;
  line-height: 1.6;
  margin-bottom: 20px;
}

.startup-error__meta {
  display: grid;
  grid-template-columns: 96px 1fr;
  gap: 10px 16px;
  padding: 16px;
  border-radius: 12px;
  background: #f5f5f7;
  font-size: 13px;
  margin-bottom: 20px;
}

.startup-error__meta dt {
  color: #86868b;
  font-weight: 500;
}

.startup-error__meta dd {
  color: #1d1d1f;
  word-break: break-all;
}

.startup-error__meta code,
.startup-error__hints code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 12px;
  background: rgba(0, 0, 0, 0.06);
  padding: 2px 6px;
  border-radius: 4px;
  word-break: break-all;
}

.startup-error__hints {
  font-size: 13px;
  color: #1d1d1f;
  line-height: 1.8;
  margin-bottom: 24px;
}

.startup-error__hints-title {
  font-weight: 600;
  margin-bottom: 6px;
}

.startup-error__hints ul {
  padding-left: 20px;
}

.startup-error__actions {
  display: flex;
  justify-content: flex-end;
}

/* Apple-style scrollbar */
::-webkit-scrollbar {
  width: 8px;
  height: 8px;
}

::-webkit-scrollbar-track {
  background: transparent;
}

::-webkit-scrollbar-thumb {
  background: rgba(0, 0, 0, 0.2);
  border-radius: 4px;
}

::-webkit-scrollbar-thumb:hover {
  background: rgba(0, 0, 0, 0.3);
}

/* Element Plus overrides for Apple style */
.el-button {
  border-radius: 8px !important;
  font-weight: 500 !important;
  transition: all 0.2s ease !important;
}

.el-button--primary {
  background: #0071e3 !important;
  border-color: #0071e3 !important;
}

.el-button--primary:hover {
  background: #0077ed !important;
  border-color: #0077ed !important;
}

.el-button--danger {
  background: #ff3b30 !important;
  border-color: #ff3b30 !important;
}

.el-card {
  border: none !important;
  border-radius: 12px !important;
  box-shadow: 0 2px 8px rgba(0, 0, 0, 0.08) !important;
}

.el-input__wrapper {
  border-radius: 8px !important;
  box-shadow: 0 0 0 1px #d2d2d7 inset !important;
}

.el-input__wrapper:hover {
  box-shadow: 0 0 0 1px #86868b inset !important;
}

.el-input__wrapper.is-focus {
  box-shadow: 0 0 0 2px #0071e3 inset !important;
}

.el-switch.is-checked .el-switch__core {
  background-color: #34c759 !important;
  border-color: #34c759 !important;
}

.el-table {
  border-radius: 12px !important;
}

.el-table th.el-table__cell {
  background: #f5f5f7 !important;
  font-weight: 600 !important;
  color: #1d1d1f !important;
}

.el-table--striped .el-table__body tr.el-table__row--striped td.el-table__cell {
  background: #fafafa !important;
}

.el-menu {
  border-right: none !important;
  background: transparent !important;
}

.el-menu-item {
  border-radius: 8px !important;
  margin: 4px 8px !important;
  transition: all 0.2s ease !important;
}

.el-menu-item:hover {
  background: rgba(0, 0, 0, 0.04) !important;
}

.el-menu-item.is-active {
  background: #0071e3 !important;
  color: #fff !important;
}

.el-dialog {
  border-radius: 16px !important;
  overflow: hidden;
}

.el-dialog__header {
  padding: 20px 24px 16px !important;
  border-bottom: 1px solid #e8e8ed;
}

.el-dialog__title {
  font-size: 18px !important;
  font-weight: 600 !important;
  color: #1d1d1f !important;
}

.el-drawer {
  border-radius: 16px 0 0 16px !important;
}

.el-drawer__header {
  padding: 20px 24px !important;
  border-bottom: 1px solid #e8e8ed;
  margin-bottom: 0 !important;
}

.el-drawer__title {
  font-size: 18px !important;
  font-weight: 600 !important;
  color: #1d1d1f !important;
}

/* 高级 Mock 使用说明弹窗：固定尺寸，滚动条在内容区内部，定位对齐编辑器弹窗 */
.script-help-dialog {
  width: 640px !important;
  max-width: calc(100vw - 32px) !important;
  display: flex !important;
  flex-direction: column !important;
  max-height: 90vh !important;
  margin: 5vh auto 0 !important;
  top: 0 !important;
  transform: none !important;
  padding-bottom: 0 !important;
}

.script-help-dialog .el-message-box__header {
  flex-shrink: 0;
}

.script-help-dialog .el-message-box__content {
  flex: 1 1 auto;
  min-height: 0;
  overflow: hidden;
}

.script-help-dialog .el-message-box__message {
  max-height: calc(90vh - 160px);
  overflow-y: auto;
  padding-right: 8px;
}

.script-help-dialog .el-message-box__action {
  flex-shrink: 0;
}
</style>

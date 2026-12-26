<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import { getRuntimeStatus, getSettings, updateSettings } from "@/api";
import type {
  BodyRedactionRule,
  LimitsSettings,
  RedactionSettings,
  ScenarioOverrideSettings,
  RuntimeStatusView,
} from "@/types";
import { useMcpStore } from "@/stores";
import { defaultPort } from "@/stores/mcp";
import { formatBytes } from "@/utils/format";
import NacosConnectionsSection from "@/components/settings/NacosConnectionsSection.vue";
import ProfileKeysSection from "@/components/settings/ProfileKeysSection.vue";
import TransferSection from "@/components/settings/TransferSection.vue";

const DEFAULT_SENSITIVE_HEADERS = [
  "authorization",
  "proxy-authorization",
  "cookie",
  "set-cookie",
  "x-api-key",
  "x-auth-token",
  "x-access-token",
];

const mcpStore = useMcpStore();

const loading = ref(false);
const savingLimits = ref(false);
const savingRedaction = ref(false);
const runtime = ref<RuntimeStatusView | null>(null);

const limitsForm = reactive<LimitsSettings>({
  maxRequestBytes: 10 * 1024 * 1024,
  maxResponseBytes: 50 * 1024 * 1024,
  eventMaxBodyBytes: 1024 * 1024,
  eventMaxRedactionBytes: 8 * 1024 * 1024,
  eventRetentionDays: 7,
  eventMaxCount: 10000,
  scriptTimeoutMs: 1000,
  scriptMaxConcurrency: 4,
  scriptQueueTimeoutMs: 1500,
  upstreamConnectTimeoutMs: 5000,
  upstreamReadTimeoutMs: 30000,
  redactionRawMode: false,
  redactionRawModeAcknowledged: false,
});

// ==================== 脱敏配置 ====================

const extraHeadersText = ref("");
const redactionRules = ref<BodyRedactionRule[]>([]);
const redactionRawMode = ref(false);
const redactionRawAck = ref(false);
const scenarioOverride = ref<ScenarioOverrideSettings>({ enabled: false, headerName: "X-Mock-Scenario" });

// ==================== MCP ====================

const mcpDraft = reactive({
  port: defaultPort,
  autoStart: true,
});

const mcpDirty = computed(
  () => mcpDraft.port !== mcpStore.port || mcpDraft.autoStart !== mcpStore.autoStart,
);

function syncMcpDraft() {
  mcpDraft.port = mcpStore.port;
  mcpDraft.autoStart = mcpStore.autoStart;
}

watch(() => [mcpStore.port, mcpStore.autoStart], syncMcpDraft);

// ==================== 刷新键（导入后重建子组件） ====================

const nacosKey = ref(0);
const profileKey = ref(0);

// ==================== 数据加载 ====================

function splitList(text: string): string[] {
  return text
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

async function loadRuntime() {
  try {
    runtime.value = await getRuntimeStatus();
  } catch {
    // 错误已由 API 层提示
  }
}

async function loadSettings() {
  loading.value = true;
  try {
    const settings = await getSettings();
    Object.assign(limitsForm, settings.limits);
    const extras = settings.redaction.sensitiveHeaders.filter(
      (h) => !DEFAULT_SENSITIVE_HEADERS.includes(h.toLowerCase()),
    );
    extraHeadersText.value = extras.join(", ");
    redactionRules.value = settings.redaction.bodyRules.map((rule) => ({
      serviceId: rule.serviceId ?? "",
      kind: rule.kind,
      pattern: rule.pattern,
      replacement: rule.replacement,
    }));
    redactionRawMode.value = settings.redaction.rawMode;
    redactionRawAck.value = settings.redaction.rawModeAcknowledged;
    scenarioOverride.value = { ...settings.scenarioOverride };
    mcpStore.applySettings(settings);
    syncMcpDraft();
  } catch {
    // 错误已由 API 层提示
  } finally {
    loading.value = false;
  }
}

async function refreshAll() {
  await Promise.all([loadRuntime(), loadSettings(), mcpStore.refresh().catch(() => {})]);
  syncMcpDraft();
}

// ==================== 通用限制保存 ====================

async function saveLimits() {
  const numericKeys: (keyof LimitsSettings)[] = [
    "maxRequestBytes",
    "maxResponseBytes",
    "eventMaxBodyBytes",
    "eventMaxRedactionBytes",
    "eventRetentionDays",
    "eventMaxCount",
    "scriptTimeoutMs",
    "scriptMaxConcurrency",
    "scriptQueueTimeoutMs",
    "upstreamConnectTimeoutMs",
    "upstreamReadTimeoutMs",
  ];
  for (const key of numericKeys) {
    const value = limitsForm[key];
    if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) {
      ElMessage({ message: "限制项必须为大于 0 的数字", type: "warning" });
      return;
    }
  }
  savingLimits.value = true;
  try {
    const saved = await updateSettings({ limits: { ...limitsForm } });
    Object.assign(limitsForm, saved.limits);
    ElMessage({ message: "通用限制已保存", type: "success" });
  } catch {
    // 错误已由 API 层提示
  } finally {
    savingLimits.value = false;
  }
}

// ==================== 脱敏保存 ====================

function addRedactionRule() {
  redactionRules.value.push({
    serviceId: "",
    kind: "json_path",
    pattern: "$.",
    replacement: "***",
  });
}

function removeRedactionRule(index: number) {
  redactionRules.value.splice(index, 1);
}

async function onRawModeChange(value: string | number | boolean) {
  if (!value) {
    redactionRawMode.value = false;
    redactionRawAck.value = false;
    return;
  }
  try {
    await ElMessageBox.confirm(
      "Raw 模式会保留完整请求/响应体（仅打脱敏标记），可能把敏感数据写入事件库。确认开启后事件将标记 raw；建议仅在受控排障时短期使用。",
      "开启 Raw 模式风险确认",
      { type: "warning", confirmButtonText: "我已了解风险，开启", cancelButtonText: "取消" },
    );
    redactionRawMode.value = true;
    redactionRawAck.value = true;
  } catch {
    redactionRawMode.value = false;
  }
}

async function saveRedaction() {
  const extras = splitList(extraHeadersText.value).filter(
    (h) => !DEFAULT_SENSITIVE_HEADERS.includes(h.toLowerCase()),
  );
  const seen = new Set<string>();
  const sensitiveHeaders: string[] = [];
  for (const header of [...DEFAULT_SENSITIVE_HEADERS, ...extras]) {
    const lower = header.toLowerCase();
    if (seen.has(lower)) continue;
    seen.add(lower);
    sensitiveHeaders.push(header);
  }

  const rules: BodyRedactionRule[] = [];
  for (const rule of redactionRules.value) {
    const pattern = rule.pattern.trim();
    if (!pattern) {
      ElMessage({ message: "Body 脱敏规则的 pattern 不能为空", type: "warning" });
      return;
    }
    if (rule.kind === "regex") {
      try {
        new RegExp(pattern);
      } catch {
        ElMessage({ message: `脱敏正则非法: ${pattern}`, type: "warning" });
        return;
      }
    } else if (!pattern.startsWith("$.")) {
      ElMessage({ message: `JSON 路径必须以 $. 开头: ${pattern}`, type: "warning" });
      return;
    }
    rules.push({
      serviceId: rule.serviceId?.trim() || null,
      kind: rule.kind,
      pattern,
      replacement: rule.replacement.trim() || "***",
    });
  }

  if (redactionRawMode.value && !redactionRawAck.value) {
    ElMessage({ message: "开启 Raw 模式需要先确认风险", type: "warning" });
    return;
  }

  const redaction: RedactionSettings = {
    sensitiveHeaders,
    bodyRules: rules,
    rawMode: redactionRawMode.value,
    rawModeAcknowledged: redactionRawMode.value ? redactionRawAck.value : false,
  };

  savingRedaction.value = true;
  try {
    const saved = await updateSettings({ redaction });
    redactionRawMode.value = saved.redaction.rawMode;
    redactionRawAck.value = saved.redaction.rawModeAcknowledged;
    ElMessage({ message: "脱敏配置已保存", type: "success" });
  } catch {
    // 错误已由 API 层提示
  } finally {
    savingRedaction.value = false;
  }
}

// ==================== MCP 保存 ====================

async function saveMcp() {
  if (!mcpDirty.value) return;
  if (mcpDraft.port < 1024 || mcpDraft.port > 65535) {
    ElMessage({ message: "MCP 端口必须在 1024~65535 之间", type: "warning" });
    return;
  }
  try {
    await mcpStore.updatePrefs({ port: mcpDraft.port, autoStart: mcpDraft.autoStart });
    ElMessage({ message: "MCP 设置已保存", type: "success" });
  } catch {
    // 错误已由 API 层提示；失败时刷新状态
    await mcpStore.refresh().catch(() => {});
    syncMcpDraft();
  }
}

async function startMcp() {
  await mcpStore.start().catch(() => {});
}

async function stopMcp() {
  await mcpStore.stop().catch(() => {});
}

// ==================== 导入后刷新 ====================

function onImported() {
  nacosKey.value += 1;
  profileKey.value += 1;
  loadRuntime();
  loadSettings();
  mcpStore.refresh().catch(() => {});
}

onMounted(async () => {
  await refreshAll();
});
</script>

<template>
  <main class="settings-page">
    <div class="page-header">
      <div>
        <h2 class="page-title">设置</h2>
        <p class="page-subtitle">通用限制、脱敏、MCP、Nacos 连接、Profile/密钥引用与配置导入导出</p>
      </div>
      <el-button :loading="loading" @click="refreshAll">刷新</el-button>
    </div>

    <!-- 通用限制 -->
    <el-card class="settings-card">
      <template #header>
        <div class="card-header">
          <div>
            <div class="card-title">通用限制与数据目录</div>
            <div class="card-desc">限制值与超时保存到后端数据库并立即生效。</div>
          </div>
          <el-button type="primary" :loading="savingLimits" @click="saveLimits">保存通用限制</el-button>
        </div>
      </template>

      <div class="data-dir-row">
        <div>
          <span class="label">数据目录（只读）</span>
          <code>{{ runtime?.dataDir || "-" }}</code>
        </div>
        <div v-if="runtime" class="data-dir-meta">
          版本 {{ runtime.version }} · 事件保留 {{ limitsForm.eventRetentionDays }} 天 / 最多
          {{ limitsForm.eventMaxCount }} 条 · 事件体上限 {{ formatBytes(limitsForm.eventMaxBodyBytes) }}
        </div>
        <div class="backup-hint">
          备份提示：可使用 SQLite <code>VACUUM INTO 'backup.db'</code> 备份主库；<code>secrets/</code>
          目录需单独备份，且不要与配置一起外发。
        </div>
      </div>

      <el-form label-position="top" class="limits-form">
        <el-row :gutter="16">
          <el-col :span="6">
            <el-form-item label="请求体上限（字节）">
              <el-input-number v-model="limitsForm.maxRequestBytes" :min="1" :step="1024" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="响应体上限（字节）">
              <el-input-number v-model="limitsForm.maxResponseBytes" :min="1" :step="1024" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="事件体采集上限（字节）">
              <el-input-number v-model="limitsForm.eventMaxBodyBytes" :min="1" :step="1024" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="脱敏完整 body 上限（字节）">
              <el-input-number v-model="limitsForm.eventMaxRedactionBytes" :min="1" :step="1024" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
        </el-row>
        <el-row :gutter="16">
          <el-col :span="6">
            <el-form-item label="事件保留天数">
              <el-input-number v-model="limitsForm.eventRetentionDays" :min="1" :step="1" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="事件最大条数">
              <el-input-number v-model="limitsForm.eventMaxCount" :min="1" :step="100" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="脚本超时（ms）">
              <el-input-number v-model="limitsForm.scriptTimeoutMs" :min="1" :max="600000" :step="100" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="脚本最大并发">
              <el-input-number v-model="limitsForm.scriptMaxConcurrency" :min="1" :step="1" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
        </el-row>
        <el-row :gutter="16">
          <el-col :span="6">
            <el-form-item label="脚本排队超时（ms）">
              <el-input-number v-model="limitsForm.scriptQueueTimeoutMs" :min="1" :step="100" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="默认上游连接超时（ms）">
              <el-input-number v-model="limitsForm.upstreamConnectTimeoutMs" :min="1" :max="600000" :step="500" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="默认上游读取超时（ms）">
              <el-input-number v-model="limitsForm.upstreamReadTimeoutMs" :min="1" :max="3600000" :step="1000" controls-position="right" style="width: 100%" />
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="按 Header 覆盖场景（P1）">
              <div class="p1-disabled">
                <el-switch :model-value="scenarioOverride.enabled" disabled />
                <span>P1 未启用（{{ scenarioOverride.headerName }}）</span>
              </div>
            </el-form-item>
          </el-col>
        </el-row>
      </el-form>
    </el-card>

    <!-- 脱敏 -->
    <el-card class="settings-card">
      <template #header>
        <div class="card-header">
          <div>
            <div class="card-title">脱敏设置</div>
            <div class="card-desc">内置敏感头只读保留，可追加额外 Header；Body 支持 JSON 路径与正则规则。</div>
          </div>
          <el-button type="primary" :loading="savingRedaction" @click="saveRedaction">保存脱敏设置</el-button>
        </div>
      </template>

      <div class="redaction-section">
        <div class="label">内置敏感 Header（只读）</div>
        <div class="tag-row">
          <span v-for="h in DEFAULT_SENSITIVE_HEADERS" :key="h" class="tag">{{ h }}</span>
        </div>
      </div>

      <div class="redaction-section">
        <div class="label">追加敏感 Header（逗号或换行分隔）</div>
        <el-input v-model="extraHeadersText" placeholder="x-custom-token, x-secret" />
      </div>

      <div class="redaction-section">
        <div class="redaction-head">
          <div class="label">Body 脱敏规则</div>
          <el-button size="small" @click="addRedactionRule">添加规则</el-button>
        </div>
        <div v-if="redactionRules.length" class="rule-list">
          <div v-for="(rule, index) in redactionRules" :key="index" class="rule-row">
            <el-select v-model="rule.kind" style="width: 120px">
              <el-option label="JSON 路径" value="json_path" />
              <el-option label="正则" value="regex" />
            </el-select>
            <el-input v-model="rule.pattern" placeholder="$.data.password 或 正则" style="flex: 1; min-width: 180px" />
            <el-input v-model="rule.replacement" placeholder="替换为" style="width: 100px" />
            <el-input v-model="rule.serviceId" placeholder="serviceId（可选）" style="width: 150px" />
            <el-button text type="danger" @click="removeRedactionRule(index)">删除</el-button>
          </div>
        </div>
        <div v-else class="empty-hint">暂无 Body 脱敏规则</div>
      </div>

      <div class="redaction-section raw-mode-row">
        <div>
          <div class="label">Raw 模式（默认关闭）</div>
          <div class="raw-hint">
            开启后事件保留完整请求/响应体（仅打脱敏标记），可能写入敏感数据；开启需二次确认并标记 acknowledged。
          </div>
        </div>
        <el-switch :model-value="redactionRawMode" @change="onRawModeChange" />
      </div>
      <div v-if="redactionRawMode" class="raw-warning">
        当前 Raw 模式已开启（acknowledged = {{ redactionRawAck }}）。保存后新事件将标记 raw，建议排障结束后及时关闭。
      </div>
    </el-card>

    <!-- MCP -->
    <el-card class="settings-card">
      <template #header>
        <div class="card-header">
          <div>
            <div class="card-title">MCP 服务器</div>
            <div class="card-desc">偏好持久化在数据库；后端默认随应用自动启动。修改端口时若运行中会按新端口重启。</div>
          </div>
          <div class="mcp-buttons">
            <el-button :disabled="!mcpDirty" :loading="mcpStore.loading && mcpDirty" @click="saveMcp">
              保存 MCP 设置
            </el-button>
            <el-button v-if="!mcpStore.running" type="primary" :loading="mcpStore.loading" @click="startMcp">
              启动
            </el-button>
            <el-button v-else type="danger" :loading="mcpStore.loading" @click="stopMcp">停止</el-button>
          </div>
        </div>
      </template>

      <div class="mcp-status-row">
        <span class="tag" :class="mcpStore.running ? 'tag--ok' : mcpStore.status.lastError ? 'tag--error' : ''">
          {{ mcpStore.running ? "运行中" : mcpStore.status.lastError ? "启动失败" : "已停止" }}
        </span>
        <code v-if="mcpStore.running && mcpStore.status.url">{{ mcpStore.status.url }}</code>
        <span class="muted">工具数：{{ mcpStore.status.toolCount }}</span>
        <span class="muted">autoStart：{{ mcpStore.status.autoStart ? "是" : "否" }}</span>
      </div>
      <div v-if="mcpStore.status.lastError" class="mcp-error">{{ mcpStore.status.lastError }}</div>

      <el-form label-position="top" class="mcp-form">
        <el-row :gutter="16">
          <el-col :span="6">
            <el-form-item label="端口（绑定 127.0.0.1）">
              <el-input-number v-model="mcpDraft.port" :min="1024" :max="65535" controls-position="right" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="启动应用时自动开启">
              <el-switch v-model="mcpDraft.autoStart" />
            </el-form-item>
          </el-col>
        </el-row>
      </el-form>
    </el-card>

    <NacosConnectionsSection :key="`nacos-${nacosKey}`" />
    <ProfileKeysSection :key="`profile-${profileKey}`" />
    <TransferSection @imported="onImported" />
  </main>
</template>

<style scoped>
.settings-page {
  flex: 1;
  padding: 32px;
  overflow-y: auto;
  background: #f5f5f7;
}

.page-header {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 16px;
  margin-bottom: 20px;
}

.page-title {
  font-size: 28px;
  font-weight: 700;
  color: #1d1d1f;
  margin: 0 0 8px 0;
  letter-spacing: -0.5px;
}

.page-subtitle {
  font-size: 14px;
  color: #86868b;
  margin: 0;
}

.settings-card {
  margin-bottom: 20px;
  border-radius: 14px;
}

.card-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
}

.card-title {
  font-size: 16px;
  font-weight: 600;
  color: #1d1d1f;
}

.card-desc {
  font-size: 12px;
  color: #86868b;
  margin-top: 4px;
  line-height: 1.6;
}

.label {
  font-size: 12px;
  font-weight: 500;
  color: #86868b;
  margin-bottom: 6px;
}

.data-dir-row {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px 14px;
  border-radius: 10px;
  background: #f5f5f7;
  margin-bottom: 16px;
  font-size: 12px;
  color: #555;
}

.data-dir-row code,
.backup-hint code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 11px;
  background: #ececf1;
  padding: 1px 5px;
  border-radius: 4px;
  word-break: break-all;
}

.data-dir-meta {
  color: #86868b;
}

.backup-hint {
  color: #8a5a00;
  background: #fff7e6;
  padding: 6px 10px;
  border-radius: 6px;
}

.limits-form :deep(.el-form-item__label),
.mcp-form :deep(.el-form-item__label) {
  font-size: 12px;
  color: #86868b;
  font-weight: 500;
}

.p1-disabled {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
  color: #86868b;
}

.redaction-section {
  margin-bottom: 16px;
}

.tag-row {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.tag {
  padding: 2px 8px;
  border-radius: 10px;
  background: #ececf1;
  color: #555;
  font-size: 11px;
  font-weight: 500;
}

.tag--ok {
  background: rgba(52, 199, 89, 0.14);
  color: #1c9c42;
}

.tag--error {
  background: rgba(255, 59, 48, 0.12);
  color: #ff3b30;
}

.redaction-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 6px;
}

.rule-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.rule-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.empty-hint {
  padding: 12px;
  text-align: center;
  color: #a1a1a6;
  font-size: 12px;
}

.raw-mode-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 12px 14px;
  border-radius: 10px;
  background: #fafafa;
  margin-bottom: 8px;
}

.raw-hint {
  font-size: 12px;
  color: #86868b;
  line-height: 1.6;
}

.raw-warning {
  padding: 8px 12px;
  border-radius: 8px;
  background: #fff7e6;
  border: 1px solid #ffe2b3;
  color: #8a5a00;
  font-size: 12px;
}

.mcp-buttons {
  display: flex;
  gap: 8px;
}

.mcp-status-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  margin-bottom: 12px;
  font-size: 12px;
}

.mcp-status-row code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 12px;
  background: #f5f5f7;
  padding: 2px 6px;
  border-radius: 4px;
}

.muted {
  color: #86868b;
}

.mcp-error {
  margin-bottom: 12px;
  padding: 8px 12px;
  border-radius: 8px;
  background: #fef0f0;
  border: 1px solid #fde2e2;
  color: #f56c6c;
  font-size: 12px;
  word-break: break-all;
}
</style>

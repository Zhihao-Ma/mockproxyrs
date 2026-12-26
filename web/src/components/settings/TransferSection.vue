<script setup lang="ts">
/**
 * 设置页 - 配置导入导出
 * 导出 YAML/JSON 下载；导入粘贴/上传 → dry-run 报告 → 确认应用。
 */
import { computed, onMounted, reactive, ref } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import {
  exportConfig,
  importConfig,
  listProfiles,
  listServices,
} from "@/api";
import type {
  BankProfileView,
  ExportResult,
  ExportScope,
  ImportConfigInput,
  ImportFormat,
  ImportReport,
  MockServiceDetail,
} from "@/types";
import { formatTime } from "@/utils/format";

const emit = defineEmits<{
  (e: "imported"): void;
}>();

const services = ref<MockServiceDetail[]>([]);
const profiles = ref<BankProfileView[]>([]);

// ==================== 导出 ====================

const exportForm = reactive({
  kind: "all" as "all" | "service" | "profile",
  scopeId: "",
  format: "yaml" as ImportFormat,
});
const exporting = ref(false);
const exportResult = ref<ExportResult | null>(null);

const exportScope = computed<ExportScope | null>(() => {
  if (exportForm.kind === "all") return { kind: "all", id: null };
  if (!exportForm.scopeId) return null;
  return { kind: exportForm.kind, id: exportForm.scopeId };
});

const scopeOptions = computed(() => {
  if (exportForm.kind === "service") {
    return services.value.map((s) => ({ value: s.id, label: `${s.name} (${s.key})` }));
  }
  if (exportForm.kind === "profile") {
    return profiles.value.map((p) => ({ value: p.id, label: `${p.name} (${p.key})` }));
  }
  return [];
});

function downloadText(filename: string, content: string) {
  const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

async function handleExport() {
  const scope = exportScope.value;
  if (!scope) {
    ElMessage({ message: "请选择导出范围对象", type: "warning" });
    return;
  }
  exporting.value = true;
  try {
    const result = await exportConfig(scope, exportForm.format);
    exportResult.value = result;
    const stamp = formatTime(Date.now()).replace(/[-: ]/g, "").slice(0, 14);
    downloadText(`mockproxyrs-config-${stamp}.${exportForm.format}`, result.content);
    ElMessage({ message: `已导出 ${exportForm.format.toUpperCase()} 文件`, type: "success" });
  } catch {
    // 错误已由 API 层提示
  } finally {
    exporting.value = false;
  }
}

async function copyExportContent() {
  if (!exportResult.value) return;
  try {
    await navigator.clipboard.writeText(exportResult.value.content);
    ElMessage({ message: "已复制导出内容", type: "success" });
  } catch {
    ElMessage({ message: "复制失败", type: "error" });
  }
}

// ==================== 导入 ====================

const importForm = reactive({
  format: "yaml" as ImportFormat,
  content: "",
  prune: false,
});
const dryRunning = ref(false);
const applying = ref(false);
const report = ref<ImportReport | null>(null);
const fileInput = ref<HTMLInputElement | null>(null);

function triggerFilePick() {
  fileInput.value?.click();
}

async function onFileChange(event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  if (!file) return;
  try {
    const text = await file.text();
    importForm.content = text;
    if (/\.json$/i.test(file.name)) {
      importForm.format = "json";
    } else if (/\.(ya?ml)$/i.test(file.name)) {
      importForm.format = "yaml";
    }
    report.value = null;
    ElMessage({ message: `已读取文件 ${file.name}`, type: "success" });
  } catch {
    ElMessage({ message: "读取文件失败", type: "error" });
  } finally {
    input.value = "";
  }
}

function buildImportInput(dryRun: boolean): ImportConfigInput {
  return {
    format: importForm.format,
    content: importForm.content,
    dryRun,
    prune: importForm.prune,
  };
}

async function runDryRun() {
  if (!importForm.content.trim()) {
    ElMessage({ message: "请粘贴或上传配置内容", type: "warning" });
    return;
  }
  dryRunning.value = true;
  try {
    report.value = await importConfig(buildImportInput(true));
  } catch {
    // 错误已由 API 层提示
  } finally {
    dryRunning.value = false;
  }
}

async function applyImport() {
  if (!importForm.content.trim()) return;
  if (!report.value || !report.value.dryRun) {
    ElMessage({ message: "请先执行预检（dry-run）确认导入计划", type: "warning" });
    return;
  }
  if (report.value.plan.errors.length > 0) {
    ElMessage({ message: "预检报告存在错误，无法应用导入", type: "warning" });
    return;
  }
  try {
    await ElMessageBox.confirm(
      `确定应用导入吗？${importForm.prune ? "已开启 prune：将删除配置中不存在的规则/响应集。" : "不会删除现有未提及的配置。"}`,
      "应用导入确认",
      { confirmButtonText: "确认应用", cancelButtonText: "取消", type: "warning" },
    );
  } catch {
    return;
  }
  applying.value = true;
  try {
    const result = await importConfig(buildImportInput(false));
    report.value = result;
    ElMessage({ message: "配置导入已应用", type: "success" });
    emit("imported");
  } catch {
    // 错误已由 API 层提示
  } finally {
    applying.value = false;
  }
}

function reportSummary(reportData: ImportReport): string {
  const applied = reportData.applied;
  if (!applied) return "";
  return [
    `服务新增 ${applied.servicesCreated} / 更新 ${applied.servicesUpdated}`,
    `场景 ${applied.scenariosUpserted}`,
    `规则新增 ${applied.rulesCreated} / 更新 ${applied.rulesUpdated}`,
    `变体 ${applied.variantsUpserted}`,
    `Profile ${applied.profilesUpserted}`,
    `连接 ${applied.connectionsUpserted}`,
    `清理规则 ${applied.prunedRules} / 变体 ${applied.prunedVariants}`,
  ].join(" · ");
}

async function loadSupport() {
  try {
    const [svc, prof] = await Promise.all([listServices(), listProfiles()]);
    services.value = svc;
    profiles.value = prof;
  } catch {
    // 错误已由 API 层提示
  }
}

onMounted(loadSupport);
</script>

<template>
  <el-card class="settings-card">
    <template #header>
      <div class="card-header">
        <div>
          <div class="card-title">导入 / 导出配置</div>
          <div class="card-desc">导出为 YAML/JSON；导入先 dry-run 预检，再确认应用（含 prune 开关）。密钥值不会导出。</div>
        </div>
      </div>
    </template>

    <div class="transfer-grid">
      <section class="panel">
        <div class="panel-title">导出</div>
        <el-form label-position="top">
          <el-form-item label="导出范围">
            <el-select v-model="exportForm.kind" style="width: 100%">
              <el-option label="全部配置" value="all" />
              <el-option label="单个服务" value="service" />
              <el-option label="单个 Profile" value="profile" />
            </el-select>
          </el-form-item>
          <el-form-item v-if="exportForm.kind !== 'all'" label="范围对象">
            <el-select v-model="exportForm.scopeId" placeholder="请选择" style="width: 100%">
              <el-option
                v-for="opt in scopeOptions"
                :key="opt.value"
                :label="opt.label"
                :value="opt.value"
              />
            </el-select>
          </el-form-item>
          <el-form-item label="格式">
            <el-select v-model="exportForm.format" style="width: 140px">
              <el-option label="YAML" value="yaml" />
              <el-option label="JSON" value="json" />
            </el-select>
          </el-form-item>
        </el-form>
        <el-button type="primary" :loading="exporting" @click="handleExport">导出并下载</el-button>

        <div v-if="exportResult" class="export-result">
          <div class="export-meta">
            schema v{{ exportResult.schemaVersion }} · {{ exportResult.format.toUpperCase() }} ·
            {{ exportResult.content.length }} 字符
            <el-button text size="small" @click="copyExportContent">复制内容</el-button>
          </div>
          <div v-if="exportResult.warnings.length" class="issue-list issue-list--warn">
            <div v-for="(issue, i) in exportResult.warnings" :key="i">
              [{{ issue.code }}] {{ issue.path }}: {{ issue.message }}
            </div>
          </div>
        </div>
      </section>

      <section class="panel">
        <div class="panel-title">导入</div>
        <div class="import-toolbar">
          <el-select v-model="importForm.format" style="width: 120px">
            <el-option label="YAML" value="yaml" />
            <el-option label="JSON" value="json" />
          </el-select>
          <el-button @click="triggerFilePick">上传文件</el-button>
          <input
            ref="fileInput"
            type="file"
            accept=".yaml,.yml,.json"
            style="display: none"
            @change="onFileChange"
          />
          <div class="prune-switch">
            <el-switch v-model="importForm.prune" />
            <span>prune（删除配置中不存在的规则/变体）</span>
          </div>
        </div>
        <el-input
          v-model="importForm.content"
          type="textarea"
          :rows="8"
          placeholder="粘贴 YAML/JSON 配置内容，或点击「上传文件」"
          class="mono-input"
        />
        <div class="import-actions">
          <el-button :loading="dryRunning" @click="runDryRun">预检（dry-run）</el-button>
          <el-button type="primary" :loading="applying" :disabled="!report?.dryRun" @click="applyImport">
            应用导入
          </el-button>
        </div>

        <div v-if="report" class="report">
          <div class="report-title">
            {{ report.dryRun ? "Dry-run 预检报告" : "导入结果" }}
          </div>
          <div v-if="report.applied" class="report-applied">{{ reportSummary(report) }}</div>
          <div v-if="report.plan.actions.length" class="report-section">
            <div class="report-section-title">计划动作（{{ report.plan.actions.length }}）</div>
            <div class="action-list">
              <div v-for="(action, i) in report.plan.actions" :key="i" class="action-row">
                <span class="tag">{{ action.action }}</span>
                <span class="tag">{{ action.entity }}</span>
                <span class="action-path">{{ action.path }}</span>
                <span v-if="action.key" class="action-id">{{ action.key }}</span>
              </div>
            </div>
          </div>
          <div v-if="report.plan.passwordRequired || report.plan.keyRefSecretRequired" class="report-note">
            注意：导入配置包含需补充的凭证/密钥材料（passwordRequired={{ report.plan.passwordRequired }},
            keyRefSecretRequired={{ report.plan.keyRefSecretRequired }}）。请导入后在对应页面补充。
          </div>
          <div v-if="report.errors.length" class="issue-list issue-list--error">
            <div class="report-section-title">错误（{{ report.errors.length }}）</div>
            <div v-for="(issue, i) in report.errors" :key="i">
              [{{ issue.code }}] {{ issue.path }}: {{ issue.message }}
            </div>
          </div>
          <div v-if="report.warnings.length" class="issue-list issue-list--warn">
            <div class="report-section-title">警告（{{ report.warnings.length }}）</div>
            <div v-for="(issue, i) in report.warnings" :key="i">
              [{{ issue.code }}] {{ issue.path }}: {{ issue.message }}
            </div>
          </div>
        </div>
      </section>
    </div>

    <div class="p1-note">HAR 导入与事件导出为 P1，当前构建未启用；事件导出入口在监控页为 P1。</div>
  </el-card>
</template>

<style scoped>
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

.transfer-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1.2fr);
  gap: 20px;
}

@media (max-width: 1100px) {
  .transfer-grid {
    grid-template-columns: 1fr;
  }
}

.panel {
  padding: 14px;
  border-radius: 10px;
  background: #fafafa;
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
}

.panel-title {
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
}

.export-result {
  padding: 10px 12px;
  border-radius: 8px;
  background: #fff;
  border: 1px solid #ececf1;
  font-size: 12px;
}

.export-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  color: #555;
}

.import-toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
}

.prune-switch {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: #555;
}

.mono-input :deep(.el-textarea__inner) {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 12px;
}

.import-actions {
  display: flex;
  gap: 10px;
}

.report {
  padding: 12px;
  border-radius: 8px;
  background: #fff;
  border: 1px solid #ececf1;
  font-size: 12px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.report-title {
  font-size: 13px;
  font-weight: 600;
  color: #1d1d1f;
}

.report-applied {
  padding: 8px 10px;
  border-radius: 6px;
  background: rgba(52, 199, 89, 0.1);
  color: #1c9c42;
  line-height: 1.6;
}

.report-section-title {
  font-weight: 600;
  color: #555;
  margin-bottom: 4px;
}

.action-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 180px;
  overflow-y: auto;
}

.action-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.action-path {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  color: #555;
  word-break: break-all;
}

.action-id {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 11px;
  color: #86868b;
}

.tag {
  padding: 1px 6px;
  border-radius: 4px;
  background: #ececf1;
  color: #555;
  font-size: 11px;
}

.issue-list {
  padding: 8px 10px;
  border-radius: 6px;
  line-height: 1.7;
  word-break: break-all;
  max-height: 160px;
  overflow-y: auto;
}

.issue-list--warn {
  background: #fff7e6;
  color: #8a5a00;
}

.issue-list--error {
  background: #fef0f0;
  color: #f56c6c;
}

.report-note {
  padding: 8px 10px;
  border-radius: 6px;
  background: #fff7e6;
  color: #8a5a00;
  line-height: 1.6;
}

.p1-note {
  margin-top: 12px;
  padding: 8px 12px;
  border-radius: 8px;
  background: #f5f5f7;
  color: #86868b;
  font-size: 12px;
}
</style>

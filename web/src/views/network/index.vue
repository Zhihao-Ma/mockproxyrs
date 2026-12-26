<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref } from "vue";
import { useRouter } from "vue-router";
import { ElMessage, ElMessageBox } from "element-plus";
import { storeToRefs } from "pinia";
import {
  clearEvents,
  countEvents,
  createChannel,
  destroyChannel,
  eventToRule,
  getRuntimeStatus,
  listServices,
  normalizeControlError,
  queryEvents,
} from "@/api";
import { useNetworkStore } from "@/stores/network";
import type {
  EventFilter,
  EventQuery,
  MockServiceDetail,
  RequestEvent,
  RuleMode,
  RuntimeStatusView,
} from "@/types";
import { displayBody, formatBytes, formatShortTime, formatTime } from "@/utils/format";

const router = useRouter();
const networkStore = useNetworkStore();
const { paused, logData } = storeToRefs(networkStore);

const services = ref<MockServiceDetail[]>([]);
const runtime = ref<RuntimeStatusView | null>(null);
const liveConnected = ref(false);
const loading = ref(false);

const filters = reactive({
  serviceId: "",
  mode: "" as "" | RuleMode,
  statusText: "",
  unmatchedReason: "",
  keyword: "",
});

const pageInfo = reactive<{
  total: number;
  nextCursor: string | null;
  hasMore: boolean;
}>({
  total: 0,
  nextCursor: null,
  hasMore: false,
});

const filteredCount = ref(0);

const showDrawer = ref(false);
const selectedEvent = ref<RequestEvent | null>(null);
const convertingEventId = ref("");

const unmatchedOptions = [
  { value: "NO_RULES", label: "无可用规则 (NO_RULES)" },
  { value: "METHOD_NOT_MATCHED", label: "方法不匹配" },
  { value: "PATH_NOT_MATCHED", label: "路径不匹配" },
  { value: "CONDITIONS_NOT_MATCHED", label: "条件不匹配" },
  { value: "INVALID_REGEX", label: "正则非法" },
  { value: "UNKNOWN", label: "未知" },
];

const modeOptions: { value: RuleMode; label: string }[] = [
  { value: "mock", label: "Mock" },
  { value: "forward", label: "转发" },
  { value: "record", label: "录制" },
  { value: "mock_and_record", label: "Mock 并记录" },
];

function modeLabel(mode: RuleMode | null): string {
  switch (mode) {
    case "mock":
      return "Mock";
    case "forward":
      return "转发";
    case "record":
      return "录制";
    case "mock_and_record":
      return "Mock 并记录";
    default:
      return "未匹配";
  }
}

/** 列表本地关键字过滤（服务端无 keyword 过滤项） */
const filteredLogData = computed(() => {
  const keyword = filters.keyword.trim().toLowerCase();
  if (!keyword) return logData.value;
  return logData.value.filter((item) => {
    return (
      item.url.toLowerCase().includes(keyword) ||
      item.method.toLowerCase().includes(keyword) ||
      (item.matchedRuleName ?? "").toLowerCase().includes(keyword) ||
      item.serviceName.toLowerCase().includes(keyword)
    );
  });
});

function buildFilter(): EventFilter {
  const filter: EventFilter = {};
  if (filters.serviceId) filter.serviceId = filters.serviceId;
  if (filters.mode) filter.mode = filters.mode;
  const status = Number(filters.statusText.trim());
  if (filters.statusText.trim() !== "" && Number.isFinite(status)) {
    filter.status = status;
  }
  if (filters.unmatchedReason) filter.unmatchedReason = filters.unmatchedReason;
  return filter;
}

function eventMatchesFilter(event: RequestEvent): boolean {
  if (filters.serviceId && event.serviceId !== filters.serviceId) return false;
  if (filters.mode && event.mode !== filters.mode) return false;
  if (filters.statusText.trim() !== "") {
    const status = Number(filters.statusText.trim());
    if (Number.isFinite(status) && event.responseStatus !== status) return false;
  }
  if (filters.unmatchedReason && event.unmatchedReason !== filters.unmatchedReason) {
    return false;
  }
  return true;
}

function onLiveEvent(event: RequestEvent) {
  if (paused.value) return;
  if (!eventMatchesFilter(event)) return;
  networkStore.pushLogData(event);
  pageInfo.total += 1;
  filteredCount.value += 1;
}

async function refreshRuntime() {
  try {
    runtime.value = await getRuntimeStatus();
  } catch {
    // 忽略状态刷新失败
  }
}

async function loadEvents(reset = true) {
  loading.value = true;
  try {
    const filter = buildFilter();
    const query: EventQuery = { ...filter, limit: 50 };
    if (!reset && pageInfo.nextCursor) query.cursor = pageInfo.nextCursor;
    const page = await queryEvents(query);
    if (reset) {
      networkStore.setLogData(page.items);
    } else {
      networkStore.appendLogData(page.items);
    }
    pageInfo.total = page.total;
    pageInfo.hasMore = page.hasMore;
    pageInfo.nextCursor = page.nextCursor;
    filteredCount.value = await countEvents(filter);
    await refreshRuntime();
  } catch {
    // 错误已由 API 层提示
  } finally {
    loading.value = false;
  }
}

async function loadMore() {
  if (!pageInfo.hasMore || loading.value) return;
  await loadEvents(false);
}

function resetFilters() {
  filters.serviceId = "";
  filters.mode = "";
  filters.statusText = "";
  filters.unmatchedReason = "";
  filters.keyword = "";
  loadEvents(true);
}

function onFilterChange() {
  loadEvents(true);
}

async function togglePause() {
  networkStore.togglePaused();
  if (!paused.value) {
    await loadEvents(true);
  }
}

async function handleClearEvents() {
  const filter = buildFilter();
  const hasFilter = Object.keys(filter).length > 0;
  try {
    await ElMessageBox.confirm(
      hasFilter
        ? "确定清空符合当前筛选条件的事件吗？此操作不可撤销。"
        : "确定清空全部事件吗？此操作不可撤销。",
      "清空事件确认",
      {
        confirmButtonText: "清空",
        cancelButtonText: "取消",
        type: "warning",
      },
    );
    const deleted = hasFilter ? await clearEvents(filter, false) : await clearEvents(null, true);
    ElMessage({ message: `已清空 ${deleted} 条事件`, type: "success" });
    networkStore.clearLogData();
    pageInfo.total = 0;
    pageInfo.nextCursor = null;
    pageInfo.hasMore = false;
    await loadEvents(true);
  } catch {
    // 用户取消或 API 已提示
  }
}

function rowClick(row: RequestEvent) {
  selectedEvent.value = row;
  showDrawer.value = true;
}

function jumpToRule(row: RequestEvent) {
  if (!row.matchedRuleId) return;
  router.push({ path: "/proxy", query: { id: row.serviceId, ruleId: row.matchedRuleId } });
}

const RULE_METHODS = ["ALL", "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

function methodForRule(method: string): string | undefined {
  const upper = method.toUpperCase();
  return RULE_METHODS.includes(upper) ? upper : undefined;
}

async function runEventToRule(event: RequestEvent, confirmTruncated: boolean) {
  return eventToRule({
    eventId: event.id,
    serviceId: event.serviceId,
    scenarioId: event.scenarioId ?? null,
    target: {
      type: "new_rule",
      name: event.matchedRuleName ?? `${event.method} ${event.path}`,
      urlPattern: event.path,
      method: methodForRule(event.method),
    },
    confirmTruncated,
    apply: true,
  });
}

async function createRuleFromEvent(event: RequestEvent, jump: boolean) {
  convertingEventId.value = event.id;
  try {
    let preview;
    try {
      preview = await runEventToRule(event, false);
    } catch (error) {
      const err = normalizeControlError(error);
      if (err.code === "EVENT_BODY_TRUNCATED") {
        const details = err.details as { omitted?: boolean } | undefined;
        if (details?.omitted) return;
        try {
          await ElMessageBox.confirm(
            "事件响应体在采集时被截断，仍要使用截断后的内容创建规则吗？",
            "截断事件确认",
            { type: "warning", confirmButtonText: "继续创建", cancelButtonText: "取消" },
          );
        } catch {
          return;
        }
        preview = await runEventToRule(event, true);
      } else {
        return;
      }
    }
    const created = preview.rule;
    ElMessage({ message: "已从事件创建 Mock 规则", type: "success" });
    if (jump && created) {
      showDrawer.value = false;
      router.push({
        path: "/proxy",
        query: { id: created.serviceId ?? event.serviceId, ruleId: created.id },
      });
    }
  } catch {
    // 错误已由 API 层提示
  } finally {
    convertingEventId.value = "";
  }
}

// ==================== 详情展示 ====================

const requestHeaders = computed(() => selectedEvent.value?.requestHeaders ?? []);
const responseHeaders = computed(() => selectedEvent.value?.responseHeaders ?? []);

function bodyDisplay(event: RequestEvent, which: "request" | "response"): string {
  const body = which === "request" ? event.requestBody : event.responseBody;
  if (body === null || body === undefined) return "";
  const encoding = which === "request" ? event.requestBodyEncoding : event.responseBodyEncoding;
  if (encoding === "base64") return body;
  return displayBody(body);
}

function bodyMetaLabel(charset: string | null, encoding: string): string {
  const parts = [encoding === "base64" ? "Base64" : "文本"];
  if (charset) parts.push(charset);
  return parts.join(" · ");
}

function requestBodyOmitted(event: RequestEvent): boolean {
  return event.requestBodyOmitted;
}

function responseBodyOmitted(event: RequestEvent): boolean {
  return event.responseBodyOmitted;
}

// ==================== 生命周期 ====================

onMounted(async () => {
  try {
    services.value = await listServices();
  } catch {
    // 错误已由 API 层提示
  }
  try {
    await createChannel(onLiveEvent);
    liveConnected.value = true;
  } catch {
    liveConnected.value = false;
  }
  await loadEvents(true);
});

onUnmounted(() => {
  destroyChannel().catch(() => {});
});
</script>

<template>
  <main class="container">
    <div class="page-header">
      <div>
        <h2 class="page-title">网络监控</h2>
        <p class="page-subtitle">事件由后端持续记录；实时通道仅用于刷新列表，暂停刷新不会停止记录</p>
      </div>
      <div v-if="runtime" class="runtime-stats">
        <span class="stat-chip">版本 {{ runtime.version }}</span>
        <span class="stat-chip">服务 {{ runtime.servicesRunning }}/{{ runtime.servicesTotal }}</span>
        <span class="stat-chip" :class="{ 'stat-chip--warn': runtime.events.dropped > 0 }">
          队列 {{ runtime.events.queued }} 条 / {{ formatBytes(runtime.events.queuedBytes) }}
        </span>
        <span class="stat-chip" :class="{ 'stat-chip--warn': runtime.events.dropped > 0 }">
          丢弃 {{ runtime.events.dropped }}
        </span>
        <span class="stat-chip" :class="{ 'stat-chip--warn': runtime.events.storeErrors > 0 }">
          存储错误 {{ runtime.events.storeErrors }}
        </span>
        <span class="stat-chip" :class="{ 'stat-chip--warn': !liveConnected }">
          {{ liveConnected ? "实时通道已连接" : "实时通道未连接" }}
        </span>
      </div>
    </div>

    <div class="toolbar">
      <el-button :type="paused ? 'primary' : 'danger'" size="large" @click="togglePause">
        <span class="btn-icon">{{ paused ? "▶" : "⏸" }}</span>
        {{ paused ? "继续实时刷新" : "暂停实时刷新" }}
      </el-button>
      <el-button size="large" @click="handleClearEvents">清空事件</el-button>
      <el-button size="large" :loading="loading" @click="loadEvents(true)">刷新</el-button>
      <div class="toolbar-spacer"></div>
      <span class="result-count">当前 {{ filteredLogData.length }} 条 / 符合筛选 {{ filteredCount }} 条 / 总计 {{ pageInfo.total }} 条</span>
    </div>

    <div class="filters">
      <el-select
        v-model="filters.serviceId"
        placeholder="全部服务"
        clearable
        style="width: 180px"
        @change="onFilterChange"
      >
        <el-option label="全部服务" value="" />
        <el-option
          v-for="svc in services"
          :key="svc.id"
          :label="svc.name"
          :value="svc.id"
        />
      </el-select>
      <el-select
        v-model="filters.mode"
        placeholder="全部模式"
        clearable
        style="width: 130px"
        @change="onFilterChange"
      >
        <el-option label="全部模式" value="" />
        <el-option
          v-for="opt in modeOptions"
          :key="opt.value"
          :label="opt.label"
          :value="opt.value"
        />
      </el-select>
      <el-select
        v-model="filters.unmatchedReason"
        placeholder="全部未命中原因"
        clearable
        style="width: 210px"
        @change="onFilterChange"
      >
        <el-option label="全部未命中原因" value="" />
        <el-option
          v-for="opt in unmatchedOptions"
          :key="opt.value"
          :label="opt.label"
          :value="opt.value"
        />
      </el-select>
      <el-input
        v-model="filters.statusText"
        placeholder="状态码"
        clearable
        style="width: 110px"
        @change="onFilterChange"
        @keyup.enter="onFilterChange"
      />
      <el-input
        v-model="filters.keyword"
        placeholder="本地过滤 URL / 方法 / 规则（回车）"
        clearable
        style="width: 240px"
        @keyup.enter="onFilterChange"
        @clear="onFilterChange"
      />
      <el-button @click="resetFilters">重置筛选</el-button>
    </div>

    <el-card class="table-card">
      <el-table
        :data="filteredLogData"
        style="width: 100%"
        class="network-table"
        stripe
        @row-click="rowClick"
      >
        <el-table-column label="时间" width="90">
          <template #default="scope">
            <span class="mono-text">{{ formatShortTime(scope.row.createdAtMs) }}</span>
          </template>
        </el-table-column>
        <el-table-column prop="serviceName" label="服务" width="110">
          <template #default="scope">
            <span class="service-tag">{{ scope.row.serviceName }}</span>
          </template>
        </el-table-column>
        <el-table-column label="请求" min-width="220">
          <template #default="scope">
            <div class="request-cell">
              <span class="method-badge">{{ scope.row.method }}</span>
              <span class="url-text" :title="scope.row.url">{{ scope.row.url }}</span>
            </div>
          </template>
        </el-table-column>
        <el-table-column label="状态" width="80" align="center">
          <template #default="scope">
            <span
              v-if="scope.row.responseStatus"
              class="badge"
              :class="{ success: scope.row.responseStatus < 400, danger: scope.row.responseStatus >= 400 }"
            >
              {{ scope.row.responseStatus }}
            </span>
            <span v-else class="badge">-</span>
          </template>
        </el-table-column>
        <el-table-column label="模式 / 匹配" min-width="180">
          <template #default="scope">
            <div class="match-cell">
              <span class="badge info">{{ modeLabel(scope.row.mode) }}</span>
              <span v-if="scope.row.matchedRuleName || scope.row.matchedRuleId" class="match-name">
                {{ scope.row.matchedRuleName || scope.row.matchedRuleId }}
              </span>
              <span v-else-if="scope.row.unmatchedReason" class="match-reason">
                {{ scope.row.unmatchedReason }}
              </span>
              <span v-else class="match-reason">-</span>
            </div>
          </template>
        </el-table-column>
        <el-table-column label="来源" width="100" align="center">
          <template #default="scope">
            <span class="badge" :class="{ success: scope.row.isMock, info: scope.row.forwarded }">
              {{
                scope.row.mode === "mock_and_record"
                  ? "Mock+记录"
                  : scope.row.isMock
                    ? "Mock"
                    : scope.row.forwarded
                      ? "转发"
                      : scope.row.isRecording
                        ? "录制"
                        : "-"
              }}
            </span>
          </template>
        </el-table-column>
        <el-table-column label="耗时" width="80" align="right">
          <template #default="scope">
            <span class="mono-text">{{ scope.row.totalDurationMs }} ms</span>
          </template>
        </el-table-column>
        <el-table-column label="操作" width="180" align="center">
          <template #default="scope">
            <div class="action-buttons">
              <el-tooltip content="使用该事件的响应创建新规则" placement="top">
                <el-button
                  size="small"
                  :loading="convertingEventId === scope.row.id"
                  :disabled="!scope.row.responseStatus"
                  @click.stop="createRuleFromEvent(scope.row, false)"
                >
                  转为规则
                </el-button>
              </el-tooltip>
              <el-tooltip content="跳转到匹配规则" placement="top">
                <el-button
                  size="small"
                  :disabled="!scope.row.matchedRuleId"
                  @click.stop="jumpToRule(scope.row)"
                >
                  跳转
                </el-button>
              </el-tooltip>
            </div>
          </template>
        </el-table-column>
      </el-table>

      <div v-if="pageInfo.hasMore || filteredLogData.length === 0" class="table-footer">
        <el-button v-if="pageInfo.hasMore" :loading="loading" @click="loadMore">加载更多</el-button>
        <span v-if="filteredLogData.length === 0 && !loading" class="empty-hint">
          暂无事件：确认服务已启动并产生请求，或调整筛选条件
        </span>
      </div>
    </el-card>

    <el-drawer v-model="showDrawer" title="事件详情" size="560px">
      <template v-if="selectedEvent">
        <div class="detail-summary">
          <div class="detail-request-line">
            <span class="method-badge">{{ selectedEvent.method }}</span>
            <span class="detail-url">{{ selectedEvent.url }}</span>
          </div>
          <div class="tag-row">
            <span class="badge info">{{ modeLabel(selectedEvent.mode) }}</span>
            <span v-if="selectedEvent.isMock" class="badge success">Mock</span>
            <span v-if="selectedEvent.forwarded" class="badge info">转发</span>
            <span v-if="selectedEvent.isRecording" class="badge">录制</span>
            <span v-if="selectedEvent.mode === 'mock_and_record'" class="badge warn">
              响应区为真实上游记录；客户端收到 Mock
            </span>
            <span v-if="selectedEvent.direction === 'callback'" class="badge">回调</span>
            <span v-if="selectedEvent.redacted" class="badge">已脱敏</span>
            <span v-else class="badge danger">raw 未脱敏</span>
            <span v-if="selectedEvent.requestBodyTruncated || selectedEvent.responseBodyTruncated" class="badge warn">已截断</span>
            <span v-if="selectedEvent.requestBodyOmitted || selectedEvent.responseBodyOmitted" class="badge danger">Body 已省略</span>
          </div>
          <dl class="detail-meta">
            <dt>时间</dt><dd>{{ formatTime(selectedEvent.createdAtMs) }}</dd>
            <dt>服务</dt><dd>{{ selectedEvent.serviceName }}（{{ selectedEvent.serviceId }}）</dd>
            <dt>Request ID</dt><dd><code>{{ selectedEvent.requestId }}</code></dd>
            <dt>场景</dt><dd>{{ selectedEvent.scenarioName || selectedEvent.scenarioId || "-" }}</dd>
            <dt>匹配规则</dt>
            <dd>
              <a
                v-if="selectedEvent.matchedRuleId"
                class="link"
                @click="jumpToRule(selectedEvent)"
              >
                {{ selectedEvent.matchedRuleName || selectedEvent.matchedRuleId }}
              </a>
              <span v-else>-</span>
              <span v-if="selectedEvent.matchedVariantId" class="muted">（变体 {{ selectedEvent.matchedVariantId }}）</span>
            </dd>
            <dt>匹配 / 未命中原因</dt>
            <dd>{{ selectedEvent.matchReason || selectedEvent.unmatchedReason || "-" }}</dd>
            <dt>响应来源</dt><dd>{{ selectedEvent.responseSource || "-" }}</dd>
            <dt>响应状态 / 耗时</dt>
            <dd>{{ selectedEvent.responseStatus ?? "-" }} · {{ selectedEvent.totalDurationMs }} ms</dd>
            <dt>上游</dt>
            <dd>
              <template v-if="selectedEvent.upstreamAddress">
                {{ selectedEvent.upstreamAddress }}
                <span v-if="selectedEvent.upstreamStatus !== null"> · 状态 {{ selectedEvent.upstreamStatus }}</span>
                <span v-if="selectedEvent.upstreamDurationMs !== null"> · {{ selectedEvent.upstreamDurationMs }} ms</span>
                <span v-if="selectedEvent.upstreamError" class="error-text"> · 错误：{{ selectedEvent.upstreamError }}</span>
              </template>
              <span v-else>-</span>
            </dd>
            <template v-if="selectedEvent.faultType">
              <dt>故障类型</dt><dd>{{ selectedEvent.faultType }}</dd>
            </template>
            <template v-if="selectedEvent.errorCode || selectedEvent.errorMessage">
              <dt>错误</dt>
              <dd class="error-text">
                {{ selectedEvent.errorCode || "" }} {{ selectedEvent.errorMessage || "" }}
              </dd>
            </template>
          </dl>
          <div class="drawer-actions">
            <el-button
              type="primary"
              :loading="convertingEventId === selectedEvent.id"
              :disabled="!selectedEvent.responseStatus"
              @click="createRuleFromEvent(selectedEvent, true)"
            >
              创建规则并跳转
            </el-button>
            <el-button
              :loading="convertingEventId === selectedEvent.id"
              :disabled="!selectedEvent.responseStatus"
              @click="createRuleFromEvent(selectedEvent, false)"
            >
              创建规则
            </el-button>
            <el-button :disabled="!selectedEvent.matchedRuleId" @click="jumpToRule(selectedEvent)">
              跳转到规则
            </el-button>
          </div>
        </div>

        <div class="detail-section">
          <div class="detail-header">
            <h3 class="detail-title">请求 Header（有序）</h3>
          </div>
          <div v-if="requestHeaders.length" class="header-table">
            <div v-for="(header, index) in requestHeaders" :key="index" class="header-row">
              <span class="header-key">{{ header.name }}</span>
              <span class="header-value">{{ header.value }}</span>
            </div>
          </div>
          <div v-else class="header-empty">无请求 Header</div>
        </div>

        <div class="detail-section">
          <div class="detail-header">
            <h3 class="detail-title">
              请求体
              <span class="badge">{{ bodyMetaLabel(selectedEvent.requestBodyCharset, selectedEvent.requestBodyEncoding) }}</span>
              <span v-if="selectedEvent.requestBodyTruncated" class="badge warn">已截断</span>
            </h3>
          </div>
          <div v-if="requestBodyOmitted(selectedEvent)" class="header-empty">请求体在采集时被省略（raw 模式或脱敏不安全）</div>
          <pre v-else-if="selectedEvent.requestBody !== null" class="code-block">{{ bodyDisplay(selectedEvent, "request") }}</pre>
          <div v-else class="header-empty">无请求体</div>
        </div>

        <div class="detail-section">
          <div class="detail-header">
            <h3 class="detail-title">响应 Header（有序）</h3>
          </div>
          <div v-if="responseHeaders.length" class="header-table">
            <div v-for="(header, index) in responseHeaders" :key="index" class="header-row">
              <span class="header-key">{{ header.name }}</span>
              <span class="header-value">{{ header.value }}</span>
            </div>
          </div>
          <div v-else class="header-empty">无响应 Header</div>
        </div>

        <div class="detail-section">
          <div class="detail-header">
            <h3 class="detail-title">
              响应体
              <span class="badge">{{ bodyMetaLabel(selectedEvent.responseBodyCharset, selectedEvent.responseBodyEncoding) }}</span>
              <span v-if="selectedEvent.responseBodyTruncated" class="badge warn">已截断</span>
            </h3>
          </div>
          <div v-if="responseBodyOmitted(selectedEvent)" class="header-empty">响应体在采集时被省略（raw 模式或脱敏不安全）</div>
          <pre v-else-if="selectedEvent.responseBody !== null" class="code-block">{{ bodyDisplay(selectedEvent, "response") }}</pre>
          <div v-else class="header-empty">无响应体</div>
        </div>
      </template>
    </el-drawer>
  </main>
</template>

<style scoped lang="scss">
.container {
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
  flex-wrap: wrap;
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

.runtime-stats {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  justify-content: flex-end;
}

.stat-chip {
  padding: 4px 10px;
  border-radius: 12px;
  background: #fff;
  color: #555;
  font-size: 12px;
  border: 1px solid #e8e8ed;
}

.stat-chip--warn {
  background: #fff7e6;
  border-color: #ffe2b3;
  color: #b26a00;
}

.toolbar {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 16px;
}

.toolbar .el-button {
  height: 40px;
  font-weight: 500;
}

.toolbar-spacer {
  flex: 1;
}

.result-count {
  font-size: 13px;
  color: #86868b;
}

.btn-icon {
  font-size: 16px;
  margin-right: 6px;
}

.filters {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  margin-bottom: 16px;
  align-items: center;
}

.table-card {
  border: none;
  border-radius: 16px;
  overflow: hidden;
}

.network-table {
  border-radius: 12px;
}

.network-table :deep(.el-table__header-wrapper) th {
  background: #f5f5f7 !important;
  font-weight: 600;
  color: #1d1d1f;
  font-size: 13px;
}

.network-table :deep(.el-table__row) {
  cursor: pointer;
  transition: background 0.2s ease;
}

.network-table :deep(.el-table__row:hover) {
  background: rgba(0, 113, 227, 0.04) !important;
}

.service-tag {
  display: inline-block;
  padding: 4px 10px;
  background: rgba(0, 113, 227, 0.1);
  color: #0071e3;
  border-radius: 6px;
  font-size: 12px;
  font-weight: 500;
}

.request-cell {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.method-badge {
  flex-shrink: 0;
  padding: 2px 6px;
  border-radius: 4px;
  background: #1d1d1f;
  color: #fff;
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  font-size: 11px;
  font-weight: 600;
}

.url-text {
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  font-size: 12px;
  color: #1d1d1f;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.match-cell {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.match-name {
  font-size: 12px;
  color: #1d1d1f;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.match-reason {
  font-size: 11px;
  color: #86868b;
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
}

.mono-text {
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  font-size: 12px;
  color: #555;
}

.badge {
  display: inline-block;
  padding: 3px 8px;
  background: #f5f5f7;
  color: #86868b;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 500;
  white-space: nowrap;
}

.badge.success {
  background: rgba(52, 199, 89, 0.12);
  color: #21a046;
}

.badge.info {
  background: rgba(0, 113, 227, 0.1);
  color: #0071e3;
}

.badge.warn {
  background: #fff7e6;
  color: #b26a00;
}

.badge.danger {
  background: rgba(255, 59, 48, 0.1);
  color: #ff3b30;
}

.action-buttons {
  display: flex;
  gap: 6px;
  justify-content: center;
}

.table-footer {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  padding: 16px 0 4px;
}

.empty-hint {
  font-size: 13px;
  color: #a1a1a6;
}

.detail-summary {
  margin-bottom: 20px;
}

.detail-request-line {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 10px;
}

.detail-url {
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  font-size: 13px;
  color: #1d1d1f;
  word-break: break-all;
}

.tag-row {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-bottom: 14px;
}

.detail-meta {
  display: grid;
  grid-template-columns: 120px 1fr;
  gap: 8px 12px;
  padding: 12px;
  border-radius: 10px;
  background: #f5f5f7;
  font-size: 12px;
  margin-bottom: 14px;
}

.detail-meta dt {
  color: #86868b;
}

.detail-meta dd {
  color: #1d1d1f;
  word-break: break-all;
}

.detail-meta code {
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  font-size: 11px;
}

.muted {
  color: #86868b;
}

.error-text {
  color: #ff3b30;
}

.link {
  color: #0071e3;
  cursor: pointer;
  text-decoration: underline;
}

.drawer-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.detail-section {
  margin-bottom: 24px;
}

.detail-header {
  margin-bottom: 10px;
}

.detail-title {
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
  margin: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.code-block {
  background: #1d1d1f;
  color: #f5f5f7;
  padding: 14px;
  border-radius: 10px;
  overflow: auto;
  max-height: 360px;
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-all;
}

.header-table {
  border: 1px solid #e8e8ed;
  border-radius: 10px;
  overflow: hidden;
}

.header-row {
  display: flex;
  gap: 12px;
  padding: 8px 12px;
  font-size: 12px;
  border-bottom: 1px solid #f0f0f5;
}

.header-row:last-child {
  border-bottom: none;
}

.header-key {
  flex-shrink: 0;
  min-width: 130px;
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  font-weight: 600;
  color: #1d1d1f;
  word-break: break-all;
}

.header-value {
  flex: 1;
  font-family: "SF Mono", Monaco, "Cascadia Code", monospace;
  color: #86868b;
  word-break: break-all;
}

.header-empty {
  padding: 14px;
  border: 1px dashed #d8d8de;
  border-radius: 10px;
  color: #a1a1a6;
  font-size: 12px;
  text-align: center;
}
</style>

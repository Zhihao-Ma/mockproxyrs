<script setup lang="ts">
/**
 * 服务配置编辑弹窗（M1 完整字段 + 前端简化的基础/高级两档布局）
 *
 * 基础区常显：服务名称 / 监听地址 / 目标地址（固定上游 URL，对齐旧版习惯）；
 * 高级区默认收起：服务 Key、完整上游类型（含 Nacos 服务发现）、Profile 与网络、
 * Nacos 注册、服务级脱敏。已有高级配置时自动展开，折叠时显示摘要 chip。
 */
import { computed, nextTick, reactive, ref, watch } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import { isRevisionConflict, updateService } from "@/api";
import type {
  BankProfileView,
  MockServiceDetail,
  NacosConnectionView,
  NacosRegisterConfig,
  RedactionConfig,
  UpstreamConfig,
  UpdateServiceInput,
} from "@/types";

const props = defineProps<{
  modelValue: boolean;
  service: MockServiceDetail;
  profiles: BankProfileView[];
  nacosConnections: NacosConnectionView[];
}>();

const emit = defineEmits<{
  (e: "update:modelValue", value: boolean): void;
  (e: "saved", service: MockServiceDetail): void;
}>();

const visible = computed({
  get: () => props.modelValue,
  set: (v: boolean) => emit("update:modelValue", v),
});

const saving = ref(false);
/** 打开弹窗时捕获的 service revision：用于检测弹窗打开期间的外部更新 */
const baseRevision = ref(0);
/** 高级设置是否展开（打开时根据是否有高级配置决定默认值） */
const advancedOpen = ref(false);
const advancedPanelRef = ref<HTMLElement | null>(null);

const TARGET_HISTORY_LIMIT = 10;

function targetHistoryKey(serviceId: string) {
  return `mockproxyrs:target-history:${serviceId}`;
}

function loadTargetHistory(serviceId: string): string[] {
  try {
    const raw = JSON.parse(localStorage.getItem(targetHistoryKey(serviceId)) || "[]");
    return Array.isArray(raw)
      ? raw.filter((v): v is string => typeof v === "string")
      : [];
  } catch {
    return [];
  }
}

function saveTargetHistory(serviceId: string, list: string[]) {
  try {
    localStorage.setItem(
      targetHistoryKey(serviceId),
      JSON.stringify(list.slice(0, TARGET_HISTORY_LIMIT)),
    );
  } catch {
    // localStorage 不可用时忽略历史记录
  }
}

function recordTargetHistory(serviceId: string, url: string) {
  const value = url.trim();
  if (!serviceId || !value) return;
  const list = loadTargetHistory(serviceId).filter((u) => u !== value);
  list.unshift(value);
  saveTargetHistory(serviceId, list);
}

/** el-autocomplete 下拉建议回调缓存，用于删除历史项后即时刷新 */
let lastTargetSuggestCb: ((items: { value: string }[]) => void) | null = null;

function queryTargetHistory(_query: string, cb: (items: { value: string }[]) => void) {
  const list = loadTargetHistory(props.service.id);
  lastTargetSuggestCb = cb;
  cb(list.map((value) => ({ value })));
}

function removeTargetHistory(url: string) {
  const list = loadTargetHistory(props.service.id).filter((u) => u !== url);
  saveTargetHistory(props.service.id, list);
  lastTargetSuggestCb?.(list.map((value) => ({ value })));
}

interface ServiceFormState {
  key: string;
  name: string;
  listenAddr: string;
  upstreamType: "none" | "fixed" | "nacos";
  upstreamUrl: string;
  upstreamConnectionId: string;
  upstreamServiceName: string;
  upstreamNamespace: string;
  upstreamGroup: string;
  upstreamHealthyOnly: boolean;
  upstreamCacheTtlMs: number;
  profileId: string;
  tlsVerify: boolean;
  connectTimeoutMs: number;
  readTimeoutMs: number;
  nacosRegisterEnabled: boolean;
  nacosRegisterConnectionId: string;
  nacosRegisterServiceName: string;
  nacosRegisterNamespace: string;
  nacosRegisterGroup: string;
  nacosRegisterAdvertiseIp: string;
  nacosRegisterMetadataText: string;
  nacosRegisterAllowSharedTarget: boolean;
  redactionEnabled: boolean;
  redactionHeadersText: string;
  redactionBodyJsonPathsText: string;
  redactionBodyRegexesText: string;
  redactionRawMode: boolean;
}

const form = reactive<ServiceFormState>(blankForm());

function blankForm(): ServiceFormState {
  return {
    key: "",
    name: "",
    listenAddr: "",
    upstreamType: "none",
    upstreamUrl: "",
    upstreamConnectionId: "",
    upstreamServiceName: "",
    upstreamNamespace: "",
    upstreamGroup: "",
    upstreamHealthyOnly: true,
    upstreamCacheTtlMs: 5000,
    profileId: "",
    tlsVerify: true,
    connectTimeoutMs: 5000,
    readTimeoutMs: 30000,
    nacosRegisterEnabled: false,
    nacosRegisterConnectionId: "",
    nacosRegisterServiceName: "",
    nacosRegisterNamespace: "",
    nacosRegisterGroup: "",
    nacosRegisterAdvertiseIp: "",
    nacosRegisterMetadataText: "",
    nacosRegisterAllowSharedTarget: false,
    redactionEnabled: false,
    redactionHeadersText: "",
    redactionBodyJsonPathsText: "",
    redactionBodyRegexesText: "",
    redactionRawMode: false,
  };
}

function metadataToText(meta: Record<string, string> | null | undefined): string {
  return Object.entries(meta ?? {})
    .map(([k, v]) => `${k}=${v}`)
    .join("\n");
}

function parseMetadataText(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const idx = trimmed.indexOf("=");
    if (idx <= 0) continue;
    out[trimmed.slice(0, idx).trim()] = trimmed.slice(idx + 1).trim();
  }
  return out;
}

function splitLines(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

function splitList(text: string): string[] {
  return text
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

function loadForm(service: MockServiceDetail) {
  baseRevision.value = service.revision;
  Object.assign(form, blankForm());
  form.key = service.key;
  form.name = service.name;
  form.listenAddr = service.listenAddr;
  form.profileId = service.profileId ?? "";
  form.tlsVerify = service.tlsVerify;
  form.connectTimeoutMs = service.connectTimeoutMs;
  form.readTimeoutMs = service.readTimeoutMs;

  const upstream = service.upstream;
  if (upstream.type === "fixed") {
    form.upstreamType = "fixed";
    form.upstreamUrl = upstream.url;
  } else if (upstream.type === "nacos") {
    form.upstreamType = "nacos";
    form.upstreamConnectionId = upstream.connectionId;
    form.upstreamServiceName = upstream.serviceName;
    form.upstreamNamespace = upstream.namespace ?? "";
    form.upstreamGroup = upstream.group ?? "";
    form.upstreamHealthyOnly = upstream.healthyOnly;
    form.upstreamCacheTtlMs = upstream.cacheTtlMs;
  } else {
    form.upstreamType = "none";
  }

  const reg = service.nacosRegister;
  if (reg) {
    form.nacosRegisterEnabled = reg.enabled;
    form.nacosRegisterConnectionId = reg.connectionId;
    form.nacosRegisterServiceName = reg.serviceName;
    form.nacosRegisterNamespace = reg.namespace ?? "";
    form.nacosRegisterGroup = reg.group ?? "";
    form.nacosRegisterAdvertiseIp = reg.advertiseIp;
    form.nacosRegisterMetadataText = metadataToText(reg.metadata);
    form.nacosRegisterAllowSharedTarget = reg.allowSharedTarget;
  }

  const red = service.redaction;
  if (red) {
    form.redactionEnabled = true;
    form.redactionHeadersText = (red.headers ?? []).join(",");
    form.redactionBodyJsonPathsText = red.bodyJsonPaths.join("\n");
    form.redactionBodyRegexesText = red.bodyRegexes.join("\n");
    form.redactionRawMode = red.rawMode === true;
  }
}

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      loadForm(props.service);
      // 纯前端服务（无高级配置）默认收起；已有 Nacos/Profile/脱敏等高级配置时自动展开
      advancedOpen.value = hasAdvancedConfig.value;
    }
  },
  { immediate: true },
);

const selectedProfile = computed(() =>
  props.profiles.find((p) => p.id === form.profileId) ?? null,
);

/**
 * 基础区「目标地址」视图：
 * - 留空 = 仅 Mock（upstream none）
 * - 填 URL = 固定上游（upstream fixed）
 * - Nacos 服务发现时禁用并由高级区管理（保留已填 URL，切回固定时恢复）
 */
const targetAddress = computed<string>({
  get: () => (form.upstreamType === "fixed" ? form.upstreamUrl : ""),
  set: (value: string) => {
    if (form.upstreamType === "nacos") return;
    form.upstreamUrl = value;
    form.upstreamType = value.trim() ? "fixed" : "none";
  },
});

/** 折叠态摘要：当前已配置的高级项（只列偏离默认/需要后端能力的功能） */
const advancedSummary = computed<string[]>(() => {
  const items: string[] = [];
  if (form.upstreamType === "nacos") items.push("Nacos 上游");
  if (form.profileId) items.push("Profile");
  if (!form.tlsVerify) items.push("TLS 校验关闭");
  if (form.connectTimeoutMs !== 5000 || form.readTimeoutMs !== 30000) {
    items.push("自定义超时");
  }
  if (form.nacosRegisterEnabled) items.push("Nacos 注册");
  if (form.redactionEnabled) items.push("脱敏覆盖");
  return items;
});

const hasAdvancedConfig = computed(() => advancedSummary.value.length > 0);

async function expandAdvanced() {
  if (!advancedOpen.value) advancedOpen.value = true;
  await nextTick();
  advancedPanelRef.value?.scrollIntoView({ block: "start", behavior: "smooth" });
}

function toggleAdvanced() {
  advancedOpen.value = !advancedOpen.value;
  if (advancedOpen.value) {
    void nextTick(() =>
      advancedPanelRef.value?.scrollIntoView({ block: "start", behavior: "smooth" }),
    );
  }
}

const showSharedTargetWarning = computed(
  () => form.nacosRegisterEnabled && form.nacosRegisterAllowSharedTarget,
);

function trimOrNull(value: string): string | null {
  const v = value.trim();
  return v ? v : null;
}

function buildUpstream(): UpstreamConfig {
  if (form.upstreamType === "fixed") {
    return { type: "fixed", url: form.upstreamUrl.trim() };
  }
  if (form.upstreamType === "nacos") {
    return {
      type: "nacos",
      connectionId: form.upstreamConnectionId,
      serviceName: form.upstreamServiceName.trim(),
      namespace: trimOrNull(form.upstreamNamespace),
      group: trimOrNull(form.upstreamGroup),
      healthyOnly: form.upstreamHealthyOnly,
      cacheTtlMs: form.upstreamCacheTtlMs,
    };
  }
  return { type: "none" };
}

function buildNacosRegister(): NacosRegisterConfig {
  return {
    enabled: true,
    connectionId: form.nacosRegisterConnectionId,
    serviceName: form.nacosRegisterServiceName.trim(),
    namespace: trimOrNull(form.nacosRegisterNamespace),
    group: trimOrNull(form.nacosRegisterGroup),
    advertiseIp: form.nacosRegisterAdvertiseIp.trim(),
    metadata: parseMetadataText(form.nacosRegisterMetadataText),
    allowSharedTarget: form.nacosRegisterAllowSharedTarget,
  };
}

function buildRedaction(): RedactionConfig {
  const headers = splitList(form.redactionHeadersText);
  return {
    headers: headers.length ? headers : null,
    bodyJsonPaths: splitLines(form.redactionBodyJsonPathsText),
    bodyRegexes: splitLines(form.redactionBodyRegexesText),
    rawMode: form.redactionRawMode,
  };
}

interface FormValidationFailure {
  message: string;
  /** 出错字段位于高级设置内：保存失败时应自动展开并定位 */
  advanced?: boolean;
}

function validateForm(): FormValidationFailure | null {
  if (!form.key.trim()) return { message: "服务 Key 不能为空", advanced: true };
  if (!form.name.trim()) return { message: "服务名称不能为空" };
  if (!form.listenAddr.trim()) return { message: "监听地址不能为空" };
  if (
    !Number.isFinite(form.connectTimeoutMs) ||
    form.connectTimeoutMs < 100 ||
    form.connectTimeoutMs > 600000
  ) {
    return { message: "连接超时必须在 100~600000 ms 之间", advanced: true };
  }
  if (
    !Number.isFinite(form.readTimeoutMs) ||
    form.readTimeoutMs < 100 ||
    form.readTimeoutMs > 3600000
  ) {
    return { message: "读取超时必须在 100~3600000 ms 之间", advanced: true };
  }
  if (form.upstreamType === "fixed" && !form.upstreamUrl.trim()) {
    return { message: "固定上游地址不能为空" };
  }
  if (form.upstreamType === "nacos") {
    if (!form.upstreamConnectionId) {
      return { message: "请选择 Nacos 连接", advanced: true };
    }
    if (!form.upstreamServiceName.trim()) {
      return { message: "请填写 Nacos 上游服务名", advanced: true };
    }
    if (form.upstreamCacheTtlMs < 0) {
      return { message: "服务发现缓存 TTL 不能为负数", advanced: true };
    }
  }
  if (form.nacosRegisterEnabled) {
    if (!form.nacosRegisterConnectionId) {
      return { message: "请选择 Nacos 注册连接", advanced: true };
    }
    if (!form.nacosRegisterServiceName.trim()) {
      return { message: "请填写 Nacos 注册服务名", advanced: true };
    }
    if (!form.nacosRegisterAdvertiseIp.trim()) {
      return { message: "请填写注册广播 IP", advanced: true };
    }
  }
  if (form.redactionEnabled) {
    for (const path of splitLines(form.redactionBodyJsonPathsText)) {
      if (!path.startsWith("$.")) {
        return { message: `JSON 路径必须以 $. 开头: ${path}`, advanced: true };
      }
    }
    for (const line of splitLines(form.redactionBodyRegexesText)) {
      const pattern = line.split("=>")[0];
      try {
        new RegExp(pattern);
      } catch {
        return { message: `脱敏正则非法: ${pattern}`, advanced: true };
      }
    }
  }
  return null;
}

async function handleSave() {
  const validation = validateForm();
  if (validation) {
    if (validation.advanced && !advancedOpen.value) {
      await expandAdvanced();
    }
    ElMessage({ message: validation.message, type: "warning" });
    return;
  }
  if (showSharedTargetWarning.value) {
    try {
      await ElMessageBox.confirm(
        "已开启「允许共享默认目标」：可能把多个 Mock 服务登记到同一个 Nacos 实例或共享上游目标，请确认这是预期行为。",
        "共享目标强警示",
        { confirmButtonText: "确认继续", cancelButtonText: "取消", type: "warning" },
      );
    } catch {
      return;
    }
  }

  const patch: UpdateServiceInput = {
    key: form.key.trim(),
    name: form.name.trim(),
    listenAddr: form.listenAddr.trim(),
    upstream: buildUpstream(),
    tlsVerify: form.tlsVerify,
    connectTimeoutMs: form.connectTimeoutMs,
    readTimeoutMs: form.readTimeoutMs,
    expectedRevision: baseRevision.value,
  };
  if (form.profileId) {
    patch.profileId = form.profileId;
  } else {
    patch.clearProfile = true;
  }
  if (form.nacosRegisterEnabled) {
    patch.nacosRegister = buildNacosRegister();
  } else {
    patch.clearNacosRegister = true;
  }
  if (form.redactionEnabled) {
    patch.redaction = buildRedaction();
  } else {
    patch.clearRedaction = true;
  }

  saving.value = true;
  try {
    const saved = await updateService(props.service.id, patch);
    if (form.upstreamType === "fixed") {
      recordTargetHistory(props.service.id, form.upstreamUrl);
    }
    ElMessage({ message: "服务配置已保存", type: "success" });
    emit("saved", saved);
    visible.value = false;
  } catch (error) {
    if (isRevisionConflict(error)) {
      visible.value = false;
    }
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <el-dialog
    v-model="visible"
    title="编辑服务配置"
    width="760px"
    append-to-body
    class="service-edit-dialog"
  >
    <div class="service-edit-body">
      <!-- 基础区：对齐旧版（服务名称 / 监听地址 / 目标地址），前端日常只改这里 -->
      <div class="section-title">基础信息</div>
      <el-form label-position="top" class="edit-form">
        <el-row :gutter="16">
          <el-col :span="8">
            <el-form-item label="服务名称">
              <el-input v-model="form.name" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="监听地址">
              <el-input v-model="form.listenAddr" placeholder="127.0.0.1:8080" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="目标地址">
              <el-autocomplete
                v-model="targetAddress"
                :fetch-suggestions="queryTargetHistory"
                trigger-on-focus
                clearable
                :disabled="form.upstreamType === 'nacos'"
                :placeholder="
                  form.upstreamType === 'nacos'
                    ? '由 Nacos 服务发现提供'
                    : '输入目标地址，或从历史中选择'
                "
              >
                <template #default="{ item }">
                  <div class="history-item">
                    <span class="history-item__url">{{ item.value }}</span>
                    <span
                      class="history-item__del"
                      title="删除该历史记录"
                      @click.stop="removeTargetHistory(item.value)"
                    >
                      ✕
                    </span>
                  </div>
                </template>
              </el-autocomplete>
              <div class="field-hint">
                <template v-if="form.upstreamType === 'nacos'">
                  当前使用高级设置中的 Nacos 服务发现上游
                </template>
                <template v-else>留空 = 仅 Mock；填写 = 转发到该固定地址</template>
              </div>
            </el-form-item>
          </el-col>
        </el-row>
      </el-form>

      <!-- 折叠态摘要：已有高级配置时提示并可一键展开 -->
      <div
        v-if="!advancedOpen && advancedSummary.length > 0"
        class="advanced-summary"
      >
        <span class="advanced-summary__label">已配置高级项：</span>
        <button
          v-for="label in advancedSummary"
          :key="label"
          type="button"
          class="advanced-chip"
          @click="expandAdvanced"
        >
          {{ label }}
        </button>
      </div>

      <!-- 高级设置：默认收起；已有高级配置或保存校验命中隐藏字段时自动展开 -->
      <div v-if="advancedOpen" ref="advancedPanelRef" class="advanced-panel">
        <div class="advanced-panel__header">
          <span>高级设置</span>
          <button
            type="button"
            class="advanced-panel__collapse"
            @click="advancedOpen = false"
          >
            收起 ▴
          </button>
        </div>

        <div class="section-title">服务 Key（稳定业务键，全局唯一）</div>
        <el-form label-position="top" class="edit-form">
          <el-row :gutter="16">
            <el-col :span="12">
              <el-form-item label="服务 Key">
                <el-input v-model="form.key" placeholder="自动由名称生成" />
              </el-form-item>
            </el-col>
          </el-row>
          <div class="field-hint">
            用于导入导出、Nacos 注册与 MCP 引用；前端本地联调一般无需修改。
          </div>
        </el-form>

        <div class="section-title">上游配置（Upstream）</div>
        <el-form label-position="top" class="edit-form">
          <el-row :gutter="16">
            <el-col :span="8">
              <el-form-item label="上游类型">
                <el-select v-model="form.upstreamType">
                  <el-option label="无上游（仅 Mock）" value="none" />
                  <el-option label="固定 URL" value="fixed" />
                  <el-option label="Nacos 服务发现" value="nacos" />
                </el-select>
              </el-form-item>
            </el-col>
            <el-col v-if="form.upstreamType === 'fixed'" :span="16">
              <el-form-item label="固定上游地址">
                <div class="field-hint">
                  与基础区「目标地址」为同一字段，可直接在基础区编辑。
                </div>
              </el-form-item>
            </el-col>
            <el-col v-else-if="form.upstreamType === 'none'" :span="16">
              <el-form-item label="说明">
                <div class="field-hint">不转发上游，命中规则时返回 Mock，未命中返回未匹配错误。</div>
              </el-form-item>
            </el-col>
          </el-row>
          <template v-if="form.upstreamType === 'nacos'">
            <el-row :gutter="16">
              <el-col :span="8">
                <el-form-item label="Nacos 连接">
                  <el-select v-model="form.upstreamConnectionId" placeholder="选择连接">
                    <el-option
                      v-for="conn in nacosConnections"
                      :key="conn.id"
                      :label="`${conn.name} (${conn.serverAddr})`"
                      :value="conn.id"
                    />
                  </el-select>
                </el-form-item>
              </el-col>
              <el-col :span="8">
                <el-form-item label="服务名 serviceName">
                  <el-input v-model="form.upstreamServiceName" placeholder="服务提供方注册名" />
                </el-form-item>
              </el-col>
              <el-col :span="4">
                <el-form-item label="Namespace（可选）">
                  <el-input v-model="form.upstreamNamespace" placeholder="默认连接值" />
                </el-form-item>
              </el-col>
              <el-col :span="4">
                <el-form-item label="Group（可选）">
                  <el-input v-model="form.upstreamGroup" placeholder="默认连接值" />
                </el-form-item>
              </el-col>
            </el-row>
            <el-row :gutter="16">
              <el-col :span="8">
                <el-form-item label="仅健康实例">
                  <el-switch v-model="form.upstreamHealthyOnly" />
                </el-form-item>
              </el-col>
              <el-col :span="8">
                <el-form-item label="发现缓存 TTL（ms）">
                  <el-input-number
                    v-model="form.upstreamCacheTtlMs"
                    :min="0"
                    :max="600000"
                    :step="500"
                    controls-position="right"
                  />
                </el-form-item>
              </el-col>
            </el-row>
          </template>
        </el-form>

        <div class="section-title">Profile 与网络高级项</div>
        <el-form label-position="top" class="edit-form">
          <el-row :gutter="16">
            <el-col :span="12">
              <el-form-item label="银行 Profile（可选）">
                <el-select v-model="form.profileId" clearable placeholder="不绑定 Profile">
                  <el-option
                    v-for="profile in profiles"
                    :key="profile.id"
                    :label="`${profile.name} (${profile.key})`"
                    :value="profile.id"
                  />
                </el-select>
                <div v-if="selectedProfile" class="field-hint">
                  默认响应 charset 回退：{{ selectedProfile.defaultCharset }}
                </div>
              </el-form-item>
            </el-col>
            <el-col :span="4">
              <el-form-item label="TLS 校验">
                <el-switch v-model="form.tlsVerify" />
              </el-form-item>
            </el-col>
            <el-col :span="4">
              <el-form-item label="连接超时（ms）">
                <el-input-number
                  v-model="form.connectTimeoutMs"
                  :min="100"
                  :max="600000"
                  :step="500"
                  controls-position="right"
                />
              </el-form-item>
            </el-col>
            <el-col :span="4">
              <el-form-item label="读取超时（ms）">
                <el-input-number
                  v-model="form.readTimeoutMs"
                  :min="100"
                  :max="3600000"
                  :step="1000"
                  controls-position="right"
                />
              </el-form-item>
            </el-col>
          </el-row>
        </el-form>

        <div class="section-title">Nacos 注册（默认关闭）</div>
        <el-form label-position="top" class="edit-form">
          <el-form-item>
            <div class="switch-row">
              <el-switch v-model="form.nacosRegisterEnabled" />
              <span>将本 Mock 服务注册到 Nacos 服务中心</span>
            </div>
          </el-form-item>
          <template v-if="form.nacosRegisterEnabled">
            <el-row :gutter="16">
              <el-col :span="8">
                <el-form-item label="Nacos 连接">
                  <el-select v-model="form.nacosRegisterConnectionId" placeholder="选择连接">
                    <el-option
                      v-for="conn in nacosConnections"
                      :key="conn.id"
                      :label="`${conn.name} (${conn.serverAddr})`"
                      :value="conn.id"
                    />
                  </el-select>
                </el-form-item>
              </el-col>
              <el-col :span="8">
                <el-form-item label="注册服务名">
                  <el-input
                    v-model="form.nacosRegisterServiceName"
                    placeholder="本服务在 Nacos 中的服务名"
                  />
                </el-form-item>
              </el-col>
              <el-col :span="8">
                <el-form-item label="广播 IP（advertiseIp）">
                  <el-input
                    v-model="form.nacosRegisterAdvertiseIp"
                    placeholder="例如 127.0.0.1"
                  />
                </el-form-item>
              </el-col>
            </el-row>
            <el-row :gutter="16">
              <el-col :span="8">
                <el-form-item label="Namespace（可选）">
                  <el-input v-model="form.nacosRegisterNamespace" />
                </el-form-item>
              </el-col>
              <el-col :span="8">
                <el-form-item label="Group（可选）">
                  <el-input v-model="form.nacosRegisterGroup" />
                </el-form-item>
              </el-col>
              <el-col :span="8">
                <el-form-item label="允许共享默认目标">
                  <el-switch v-model="form.nacosRegisterAllowSharedTarget" />
                </el-form-item>
              </el-col>
            </el-row>
            <el-form-item label="Metadata（每行 key=value）">
              <el-input
                v-model="form.nacosRegisterMetadataText"
                type="textarea"
                :rows="2"
                placeholder="mockproxy=true"
              />
            </el-form-item>
            <div v-if="showSharedTargetWarning" class="warn-banner">
              强警示：已开启「允许共享默认目标」，保存前会再次确认，请谨慎使用。
            </div>
          </template>
        </el-form>

        <div class="section-title">服务级脱敏覆盖（可选，只追加不削弱全局）</div>
        <el-form label-position="top" class="edit-form">
          <el-form-item>
            <div class="switch-row">
              <el-switch v-model="form.redactionEnabled" />
              <span>覆盖全局脱敏配置</span>
            </div>
          </el-form-item>
          <template v-if="form.redactionEnabled">
            <el-form-item label="敏感 Header（逗号或换行分隔）">
              <el-input
                v-model="form.redactionHeadersText"
                placeholder="authorization, cookie"
              />
            </el-form-item>
            <el-row :gutter="16">
              <el-col :span="12">
                <el-form-item label="Body JSON 路径（每行一个，以 $. 开头）">
                  <el-input
                    v-model="form.redactionBodyJsonPathsText"
                    type="textarea"
                    :rows="2"
                    placeholder="$.data.password"
                  />
                </el-form-item>
              </el-col>
              <el-col :span="12">
                <el-form-item label="Body 正则（每行一个，可写 正则=>替换）">
                  <el-input
                    v-model="form.redactionBodyRegexesText"
                    type="textarea"
                    :rows="2"
                    placeholder="\d{16}=>***"
                  />
                </el-form-item>
              </el-col>
            </el-row>
            <el-form-item>
              <div class="switch-row">
                <el-switch v-model="form.redactionRawMode" />
                <span>Raw 模式（保留完整 body，仅用于受控排障）</span>
              </div>
            </el-form-item>
          </template>
        </el-form>
      </div>
    </div>

    <template #footer>
      <div class="dialog-footer">
        <el-button
          text
          type="primary"
          class="advanced-toggle"
          @click="toggleAdvanced"
        >
          {{
            advancedOpen
              ? "收起高级设置 ▴"
              : `高级设置${advancedSummary.length ? ` (${advancedSummary.length})` : ""} ▾`
          }}
        </el-button>
        <div class="dialog-footer__actions">
          <el-button @click="visible = false">取消</el-button>
          <el-button type="primary" :loading="saving" @click="handleSave">保存</el-button>
        </div>
      </div>
    </template>
  </el-dialog>
</template>

<style scoped>
.service-edit-body {
  max-height: 68vh;
  overflow-y: auto;
  padding-right: 4px;
}

.section-title {
  font-size: 13px;
  font-weight: 600;
  color: #1d1d1f;
  padding: 12px 0 8px;
  border-bottom: 1px solid #f0f0f5;
  margin-bottom: 12px;
}

.section-title:first-child {
  padding-top: 0;
}

.edit-form :deep(.el-form-item) {
  margin-bottom: 14px;
}

.edit-form :deep(.el-form-item__label) {
  font-weight: 500;
  color: #86868b;
  padding-bottom: 4px;
  font-size: 12px;
}

.field-hint {
  font-size: 12px;
  color: #86868b;
  margin-top: 4px;
}

.switch-row {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 13px;
  color: #1d1d1f;
}

.warn-banner {
  padding: 8px 12px;
  border-radius: 8px;
  background: #fff7e6;
  border: 1px solid #ffe2b3;
  color: #b26a00;
  font-size: 12px;
  margin-bottom: 8px;
}

/* 高级设置折叠摘要与面板 */
.advanced-summary {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  padding: 10px 12px;
  margin-top: 4px;
  background: #f7f7fa;
  border-radius: 8px;
}

.advanced-summary__label {
  font-size: 12px;
  color: #86868b;
}

.advanced-chip {
  border: 1px solid #d9d9e3;
  background: #fff;
  color: #1d1d1f;
  font-size: 12px;
  padding: 2px 8px;
  border-radius: 999px;
  cursor: pointer;
}

.advanced-chip:hover {
  border-color: #409eff;
  color: #409eff;
}

.advanced-panel {
  margin-top: 12px;
  padding: 12px 12px 2px;
  border: 1px solid #ececf2;
  border-radius: 10px;
  background: #fafafc;
}

.advanced-panel__header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 13px;
  font-weight: 600;
  color: #1d1d1f;
  margin-bottom: 4px;
}

.advanced-panel__collapse {
  border: none;
  background: transparent;
  color: #409eff;
  font-size: 12px;
  cursor: pointer;
  padding: 0;
}

.history-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
}

.history-item__url {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.history-item__del {
  color: #86868b;
  font-size: 12px;
  padding: 0 2px;
  cursor: pointer;
}

.history-item__del:hover {
  color: #f56c6c;
}

.dialog-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.dialog-footer__actions {
  display: flex;
  gap: 12px;
}

.dialog-footer__actions .el-button {
  min-width: 88px;
  height: 40px;
}

.advanced-toggle {
  padding-left: 0;
}
</style>

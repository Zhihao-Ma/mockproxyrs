<script setup lang="ts">
/**
 * 结构化响应编辑器（默认响应与响应变体共用）
 *
 * 编辑 MockResponseSpec：kind（static/script）、status、headers（有序、允许重复）、
 * contentType、charset、bodyEncoding、body。
 */
import { computed } from "vue";
import CodeEditor from "@/components/CodeEditor.vue";
import { validateScript } from "@/api";
import type { Charset, HeaderEntry, MockResponseSpec, ResponseKind } from "@/types";
import {
  CHARSET_OPTIONS,
  effectiveContentType,
  resolveCharset,
  validateHeaders,
  validateResponseSpec,
} from "@/utils/response";
import * as prettier from "prettier/standalone";
import * as parserBabel from "prettier/plugins/babel";
import * as estree from "prettier/plugins/estree";

const props = withDefaults(
  defineProps<{
    modelValue: MockResponseSpec;
    /** 当前服务所属 Profile 的默认 charset（用于推导有效 charset） */
    profileDefaultCharset?: Charset | null;
    /** 是否显示 kind 切换（默认响应与变体都显示） */
    showKindToggle?: boolean;
    /** JS 脚本帮助弹窗回调 */
    scriptHelp?: () => void;
  }>(),
  {
    profileDefaultCharset: null,
    showKindToggle: true,
    scriptHelp: undefined,
  },
);

const emit = defineEmits<{
  (e: "update:modelValue", value: MockResponseSpec): void;
  (e: "commit"): void;
}>();

function patch(partial: Partial<MockResponseSpec>) {
  emit("update:modelValue", {
    ...props.modelValue,
    ...partial,
    headers: (partial.headers ?? props.modelValue.headers).map((h) => ({
      name: h.name,
      value: h.value,
    })),
  });
}

function commit() {
  emit("commit");
}

// ==================== 响应类型 ====================

function onKindChange(value: string | number | boolean | undefined) {
  const kind: ResponseKind = value === "script" ? "script" : "static";
  if (kind === props.modelValue.kind) return;
  patch({ kind });
  commit();
}

// ==================== 状态码 / 头 / 内容类型 ====================

function onStatusChange(value: number | undefined) {
  const status = typeof value === "number" && Number.isFinite(value) ? value : 200;
  patch({ status });
  commit();
}

function setHeader(index: number, field: keyof HeaderEntry, value: string) {
  const headers = props.modelValue.headers.map((h, i) =>
    i === index ? { ...h, [field]: value } : { ...h },
  );
  patch({ headers });
}

function addHeader() {
  patch({ headers: [...props.modelValue.headers, { name: "", value: "" }] });
}

function removeHeader(index: number) {
  const headers = props.modelValue.headers
    .filter((_, i) => i !== index)
    .map((h) => ({ ...h }));
  patch({ headers });
  commit();
}

function onContentTypeChange(value: string) {
  patch({ contentType: value.trim() === "" ? null : value });
}

function onCharsetChange(value: string) {
  const charset: Charset | null =
    value === "utf-8" || value === "gbk" || value === "gb18030" ? value : null;
  patch({ charset });
  commit();
}

function onBodyEncodingChange(value: string | number | boolean | undefined) {
  const bodyEncoding = value === "base64" ? "base64" : "text";
  if (bodyEncoding === props.modelValue.bodyEncoding) return;
  patch({ bodyEncoding });
  commit();
}

function onBodyChange(body: string) {
  patch({ body });
}

// ==================== 校验与推导展示 ====================

const headerValidation = computed(() => validateHeaders(props.modelValue));
const charsetResolution = computed(() =>
  resolveCharset(props.modelValue, props.profileDefaultCharset),
);
const specError = computed(() =>
  validateResponseSpec(props.modelValue, props.profileDefaultCharset),
);

const effectiveCharsetText = computed(() => {
  const r = charsetResolution.value;
  const source = r.fromContentType
    ? "Content-Type"
    : props.modelValue.charset
      ? "显式设置"
      : props.profileDefaultCharset
        ? "Profile 默认"
        : "默认";
  return `${r.effective}（${source}）`;
});

const effectiveContentTypeText = computed(() =>
  effectiveContentType(props.modelValue, props.profileDefaultCharset),
);

const bodyPlaceholder = computed(() =>
  props.modelValue.kind === "script"
    ? "return { code: 0, data: request.query };"
    : '{"code": 200, "data": {}}',
);

// ==================== Body 编辑器辅助 ====================

function formatJsonString(source: string): Promise<string> {
  return Promise.resolve(JSON.stringify(JSON.parse(source), null, 4));
}

function formatScriptString(source: string): Promise<string> {
  return prettier
    .format(source, {
      parser: "babel",
      plugins: [parserBabel, estree],
      semi: false,
      singleQuote: false,
      printWidth: 80,
      tabWidth: 2,
    })
    .catch(() => source);
}

function validateScriptString(source: string): Promise<void> {
  return validateScript(source);
}
</script>

<template>
  <div class="resp-editor">
    <div class="resp-row">
      <div v-if="showKindToggle" class="resp-field resp-field-kind">
        <label class="resp-label">响应类型</label>
        <el-radio-group
          :model-value="modelValue.kind"
          size="small"
          @change="onKindChange"
        >
          <el-radio-button value="static">静态</el-radio-button>
          <el-radio-button value="script">JS 脚本</el-radio-button>
        </el-radio-group>
      </div>
      <div class="resp-field resp-field-status">
        <label class="resp-label">状态码</label>
        <el-input-number
          :model-value="modelValue.status"
          :min="200"
          :max="599"
          :step="1"
          controls-position="right"
          @update:model-value="onStatusChange"
        />
      </div>
      <div class="resp-field resp-field-encoding">
        <label class="resp-label">Body 编码</label>
        <el-radio-group
          :model-value="modelValue.bodyEncoding"
          size="small"
          @change="onBodyEncodingChange"
        >
          <el-radio-button value="text">文本</el-radio-button>
          <el-radio-button value="base64">Base64</el-radio-button>
        </el-radio-group>
      </div>
      <div class="resp-field resp-field-charset">
        <label class="resp-label">字符集</label>
        <el-select
          :model-value="modelValue.charset ?? ''"
          placeholder="自动推导"
          style="width: 140px"
          @change="onCharsetChange"
        >
          <el-option label="自动推导" value="" />
          <el-option
            v-for="opt in CHARSET_OPTIONS"
            :key="opt.value"
            :label="opt.label"
            :value="opt.value"
          />
        </el-select>
      </div>
    </div>

    <div class="resp-row">
      <div class="resp-field resp-field-ct">
        <label class="resp-label">Content-Type（可选）</label>
        <el-input
          :model-value="modelValue.contentType ?? ''"
          placeholder="留空使用 application/json;charset=..."
          clearable
          @update:model-value="onContentTypeChange"
          @blur="commit"
        />
      </div>
      <div class="resp-effective">
        <div>有效 charset：<b>{{ effectiveCharsetText }}</b></div>
        <div>有效 Content-Type：<code>{{ effectiveContentTypeText }}</code></div>
      </div>
    </div>

    <div class="resp-field">
      <div class="resp-headers-head">
        <label class="resp-label">响应头（有序，可重复，如多个 Set-Cookie）</label>
        <el-button size="small" @click="addHeader">添加 Header</el-button>
      </div>
      <div v-if="modelValue.headers.length" class="resp-headers">
        <div
          v-for="(header, index) in modelValue.headers"
          :key="index"
          class="resp-header-row"
        >
          <div class="resp-header-inputs">
            <el-input
              :model-value="header.name"
              placeholder="Header 名称"
              @update:model-value="(val: string) => setHeader(index, 'name', val)"
              @blur="commit"
            />
            <el-input
              :model-value="header.value"
              placeholder="Header 值"
              @update:model-value="(val: string) => setHeader(index, 'value', val)"
              @blur="commit"
            />
            <el-button text type="danger" @click="removeHeader(index)">删除</el-button>
          </div>
          <div v-if="headerValidation.rowErrors[index]" class="resp-error">
            {{ headerValidation.rowErrors[index] }}
          </div>
        </div>
      </div>
      <div v-else class="resp-hint">暂无自定义响应头</div>
    </div>

    <div class="resp-field">
      <template v-if="modelValue.bodyEncoding === 'base64'">
        <label class="resp-label">响应体（Base64）</label>
        <el-input
          type="textarea"
          :rows="5"
          :model-value="modelValue.body"
          placeholder="粘贴 Base64 编码内容"
          class="resp-base64"
          @update:model-value="onBodyChange"
          @blur="commit"
        />
        <div class="resp-hint">内容将按 Base64 解码为字节返回；不会按文本重新编码。</div>
      </template>
      <template v-else>
        <CodeEditor
          :key="`${modelValue.kind}-${modelValue.bodyEncoding}`"
          :model-value="modelValue.body"
          :language="modelValue.kind === 'script' ? 'javascript' : 'json'"
          :label="modelValue.kind === 'script' ? 'JS 脚本（函数体）' : '响应体'"
          :rows="modelValue.kind === 'script' ? 8 : 6"
          :preview-lines="modelValue.kind === 'script' ? 8 : 6"
          :placeholder="bodyPlaceholder"
          :formatter="modelValue.kind === 'script' ? formatScriptString : formatJsonString"
          :validator="modelValue.kind === 'script' ? validateScriptString : undefined"
          :validate-text="modelValue.kind === 'script' ? '校验语法' : undefined"
          :format-on-close="modelValue.kind !== 'script'"
          :dialog-title="modelValue.kind === 'script' ? '编辑 JS 脚本' : '编辑 Mock 响应'"
          :help="modelValue.kind === 'script' ? scriptHelp : undefined"
          @update:model-value="onBodyChange"
          @blur="commit"
          @save="commit"
        />
      </template>
    </div>

    <div v-if="specError" class="resp-error resp-error--block">{{ specError }}</div>
  </div>
</template>

<style scoped lang="scss">
.resp-editor {
  display: flex;
  flex-direction: column;
  gap: 12px;
  width: 100%;
}

.resp-row {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-end;
  gap: 16px;
}

.resp-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}

.resp-field-kind {
  width: 190px;
  flex-shrink: 0;
}

.resp-field-status {
  width: 140px;
  flex-shrink: 0;
}

.resp-field-encoding {
  width: 160px;
  flex-shrink: 0;
}

.resp-field-charset {
  width: 140px;
  flex-shrink: 0;
}

.resp-field-ct {
  flex: 1;
  min-width: 240px;
}

.resp-label {
  font-size: 13px;
  font-weight: 500;
  color: #86868b;
}

.resp-effective {
  flex: 1;
  min-width: 240px;
  padding: 6px 10px;
  border-radius: 8px;
  background: #f5f5f7;
  font-size: 12px;
  line-height: 1.7;
  color: #86868b;
}

.resp-effective code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  color: #1d1d1f;
  word-break: break-all;
}

.resp-headers-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.resp-headers {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.resp-header-row {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.resp-header-inputs {
  display: flex;
  align-items: center;
  gap: 8px;
}

.resp-header-inputs .el-input:first-child {
  width: 220px;
  flex-shrink: 0;
}

.resp-header-inputs .el-input:nth-child(2) {
  flex: 1;
  min-width: 0;
}

.resp-hint {
  font-size: 12px;
  color: #a1a1a6;
}

.resp-error {
  font-size: 12px;
  color: #f56c6c;
}

.resp-error--block {
  padding: 8px 12px;
  border-radius: 6px;
  background: #fef0f0;
  border: 1px solid #fde2e2;
}

.resp-base64 :deep(.el-textarea__inner) {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 13px;
}
</style>

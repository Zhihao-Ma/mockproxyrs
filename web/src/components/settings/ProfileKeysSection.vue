<script setup lang="ts">
/**
 * 设置页 - 银行 Profile 与密钥引用
 *
 * Profile 列表/创建/编辑/删除；KeyRef 列表/新增/测试/删除；无任何 secret 回显。
 * 回调模板与主动回调为 P1，当前仅展示说明。
 */
import { reactive, ref, watch, onMounted } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import {
  deleteKeyRef,
  deleteProfile,
  isErrorCode,
  listProfiles,
  testKeyRef,
  upsertKeyRef,
  upsertProfile,
} from "@/api";
import type {
  BankProfileView,
  Charset,
  KeyRefView,
  KeyTestResult,
  KeyType,
  UpsertKeyRefInput,
  UpsertProfileInput,
} from "@/types";

const profiles = ref<BankProfileView[]>([]);
const loading = ref(false);

// ==================== Profile 弹窗 ====================

const profileDialogVisible = ref(false);
const profileSaving = ref(false);
const profileForm = reactive({
  id: "",
  key: "",
  name: "",
  description: "",
  defaultCharset: "utf-8" as Charset,
});

const charsetOptions: { value: Charset; label: string }[] = [
  { value: "utf-8", label: "UTF-8" },
  { value: "gbk", label: "GBK" },
  { value: "gb18030", label: "GB18030" },
];

function openCreateProfile() {
  Object.assign(profileForm, { id: "", key: "", name: "", description: "", defaultCharset: "utf-8" });
  profileDialogVisible.value = true;
}

function openEditProfile(profile: BankProfileView) {
  Object.assign(profileForm, {
    id: profile.id,
    key: profile.key,
    name: profile.name,
    description: profile.description ?? "",
    defaultCharset: profile.defaultCharset,
  });
  profileDialogVisible.value = true;
}

async function saveProfile() {
  if (!profileForm.key.trim()) return ElMessage({ message: "Profile key 不能为空", type: "warning" });
  if (!profileForm.name.trim()) return ElMessage({ message: "Profile 名称不能为空", type: "warning" });
  const input: UpsertProfileInput = {
    id: profileForm.id || undefined,
    key: profileForm.key.trim(),
    name: profileForm.name.trim(),
    description: profileForm.description.trim() || null,
    defaultCharset: profileForm.defaultCharset,
  };
  profileSaving.value = true;
  try {
    await upsertProfile(input);
    ElMessage({ message: profileForm.id ? "Profile 已更新" : "Profile 已创建", type: "success" });
    profileDialogVisible.value = false;
    await load();
  } catch {
    // 错误已由 API 层提示
  } finally {
    profileSaving.value = false;
  }
}

async function removeProfile(profile: BankProfileView) {
  try {
    await ElMessageBox.confirm(
      `确定删除 Profile「${profile.name}」吗？其下密钥引用也会被删除。`,
      "删除 Profile 确认",
      { confirmButtonText: "删除", cancelButtonText: "取消", type: "warning" },
    );
  } catch {
    return;
  }
  try {
    await deleteProfile(profile.id, false);
    ElMessage({ message: "Profile 已删除", type: "success" });
    await load();
  } catch (error) {
    if (!isErrorCode(error, "PROFILE_IN_USE")) return;
    try {
      await ElMessageBox.confirm(
        "该 Profile 正被服务使用；强制删除将解除服务关联，且无法恢复。确定继续？",
        "强制删除确认",
        { confirmButtonText: "强制删除", cancelButtonText: "取消", type: "warning" },
      );
      await deleteProfile(profile.id, true);
      ElMessage({ message: "Profile 已强制删除", type: "success" });
      await load();
    } catch {
      // 用户取消或 API 已提示
    }
  }
}

// ==================== KeyRef 新增弹窗 ====================

const keyDialogVisible = ref(false);
const keySaving = ref(false);
const keyProfile = ref<BankProfileView | null>(null);
const keyForm = reactive({
  name: "",
  keyType: "pem_private_key" as KeyType,
  algorithmHint: "",
  materialFormat: "pem",
  materialValue: "",
  password: "",
});

const keyTypeOptions: { value: KeyType; label: string }[] = [
  { value: "pem_private_key", label: "PEM 私钥（未加密 PKCS#8 / PKCS#1）" },
  { value: "pem_public_key", label: "PEM 公钥" },
  { value: "pkcs12", label: "PKCS12（base64，PBES2/AES 或 PBE-SHA1-3DES）" },
  { value: "symmetric_key", label: "对称密钥（AES/HMAC）" },
  { value: "raw_secret", label: "原始密钥" },
];

const materialFormatOptions = [
  { value: "pem", label: "PEM 文本" },
  { value: "pem_public", label: "PEM 公钥文本" },
  { value: "pkcs12", label: "PKCS12 Base64" },
  { value: "raw_base64", label: "Base64" },
  { value: "raw_hex", label: "Hex" },
  { value: "raw_utf8", label: "UTF-8 文本" },
];

function defaultFormatFor(keyType: KeyType): string {
  switch (keyType) {
    case "pem_private_key":
      return "pem";
    case "pem_public_key":
      return "pem_public";
    case "pkcs12":
      return "pkcs12";
    default:
      return "raw_base64";
  }
}

watch(
  () => keyForm.keyType,
  (keyType) => {
    keyForm.materialFormat = defaultFormatFor(keyType);
  },
);

function openAddKey(profile: BankProfileView) {
  keyProfile.value = profile;
  Object.assign(keyForm, {
    name: "",
    keyType: "pem_private_key" as KeyType,
    algorithmHint: "",
    materialFormat: "pem",
    materialValue: "",
    password: "",
  });
  keyDialogVisible.value = true;
}

async function saveKeyRef() {
  const profile = keyProfile.value;
  if (!profile) return;
  if (!keyForm.name.trim()) return ElMessage({ message: "密钥引用名称不能为空", type: "warning" });
  if (!keyForm.materialValue.trim()) return ElMessage({ message: "密钥材料不能为空", type: "warning" });
  const input: UpsertKeyRefInput = {
    profileId: profile.id,
    name: keyForm.name.trim(),
    keyType: keyForm.keyType,
    algorithmHint: keyForm.algorithmHint.trim() || null,
    material: {
      format: keyForm.materialFormat,
      value: keyForm.materialValue,
      password: keyForm.password || null,
    },
    replace: false,
  };
  keySaving.value = true;
  try {
    await upsertKeyRef(input);
    // 清空敏感输入，避免逗留内存/界面
    keyForm.materialValue = "";
    keyForm.password = "";
    ElMessage({ message: "密钥引用已创建", type: "success" });
    keyDialogVisible.value = false;
    await load();
  } catch {
    // 错误已由 API 层提示
  } finally {
    keySaving.value = false;
  }
}

async function removeKeyRef(ref: KeyRefView) {
  try {
    await ElMessageBox.confirm(
      `确定删除密钥引用「${ref.name}」吗？其存储的密钥材料将一并删除。`,
      "删除密钥引用确认",
      { confirmButtonText: "删除", cancelButtonText: "取消", type: "warning" },
    );
    await deleteKeyRef(ref.id);
    ElMessage({ message: "密钥引用已删除", type: "success" });
    await load();
  } catch {
    // 用户取消或 API 已提示
  }
}

// ==================== KeyRef 测试弹窗 ====================

const testDialogVisible = ref(false);
const testing = ref(false);
const testTarget = ref<KeyRefView | null>(null);
const testResult = ref<KeyTestResult | null>(null);
const testForm = reactive({
  algorithm: "HMAC-SHA256",
  data: "",
  dataEncoding: "utf8",
  signature: "",
  signatureEncoding: "base64",
  iv: "",
  ivEncoding: "base64",
  outputEncoding: "base64",
});

const algorithmOptions = [
  "SHA-256",
  "SHA-1",
  "HMAC-SHA256",
  "RSA_PKCS1_SHA256",
  "RSA_PKCS1_SHA1",
  "RSA_PKCS1_ENCRYPT",
  "AES-128-CBC",
  "AES-256-CBC",
];

const encodingOptions = [
  { value: "utf8", label: "UTF-8" },
  { value: "base64", label: "Base64" },
  { value: "hex", label: "Hex" },
];

function defaultAlgorithmFor(keyType: KeyType): string {
  switch (keyType) {
    case "pem_private_key":
    case "pem_public_key":
    case "pkcs12":
      return "RSA_PKCS1_SHA256";
    case "symmetric_key":
    case "raw_secret":
      return "HMAC-SHA256";
  }
}

function openTestKey(ref: KeyRefView) {
  testTarget.value = ref;
  testResult.value = null;
  Object.assign(testForm, {
    algorithm: defaultAlgorithmFor(ref.keyType),
    data: "",
    dataEncoding: "utf8",
    signature: "",
    signatureEncoding: "base64",
    iv: "",
    ivEncoding: "base64",
    outputEncoding: "base64",
  });
  testDialogVisible.value = true;
}

async function runTest() {
  const target = testTarget.value;
  if (!target) return;
  testing.value = true;
  testResult.value = null;
  try {
    testResult.value = await testKeyRef({
      keyRefId: target.id,
      algorithm: testForm.algorithm,
      data: testForm.data,
      dataEncoding: testForm.dataEncoding,
      signature: testForm.signature.trim() || null,
      signatureEncoding: testForm.signature.trim() ? testForm.signatureEncoding : null,
      iv: testForm.iv.trim() || null,
      ivEncoding: testForm.iv.trim() ? testForm.ivEncoding : null,
      outputEncoding: testForm.outputEncoding,
    });
  } catch {
    // 错误已由 API 层提示
  } finally {
    testing.value = false;
  }
}

// ==================== 数据加载 ====================

async function load() {
  loading.value = true;
  try {
    profiles.value = await listProfiles();
  } catch {
    // 错误已由 API 层提示
  } finally {
    loading.value = false;
  }
}

function keyTypeLabel(keyType: KeyType): string {
  return keyTypeOptions.find((o) => o.value === keyType)?.label ?? keyType;
}

onMounted(load);
</script>

<template>
  <el-card class="settings-card">
    <template #header>
      <div class="card-header">
        <div>
          <div class="card-title">银行 Profile 与密钥引用</div>
          <div class="card-desc">
            纯 Rust 支持矩阵：PEM 私钥仅未加密 PKCS#8/PKCS#1；PKCS12 仅 PBES2/AES 与 PBE-SHA1-3DES；
            RC2/RC4/JKS 与加密 PEM 不支持，请先转换。密钥材料只写不回显。
          </div>
        </div>
        <el-button type="primary" @click="openCreateProfile">新建 Profile</el-button>
      </div>
    </template>

    <div class="profile-list">
      <div v-for="profile in profiles" :key="profile.id" class="profile-card">
        <div class="profile-head">
          <div>
            <div class="profile-name">
              {{ profile.name }}
              <code class="key-chip">{{ profile.key }}</code>
              <span class="tag">默认 charset：{{ profile.defaultCharset }}</span>
              <span v-if="profile.servicesUsing.length" class="tag tag--warn">
                使用中服务：{{ profile.servicesUsing.length }}
              </span>
            </div>
            <div class="profile-desc">{{ profile.description || "无描述" }}</div>
            <div v-if="profile.servicesUsing.length" class="profile-services">
              关联服务：{{ profile.servicesUsing.join("、") }}
            </div>
          </div>
          <div class="profile-actions">
            <el-button size="small" @click="openAddKey(profile)">添加密钥引用</el-button>
            <el-button size="small" @click="openEditProfile(profile)">编辑</el-button>
            <el-button size="small" type="danger" plain @click="removeProfile(profile)">删除</el-button>
          </div>
        </div>

        <div class="keyref-list">
          <div v-for="keyRef in profile.keyRefs" :key="keyRef.id" class="keyref-row">
            <div class="keyref-main">
              <div class="keyref-title">
                {{ keyRef.name }}
                <span class="tag">{{ keyTypeLabel(keyRef.keyType) }}</span>
                <span v-if="keyRef.algorithmHint" class="tag">{{ keyRef.algorithmHint }}</span>
                <span class="tag" :class="{ 'tag--warn': !keyRef.secretPresent }">
                  {{ keyRef.secretPresent ? "密钥已设置" : "密钥缺失" }}
                </span>
              </div>
              <div class="keyref-meta">
                <span v-if="keyRef.fingerprint">指纹：<code>{{ keyRef.fingerprint }}</code></span>
                <span v-if="keyRef.algorithmSupport.length">
                  支持算法：{{ keyRef.algorithmSupport.join(", ") }}
                </span>
              </div>
            </div>
            <div class="keyref-actions">
              <el-button size="small" @click="openTestKey(keyRef)">测试</el-button>
              <el-button size="small" type="danger" plain @click="removeKeyRef(keyRef)">删除</el-button>
            </div>
          </div>
          <div v-if="profile.keyRefs.length === 0" class="empty-hint">暂无密钥引用</div>
        </div>
      </div>
      <div v-if="profiles.length === 0 && !loading" class="empty-hint">暂无 Profile</div>
    </div>

    <div class="p1-note">回调模板与主动回调为 P1，当前构建未启用。</div>

    <!-- Profile 编辑弹窗 -->
    <el-dialog v-model="profileDialogVisible" :title="profileForm.id ? '编辑 Profile' : '新建 Profile'" width="520px" append-to-body>
      <el-form label-position="top">
        <el-row :gutter="16">
          <el-col :span="12">
            <el-form-item label="Key（唯一）">
              <el-input v-model="profileForm.key" placeholder="如 bank-a" />
            </el-form-item>
          </el-col>
          <el-col :span="12">
            <el-form-item label="名称">
              <el-input v-model="profileForm.name" />
            </el-form-item>
          </el-col>
        </el-row>
        <el-form-item label="描述（可选）">
          <el-input v-model="profileForm.description" />
        </el-form-item>
        <el-form-item label="默认 charset（响应 charset 回退顺序：Content-Type → 显式 charset → Profile 默认 → utf-8）">
          <el-select v-model="profileForm.defaultCharset" style="width: 180px">
            <el-option v-for="opt in charsetOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="profileDialogVisible = false">取消</el-button>
        <el-button type="primary" :loading="profileSaving" @click="saveProfile">保存</el-button>
      </template>
    </el-dialog>

    <!-- KeyRef 新增弹窗 -->
    <el-dialog v-model="keyDialogVisible" :title="`新增密钥引用${keyProfile ? ' · ' + keyProfile.name : ''}`" width="620px" append-to-body>
      <el-form label-position="top">
        <el-row :gutter="16">
          <el-col :span="12">
            <el-form-item label="名称">
              <el-input v-model="keyForm.name" placeholder="脚本 crypto 中引用名" />
            </el-form-item>
          </el-col>
          <el-col :span="12">
            <el-form-item label="algorithmHint（可选）">
              <el-input v-model="keyForm.algorithmHint" placeholder="如 RSA-2048 / AES-256" />
            </el-form-item>
          </el-col>
        </el-row>
        <el-row :gutter="16">
          <el-col :span="12">
            <el-form-item label="密钥类型">
              <el-select v-model="keyForm.keyType">
                <el-option v-for="opt in keyTypeOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
              </el-select>
            </el-form-item>
          </el-col>
          <el-col :span="12">
            <el-form-item label="材料格式">
              <el-select v-model="keyForm.materialFormat">
                <el-option v-for="opt in materialFormatOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
              </el-select>
            </el-form-item>
          </el-col>
        </el-row>
        <el-form-item label="密钥材料（只写，保存后不回显）">
          <el-input
            v-model="keyForm.materialValue"
            type="textarea"
            :rows="5"
            placeholder="粘贴 PEM / Base64 / Hex 文本"
            class="mono-input"
          />
        </el-form-item>
        <el-form-item v-if="keyForm.keyType === 'pkcs12'" label="PKCS12 密码（只写，可选）">
          <el-input v-model="keyForm.password" type="password" show-password />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="keyDialogVisible = false">取消</el-button>
        <el-button type="primary" :loading="keySaving" @click="saveKeyRef">保存</el-button>
      </template>
    </el-dialog>

    <!-- KeyRef 测试弹窗 -->
    <el-dialog v-model="testDialogVisible" :title="`测试密钥引用${testTarget ? ' · ' + testTarget.name : ''}`" width="620px" append-to-body>
      <el-form label-position="top">
        <el-row :gutter="16">
          <el-col :span="12">
            <el-form-item label="算法">
              <el-select v-model="testForm.algorithm">
                <el-option v-for="alg in algorithmOptions" :key="alg" :label="alg" :value="alg" />
              </el-select>
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="输入编码">
              <el-select v-model="testForm.dataEncoding">
                <el-option v-for="opt in encodingOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
              </el-select>
            </el-form-item>
          </el-col>
          <el-col :span="6">
            <el-form-item label="输出编码">
              <el-select v-model="testForm.outputEncoding">
                <el-option value="base64" label="Base64" />
                <el-option value="hex" label="Hex" />
              </el-select>
            </el-form-item>
          </el-col>
        </el-row>
        <el-form-item label="输入数据（data）">
          <el-input v-model="testForm.data" type="textarea" :rows="3" class="mono-input" />
        </el-form-item>
        <el-row :gutter="16">
          <el-col :span="14">
            <el-form-item label="签名（可选，用于验签）">
              <el-input v-model="testForm.signature" class="mono-input" />
            </el-form-item>
          </el-col>
          <el-col :span="10">
            <el-form-item label="签名编码">
              <el-select v-model="testForm.signatureEncoding">
                <el-option v-for="opt in encodingOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
              </el-select>
            </el-form-item>
          </el-col>
        </el-row>
        <el-row :gutter="16">
          <el-col :span="14">
            <el-form-item label="IV（AES-CBC 必填）">
              <el-input v-model="testForm.iv" class="mono-input" />
            </el-form-item>
          </el-col>
          <el-col :span="10">
            <el-form-item label="IV 编码">
              <el-select v-model="testForm.ivEncoding">
                <el-option v-for="opt in encodingOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
              </el-select>
            </el-form-item>
          </el-col>
        </el-row>
      </el-form>
      <div v-if="testResult" class="test-result" :class="{ 'is-ok': testResult.ok, 'is-error': !testResult.ok }">
        <div>结果：{{ testResult.ok ? "成功" : "失败" }}</div>
        <div v-if="testResult.verified !== null && testResult.verified !== undefined">
          验签：{{ testResult.verified ? "通过" : "失败" }}
        </div>
        <div v-if="testResult.output" class="test-output">输出：<code>{{ testResult.output }}</code></div>
        <div v-if="testResult.message">{{ testResult.message }}</div>
      </div>
      <template #footer>
        <el-button @click="testDialogVisible = false">关闭</el-button>
        <el-button type="primary" :loading="testing" @click="runTest">运行测试</el-button>
      </template>
    </el-dialog>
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
  max-width: 760px;
}

.profile-list {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.profile-card {
  padding: 12px 14px;
  border-radius: 10px;
  background: #fafafa;
}

.profile-head {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  align-items: flex-start;
}

.profile-name {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
}

.profile-desc {
  font-size: 12px;
  color: #86868b;
  margin-top: 4px;
}

.profile-services {
  font-size: 12px;
  color: #555;
  margin-top: 4px;
  word-break: break-all;
}

.profile-actions {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}

.key-chip {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 11px;
  background: #ececf1;
  padding: 1px 5px;
  border-radius: 4px;
}

.tag {
  padding: 1px 7px;
  border-radius: 10px;
  background: #ececf1;
  color: #555;
  font-size: 11px;
  font-weight: 500;
}

.tag--warn {
  background: #fff7e6;
  color: #b26a00;
}

.keyref-list {
  margin-top: 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.keyref-row {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
  padding: 8px 10px;
  border-radius: 8px;
  background: #fff;
  border: 1px solid #f0f0f5;
}

.keyref-title {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  font-size: 13px;
  font-weight: 500;
  color: #1d1d1f;
}

.keyref-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 12px;
  font-size: 11px;
  color: #86868b;
  margin-top: 4px;
  word-break: break-all;
}

.keyref-meta code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
}

.keyref-actions {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}

.empty-hint {
  padding: 12px;
  text-align: center;
  color: #a1a1a6;
  font-size: 12px;
}

.p1-note {
  margin-top: 12px;
  padding: 8px 12px;
  border-radius: 8px;
  background: #f5f5f7;
  color: #86868b;
  font-size: 12px;
}

.mono-input :deep(.el-input__inner),
.mono-input :deep(.el-textarea__inner) {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 12px;
}

.test-result {
  margin-top: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  background: #f5f5f7;
  color: #555;
  font-size: 12px;
  line-height: 1.7;
  word-break: break-all;
}

.test-result.is-ok {
  background: rgba(52, 199, 89, 0.1);
  color: #1c9c42;
}

.test-result.is-error {
  background: #fef0f0;
  color: #f56c6c;
}

.test-output code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
}
</style>

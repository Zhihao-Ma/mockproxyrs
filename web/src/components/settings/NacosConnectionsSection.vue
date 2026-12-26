<script setup lang="ts">
/**
 * 设置页 - Nacos 连接管理
 * 列表 / 新增 / 编辑 / 删除 / 测试；凭证只写不回显。
 */
import { reactive, ref, onMounted } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import {
  deleteNacosConnection,
  listNacosConnections,
  testNacosConnection,
  upsertNacosConnection,
} from "@/api";
import type {
  NacosAuthMode,
  NacosConnectionView,
  NacosEnvironment,
  NacosTestResult,
  UpsertNacosConnectionInput,
} from "@/types";

const connections = ref<NacosConnectionView[]>([]);
const loading = ref(false);
const dialogVisible = ref(false);
const saving = ref(false);
const editingId = ref("");
const testingId = ref("");
const testResults = reactive<Record<string, NacosTestResult>>({});

const envOptions: { value: NacosEnvironment; label: string }[] = [
  { value: "unknown", label: "未知" },
  { value: "dev", label: "开发 (dev)" },
  { value: "test", label: "测试 (test)" },
  { value: "prod", label: "生产 (prod)" },
];

const authOptions: { value: NacosAuthMode; label: string }[] = [
  { value: "none", label: "无认证" },
  { value: "username_password", label: "用户名/密码" },
  { value: "access_token", label: "Access Token" },
];

const form = reactive({
  key: "",
  name: "",
  serverAddr: "",
  namespace: "public",
  groupName: "DEFAULT_GROUP",
  environment: "unknown" as NacosEnvironment,
  authMode: "none" as NacosAuthMode,
  username: "",
  password: "",
  passwordEnv: "",
  accessToken: "",
  accessTokenEnv: "",
  tlsVerify: true,
  timeoutMs: 3000,
});

/** 正在编辑的连接（用于占位提示，不保存任何凭证） */
const editing = ref<NacosConnectionView | null>(null);

function resetForm() {
  Object.assign(form, {
    key: "",
    name: "",
    serverAddr: "",
    namespace: "public",
    groupName: "DEFAULT_GROUP",
    environment: "unknown" as NacosEnvironment,
    authMode: "none" as NacosAuthMode,
    username: "",
    password: "",
    passwordEnv: "",
    accessToken: "",
    accessTokenEnv: "",
    tlsVerify: true,
    timeoutMs: 3000,
  });
  editing.value = null;
  editingId.value = "";
}

async function load() {
  loading.value = true;
  try {
    connections.value = await listNacosConnections();
  } catch {
    // 错误已由 API 层提示
  } finally {
    loading.value = false;
  }
}

function openCreate() {
  resetForm();
  dialogVisible.value = true;
}

function openEdit(conn: NacosConnectionView) {
  resetForm();
  editing.value = conn;
  editingId.value = conn.id;
  Object.assign(form, {
    key: conn.key,
    name: conn.name,
    serverAddr: conn.serverAddr,
    namespace: conn.namespace,
    groupName: conn.groupName,
    environment: conn.environment,
    authMode: conn.authMode,
    username: conn.username ?? "",
    password: "",
    passwordEnv: conn.passwordEnv ?? "",
    accessToken: "",
    accessTokenEnv: conn.accessTokenEnv ?? "",
    tlsVerify: conn.tlsVerify,
    timeoutMs: conn.timeoutMs,
  });
  dialogVisible.value = true;
}

function trimOrNull(value: string): string | null {
  const v = value.trim();
  return v ? v : null;
}

async function handleSave() {
  if (!form.key.trim()) return ElMessage({ message: "连接 key 不能为空", type: "warning" });
  if (!form.name.trim()) return ElMessage({ message: "连接名称不能为空", type: "warning" });
  if (!form.serverAddr.trim()) return ElMessage({ message: "Nacos 地址不能为空", type: "warning" });
  if (form.timeoutMs < 100) return ElMessage({ message: "超时不能小于 100ms", type: "warning" });
  if (form.authMode === "username_password") {
    if (form.password && form.passwordEnv.trim()) {
      return ElMessage({ message: "密码与密码环境变量只能填写一个", type: "warning" });
    }
  }
  if (form.authMode === "access_token") {
    if (form.accessToken && form.accessTokenEnv.trim()) {
      return ElMessage({ message: "Access Token 与 Token 环境变量只能填写一个", type: "warning" });
    }
  }

  const input: UpsertNacosConnectionInput = {
    id: editingId.value || undefined,
    key: form.key.trim(),
    name: form.name.trim(),
    serverAddr: form.serverAddr.trim(),
    namespace: form.namespace.trim() || "public",
    groupName: form.groupName.trim() || "DEFAULT_GROUP",
    environment: form.environment,
    authMode: form.authMode,
    username: form.authMode === "username_password" ? trimOrNull(form.username) : null,
    tlsVerify: form.tlsVerify,
    timeoutMs: form.timeoutMs,
  };
  if (form.authMode === "username_password") {
    if (form.password) input.password = form.password;
    else if (form.passwordEnv.trim()) input.passwordEnv = form.passwordEnv.trim();
  }
  if (form.authMode === "access_token") {
    if (form.accessToken) input.accessToken = form.accessToken;
    else if (form.accessTokenEnv.trim()) input.accessTokenEnv = form.accessTokenEnv.trim();
  }

  saving.value = true;
  try {
    await upsertNacosConnection(input);
    ElMessage({ message: editingId.value ? "连接已更新" : "连接已创建", type: "success" });
    dialogVisible.value = false;
    resetForm();
    await load();
  } catch {
    // 错误已由 API 层提示
  } finally {
    saving.value = false;
  }
}

async function handleTest(conn: NacosConnectionView) {
  testingId.value = conn.id;
  try {
    const result = await testNacosConnection(conn.id);
    testResults[conn.id] = result;
  } catch {
    // 错误已由 API 层提示
  } finally {
    testingId.value = "";
  }
}

async function handleDelete(conn: NacosConnectionView) {
  try {
    await ElMessageBox.confirm(
      `确定删除 Nacos 连接「${conn.name}」吗？正在使用该连接的服务可能受影响。`,
      "删除连接确认",
      { confirmButtonText: "删除", cancelButtonText: "取消", type: "warning" },
    );
    await deleteNacosConnection(conn.id);
    ElMessage({ message: "连接已删除", type: "success" });
    await load();
  } catch {
    // 用户取消或 API 已提示
  }
}

function authLabel(mode: NacosAuthMode): string {
  return authOptions.find((o) => o.value === mode)?.label ?? mode;
}

onMounted(load);
</script>

<template>
  <el-card class="settings-card">
    <template #header>
      <div class="card-header">
        <div>
          <div class="card-title">Nacos 连接</div>
          <div class="card-desc">凭证只写不回显；本地密钥与环境变量二选一。</div>
        </div>
        <el-button type="primary" @click="openCreate">新增连接</el-button>
      </div>
    </template>

    <div class="conn-list">
      <div v-for="conn in connections" :key="conn.id" class="conn-row">
        <div class="conn-main">
          <div class="conn-title">
            {{ conn.name }}
            <code class="key-chip">{{ conn.key }}</code>
            <span class="tag">{{ conn.environment }}</span>
            <span class="tag">{{ authLabel(conn.authMode) }}</span>
            <span v-if="!conn.tlsVerify" class="tag tag--warn">TLS 校验关闭</span>
          </div>
          <div class="conn-meta">
            <span>地址：<code>{{ conn.serverAddr }}</code></span>
            <span>namespace：{{ conn.namespace }}</span>
            <span>group：{{ conn.groupName }}</span>
            <span>超时：{{ conn.timeoutMs }} ms</span>
            <span v-if="conn.authMode === 'username_password'">
              密码：{{ conn.hasPassword ? "已设置（本地密钥）" : conn.passwordEnv ? `已设置（环境变量 ${conn.passwordEnv}）` : "未设置" }}
            </span>
            <span v-if="conn.authMode === 'access_token'">
              Token：{{ conn.accessTokenEnv ? `已设置（环境变量 ${conn.accessTokenEnv}）` : "已设置（本地密钥）或未设置" }}
            </span>
          </div>
          <div
            v-if="testResults[conn.id]"
            class="test-result"
            :class="{ 'is-ok': testResults[conn.id].ok, 'is-error': !testResults[conn.id].ok }"
          >
            测试结果：{{ testResults[conn.id].ok ? "连通" : "失败" }} · {{ testResults[conn.id].latencyMs }} ms
            <span v-if="testResults[conn.id].message"> · {{ testResults[conn.id].message }}</span>
          </div>
        </div>
        <div class="conn-actions">
          <el-button size="small" :loading="testingId === conn.id" @click="handleTest(conn)">测试</el-button>
          <el-button size="small" @click="openEdit(conn)">编辑</el-button>
          <el-button size="small" type="danger" plain @click="handleDelete(conn)">删除</el-button>
        </div>
      </div>
      <div v-if="connections.length === 0 && !loading" class="empty-hint">暂无 Nacos 连接</div>
    </div>

    <el-dialog v-model="dialogVisible" :title="editingId ? '编辑 Nacos 连接' : '新增 Nacos 连接'" width="640px" append-to-body>
      <el-form label-position="top" class="edit-form">
        <el-row :gutter="16">
          <el-col :span="12">
            <el-form-item label="连接 Key（唯一）">
              <el-input v-model="form.key" placeholder="如 dev-nacos" />
            </el-form-item>
          </el-col>
          <el-col :span="12">
            <el-form-item label="名称">
              <el-input v-model="form.name" placeholder="展示名称" />
            </el-form-item>
          </el-col>
        </el-row>
        <el-form-item label="Server 地址（可多个，逗号分隔，支持 http://host:8848 或 .../nacos）">
          <el-input v-model="form.serverAddr" placeholder="http://127.0.0.1:8848" />
        </el-form-item>
        <el-row :gutter="16">
          <el-col :span="8">
            <el-form-item label="Namespace">
              <el-input v-model="form.namespace" placeholder="public" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="Group">
              <el-input v-model="form.groupName" placeholder="DEFAULT_GROUP" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="环境">
              <el-select v-model="form.environment">
                <el-option v-for="opt in envOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
              </el-select>
            </el-form-item>
          </el-col>
        </el-row>
        <el-row :gutter="16">
          <el-col :span="8">
            <el-form-item label="认证方式">
              <el-select v-model="form.authMode">
                <el-option v-for="opt in authOptions" :key="opt.value" :label="opt.label" :value="opt.value" />
              </el-select>
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="TLS 校验">
              <el-switch v-model="form.tlsVerify" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="超时（ms）">
              <el-input-number v-model="form.timeoutMs" :min="100" :max="600000" :step="500" controls-position="right" />
            </el-form-item>
          </el-col>
        </el-row>

        <template v-if="form.authMode === 'username_password'">
          <el-row :gutter="16">
            <el-col :span="8">
              <el-form-item label="用户名">
                <el-input v-model="form.username" />
              </el-form-item>
            </el-col>
            <el-col :span="8">
              <el-form-item label="密码（只写）">
                <el-input
                  v-model="form.password"
                  type="password"
                  show-password
                  :placeholder="editing?.hasPassword ? '已设置（留空保持不变）' : '输入密码'"
                />
              </el-form-item>
            </el-col>
            <el-col :span="8">
              <el-form-item label="密码环境变量名（二选一）">
                <el-input v-model="form.passwordEnv" placeholder="NACOS_PASSWORD" />
              </el-form-item>
            </el-col>
          </el-row>
        </template>

        <template v-if="form.authMode === 'access_token'">
          <el-row :gutter="16">
            <el-col :span="12">
              <el-form-item label="Access Token（只写）">
                <el-input
                  v-model="form.accessToken"
                  type="password"
                  show-password
                  :placeholder="editing?.accessTokenEnv ? '已设置（可由环境变量提供）' : '输入 Token（留空保持不变）'"
                />
              </el-form-item>
            </el-col>
            <el-col :span="12">
              <el-form-item label="Token 环境变量名（二选一）">
                <el-input v-model="form.accessTokenEnv" placeholder="NACOS_ACCESS_TOKEN" />
              </el-form-item>
            </el-col>
          </el-row>
        </template>
      </el-form>
      <template #footer>
        <el-button @click="dialogVisible = false">取消</el-button>
        <el-button type="primary" :loading="saving" @click="handleSave">保存</el-button>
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
}

.conn-list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.conn-row {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 12px 14px;
  border-radius: 10px;
  background: #fafafa;
}

.conn-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.conn-title {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
}

.conn-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 14px;
  font-size: 12px;
  color: #555;
  word-break: break-all;
}

.conn-meta code,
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

.conn-actions {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}

.test-result {
  font-size: 12px;
  padding: 6px 10px;
  border-radius: 6px;
  background: #f5f5f7;
  color: #555;
}

.test-result.is-ok {
  background: rgba(52, 199, 89, 0.1);
  color: #1c9c42;
}

.test-result.is-error {
  background: #fef0f0;
  color: #f56c6c;
}

.empty-hint {
  padding: 16px;
  text-align: center;
  color: #a1a1a6;
  font-size: 13px;
}

.edit-form :deep(.el-form-item__label) {
  font-size: 12px;
  color: #86868b;
  font-weight: 500;
}
</style>

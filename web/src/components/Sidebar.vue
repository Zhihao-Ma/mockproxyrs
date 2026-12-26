<script setup lang="ts">
import { ref, reactive, onMounted } from "vue";
import { useRouter, useRoute } from "vue-router";
import { ElMessage } from "element-plus";
import { listServices, createService, subscribeRuleChanges } from "@/api";
import type { ChangeEvent, MockServiceDetail, NacosRegistrationState, ServiceState } from "@/types";
import { useLayoutStore, useMcpStore } from "@/stores";
import McpDialog from "./McpDialog.vue";

const router = useRouter();
const layoutStore = useLayoutStore();
const mcpStore = useMcpStore();
const dialogVisible = ref(false);
const services = ref<MockServiceDetail[]>([]);
const creating = ref(false);

const form = reactive({
  name: "",
  listenAddr: "",
  targetUrl: "",
});

const initForm = {
  name: "",
  listenAddr: "127.0.0.1:8080",
  targetUrl: "",
};

const route = useRoute();
const activeMenu = computed(() => {
  if (route.path === "/settings") return "/settings";
  if (route.path === "/network") return "-1";
  const serviceId = route.query.id;
  if (serviceId) {
    return serviceId + "";
  }
  return "-1";
});

const isProxyRoute = computed(() => route.path === "/proxy");
const isNarrow = computed(() => layoutStore.navVisible);

const toggleBtn = computed(() => {
  if (isProxyRoute.value) {
    return {
      text: "规则列表",
      icon: layoutStore.navVisible ? "⟨" : "⟩",
      title: layoutStore.navVisible ? "隐藏规则列表" : "显示规则列表",
    };
  }
  return {
    text: layoutStore.navVisible ? "展开" : "收起",
    icon: layoutStore.navVisible ? "⟩" : "⟨",
    title: layoutStore.navVisible ? "展开" : "收起",
  };
});

function handleToggleRules() {
  layoutStore.toggleNav();
}

function resetForm() {
  Object.assign(form, initForm);
}

function showAddDialog() {
  resetForm();
  dialogVisible.value = true;
}

function closeDialog() {
  resetForm();
  dialogVisible.value = false;
}

async function handleAddService() {
  if (!form.name.trim()) {
    ElMessage({ message: "请输入服务名称", type: "warning" });
    return;
  }
  if (!form.listenAddr.trim()) {
    ElMessage({ message: "请输入监听地址", type: "warning" });
    return;
  }
  creating.value = true;
  try {
    const upstream = form.targetUrl.trim()
      ? ({ type: "fixed", url: form.targetUrl.trim() } as const)
      : ({ type: "none" } as const);
    const created = await createService({
      name: form.name.trim(),
      listenAddr: form.listenAddr.trim(),
      upstream,
    });
    dialogVisible.value = false;
    resetForm();
    await loadServices();
    ElMessage({ message: "新增成功！", type: "success" });
    if (created.id) {
      router.push({ path: "/proxy", query: { id: created.id, _t: Date.now() } });
    }
  } catch {
    // 错误已由 API 层提示
  } finally {
    creating.value = false;
  }
}

async function loadServices() {
  services.value = await listServices();
}

function serviceStateLabel(state: ServiceState): string {
  switch (state) {
    case "running":
      return "运行中";
    case "starting":
      return "启动中";
    case "stopping":
      return "停止中";
    case "error":
      return "错误";
    default:
      return "已停止";
  }
}

function nacosStateLabel(reg: NacosRegistrationState | null): string {
  if (!reg) return "";
  switch (reg.state) {
    case "disabled":
      return "";
    case "pending":
      return "Nacos 注册等待中";
    case "registering":
      return "Nacos 注册中";
    case "registered":
      return reg.heartbeatDegraded ? "Nacos 已注册（心跳降级）" : "Nacos 已注册";
    case "retrying":
      return `Nacos 注册重试中（第 ${reg.attempts} 次）: ${reg.lastError}`;
    case "deregistering":
      return "Nacos 注销中";
    case "error":
      return `Nacos 注册失败: ${reg.code} ${reg.message}`;
  }
}

function nacosDotClass(reg: NacosRegistrationState | null): string {
  if (!reg || reg.state === "disabled") return "";
  switch (reg.state) {
    case "registered":
      return reg.heartbeatDegraded ? "is-warn" : "is-ok";
    case "error":
    case "retrying":
      return "is-error";
    default:
      return "is-pending";
  }
}

function upsertService(service: MockServiceDetail) {
  const idx = services.value.findIndex((s) => s.id === service.id);
  if (idx >= 0) {
    services.value[idx] = service;
  } else {
    services.value.push(service);
  }
}

/** 服务/设置/MCP 变更事件：局部刷新，避免整页重载 */
function onServiceChange(event: ChangeEvent) {
  switch (event.type) {
    case "serviceStateChanged":
      upsertService(event.service);
      break;
    case "serviceDeleted":
      services.value = services.value.filter((s) => s.id !== event.serviceId);
      break;
    case "nacosRegistration": {
      const item = services.value.find((s) => s.id === event.serviceId);
      if (item) item.nacosRegistration = event.registration;
      break;
    }
    case "nacosStateChanged":
      loadServices().catch(() => {});
      break;
    case "settingsChanged":
      mcpStore.applySettings(event.settings);
      break;
    case "mcpStateChanged":
      mcpStore.applyChange({
        running: event.running,
        port: event.port,
        error: event.error,
      });
      break;
    default:
      break;
  }
}

function handleSelect(index: string) {
  if (index === "-1") {
    router.push({ path: "/network" });
    return;
  }
  if (index === "/settings") {
    router.push({ path: "/settings" });
    return;
  }
  const item = services.value.find((s) => s.id === index);
  if (item) {
    router.push({ path: "/proxy", query: { id: item.id, _t: Date.now() } });
  } else {
    router.push({ path: "/network" });
  }
}

onMounted(async () => {
  loadServices().catch(() => {});
  // 常驻订阅变更事件（服务状态/设置/MCP 等）
  await subscribeRuleChanges(onServiceChange).catch(() => {});
});
</script>

<template>
  <el-aside :width="isNarrow ? '160px' : '240px'" class="aside" :class="{ 'is-narrow': isNarrow }">
    <div class="sidebar-header">
      <h1 class="logo">Mockproxyrs</h1>
    </div>

    <div class="sidebar-content">
      <div class="section-title">服务列表</div>
      <el-button class="add-btn" @click="showAddDialog">
        <span class="add-icon">+</span>
        新建服务
      </el-button>

      <el-menu :default-active="activeMenu" class="service-menu" @select="handleSelect">
        <el-menu-item index="-1">
          <div class="menu-item-content">
            <span class="menu-icon">🌐</span>
            <span class="menu-text">网络监控</span>
          </div>
        </el-menu-item>
        <el-menu-item index="/settings">
          <div class="menu-item-content">
            <span class="menu-icon">⚙️</span>
            <span class="menu-text">设置</span>
          </div>
        </el-menu-item>
        <el-menu-item v-for="item in services" :key="item.id" :index="item.id + ''">
          <div
            class="menu-item-content"
            :title="`${item.name} · ${serviceStateLabel(item.state)}${item.nacosRegistration ? ' · ' + nacosStateLabel(item.nacosRegistration) : ''}`"
          >
            <svg
              class="menu-icon menu-icon--bolt"
              :class="{ 'is-running': item.running, 'is-error': item.state === 'error' }"
              viewBox="0 0 24 24"
              width="16"
              height="16"
              aria-hidden="true"
            >
              <path d="M13 2 L4.5 13.5 H11 L10 22 L19.5 10.5 H13 Z" />
            </svg>
            <span class="menu-text">{{ item.name }}</span>
            <span
              v-if="nacosDotClass(item.nacosRegistration)"
              class="nacos-dot"
              :class="nacosDotClass(item.nacosRegistration)"
            ></span>
          </div>
        </el-menu-item>
      </el-menu>
    </div>

    <div class="sidebar-footer">
      <button
        class="mcp-btn"
        :class="{ 'is-running': mcpStore.running, 'is-error': !!mcpStore.status.lastError }"
        type="button"
        :title="mcpStore.status.lastError ? `MCP 错误: ${mcpStore.status.lastError}` : 'MCP 服务器（AI 接入）'"
        @click="mcpStore.openDialog()"
      >
        <span class="mcp-btn__dot"></span>
        <span class="mcp-btn__text">MCP</span>
        <span v-if="!isNarrow" class="mcp-btn__state">
          {{ mcpStore.running ? `:${mcpStore.status.port}` : mcpStore.status.lastError ? "异常" : "已停止" }}
        </span>
      </button>
      <button
        class="nav-toggle-btn"
        type="button"
        :title="toggleBtn.title"
        @click="handleToggleRules"
      >
        <span class="nav-toggle-btn__icon">{{ toggleBtn.icon }}</span>
        <span class="nav-toggle-btn__text">{{ toggleBtn.text }}</span>
      </button>
    </div>

    <McpDialog />

    <teleport to="body">
      <el-dialog v-model="dialogVisible" title="新建 Mock 服务" width="480px" @close="closeDialog">
        <el-form :model="form" label-position="top" class="dialog-form">
          <el-form-item label="服务名称">
            <el-input v-model="form.name" placeholder="输入服务名称" />
          </el-form-item>
          <el-form-item label="监听地址">
            <el-input v-model="form.listenAddr" placeholder="127.0.0.1:8080" />
          </el-form-item>
          <el-form-item label="目标地址（可选，固定上游）">
            <el-input v-model="form.targetUrl" placeholder="https://example.com" />
          </el-form-item>
        </el-form>
        <template #footer>
          <div class="dialog-footer">
            <el-button @click="dialogVisible = false">取消</el-button>
            <el-button type="primary" :loading="creating" @click="handleAddService">创建</el-button>
          </div>
        </template>
      </el-dialog>
    </teleport>
  </el-aside>
</template>

<style scoped>
.aside {
  background: rgba(255, 255, 255, 0.8);
  backdrop-filter: blur(20px);
  -webkit-backdrop-filter: blur(20px);
  border-right: 1px solid rgba(0, 0, 0, 0.08);
  display: flex;
  flex-direction: column;
}

.sidebar-header {
  padding: 24px 20px;
  border-bottom: 1px solid rgba(0, 0, 0, 0.06);
}

.logo {
  font-size: 22px;
  font-weight: 700;
  color: #1d1d1f;
  letter-spacing: -0.5px;
  margin: 0;
}

.sidebar-content {
  flex: 1;
  padding: 16px 12px;
  overflow-y: auto;
}

.aside.is-narrow .sidebar-header {
  padding: 24px 16px;
}

.aside.is-narrow .logo {
  font-size: 19px;
}

.aside.is-narrow .sidebar-content {
  padding: 16px 10px;
}

.sidebar-footer {
  padding: 12px;
  border-top: 1px solid rgba(0, 0, 0, 0.06);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.mcp-btn {
  width: 100%;
  height: 36px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  border: none;
  background: rgba(0, 0, 0, 0.04);
  border-radius: 10px;
  cursor: pointer;
  color: #86868b;
  font-size: 13px;
  font-weight: 500;
  transition: all 0.2s ease;
}

.mcp-btn:hover {
  background: rgba(0, 0, 0, 0.08);
  color: #1d1d1f;
}

.mcp-btn__dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: #d2d2d7;
  flex-shrink: 0;
}

.mcp-btn.is-running .mcp-btn__dot {
  background: #34c759;
  box-shadow: 0 0 6px rgba(52, 199, 89, 0.6);
}

.mcp-btn.is-error:not(.is-running) .mcp-btn__dot {
  background: #ff3b30;
}

.mcp-btn__state {
  font-weight: 400;
  font-size: 12px;
  color: #86868b;
}

.nav-toggle-btn {
  width: 100%;
  height: 40px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  border: none;
  background: rgba(0, 0, 0, 0.04);
  border-radius: 10px;
  cursor: pointer;
  color: #86868b;
  font-size: 13px;
  font-weight: 500;
  transition: all 0.2s ease;
}

.nav-toggle-btn:hover {
  background: rgba(0, 0, 0, 0.08);
  color: #1d1d1f;
}

.nav-toggle-btn__icon {
  font-size: 16px;
  line-height: 1;
  display: inline-flex;
  align-items: center;
}

.section-title {
  font-size: 11px;
  font-weight: 600;
  color: #86868b;
  text-transform: uppercase;
  letter-spacing: 0.5px;
  padding: 8px 12px;
  margin-bottom: 8px;
}

.add-btn {
  width: 100%;
  height: 44px;
  background: #0071e3 !important;
  border: none !important;
  color: #fff !important;
  font-size: 14px;
  font-weight: 500;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  margin-bottom: 16px;
  border-radius: 10px !important;
  transition: all 0.2s ease !important;
}

.add-btn:hover {
  background: #0077ed !important;
  transform: scale(1.02);
}

.add-icon {
  font-size: 18px;
  font-weight: 400;
}

.service-menu {
  border: none;
  background: transparent;
}

.menu-item-content {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  min-width: 0;
}

.menu-icon {
  font-size: 16px;
  opacity: 0.8;
  flex-shrink: 0;
}

.menu-icon--bolt {
  flex-shrink: 0;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.8;
  stroke-linejoin: round;
  opacity: 0.55;
}

.menu-icon--bolt.is-running {
  fill: currentColor;
  stroke: none;
  opacity: 0.9;
}

.menu-icon--bolt.is-error {
  stroke: #ff3b30;
  color: #ff3b30;
  opacity: 1;
}

.menu-text {
  font-size: 14px;
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.nacos-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  margin-left: auto;
  flex-shrink: 0;
  background: #d2d2d7;
}

.nacos-dot.is-ok {
  background: #34c759;
}

.nacos-dot.is-warn,
.nacos-dot.is-pending {
  background: #ff9f0a;
}

.nacos-dot.is-error {
  background: #ff3b30;
}

.dialog-form {
  padding: 8px 0;
}

.dialog-form :deep(.el-form-item__label) {
  font-weight: 500;
  color: #1d1d1f;
  padding-bottom: 8px;
}

.dialog-footer {
  display: flex;
  justify-content: flex-end;
  gap: 12px;
}

.dialog-footer .el-button {
  min-width: 80px;
  height: 40px;
  font-weight: 500;
}
</style>

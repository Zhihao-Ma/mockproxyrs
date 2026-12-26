/**
 * Copyright 2024 mazao
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

/**
 * MCP 服务器状态管理
 *
 * 偏好（端口 / 自动启动）持久化在后端 app_setting（不再使用 localStorage）；
 * 运行状态以 McpStatusView 为准。后端默认随应用自动启动 MCP。
 */

import { defineStore } from "pinia";
import { computed, ref } from "vue";
import {
  getMcpStatus,
  getSettings,
  startMcpServer,
  stopMcpServer,
  updateSettings,
} from "@/api";
import type { AppSettingsView, McpStatusView } from "@/types";

/**
 * 旧 localStorage 偏好的 key：dev 与 release 隔离，避免 dev 读到旧 key 中保存的 27120。
 * 当前偏好持久化在后端数据库（按数据目录隔离），该 key 仅用于旧偏好迁移。
 */
export const PREFS_KEY = import.meta.env.DEV ? "mockproxyrs:mcp:dev" : "mockproxyrs:mcp";

/** 与后端 DEFAULT_MCP_PORT 一致：dev 27121 / release 27120 */
export const DEFAULT_PORT = import.meta.env.DEV ? 27121 : 27120;

export const defaultPort = DEFAULT_PORT;

/** 旧名称兼容 */
export const DEFAULT_MCP_PORT = DEFAULT_PORT;

const defaultStatus = (): McpStatusView => ({
  running: false,
  port: null,
  url: null,
  autoStart: true,
  lastError: null,
  toolCount: 0,
});

export const useMcpStore = defineStore("mcp", () => {
  /** 后端实际状态 */
  const status = ref<McpStatusView>(defaultStatus());
  /** 用户偏好（来自 DB 设置） */
  const port = ref<number>(DEFAULT_PORT);
  const autoStart = ref<boolean>(true);
  const dialogVisible = ref(false);
  const loading = ref(false);

  const running = computed(() => status.value.running);
  const endpointUrl = computed(
    () => status.value.url ?? `http://127.0.0.1:${port.value}/mcp`,
  );

  function applyStatus(next: McpStatusView) {
    status.value = next;
    autoStart.value = next.autoStart;
    if (typeof next.port === "number") port.value = next.port;
  }

  function applySettings(settings: AppSettingsView) {
    port.value = settings.mcpPort;
    autoStart.value = settings.mcpAutoStart;
  }

  /** 同步后端运行状态 */
  async function refresh() {
    applyStatus(await getMcpStatus());
  }

  /** 加载 DB 中的偏好与当前状态 */
  async function init() {
    try {
      const settings = await getSettings();
      applySettings(settings);
    } catch {
      // 设置读取失败时仍尝试同步状态
    }
    await refresh();
  }

  async function start() {
    loading.value = true;
    try {
      applyStatus(await startMcpServer(port.value));
    } catch (error) {
      // 启动失败（如端口占用）：同步后端记录的 lastError
      await refresh().catch(() => {});
      throw error;
    } finally {
      loading.value = false;
    }
  }

  async function stop() {
    loading.value = true;
    try {
      applyStatus(await stopMcpServer());
    } finally {
      loading.value = false;
    }
  }

  async function toggle() {
    if (running.value) {
      await stop();
    } else {
      await start();
    }
  }

  /**
   * 保存端口/自动启动偏好到 DB。
   * 端口修改且当前运行中：先停止再按新端口启动；启动失败时保持错误状态。
   * autoStart 只影响下次启动应用，不改变当前运行状态。
   */
  async function updatePrefs(next: { port: number; autoStart: boolean }) {
    const previousPort = port.value;
    const settings = await updateSettings({
      mcpPort: next.port,
      mcpAutoStart: next.autoStart,
    });
    applySettings(settings);
    if (running.value && next.port !== previousPort) {
      await stop();
      await start();
    }
  }

  /** 收到 mcpStateChanged 推送时更新本地状态 */
  function applyChange(change: { running: boolean; port: number; error: string | null }) {
    status.value = {
      ...status.value,
      running: change.running,
      port: change.running ? change.port : status.value.port,
      url:
        change.running
          ? `http://127.0.0.1:${change.port}/mcp`
          : status.value.url,
      lastError: change.error,
    };
  }

  function openDialog() {
    dialogVisible.value = true;
  }

  return {
    status,
    port,
    autoStart,
    defaultPort,
    running,
    endpointUrl,
    dialogVisible,
    loading,
    refresh,
    init,
    start,
    stop,
    toggle,
    updatePrefs,
    applyStatus,
    applySettings,
    applyChange,
    openDialog,
  };
});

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
 * 网络监控状态管理
 *
 * 事件始终由后端 EventService 记录；这里只维护页面上的实时列表：
 * - paused: 暂停/继续实时刷新（不影响后端持久化）
 * - logData: RequestEvent 列表（最新在前）
 */

import { defineStore } from "pinia";
import { ref, computed } from "vue";
import type { RequestEvent } from "@/types";

/** 页面保留的日志条数上限 */
const MAX_LOG_DATA = 200;

export const useNetworkStore = defineStore("network", () => {
  /** 暂停实时刷新 */
  const paused = ref(false);

  /** 事件列表（最新在前） */
  const logData = ref<RequestEvent[]>([]);

  /** 事件列表视图（最新在前，最多 MAX_LOG_DATA 条） */
  const logDataView = computed(() => logData.value.slice(0, MAX_LOG_DATA));

  function togglePaused() {
    paused.value = !paused.value;
  }

  /** 收到实时事件：暂停时忽略（后端仍在记录，恢复后可重新查询） */
  function pushLogData(data: RequestEvent) {
    if (paused.value) return;
    logData.value.unshift(data);
    if (logData.value.length > MAX_LOG_DATA) {
      logData.value.splice(MAX_LOG_DATA);
    }
  }

  /** 用查询结果替换列表 */
  function setLogData(items: RequestEvent[]) {
    logData.value = items.slice(0, MAX_LOG_DATA);
  }

  /** 追加历史分页（去重，保持最新在前顺序） */
  function appendLogData(items: RequestEvent[]) {
    const existing = new Set(logData.value.map((e) => e.id));
    for (const item of items) {
      if (!existing.has(item.id)) {
        existing.add(item.id);
        logData.value.push(item);
      }
    }
    if (logData.value.length > MAX_LOG_DATA) {
      logData.value.splice(MAX_LOG_DATA);
    }
  }

  /** 清空本地列表 */
  function clearLogData() {
    logData.value = [];
  }

  return {
    paused,
    logData,
    logDataView,
    togglePaused,
    pushLogData,
    setLogData,
    appendLogData,
    clearLogData,
  };
});

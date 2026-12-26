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
 * 路由配置
 *
 * - `/` 重定向到 `/network`
 * - `/proxy` 服务配置与规则编辑
 * - `/network` 网络监控（事件查询 + 实时通道）
 * - `/settings` 设置（通用限制/脱敏/MCP/Nacos/Profile/导入导出）
 */

import { createRouter, createWebHistory } from "vue-router";
import type { RouteRecordRaw } from "vue-router";

const routes: RouteRecordRaw[] = [
  {
    path: "/",
    name: "Home",
    redirect: "/network",
  },
  {
    path: "/proxy",
    name: "Proxy",
    component: () => import("@/views/proxy/index.vue"),
  },
  {
    path: "/network",
    name: "Network",
    component: () => import("@/views/network/index.vue"),
  },
  {
    path: "/settings",
    name: "Settings",
    component: () => import("@/views/settings/index.vue"),
  },
];

const router = createRouter({
  history: createWebHistory(),
  routes,
});

export default router;

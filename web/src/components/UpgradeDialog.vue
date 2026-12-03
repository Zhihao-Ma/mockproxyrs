<script setup lang="ts">
/**
 * 版本更新提示：应用升级后首次启动时弹出，显示「从哪个版本更新到哪个版本」与当前版本的更新说明。
 *
 * 升级检测在挂载时做一次（后端对比上次启动记录的版本号，并立即写回当前版本），失败静默——
 * 提示只是锦上添花，不能影响应用启动。
 */
import { ref, onMounted } from "vue";
import { marked } from "marked";
import { checkAppUpdate } from "@/api";
import type { UpgradeNotice } from "@/types";

const visible = ref(false);
const notice = ref<UpgradeNotice | null>(null);

/** 更新说明（Markdown）渲染后的 HTML；内容来自编译进二进制的 CHANGELOG，不是用户输入 */
const notesHtml = ref("");

onMounted(async () => {
  try {
    const result = await checkAppUpdate();
    if (!result) return;
    notice.value = result;
    notesHtml.value = result.notes ? await marked.parse(result.notes) : "";
    visible.value = true;
  } catch {
    // 检测失败：不打扰启动
  }
});
</script>

<template>
  <el-dialog v-model="visible" title="版本更新" width="560px" class="upgrade-dialog" align-center>
    <p v-if="notice" class="upgrade-dialog__lead">
      Mockproxyrs 已从 <b>v{{ notice.from }}</b> 更新到 <b>v{{ notice.to }}</b>
    </p>
    <!-- 更新说明可能很长：滚动条限制在弹窗内容区内部（见样式），标题与按钮固定 -->
    <div v-if="notesHtml" class="upgrade-dialog__notes" v-html="notesHtml" />
    <p v-else class="upgrade-dialog__empty">本版本暂无更新说明。</p>
    <template #footer>
      <el-button type="primary" @click="visible = false">知道了</el-button>
    </template>
  </el-dialog>
</template>

<!-- el-dialog 渲染到 body，样式需全局 -->
<style>
/* 弹窗限高、纵向 flex：标题与底部按钮固定，只有内容区滚动 */
.upgrade-dialog {
  display: flex !important;
  flex-direction: column;
  max-height: 80vh;
}

.upgrade-dialog .el-dialog__header,
.upgrade-dialog .el-dialog__footer {
  flex-shrink: 0;
}

.upgrade-dialog .el-dialog__body {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
}

.upgrade-dialog__lead {
  margin: 0 0 12px;
  font-size: 14px;
  color: #1d1d1f;
}

.upgrade-dialog__empty {
  margin: 0;
  font-size: 14px;
  color: #86868b;
}

.upgrade-dialog__notes {
  font-size: 14px;
  line-height: 1.7;
  color: #1d1d1f;
}

.upgrade-dialog__notes h3 {
  margin: 16px 0 6px;
  font-size: 15px;
  font-weight: 600;
}

.upgrade-dialog__notes h3:first-child {
  margin-top: 0;
}

.upgrade-dialog__notes ul,
.upgrade-dialog__notes ol {
  margin: 0 0 10px;
  padding-left: 20px;
}

/* 列表项中英两段（CHANGELOG 每条的中文与英文各一段）：段间距小、条目间距大 */
.upgrade-dialog__notes li {
  margin: 6px 0;
}

.upgrade-dialog__notes li p {
  margin: 0 0 4px;
}

.upgrade-dialog__notes li p:last-child {
  margin-bottom: 0;
}

.upgrade-dialog__notes p {
  margin: 0 0 10px;
}

.upgrade-dialog__notes code {
  padding: 1px 5px;
  border-radius: 4px;
  background: rgba(0, 0, 0, 0.05);
  font-size: 12.5px;
}

.upgrade-dialog__notes a {
  color: #0071e3;
}
</style>

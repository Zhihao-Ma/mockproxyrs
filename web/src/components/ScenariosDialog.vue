<script setup lang="ts">
/**
 * 场景管理弹窗
 *
 * 场景列表（default 标记、激活标记、规则数）、创建、重命名、删除（含影响预览与策略）、
 * 激活、复制（含规则）。
 */
import { ref, computed, watch } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import {
  activateScenario,
  cloneScenario,
  createScenario,
  deleteScenario,
  renameScenario,
} from "@/api";
import type {
  DeleteScenarioResult,
  Scenario,
  ScenarioDeletePolicy,
  ScenarioDeletePreview,
} from "@/types";

const props = defineProps<{
  modelValue: boolean;
  serviceId: string;
  scenarios: Scenario[];
  /** 所属服务当前 revision */
  revision: number;
}>();

const emit = defineEmits<{
  (e: "update:modelValue", value: boolean): void;
  (e: "refresh"): void;
}>();

const visible = computed({
  get: () => props.modelValue,
  set: (v: boolean) => emit("update:modelValue", v),
});

const busy = ref(false);
const deleteTarget = ref<Scenario | null>(null);
const deletePreview = ref<ScenarioDeletePreview | null>(null);
const deletePolicyType = ref<"reject_if_not_empty" | "delete_rules" | "move_rules_to">(
  "reject_if_not_empty",
);
const deleteTargetScenarioId = ref("");
const deleteActivateDefault = ref(true);

watch(
  () => props.modelValue,
  (open) => {
    if (!open) {
      resetDelete();
    }
  },
);

function resetDelete() {
  deleteTarget.value = null;
  deletePreview.value = null;
  deletePolicyType.value = "reject_if_not_empty";
  deleteTargetScenarioId.value = "";
  deleteActivateDefault.value = true;
}

const otherScenarios = computed(() =>
  props.scenarios.filter((s) => s.id !== deleteTarget.value?.id),
);

async function handleCreate() {
  try {
    const { value } = await ElMessageBox.prompt("请输入新场景名称", "新建场景", {
      confirmButtonText: "创建",
      cancelButtonText: "取消",
      inputValidator: (v) => (v && v.trim() ? true : "场景名称不能为空"),
    });
    const name = value.trim();
    if (!name) return;
    busy.value = true;
    await createScenario({
      serviceId: props.serviceId,
      name,
      expectedRevision: props.revision,
    });
    ElMessage({ message: "场景已创建", type: "success" });
    emit("refresh");
  } catch {
    // 用户取消或 API 已提示
  } finally {
    busy.value = false;
  }
}

async function handleRename(scenario: Scenario) {
  if (scenario.isDefault) return;
  try {
    const { value } = await ElMessageBox.prompt("请输入新的场景名称", "重命名场景", {
      inputValue: scenario.name,
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      inputValidator: (v) => (v && v.trim() ? true : "场景名称不能为空"),
    });
    const name = value.trim();
    if (!name || name === scenario.name) return;
    busy.value = true;
    await renameScenario(scenario.id, name, props.revision);
    ElMessage({ message: "场景已重命名", type: "success" });
    emit("refresh");
  } catch {
    // 用户取消或 API 已提示
  } finally {
    busy.value = false;
  }
}

async function handleActivate(scenario: Scenario) {
  if (scenario.isActive) return;
  busy.value = true;
  try {
    await activateScenario(props.serviceId, scenario.id, props.revision);
    ElMessage({ message: `已激活场景：${scenario.name}`, type: "success" });
    emit("refresh");
  } catch {
    // 错误已由 API 提示
  } finally {
    busy.value = false;
  }
}

async function handleClone(scenario: Scenario) {
  try {
    const { value } = await ElMessageBox.prompt(
      `将复制场景「${scenario.name}」及其规则，请输入新场景名称`,
      "复制场景",
      {
        inputValue: `${scenario.name} 副本`,
        confirmButtonText: "复制",
        cancelButtonText: "取消",
        inputValidator: (v) => (v && v.trim() ? true : "场景名称不能为空"),
      },
    );
    const name = value.trim();
    if (!name) return;
    busy.value = true;
    await cloneScenario({
      sourceScenarioId: scenario.id,
      name,
      includeRules: true,
      expectedRevision: props.revision,
    });
    ElMessage({ message: "场景已复制（含规则）", type: "success" });
    emit("refresh");
  } catch {
    // 用户取消或 API 已提示
  } finally {
    busy.value = false;
  }
}

async function openDelete(scenario: Scenario) {
  if (scenario.isDefault) return;
  resetDelete();
  deleteTarget.value = scenario;
  busy.value = true;
  try {
    const result = await deleteScenario({
      scenarioId: scenario.id,
      policy: { type: "reject_if_not_empty" },
      dryRun: true,
      expectedRevision: props.revision,
    });
    deletePreview.value =
      result.preview ?? {
        scenarioId: scenario.id,
        scenarioName: scenario.name,
        ruleCount: scenario.ruleCount ?? 0,
        isActive: scenario.isActive,
        fallbackToDefault: scenario.isActive,
        targetScenarioId: null,
      };
    deleteActivateDefault.value = true;
    if (deletePreview.value.ruleCount > 0) {
      deletePolicyType.value = "reject_if_not_empty";
    }
  } catch {
    resetDelete();
  } finally {
    busy.value = false;
  }
}

function buildPolicy(): ScenarioDeletePolicy {
  if (deletePolicyType.value === "delete_rules") {
    return { type: "delete_rules" };
  }
  if (deletePolicyType.value === "move_rules_to") {
    return {
      type: "move_rules_to",
      targetScenarioId: deleteTargetScenarioId.value,
    };
  }
  return { type: "reject_if_not_empty" };
}

async function confirmDelete() {
  const target = deleteTarget.value;
  if (!target) return;
  if (deletePolicyType.value === "move_rules_to" && !deleteTargetScenarioId.value) {
    ElMessage({ message: "请选择规则要移动到的目标场景", type: "warning" });
    return;
  }
  if ((deletePreview.value?.ruleCount ?? 0) > 0) {
    try {
      await ElMessageBox.confirm(
        `场景「${target.name}」包含 ${deletePreview.value?.ruleCount} 条规则，确定按所选策略删除？`,
        "删除场景确认",
        { confirmButtonText: "确定删除", cancelButtonText: "取消", type: "warning" },
      );
    } catch {
      return;
    }
  }
  busy.value = true;
  try {
    const result: DeleteScenarioResult = await deleteScenario({
      scenarioId: target.id,
      policy: buildPolicy(),
      activateDefault: deleteActivateDefault.value,
      dryRun: false,
      expectedRevision: props.revision,
    });
    const parts = ["场景已删除"];
    if (result.deletedRules > 0) parts.push(`删除规则 ${result.deletedRules} 条`);
    if (result.movedRules > 0) parts.push(`移动规则 ${result.movedRules} 条`);
    if (result.fallbackToDefault) parts.push("已回退到 default 场景");
    ElMessage({ message: parts.join("，"), type: "success" });
    resetDelete();
    emit("refresh");
  } catch {
    // 错误已由 API 提示
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <el-dialog v-model="visible" title="场景管理" width="680px" append-to-body>
    <div class="scenario-toolbar">
      <p class="scenario-desc">
        规则按场景隔离；同一时间只有一个激活场景参与匹配。可切换顶部场景选择器或在此激活/管理场景。
      </p>
      <el-button type="primary" :loading="busy" @click="handleCreate">新建场景</el-button>
    </div>

    <div class="scenario-list">
      <div
        v-for="scenario in scenarios"
        :key="scenario.id"
        class="scenario-row"
        :class="{ 'is-active': scenario.isActive }"
      >
        <div class="scenario-row__main">
          <div class="scenario-row__name">
            {{ scenario.name }}
            <span v-if="scenario.isDefault" class="tag tag--default">default</span>
            <span v-if="scenario.isActive" class="tag tag--active">当前激活</span>
          </div>
          <div class="scenario-row__meta">
            规则数：{{ scenario.ruleCount ?? "-" }} · ID：<code>{{ scenario.id }}</code>
          </div>
        </div>
        <div class="scenario-row__actions">
          <el-button
            size="small"
            :disabled="scenario.isActive || busy"
            @click="handleActivate(scenario)"
          >
            {{ scenario.isActive ? "已激活" : "激活" }}
          </el-button>
          <el-button
            size="small"
            :disabled="scenario.isDefault || busy"
            @click="handleRename(scenario)"
          >
            重命名
          </el-button>
          <el-button size="small" :disabled="busy" @click="handleClone(scenario)">
            复制
          </el-button>
          <el-button
            size="small"
            type="danger"
            plain
            :disabled="scenario.isDefault || busy"
            @click="openDelete(scenario)"
          >
            删除
          </el-button>
        </div>
      </div>
      <div v-if="scenarios.length === 0" class="scenario-empty">暂无场景</div>
    </div>

    <div v-if="deleteTarget && deletePreview" class="delete-panel">
      <div class="delete-panel__title">
        删除场景「{{ deletePreview.scenarioName }}」影响预览
      </div>
      <div class="delete-panel__meta">
        <span>规则数：<b>{{ deletePreview.ruleCount }}</b></span>
        <span>是否激活：<b>{{ deletePreview.isActive ? "是" : "否" }}</b></span>
        <span>回退 default：<b>{{ deletePreview.fallbackToDefault ? "是" : "否" }}</b></span>
      </div>

      <div class="delete-panel__policies">
        <div class="delete-panel__label">规则处理策略</div>
        <el-radio-group v-model="deletePolicyType" class="delete-policy-group">
          <el-radio value="reject_if_not_empty">拒绝删除（非空时报错）</el-radio>
          <el-radio value="delete_rules">同时删除场景内规则</el-radio>
          <el-radio value="move_rules_to">将规则移动到其它场景</el-radio>
        </el-radio-group>
        <el-select
          v-if="deletePolicyType === 'move_rules_to'"
          v-model="deleteTargetScenarioId"
          placeholder="选择目标场景"
          style="width: 260px; margin-top: 8px"
        >
          <el-option
            v-for="item in otherScenarios"
            :key="item.id"
            :label="item.name"
            :value="item.id"
          />
        </el-select>
      </div>

      <div class="delete-panel__switch">
        <el-switch v-model="deleteActivateDefault" />
        <span>若删除的是激活场景，自动回退到 default 场景</span>
      </div>

      <div class="delete-panel__actions">
        <el-button @click="resetDelete">取消</el-button>
        <el-button type="danger" :loading="busy" @click="confirmDelete">确认删除</el-button>
      </div>
    </div>

    <template #footer>
      <el-button type="primary" @click="visible = false">关闭</el-button>
    </template>
  </el-dialog>
</template>

<style scoped>
.scenario-toolbar {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  margin-bottom: 16px;
}

.scenario-desc {
  font-size: 13px;
  color: #86868b;
  line-height: 1.6;
  margin: 0;
}

.scenario-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 320px;
  overflow-y: auto;
}

.scenario-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 14px;
  border-radius: 10px;
  background: #fafafa;
  border: 1px solid transparent;
}

.scenario-row.is-active {
  border-color: rgba(0, 113, 227, 0.35);
  background: rgba(0, 113, 227, 0.04);
}

.scenario-row__main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.scenario-row__name {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
}

.scenario-row__meta {
  font-size: 12px;
  color: #86868b;
  word-break: break-all;
}

.scenario-row__meta code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 11px;
}

.scenario-row__actions {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}

.tag {
  padding: 1px 7px;
  border-radius: 10px;
  font-size: 11px;
  font-weight: 500;
}

.tag--default {
  background: #e8e8ed;
  color: #555;
}

.tag--active {
  background: rgba(52, 199, 89, 0.16);
  color: #1c9c42;
}

.scenario-empty {
  padding: 20px;
  text-align: center;
  color: #a1a1a6;
  font-size: 13px;
}

.delete-panel {
  margin-top: 16px;
  padding: 14px;
  border-radius: 10px;
  background: #fff5f5;
  border: 1px solid #fde2e2;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.delete-panel__title {
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
}

.delete-panel__meta {
  display: flex;
  flex-wrap: wrap;
  gap: 16px;
  font-size: 13px;
  color: #555;
}

.delete-panel__label {
  font-size: 13px;
  font-weight: 500;
  color: #1d1d1f;
  margin-bottom: 6px;
}

.delete-policy-group {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 6px;
}

.delete-panel__switch {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 13px;
  color: #1d1d1f;
}

.delete-panel__actions {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
}
</style>

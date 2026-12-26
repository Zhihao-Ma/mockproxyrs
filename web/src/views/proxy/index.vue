<script setup lang="ts">
import { reactive, ref, computed, onMounted, onUnmounted, watch, nextTick } from "vue";
import { useRoute, useRouter } from "vue-router";
import { ElMessage, ElMessageBox } from "element-plus";
import {
  activateScenario,
  addResponseVariant,
  addRuleGroup,
  analyzeRuleConflicts,
  createRule,
  deleteResponseVariant,
  deleteRule,
  deleteRuleGroup,
  deleteRulesByService,
  getService,
  listNacosConnections,
  listProfiles,
  listRuleGroups,
  listRules,
  listScenarios,
  onRevisionConflict,
  renameResponseVariant,
  renameRuleGroup,
  restartService,
  retryNacosRegistration,
  selectResponseVariant,
  setAllRulesEnabled,
  setGroupRulesEnabled,
  setRuleEnabled,
  setRuleFault,
  setRuleGroup,
  setRuleMode,
  startService,
  stopService,
  subscribeRuleChanges,
  updateResponseVariant,
  updateRule,
} from "@/api";
import type {
  BankProfileView,
  ChangeEvent,
  Charset,
  ConflictReport,
  ConflictRuleRef,
  ConflictSeverity,
  ConflictType,
  CreateRuleParams,
  FaultConfig,
  FaultType,
  Method,
  MockRule,
  MockServiceDetail,
  NacosConnectionView,
  RuleConflict,
  RuleGroupDeleteResult,
  RuleGroupSummary,
  RuleMode,
  RuleSource,
  Scenario,
  UpdateRuleParams,
} from "@/types";
import ResponseEditor from "@/components/ResponseEditor.vue";
import ScenariosDialog from "@/components/ScenariosDialog.vue";
import ServiceEditDialog from "@/components/ServiceEditDialog.vue";
import TriStateSwitch from "@/components/TriStateSwitch.vue";
import { useLayoutStore } from "@/stores";
import {
  cloneResponseSpec,
  defaultResponseSpec,
  normalizeResponseSpec,
  validateResponseSpec,
} from "@/utils/response";
import { Fold, Expand, Delete } from "@element-plus/icons-vue";

const route = useRoute();
const router = useRouter();
const layoutStore = useLayoutStore();

const serviceId = computed(() => String(route.query.id ?? ""));

// ==================== 选项定义 ====================

const methodOptions: { value: Method; label: string }[] = [
  { value: "ALL", label: "ALL" },
  { value: "GET", label: "GET" },
  { value: "POST", label: "POST" },
  { value: "PUT", label: "PUT" },
  { value: "DELETE", label: "DELETE" },
  { value: "PATCH", label: "PATCH" },
  { value: "HEAD", label: "HEAD" },
  { value: "OPTIONS", label: "OPTIONS" },
];

const modeOptions: { value: RuleMode; label: string }[] = [
  { value: "mock", label: "Mock（返回本地响应）" },
  { value: "forward", label: "转发（forward）" },
  { value: "record", label: "录制（record）" },
  { value: "mock_and_record", label: "Mock 并记录（转发并返回 Mock）" },
];

const faultOptions: { value: FaultType; label: string }[] = [
  { value: "none", label: "无故障" },
  { value: "status_error", label: "状态码错误" },
  { value: "timeout", label: "超时" },
  { value: "connection_reset", label: "连接重置" },
  { value: "malformed", label: "畸形响应" },
  { value: "truncated", label: "截断响应" },
];

// ==================== 页面状态 ====================

interface RuleVM extends MockRule {
  /** 客户端 key：已保存规则用 id，未保存新规则用临时 key */
  _key: string;
  /** 上次从后端加载/保存成功后的规范化快照；未保存新规则为 null */
  _snapshot: MockRule | null;
}

const UNGROUPED_KEY = "__ungrouped__";

const service = ref<MockServiceDetail | null>(null);
const scenarios = ref<Scenario[]>([]);
const rules = ref<RuleVM[]>([]);
const groups = ref<RuleGroupSummary[]>([]);
const profiles = ref<BankProfileView[]>([]);
const nacosConnections = ref<NacosConnectionView[]>([]);
const loading = ref(false);
const serviceEditVisible = ref(false);
const scenariosDialogVisible = ref(false);

/** 折叠状态：key 为 RuleVM._key，true=收起；缺省视为展开 */
const collapsed = ref<Record<string, boolean>>({});
const contentEl = ref<HTMLElement | null>(null);
const sidebarEl = ref<HTMLElement | null>(null);
const hoveredKey = ref("");
const hoveredGroupKey = ref("");

// ==================== 规则分组 / 选中 / 筛选 ====================

/** 唯一选中项：同一时刻最多选中一个分组或一条规则 */
const selectedGroupId = ref<string | null>(null);
const selectedRuleKey = ref<string | null>(null);

/** 侧边栏分组折叠（默认展开） */
const sidebarGroupCollapsed = ref<Record<string, boolean>>({});
/** 规则页分组区块折叠：key 为 groupId 或 UNGROUPED_KEY（默认展开） */
const mainGroupCollapsed = ref<Record<string, boolean>>({});

/** 规则页筛选：all=全部分组 + 未分组；current=当前选中项对应分组/未分组 */
const filterMode = ref<"all" | "current">("all");

/** 分组就地重命名 */
const renamingGroupId = ref("");
const groupRenameDraft = ref("");
let groupRenameInput: HTMLInputElement | null = null;

/** 批量启停操作中标记：group:<id> / service:<id> */
const pendingBatchKeys = reactive(new Set<string>());
/** 本地发起的单条删除中的规则 id，用于区分外部删除事件 */
const deletingRuleIds = reactive(new Set<string>());
/** 删除分组请求中的分组 id，防重复触发 */
const deletingGroupIds = reactive(new Set<string>());

/** 服务加载代次：丢弃过期异步结果 */
let loadGeneration = 0;
/** 静默合并刷新（MCP 场景/导入变更等）的请求代次：只接受最新一次响应 */
let rulesRefreshSeq = 0;

// ==================== 冲突提示状态 ====================

const conflictReport = ref<ConflictReport | null>(null);
const conflictDialogVisible = ref(false);
let conflictRequestSeq = 0;
let conflictTimer: ReturnType<typeof setTimeout> | null = null;
/** 「在全部规则中查看」等多目标短暂高亮集合（RuleVM._key） */
const highlightedRuleKeys = ref<Set<string>>(new Set<string>());
let highlightTimer: ReturnType<typeof setTimeout> | null = null;

// ==================== 拖拽状态 ====================

interface DropTargetGroup {
  kind: "group";
  id: string;
}
interface DropTargetUngrouped {
  kind: "ungrouped";
}
type DropTarget = DropTargetGroup | DropTargetUngrouped;

const dragState = reactive<{
  draggingRuleKey: string | null;
  dropTarget: DropTarget | null;
}>({
  draggingRuleKey: null,
  dropTarget: null,
});
const dragGhost = ref<{ x: number; y: number; label: string; method: Method } | null>(null);

// ==================== 规范化 / 快照 / 脏检查 ====================

function normalizeRule(rule: MockRule): MockRule {
  const revision = rule.revision ?? 0;
  const variants = (rule.responseVariants ?? []).map((v, index) => {
    const response = normalizeResponseSpec(
      v.response ?? { kind: v.kind, body: v.content },
    );
    return {
      ...v,
      position: v.position ?? index,
      response,
      kind: response.kind,
      content: response.body,
      revision: v.revision ?? revision,
    };
  });
  return {
    ...rule,
    groupId: rule.groupId ?? null,
    name: rule.name ?? null,
    scenarioId: rule.scenarioId ?? "",
    method: rule.method ?? "ALL",
    priority: typeof rule.priority === "number" ? rule.priority : 0,
    mode: rule.mode ?? "mock",
    delayMs: rule.delayMs ?? null,
    conditions: {
      headers: (rule.conditions?.headers ?? []).map((c) => ({ ...c })),
      query: (rule.conditions?.query ?? []).map((c) => ({ ...c })),
    },
    fault: rule.fault ? cloneFault(rule.fault) : null,
    response: normalizeResponseSpec(rule.response),
    responseVariants: variants,
    selectedVariantId: rule.selectedVariantId ?? null,
    source: rule.source ?? "manual",
    requiresModeChoice: Boolean(rule.requiresModeChoice),
    revision,
    createdAt: rule.createdAt ?? 0,
    updatedAtMs: rule.updatedAtMs ?? 0,
  };
}

function cloneFault(fault: FaultConfig): FaultConfig {
  return JSON.parse(JSON.stringify(fault)) as FaultConfig;
}

function snapshotOf(rule: MockRule): MockRule {
  return {
    ...rule,
    conditions: {
      headers: rule.conditions.headers.map((c) => ({ ...c })),
      query: rule.conditions.query.map((c) => ({ ...c })),
    },
    fault: rule.fault ? cloneFault(rule.fault) : null,
    response: cloneResponseSpec(rule.response),
    responseVariants: rule.responseVariants.map((v) => ({
      ...v,
      response: cloneResponseSpec(v.response),
    })),
  };
}

function ruleOwnFields(rule: MockRule) {
  return {
    name: rule.name ?? null,
    urlPattern: rule.urlPattern,
    isRegex: rule.isRegex,
    method: rule.method,
    priority: rule.priority,
    enabled: rule.enabled,
    mode: rule.mode,
    delayMs: rule.delayMs ?? null,
    conditions: rule.conditions,
    fault: rule.fault,
    response: rule.response,
    scenarioId: rule.scenarioId,
  };
}

function jsonEqual(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

function ruleFieldsEqual(a: MockRule, b: MockRule): boolean {
  return jsonEqual(ruleOwnFields(a), ruleOwnFields(b));
}

function variantDirty(rule: RuleVM): boolean {
  const snap = rule._snapshot;
  if (!snap) return true;
  if (rule.responseVariants.length !== snap.responseVariants.length) return true;
  for (const variant of rule.responseVariants) {
    const old = snap.responseVariants.find((v) => v.id === variant.id);
    if (!old || old.name !== variant.name || !jsonEqual(old.response, variant.response)) {
      return true;
    }
  }
  return false;
}

function isDirty(rule: RuleVM): boolean {
  if (rule._snapshot === null) return true;
  return !ruleFieldsEqual(rule, rule._snapshot) || variantDirty(rule);
}

function ruleIndex(rule: RuleVM): number {
  return rules.value.indexOf(rule);
}

// ==================== 分组 / 排序 / 选中 / 筛选纯函数 ====================

function sortGroups() {
  groups.value.sort(
    (a, b) => (b.createdAt ?? 0) - (a.createdAt ?? 0) || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0),
  );
}

function sortRulesByCreatedAtDesc() {
  rules.value.sort((a, b) => {
    const diff = (b.createdAt ?? 0) - (a.createdAt ?? 0);
    if (diff !== 0) return diff;
    const aid = a.id || "";
    const bid = b.id || "";
    return bid < aid ? -1 : bid > aid ? 1 : 0;
  });
}

function upsertGroup(group: RuleGroupSummary) {
  if (!group || group.serviceId !== serviceId.value) return;
  const index = groups.value.findIndex((g) => g.id === group.id);
  if (index >= 0) {
    groups.value[index] = { ...groups.value[index], ...group };
  } else {
    groups.value.push({ ...group });
  }
  sortGroups();
}

/** 未知的 groupId 统一视为未分组 */
function resolveGroupKey(groupId: string | null | undefined): string | null {
  if (!groupId) return null;
  return groups.value.some((g) => g.id === groupId) ? groupId : null;
}

function groupDisplayName(group: RuleGroupSummary): string {
  const name = group.name?.trim();
  return name ? name : "未命名分组";
}

function groupNameById(groupId: string): string {
  const group = groups.value.find((g) => g.id === groupId);
  return group ? groupDisplayName(group) : "未命名分组";
}

function rulesByGroup(groupId: string | null): RuleVM[] {
  return rules.value.filter((rule) => resolveGroupKey(rule.groupId) === groupId);
}

function savedRulesCountForGroup(groupId: string): number {
  return rules.value.filter((rule) => rule.id && resolveGroupKey(rule.groupId) === groupId).length;
}

function groupKeyOfRule(rule: RuleVM): string {
  return resolveGroupKey(rule.groupId) ?? UNGROUPED_KEY;
}

const UNGROUPED_GROUP_PLACEHOLDER: RuleGroupSummary = {
  id: UNGROUPED_KEY,
  serviceId: "",
  name: "未分组",
  createdAt: 0,
  ruleCount: 0,
  enabledCount: 0,
};

interface SidebarSection {
  key: string;
  group: RuleGroupSummary;
  name: string;
  isUngrouped: boolean;
  collapsed: boolean;
  rules: RuleVM[];
  count: number;
}

const sidebarSections = computed<SidebarSection[]>(() => {
  const sections: SidebarSection[] = sortedGroups.value.map((group) => {
    const collapsed = isSidebarGroupCollapsed(group.id);
    return {
      key: group.id,
      group,
      name: groupDisplayName(group),
      isUngrouped: false,
      collapsed,
      rules: collapsed ? [] : rulesByGroup(group.id),
      count: savedRulesCountForGroup(group.id),
    };
  });
  const ungroupedRules = rulesByGroup(null);
  if (ungroupedRules.length > 0) {
    sections.push({
      key: UNGROUPED_KEY,
      group: UNGROUPED_GROUP_PLACEHOLDER,
      name: "未分组",
      isUngrouped: true,
      collapsed: false,
      rules: ungroupedRules,
      count: ungroupedRules.filter((r) => r.id).length,
    });
  }
  return sections;
});

const sortedGroups = computed(() =>
  [...groups.value].sort(
    (a, b) => (b.createdAt ?? 0) - (a.createdAt ?? 0) || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0),
  ),
);

interface RuleSection {
  key: string;
  group: RuleGroupSummary | null;
  name: string;
  isUngrouped: boolean;
  rules: RuleVM[];
  savedCount: number;
  enabledCount: number;
}

function makeRuleSection(group: RuleGroupSummary | null, key: string, name: string): RuleSection {
  const sectionRules = rulesByGroup(group ? group.id : null);
  const saved = sectionRules.filter((r) => r.id);
  return {
    key,
    group,
    name,
    isUngrouped: group === null,
    rules: sectionRules,
    savedCount: saved.length,
    enabledCount: saved.filter((r) => r.enabled).length,
  };
}

const allRuleSections = computed<RuleSection[]>(() => {
  const sections = sortedGroups.value.map((group) =>
    makeRuleSection(group, group.id, groupDisplayName(group)),
  );
  const ungrouped = rulesByGroup(null);
  if (ungrouped.length > 0) {
    sections.push(makeRuleSection(null, UNGROUPED_KEY, "未分组"));
  }
  return sections;
});

type CurrentScope = { kind: "group"; id: string } | { kind: "ungrouped" } | null;

const currentScope = computed<CurrentScope>(() => {
  if (selectedGroupId.value && groups.value.some((g) => g.id === selectedGroupId.value)) {
    return { kind: "group", id: selectedGroupId.value };
  }
  if (selectedRuleKey.value) {
    const rule = rules.value.find((r) => r._key === selectedRuleKey.value);
    if (rule) {
      const groupId = resolveGroupKey(rule.groupId);
      return groupId ? { kind: "group", id: groupId } : { kind: "ungrouped" };
    }
  }
  return null;
});

const currentScopeKey = computed(() => {
  const scope = currentScope.value;
  if (!scope) return "__none__";
  return scope.kind === "group" ? scope.id : UNGROUPED_KEY;
});

const canUseCurrentFilter = computed(() => currentScope.value !== null);

const filterHintText = computed(() =>
  canUseCurrentFilter.value ? "" : "请先在规则列表选择分组或规则",
);

const visibleSections = computed<RuleSection[]>(() => {
  if (filterMode.value === "current") {
    const scope = currentScope.value;
    if (scope) {
      if (scope.kind === "group") {
        return allRuleSections.value.filter((s) => !s.isUngrouped && s.key === scope.id);
      }
      const existing = allRuleSections.value.find((s) => s.isUngrouped);
      if (existing) return [existing];
      return [
        {
          key: UNGROUPED_KEY,
          group: null,
          name: "未分组",
          isUngrouped: true,
          rules: [],
          savedCount: 0,
          enabledCount: 0,
        },
      ];
    }
  }
  return allRuleSections.value;
});

const visibleRuleList = computed(() => visibleSections.value.flatMap((s) => s.rules));

function reconcileSelection() {
  if (selectedGroupId.value && !groups.value.some((g) => g.id === selectedGroupId.value)) {
    selectedGroupId.value = null;
  }
  if (selectedRuleKey.value && !rules.value.some((r) => r._key === selectedRuleKey.value)) {
    selectedRuleKey.value = null;
  }
  if (selectedRuleKey.value) selectedGroupId.value = null;
  // 仅当筛选为 current 且确认选中项失效时才回退 all（不做瞬时 watch）
  if (filterMode.value === "current" && !currentScope.value) {
    filterMode.value = "all";
  }
}

function selectGroup(group: RuleGroupSummary) {
  selectedGroupId.value = group.id;
  selectedRuleKey.value = null;
}

function onFilterModeChange(value: string | number | boolean | undefined) {
  if (value === "current") {
    if (!currentScope.value) {
      ElMessage({ message: "请先在规则列表选择分组或规则", type: "info" });
      return;
    }
    filterMode.value = "current";
    return;
  }
  if (value === "all") {
    filterMode.value = "all";
  }
}

// ==================== 规则元数据合并 / 批量补丁 / 分组删除 ====================

/**
 * 只合并分组归属与不可变 createdAt（含 _snapshot 对应字段），不覆盖本地未保存编辑。
 * 若服务端其它字段与本地快照一致（仅元数据变更），则推进 revision，避免后续保存误报冲突。
 */
function mergeRuleMetadata(local: RuleVM, server: MockRule) {
  local.groupId = server.groupId ?? null;
  local.createdAt = server.createdAt ?? local.createdAt;
  if (local._snapshot) {
    local._snapshot.groupId = local.groupId;
    local._snapshot.createdAt = local.createdAt;
    const metadataOnly =
      jsonEqual(ruleOwnFields(server), ruleOwnFields(local._snapshot)) &&
      jsonEqual(server.responseVariants, local._snapshot.responseVariants);
    if (metadataOnly && typeof server.revision === "number") {
      local.revision = server.revision;
      local._snapshot.revision = server.revision;
    }
  }
}

/** 批量启停统一幂等应用（命令返回值与 batchEnabled 事件共用） */
function applyBatchEnabled(
  sid: string,
  ruleIds: string[],
  enabled: boolean,
  revision?: number,
) {
  if (sid !== serviceId.value) return;
  const ids = new Set(ruleIds);
  for (const rule of rules.value) {
    if (rule.id && ids.has(rule.id)) {
      rule.enabled = enabled;
      if (rule._snapshot) rule._snapshot.enabled = enabled;
      // 本端已把这次批量补丁并入本地与快照（即使规则还有其它未保存编辑），推进 revision
      if (revision) {
        rule.revision = revision;
        if (rule._snapshot) rule._snapshot.revision = revision;
      }
    }
  }
}

/** 分组删除统一幂等应用（命令返回值与 ruleGroupDeleted 事件共用） */
function applyGroupDeleted(result: RuleGroupDeleteResult, revision?: number) {
  if (result.serviceId !== serviceId.value) return;
  const affectedIds = new Set(result.ruleIds);
  groups.value = groups.value.filter((g) => g.id !== result.groupId);
  delete sidebarGroupCollapsed.value[result.groupId];
  delete mainGroupCollapsed.value[result.groupId];
  pendingBatchKeys.delete(`group:${result.groupId}`);
  if (renamingGroupId.value === result.groupId) renamingGroupId.value = "";
  if (result.deleteRules) {
    const ids = new Set(result.ruleIds);
    rules.value = rules.value.filter((rule) => {
      if (rule.id && ids.has(rule.id)) {
        delete collapsed.value[rule._key];
        if (highlightedRuleKeys.value.has(rule._key)) {
          const next = new Set(highlightedRuleKeys.value);
          next.delete(rule._key);
          highlightedRuleKeys.value = next;
        }
        return false;
      }
      return true;
    });
  }
  // 无条件把所有仍存在的本地规则（含未保存草稿）中属于被删分组的归属归一为未分组
  for (const rule of rules.value) {
    if (rule.groupId === result.groupId) {
      rule.groupId = null;
      if (rule._snapshot) rule._snapshot.groupId = null;
    }
  }
  // 保留规则模式：组内规则（result.ruleIds）的归属变更已并入本地与快照，推进 revision，
  // 避免脏规则随后保存误触发 REVISION_CONFLICT 重载丢编辑（命令路径无 revision，事件到达时补齐）
  if (!result.deleteRules && revision) {
    for (const rule of rules.value) {
      if (rule.id && affectedIds.has(rule.id)) {
        rule.revision = revision;
        if (rule._snapshot) rule._snapshot.revision = revision;
      }
    }
  }
  reconcileSelection();
}

/** 清空规则统一幂等应用（保留分组） */
function applyRulesCleared(sid?: string) {
  if (sid && sid !== serviceId.value) return;
  rules.value = [];
  collapsed.value = {};
  highlightedRuleKeys.value = new Set();
  selectedGroupId.value = null;
  selectedRuleKey.value = null;
  reconcileSelection();
}

// ==================== 冲突提示计算与刷新 ====================

const primaryConflicts = computed<RuleConflict[]>(() =>
  (conflictReport.value?.conflicts ?? []).filter((c) => c.severity !== "info"),
);

const infoConflicts = computed<RuleConflict[]>(() =>
  (conflictReport.value?.conflicts ?? []).filter((c) => c.severity === "info"),
);

const conflictDialogGroups = computed(() => {
  const groups: {
    key: string;
    title: string;
    collapsible: boolean;
    conflicts: RuleConflict[];
  }[] = [];
  if (primaryConflicts.value.length > 0) {
    groups.push({
      key: "primary",
      title: `需要关注的冲突（${primaryConflicts.value.length}）`,
      collapsible: false,
      conflicts: primaryConflicts.value,
    });
  }
  if (infoConflicts.value.length > 0) {
    groups.push({
      key: "info",
      title: `低优先级提示（${infoConflicts.value.length}）`,
      collapsible: true,
      conflicts: infoConflicts.value,
    });
  }
  return groups;
});

const conflictCountsByRuleId = computed(() => {
  const counts = new Map<string, number>();
  for (const conflict of primaryConflicts.value) {
    const ids = new Set(conflict.rules.map((r) => r.ruleId));
    for (const id of ids) counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  return counts;
});

function ruleConflictCount(rule: RuleVM): number {
  if (!rule.id) return 0;
  return conflictCountsByRuleId.value.get(rule.id) ?? 0;
}

function ruleConflictSeverity(ruleId: string): ConflictSeverity | null {
  let found: ConflictSeverity | null = null;
  for (const conflict of primaryConflicts.value) {
    if (!conflict.rules.some((r) => r.ruleId === ruleId)) continue;
    if (conflict.severity === "error") return "error";
    found = conflict.severity;
  }
  return found;
}

function ruleConflictAria(rule: RuleVM): string {
  const count = ruleConflictCount(rule);
  if (!count) return "";
  const severity = ruleConflictSeverity(rule.id);
  return `该规则涉及 ${count} 处规则冲突（最高级别：${conflictSeverityLabel(severity ?? "warning")}）`;
}

function ruleConflictTooltip(rule: RuleVM): string {
  if (!rule.id) return "";
  const messages = primaryConflicts.value
    .filter((c) => c.rules.some((r) => r.ruleId === rule.id))
    .map((c) => c.message);
  return messages.length ? messages.join("\n") : "查看规则冲突";
}

function sectionConflictCount(section: RuleSection): number {
  if (!primaryConflicts.value.length) return 0;
  const target = section.isUngrouped ? null : section.key;
  let count = 0;
  for (const conflict of primaryConflicts.value) {
    // 同一冲突内多条同组规则只计一次
    if (conflict.rules.some((ref) => resolveGroupKey(ref.groupId) === target)) count++;
  }
  return count;
}

function conflictTypeLabel(type: ConflictType): string {
  switch (type) {
    case "exactDuplicate":
      return "精确规则重复";
    case "regexDuplicate":
      return "正则规则重复";
    case "exactShadowsRegex":
      return "精确规则遮挡正则";
    default:
      return type;
  }
}

function conflictSeverityLabel(severity: ConflictSeverity): string {
  switch (severity) {
    case "error":
      return "错误";
    case "warning":
      return "警告";
    case "info":
      return "提示";
    default:
      return severity;
  }
}

function conflictRuleGroupLabel(ref: ConflictRuleRef): string {
  if (!ref.groupId) return "未分组";
  const name = ref.groupName?.trim();
  return name ? name : "未命名分组";
}

function resetConflictState() {
  if (conflictTimer) {
    clearTimeout(conflictTimer);
    conflictTimer = null;
  }
  conflictRequestSeq++;
  conflictReport.value = null;
  conflictDialogVisible.value = false;
}

/** 约 200ms 防抖 + 请求代次；仅规则/分组/启停等变更后调用 */
function scheduleAnalyzeConflicts() {
  const sid = service.value?.id;
  if (!sid) return;
  const seq = ++conflictRequestSeq;
  if (conflictTimer) clearTimeout(conflictTimer);
  conflictTimer = setTimeout(() => {
    conflictTimer = null;
    void analyzeConflicts(sid, seq);
  }, 200);
}

async function analyzeConflicts(sid: string, seq: number) {
  if (seq !== conflictRequestSeq) return;
  try {
    const report = await analyzeRuleConflicts(sid);
    if (seq !== conflictRequestSeq) return;
    if (service.value?.id !== sid || serviceId.value !== sid) return;
    if (report.serviceId !== sid) return;
    conflictReport.value = report;
  } catch {
    // 错误已由 API 层提示；保留旧报告，等待下一次触发
  }
}

function openConflictDialog() {
  conflictDialogVisible.value = true;
}

// ==================== Revision 同步 ====================

/** 服务级 revision 广播到本页所有对象（exceptRule 保留旧版本用于冲突检测） */
function applyRevision(rev: number, exceptRule?: RuleVM) {
  if (!rev) return;
  if (service.value) service.value.revision = rev;
  for (const scenario of scenarios.value) scenario.revision = rev;
  for (const rule of rules.value) {
    if (rule === exceptRule) continue;
    // 未保存的脏规则保留旧 revision，保存时仍能触发 REVISION_CONFLICT（MCP-04）
    if (isDirty(rule)) continue;
    rule.revision = rev;
  }
}

function applyServerRule(local: RuleVM, serverRule: MockRule) {
  const normalized = normalizeRule(serverRule);
  Object.assign(local, normalized, {
    responseVariants: normalized.responseVariants,
    selectedVariantId: normalized.selectedVariantId,
    _key: local._key,
    _snapshot: snapshotOf(normalized),
  });
  applyRevision(normalized.revision, local);
  scheduleAnalyzeConflicts();
}

function applyService(detail: MockServiceDetail) {
  service.value = detail;
  applyRevision(detail.revision);
}

// ==================== 服务加载 ====================

async function loadSupportData() {
  try {
    const [profileList, connections] = await Promise.all([
      listProfiles(),
      listNacosConnections(),
    ]);
    profiles.value = profileList;
    nacosConnections.value = connections;
  } catch {
    // 错误已由 API 层提示
  }
}

function resetServiceViewState() {
  selectedGroupId.value = null;
  selectedRuleKey.value = null;
  sidebarGroupCollapsed.value = {};
  mainGroupCollapsed.value = {};
  collapsed.value = {};
  filterMode.value = "all";
  renamingGroupId.value = "";
  renamingKey.value = "";
  hoveredKey.value = "";
  hoveredGroupKey.value = "";
  cancelDrag();
  resetConflictState();
  if (highlightTimer) {
    clearTimeout(highlightTimer);
    highlightTimer = null;
  }
  highlightedRuleKeys.value = new Set();
}

async function loadServiceData(
  id: string,
  options: { resetView?: boolean } = {},
): Promise<boolean> {
  const generation = ++loadGeneration;
  if (options.resetView) resetServiceViewState();
  if (!id) {
    service.value = null;
    rules.value = [];
    groups.value = [];
    scenarios.value = [];
    loading.value = false;
    return true;
  }
  loading.value = true;
  try {
    const [svc, groupList, ruleList, scenarioList] = await Promise.all([
      getService(id),
      listRuleGroups(id),
      listRules(id),
      listScenarios(id),
    ]);
    if (generation !== loadGeneration) return false;
    if (!svc) {
      service.value = null;
      rules.value = [];
      groups.value = [];
      scenarios.value = [];
      return false;
    }
    service.value = svc;
    scenarios.value = scenarioList;
    groups.value = [...groupList];
    sortGroups();
    const keepCollapsed = options.resetView ? {} : { ...collapsed.value };
    rules.value = ruleList.map((r) => {
      const normalized = normalizeRule(r);
      return {
        ...normalized,
        _key: normalized.id,
        _snapshot: snapshotOf(normalized),
      };
    });
    sortRulesByCreatedAtDesc();
    const next: Record<string, boolean> = {};
    for (const rule of rules.value) {
      next[rule._key] = keepCollapsed[rule._key] ?? true;
    }
    collapsed.value = next;
    applyRevision(svc.revision);
    if (!options.resetView) reconcileSelection();
    scheduleAnalyzeConflicts();
    return true;
  } catch {
    return false;
  } finally {
    if (generation === loadGeneration) loading.value = false;
  }
}

async function loadScenarios() {
  if (!service.value) return;
  try {
    const list = await listScenarios(service.value.id);
    scenarios.value = list;
    const rev = list[0]?.revision ?? 0;
    if (rev) applyRevision(rev);
  } catch {
    // 错误已由 API 层提示
  }
}

/** 服务端规则/分组/场景的静默合并刷新（保留本地未保存的脏规则） */
async function refreshRulesFromServer() {
  const svc = service.value;
  if (!svc) return;
  const sid = svc.id;
  const generation = loadGeneration;
  const seq = ++rulesRefreshSeq;
  try {
    const [ruleList, groupList, scenarioList] = await Promise.all([
      listRules(sid),
      listRuleGroups(sid),
      listScenarios(sid),
    ]);
    if (
      seq !== rulesRefreshSeq ||
      generation !== loadGeneration ||
      serviceId.value !== sid ||
      service.value?.id !== sid
    ) {
      return;
    }
    groups.value = [...groupList];
    sortGroups();
    if (scenarioList.length > 0) scenarios.value = scenarioList;
    const serverById = new Map<string, MockRule>();
    for (const r of ruleList) {
      const normalized = normalizeRule(r);
      serverById.set(normalized.id, normalized);
    }
    // 服务端已不存在的非草稿规则移除（MCP 删除场景规则 / 导入 prune）；脏规则给出丢失提示
    let lostDirty = false;
    rules.value = rules.value.filter((r) => {
      if (!r.id || serverById.has(r.id)) return true;
      if (isDirty(r) && !deletingRuleIds.has(r.id)) lostDirty = true;
      delete collapsed.value[r._key];
      return false;
    });
    if (lostDirty) {
      ElMessage({
        message: "有规则已在其它入口删除，未保存的修改已丢失",
        type: "warning",
      });
    }
    for (const serverRule of serverById.values()) {
      const local = rules.value.find((r) => r.id === serverRule.id);
      if (!local) {
        rules.value.push({
          ...serverRule,
          _key: serverRule.id,
          _snapshot: snapshotOf(serverRule),
        });
        collapsed.value[serverRule.id] = collapsed.value[serverRule.id] ?? true;
      } else if (isDirty(local)) {
        mergeRuleMetadata(local, serverRule);
      } else {
        applyServerRule(local, serverRule);
      }
    }
    sortRulesByCreatedAtDesc();
    reconcileSelection();
    scheduleAnalyzeConflicts();
  } catch {
    // 静默刷新失败不打断当前页面
  }
}

async function refreshServiceQuietly() {
  if (!service.value) return;
  try {
    const svc = await getService(service.value.id);
    if (svc) {
      service.value = svc;
      applyRevision(svc.revision);
    }
  } catch {
    // 忽略静默刷新失败
  }
}

// ==================== 服务摘要展示 ====================

const activeScenario = computed(
  () => scenarios.value.find((s) => s.isActive) ?? scenarios.value.find((s) => s.isDefault) ?? null,
);

const profileDefaultCharset = computed<Charset | null>(() => {
  const pid = service.value?.profileId;
  if (!pid) return null;
  return profiles.value.find((p) => p.id === pid)?.defaultCharset ?? null;
});

function serviceStateLabel(state: MockServiceDetail["state"] | undefined): string {
  switch (state) {
    case "starting":
      return "启动中";
    case "running":
      return "运行中";
    case "stopping":
      return "停止中";
    case "error":
      return "错误";
    default:
      return "已停止";
  }
}

const upstreamSummary = computed(() => {
  const upstream = service.value?.upstream;
  if (!upstream || upstream.type === "none") return "无上游（仅 Mock）";
  if (upstream.type === "fixed") return `固定 URL：${upstream.url}`;
  return `Nacos：${upstream.serviceName}（连接 ${upstream.connectionId}${upstream.namespace ? `，namespace=${upstream.namespace}` : ""}${upstream.group ? `，group=${upstream.group}` : ""}，healthyOnly=${upstream.healthyOnly}，cacheTtlMs=${upstream.cacheTtlMs}）`;
});

const profileSummary = computed(() => {
  const pid = service.value?.profileId;
  if (!pid) return "未绑定";
  const profile = profiles.value.find((p) => p.id === pid);
  return profile ? `${profile.name}（${profile.key}，默认 charset ${profile.defaultCharset}）` : pid;
});

const nacosRegLabel = computed(() => {
  const reg = service.value?.nacosRegistration;
  if (!reg || reg.state === "disabled") {
    return service.value?.nacosRegister?.enabled ? "等待注册" : "未启用";
  }
  switch (reg.state) {
    case "pending":
      return "等待中";
    case "registering":
      return "注册中";
    case "registered":
      return reg.heartbeatDegraded ? "已注册（心跳降级）" : "已注册";
    case "retrying":
      return `重试中（第 ${reg.attempts} 次）：${reg.lastError}`;
    case "deregistering":
      return "注销中";
    case "error":
      return `注册失败：${reg.code} ${reg.message}`;
  }
});

const nacosRegClass = computed(() => {
  const reg = service.value?.nacosRegistration;
  if (!reg || reg.state === "disabled") return "";
  if (reg.state === "registered") return reg.heartbeatDegraded ? "is-warn" : "is-ok";
  if (reg.state === "error" || reg.state === "retrying") return "is-error";
  return "is-pending";
});

function onServiceSaved(saved: MockServiceDetail) {
  applyService(saved);
}

async function handleStartService() {
  if (!service.value) return;
  try {
    applyService(await startService(service.value.id));
    ElMessage({ message: "服务已启动", type: "success" });
  } catch {
    await refreshServiceQuietly();
  }
}

async function handleStopService() {
  if (!service.value) return;
  try {
    applyService(await stopService(service.value.id));
    ElMessage({ message: "服务已停止", type: "success" });
  } catch {
    await refreshServiceQuietly();
  }
}

async function handleRestartService() {
  if (!service.value) return;
  try {
    applyService(await restartService(service.value.id));
    ElMessage({ message: "服务已重启", type: "success" });
  } catch {
    await refreshServiceQuietly();
  }
}

async function handleRetryNacos() {
  if (!service.value) return;
  try {
    await retryNacosRegistration(service.value.id);
    ElMessage({ message: "已触发 Nacos 重新注册", type: "success" });
    await refreshServiceQuietly();
  } catch {
    // 错误已由 API 层提示
  }
}

async function onScenarioSelect(value: string) {
  if (!service.value) return;
  if (activeScenario.value?.id === value) return;
  try {
    const result = await activateScenario(service.value.id, value, service.value.revision);
    applyRevision(result.revision);
    await loadScenarios();
    scheduleAnalyzeConflicts();
    ElMessage({ message: "已切换激活场景", type: "success" });
  } catch {
    await loadScenarios();
    scheduleAnalyzeConflicts();
  }
}

// ==================== 规则列表 UI（折叠 / 侧栏 / 截断） ====================

const TRUNCATED_CLASS = "is-truncated";
const observedWindows = new Set<HTMLElement>();

const windowResizeObserver = new ResizeObserver((entries) => {
  for (const entry of entries) {
    const clip = (entry.target as HTMLElement).closest<HTMLElement>(".url-clip");
    if (clip) applyTruncation(clip);
  }
});

let bodyResizeObserver: ResizeObserver | null = null;

function isUrlTruncated(el: HTMLElement): boolean {
  const txt = el.querySelector<HTMLElement>(".url-clip__text");
  const win = el.querySelector<HTMLElement>(".url-clip__window");
  if (!txt || !win) return false;
  const winW = win.clientWidth;
  if (winW === 0) return false;
  return txt.getBoundingClientRect().width > winW;
}

function applyTruncation(clip: HTMLElement) {
  const next = isUrlTruncated(clip);
  if (clip.classList.contains(TRUNCATED_CLASS) !== next) {
    clip.classList.toggle(TRUNCATED_CLASS, next);
  }
}

function remeasureTruncated() {
  const current = new Set<HTMLElement>();
  for (const clip of document.querySelectorAll<HTMLElement>(".url-clip")) {
    applyTruncation(clip);
    const win = clip.querySelector<HTMLElement>(".url-clip__window");
    if (!win) continue;
    current.add(win);
    if (!observedWindows.has(win)) {
      windowResizeObserver.observe(win);
      observedWindows.add(win);
    }
  }
  const stale: HTMLElement[] = [];
  for (const win of observedWindows) {
    if (!current.has(win)) stale.push(win);
  }
  for (const win of stale) {
    windowResizeObserver.unobserve(win);
    observedWindows.delete(win);
  }
}

function onNavItemEnter(rule: RuleVM, e: MouseEvent) {
  if (renamingKey.value === rule._key) return;
  const clip = (e.currentTarget as HTMLElement).querySelector<HTMLElement>(".url-clip");
  if (clip && (rule.name || isUrlTruncated(clip))) {
    hoveredKey.value = rule._key;
  }
}

function onNavItemLeave() {
  hoveredKey.value = "";
}

function onNavGroupEnter(groupId: string) {
  if (renamingGroupId.value === groupId) return;
  hoveredGroupKey.value = groupId;
}

function onNavGroupLeave() {
  hoveredGroupKey.value = "";
}

function setupTruncationWatcher(): void {
  watch(
    [
      rules,
      groups,
      () => layoutStore.navVisible,
      collapsed,
      sidebarGroupCollapsed,
      mainGroupCollapsed,
      renamingKey,
      renamingGroupId,
      filterMode,
      selectedRuleKey,
      selectedGroupId,
    ],
    () => {
      nextTick(remeasureTruncated);
    },
    { deep: true },
  );
}

function isSidebarGroupCollapsed(groupId: string): boolean {
  return sidebarGroupCollapsed.value[groupId] === true;
}

function isMainGroupCollapsed(sectionKey: string): boolean {
  return mainGroupCollapsed.value[sectionKey] === true;
}

function toggleMainGroup(sectionKey: string) {
  mainGroupCollapsed.value[sectionKey] = !isMainGroupCollapsed(sectionKey);
}

function isCollapsed(rule: RuleVM): boolean {
  return collapsed.value[rule._key] === true;
}

function ruleLabel(rule: RuleVM): string {
  return rule.name || rule.urlPattern || "(未设置 URL)";
}

function sourceLabel(source: RuleSource): string {
  switch (source) {
    case "recorded":
      return "录制";
    case "har":
      return "HAR";
    case "openapi":
      return "OpenAPI";
    default:
      return "手动";
  }
}

function scenarioName(id: string): string {
  if (!id) return "-";
  return scenarios.value.find((s) => s.id === id)?.name ?? id;
}

function setRuleCollapsed(rule: RuleVM, value: boolean) {
  collapsed.value[rule._key] = value;
}

function toggleRule(rule: RuleVM) {
  if (isCollapsed(rule)) {
    expandRule(rule);
  } else {
    setRuleCollapsed(rule, true);
  }
}

async function expandRule(rule: RuleVM) {
  setRuleCollapsed(rule, false);
  await nextTick();
  scrollUrlInputToEnd(rule._key);
}

const urlInputs = new Map<string, { input?: HTMLInputElement }>();

function setUrlInputRef(key: string, el: unknown) {
  if (el) {
    urlInputs.set(key, el as { input?: HTMLInputElement });
  } else {
    urlInputs.delete(key);
  }
}

function scrollUrlInputToEnd(key: string) {
  const input = urlInputs.get(key)?.input;
  if (input) input.scrollLeft = input.scrollWidth;
}

function expandAll() {
  for (const section of visibleSections.value) {
    mainGroupCollapsed.value[section.key] = false;
    for (const rule of section.rules) {
      collapsed.value[rule._key] = false;
    }
  }
}

function collapseAll() {
  for (const section of visibleSections.value) {
    mainGroupCollapsed.value[section.key] = true;
    for (const rule of section.rules) {
      collapsed.value[rule._key] = true;
    }
  }
}

const allExpanded = computed(() => {
  if (visibleRuleList.value.length === 0) return false;
  return (
    visibleSections.value.every((s) => !isMainGroupCollapsed(s.key)) &&
    visibleRuleList.value.every((r) => !isCollapsed(r))
  );
});

function toggleExpandAll() {
  if (visibleRuleList.value.length === 0) return;
  if (allExpanded.value) {
    collapseAll();
  } else {
    expandAll();
  }
}

function isRuleInViewport(rule: RuleVM): boolean {
  const el = document.getElementById(rule._key);
  const scroll = contentEl.value;
  if (!el || !scroll) return false;
  const elRect = el.getBoundingClientRect();
  const scrollRect = scroll.getBoundingClientRect();
  return (
    elRect.top >= scrollRect.top &&
    elRect.top < scrollRect.bottom &&
    elRect.bottom > scrollRect.top
  );
}

function scrollSidebarRuleIntoView(key: string) {
  const root = sidebarEl.value;
  if (!root) return;
  for (const row of root.querySelectorAll<HTMLElement>("[data-nav-rule-key]")) {
    if (row.dataset.navRuleKey === key) {
      row.scrollIntoView({ block: "nearest" });
      return;
    }
  }
}

let suppressNavClickUntil = 0;

function suppressNextNavClick() {
  suppressNavClickUntil = Date.now() + 250;
}

function consumeSuppressedNavClick(): boolean {
  if (Date.now() < suppressNavClickUntil) {
    suppressNavClickUntil = 0;
    return true;
  }
  return false;
}

async function handleNavClick(rule: RuleVM) {
  if (consumeSuppressedNavClick()) return;
  const wasExpanded = !isCollapsed(rule);
  const wasVisibleBefore = wasExpanded && isRuleInViewport(rule);
  const previousScopeKey = currentScopeKey.value;
  selectedRuleKey.value = rule._key;
  selectedGroupId.value = null;
  const sectionKey = groupKeyOfRule(rule);
  const sectionWasCollapsed = isMainGroupCollapsed(sectionKey);
  if (sectionWasCollapsed) mainGroupCollapsed.value[sectionKey] = false;
  const scopeChanged = previousScopeKey !== currentScopeKey.value;
  if (scopeChanged || sectionWasCollapsed || filterMode.value === "current") {
    await nextTick();
  }
  if (wasExpanded && wasVisibleBefore) {
    setRuleCollapsed(rule, true);
    return;
  }
  if (isCollapsed(rule)) {
    await expandRule(rule);
  }
  await nextTick();
  scrollToAndHighlight(rule._key);
  scrollSidebarRuleIntoView(rule._key);
}

/** 程序定位入口（冲突定位、网络跳转统一使用）：按 id 或 _key 查找并展开/滚动/高亮 */
async function selectAndLocateRule(ruleIdOrKey: string): Promise<boolean> {
  if (!ruleIdOrKey) return false;
  const rule = rules.value.find((r) => r.id === ruleIdOrKey || r._key === ruleIdOrKey);
  if (!rule) return false;
  selectedRuleKey.value = rule._key;
  selectedGroupId.value = null;
  const groupId = resolveGroupKey(rule.groupId);
  if (groupId) sidebarGroupCollapsed.value[groupId] = false;
  mainGroupCollapsed.value[groupId ?? UNGROUPED_KEY] = false;
  collapsed.value[rule._key] = false;
  await nextTick();
  if (!document.getElementById(rule._key)) {
    await nextTick();
  }
  scrollToAndHighlight(rule._key);
  scrollSidebarRuleIntoView(rule._key);
  return true;
}

function onSidebarGroupClick(group: RuleGroupSummary) {
  selectGroup(group);
  sidebarGroupCollapsed.value[group.id] = !isSidebarGroupCollapsed(group.id);
}

async function locateConflictRule(ruleId: string) {
  conflictDialogVisible.value = false;
  const ok = await selectAndLocateRule(ruleId);
  if (!ok) {
    ElMessage({ message: "规则不存在或已删除，已刷新冲突提示", type: "warning" });
    scheduleAnalyzeConflicts();
  }
}

/** 「在全部规则中查看」：切到展示全部，展开所有参与规则的分组与卡片并短暂高亮 */
async function viewConflictInAllRules(conflict: RuleConflict) {
  conflictDialogVisible.value = false;
  filterMode.value = "all";
  const keys: string[] = [];
  for (const ref of conflict.rules) {
    const rule = rules.value.find((r) => r.id === ref.ruleId);
    if (!rule) continue;
    keys.push(rule._key);
    const groupId = resolveGroupKey(rule.groupId);
    if (groupId) sidebarGroupCollapsed.value[groupId] = false;
    mainGroupCollapsed.value[groupId ?? UNGROUPED_KEY] = false;
    collapsed.value[rule._key] = false;
  }
  if (keys.length === 0) {
    ElMessage({ message: "相关规则不存在或已删除，已刷新冲突提示", type: "warning" });
    scheduleAnalyzeConflicts();
    return;
  }
  if (keys.length < conflict.rules.length) {
    ElMessage({ message: "部分冲突规则已不存在，正在刷新冲突提示", type: "warning" });
    scheduleAnalyzeConflicts();
  }
  highlightedRuleKeys.value = new Set(keys);
  if (highlightTimer) clearTimeout(highlightTimer);
  await nextTick();
  const first = document.getElementById(keys[0]);
  first?.scrollIntoView({ behavior: "smooth", block: "center" });
  scrollSidebarRuleIntoView(keys[0]);
  highlightTimer = setTimeout(() => {
    highlightTimer = null;
    highlightedRuleKeys.value = new Set();
  }, 2000);
}

function scrollToAndHighlight(id: string) {
  const el = document.getElementById(id);
  if (!el) return;
  el.scrollIntoView({ behavior: "smooth", block: "center" });
  el.classList.add("highlight-flash");
  setTimeout(() => {
    el.classList.remove("highlight-flash");
  }, 800);
}

// ==================== 右键菜单 / 就地重命名 ====================

interface MenuItem {
  label: string;
  danger?: boolean;
  disabled?: boolean;
  checked?: boolean;
  children?: MenuItem[];
  run?: () => void | Promise<void>;
}

const contextMenu = reactive<{
  x: number;
  y: number;
  items: MenuItem[];
  trigger: HTMLElement | null;
  activeIndex: number;
  submenuOpenIndex: number | null;
  submenuActiveIndex: number;
}>({
  x: 0,
  y: 0,
  items: [],
  trigger: null,
  activeIndex: 0,
  submenuOpenIndex: null,
  submenuActiveIndex: 0,
});
const contextMenuEl = ref<HTMLElement | null>(null);
const submenuEl = ref<HTMLElement | null>(null);
const submenuFlipped = ref(false);

function setSubmenuEl(el: unknown) {
  submenuEl.value = (el as HTMLElement | null) ?? null;
}

function firstEnabledIndex(items: MenuItem[]): number {
  const idx = items.findIndex((item) => !item.disabled);
  return idx >= 0 ? idx : 0;
}

function nextEnabledIndex(items: MenuItem[], current: number, delta: number): number {
  if (items.length === 0) return 0;
  let idx = current;
  for (let step = 0; step < items.length; step++) {
    idx = (idx + delta + items.length) % items.length;
    if (!items[idx].disabled) return idx;
  }
  return current;
}

function focusMenuItem(
  root: HTMLElement | null,
  attr: "data-menu-item" | "data-submenu-item",
  index: number,
) {
  if (!root) return;
  const nodes = root.querySelectorAll<HTMLButtonElement>(`[${attr}]`);
  const node = nodes[index];
  if (node && !node.disabled) {
    node.focus();
  } else {
    root.focus();
  }
}

async function openContextMenuAt(
  x: number,
  y: number,
  items: MenuItem[],
  trigger: HTMLElement | null,
) {
  contextMenu.x = x;
  contextMenu.y = y;
  contextMenu.items = items;
  contextMenu.trigger = trigger;
  contextMenu.activeIndex = firstEnabledIndex(items);
  contextMenu.submenuOpenIndex = null;
  contextMenu.submenuActiveIndex = 0;
  submenuFlipped.value = false;
  await nextTick();
  const el = contextMenuEl.value;
  if (el) {
    const rect = el.getBoundingClientRect();
    const pad = 8;
    let nextX = x;
    let nextY = y;
    if (nextX + rect.width > window.innerWidth - pad) {
      nextX = Math.max(pad, window.innerWidth - rect.width - pad);
    }
    if (nextY + rect.height > window.innerHeight - pad) {
      nextY = Math.max(pad, window.innerHeight - rect.height - pad);
    }
    contextMenu.x = nextX;
    contextMenu.y = nextY;
  }
  focusMenuItem(contextMenuEl.value, "data-menu-item", contextMenu.activeIndex);
}

function openContextMenu(e: MouseEvent, items: MenuItem[], trigger?: HTMLElement | null) {
  void openContextMenuAt(
    e.clientX,
    e.clientY,
    items,
    trigger ?? (e.currentTarget as HTMLElement | null),
  );
}

function openContextMenuForElement(el: HTMLElement, items: MenuItem[]) {
  const rect = el.getBoundingClientRect();
  void openContextMenuAt(rect.left, rect.bottom + 2, items, el);
}

function closeContextMenu(options: { restoreFocus?: boolean } = {}) {
  const trigger = contextMenu.trigger;
  contextMenu.items = [];
  contextMenu.activeIndex = 0;
  contextMenu.submenuOpenIndex = null;
  contextMenu.submenuActiveIndex = 0;
  contextMenu.trigger = null;
  submenuFlipped.value = false;
  if (options.restoreFocus && trigger && trigger.isConnected) {
    trigger.focus();
  }
}

async function openSubmenu(index: number, focusFirst: boolean) {
  const item = contextMenu.items[index];
  if (!item?.children?.length) return;
  contextMenu.activeIndex = index;
  contextMenu.submenuOpenIndex = index;
  contextMenu.submenuActiveIndex = firstEnabledIndex(item.children);
  submenuFlipped.value = false;
  await nextTick();
  if (contextMenu.submenuOpenIndex !== index) return;
  const sub = submenuEl.value;
  if (sub) {
    const rect = sub.getBoundingClientRect();
    if (rect.right > window.innerWidth - 8) submenuFlipped.value = true;
  }
  if (focusFirst) {
    focusMenuItem(submenuEl.value, "data-submenu-item", contextMenu.submenuActiveIndex);
  }
}

function runMenuItem(item: MenuItem) {
  if (item.disabled) return;
  closeContextMenu();
  void item.run?.();
}

function onMenuItemHover(item: MenuItem, index: number) {
  if (item.disabled) return;
  contextMenu.activeIndex = index;
  if (item.children?.length) {
    if (contextMenu.submenuOpenIndex !== index) void openSubmenu(index, true);
  } else if (contextMenu.submenuOpenIndex !== null) {
    contextMenu.submenuOpenIndex = null;
    void nextTick(() =>
      focusMenuItem(contextMenuEl.value, "data-menu-item", contextMenu.activeIndex),
    );
  }
}

function onMenuItemClick(item: MenuItem, index: number) {
  if (item.disabled) return;
  if (item.children?.length) {
    contextMenu.activeIndex = index;
    void openSubmenu(index, true);
    return;
  }
  runMenuItem(item);
}

function onSubmenuItemClick(item: MenuItem) {
  if (item.disabled) return;
  runMenuItem(item);
}

function onContextMenuKeydown(e: KeyboardEvent) {
  // 子菜单内的键盘事件由 onSubmenuKeydown 单独处理，避免冒泡到主菜单重复移动
  const target = e.target as HTMLElement | null;
  if (target?.closest(".context-menu__submenu")) return;
  const items = contextMenu.items;
  if (items.length === 0) return;
  const current = contextMenu.activeIndex;
  switch (e.key) {
    case "ArrowDown":
      e.preventDefault();
      contextMenu.activeIndex = nextEnabledIndex(items, current, 1);
      void nextTick(() =>
        focusMenuItem(contextMenuEl.value, "data-menu-item", contextMenu.activeIndex),
      );
      break;
    case "ArrowUp":
      e.preventDefault();
      contextMenu.activeIndex = nextEnabledIndex(items, current, -1);
      void nextTick(() =>
        focusMenuItem(contextMenuEl.value, "data-menu-item", contextMenu.activeIndex),
      );
      break;
    case "Home":
      e.preventDefault();
      contextMenu.activeIndex = firstEnabledIndex(items);
      void nextTick(() =>
        focusMenuItem(contextMenuEl.value, "data-menu-item", contextMenu.activeIndex),
      );
      break;
    case "End": {
      e.preventDefault();
      const reversed = [...items].reverse();
      const last = firstEnabledIndex(reversed);
      contextMenu.activeIndex = items.length - 1 - last;
      void nextTick(() =>
        focusMenuItem(contextMenuEl.value, "data-menu-item", contextMenu.activeIndex),
      );
      break;
    }
    case "ArrowRight": {
      const item = items[current];
      if (item?.children?.length && !item.disabled) {
        e.preventDefault();
        void openSubmenu(current, true);
      }
      break;
    }
    case "Enter":
    case " ": {
      e.preventDefault();
      const item = items[current];
      if (!item || item.disabled) return;
      if (item.children?.length) {
        void openSubmenu(current, true);
      } else {
        runMenuItem(item);
      }
      break;
    }
    case "Escape":
      e.preventDefault();
      closeContextMenu({ restoreFocus: true });
      break;
    case "Tab":
      e.preventDefault();
      closeContextMenu({ restoreFocus: true });
      break;
  }
}

function onSubmenuKeydown(e: KeyboardEvent) {
  const parent = contextMenu.items[contextMenu.activeIndex];
  const children = parent?.children ?? [];
  if (children.length === 0) return;
  const current = contextMenu.submenuActiveIndex;
  switch (e.key) {
    case "ArrowDown":
      e.preventDefault();
      contextMenu.submenuActiveIndex = nextEnabledIndex(children, current, 1);
      void nextTick(() =>
        focusMenuItem(submenuEl.value, "data-submenu-item", contextMenu.submenuActiveIndex),
      );
      break;
    case "ArrowUp":
      e.preventDefault();
      contextMenu.submenuActiveIndex = nextEnabledIndex(children, current, -1);
      void nextTick(() =>
        focusMenuItem(submenuEl.value, "data-submenu-item", contextMenu.submenuActiveIndex),
      );
      break;
    case "Home":
      e.preventDefault();
      contextMenu.submenuActiveIndex = firstEnabledIndex(children);
      void nextTick(() =>
        focusMenuItem(submenuEl.value, "data-submenu-item", contextMenu.submenuActiveIndex),
      );
      break;
    case "End": {
      e.preventDefault();
      const reversed = [...children].reverse();
      const last = firstEnabledIndex(reversed);
      contextMenu.submenuActiveIndex = children.length - 1 - last;
      void nextTick(() =>
        focusMenuItem(submenuEl.value, "data-submenu-item", contextMenu.submenuActiveIndex),
      );
      break;
    }
    case "ArrowLeft":
      e.preventDefault();
      contextMenu.submenuOpenIndex = null;
      void nextTick(() =>
        focusMenuItem(contextMenuEl.value, "data-menu-item", contextMenu.activeIndex),
      );
      break;
    case "Enter":
    case " ": {
      e.preventDefault();
      const child = children[current];
      if (child && !child.disabled) runMenuItem(child);
      break;
    }
    case "Escape":
      e.preventDefault();
      closeContextMenu({ restoreFocus: true });
      break;
    case "Tab":
      e.preventDefault();
      closeContextMenu({ restoreFocus: true });
      break;
  }
}

function onDocumentClick(e: MouseEvent) {
  if (contextMenu.items.length === 0) return;
  const target = e.target as Node | null;
  if (
    target &&
    (contextMenuEl.value?.contains(target) || submenuEl.value?.contains(target))
  ) {
    return;
  }
  closeContextMenu();
}

function onDocumentScroll(e: Event) {
  if (contextMenu.items.length === 0) return;
  const target = e.target as Node | null;
  if (
    target &&
    (contextMenuEl.value?.contains(target) || submenuEl.value?.contains(target))
  ) {
    return;
  }
  closeContextMenu();
}

function onWindowResizeCloseMenu() {
  if (contextMenu.items.length > 0) closeContextMenu();
}

function openVariantMenu(rule: RuleVM, variantId: string, e: MouseEvent) {
  openContextMenu(e, [
    { label: "重命名", run: () => renameVariant(rule, variantId) },
    { label: "删除", danger: true, run: () => deleteVariant(rule, variantId) },
  ]);
}

function buildNavRuleMenuItems(rule: RuleVM): MenuItem[] {
  const items: MenuItem[] = [{ label: "重命名", run: () => startNavRename(rule) }];
  if (rule.id) {
    const currentGroupId = resolveGroupKey(rule.groupId);
    items.push({
      label: "移动到分组",
      children: [
        {
          label: "未分组",
          checked: currentGroupId === null,
          run: () => moveRuleToGroup(rule, null),
        },
        ...sortedGroups.value.map((group) => ({
          label: groupDisplayName(group),
          checked: currentGroupId === group.id,
          run: () => moveRuleToGroup(rule, group.id),
        })),
      ],
    });
  }
  return items;
}

function openNavRuleMenu(rule: RuleVM, e: MouseEvent) {
  openContextMenu(e, buildNavRuleMenuItems(rule));
}

function buildNavGroupMenuItems(group: RuleGroupSummary): MenuItem[] {
  const count = savedRulesCountForGroup(group.id);
  const items: MenuItem[] = [{ label: "重命名", run: () => startGroupRename(group) }];
  if (count > 0) {
    items.push(
      { label: "删除分组（保留规则）", run: () => confirmDeleteGroup(group, false) },
      { label: "删除分组并删除规则", danger: true, run: () => confirmDeleteGroup(group, true) },
    );
  } else {
    items.push({ label: "删除分组", danger: true, run: () => confirmDeleteGroup(group, false) });
  }
  return items;
}

function openNavGroupMenu(group: RuleGroupSummary, e: MouseEvent) {
  openContextMenu(e, buildNavGroupMenuItems(group));
}

function openCardRuleMenu(rule: RuleVM, e: MouseEvent) {
  openContextMenu(e, [{ label: "重命名", run: () => startCardRename(rule) }]);
}

function onSidebarGroupKeydown(e: KeyboardEvent, group: RuleGroupSummary) {
  if (e.target !== e.currentTarget) return;
  if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
    e.preventDefault();
    openContextMenuForElement(e.currentTarget as HTMLElement, buildNavGroupMenuItems(group));
    return;
  }
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    onSidebarGroupClick(group);
  }
}

function onNavRuleKeydown(e: KeyboardEvent, rule: RuleVM) {
  if (e.target !== e.currentTarget) return;
  if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
    e.preventDefault();
    openContextMenuForElement(e.currentTarget as HTMLElement, buildNavRuleMenuItems(rule));
    return;
  }
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    void handleNavClick(rule);
  }
}

// ==================== 分组 CRUD / 规则移动 ====================

function setGroupRenameInput(el: unknown) {
  groupRenameInput = (el as HTMLInputElement | null) ?? null;
}

async function startGroupRename(group: RuleGroupSummary) {
  if (renamingGroupId.value && renamingGroupId.value !== group.id) {
    const prev = groups.value.find((g) => g.id === renamingGroupId.value);
    if (prev) void commitGroupRename(prev);
  }
  hoveredGroupKey.value = "";
  groupRenameDraft.value = group.name ?? "";
  renamingGroupId.value = group.id;
  await nextTick();
  groupRenameInput?.focus();
  groupRenameInput?.select();
}

async function commitGroupRename(group: RuleGroupSummary) {
  if (renamingGroupId.value !== group.id) return;
  renamingGroupId.value = "";
  const next = groupRenameDraft.value.trim() || null;
  if (next === (group.name ?? null)) return;
  const sid = serviceId.value;
  try {
    const updated = await renameRuleGroup(group.id, next);
    if (serviceId.value !== sid) return;
    upsertGroup(updated);
    scheduleAnalyzeConflicts();
  } catch {
    // 错误已由 API 层提示；保留原名称
  }
}

function cancelGroupRename() {
  renamingGroupId.value = "";
}

function onGroupRenameKey(e: KeyboardEvent, group: RuleGroupSummary) {
  if (e.isComposing) return;
  if (e.key === "Enter") {
    e.preventDefault();
    void commitGroupRename(group);
  } else if (e.key === "Escape") {
    e.preventDefault();
    cancelGroupRename();
  }
}

async function addGroup() {
  const svc = service.value;
  if (!svc) return;
  const sid = svc.id;
  try {
    const group = await addRuleGroup(sid, null);
    if (serviceId.value !== sid || service.value?.id !== sid) return;
    upsertGroup(group);
    selectedGroupId.value = group.id;
    selectedRuleKey.value = null;
    sidebarGroupCollapsed.value[group.id] = false;
    mainGroupCollapsed.value[group.id] = false;
    scheduleAnalyzeConflicts();
    await startGroupRename(group);
  } catch {
    // 错误已由 API 层提示；不留下幽灵分组
  }
}

async function confirmDeleteGroup(group: RuleGroupSummary, deleteRules: boolean) {
  if (deletingGroupIds.has(group.id)) return;
  const count = rules.value.filter(
    (r) => r.id && resolveGroupKey(r.groupId) === group.id,
  ).length;
  const name = groupDisplayName(group);
  const message = deleteRules
    ? `确定删除分组「${name}」并删除规则吗？将同时删除组内 ${count} 条已保存规则，此操作不可撤销。`
    : count > 0
      ? `确定删除分组「${name}」吗？组内 ${count} 条已保存规则将移至未分组，不会被删除。`
      : `确定删除分组「${name}」吗？`;
  try {
    await ElMessageBox.confirm(message, deleteRules ? "删除分组并删除规则" : "删除分组", {
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      type: "warning",
    });
  } catch {
    return;
  }
  deletingGroupIds.add(group.id);
  const sid = serviceId.value;
  try {
    const result = await deleteRuleGroup(group.id, deleteRules);
    if (serviceId.value !== sid) return;
    applyGroupDeleted(result);
    scheduleAnalyzeConflicts();
    await refreshServiceQuietly();
  } catch {
    // 错误已由 API 层提示
  } finally {
    deletingGroupIds.delete(group.id);
  }
}

async function moveRuleToGroup(rule: RuleVM, targetGroupId: string | null) {
  if (!rule.id) return;
  const sid = serviceId.value;
  if (!sid) return;
  const normalizedTarget =
    targetGroupId && groups.value.some((g) => g.id === targetGroupId) ? targetGroupId : null;
  if (resolveGroupKey(rule.groupId) === normalizedTarget) return;
  try {
    const updated = normalizeRule(await setRuleGroup(rule.id, normalizedTarget));
    if (serviceId.value !== sid) return;
    mergeRuleMetadata(rule, updated);
    applyRevision(updated.revision, rule);
    selectedRuleKey.value = rule._key;
    selectedGroupId.value = null;
    if (normalizedTarget) sidebarGroupCollapsed.value[normalizedTarget] = false;
    scheduleAnalyzeConflicts();
  } catch {
    // 失败保持原归属；错误已由 API 层提示
  }
}

// ==================== 指针拖拽（Tauri WebView 下不用 HTML5 DnD） ====================

const DRAG_THRESHOLD = 5;

interface PendingPointerDrag {
  rule: RuleVM;
  pointerId: number;
  startX: number;
  startY: number;
  started: boolean;
  captureEl: HTMLElement | null;
}

let pendingDrag: PendingPointerDrag | null = null;

function onNavRulePointerDown(rule: RuleVM, e: PointerEvent) {
  if (pendingDrag) return;
  if (e.button !== 0) return;
  if (!rule.id) return;
  if (renamingKey.value === rule._key) return;
  const target = e.target as HTMLElement | null;
  if (target?.closest("input, button, .rule-nav__conflict")) return;
  const captureEl = e.currentTarget as HTMLElement | null;
  pendingDrag = {
    rule,
    pointerId: e.pointerId,
    startX: e.clientX,
    startY: e.clientY,
    started: false,
    captureEl,
  };
  try {
    captureEl?.setPointerCapture(e.pointerId);
  } catch {
    // 忽略不支持 pointer capture 的环境
  }
  window.addEventListener("pointermove", onWindowPointerMove, { capture: true, passive: false });
  window.addEventListener("pointerup", onWindowPointerUp, true);
  window.addEventListener("pointercancel", onWindowPointerCancel, true);
  window.addEventListener("blur", onWindowBlurDuringDrag);
  window.addEventListener("keydown", onWindowKeyDownDuringDrag, true);
}

function removePointerDragListeners() {
  window.removeEventListener("pointermove", onWindowPointerMove, true);
  window.removeEventListener("pointerup", onWindowPointerUp, true);
  window.removeEventListener("pointercancel", onWindowPointerCancel, true);
  window.removeEventListener("blur", onWindowBlurDuringDrag);
  window.removeEventListener("keydown", onWindowKeyDownDuringDrag, true);
}

function setDragCursor(valid: boolean) {
  document.body.classList.add("rule-dragging");
  document.body.classList.toggle("rule-drag-valid", valid);
  document.body.classList.toggle("rule-drag-invalid", !valid);
}

function clearDragVisuals() {
  dragState.draggingRuleKey = null;
  dragState.dropTarget = null;
  dragGhost.value = null;
  document.body.classList.remove("rule-dragging", "rule-drag-valid", "rule-drag-invalid");
}

function cancelDrag() {
  if (pendingDrag) {
    const { captureEl, pointerId, started } = pendingDrag;
    try {
      if (captureEl?.hasPointerCapture(pointerId)) captureEl.releasePointerCapture(pointerId);
    } catch {
      // 忽略
    }
    removePointerDragListeners();
    pendingDrag = null;
    if (started) suppressNextNavClick();
  }
  clearDragVisuals();
}

function computeDropTarget(clientX: number, clientY: number): DropTarget | null {
  const el = document.elementFromPoint(clientX, clientY);
  const sidebar = sidebarEl.value;
  if (!el || !sidebar || !sidebar.contains(el)) return null;
  const groupEl = el.closest<HTMLElement>("[data-drop-group-id]");
  if (groupEl) {
    const groupId = groupEl.dataset.dropGroupId ?? "";
    if (groups.value.some((g) => g.id === groupId)) {
      return { kind: "group", id: groupId };
    }
    return null;
  }
  if (el.closest(".rule-nav__body")) {
    return { kind: "ungrouped" };
  }
  return null;
}

function updateDragFeedback(e: PointerEvent) {
  if (!pendingDrag) return;
  const target = computeDropTarget(e.clientX, e.clientY);
  dragState.dropTarget = target;
  setDragCursor(target !== null);
  dragGhost.value = {
    x: e.clientX + 10,
    y: e.clientY + 10,
    label: ruleLabel(pendingDrag.rule),
    method: pendingDrag.rule.method,
  };
}

function onWindowPointerMove(e: PointerEvent) {
  if (!pendingDrag || e.pointerId !== pendingDrag.pointerId) return;
  if (!pendingDrag.started) {
    const dx = e.clientX - pendingDrag.startX;
    const dy = e.clientY - pendingDrag.startY;
    if (Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
    pendingDrag.started = true;
    dragState.draggingRuleKey = pendingDrag.rule._key;
  }
  e.preventDefault();
  updateDragFeedback(e);
}

function onWindowPointerUp(e: PointerEvent) {
  if (!pendingDrag || e.pointerId !== pendingDrag.pointerId) return;
  const drag = pendingDrag;
  const { captureEl, pointerId } = drag;
  try {
    if (captureEl?.hasPointerCapture(pointerId)) captureEl.releasePointerCapture(pointerId);
  } catch {
    // 忽略
  }
  removePointerDragListeners();
  pendingDrag = null;
  if (!drag.started) {
    clearDragVisuals();
    return;
  }
  const target = computeDropTarget(e.clientX, e.clientY);
  suppressNextNavClick();
  clearDragVisuals();
  if (!target) return;
  const targetGroupId = target.kind === "group" ? target.id : null;
  void moveRuleToGroup(drag.rule, targetGroupId);
}

function onWindowPointerCancel(e: PointerEvent) {
  if (!pendingDrag || e.pointerId !== pendingDrag.pointerId) return;
  cancelDrag();
}

function onWindowBlurDuringDrag() {
  if (pendingDrag) cancelDrag();
}

function onWindowKeyDownDuringDrag(e: KeyboardEvent) {
  if (e.key === "Escape" && pendingDrag) {
    e.preventDefault();
    cancelDrag();
  }
}

const renamingKey = ref("");
const renameDraft = ref("");
let navRenameInput: HTMLInputElement | null = null;

function setNavRenameInput(el: unknown) {
  navRenameInput = (el as HTMLInputElement | null) ?? null;
}

async function startNavRename(rule: RuleVM) {
  if (renamingKey.value && renamingKey.value !== rule._key) {
    const prev = rules.value.find((r) => r._key === renamingKey.value);
    if (prev) commitNavRename(prev);
  }
  hoveredKey.value = "";
  renameDraft.value = rule.name ?? "";
  renamingKey.value = rule._key;
  await nextTick();
  navRenameInput?.focus();
  navRenameInput?.select();
}

function commitNavRename(rule: RuleVM) {
  if (renamingKey.value !== rule._key) return;
  renamingKey.value = "";
  const next = renameDraft.value.trim() || null;
  if (next === (rule.name ?? null)) return;
  rule.name = next;
  saveRule(rules.value.indexOf(rule));
}

function cancelNavRename() {
  renamingKey.value = "";
}

function onNavRenameKey(e: KeyboardEvent, rule: RuleVM) {
  if (e.isComposing) return;
  if (e.key === "Enter") {
    e.preventDefault();
    commitNavRename(rule);
  } else if (e.key === "Escape") {
    e.preventDefault();
    cancelNavRename();
  }
}

const nameInputs = new Map<string, { input?: HTMLInputElement }>();

function setNameInputRef(key: string, el: unknown) {
  if (el) {
    nameInputs.set(key, el as { input?: HTMLInputElement });
  } else {
    nameInputs.delete(key);
  }
}

async function startCardRename(rule: RuleVM) {
  setRuleCollapsed(rule, false);
  await nextTick();
  document.getElementById(rule._key)?.scrollIntoView({ behavior: "smooth", block: "center" });
  const input = nameInputs.get(rule._key)?.input;
  input?.focus({ preventScroll: true });
  input?.select();
}

// ==================== 规则保存 / 启用 / 模式 / 故障 ====================

function validateRuleForSave(rule: RuleVM): string | null {
  if (!rule.urlPattern.trim()) return "URL 匹配模式不能为空";
  if (rule.isRegex) {
    try {
      new RegExp(rule.urlPattern);
    } catch {
      return "URL 正则表达式非法";
    }
  }
  if (
    rule.delayMs !== null &&
    (!Number.isFinite(rule.delayMs) || rule.delayMs < 0 || rule.delayMs > 600000)
  ) {
    return "延迟必须在 0~600000 ms 之间";
  }
  const responseError = validateResponseSpec(rule.response, profileDefaultCharset.value);
  if (responseError) return responseError;
  const faultError = validateFault(rule.fault);
  if (faultError) return faultError;
  for (const cond of [...rule.conditions.headers, ...rule.conditions.query]) {
    if (!cond.name.trim()) return "匹配条件的名称不能为空";
  }
  return null;
}

function validateFault(fault: FaultConfig | null): string | null {
  if (!fault) return null;
  switch (fault.type) {
    case "status_error":
      if (!Number.isInteger(fault.status) || fault.status < 200 || fault.status > 599) {
        return "故障状态码必须在 200~599 之间";
      }
      return null;
    case "timeout":
    case "connection_reset":
      if (!Number.isFinite(fault.delayMs) || fault.delayMs < 0 || fault.delayMs > 60000) {
        return "故障延迟必须在 0~60000 ms 之间";
      }
      return null;
    case "malformed":
    case "truncated":
      if (!Number.isInteger(fault.status) || fault.status < 200 || fault.status > 599) {
        return "故障状态码必须在 200~599 之间";
      }
      if (!fault.contentType.trim()) return "故障 contentType 不能为空";
      return null;
  }
}

async function saveRule(index: number) {
  const rule = rules.value[index];
  if (!rule || !rule.urlPattern.trim()) return;
  const validation = validateRuleForSave(rule);
  if (validation) {
    ElMessage({ message: validation, type: "warning" });
    return;
  }
  try {
    if (!rule.id) {
      const params: CreateRuleParams = {
        scenarioId: rule.scenarioId || activeScenario.value?.id || undefined,
        groupId: resolveGroupKey(rule.groupId),
        name: rule.name,
        urlPattern: rule.urlPattern,
        isRegex: rule.isRegex,
        method: rule.method,
        enabled: rule.enabled,
        mode: rule.mode,
        priority: rule.priority,
        delayMs: rule.delayMs ?? null,
        conditions: rule.conditions,
        fault: rule.fault ? cloneFault(rule.fault) : null,
        response: cloneResponseSpec(rule.response),
        expectedRevision: service.value?.revision ?? null,
      };
      const created = normalizeRule(await createRule(serviceId.value, params));
      Object.assign(rule, created, {
        responseVariants: created.responseVariants,
        selectedVariantId: created.selectedVariantId,
        _key: rule._key,
        _snapshot: snapshotOf(created),
      });
      applyRevision(created.revision, rule);
      sortRulesByCreatedAtDesc();
      scheduleAnalyzeConflicts();
      return;
    }

    const snap = rule._snapshot ?? snapshotOf(rule);
    const patch: UpdateRuleParams = {};
    let changed = false;
    if ((rule.name ?? null) !== (snap.name ?? null)) {
      patch.name = rule.name ?? "";
      changed = true;
    }
    if (rule.urlPattern !== snap.urlPattern) {
      patch.urlPattern = rule.urlPattern;
      changed = true;
    }
    if (rule.isRegex !== snap.isRegex) {
      patch.isRegex = rule.isRegex;
      changed = true;
    }
    if (rule.method !== snap.method) {
      patch.method = rule.method;
      changed = true;
    }
    if (rule.priority !== snap.priority) {
      patch.priority = rule.priority;
      changed = true;
    }
    if (rule.enabled !== snap.enabled) {
      patch.enabled = rule.enabled;
      changed = true;
    }
    if (rule.mode !== snap.mode) {
      patch.mode = rule.mode;
      changed = true;
    }
    if ((rule.delayMs ?? null) !== (snap.delayMs ?? null)) {
      patch.delayMs = rule.delayMs ?? null;
      changed = true;
    }
    if (!jsonEqual(rule.conditions, snap.conditions)) {
      patch.conditions = rule.conditions;
      changed = true;
    }
    if (!jsonEqual(rule.fault, snap.fault)) {
      patch.fault = rule.fault ? cloneFault(rule.fault) : null;
      changed = true;
    }
    if (!jsonEqual(rule.response, snap.response)) {
      patch.response = cloneResponseSpec(rule.response);
      changed = true;
    }
    if (rule.scenarioId !== snap.scenarioId && rule.scenarioId) {
      patch.scenarioId = rule.scenarioId;
      changed = true;
    }
    if (!changed) return;
    patch.expectedRevision = rule.revision;
    const updated = await updateRule(rule.id, patch);
    applyServerRule(rule, updated);
  } catch {
    // 错误已由 API 层提示；保留本地未保存内容（快照未更新，仍为脏）
  }
}

function commitName(rule: RuleVM) {
  rule.name = rule.name?.trim() || null;
  saveRule(rules.value.indexOf(rule));
}

async function onEnabledChange(rule: RuleVM, enabled: boolean) {
  if (enabled && rule.requiresModeChoice) {
    ElMessage({
      message: "旧版「转发并记录」规则已停用，请先选择处理模式（Mock 并记录可恢复旧行为）后再启用",
      type: "warning",
    });
    return;
  }
  if (!rule.id) {
    rule.enabled = enabled;
    await saveRule(rules.value.indexOf(rule));
    return;
  }
  try {
    applyServerRule(rule, await setRuleEnabled(rule.id, enabled, rule.revision));
  } catch {
    // 保持原启用状态
  }
}

interface BatchState {
  checked: boolean;
  indeterminate: boolean;
  total: number;
  enabledCount: number;
}

function batchStateOf(total: number, enabledCount: number): BatchState {
  return {
    checked: total > 0 && enabledCount === total,
    indeterminate: enabledCount > 0 && enabledCount < total,
    total,
    enabledCount,
  };
}

/** 标题「全部启用」三态：包含未保存草稿（与总览开关一致） */
const allBatchState = computed<BatchState>(() => {
  const total = rules.value.length;
  const enabledCount = rules.value.filter((r) => r.enabled).length;
  return batchStateOf(total, enabledCount);
});

const serviceBatchPending = computed(() =>
  serviceId.value ? pendingBatchKeys.has(`service:${serviceId.value}`) : false,
);

function groupBatchPending(groupId: string): boolean {
  return pendingBatchKeys.has(`group:${groupId}`);
}

/** 批量操作失败后静默拉取服务端真实 enabled 状态，只合并 enabled 与快照，不覆盖草稿/脏字段 */
async function reconcileEnabledStatesQuietly(sid: string) {
  if (serviceId.value !== sid) return;
  try {
    const serverRules = await listRules(sid);
    if (serviceId.value !== sid || service.value?.id !== sid) return;
    const byId = new Map(serverRules.map((r) => [r.id, r]));
    for (const rule of rules.value) {
      if (!rule.id) continue;
      const server = byId.get(rule.id);
      if (!server) continue;
      rule.enabled = server.enabled;
      if (rule._snapshot) rule._snapshot.enabled = server.enabled;
    }
    scheduleAnalyzeConflicts();
  } catch {
    // 忽略静默刷新失败
  }
}

/** 标题「全部启用」：作用于服务全部规则（不受筛选影响），走单个批量命令 */
async function toggleAllEnabled(enabled: boolean) {
  const svc = service.value;
  if (!svc) return;
  const sid = svc.id;
  const key = `service:${sid}`;
  if (pendingBatchKeys.has(key)) return;
  pendingBatchKeys.add(key);
  try {
    const ids = await setAllRulesEnabled(sid, enabled);
    if (serviceId.value !== sid || service.value?.id !== sid) return;
    applyBatchEnabled(sid, ids, enabled);
    // 批量命令会推进服务 revision；先对齐本地 revision，避免草稿创建/后续保存误触发冲突重载
    await refreshServiceQuietly();
    if (serviceId.value !== sid || service.value?.id !== sid) return;
    const drafts = rules.value.filter((r) => !r.id);
    for (const draft of drafts) {
      draft.enabled = enabled;
      if (draft.urlPattern.trim()) {
        await saveRule(ruleIndex(draft));
      }
    }
    scheduleAnalyzeConflicts();
  } catch {
    await reconcileEnabledStatesQuietly(sid);
  } finally {
    pendingBatchKeys.delete(key);
  }
}

/** 分组批量启用/禁用：走单个批量命令，操作期间防重复 */
async function toggleGroupEnabled(groupId: string, enabled: boolean) {
  const sid = service.value?.id;
  if (!sid) return;
  const key = `group:${groupId}`;
  if (pendingBatchKeys.has(key)) return;
  pendingBatchKeys.add(key);
  try {
    const ids = await setGroupRulesEnabled(groupId, enabled);
    if (serviceId.value !== sid || service.value?.id !== sid) return;
    applyBatchEnabled(sid, ids, enabled);
    scheduleAnalyzeConflicts();
    await refreshServiceQuietly();
  } catch {
    await reconcileEnabledStatesQuietly(sid);
  } finally {
    pendingBatchKeys.delete(key);
  }
}

async function onModeChange(rule: RuleVM, mode: RuleMode) {
  // requiresModeChoice 的旧规则即使 mode 已经是 mock（迁移默认），也必须显式调用 setRuleMode 才能清除标记
  if (rule.mode === mode && !rule.requiresModeChoice) return;
  if (!rule.id) {
    rule.mode = mode;
    await saveRule(rules.value.indexOf(rule));
    return;
  }
  try {
    applyServerRule(rule, await setRuleMode(rule.id, mode, rule.revision));
  } catch {
    // 保持原模式
  }
}

function faultTypeOf(rule: RuleVM): FaultType {
  return rule.fault ? rule.fault.type : "none";
}

function makeFault(type: FaultType): FaultConfig | null {
  switch (type) {
    case "status_error":
      return {
        type: "status_error",
        status: 500,
        headers: [],
        contentType: null,
        charset: null,
        body: "",
      };
    case "timeout":
      return { type: "timeout", delayMs: 5000 };
    case "connection_reset":
      return { type: "connection_reset", delayMs: 0 };
    case "malformed":
      return { type: "malformed", status: 200, contentType: "application/json", body: "{" };
    case "truncated":
      return {
        type: "truncated",
        status: 200,
        contentType: "application/json",
        body: "{}",
        declaredContentLength: 100,
      };
    default:
      return null;
  }
}

async function onFaultTypeChange(rule: RuleVM, type: FaultType) {
  rule.fault = makeFault(type);
  await applyFault(rule);
}

async function applyFault(rule: RuleVM) {
  const validation = validateFault(rule.fault);
  if (validation) {
    ElMessage({ message: validation, type: "warning" });
    return;
  }
  if (!rule.id) {
    await saveRule(rules.value.indexOf(rule));
    return;
  }
  try {
    applyServerRule(rule, await setRuleFault(rule.id, rule.fault, rule.revision));
  } catch {
    // 保留本地编辑，用户修正后可再次保存
  }
}

function patchFault(rule: RuleVM, partial: Record<string, unknown>) {
  if (!rule.fault) return;
  rule.fault = { ...rule.fault, ...partial } as FaultConfig;
}

function faultStatus(rule: RuleVM): number {
  const f = rule.fault;
  if (!f) return 500;
  if (f.type === "status_error" || f.type === "malformed" || f.type === "truncated") {
    return f.status;
  }
  return 500;
}

function faultBody(rule: RuleVM): string {
  const f = rule.fault;
  if (!f) return "";
  if (f.type === "status_error") return f.body ?? "";
  if (f.type === "malformed" || f.type === "truncated") return f.body;
  return "";
}

function faultDelay(rule: RuleVM): number {
  const f = rule.fault;
  if (f && (f.type === "timeout" || f.type === "connection_reset")) return f.delayMs;
  return 0;
}

function faultContentType(rule: RuleVM): string {
  const f = rule.fault;
  if (f && (f.type === "malformed" || f.type === "truncated")) return f.contentType;
  return "";
}

function faultDeclaredLength(rule: RuleVM): number {
  const f = rule.fault;
  return f && f.type === "truncated" ? f.declaredContentLength : 0;
}

// ==================== 匹配条件（P1 折叠区） ====================

function addCondition(rule: RuleVM, group: "headers" | "query") {
  rule.conditions[group].push({ name: "", op: "equals", value: "" });
}

function removeCondition(rule: RuleVM, group: "headers" | "query", index: number) {
  rule.conditions[group].splice(index, 1);
  saveRule(rules.value.indexOf(rule));
}

// ==================== 响应编辑 / 响应集 ====================

function getActiveVariant(rule: RuleVM) {
  if (!rule.selectedVariantId) return null;
  return rule.responseVariants.find((v) => v.id === rule.selectedVariantId) ?? null;
}

function getActiveResponseName(rule: RuleVM): string {
  return getActiveVariant(rule)?.name ?? "默认响应";
}

function getActiveResponseSpec(rule: RuleVM) {
  return getActiveVariant(rule)?.response ?? rule.response;
}

function setActiveResponseSpec(rule: RuleVM, value: MockRule["response"]) {
  const variant = getActiveVariant(rule);
  if (variant) {
    variant.response = value;
    variant.kind = value.kind;
    variant.content = value.body;
  } else {
    rule.response = value;
  }
}

async function saveActiveResponse(rule: RuleVM) {
  const variant = getActiveVariant(rule);
  if (!variant) {
    await saveRule(rules.value.indexOf(rule));
    return;
  }
  if (!rule.id) return;
  const validation = validateResponseSpec(variant.response, profileDefaultCharset.value);
  if (validation) {
    ElMessage({ message: validation, type: "warning" });
    return;
  }
  const snapVariant = rule._snapshot?.responseVariants.find((v) => v.id === variant.id);
  if (snapVariant && jsonEqual(snapVariant.response, variant.response)) return;
  try {
    const updated = await updateResponseVariant(variant.id, {
      ruleId: rule.id,
      response: cloneResponseSpec(variant.response),
      expectedRevision: rule.revision,
    });
    applyServerRule(rule, updated);
  } catch {
    // 保留本地编辑
  }
}

async function selectVariant(rule: RuleVM, variantId: string | null) {
  if (rule.selectedVariantId === variantId) return;
  if (!rule.id) {
    rule.selectedVariantId = variantId;
    return;
  }
  try {
    applyServerRule(rule, await selectResponseVariant(rule.id, variantId, rule.revision));
  } catch {
    // 错误已由 API 层提示
  }
}

async function addVariant(rule: RuleVM) {
  if (!rule.id) {
    ElMessage({ message: "请先保存规则后再添加响应集", type: "warning" });
    return;
  }
  const base = cloneResponseSpec(getActiveResponseSpec(rule));
  try {
    const updated = await addResponseVariant(
      rule.id,
      `响应 ${rule.responseVariants.length + 1}`,
      { response: base, activate: true, expectedRevision: rule.revision },
    );
    applyServerRule(rule, updated);
  } catch {
    // 错误已由 API 层提示
  }
}

async function renameVariant(rule: RuleVM, variantId: string) {
  if (!rule.id) return;
  const variant = rule.responseVariants.find((v) => v.id === variantId);
  if (!variant) return;
  try {
    const { value } = await ElMessageBox.prompt("请输入新名称", "重命名响应", {
      inputValue: variant.name,
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      inputValidator: (v) => (v && v.trim() ? true : "名称不能为空"),
    });
    const name = value.trim();
    if (!name || name === variant.name) return;
    applyServerRule(rule, await renameResponseVariant(rule.id, variantId, name));
  } catch {
    // 用户取消或 API 已提示
  }
}

async function deleteVariant(rule: RuleVM, variantId: string) {
  if (!rule.id) return;
  const variant = rule.responseVariants.find((v) => v.id === variantId);
  if (!variant) return;
  try {
    await ElMessageBox.confirm(`确定删除响应「${variant.name}」吗？此操作不可撤销。`, "删除确认", {
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      type: "warning",
    });
    applyServerRule(rule, await deleteResponseVariant(variantId, rule.id, rule.revision));
  } catch {
    // 用户取消或 API 已提示
  }
}

// ==================== 新增 / 删除规则 ====================

function addNewRule() {
  if (!service.value) return;
  const key = `new-${Date.now()}-${Math.random().toString(36).slice(2)}`;
  const now = Date.now();
  const scope = currentScope.value;
  const groupId =
    filterMode.value === "current" && scope && scope.kind === "group" ? scope.id : null;
  rules.value.unshift({
    id: "",
    serviceId: serviceId.value,
    scenarioId: activeScenario.value?.id ?? "",
    groupId,
    name: null,
    urlPattern: "",
    isRegex: false,
    method: "ALL",
    priority: 0,
    enabled: false,
    mode: "mock",
    delayMs: null,
    conditions: { headers: [], query: [] },
    fault: null,
    response: defaultResponseSpec(),
    responseVariants: [],
    selectedVariantId: null,
    source: "manual",
    requiresModeChoice: false,
    revision: service.value.revision,
    createdAt: now,
    updatedAtMs: now,
    mockResponse: "",
    useScript: false,
    _key: key,
    _snapshot: null,
  });
  sortRulesByCreatedAtDesc();
  collapsed.value[key] = false;
  mainGroupCollapsed.value[groupId ?? UNGROUPED_KEY] = false;
  // 若当前「仅展示当前分组」范围不包含新草稿，则把选中切到草稿使其实时可见
  if (
    filterMode.value === "current" &&
    currentScopeKey.value !== (groupId ?? UNGROUPED_KEY)
  ) {
    selectedRuleKey.value = key;
    selectedGroupId.value = null;
  }
}

async function handleDeleteRule(index: number) {
  const rule = rules.value[index];
  if (!rule) return;
  if (rule.id) {
    if (deletingRuleIds.has(rule.id)) return;
    deletingRuleIds.add(rule.id);
    try {
      await deleteRule(rule.id, rule.revision);
    } catch {
      return;
    } finally {
      deletingRuleIds.delete(rule.id);
    }
  }
  const idx = rules.value.indexOf(rule);
  if (idx >= 0) rules.value.splice(idx, 1);
  delete collapsed.value[rule._key];
  if (selectedRuleKey.value === rule._key) selectedRuleKey.value = null;
  reconcileSelection();
  scheduleAnalyzeConflicts();
}

async function handleClearRules() {
  if (!service.value || rules.value.length === 0) return;
  const sid = service.value.id;
  try {
    await ElMessageBox.confirm("确定要清空所有规则吗？分组会保留。此操作不可撤销。", "确认清空", {
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      type: "warning",
    });
    await deleteRulesByService(sid);
    if (serviceId.value !== sid) return;
    applyRulesCleared(sid);
    scheduleAnalyzeConflicts();
    await refreshServiceQuietly();
    await loadScenarios();
  } catch {
    // 用户取消或 API 已提示
  }
}

// ==================== 变更事件推送 ====================

function onRuleChange(event: ChangeEvent) {
  if (!service.value || service.value.id !== serviceId.value) return;
  switch (event.type) {
    case "ruleUpdated": {
      const server = normalizeRule(event.rule);
      if (server.serviceId !== serviceId.value) return;
      const local = rules.value.find((r) => r.id === server.id);
      if (!local) {
        const pending = rules.value.find(
          (r) => !r.id && r.serviceId === serviceId.value && r.urlPattern === server.urlPattern,
        );
        if (pending) {
          applyServerRule(pending, server);
          sortRulesByCreatedAtDesc();
          scheduleAnalyzeConflicts();
          return;
        }
        rules.value.push({
          ...server,
          _key: server.id,
          _snapshot: snapshotOf(server),
        });
        sortRulesByCreatedAtDesc();
        collapsed.value[server.id] = collapsed.value[server.id] ?? true;
        applyRevision(server.revision);
        scheduleAnalyzeConflicts();
        return;
      }
      if (isDirty(local)) {
        // 保留本地未保存编辑；仅合并分组归属/createdAt 等元数据（即使 dirty 也要更新 groupId）
        mergeRuleMetadata(local, server);
        applyRevision(server.revision, local);
        scheduleAnalyzeConflicts();
        return;
      }
      applyServerRule(local, server);
      return;
    }
    case "ruleDeleted": {
      if (event.serviceId !== serviceId.value) return;
      const idx = rules.value.findIndex((r) => r.id === event.ruleId);
      if (idx >= 0) {
        const rule = rules.value[idx];
        if (isDirty(rule) && !deletingRuleIds.has(event.ruleId)) {
          ElMessage({
            message: "该规则已在其它入口删除，未保存的修改已丢失",
            type: "warning",
          });
        }
        rules.value.splice(idx, 1);
        delete collapsed.value[rule._key];
        if (highlightedRuleKeys.value.has(rule._key)) {
          const next = new Set(highlightedRuleKeys.value);
          next.delete(rule._key);
          highlightedRuleKeys.value = next;
        }
        reconcileSelection();
      }
      applyRevision(event.revision);
      scheduleAnalyzeConflicts();
      return;
    }
    case "batchEnabled": {
      if (event.serviceId !== serviceId.value) return;
      applyBatchEnabled(event.serviceId, event.ruleIds, event.enabled, event.revision);
      applyRevision(event.revision);
      scheduleAnalyzeConflicts();
      return;
    }
    case "rulesCleared": {
      if (event.serviceId !== serviceId.value) return;
      applyRulesCleared(event.serviceId);
      applyRevision(event.revision);
      scheduleAnalyzeConflicts();
      return;
    }
    case "ruleGroupCreated":
    case "ruleGroupUpdated": {
      if (event.group.serviceId !== serviceId.value) return;
      upsertGroup(event.group);
      // 正在重命名时只更新 groups 中的名称，不覆盖 groupRenameDraft
      scheduleAnalyzeConflicts();
      return;
    }
    case "ruleGroupDeleted": {
      if (event.serviceId !== serviceId.value) return;
      applyGroupDeleted(
        {
          groupId: event.groupId,
          serviceId: event.serviceId,
          deleteRules: event.deleteRules,
          ruleIds: event.ruleIds,
        },
        event.revision,
      );
      applyRevision(event.revision);
      scheduleAnalyzeConflicts();
      return;
    }
    case "scenarioChanged": {
      if (event.serviceId !== serviceId.value) return;
      scenarios.value = event.scenarios;
      applyRevision(event.revision);
      // 场景克隆/删除/导入（MCP 等入口）会批量增删/移动规则但无逐条规则事件：静默合并刷新
      void refreshRulesFromServer();
      return;
    }
    case "serviceStateChanged": {
      if (event.service.id !== serviceId.value) return;
      service.value = event.service;
      applyRevision(event.service.revision);
      return;
    }
    case "serviceDeleted": {
      if (event.serviceId === serviceId.value) {
        router.push({ path: "/network" });
      }
      return;
    }
    case "nacosRegistration": {
      if (event.serviceId !== serviceId.value || !service.value) return;
      service.value.nacosRegistration = event.registration;
      return;
    }
    default:
      return;
  }
}

// ==================== 脚本帮助 ====================

function showScriptHelp() {
  const html = `
    <div style="line-height:1.7;font-size:13px;text-align:left;">
      <p style="margin:0 0 10px;">脚本以 <b>普通函数体</b> 形式执行，通过 <code>return</code> 返回 Mock 响应。</p>

      <p style="margin:0 0 6px;"><b>可用变量</b></p>
      <table style="width:100%;border-collapse:collapse;margin-bottom:12px;font-size:12px;">
        <thead>
          <tr style="background:#f5f5f7;">
            <th style="padding:6px 8px;border:1px solid #e0e0e0;text-align:left;">变量</th>
            <th style="padding:6px 8px;border:1px solid #e0e0e0;text-align:left;">类型</th>
            <th style="padding:6px 8px;border:1px solid #e0e0e0;text-align:left;">说明</th>
          </tr>
        </thead>
        <tbody>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>request.method</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">string</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">HTTP 方法，如 "GET"</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>request.url</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">string</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">完整请求 URL（含 query）</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>request.path</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">string</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">路径部分（不含 query）</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>request.query</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">object</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">query 参数键值对</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>request.headers</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">object</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">请求头键值对</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>request.body</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">string</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">请求体原始字符串，可用 <code>JSON.parse</code> 解析</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>request.bodyBase64</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">string</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">请求体原始字节的 Base64（二进制安全）</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>defaultResponse</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">object | null</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">规则默认响应规格（结构化 response）</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>crypto</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">object</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">纯 Rust 加密/摘要/签名/加解密辅助 API（digest/hmac/sign/verify/encrypt 等）</td></tr>
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>console.log/error</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">function</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">输出日志到应用日志文件</td></tr>
        </tbody>
      </table>

      <p style="margin:0 0 6px;"><b>返回值规则</b></p>
      <ul style="margin:0 0 12px;padding-left:20px;">
        <li>返回 <b>字符串</b>：直接作为响应体，状态码 200</li>
        <li>返回 <b>普通对象</b>：自动 JSON 序列化为响应体，状态码 200</li>
        <li>返回含 <code>status</code> 的完整响应对象：可包含 <code>status</code> / <code>headers</code> / <code>contentType</code> / <code>charset</code> / <code>body</code> / <code>bodyBase64</code>；<code>bodyBase64</code> 优先于 <code>body</code></li>
        <li>旧版仅返回 <code>{ status, headers, body }</code> 的写法仍兼容</li>
        <li>未 <code>return</code> 或返回 <code>undefined</code>：报错</li>
      </ul>

      <p style="margin:0 0 6px;"><b>示例</b></p>
      <pre style="background:#1d1d1f;color:#f5f5f7;padding:12px;border-radius:8px;font-size:12px;white-space:pre-wrap;margin:0;">const data = JSON.parse(request.body);
return {
  status: 201,
  headers: [{ name: "x-mock", value: "1" }],
  body: JSON.stringify({ id: 1, name: data.name })
};</pre>
    </div>
  `;
  ElMessageBox.alert(html, "高级 Mock 脚本使用说明", {
    dangerouslyUseHTMLString: true,
    confirmButtonText: "知道了",
    customClass: "script-help-dialog",
    center: true,
    closeOnClickModal: true,
  });
}

// ==================== 生命周期 ====================

let offRevisionConflict: (() => void) | null = null;

async function reloadAll() {
  if (!serviceId.value) return;
  await loadServiceData(serviceId.value);
}

async function handleRuleParam(ruleId: string) {
  if (!ruleId) return;
  const ok = await selectAndLocateRule(ruleId);
  if (!ok) {
    ElMessage({ message: "规则不存在或已删除", type: "warning" });
  }
}

function clearPageForNoService() {
  loadGeneration++;
  loading.value = false;
  resetServiceViewState();
  service.value = null;
  rules.value = [];
  groups.value = [];
  scenarios.value = [];
}

onMounted(async () => {
  document.addEventListener("click", onDocumentClick);
  document.addEventListener("scroll", onDocumentScroll, true);
  window.addEventListener("resize", onWindowResizeCloseMenu);
  bodyResizeObserver = new ResizeObserver(() => remeasureTruncated());
  bodyResizeObserver.observe(document.body);
  setupTruncationWatcher();

  offRevisionConflict = onRevisionConflict(async () => {
    await reloadAll();
  });

  await subscribeRuleChanges(onRuleChange).catch(() => {});
  await loadSupportData();

  const id = String(route.query.id ?? "");
  if (id) {
    const applied = await loadServiceData(id, { resetView: true });
    if (applied && String(route.query.id ?? "") === id) {
      const ruleId = String(route.query.ruleId ?? "");
      if (ruleId) await handleRuleParam(ruleId);
    }
  } else {
    clearPageForNoService();
  }
});

onUnmounted(() => {
  document.removeEventListener("click", onDocumentClick);
  document.removeEventListener("scroll", onDocumentScroll, true);
  window.removeEventListener("resize", onWindowResizeCloseMenu);
  cancelDrag();
  if (conflictTimer) {
    clearTimeout(conflictTimer);
    conflictTimer = null;
  }
  if (highlightTimer) {
    clearTimeout(highlightTimer);
    highlightTimer = null;
  }
  conflictRequestSeq++;
  loadGeneration++;
  bodyResizeObserver?.disconnect();
  windowResizeObserver.disconnect();
  observedWindows.clear();
  offRevisionConflict?.();
});

watch(
  () => [String(route.query.id ?? ""), String(route.query.ruleId ?? "")] as const,
  async ([newId, newRuleId], oldValue) => {
    const oldId = oldValue?.[0] ?? "";
    if (!newId) {
      clearPageForNoService();
      return;
    }
    if (newId === oldId) {
      // 同服务只改 ruleId：不重拉规则/分组，只调用 selectAndLocateRule
      if (!service.value || service.value.id !== newId) return;
      if (newRuleId) await handleRuleParam(newRuleId);
      return;
    }
    const applied = await loadServiceData(newId, { resetView: true });
    if (!applied) return;
    if (String(route.query.id ?? "") !== newId) return;
    const ruleId = String(route.query.ruleId ?? "");
    if (ruleId) await handleRuleParam(ruleId);
  },
);
</script>

<template>
  <main class="proxy-wrap">
    <aside v-if="service && layoutStore.navVisible" ref="sidebarEl" class="rule-nav">
      <div class="rule-nav__header">
        <span>规则列表</span>
        <button
          type="button"
          class="rule-nav__add"
          title="新建分组"
          aria-label="新建分组"
          @click="addGroup"
        >
          +
        </button>
      </div>
      <div
        class="rule-nav__body"
        :class="{ 'is-drop-ungrouped': dragState.dropTarget?.kind === 'ungrouped' }"
      >
        <div
          v-for="section in sidebarSections"
          :key="section.key"
          class="rule-nav__group"
          :class="{
            'is-ungrouped-section': section.isUngrouped,
            'is-drop-target':
              dragState.dropTarget?.kind === 'group' && dragState.dropTarget.id === section.key,
            'is-selected': !section.isUngrouped && selectedGroupId === section.key,
          }"
          :data-drop-group-id="section.isUngrouped ? undefined : section.key"
        >
          <el-tooltip
            v-if="!section.isUngrouped"
            :visible="hoveredGroupKey === section.group.id && renamingGroupId !== section.group.id"
            placement="right"
            manual
          >
            <template #content>{{ section.name }}</template>
            <div
              class="rule-nav__group-row"
              :class="{ 'is-selected': selectedGroupId === section.group.id }"
              tabindex="0"
              role="button"
              :aria-expanded="!section.collapsed"
              :data-nav-group-id="section.group.id"
              @click="onSidebarGroupClick(section.group)"
              @contextmenu.prevent="openNavGroupMenu(section.group, $event)"
              @keydown="onSidebarGroupKeydown($event, section.group)"
              @mouseenter="onNavGroupEnter(section.group.id)"
              @mouseleave="onNavGroupLeave"
            >
              <span class="rule-nav__chevron">{{ section.collapsed ? "▸" : "▾" }}</span>
              <input
                v-if="renamingGroupId === section.group.id"
                :ref="setGroupRenameInput"
                v-model="groupRenameDraft"
                class="rule-nav__rename"
                type="text"
                placeholder="未命名分组"
                aria-label="分组名称"
                @click.stop
                @contextmenu.prevent.stop
                @keydown="onGroupRenameKey($event, section.group)"
                @blur="commitGroupRename(section.group)"
              />
              <span
                v-else
                class="rule-nav__group-name url-clip"
                :data-key="`group:${section.group.id}`"
              >
                <span class="url-clip__window">
                  <span class="url-clip__text">{{ section.name }}</span>
                </span>
                <span class="url-clip__ell">…</span>
              </span>
              <span class="rule-nav__group-count">{{ section.count }}</span>
            </div>
          </el-tooltip>

          <template v-if="!section.collapsed">
            <el-tooltip
              v-for="rule in section.rules"
              :key="rule._key"
              :visible="hoveredKey === rule._key"
              placement="right"
              manual
            >
              <template #content>
                <template v-if="rule.name">
                  <div>{{ rule.name }}</div>
                  <div class="rule-nav__tip-url">{{ rule.urlPattern || "(未设置 URL)" }}</div>
                </template>
                <template v-else>{{ rule.urlPattern || "(未设置 URL)" }}</template>
              </template>
              <div
                class="rule-nav__item"
                :class="{
                  'is-active': !isCollapsed(rule),
                  'is-enabled': rule.enabled,
                  'is-renaming': renamingKey === rule._key,
                  'is-selected': selectedRuleKey === rule._key,
                  'is-dragging': dragState.draggingRuleKey === rule._key,
                  'is-draggable': !!rule.id,
                }"
                :data-nav-rule-key="rule._key"
                tabindex="0"
                role="button"
                @click="handleNavClick(rule)"
                @pointerdown="onNavRulePointerDown(rule, $event)"
                @contextmenu.prevent="openNavRuleMenu(rule, $event)"
                @keydown="onNavRuleKeydown($event, rule)"
                @mouseenter="onNavItemEnter(rule, $event)"
                @mouseleave="onNavItemLeave"
              >
                <span class="rule-nav__dot"></span>
                <input
                  v-if="renamingKey === rule._key"
                  :ref="setNavRenameInput"
                  v-model="renameDraft"
                  class="rule-nav__rename"
                  type="text"
                  @click.stop
                  @pointerdown.stop
                  @contextmenu.prevent.stop
                  @keydown="onNavRenameKey($event, rule)"
                  @blur="commitNavRename(rule)"
                />
                <span v-else class="rule-nav__url url-clip" :data-key="rule._key">
                  <span class="url-clip__window">
                    <span class="url-clip__text">{{ ruleLabel(rule) }}</span>
                  </span>
                  <span class="url-clip__ell">…</span>
                </span>
                <button
                  v-if="ruleConflictCount(rule) > 0"
                  type="button"
                  class="rule-nav__conflict"
                  :aria-label="ruleConflictAria(rule)"
                  :title="ruleConflictTooltip(rule)"
                  @click.stop="openConflictDialog"
                  @pointerdown.stop
                >
                  ⚠ 冲突 {{ ruleConflictCount(rule) }}
                </button>
              </div>
            </el-tooltip>
            <div
              v-if="!section.isUngrouped && section.rules.length === 0"
              class="rule-nav__group-empty"
            >
              暂无规则
            </div>
          </template>
        </div>

        <div
          v-if="groups.length === 0 && rulesByGroup(null).length === 0"
          class="rule-nav__empty"
        >
          暂无规则
        </div>
      </div>
    </aside>

    <div ref="contentEl" class="container">
      <div class="page-header">
        <h2 class="page-title">服务配置</h2>
        <p class="page-subtitle">配置服务、场景与 Mock 规则</p>
      </div>

      <el-card v-if="!service && !loading" class="config-card">
        <div class="empty-state">
          <div class="empty-icon">🧩</div>
          <div class="empty-text">请从左侧选择一个服务，或点击「新建服务」</div>
        </div>
      </el-card>

      <template v-if="service">
        <el-card class="config-card">
          <template #header>
            <div class="card-header">
              <span class="card-title">服务配置</span>
              <div class="service-header-actions">
                <div class="status-badge" :class="`is-${service.state}`">
                  {{ serviceStateLabel(service.state) }}
                </div>
                <el-button size="small" @click="serviceEditVisible = true">编辑服务</el-button>
              </div>
            </div>
          </template>

          <div class="service-summary">
            <div class="summary-item">
              <span class="summary-label">Key</span>
              <code>{{ service.key }}</code>
            </div>
            <div class="summary-item">
              <span class="summary-label">监听地址</span>
              <span>
                {{ service.listenAddr }}
                <span v-if="service.boundAddr" class="muted">（绑定 {{ service.boundAddr }}）</span>
              </span>
            </div>
            <div class="summary-item">
              <span class="summary-label">上游</span>
              <span>{{ upstreamSummary }}</span>
            </div>
            <div class="summary-item">
              <span class="summary-label">Profile</span>
              <span>{{ profileSummary }}</span>
            </div>
            <div class="summary-item">
              <span class="summary-label">Nacos 注册</span>
              <span class="nacos-state" :class="nacosRegClass">{{ nacosRegLabel }}</span>
            </div>
            <div v-if="service.lastError" class="summary-error">
              最后错误：{{ service.lastError }}
            </div>
          </div>

          <div class="action-bar">
            <el-button
              v-if="service.state !== 'running' && service.state !== 'starting'"
              type="primary"
              size="large"
              @click="handleStartService"
            >
              启动服务
            </el-button>
            <el-button
              v-if="service.state === 'running' || service.state === 'starting'"
              type="danger"
              size="large"
              @click="handleStopService"
            >
              停止服务
            </el-button>
            <el-button
              size="large"
              :disabled="service.state === 'starting' || service.state === 'stopping'"
              @click="handleRestartService"
            >
              重启服务
            </el-button>
            <el-button
              v-if="service.nacosRegister?.enabled"
              size="large"
              @click="handleRetryNacos"
            >
              重试 Nacos 注册
            </el-button>
            <span v-if="service.running" class="muted action-hint">
              运行中修改监听端口，保存后会自动重启
            </span>
          </div>
        </el-card>

        <el-card class="rules-card">
          <template #header>
            <div class="card-header">
              <div class="card-header-left">
                <span class="card-title">Mock 规则</span>
                <el-button
                  v-if="primaryConflicts.length === 0 && infoConflicts.length > 0"
                  text
                  size="small"
                  class="conflict-info-entry"
                  @click="openConflictDialog"
                >
                  冲突提示（{{ infoConflicts.length }}）
                </el-button>
                <div class="scenario-bar">
                  <span class="scenario-bar__label">当前场景</span>
                  <el-select
                    :model-value="activeScenario?.id ?? ''"
                    style="width: 200px"
                    size="small"
                    @change="onScenarioSelect"
                  >
                    <el-option
                      v-for="scenario in scenarios"
                      :key="scenario.id"
                      :label="scenario.isDefault ? `${scenario.name} (default)` : scenario.name"
                      :value="scenario.id"
                    />
                  </el-select>
                  <el-button size="small" @click="scenariosDialogVisible = true">场景管理</el-button>
                </div>
                <div class="all-enable">
                  <span class="all-enable__label">全部启用</span>
                  <TriStateSwitch
                    :checked="allBatchState.checked"
                    :indeterminate="allBatchState.indeterminate"
                    :disabled="rules.length === 0 || serviceBatchPending"
                    :aria-label="`全部规则批量启用（全部 ${allBatchState.total} 条，已启用 ${allBatchState.enabledCount} 条）`"
                    @click.stop
                    @keydown.stop
                    @change="toggleAllEnabled"
                  />
                </div>
              </div>
              <div class="card-actions">
                <el-button type="danger" style="color: #fff" plain :disabled="rules.length === 0" @click="handleClearRules">
                  清空规则
                </el-button>
                <el-button type="primary" @click="addNewRule">添加规则</el-button>
                <el-tooltip :content="filterHintText || '筛选规则页显示范围'" placement="top">
                  <el-select
                    :model-value="filterMode"
                    class="filter-select"
                    size="small"
                    style="width: 200px"
                    @change="onFilterModeChange"
                  >
                    <el-option label="展示全部" value="all" />
                    <el-option
                      label="仅展示当前分组"
                      value="current"
                      :disabled="!canUseCurrentFilter"
                    />
                    <el-option
                      v-if="!canUseCurrentFilter"
                      label="请先在规则列表选择分组或规则"
                      value="__filter_hint__"
                      disabled
                    />
                  </el-select>
                </el-tooltip>
                <el-tooltip :content="allExpanded ? '全部收起' : '全部展开'" placement="top">
                  <el-button
                    class="expand-toggle-btn"
                    :disabled="visibleRuleList.length === 0"
                    :icon="allExpanded ? Fold : Expand"
                    @click="toggleExpandAll"
                  />
                </el-tooltip>
              </div>
            </div>
          </template>

          <div v-if="primaryConflicts.length > 0" class="conflict-banner" role="status">
            <span class="conflict-banner__icon" aria-hidden="true">⚠</span>
            <span class="conflict-banner__text">发现 {{ primaryConflicts.length }} 处规则冲突</span>
            <span class="conflict-banner__hint">（不阻止保存与运行）</span>
            <el-button text size="small" @click="openConflictDialog">查看</el-button>
          </div>
          <div
            v-if="filterMode === 'current' && currentScope"
            class="filter-scope-hint"
          >
            当前显示范围：
            {{
              currentScope.kind === "group"
                ? `分组「${groupNameById(currentScope.id)}」`
                : "未分组"
            }}
          </div>

          <div class="rule-container">
            <div v-if="visibleSections.length === 0" class="empty-state">
              <div class="empty-icon">📝</div>
              <div class="empty-text">暂无规则，点击上方按钮添加</div>
            </div>
            <section
              v-for="section in visibleSections"
              :key="section.key"
              class="rule-section"
              :class="{ 'is-ungrouped': section.isUngrouped }"
            >
              <div class="rule-section__header" @click="toggleMainGroup(section.key)">
                <span class="rule-chevron">{{ isMainGroupCollapsed(section.key) ? "▸" : "▾" }}</span>
                <span
                  class="rule-section__title url-clip"
                  :data-key="`section:${section.key}`"
                  :title="section.name"
                >
                  <span class="url-clip__window">
                    <span class="url-clip__text">{{ section.name }}</span>
                  </span>
                  <span class="url-clip__ell">…</span>
                </span>
                <span class="rule-section__count">
                  {{ section.savedCount }} 条规则 · {{ section.enabledCount }} 启用
                </span>
                <span
                  v-if="!section.isUngrouped"
                  class="rule-section__switch"
                  @click.stop
                  @keydown.stop
                >
                  <TriStateSwitch
                    :checked="section.savedCount > 0 && section.enabledCount === section.savedCount"
                    :indeterminate="section.enabledCount > 0 && section.enabledCount < section.savedCount"
                    :disabled="section.savedCount === 0 || groupBatchPending(section.key)"
                    :aria-label="`分组 ${section.name} 批量启用（${section.enabledCount}/${section.savedCount}）`"
                    @change="(next: boolean) => toggleGroupEnabled(section.key, next)"
                  />
                </span>
                <button
                  v-if="sectionConflictCount(section) > 0"
                  type="button"
                  class="rule-section__conflict"
                  :aria-label="`本组涉及 ${sectionConflictCount(section)} 处规则冲突，点击查看（同一冲突内多条同组规则只计一次）`"
                  :title="`本组涉及 ${sectionConflictCount(section)} 处规则冲突（同一冲突内多条同组规则只计一次）`"
                  @click.stop="openConflictDialog"
                >
                  ⚠ 冲突 {{ sectionConflictCount(section) }}
                </button>
              </div>

              <div v-if="!isMainGroupCollapsed(section.key)" class="rule-section__body">
                <div v-if="section.rules.length === 0" class="rule-section__empty">
                  {{ section.isUngrouped ? "暂无未分组规则" : "该分组暂无规则" }}
                </div>
                <template v-for="rule in section.rules" :key="rule._key">
                  <div
                    class="rule-card"
                    :id="rule._key"
                    :class="{ 'is-conflict-highlight': highlightedRuleKeys.has(rule._key) }"
                  >
                <!-- 收起态 -->
                <div
                  v-if="isCollapsed(rule)"
                  class="rule-collapsed"
                  @click="toggleRule(rule)"
                  @contextmenu.prevent="openCardRuleMenu(rule, $event)"
                >
                  <span class="rule-chevron">▸</span>
                  <el-switch
                    :model-value="rule.enabled"
                    @change="(val: string | number | boolean) => onEnabledChange(rule, !!val)"
                    @click.stop
                  />
                  <div class="rule-collapsed__main" :class="{ 'is-named': rule.name }">
                    <span v-if="rule.name" class="rule-collapsed__name url-clip" :data-key="`${rule._key}:name`">
                      <span class="url-clip__window">
                        <span class="url-clip__text">{{ rule.name }}</span>
                      </span>
                      <span class="url-clip__ell">…</span>
                    </span>
                    <span class="rule-collapsed__url url-clip" :data-key="rule._key">
                      <span class="url-clip__window">
                        <span class="url-clip__text">{{ rule.urlPattern || "(未设置 URL)" }}</span>
                      </span>
                      <span class="url-clip__ell">…</span>
                    </span>
                  </div>
                  <span class="rule-badge">{{ rule.method }}</span>
                  <span class="rule-badge rule-badge--mode">{{ rule.mode }}</span>
                  <button
                    v-if="ruleConflictCount(rule) > 0"
                    type="button"
                    class="rule-conflict-badge"
                    :aria-label="ruleConflictAria(rule)"
                    :title="ruleConflictTooltip(rule)"
                    @click.stop
                  >
                    ⚠ 冲突 {{ ruleConflictCount(rule) }}
                  </button>
                  <el-tooltip content="删除规则" placement="top">
                    <el-icon class="rule-collapsed__delete" @click.stop="handleDeleteRule(ruleIndex(rule))">
                      <Delete />
                    </el-icon>
                  </el-tooltip>
                </div>

                <!-- 展开态 -->
                <template v-else>
                  <div
                    class="rule-header"
                    @click="toggleRule(rule)"
                    @contextmenu.prevent="openCardRuleMenu(rule, $event)"
                  >
                    <div class="rule-header__left">
                      <span class="rule-chevron">▾</span>
                      <div class="rule-switches" @click.stop>
                        <div class="switch-item">
                          <span class="switch-label">启用</span>
                          <el-switch
                            :model-value="rule.enabled"
                            @change="(val: string | number | boolean) => onEnabledChange(rule, !!val)"
                          />
                        </div>
                      </div>
                      <span class="rule-badge">{{ rule.method }}</span>
                      <span class="rule-badge rule-badge--mode">{{ rule.mode }}</span>
                      <span class="rule-badge rule-badge--source">来源：{{ sourceLabel(rule.source) }}</span>
                      <span class="rule-badge rule-badge--scenario">场景：{{ scenarioName(rule.scenarioId) }}</span>
                      <button
                        v-if="ruleConflictCount(rule) > 0"
                        type="button"
                        class="rule-conflict-badge"
                        :aria-label="ruleConflictAria(rule)"
                        :title="ruleConflictTooltip(rule)"
                        @click.stop
                      >
                        ⚠ 冲突 {{ ruleConflictCount(rule) }}
                      </button>
                    </div>
                    <el-button type="danger" text class="delete-btn" @click.stop="handleDeleteRule(ruleIndex(rule))">
                      删除
                    </el-button>
                  </div>

                  <div v-if="rule.requiresModeChoice" class="mode-choice-banner">
                    <span>旧版「转发并记录」规则已停用，请选择处理模式后再启用：</span>
                    <el-button size="small" @click="onModeChange(rule, 'mock')">Mock 模式</el-button>
                    <el-button size="small" @click="onModeChange(rule, 'mock_and_record')">Mock 并记录</el-button>
                    <el-button size="small" @click="onModeChange(rule, 'record')">录制模式</el-button>
                    <el-button size="small" @click="onModeChange(rule, 'forward')">转发模式</el-button>
                  </div>

                  <div class="rule-body">
                    <div class="form-row">
                      <div class="form-group form-group-name">
                        <label class="form-label">接口名称</label>
                        <el-input
                          :ref="(el) => setNameInputRef(rule._key, el)"
                          v-model="rule.name"
                          placeholder="可选，留空显示 URL"
                          clearable
                          @blur="commitName(rule)"
                          @clear="commitName(rule)"
                          @keyup.enter="commitName(rule)"
                        />
                      </div>
                      <div class="form-group form-group-method">
                        <label class="form-label">方法</label>
                        <el-select v-model="rule.method" @change="saveRule(ruleIndex(rule))">
                          <el-option
                            v-for="opt in methodOptions"
                            :key="opt.value"
                            :label="opt.label"
                            :value="opt.value"
                          />
                        </el-select>
                      </div>
                      <div class="form-group form-group-priority">
                        <label class="form-label">优先级</label>
                        <el-input-number
                          v-model="rule.priority"
                          :step="1"
                          :precision="0"
                          :value-on-clear="0"
                          controls-position="right"
                          @change="saveRule(ruleIndex(rule))"
                        />
                      </div>
                    </div>

                    <div class="form-row">
                      <div class="form-group form-group-url">
                        <label class="form-label">URL 匹配模式</label>
                        <el-input
                          :ref="(el) => setUrlInputRef(rule._key, el)"
                          v-model.trim="rule.urlPattern"
                          :placeholder="rule.isRegex ? '正则表达式，如 /api/.*' : '精确匹配，如 /api/users'"
                          @blur="saveRule(ruleIndex(rule))"
                        >
                          <template #suffix>
                            <el-tooltip
                              :content="rule.isRegex ? '正则匹配（点击切换为精确匹配）' : '精确匹配（点击切换为正则匹配）'"
                              placement="top"
                            >
                              <span
                                class="regex-toggle"
                                :class="{ active: rule.isRegex }"
                                @click="rule.isRegex = !rule.isRegex; saveRule(ruleIndex(rule))"
                              >
                                .*
                              </span>
                            </el-tooltip>
                          </template>
                        </el-input>
                      </div>
                    </div>

                    <div class="form-row">
                      <div class="form-group form-group-mode">
                        <label class="form-label">模式</label>
                        <el-select
                          :model-value="rule.mode"
                          @change="(val: string) => onModeChange(rule, val as RuleMode)"
                        >
                          <el-option
                            v-for="opt in modeOptions"
                            :key="opt.value"
                            :label="opt.label"
                            :value="opt.value"
                          />
                        </el-select>
                      </div>
                      <div class="form-group form-group-delay">
                        <label class="form-label">延迟(ms)</label>
                        <el-input-number
                          :model-value="rule.delayMs ?? undefined"
                          :min="0"
                          :max="600000"
                          :step="100"
                          controls-position="right"
                          @update:model-value="(val: number | undefined) => { rule.delayMs = typeof val === 'number' ? val : null }"
                          @change="saveRule(ruleIndex(rule))"
                        />
                      </div>
                      <div class="form-group form-group-fault">
                        <label class="form-label">故障注入</label>
                        <el-select
                          :model-value="faultTypeOf(rule)"
                          @change="(val: string) => onFaultTypeChange(rule, val as FaultType)"
                        >
                          <el-option
                            v-for="opt in faultOptions"
                            :key="opt.value"
                            :label="opt.label"
                            :value="opt.value"
                          />
                        </el-select>
                      </div>
                      <template v-if="rule.fault?.type === 'status_error'">
                        <div class="form-group form-group-fault-param">
                          <label class="form-label">故障状态码</label>
                          <el-input-number
                            :model-value="faultStatus(rule)"
                            :min="200"
                            :max="599"
                            :step="1"
                            controls-position="right"
                            @update:model-value="(val: number | undefined) => patchFault(rule, { status: val ?? 500 })"
                            @change="applyFault(rule)"
                          />
                        </div>
                        <div class="form-group form-group-fault-body">
                          <label class="form-label">故障响应体（可选）</label>
                          <el-input
                            :model-value="faultBody(rule)"
                            placeholder="错误响应体"
                            @update:model-value="(val: string) => patchFault(rule, { body: val })"
                            @blur="applyFault(rule)"
                          />
                        </div>
                      </template>
                      <template v-if="rule.fault?.type === 'timeout' || rule.fault?.type === 'connection_reset'">
                        <div class="form-group form-group-fault-param">
                          <label class="form-label">延迟(ms)</label>
                          <el-input-number
                            :model-value="faultDelay(rule)"
                            :min="0"
                            :max="60000"
                            :step="100"
                            controls-position="right"
                            @update:model-value="(val: number | undefined) => patchFault(rule, { delayMs: val ?? 0 })"
                            @change="applyFault(rule)"
                          />
                        </div>
                      </template>
                      <template v-if="rule.fault?.type === 'malformed' || rule.fault?.type === 'truncated'">
                        <div class="form-group form-group-fault-param">
                          <label class="form-label">故障状态码</label>
                          <el-input-number
                            :model-value="faultStatus(rule)"
                            :min="200"
                            :max="599"
                            :step="1"
                            controls-position="right"
                            @update:model-value="(val: number | undefined) => patchFault(rule, { status: val ?? 200 })"
                            @change="applyFault(rule)"
                          />
                        </div>
                        <div class="form-group form-group-fault-body">
                          <label class="form-label">Content-Type</label>
                          <el-input
                            :model-value="faultContentType(rule)"
                            @update:model-value="(val: string) => patchFault(rule, { contentType: val })"
                            @blur="applyFault(rule)"
                          />
                        </div>
                        <div class="form-group form-group-fault-body">
                          <label class="form-label">响应体</label>
                          <el-input
                            :model-value="faultBody(rule)"
                            @update:model-value="(val: string) => patchFault(rule, { body: val })"
                            @blur="applyFault(rule)"
                          />
                        </div>
                        <div v-if="rule.fault?.type === 'truncated'" class="form-group form-group-fault-param">
                          <label class="form-label">声明 Content-Length</label>
                          <el-input-number
                            :model-value="faultDeclaredLength(rule)"
                            :min="0"
                            :step="10"
                            controls-position="right"
                            @update:model-value="(val: number | undefined) => patchFault(rule, { declaredContentLength: val ?? 0 })"
                            @change="applyFault(rule)"
                          />
                        </div>
                      </template>
                    </div>

                    <details class="conditions-details">
                      <summary>匹配条件（P1 折叠区：Header / Query 全部 AND）</summary>
                      <div class="conditions-body">
                        <div class="conditions-group">
                          <div class="conditions-group__head">
                            <span>Header 条件</span>
                            <el-button size="small" text @click="addCondition(rule, 'headers')">添加</el-button>
                          </div>
                          <div
                            v-for="(cond, ci) in rule.conditions.headers"
                            :key="`h-${ci}`"
                            class="condition-row"
                          >
                            <el-input
                              :model-value="cond.name"
                              placeholder="Header 名称"
                              @update:model-value="(val: string) => { cond.name = val }"
                              @blur="saveRule(ruleIndex(rule))"
                            />
                            <el-select v-model="cond.op" style="width: 100px" @change="saveRule(ruleIndex(rule))">
                              <el-option label="等于" value="equals" />
                              <el-option label="存在" value="exists" />
                            </el-select>
                            <el-input
                              v-if="cond.op === 'equals'"
                              :model-value="cond.value ?? ''"
                              placeholder="值"
                              @update:model-value="(val: string) => { cond.value = val }"
                              @blur="saveRule(ruleIndex(rule))"
                            />
                            <el-button text type="danger" @click="removeCondition(rule, 'headers', ci)">删除</el-button>
                          </div>
                        </div>
                        <div class="conditions-group">
                          <div class="conditions-group__head">
                            <span>Query 条件</span>
                            <el-button size="small" text @click="addCondition(rule, 'query')">添加</el-button>
                          </div>
                          <div
                            v-for="(cond, ci) in rule.conditions.query"
                            :key="`q-${ci}`"
                            class="condition-row"
                          >
                            <el-input
                              :model-value="cond.name"
                              placeholder="Query 参数名"
                              @update:model-value="(val: string) => { cond.name = val }"
                              @blur="saveRule(ruleIndex(rule))"
                            />
                            <el-select v-model="cond.op" style="width: 100px" @change="saveRule(ruleIndex(rule))">
                              <el-option label="等于" value="equals" />
                              <el-option label="存在" value="exists" />
                            </el-select>
                            <el-input
                              v-if="cond.op === 'equals'"
                              :model-value="cond.value ?? ''"
                              placeholder="值"
                              @update:model-value="(val: string) => { cond.value = val }"
                              @blur="saveRule(ruleIndex(rule))"
                            />
                            <el-button text type="danger" @click="removeCondition(rule, 'query', ci)">删除</el-button>
                          </div>
                        </div>
                      </div>
                    </details>

                    <!-- 响应区域：默认响应 / 响应集共用 ResponseEditor -->
                    <div class="form-group">
                      <div class="response-header">
                        <div class="variant-tabs">
                          <div
                            class="variant-tab"
                            :class="{ 'is-active': rule.selectedVariantId === null }"
                            @click="selectVariant(rule, null)"
                          >
                            默认
                          </div>
                          <div
                            v-for="variant in rule.responseVariants"
                            :key="variant.id"
                            class="variant-tab"
                            :class="{ 'is-active': rule.selectedVariantId === variant.id }"
                            @click="selectVariant(rule, variant.id)"
                            @contextmenu.prevent="openVariantMenu(rule, variant.id, $event)"
                          >
                            {{ variant.name }}<span v-if="variant.kind === 'script'" class="variant-tab__kind">JS</span>
                          </div>
                          <div
                            class="variant-tab variant-tab--add"
                            title="新增响应"
                            @click="addVariant(rule)"
                          >
                            + 响应集
                          </div>
                        </div>
                        <div class="response-title">{{ getActiveResponseName(rule) }}</div>
                      </div>
                      <ResponseEditor
                        :key="`${rule.id || rule._key}:${rule.selectedVariantId ?? 'default'}`"
                        :model-value="getActiveResponseSpec(rule)"
                        :profile-default-charset="profileDefaultCharset"
                        :script-help="showScriptHelp"
                        @update:model-value="(val) => setActiveResponseSpec(rule, val)"
                        @commit="saveActiveResponse(rule)"
                      />
                    </div>
                  </div>
                </template>
              </div>
            </template>
              </div>
            </section>
          </div>
        </el-card>

        <ServiceEditDialog
          v-model="serviceEditVisible"
          :service="service"
          :profiles="profiles"
          :nacos-connections="nacosConnections"
          @saved="onServiceSaved"
        />

        <ScenariosDialog
          v-model="scenariosDialogVisible"
          :service-id="service.id"
          :scenarios="scenarios"
          :revision="service.revision"
          @refresh="reloadAll"
        />
      </template>
    </div>

    <!-- 右键菜单 -->
    <Teleport to="body">
      <div
        v-if="contextMenu.items.length"
        ref="contextMenuEl"
        class="context-menu"
        role="menu"
        tabindex="-1"
        :style="{ left: contextMenu.x + 'px', top: contextMenu.y + 'px' }"
        @keydown="onContextMenuKeydown"
      >
        <div
          v-for="(item, i) in contextMenu.items"
          :key="`${i}-${item.label}`"
          class="context-menu__entry"
          @mouseenter="onMenuItemHover(item, i)"
        >
          <button
            type="button"
            class="context-menu__item"
            :class="{
              'context-menu__item--danger': item.danger,
              'context-menu__item--disabled': item.disabled,
              'context-menu__item--active': i === contextMenu.activeIndex,
              'context-menu__item--checked': item.checked,
            }"
            role="menuitem"
            :tabindex="i === contextMenu.activeIndex ? 0 : -1"
            :disabled="item.disabled"
            :aria-disabled="item.disabled ? 'true' : undefined"
            :aria-haspopup="item.children?.length ? 'menu' : undefined"
            :aria-expanded="
              item.children?.length
                ? contextMenu.submenuOpenIndex === i
                  ? 'true'
                  : 'false'
                : undefined
            "
            :data-menu-item="i"
            @click="onMenuItemClick(item, i)"
            @focus="contextMenu.activeIndex = i"
          >
            <span class="context-menu__check" aria-hidden="true">
              {{ item.children?.length ? "▸" : item.checked ? "✓" : "" }}
            </span>
            <span class="context-menu__label">{{ item.label }}</span>
            <span v-if="item.checked" class="sr-only">（当前）</span>
          </button>
          <div
            v-if="item.children?.length && contextMenu.submenuOpenIndex === i"
            :ref="setSubmenuEl"
            class="context-menu__submenu"
            :class="{ 'is-flipped': submenuFlipped }"
            role="menu"
            tabindex="-1"
            @keydown="onSubmenuKeydown"
          >
            <button
              v-for="(child, ci) in item.children"
              :key="`${ci}-${child.label}`"
              type="button"
              class="context-menu__item"
              :class="{
                'context-menu__item--danger': child.danger,
                'context-menu__item--disabled': child.disabled,
                'context-menu__item--active': ci === contextMenu.submenuActiveIndex,
                'context-menu__item--checked': child.checked,
              }"
              role="menuitem"
              :tabindex="ci === contextMenu.submenuActiveIndex ? 0 : -1"
              :disabled="child.disabled"
              :aria-disabled="child.disabled ? 'true' : undefined"
              :data-submenu-item="ci"
              @mouseenter="contextMenu.submenuActiveIndex = ci"
              @click="onSubmenuItemClick(child)"
              @focus="contextMenu.submenuActiveIndex = ci"
            >
              <span class="context-menu__check" aria-hidden="true">
                {{ child.checked ? "✓" : "" }}
              </span>
              <span class="context-menu__label">{{ child.label }}</span>
              <span v-if="child.checked" class="sr-only">（当前）</span>
            </button>
          </div>
        </div>
      </div>
    </Teleport>

    <!-- 拖拽影子 -->
    <Teleport to="body">
      <div
        v-if="dragGhost"
        class="rule-drag-ghost"
        :style="{ left: dragGhost.x + 'px', top: dragGhost.y + 'px' }"
      >
        <span class="rule-badge">{{ dragGhost.method }}</span>
        <span class="rule-drag-ghost__label">{{ dragGhost.label }}</span>
      </div>
    </Teleport>

    <!-- 冲突弹窗 -->
    <el-dialog
      v-model="conflictDialogVisible"
      title="规则冲突"
      width="760px"
      append-to-body
      destroy-on-close
      class="conflict-dialog"
    >
      <div
        v-if="!conflictReport || conflictReport.conflicts.length === 0"
        class="conflict-empty"
      >
        未发现规则冲突
      </div>
      <template v-else>
        <details
          v-for="group in conflictDialogGroups"
          :key="group.key"
          class="conflict-dialog__group"
          :class="{ 'conflict-dialog__group--info': group.collapsible }"
          :open="!group.collapsible"
        >
          <summary class="conflict-dialog__group-title">{{ group.title }}</summary>
          <div
            v-for="(conflict, ci) in group.conflicts"
            :key="`${group.key}-${ci}`"
            class="conflict-item"
          >
            <div class="conflict-item__header">
              <span class="conflict-severity" :class="`is-${conflict.severity}`">
                {{ conflictSeverityLabel(conflict.severity) }}
              </span>
              <span class="conflict-type">{{ conflictTypeLabel(conflict.conflictType) }}</span>
              <span v-if="conflict.methods.length > 0" class="conflict-methods">
                {{ conflict.methods.join(" / ") }}
              </span>
              <span v-if="scenarios.length > 1" class="conflict-methods">
                场景：{{ scenarioName(conflict.scenarioId) }}
              </span>
              <span v-if="conflict.conditional" class="conflict-methods">满足条件时</span>
              <el-button
                v-if="conflict.rules.length > 1"
                text
                size="small"
                class="conflict-view-all"
                @click="viewConflictInAllRules(conflict)"
              >
                在全部规则中查看
              </el-button>
            </div>
            <div class="conflict-item__message">{{ conflict.message }}</div>
            <div class="conflict-item__rules">
              <div
                v-for="ref in conflict.rules"
                :key="`${ci}-${ref.ruleId}`"
                class="conflict-rule"
                :class="{ 'is-winner': conflict.winRuleId === ref.ruleId }"
              >
                <div class="conflict-rule__main">
                  <button
                    type="button"
                    class="conflict-rule__label"
                    :title="ref.urlPattern"
                    @click="locateConflictRule(ref.ruleId)"
                  >
                    {{ ref.label }}
                  </button>
                  <span class="rule-badge">{{ ref.method }}</span>
                  <span class="rule-badge">{{ ref.isRegex ? "正则" : "精确" }}</span>
                  <span class="conflict-rule__group">{{ conflictRuleGroupLabel(ref) }}</span>
                  <span
                    v-if="conflict.winRuleId === ref.ruleId"
                    class="conflict-rule__winner"
                    aria-label="实际生效规则"
                  >
                    实际生效
                  </span>
                  <el-button size="small" text @click="locateConflictRule(ref.ruleId)">
                    定位
                  </el-button>
                </div>
                <div v-if="ref.name" class="conflict-rule__url">{{ ref.urlPattern }}</div>
              </div>
            </div>
          </div>
        </details>
      </template>
    </el-dialog>
  </main>
</template>

<style scoped lang="scss">
.proxy-wrap {
  flex: 1;
  min-height: 0;
  display: flex;
  align-items: stretch;
  background: #f5f5f7;
}

.rule-nav {
  width: 240px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  background: rgba(255, 255, 255, 0.8);
  backdrop-filter: blur(20px);
  -webkit-backdrop-filter: blur(20px);
  border-right: 1px solid rgba(0, 0, 0, 0.08);
}

.rule-nav__header {
  padding: 20px;
  border-bottom: 1px solid rgba(0, 0, 0, 0.06);
  font-size: 11px;
  font-weight: 600;
  color: #86868b;
  text-transform: uppercase;
  letter-spacing: 0.5px;
}

.rule-nav__body {
  flex: 1;
  min-height: 0;
  padding: 12px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.rule-nav__item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  cursor: pointer;
  user-select: none;
  transition: background 0.2s ease;
}

.rule-nav__item:hover {
  background: #f0f0f5;
}

.rule-nav__item.is-active {
  background: #eaf2ff;
}

.rule-nav__dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: #d2d2d7;
  flex-shrink: 0;
}

.rule-nav__item.is-enabled .rule-nav__dot {
  background: #34c759;
}

.rule-nav__url {
  flex: 1;
  min-width: 0;
  font-size: 13px;
  color: #86868b;
  white-space: nowrap;
}

.rule-nav__rename {
  flex: 1;
  min-width: 0;
  padding: 0;
  border: none;
  outline: none;
  background: transparent;
  font-family: inherit;
  font-size: 13px;
  font-weight: 500;
  color: #1d1d1f;
  line-height: 20px;
  user-select: text;
}

.url-clip {
  position: relative;
  display: block;
  overflow: hidden;
}

.url-clip.is-truncated {
  padding-left: 22px;
}

.url-clip__window {
  display: flex;
  flex-direction: row-reverse;
  justify-content: flex-end;
  overflow: hidden;
  width: 100%;
}

.url-clip.is-truncated .url-clip__window {
  justify-content: flex-start;
}

.url-clip__text {
  flex: 0 0 auto;
}

.url-clip__ell {
  display: none;
  position: absolute;
  left: 0;
  top: 50%;
  transform: translateY(-58%);
  background: transparent;
  pointer-events: none;
  align-items: center;
  white-space: nowrap;
  line-height: 1;
  padding-left: 4px;
}

.url-clip.is-truncated .url-clip__ell {
  display: flex;
}

.rule-nav__item.is-active .rule-nav__url,
.rule-nav__item.is-enabled .rule-nav__url {
  color: #1d1d1f;
}

.rule-nav__empty {
  padding: 12px;
  font-size: 13px;
  color: #c0c0c5;
  text-align: center;
}

.container {
  flex: 1;
  min-width: 0;
  padding: 32px;
  overflow-y: auto;
  background: #f5f5f7;
}

.page-header {
  margin-bottom: 24px;
}

.page-title {
  font-size: 28px;
  font-weight: 700;
  color: #1d1d1f;
  margin: 0 0 8px 0;
  letter-spacing: -0.5px;
}

.page-subtitle {
  font-size: 15px;
  color: #86868b;
  margin: 0;
}

.config-card,
.rules-card {
  margin-bottom: 24px;
  border: none;
  border-radius: 16px;
  overflow: hidden;
}

.card-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 16px;
  flex-wrap: wrap;
}

.card-header-left {
  display: flex;
  align-items: center;
  gap: 16px;
  flex-wrap: wrap;
}

.card-title {
  font-size: 17px;
  font-weight: 600;
  color: #1d1d1f;
}

.card-actions {
  display: flex;
  align-items: center;
  gap: 12px;
}

.service-header-actions {
  display: flex;
  align-items: center;
  gap: 12px;
}

.status-badge {
  padding: 6px 14px;
  border-radius: 20px;
  font-size: 13px;
  font-weight: 500;
  background: #f5f5f7;
  color: #86868b;
  transition: all 0.3s ease;
}

.status-badge.is-running {
  background: rgba(52, 199, 89, 0.12);
  color: #34c759;
}

.status-badge.is-starting,
.status-badge.is-stopping {
  background: rgba(255, 159, 10, 0.12);
  color: #d98200;
}

.status-badge.is-error {
  background: rgba(255, 59, 48, 0.12);
  color: #ff3b30;
}

.service-summary {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px 24px;
  padding: 4px 0 16px;
}

.summary-item {
  display: flex;
  gap: 10px;
  align-items: baseline;
  font-size: 13px;
  color: #1d1d1f;
  min-width: 0;
  word-break: break-all;
}

.summary-label {
  width: 84px;
  flex-shrink: 0;
  color: #86868b;
  font-weight: 500;
}

.summary-item code {
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 12px;
  background: #f5f5f7;
  padding: 2px 6px;
  border-radius: 4px;
}

.summary-error {
  grid-column: 1 / -1;
  padding: 8px 12px;
  border-radius: 8px;
  background: #fef0f0;
  color: #f56c6c;
  font-size: 12px;
  word-break: break-all;
}

.muted {
  color: #86868b;
  font-size: 12px;
}

.nacos-state.is-ok {
  color: #34c759;
}

.nacos-state.is-warn,
.nacos-state.is-pending {
  color: #d98200;
}

.nacos-state.is-error {
  color: #ff3b30;
}

.action-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 12px;
  padding-top: 16px;
  border-top: 1px solid #e8e8ed;
}

.action-bar .el-button {
  min-width: 110px;
  height: 40px;
  font-weight: 500;
}

.action-hint {
  margin-left: 4px;
}

.scenario-bar {
  display: flex;
  align-items: center;
  gap: 8px;
}

.scenario-bar__label {
  font-size: 12px;
  color: #86868b;
}

.all-enable {
  display: flex;
  align-items: center;
  gap: 8px;
}

.all-enable__label {
  font-size: 13px;
  font-weight: 500;
  color: #86868b;
}

.btn-icon {
  font-size: 16px;
  margin-right: 4px;
}

.rule-container {
  display: flex;
  flex-direction: column;
  gap: 16px;
  flex: 1;
  min-width: 0;
}

.rule-header__left {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}

.rule-chevron {
  width: 20px;
  text-align: center;
  font-size: 12px;
  color: #86868b;
  user-select: none;
  flex-shrink: 0;
}

.rule-collapsed {
  display: flex;
  align-items: center;
  gap: 14px;
  cursor: pointer;
  padding: 4px 0;
}

.rule-collapsed__main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.rule-collapsed__name,
.rule-collapsed__url {
  min-width: 0;
  font-size: 14px;
  font-weight: 500;
  color: #1d1d1f;
  white-space: nowrap;
}

.rule-collapsed__main.is-named .rule-collapsed__url {
  font-size: 12px;
  font-weight: 400;
  color: #86868b;
}

.rule-collapsed__delete {
  flex-shrink: 0;
  font-size: 16px;
  color: #86868b;
  cursor: pointer;
  transition: color 0.2s ease;
}

.rule-collapsed__delete:hover {
  color: #f56c6c;
}

.rule-badge {
  flex-shrink: 0;
  padding: 2px 8px;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
  background: #ececf1;
  color: #555;
  font-family: "SF Mono", Monaco, Consolas, monospace;
}

.rule-badge--mode {
  background: rgba(0, 113, 227, 0.1);
  color: #0071e3;
  font-family: inherit;
}

.rule-badge--source,
.rule-badge--scenario {
  background: #f0f0f5;
  color: #86868b;
  font-family: inherit;
  font-weight: 500;
}

.rule-card {
  background: #fafafa;
  border-radius: 12px;
  padding: 20px;
  transition: all 0.2s ease;
}

.rule-card:hover {
  background: #f5f5f7;
}

.rule-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  margin-bottom: 16px;
  cursor: pointer;
  user-select: none;
  gap: 12px;
}

.rule-switches {
  display: flex;
  gap: 24px;
  cursor: default;
}

.switch-item {
  display: flex;
  align-items: center;
  gap: 10px;
}

.switch-label {
  font-size: 14px;
  font-weight: 500;
  color: #1d1d1f;
}

.delete-btn {
  font-size: 14px;
  font-weight: 500;
  color: #fff;
}

.mode-choice-banner {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  margin-bottom: 14px;
  padding: 10px 14px;
  border-radius: 10px;
  background: #fff7e6;
  border: 1px solid #ffe2b3;
  color: #8a5a00;
  font-size: 13px;
}

.rule-body {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.form-row {
  display: flex;
  flex-wrap: wrap;
  gap: 16px;
  align-items: flex-end;
}

.form-group {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}

.form-group-name {
  flex: 1;
  min-width: 200px;
}

.form-group-method {
  width: 120px;
  flex-shrink: 0;
}

.form-group-priority {
  width: 150px;
  flex-shrink: 0;
}

.form-group-url {
  flex: 1;
  min-width: 240px;
}

.form-group-mode {
  width: 220px;
  flex-shrink: 0;
}

.form-group-delay {
  width: 160px;
  flex-shrink: 0;
}

.form-group-fault {
  width: 170px;
  flex-shrink: 0;
}

.form-group-fault-param {
  width: 160px;
  flex-shrink: 0;
}

.form-group-fault-body {
  flex: 1;
  min-width: 180px;
}

.form-label {
  font-size: 13px;
  font-weight: 500;
  color: #86868b;
}

.empty-state {
  text-align: center;
  padding: 48px 24px;
  color: #86868b;
}

.empty-icon {
  font-size: 48px;
  margin-bottom: 16px;
  opacity: 0.5;
}

.empty-text {
  font-size: 15px;
}

.regex-toggle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  border-radius: 6px;
  font-size: 12px;
  font-weight: 600;
  font-family: "SF Mono", Monaco, Consolas, monospace;
  cursor: pointer;
  background: #f0f0f0;
  color: #86868b;
  transition: all 0.2s ease;
  user-select: none;
}

.regex-toggle:hover {
  background: #e8e8ed;
  color: #1d1d1f;
}

.regex-toggle.active {
  background: linear-gradient(135deg, #667eea 0%, #764ba2 100%);
  color: #fff;
  box-shadow: 0 2px 8px rgba(102, 126, 234, 0.3);
}

.conditions-details {
  border: 1px solid #ececf1;
  border-radius: 10px;
  padding: 10px 14px;
  background: #fff;
}

.conditions-details summary {
  cursor: pointer;
  font-size: 13px;
  font-weight: 500;
  color: #86868b;
  user-select: none;
}

.conditions-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  margin-top: 12px;
}

.conditions-group__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12px;
  color: #86868b;
  margin-bottom: 6px;
}

.condition-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}

.condition-row .el-input:first-child {
  width: 200px;
  flex-shrink: 0;
}

.condition-row .el-input:nth-child(3) {
  flex: 1;
  min-width: 100px;
}

.response-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 8px;
}

.response-header .variant-tabs {
  flex: 1;
  min-width: 0;
}

.response-title {
  font-size: 13px;
  font-weight: 600;
  color: #1d1d1f;
  flex-shrink: 0;
}

.variant-tabs {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.variant-tab {
  padding: 5px 12px;
  border-radius: 6px;
  font-size: 12px;
  font-weight: 500;
  color: #86868b;
  background: #f0f0f5;
  cursor: pointer;
  user-select: none;
  transition: all 0.15s ease;
  white-space: nowrap;
}

.variant-tab:hover {
  background: #e8e8ed;
  color: #1d1d1f;
}

.variant-tab.is-active {
  background: linear-gradient(135deg, #667eea 0%, #764ba2 100%);
  color: #fff;
  box-shadow: 0 2px 8px rgba(102, 126, 234, 0.3);
}

.variant-tab__kind {
  margin-left: 4px;
  padding: 0 4px;
  border-radius: 3px;
  font-size: 10px;
  font-weight: 600;
  line-height: 14px;
  color: #86868b;
  background: rgba(0, 0, 0, 0.06);
}

.variant-tab.is-active .variant-tab__kind {
  color: #fff;
  background: rgba(255, 255, 255, 0.25);
}

.variant-tab--add {
  background: transparent;
  border: 1px dashed #d2d2d7;
  color: #86868b;
}

.variant-tab--add:hover {
  border-color: #0071e3;
  color: #0071e3;
  background: transparent;
}

.highlight-flash {
  animation: highlightFlash 0.8s ease;
}

@keyframes highlightFlash {
  0% {
    box-shadow: 0 0 0 2px rgba(255, 255, 255, 0), inset 0 0 0 100px rgba(245, 108, 108, 0);
  }
  30% {
    box-shadow: 0 0 0 2px white, 0 0 0 6px rgba(245, 108, 108, 0.6);
    background-color: rgba(245, 108, 108, 0.15);
  }
  100% {
    box-shadow: 0 0 0 2px rgba(255, 255, 255, 0), inset 0 0 0 100px rgba(245, 108, 108, 0);
  }
}

/* ==================== 分组 / 选中 / 拖拽 / 冲突 ==================== */

.rule-nav__header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.rule-nav__add {
  width: 22px;
  height: 22px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  border: 1px solid rgba(0, 0, 0, 0.1);
  border-radius: 6px;
  background: #fff;
  color: #555;
  font-size: 15px;
  line-height: 1;
  cursor: pointer;
}

.rule-nav__add:hover {
  color: #0071e3;
  border-color: rgba(0, 113, 227, 0.4);
}

.rule-nav__add:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: 1px;
}

.rule-nav__group {
  display: flex;
  flex-direction: column;
  gap: 2px;
  border-radius: 8px;
  transition: background 0.15s ease, box-shadow 0.15s ease;
}

.rule-nav__group.is-drop-target {
  background: rgba(0, 113, 227, 0.08);
  box-shadow: inset 0 0 0 1.5px rgba(0, 113, 227, 0.55);
}

.rule-nav__body.is-drop-ungrouped {
  background: rgba(0, 113, 227, 0.04);
  box-shadow: inset 0 0 0 1.5px rgba(0, 113, 227, 0.45);
}

.rule-nav__group-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 8px 10px;
  border-radius: 8px;
  cursor: pointer;
  user-select: none;
  color: #1d1d1f;
  outline: none;
}

.rule-nav__group-row:hover {
  background: #f0f0f5;
}

.rule-nav__group-row.is-selected {
  background: #dfeaff;
  box-shadow: inset 3px 0 0 #0071e3;
}

.rule-nav__group-row:focus-visible,
.rule-nav__item:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: -2px;
}

.rule-nav__chevron {
  width: 14px;
  flex-shrink: 0;
  text-align: center;
  font-size: 11px;
  color: #86868b;
  user-select: none;
}

.rule-nav__group-name {
  flex: 1;
  min-width: 0;
  font-size: 13px;
  font-weight: 600;
  white-space: nowrap;
}

.rule-nav__group-count {
  flex-shrink: 0;
  min-width: 18px;
  padding: 1px 6px;
  border-radius: 10px;
  background: #ececf1;
  color: #86868b;
  font-size: 11px;
  font-weight: 600;
  text-align: center;
}

.rule-nav__group-empty {
  padding: 4px 10px 8px 30px;
  font-size: 12px;
  color: #c0c0c5;
}

.rule-nav__group:not(.is-ungrouped-section) .rule-nav__item {
  padding-left: 26px;
}

.rule-nav__item {
  position: relative;
  outline: none;
}

.rule-nav__item.is-selected {
  background: #dfeaff;
  box-shadow: inset 3px 0 0 #0071e3;
}

.rule-nav__item.is-draggable {
  cursor: grab;
}

.rule-nav__item.is-dragging {
  opacity: 0.45;
}

.rule-nav__conflict {
  flex-shrink: 0;
  padding: 1px 6px;
  border: none;
  border-radius: 10px;
  background: rgba(245, 108, 108, 0.12);
  color: #c45656;
  font-family: inherit;
  font-size: 10px;
  font-weight: 600;
  white-space: nowrap;
  cursor: pointer;
}

.rule-nav__conflict:hover {
  background: rgba(245, 108, 108, 0.2);
}

.rule-conflict-badge {
  flex-shrink: 0;
  padding: 2px 8px;
  border: none;
  border-radius: 6px;
  background: rgba(255, 159, 10, 0.14);
  color: #a35b00;
  font-family: inherit;
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
}

.rule-conflict-badge:hover {
  background: rgba(255, 159, 10, 0.26);
}

.conflict-info-entry {
  padding: 0 4px !important;
  color: #a35b00 !important;
  font-size: 12px !important;
}

.conflict-banner {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 14px;
  padding: 8px 12px;
  border-radius: 10px;
  background: #fff7e6;
  border: 1px solid #ffe2b3;
  color: #8a5a00;
  font-size: 13px;
}

.conflict-banner__icon {
  flex-shrink: 0;
}

.conflict-banner__hint {
  color: #b08a4a;
  font-size: 12px;
}

.conflict-banner .el-button {
  margin-left: auto;
  font-weight: 600;
}

.filter-scope-hint {
  margin-bottom: 12px;
  font-size: 12px;
  color: #86868b;
}

.filter-select {
  flex-shrink: 0;
}

.rule-container {
  gap: 14px;
}

.rule-section {
  border: 1px solid #ececf1;
  border-radius: 12px;
  background: #fff;
  overflow: hidden;
}

.rule-section__header {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 10px 14px;
  background: #fafafa;
  cursor: pointer;
  user-select: none;
}

.rule-section__header:hover {
  background: #f5f5f7;
}

.rule-section__title {
  flex: 0 1 auto;
  min-width: 80px;
  max-width: 45%;
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
  white-space: nowrap;
}

.rule-section__count {
  font-size: 12px;
  color: #86868b;
  white-space: nowrap;
}

.rule-section__switch {
  display: inline-flex;
  align-items: center;
}

.rule-section__conflict {
  padding: 2px 8px;
  border: none;
  border-radius: 6px;
  background: rgba(255, 159, 10, 0.14);
  color: #a35b00;
  font-family: inherit;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
  cursor: pointer;
}

.rule-section__conflict:hover {
  background: rgba(255, 159, 10, 0.26);
}

.rule-section__body {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 14px;
}

.rule-section__empty {
  padding: 14px;
  text-align: center;
  font-size: 13px;
  color: #c0c0c5;
}

.rule-card.is-conflict-highlight {
  animation: conflictHighlight 1.8s ease;
}

@keyframes conflictHighlight {
  0% {
    box-shadow: 0 0 0 2px rgba(245, 108, 108, 0.7);
    background-color: rgba(245, 108, 108, 0.12);
  }
  100% {
    box-shadow: 0 0 0 0 rgba(245, 108, 108, 0);
  }
}
</style>

<!-- 右键菜单 / 拖拽影子 / 冲突弹窗：Teleport 到 body，scoped 命中不了，需全局 -->
<style lang="scss">
.context-menu {
  position: fixed;
  z-index: 9999;
  min-width: 150px;
  max-width: 280px;
  padding: 4px;
  background: #fff;
  border-radius: 8px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.12);
  border: 1px solid rgba(0, 0, 0, 0.06);
  outline: none;
}

.context-menu__entry {
  position: relative;
}

.context-menu__item {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  padding: 7px 12px;
  border: none;
  border-radius: 5px;
  background: transparent;
  font-family: inherit;
  font-size: 13px;
  color: #1d1d1f;
  text-align: left;
  cursor: pointer;
  user-select: none;
}

.context-menu__item:hover,
.context-menu__item--active {
  background: #f0f0f5;
}

.context-menu__item:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: -2px;
}

.context-menu__item--danger {
  color: #f56c6c;
}

.context-menu__item--danger:hover,
.context-menu__item--danger.context-menu__item--active {
  background: rgba(245, 108, 108, 0.1);
}

.context-menu__item--disabled {
  color: #b0b0b5;
  cursor: not-allowed;
}

.context-menu__item--disabled:hover {
  background: transparent;
}

.context-menu__item--checked {
  font-weight: 600;
}

.context-menu__check {
  width: 14px;
  flex-shrink: 0;
  text-align: center;
  font-size: 11px;
  color: #86868b;
}

.context-menu__label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.context-menu__submenu {
  position: absolute;
  left: 100%;
  top: -4px;
  z-index: 1;
  min-width: 160px;
  max-height: min(320px, 60vh);
  overflow-y: auto;
  padding: 4px;
  background: #fff;
  border-radius: 8px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.12);
  border: 1px solid rgba(0, 0, 0, 0.06);
  outline: none;
}

.context-menu__submenu.is-flipped {
  left: auto;
  right: 100%;
}

.rule-drag-ghost {
  position: fixed;
  z-index: 10000;
  display: flex;
  align-items: center;
  gap: 6px;
  max-width: 260px;
  padding: 6px 10px;
  background: #fff;
  border: 1px solid rgba(0, 0, 0, 0.08);
  border-radius: 8px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.18);
  font-size: 12px;
  color: #1d1d1f;
  pointer-events: none;
}

.rule-drag-ghost__label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  margin: -1px;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}

body.rule-dragging,
body.rule-dragging * {
  user-select: none !important;
}

body.rule-drag-valid,
body.rule-drag-valid * {
  cursor: grabbing !important;
}

body.rule-drag-invalid,
body.rule-drag-invalid * {
  cursor: not-allowed !important;
}

.conflict-dialog .el-dialog__body {
  max-height: 68vh;
  overflow-y: auto;
}

.conflict-empty {
  padding: 24px;
  text-align: center;
  color: #86868b;
}

.conflict-dialog__group {
  margin-bottom: 12px;
}

.conflict-dialog__group > summary {
  padding: 6px 0;
  font-size: 13px;
  font-weight: 600;
  color: #1d1d1f;
  cursor: pointer;
  user-select: none;
}

.conflict-dialog__group--info > summary {
  color: #86868b;
  font-weight: 500;
}

.conflict-item {
  margin-bottom: 10px;
  padding: 12px;
  border: 1px solid #ececf1;
  border-radius: 10px;
  background: #fafafa;
}

.conflict-item__header {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 6px;
}

.conflict-severity {
  padding: 2px 8px;
  border-radius: 10px;
  font-size: 11px;
  font-weight: 600;
}

.conflict-severity.is-error {
  background: rgba(255, 59, 48, 0.12);
  color: #ff3b30;
}

.conflict-severity.is-warning {
  background: rgba(255, 159, 10, 0.14);
  color: #a35b00;
}

.conflict-severity.is-info {
  background: #ececf1;
  color: #86868b;
}

.conflict-type {
  font-size: 13px;
  font-weight: 600;
  color: #1d1d1f;
}

.conflict-methods {
  padding: 1px 6px;
  border-radius: 4px;
  background: #ececf1;
  color: #555;
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 11px;
}

.conflict-view-all {
  margin-left: auto;
}

.conflict-item__message {
  margin-bottom: 8px;
  font-size: 13px;
  line-height: 1.6;
  color: #1d1d1f;
}

.conflict-item__rules {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.conflict-rule {
  padding: 8px 10px;
  border: 1px solid #ececf1;
  border-radius: 8px;
  background: #fff;
}

.conflict-rule.is-winner {
  border-color: rgba(52, 199, 89, 0.45);
  background: rgba(52, 199, 89, 0.05);
}

.conflict-rule__main {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.conflict-rule__label {
  max-width: 320px;
  padding: 0;
  border: none;
  background: transparent;
  font-family: inherit;
  font-size: 13px;
  font-weight: 600;
  color: #0071e3;
  text-align: left;
  cursor: pointer;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.conflict-rule__label:hover {
  text-decoration: underline;
}

.conflict-rule__group {
  font-size: 12px;
  color: #86868b;
}

.conflict-rule__winner {
  padding: 1px 7px;
  border-radius: 10px;
  background: rgba(52, 199, 89, 0.14);
  color: #248a3d;
  font-size: 11px;
  font-weight: 600;
}

.conflict-rule__url {
  margin-top: 4px;
  font-family: "SF Mono", Monaco, Consolas, monospace;
  font-size: 12px;
  color: #86868b;
  word-break: break-all;
}

.rule-nav__tip-url {
  font-size: 12px;
  opacity: 0.85;
}
</style>

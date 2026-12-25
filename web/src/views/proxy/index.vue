<script setup lang="ts">
import { reactive, ref, computed, onMounted, onUnmounted, watch, nextTick } from "vue";
import { useRoute } from "vue-router";
import { ElMessage, ElMessageBox } from "element-plus";
import {
  getService,
  listRules,
  updateService,
  startService,
  stopService,
  addRule,
  updateRule,
  deleteRule,
  deleteRulesByService,
  validateScript,
  listRuleGroups,
  addRuleGroup,
  renameRuleGroup as renameRuleGroupApi,
  deleteRuleGroup as deleteRuleGroupApi,
  setRuleGroup as setRuleGroupApi,
  setGroupRulesEnabled,
  setAllRulesEnabled,
  analyzeRuleConflicts,
} from "@/api";
import {
  addVariant as addVariantApi,
  renameVariant as renameVariantApi,
  updateVariant as updateVariantApi,
  selectVariant as selectVariantApi,
  deleteVariant as deleteVariantApi,
  subscribeRuleChanges,
} from "@/api";
import type {
  MockRule,
  Method,
  ResponseKind,
  ResponseVariant,
  RuleChangeEvent,
  RuleGroupSummary,
  RuleGroupDeleteResult,
  ConflictReport,
  RuleConflict,
  ConflictRuleRef,
} from "@/types";
import CodeEditor from "@/components/CodeEditor.vue";
import TriStateSwitch from "@/components/TriStateSwitch.vue";
import { useLayoutStore } from "@/stores";
import * as prettier from "prettier/standalone";
import * as parserBabel from "prettier/plugins/babel";
import * as estree from "prettier/plugins/estree";
import { Fold, Expand, Delete } from "@element-plus/icons-vue";

const route = useRoute();
const layoutStore = useLayoutStore();

/** HTTP 方法选项 */
const methodOptions: { value: Method; label: string }[] = [
  { value: "ALL", label: "ALL" },
  { value: "GET", label: "GET" },
  { value: "POST", label: "POST" },
  { value: "PUT", label: "PUT" },
  { value: "DELETE", label: "DELETE" },
];

const form = reactive({
  id: "",
  name: "",
  listenAddr: "",
  targetUrl: "",
});

/** 规则条目扩展客户端 key：已保存规则用 id，未保存新规则用临时 key（会话内稳定，不随排序/保存变化） */
interface RuleVM extends MockRule {
  _key: string;
  /**
   * 上次从后端加载或保存成功后的原始值（不含变体）。
   * 用于两件事：脏检查（没变就不发保存）与收到规则变更事件时判断本条是否有未保存改动。
   * 未保存的新规则为 null。
   */
  _snapshot: MockRule | null;
}

/** 参与脏检查与局部刷新的规则自身字段（不含变体，变体走专用接口） */
const RULE_FIELDS = [
  "name",
  "urlPattern",
  "isRegex",
  "method",
  "enabled",
  "forwardAndRecord",
  "mockResponse",
  "delayMs",
  "useScript",
  "selectedVariantId",
] as const satisfies readonly (keyof MockRule)[];

/** 规则自身字段（含变体列表）的浅拷贝，作为快照；变体列表只用于编辑器内容比对，不参与规则字段脏检查 */
function snapshotOf(rule: MockRule): MockRule {
  return { ...rule, responseVariants: rule.responseVariants.map((v) => ({ ...v })) };
}

/** 两条规则在自身字段上是否一致（忽略变体列表内容，变体由后端维护） */
function ruleFieldsEqual(a: MockRule, b: MockRule): boolean {
  return RULE_FIELDS.every((k) => a[k] === b[k]);
}

/** 本条规则是否有未保存改动 */
function isDirty(rule: RuleVM): boolean {
  return rule._snapshot === null || !ruleFieldsEqual(rule, rule._snapshot);
}

const rules = ref<RuleVM[]>([]);
const groups = ref<RuleGroupSummary[]>([]);
const isRunning = ref(false);

/** 折叠状态：key 为 RuleVM._key，true=收起；缺省视为展开 */
const collapsed = ref<Record<string, boolean>>({});
/** 侧边栏分组折叠（默认展开，仅会话内） */
const sidebarGroupCollapsed = reactive<Record<string, boolean>>({});
/** 规则页分组区块折叠（key 为分组 id 或未分组哨兵，默认展开） */
const mainGroupCollapsed = reactive<Record<string, boolean>>({});
const UNGROUPED_KEY = "__ungrouped__";

/** 唯一选中项：分组与规则互斥 */
const selectedGroupId = ref<string | null>(null);
const selectedRuleKey = ref<string | null>(null);

/** 规则页筛选：展示全部 / 仅展示当前分组（当前选中分组或规则所属分组） */
const filterMode = ref<"all" | "current">("all");

/** 分组就地重命名 */
const renamingGroupId = ref<string | null>(null);
const groupRenameSurface = ref<"sidebar" | "main">("sidebar");
const groupRenameDraft = ref("");
let groupRenameInput: HTMLInputElement | null = null;
function setGroupRenameInput(el: unknown) {
  groupRenameInput = (el as HTMLInputElement | null) ?? null;
}

/** 批量开关操作中标记（防重复触发） */
const pendingBatchKeys = reactive(new Set<string>());
/** 本端发起删除中的规则 id，用于区分外部删除事件 */
const deletingRuleIds = reactive(new Set<string>());
/** 多目标高亮（冲突 "在全部规则中查看"） */
const highlightedRuleKeys = reactive(new Set<string>());

/** 代码段滚动容器引用（用于判断规则是否可见） */
const navBodyEl = ref<HTMLElement | null>(null);

/** 拖拽状态（指针事件实现，不依赖 HTML5 DnD，避免 Tauri/WKWebView 原生拖放拦截） */
interface PendingDrag {
  key: string;
  pointerId: number;
  startX: number;
  startY: number;
  started: boolean;
  sourceEl: HTMLElement | null;
}
let pendingDrag: PendingDrag | null = null;
let activeDragKey: string | null = null;
const dropTarget = ref<{ kind: "group"; id: string } | { kind: "ungrouped" } | null>(null);
let suppressClickUntil = 0;

/** 冲突报告与请求代次 */
const conflictReport = ref<ConflictReport | null>(null);
const conflictDialogVisible = ref(false);
let conflictRequestSeq = 0;
let conflictDebounce: number | null = null;
const showInfoConflicts = ref(false);

/** 服务加载代次，丢弃过期异步结果 */
let loadGeneration = 0;

/** 内容区滚动容器引用，用于判断规则是否在当前可见范围内 */
const contentEl = ref<HTMLElement | null>(null);

/** 当前 hover 到的规则条目 key，用于只在被截断时按条目显示 tooltip */
const hoveredKey = ref("");

/** 监听每个裁切窗口的尺寸变化：窗口尺寸确定后必然触发一次回调，
 *  不依赖 nextTick 时布局是否已稳定（首次挂载 / 字体加载 / 侧边栏动画都可能让 nextTick 时的宽度还不是最终值） */
const windowResizeObserver = new ResizeObserver((entries) => {
  for (const entry of entries) {
    const clip = (entry.target as HTMLElement).closest<HTMLElement>(".url-clip");
    if (clip) applyTruncation(clip);
  }
});

/** 监听 body 尺寸变化（窗口缩放），兜底全量重测 */
let bodyResizeObserver: ResizeObserver | null = null;

/** 截断态 class：加在具体的 .url-clip 元素上（不是按规则 key 存，侧边栏和收起卡宽度不同，同一 URL 可能一个截断一个不截断） */
const TRUNCATED_CLASS = "is-truncated";

/** 判断 .url-clip 内的 URL 文本是否超出裁切窗口宽度。
 *  文本在 .url-clip__window 里被裁切，窗口宽即容器内容区（已扣除截断态的省略号留白），
 *  所以直接与窗口 clientWidth 比较，不需要再手动扣 padding。
 *  窗口尚未布局（宽度 0）时视为未截断，避免挂载瞬间误判。 */
function isUrlTruncated(el: HTMLElement): boolean {
  const txt = el.querySelector<HTMLElement>(".url-clip__text");
  const win = el.querySelector<HTMLElement>(".url-clip__window");
  if (!txt || !win) return false;
  const winW = win.clientWidth;
  if (winW === 0) return false;
  return txt.getBoundingClientRect().width > winW;
}

/** 对单个 .url-clip 设置截断态。只在状态变化时写 class，
 *  避免 ResizeObserver 回调里改 padding → 改窗口宽 → 再触发回调的同帧循环。
 *  收敛性：无 class 时窗口宽 W，文本 T > W 则加 class；加后窗口缩为 W-22，仍有 T > W > W-22，保持。
 *  有 class 时窗口 W-22，若 T ≤ W-22 则撤 class；撤后窗口 W，T ≤ W-22 < W，不再加。两个方向都稳定。 */
function applyTruncation(clip: HTMLElement) {
  const next = isUrlTruncated(clip);
  if (clip.classList.contains(TRUNCATED_CLASS) !== next) {
    clip.classList.toggle(TRUNCATED_CLASS, next);
  }
}

/** 当前已被 windowResizeObserver 观察的裁切窗口。
 *  ResizeObserver 不会因元素从 DOM 移除而自动解绑，需要显式 unobserve，否则增删规则会累积引用 */
const observedWindows = new Set<HTMLElement>();

/** 重新测量所有 URL 展示，按元素各自设置截断态；并把新出现的裁切窗口纳入尺寸监听 */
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
  // 规则被删除后其窗口已经不在 DOM 里，解除观察以释放引用
  const stale: HTMLElement[] = [];
  for (const win of observedWindows) {
    if (!current.has(win)) stale.push(win);
  }
  for (const win of stale) {
    windowResizeObserver.unobserve(win);
    observedWindows.delete(win);
  }
}

/** 悬浮规则条目：有名称时名称遮住了 URL，总是显示 tooltip（名称 + URL）；无名称时只在 URL 被截断后显示 */
function onNavItemEnter(rule: RuleVM, e: MouseEvent) {
  // 拖拽期间不响应 hover/tooltip，避免拖拽过程中触发响应式更新
  if (activeDragKey) return;
  // 就地重命名时输入框占住了文字位置，不再弹 tooltip
  if (renamingKey.value === rule._key) return;
  const clip = (e.currentTarget as HTMLElement).querySelector<HTMLElement>(".url-clip");
  if (clip && (rule.name || isUrlTruncated(clip))) {
    hoveredKey.value = rule._key;
  }
}

function onNavItemLeave() {
  if (activeDragKey) return;
  hoveredKey.value = "";
}

/** 渲染完成后重新测量截断状态。
 *  监听规则列表、侧边栏显隐与就地重命名状态（输入框会替换掉 URL 展示，改完要重新挂载并测量）。 */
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

function isCollapsed(rule: RuleVM): boolean {
  return collapsed.value[rule._key] === true;
}

/** 规则列表项的展示文案：有名称用名称，否则回退到 URL（未填 URL 时用占位文案） */
function ruleLabel(rule: RuleVM): string {
  return rule.name || rule.urlPattern || "(未设置 URL)";
}

// ==================== 分组 / 选中 / 筛选模型 ====================

function sortGroups() {
  groups.value = [...groups.value].sort(
    (a, b) => b.createdAt - a.createdAt || b.id.localeCompare(a.id),
  );
}

/** 按 id upsert 分组（响应与事件乱序也可幂等），保持创建时间倒序 */
function upsertGroup(group: RuleGroupSummary) {
  if (group.serviceId && group.serviceId !== form.id) return;
  const idx = groups.value.findIndex((g) => g.id === group.id);
  if (idx >= 0) groups.value.splice(idx, 1, { ...groups.value[idx], ...group });
  else groups.value.push(group);
  sortGroups();
}

/** 分组归属归一：未知/已删除分组一律视为未分组 */
function resolveGroupKey(groupId: string | null | undefined): string | null {
  if (!groupId) return null;
  return groups.value.some((g) => g.id === groupId) ? groupId : null;
}

function groupLabel(group: RuleGroupSummary): string {
  return group.name || "未命名分组";
}

function sectionKey(groupId: string | null): string {
  return groupId ?? UNGROUPED_KEY;
}

function rulesInGroup(groupId: string): RuleVM[] {
  return rules.value.filter((r) => resolveGroupKey(r.groupId) === groupId);
}

const ungroupedRules = computed(() => rules.value.filter((r) => resolveGroupKey(r.groupId) === null));

/** 已保存规则统计（草稿不计入计数/批量开关/删除确认） */
function groupSavedStats(groupId: string | null): { total: number; enabled: number } {
  const saved = rules.value.filter((r) => r.id && resolveGroupKey(r.groupId) === groupId);
  return { total: saved.length, enabled: saved.filter((r) => r.enabled).length };
}

/** 当前选中范围：真实分组 id / 未分组哨兵；无有效选中为 null */
const currentScope = computed<string | null>(() => {
  if (selectedGroupId.value && groups.value.some((g) => g.id === selectedGroupId.value)) {
    return selectedGroupId.value;
  }
  if (selectedRuleKey.value) {
    const rule = rules.value.find((r) => r._key === selectedRuleKey.value);
    if (rule) return resolveGroupKey(rule.groupId) ?? UNGROUPED_KEY;
  }
  return null;
});

interface RuleSection {
  key: string;
  group: RuleGroupSummary | null;
  rules: RuleVM[];
}

/** 规则页可见区块：展示全部时全部分组 +（有未分组规则时）未分组；仅展示当前时只显示当前范围 */
const visibleSections = computed<RuleSection[]>(() => {
  if (filterMode.value === "current") {
    const scope = currentScope.value;
    if (!scope) return [];
    if (scope === UNGROUPED_KEY) {
      return [{ key: UNGROUPED_KEY, group: null, rules: ungroupedRules.value }];
    }
    const group = groups.value.find((g) => g.id === scope);
    return group ? [{ key: group.id, group, rules: rulesInGroup(group.id) }] : [];
  }
  const sections: RuleSection[] = groups.value.map((g) => ({
    key: g.id,
    group: g,
    rules: rulesInGroup(g.id),
  }));
  if (ungroupedRules.value.length > 0) {
    sections.push({ key: UNGROUPED_KEY, group: null, rules: ungroupedRules.value });
  }
  return sections;
});

const visibleRuleList = computed<RuleVM[]>(() =>
  visibleSections.value.flatMap((s) => s.rules),
);

function ruleIndex(rule: RuleVM): number {
  return rules.value.indexOf(rule);
}

/** 排序规则：创建时间倒序，id 倒序（与后端一致） */
function sortRules() {
  rules.value = [...rules.value].sort(
    (a, b) =>
      (b.createdAt || 0) - (a.createdAt || 0) ||
      (b.id || b._key).localeCompare(a.id || a._key),
  );
}

/** 统一清理失效选中；仅在确认选中项失效且筛选为 current 时回退展示全部 */
function reconcileSelection() {
  if (selectedGroupId.value && !groups.value.some((g) => g.id === selectedGroupId.value)) {
    selectedGroupId.value = null;
  }
  if (selectedRuleKey.value && !rules.value.some((r) => r._key === selectedRuleKey.value)) {
    selectedRuleKey.value = null;
  }
  if (filterMode.value === "current" && currentScope.value === null) {
    filterMode.value = "all";
  }
}

function setFilter(mode: "all" | "current") {
  if (mode === "current" && !currentScope.value) return;
  filterMode.value = mode;
}

// ==================== 冲突状态 ====================

const primaryConflicts = computed<RuleConflict[]>(() =>
  (conflictReport.value?.conflicts ?? []).filter((c) => c.severity !== "info"),
);
const infoConflicts = computed<RuleConflict[]>(() =>
  (conflictReport.value?.conflicts ?? []).filter((c) => c.severity === "info"),
);
const primaryConflictCount = computed(() => primaryConflicts.value.length);
const infoConflictCount = computed(() => infoConflicts.value.length);

/** 每条规则涉及的（非 info）冲突条数 */
const conflictCountsByRuleId = computed<Record<string, number>>(() => {
  const counts: Record<string, number> = {};
  for (const c of primaryConflicts.value) {
    for (const r of c.rules) {
      counts[r.ruleId] = (counts[r.ruleId] ?? 0) + 1;
    }
  }
  return counts;
});

/** 每个分组涉及的（非 info）冲突条数（同一条冲突内多条规则同组只计一次） */
const groupConflictCounts = computed<Record<string, number>>(() => {
  const counts: Record<string, number> = {};
  for (const c of primaryConflicts.value) {
    const keys = new Set<string>();
    for (const r of c.rules) {
      keys.add(resolveGroupKey(r.groupId) ?? UNGROUPED_KEY);
    }
    for (const key of keys) counts[key] = (counts[key] ?? 0) + 1;
  }
  return counts;
});

function ruleConflictCount(rule: RuleVM): number {
  return rule.id ? conflictCountsByRuleId.value[rule.id] ?? 0 : 0;
}

function groupConflictCount(groupId: string | null): number {
  return groupConflictCounts.value[sectionKey(groupId)] ?? 0;
}

/** 防抖刷新冲突分析；以请求代次与服务 id 丢弃过期响应 */
function scheduleAnalyzeConflicts() {
  const seq = ++conflictRequestSeq;
  if (conflictDebounce !== null) window.clearTimeout(conflictDebounce);
  conflictDebounce = window.setTimeout(async () => {
    if (!form.id) return;
    try {
      const report = await analyzeRuleConflicts(form.id);
      if (seq !== conflictRequestSeq || report.serviceId !== form.id) return;
      conflictReport.value = report;
      if (conflictDialogVisible.value) {
        // 刷新后弹窗列表自动更新；定位时若目标已不存在会提示并再次刷新
        if (report.conflicts.length === 0) conflictDialogVisible.value = false;
      }
    } catch {
      // API 层已 toast；冲突刷新失败不影响主流程
    }
  }, 200);
}

function resetConflictState() {
  conflictRequestSeq++;
  if (conflictDebounce !== null) {
    window.clearTimeout(conflictDebounce);
    conflictDebounce = null;
  }
  conflictReport.value = null;
  conflictDialogVisible.value = false;
  showInfoConflicts.value = false;
}

function openConflictDialog() {
  conflictDialogVisible.value = true;
}

const conflictTypeLabel: Record<string, string> = {
  exactDuplicate: "精确规则重复",
  regexDuplicate: "正则规则重复",
  exactShadowsRegex: "精确遮挡正则",
};

function conflictTypeText(c: RuleConflict): string {
  return conflictTypeLabel[c.conflictType] ?? c.conflictType;
}

function conflictRuleMeta(r: ConflictRuleRef): string {
  const group = r.groupId ? r.groupName || "未命名分组" : "未分组";
  return `${r.method} ${r.isRegex ? "正则" : "精确"} · ${group}`;
}

/** 一键定位冲突规则：关闭弹窗 → 展开并定位 */
async function locateConflictRule(ruleId: string) {
  conflictDialogVisible.value = false;
  const ok = await selectAndLocateRule(ruleId);
  if (!ok) {
    ElMessage.warning("规则不存在或已删除");
    scheduleAnalyzeConflicts();
  }
}

/** 在全部规则中查看：切回展示全部，展开所有参与规则并高亮 */
async function showAllConflictRules(conflict: RuleConflict) {
  conflictDialogVisible.value = false;
  filterMode.value = "all";
  highlightedRuleKeys.clear();
  let firstKey: string | null = null;
  for (const ref of conflict.rules) {
    const local = rules.value.find((r) => r.id === ref.ruleId);
    if (!local) continue;
    if (!firstKey) firstKey = local._key;
    highlightedRuleKeys.add(local._key);
    const gk = sectionKey(resolveGroupKey(local.groupId));
    sidebarGroupCollapsed[gk] = false;
    mainGroupCollapsed[gk] = false;
    collapsed.value[local._key] = false;
  }
  await nextTick();
  if (firstKey) scrollToAndHighlight(firstKey);
  window.setTimeout(() => highlightedRuleKeys.clear(), 2200);
}

// ==================== 批量启用 / 分组删除合并 ====================

function applyBatchEnabled(serviceId: string, ruleIds: string[], enabled: boolean) {
  if (serviceId !== form.id) return;
  const ids = new Set(ruleIds);
  for (const rule of rules.value) {
    if (rule.id && ids.has(rule.id)) {
      rule.enabled = enabled;
      if (rule._snapshot) rule._snapshot.enabled = enabled;
    }
  }
}

/** 命令返回值与事件共用的幂等分组删除应用函数 */
function applyGroupDeleted(result: RuleGroupDeleteResult, schedule = true) {
  if (result.serviceId !== form.id) return;
  const deletedGroupId = result.groupId;
  groups.value = groups.value.filter((g) => g.id !== deletedGroupId);
  delete sidebarGroupCollapsed[deletedGroupId];
  delete mainGroupCollapsed[deletedGroupId];
  if (renamingGroupId.value === deletedGroupId) renamingGroupId.value = null;

  if (result.deleteRules) {
    const removedIds = new Set(result.ruleIds);
    rules.value = rules.value.filter((r) => {
      const keep = !(r.id && removedIds.has(r.id));
      if (!keep) delete collapsed.value[r._key];
      return keep;
    });
  }
  // 无条件清理剩余本地规则（含草稿）的旧分组归属
  for (const rule of rules.value) {
    if (rule.groupId === deletedGroupId) {
      rule.groupId = null;
      if (rule._snapshot) rule._snapshot.groupId = null;
    }
  }
  reconcileSelection();
  if (schedule) scheduleAnalyzeConflicts();
}

/** 事件与命令返回值共用：只合并不影响本地未保存编辑的元数据 */
function mergeRuleMetadata(local: RuleVM, server: MockRule) {
  local.groupId = server.groupId ?? null;
  local.createdAt = server.createdAt ?? local.createdAt;
  if (local._snapshot) {
    local._snapshot.groupId = server.groupId ?? null;
    local._snapshot.createdAt = server.createdAt ?? local._snapshot.createdAt;
  }
}

/** 程序定位入口：按 id 或 _key 查找，统一展开分组与卡片并滚动高亮 */
async function selectAndLocateRule(ruleIdOrKey: string): Promise<boolean> {
  const rule = rules.value.find((r) => r.id === ruleIdOrKey || r._key === ruleIdOrKey);
  if (!rule) return false;
  selectedRuleKey.value = rule._key;
  selectedGroupId.value = null;
  const gk = sectionKey(resolveGroupKey(rule.groupId));
  sidebarGroupCollapsed[gk] = false;
  mainGroupCollapsed[gk] = false;
  await nextTick();
  if (isCollapsed(rule)) await expandRule(rule);
  await nextTick();
  scrollToAndHighlight(rule._key);
  document.getElementById(`nav-${rule._key}`)?.scrollIntoView({ block: "nearest" });
  return true;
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

/** 展开规则，并在渲染完成后把 URL 输入框滚到尾部 */
async function expandRule(rule: RuleVM) {
  setRuleCollapsed(rule, false);
  await nextTick();
  scrollUrlInputToEnd(rule._key);
}

/** 各规则 URL 输入框的组件实例（key 为 RuleVM._key），展开后用于滚到尾部 */
const urlInputs = new Map<string, { input?: HTMLInputElement }>();

function setUrlInputRef(key: string, el: unknown) {
  if (el) {
    urlInputs.set(key, el as { input?: HTMLInputElement });
  } else {
    urlInputs.delete(key);
  }
}

/** 规则展开后把 URL 输入框滚到尾部（与列表的尾部优先展示一致） */
function scrollUrlInputToEnd(key: string) {
  const input = urlInputs.get(key)?.input;
  if (input) input.scrollLeft = input.scrollWidth;
}

/** 全部展开/收起：仅作用于当前可见范围（可见分组区块 + 可见规则卡片），不改侧边栏折叠 */
function expandAll() {
  for (const section of visibleSections.value) {
    mainGroupCollapsed[section.key] = false;
    for (const r of section.rules) collapsed.value[r._key] = false;
  }
}

function collapseAll() {
  for (const section of visibleSections.value) {
    mainGroupCollapsed[section.key] = true;
    for (const r of section.rules) collapsed.value[r._key] = true;
  }
}

/** 是否所有可见分组区块与可见规则卡片都已展开 */
const allExpanded = computed(() => {
  if (visibleRuleList.value.length === 0) return false;
  return (
    visibleSections.value.every((s) => !mainGroupCollapsed[s.key]) &&
    visibleRuleList.value.every((r) => !isCollapsed(r))
  );
});

/** 折叠/展开单一图标按钮：全展开时收起，否则全部展开 */
function toggleExpandAll() {
  if (allExpanded.value) {
    collapseAll();
  } else {
    expandAll();
  }
}

// ==================== 批量启用（三态） ====================

const serviceEnabledCount = computed(() => rules.value.filter((r) => r.enabled).length);
const serviceSwitchChecked = computed(
  () => rules.value.length > 0 && serviceEnabledCount.value === rules.value.length,
);
const serviceSwitchIndeterminate = computed(
  () => serviceEnabledCount.value > 0 && serviceEnabledCount.value < rules.value.length,
);

/** 标题全部启用/禁用：作用于服务全部已保存规则；本地草稿同步并保存 */
async function toggleAllEnabled(enabled: boolean) {
  const key = `service:${form.id}`;
  if (pendingBatchKeys.has(key)) return;
  pendingBatchKeys.add(key);
  try {
    const ids = await setAllRulesEnabled(form.id, enabled);
    applyBatchEnabled(form.id, ids, enabled);
    // 标题开关包含本地草稿：同步开关，已有 URL 的草稿走创建保存
    for (const draft of rules.value.filter((r) => !r.id)) {
      draft.enabled = enabled;
      if (draft.urlPattern) {
        const idx = ruleIndex(draft);
        if (idx >= 0) await saveRule(idx);
      }
    }
    scheduleAnalyzeConflicts();
  } catch {
    // API 层已 toast；开关保持原状态（后端事务保证不变更）
  } finally {
    pendingBatchKeys.delete(key);
  }
}

/** 分组三态开关状态（仅统计已保存规则） */
function groupSwitchChecked(groupId: string): boolean {
  const { total, enabled } = groupSavedStats(groupId);
  return total > 0 && enabled === total;
}

function groupSwitchIndeterminate(groupId: string): boolean {
  const { total, enabled } = groupSavedStats(groupId);
  return enabled > 0 && enabled < total;
}

function groupSwitchDisabled(groupId: string): boolean {
  return groupSavedStats(groupId).total === 0 || pendingBatchKeys.has(`group:${groupId}`);
}

async function toggleGroupEnabled(groupId: string, enabled: boolean) {
  const key = `group:${groupId}`;
  if (pendingBatchKeys.has(key)) return;
  pendingBatchKeys.add(key);
  try {
    const ids = await setGroupRulesEnabled(groupId, enabled);
    applyBatchEnabled(form.id, ids, enabled);
    scheduleAnalyzeConflicts();
  } catch {
    // API 层已 toast；保持原状态
  } finally {
    pendingBatchKeys.delete(key);
  }
}

// ==================== 侧边栏分组交互 ====================

function toggleSidebarGroup(groupId: string) {
  sidebarGroupCollapsed[groupId] = !sidebarGroupCollapsed[groupId];
}

function handleSidebarGroupClick(group: RuleGroupSummary) {
  selectedGroupId.value = group.id;
  selectedRuleKey.value = null;
  sidebarGroupCollapsed[group.id] = !sidebarGroupCollapsed[group.id];
}

async function addGroup() {
  if (!form.id) return;
  try {
    const group = await addRuleGroup(form.id);
    upsertGroup(group);
    selectedGroupId.value = group.id;
    selectedRuleKey.value = null;
    sidebarGroupCollapsed[group.id] = false;
    mainGroupCollapsed[group.id] = false;
    await startGroupRename(group, "sidebar");
  } catch {
    // API 层已 toast；不留下幽灵分组
  }
}

async function startGroupRename(group: RuleGroupSummary, surface: "sidebar" | "main" = "sidebar") {
  if (renamingGroupId.value && renamingGroupId.value !== group.id) {
    await commitGroupRename(renamingGroupId.value);
  }
  selectedGroupId.value = group.id;
  selectedRuleKey.value = null;
  renamingGroupId.value = group.id;
  groupRenameSurface.value = surface;
  groupRenameDraft.value = group.name ?? "";
  await nextTick();
  groupRenameInput?.focus();
  groupRenameInput?.select();
}

async function commitGroupRename(id: string) {
  if (renamingGroupId.value !== id) return;
  renamingGroupId.value = null;
  const group = groups.value.find((g) => g.id === id);
  if (!group) return;
  const next = groupRenameDraft.value.trim() || null;
  if (next === (group.name ?? null)) return;
  try {
    const summary = await renameRuleGroupApi(id, next);
    upsertGroup(summary);
    scheduleAnalyzeConflicts();
  } catch {
    // API 层已 toast；分组保持原名称
  }
}

function cancelGroupRename() {
  renamingGroupId.value = null;
}

function onGroupRenameKey(e: KeyboardEvent, id: string) {
  if (e.isComposing) return;
  if (e.key === "Enter") {
    e.preventDefault();
    void commitGroupRename(id);
  } else if (e.key === "Escape") {
    e.preventDefault();
    cancelGroupRename();
  }
}

/**
 * 判断规则卡片是否落在内容区当前可见范围内。
 * 规则展开且「在眼前」时才允许收起，否则点击侧边栏始终导航过去（滚动 + 展开）。
 * 用 getBoundingClientRect 比较，避免依赖 offsetParent 链。
 */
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

/**
 * 侧边栏点击：
 * - 记录点击前的展开/可见状态；选中项变化导致筛选范围切换或分组折叠被展开时先等 DOM 就绪
 * - 规则已展开且仍在可见范围内 → 收起（主动收起）
 * - 规则已展开但不在可见范围 → 仅滚动定位，保持展开状态
 * - 规则收起 → 展开并滚动定位高亮
 */
async function handleNavClick(rule: RuleVM) {
  if (Date.now() < suppressClickUntil) return;
  const wasExpanded = !isCollapsed(rule);
  const wasVisibleBefore = wasExpanded && isRuleInViewport(rule);
  selectedRuleKey.value = rule._key;
  selectedGroupId.value = null;
  const gk = sectionKey(resolveGroupKey(rule.groupId));
  if (mainGroupCollapsed[gk]) mainGroupCollapsed[gk] = false;
  await nextTick();
  if (wasExpanded && wasVisibleBefore) {
    setRuleCollapsed(rule, true);
    return;
  }
  if (isCollapsed(rule)) await expandRule(rule);
  await nextTick();
  scrollToAndHighlight(rule._key);
  document.getElementById(`nav-${rule._key}`)?.scrollIntoView({ block: "nearest" });
}

async function handleStart() {
  await updateService({...form})
  await startService(form.id);
  recordTargetHistory(form.id, form.targetUrl);
  isRunning.value = true;
}

async function handleStop() {
  await stopService(form.id);
  isRunning.value = false;
}

/** 目标地址输入框（el-autocomplete 实例），用于把原生 input 滚到尾部 */
const targetUrlInputRef = ref<{ inputRef?: { input?: HTMLInputElement } } | null>(null);

/** 目标地址通常尾部（域名后的路径）更有辨识度，默认与聚焦时都展示尾部 */
function scrollTargetUrlToEnd() {
  const input = targetUrlInputRef.value?.inputRef?.input;
  if (input) input.scrollLeft = input.scrollWidth;
}

/** 目标地址历史记录（localStorage 持久化，按服务区分，每服务最多 10 条） */
function targetHistoryKey(serviceId: string) {
  return `mockproxyrs:target-history:${serviceId}`;
}

function loadTargetHistory(serviceId: string): string[] {
  try {
    return JSON.parse(localStorage.getItem(targetHistoryKey(serviceId)) || "[]");
  } catch {
    return [];
  }
}

function recordTargetHistory(serviceId: string, url: string) {
  if (!url || !url.trim()) return;
  const list = loadTargetHistory(serviceId).filter((u) => u !== url.trim());
  list.unshift(url.trim());
  localStorage.setItem(targetHistoryKey(serviceId), JSON.stringify(list.slice(0, 10)));
}

/** el-autocomplete 下拉建议回调缓存，用于删除后即时刷新 */
let lastSuggestCb: ((results: { value: string }[]) => void) | null = null;

function removeTargetHistory(serviceId: string, url: string) {
  const list = loadTargetHistory(serviceId).filter((u) => u !== url);
  localStorage.setItem(targetHistoryKey(serviceId), JSON.stringify(list));
  // 立即刷新当前下拉框
  if (lastSuggestCb) {
    lastSuggestCb(list.map((u) => ({ value: u })));
  }
}

/** el-autocomplete 建议查询：聚焦时返回该服务最近 10 条历史 */
function queryTargetHistory(
  _queryString: string,
  cb: (results: { value: string }[]) => void
) {
  const list = loadTargetHistory(form.id);
  lastSuggestCb = cb;
  cb(list.map((u) => ({ value: u })));
}

function addNewRule() {
  const key = `new-${Date.now()}-${Math.random().toString(36).slice(2)}`;
  // D5：仅「仅展示当前分组」且选中真实分组时直接落入该分组，其它情况新增到未分组
  const draftGroupId =
    filterMode.value === "current" &&
    selectedGroupId.value &&
    groups.value.some((g) => g.id === selectedGroupId.value)
      ? selectedGroupId.value
      : null;
  rules.value.unshift({
    id: "",
    serviceId: form.id,
    groupId: draftGroupId,
    createdAt: Date.now(),
    name: null,
    urlPattern: "",
    isRegex: false,
    method: "ALL",
    enabled: false,
    forwardAndRecord: false,
    mockResponse: "",
    delayMs: null,
    useScript: false,
    responseVariants: [],
    selectedVariantId: null,
    _key: key,
    _snapshot: null,
  });
  // 新增规则自动展开，并确保所在分组区块可见
  collapsed.value[key] = false;
  mainGroupCollapsed[sectionKey(draftGroupId)] = false;
  if (draftGroupId) sidebarGroupCollapsed[draftGroupId] = false;
}

/**
 * 保存规则自身字段：只发相对快照有变化的字段；没变化则不发请求。
 * 变体内容不在这里——有激活变体时编辑器内容走 saveActiveResponse。
 */
async function saveRule(index: number) {
  const rule = rules.value[index];
  if (!rule || !rule.urlPattern) return;

  if (!rule.id) {
    // 第二道防线：草稿归属先按当前分组表解析，避免提交已删除分组的旧 id
    const groupId = resolveGroupKey(rule.groupId);
    rule.groupId = groupId;
    const id = await addRule({
      serviceId: form.id,
      groupId,
      name: rule.name,
      urlPattern: rule.urlPattern,
      isRegex: rule.isRegex,
      method: rule.method,
      enabled: rule.enabled,
      forwardAndRecord: rule.forwardAndRecord,
      mockResponse: rule.mockResponse,
      delayMs: rule.delayMs ?? null,
      useScript: rule.useScript,
    });
    rule.id = id;
    // _key 保持会话内稳定，不随保存迁移（折叠态与 DOM id 依赖它）
    rule._snapshot = snapshotOf(rule);
    scheduleAnalyzeConflicts();
    return;
  }

  // 局部更新：只携带变化的字段，其它页面改的字段不会被这里覆盖
  const snap = rule._snapshot ?? snapshotOf(rule);
  const params: Parameters<typeof updateRule>[0] = { id: rule.id };
  for (const k of RULE_FIELDS) {
    if (k === "selectedVariantId") continue; // 激活项由变体接口维护
    const cur = rule[k];
    const old = snap[k];
    if (cur !== old) {
      // 延迟为 null/undefined 视为相同
      if (k === "delayMs" && (cur ?? null) === (old ?? null)) continue;
      // 名称的 null（未命名）在后端是「不改」，清除名称要发空字符串
      if (k === "name") {
        params.name = rule.name ?? "";
        continue;
      }
      (params as unknown as Record<string, unknown>)[k] = cur;
    }
  }
  if (Object.keys(params).length === 1) return; // 只有 id，没变化

  await updateRule(params);
  rule._snapshot = snapshotOf(rule);
  scheduleAnalyzeConflicts();
}

/** 规则名称输入框失焦 / 清空：trim 后空值归一为 null（未命名），再走脏检查保存 */
function commitName(rule: RuleVM) {
  rule.name = rule.name?.trim() || null;
  saveRule(rules.value.indexOf(rule));
}

/**
 * 保存编辑器里的响应内容：有激活变体时写变体（类型保持），否则写规则本身（走 saveRule 的脏检查）。
 * 后端返回最新完整规则，直接回填，保证本地状态与仓库一致。
 */
async function saveActiveResponse(rule: RuleVM) {
  if (!rule.id) {
    await saveRule(rules.value.indexOf(rule));
    return;
  }
  const variant = getActiveVariant(rule);
  if (variant) {
    const snapVariant = rule._snapshot?.responseVariants.find((v) => v.id === variant.id);
    if (snapVariant && snapVariant.content === variant.content) return; // 没变化
    applyServerRule(rule, await updateVariantApi(rule.id, variant.id, variant.kind, variant.content));
  } else {
    await saveRule(rules.value.indexOf(rule));
  }
}

// ==================== 响应集管理 ====================

/** 获取规则当前激活的响应变体，无变体或未选中时返回 null */
function getActiveVariant(rule: RuleVM): ResponseVariant | null {
  if (!rule.selectedVariantId || rule.responseVariants.length === 0) return null;
  return rule.responseVariants.find(v => v.id === rule.selectedVariantId) || null;
}

/** 当前生效响应的类型：激活变体的类型，否则规则默认响应的类型 */
function getActiveKind(rule: RuleVM): ResponseKind {
  return getActiveVariant(rule)?.kind ?? (rule.useScript ? "script" : "static");
}

/** 编辑器标题：响应名 + 类型 */
function responseLabel(rule: RuleVM): string {
  const name = getActiveVariant(rule)?.name ?? "默认";
  const kind = getActiveKind(rule) === "script" ? "JS 脚本" : "JSON";
  return rule.responseVariants.length > 0 ? `Mock 响应 (${kind}) — ${name}` : `Mock 响应 (${kind})`;
}

/** 编辑器占位符：随当前生效响应的类型切换 */
function responsePlaceholder(rule: RuleVM): string {
  return getActiveKind(rule) === "script"
    ? "return { code: 0, data: request.query };"
    : '{"code": 200, "data": {}}';
}

/** 获取规则当前显示的响应内容（变体优先，回退到默认响应） */
function getActiveResponse(rule: RuleVM): string {
  const variant = getActiveVariant(rule);
  return variant ? variant.content : rule.mockResponse;
}

/** 设置规则当前显示的响应内容 */
function setActiveResponse(rule: RuleVM, val: string) {
  const variant = getActiveVariant(rule);
  if (variant) {
    variant.content = val;
  } else {
    rule.mockResponse = val;
  }
}

/**
 * 切换当前生效响应的类型（JSON / JS 脚本）。
 * 每条响应只有一个内容槽：切类型量清空内容；内容非空时先确认。
 * - 默认响应：改 useScript + 清空 mockResponse，走 saveRule 的局部更新
 * - 变体：调 updateVariant 整体替换类型与内容，用后端返回回填
 */
async function switchActiveKind(rule: RuleVM, kind: ResponseKind) {
  if (getActiveKind(rule) === kind) return;
  const hasContent = getActiveResponse(rule).trim() !== "";
  if (hasContent) {
    try {
      await ElMessageBox.confirm(
        `切换为${kind === "script" ? "JS 脚本" : "JSON"}将清空当前响应内容，是否继续？`,
        "切换响应类型",
        { confirmButtonText: "确定", cancelButtonText: "取消", type: "warning" },
      );
    } catch {
      return; // 用户取消
    }
  }
  const variant = getActiveVariant(rule);
  if (variant) {
    applyServerRule(rule, await updateVariantApi(rule.id, variant.id, kind, ""));
  } else {
    rule.useScript = kind === "script";
    rule.mockResponse = "";
    await saveRule(rules.value.indexOf(rule));
  }
}

/**
 * 用后端返回的最新规则回填本地条目（保留 _key / 折叠态）。
 * 变体操作与规则变更事件都走这里，保证本地状态与仓库一致。
 */
function applyServerRule(local: RuleVM, server: MockRule) {
  Object.assign(local, server, {
    responseVariants: server.responseVariants ?? [],
    selectedVariantId: server.selectedVariantId ?? null,
    _snapshot: snapshotOf(server),
  });
}

/** 选中某个响应变体；再点一次已激活的 tab 则取消激活，回退到规则本身的 mockResponse */
async function selectVariant(rule: RuleVM, variantId: string) {
  if (!rule.id) return;
  const next = rule.selectedVariantId === variantId ? null : variantId;
  applyServerRule(rule, await selectVariantApi(rule.id, next));
}

/** 右键菜单项：打开菜单时就把要执行的动作捕获在 run 里，点击时直接调用 */
interface MenuItem {
  label: string;
  /** 危险操作（删除）显示为红色 */
  danger?: boolean;
  disabled?: boolean;
  checked?: boolean;
  children?: MenuItem[];
  run?: () => void;
}

/** 右键菜单状态：位置与菜单项（Teleport 到 body）；items 为空即关闭 */
const contextMenu = reactive<{
  x: number;
  y: number;
  items: MenuItem[];
  submenuIndex: number;
  trigger: HTMLElement | null;
}>({
  x: 0,
  y: 0,
  items: [],
  submenuIndex: -1,
  trigger: null,
});
let contextMenuEl: HTMLElement | null = null;
function setContextMenuEl(el: unknown) {
  contextMenuEl = (el as HTMLElement | null) ?? null;
}

function openContextMenuAt(x: number, y: number, items: MenuItem[], trigger: HTMLElement | null) {
  contextMenu.x = Math.min(Math.max(4, x), Math.max(4, window.innerWidth - 200));
  contextMenu.y = Math.min(Math.max(4, y), Math.max(4, window.innerHeight - 280));
  contextMenu.items = items;
  contextMenu.submenuIndex = -1;
  contextMenu.trigger = trigger;
  nextTick(() => {
    contextMenuEl?.querySelector<HTMLButtonElement>("button.context-menu__item:not([disabled])")?.focus();
  });
}

/** 在鼠标位置打开菜单；全局点击 / 滚动时关闭 */
function openContextMenu(e: MouseEvent, items: MenuItem[]) {
  const trigger = e.currentTarget instanceof HTMLElement ? e.currentTarget : null;
  openContextMenuAt(e.clientX, e.clientY, items, trigger);
}

function openContextMenuFromKeyboard(
  e: Event,
  items: MenuItem[],
  trigger: HTMLElement | null,
) {
  const el = trigger ?? (e.currentTarget instanceof HTMLElement ? e.currentTarget : null);
  if (!el) return;
  const rect = el.getBoundingClientRect();
  openContextMenuAt(rect.left, rect.bottom, items, el);
}

function closeContextMenu(restoreFocus = false) {
  const trigger = contextMenu.trigger;
  contextMenu.items = [];
  contextMenu.submenuIndex = -1;
  contextMenu.trigger = null;
  if (restoreFocus) trigger?.focus();
}

function focusSubmenu(index: number) {
  nextTick(() => {
    contextMenuEl
      ?.querySelector<HTMLButtonElement>(`[data-submenu="${index}"] button.context-menu__item:not([disabled])`)
      ?.focus();
  });
}

function runMenuItem(item: MenuItem) {
  if (item.disabled || item.children) return;
  closeContextMenu(false);
  item.run?.();
}

function onMenuItemClick(item: MenuItem, index: number) {
  if (item.disabled) return;
  if (item.children) {
    contextMenu.submenuIndex = contextMenu.submenuIndex === index ? -1 : index;
    if (contextMenu.submenuIndex === index) focusSubmenu(index);
    return;
  }
  runMenuItem(item);
}

async function onContextMenuKeydown(e: KeyboardEvent) {
  if (!contextMenu.items.length) return;
  const buttons = Array.from(
    contextMenuEl?.querySelectorAll<HTMLButtonElement>("button.context-menu__item:not([disabled])") ?? [],
  );
  const current = document.activeElement as HTMLButtonElement | null;
  const idx = current ? buttons.indexOf(current) : -1;
  if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    closeContextMenu(true);
  } else if (e.key === "ArrowDown") {
    e.preventDefault();
    if (buttons.length) buttons[(idx + 1 + buttons.length) % buttons.length].focus();
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    if (buttons.length) buttons[(idx - 1 + buttons.length) % buttons.length].focus();
  } else if (e.key === "ArrowRight") {
    const mainIndex = current?.dataset.menuIndex;
    if (mainIndex !== undefined) {
      const item = contextMenu.items[Number(mainIndex)];
      if (item?.children?.length) {
        e.preventDefault();
        contextMenu.submenuIndex = Number(mainIndex);
        focusSubmenu(Number(mainIndex));
      }
    }
  } else if (e.key === "ArrowLeft") {
    const parentIndex = current?.dataset.submenuParent;
    if (parentIndex !== undefined) {
      e.preventDefault();
      contextMenu.submenuIndex = -1;
      await nextTick();
      contextMenuEl?.querySelector<HTMLButtonElement>(`[data-menu-index="${parentIndex}"]`)?.focus();
    }
  }
}

/** 行的键盘菜单键：Shift+F10 / ContextMenu 打开同一菜单，锚点为元素左下角 */
function onRowMenuKeydown(e: KeyboardEvent, open: () => void) {
  if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
    e.preventDefault();
    open();
  }
}

/** 右键点击响应变体 tab：重命名 / 删除 */
function openVariantMenu(rule: RuleVM, variantId: string, e: MouseEvent) {
  openContextMenu(e, [
    { label: "重命名", run: () => renameVariant(rule, variantId) },
    { label: "删除", danger: true, run: () => deleteVariant(rule, variantId) },
  ]);
}

function navRuleMenuItems(rule: RuleVM): MenuItem[] {
  const items: MenuItem[] = [{ label: "重命名", run: () => startNavRename(rule) }];
  if (rule.id) {
    const current = resolveGroupKey(rule.groupId);
    items.push({
      label: "移动到分组",
      children: [
        { label: "未分组", checked: current === null, run: () => moveRuleToGroup(rule, null, false) },
        ...groups.value.map((g) => ({
          label: groupLabel(g),
          checked: current === g.id,
          run: () => moveRuleToGroup(rule, g.id, false),
        })),
      ],
    });
  }
  return items;
}

/** 右键点击侧边栏规则项：重命名 + 移动到分组 */
function openNavRuleMenu(rule: RuleVM, e: MouseEvent) {
  openContextMenu(e, navRuleMenuItems(rule));
}

function openCardRuleMenu(rule: RuleVM, e: MouseEvent) {
  openContextMenu(e, [{ label: "重命名", run: () => startCardRename(rule) }]);
}

function groupMenuItems(group: RuleGroupSummary): MenuItem[] {
  const saved = groupSavedStats(group.id).total;
  const items: MenuItem[] = [
    { label: "重命名", run: () => startGroupRename(group, "sidebar") },
  ];
  if (saved > 0) {
    items.push({
      label: "删除分组（保留规则）",
      run: () => deleteGroup(group, false),
    });
    items.push({
      label: "删除分组并删除规则",
      danger: true,
      run: () => deleteGroup(group, true),
    });
  } else {
    items.push({ label: "删除分组", run: () => deleteGroup(group, false) });
  }
  return items;
}

function openNavGroupMenu(group: RuleGroupSummary, e: MouseEvent) {
  openContextMenu(e, groupMenuItems(group));
}

function openNavRuleMenuFromEvent(e: Event, rule: RuleVM) {
  const trigger = e.currentTarget instanceof HTMLElement ? e.currentTarget : null;
  openContextMenuFromKeyboard(e, navRuleMenuItems(rule), trigger);
}

function openNavGroupMenuFromEvent(e: Event, group: RuleGroupSummary) {
  const trigger = e.currentTarget instanceof HTMLElement ? e.currentTarget : null;
  openContextMenuFromKeyboard(e, groupMenuItems(group), trigger);
}

async function deleteGroup(group: RuleGroupSummary, deleteRules: boolean) {
  const saved = groupSavedStats(group.id).total;
  const name = groupLabel(group);
  const message =
    saved > 0
      ? deleteRules
        ? `确定删除分组「${name}」并删除组内 ${saved} 条已保存规则吗？此操作不可撤销。`
        : `确定删除分组「${name}」吗？组内 ${saved} 条已保存规则将移至未分组，不会被删除。`
      : `确定删除分组「${name}」吗？`;
  try {
    await ElMessageBox.confirm(message, deleteRules ? "删除分组及规则" : "删除分组", {
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      type: deleteRules ? "warning" : "info",
    });
  } catch {
    return;
  }
  try {
    const result = await deleteRuleGroupApi(group.id, deleteRules);
    applyGroupDeleted(result);
  } catch {
    // API 层已 toast
  }
}

async function moveRuleToGroup(rule: RuleVM, targetGroupId: string | null, selectAfter: boolean) {
  if (!rule.id) return;
  const current = resolveGroupKey(rule.groupId);
  const target = targetGroupId && groups.value.some((g) => g.id === targetGroupId) ? targetGroupId : null;
  if (current === target) {
    if (selectAfter) {
      selectedRuleKey.value = rule._key;
      selectedGroupId.value = null;
    }
    return;
  }
  try {
    const updated = await setRuleGroupApi(rule.id, target);
    mergeRuleMetadata(rule, updated);
    if (selectAfter) {
      selectedRuleKey.value = rule._key;
      selectedGroupId.value = null;
    }
    if (target) sidebarGroupCollapsed[target] = false;
    reconcileSelection();
    scheduleAnalyzeConflicts();
  } catch {
    // API 层已 toast；保持原归属
  }
}

/** 侧边栏就地重命名：正在重命名的规则 key（空 = 无）与输入草稿 */
const renamingKey = ref("");
const renameDraft = ref("");

/** 就地重命名的输入框（同一时刻只渲染一个），用于聚焦与全选 */
let navRenameInput: HTMLInputElement | null = null;

function setNavRenameInput(el: unknown) {
  navRenameInput = (el as HTMLInputElement | null) ?? null;
}

/** 开始就地重命名：列表项换成无边框输入框，并全选当前名称（直接输入即覆盖） */
async function startNavRename(rule: RuleVM) {
  // 正改着另一条：先把上一条提交，避免切换时丢掉未提交的编辑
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

/** 提交就地重命名：值没变不发请求；留空表示清除名称（回退显示 URL） */
function commitNavRename(rule: RuleVM) {
  if (renamingKey.value !== rule._key) return; // Esc / 重复触发
  renamingKey.value = "";
  const next = renameDraft.value.trim() || null;
  if (next === (rule.name ?? null)) return;
  rule.name = next;
  saveRule(rules.value.indexOf(rule));
}

/** 取消就地重命名，保留原名称 */
function cancelNavRename() {
  renamingKey.value = "";
}

/** 就地重命名的键盘处理：Enter 提交、Esc 取消；输入法组合中的按键不处理 */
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

/** 配置页规则卡的接口名称输入框（key 为 RuleVM._key） */
const nameInputs = new Map<string, { input?: HTMLInputElement }>();

function setNameInputRef(key: string, el: unknown) {
  if (el) {
    nameInputs.set(key, el as { input?: HTMLInputElement });
  } else {
    nameInputs.delete(key);
  }
}

/** 配置页重命名：先展开规则，再聚焦接口名称输入框并全选（与列表内联的重命名语义一致） */
async function startCardRename(rule: RuleVM) {
  setRuleCollapsed(rule, false);
  await nextTick();
  document.getElementById(rule._key)?.scrollIntoView({ behavior: "smooth", block: "center" });
  const input = nameInputs.get(rule._key)?.input;
  // preventScroll：滚动交给上面的 scrollIntoView，避免聚焦时又跳一次
  input?.focus({ preventScroll: true });
  input?.select();
}

/** 新增响应变体 */
async function addVariant(rule: RuleVM) {
  if (!rule.id) return;
  // 以当前生效的内容为起点，便于在其基础上修改
  await applyServerRule(
    rule,
    await addVariantApi(rule.id, `响应 ${rule.responseVariants.length + 1}`, getActiveResponse(rule) || "{}"),
  );
}

/** 重命名响应变体 */
function renameVariant(rule: RuleVM, variantId: string) {
  if (!rule.id) return;
  const variant = rule.responseVariants.find((v) => v.id === variantId);
  if (!variant) return;
  ElMessageBox.prompt("请输入新名称", "重命名", {
    inputValue: variant.name,
    confirmButtonText: "确定",
    cancelButtonText: "取消",
  })
    .then(async ({ value }) => {
      if (value) {
        applyServerRule(rule, await renameVariantApi(rule.id, variantId, value));
      }
    })
    .catch(() => {});
}

/** 删除响应变体 */
async function deleteVariant(rule: RuleVM, variantId: string) {
  if (!rule.id) return;
  const variant = rule.responseVariants.find((v) => v.id === variantId);
  if (!variant) return;
  try {
    await ElMessageBox.confirm(`确定删除响应 "${variant.name}" 吗？此操作不可撤销。`, "删除确认", {
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      type: "warning",
    });
    applyServerRule(rule, await deleteVariantApi(rule.id, variantId));
  } catch {
    // 用户取消
  }
}

/** 高级 Mock 脚本使用说明 */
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
          <tr><td style="padding:6px 8px;border:1px solid #e0e0e0;"><code>console.log/error</code></td><td style="padding:6px 8px;border:1px solid #e0e0e0;">function</td><td style="padding:6px 8px;border:1px solid #e0e0e0;">输出日志到应用日志文件</td></tr>
        </tbody>
      </table>

      <p style="margin:0 0 6px;"><b>返回值规则</b></p>
      <ul style="margin:0 0 12px;padding-left:20px;">
        <li>返回 <b>字符串</b>：直接作为响应体，状态码 200</li>
        <li>返回 <b>普通对象</b>：自动 JSON 序列化为响应体，状态码 200</li>
        <li>返回含 <code>status</code> 字段的对象：按完整响应解析
          <ul style="margin:4px 0;padding-left:20px;">
            <li><code>status</code>：状态码（100–599）</li>
            <li><code>headers</code>：可选，响应头对象</li>
            <li><code>body</code>：可选，响应体字符串</li>
          </ul>
        </li>
        <li>未 <code>return</code> 或返回 <code>undefined</code>：报错</li>
      </ul>

      <p style="margin:0 0 6px;"><b>示例</b></p>
      <pre style="background:#1d1d1f;color:#f5f5f7;padding:12px;border-radius:8px;font-size:12px;white-space:pre-wrap;margin:0;">// 读取请求体并动态返回
const data = JSON.parse(request.body);
return {
  status: 201,
  headers: { "x-mock": "1" },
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

/** 格式化 JSON：非法 JSON 时抛错交由编辑器展示 */
function formatJsonString(source: string): Promise<string> {
  return Promise.resolve(JSON.stringify(JSON.parse(source), null, 4));
}

/** 格式化 JS 脚本：解析失败时回退原文本，保证不破坏内容 */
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

/** 校验 JS 脚本语法 */
function validateScriptString(source: string): Promise<void> {
  return validateScript(source);
}

async function handleDeleteRule(index: number) {
  const rule = rules.value[index];
  if (!rule) return;
  if (rule.id) {
    deletingRuleIds.add(rule.id);
    try {
      await deleteRule(rule.id);
    } catch {
      deletingRuleIds.delete(rule.id);
      return;
    }
  }
  // 删除的回显事件可能先于 deleteRule 返回到达并已移除本条，
  // 按对象身份移除，避免 index 失配误删相邻规则
  const idx = rules.value.indexOf(rule);
  if (idx >= 0) rules.value.splice(idx, 1);
  delete collapsed.value[rule._key];
  if (rule.id) deletingRuleIds.delete(rule.id);
  reconcileSelection();
  scheduleAnalyzeConflicts();
}

function clearRulesLocal() {
  rules.value = [];
  collapsed.value = {};
  selectedRuleKey.value = null;
  selectedGroupId.value = null;
  reconcileSelection();
  scheduleAnalyzeConflicts();
}

async function handleClearRules() {
  if (rules.value.length === 0) return;
  try {
    await ElMessageBox.confirm("确定要清空所有规则吗？分组会保留。此操作不可撤销。", "确认清空", {
      confirmButtonText: "确定",
      cancelButtonText: "取消",
      type: "warning",
    });
  } catch {
    return;
  }
  try {
    await deleteRulesByService(form.id);
    clearRulesLocal();
  } catch {
    // API 层已显示错误信息
  }
}

async function loadService(id: string) {
  const gen = ++loadGeneration;
  const previousFilter = filterMode.value;
  const hasRuleId = !!route.query.ruleId;
  resetConflictState();
  try {
    const service = await getService(id);
    if (gen !== loadGeneration || !service) return;
    const [ruleList, groupList] = await Promise.all([listRules(id), listRuleGroups(id)]);
    if (gen !== loadGeneration) return;

    Object.assign(form, {
      id: service.id,
      name: service.name,
      listenAddr: service.listenAddr,
      targetUrl: service.targetUrl,
    });
    isRunning.value = service.running;
    groups.value = groupList;
    sortGroups();
    rules.value = ruleList.map((r) => ({
      ...r,
      groupId: r.groupId ?? null,
      createdAt: r.createdAt ?? 0,
      name: r.name ?? null,
      useScript: r.useScript,
      responseVariants: r.responseVariants ?? [],
      selectedVariantId: r.selectedVariantId ?? null,
      _key: r.id,
      _snapshot: snapshotOf(r),
    }));

    // 重置会话态：首次加载规则全部收起，分组默认展开
    const next: Record<string, boolean> = {};
    for (const r of rules.value) next[r._key] = true;
    collapsed.value = next;
    for (const key of Object.keys(sidebarGroupCollapsed)) delete sidebarGroupCollapsed[key];
    for (const key of Object.keys(mainGroupCollapsed)) delete mainGroupCollapsed[key];
    selectedGroupId.value = null;
    selectedRuleKey.value = null;
    renamingKey.value = "";
    renamingGroupId.value = null;
    highlightedRuleKeys.clear();
    filterMode.value = hasRuleId && previousFilter === "current" ? "current" : "all";

    // 目标地址输入框按 key 重建，等渲染完成后滚到尾部
    await nextTick();
    scrollTargetUrlToEnd();

    const ruleId = route.query.ruleId as string | undefined;
    if (ruleId) {
      const ok = await selectAndLocateRule(ruleId);
      if (!ok) {
        ElMessage.warning("规则不存在或已删除");
        reconcileSelection();
      }
    } else {
      reconcileSelection();
    }
    scheduleAnalyzeConflicts();
  } catch {
    // API 层已 toast
  }
}

function scrollToAndHighlight(id: string): boolean {
  const el = document.getElementById(id);
  if (!el) return false;

  // 平滑滚动到元素
  el.scrollIntoView({
    behavior: "smooth",
    block: "center",
  });

  // 高亮效果
  el.classList.add("highlight-flash");
  setTimeout(() => {
    el.classList.remove("highlight-flash");
  }, 800);
  return true;
}

/**
 * 处理后端推送的规则变更：另一端（MCP / 其它页面）改了规则时局部刷新。
 * 本条有未保存改动的规则不覆盖内容，仅合并元数据；删除事件一律移除（必要时提示）。
 */
function onRuleChange(event: RuleChangeEvent) {
  if (event.type === "serviceRunning") {
    if (event.serviceId === form.id) isRunning.value = event.running;
    return;
  }
  if (event.type === "batchEnabled") {
    if (event.serviceId !== form.id) return;
    applyBatchEnabled(event.serviceId, event.ruleIds, event.enabled);
    scheduleAnalyzeConflicts();
    return;
  }
  if (event.type === "rulesCleared") {
    if (event.serviceId !== form.id) return;
    clearRulesLocal();
    return;
  }
  if (event.type === "ruleGroupCreated" || event.type === "ruleGroupUpdated") {
    if (event.group.serviceId !== form.id) return;
    upsertGroup(event.group);
    reconcileSelection();
    scheduleAnalyzeConflicts();
    return;
  }
  if (event.type === "ruleGroupDeleted") {
    applyGroupDeleted({
      groupId: event.groupId,
      serviceId: event.serviceId,
      deleteRules: event.deleteRules,
      ruleIds: event.ruleIds,
    });
    return;
  }
  if (event.type === "deleted") {
    if (event.serviceId !== form.id) return;
    const local = rules.value.find((r) => r.id === event.ruleId);
    if (!local) return;
    if (isDirty(local) && !deletingRuleIds.has(event.ruleId)) {
      ElMessage.warning("该规则已在其它入口删除，未保存的修改已丢失");
    }
    const idx = rules.value.indexOf(local);
    if (idx >= 0) rules.value.splice(idx, 1);
    delete collapsed.value[local._key];
    reconcileSelection();
    scheduleAnalyzeConflicts();
    return;
  }
  const server = event.rule;
  if (server.serviceId !== form.id) return;
  const local = rules.value.find((r) => r.id === server.id);
  if (!local) {
    // 本端刚 addRule 的新规则（id 还没从返回值写入、仍为空）会先收到自己的回显事件：
    // 按 URL 认领这条未保存规则，避免被当成“另一端新建”而插入重复条目。
    const pending = rules.value.find(
      (r) => !r.id && r.serviceId === form.id && r.urlPattern === server.urlPattern,
    );
    if (pending) {
      applyServerRule(pending, server);
      scheduleAnalyzeConflicts();
      return;
    }
    // 另一端新建的规则（或移动分组）：追加后按创建时间倒序重排
    rules.value.push({
      ...server,
      groupId: server.groupId ?? null,
      createdAt: server.createdAt ?? Date.now(),
      name: server.name ?? null,
      responseVariants: server.responseVariants ?? [],
      selectedVariantId: server.selectedVariantId ?? null,
      _key: server.id,
      _snapshot: snapshotOf(server),
    });
    sortRules();
    collapsed.value[server.id] = true;
    scheduleAnalyzeConflicts();
    return;
  }
  if (isDirty(local)) {
    mergeRuleMetadata(local, server);
  } else {
    applyServerRule(local, server);
  }
  scheduleAnalyzeConflicts();
}

// ==================== 拖拽（侧边栏规则 -> 分组/未分组） ====================

/** 事件 target 可能是元素也可能是文本节点（Safari/WKWebView 会以文本节点为 target） */
function eventTargetElement(target: EventTarget | null): Element | null {
  if (target instanceof Element) return target;
  if (target instanceof Node) return target.parentElement;
  return null;
}

function onRulePointerDown(rule: RuleVM, e: PointerEvent) {
  if (e.button !== 0 || !rule.id || e.pointerType === "touch") return;
  if (renamingKey.value === rule._key) return;
  const targetEl = eventTargetElement(e.target);
  if (targetEl?.closest("input,button,.rule-nav__conflict")) return;
  const sourceEl = e.currentTarget instanceof HTMLElement ? e.currentTarget : null;
  pendingDrag = {
    key: rule._key,
    pointerId: e.pointerId,
    startX: e.clientX,
    startY: e.clientY,
    started: false,
    sourceEl,
  };
}

function resolveDropTargetAtPoint(x: number, y: number): { kind: "group"; id: string } | { kind: "ungrouped" } | null {
  const body = navBodyEl.value;
  if (!body) return null;
  const el = document.elementFromPoint(x, y);
  if (!(el instanceof Element) || !body.contains(el)) return null;
  const groupEl = el.closest<HTMLElement>("[data-drop-group-id]");
  if (groupEl && body.contains(groupEl)) {
    const id = groupEl.dataset.dropGroupId;
    if (id && groups.value.some((g) => g.id === id)) return { kind: "group", id };
  }
  return { kind: "ungrouped" };
}

/** 仅在落点变化时更新响应式状态，避免 pointermove 高频触发无意义重渲染 */
function setDropTarget(next: { kind: "group"; id: string } | { kind: "ungrouped" } | null) {
  const cur = dropTarget.value;
  if (!cur && !next) return;
  if (
    cur &&
    next &&
    cur.kind === next.kind &&
    (cur.kind === "ungrouped" || (next.kind === "group" && cur.id === next.id))
  ) {
    return;
  }
  dropTarget.value = next;
}

function cleanupDrag() {
  pendingDrag = null;
  activeDragKey = null;
  for (const el of document.querySelectorAll<HTMLElement>(".rule-nav__item.is-dragging")) {
    el.classList.remove("is-dragging");
  }
  document.body.classList.remove("rule-dragging", "rule-drop-invalid");
  hoveredKey.value = "";
  setDropTarget(null);
}

function onWindowPointerMove(e: PointerEvent) {
  const pd = pendingDrag;
  if (!pd || e.pointerId !== pd.pointerId) return;
  if (!pd.started) {
    if (e.buttons === 0) {
      cleanupDrag();
      return;
    }
    if (Math.hypot(e.clientX - pd.startX, e.clientY - pd.startY) < 6) return;
    pd.started = true;
    activeDragKey = pd.key;
    // 拖拽真正开始后再捕获指针：移出窗口/窗口外松开也能收到 pointerup/pointercancel，
    // 且不影响普通点击的 click 事件派发
    try {
      pd.sourceEl?.setPointerCapture(pd.pointerId);
    } catch {
      // 某些环境不支持 pointer capture，不致命
    }
    pd.sourceEl?.classList.add("is-dragging");
    document.body.classList.add("rule-dragging");
    hoveredKey.value = "";
  }
  e.preventDefault();
  const target = resolveDropTargetAtPoint(e.clientX, e.clientY);
  setDropTarget(target);
  // 非法落点（列表外）显示禁止/取消拖拽的指针样式
  document.body.classList.toggle("rule-drop-invalid", !target);
}

async function onWindowPointerUp(e: PointerEvent) {
  const pd = pendingDrag;
  if (!pd || e.pointerId !== pd.pointerId) return;
  const started = pd.started;
  const key = pd.key;
  if (!started) {
    // 未超过拖拽阈值：视为普通点击，不阻止 click
    cleanupDrag();
    return;
  }
  e.preventDefault();
  const target = resolveDropTargetAtPoint(e.clientX, e.clientY);
  const rule = rules.value.find((r) => r._key === key);
  const targetId = target ? (target.kind === "group" ? target.id : null) : null;
  cleanupDrag();
  // 抑制拖拽结束后误触发的 click
  suppressClickUntil = Date.now() + 300;
  if (target && rule) await moveRuleToGroup(rule, targetId, true);
}

function onWindowPointerCancel(e: PointerEvent) {
  if (!pendingDrag || e.pointerId !== pendingDrag.pointerId) return;
  cleanupDrag();
}

const closeMenuFromDocument = (e: Event) => {
  const target = e.target;
  if (target instanceof Element && target.closest(".context-menu")) return;
  closeContextMenu(false);
};
const windowPointerMoveListener = (e: Event) => onWindowPointerMove(e as PointerEvent);
const windowPointerUpListener = (e: Event) => onWindowPointerUp(e as PointerEvent);
const windowPointerCancelListener = (e: Event) => onWindowPointerCancel(e as PointerEvent);
const windowBlurListener = () => cleanupDrag();

onMounted(async () => {
  // 全局点击/滚动时关闭右键菜单（响应变体、规则、分组共用同一个）
  document.addEventListener("click", closeMenuFromDocument);
  document.addEventListener("scroll", closeMenuFromDocument, true);
  window.addEventListener("pointermove", windowPointerMoveListener, { passive: false });
  window.addEventListener("pointerup", windowPointerUpListener);
  window.addEventListener("pointercancel", windowPointerCancelListener);
  window.addEventListener("blur", windowBlurListener);
  // 监听 body 尺寸变化（窗口缩放）兜底全量重测；每个裁切窗口另有自己的 ResizeObserver
  bodyResizeObserver = new ResizeObserver(() => remeasureTruncated());
  bodyResizeObserver.observe(document.body);
  setupTruncationWatcher();
  // 常驻订阅规则变更，不随网络监控录制开关
  await subscribeRuleChanges(onRuleChange);

  const id = route.query.id as string;
  if (id) await loadService(id);
});

onUnmounted(() => {
  document.removeEventListener("click", closeMenuFromDocument);
  document.removeEventListener("scroll", closeMenuFromDocument, true);
  window.removeEventListener("pointermove", windowPointerMoveListener);
  window.removeEventListener("pointerup", windowPointerUpListener);
  window.removeEventListener("pointercancel", windowPointerCancelListener);
  window.removeEventListener("blur", windowBlurListener);
  cleanupDrag();
  bodyResizeObserver?.disconnect();
  windowResizeObserver.disconnect();
  observedWindows.clear();
  if (conflictDebounce !== null) window.clearTimeout(conflictDebounce);
});

watch(
  () => [route.query.id as string | undefined, route.query.ruleId as string | undefined],
  async ([newId, newRuleId], prev) => {
    if (!newId) return;
    if (newId !== form.id) {
      await loadService(newId);
      return;
    }
    const oldRuleId = prev?.[1];
    if (newRuleId && newRuleId !== oldRuleId) {
      const ok = await selectAndLocateRule(newRuleId);
      if (!ok) ElMessage.warning("规则不存在或已删除");
    }
  },
);
</script>

<template>
  <main class="proxy-wrap">
    <aside v-if="layoutStore.navVisible" class="rule-nav">
      <div class="rule-nav__header">
        <span>规则列表</span>
        <button
          class="rule-nav__add-group"
          type="button"
          title="新建规则分组"
          aria-label="新建规则分组"
          @click.stop="addGroup"
        >
          +
        </button>
      </div>
      <div
        ref="navBodyEl"
        class="rule-nav__body"
        :class="{ 'is-drop-ungrouped': dropTarget?.kind === 'ungrouped' }"
      >
        <section
          v-for="group in groups"
          :key="group.id"
          class="nav-group"
          :class="{ 'is-drop-target': dropTarget?.kind === 'group' && dropTarget.id === group.id }"
          :data-drop-group-id="group.id"
        >
          <div
            class="nav-group__header"
            :class="{ 'is-selected': selectedGroupId === group.id }"
            role="button"
            tabindex="0"
            @click="handleSidebarGroupClick(group)"
            @contextmenu.prevent="openNavGroupMenu(group, $event)"
            @keydown="onRowMenuKeydown($event, () => openNavGroupMenuFromEvent($event, group))"
          >
            <span class="nav-group__chevron" @click.stop="toggleSidebarGroup(group.id)">
              {{ sidebarGroupCollapsed[group.id] ? "▸" : "▾" }}
            </span>
            <input
              v-if="renamingGroupId === group.id && groupRenameSurface === 'sidebar'"
              :ref="setGroupRenameInput"
              v-model="groupRenameDraft"
              class="rule-nav__rename nav-group__rename"
              type="text"
              placeholder="未命名分组"
              @click.stop
              @contextmenu.prevent.stop
              @keydown="onGroupRenameKey($event, group.id)"
              @blur="commitGroupRename(group.id)"
            />
            <span v-else class="nav-group__name" :title="groupLabel(group)">{{ groupLabel(group) }}</span>
            <span class="nav-group__count">{{ groupSavedStats(group.id).total }}</span>
          </div>
          <template v-if="!sidebarGroupCollapsed[group.id]">
            <el-tooltip
              v-for="rule in rulesInGroup(group.id)"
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
                :id="`nav-${rule._key}`"
                class="rule-nav__item"
                :class="{
                  'is-selected': selectedRuleKey === rule._key,
                  'is-expanded': !isCollapsed(rule),
                  'is-enabled': rule.enabled,
                  'is-renaming': renamingKey === rule._key,
                }"
                tabindex="0"
                @click="handleNavClick(rule)"
                @contextmenu.prevent="openNavRuleMenu(rule, $event)"
                @keydown="onRowMenuKeydown($event, () => openNavRuleMenuFromEvent($event, rule))"
                @pointerdown="onRulePointerDown(rule, $event)"
                @dragstart.prevent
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
                <span
                  v-if="ruleConflictCount(rule) > 0"
                  class="rule-nav__conflict"
                  role="img"
                  :aria-label="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
                  :title="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
                >
                  ⚠{{ ruleConflictCount(rule) }}
                </span>
              </div>
            </el-tooltip>
            <div v-if="rulesInGroup(group.id).length === 0" class="nav-group__empty">空分组</div>
          </template>
        </section>

        <el-tooltip
          v-for="rule in ungroupedRules"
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
            :id="`nav-${rule._key}`"
            class="rule-nav__item"
            :class="{
              'is-selected': selectedRuleKey === rule._key,
              'is-expanded': !isCollapsed(rule),
              'is-enabled': rule.enabled,
              'is-renaming': renamingKey === rule._key,
            }"
            tabindex="0"
            @click="handleNavClick(rule)"
            @contextmenu.prevent="openNavRuleMenu(rule, $event)"
            @keydown="onRowMenuKeydown($event, () => openNavRuleMenuFromEvent($event, rule))"
            @pointerdown="onRulePointerDown(rule, $event)"
            @dragstart.prevent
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
            <span
              v-if="ruleConflictCount(rule) > 0"
              class="rule-nav__conflict"
              role="img"
              :aria-label="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
              :title="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
            >
              ⚠{{ ruleConflictCount(rule) }}
            </span>
          </div>
        </el-tooltip>

        <div v-if="rules.length === 0 && groups.length === 0" class="rule-nav__empty">暂无规则</div>
      </div>
    </aside>
    <div ref="contentEl" class="container">
      <div class="page-header">
        <h2 class="page-title">服务配置</h2>
        <p class="page-subtitle">配置 Mock 服务的监听地址和转发规则</p>
      </div>

    <el-card class="config-card">
      <template #header>
        <div class="card-header">
          <span class="card-title">基本信息</span>
          <div class="status-badge" :class="{ active: isRunning }">
            {{ isRunning ? '运行中' : '已停止' }}
          </div>
        </div>
      </template>
      <el-form :model="form" label-position="top" class="config-form">
        <el-row :gutter="24">
          <el-col :span="8">
            <el-form-item label="服务名称">
              <el-input v-model="form.name" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="监听地址">
              <el-input v-model="form.listenAddr" />
            </el-form-item>
          </el-col>
          <el-col :span="8">
            <el-form-item label="目标地址">
              <el-autocomplete
                :key="form.id"
                ref="targetUrlInputRef"
                v-model="form.targetUrl"
                :fetch-suggestions="queryTargetHistory"
                trigger-on-focus
                clearable
                placeholder="输入目标地址，或从历史中选择"
                @focus="scrollTargetUrlToEnd"
              >
                <template #default="{ item }">
                  <div class="history-item">
                    <span class="history-item__url">{{ item.value }}</span>
                    <span
                      class="history-item__del"
                      title="删除该历史记录"
                      @click.stop="removeTargetHistory(form.id, item.value)"
                    >
                      ✕
                    </span>
                  </div>
                </template>
              </el-autocomplete>
            </el-form-item>
          </el-col>
        </el-row>
        <div class="action-bar">
          <el-button v-if="!isRunning" type="primary" size="large" @click="handleStart">
            启动服务
          </el-button>
          <el-button v-else type="danger" size="large" @click="handleStop">
            停止服务
          </el-button>
        </div>
      </el-form>
    </el-card>

    <el-card class="rules-card">
      <template #header>
        <div class="card-header">
          <div class="card-header-left">
            <span class="card-title">Mock 规则</span>
            <div class="all-enable">
              <span class="all-enable__label">全部启用</span>
              <TriStateSwitch
                :checked="serviceSwitchChecked"
                :indeterminate="serviceSwitchIndeterminate"
                :disabled="rules.length === 0 || pendingBatchKeys.has(`service:${form.id}`)"
                aria-label="服务全部规则批量启用"
                @change="toggleAllEnabled"
              />
            </div>
            <button
              v-if="primaryConflictCount === 0 && infoConflictCount > 0"
              type="button"
              class="conflict-info-link"
              @click="openConflictDialog"
            >
              冲突提示（{{ infoConflictCount }}）
            </button>
          </div>
          <div class="card-actions">
            <el-button type="danger" style="color: #fff;" plain :disabled="rules.length === 0" @click="handleClearRules">
              清空规则
            </el-button>
            <el-button type="primary" @click="addNewRule">
              添加规则
            </el-button>
            <el-dropdown trigger="click" @command="(cmd: string | number | object) => setFilter(String(cmd) as 'all' | 'current')">
              <el-button class="filter-btn">
                {{ filterMode === "all" ? "展示全部" : "仅展示当前分组" }} ▾
              </el-button>
              <template #dropdown>
                <el-dropdown-menu>
                  <el-dropdown-item command="all">展示全部</el-dropdown-item>
                  <el-dropdown-item command="current" :disabled="!currentScope">仅展示当前分组</el-dropdown-item>
                  <div v-if="!currentScope" class="filter-hint">请先在规则列表选择分组或规则</div>
                </el-dropdown-menu>
              </template>
            </el-dropdown>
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
      <div class="rule-container">
        <div v-if="primaryConflictCount > 0" class="conflict-overview">
          <span class="conflict-overview__text">⚠ 发现 {{ primaryConflictCount }} 处规则冲突</span>
          <el-button link type="primary" @click="openConflictDialog">查看</el-button>
        </div>
        <template v-for="section in visibleSections" :key="section.key">
          <section class="rule-section" :class="{ 'is-collapsed': mainGroupCollapsed[section.key] }">
            <div
              class="rule-section__header"
              @click="mainGroupCollapsed[section.key] = !mainGroupCollapsed[section.key]"
            >
              <span class="rule-chevron">{{ mainGroupCollapsed[section.key] ? "▸" : "▾" }}</span>
              <template v-if="section.group">
                <input
                  v-if="renamingGroupId === section.group.id && groupRenameSurface === 'main'"
                  :ref="setGroupRenameInput"
                  v-model="groupRenameDraft"
                  class="rule-section__rename"
                  type="text"
                  placeholder="未命名分组"
                  @click.stop
                  @contextmenu.prevent.stop
                  @keydown.stop="onGroupRenameKey($event, section.group.id)"
                  @blur="commitGroupRename(section.group.id)"
                />
                <span
                  v-else
                  class="rule-section__name"
                  :title="groupLabel(section.group)"
                  @dblclick.stop="startGroupRename(section.group, 'main')"
                >
                  {{ groupLabel(section.group) }}
                </span>
                <span class="rule-section__count">
                  {{ groupSavedStats(section.group.id).enabled }}/{{ groupSavedStats(section.group.id).total }} 启用
                </span>
                <span class="section-switch" @click.stop @keydown.stop>
                  <TriStateSwitch
                    :checked="groupSwitchChecked(section.group.id)"
                    :indeterminate="groupSwitchIndeterminate(section.group.id)"
                    :disabled="groupSwitchDisabled(section.group.id)"
                    :aria-label="`分组 ${groupLabel(section.group)} 批量启用`"
                    @change="(next: boolean) => section.group && toggleGroupEnabled(section.group.id, next)"
                  />
                </span>
                <span
                  v-if="groupConflictCount(section.group.id) > 0"
                  class="conflict-badge"
                  role="button"
                  tabindex="0"
                  :aria-label="`该分组涉及 ${groupConflictCount(section.group.id)} 处冲突`"
                  :title="`该分组涉及 ${groupConflictCount(section.group.id)} 处冲突`"
                  @click.stop="openConflictDialog"
                  @keydown.enter.prevent="openConflictDialog"
                  @keydown.space.prevent="openConflictDialog"
                >
                  ⚠ {{ groupConflictCount(section.group.id) }}
                </span>
              </template>
              <template v-else>
                <span class="rule-section__name">未分组</span>
                <span class="rule-section__count">
                  {{ groupSavedStats(null).enabled }}/{{ groupSavedStats(null).total }} 启用
                </span>
                <span
                  v-if="groupConflictCount(null) > 0"
                  class="conflict-badge"
                  role="button"
                  tabindex="0"
                  :aria-label="`该分组涉及 ${groupConflictCount(null)} 处冲突`"
                  :title="`该分组涉及 ${groupConflictCount(null)} 处冲突`"
                  @click.stop="openConflictDialog"
                  @keydown.enter.prevent="openConflictDialog"
                  @keydown.space.prevent="openConflictDialog"
                >
                  ⚠ {{ groupConflictCount(null) }}
                </span>
              </template>
            </div>
            <div v-if="!mainGroupCollapsed[section.key]" class="rule-section__body">
              <div v-if="section.rules.length === 0" class="section-empty">
                {{ section.group ? "该分组暂无规则" : "暂无未分组规则" }}
              </div>
              <template v-for="rule in section.rules" :key="rule._key">
                <div
                  class="rule-card"
                  :id="rule._key"
                  :class="{ 'is-conflict-highlight': highlightedRuleKeys.has(rule._key) }"
                >
              <!-- 收起态：折叠图标 + 启用开关 + 名称/URL；右键可重命名 -->
              <div
                v-if="isCollapsed(rule)"
                class="rule-collapsed"
                @click="toggleRule(rule)"
                @contextmenu.prevent="openCardRuleMenu(rule, $event)"
              >
                <span class="rule-chevron">▸</span>
                <el-switch v-model="rule.enabled" @change="saveRule(ruleIndex(rule))" @click.stop />
                <span
                  v-if="ruleConflictCount(rule) > 0"
                  class="rule-conflict-badge"
                  role="button"
                  tabindex="0"
                  :aria-label="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
                  :title="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
                  @click.stop="openConflictDialog"
                  @keydown.enter.stop.prevent="openConflictDialog"
                  @keydown.space.stop.prevent="openConflictDialog"
                >⚠{{ ruleConflictCount(rule) }}</span>
                <!-- 有名称时两行：第一行名称、第二行小字 URL；两行各自独立判断截断 -->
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
                <!-- 收起态直接删除，不必先展开；阻止冒泡避免触发整行的展开 -->
                <el-tooltip content="删除规则" placement="top">
                  <el-icon class="rule-collapsed__delete" @click.stop="handleDeleteRule(ruleIndex(rule))">
                    <Delete />
                  </el-icon>
                </el-tooltip>
              </div>

              <!-- 展开态：完整表单 -->
              <template v-else>
                <!-- 整个头部可点收起；开关区域（含标签）与删除按钮阻止冒泡；右键可重命名 -->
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
                        <el-switch v-model="rule.enabled" @change="saveRule(ruleIndex(rule))" />
                      </div>
                      <div class="switch-item">
                        <span class="switch-label">转发并记录</span>
                        <el-switch v-model="rule.forwardAndRecord" @change="saveRule(ruleIndex(rule))" />
                      </div>
                    </div>
                    <span
                      v-if="ruleConflictCount(rule) > 0"
                      class="rule-conflict-badge"
                      role="button"
                      tabindex="0"
                      :aria-label="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
                      :title="`该规则涉及 ${ruleConflictCount(rule)} 处冲突`"
                      @click.stop="openConflictDialog"
                      @keydown.enter.stop.prevent="openConflictDialog"
                      @keydown.space.stop.prevent="openConflictDialog"
                    >⚠{{ ruleConflictCount(rule) }}</span>
                  </div>
                  <el-button type="danger" text class="delete-btn" @click.stop="handleDeleteRule(ruleIndex(rule))">
                    删除
                  </el-button>
                </div>
                <div class="rule-body">
                  <!-- 接口名称与方法一行（名称可长，占剩余宽度）；URL 单独一行 -->
                  <div class="form-row">
                    <div class="form-group form-group-name">
                      <label class="form-label">接口名称</label>
                      <!-- 失焦 / 清空时 trim 并归一（空 = 未命名），再按脏检查保存 -->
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
                    <div class="form-group form-group-delay">
                      <label class="form-label">延迟(ms)</label>
                      <el-input-number
                        v-model="rule.delayMs"
                        :min="0"
                        :step="100"
                        controls-position="right"
                        @change="saveRule(ruleIndex(rule))"
                      />
                    </div>
                  </div>
                  <div class="form-group">
                    <!-- 响应区头部：左变体 tab（有多条命名响应时展示），右类型切换 -->
                    <div class="response-header">
                      <div v-if="rule.responseVariants.length > 0" class="variant-tabs">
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
                          +
                        </div>
                      </div>
                      <div v-else class="variant-tabs">
                        <div
                          class="variant-tab variant-tab--add"
                          title="新增响应"
                          @click="addVariant(rule)"
                        >
                          + 响应集
                        </div>
                      </div>
                      <div class="response-kind">
                        <span
                          v-if="getActiveKind(rule) === 'script'"
                          class="help-icon"
                          title="使用说明"
                          @click="showScriptHelp"
                        >?</span>
                        <el-radio-group
                          :model-value="getActiveKind(rule)"
                          size="small"
                          @change="(val: string | number | boolean | undefined) => switchActiveKind(rule, val as ResponseKind)"
                        >
                          <el-radio-button value="static">JSON</el-radio-button>
                          <el-radio-button value="script">JS 脚本</el-radio-button>
                        </el-radio-group>
                      </div>
                    </div>
                    <!-- 单一内容槽：语言 / 格式化 / 校验随当前生效响应的类型切换 -->
                    <CodeEditor
                      :key="`${rule.id || rule._key}:${rule.selectedVariantId ?? 'default'}:${getActiveKind(rule)}`"
                      :model-value="getActiveResponse(rule)"
                      :language="getActiveKind(rule) === 'script' ? 'javascript' : 'json'"
                      :label="responseLabel(rule)"
                      :rows="getActiveKind(rule) === 'script' ? 8 : 6"
                      :preview-lines="getActiveKind(rule) === 'script' ? 8 : 6"
                      :placeholder="responsePlaceholder(rule)"
                      :formatter="getActiveKind(rule) === 'script' ? formatScriptString : formatJsonString"
                      :validator="getActiveKind(rule) === 'script' ? validateScriptString : undefined"
                      :validate-text="getActiveKind(rule) === 'script' ? '校验语法' : undefined"
                      :format-on-close="getActiveKind(rule) !== 'script'"
                      :dialog-title="getActiveKind(rule) === 'script' ? '编辑 JS 脚本' : '编辑 Mock 响应'"
                      :help="getActiveKind(rule) === 'script' ? showScriptHelp : undefined"
                      @update:model-value="(val: string) => { setActiveResponse(rule, val) }"
                      @blur="saveActiveResponse(rule)"
                      @save="saveActiveResponse(rule)"
                    />
                  </div>
                </div>
              </template>
                </div>
              </template>
            </div>
          </section>
        </template>
        <div v-if="visibleSections.length === 0" class="empty-state">
          <div class="empty-icon">📝</div>
          <div class="empty-text">暂无规则，点击上方按钮添加</div>
        </div>
      </div>
    </el-card>
    </div>

    <!-- 已启用规则冲突弹窗 -->
    <el-dialog v-model="conflictDialogVisible" title="已启用规则冲突" width="760px">
      <div v-if="!conflictReport || conflictReport.conflicts.length === 0" class="conflict-dialog__empty">
        当前没有已启用规则冲突
      </div>
      <template v-else>
        <div class="conflict-dialog__summary">
          发现 {{ primaryConflictCount }} 处冲突
          <span v-if="infoConflictCount > 0">，另有 {{ infoConflictCount }} 条提示</span>
        </div>
        <div v-if="primaryConflicts.length > 0" class="conflict-list">
          <div v-for="(c, ci) in primaryConflicts" :key="`primary-${ci}`" class="conflict-item">
            <div class="conflict-item__head">
              <span class="conflict-item__type">{{ conflictTypeText(c) }} · {{ c.methods.join("/") }}</span>
              <el-button
                v-if="c.rules.length > 1"
                link
                type="primary"
                size="small"
                @click="showAllConflictRules(c)"
              >
                在全部规则中查看
              </el-button>
            </div>
            <div class="conflict-item__message">{{ c.message }}</div>
            <div class="conflict-item__rules">
              <button
                v-for="r in c.rules"
                :key="r.ruleId"
                type="button"
                class="conflict-rule"
                @click="locateConflictRule(r.ruleId)"
              >
                <span class="conflict-rule__main">
                  {{ r.label }}
                  <span v-if="r.ruleId === c.winRuleId" class="conflict-win">实际生效</span>
                </span>
                <span class="conflict-rule__meta">{{ conflictRuleMeta(r) }} · {{ r.urlPattern }}</span>
                <span class="conflict-rule__locate">定位</span>
              </button>
            </div>
          </div>
        </div>
        <div v-if="infoConflicts.length > 0" class="conflict-info">
          <button type="button" class="conflict-info__toggle" @click="showInfoConflicts = !showInfoConflicts">
            {{ showInfoConflicts ? "▾" : "▸" }} 提示（{{ infoConflicts.length }}）：精确规则会遮挡正则规则
          </button>
          <div v-if="showInfoConflicts" class="conflict-list">
            <div v-for="(c, ci) in infoConflicts" :key="`info-${ci}`" class="conflict-item conflict-item--info">
              <div class="conflict-item__head">
                <span class="conflict-item__type">{{ conflictTypeText(c) }} · {{ c.methods.join("/") }}</span>
                <el-button
                  v-if="c.rules.length > 1"
                  link
                  type="primary"
                  size="small"
                  @click="showAllConflictRules(c)"
                >
                  在全部规则中查看
                </el-button>
              </div>
              <div class="conflict-item__message">{{ c.message }}</div>
              <div class="conflict-item__rules">
                <button
                  v-for="r in c.rules"
                  :key="r.ruleId"
                  type="button"
                  class="conflict-rule"
                  @click="locateConflictRule(r.ruleId)"
                >
                  <span class="conflict-rule__main">
                    {{ r.label }}
                    <span v-if="r.ruleId === c.winRuleId" class="conflict-win">实际生效</span>
                  </span>
                  <span class="conflict-rule__meta">{{ conflictRuleMeta(r) }} · {{ r.urlPattern }}</span>
                  <span class="conflict-rule__locate">定位</span>
                </button>
              </div>
            </div>
          </div>
        </div>
      </template>
    </el-dialog>

    <!-- 右键菜单（响应变体、规则、分组共用），Teleport 到 body -->
    <Teleport to="body">
      <div
        v-if="contextMenu.items.length"
        :ref="setContextMenuEl"
        class="context-menu"
        role="menu"
        tabindex="-1"
        :style="{ left: contextMenu.x + 'px', top: contextMenu.y + 'px' }"
        @keydown="onContextMenuKeydown"
        @click.stop
        @contextmenu.prevent
      >
        <template v-for="(item, i) in contextMenu.items" :key="i">
          <button
            type="button"
            class="context-menu__item"
            :class="{
              'context-menu__item--danger': item.danger,
              'context-menu__item--disabled': item.disabled,
            }"
            role="menuitem"
            :disabled="item.disabled"
            :aria-haspopup="item.children ? 'menu' : undefined"
            :aria-expanded="item.children ? contextMenu.submenuIndex === i : undefined"
            :data-menu-index="i"
            @mouseenter="contextMenu.submenuIndex = item.children ? i : -1"
            @click.stop="onMenuItemClick(item, i)"
          >
            <span class="context-menu__label">{{ item.label }}</span>
            <span v-if="item.checked" class="context-menu__check">✓</span>
            <span v-if="item.children" class="context-menu__arrow">▸</span>
          </button>
          <div
            v-if="item.children && contextMenu.submenuIndex === i"
            class="context-menu__submenu"
            role="menu"
            :data-submenu="i"
          >
            <button
              v-for="(child, ci) in item.children"
              :key="ci"
              type="button"
              class="context-menu__item"
              :class="{ 'context-menu__item--disabled': child.disabled }"
              role="menuitem"
              :disabled="child.disabled"
              :data-submenu-parent="i"
              @click.stop="runMenuItem(child)"
            >
              <span class="context-menu__label">{{ child.label }}</span>
              <span v-if="child.checked" class="context-menu__check">✓</span>
            </button>
          </div>
        </template>
      </div>
    </Teleport>
  </main>
</template>

<style scoped lang="scss">
/* 页面级布局：左侧规则导航列 + 右侧内容区，占满父级高度不参与外层滚动 */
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
  padding: 16px 16px 16px 20px;
  border-bottom: 1px solid rgba(0, 0, 0, 0.06);
  font-size: 11px;
  font-weight: 600;
  color: #86868b;
  text-transform: uppercase;
  letter-spacing: 0.5px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.rule-nav__add-group {
  width: 24px;
  height: 24px;
  border: none;
  border-radius: 6px;
  background: rgba(0, 0, 0, 0.04);
  color: #86868b;
  font-size: 18px;
  line-height: 1;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  transition: all 0.15s ease;
}

.rule-nav__add-group:hover {
  background: rgba(0, 113, 227, 0.1);
  color: #0071e3;
}

.rule-nav__add-group:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: 1px;
}

.rule-nav__body {
  flex: 1;
  min-height: 0;
  padding: 12px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 4px;
  transition: background 0.15s ease;
}

.rule-nav__body.is-drop-ungrouped {
  background: rgba(0, 113, 227, 0.06);
  outline: 1px dashed rgba(0, 113, 227, 0.45);
  outline-offset: -6px;
  border-radius: 10px;
}

/* 侧边栏分组 section */
.nav-group {
  border-radius: 8px;
  transition: background 0.15s ease, box-shadow 0.15s ease;
}

.nav-group.is-drop-target {
  background: rgba(0, 113, 227, 0.08);
  box-shadow: inset 0 0 0 1px rgba(0, 113, 227, 0.45);
}

.nav-group__header {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 7px 6px;
  border-radius: 8px;
  cursor: pointer;
  user-select: none;
  transition: background 0.15s ease;
}

.nav-group__header:hover {
  background: #f0f0f5;
}

.nav-group__header.is-selected {
  background: #eaf2ff;
}

.nav-group__header:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: 1px;
}

.nav-group__chevron {
  width: 16px;
  flex-shrink: 0;
  text-align: center;
  font-size: 10px;
  color: #86868b;
}

.nav-group__name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 13px;
  font-weight: 600;
  color: #1d1d1f;
}

.nav-group__rename {
  font-size: 13px !important;
  font-weight: 600 !important;
}

.nav-group__count {
  flex-shrink: 0;
  min-width: 18px;
  padding: 0 5px;
  border-radius: 8px;
  background: rgba(0, 0, 0, 0.06);
  color: #86868b;
  font-size: 11px;
  line-height: 16px;
  text-align: center;
}

.nav-group__empty {
  padding: 6px 12px 6px 30px;
  font-size: 12px;
  color: #b0b0b8;
}

.nav-group .rule-nav__item {
  margin-left: 12px;
}

.rule-nav__item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  cursor: pointer;
  user-select: none;
  -webkit-user-drag: none;
  transition: background 0.2s ease;
}

.rule-nav__item:hover {
  background: #f0f0f5;
}

.rule-nav__item.is-selected {
  background: #eaf2ff;
}

.rule-nav__item.is-dragging {
  opacity: 0.45;
}

.rule-nav__item:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: 1px;
}

.rule-nav__conflict {
  flex-shrink: 0;
  font-size: 11px;
  line-height: 16px;
  padding: 0 4px;
  border-radius: 6px;
  color: #c76a00;
  background: rgba(255, 176, 32, 0.16);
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

/* 列表项就地重命名：无边框输入框，文字样式与 URL 展示行一致 */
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

/* 超长 URL 从左端裁切、尾部保留（侧边栏与收起卡共用）。
   .url-clip__window 是真正的裁切窗口：flex row-reverse 让文本溢出向左流出被裁切，
   未截断时 justify-content: flex-end 把文本拉回左侧。
   截断态 .url-clip 左侧留出省略号位（padding-left），窗口占满内容区，
   裁切线因此落在留白右缘；省略号是绝对定位的兄弟元素，叠在留白上。
   注意不能把 padding 直接加在窗口上再让文本溢出：overflow:hidden 裁的是 padding box，
   padding 区仍会露出文本，省略号就会压在字上。
   截断态用 .is-truncated（JS 测量后绑定），不用 :has()（旧版 macOS WKWebView 不支持）。 */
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

/* 已截断：取消 justify，让内容从末端裁切、尾部保留 */
.url-clip.is-truncated .url-clip__window {
  justify-content: flex-start;
}

.url-clip__text {
  flex: 0 0 auto;
}

.url-clip__ell {
  /* 默认隐藏，截断态才显示（class 由 remeasureTruncated 按元素设置）。
     注意：整条规则里只能有这一处 display，否则会覆盖掉隐藏态，省略号就会叠在文字开头。 */
  display: none;
  position: absolute;
  left: 0;
  /* 垂直居中：省略号的三个点在字形里落在基线上，与 URL 字母主体（x-height）
     错位，看起来偏低、像贴在字母上；按行高居中并略抬对齐到字母视觉中心 */
  top: 50%;
  transform: translateY(-58%);
  /* 透明：裁切由容器 overflow:hidden 完成，这里只是字符，不画背景，
     以免在灰色规则卡（#fafafa）上出现白块 */
  background: transparent;
  pointer-events: none;
  align-items: center;
  /* 固定单行、不换行：没有显式宽度时窄容器会把 … 挤到第二行 */
  white-space: nowrap;
  line-height: 1;
  padding-left: 4px;
}

.url-clip.is-truncated .url-clip__ell {
  display: flex;
}

.rule-nav__item.is-selected .rule-nav__url {
  color: #1d1d1f;
  font-weight: 500;
}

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
}

.card-header-left {
  display: flex;
  align-items: center;
  gap: 16px;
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

.status-badge {
  padding: 6px 14px;
  border-radius: 20px;
  font-size: 13px;
  font-weight: 500;
  background: #f5f5f7;
  color: #86868b;
  transition: all 0.3s ease;
}

.status-badge.active {
  background: rgba(52, 199, 89, 0.12);
  color: #34c759;
}

.config-form {
  padding: 8px 0;
}

.config-form :deep(.el-form-item__label) {
  font-weight: 500;
  color: #1d1d1f;
  padding-bottom: 8px;
}

.action-bar {
  margin-top: 24px;
  padding-top: 24px;
  border-top: 1px solid #e8e8ed;
}

.action-bar .el-button {
  min-width: 120px;
  height: 44px;
  font-weight: 500;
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

/* 规则页分组区块 */
.rule-section {
  border-radius: 12px;
  background: #f3f3f6;
  padding: 12px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.rule-section__header {
  display: flex;
  align-items: center;
  gap: 8px;
  cursor: pointer;
  user-select: none;
  min-height: 28px;
}

.rule-section__name {
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
  max-width: 45%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rule-section__rename {
  font-size: 14px;
  font-weight: 600;
  color: #1d1d1f;
  border: 1px solid #0071e3;
  border-radius: 6px;
  padding: 2px 6px;
  outline: none;
  min-width: 120px;
  font-family: inherit;
}

.rule-section__count {
  font-size: 12px;
  color: #86868b;
}

.section-switch {
  display: inline-flex;
  align-items: center;
}

.rule-section__body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.section-empty {
  padding: 18px 12px;
  border: 1px dashed #d2d2d7;
  border-radius: 10px;
  text-align: center;
  font-size: 13px;
  color: #a0a0a8;
}

.conflict-badge,
.rule-conflict-badge {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
  font-size: 11px;
  line-height: 18px;
  padding: 0 6px;
  border-radius: 9px;
  color: #b25e00;
  background: rgba(255, 176, 32, 0.18);
  cursor: pointer;
  user-select: none;
}

.conflict-badge:focus-visible,
.rule-conflict-badge:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: 1px;
}

.conflict-overview {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 10px 14px;
  border-radius: 10px;
  background: rgba(255, 176, 32, 0.14);
  border: 1px solid rgba(255, 176, 32, 0.35);
  color: #8a4b00;
  font-size: 13px;
  font-weight: 500;
}

.conflict-info-link {
  border: none;
  background: transparent;
  color: #86868b;
  font-size: 12px;
  cursor: pointer;
  text-decoration: underline;
  padding: 2px 4px;
}

.conflict-info-link:hover {
  color: #0071e3;
}

.filter-btn {
  height: 32px;
  padding: 0 10px;
  font-size: 13px;
}

.filter-hint {
  padding: 4px 12px 8px;
  font-size: 12px;
  color: #a0a0a8;
  white-space: nowrap;
}

.rule-card.is-conflict-highlight {
  outline: 2px solid rgba(255, 149, 0, 0.7);
  outline-offset: 2px;
}

.conflict-dialog__empty {
  padding: 24px;
  text-align: center;
  color: #86868b;
}

.conflict-dialog__summary {
  font-size: 13px;
  color: #86868b;
  margin-bottom: 12px;
}

.conflict-list {
  display: flex;
  flex-direction: column;
  gap: 12px;
  max-height: 52vh;
  overflow-y: auto;
}

.conflict-item {
  border: 1px solid #ececf0;
  border-radius: 10px;
  padding: 12px;
  background: #fff;
}

.conflict-item--info {
  background: #fafafa;
}

.conflict-item__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 6px;
}

.conflict-item__type {
  font-size: 12px;
  font-weight: 600;
  color: #1d1d1f;
}

.conflict-item__message {
  font-size: 13px;
  color: #55555c;
  margin-bottom: 8px;
}

.conflict-item__rules {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.conflict-rule {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  text-align: left;
  border: 1px solid #ececf0;
  border-radius: 8px;
  padding: 8px 10px;
  background: #fafafa;
  cursor: pointer;
  font-family: inherit;
  transition: border-color 0.15s ease, background 0.15s ease;
}

.conflict-rule:hover {
  border-color: #0071e3;
  background: #f4f9ff;
}

.conflict-rule__main {
  font-size: 13px;
  font-weight: 500;
  color: #1d1d1f;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.conflict-rule__meta {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  color: #86868b;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.conflict-rule__locate {
  flex-shrink: 0;
  font-size: 12px;
  color: #0071e3;
}

.conflict-win {
  font-size: 10px;
  line-height: 16px;
  padding: 0 5px;
  border-radius: 8px;
  color: #1f7a34;
  background: rgba(52, 199, 89, 0.16);
}

.conflict-info {
  margin-top: 14px;
  border-top: 1px solid #ececf0;
  padding-top: 10px;
}

.conflict-info__toggle {
  border: none;
  background: transparent;
  padding: 4px 0;
  color: #86868b;
  font-size: 12px;
  cursor: pointer;
  margin-bottom: 8px;
  font-family: inherit;
}

.conflict-info__toggle:hover {
  color: #1d1d1f;
}

.rule-header__left {
  display: flex;
  align-items: center;
  gap: 12px;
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
  gap: 16px;
  cursor: pointer;
  padding: 4px 0;
}

/* 名称 / URL 的纵向容器：占满剩余宽度，两行各自是独立的 .url-clip */
.rule-collapsed__main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

/* 名称行与无名称时的 URL 行都是主标题样式，超长时由 .url-clip 从左端裁切 */
.rule-collapsed__name,
.rule-collapsed__url {
  min-width: 0;
  font-size: 14px;
  font-weight: 500;
  color: #1d1d1f;
  white-space: nowrap;
}

/* 有名称时 URL 退为第二行的小字说明 */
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
  /* 整个头部可点收起（与收起态整行可点展开对称） */
  cursor: pointer;
  user-select: none;
}

/* 开关区域不参与收起：点标签/开关都是操作本身 */
.rule-switches {
  display: flex;
  gap: 32px;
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

.rule-body {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.form-row {
  display: flex;
  gap: 16px;
}

.form-group {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.form-group-name {
  flex: 1;
  min-width: 0;
}

.form-group-method {
  width: 120px;
  flex-shrink: 0;
}

.form-group-url {
  flex: 1;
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

.regex-toggle.active:hover {
  box-shadow: 0 4px 12px rgba(102, 126, 234, 0.4);
}

.highlight-flash {
  animation: highlightFlash 0.8s ease;
}

.form-group-delay {
  width: 160px;
  flex-shrink: 0;
}

/* 响应区头部：左 tab 条、右类型切换 */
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

.response-kind {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.help-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 16px;
  height: 16px;
  font-size: 11px;
  font-weight: 600;
  line-height: 1;
  color: #86868b;
  border: 1px solid #d2d2d7;
  border-radius: 50%;
  cursor: pointer;
  user-select: none;
  transition: color 0.2s ease, border-color 0.2s ease;
}

.help-icon:hover {
  color: #0071e3;
  border-color: #0071e3;
}

/* 响应集 tab条 */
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

/* 脚本变体的小标记 */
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
</style>

<!-- 目标地址历史下拉项样式：el-autocomplete 的 popper teleport 到 body，scoped 命中不了，需全局 -->
<style lang="scss">
.el-autocomplete-suggestion li .history-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
}

.history-item__url {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.history-item__del {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  font-size: 12px;
  line-height: 1;
  color: #c0c4cc;
  border-radius: 50%;
  cursor: pointer;
  flex-shrink: 0;
  transition: color 0.2s ease, background-color 0.2s ease;
}

.history-item__del:hover {
  color: #f56c6c;
  background-color: rgba(245, 108, 108, 0.1);
}

/* 右键菜单：Teleport 到 body，scoped 命中不了，需全局 */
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

.context-menu__item {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 8px;
  border: none;
  background: transparent;
  padding: 7px 12px;
  font-family: inherit;
  font-size: 13px;
  text-align: left;
  color: #1d1d1f;
  border-radius: 5px;
  cursor: pointer;
  user-select: none;
}

.context-menu__item:hover,
.context-menu__item:focus-visible {
  background: #f0f0f5;
  outline: none;
}

.context-menu__item--danger {
  color: #f56c6c;
}

.context-menu__item--danger:hover {
  background: rgba(245, 108, 108, 0.1);
}

.context-menu__item--disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.context-menu__label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.context-menu__check,
.context-menu__arrow {
  flex-shrink: 0;
  font-size: 11px;
  color: #86868b;
}

.context-menu__check {
  color: #0071e3;
}

.context-menu__submenu {
  margin: 2px 0 4px 10px;
  padding-left: 4px;
  border-left: 2px solid #ececf0;
  max-height: 260px;
  overflow-y: auto;
}

/* 规则列表 tooltip 的第二行（URL）：Teleport 到 body，需全局 */
.rule-nav__tip-url {
  font-size: 12px;
  opacity: 0.85;
}

/* 自定义拖拽（指针事件）：全局光标，覆盖元素自带的 cursor */
body.rule-dragging,
body.rule-dragging * {
  cursor: grabbing !important;
  user-select: none !important;
}

body.rule-dragging.rule-drop-invalid,
body.rule-dragging.rule-drop-invalid * {
  cursor: not-allowed !important;
}
</style>

//! 已启用规则冲突分析（合并自 v0.5，并按 M1 合并语义扩展）
//!
//! 纯函数：输入同一读事务取得的规则元数据与分组，输出结构化冲突报告。
//! 只分析已启用规则，语义与运行时匹配一致：
//! - **同场景隔离**：运行时只匹配 active 场景的规则，不同场景的规则不会互相竞争，
//!   因此冲突只在同一 `scenario_id` 内判定（`RuleConflict.scenario_id` 标明所属场景）；
//! - **同条件分组**：只有条件指纹相同的规则才视为必然共同候选（条件不同可能互斥，
//!   不产生误报）；`conditional=true` 表示这些规则都带条件，仅在条件满足时同时命中；
//! - **全序一致**：胜负与 `proxy::matcher::MatchRankKey` 共用同一比较：
//!   priority 降序 → 匹配档位升序 → created_at 降序（较新者优先）→ id 降序；
//! - C1 精确重复、C2 正则同模式重复为 Error（必报）；C4 精确规则遮挡正则规则为 Info
//!   （只有在该精确规则按全序确实先于正则命中时才报）；C3 留待运行时多命中检测。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::domain::{Method, RuleGroup};
use crate::proxy::matcher::{MatchRankKey, MatchTier};

/// 冲突严重级别
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConflictSeverity {
    Error,
    Warning,
    Info,
}

/// 冲突类型
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConflictType {
    ExactDuplicate,
    RegexDuplicate,
    ExactShadowsRegex,
}

/// 轻量规则元数据（冲突快照，不搬运响应体/变体）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMeta {
    pub id: String,
    pub name: Option<String>,
    pub url_pattern: String,
    pub method: Method,
    pub is_regex: bool,
    pub enabled: bool,
    pub group_id: Option<String>,
    pub created_at: i64,
    /// 显式优先级（M1）：数值越大越优先；与匹配器同序
    pub priority: i32,
    /// 所属场景（M1）：冲突只在同一场景内判定
    pub scenario_id: String,
    /// 条件指纹：空条件为 ""，否则为 `RuleConditions` 的规范化 JSON 字符串
    pub conditions: String,
}

/// 冲突中一条参与规则的展示明细（前端无需二次查询即可定位）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConflictRuleRef {
    pub rule_id: String,
    pub name: Option<String>,
    pub url_pattern: String,
    pub method: Method,
    pub is_regex: bool,
    pub group_id: Option<String>,
    pub group_name: Option<String>,
    /// name 非空取 name，否则 url_pattern
    pub label: String,
}

/// 一条冲突记录
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleConflict {
    pub conflict_type: ConflictType,
    pub severity: ConflictSeverity,
    pub message: String,
    /// 冲突会同时命中的具体请求方法集合
    pub methods: Vec<Method>,
    /// 参与冲突的全部规则明细（按优先级降序）
    pub rules: Vec<ConflictRuleRef>,
    /// 按确定性全序实际生效的规则 id（同场景/同条件下）
    pub win_rule_id: Option<String>,
    /// 冲突所属场景（跨场景不判定冲突）
    pub scenario_id: String,
    /// 参与规则均带相同的非空条件：仅在条件满足时同时命中
    #[serde(default)]
    pub conditional: bool,
}

/// 服务冲突报告
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConflictReport {
    pub service_id: String,
    pub conflicts: Vec<RuleConflict>,
}

const CONCRETE_METHODS: [Method; 7] = [
    Method::Get,
    Method::Post,
    Method::Put,
    Method::Patch,
    Method::Delete,
    Method::Head,
    Method::Options,
];

fn label_of(rule: &RuleMeta) -> String {
    rule.name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&rule.url_pattern)
        .to_string()
}

fn rule_ref(rule: &RuleMeta, group_names: &HashMap<&str, Option<&str>>) -> ConflictRuleRef {
    let group_name = rule
        .group_id
        .as_deref()
        .and_then(|gid| group_names.get(gid))
        .and_then(|name| name.map(str::to_string));
    ConflictRuleRef {
        rule_id: rule.id.clone(),
        name: rule.name.clone(),
        url_pattern: rule.url_pattern.clone(),
        method: rule.method,
        is_regex: rule.is_regex,
        group_id: rule.group_id.clone(),
        group_name,
        label: label_of(rule),
    }
}

fn methods_text(methods: &[Method]) -> String {
    methods
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn conditional_suffix(conditional: bool) -> &'static str {
    if conditional {
        "（满足条件时）"
    } else {
        ""
    }
}

fn method_matches(rule_method: Method, m: Method) -> bool {
    rule_method == Method::All || rule_method == m
}

/// 精确规则的匹配档位（path 与完整 URL 区分与运行时一致）
fn exact_tier(rule: &RuleMeta) -> MatchTier {
    let full_url = rule.url_pattern.contains('?');
    match (full_url, rule.method == Method::All) {
        (false, false) => MatchTier::ExactPathMethod,
        (false, true) => MatchTier::ExactPathAll,
        (true, false) => MatchTier::ExactFullUrlMethod,
        (true, true) => MatchTier::ExactFullUrlAll,
    }
}

/// 正则规则的匹配档位（具体方法优先于 ALL）
fn regex_tier(rule: &RuleMeta) -> MatchTier {
    if rule.method == Method::All {
        MatchTier::RegexAll
    } else {
        MatchTier::RegexMethod
    }
}

fn rank_of(rule: &RuleMeta, tier: MatchTier) -> MatchRankKey {
    MatchRankKey::new(rule.priority, tier, rule.created_at, rule.id.clone())
}

/// 对同一参与集合构造冲突记录（参与者按全序降序，首个为赢家）
#[allow(clippy::too_many_arguments)]
fn build_conflict(
    conflict_type: ConflictType,
    severity: ConflictSeverity,
    message: String,
    methods: Vec<Method>,
    mut ranked: Vec<(MatchRankKey, &RuleMeta)>,
    scenario_id: &str,
    group_names: &HashMap<&str, Option<&str>>,
) -> RuleConflict {
    ranked.sort_by(|a, b| a.0.cmp(&b.0));
    let win_rule_id = ranked.first().map(|(_, r)| r.id.clone());
    let conditional = !ranked
        .first()
        .map(|(_, r)| r.conditions.is_empty())
        .unwrap_or(true);
    let rules = ranked
        .iter()
        .map(|(_, r)| rule_ref(r, group_names))
        .collect();
    RuleConflict {
        conflict_type,
        severity,
        message,
        methods,
        rules,
        win_rule_id,
        scenario_id: scenario_id.to_string(),
        conditional,
    }
}

/// 分析服务内已启用规则的冲突（按场景和条件指纹分别分析）
pub fn analyze_rule_conflicts(
    service_id: &str,
    rules: &[RuleMeta],
    groups: &[RuleGroup],
) -> ConflictReport {
    let group_names: HashMap<&str, Option<&str>> = groups
        .iter()
        .map(|g| (g.id.as_str(), g.name.as_deref()))
        .collect();

    let mut by_scenario: BTreeMap<String, Vec<&RuleMeta>> = BTreeMap::new();
    for rule in rules.iter().filter(|r| r.enabled) {
        by_scenario
            .entry(rule.scenario_id.clone())
            .or_default()
            .push(rule);
    }

    let mut conflicts = Vec::new();
    for (scenario_id, scenario_rules) in &by_scenario {
        analyze_scenario(scenario_id, scenario_rules, &group_names, &mut conflicts);
    }

    ConflictReport {
        service_id: service_id.to_string(),
        conflicts,
    }
}

fn analyze_scenario(
    scenario_id: &str,
    enabled: &[&RuleMeta],
    group_names: &HashMap<&str, Option<&str>>,
    conflicts: &mut Vec<RuleConflict>,
) {
    // ---------- C1：精确规则按 (url_pattern, method, conditions) 分组 ----------
    let mut exact_groups: BTreeMap<(String, String, String), Vec<&RuleMeta>> = BTreeMap::new();
    for rule in enabled.iter().filter(|r| !r.is_regex) {
        exact_groups
            .entry((
                rule.url_pattern.clone(),
                rule.method.to_string(),
                rule.conditions.clone(),
            ))
            .or_default()
            .push(rule);
    }
    for (_, group) in exact_groups {
        if group.len() < 2 {
            continue;
        }
        let ranked: Vec<(MatchRankKey, &RuleMeta)> = group
            .iter()
            .map(|r| (rank_of(r, exact_tier(r)), *r))
            .collect();
        let winner = ranked
            .iter()
            .min_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, r)| *r)
            .expect("non-empty");
        let conditional = !winner.conditions.is_empty();
        let methods = if winner.method == Method::All {
            CONCRETE_METHODS.to_vec()
        } else {
            vec![winner.method]
        };
        let message = format!(
            "精确规则重复：{} {}{} 有 {} 条已启用规则，按匹配优先级当前生效「{}」",
            winner.method,
            winner.url_pattern,
            conditional_suffix(conditional),
            group.len(),
            label_of(winner)
        );
        conflicts.push(build_conflict(
            ConflictType::ExactDuplicate,
            ConflictSeverity::Error,
            message,
            methods,
            ranked,
            scenario_id,
            group_names,
        ));
    }

    // ---------- C2：正则同模式（同 pattern + 同 conditions） ----------
    let mut regex_groups: BTreeMap<(String, String), Vec<&RuleMeta>> = BTreeMap::new();
    for rule in enabled.iter().filter(|r| r.is_regex) {
        if Regex::new(&rule.url_pattern).is_ok() {
            regex_groups
                .entry((rule.url_pattern.clone(), rule.conditions.clone()))
                .or_default()
                .push(rule);
        }
    }
    for ((pattern, conditions), group) in regex_groups {
        let mut sets: BTreeMap<Vec<String>, Vec<Method>> = BTreeMap::new();
        let mut ranked_by_method: BTreeMap<Method, Vec<(MatchRankKey, &RuleMeta)>> =
            BTreeMap::new();
        for m in CONCRETE_METHODS {
            let participants: Vec<&RuleMeta> = group
                .iter()
                .copied()
                .filter(|r| method_matches(r.method, m))
                .collect();
            if participants.len() < 2 {
                continue;
            }
            let mut key: Vec<String> = participants.iter().map(|r| r.id.clone()).collect();
            key.sort();
            sets.entry(key).or_default().push(m);
            ranked_by_method.insert(
                m,
                participants
                    .iter()
                    .map(|r| (rank_of(r, regex_tier(r)), *r))
                    .collect(),
            );
        }
        for (_, methods) in sets {
            let first_method = methods[0];
            let mut ranked = ranked_by_method
                .get(&first_method)
                .cloned()
                .unwrap_or_default();
            ranked.sort_by(|a, b| a.0.cmp(&b.0));
            let winner = ranked[0].1;
            let conditional = !conditions.is_empty();
            let message = format!(
                "正则规则重复：{} 对 {} 同时命中 {} 条已启用规则{}，按匹配优先级当前生效「{}」",
                pattern,
                methods_text(&methods),
                ranked.len(),
                conditional_suffix(conditional),
                label_of(winner)
            );
            conflicts.push(build_conflict(
                ConflictType::RegexDuplicate,
                ConflictSeverity::Error,
                message,
                methods,
                ranked,
                scenario_id,
                group_names,
            ));
        }
    }

    // ---------- C4：精确规则在运行时确实先于正则规则命中（Info） ----------
    // 只比较同条件指纹的规则，避免把条件互斥的规则当作互相遮挡。
    let mut conds: BTreeSet<&str> = BTreeSet::new();
    for rule in enabled {
        conds.insert(rule.conditions.as_str());
    }
    for cond in conds {
        // 含 query 的“完整 URL 精确规则”同样可能先于正则命中（正则只对 path 部分匹配），一并纳入
        let exacts: Vec<&RuleMeta> = enabled
            .iter()
            .copied()
            .filter(|r| !r.is_regex && r.conditions.as_str() == cond)
            .collect();
        if exacts.is_empty() {
            continue;
        }
        let regexes: Vec<&RuleMeta> = enabled
            .iter()
            .copied()
            .filter(|r| r.is_regex && r.conditions.as_str() == cond)
            .collect();
        if regexes.is_empty() {
            continue;
        }

        // 每个 (精确路径, 具体方法) 的“有效精确赢家”：考虑 priority 可让 ALL 规则压过 GET 规则
        let mut exact_winners: BTreeMap<(String, Method), &RuleMeta> = BTreeMap::new();
        for exact in &exacts {
            for m in CONCRETE_METHODS {
                if !method_matches(exact.method, m) {
                    continue;
                }
                let rank = rank_of(exact, exact_tier(exact));
                let key = (exact.url_pattern.clone(), m);
                match exact_winners.get(&key) {
                    Some(existing) => {
                        let existing_rank = rank_of(existing, exact_tier(existing));
                        if rank < existing_rank {
                            exact_winners.insert(key, *exact);
                        }
                    }
                    None => {
                        exact_winners.insert(key, *exact);
                    }
                }
            }
        }

        let mut shadow_methods: BTreeMap<(String, String), Vec<Method>> = BTreeMap::new();
        let mut shadow_refs: HashMap<(String, String), (&RuleMeta, &RuleMeta)> = HashMap::new();
        for regex_rule in &regexes {
            let Ok(regex) = Regex::new(&regex_rule.url_pattern) else {
                continue;
            };
            let regex_rank = rank_of(regex_rule, regex_tier(regex_rule));
            for ((pattern, m), exact_rule) in &exact_winners {
                // 运行时正则只匹配请求 path（`?` 之前），完整 URL 规则的 path 部分参与匹配判断
                let exact_path = pattern.split('?').next().unwrap_or(pattern.as_str());
                if !regex.is_match(exact_path) || !method_matches(regex_rule.method, *m) {
                    continue;
                }
                let exact_rank = rank_of(exact_rule, exact_tier(exact_rule));
                // 只有全序上精确规则确实先命中，才算“精确遮挡正则”
                if exact_rank >= regex_rank {
                    continue;
                }
                let key = (exact_rule.id.clone(), regex_rule.id.clone());
                let entry = shadow_methods.entry(key.clone()).or_default();
                if !entry.contains(m) {
                    entry.push(*m);
                }
                shadow_refs.entry(key).or_insert((*exact_rule, *regex_rule));
            }
        }
        for (key, mut methods) in shadow_methods {
            methods.sort_by_key(|m| CONCRETE_METHODS.iter().position(|c| c == m).unwrap_or(0));
            let (exact_rule, regex_rule) = shadow_refs[&key];
            let conditional = !cond.is_empty();
            let message = format!(
                "精确规则「{}」会遮挡正则规则「{}」对 {} 的命中{}",
                label_of(exact_rule),
                label_of(regex_rule),
                methods_text(&methods),
                conditional_suffix(conditional)
            );
            conflicts.push(build_conflict(
                ConflictType::ExactShadowsRegex,
                ConflictSeverity::Info,
                message,
                methods,
                vec![
                    (rank_of(exact_rule, exact_tier(exact_rule)), exact_rule),
                    (rank_of(regex_rule, regex_tier(regex_rule)), regex_rule),
                ],
                scenario_id,
                group_names,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(
        id: &str,
        pattern: &str,
        is_regex: bool,
        method: Method,
        enabled: bool,
        created_at: i64,
    ) -> RuleMeta {
        RuleMeta {
            id: id.into(),
            name: None,
            url_pattern: pattern.into(),
            method,
            is_regex,
            enabled,
            group_id: None,
            created_at,
            priority: 0,
            scenario_id: "scn:s:default".into(),
            conditions: String::new(),
        }
    }

    #[test]
    fn test_exact_duplicate_reports_all_rules_and_winner() {
        let rules = vec![
            meta("old", "/api/x", false, Method::Get, true, 10),
            meta("new", "/api/x", false, Method::Get, true, 20),
            meta("off", "/api/x", false, Method::Get, false, 30),
        ];
        let report = analyze_rule_conflicts("s", &rules, &[]);
        assert_eq!(report.conflicts.len(), 1);
        let c = &report.conflicts[0];
        assert_eq!(c.conflict_type, ConflictType::ExactDuplicate);
        assert_eq!(c.severity, ConflictSeverity::Error);
        assert_eq!(c.methods, vec![Method::Get]);
        assert_eq!(c.win_rule_id.as_deref(), Some("new"));
        assert_eq!(c.rules.len(), 2, "未启用规则不参与冲突");
        assert_eq!(c.scenario_id, "scn:s:default");
        assert!(!c.conditional);
    }

    #[test]
    fn test_cross_scenario_duplicates_do_not_conflict() {
        let mut a = meta("a", "/api/x", false, Method::Get, true, 10);
        a.scenario_id = "scn:s:default".into();
        let mut b = meta("b", "/api/x", false, Method::Get, true, 20);
        b.scenario_id = "scn:s:other".into();
        let report = analyze_rule_conflicts("s", &[a, b], &[]);
        assert!(
            report.conflicts.is_empty(),
            "不同场景的规则永远不会同时命中"
        );

        // 同一场景内仍报冲突并标明场景
        let mut c = meta("c", "/api/x", false, Method::Get, true, 30);
        c.scenario_id = "scn:s:other".into();
        let report = analyze_rule_conflicts(
            "s",
            &[c, {
                let mut d = meta("d", "/api/x", false, Method::Get, true, 40);
                d.scenario_id = "scn:s:other".into();
                d
            }],
            &[],
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].scenario_id, "scn:s:other");
    }

    #[test]
    fn test_conditions_scope_and_flag() {
        let mut a = meta("a", "/api/x", false, Method::Get, true, 10);
        a.conditions = "{\"headers\":[{\"name\":\"X-Tenant\",\"op\":\"equals\",\"value\":\"A\"}],\"query\":[]}".into();
        let b = meta("b", "/api/x", false, Method::Get, true, 20);
        let report = analyze_rule_conflicts("s", &[a, b], &[]);
        assert!(report.conflicts.is_empty(), "条件不同不视为必然冲突");

        let mut a1 = meta("a1", "/api/x", false, Method::Get, true, 10);
        a1.conditions = "{\"query\":[{\"name\":\"v\",\"op\":\"exists\"}]}".into();
        let mut a2 = meta("a2", "/api/x", false, Method::Get, true, 20);
        a2.conditions = a1.conditions.clone();
        let report = analyze_rule_conflicts("s", &[a1, a2], &[]);
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0].conditional);
        assert!(report.conflicts[0].message.contains("满足条件时"));
    }

    #[test]
    fn test_regex_duplicate_winner_uses_tier_and_priority() {
        // A=GET t3, B=ALL t2, C=ALL t4：GET 请求下 GET 规则档位更高，A 必赢（即使 C 更新）
        let rules = vec![
            meta("a", r"/api/.*", true, Method::Get, true, 3),
            meta("b", r"/api/.*", true, Method::All, true, 2),
            meta("c", r"/api/.*", true, Method::All, true, 4),
        ];
        let report = analyze_rule_conflicts("s", &rules, &[]);
        let regex_conflicts: Vec<_> = report
            .conflicts
            .iter()
            .filter(|c| c.conflict_type == ConflictType::RegexDuplicate)
            .collect();
        assert_eq!(regex_conflicts.len(), 2);
        let get = regex_conflicts
            .iter()
            .find(|c| c.methods == vec![Method::Get])
            .unwrap();
        assert_eq!(get.win_rule_id.as_deref(), Some("a"), "GET 档位优先于 ALL");
        assert_eq!(get.rules.len(), 3);
        let others = regex_conflicts
            .iter()
            .find(|c| c.methods.len() == 6)
            .unwrap();
        assert_eq!(
            others.methods,
            vec![
                Method::Post,
                Method::Put,
                Method::Patch,
                Method::Delete,
                Method::Head,
                Method::Options
            ]
        );
        assert_eq!(others.win_rule_id.as_deref(), Some("c"));
        assert_eq!(others.rules.len(), 2);

        // priority 可以覆盖档位：ALL 规则 priority=5 时对 GET 也胜出
        let mut high = meta("high", r"/api/.*", true, Method::All, true, 1);
        high.priority = 5;
        let report = analyze_rule_conflicts(
            "s",
            &[meta("get", r"/api/.*", true, Method::Get, true, 9), high],
            &[],
        );
        let c = report
            .conflicts
            .iter()
            .find(|c| {
                c.conflict_type == ConflictType::RegexDuplicate && c.methods == vec![Method::Get]
            })
            .unwrap();
        assert_eq!(c.win_rule_id.as_deref(), Some("high"));
    }

    #[test]
    fn test_exact_shadows_regex_respects_full_rank() {
        // 精确规则 priority 高：Info 且精确为赢家
        let mut exact_high = meta("exact-high", "/api/x", false, Method::Get, true, 1);
        exact_high.priority = 10;
        let regex = meta("regex", r"/api/.*", true, Method::All, true, 2);
        let report = analyze_rule_conflicts("s", &[exact_high, regex], &[]);
        let shadows: Vec<_> = report
            .conflicts
            .iter()
            .filter(|c| c.conflict_type == ConflictType::ExactShadowsRegex)
            .collect();
        assert_eq!(shadows.len(), 1);
        assert_eq!(shadows[0].severity, ConflictSeverity::Info);
        assert_eq!(shadows[0].win_rule_id.as_deref(), Some("exact-high"));

        // 正则 priority 更高：运行时正则会赢，不应报“精确遮挡正则”
        let mut regex_high = meta("regex-high", r"/api/.*", true, Method::All, true, 2);
        regex_high.priority = 10;
        let exact_low = meta("exact-low", "/api/x", false, Method::Get, true, 9);
        let report = analyze_rule_conflicts("s", &[exact_low, regex_high], &[]);
        assert!(
            report
                .conflicts
                .iter()
                .all(|c| c.conflict_type != ConflictType::ExactShadowsRegex)
        );
    }

    #[test]
    fn test_exact_shadows_regex_uses_effective_exact_winner() {
        // exact GET(old) / exact GET(new) / regex；effective exact winner 为 new
        let rules = vec![
            meta("exact-old", "/api/x", false, Method::Get, true, 1),
            meta("exact-new", "/api/x", false, Method::Get, true, 9),
            meta("regex", r"/api/.*", true, Method::All, true, 2),
        ];
        let report = analyze_rule_conflicts("s", &rules, &[]);
        let shadows: Vec<_> = report
            .conflicts
            .iter()
            .filter(|c| c.conflict_type == ConflictType::ExactShadowsRegex)
            .collect();
        assert_eq!(shadows.len(), 1);
        assert_eq!(shadows[0].severity, ConflictSeverity::Info);
        assert_eq!(shadows[0].win_rule_id.as_deref(), Some("exact-new"));
        assert_eq!(shadows[0].methods, vec![Method::Get]);
        assert_eq!(shadows[0].rules[0].rule_id, "exact-new");

        // exact ALL 的 priority 更高时，ALL 规则是 GET 请求的有效精确赢家
        let mut exact_all_high = meta("exact-all-high", "/api/x", false, Method::All, true, 1);
        exact_all_high.priority = 5;
        let exact_get = meta("exact-get", "/api/x", false, Method::Get, true, 5);
        let regex = meta("regex2", r"/api/.*", true, Method::All, true, 2);
        let report = analyze_rule_conflicts("s", &[exact_all_high, exact_get, regex], &[]);
        let shadows: Vec<_> = report
            .conflicts
            .iter()
            .filter(|c| c.conflict_type == ConflictType::ExactShadowsRegex)
            .collect();
        assert_eq!(shadows.len(), 1);
        assert_eq!(shadows[0].win_rule_id.as_deref(), Some("exact-all-high"));
    }

    #[test]
    fn test_priority_overrides_created_at_winner() {
        // M1 显式 priority 优先于创建时间：旧规则若 priority 更高则成为赢家
        let mut old = meta("old", "/api/x", false, Method::Get, true, 10);
        old.priority = 5;
        let new = meta("new", "/api/x", false, Method::Get, true, 20);
        let report = analyze_rule_conflicts("s", &[old, new], &[]);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].win_rule_id.as_deref(), Some("old"));
    }

    #[test]
    fn test_full_url_exact_rule_shadows_regex() {
        let exact = meta("exact-query", "/api/x?id=1", false, Method::Get, true, 1);
        let regex = meta("regex", r"/api/.*", true, Method::Get, true, 2);
        let report = analyze_rule_conflicts("s", &[exact, regex], &[]);
        let shadows: Vec<_> = report
            .conflicts
            .iter()
            .filter(|c| c.conflict_type == ConflictType::ExactShadowsRegex)
            .collect();
        assert_eq!(shadows.len(), 1, "含 query 的精确规则也应提示遮挡正则");
        assert_eq!(shadows[0].win_rule_id.as_deref(), Some("exact-query"));
        assert_eq!(shadows[0].methods, vec![Method::Get]);
    }

    #[test]
    fn test_method_all_exact_vs_specific_not_conflict() {
        // C5：精确同 pattern 不同方法（GET vs ALL）按设计不算 C1 冲突
        let rules = vec![
            meta("all", "/api/x", false, Method::All, true, 1),
            meta("get", "/api/x", false, Method::Get, true, 2),
        ];
        let report = analyze_rule_conflicts("s", &rules, &[]);
        assert!(
            report
                .conflicts
                .iter()
                .all(|c| c.conflict_type != ConflictType::ExactDuplicate)
        );
    }

    #[test]
    fn test_all_duplicate_expands_methods_and_group_name() {
        let mut a = meta("a", "/api/x", false, Method::All, true, 1);
        a.group_id = Some("g1".into());
        a.name = Some("规则 A".into());
        let b = meta("b", "/api/x", false, Method::All, true, 2);
        let groups = vec![RuleGroup::new("g1".into(), "s".into(), Some("登录".into()))];
        let report = analyze_rule_conflicts("s", &[a, b], &groups);
        let c = &report.conflicts[0];
        assert_eq!(c.methods.len(), 7);
        let a_ref = c.rules.iter().find(|r| r.rule_id == "a").unwrap();
        assert_eq!(a_ref.label, "规则 A");
        assert_eq!(a_ref.group_name.as_deref(), Some("登录"));
    }
}

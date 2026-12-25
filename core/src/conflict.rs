//! 已启用规则冲突分析
//!
//! 纯函数：输入同一读事务取得的规则元数据与分组，输出结构化冲突报告。
//! 只分析已启用规则，与运行时匹配语义保持一致：
//! - 精确重复（C1）与正则同模式重复（C2）为 Error，必报；
//! - 精确规则遮挡正则规则（C4）为 Info，仅提示有效精确赢家；
//! - C3（不同正则语义重叠）留待运行时多命中检测，不在此静态推断。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::domain::{Method, RuleGroup};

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
    /// 按确定性优先级实际生效的规则 id
    pub win_rule_id: Option<String>,
}

/// 服务冲突报告
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConflictReport {
    pub service_id: String,
    pub conflicts: Vec<RuleConflict>,
}

const CONCRETE_METHODS: [Method; 4] = [Method::Get, Method::Post, Method::Put, Method::Delete];

/// 优先级：created_at 大者优先，tie 时 id 大者优先
fn cmp_priority(a: &RuleMeta, b: &RuleMeta) -> std::cmp::Ordering {
    b.created_at
        .cmp(&a.created_at)
        .then_with(|| b.id.cmp(&a.id))
}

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

/// 对同一参与集合构造冲突记录（参与者按优先级降序，首个为赢家）
fn build_conflict(
    conflict_type: ConflictType,
    severity: ConflictSeverity,
    message: String,
    methods: Vec<Method>,
    mut participants: Vec<&RuleMeta>,
    group_names: &HashMap<&str, Option<&str>>,
) -> RuleConflict {
    participants.sort_by(|a, b| cmp_priority(a, b));
    let win_rule_id = participants.first().map(|r| r.id.clone());
    let rules = participants
        .iter()
        .map(|r| rule_ref(r, group_names))
        .collect();
    RuleConflict {
        conflict_type,
        severity,
        message,
        methods,
        rules,
        win_rule_id,
    }
}

/// 分析服务内已启用规则的冲突
pub fn analyze_rule_conflicts(
    service_id: &str,
    rules: &[RuleMeta],
    groups: &[RuleGroup],
) -> ConflictReport {
    let group_names: HashMap<&str, Option<&str>> = groups
        .iter()
        .map(|g| (g.id.as_str(), g.name.as_deref()))
        .collect();
    let enabled: Vec<&RuleMeta> = rules.iter().filter(|r| r.enabled).collect();
    let mut conflicts = Vec::new();

    // C1：精确规则按 (url_pattern, method) 分组
    let mut exact_groups: BTreeMap<(String, String), Vec<&RuleMeta>> = BTreeMap::new();
    for rule in &enabled {
        if !rule.is_regex {
            exact_groups
                .entry((rule.url_pattern.clone(), rule.method.to_string()))
                .or_default()
                .push(rule);
        }
    }
    for ((_, _), mut group) in exact_groups {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| cmp_priority(a, b));
        let winner = group[0];
        let methods = if winner.method == Method::All {
            CONCRETE_METHODS.to_vec()
        } else {
            vec![winner.method]
        };
        let message = format!(
            "精确规则重复：{} {} 有 {} 条已启用规则，仅最新创建的「{}」生效",
            winner.method,
            winner.url_pattern,
            group.len(),
            label_of(winner)
        );
        conflicts.push(build_conflict(
            ConflictType::ExactDuplicate,
            ConflictSeverity::Error,
            message,
            methods,
            group,
            &group_names,
        ));
    }

    // C2：正则同模式；按具体方法求参与集合，相同集合合并 methods
    let mut regex_groups: BTreeMap<String, Vec<&RuleMeta>> = BTreeMap::new();
    for rule in &enabled {
        if rule.is_regex && Regex::new(&rule.url_pattern).is_ok() {
            regex_groups
                .entry(rule.url_pattern.clone())
                .or_default()
                .push(rule);
        }
    }
    for (pattern, group) in regex_groups {
        // 参与集合去重键：(按 id 排序的参与者 id) -> methods
        let mut sets: BTreeMap<Vec<String>, Vec<Method>> = BTreeMap::new();
        for m in CONCRETE_METHODS {
            let mut participants: Vec<&RuleMeta> = group
                .iter()
                .copied()
                .filter(|r| r.method == m || r.method == Method::All)
                .collect();
            if participants.len() < 2 {
                continue;
            }
            participants.sort_by(|a, b| cmp_priority(a, b));
            let mut key: Vec<String> = participants.iter().map(|r| r.id.clone()).collect();
            key.sort();
            sets.entry(key).or_default().push(m);
        }
        for (_, methods) in sets {
            // 同一集合内所有方法的参与集合相同，按第一个方法取回参与者即可
            let first_method = methods[0];
            let mut participants: Vec<&RuleMeta> = group
                .iter()
                .copied()
                .filter(|r| r.method == first_method || r.method == Method::All)
                .collect();
            participants.sort_by(|a, b| cmp_priority(a, b));
            let winner = participants[0];
            let message = format!(
                "正则规则重复：{} 对 {} 同时命中 {} 条已启用规则，仅最新创建的「{}」生效",
                pattern,
                methods_text(&methods),
                participants.len(),
                label_of(winner)
            );
            conflicts.push(build_conflict(
                ConflictType::RegexDuplicate,
                ConflictSeverity::Error,
                message,
                methods,
                participants,
                &group_names,
            ));
        }
    }

    // C4：有效精确规则遮挡正则规则（Info）；按 (E.id, R.id) 合并 methods
    let mut exact_winners: HashMap<(String, String), &RuleMeta> = HashMap::new();
    for rule in &enabled {
        if !rule.is_regex {
            let key = (rule.url_pattern.clone(), rule.method.to_string());
            match exact_winners.get(&key) {
                Some(existing) if cmp_priority(existing, rule).is_le() => {}
                _ => {
                    exact_winners.insert(key, rule);
                }
            }
        }
    }
    let exact_patterns: BTreeSet<String> = enabled
        .iter()
        .filter(|r| !r.is_regex && !r.url_pattern.contains('?'))
        .map(|r| r.url_pattern.clone())
        .collect();
    let mut shadow_methods: BTreeMap<(String, String), Vec<Method>> = BTreeMap::new();
    let mut shadow_refs: HashMap<(String, String), (&RuleMeta, &RuleMeta)> = HashMap::new();
    for regex_rule in &enabled {
        if !regex_rule.is_regex {
            continue;
        }
        let Ok(regex) = Regex::new(&regex_rule.url_pattern) else {
            continue;
        };
        for pattern in &exact_patterns {
            if !regex.is_match(pattern) {
                continue;
            }
            for m in CONCRETE_METHODS {
                if !regex_rule.method.matches(&m.to_string()) {
                    continue;
                }
                let exact = exact_winners
                    .get(&(pattern.clone(), m.to_string()))
                    .or_else(|| exact_winners.get(&(pattern.clone(), Method::All.to_string())));
                if let Some(exact_rule) = exact {
                    let key = (exact_rule.id.clone(), regex_rule.id.clone());
                    let entry = shadow_methods.entry(key.clone()).or_default();
                    if !entry.contains(&m) {
                        entry.push(m);
                    }
                    shadow_refs.entry(key).or_insert((exact_rule, regex_rule));
                }
            }
        }
    }
    for (key, mut methods) in shadow_methods {
        // 固定方法输出顺序
        methods.sort_by_key(|m| CONCRETE_METHODS.iter().position(|c| c == m).unwrap_or(0));
        let (exact_rule, regex_rule) = shadow_refs[&key];
        let message = format!(
            "精确规则「{}」会遮挡正则规则「{}」对 {} 的命中（精确匹配优先）",
            label_of(exact_rule),
            label_of(regex_rule),
            methods_text(&methods)
        );
        conflicts.push(build_conflict(
            ConflictType::ExactShadowsRegex,
            ConflictSeverity::Info,
            message,
            methods,
            vec![exact_rule, regex_rule],
            &group_names,
        ));
    }

    ConflictReport {
        service_id: service_id.to_string(),
        conflicts,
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
    }

    #[test]
    fn test_regex_duplicate_groups_by_participant_set() {
        // A=GET t3, B=ALL t2, C=ALL t4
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
        assert_eq!(get.win_rule_id.as_deref(), Some("c"));
        assert_eq!(get.rules.len(), 3);
        let others = regex_conflicts
            .iter()
            .find(|c| c.methods.len() == 3)
            .unwrap();
        assert_eq!(
            others.methods,
            vec![Method::Post, Method::Put, Method::Delete]
        );
        assert_eq!(others.win_rule_id.as_deref(), Some("c"));
        assert_eq!(others.rules.len(), 2);
    }

    #[test]
    fn test_exact_shadows_regex_uses_effective_winner() {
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
        assert_eq!(c.methods.len(), 4);
        let a_ref = c.rules.iter().find(|r| r.rule_id == "a").unwrap();
        assert_eq!(a_ref.label, "规则 A");
        assert_eq!(a_ref.group_name.as_deref(), Some("登录"));
    }
}

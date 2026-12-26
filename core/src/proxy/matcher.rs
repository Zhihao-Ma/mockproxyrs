// Copyright 2024 mazao
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! 确定性规则匹配（MAT-01~07）

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use regex::Regex;

use crate::domain::{ConditionOp, FieldCondition, Method, MockRule, RuleConditions, Scenario};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum MatchTier {
    ExactPathMethod = 1,
    ExactPathAll = 2,
    ExactFullUrlMethod = 3,
    ExactFullUrlAll = 4,
    RegexMethod = 5,
    RegexAll = 6,
}

impl MatchTier {
    pub fn reason(&self) -> &'static str {
        match self {
            MatchTier::ExactPathMethod => "EXACT_PATH_METHOD",
            MatchTier::ExactPathAll => "EXACT_PATH_ALL",
            MatchTier::ExactFullUrlMethod => "EXACT_FULL_URL_METHOD",
            MatchTier::ExactFullUrlAll => "EXACT_FULL_URL_ALL",
            MatchTier::RegexMethod => "REGEX_METHOD",
            MatchTier::RegexAll => "REGEX_ALL",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmatchedReason {
    NoRules,
    MethodNotMatched,
    PathNotMatched,
    ConditionsNotMatched,
    InvalidRegex,
    Unknown,
}

impl UnmatchedReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            UnmatchedReason::NoRules => "NO_RULES",
            UnmatchedReason::MethodNotMatched => "METHOD_NOT_MATCHED",
            UnmatchedReason::PathNotMatched => "PATH_NOT_MATCHED",
            UnmatchedReason::ConditionsNotMatched => "CONDITIONS_NOT_MATCHED",
            UnmatchedReason::InvalidRegex => "INVALID_REGEX",
            UnmatchedReason::Unknown => "UNKNOWN",
        }
    }
}

/// 同一请求形状下的规则全序（匹配器与冲突分析器共用，禁止各写一份）：
/// priority 降序 → 匹配档位升序 → created_at 降序（较新者优先）→ id 降序。
///
/// `Ord` 的“更小”即“更优先”。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchRankKey {
    pub priority: i32,
    pub tier: MatchTier,
    pub created_at: i64,
    pub id: String,
}

impl MatchRankKey {
    pub fn new(priority: i32, tier: MatchTier, created_at: i64, id: impl Into<String>) -> Self {
        Self {
            priority,
            tier,
            created_at,
            id: id.into(),
        }
    }
}

impl PartialOrd for MatchRankKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MatchRankKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| self.tier.cmp(&other.tier))
            .then_with(|| other.created_at.cmp(&self.created_at))
            .then_with(|| other.id.cmp(&self.id))
    }
}

/// 候选规则排序键：(全序键, rule, reason)
type BestCandidate = (MatchRankKey, Arc<MockRule>, &'static str);

#[derive(Debug, Clone)]
pub struct CompiledRule {
    pub rule: Arc<MockRule>,
    pub regex: Option<Regex>,
    pub invalid_regex: bool,
}

#[derive(Debug, Clone)]
pub enum MatchResult {
    Matched {
        rule: Arc<MockRule>,
        tier: MatchTier,
        match_reason: &'static str,
        scenario_id: String,
        scenario_name: String,
    },
    Unmatched {
        reason: UnmatchedReason,
        scenario_id: String,
        scenario_name: String,
    },
    ScenarioNotFound {
        name: String,
    },
}

impl MatchResult {
    pub fn matched_rule(&self) -> Option<&Arc<MockRule>> {
        match self {
            MatchResult::Matched { rule, .. } => Some(rule),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RuleSnapshot {
    pub service_id: String,
    pub revision: u64,
    pub active_scenario_id: String,
    pub scenarios: Vec<Scenario>,
    pub rules_by_scenario: HashMap<String, Vec<CompiledRule>>,
    pub invalid_regex_rule_ids: Vec<String>,
}

impl RuleSnapshot {
    pub fn build(
        service_id: &str,
        revision: u64,
        scenarios: Vec<Scenario>,
        rules: Vec<MockRule>,
    ) -> Self {
        let active = scenarios
            .iter()
            .find(|s| s.is_active)
            .or_else(|| scenarios.iter().find(|s| s.is_default))
            .map(|s| s.id.clone())
            .unwrap_or_else(|| Scenario::default_id(service_id));
        let mut rules_by_scenario: HashMap<String, Vec<CompiledRule>> = HashMap::new();
        let mut invalid_regex_rule_ids = Vec::new();
        for scenario in &scenarios {
            rules_by_scenario.entry(scenario.id.clone()).or_default();
        }
        for rule in rules {
            if !rule.enabled {
                continue;
            }
            let rule = Arc::new(rule);
            let (regex, invalid_regex) = if rule.is_regex {
                match Regex::new(&rule.url_pattern) {
                    Ok(re) => (Some(re), false),
                    Err(_) => {
                        invalid_regex_rule_ids.push(rule.id.clone());
                        (None, true)
                    }
                }
            } else {
                (None, false)
            };
            let compiled = CompiledRule {
                rule: rule.clone(),
                regex,
                invalid_regex,
            };
            rules_by_scenario
                .entry(rule.scenario_id.clone())
                .or_default()
                .push(compiled);
        }
        Self {
            service_id: service_id.to_string(),
            revision,
            active_scenario_id: active,
            scenarios,
            rules_by_scenario,
            invalid_regex_rule_ids,
        }
    }

    pub fn active_rules(&self) -> &[CompiledRule] {
        self.rules_by_scenario
            .get(&self.active_scenario_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn scenario_by_name(&self, name: &str) -> Option<&Scenario> {
        self.scenarios.iter().find(|s| s.name == name).or_else(|| {
            if name == "default" {
                self.scenarios.iter().find(|s| s.is_default)
            } else {
                None
            }
        })
    }

    pub fn scenario_by_id(&self, id: &str) -> Option<&Scenario> {
        self.scenarios.iter().find(|s| s.id == id)
    }

    /// 匹配请求；`scenario_override` 为控制头传入的场景名（P1，已由设置决定是否启用）
    pub fn match_request(
        &self,
        method: &str,
        url: &str,
        headers: &BTreeMap<String, Vec<String>>,
        query: &BTreeMap<String, Vec<String>>,
        scenario_override: Option<&str>,
    ) -> MatchResult {
        let selected: Option<&Scenario> = match scenario_override {
            Some(name) if !name.is_empty() => match self.scenario_by_name(name) {
                Some(s) => Some(s),
                None => {
                    return MatchResult::ScenarioNotFound {
                        name: name.to_string(),
                    };
                }
            },
            _ => self
                .scenario_by_id(&self.active_scenario_id)
                .or_else(|| self.scenarios.iter().find(|s| s.is_active))
                .or_else(|| self.scenarios.iter().find(|s| s.is_default)),
        };
        let (scenario_id, scenario_name) = match selected {
            Some(s) => (s.id.clone(), s.name.clone()),
            None => (self.active_scenario_id.clone(), "default".to_string()),
        };
        let rules = self
            .rules_by_scenario
            .get(&scenario_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if rules.is_empty() {
            return MatchResult::Unmatched {
                reason: UnmatchedReason::NoRules,
                scenario_id,
                scenario_name,
            };
        }
        let path = url.split('?').next().unwrap_or(url);
        let mut best: Option<BestCandidate> = None;
        let method_upper = method.to_ascii_uppercase();
        let mut conditions_failed = false;
        let mut path_method_candidate = false;
        let mut had_invalid_regex = false;

        for compiled in rules {
            if compiled.invalid_regex {
                had_invalid_regex = true;
                continue;
            }
            let rule = &compiled.rule;
            let base_tier = if rule.is_regex {
                let Some(regex) = &compiled.regex else {
                    had_invalid_regex = true;
                    continue;
                };
                if !regex.is_match(path) {
                    continue;
                }
                if rule.method == Method::All {
                    MatchTier::RegexAll
                } else {
                    MatchTier::RegexMethod
                }
            } else if rule.url_pattern == path {
                if rule.method == Method::All {
                    MatchTier::ExactPathAll
                } else {
                    MatchTier::ExactPathMethod
                }
            } else if rule.url_pattern.contains('?') && rule.url_pattern == url {
                if rule.method == Method::All {
                    MatchTier::ExactFullUrlAll
                } else {
                    MatchTier::ExactFullUrlMethod
                }
            } else {
                continue;
            };

            // 方法匹配
            let method_matches = rule.method.matches(&method_upper);
            if !method_matches {
                path_method_candidate = true;
                continue;
            }
            // 条件匹配
            if !conditions_match(&rule.conditions, headers, query) {
                conditions_failed = true;
                continue;
            }
            let rank =
                MatchRankKey::new(rule.priority, base_tier, rule.created_at, rule.id.clone());
            let better = match &best {
                None => true,
                Some((best_rank, _, _)) => rank < *best_rank,
            };
            if better {
                best = Some((rank, rule.clone(), base_tier.reason()));
            }
        }

        if let Some((rank, rule, reason)) = best {
            let tier = rank.tier;
            return MatchResult::Matched {
                rule,
                tier,
                match_reason: reason,
                scenario_id,
                scenario_name,
            };
        }
        let reason = if conditions_failed {
            UnmatchedReason::ConditionsNotMatched
        } else if path_method_candidate {
            UnmatchedReason::MethodNotMatched
        } else if had_invalid_regex {
            UnmatchedReason::InvalidRegex
        } else {
            UnmatchedReason::PathNotMatched
        };
        MatchResult::Unmatched {
            reason,
            scenario_id,
            scenario_name,
        }
    }
}

fn conditions_match(
    conditions: &RuleConditions,
    headers: &BTreeMap<String, Vec<String>>,
    query: &BTreeMap<String, Vec<String>>,
) -> bool {
    for c in &conditions.headers {
        if !field_condition_match(c, headers, true) {
            return false;
        }
    }
    for c in &conditions.query {
        if !field_condition_match(c, query, false) {
            return false;
        }
    }
    true
}

fn field_condition_match(
    condition: &FieldCondition,
    source: &BTreeMap<String, Vec<String>>,
    is_header: bool,
) -> bool {
    let name = if is_header {
        condition.name.to_ascii_lowercase()
    } else {
        condition.name.clone()
    };
    let values = source.get(&name);
    match condition.op {
        ConditionOp::Exists => values.is_some_and(|v| !v.is_empty()),
        ConditionOp::Equals => {
            let Some(expected) = &condition.value else {
                return false;
            };
            let Some(values) = values else {
                return false;
            };
            if is_header {
                let joined = values.join(", ");
                joined == *expected || values.iter().any(|v| v == expected)
            } else {
                values.iter().any(|v| v == expected)
            }
        }
    }
}

/// 兼容旧 API：直接根据规则列表构建（不含场景）
pub struct RuleMatcher;

impl RuleMatcher {
    pub fn build(rules: &HashMap<String, MockRule>) -> RuleSnapshot {
        let mut list: Vec<MockRule> = rules.values().cloned().collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        let service_id = list
            .first()
            .map(|r| r.service_id.clone())
            .unwrap_or_default();
        let scenario_id = list
            .first()
            .map(|r| r.scenario_id.clone())
            .unwrap_or_else(|| Scenario::default_id(&service_id));
        let scenario = Scenario {
            id: scenario_id.clone(),
            service_id: service_id.clone(),
            name: "default".into(),
            is_default: true,
            is_active: true,
            created_at_ms: 0,
            updated_at_ms: 0,
            rule_count: None,
            revision: 0,
        };
        RuleSnapshot::build(&service_id, 0, vec![scenario], list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MockResponseSpec, RuleMode};

    fn rule(id: &str, pattern: &str, is_regex: bool, method: Method, priority: i32) -> MockRule {
        let mut r = MockRule::new(
            id.into(),
            "s1".into(),
            Scenario::default_id("s1"),
            pattern.into(),
            is_regex,
            method,
            true,
            RuleMode::Mock,
            MockResponseSpec::default(),
        );
        r.priority = priority;
        r.created_at = 100;
        r
    }

    fn snapshot(rules: Vec<MockRule>) -> RuleSnapshot {
        let scenarios = vec![Scenario {
            id: Scenario::default_id("s1"),
            service_id: "s1".into(),
            name: "default".into(),
            is_default: true,
            is_active: true,
            created_at_ms: 0,
            updated_at_ms: 0,
            rule_count: None,
            revision: 1,
        }];
        RuleSnapshot::build("s1", 1, scenarios, rules)
    }

    #[test]
    fn test_exact_beats_regex_and_method_tiers() {
        let snap = snapshot(vec![
            rule("regex", r"/api/.*", true, Method::Get, 0),
            rule("all", "/api/users", false, Method::All, 0),
            rule("get", "/api/users", false, Method::Get, 0),
        ]);
        let headers = BTreeMap::new();
        let query = BTreeMap::new();
        let r = snap.match_request("GET", "/api/users", &headers, &query, None);
        match r {
            MatchResult::Matched {
                rule, match_reason, ..
            } => {
                assert_eq!(rule.id, "get");
                assert_eq!(match_reason, "EXACT_PATH_METHOD");
            }
            other => panic!("unexpected: {:?}", other),
        }
        let r = snap.match_request("POST", "/api/users", &headers, &query, None);
        match r {
            MatchResult::Matched {
                rule, match_reason, ..
            } => {
                assert_eq!(rule.id, "all");
                assert_eq!(match_reason, "EXACT_PATH_ALL");
            }
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn test_priority_overrides_tier() {
        let mut regex = rule("regex", r"/api/.*", true, Method::Get, 10);
        regex.priority = 10;
        let snap = snapshot(vec![
            regex,
            rule("exact", "/api/users", false, Method::Get, 0),
        ]);
        let r = snap.match_request(
            "GET",
            "/api/users",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
        );
        match r {
            MatchResult::Matched { rule, .. } => assert_eq!(rule.id, "regex"),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn test_unmatched_reasons() {
        let empty = snapshot(vec![]);
        let headers = BTreeMap::new();
        let query = BTreeMap::new();
        assert!(matches!(
            empty.match_request("GET", "/a", &headers, &query, None),
            MatchResult::Unmatched {
                reason: UnmatchedReason::NoRules,
                ..
            }
        ));
        let snap = snapshot(vec![rule("get", "/a", false, Method::Get, 0)]);
        assert!(matches!(
            snap.match_request("POST", "/a", &headers, &query, None),
            MatchResult::Unmatched {
                reason: UnmatchedReason::MethodNotMatched,
                ..
            }
        ));
        assert!(matches!(
            snap.match_request("GET", "/b", &headers, &query, None),
            MatchResult::Unmatched {
                reason: UnmatchedReason::PathNotMatched,
                ..
            }
        ));
    }

    #[test]
    fn test_conditions_and_query() {
        let mut r = rule("c", "/a", false, Method::Get, 0);
        r.conditions.headers.push(FieldCondition {
            name: "X-Tenant".into(),
            op: ConditionOp::Equals,
            value: Some("t1".into()),
        });
        r.conditions.query.push(FieldCondition {
            name: "v".into(),
            op: ConditionOp::Exists,
            value: None,
        });
        let snap = snapshot(vec![r]);
        let mut headers = BTreeMap::new();
        headers.insert("x-tenant".into(), vec!["t1".into()]);
        let mut query = BTreeMap::new();
        query.insert("v".into(), vec!["1".into()]);
        assert!(matches!(
            snap.match_request("GET", "/a", &headers, &query, None),
            MatchResult::Matched { .. }
        ));
        headers.insert("x-tenant".into(), vec!["t2".into()]);
        assert!(matches!(
            snap.match_request("GET", "/a", &headers, &query, None),
            MatchResult::Unmatched {
                reason: UnmatchedReason::ConditionsNotMatched,
                ..
            }
        ));
    }

    #[test]
    fn test_invalid_regex_does_not_crash() {
        let snap = snapshot(vec![rule("bad", "([a-z", true, Method::Get, 0)]);
        assert!(matches!(
            snap.match_request("GET", "/a", &BTreeMap::new(), &BTreeMap::new(), None),
            MatchResult::Unmatched {
                reason: UnmatchedReason::InvalidRegex,
                ..
            }
        ));
    }

    #[test]
    fn test_scenario_override_not_found() {
        let snap = snapshot(vec![]);
        assert!(matches!(
            snap.match_request(
                "GET",
                "/a",
                &BTreeMap::new(),
                &BTreeMap::new(),
                Some("missing")
            ),
            MatchResult::ScenarioNotFound { .. }
        ));
    }

    #[test]
    fn test_exact_duplicate_newest_created_at_wins() {
        let mut old = rule("rule-old", "/api/users", false, Method::Get, 0);
        old.created_at = 100;
        let mut new = rule("rule-new", "/api/users", false, Method::Get, 0);
        new.created_at = 200;
        let snap = snapshot(vec![old, new]);
        let headers = BTreeMap::new();
        let query = BTreeMap::new();
        match snap.match_request("GET", "/api/users", &headers, &query, None) {
            MatchResult::Matched { rule, .. } => assert_eq!(rule.id, "rule-new"),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn test_regex_overlap_newest_wins_and_priority_overrides() {
        let mut a = rule("rule-a", r"/api/.*", true, Method::Get, 0);
        a.created_at = 100;
        let mut b = rule("rule-b", r"/api/users", true, Method::Get, 0);
        b.created_at = 200;
        let mut p = rule("rule-p", r"/api/.*", true, Method::Get, 5);
        p.created_at = 50;
        let snap = snapshot(vec![a, b, p]);
        let headers = BTreeMap::new();
        let query = BTreeMap::new();
        match snap.match_request("GET", "/api/users", &headers, &query, None) {
            MatchResult::Matched { rule, .. } => assert_eq!(rule.id, "rule-p"),
            other => panic!("unexpected: {:?}", other),
        }
        // 同优先级时较新者（created_at 大）胜
        let mut snap2 = snapshot(vec![
            {
                let mut r = rule("older", r"/api/.*", true, Method::Get, 0);
                r.created_at = 100;
                r
            },
            {
                let mut r = rule("newer", r"/api/users", true, Method::Get, 0);
                r.created_at = 200;
                r
            },
        ]);
        let _ = &mut snap2;
        match snap2.match_request("GET", "/api/users", &headers, &query, None) {
            MatchResult::Matched { rule, .. } => assert_eq!(rule.id, "newer"),
            other => panic!("unexpected: {:?}", other),
        }
    }
}

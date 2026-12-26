//! 数据仓库模块
//!
//! 提供数据持久化接口和 SQLite 实现。
//!
//! # 主要组件
//!
//! - [`MockRepository`] - 数据仓库 trait，覆盖服务/规则/场景/事件/设置/Profile/Nacos
//! - [`SqliteRepository`] - SQLite 实现

mod migrations;
mod sqlite;

use std::collections::BTreeMap;

use async_trait::async_trait;
pub use sqlite::SqliteRepository;

use crate::conflict::RuleMeta;
use crate::domain::{
    BankProfile, EventFilter, EventPage, EventQuery, KeyRefMeta, MockResponseVariant, MockRule,
    MockService, NacosConnection, RequestEvent, RuleGroup, RuleGroupSummary, Scenario,
};
use crate::error::Result;

/// Mock 数据仓库 trait
#[async_trait]
pub trait MockRepository: Send + Sync {
    // ---------- 服务 ----------
    async fn list_services(&self) -> Result<Vec<MockService>>;
    async fn get_service(&self, id: &str) -> Result<Option<MockService>>;
    async fn get_service_by_key(&self, key: &str) -> Result<Option<MockService>>;
    /// 新增或更新服务；返回写入后的服务（更新时 revision+1）。新增服务同时创建默认场景。
    async fn save_service(&self, service: &MockService) -> Result<MockService>;
    async fn delete_service(&self, id: &str) -> Result<()>;

    // ---------- 规则 / 变体 ----------
    async fn list_rules(&self, service_id: &str) -> Result<Vec<MockRule>>;
    async fn list_rules_scenario(
        &self,
        service_id: &str,
        scenario_id: &str,
    ) -> Result<Vec<MockRule>>;
    async fn get_rule(&self, id: &str) -> Result<Option<MockRule>>;
    /// 保存规则；同一事务内递增所属服务 revision 并返回新 revision。
    async fn save_rule(&self, rule: &MockRule) -> Result<u64>;
    async fn delete_rule(&self, id: &str) -> Result<u64>;
    /// 删除服务内全部规则（保留分组），返回被删除规则 id
    async fn delete_rules_by_service(&self, service_id: &str) -> Result<Vec<String>>;

    // ---------- 规则分组 ----------
    /// 服务内全部分组摘要（含规则/启用计数），按创建时间倒序
    async fn list_rule_groups(&self, service_id: &str) -> Result<Vec<RuleGroupSummary>>;
    async fn get_rule_group(&self, id: &str) -> Result<Option<RuleGroup>>;
    async fn get_rule_group_summary(&self, id: &str) -> Result<Option<RuleGroupSummary>>;
    /// 创建分组（分配单调 createdAt）并返回摘要
    async fn create_rule_group(&self, group: &RuleGroup) -> Result<RuleGroupSummary>;
    /// 重命名分组；name 为 None/空串表示未命名；不存在返回 NotFound
    async fn rename_rule_group(&self, id: &str, name: Option<&str>) -> Result<RuleGroupSummary>;
    /// 删除分组：返回 (serviceId, ruleIds, revision)；deleteRules=true 连规则一并删除，
    /// 否则组内规则移入未分组（规则本身保留）
    async fn delete_rule_group(
        &self,
        id: &str,
        delete_rules: bool,
    ) -> Result<(String, Vec<String>, u64)>;
    /// 修改规则归属分组（只写 group_id）；返回 (serviceId, revision)
    async fn set_rule_group(&self, rule_id: &str, group_id: Option<&str>) -> Result<(String, u64)>;
    /// 批量启用/禁用分组内全部规则，返回 (serviceId, ruleIds, revision)
    async fn set_rules_enabled_by_group(
        &self,
        group_id: &str,
        enabled: bool,
    ) -> Result<(String, Vec<String>, u64)>;
    /// 批量启用/禁用服务内全部规则，返回 (ruleIds, revision)
    async fn set_rules_enabled_by_service(
        &self,
        service_id: &str,
        enabled: bool,
    ) -> Result<(Vec<String>, u64)>;
    /// 同一读事务取得冲突分析所需的规则元数据与分组
    async fn conflict_snapshot(&self, service_id: &str) -> Result<(Vec<RuleMeta>, Vec<RuleGroup>)>;
    async fn add_variant(&self, variant: &MockResponseVariant) -> Result<u64>;
    async fn get_variant(&self, id: &str) -> Result<Option<MockResponseVariant>>;
    async fn update_variant(&self, variant: &MockResponseVariant) -> Result<u64>;
    async fn rename_variant(&self, id: &str, name: &str) -> Result<u64>;
    async fn delete_variant(&self, id: &str) -> Result<u64>;
    async fn set_selected_variant(&self, rule_id: &str, variant_id: Option<&str>) -> Result<u64>;

    // ---------- 场景 ----------
    async fn list_scenarios(&self, service_id: &str) -> Result<Vec<Scenario>>;
    async fn get_scenario(&self, id: &str) -> Result<Option<Scenario>>;
    async fn get_active_scenario(&self, service_id: &str) -> Result<Option<Scenario>>;
    async fn save_scenario(&self, scenario: &Scenario) -> Result<u64>;
    async fn set_active_scenario(&self, service_id: &str, scenario_id: &str) -> Result<u64>;
    async fn delete_scenario(&self, id: &str) -> Result<u64>;
    async fn count_rules_in_scenario(&self, scenario_id: &str) -> Result<usize>;
    async fn move_rules_to_scenario(
        &self,
        from_scenario_id: &str,
        to_scenario_id: &str,
    ) -> Result<u64>;

    // ---------- 设置 ----------
    async fn get_setting(&self, key: &str) -> Result<Option<String>>;
    async fn set_setting(&self, key: &str, value: &str) -> Result<()>;
    async fn list_settings(&self) -> Result<BTreeMap<String, String>>;

    // ---------- 事件 ----------
    async fn insert_events(&self, events: &[RequestEvent]) -> Result<()>;
    async fn query_events(&self, query: &EventQuery) -> Result<EventPage>;
    async fn count_events(&self, filter: &EventFilter) -> Result<u64>;
    async fn clear_events(&self, filter: &EventFilter) -> Result<u64>;
    async fn purge_events(&self, cutoff_ms: i64, max_count: u64) -> Result<u64>;
    async fn get_event(&self, id: &str) -> Result<Option<RequestEvent>>;

    // ---------- Nacos 连接 ----------
    async fn list_nacos_connections(&self) -> Result<Vec<NacosConnection>>;
    async fn get_nacos_connection(&self, id: &str) -> Result<Option<NacosConnection>>;
    async fn save_nacos_connection(&self, conn: &NacosConnection) -> Result<()>;
    async fn delete_nacos_connection(&self, id: &str) -> Result<()>;

    // ---------- Profile / KeyRef ----------
    async fn list_profiles(&self) -> Result<Vec<BankProfile>>;
    async fn get_profile(&self, id: &str) -> Result<Option<BankProfile>>;
    async fn save_profile(&self, profile: &BankProfile) -> Result<()>;
    async fn delete_profile(&self, id: &str) -> Result<()>;
    async fn list_key_refs(&self, profile_id: &str) -> Result<Vec<KeyRefMeta>>;
    async fn get_key_ref(&self, id: &str) -> Result<Option<KeyRefMeta>>;
    async fn get_key_ref_by_name(&self, profile_id: &str, name: &str)
    -> Result<Option<KeyRefMeta>>;
    async fn save_key_ref(&self, key: &KeyRefMeta, create_only: bool) -> Result<()>;
    async fn delete_key_ref(&self, id: &str) -> Result<()>;
    async fn services_using_profile(&self, profile_id: &str) -> Result<Vec<String>>;

    // ---------- 密钥存储 ----------
    async fn put_secret(&self, secret_ref: &str, value: &[u8]) -> Result<()>;
    async fn get_secret(&self, secret_ref: &str) -> Result<Option<Vec<u8>>>;
    async fn delete_secret(&self, secret_ref: &str) -> Result<()>;

    // ---------- 导入批量事务 ----------
    /// 单事务应用导入数据，返回受影响 service id 列表
    async fn apply_import_batch(&self, batch: &ImportBatch) -> Result<Vec<String>>;
}

#[derive(Debug, Clone)]
pub struct ImportScenarioData {
    pub scenario: Scenario,
    pub rules: Vec<ImportRuleData>,
}

#[derive(Debug, Clone)]
pub struct ImportRuleData {
    pub rule: MockRule,
    pub variants: Vec<MockResponseVariant>,
    pub selected_variant_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImportServiceData {
    pub service: MockService,
    pub scenarios: Vec<ImportScenarioData>,
}

/// 导入事务批次（所有 id/reference 已解析为内部 id）
#[derive(Debug, Clone, Default)]
pub struct ImportBatch {
    pub profiles: Vec<BankProfile>,
    pub key_refs: Vec<KeyRefMeta>,
    pub nacos_connections: Vec<NacosConnection>,
    pub services: Vec<ImportServiceData>,
    pub delete_rule_ids: Vec<String>,
    pub delete_variant_ids: Vec<String>,
}

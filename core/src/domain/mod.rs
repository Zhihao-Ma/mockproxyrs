//! 领域模型模块
//!
//! 定义核心业务实体，包括 Mock 服务、规则、事件等。

mod event;
mod nacos;
mod profile;
mod proxy_config;
mod response;
mod rule;
pub mod service;
mod settings;

pub use event::{
    EVENT_SCHEMA_VERSION, EventDirection, EventFilter, EventPage, EventQuery, EventStats,
    RequestEvent,
};
pub use nacos::{
    NacosAuthMode, NacosConnection, NacosConnectionView, NacosEnvironment, NacosInstance,
    NacosRegistrationState, NacosStatusView, NacosTestResult, RegisterTarget,
};
pub use profile::{BankProfile, CallbackTemplate, CallbackTrigger, KeyRefMeta, KeyType};
pub use proxy_config::ForwardProxyConfig;
pub use response::{
    BodyEncoding, Charset, HeaderEntry, MockResponseSpec, MockResponseVariant, ResponseKind,
};
pub use rule::{
    ConditionOp, CreateRuleInput, FaultConfig, FieldCondition, Method, MockRule, RuleConditions,
    RuleGroup, RuleGroupDeleteResult, RuleGroupSummary, RuleMode, RulePatch, RuleSource, Scenario,
    ScenarioDeletePolicy, ScenarioDeletePreview, normalize_group_name,
};
pub use service::{
    MockService, MockServiceDetail, NacosRegisterConfig, RedactionConfig, ServiceState,
    UpstreamConfig, default_service_key, now_ms,
};
pub use settings::{
    AppSettingsView, BodyRedactionKind, BodyRedactionRule, DEFAULT_MCP_PORT,
    DEFAULT_SENSITIVE_HEADERS, LimitsSettings, RedactionSettings, ScenarioOverrideSettings,
};

/// 旧称兼容别名（文档/测试沿用）
pub type ResponseEvent = RequestEvent;

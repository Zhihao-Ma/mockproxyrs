//! 规则分组、批量启停与冲突分析命令（合并自 v0.5.0 单实例/规则分组/冲突校验）

use tauri::State;

use mockproxyrs_core::conflict::ConflictReport;
use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::domain::{MockRule, RuleGroupDeleteResult, RuleGroupSummary};

use crate::state::AppState;

#[tauri::command]
pub async fn list_rule_groups(
    state: State<'_, AppState>,
    service_id: String,
) -> Result<Vec<RuleGroupSummary>, ControlError> {
    state.control()?.list_rule_groups(&service_id).await
}

#[tauri::command]
pub async fn add_rule_group(
    state: State<'_, AppState>,
    service_id: String,
    name: Option<String>,
) -> Result<RuleGroupSummary, ControlError> {
    state.control()?.create_rule_group(&service_id, name).await
}

#[tauri::command]
pub async fn rename_rule_group(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
) -> Result<RuleGroupSummary, ControlError> {
    state.control()?.rename_rule_group(&id, name).await
}

#[tauri::command]
pub async fn delete_rule_group(
    state: State<'_, AppState>,
    id: String,
    delete_rules: Option<bool>,
) -> Result<RuleGroupDeleteResult, ControlError> {
    state
        .control()?
        .delete_rule_group(&id, delete_rules.unwrap_or(false))
        .await
}

#[tauri::command]
pub async fn set_rule_group(
    state: State<'_, AppState>,
    rule_id: String,
    group_id: Option<String>,
) -> Result<serde_json::Value, ControlError> {
    let rule = state.control()?.set_rule_group(&rule_id, group_id).await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn set_group_rules_enabled(
    state: State<'_, AppState>,
    group_id: String,
    enabled: bool,
) -> Result<Vec<String>, ControlError> {
    state
        .control()?
        .set_group_rules_enabled(&group_id, enabled)
        .await
}

#[tauri::command]
pub async fn set_all_rules_enabled(
    state: State<'_, AppState>,
    service_id: String,
    enabled: bool,
) -> Result<Vec<String>, ControlError> {
    state
        .control()?
        .set_service_rules_enabled(&service_id, enabled)
        .await
}

#[tauri::command]
pub async fn analyze_rule_conflicts(
    state: State<'_, AppState>,
    service_id: String,
) -> Result<ConflictReport, ControlError> {
    state.control()?.analyze_rule_conflicts(&service_id).await
}

/// 兼容旧调试引用：MockRule 类型的 DTO 序列化入口（与 rules.rs 保持一致）
#[allow(dead_code)]
fn _rule_json(rule: &MockRule) -> serde_json::Value {
    rule.to_dto_json()
}

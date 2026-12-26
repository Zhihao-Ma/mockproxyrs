//! 规则、响应变体与脚本校验命令

use serde_json::Value;
use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::{AddVariantInput, UpdateVariantInput};
use mockproxyrs_core::domain::{FaultConfig, MockResponseSpec, MockRule};

use crate::commands::parse::parse_rule_fields;
use crate::state::AppState;

#[tauri::command]
pub async fn list_rules(
    state: State<'_, AppState>,
    service_id: String,
) -> Result<Vec<Value>, ControlError> {
    let rules = state.control()?.list_rules(&service_id).await?;
    Ok(rules.iter().map(|r| r.to_dto_json()).collect())
}

#[tauri::command]
pub async fn get_rule(state: State<'_, AppState>, id: String) -> Result<Value, ControlError> {
    let rule = state.control()?.get_rule(&id).await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn create_rule(
    state: State<'_, AppState>,
    service_id: String,
    params: Value,
) -> Result<Value, ControlError> {
    let fields = parse_rule_fields(&params)?;
    let rule = state.control()?.create_rule(&service_id, fields).await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn update_rule(
    state: State<'_, AppState>,
    id: String,
    params: Value,
) -> Result<Value, ControlError> {
    let fields = parse_rule_fields(&params)?;
    let rule = state.control()?.update_rule(&id, fields).await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn set_rule_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
    expected_revision: Option<u64>,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .set_rule_enabled(&id, enabled, expected_revision)
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn set_rule_mode(
    state: State<'_, AppState>,
    id: String,
    mode: String,
    expected_revision: Option<u64>,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .set_rule_mode(&id, &mode, expected_revision)
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn set_rule_fault(
    state: State<'_, AppState>,
    id: String,
    fault: Option<FaultConfig>,
    expected_revision: Option<u64>,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .set_rule_fault(&id, fault, expected_revision)
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn delete_rule(
    state: State<'_, AppState>,
    id: String,
    expected_revision: Option<u64>,
) -> Result<(), ControlError> {
    state.control()?.delete_rule(&id, expected_revision).await
}

#[tauri::command]
pub async fn list_response_variants(
    state: State<'_, AppState>,
    rule_id: String,
) -> Result<Value, ControlError> {
    let rule = state.control()?.list_response_variants(&rule_id).await?;
    Ok(variants_json(&rule))
}

fn variants_json(rule: &MockRule) -> Value {
    let items: Vec<Value> = rule
        .response_variants
        .iter()
        .enumerate()
        .map(|(pos, v)| {
            serde_json::json!({
                "id": v.id,
                "ruleId": v.rule_id,
                "name": v.name,
                "position": pos,
                "response": v.response,
                "kind": v.response.kind.to_string(),
                "content": v.response.body,
                "revision": rule.revision,
            })
        })
        .collect();
    Value::Array(items)
}

#[tauri::command]
pub async fn add_response_variant(
    state: State<'_, AppState>,
    rule_id: String,
    name: String,
    response: Option<MockResponseSpec>,
    kind: Option<String>,
    content: Option<String>,
    activate: Option<bool>,
    expected_revision: Option<u64>,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .add_response_variant(AddVariantInput {
            rule_id,
            name,
            response,
            kind,
            content,
            activate: activate.unwrap_or(true),
            expected_revision,
        })
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn update_response_variant(
    state: State<'_, AppState>,
    variant_id: String,
    rule_id: Option<String>,
    name: Option<String>,
    response: Option<MockResponseSpec>,
    kind: Option<String>,
    content: Option<String>,
    expected_revision: Option<u64>,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .update_response_variant(UpdateVariantInput {
            rule_id,
            response_variant_id: variant_id,
            name,
            response,
            kind,
            content,
            expected_revision,
        })
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn rename_response_variant(
    state: State<'_, AppState>,
    rule_id: String,
    variant_id: String,
    name: String,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .update_response_variant(UpdateVariantInput {
            rule_id: Some(rule_id),
            response_variant_id: variant_id,
            name: Some(name),
            response: None,
            kind: None,
            content: None,
            expected_revision: None,
        })
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn select_response_variant(
    state: State<'_, AppState>,
    rule_id: String,
    variant_id: Option<String>,
    expected_revision: Option<u64>,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .select_response_variant(&rule_id, variant_id.as_deref(), expected_revision)
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn delete_response_variant(
    state: State<'_, AppState>,
    variant_id: String,
    rule_id: Option<String>,
    expected_revision: Option<u64>,
) -> Result<Value, ControlError> {
    let _ = rule_id;
    let rule = state
        .control()?
        .delete_response_variant(&variant_id, expected_revision)
        .await?;
    Ok(rule.to_dto_json())
}

// ==================== 旧名兼容包装 ====================

#[tauri::command]
pub async fn add_rule(state: State<'_, AppState>, params: Value) -> Result<String, ControlError> {
    let service_id = params
        .get("serviceId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ControlError::field("serviceId", "serviceId is required"))?
        .to_string();
    let fields = parse_rule_fields(&params)?;
    let rule = state.control()?.create_rule(&service_id, fields).await?;
    Ok(rule.id)
}

#[tauri::command]
pub async fn add_variant(
    state: State<'_, AppState>,
    rule_id: String,
    name: String,
    mock_response: String,
    kind: Option<String>,
    activate: Option<bool>,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .add_response_variant(AddVariantInput {
            rule_id,
            name,
            response: None,
            kind,
            content: Some(mock_response),
            activate: activate.unwrap_or(true),
            expected_revision: None,
        })
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn rename_variant(
    state: State<'_, AppState>,
    rule_id: String,
    variant_id: String,
    name: String,
) -> Result<Value, ControlError> {
    rename_response_variant(state, rule_id, variant_id, name).await
}

#[tauri::command]
pub async fn update_variant(
    state: State<'_, AppState>,
    rule_id: String,
    variant_id: String,
    kind: String,
    mock_response: String,
) -> Result<Value, ControlError> {
    let rule = state
        .control()?
        .update_response_variant(UpdateVariantInput {
            rule_id: Some(rule_id),
            response_variant_id: variant_id,
            name: None,
            response: None,
            kind: Some(kind),
            content: Some(mock_response),
            expected_revision: None,
        })
        .await?;
    Ok(rule.to_dto_json())
}

#[tauri::command]
pub async fn select_variant(
    state: State<'_, AppState>,
    rule_id: String,
    variant_id: Option<String>,
) -> Result<Value, ControlError> {
    select_response_variant(state, rule_id, variant_id, None).await
}

#[tauri::command]
pub async fn delete_variant(
    state: State<'_, AppState>,
    rule_id: String,
    variant_id: String,
) -> Result<Value, ControlError> {
    delete_response_variant(state, variant_id, Some(rule_id), None).await
}

/// 校验 JS 脚本语法（仅诊断，不影响保存）
#[tauri::command]
pub async fn validate_script(script: String) -> Result<(), String> {
    let engine = mockproxyrs_core::mock::ScriptEngine::new().map_err(|e| e.to_string())?;
    engine.validate(&script).map_err(|e| e.to_string())
}

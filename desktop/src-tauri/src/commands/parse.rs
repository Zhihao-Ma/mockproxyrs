//! Tauri 命令参数 JSON 解析（camelCase 输入 ↔ RuleFields）

use serde_json::Value;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::RuleFields;
use mockproxyrs_core::domain::{FaultConfig, MockResponseSpec, RuleConditions};

pub fn opt_str(v: &Value, key: &str) -> Result<Option<String>, ControlError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(ControlError::field(
            key,
            format!("{} must be a string", key),
        )),
    }
}

pub fn opt_bool(v: &Value, key: &str) -> Result<Option<bool>, ControlError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(ControlError::field(
            key,
            format!("{} must be a boolean", key),
        )),
    }
}

pub fn opt_i64(v: &Value, key: &str) -> Result<Option<i64>, ControlError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| ControlError::field(key, format!("{} must be an integer", key))),
        Some(_) => Err(ControlError::field(
            key,
            format!("{} must be an integer", key),
        )),
    }
}

pub fn opt_u64(v: &Value, key: &str) -> Result<Option<u64>, ControlError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_u64().map(Some).ok_or_else(|| {
            ControlError::field(key, format!("{} must be a non-negative integer", key))
        }),
        Some(_) => Err(ControlError::field(
            key,
            format!("{} must be a non-negative integer", key),
        )),
    }
}

fn typed<T: serde::de::DeserializeOwned>(v: &Value, key: &str) -> Result<T, ControlError> {
    serde_json::from_value(v.clone())
        .map_err(|e| ControlError::field(key, format!("invalid {}: {}", key, e)))
}

/// 解析 create_rule / update_rule 的 camelCase 参数体
pub fn parse_rule_fields(v: &Value) -> Result<RuleFields, ControlError> {
    let mut fields = RuleFields {
        scenario_id: opt_str(v, "scenarioId")?,
        scenario_name: opt_str(v, "scenarioName")?,
        group_id: opt_str(v, "groupId")?,
        expected_revision: opt_u64(v, "expectedRevision")?,
        ..Default::default()
    };
    if v.get("name").is_some() {
        fields.name = Some(
            opt_str(v, "name")?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        );
    }
    fields.url_pattern = opt_str(v, "urlPattern")?;
    fields.is_regex = opt_bool(v, "isRegex")?;
    fields.method = opt_str(v, "method")?;
    fields.enabled = opt_bool(v, "enabled")?;
    fields.priority = opt_i64(v, "priority")?.map(|n| n as i32);
    if v.get("delayMs").is_some() {
        fields.delay_ms = Some(opt_u64(v, "delayMs")?);
    }
    if let Some(c) = v.get("conditions") {
        if c.is_null() {
            fields.conditions = Some(RuleConditions::default());
        } else {
            fields.conditions = Some(typed::<RuleConditions>(c, "conditions")?);
        }
    }
    if let Some(f) = v.get("fault") {
        if f.is_null() {
            fields.fault = Some(None);
        } else {
            fields.fault = Some(Some(typed::<FaultConfig>(f, "fault")?));
        }
    }
    if let Some(r) = v.get("response") {
        if !r.is_null() {
            fields.response = Some(typed::<MockResponseSpec>(r, "response")?);
        }
    }
    fields.mock_response = opt_str(v, "mockResponse")?;
    fields.use_script = opt_bool(v, "useScript")?;
    fields.mode = opt_str(v, "mode")?;
    fields.source = opt_str(v, "source")?;
    Ok(fields)
}

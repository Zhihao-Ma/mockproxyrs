//! 事件查询/计数/清空/导出/转规则命令

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::{EventToRuleInput, RuleConversionPreview};
use mockproxyrs_core::domain::{EventFilter, EventPage, EventQuery, RequestEvent};
use mockproxyrs_core::event::EventExport;

use crate::state::AppState;

#[tauri::command]
pub async fn query_events(
    state: State<'_, AppState>,
    query: EventQuery,
) -> Result<EventPage, ControlError> {
    state.control()?.query_events(query).await
}

#[tauri::command]
pub async fn count_events(
    state: State<'_, AppState>,
    filter: EventFilter,
) -> Result<u64, ControlError> {
    state.control()?.count_events(filter).await
}

#[tauri::command]
pub async fn get_event(
    state: State<'_, AppState>,
    id: String,
) -> Result<RequestEvent, ControlError> {
    state.control()?.get_event(&id).await
}

#[tauri::command]
pub async fn clear_events(
    state: State<'_, AppState>,
    filter: Option<EventFilter>,
    all: Option<bool>,
) -> Result<u64, ControlError> {
    let filter = filter.unwrap_or_default();
    if all != Some(true) {
        let is_empty = filter.service_id.is_none()
            && filter.rule_id.is_none()
            && filter.mode.is_none()
            && filter.status.is_none()
            && filter.is_recording.is_none()
            && filter.direction.is_none()
            && filter.unmatched_reason.is_none()
            && filter.from_ms.is_none()
            && filter.to_ms.is_none();
        if is_empty {
            return Err(ControlError::validation(
                "clear_events requires all=true or at least one filter",
                None,
            ));
        }
    }
    state.control()?.clear_events(filter).await
}

#[tauri::command]
pub async fn export_events(
    state: State<'_, AppState>,
    filter: Option<EventFilter>,
    limit: Option<u32>,
    cursor: Option<String>,
) -> Result<EventExport, ControlError> {
    state
        .control()?
        .export_events(filter.unwrap_or_default(), limit, cursor)
        .await
}

#[tauri::command]
pub async fn event_to_rule(
    state: State<'_, AppState>,
    input: EventToRuleInput,
) -> Result<RuleConversionPreview, ControlError> {
    state.control()?.event_to_rule(input).await
}

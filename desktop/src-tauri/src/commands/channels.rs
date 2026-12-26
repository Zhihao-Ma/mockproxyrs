//! 事件/变更 Channel 订阅

use serde_json::{json, Value};
use tauri::{ipc::Channel, State};
use tokio::sync::broadcast::error::RecvError;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::domain::RequestEvent;
use mockproxyrs_core::event::ChangeEvent;

use crate::state::AppState;

fn change_event_to_value(event: &ChangeEvent) -> Value {
    match event {
        ChangeEvent::RuleUpdated { rule, revision } => json!({
            "type": "ruleUpdated",
            "rule": rule.to_dto_json(),
            "revision": revision,
        }),
        ChangeEvent::RuleDeleted {
            rule_id,
            service_id,
            revision,
        } => json!({
            "type": "ruleDeleted",
            "ruleId": rule_id,
            "serviceId": service_id,
            "revision": revision,
        }),
        other => serde_json::to_value(other).unwrap_or(Value::Null),
    }
}

/// 创建响应事件通道（网络监控页）；事件数据来自 EventService broadcast
#[tauri::command]
pub async fn create_channel(
    state: State<'_, AppState>,
    on_event: Channel<RequestEvent>,
) -> Result<(), ControlError> {
    let control = state.control()?;
    let mut rx = control.events.subscribe();
    if let Some(handle) = state.event_task.lock().unwrap().take() {
        handle.abort();
    }
    *state.event_channel.write().await = Some(on_event);
    let channel_slot = state.event_channel.clone();
    let handle = tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let guard = channel_slot.read().await;
                    let Some(ch) = guard.as_ref() else { continue };
                    if ch.send(event).is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
    *state.event_task.lock().unwrap() = Some(handle);
    Ok(())
}

/// 销毁响应事件通道
#[tauri::command]
pub async fn destroy_channel(state: State<'_, AppState>) -> Result<(), ControlError> {
    if let Some(handle) = state.event_task.lock().unwrap().take() {
        handle.abort();
    }
    *state.event_channel.write().await = None;
    Ok(())
}

/// 订阅规则/场景/服务状态变更（多订阅者）
#[tauri::command]
pub async fn subscribe_rule_changes(
    state: State<'_, AppState>,
    on_change: Channel<Value>,
) -> Result<(), ControlError> {
    let control = state.control()?;
    state.rule_change_channels.write().await.push(on_change);
    let mut task_guard = state.rule_change_task.lock().unwrap();
    if task_guard.is_none() {
        let mut rx = control.subscribe_changes();
        let channels = state.rule_change_channels.clone();
        let handle = tauri::async_runtime::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        let value = change_event_to_value(&event);
                        let mut guard = channels.write().await;
                        guard.retain(|ch| ch.send(value.clone()).is_ok());
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
        *task_guard = Some(handle);
    }
    Ok(())
}

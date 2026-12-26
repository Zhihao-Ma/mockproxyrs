//! 服务管理命令

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::{CreateServiceInput, UpdateServiceInput};
use mockproxyrs_core::domain::MockServiceDetail;

use crate::state::AppState;

#[tauri::command]
pub async fn list_services(
    state: State<'_, AppState>,
) -> Result<Vec<MockServiceDetail>, ControlError> {
    state.control()?.list_services().await
}

#[tauri::command]
pub async fn get_service(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<MockServiceDetail>, ControlError> {
    let control = state.control()?;
    match control.get_service(&id).await {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.code == "SERVICE_NOT_FOUND" => Ok(None),
        Err(e) => Err(e),
    }
}

#[tauri::command]
pub async fn create_service(
    state: State<'_, AppState>,
    input: CreateServiceInput,
) -> Result<MockServiceDetail, ControlError> {
    state.control()?.create_service(input).await
}

#[tauri::command]
pub async fn update_service(
    state: State<'_, AppState>,
    service_id: String,
    patch: UpdateServiceInput,
) -> Result<MockServiceDetail, ControlError> {
    state.control()?.update_service(&service_id, patch).await
}

#[tauri::command]
pub async fn delete_service(
    state: State<'_, AppState>,
    id: String,
    expected_revision: Option<u64>,
) -> Result<(), ControlError> {
    state
        .control()?
        .delete_service(&id, expected_revision)
        .await
}

#[tauri::command]
pub async fn start_service(
    state: State<'_, AppState>,
    id: String,
) -> Result<MockServiceDetail, ControlError> {
    state.control()?.start_service(&id).await
}

#[tauri::command]
pub async fn stop_service(
    state: State<'_, AppState>,
    id: String,
) -> Result<MockServiceDetail, ControlError> {
    state.control()?.stop_service(&id).await
}

#[tauri::command]
pub async fn restart_service(
    state: State<'_, AppState>,
    id: String,
) -> Result<MockServiceDetail, ControlError> {
    state.control()?.restart_service(&id).await
}

/// 旧前端兼容：add_service(name, listen_addr, target_url) → 新服务 id
#[tauri::command]
pub async fn add_service(
    state: State<'_, AppState>,
    name: String,
    listen_addr: String,
    target_url: String,
) -> Result<String, ControlError> {
    let view = state
        .control()?
        .create_service(CreateServiceInput {
            name,
            listen_addr,
            target_url: Some(target_url),
            ..Default::default()
        })
        .await?;
    Ok(view.id)
}

/// 清空服务所有规则（保留分组）：单事务 + 单次快照刷新 + 一条 rulesCleared 事件
#[tauri::command]
pub async fn delete_rules_by_service(
    state: State<'_, AppState>,
    service_id: String,
) -> Result<(), ControlError> {
    state
        .control()?
        .clear_service_rules(&service_id, None)
        .await?;
    Ok(())
}

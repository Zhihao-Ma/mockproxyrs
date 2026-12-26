//! Nacos 连接与注册状态命令

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::{NacosStatusResponse, UpsertNacosConnectionInput};
use mockproxyrs_core::domain::{NacosConnectionView, NacosTestResult};

use crate::state::AppState;

#[tauri::command]
pub async fn list_nacos_connections(
    state: State<'_, AppState>,
) -> Result<Vec<NacosConnectionView>, ControlError> {
    state.control()?.list_nacos_connections().await
}

#[tauri::command]
pub async fn upsert_nacos_connection(
    state: State<'_, AppState>,
    input: UpsertNacosConnectionInput,
) -> Result<NacosConnectionView, ControlError> {
    state.control()?.upsert_nacos_connection(input).await
}

#[tauri::command]
pub async fn delete_nacos_connection(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<(), ControlError> {
    state
        .control()?
        .delete_nacos_connection(&connection_id)
        .await
}

#[tauri::command]
pub async fn test_nacos_connection(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<NacosTestResult, ControlError> {
    state.control()?.test_nacos_connection(&connection_id).await
}

#[tauri::command]
pub async fn get_nacos_status(
    state: State<'_, AppState>,
    service_id: Option<String>,
) -> Result<NacosStatusResponse, ControlError> {
    state.control()?.get_nacos_status(service_id).await
}

#[tauri::command]
pub async fn retry_nacos_registration(
    state: State<'_, AppState>,
    service_id: String,
) -> Result<(), ControlError> {
    state.control()?.retry_nacos_registration(&service_id).await
}

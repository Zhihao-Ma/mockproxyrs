//! Profile / KeyRef / 回调命令

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::{
    BankProfileView, CallbackResult, KeyRefView, KeyTestResult, TestKeyRefInput,
    TriggerCallbackInput, UpsertKeyRefInput, UpsertProfileInput,
};

use crate::state::AppState;

#[tauri::command]
pub async fn list_profiles(
    state: State<'_, AppState>,
) -> Result<Vec<BankProfileView>, ControlError> {
    state.control()?.list_profiles().await
}

#[tauri::command]
pub async fn upsert_profile(
    state: State<'_, AppState>,
    input: UpsertProfileInput,
) -> Result<BankProfileView, ControlError> {
    state.control()?.upsert_profile(input).await
}

#[tauri::command]
pub async fn delete_profile(
    state: State<'_, AppState>,
    profile_id: String,
    force: Option<bool>,
) -> Result<(), ControlError> {
    state
        .control()?
        .delete_profile(&profile_id, force.unwrap_or(false))
        .await
}

#[tauri::command]
pub async fn list_key_refs(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Vec<KeyRefView>, ControlError> {
    state.control()?.list_key_refs(&profile_id).await
}

#[tauri::command]
pub async fn upsert_key_ref(
    state: State<'_, AppState>,
    input: UpsertKeyRefInput,
) -> Result<KeyRefView, ControlError> {
    state.control()?.upsert_key_ref(input).await
}

#[tauri::command]
pub async fn delete_key_ref(
    state: State<'_, AppState>,
    key_ref_id: String,
) -> Result<(), ControlError> {
    state.control()?.delete_key_ref(&key_ref_id).await
}

#[tauri::command]
pub async fn test_key_ref(
    state: State<'_, AppState>,
    input: TestKeyRefInput,
) -> Result<KeyTestResult, ControlError> {
    state.control()?.test_key_ref(input).await
}

#[tauri::command]
pub async fn trigger_callback(
    state: State<'_, AppState>,
    input: TriggerCallbackInput,
) -> Result<CallbackResult, ControlError> {
    state.control()?.trigger_callback(input).await
}

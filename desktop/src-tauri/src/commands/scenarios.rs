//! 场景管理命令

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::{
    CloneScenarioInput, CreateScenarioInput, DeleteScenarioInput, DeleteScenarioResult,
    ScenarioActivateResult,
};
use mockproxyrs_core::domain::Scenario;

use crate::state::AppState;

#[tauri::command]
pub async fn list_scenarios(
    state: State<'_, AppState>,
    service_id: String,
) -> Result<Vec<Scenario>, ControlError> {
    state.control()?.list_scenarios(&service_id).await
}

#[tauri::command]
pub async fn create_scenario(
    state: State<'_, AppState>,
    input: CreateScenarioInput,
) -> Result<Scenario, ControlError> {
    state.control()?.create_scenario(input).await
}

#[tauri::command]
pub async fn rename_scenario(
    state: State<'_, AppState>,
    scenario_id: String,
    name: String,
    expected_revision: Option<u64>,
) -> Result<Scenario, ControlError> {
    state
        .control()?
        .rename_scenario(&scenario_id, &name, expected_revision)
        .await
}

#[tauri::command]
pub async fn delete_scenario(
    state: State<'_, AppState>,
    input: DeleteScenarioInput,
) -> Result<DeleteScenarioResult, ControlError> {
    state.control()?.delete_scenario(input).await
}

#[tauri::command]
pub async fn activate_scenario(
    state: State<'_, AppState>,
    service_id: String,
    scenario_id: String,
    expected_revision: Option<u64>,
) -> Result<ScenarioActivateResult, ControlError> {
    let scenario = state
        .control()?
        .activate_scenario(&service_id, &scenario_id, expected_revision)
        .await?;
    Ok(ScenarioActivateResult {
        service_id,
        active_scenario_id: scenario.id,
        revision: scenario.revision,
    })
}

#[tauri::command]
pub async fn clone_scenario(
    state: State<'_, AppState>,
    input: CloneScenarioInput,
) -> Result<Scenario, ControlError> {
    state.control()?.clone_scenario(input).await
}

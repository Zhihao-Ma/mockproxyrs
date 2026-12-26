//! 设置、运行时状态与 MCP 偏好迁移命令

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::settings::SettingsPatch;
use mockproxyrs_core::control::types::{AppSettingsView, McpStatusView, RuntimeStatusView};

use crate::state::AppState;

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<AppSettingsView, ControlError> {
    Ok(state.control()?.get_settings())
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<AppSettingsView, ControlError> {
    state.control()?.update_settings(patch).await
}

#[tauri::command]
pub async fn get_runtime_status(
    state: State<'_, AppState>,
) -> Result<RuntimeStatusView, ControlError> {
    state.control()?.get_runtime_status().await
}

/// 旧 localStorage 偏好迁移（MCP 端口/自动启动），幂等
#[tauri::command]
pub async fn import_legacy_mcp_prefs(
    state: State<'_, AppState>,
    port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<McpStatusView, ControlError> {
    let control = state.control()?;
    let current = control.settings.mcp_settings();
    if current.prefs_migrated {
        return Ok(control.mcp.status().await);
    }
    let settings = control
        .settings
        .set_mcp_prefs(port, auto_start, true)
        .await?;
    let status = control.mcp.status().await;
    if !settings.auto_start {
        if status.running {
            let _ = control.mcp.stop().await;
        }
    } else if auto_start == Some(true) {
        let want_port = settings.port;
        if status.running && status.port != Some(want_port) {
            let _ = control.mcp.restart(want_port).await;
        } else if !status.running {
            let _ = control.mcp.start_with_port(want_port).await;
        }
    }
    Ok(control.mcp.status().await)
}

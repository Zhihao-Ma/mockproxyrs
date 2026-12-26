// Copyright 2024 mazao
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! MCP 服务器生命周期命令（实际状态由 McpManager 管理）

use tauri::State;

use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::types::McpStatusView;
use mockproxyrs_core::mcp::DEFAULT_MCP_PORT;

use crate::state::AppState;

#[tauri::command]
pub async fn start_mcp_server(
    port: Option<u16>,
    state: State<'_, AppState>,
) -> Result<McpStatusView, ControlError> {
    let control = state.control()?;
    control
        .mcp
        .start_with_port(port.unwrap_or(DEFAULT_MCP_PORT))
        .await
}

#[tauri::command]
pub async fn stop_mcp_server(state: State<'_, AppState>) -> Result<McpStatusView, ControlError> {
    state.control()?.mcp.stop().await
}

#[tauri::command]
pub async fn get_mcp_status(state: State<'_, AppState>) -> Result<McpStatusView, ControlError> {
    Ok(state.control()?.mcp.status().await)
}

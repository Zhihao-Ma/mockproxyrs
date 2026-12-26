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

//! 应用状态管理（M1：仅持 StartupState + Channel 订阅句柄）

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tokio::sync::RwLock;

use mockproxyrs_core::control::service::ControlService;
use mockproxyrs_core::control::ControlError;
use mockproxyrs_core::domain::RequestEvent;

/// 启动失败时向前端展示的结构化信息（RUN-02）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupError {
    pub code: String,
    pub message: String,
    pub data_dir: String,
    pub db_path: String,
}

/// 启动状态：成功持有 ControlService，失败保留结构化错误
pub enum StartupState {
    Ready { control: Arc<ControlService> },
    Failed(StartupError),
}

/// 应用全局状态
pub struct AppState {
    pub startup: StartupState,
    pub data_dir: PathBuf,
    /// 响应事件 Channel（网络监控页）
    pub event_channel: Arc<RwLock<Option<Channel<RequestEvent>>>>,
    pub event_task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    /// 规则/场景/状态变更 Channel（多订阅者）
    pub rule_change_channels: Arc<RwLock<Vec<Channel<serde_json::Value>>>>,
    pub rule_change_task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl AppState {
    pub fn new(startup: StartupState, data_dir: PathBuf) -> Self {
        Self {
            startup,
            data_dir,
            event_channel: Arc::new(RwLock::new(None)),
            event_task: Mutex::new(None),
            rule_change_channels: Arc::new(RwLock::new(Vec::new())),
            rule_change_task: Mutex::new(None),
        }
    }

    /// 获取 ControlService；启动失败时返回 STARTUP_FAILED
    pub fn control(&self) -> Result<Arc<ControlService>, ControlError> {
        match &self.startup {
            StartupState::Ready { control } => Ok(control.clone()),
            StartupState::Failed(err) => Err(ControlError::new(
                "STARTUP_FAILED",
                format!("{}: {}", err.code, err.message),
            )
            .with_details(serde_json::json!({
                "startupCode": err.code,
                "dataDir": err.data_dir,
                "dbPath": err.db_path,
            }))),
        }
    }
}

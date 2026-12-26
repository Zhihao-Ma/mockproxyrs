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

//! MCP 生命周期管理（MCP-02）

use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

use crate::control::error::{ControlError, ControlResult};
use crate::control::service::ControlService;
use crate::control::settings::SettingsService;
use crate::control::types::McpStatusView;

use super::server::{DEFAULT_MCP_PORT, McpHttpServer, endpoint_url};
use super::tools::McpTools;

pub struct McpManager {
    server: tokio::sync::Mutex<Option<McpHttpServer>>,
    settings: Arc<SettingsService>,
    control: RwLock<Weak<ControlService>>,
    last_error: RwLock<Option<String>>,
}

impl McpManager {
    pub fn new(settings: Arc<SettingsService>) -> Arc<Self> {
        Arc::new(Self {
            server: tokio::sync::Mutex::new(None),
            settings,
            control: RwLock::new(Weak::new()),
            last_error: RwLock::new(None),
        })
    }

    pub fn attach(&self, control: Weak<ControlService>) {
        *self.control.write().unwrap() = control;
    }

    fn emit(&self, running: bool, port: Option<u16>, error: Option<String>) {
        if let Some(control) = self.control.read().unwrap().upgrade() {
            control.emit_mcp_state(running, port, error);
        }
    }

    pub async fn start_with_port(&self, port: u16) -> ControlResult<McpStatusView> {
        let mut guard = self.server.lock().await;
        if guard.is_some() {
            return Err(ControlError::new(
                "MCP_ALREADY_RUNNING",
                "MCP server is already running",
            ));
        }
        let weak = self.control.read().unwrap().clone();
        if weak.upgrade().is_none() {
            return Err(ControlError::new(
                "STARTUP_FAILED",
                "control service is not attached",
            ));
        }
        let tools = Arc::new(McpTools::new(weak));
        let addr = format!("127.0.0.1:{}", port)
            .parse()
            .expect("loopback socket addr");
        match McpHttpServer::start(addr, tools).await {
            Ok(server) => {
                *guard = Some(server);
                *self.last_error.write().unwrap() = None;
                drop(guard);
                self.emit(true, Some(port), None);
                Ok(self.status().await)
            }
            Err(e) => {
                let message = e.to_string();
                let code = "MCP_PORT_IN_USE";
                *self.last_error.write().unwrap() = Some(format!("{}: {}", code, message));
                drop(guard);
                self.emit(false, None, Some(message.clone()));
                Err(ControlError::new(code, message))
            }
        }
    }

    pub async fn stop(&self) -> ControlResult<McpStatusView> {
        let server = {
            let mut guard = self.server.lock().await;
            guard.take()
        };
        if let Some(server) = server {
            server.stop(Duration::from_secs(1)).await;
        }
        *self.last_error.write().unwrap() = None;
        self.emit(false, None, None);
        Ok(self.status().await)
    }

    pub async fn restart(&self, port: u16) -> ControlResult<McpStatusView> {
        let _ = self.stop().await;
        self.start_with_port(port).await
    }

    pub async fn status(&self) -> McpStatusView {
        let addr = self.server.lock().await.as_ref().map(|s| s.addr);
        let mcp_settings = self.settings.mcp_settings();
        McpStatusView {
            running: addr.is_some(),
            port: addr.map(|a| a.port()),
            url: addr.map(|a| endpoint_url(a.port())),
            auto_start: mcp_settings.auto_start,
            last_error: self.last_error.read().unwrap().clone(),
            tool_count: McpTools::definitions().len(),
        }
    }

    /// 应用启动时调用：autoStart=true 时默认立即启动（默认端口见 domain::DEFAULT_MCP_PORT：dev 27121 / release 27120）
    pub async fn boot(&self) -> McpStatusView {
        let prefs = self.settings.mcp_settings();
        if prefs.auto_start {
            let port = if prefs.port == 0 {
                DEFAULT_MCP_PORT
            } else {
                prefs.port
            };
            let _ = self.start_with_port(port).await;
        }
        self.status().await
    }
}

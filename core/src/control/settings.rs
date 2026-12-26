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

//! 设置服务（app_setting 表）

use std::path::PathBuf;
use std::sync::Arc;

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};

use crate::control::error::{ControlError, ControlResult};
use crate::domain::{AppSettingsView, LimitsSettings, RedactionSettings, ScenarioOverrideSettings};
use crate::event::EventServiceConfig;
use crate::repository::MockRepository;

const KEY_LIMITS: &str = "settings.limits";
const KEY_REDACTION: &str = "settings.redaction";
const KEY_SCENARIO_OVERRIDE: &str = "settings.scenarioOverride";
const KEY_MCP: &str = "mcp";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct McpSettings {
    pub auto_start: bool,
    pub port: u16,
    pub prefs_migrated: bool,
}

impl McpSettings {
    pub fn defaults() -> Self {
        Self {
            auto_start: true,
            port: crate::domain::DEFAULT_MCP_PORT,
            prefs_migrated: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    #[serde(default)]
    pub limits: Option<LimitsSettings>,
    #[serde(default)]
    pub redaction: Option<RedactionSettings>,
    #[serde(default)]
    pub scenario_override: Option<ScenarioOverrideSettings>,
    #[serde(default)]
    pub mcp_auto_start: Option<bool>,
    #[serde(default)]
    pub mcp_port: Option<u16>,
}

pub struct SettingsService {
    repo: Arc<dyn MockRepository>,
    data_dir: PathBuf,
    view: ArcSwap<AppSettingsView>,
    mcp: ArcSwap<McpSettings>,
}

impl SettingsService {
    pub async fn load(
        repo: Arc<dyn MockRepository>,
        data_dir: PathBuf,
    ) -> ControlResult<Arc<Self>> {
        let mut limits = LimitsSettings::default();
        if let Ok(Some(raw)) = repo.get_setting(KEY_LIMITS).await
            && let Ok(v) = serde_json::from_str::<LimitsSettings>(&raw)
        {
            limits = v;
        }
        let mut redaction = RedactionSettings::default();
        if let Ok(Some(raw)) = repo.get_setting(KEY_REDACTION).await
            && let Ok(v) = serde_json::from_str::<RedactionSettings>(&raw)
        {
            redaction = v;
        }
        let mut scenario_override = ScenarioOverrideSettings::default();
        if let Ok(Some(raw)) = repo.get_setting(KEY_SCENARIO_OVERRIDE).await
            && let Ok(v) = serde_json::from_str::<ScenarioOverrideSettings>(&raw)
        {
            scenario_override = v;
        }
        let mut mcp = McpSettings::defaults();
        let mut had_mcp_setting = false;
        if let Ok(Some(raw)) = repo.get_setting(KEY_MCP).await
            && let Ok(v) = serde_json::from_str::<McpSettings>(&raw)
        {
            mcp = v;
            had_mcp_setting = true;
        }
        // dev/release 隔离（合并 v0.5）：debug 构建中存量设置若仍是旧默认端口 27120，
        // 迁移到 dev 默认端口（27121），避免与同时运行的 release 实例冲突。
        if cfg!(debug_assertions) && mcp.port == 27120 && crate::domain::DEFAULT_MCP_PORT != 27120 {
            mcp.port = crate::domain::DEFAULT_MCP_PORT;
            if had_mcp_setting && let Ok(json) = serde_json::to_string(&mcp) {
                let _ = repo.set_setting(KEY_MCP, &json).await;
            }
        }
        let view = AppSettingsView {
            limits,
            redaction,
            scenario_override,
            mcp_auto_start: mcp.auto_start,
            mcp_port: mcp.port,
        };
        Ok(Arc::new(Self {
            repo,
            data_dir,
            view: ArcSwap::from_pointee(view),
            mcp: ArcSwap::from_pointee(mcp),
        }))
    }

    pub fn data_dir(&self) -> &PathBuf {
        &self.data_dir
    }

    pub fn get(&self) -> AppSettingsView {
        (*self.view.load_full()).clone()
    }

    pub fn mcp_settings(&self) -> McpSettings {
        (*self.mcp.load_full()).clone()
    }

    pub fn event_service_config(&self) -> EventServiceConfig {
        let v = self.get();
        EventServiceConfig {
            limits: v.limits,
            redaction: v.redaction,
            queue_max_count: 4096,
            queue_max_bytes: 64 * 1024 * 1024,
        }
    }

    pub async fn update(&self, patch: SettingsPatch) -> ControlResult<AppSettingsView> {
        let current = self.get();
        let mut next = current.clone();
        if let Some(limits) = patch.limits {
            if limits.max_request_bytes == 0
                || limits.max_response_bytes == 0
                || limits.event_max_body_bytes == 0
                || limits.event_max_redaction_bytes == 0
                || limits.script_timeout_ms == 0
                || limits.script_max_concurrency == 0
                || limits.script_queue_timeout_ms == 0
                || limits.upstream_connect_timeout_ms == 0
                || limits.upstream_read_timeout_ms == 0
            {
                return Err(ControlError::validation(
                    "limit values must be greater than 0",
                    None,
                ));
            }
            if limits.upstream_read_timeout_ms > 3_600_000 || limits.script_timeout_ms > 600_000 {
                return Err(ControlError::validation(
                    "timeout values exceed maximum bounds",
                    None,
                ));
            }
            next.limits = limits;
        }
        if let Some(redaction) = patch.redaction {
            if redaction.raw_mode && !redaction.raw_mode_acknowledged {
                return Err(ControlError::validation(
                    "rawMode=true requires rawModeAcknowledged=true",
                    Some(serde_json::json!({"field": "redaction.rawModeAcknowledged"})),
                ));
            }
            for rule in &redaction.body_rules {
                if rule.kind == crate::domain::BodyRedactionKind::Regex
                    && regex::Regex::new(&rule.pattern).is_err()
                {
                    return Err(ControlError::validation(
                        format!("invalid redaction regex: {}", rule.pattern),
                        None,
                    ));
                }
            }
            next.redaction = redaction;
        }
        if let Some(so) = patch.scenario_override {
            if so.header_name.trim().is_empty() {
                return Err(ControlError::validation(
                    "scenarioOverride.headerName must not be empty",
                    None,
                ));
            }
            next.scenario_override = so;
        }
        if let Some(v) = patch.mcp_auto_start {
            next.mcp_auto_start = v;
        }
        if let Some(port) = patch.mcp_port {
            if port < 1024 {
                return Err(ControlError::validation("mcp port must be >= 1024", None));
            }
            next.mcp_port = port;
        }
        let mut mcp = self.mcp_settings();
        mcp.auto_start = next.mcp_auto_start;
        mcp.port = next.mcp_port;

        self.repo
            .set_setting(
                KEY_LIMITS,
                &serde_json::to_string(&next.limits).unwrap_or_default(),
            )
            .await
            .map_err(ControlError::from)?;
        self.repo
            .set_setting(
                KEY_REDACTION,
                &serde_json::to_string(&next.redaction).unwrap_or_default(),
            )
            .await
            .map_err(ControlError::from)?;
        self.repo
            .set_setting(
                KEY_SCENARIO_OVERRIDE,
                &serde_json::to_string(&next.scenario_override).unwrap_or_default(),
            )
            .await
            .map_err(ControlError::from)?;
        self.repo
            .set_setting(KEY_MCP, &serde_json::to_string(&mcp).unwrap_or_default())
            .await
            .map_err(ControlError::from)?;
        self.mcp.store(Arc::new(mcp));
        self.view.store(Arc::new(next.clone()));
        Ok(next)
    }

    pub async fn set_mcp_prefs(
        &self,
        port: Option<u16>,
        auto_start: Option<bool>,
        migrated: bool,
    ) -> ControlResult<McpSettings> {
        let mut mcp = self.mcp_settings();
        if let Some(p) = port {
            if p < 1024 {
                return Err(ControlError::validation("mcp port must be >= 1024", None));
            }
            mcp.port = p;
        }
        if let Some(a) = auto_start {
            mcp.auto_start = a;
        }
        if migrated {
            mcp.prefs_migrated = true;
        }
        self.repo
            .set_setting(KEY_MCP, &serde_json::to_string(&mcp).unwrap_or_default())
            .await
            .map_err(ControlError::from)?;
        let mut view = self.get();
        view.mcp_port = mcp.port;
        view.mcp_auto_start = mcp.auto_start;
        self.view.store(Arc::new(view));
        self.mcp.store(Arc::new(mcp.clone()));
        Ok(mcp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::SqliteRepository;

    #[tokio::test]
    async fn test_raw_mode_requires_acknowledgement() {
        let repo = Arc::new(SqliteRepository::in_memory().unwrap());
        let svc = SettingsService::load(repo, PathBuf::from("/tmp"))
            .await
            .unwrap();
        let mut redaction = svc.get().redaction;
        redaction.raw_mode = true;
        redaction.raw_mode_acknowledged = false;
        let err = svc
            .update(SettingsPatch {
                redaction: Some(redaction),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "VALIDATION_FAILED");
    }
}

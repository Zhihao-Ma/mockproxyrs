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

//! ControlService：控制层统一门面（Tauri / MCP 共用）

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;
use uuid::Uuid;

use crate::control::error::{ControlError, ControlResult};
use crate::control::nacos::NacosManager;
use crate::control::profile::ProfileService;
use crate::control::runtime::ServiceRuntimeManager;
use crate::control::settings::{SettingsPatch, SettingsService};
use crate::control::transfer::TransferService;
use crate::control::types::*;
use crate::domain::*;
use crate::event::{ChangeEvent, EventDraft, EventService, EventSink, event_to_response_spec};
use crate::mcp::McpManager;
use crate::mock::ScriptEngine;
use crate::proxy::response::{validate_fault, validate_response_spec};
use crate::repository::MockRepository;

pub struct ControlService {
    pub repo: Arc<dyn MockRepository>,
    pub events: Arc<EventService>,
    pub settings: Arc<SettingsService>,
    pub profiles: Arc<ProfileService>,
    pub nacos: Arc<NacosManager>,
    pub runtime: Arc<ServiceRuntimeManager>,
    pub transfer: Arc<TransferService>,
    pub mcp: Arc<McpManager>,
    change_tx: broadcast::Sender<ChangeEvent>,
    scripts: Arc<ScriptEngine>,
    event_worker: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    nacos_loop: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    service_locks: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    data_dir: PathBuf,
}

impl ControlService {
    pub async fn new(repo: Arc<dyn MockRepository>, data_dir: PathBuf) -> ControlResult<Arc<Self>> {
        let settings = SettingsService::load(repo.clone(), data_dir.clone()).await?;
        let events = EventService::new(repo.clone(), settings.event_service_config());
        let app = settings.get();
        let scripts = Arc::new(
            ScriptEngine::with_config(crate::mock::ScriptPoolConfig {
                timeout_ms: app.limits.script_timeout_ms,
                queue_timeout_ms: app.limits.script_queue_timeout_ms,
                max_concurrency: app.limits.script_max_concurrency,
                ..crate::mock::ScriptPoolConfig::default()
            })
            .unwrap_or_else(|_| ScriptEngine::new().expect("script engine")),
        );
        let profiles = ProfileService::new(repo.clone(), data_dir.clone());
        profiles.preload().await?;
        let (change_tx, _) = broadcast::channel(512);
        let nacos = NacosManager::new(repo.clone(), change_tx.clone());
        let runtime = ServiceRuntimeManager::new(
            repo.clone(),
            events.clone(),
            settings.clone(),
            profiles.clone(),
            nacos.clone(),
            change_tx.clone(),
        );
        let transfer = TransferService::new(repo.clone(), scripts.clone());
        let mcp = McpManager::new(settings.clone());
        let control = Arc::new(Self {
            repo: repo.clone(),
            events: events.clone(),
            settings,
            profiles,
            nacos: nacos.clone(),
            runtime,
            transfer,
            mcp: mcp.clone(),
            change_tx,
            scripts,
            event_worker: std::sync::Mutex::new(None),
            nacos_loop: std::sync::Mutex::new(None),
            service_locks: std::sync::Mutex::new(HashMap::new()),
            data_dir,
        });
        mcp.attach(Arc::downgrade(&control));
        let event_worker = events.spawn_worker();
        *control.event_worker.lock().unwrap() = Some(event_worker);
        let nacos_loop = nacos.start_reconcile_loop();
        *control.nacos_loop.lock().unwrap() = Some(nacos_loop);
        let services = repo.list_services().await.map_err(ControlError::from)?;
        for s in services {
            events.set_service_redaction(&s.id, s.redaction.clone());
        }
        Ok(control)
    }

    pub fn subscribe_changes(&self) -> broadcast::Receiver<ChangeEvent> {
        self.change_tx.subscribe()
    }

    pub fn emit_mcp_state(&self, running: bool, port: Option<u16>, error: Option<String>) {
        self.emit(ChangeEvent::McpStateChanged {
            running,
            port: port.unwrap_or(0),
            error,
        });
    }

    fn emit(&self, event: ChangeEvent) {
        let _ = self.change_tx.send(event);
    }

    fn service_lock(&self, service_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.service_locks.lock().unwrap();
        map.entry(service_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn check_expected(service: &MockService, expected: Option<u64>) -> ControlResult<()> {
        if let Some(expected) = expected
            && expected != service.revision
        {
            return Err(ControlError::revision_conflict(
                &service.id,
                expected,
                service.revision,
            ));
        }
        Ok(())
    }

    async fn load_service(&self, id: &str) -> ControlResult<MockService> {
        self.repo
            .get_service(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("service", id))
    }

    async fn load_rule(&self, id: &str) -> ControlResult<MockRule> {
        self.repo
            .get_rule(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("rule", id))
    }

    async fn load_rule_group(&self, id: &str) -> ControlResult<RuleGroup> {
        self.repo
            .get_rule_group(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("rule group", id))
    }

    pub async fn shutdown(&self) {
        // 先停 MCP（释放监听端口），再停代理服务与 Nacos、刷新事件队列
        let _ = self.mcp.stop().await;
        self.runtime.shutdown_all().await;
        self.nacos.shutdown_all().await;
        self.events.flush().await;
        if let Some(h) = self.event_worker.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.nacos_loop.lock().unwrap().take() {
            h.abort();
        }
    }

    // ==================== 设置与状态 ====================

    pub fn get_settings(&self) -> AppSettingsView {
        self.settings.get()
    }

    pub async fn update_settings(&self, patch: SettingsPatch) -> ControlResult<AppSettingsView> {
        let view = self.settings.update(patch).await?;
        self.events
            .update_config(self.settings.event_service_config());
        self.runtime.refresh_all().await;
        self.emit(ChangeEvent::SettingsChanged {
            settings: view.clone(),
        });
        Ok(view)
    }

    pub async fn get_runtime_status(&self) -> ControlResult<RuntimeStatusView> {
        let views = self.runtime.list_views().await?;
        let services_total = views.len();
        let services_running = views.iter().filter(|v| v.running).count();
        let nacos_registrations = views
            .iter()
            .filter(|v| v.nacos_registration.is_some())
            .count();
        let mcp_status: McpStatusView = self.mcp.status().await;
        Ok(RuntimeStatusView {
            version: env!("CARGO_PKG_VERSION").to_string(),
            data_dir: self.data_dir.to_string_lossy().to_string(),
            services_total,
            services_running,
            nacos_registrations,
            events: self.events.stats(),
            mcp: mcp_status,
        })
    }

    // ==================== 服务 ====================

    pub async fn list_services(&self) -> ControlResult<Vec<MockServiceDetail>> {
        self.runtime.list_views().await
    }

    pub async fn get_service(&self, id: &str) -> ControlResult<MockServiceDetail> {
        self.runtime.get_view(id).await
    }

    fn validate_key_format(key: &str) -> ControlResult<()> {
        let re = regex::Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9._-]{1,63}$").unwrap();
        if !re.is_match(key) {
            return Err(ControlError::field(
                "key",
                "key must match ^[a-zA-Z0-9][a-zA-Z0-9._-]{1,63}$",
            ));
        }
        Ok(())
    }

    fn validate_redaction_config(redaction: &RedactionConfig) -> ControlResult<()> {
        for re in &redaction.body_regexes {
            let pattern = re.split_once("=>").map(|(p, _)| p).unwrap_or(re);
            if regex::Regex::new(pattern).is_err() {
                return Err(ControlError::field(
                    "redaction.bodyRegexes",
                    format!("invalid regex: {}", pattern),
                ));
            }
        }
        for path in &redaction.body_json_paths {
            if !path.trim_start().starts_with("$.") {
                return Err(ControlError::field(
                    "redaction.bodyJsonPaths",
                    format!("invalid json path: {}", path),
                ));
            }
        }
        Ok(())
    }

    async fn validate_service(
        &self,
        service: &MockService,
        _exclude_id: Option<&str>,
    ) -> ControlResult<()> {
        Self::validate_key_format(&service.key)?;
        if service.name.trim().is_empty() {
            return Err(ControlError::field(
                "name",
                "service name must not be empty",
            ));
        }
        service
            .listen_addr
            .parse::<std::net::SocketAddr>()
            .map_err(|e| {
                ControlError::new("INVALID_ADDRESS", format!("invalid listen_addr: {}", e))
            })?;
        if let Some(pid) = &service.profile_id
            && self
                .repo
                .get_profile(pid)
                .await
                .map_err(ControlError::from)?
                .is_none()
        {
            return Err(ControlError::not_found("profile", pid));
        }
        match &service.upstream {
            UpstreamConfig::None => {}
            UpstreamConfig::Fixed { url } => {
                crate::proxy::client::build_forward_uri(url, "/")
                    .map_err(|e| ControlError::field("upstream.url", e.to_string()))?;
            }
            UpstreamConfig::Nacos {
                connection_id,
                service_name,
                ..
            } => {
                if self
                    .repo
                    .get_nacos_connection(connection_id)
                    .await
                    .map_err(ControlError::from)?
                    .is_none()
                {
                    return Err(ControlError::not_found("connection", connection_id));
                }
                if service_name.trim().is_empty() || service_name.contains("@@") {
                    return Err(ControlError::field(
                        "upstream.serviceName",
                        "invalid serviceName",
                    ));
                }
            }
        }
        if service.connect_timeout_ms < 100 || service.connect_timeout_ms > 600_000 {
            return Err(ControlError::field(
                "connectTimeoutMs",
                "connectTimeoutMs must be 100..=600000",
            ));
        }
        if service.read_timeout_ms < 100 || service.read_timeout_ms > 3_600_000 {
            return Err(ControlError::field(
                "readTimeoutMs",
                "readTimeoutMs must be 100..=3600000",
            ));
        }
        if let Some(redaction) = &service.redaction {
            Self::validate_redaction_config(redaction)?;
        }
        if let Some(register) = &service.nacos_register {
            if register.enabled {
                self.nacos.validate_registration(service).await?;
            } else if !register.connection_id.trim().is_empty()
                || !register.service_name.trim().is_empty()
            {
                // 即使未启用，也校验引用的连接存在
                if self
                    .repo
                    .get_nacos_connection(&register.connection_id)
                    .await
                    .map_err(ControlError::from)?
                    .is_none()
                {
                    return Err(ControlError::not_found(
                        "connection",
                        &register.connection_id,
                    ));
                }
            }
        }
        Ok(())
    }

    pub async fn create_service(
        &self,
        input: CreateServiceInput,
    ) -> ControlResult<MockServiceDetail> {
        let id = input
            .id
            .unwrap_or_else(|| format!("svc-{}", Uuid::new_v4()));
        let key = input
            .key
            .filter(|k| !k.trim().is_empty())
            .unwrap_or_else(|| default_service_key(&id, &input.name));
        if self
            .repo
            .get_service_by_key(&key)
            .await
            .map_err(ControlError::from)?
            .is_some()
        {
            return Err(ControlError::new(
                "DUPLICATE_SERVICE_KEY",
                format!("service key already exists: {}", key),
            ));
        }
        let upstream = match input.upstream {
            Some(u) => u,
            None => {
                let target = input.target_url.unwrap_or_default();
                if target.trim().is_empty() {
                    UpstreamConfig::None
                } else {
                    UpstreamConfig::Fixed { url: target }
                }
            }
        };
        let now = now_ms();
        let service = MockService {
            id: id.clone(),
            key,
            name: input.name,
            listen_addr: input.listen_addr,
            profile_id: input.profile_id,
            upstream,
            tls_verify: input.tls_verify.unwrap_or(true),
            connect_timeout_ms: input.connect_timeout_ms.unwrap_or(5000),
            read_timeout_ms: input.read_timeout_ms.unwrap_or(30000),
            nacos_register: input.nacos_register,
            redaction: input.redaction,
            revision: 0,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.validate_service(&service, None).await?;
        let saved = self
            .repo
            .save_service(&service)
            .await
            .map_err(ControlError::from)?;
        self.events
            .set_service_redaction(&saved.id, saved.redaction.clone());
        let view = self.runtime.view_for(saved).await;
        self.emit(ChangeEvent::ServiceStateChanged {
            service: view.clone(),
        });
        Ok(view)
    }

    pub async fn update_service(
        &self,
        id: &str,
        input: UpdateServiceInput,
    ) -> ControlResult<MockServiceDetail> {
        let lock = self.service_lock(id);
        let _guard = lock.lock().await;
        let mut service = self.load_service(id).await?;
        Self::check_expected(&service, input.expected_revision)?;
        let old_listen = service.listen_addr.clone();
        if let Some(key) = input.key {
            Self::validate_key_format(&key)?;
            if key != service.key
                && let Some(other) = self
                    .repo
                    .get_service_by_key(&key)
                    .await
                    .map_err(ControlError::from)?
                && other.id != id
            {
                return Err(ControlError::new(
                    "DUPLICATE_SERVICE_KEY",
                    format!("service key already exists: {}", key),
                ));
            }
            service.key = key;
        }
        if let Some(name) = input.name {
            service.name = name;
        }
        if let Some(listen) = input.listen_addr {
            service.listen_addr = listen;
        }
        if let Some(upstream) = input.upstream {
            service.upstream = upstream;
        }
        if input.clear_profile {
            service.profile_id = None;
        } else if let Some(pid) = input.profile_id {
            service.profile_id = Some(pid);
        }
        if let Some(v) = input.tls_verify {
            service.tls_verify = v;
        }
        if let Some(v) = input.connect_timeout_ms {
            service.connect_timeout_ms = v;
        }
        if let Some(v) = input.read_timeout_ms {
            service.read_timeout_ms = v;
        }
        if input.clear_nacos_register {
            service.nacos_register = None;
        } else if let Some(reg) = input.nacos_register {
            service.nacos_register = Some(reg);
        }
        if input.clear_redaction {
            service.redaction = None;
        } else if let Some(redaction) = input.redaction {
            service.redaction = Some(redaction);
        }
        self.validate_service(&service, Some(id)).await?;
        let listen_changed = service.listen_addr != old_listen;
        let was_running = self.runtime.is_running(id).await;
        if was_running && listen_changed {
            let _ = self.runtime.stop_service(id).await;
        }
        let saved = self
            .repo
            .save_service(&service)
            .await
            .map_err(ControlError::from)?;
        self.events
            .set_service_redaction(&saved.id, saved.redaction.clone());
        if was_running && listen_changed {
            if let Err(e) = self.runtime.start_service(id).await {
                log::warn!("restart after listen change failed for {}: {}", id, e);
            }
        } else {
            self.runtime.refresh(id).await?;
        }
        let view = self.runtime.get_view(id).await?;
        self.emit(ChangeEvent::ServiceStateChanged {
            service: view.clone(),
        });
        Ok(view)
    }

    pub async fn delete_service(
        &self,
        id: &str,
        expected_revision: Option<u64>,
    ) -> ControlResult<()> {
        let lock = self.service_lock(id);
        let _guard = lock.lock().await;
        let service = self.load_service(id).await?;
        Self::check_expected(&service, expected_revision)?;
        if self.runtime.is_running(id).await {
            self.runtime.stop_service(id).await?;
        }
        self.repo
            .delete_service(id)
            .await
            .map_err(ControlError::from)?;
        self.nacos.remove_service(id);
        self.events.remove_service_redaction(id);
        self.emit(ChangeEvent::ServiceDeleted {
            service_id: id.to_string(),
        });
        Ok(())
    }

    pub async fn start_service(&self, id: &str) -> ControlResult<MockServiceDetail> {
        self.runtime.start_service(id).await
    }

    pub async fn stop_service(&self, id: &str) -> ControlResult<MockServiceDetail> {
        self.runtime.stop_service(id).await
    }

    pub async fn restart_service(&self, id: &str) -> ControlResult<MockServiceDetail> {
        self.runtime.restart_service(id).await
    }

    // ==================== 规则 ====================

    pub async fn list_rules(&self, service_id: &str) -> ControlResult<Vec<MockRule>> {
        if self
            .repo
            .get_service(service_id)
            .await
            .map_err(ControlError::from)?
            .is_none()
        {
            return Err(ControlError::not_found("service", service_id));
        }
        self.repo
            .list_rules(service_id)
            .await
            .map_err(ControlError::from)
    }

    pub async fn get_rule(&self, id: &str) -> ControlResult<MockRule> {
        self.load_rule(id).await
    }

    async fn validate_rule_definition(
        &self,
        service: &MockService,
        rule: &MockRule,
    ) -> ControlResult<()> {
        if rule.url_pattern.trim().is_empty() {
            return Err(ControlError::field(
                "urlPattern",
                "url_pattern must not be empty",
            ));
        }
        if rule.is_regex && regex::Regex::new(&rule.url_pattern).is_err() {
            return Err(ControlError::new(
                "INVALID_REGEX",
                format!("invalid regex: {}", rule.url_pattern),
            ));
        }
        validate_conditions(&rule.conditions)?;
        if let Some(delay) = rule.delay_ms
            && delay > 600_000
        {
            return Err(ControlError::field("delayMs", "delayMs must be <= 600000"));
        }
        if let Some(fault) = &rule.fault {
            validate_fault(fault).map_err(|e| ControlError::new(e.code, e.message))?;
        }
        let profile_charset = self
            .profiles
            .default_charset_of(service.profile_id.as_deref())
            .await;
        validate_response_spec(&rule.response, profile_charset)
            .map_err(|e| ControlError::new(e.code, e.message))?;
        if rule.response.kind == ResponseKind::Script {
            self.scripts
                .validate(&rule.response.body)
                .map_err(|e| ControlError::new("INVALID_SCRIPT", e.to_string()))?;
        }
        Ok(())
    }

    async fn resolve_scenario_for_rule(
        &self,
        service_id: &str,
        scenario_id: Option<String>,
        scenario_name: Option<String>,
    ) -> ControlResult<Scenario> {
        if scenario_id.is_some() && scenario_name.is_some() {
            return Err(ControlError::validation(
                "scenario_id and scenario_name are mutually exclusive",
                None,
            ));
        }
        let scenarios = self
            .repo
            .list_scenarios(service_id)
            .await
            .map_err(ControlError::from)?;
        if let Some(id) = scenario_id {
            return scenarios
                .into_iter()
                .find(|s| s.id == id)
                .ok_or_else(|| ControlError::not_found("scenario", &id));
        }
        if let Some(name) = scenario_name {
            let name = name.trim();
            if let Some(s) = scenarios.iter().find(|s| s.name == name) {
                return Ok(s.clone());
            }
            if name == "default" {
                return scenarios
                    .into_iter()
                    .find(|s| s.is_default)
                    .ok_or_else(|| ControlError::not_found("scenario", "default"));
            }
            let now = now_ms();
            let scen = Scenario {
                id: format!("scn:{}:{}", service_id, Uuid::new_v4()),
                service_id: service_id.to_string(),
                name: name.to_string(),
                is_default: false,
                is_active: false,
                created_at_ms: now,
                updated_at_ms: now,
                rule_count: None,
                revision: 0,
            };
            self.repo
                .save_scenario(&scen)
                .await
                .map_err(ControlError::from)?;
            return self
                .repo
                .get_scenario(&scen.id)
                .await
                .map_err(ControlError::from)?
                .ok_or_else(|| ControlError::not_found("scenario", &scen.id));
        }
        self.repo
            .get_active_scenario(service_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", &Scenario::default_id(service_id)))
    }

    pub async fn create_rule(
        &self,
        service_id: &str,
        fields: RuleFields,
    ) -> ControlResult<MockRule> {
        let lock = self.service_lock(service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(service_id).await?;
        Self::check_expected(&service, fields.expected_revision)?;
        if let Some(pattern) = &fields.url_pattern
            && pattern.trim().is_empty()
        {
            return Err(ControlError::field("urlPattern", "url_pattern is required"));
        }
        let url_pattern = fields
            .url_pattern
            .clone()
            .ok_or_else(|| ControlError::field("urlPattern", "url_pattern is required"))?;
        let scenario = self
            .resolve_scenario_for_rule(
                service_id,
                fields.scenario_id.clone(),
                fields.scenario_name.clone(),
            )
            .await?;
        if fields.response.is_some()
            && (fields.mock_response.is_some() || fields.use_script.is_some())
        {
            return Err(ControlError::new(
                "RESPONSE_CONFLICT",
                "response cannot be combined with legacy mock_response/use_script fields",
            ));
        }
        let response = if let Some(resp) = fields.response.clone() {
            resp
        } else if fields.mock_response.is_some() || fields.use_script.is_some() {
            MockResponseSpec {
                kind: if fields.use_script.unwrap_or(false) {
                    ResponseKind::Script
                } else {
                    ResponseKind::Static
                },
                status: 200,
                headers: Vec::new(),
                content_type: None,
                charset: Some(Charset::Utf8),
                body_encoding: BodyEncoding::Text,
                body: fields.mock_response.clone().unwrap_or_default(),
            }
        } else {
            MockResponseSpec::default()
        };
        let method = match &fields.method {
            Some(m) => Method::parse(m).ok_or_else(|| {
                ControlError::new("INVALID_METHOD", format!("invalid method: {}", m))
            })?,
            None => Method::All,
        };
        let mode = parse_mode(fields.mode.as_deref())?.unwrap_or(RuleMode::Mock);
        let source = parse_source(fields.source.as_deref())?;
        let group_id = match fields.group_id.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(gid) => {
                let group = self.load_rule_group(gid).await.map_err(|_| {
                    ControlError::new(
                        "RULE_GROUP_NOT_FOUND",
                        format!("rule group not found: {gid}"),
                    )
                })?;
                if group.service_id != service_id {
                    return Err(ControlError::field(
                        "groupId",
                        "rule group does not belong to this service",
                    ));
                }
                Some(gid.to_string())
            }
        };
        let now = now_ms();
        let rule = MockRule {
            id: format!("rule-{}", Uuid::new_v4()),
            service_id: service_id.to_string(),
            scenario_id: scenario.id.clone(),
            group_id,
            name: fields.name.clone().flatten(),
            url_pattern,
            is_regex: fields.is_regex.unwrap_or(false),
            method,
            priority: fields.priority.unwrap_or(0),
            enabled: fields.enabled.unwrap_or(true),
            mode,
            delay_ms: fields.delay_ms.flatten(),
            conditions: fields.conditions.clone().unwrap_or_default(),
            fault: fields.fault.clone().flatten(),
            response,
            response_variants: Vec::new(),
            selected_variant_id: None,
            source,
            requires_mode_choice: false,
            created_at: now,
            updated_at_ms: now,
            revision: 0,
        };
        self.validate_rule_definition(&service, &rule).await?;
        self.repo
            .save_rule(&rule)
            .await
            .map_err(ControlError::from)?;
        let saved = self.load_rule(&rule.id).await?;
        self.runtime.refresh(service_id).await?;
        self.emit(ChangeEvent::RuleUpdated {
            rule: saved.clone(),
            revision: saved.revision,
        });
        Ok(saved)
    }

    pub async fn update_rule(&self, id: &str, fields: RuleFields) -> ControlResult<MockRule> {
        let current = self.load_rule(id).await?;
        let service_id = current.service_id.clone();
        let lock = self.service_lock(&service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&service_id).await?;
        Self::check_expected(&service, fields.expected_revision)?;
        let mut rule = self.load_rule(id).await?;
        if fields.response.is_some()
            && (fields.mock_response.is_some() || fields.use_script.is_some())
        {
            return Err(ControlError::new(
                "RESPONSE_CONFLICT",
                "response cannot be combined with legacy mock_response/use_script fields",
            ));
        }
        if rule.requires_mode_choice && fields.enabled == Some(true) && fields.mode.is_none() {
            return Err(ControlError::new(
                "RULE_REQUIRES_MODE_CHOICE",
                "legacy forward_and_record rule requires an explicit mode before enabling",
            ));
        }
        if let Some(resp) = fields.response.clone() {
            rule.response = resp;
        } else {
            if let Some(mock) = &fields.mock_response {
                rule.response.body = mock.clone();
            }
            if let Some(use_script) = fields.use_script {
                rule.response.kind = if use_script {
                    ResponseKind::Script
                } else {
                    ResponseKind::Static
                };
            }
        }
        if let Some(name) = &fields.name {
            rule.name = name
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if let Some(pattern) = &fields.url_pattern {
            rule.url_pattern = pattern.clone();
        }
        if let Some(is_regex) = fields.is_regex {
            rule.is_regex = is_regex;
        }
        if let Some(m) = &fields.method {
            rule.method = Method::parse(m).ok_or_else(|| {
                ControlError::new("INVALID_METHOD", format!("invalid method: {}", m))
            })?;
        }
        if let Some(enabled) = fields.enabled {
            rule.enabled = enabled;
        }
        if fields.mode.is_some() {
            rule.mode = parse_mode(fields.mode.as_deref())?.unwrap_or(RuleMode::Mock);
            rule.requires_mode_choice = false;
        }
        if let Some(priority) = fields.priority {
            rule.priority = priority;
        }
        if let Some(delay) = &fields.delay_ms {
            rule.delay_ms = *delay;
        }
        if let Some(conditions) = &fields.conditions {
            rule.conditions = conditions.clone();
        }
        if let Some(fault) = &fields.fault {
            rule.fault = fault.clone();
        }
        if let Some(source) = &fields.source {
            rule.source = parse_source(Some(source))?;
        }
        if let Some(sid) = &fields.scenario_id {
            let scenarios = self
                .repo
                .list_scenarios(&service_id)
                .await
                .map_err(ControlError::from)?;
            if !scenarios.iter().any(|s| &s.id == sid) {
                return Err(ControlError::not_found("scenario", sid));
            }
            rule.scenario_id = sid.clone();
        } else if let Some(name) = &fields.scenario_name {
            let scenario = self
                .resolve_scenario_for_rule(&service_id, None, Some(name.clone()))
                .await?;
            rule.scenario_id = scenario.id;
        }
        self.validate_rule_definition(&service, &rule).await?;
        self.repo
            .save_rule(&rule)
            .await
            .map_err(ControlError::from)?;
        let saved = self.load_rule(id).await?;
        self.runtime.refresh(&service_id).await?;
        self.emit(ChangeEvent::RuleUpdated {
            rule: saved.clone(),
            revision: saved.revision,
        });
        Ok(saved)
    }

    pub async fn set_rule_enabled(
        &self,
        id: &str,
        enabled: bool,
        expected_revision: Option<u64>,
    ) -> ControlResult<MockRule> {
        let current = self.load_rule(id).await?;
        if enabled && current.requires_mode_choice && current.mode == RuleMode::Mock {
            // 仅当调用方未显式传 mode 时；set_rule_enabled 没有 mode 参数
            return Err(ControlError::new(
                "RULE_REQUIRES_MODE_CHOICE",
                "legacy forward_and_record rule requires set_rule_mode before enabling",
            ));
        }
        self.update_rule(
            id,
            RuleFields {
                enabled: Some(enabled),
                expected_revision,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn set_rule_mode(
        &self,
        id: &str,
        mode: &str,
        expected_revision: Option<u64>,
    ) -> ControlResult<MockRule> {
        let parsed = parse_mode(Some(mode))?
            .ok_or_else(|| ControlError::validation("mode is required", None))?;
        log::info!("audit: set_rule_mode rule_id={} mode={}", id, parsed);
        self.update_rule(
            id,
            RuleFields {
                mode: Some(parsed.to_string()),
                expected_revision,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn set_rule_fault(
        &self,
        id: &str,
        fault: Option<FaultConfig>,
        expected_revision: Option<u64>,
    ) -> ControlResult<MockRule> {
        self.update_rule(
            id,
            RuleFields {
                fault: Some(fault),
                expected_revision,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn delete_rule(&self, id: &str, expected_revision: Option<u64>) -> ControlResult<()> {
        let rule = self.load_rule(id).await?;
        let lock = self.service_lock(&rule.service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&rule.service_id).await?;
        Self::check_expected(&service, expected_revision)?;
        let revision = self
            .repo
            .delete_rule(id)
            .await
            .map_err(ControlError::from)?;
        self.runtime.refresh(&rule.service_id).await?;
        self.emit(ChangeEvent::RuleDeleted {
            rule_id: id.to_string(),
            service_id: rule.service_id.clone(),
            revision,
        });
        Ok(())
    }

    /// 清空服务内全部规则（保留分组）；单事务 + 单次快照刷新 + 一条轻量事件
    pub async fn clear_service_rules(
        &self,
        service_id: &str,
        expected_revision: Option<u64>,
    ) -> ControlResult<u64> {
        let lock = self.service_lock(service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(service_id).await?;
        Self::check_expected(&service, expected_revision)?;
        let rule_ids = self
            .repo
            .delete_rules_by_service(service_id)
            .await
            .map_err(ControlError::from)?;
        if rule_ids.is_empty() {
            return Ok(service.revision);
        }
        self.runtime.refresh(service_id).await?;
        let revision = self.load_service(service_id).await?.revision;
        self.emit(ChangeEvent::RulesCleared {
            service_id: service_id.to_string(),
            revision,
        });
        Ok(revision)
    }

    // ==================== 规则分组与批量操作 ====================

    pub async fn list_rule_groups(&self, service_id: &str) -> ControlResult<Vec<RuleGroupSummary>> {
        self.repo
            .list_rule_groups(service_id)
            .await
            .map_err(ControlError::from)
    }

    pub async fn get_rule_group_summary(&self, group_id: &str) -> ControlResult<RuleGroupSummary> {
        self.repo
            .get_rule_group_summary(group_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("rule group", group_id))
    }

    pub async fn create_rule_group(
        &self,
        service_id: &str,
        name: Option<String>,
    ) -> ControlResult<RuleGroupSummary> {
        let lock = self.service_lock(service_id);
        let _guard = lock.lock().await;
        self.load_service(service_id).await?;
        let group = RuleGroup::new(
            format!("group-{}", Uuid::new_v4()),
            service_id.to_string(),
            name,
        );
        let summary = self
            .repo
            .create_rule_group(&group)
            .await
            .map_err(ControlError::from)?;
        self.emit(ChangeEvent::RuleGroupCreated {
            group: summary.clone(),
        });
        Ok(summary)
    }

    pub async fn rename_rule_group(
        &self,
        group_id: &str,
        name: Option<String>,
    ) -> ControlResult<RuleGroupSummary> {
        let group = self.load_rule_group(group_id).await?;
        let lock = self.service_lock(&group.service_id);
        let _guard = lock.lock().await;
        let summary = self
            .repo
            .rename_rule_group(group_id, name.as_deref())
            .await
            .map_err(ControlError::from)?;
        self.emit(ChangeEvent::RuleGroupUpdated {
            group: summary.clone(),
        });
        Ok(summary)
    }

    pub async fn delete_rule_group(
        &self,
        group_id: &str,
        delete_rules: bool,
    ) -> ControlResult<RuleGroupDeleteResult> {
        let group = self.load_rule_group(group_id).await?;
        let lock = self.service_lock(&group.service_id);
        let _guard = lock.lock().await;
        let (service_id, rule_ids, revision) = self
            .repo
            .delete_rule_group(group_id, delete_rules)
            .await
            .map_err(ControlError::from)?;
        // 仅“删除分组并删除规则”会改变匹配集合；保留规则的删除只是分组元数据变更
        if delete_rules && !rule_ids.is_empty() {
            self.runtime.refresh(&service_id).await?;
        }
        let result = RuleGroupDeleteResult {
            group_id: group_id.to_string(),
            service_id: service_id.clone(),
            delete_rules,
            rule_ids: rule_ids.clone(),
        };
        self.emit(ChangeEvent::RuleGroupDeleted {
            group_id: result.group_id.clone(),
            service_id,
            delete_rules,
            rule_ids,
            revision,
        });
        Ok(result)
    }

    pub async fn set_rule_group(
        &self,
        rule_id: &str,
        group_id: Option<String>,
    ) -> ControlResult<MockRule> {
        let current = self.load_rule(rule_id).await?;
        let lock = self.service_lock(&current.service_id);
        let _guard = lock.lock().await;
        let (_service_id, revision) = self
            .repo
            .set_rule_group(rule_id, group_id.as_deref())
            .await
            .map_err(ControlError::from)?;
        // 分组归属不影响匹配：不重建运行中快照（仅元数据变化），由事件同步界面
        let saved = self.load_rule(rule_id).await?;
        self.emit(ChangeEvent::RuleUpdated {
            rule: saved.clone(),
            revision,
        });
        Ok(saved)
    }

    pub async fn set_group_rules_enabled(
        &self,
        group_id: &str,
        enabled: bool,
    ) -> ControlResult<Vec<String>> {
        let group = self.load_rule_group(group_id).await?;
        let lock = self.service_lock(&group.service_id);
        let _guard = lock.lock().await;
        let (service_id, rule_ids, revision) = self
            .repo
            .set_rules_enabled_by_group(group_id, enabled)
            .await
            .map_err(ControlError::from)?;
        if !rule_ids.is_empty() {
            self.runtime.refresh(&service_id).await?;
            self.emit(ChangeEvent::BatchEnabled {
                service_id,
                rule_ids: rule_ids.clone(),
                enabled,
                revision,
            });
        }
        Ok(rule_ids)
    }

    pub async fn set_service_rules_enabled(
        &self,
        service_id: &str,
        enabled: bool,
    ) -> ControlResult<Vec<String>> {
        let lock = self.service_lock(service_id);
        let _guard = lock.lock().await;
        self.load_service(service_id).await?;
        let (rule_ids, revision) = self
            .repo
            .set_rules_enabled_by_service(service_id, enabled)
            .await
            .map_err(ControlError::from)?;
        if !rule_ids.is_empty() {
            self.runtime.refresh(service_id).await?;
            self.emit(ChangeEvent::BatchEnabled {
                service_id: service_id.to_string(),
                rule_ids: rule_ids.clone(),
                enabled,
                revision,
            });
        }
        Ok(rule_ids)
    }

    pub async fn analyze_rule_conflicts(
        &self,
        service_id: &str,
    ) -> ControlResult<crate::conflict::ConflictReport> {
        let (rules, groups) = self
            .repo
            .conflict_snapshot(service_id)
            .await
            .map_err(ControlError::from)?;
        Ok(crate::conflict::analyze_rule_conflicts(
            service_id, &rules, &groups,
        ))
    }

    pub async fn list_response_variants(&self, rule_id: &str) -> ControlResult<MockRule> {
        self.load_rule(rule_id).await
    }

    pub async fn add_response_variant(&self, input: AddVariantInput) -> ControlResult<MockRule> {
        let rule = self.load_rule(&input.rule_id).await?;
        let service_id = rule.service_id.clone();
        let lock = self.service_lock(&service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&service_id).await?;
        Self::check_expected(&service, input.expected_revision)?;
        if input.name.trim().is_empty() {
            return Err(ControlError::field(
                "name",
                "variant name must not be empty",
            ));
        }
        if input.response.is_some() && (input.kind.is_some() || input.content.is_some()) {
            return Err(ControlError::new(
                "RESPONSE_CONFLICT",
                "response cannot be combined with kind/content",
            ));
        }
        let response = if let Some(resp) = input.response {
            resp
        } else {
            let kind = parse_response_kind(input.kind.as_deref())?.unwrap_or(ResponseKind::Static);
            MockResponseSpec {
                kind,
                status: 200,
                headers: Vec::new(),
                content_type: None,
                charset: Some(Charset::Utf8),
                body_encoding: BodyEncoding::Text,
                body: input.content.unwrap_or_default(),
            }
        };
        validate_variant_response(
            &response,
            self.profiles
                .default_charset_of(service.profile_id.as_deref())
                .await,
            &self.scripts,
        )?;
        let variant = MockResponseVariant {
            id: format!("var-{}", Uuid::new_v4()),
            rule_id: input.rule_id.clone(),
            name: input.name.trim().to_string(),
            response,
        };
        self.repo
            .add_variant(&variant)
            .await
            .map_err(ControlError::from)?;
        if input.activate {
            self.repo
                .set_selected_variant(&input.rule_id, Some(&variant.id))
                .await
                .map_err(ControlError::from)?;
        }
        let saved = self.load_rule(&input.rule_id).await?;
        self.runtime.refresh(&service_id).await?;
        self.emit(ChangeEvent::RuleUpdated {
            rule: saved.clone(),
            revision: saved.revision,
        });
        Ok(saved)
    }

    pub async fn update_response_variant(
        &self,
        input: UpdateVariantInput,
    ) -> ControlResult<MockRule> {
        let variant = self
            .repo
            .get_variant(&input.response_variant_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("variant", &input.response_variant_id))?;
        let rule_id = variant.rule_id.clone();
        if let Some(rid) = &input.rule_id
            && rid != &rule_id
        {
            return Err(ControlError::not_found(
                "variant",
                &input.response_variant_id,
            ));
        }
        let rule = self.load_rule(&rule_id).await?;
        let service_id = rule.service_id.clone();
        let lock = self.service_lock(&service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&service_id).await?;
        Self::check_expected(&service, input.expected_revision)?;
        if input.response.is_some() && (input.kind.is_some() || input.content.is_some()) {
            return Err(ControlError::new(
                "RESPONSE_CONFLICT",
                "response cannot be combined with kind/content",
            ));
        }
        let mut updated = variant;
        if input.name.is_none()
            && input.response.is_none()
            && input.kind.is_none()
            && input.content.is_none()
        {
            return Err(ControlError::validation("no fields to update", None));
        }
        if let Some(name) = &input.name {
            if name.trim().is_empty() {
                return Err(ControlError::field(
                    "name",
                    "variant name must not be empty",
                ));
            }
            updated.name = name.trim().to_string();
        }
        if let Some(resp) = input.response {
            updated.response = resp;
        } else {
            if let Some(content) = &input.content {
                updated.response.body = content.clone();
            }
            if let Some(kind) = &input.kind {
                updated.response.kind = parse_response_kind(Some(kind))?
                    .ok_or_else(|| ControlError::validation("kind is invalid", None))?;
            }
        }
        validate_variant_response(
            &updated.response,
            self.profiles
                .default_charset_of(service.profile_id.as_deref())
                .await,
            &self.scripts,
        )?;
        self.repo
            .update_variant(&updated)
            .await
            .map_err(ControlError::from)?;
        let saved = self.load_rule(&rule_id).await?;
        self.runtime.refresh(&service_id).await?;
        self.emit(ChangeEvent::RuleUpdated {
            rule: saved.clone(),
            revision: saved.revision,
        });
        Ok(saved)
    }

    pub async fn select_response_variant(
        &self,
        rule_id: &str,
        variant_id: Option<&str>,
        expected_revision: Option<u64>,
    ) -> ControlResult<MockRule> {
        let rule = self.load_rule(rule_id).await?;
        let service_id = rule.service_id.clone();
        let lock = self.service_lock(&service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&service_id).await?;
        Self::check_expected(&service, expected_revision)?;
        if let Some(vid) = variant_id
            && !rule.response_variants.iter().any(|v| v.id == vid)
        {
            return Err(ControlError::not_found("variant", vid));
        }
        self.repo
            .set_selected_variant(rule_id, variant_id)
            .await
            .map_err(ControlError::from)?;
        let saved = self.load_rule(rule_id).await?;
        self.runtime.refresh(&service_id).await?;
        self.emit(ChangeEvent::RuleUpdated {
            rule: saved.clone(),
            revision: saved.revision,
        });
        Ok(saved)
    }

    pub async fn delete_response_variant(
        &self,
        variant_id: &str,
        expected_revision: Option<u64>,
    ) -> ControlResult<MockRule> {
        let variant = self
            .repo
            .get_variant(variant_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("variant", variant_id))?;
        let rule_id = variant.rule_id.clone();
        let rule = self.load_rule(&rule_id).await?;
        let service_id = rule.service_id.clone();
        let lock = self.service_lock(&service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&service_id).await?;
        Self::check_expected(&service, expected_revision)?;
        self.repo
            .delete_variant(variant_id)
            .await
            .map_err(ControlError::from)?;
        let saved = self.load_rule(&rule_id).await?;
        self.runtime.refresh(&service_id).await?;
        self.emit(ChangeEvent::RuleUpdated {
            rule: saved.clone(),
            revision: saved.revision,
        });
        Ok(saved)
    }

    // ==================== 场景 ====================

    pub async fn list_scenarios(&self, service_id: &str) -> ControlResult<Vec<Scenario>> {
        if self
            .repo
            .get_service(service_id)
            .await
            .map_err(ControlError::from)?
            .is_none()
        {
            return Err(ControlError::not_found("service", service_id));
        }
        self.repo
            .list_scenarios(service_id)
            .await
            .map_err(ControlError::from)
    }

    pub async fn create_scenario(&self, input: CreateScenarioInput) -> ControlResult<Scenario> {
        let lock = self.service_lock(&input.service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&input.service_id).await?;
        Self::check_expected(&service, input.expected_revision)?;
        let name = input.name.trim();
        if name.is_empty() {
            return Err(ControlError::field(
                "name",
                "scenario name must not be empty",
            ));
        }
        let scenarios = self
            .repo
            .list_scenarios(&input.service_id)
            .await
            .map_err(ControlError::from)?;
        if scenarios.iter().any(|s| s.name == name) {
            return Err(ControlError::new(
                "SCENARIO_NAME_CONFLICT",
                format!("scenario name already exists: {}", name),
            ));
        }
        let now = now_ms();
        let scenario = Scenario {
            id: format!("scn:{}:{}", input.service_id, Uuid::new_v4()),
            service_id: input.service_id.clone(),
            name: name.to_string(),
            is_default: false,
            is_active: false,
            created_at_ms: now,
            updated_at_ms: now,
            rule_count: None,
            revision: 0,
        };
        self.repo
            .save_scenario(&scenario)
            .await
            .map_err(ControlError::from)?;
        let saved = self
            .repo
            .get_scenario(&scenario.id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", &scenario.id))?;
        self.runtime.refresh(&input.service_id).await?;
        self.broadcast_scenarios(&input.service_id).await?;
        Ok(saved)
    }

    async fn broadcast_scenarios(&self, service_id: &str) -> ControlResult<()> {
        let scenarios = self
            .repo
            .list_scenarios(service_id)
            .await
            .map_err(ControlError::from)?;
        let revision = scenarios.first().map(|s| s.revision).unwrap_or(0);
        self.emit(ChangeEvent::ScenarioChanged {
            service_id: service_id.to_string(),
            scenarios,
            revision,
        });
        Ok(())
    }

    pub async fn rename_scenario(
        &self,
        id: &str,
        name: &str,
        expected_revision: Option<u64>,
    ) -> ControlResult<Scenario> {
        let scenario = self
            .repo
            .get_scenario(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", id))?;
        if scenario.is_default {
            return Err(ControlError::new(
                "DEFAULT_SCENARIO_IMMUTABLE",
                "default scenario cannot be renamed",
            ));
        }
        let name = name.trim();
        if name.is_empty() || name == "default" {
            return Err(ControlError::field("name", "invalid scenario name"));
        }
        let lock = self.service_lock(&scenario.service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&scenario.service_id).await?;
        Self::check_expected(&service, expected_revision)?;
        let scenarios = self
            .repo
            .list_scenarios(&scenario.service_id)
            .await
            .map_err(ControlError::from)?;
        if scenarios.iter().any(|s| s.id != id && s.name == name) {
            return Err(ControlError::new(
                "SCENARIO_NAME_CONFLICT",
                format!("scenario name already exists: {}", name),
            ));
        }
        let mut updated = scenario;
        updated.name = name.to_string();
        updated.updated_at_ms = now_ms();
        self.repo
            .save_scenario(&updated)
            .await
            .map_err(ControlError::from)?;
        let saved = self
            .repo
            .get_scenario(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", id))?;
        self.runtime.refresh(&saved.service_id).await?;
        self.broadcast_scenarios(&saved.service_id).await?;
        Ok(saved)
    }

    pub async fn activate_scenario(
        &self,
        service_id: &str,
        scenario_id: &str,
        expected_revision: Option<u64>,
    ) -> ControlResult<Scenario> {
        let lock = self.service_lock(service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(service_id).await?;
        Self::check_expected(&service, expected_revision)?;
        self.repo
            .set_active_scenario(service_id, scenario_id)
            .await
            .map_err(|e| match e {
                crate::error::MockproxyrsError::NotFound(m) => {
                    ControlError::not_found("scenario", &m)
                }
                other => ControlError::from(other),
            })?;
        let saved = self
            .repo
            .get_scenario(scenario_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", scenario_id))?;
        self.runtime.refresh(service_id).await?;
        self.broadcast_scenarios(service_id).await?;
        Ok(saved)
    }

    pub async fn delete_scenario(
        &self,
        input: DeleteScenarioInput,
    ) -> ControlResult<DeleteScenarioResult> {
        let scenario = self
            .repo
            .get_scenario(&input.scenario_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", &input.scenario_id))?;
        if scenario.is_default {
            return Err(ControlError::new(
                "DEFAULT_SCENARIO_IMMUTABLE",
                "default scenario cannot be deleted",
            ));
        }
        let service_id = scenario.service_id.clone();
        let lock = self.service_lock(&service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&service_id).await?;
        Self::check_expected(&service, input.expected_revision)?;
        let rule_count = self
            .repo
            .count_rules_in_scenario(&input.scenario_id)
            .await
            .map_err(ControlError::from)?;
        let preview = ScenarioDeletePreview {
            scenario_id: scenario.id.clone(),
            scenario_name: scenario.name.clone(),
            rule_count,
            is_active: scenario.is_active,
            fallback_to_default: scenario.is_active,
            target_scenario_id: match &input.policy {
                ScenarioDeletePolicy::MoveRulesTo { target_scenario_id } => {
                    Some(target_scenario_id.clone())
                }
                _ => None,
            },
        };
        if input.dry_run {
            return Ok(DeleteScenarioResult {
                deleted: false,
                scenario_id: scenario.id,
                deleted_rules: 0,
                moved_rules: if matches!(input.policy, ScenarioDeletePolicy::MoveRulesTo { .. }) {
                    rule_count
                } else {
                    0
                },
                fallback_to_default: scenario.is_active,
                preview: Some(preview),
            });
        }
        if matches!(input.policy, ScenarioDeletePolicy::RejectIfNotEmpty) && rule_count > 0 {
            return Err(ControlError::new(
                "SCENARIO_NOT_EMPTY",
                format!("scenario has {} rule(s)", rule_count),
            )
            .with_details(serde_json::json!({"ruleCount": rule_count})));
        }
        if scenario.is_active && !input.activate_default {
            return Err(ControlError::new(
                "SCENARIO_ACTIVE_DELETE_REQUIRES_FALLBACK",
                "deleting the active scenario requires activateDefault=true",
            ));
        }
        let default_id = Scenario::default_id(&service_id);
        let mut fallback = false;
        if scenario.is_active {
            self.repo
                .set_active_scenario(&service_id, &default_id)
                .await
                .map_err(ControlError::from)?;
            fallback = true;
        }
        let mut deleted_rules = 0usize;
        let mut moved_rules = 0usize;
        match &input.policy {
            ScenarioDeletePolicy::RejectIfNotEmpty => {}
            ScenarioDeletePolicy::DeleteRules => {
                let rules = self
                    .repo
                    .list_rules_scenario(&service_id, &input.scenario_id)
                    .await
                    .map_err(ControlError::from)?;
                for r in rules {
                    self.repo
                        .delete_rule(&r.id)
                        .await
                        .map_err(ControlError::from)?;
                    deleted_rules += 1;
                }
            }
            ScenarioDeletePolicy::MoveRulesTo { target_scenario_id } => {
                let target = self
                    .repo
                    .get_scenario(target_scenario_id)
                    .await
                    .map_err(ControlError::from)?
                    .ok_or_else(|| ControlError::not_found("scenario", target_scenario_id))?;
                if target.service_id != service_id || target.id == input.scenario_id {
                    return Err(ControlError::validation(
                        "target scenario must belong to same service and differ from source",
                        None,
                    ));
                }
                self.repo
                    .move_rules_to_scenario(&input.scenario_id, target_scenario_id)
                    .await
                    .map_err(ControlError::from)?;
                moved_rules = rule_count;
            }
        }
        self.repo
            .delete_scenario(&input.scenario_id)
            .await
            .map_err(ControlError::from)?;
        self.runtime.refresh(&service_id).await?;
        self.broadcast_scenarios(&service_id).await?;
        Ok(DeleteScenarioResult {
            deleted: true,
            scenario_id: scenario.id,
            deleted_rules,
            moved_rules,
            fallback_to_default: fallback,
            preview: None,
        })
    }

    pub async fn clone_scenario(&self, input: CloneScenarioInput) -> ControlResult<Scenario> {
        let source = self
            .repo
            .get_scenario(&input.source_scenario_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", &input.source_scenario_id))?;
        let service_id = source.service_id.clone();
        let lock = self.service_lock(&service_id);
        let _guard = lock.lock().await;
        let service = self.load_service(&service_id).await?;
        Self::check_expected(&service, input.expected_revision)?;
        let name = input.name.trim();
        if name.is_empty() || name == "default" {
            return Err(ControlError::field("name", "invalid scenario name"));
        }
        let scenarios = self
            .repo
            .list_scenarios(&service_id)
            .await
            .map_err(ControlError::from)?;
        if scenarios.iter().any(|s| s.name == name) {
            return Err(ControlError::new(
                "SCENARIO_NAME_CONFLICT",
                format!("scenario name already exists: {}", name),
            ));
        }
        let now = now_ms();
        let new_scenario = Scenario {
            id: format!("scn:{}:{}", service_id, Uuid::new_v4()),
            service_id: service_id.clone(),
            name: name.to_string(),
            is_default: false,
            is_active: false,
            created_at_ms: now,
            updated_at_ms: now,
            rule_count: None,
            revision: 0,
        };
        self.repo
            .save_scenario(&new_scenario)
            .await
            .map_err(ControlError::from)?;
        if input.include_rules {
            let rules = self
                .repo
                .list_rules_scenario(&service_id, &source.id)
                .await
                .map_err(ControlError::from)?;
            for rule in rules {
                let new_rule_id = format!("rule-{}", Uuid::new_v4());
                let mut cloned = rule.clone();
                cloned.id = new_rule_id.clone();
                cloned.scenario_id = new_scenario.id.clone();
                cloned.created_at = now;
                cloned.updated_at_ms = now;
                cloned.selected_variant_id = None;
                cloned.response_variants = Vec::new();
                self.repo
                    .save_rule(&cloned)
                    .await
                    .map_err(ControlError::from)?;
                let mut variant_map: HashMap<String, String> = HashMap::new();
                for variant in &rule.response_variants {
                    let new_variant_id = format!("var-{}", Uuid::new_v4());
                    variant_map.insert(variant.id.clone(), new_variant_id.clone());
                    let new_variant = MockResponseVariant {
                        id: new_variant_id,
                        rule_id: new_rule_id.clone(),
                        name: variant.name.clone(),
                        response: variant.response.clone(),
                    };
                    self.repo
                        .add_variant(&new_variant)
                        .await
                        .map_err(ControlError::from)?;
                }
                if let Some(old_selected) = &rule.selected_variant_id
                    && let Some(new_selected) = variant_map.get(old_selected)
                {
                    self.repo
                        .set_selected_variant(&new_rule_id, Some(new_selected))
                        .await
                        .map_err(ControlError::from)?;
                }
            }
        }
        let saved = self
            .repo
            .get_scenario(&new_scenario.id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("scenario", &new_scenario.id))?;
        self.runtime.refresh(&service_id).await?;
        self.broadcast_scenarios(&service_id).await?;
        Ok(saved)
    }

    // ==================== 事件 ====================

    pub async fn query_events(&self, query: EventQuery) -> ControlResult<EventPage> {
        self.events
            .query_events(query)
            .await
            .map_err(ControlError::from)
    }

    pub async fn count_events(&self, filter: EventFilter) -> ControlResult<u64> {
        self.events
            .count_events(filter)
            .await
            .map_err(ControlError::from)
    }

    pub async fn get_event(&self, id: &str) -> ControlResult<RequestEvent> {
        self.events.get_event(id).await.map_err(ControlError::from)
    }

    pub async fn clear_events(&self, filter: EventFilter) -> ControlResult<u64> {
        let deleted = self
            .events
            .clear_events(filter)
            .await
            .map_err(ControlError::from)?;
        self.emit(ChangeEvent::EventsCleared { deleted });
        Ok(deleted)
    }

    pub async fn export_events(
        &self,
        filter: EventFilter,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> ControlResult<crate::event::EventExport> {
        self.events
            .export_events(filter, limit, cursor)
            .await
            .map_err(ControlError::from)
    }

    pub fn mcp_safe_view(&self, event: &RequestEvent) -> RequestEvent {
        self.events.mcp_safe_view(event)
    }

    pub async fn event_to_rule(
        &self,
        input: EventToRuleInput,
    ) -> ControlResult<RuleConversionPreview> {
        let event = self.get_event(&input.event_id).await?;
        let safe = self.events.mcp_safe_view(&event);
        if safe.direction != EventDirection::Inbound {
            return Err(ControlError::validation(
                "only inbound events can be converted to rules",
                None,
            ));
        }
        if safe.response_status.is_none() {
            return Err(ControlError::validation(
                "event has no response to convert",
                None,
            ));
        }
        if safe.response_body_omitted {
            return Err(ControlError::new(
                "EVENT_BODY_TRUNCATED",
                "event body was omitted (raw mode or unsafe redaction); disable raw mode and re-record",
            )
            .with_details(serde_json::json!({"omitted": true})));
        }
        if safe.response_body_truncated && !input.confirm_truncated {
            return Err(ControlError::new(
                "EVENT_BODY_TRUNCATED",
                "event body was truncated; pass confirmTruncated=true to convert anyway",
            )
            .with_details(serde_json::json!({"omitted": false})));
        }
        let response =
            event_to_response_spec(&safe).map_err(|m| ControlError::validation(m, None))?;
        match &input.target {
            EventRuleTarget::NewRule {
                name,
                url_pattern,
                method,
                priority,
            } => {
                let service_id = input.service_id.clone().unwrap_or(safe.service_id.clone());
                let service = self.load_service(&service_id).await?;
                let scenario = self
                    .resolve_scenario_for_rule(&service_id, input.scenario_id.clone(), None)
                    .await?;
                let method = match method {
                    Some(m) => Method::parse(m).ok_or_else(|| {
                        ControlError::new("INVALID_METHOD", format!("invalid method: {}", m))
                    })?,
                    None => Method::parse(&safe.method).unwrap_or(Method::All),
                };
                let now = now_ms();
                let draft = MockRule {
                    id: format!("rule-{}", Uuid::new_v4()),
                    service_id: service_id.clone(),
                    scenario_id: scenario.id.clone(),
                    group_id: None,
                    name: name.clone(),
                    url_pattern: url_pattern.clone().unwrap_or_else(|| safe.path.clone()),
                    is_regex: false,
                    method,
                    priority: priority.unwrap_or(0),
                    enabled: true,
                    mode: RuleMode::Mock,
                    delay_ms: None,
                    conditions: RuleConditions::default(),
                    fault: None,
                    response: response.clone(),
                    response_variants: Vec::new(),
                    selected_variant_id: None,
                    source: RuleSource::Recorded,
                    requires_mode_choice: false,
                    created_at: now,
                    updated_at_ms: now,
                    revision: 0,
                };
                self.validate_rule_definition(&service, &draft).await?;
                let mut warnings = Vec::new();
                if safe.response_body_truncated {
                    warnings.push("event body was truncated".to_string());
                }
                if !input.apply {
                    return Ok(RuleConversionPreview {
                        event_id: safe.id.clone(),
                        response,
                        rule_draft: Some(draft.to_dto_json()),
                        warnings,
                        applied: false,
                        rule: None,
                    });
                }
                let saved = self
                    .create_rule(
                        &service_id,
                        RuleFields {
                            scenario_id: input.scenario_id.clone(),
                            name: Some(name.clone()),
                            url_pattern: Some(draft.url_pattern.clone()),
                            is_regex: Some(false),
                            method: Some(draft.method.as_str().to_string()),
                            enabled: Some(true),
                            mode: Some("mock".into()),
                            priority: Some(draft.priority),
                            response: Some(response.clone()),
                            source: Some("recorded".into()),
                            expected_revision: input.expected_revision,
                            ..Default::default()
                        },
                    )
                    .await?;
                Ok(RuleConversionPreview {
                    event_id: safe.id.clone(),
                    response,
                    rule_draft: Some(draft.to_dto_json()),
                    warnings,
                    applied: true,
                    rule: Some(saved.to_dto_json()),
                })
            }
            EventRuleTarget::Variant {
                rule_id,
                variant_name,
            } => {
                let rule = self.load_rule(rule_id).await?;
                let spec = response.clone();
                if !input.apply {
                    return Ok(RuleConversionPreview {
                        event_id: safe.id.clone(),
                        response,
                        rule_draft: None,
                        warnings: Vec::new(),
                        applied: false,
                        rule: None,
                    });
                }
                let variant_name = variant_name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| format!("recorded-{}", &safe.id[..8.min(safe.id.len())]));
                let existing = rule
                    .response_variants
                    .iter()
                    .find(|v| v.name == variant_name);
                let saved = if let Some(existing) = existing {
                    self.update_response_variant(UpdateVariantInput {
                        rule_id: Some(rule_id.clone()),
                        response_variant_id: existing.id.clone(),
                        name: None,
                        response: Some(spec),
                        kind: None,
                        content: None,
                        expected_revision: input.expected_revision,
                    })
                    .await?
                } else {
                    self.add_response_variant(AddVariantInput {
                        rule_id: rule_id.clone(),
                        name: variant_name,
                        response: Some(spec),
                        kind: None,
                        content: None,
                        activate: false,
                        expected_revision: input.expected_revision,
                    })
                    .await?
                };
                Ok(RuleConversionPreview {
                    event_id: safe.id.clone(),
                    response,
                    rule_draft: None,
                    warnings: Vec::new(),
                    applied: true,
                    rule: Some(saved.to_dto_json()),
                })
            }
        }
    }

    // ==================== 导入导出 ====================

    pub async fn export_config(
        &self,
        scope: ExportScope,
        format: ImportFormat,
    ) -> ControlResult<ExportResult> {
        self.transfer.export_config(scope, format).await
    }

    pub async fn import_config(&self, input: ImportConfigInput) -> ControlResult<ImportReport> {
        let mut prepared = self.transfer.prepare_import(input).await?;
        if let Some(batch) = prepared.batch.take() {
            let mut affected_map: Vec<String> = Vec::new();
            if let Err(e) = self.repo.apply_import_batch(&batch).await {
                return Err(ControlError::from(e));
            }
            affected_map.extend(prepared.stats.affected_services.clone());
            self.profiles.preload().await?;
            for id in &affected_map {
                if let Ok(Some(svc)) = self.repo.get_service(id).await {
                    self.events
                        .set_service_redaction(&svc.id, svc.redaction.clone());
                    if self.runtime.is_running(id).await {
                        let _ = self.runtime.refresh(id).await;
                    }
                    if let Ok(view) = self.runtime.get_view(id).await {
                        self.emit(ChangeEvent::ServiceStateChanged { service: view });
                    }
                }
                let _ = self.broadcast_scenarios(id).await;
            }
            prepared.stats.affected_services = affected_map;
            prepared.report.applied = Some(prepared.stats.clone());
        }
        Ok(prepared.report)
    }

    // ==================== Profile / KeyRef ====================

    pub async fn list_profiles(&self) -> ControlResult<Vec<BankProfileView>> {
        self.profiles.list_profiles().await
    }

    pub async fn get_profile(&self, id: &str) -> ControlResult<BankProfileView> {
        self.profiles.get_profile(id).await
    }

    pub async fn upsert_profile(
        &self,
        input: UpsertProfileInput,
    ) -> ControlResult<BankProfileView> {
        let view = self.profiles.upsert_profile(input).await?;
        self.runtime.refresh_all().await;
        self.emit(ChangeEvent::ProfilesChanged);
        Ok(view)
    }

    pub async fn delete_profile(&self, id: &str, force: bool) -> ControlResult<()> {
        let _ = self.profiles.get_profile(id).await?;
        let services = self
            .repo
            .services_using_profile(id)
            .await
            .map_err(ControlError::from)?;
        if !services.is_empty() && !force {
            return Err(ControlError::new(
                "PROFILE_IN_USE",
                format!("profile is used by {} service(s)", services.len()),
            )
            .with_details(serde_json::json!({"services": services})));
        }
        for sid in &services {
            let lock = self.service_lock(sid);
            let _guard = lock.lock().await;
            if let Ok(Some(mut svc)) = self.repo.get_service(sid).await {
                svc.profile_id = None;
                let saved = self
                    .repo
                    .save_service(&svc)
                    .await
                    .map_err(ControlError::from)?;
                self.events
                    .set_service_redaction(&saved.id, saved.redaction.clone());
                let _ = self.runtime.refresh(sid).await;
            }
        }
        self.profiles.delete_profile(id).await?;
        self.emit(ChangeEvent::ProfilesChanged);
        Ok(())
    }

    pub async fn list_key_refs(&self, profile_id: &str) -> ControlResult<Vec<KeyRefView>> {
        self.profiles.list_key_refs(profile_id).await
    }

    pub async fn upsert_key_ref(&self, input: UpsertKeyRefInput) -> ControlResult<KeyRefView> {
        let view = self.profiles.upsert_key_ref(input).await?;
        self.emit(ChangeEvent::ProfilesChanged);
        Ok(view)
    }

    pub async fn delete_key_ref(&self, id: &str) -> ControlResult<()> {
        self.profiles.delete_key_ref(id).await?;
        self.emit(ChangeEvent::ProfilesChanged);
        Ok(())
    }

    pub async fn test_key_ref(&self, input: TestKeyRefInput) -> ControlResult<KeyTestResult> {
        self.profiles.test_key_ref(input).await
    }

    pub async fn trigger_callback(
        &self,
        input: TriggerCallbackInput,
    ) -> ControlResult<CallbackResult> {
        let profile = self
            .repo
            .get_profile(&input.profile_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("profile", &input.profile_id))?;
        let callback = profile
            .callbacks
            .iter()
            .find(|c| c.id == input.callback_id || c.name == input.callback_id)
            .cloned()
            .ok_or_else(|| ControlError::new("CALLBACK_FAILED", "callback template not found"))?;
        if callback.body_script.is_some() && callback.body_template.is_none() {
            return Err(ControlError::new(
                "CALLBACK_FAILED",
                "bodyScript callbacks are not supported in M1",
            ));
        }
        if callback.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(callback.delay_ms)).await;
        }
        let body = callback.body_template.clone().map(|tpl| {
            let mut out = tpl;
            if let Some(ctx) = &input.context
                && let Some(obj) = ctx.as_object()
            {
                for (k, v) in obj {
                    let text = match v {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    out = out.replace(&format!("{{{{{}}}}}", k), &text);
                }
            }
            out
        });
        let mut headers = hyper::header::HeaderMap::new();
        for h in &callback.headers {
            if let (Ok(name), Ok(value)) = (
                hyper::header::HeaderName::from_bytes(h.name.as_bytes()),
                hyper::header::HeaderValue::from_str(&h.value),
            ) {
                headers.insert(name, value);
            }
        }
        let method = hyper::Method::from_bytes(callback.method.to_ascii_uppercase().as_bytes())
            .map_err(|_| ControlError::new("CALLBACK_FAILED", "invalid callback method"))?;
        let started = tokio::time::Instant::now();
        let client = crate::proxy::UpstreamClient::new();
        let request_body_raw: hyper::body::Bytes = body
            .clone()
            .map(hyper::body::Bytes::from)
            .unwrap_or_default();
        let resp = client
            .simple_request(
                method,
                &callback.url,
                headers,
                Some(request_body_raw.clone()),
                true,
                callback.timeout_ms.max(1),
                callback.timeout_ms.max(1),
                10 * 1024 * 1024,
            )
            .await;
        let duration_ms = started.elapsed().as_millis() as u64;
        let service_id = self
            .repo
            .services_using_profile(&profile.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .next()
            .unwrap_or_default();
        let mut event = RequestEvent::new_callback(
            service_id,
            profile.name.clone(),
            callback.method.clone(),
            callback.url.clone(),
        );
        event.profile_id = Some(profile.id.clone());
        event.response_source = Some("callback".into());
        event.total_duration_ms = duration_ms;
        let (ok, status, body_text, message, raw) = match resp {
            Ok(r) => {
                let text = String::from_utf8_lossy(&r.body).into_owned();
                event.response_status = Some(r.status);
                event.response_headers = r.headers.clone();
                event.upstream_status = Some(r.status);
                event.upstream_address = Some(r.address);
                (
                    (200..300).contains(&r.status),
                    Some(r.status),
                    Some(truncate_text(&text, 4096)),
                    None,
                    r.body,
                )
            }
            Err(e) => {
                event.error_code = Some("CALLBACK_FAILED".into());
                event.error_message = Some(e.to_string());
                (
                    false,
                    None,
                    None,
                    Some(e.to_string()),
                    hyper::body::Bytes::new(),
                )
            }
        };
        event.completed_at_ms = now_ms();
        let ct = Some("application/json;charset=UTF-8".to_string());
        self.events.capture(EventDraft {
            event,
            request_body_raw,
            response_body_raw: raw,
            request_content_type: callback
                .headers
                .iter()
                .find(|h| h.name.eq_ignore_ascii_case("content-type"))
                .map(|h| h.value.clone()),
            response_content_type: ct,
            service_redaction: None,
        });
        Ok(CallbackResult {
            ok,
            status,
            duration_ms,
            body: body_text,
            message,
        })
    }

    // ==================== Nacos ====================

    pub async fn list_nacos_connections(&self) -> ControlResult<Vec<NacosConnectionView>> {
        Ok(self.nacos.status().await?.connections)
    }

    pub async fn upsert_nacos_connection(
        &self,
        input: UpsertNacosConnectionInput,
    ) -> ControlResult<NacosConnectionView> {
        let all = self
            .repo
            .list_nacos_connections()
            .await
            .map_err(ControlError::from)?;
        let existing = match &input.id {
            Some(id) => all.iter().find(|c| &c.id == id).cloned(),
            None => all.iter().find(|c| c.key == input.key).cloned(),
        };
        if all
            .iter()
            .any(|c| c.key == input.key && existing.as_ref().map(|e| &e.id) != Some(&c.id))
        {
            return Err(ControlError::new(
                "ALREADY_EXISTS",
                format!("connection key already exists: {}", input.key),
            ));
        }
        let now = now_ms();
        let id = existing
            .as_ref()
            .map(|c| c.id.clone())
            .or_else(|| input.id.clone())
            .unwrap_or_else(|| format!("nacos-{}", Uuid::new_v4()));
        let old_mode = existing
            .as_ref()
            .map(|c| c.auth_mode)
            .unwrap_or(NacosAuthMode::None);
        let mode = input.auth_mode.unwrap_or(old_mode);
        if mode == NacosAuthMode::None
            && (input.username.is_some()
                || input.password.is_some()
                || input.password_env.is_some()
                || input.access_token.is_some()
                || input.access_token_env.is_some())
        {
            return Err(ControlError::validation(
                "auth_mode=none does not accept credential fields",
                None,
            ));
        }
        let mut password_secret_ref = existing
            .as_ref()
            .and_then(|c| c.password_secret_ref.clone());
        let mut password_env = existing.as_ref().and_then(|c| c.password_env.clone());
        let mut access_token_secret_ref = existing
            .as_ref()
            .and_then(|c| c.access_token_secret_ref.clone());
        let mut access_token_env = existing.as_ref().and_then(|c| c.access_token_env.clone());
        let mut username = input
            .username
            .clone()
            .or_else(|| existing.as_ref().and_then(|c| c.username.clone()));
        let mut old_secrets_to_delete: Vec<String> = Vec::new();

        if mode != old_mode {
            // 切换认证模式：清除不相关凭证
            if let Some(r) = password_secret_ref.take() {
                old_secrets_to_delete.push(r);
            }
            password_env = None;
            if let Some(r) = access_token_secret_ref.take() {
                old_secrets_to_delete.push(r);
            }
            access_token_env = None;
            if mode == NacosAuthMode::UsernamePassword {
                username = input.username.clone();
            } else {
                username = None;
            }
        }
        if mode == NacosAuthMode::None {
            if let Some(r) = password_secret_ref.take() {
                old_secrets_to_delete.push(r);
            }
            if let Some(r) = access_token_secret_ref.take() {
                old_secrets_to_delete.push(r);
            }
            password_env = None;
            access_token_env = None;
            username = None;
        } else if mode == NacosAuthMode::UsernamePassword {
            if input.password.is_some() && input.password_env.is_some() {
                return Err(ControlError::validation(
                    "password and password_env are mutually exclusive",
                    None,
                ));
            }
            if let Some(password) = &input.password {
                let secret_ref = password_secret_ref
                    .clone()
                    .unwrap_or_else(|| format!("nacos:pw:{}", Uuid::new_v4()));
                self.repo
                    .put_secret(&secret_ref, password.as_bytes())
                    .await
                    .map_err(ControlError::from)?;
                password_secret_ref = Some(secret_ref);
                password_env = None;
            } else if let Some(env) = &input.password_env {
                if let Some(r) = password_secret_ref.take() {
                    old_secrets_to_delete.push(r);
                }
                password_env = Some(env.clone());
            }
        } else if mode == NacosAuthMode::AccessToken {
            if input.access_token.is_some() && input.access_token_env.is_some() {
                return Err(ControlError::validation(
                    "access_token and access_token_env are mutually exclusive",
                    None,
                ));
            }
            if let Some(token) = &input.access_token {
                let secret_ref = access_token_secret_ref
                    .clone()
                    .unwrap_or_else(|| format!("nacos:token:{}", Uuid::new_v4()));
                self.repo
                    .put_secret(&secret_ref, token.as_bytes())
                    .await
                    .map_err(ControlError::from)?;
                access_token_secret_ref = Some(secret_ref);
                access_token_env = None;
            } else if let Some(env) = &input.access_token_env {
                if let Some(r) = access_token_secret_ref.take() {
                    old_secrets_to_delete.push(r);
                }
                access_token_env = Some(env.clone());
            }
        }
        let namespace = input
            .namespace
            .clone()
            .or_else(|| existing.as_ref().map(|c| c.namespace.clone()))
            .unwrap_or_else(|| "public".into());
        let group_name = input
            .group_name
            .clone()
            .or_else(|| existing.as_ref().map(|c| c.group_name.clone()))
            .unwrap_or_else(|| "DEFAULT_GROUP".into());
        let conn = NacosConnection {
            id: id.clone(),
            key: input.key.clone(),
            name: input.name.clone(),
            server_addr: input.server_addr.clone(),
            namespace: if namespace.trim().is_empty() {
                "public".into()
            } else {
                namespace
            },
            group_name: if group_name.trim().is_empty() {
                "DEFAULT_GROUP".into()
            } else {
                group_name
            },
            environment: input.environment.unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|c| c.environment)
                    .unwrap_or(NacosEnvironment::Unknown)
            }),
            auth_mode: mode,
            username,
            password_secret_ref,
            password_env,
            access_token_secret_ref,
            access_token_env,
            tls_verify: input
                .tls_verify
                .unwrap_or_else(|| existing.as_ref().map(|c| c.tls_verify).unwrap_or(true)),
            timeout_ms: input
                .timeout_ms
                .unwrap_or_else(|| existing.as_ref().map(|c| c.timeout_ms).unwrap_or(3000)),
            created_at_ms: existing.as_ref().map(|c| c.created_at_ms).unwrap_or(now),
            updated_at_ms: now,
        };
        NacosManager::validate_connection_config(&conn)?;
        self.repo
            .save_nacos_connection(&conn)
            .await
            .map_err(ControlError::from)?;
        for secret_ref in old_secrets_to_delete {
            let _ = self.repo.delete_secret(&secret_ref).await;
        }
        self.nacos.notify();
        self.emit(ChangeEvent::NacosStateChanged {
            service_id: None,
            connection_id: Some(conn.id.clone()),
        });
        Ok(self.nacos.connection_view(&conn).await)
    }

    pub async fn delete_nacos_connection(&self, id: &str) -> ControlResult<()> {
        let conn = self
            .repo
            .get_nacos_connection(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("connection", id))?;
        let services = self
            .repo
            .list_services()
            .await
            .map_err(ControlError::from)?;
        let in_use: Vec<String> = services
            .iter()
            .filter(|s| {
                let upstream_uses = matches!(&s.upstream, UpstreamConfig::Nacos { connection_id, .. } if connection_id == id);
                let register_uses = s.nacos_register.as_ref().is_some_and(|r| r.connection_id == id);
                upstream_uses || register_uses
            })
            .map(|s| s.id.clone())
            .collect();
        if !in_use.is_empty() {
            return Err(ControlError::new(
                "NACOS_CONNECTION_IN_USE",
                "connection is referenced by services",
            )
            .with_details(serde_json::json!({"services": in_use})));
        }
        if let Some(r) = &conn.password_secret_ref {
            let _ = self.repo.delete_secret(r).await;
        }
        if let Some(r) = &conn.access_token_secret_ref {
            let _ = self.repo.delete_secret(r).await;
        }
        self.repo
            .delete_nacos_connection(id)
            .await
            .map_err(ControlError::from)?;
        self.nacos.notify();
        self.emit(ChangeEvent::NacosStateChanged {
            service_id: None,
            connection_id: Some(id.to_string()),
        });
        Ok(())
    }

    pub async fn test_nacos_connection(&self, id: &str) -> ControlResult<NacosTestResult> {
        self.nacos.test_connection(id).await
    }

    pub async fn get_nacos_status(
        &self,
        service_id: Option<String>,
    ) -> ControlResult<NacosStatusResponse> {
        let mut status = self.nacos.status().await?;
        if let Some(sid) = service_id {
            status.registrations.retain(|k, _| k == &sid);
        }
        Ok(status)
    }

    pub async fn retry_nacos_registration(&self, service_id: &str) -> ControlResult<()> {
        self.nacos.retry_registration(service_id)
    }
}

fn parse_mode(mode: Option<&str>) -> ControlResult<Option<RuleMode>> {
    match mode {
        None => Ok(None),
        Some("mock") => Ok(Some(RuleMode::Mock)),
        Some("forward") => Ok(Some(RuleMode::Forward)),
        Some("record") => Ok(Some(RuleMode::Record)),
        Some("mock_and_record") => Ok(Some(RuleMode::MockAndRecord)),
        Some(other) => Err(ControlError::validation(
            format!("invalid mode: {}", other),
            None,
        )),
    }
}

fn parse_source(source: Option<&str>) -> ControlResult<RuleSource> {
    match source {
        None | Some("manual") => Ok(RuleSource::Manual),
        Some("recorded") => Ok(RuleSource::Recorded),
        Some("har") => Ok(RuleSource::Har),
        Some("openapi") => Ok(RuleSource::OpenApi),
        Some(other) => Err(ControlError::validation(
            format!("invalid source: {}", other),
            None,
        )),
    }
}

fn parse_response_kind(kind: Option<&str>) -> ControlResult<Option<ResponseKind>> {
    match kind {
        None => Ok(None),
        Some("static") => Ok(Some(ResponseKind::Static)),
        Some("script") => Ok(Some(ResponseKind::Script)),
        Some(other) => Err(ControlError::validation(
            format!("invalid response kind: {}", other),
            None,
        )),
    }
}

fn validate_conditions(conditions: &RuleConditions) -> ControlResult<()> {
    for c in conditions.headers.iter().chain(conditions.query.iter()) {
        if c.name.trim().is_empty() {
            return Err(ControlError::new(
                "INVALID_CONDITION",
                "condition name must not be empty",
            ));
        }
        match c.op {
            ConditionOp::Equals => {
                if c.value.is_none() {
                    return Err(ControlError::new(
                        "INVALID_CONDITION",
                        format!("condition {} requires value for equals", c.name),
                    ));
                }
            }
            ConditionOp::Exists => {
                if c.value.as_deref().is_some_and(|v| !v.is_empty()) {
                    return Err(ControlError::new(
                        "INVALID_CONDITION",
                        format!("condition {} must not have value for exists", c.name),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn validate_variant_response(
    response: &MockResponseSpec,
    profile_charset: Option<Charset>,
    scripts: &ScriptEngine,
) -> ControlResult<()> {
    validate_response_spec(response, profile_charset)
        .map_err(|e| ControlError::new(e.code, e.message))?;
    if response.kind == ResponseKind::Script {
        scripts
            .validate(&response.body)
            .map_err(|e| ControlError::new("INVALID_SCRIPT", e.to_string()))?;
    }
    Ok(())
}

fn truncate_text(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        let mut end = max;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &s[..end])
    }
}

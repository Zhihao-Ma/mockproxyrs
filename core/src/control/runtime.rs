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

//! 服务运行时管理（生命周期、bind、快照刷新、Nacos reconcile 触发）

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::{RwLock, broadcast, watch};

use crate::control::error::{ControlError, ControlResult};
use crate::control::nacos::NacosManager;
use crate::control::profile::ProfileService;
use crate::control::settings::SettingsService;
use crate::domain::{
    MockService, MockServiceDetail, NacosRegistrationState, ServiceState, UpstreamConfig,
};
use crate::event::{ChangeEvent, EventService, EventSink};
use crate::mock::crypto::KeyResolver;
use crate::mock::{ScriptEngine, ScriptPoolConfig};
use crate::proxy::matcher::RuleSnapshot;
use crate::proxy::server::{NacosUpstreamResolver, ProxyDeps, ProxyServer, RuntimeConfig};
use crate::repository::MockRepository;

pub struct RunningService {
    pub service_id: String,
    pub bound_addr: SocketAddr,
    pub runtime: Arc<ProxyServer>,
    pub shutdown: watch::Sender<bool>,
    pub join: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

pub struct ServiceRuntimeManager {
    repo: Arc<dyn MockRepository>,
    events: Arc<EventService>,
    settings: Arc<SettingsService>,
    profiles: Arc<ProfileService>,
    nacos: Arc<NacosManager>,
    scripts: Arc<ScriptEngine>,
    change_tx: broadcast::Sender<ChangeEvent>,
    running: RwLock<HashMap<String, Arc<RunningService>>>,
    states: RwLock<HashMap<String, (ServiceState, Option<String>)>>,
    lifecycle_locks: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl ServiceRuntimeManager {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repo: Arc<dyn MockRepository>,
        events: Arc<EventService>,
        settings: Arc<SettingsService>,
        profiles: Arc<ProfileService>,
        nacos: Arc<NacosManager>,
        change_tx: broadcast::Sender<ChangeEvent>,
    ) -> Arc<Self> {
        let app = settings.get();
        let scripts = Arc::new(
            ScriptEngine::with_config(ScriptPoolConfig {
                timeout_ms: app.limits.script_timeout_ms,
                queue_timeout_ms: app.limits.script_queue_timeout_ms,
                max_concurrency: app.limits.script_max_concurrency,
                ..ScriptPoolConfig::default()
            })
            .unwrap_or_else(|_| ScriptEngine::new().expect("default script engine")),
        );
        Arc::new(Self {
            repo,
            events,
            settings,
            profiles,
            nacos,
            scripts,
            change_tx,
            running: RwLock::new(HashMap::new()),
            states: RwLock::new(HashMap::new()),
            lifecycle_locks: std::sync::Mutex::new(HashMap::new()),
        })
    }

    fn lifecycle_lock(&self, service_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.lifecycle_locks.lock().unwrap();
        map.entry(service_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub async fn is_running(&self, service_id: &str) -> bool {
        self.running.read().await.contains_key(service_id)
    }

    pub async fn running_count(&self) -> usize {
        self.running.read().await.len()
    }

    pub fn broadcast_change(&self, event: ChangeEvent) {
        let _ = self.change_tx.send(event);
    }

    async fn set_state(&self, service_id: &str, state: ServiceState, error: Option<String>) {
        self.states
            .write()
            .await
            .insert(service_id.to_string(), (state, error));
    }

    pub async fn state_of(&self, service_id: &str) -> (ServiceState, Option<String>) {
        self.states
            .read()
            .await
            .get(service_id)
            .cloned()
            .unwrap_or((ServiceState::Stopped, None))
    }

    pub async fn build_snapshot(&self, service: &MockService) -> ControlResult<RuleSnapshot> {
        let scenarios = self
            .repo
            .list_scenarios(&service.id)
            .await
            .map_err(ControlError::from)?;
        let rules = self
            .repo
            .list_rules(&service.id)
            .await
            .map_err(ControlError::from)?;
        Ok(RuleSnapshot::build(
            &service.id,
            service.revision,
            scenarios,
            rules,
        ))
    }

    async fn build_runtime_config(
        &self,
        service: &MockService,
        bound_port: Option<u16>,
    ) -> RuntimeConfig {
        let app = self.settings.get();
        let profile_charset = self
            .profiles
            .default_charset_of(service.profile_id.as_deref())
            .await;
        let advertise_addr = service.nacos_register.as_ref().and_then(|reg| {
            if reg.enabled {
                bound_port.map(|port| format!("{}:{}", reg.advertise_ip.trim(), port))
            } else {
                None
            }
        });
        let script_timeout_ms = app.limits.script_timeout_ms;
        RuntimeConfig {
            service: service.clone(),
            limits: app.limits,
            profile_default_charset: profile_charset,
            scenario_override: app.scenario_override,
            advertise_addr,
            script_timeout_ms,
        }
    }

    pub async fn view_for(&self, service: MockService) -> MockServiceDetail {
        let running = self.running.read().await.get(&service.id).cloned();
        let (state, last_error) = self.state_of(&service.id).await;
        let mut detail = MockServiceDetail::from_service(service.clone(), running.is_some());
        if let Some(r) = &running {
            detail.state = ServiceState::Running;
            detail.bound_addr = Some(r.bound_addr.to_string());
            detail.last_error = None;
        } else {
            detail.state = state;
            detail.last_error = last_error;
        }
        let reg_state = self.nacos.registration_state(&service.id);
        let register_enabled = service
            .nacos_register
            .as_ref()
            .map(|r| r.enabled)
            .unwrap_or(false);
        if register_enabled || reg_state != NacosRegistrationState::Disabled {
            detail.nacos_registration = Some(reg_state);
        }
        detail
    }

    pub async fn list_views(&self) -> ControlResult<Vec<MockServiceDetail>> {
        let services = self
            .repo
            .list_services()
            .await
            .map_err(ControlError::from)?;
        let mut out = Vec::with_capacity(services.len());
        for s in services {
            out.push(self.view_for(s).await);
        }
        Ok(out)
    }

    pub async fn get_view(&self, service_id: &str) -> ControlResult<MockServiceDetail> {
        let service = self
            .repo
            .get_service(service_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("service", service_id))?;
        Ok(self.view_for(service).await)
    }

    pub async fn start_service(&self, service_id: &str) -> ControlResult<MockServiceDetail> {
        let lock = self.lifecycle_lock(service_id);
        let _guard = lock.lock().await;
        self.start_locked(service_id).await
    }

    async fn start_locked(&self, service_id: &str) -> ControlResult<MockServiceDetail> {
        if self.running.read().await.contains_key(service_id) {
            return Err(ControlError::new(
                "SERVICE_ALREADY_RUNNING",
                format!("service {} is already running", service_id),
            ));
        }
        let service = self
            .repo
            .get_service(service_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("service", service_id))?;
        let addr: SocketAddr = service.listen_addr.parse().map_err(|e| {
            ControlError::new(
                "INVALID_ADDRESS",
                format!("invalid listen_addr {}: {}", service.listen_addr, e),
            )
        })?;
        if let Some(profile_id) = &service.profile_id
            && self
                .repo
                .get_profile(profile_id)
                .await
                .map_err(ControlError::from)?
                .is_none()
        {
            return Err(ControlError::not_found("profile", profile_id));
        }
        if service.nacos_register.as_ref().is_some_and(|r| r.enabled) {
            self.nacos.validate_registration(&service).await?;
        }
        let snapshot = self.build_snapshot(&service).await?;
        self.set_state(service_id, ServiceState::Starting, None)
            .await;
        let listener = match TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                let code = if e.kind() == std::io::ErrorKind::AddrInUse {
                    "PORT_IN_USE"
                } else {
                    "SERVICE_BIND_FAILED"
                };
                let message = format!("failed to bind {}: {}", addr, e);
                self.set_state(service_id, ServiceState::Error, Some(message.clone()))
                    .await;
                let view = self.view_for(service).await;
                self.broadcast_change(ChangeEvent::ServiceStateChanged { service: view });
                return Err(ControlError::new(code, message));
            }
        };
        let bound_addr = listener.local_addr().map_err(|e| {
            ControlError::new("SERVICE_BIND_FAILED", format!("local_addr failed: {}", e))
        })?;
        let runtime_config = self
            .build_runtime_config(&service, Some(bound_addr.port()))
            .await;
        let event_sink: Arc<dyn EventSink> = self.events.clone();
        let key_resolver: Arc<dyn KeyResolver> = self.profiles.clone();
        let nacos_resolver: Arc<dyn NacosUpstreamResolver> = self.nacos.clone();
        let deps = ProxyDeps {
            event_sink: Some(event_sink),
            key_resolver: Some(key_resolver),
            nacos_resolver: Some(nacos_resolver),
        };
        let runtime = ProxyServer::new(runtime_config, snapshot, self.scripts.clone(), deps);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let serve_runtime = runtime.clone();
        let join = tokio::spawn(async move {
            serve_runtime.serve(listener, shutdown_rx).await;
        });
        self.running.write().await.insert(
            service_id.to_string(),
            Arc::new(RunningService {
                service_id: service_id.to_string(),
                bound_addr,
                runtime,
                shutdown: shutdown_tx,
                join: tokio::sync::Mutex::new(Some(join)),
            }),
        );
        self.set_state(service_id, ServiceState::Running, None)
            .await;
        let view = self.view_for(service.clone()).await;
        self.broadcast_change(ChangeEvent::ServiceStateChanged { service: view });
        if let Err(e) = self
            .nacos
            .set_desired(service_id, &service, bound_addr.port())
            .await
        {
            log::warn!("nacos set_desired failed for {}: {}", service_id, e);
        }
        self.get_view(service_id).await
    }

    pub async fn stop_service(&self, service_id: &str) -> ControlResult<MockServiceDetail> {
        let lock = self.lifecycle_lock(service_id);
        let _guard = lock.lock().await;
        self.stop_locked(service_id).await
    }

    async fn stop_locked(&self, service_id: &str) -> ControlResult<MockServiceDetail> {
        let Some(running) = self.running.write().await.remove(service_id) else {
            return Err(ControlError::new(
                "SERVICE_NOT_RUNNING",
                format!("service {} is not running", service_id),
            ));
        };
        self.set_state(service_id, ServiceState::Stopping, None)
            .await;
        // Nacos 注销（最多 2s，失败不阻塞本地停止）
        let deregister_result = tokio::time::timeout(
            Duration::from_secs(2),
            self.nacos.deregister_service(service_id),
        )
        .await;
        let mut deregister_error = None;
        match deregister_result {
            Ok(Some(err)) => {
                deregister_error = Some(format!("nacos deregister failed: {}", err));
                log::warn!(
                    "service {}: {}",
                    service_id,
                    deregister_error.as_deref().unwrap_or("")
                );
            }
            Err(_) => {
                deregister_error = Some("nacos deregister timed out after 2s".into());
            }
            _ => {}
        }
        let _ = running.shutdown.send(true);
        if let Some(join) = running.join.lock().await.take() {
            let mut join = join;
            if tokio::time::timeout(Duration::from_secs(2), &mut join)
                .await
                .is_err()
            {
                join.abort();
            }
        }
        self.set_state(service_id, ServiceState::Stopped, deregister_error.clone())
            .await;
        let view = self.get_view(service_id).await?;
        self.broadcast_change(ChangeEvent::ServiceStateChanged {
            service: view.clone(),
        });
        Ok(view)
    }

    pub async fn restart_service(&self, service_id: &str) -> ControlResult<MockServiceDetail> {
        let lock = self.lifecycle_lock(service_id);
        let _guard = lock.lock().await;
        let was_running = self.running.read().await.contains_key(service_id);
        if was_running {
            let _ = self.stop_locked(service_id).await;
        } else {
            let _ = self.nacos.deregister_service(service_id).await;
        }
        self.start_locked(service_id).await
    }

    /// 服务配置/规则/场景变更后刷新运行中实例的 runtime config + snapshot
    pub async fn refresh(&self, service_id: &str) -> ControlResult<()> {
        let service = self
            .repo
            .get_service(service_id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("service", service_id))?;
        let snapshot = self.build_snapshot(&service).await?;
        let running = self.running.read().await.get(service_id).cloned();
        if let Some(running) = running {
            let config = self
                .build_runtime_config(&service, Some(running.bound_addr.port()))
                .await;
            running.runtime.update_runtime(config);
            let _ = running.runtime.update_snapshot(snapshot);
            if service.nacos_register.as_ref().is_some_and(|r| r.enabled) {
                let _ = self
                    .nacos
                    .set_desired(service_id, &service, running.bound_addr.port())
                    .await;
            } else if self.nacos.registration_state(service_id) != NacosRegistrationState::Disabled
            {
                let _ = self.nacos.deregister_service(service_id).await;
            }
        }
        Ok(())
    }

    /// 设置变更后刷新所有运行中服务的 runtime config（limits/scenarioOverride/profile charset）
    pub async fn refresh_all(&self) {
        let ids: Vec<String> = self.running.read().await.keys().cloned().collect();
        for id in ids {
            if let Err(e) = self.refresh(&id).await {
                log::warn!("refresh runtime {} failed: {}", id, e);
            }
        }
    }

    pub async fn shutdown_all(&self) {
        let ids: Vec<String> = self.running.read().await.keys().cloned().collect();
        let fut = async {
            for id in ids {
                let lock = self.lifecycle_lock(&id);
                let _guard = lock.lock().await;
                let _ = self.stop_locked(&id).await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), fut).await;
    }

    /// 更新服务对象后，若运行中：listen_addr 变更由调用方重启，否则热更新
    pub async fn update_service_hot(&self, service_id: &str) -> ControlResult<()> {
        self.refresh(service_id).await
    }

    pub fn upstream_kind(service: &MockService) -> &'static str {
        match service.upstream {
            UpstreamConfig::None => "none",
            UpstreamConfig::Fixed { .. } => "fixed",
            UpstreamConfig::Nacos { .. } => "nacos",
        }
    }
}

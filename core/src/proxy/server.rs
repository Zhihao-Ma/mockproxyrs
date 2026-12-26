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

//! 代理运行时：请求链路、故障注入、模式分支与事件采集

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use async_trait::async_trait;
use bytes::BytesMut;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderMap, HeaderName};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::watch;
use uuid::Uuid;

use crate::domain::{
    Charset, FaultConfig, HeaderEntry, LimitsSettings, MockResponseSpec, MockRule, MockService,
    RequestEvent, ResponseKind, RuleMode, ScenarioOverrideSettings, UpstreamConfig, now_ms,
};
use crate::error::MockproxyrsError;
use crate::event::{EventDraft, EventSink};
use crate::mock::crypto::KeyResolver;
use crate::mock::{RequestContext, ScriptEngine, ScriptHostContext, parse_query_multi};
use crate::proxy::client::{
    UpstreamClient, UpstreamError, UpstreamRequest, strip_hop_by_hop_headers,
};
use crate::proxy::matcher::{MatchResult, RuleSnapshot};
use crate::proxy::response::{
    BuiltResponse, build_error_response, build_from_parts, build_from_spec, built_to_http,
    content_type_of_headers, fault_to_spec,
};
use private::collect_sensitive_values;

pub struct ProxyError(pub String);

impl std::fmt::Debug for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProxyError({})", self.0)
    }
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProxyError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NacosResolvedTarget {
    pub base_url: String,
    pub address: String,
    pub stale: bool,
}

#[derive(Debug, Clone)]
pub enum ResolveUpstreamError {
    NoInstance,
    Unavailable(String),
}

#[async_trait]
pub trait NacosUpstreamResolver: Send + Sync {
    async fn resolve_nacos(
        &self,
        connection_id: &str,
        service_name: &str,
        namespace: Option<&str>,
        group: Option<&str>,
        healthy_only: bool,
        exclude_addr: Option<&str>,
    ) -> std::result::Result<NacosResolvedTarget, ResolveUpstreamError>;
}

#[derive(Clone, Default)]
pub struct ProxyDeps {
    pub event_sink: Option<Arc<dyn EventSink>>,
    pub key_resolver: Option<Arc<dyn KeyResolver>>,
    pub nacos_resolver: Option<Arc<dyn NacosUpstreamResolver>>,
}

impl std::fmt::Debug for ProxyDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyDeps")
            .field("has_event_sink", &self.event_sink.is_some())
            .field("has_key_resolver", &self.key_resolver.is_some())
            .field("has_nacos_resolver", &self.nacos_resolver.is_some())
            .finish()
    }
}

/// 运行时配置快照（服务字段热更新时整体替换）
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub service: MockService,
    pub limits: LimitsSettings,
    pub profile_default_charset: Option<Charset>,
    pub scenario_override: ScenarioOverrideSettings,
    /// 本进程对外 advertise 地址（Nacos 自排除用 ip:port）
    pub advertise_addr: Option<String>,
    pub script_timeout_ms: u64,
}

/// Mock 响应构建结果（mock 与 mock_and_record 共用）
enum MockBuildOutcome {
    Built {
        built: BuiltResponse,
        source: &'static str,
    },
    Error {
        status: u16,
        code: String,
        message: String,
    },
}

/// 上游转发尝试结果（forward / record / mock_and_record 共用）
enum ForwardAttempt {
    Upstream {
        built: BuiltResponse,
        raw: Bytes,
        content_type: Option<String>,
    },
    Error {
        status: u16,
        code: &'static str,
        message: String,
    },
}

/// 代理运行时（绑定后可调用 serve）
pub struct ProxyServer {
    runtime: Arc<ArcSwap<RuntimeConfig>>,
    snapshot: Arc<ArcSwap<RuleSnapshot>>,
    upstream: Arc<UpstreamClient>,
    scripts: Arc<ScriptEngine>,
    deps: ProxyDeps,
    bound_addr: OnceLock<SocketAddr>,
}

impl ProxyServer {
    pub fn new(
        runtime: RuntimeConfig,
        snapshot: RuleSnapshot,
        scripts: Arc<ScriptEngine>,
        deps: ProxyDeps,
    ) -> Arc<Self> {
        Arc::new(Self {
            runtime: Arc::new(ArcSwap::from_pointee(runtime)),
            snapshot: Arc::new(ArcSwap::from_pointee(snapshot)),
            upstream: Arc::new(UpstreamClient::new()),
            scripts,
            deps,
            bound_addr: OnceLock::new(),
        })
    }

    pub fn runtime_config(&self) -> Arc<RuntimeConfig> {
        self.runtime.load_full()
    }

    pub fn snapshot(&self) -> Arc<RuleSnapshot> {
        self.snapshot.load_full()
    }

    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.bound_addr.get().copied()
    }

    pub fn update_runtime(&self, runtime: RuntimeConfig) {
        self.runtime.store(Arc::new(runtime));
    }

    /// CAS 交换快照：仅接受更高 revision
    pub fn update_snapshot(&self, snapshot: RuleSnapshot) -> bool {
        let current = self.snapshot.load();
        if snapshot.revision <= current.revision {
            return false;
        }
        drop(current);
        self.snapshot.store(Arc::new(snapshot));
        true
    }

    /// 接受新连接直到 shutdown 信号
    pub async fn serve(
        self: Arc<Self>,
        listener: TcpListener,
        mut shutdown_rx: watch::Receiver<bool>,
    ) {
        if let Ok(addr) = listener.local_addr() {
            let _ = self.bound_addr.set(addr);
        }
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let this = self.clone();
                            let mut conn_shutdown = shutdown_rx.clone();
                            tokio::spawn(async move {
                                let io = TokioIo::new(stream);
                                let service = service_fn(move |req| {
                                    let this = this.clone();
                                    async move { this.handle_request(req).await }
                                });
                                let conn = http1::Builder::new().serve_connection(io, service);
                                tokio::pin!(conn);
                                tokio::select! {
                                    res = conn.as_mut() => {
                                        if let Err(e) = res {
                                            log::debug!("proxy connection ended: {}", e);
                                        }
                                    }
                                    _ = conn_shutdown.changed() => {
                                        conn.as_mut().graceful_shutdown();
                                        let _ = tokio::time::timeout(Duration::from_secs(1), conn).await;
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            log::warn!("proxy accept failed: {}", e);
                        }
                    }
                }
                _ = shutdown_rx.changed() => break,
            }
        }
    }

    async fn handle_request(
        self: Arc<Self>,
        req: Request<Incoming>,
    ) -> Result<Response<Full<Bytes>>, ProxyError> {
        let started = Instant::now();
        let runtime = self.runtime.load_full();
        let snapshot = self.snapshot.load_full();
        let request_id = Uuid::new_v4().to_string();
        let (parts, mut incoming) = req.into_parts();
        let method = parts.method.clone();
        let method_str = method.as_str().to_string();
        let url = parts
            .uri
            .path_and_query()
            .map(|pq| pq.as_str().to_string())
            .unwrap_or_else(|| "/".to_string());
        let _path = parts.uri.path().to_string();
        let _query = parts.uri.query().unwrap_or("").to_string();
        let header_map = parts.headers.clone();
        let header_entries: Vec<HeaderEntry> = header_map
            .iter()
            .map(|(name, value)| {
                HeaderEntry::new(
                    name.as_str(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let headers_multi = headers_multi_map(&header_map);
        let headers_compat: BTreeMap<String, String> = headers_multi
            .iter()
            .map(|(k, v)| (k.clone(), v.join(", ")))
            .collect();
        let request_ct = header_map
            .get(hyper::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let request_charset = request_ct
            .as_deref()
            .and_then(|ct| MockResponseSpec::content_type_charset(ct).ok().flatten());

        // 读取请求体（有上限）
        let max_request = runtime.limits.max_request_bytes;
        let mut buf = BytesMut::new();
        let mut too_large = false;
        let mut body_read_error: Option<String> = None;
        loop {
            match incoming.frame().await {
                None => break,
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        if buf.len() + data.len() > max_request {
                            too_large = true;
                            break;
                        }
                        buf.extend_from_slice(&data);
                    }
                }
                Some(Err(e)) => {
                    body_read_error = Some(e.to_string());
                    break;
                }
            }
        }
        let body_bytes = buf.freeze();
        let body_text = String::from_utf8_lossy(&body_bytes).into_owned();
        let query_values = parse_query_multi(&url);
        let _query_first: BTreeMap<String, String> = query_values
            .iter()
            .map(|(k, v)| (k.clone(), v.first().cloned().unwrap_or_default()))
            .collect();
        let ctx = RequestContext::from_parts(
            request_id.clone(),
            method_str.clone(),
            url.clone(),
            headers_compat,
            body_bytes.clone(),
            body_text,
            request_charset,
            runtime.service.profile_id.clone(),
        );
        let mut base_event = RequestEvent::new(
            runtime.service.id.clone(),
            runtime.service.name.clone(),
            method_str.clone(),
            url.clone(),
        );
        base_event.id = request_id.clone();
        base_event.request_id = request_id.clone();
        base_event.profile_id = runtime.service.profile_id.clone();
        base_event.request_headers = header_entries.clone();
        base_event.created_at_ms = now_ms();

        let meta = RequestMeta {
            request_id: request_id.clone(),
            method: method_str.clone(),
            url: url.clone(),
            request_ct: request_ct.clone(),
        };
        let mut ex = Exchange {
            runtime: runtime.clone(),
            meta,
            base_event,
            body: body_bytes.clone(),
            header_map: header_map.clone(),
            method: method.clone(),
            ctx: ctx.clone(),
            started,
            request_headers: header_entries,
        };

        if too_large {
            let mut event = ex.base_event.clone();
            event.unmatched_reason = Some("PATH_NOT_MATCHED".into());
            return Ok(self.finish_error(
                &ex,
                event,
                413,
                "BODY_TOO_LARGE",
                &format!("request body exceeds {} bytes", max_request),
            ));
        }
        if let Some(err) = body_read_error {
            let event = ex.base_event.clone();
            return Ok(self.finish_error(
                &ex,
                event,
                400,
                "INVALID_REQUEST",
                &format!("failed to read request body: {}", err),
            ));
        }

        let override_header_value = if runtime.scenario_override.enabled {
            headers_multi
                .get(&runtime.scenario_override.header_name.to_ascii_lowercase())
                .and_then(|v| v.first())
                .cloned()
        } else {
            None
        };
        let match_result = snapshot.match_request(
            &method_str,
            &url,
            &headers_multi,
            &ctx.query_values,
            override_header_value.as_deref(),
        );

        if let MatchResult::ScenarioNotFound { name } = &match_result {
            let event = ex.base_event.clone();
            return Ok(self.finish_error(
                &ex,
                event,
                400,
                "SCENARIO_NOT_FOUND",
                &format!("scenario requested by header not found: {}", name),
            ));
        }

        let (matched_rule, scenario_id, scenario_name, match_reason, unmatched_reason) =
            match &match_result {
                MatchResult::Matched {
                    rule,
                    match_reason,
                    scenario_id,
                    scenario_name,
                    ..
                } => (
                    Some(rule.clone()),
                    Some(scenario_id.clone()),
                    Some(scenario_name.clone()),
                    Some(*match_reason),
                    None,
                ),
                MatchResult::Unmatched {
                    reason,
                    scenario_id,
                    scenario_name,
                } => (
                    None,
                    Some(scenario_id.clone()),
                    Some(scenario_name.clone()),
                    None,
                    Some(*reason),
                ),
                MatchResult::ScenarioNotFound { .. } => unreachable!(),
            };

        ex.base_event.scenario_id = scenario_id;
        ex.base_event.scenario_name = scenario_name;
        ex.base_event.match_reason = match_reason.map(|r| r.to_string());
        ex.base_event.unmatched_reason = unmatched_reason.map(|r| r.as_str().to_string());
        if let Some(rule) = &matched_rule {
            ex.base_event.matched_rule_id = Some(rule.id.clone());
            ex.base_event.matched_rule_name = rule.name.clone();
            ex.base_event.matched_variant_id = rule.effective_variant_id().map(str::to_string);
            ex.base_event.mode = Some(rule.mode);
            ex.base_event.is_mock = matches!(rule.mode, RuleMode::Mock | RuleMode::MockAndRecord);
            ex.base_event.is_recording =
                matches!(rule.mode, RuleMode::Record | RuleMode::MockAndRecord);
        }

        let Some(rule) = matched_rule else {
            // 未命中：有上游则自动转发，否则 404
            if matches!(runtime.service.upstream, UpstreamConfig::None) {
                let event = ex.base_event.clone();
                return Ok(self.finish_error(
                    &ex,
                    event,
                    404,
                    "NO_ROUTE",
                    "no rule matched and no upstream is configured",
                ));
            }
            let mut event = ex.base_event.clone();
            event.mode = Some(RuleMode::Forward);
            event.unmatched_reason = ex.base_event.unmatched_reason.clone();
            return Ok(self.handle_forward(&ex, event, false).await);
        };

        if let Some(delay_ms) = rule.delay_ms.filter(|d| *d > 0) {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        if let Some(fault) = &rule.fault {
            return self.handle_fault(&ex, &rule, fault).await;
        }
        match rule.mode {
            RuleMode::Mock => Ok(self.handle_mock(&ex, &rule).await),
            RuleMode::Forward => {
                let event = ex.base_event.clone();
                Ok(self.handle_forward(&ex, event, false).await)
            }
            RuleMode::Record => {
                let event = ex.base_event.clone();
                Ok(self.handle_forward(&ex, event, true).await)
            }
            RuleMode::MockAndRecord => Ok(self.handle_mock_and_record(&ex, &rule).await),
        }
    }

    async fn build_mock_outcome(&self, ex: &Exchange, rule: &MockRule) -> MockBuildOutcome {
        let spec = rule.effective_response().clone();
        let profile_default = ex.runtime.profile_default_charset;
        let is_head = ex.meta.method.eq_ignore_ascii_case("HEAD");
        if spec.kind == ResponseKind::Script {
            let default_charset = match spec.effective_charset(profile_default) {
                Ok(c) => c,
                Err(e) => {
                    return MockBuildOutcome::Error {
                        status: 500,
                        code: "INVALID_RESPONSE".into(),
                        message: e,
                    };
                }
            };
            let host = ScriptHostContext {
                default_response: spec.clone(),
                default_charset,
                profile_id: ex.runtime.service.profile_id.clone(),
                key_resolver: self.deps.key_resolver.clone(),
                sensitive_values: collect_sensitive_values(
                    &ex.request_headers,
                    &ex.runtime.service,
                ),
                timeout_ms: ex.runtime.script_timeout_ms,
            };
            match self
                .scripts
                .execute(ex.ctx.clone(), spec.body.clone(), host)
                .await
            {
                Ok(script_resp) => {
                    let body = script_resp.body;
                    match build_from_parts(
                        script_resp.status,
                        &script_resp.headers,
                        script_resp.content_type.as_deref(),
                        script_resp.charset,
                        body,
                        profile_default,
                        is_head,
                    ) {
                        Ok(built) => MockBuildOutcome::Built {
                            built,
                            source: "script",
                        },
                        Err(e) => MockBuildOutcome::Error {
                            status: 500,
                            code: e.code.to_string(),
                            message: e.message,
                        },
                    }
                }
                Err(err) => {
                    let (status, code, message) = map_script_error(&err);
                    MockBuildOutcome::Error {
                        status,
                        code: code.to_string(),
                        message,
                    }
                }
            }
        } else {
            match build_from_spec(&spec, profile_default, is_head) {
                Ok(built) => MockBuildOutcome::Built {
                    built,
                    source: "static",
                },
                Err(e) => MockBuildOutcome::Error {
                    status: 500,
                    code: e.code.to_string(),
                    message: e.message,
                },
            }
        }
    }

    async fn handle_mock(&self, ex: &Exchange, rule: &MockRule) -> Response<Full<Bytes>> {
        let event = ex.base_event.clone();
        match self.build_mock_outcome(ex, rule).await {
            MockBuildOutcome::Built { built, source } => {
                self.finish_built(ex, event, built, source)
            }
            MockBuildOutcome::Error {
                status,
                code,
                message,
            } => self.finish_error(ex, event, status, &code, &message),
        }
    }

    /// mock_and_record：客户端仍收到规则 Mock 响应；同时同步转发真实上游，
    /// 并把真实上游结果写入事件（response_* 为已记录的真实响应，供查看/转规则）。
    /// Mock 构建失败或上游失败都不影响返回：前者返回与 mock 模式一致的错误响应，
    /// 后者客户端仍收到 Mock 响应，事件记录上游错误。
    async fn handle_mock_and_record(
        &self,
        ex: &Exchange,
        rule: &MockRule,
    ) -> Response<Full<Bytes>> {
        let mock_outcome = self.build_mock_outcome(ex, rule).await;
        let client_status = match &mock_outcome {
            MockBuildOutcome::Built { built, .. } => built.status,
            MockBuildOutcome::Error { status, .. } => *status,
        };
        let mut event = ex.base_event.clone();
        let forward_outcome = self.execute_forward(ex, &mut event).await;
        match forward_outcome {
            ForwardAttempt::Upstream {
                raw, content_type, ..
            } => {
                let address = event.upstream_address.clone();
                self.capture_event(ex, event, raw, content_type);
                self.log_request(ex, client_status, address.as_deref());
            }
            ForwardAttempt::Error {
                status,
                code,
                message,
            } => {
                let (raw, content_type) =
                    self.set_event_error(ex, &mut event, status, code, &message);
                self.capture_event(ex, event, raw, content_type);
                self.log_request(ex, client_status, None);
            }
        }
        match mock_outcome {
            MockBuildOutcome::Built { built, .. } => built_to_http(&built),
            MockBuildOutcome::Error {
                status,
                code,
                message,
            } => self.error_http_response(ex, status, &code, &message),
        }
    }

    async fn handle_fault(
        &self,
        ex: &Exchange,
        rule: &MockRule,
        fault: &FaultConfig,
    ) -> Result<Response<Full<Bytes>>, ProxyError> {
        let mut event = ex.base_event.clone();
        event.fault_type = Some(fault.kind_str().to_string());
        let _ = rule;
        match fault {
            FaultConfig::Timeout { delay_ms } => {
                if *delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(*delay_ms)).await;
                }
                event.error_code = Some("FAULT_TIMEOUT".into());
                event.error_message = Some(format!("injected timeout after {}ms", delay_ms));
                event.response_source = Some("fault".into());
                self.capture_event(ex, event, Bytes::new(), None);
                // 不写 HTTP 响应直接断开连接
                Err(ProxyError("injected timeout".into()))
            }
            FaultConfig::ConnectionReset { delay_ms } => {
                if *delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(*delay_ms)).await;
                }
                event.error_code = Some("FAULT_CONNECTION_RESET".into());
                event.error_message =
                    Some(format!("injected connection reset after {}ms", delay_ms));
                event.response_source = Some("fault".into());
                self.capture_event(ex, event, Bytes::new(), None);
                Err(ProxyError("injected connection reset".into()))
            }
            _ => {
                let spec = fault_to_spec(fault).expect("fault has response spec");
                let is_head = ex.meta.method.eq_ignore_ascii_case("HEAD");
                match build_from_spec(&spec, ex.runtime.profile_default_charset, is_head) {
                    Ok(built) => {
                        let mut event = event;
                        event.response_status = Some(built.status);
                        event.response_headers = built.headers.clone();
                        event.response_source = Some("fault".into());
                        let raw = if is_head {
                            Bytes::new()
                        } else {
                            built.body.clone()
                        };
                        self.capture_event(
                            ex,
                            event,
                            raw,
                            Some(built.effective_content_type.clone()),
                        );
                        Ok(built_to_http(&built))
                    }
                    Err(e) => Ok(self.finish_error(ex, event, 500, e.code, &e.message)),
                }
            }
        }
    }

    async fn handle_forward(
        &self,
        ex: &Exchange,
        event: RequestEvent,
        record: bool,
    ) -> Response<Full<Bytes>> {
        let mut event = event;
        if record {
            event.is_recording = true;
        }
        match self.execute_forward(ex, &mut event).await {
            ForwardAttempt::Upstream {
                built,
                raw,
                content_type,
            } => {
                let address = event.upstream_address.clone();
                self.capture_event(ex, event, raw, content_type);
                self.log_request(ex, built.status, address.as_deref());
                built_to_http(&built)
            }
            ForwardAttempt::Error {
                status,
                code,
                message,
            } => self.finish_error(ex, event, status, code, &message),
        }
    }

    /// 解析上游并转发（供 forward / record / mock_and_record 复用）。
    /// 成功时写入 event.upstream_* 与 response_*（真实上游响应）；
    /// 失败时写入 upstream_* 错误摘要并返回 ForwardAttempt::Error，由调用方决定
    /// 是否把错误暴露给客户端（forward/record 返回错误；mock_and_record 仍返回 Mock）。
    async fn execute_forward(&self, ex: &Exchange, event: &mut RequestEvent) -> ForwardAttempt {
        event.forwarded = true;
        let target = match &ex.runtime.service.upstream {
            UpstreamConfig::None => {
                return ForwardAttempt::Error {
                    status: 404,
                    code: "NO_ROUTE",
                    message: "no upstream configured for service".into(),
                };
            }
            UpstreamConfig::Fixed { url } => url.clone(),
            UpstreamConfig::Nacos {
                connection_id,
                service_name,
                namespace,
                group,
                healthy_only,
                ..
            } => {
                let Some(resolver) = &self.deps.nacos_resolver else {
                    return ForwardAttempt::Error {
                        status: 503,
                        code: "NACOS_UPSTREAM_UNAVAILABLE",
                        message: "Nacos upstream resolver is not configured".into(),
                    };
                };
                match resolver
                    .resolve_nacos(
                        connection_id,
                        service_name,
                        namespace.as_deref(),
                        group.as_deref(),
                        *healthy_only,
                        ex.runtime.advertise_addr.as_deref(),
                    )
                    .await
                {
                    Ok(target) => {
                        if target.stale {
                            event.upstream_error = Some("NACOS_STALE_CACHE".into());
                        }
                        target.base_url
                    }
                    Err(ResolveUpstreamError::NoInstance) => {
                        return ForwardAttempt::Error {
                            status: 503,
                            code: "NACOS_NO_UPSTREAM_INSTANCE",
                            message: "no healthy upstream instance found in Nacos".into(),
                        };
                    }
                    Err(ResolveUpstreamError::Unavailable(msg)) => {
                        return ForwardAttempt::Error {
                            status: 503,
                            code: "NACOS_UPSTREAM_UNAVAILABLE",
                            message: msg,
                        };
                    }
                }
            }
        };
        let mut headers = ex.header_map.clone();
        if ex.runtime.scenario_override.enabled
            && let Ok(name) =
                HeaderName::from_bytes(ex.runtime.scenario_override.header_name.as_bytes())
        {
            headers.remove(name);
        }
        strip_hop_by_hop_headers(&mut headers);
        let upstream_started = Instant::now();
        let result = self
            .upstream
            .forward(UpstreamRequest {
                method: ex.method.clone(),
                path_and_query: ex.meta.url.clone(),
                headers,
                body: ex.body.clone(),
                base_url: target,
                tls_verify: ex.runtime.service.tls_verify,
                connect_timeout_ms: ex.runtime.service.connect_timeout_ms.max(1),
                read_timeout_ms: ex.runtime.service.read_timeout_ms.max(1),
                max_response_bytes: ex.runtime.limits.max_response_bytes,
            })
            .await;
        match result {
            Ok(resp) => {
                event.upstream_address = Some(resp.address.clone());
                event.upstream_status = Some(resp.status);
                event.upstream_duration_ms = Some(upstream_started.elapsed().as_millis() as u64);
                let is_head = ex.meta.method.eq_ignore_ascii_case("HEAD");
                let mut headers = resp.headers;
                let logical_len = resp.body.len();
                let body = if is_head {
                    if let Some(cl) = resp.declared_content_length {
                        headers.push(HeaderEntry::new("Content-Length", cl.to_string()));
                    }
                    Bytes::new()
                } else {
                    resp.body.clone()
                };
                let content_type = content_type_of_headers(&headers);
                let charset = content_type
                    .as_deref()
                    .and_then(|ct| MockResponseSpec::content_type_charset(ct).ok().flatten());
                let built = BuiltResponse {
                    status: resp.status,
                    headers,
                    body,
                    logical_body_len: logical_len,
                    effective_content_type: content_type.clone().unwrap_or_default(),
                    charset,
                    warning: None,
                };
                event.response_status = Some(built.status);
                event.response_headers = built.headers.clone();
                event.response_source = Some("upstream".into());
                let raw = if is_head {
                    Bytes::new()
                } else {
                    resp.body.clone()
                };
                ForwardAttempt::Upstream {
                    built,
                    raw,
                    content_type,
                }
            }
            Err(e) => {
                event.upstream_duration_ms = Some(upstream_started.elapsed().as_millis() as u64);
                event.upstream_error = Some(e.to_string());
                let (status, code, message) = match e {
                    UpstreamError::Timeout(m) => (504, "UPSTREAM_TIMEOUT", m),
                    UpstreamError::ResponseTooLarge => (
                        502,
                        "UPSTREAM_RESPONSE_TOO_LARGE",
                        format!(
                            "upstream response exceeded {} bytes",
                            ex.runtime.limits.max_response_bytes
                        ),
                    ),
                    UpstreamError::InvalidUrl(m) => (502, "UPSTREAM_UNREACHABLE", m),
                    UpstreamError::Unreachable(m) => (502, "UPSTREAM_UNREACHABLE", m),
                };
                ForwardAttempt::Error {
                    status,
                    code,
                    message,
                }
            }
        }
    }

    fn finish_built(
        &self,
        ex: &Exchange,
        mut event: RequestEvent,
        built: BuiltResponse,
        source: &str,
    ) -> Response<Full<Bytes>> {
        event.response_status = Some(built.status);
        event.response_headers = built.headers.clone();
        event.response_source = Some(source.to_string());
        let raw = if ex.meta.method.eq_ignore_ascii_case("HEAD") {
            Bytes::new()
        } else {
            built.body.clone()
        };
        let ct = Some(built.effective_content_type.clone());
        self.capture_event(ex, event, raw, ct);
        self.log_request(ex, built.status, None);
        built_to_http(&built)
    }

    fn error_http_response(
        &self,
        ex: &Exchange,
        status: u16,
        code: &str,
        message: &str,
    ) -> Response<Full<Bytes>> {
        let (response, _headers, body) =
            build_error_response(status, code, message, &ex.meta.request_id);
        let mut response = response;
        if ex.meta.method.eq_ignore_ascii_case("HEAD") {
            let len = body.len();
            let (mut parts, _) = response.into_parts();
            if let Ok(v) = hyper::header::HeaderValue::from_str(&len.to_string()) {
                parts.headers.insert(hyper::header::CONTENT_LENGTH, v);
            }
            response = Response::from_parts(parts, Full::new(Bytes::new()));
        }
        response
    }

    /// 把错误写入事件字段（response_*、response_source=error、error_code/message），
    /// 返回捕获用的 event body 字节与 content-type。
    fn set_event_error(
        &self,
        ex: &Exchange,
        event: &mut RequestEvent,
        status: u16,
        code: &str,
        message: &str,
    ) -> (Bytes, Option<String>) {
        let (_response, headers, body) =
            build_error_response(status, code, message, &ex.meta.request_id);
        event.response_status = Some(status);
        event.response_headers = headers;
        event.response_source = Some("error".into());
        event.error_code = Some(code.to_string());
        event.error_message = Some(message.to_string());
        let raw = if ex.meta.method.eq_ignore_ascii_case("HEAD") {
            Bytes::new()
        } else {
            Bytes::from(body)
        };
        (raw, Some("application/json;charset=UTF-8".to_string()))
    }

    fn finish_error(
        &self,
        ex: &Exchange,
        mut event: RequestEvent,
        status: u16,
        code: &str,
        message: &str,
    ) -> Response<Full<Bytes>> {
        let (raw, content_type) = self.set_event_error(ex, &mut event, status, code, message);
        let response = self.error_http_response(ex, status, code, message);
        self.capture_event(ex, event, raw, content_type);
        self.log_request(ex, status, None);
        response
    }

    fn capture_event(
        &self,
        ex: &Exchange,
        mut event: RequestEvent,
        response_body_raw: Bytes,
        response_content_type: Option<String>,
    ) {
        event.completed_at_ms = now_ms();
        event.total_duration_ms = ex.started.elapsed().as_millis() as u64;
        if let Some(sink) = &self.deps.event_sink {
            sink.capture(EventDraft {
                event,
                request_body_raw: ex.body.clone(),
                response_body_raw,
                request_content_type: ex.meta.request_ct.clone(),
                response_content_type,
                service_redaction: ex.runtime.service.redaction.clone(),
            });
        }
    }

    fn log_request(&self, ex: &Exchange, status: u16, upstream: Option<&str>) {
        log::info!(
            "request_id={} service_id={} method={} path={} status={} rule_id={:?} mode={:?} upstream={} duration_ms={}",
            ex.meta.request_id,
            ex.runtime.service.id,
            ex.meta.method,
            ex.ctx.path,
            status,
            ex.base_event.matched_rule_id,
            ex.base_event.mode,
            upstream.unwrap_or("-"),
            ex.started.elapsed().as_millis()
        );
    }
}

struct RequestMeta {
    request_id: String,
    method: String,
    url: String,
    request_ct: Option<String>,
}

struct Exchange {
    runtime: Arc<RuntimeConfig>,
    meta: RequestMeta,
    base_event: RequestEvent,
    body: Bytes,
    header_map: HeaderMap,
    method: Method,
    ctx: RequestContext,
    started: Instant,
    request_headers: Vec<HeaderEntry>,
}

mod private {
    use super::*;

    pub fn collect_sensitive_values(headers: &[HeaderEntry], service: &MockService) -> Vec<String> {
        let mut names: Vec<String> = crate::domain::DEFAULT_SENSITIVE_HEADERS
            .iter()
            .map(|s| s.to_string())
            .collect();
        if let Some(redaction) = &service.redaction
            && let Some(extra) = &redaction.headers
        {
            for h in extra {
                names.push(h.to_ascii_lowercase());
            }
        }
        headers
            .iter()
            .filter(|h| names.contains(&h.name.to_ascii_lowercase()) && !h.value.is_empty())
            .map(|h| h.value.clone())
            .collect()
    }
}

fn headers_multi_map(headers: &HeaderMap) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, value) in headers.iter() {
        out.entry(name.as_str().to_ascii_lowercase())
            .or_default()
            .push(String::from_utf8_lossy(value.as_bytes()).into_owned());
    }
    out
}

fn map_script_error(err: &MockproxyrsError) -> (u16, &'static str, String) {
    match err {
        MockproxyrsError::ScriptTimeout(m) => (500, "SCRIPT_TIMEOUT", m.clone()),
        MockproxyrsError::ScriptBusy(m) => (503, "SCRIPT_BUSY", m.clone()),
        MockproxyrsError::InvalidResponse(m) => (500, "INVALID_RESPONSE", m.clone()),
        MockproxyrsError::InvalidArgument(m) => (500, "INVALID_ARGUMENT", m.clone()),
        MockproxyrsError::Crypto(m) => (500, "CRYPTO_FAILED", m.clone()),
        MockproxyrsError::KeyRefNotFound(m) => (500, "KEY_REF_NOT_FOUND", m.clone()),
        MockproxyrsError::SecretNotFound(m) => (500, "SECRET_NOT_FOUND", m.clone()),
        MockproxyrsError::UnsupportedAlgorithm(m) => (500, "UNSUPPORTED_ALGORITHM", m.clone()),
        MockproxyrsError::UnsupportedKeyFormat(m) => (500, "UNSUPPORTED_KEY_FORMAT", m.clone()),
        MockproxyrsError::InvalidPkcs12(m) => (500, "INVALID_PKCS12", m.clone()),
        MockproxyrsError::Script(m) => {
            if let Some(code) = known_host_error_code(m) {
                (500, code, m.clone())
            } else {
                (500, "SCRIPT_ERROR", m.clone())
            }
        }
        other => (500, "SCRIPT_ERROR", other.to_string()),
    }
}

fn known_host_error_code(message: &str) -> Option<&'static str> {
    const CODES: &[&str] = &[
        "INVALID_ARGUMENT",
        "CRYPTO_FAILED",
        "KEY_REF_NOT_FOUND",
        "SECRET_NOT_FOUND",
        "UNSUPPORTED_ALGORITHM",
        "UNSUPPORTED_KEY_FORMAT",
        "INVALID_PKCS12",
        "INVALID_RESPONSE",
    ];
    for code in CODES {
        if message.contains(&format!("{}:", code)) || message.starts_with(code) {
            return Some(code);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_headers_multi_map_keeps_duplicates() {
        let mut headers = HeaderMap::new();
        headers.append("x-a", "1".parse().unwrap());
        headers.append("x-a", "2".parse().unwrap());
        let map = headers_multi_map(&headers);
        assert_eq!(
            map.get("x-a").unwrap(),
            &vec!["1".to_string(), "2".to_string()]
        );
    }

    #[test]
    fn test_build_error_mapping() {
        assert_eq!(
            map_script_error(&MockproxyrsError::ScriptTimeout("x".into())).1,
            "SCRIPT_TIMEOUT"
        );
        assert_eq!(
            map_script_error(&MockproxyrsError::ScriptBusy("x".into())).1,
            "SCRIPT_BUSY"
        );
        assert_eq!(
            map_script_error(&MockproxyrsError::Script(
                "KEY_REF_NOT_FOUND: missing".into()
            ))
            .1,
            "KEY_REF_NOT_FOUND"
        );
        let _ = build_from_parts;
    }
}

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

//! YAML/JSON v1 配置导入导出（IMP-01~05）

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::control::error::{ControlError, ControlResult};
use crate::control::nacos::NacosManager;
use crate::control::types::{
    ExportResult, ExportScope, ImportAction, ImportApplyResult, ImportConfigInput, ImportFormat,
    ImportIssue, ImportPlan, ImportReport,
};
use crate::domain::{
    BankProfile, CallbackTemplate, Charset, FaultConfig, HeaderEntry, KeyRefMeta, KeyType,
    MockResponseSpec, MockResponseVariant, MockRule, MockService, NacosAuthMode, NacosConnection,
    NacosEnvironment, NacosRegisterConfig, RedactionConfig, RuleConditions, RuleMode, RuleSource,
    Scenario, ScenarioDeletePolicy, UpstreamConfig, now_ms,
};
use crate::mock::ScriptEngine;
use crate::proxy::response::{validate_fault, validate_response_spec};
use crate::repository::{
    ImportBatch, ImportRuleData, ImportScenarioData, ImportServiceData, MockRepository,
};

const SCHEMA_VERSION: u32 = 1;
const DOC_KIND: &str = "mockproxyrs.config";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigDocument {
    pub schema_version: u32,
    pub kind: String,
    #[serde(default)]
    pub profiles: Vec<ProfileDoc>,
    #[serde(default)]
    pub nacos_connections: Vec<NacosConnectionDoc>,
    #[serde(default)]
    pub services: Vec<ServiceDoc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileDoc {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_charset: Charset,
    #[serde(default)]
    pub callbacks: Vec<CallbackTemplate>,
    #[serde(default)]
    pub key_refs: Vec<KeyRefDoc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeyRefDoc {
    pub name: String,
    pub key_type: KeyType,
    #[serde(default)]
    pub algorithm_hint: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NacosConnectionDoc {
    pub key: String,
    pub name: String,
    pub server_addr: String,
    #[serde(default = "default_namespace")]
    pub namespace: String,
    #[serde(default = "default_group")]
    pub group_name: String,
    #[serde(default)]
    pub environment: NacosEnvironment,
    #[serde(default)]
    pub auth_mode: NacosAuthMode,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password_env: Option<String>,
    #[serde(default)]
    pub access_token_env: Option<String>,
    #[serde(default = "default_true")]
    pub tls_verify: bool,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_namespace() -> String {
    "public".into()
}
fn default_group() -> String {
    "DEFAULT_GROUP".into()
}
fn default_true() -> bool {
    true
}
fn default_timeout_ms() -> u64 {
    3000
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpstreamDoc {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub connection_key: Option<String>,
    #[serde(default)]
    pub service_name: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub healthy_only: Option<bool>,
    #[serde(default)]
    pub cache_ttl_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NacosRegisterDoc {
    #[serde(default)]
    pub enabled: bool,
    pub connection_key: String,
    pub service_name: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub advertise_ip: String,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    #[serde(default)]
    pub allow_shared_target: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceDoc {
    pub key: String,
    pub name: String,
    pub listen_addr: String,
    #[serde(default)]
    pub profile_key: Option<String>,
    #[serde(default)]
    pub upstream: UpstreamDoc,
    #[serde(default = "default_true")]
    pub tls_verify: bool,
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_ms: u64,
    #[serde(default = "default_read_timeout")]
    pub read_timeout_ms: u64,
    #[serde(default)]
    pub redaction: Option<RedactionConfig>,
    #[serde(default)]
    pub nacos_register: Option<NacosRegisterDoc>,
    #[serde(default)]
    pub scenarios: Vec<ScenarioDoc>,
}

fn default_connect_timeout() -> u64 {
    5000
}
fn default_read_timeout() -> u64 {
    30000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioDoc {
    pub name: String,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub rules: Vec<RuleDoc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchDoc {
    #[serde(rename = "type")]
    pub kind: String,
    pub pattern: String,
    #[serde(default = "default_method")]
    pub method: String,
    #[serde(default)]
    pub conditions: RuleConditions,
}

fn default_method() -> String {
    "ALL".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleDoc {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "match")]
    pub match_info: MatchDoc,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub mode: RuleMode,
    #[serde(default)]
    pub delay_ms: Option<u64>,
    #[serde(default)]
    pub fault: Option<FaultConfig>,
    pub response: MockResponseSpec,
    #[serde(default)]
    pub response_variants: Vec<VariantDoc>,
    #[serde(default)]
    pub selected_variant_id: Option<String>,
    #[serde(default)]
    pub source: RuleSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VariantDoc {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub response: MockResponseSpec,
}

#[derive(Debug, Clone)]
pub struct PreparedImport {
    pub report: ImportReport,
    pub batch: Option<ImportBatch>,
    pub stats: ImportApplyResult,
}

pub struct TransferService {
    repo: Arc<dyn MockRepository>,
    scripts: Arc<ScriptEngine>,
}

impl TransferService {
    pub fn new(repo: Arc<dyn MockRepository>, scripts: Arc<ScriptEngine>) -> Arc<Self> {
        Arc::new(Self { repo, scripts })
    }

    pub async fn export_config(
        &self,
        scope: ExportScope,
        format: ImportFormat,
    ) -> ControlResult<ExportResult> {
        let all_profiles = self
            .repo
            .list_profiles()
            .await
            .map_err(ControlError::from)?;
        let all_connections = self
            .repo
            .list_nacos_connections()
            .await
            .map_err(ControlError::from)?;
        let all_services = self
            .repo
            .list_services()
            .await
            .map_err(ControlError::from)?;

        let (profiles, connections, services) = match scope.kind.as_str() {
            "all" => (all_profiles, all_connections, all_services),
            "service" => {
                let id = scope
                    .id
                    .as_deref()
                    .ok_or_else(|| ControlError::field("id", "scope=service requires id"))?;
                let service = all_services
                    .iter()
                    .find(|s| s.id == id || s.key == id)
                    .cloned()
                    .ok_or_else(|| ControlError::not_found("service", id))?;
                let mut conn_ids: HashSet<String> = HashSet::new();
                if let UpstreamConfig::Nacos { connection_id, .. } = &service.upstream {
                    conn_ids.insert(connection_id.clone());
                }
                if let Some(reg) = &service.nacos_register {
                    conn_ids.insert(reg.connection_id.clone());
                }
                let profiles: Vec<_> = all_profiles
                    .iter()
                    .filter(|p| Some(&p.id) == service.profile_id.as_ref())
                    .cloned()
                    .collect();
                let connections: Vec<_> = all_connections
                    .iter()
                    .filter(|c| conn_ids.contains(&c.id))
                    .cloned()
                    .collect();
                (profiles, connections, vec![service])
            }
            "profile" => {
                let id = scope
                    .id
                    .as_deref()
                    .ok_or_else(|| ControlError::field("id", "scope=profile requires id"))?;
                let profile = all_profiles
                    .iter()
                    .find(|p| p.id == id || p.key == id)
                    .cloned()
                    .ok_or_else(|| ControlError::not_found("profile", id))?;
                let services: Vec<_> = all_services
                    .iter()
                    .filter(|s| s.profile_id.as_deref() == Some(profile.id.as_str()))
                    .cloned()
                    .collect();
                (vec![profile], Vec::new(), services)
            }
            other => {
                return Err(ControlError::field(
                    "scope",
                    format!("unsupported export scope: {}", other),
                ));
            }
        };

        let mut warnings = Vec::new();
        let // 检查 requiresModeChoice
            rule_ids_with_mode_choice: Vec<String> = {
                let mut ids = Vec::new();
                for s in &services {
                    let rules = self.repo.list_rules(&s.id).await.map_err(ControlError::from)?;
                    for r in rules {
                        if r.requires_mode_choice {
                            ids.push(r.id);
                        }
                    }
                }
                ids
            };
        if !rule_ids_with_mode_choice.is_empty() {
            return Err(ControlError::new(
                "RULE_REQUIRES_MODE_CHOICE",
                "rules with requiresModeChoice must select a mode before export",
            )
            .with_details(serde_json::json!({"ruleIds": rule_ids_with_mode_choice})));
        }

        let conn_key_by_id: HashMap<String, String> = connections
            .iter()
            .map(|c| (c.id.clone(), c.key.clone()))
            .collect();
        let profile_key_by_id: HashMap<String, String> = profiles
            .iter()
            .map(|p| (p.id.clone(), p.key.clone()))
            .collect();

        let mut sorted_profiles = profiles;
        sorted_profiles.sort_by(|a, b| a.key.cmp(&b.key));
        let mut sorted_conns = connections;
        sorted_conns.sort_by(|a, b| a.key.cmp(&b.key));
        let mut sorted_services = services;
        sorted_services.sort_by(|a, b| a.key.cmp(&b.key));

        let mut profile_docs = Vec::new();
        for p in &sorted_profiles {
            let refs = self
                .repo
                .list_key_refs(&p.id)
                .await
                .map_err(ControlError::from)?;
            let mut key_refs: Vec<KeyRefDoc> = refs
                .into_iter()
                .map(|k| KeyRefDoc {
                    name: k.name,
                    key_type: k.key_type,
                    algorithm_hint: k.algorithm_hint,
                    fingerprint: k.fingerprint,
                })
                .collect();
            key_refs.sort_by(|a, b| a.name.cmp(&b.name));
            if !key_refs.is_empty() {
                warnings.push(ImportIssue::warning(
                    "KEY_REF_SECRET_REQUIRED",
                    &format!("profiles[{}].keyRefs", p.key),
                    "keyRef metadata exported without secret material; upload material with upsert_key_ref after import",
                ));
            }
            for cb in &p.callbacks {
                let path = format!("profiles[{}].callbacks[{}]", p.key, cb.name);
                scan_url(&format!("{}.url", path), &cb.url)?;
                scan_secret_text(
                    &format!("{}.bodyTemplate", path),
                    cb.body_template.as_deref(),
                )?;
                scan_secret_text(&format!("{}.bodyScript", path), cb.body_script.as_deref())?;
            }
            profile_docs.push(ProfileDoc {
                key: p.key.clone(),
                name: p.name.clone(),
                description: p.description.clone(),
                default_charset: p.default_charset,
                callbacks: p.callbacks.clone(),
                key_refs,
            });
        }

        let mut conn_docs = Vec::new();
        for c in &sorted_conns {
            if NacosManager::normalize_server_addrs(&c.server_addr).is_err() {
                return Err(ControlError::new(
                    "SECRET_FIELD_FORBIDDEN",
                    format!(
                        "nacosConnections[{}].serverAddr is invalid or contains userinfo",
                        c.key
                    ),
                ));
            }
            conn_docs.push(NacosConnectionDoc {
                key: c.key.clone(),
                name: c.name.clone(),
                server_addr: c.server_addr.clone(),
                namespace: c.namespace.clone(),
                group_name: c.group_name.clone(),
                environment: c.environment,
                auth_mode: c.auth_mode,
                username: c.username.clone(),
                password_env: c.password_env.clone(),
                access_token_env: c.access_token_env.clone(),
                tls_verify: c.tls_verify,
                timeout_ms: c.timeout_ms,
            });
        }

        let mut service_docs = Vec::new();
        for s in &sorted_services {
            let path = format!("services[{}]", s.key);
            let upstream =
                upstream_to_doc(&s.upstream, &conn_key_by_id, &format!("{}.upstream", path))?;
            let profile_key = match &s.profile_id {
                Some(pid) => Some(profile_key_by_id.get(pid).cloned().ok_or_else(|| {
                    ControlError::validation(
                        format!("{} references missing profile {}", path, pid),
                        None,
                    )
                })?),
                None => None,
            };
            if let Some(redaction) = &s.redaction {
                if redaction.raw_mode == Some(true) {
                    warnings.push(ImportIssue::warning(
                        "RAW_MODE_REDACTION",
                        &path,
                        "service redaction.rawMode=true; raw mode still requires global acknowledgement",
                    ));
                }
                for re in &redaction.body_regexes {
                    let pattern = re.split_once("=>").map(|(p, _)| p).unwrap_or(re);
                    if regex::Regex::new(pattern).is_err() {
                        return Err(ControlError::validation(
                            format!("{}.redaction.bodyRegexes contains invalid regex", path),
                            None,
                        ));
                    }
                }
            }
            let nacos_register = match &s.nacos_register {
                Some(reg) => Some(NacosRegisterDoc {
                    enabled: reg.enabled,
                    connection_key: conn_key_by_id.get(&reg.connection_id).cloned().ok_or_else(
                        || {
                            ControlError::validation(
                                format!("{}.nacosRegister references missing connection", path),
                                None,
                            )
                        },
                    )?,
                    service_name: reg.service_name.clone(),
                    namespace: reg.namespace.clone(),
                    group: reg.group.clone(),
                    advertise_ip: reg.advertise_ip.clone(),
                    metadata: reg.metadata.clone(),
                    allow_shared_target: reg.allow_shared_target,
                }),
                None => None,
            };
            let mut scenarios = self
                .repo
                .list_scenarios(&s.id)
                .await
                .map_err(ControlError::from)?;
            scenarios.sort_by(|a, b| (b.is_default, &a.name).cmp(&(a.is_default, &b.name)));
            let mut scenario_docs = Vec::new();
            for scen in &scenarios {
                let rules = self
                    .repo
                    .list_rules_scenario(&s.id, &scen.id)
                    .await
                    .map_err(ControlError::from)?;
                let mut rule_docs = Vec::new();
                let mut sorted_rules = rules;
                sorted_rules.sort_by(|a, b| {
                    let ta = match_type(a);
                    let tb = match_type(b);
                    (b.priority, ta, a.method.as_str(), &a.url_pattern, &a.id).cmp(&(
                        a.priority,
                        tb,
                        b.method.as_str(),
                        &b.url_pattern,
                        &b.id,
                    ))
                });
                for r in &sorted_rules {
                    let rpath = format!("{}.scenarios[{}].rules[{}]", path, scen.name, r.id);
                    let response = export_response(
                        &r.response,
                        &format!("{}.response", rpath),
                        &mut warnings,
                    )?;
                    let mut variants: Vec<VariantDoc> = Vec::new();
                    let mut sorted_variants = r.response_variants.clone();
                    sorted_variants.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
                    for v in &sorted_variants {
                        let vpath = format!("{}.responseVariants[{}]", rpath, v.name);
                        let response = export_response(
                            &v.response,
                            &format!("{}.response", vpath),
                            &mut warnings,
                        )?;
                        variants.push(VariantDoc {
                            id: Some(v.id.clone()),
                            name: v.name.clone(),
                            response,
                        });
                    }
                    let method_str = r.method.as_str().to_string();
                    rule_docs.push(RuleDoc {
                        id: Some(r.id.clone()),
                        name: r.name.clone(),
                        match_info: MatchDoc {
                            kind: match_type(r).to_string(),
                            pattern: r.url_pattern.clone(),
                            method: method_str,
                            conditions: r.conditions.clone(),
                        },
                        priority: r.priority,
                        enabled: r.enabled,
                        mode: r.mode,
                        delay_ms: r.delay_ms,
                        fault: r.fault.clone(),
                        response,
                        response_variants: variants,
                        selected_variant_id: r.selected_variant_id.clone(),
                        source: r.source,
                    });
                }
                scenario_docs.push(ScenarioDoc {
                    name: scen.name.clone(),
                    is_active: scen.is_active,
                    rules: rule_docs,
                });
            }
            service_docs.push(ServiceDoc {
                key: s.key.clone(),
                name: s.name.clone(),
                listen_addr: s.listen_addr.clone(),
                profile_key,
                upstream,
                tls_verify: s.tls_verify,
                connect_timeout_ms: s.connect_timeout_ms,
                read_timeout_ms: s.read_timeout_ms,
                redaction: s.redaction.clone(),
                nacos_register,
                scenarios: scenario_docs,
            });
        }

        let doc = ConfigDocument {
            schema_version: SCHEMA_VERSION,
            kind: DOC_KIND.into(),
            profiles: profile_docs,
            nacos_connections: conn_docs,
            services: service_docs,
        };
        let content = match format {
            ImportFormat::Yaml => serde_yaml::to_string(&doc).map_err(|e| {
                ControlError::new("INTERNAL_ERROR", format!("yaml export failed: {}", e))
            })?,
            ImportFormat::Json => serde_json::to_string_pretty(&doc).map_err(|e| {
                ControlError::new("INTERNAL_ERROR", format!("json export failed: {}", e))
            })?,
        };
        Ok(ExportResult {
            schema_version: SCHEMA_VERSION,
            format,
            content,
            warnings,
        })
    }

    pub async fn prepare_import(&self, input: ImportConfigInput) -> ControlResult<PreparedImport> {
        let value: serde_json::Value = match input.format {
            ImportFormat::Json => serde_json::from_str(&input.content).map_err(|e| {
                ControlError::new(
                    "IMPORT_PARSE_ERROR",
                    format!(
                        "JSON parse error at line {} column {}: {}",
                        e.line(),
                        e.column(),
                        e
                    ),
                )
            })?,
            ImportFormat::Yaml => serde_yaml::from_str(&input.content).map_err(|e| {
                ControlError::new("IMPORT_PARSE_ERROR", format!("YAML parse error: {}", e))
            })?,
        };
        let version = value.get("schemaVersion").and_then(|v| v.as_u64());
        if version != Some(SCHEMA_VERSION as u64) {
            return Err(ControlError::new(
                "UNSUPPORTED_SCHEMA_VERSION",
                format!("unsupported schemaVersion: {:?}", version),
            ));
        }
        let kind = value.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        if kind != DOC_KIND {
            return Err(ControlError::validation(
                format!("unsupported document kind: {}", kind),
                None,
            ));
        }
        scan_forbidden_keys(&value, "$")?;
        let doc: ConfigDocument = serde_json::from_value(value).map_err(|e| {
            ControlError::new(
                "IMPORT_VALIDATION_FAILED",
                format!("invalid document: {}", e),
            )
        })?;

        let mut plan = ImportPlan::default();
        let mut errors: Vec<ImportIssue> = Vec::new();
        let mut warnings: Vec<ImportIssue> = Vec::new();
        let mut stats = ImportApplyResult::default();

        let existing_profiles = self
            .repo
            .list_profiles()
            .await
            .map_err(ControlError::from)?;
        let existing_connections = self
            .repo
            .list_nacos_connections()
            .await
            .map_err(ControlError::from)?;
        let existing_services = self
            .repo
            .list_services()
            .await
            .map_err(ControlError::from)?;

        // ---------- profiles & connections reference maps ----------
        let mut profile_id_by_key: HashMap<String, String> = existing_profiles
            .iter()
            .map(|p| (p.key.clone(), p.id.clone()))
            .collect();
        let mut profile_docs_by_key: HashMap<String, ProfileDoc> = HashMap::new();
        for (i, p) in doc.profiles.iter().enumerate() {
            let path = format!("profiles[{}]", i);
            if p.key.trim().is_empty() {
                errors.push(ImportIssue::error(
                    "IMPORT_VALIDATION_FAILED",
                    &format!("{}.key", path),
                    "profile key is required",
                ));
                continue;
            }
            if profile_docs_by_key.contains_key(&p.key) {
                errors.push(ImportIssue::error(
                    "IMPORT_CONFLICT",
                    &format!("{}.key", path),
                    "duplicate profile key in document",
                ));
                continue;
            }
            profile_docs_by_key.insert(p.key.clone(), p.clone());
            if !profile_id_by_key.contains_key(&p.key) {
                let id = format!("prof-{}", Uuid::new_v4());
                profile_id_by_key.insert(p.key.clone(), id.clone());
                plan.actions.push(ImportAction {
                    action: "create".into(),
                    entity: "profile".into(),
                    path: path.clone(),
                    id: Some(id),
                    key: Some(p.key.clone()),
                });
                stats.profiles_upserted += 1;
            } else {
                plan.actions.push(ImportAction {
                    action: "update".into(),
                    entity: "profile".into(),
                    path: path.clone(),
                    id: profile_id_by_key.get(&p.key).cloned(),
                    key: Some(p.key.clone()),
                });
                stats.profiles_upserted += 1;
            }
            // keyRefs
            let mut names = HashSet::new();
            for (ki, k) in p.key_refs.iter().enumerate() {
                let kpath = format!("{}.keyRefs[{}]", path, ki);
                if k.name.trim().is_empty() || !names.insert(k.name.clone()) {
                    errors.push(ImportIssue::error(
                        "IMPORT_CONFLICT",
                        &kpath,
                        "keyRef name missing or duplicated",
                    ));
                }
                if k.key_type == KeyType::SymmetricKey
                    && k.algorithm_hint.as_deref().unwrap_or("").is_empty()
                {
                    errors.push(ImportIssue::error(
                        "IMPORT_VALIDATION_FAILED",
                        &kpath,
                        "symmetric_key requires algorithmHint",
                    ));
                }
            }
        }

        let mut conn_id_by_key: HashMap<String, String> = existing_connections
            .iter()
            .map(|c| (c.key.clone(), c.id.clone()))
            .collect();
        let mut conn_doc_by_key: HashMap<String, NacosConnectionDoc> = HashMap::new();
        let mut connection_batch: Vec<NacosConnection> = Vec::new();
        for (i, c) in doc.nacos_connections.iter().enumerate() {
            let path = format!("nacosConnections[{}]", i);
            if c.key.trim().is_empty() || conn_doc_by_key.contains_key(&c.key) {
                errors.push(ImportIssue::error(
                    "IMPORT_CONFLICT",
                    &path,
                    "connection key missing or duplicated",
                ));
                continue;
            }
            conn_doc_by_key.insert(c.key.clone(), c.clone());
            let existing = existing_connections.iter().find(|e| e.key == c.key);
            let id = existing
                .map(|e| e.id.clone())
                .unwrap_or_else(|| format!("nacos-{}", Uuid::new_v4()));
            conn_id_by_key.insert(c.key.clone(), id.clone());
            let now = now_ms();
            let password_secret_ref = if c.password_env.is_some() {
                None
            } else {
                existing.and_then(|e| e.password_secret_ref.clone())
            };
            let access_token_secret_ref = if c.access_token_env.is_some() {
                None
            } else {
                existing.and_then(|e| e.access_token_secret_ref.clone())
            };
            let conn = NacosConnection {
                id: id.clone(),
                key: c.key.clone(),
                name: c.name.clone(),
                server_addr: c.server_addr.clone(),
                namespace: if c.namespace.trim().is_empty() {
                    "public".into()
                } else {
                    c.namespace.clone()
                },
                group_name: if c.group_name.trim().is_empty() {
                    "DEFAULT_GROUP".into()
                } else {
                    c.group_name.clone()
                },
                environment: c.environment,
                auth_mode: c.auth_mode,
                username: c.username.clone(),
                password_secret_ref,
                password_env: c.password_env.clone(),
                access_token_secret_ref,
                access_token_env: c.access_token_env.clone(),
                tls_verify: c.tls_verify,
                timeout_ms: c.timeout_ms,
                created_at_ms: existing.map(|e| e.created_at_ms).unwrap_or(now),
                updated_at_ms: now,
            };
            if let Err(e) = NacosManager::validate_connection_config(&conn) {
                errors.push(ImportIssue::error(&e.code, &path, &e.message));
            } else {
                let needs_creds = match conn.auth_mode {
                    NacosAuthMode::UsernamePassword => {
                        conn.password_env.is_none() && conn.password_secret_ref.is_none()
                    }
                    NacosAuthMode::AccessToken => {
                        conn.access_token_env.is_none() && conn.access_token_secret_ref.is_none()
                    }
                    NacosAuthMode::None => false,
                };
                if needs_creds {
                    plan.password_required = true;
                    warnings.push(ImportIssue::warning("NACOS_CREDENTIALS_MISSING", &path, "connection has no credential source; configure password_env or upload secret"));
                }
                plan.actions.push(ImportAction {
                    action: if existing.is_some() {
                        "update".into()
                    } else {
                        "create".into()
                    },
                    entity: "nacosConnection".into(),
                    path: path.clone(),
                    id: Some(id),
                    key: Some(c.key.clone()),
                });
                stats.connections_upserted += 1;
                connection_batch.push(conn);
            }
        }

        // ---------- profile batch & keyRef batch ----------
        let mut profile_batch: Vec<BankProfile> = Vec::new();
        let mut key_ref_batch: Vec<KeyRefMeta> = Vec::new();
        let now = now_ms();
        for (pkey, pdoc) in &profile_docs_by_key {
            let id = profile_id_by_key
                .get(pkey)
                .cloned()
                .ok_or_else(|| ControlError::new("INTERNAL_ERROR", "profile map missing"))?;
            let existing = existing_profiles.iter().find(|p| p.id == id);
            profile_batch.push(BankProfile {
                id: id.clone(),
                key: pdoc.key.clone(),
                name: pdoc.name.clone(),
                description: pdoc.description.clone(),
                default_charset: pdoc.default_charset,
                callbacks: pdoc.callbacks.clone(),
                created_at_ms: existing.map(|e| e.created_at_ms).unwrap_or(now),
                updated_at_ms: now,
            });
            let existing_refs = self
                .repo
                .list_key_refs(&id)
                .await
                .map_err(ControlError::from)?;
            for k in &pdoc.key_refs {
                let existing_ref = existing_refs.iter().find(|r| r.name == k.name);
                let secret_present = match existing_ref {
                    Some(r) => matches!(self.repo.get_secret(&r.secret_ref).await, Ok(Some(_))),
                    None => false,
                };
                if !secret_present {
                    plan.key_ref_secret_required = true;
                    warnings.push(ImportIssue::warning(
                        "KEY_REF_SECRET_REQUIRED",
                        &format!("profiles[{}].keyRefs[{}]", pdoc.key, k.name),
                        "keyRef metadata has no secret; upload material with upsert_key_ref",
                    ));
                }
                let (kid, secret_ref, created_at, fingerprint) = match existing_ref {
                    Some(r) => (
                        r.id.clone(),
                        r.secret_ref.clone(),
                        r.created_at_ms,
                        k.fingerprint.clone().or_else(|| r.fingerprint.clone()),
                    ),
                    None => (
                        format!("key-{}", Uuid::new_v4()),
                        format!("missing:{}", Uuid::new_v4()),
                        now,
                        k.fingerprint.clone(),
                    ),
                };
                key_ref_batch.push(KeyRefMeta {
                    id: kid,
                    profile_id: id.clone(),
                    name: k.name.clone(),
                    key_type: k.key_type,
                    algorithm_hint: k.algorithm_hint.clone(),
                    secret_ref,
                    fingerprint,
                    created_at_ms: created_at,
                });
            }
        }

        // ---------- services / scenarios / rules ----------
        let mut seen_service_keys = HashSet::new();
        let mut service_batch: Vec<ImportServiceData> = Vec::new();
        let mut service_ids_in_doc: HashSet<String> = HashSet::new();
        let mut doc_rule_ids_by_service: HashMap<String, HashSet<String>> = HashMap::new();
        let mut doc_variant_ids_by_rule: HashMap<String, HashSet<String>> = HashMap::new();
        let mut seen_rule_ids = HashSet::new();
        let mut seen_variant_ids = HashSet::new();

        for sdoc in doc.services.iter() {
            let spath = format!("services[{}]", sdoc.key);
            if sdoc.key.trim().is_empty() || !seen_service_keys.insert(sdoc.key.clone()) {
                errors.push(ImportIssue::error(
                    "IMPORT_CONFLICT",
                    &spath,
                    "service key missing or duplicated",
                ));
                continue;
            }
            match sdoc.listen_addr.parse::<SocketAddr>() {
                Ok(_) => {}
                Err(e) => errors.push(ImportIssue::error(
                    "IMPORT_VALIDATION_FAILED",
                    &format!("{}.listenAddr", spath),
                    format!("invalid listenAddr: {}", e),
                )),
            }
            let existing_service = existing_services.iter().find(|s| s.key == sdoc.key);
            let service_id = existing_service
                .map(|s| s.id.clone())
                .unwrap_or_else(|| format!("svc-{}", Uuid::new_v4()));
            service_ids_in_doc.insert(service_id.clone());
            let profile_id = match &sdoc.profile_key {
                Some(pk) => match profile_id_by_key.get(pk) {
                    Some(pid) => Some(pid.clone()),
                    None => {
                        errors.push(ImportIssue::error(
                            "IMPORT_VALIDATION_FAILED",
                            &format!("{}.profileKey", spath),
                            format!("profileKey not found: {}", pk),
                        ));
                        None
                    }
                },
                None => None,
            };
            let profile_default_charset = profile_id
                .as_ref()
                .and_then(|pid| profile_batch.iter().find(|p| &p.id == pid))
                .map(|p| p.default_charset);
            let upstream = match convert_upstream_doc(
                &sdoc.upstream,
                &conn_id_by_key,
                &format!("{}.upstream", spath),
            ) {
                Ok(u) => u,
                Err(e) => {
                    errors.push(ImportIssue::error(
                        &e.code,
                        &format!("{}.upstream", spath),
                        &e.message,
                    ));
                    UpstreamConfig::None
                }
            };
            if let Some(redaction) = &sdoc.redaction {
                for re in &redaction.body_regexes {
                    let pattern = re.split_once("=>").map(|(p, _)| p).unwrap_or(re);
                    if regex::Regex::new(pattern).is_err() {
                        errors.push(ImportIssue::error(
                            "IMPORT_VALIDATION_FAILED",
                            &format!("{}.redaction.bodyRegexes", spath),
                            format!("invalid regex: {}", pattern),
                        ));
                    }
                }
            }
            let mut nacos_register = None;
            if let Some(reg) = &sdoc.nacos_register {
                let conn_id = conn_id_by_key.get(&reg.connection_key).cloned();
                let Some(conn_id) = conn_id else {
                    errors.push(ImportIssue::error(
                        "IMPORT_VALIDATION_FAILED",
                        &format!("{}.nacosRegister.connectionKey", spath),
                        format!("connectionKey not found: {}", reg.connection_key),
                    ));
                    continue;
                };
                let conn_obj = connection_batch
                    .iter()
                    .find(|c| c.id == conn_id)
                    .or_else(|| existing_connections.iter().find(|c| c.id == conn_id));
                if reg.enabled {
                    if reg.service_name.trim().is_empty() || reg.service_name.contains("@@") {
                        errors.push(ImportIssue::error(
                            "IMPORT_VALIDATION_FAILED",
                            &format!("{}.nacosRegister.serviceName", spath),
                            "invalid serviceName",
                        ));
                    }
                    if reg.advertise_ip.trim().parse::<std::net::IpAddr>().is_err() {
                        errors.push(ImportIssue::error(
                            "NACOS_INVALID_ADVERTISE_IP",
                            &format!("{}.nacosRegister.advertiseIp", spath),
                            "advertiseIp must be a literal IP",
                        ));
                    }
                    if let Some(conn_obj) = conn_obj {
                        match conn_obj.environment {
                            NacosEnvironment::Prod => errors.push(ImportIssue::error(
                                "NACOS_PRODUCTION_BLOCKED",
                                &format!("{}.nacosRegister", spath),
                                "registration blocked for prod connections",
                            )),
                            NacosEnvironment::Unknown => errors.push(ImportIssue::error(
                                "NACOS_ENVIRONMENT_UNVERIFIED",
                                &format!("{}.nacosRegister", spath),
                                "connection environment must be dev or test",
                            )),
                            _ => {}
                        }
                        let ns = reg
                            .namespace
                            .clone()
                            .unwrap_or_else(|| conn_obj.namespace.clone());
                        let grp = reg
                            .group
                            .clone()
                            .unwrap_or_else(|| conn_obj.group_name.clone());
                        let shared = ns.is_empty()
                            || ns == "public"
                            || grp.is_empty()
                            || grp == "DEFAULT_GROUP";
                        if shared && !reg.allow_shared_target {
                            errors.push(ImportIssue::error(
                                "NACOS_SHARED_TARGET_CONFIRMATION_REQUIRED",
                                &format!("{}.nacosRegister", spath),
                                "shared/default target requires allowSharedTarget=true",
                            ));
                        }
                    }
                }
                nacos_register = Some(NacosRegisterConfig {
                    enabled: reg.enabled,
                    connection_id: conn_id,
                    service_name: reg.service_name.clone(),
                    namespace: reg.namespace.clone(),
                    group: reg.group.clone(),
                    advertise_ip: reg.advertise_ip.clone(),
                    metadata: reg.metadata.clone(),
                    allow_shared_target: reg.allow_shared_target,
                });
            }
            let service = MockService {
                id: service_id.clone(),
                key: sdoc.key.clone(),
                name: sdoc.name.clone(),
                listen_addr: sdoc.listen_addr.clone(),
                profile_id,
                upstream,
                tls_verify: sdoc.tls_verify,
                connect_timeout_ms: sdoc.connect_timeout_ms,
                read_timeout_ms: sdoc.read_timeout_ms,
                nacos_register,
                redaction: sdoc.redaction.clone(),
                revision: existing_service.map(|s| s.revision).unwrap_or(0),
                created_at_ms: existing_service.map(|s| s.created_at_ms).unwrap_or(now),
                updated_at_ms: now,
            };
            plan.actions.push(ImportAction {
                action: if existing_service.is_some() {
                    "update".into()
                } else {
                    "create".into()
                },
                entity: "service".into(),
                path: spath.clone(),
                id: Some(service_id.clone()),
                key: Some(sdoc.key.clone()),
            });
            if existing_service.is_some() {
                stats.services_updated += 1;
            } else {
                stats.services_created += 1;
            }

            // existing DB scenarios/rules
            let existing_scenarios = if existing_service.is_some() {
                self.repo
                    .list_scenarios(&service_id)
                    .await
                    .map_err(ControlError::from)?
            } else {
                Vec::new()
            };
            let existing_rules = if existing_service.is_some() {
                self.repo
                    .list_rules(&service_id)
                    .await
                    .map_err(ControlError::from)?
            } else {
                Vec::new()
            };
            let has_any_active_doc = sdoc.scenarios.iter().any(|s| s.is_active);
            let mut scenario_data_list = Vec::new();
            let mut doc_scenario_names = HashSet::new();
            let mut all_doc_rules: Vec<MockRule> = Vec::new();
            let mut match_keys: HashMap<(String, String), String> = HashMap::new();
            for r in &existing_rules {
                if !sdoc.scenarios.iter().any(|sc| {
                    sc.rules
                        .iter()
                        .any(|dr| dr.id.as_deref() == Some(r.id.as_str()))
                }) {
                    let key = rule_match_key(
                        &r.scenario_id,
                        &r.is_regex,
                        &r.url_pattern,
                        &r.method.to_string(),
                        &r.conditions,
                    );
                    match_keys.insert(key, r.id.clone());
                }
            }
            for (sci, scdoc) in sdoc.scenarios.iter().enumerate() {
                let scpath = format!("{}.scenarios[{}]", spath, sci);
                let name = scdoc.name.trim();
                if name.is_empty() || !doc_scenario_names.insert(name.to_string()) {
                    errors.push(ImportIssue::error(
                        "IMPORT_CONFLICT",
                        &scpath,
                        "scenario name empty or duplicated",
                    ));
                    continue;
                }
                let is_default = name == "default";
                let existing_scen = existing_scenarios.iter().find(|s| s.name == name);
                let scenario_id = existing_scen.map(|s| s.id.clone()).unwrap_or_else(|| {
                    if is_default {
                        Scenario::default_id(&service_id)
                    } else {
                        format!("scn:{}-{}", service_id, Uuid::new_v4())
                    }
                });
                let is_active = scdoc.is_active || (is_default && !has_any_active_doc);
                let scenario = Scenario {
                    id: scenario_id.clone(),
                    service_id: service_id.clone(),
                    name: name.to_string(),
                    is_default,
                    is_active,
                    created_at_ms: existing_scen.map(|s| s.created_at_ms).unwrap_or(now),
                    updated_at_ms: now,
                    rule_count: None,
                    revision: 0,
                };
                plan.actions.push(ImportAction {
                    action: if existing_scen.is_some() {
                        "update".into()
                    } else {
                        "create".into()
                    },
                    entity: "scenario".into(),
                    path: scpath.clone(),
                    id: Some(scenario_id.clone()),
                    key: Some(name.to_string()),
                });
                stats.scenarios_upserted += 1;
                let mut rule_data_list = Vec::new();
                for (ri, rdoc) in scdoc.rules.iter().enumerate() {
                    let rpath = format!("{}.rules[{}]", scpath, ri);
                    let (is_regex, pattern) = match rdoc.match_info.kind.as_str() {
                        "regex" => (true, rdoc.match_info.pattern.clone()),
                        "path" => {
                            if rdoc.match_info.pattern.contains('?') {
                                errors.push(ImportIssue::error(
                                    "IMPORT_VALIDATION_FAILED",
                                    &format!("{}.match.pattern", rpath),
                                    "path pattern must not contain '?' (use fullUrl)",
                                ));
                            }
                            (false, rdoc.match_info.pattern.clone())
                        }
                        "fullUrl" => (false, rdoc.match_info.pattern.clone()),
                        other => {
                            errors.push(ImportIssue::error(
                                "IMPORT_VALIDATION_FAILED",
                                &format!("{}.match.type", rpath),
                                format!("unknown match type: {}", other),
                            ));
                            continue;
                        }
                    };
                    if pattern.is_empty() {
                        errors.push(ImportIssue::error(
                            "IMPORT_VALIDATION_FAILED",
                            &format!("{}.match.pattern", rpath),
                            "pattern must not be empty",
                        ));
                    }
                    if is_regex && regex::Regex::new(&pattern).is_err() {
                        errors.push(ImportIssue::error(
                            "INVALID_REGEX",
                            &format!("{}.match.pattern", rpath),
                            "invalid regex pattern",
                        ));
                    }
                    let method = match crate::domain::Method::parse(&rdoc.match_info.method) {
                        Some(m) => m,
                        None => {
                            errors.push(ImportIssue::error(
                                "INVALID_METHOD",
                                &format!("{}.match.method", rpath),
                                format!("invalid method: {}", rdoc.match_info.method),
                            ));
                            continue;
                        }
                    };
                    if let Err(e) = validate_conditions(&rdoc.match_info.conditions) {
                        errors.push(ImportIssue::error(
                            "INVALID_CONDITION",
                            &format!("{}.match.conditions", rpath),
                            e,
                        ));
                    }
                    if let Some(fault) = &rdoc.fault
                        && let Err(e) = validate_fault(fault)
                    {
                        errors.push(ImportIssue::error(
                            "INVALID_FAULT",
                            &format!("{}.fault", rpath),
                            e.message,
                        ));
                    }
                    if let Err(e) = validate_response_spec(&rdoc.response, profile_default_charset)
                    {
                        errors.push(ImportIssue::error(
                            e.code,
                            &format!("{}.response", rpath),
                            e.message,
                        ));
                    }
                    if rdoc.response.kind == crate::domain::ResponseKind::Script
                        && let Err(e) = self.scripts.validate(&rdoc.response.body)
                    {
                        errors.push(ImportIssue::error(
                            "INVALID_SCRIPT",
                            &format!("{}.response.body", rpath),
                            e.to_string(),
                        ));
                    }
                    let rule_id = match &rdoc.id {
                        Some(id) => {
                            if let Some(existing) =
                                self.repo.get_rule(id).await.map_err(ControlError::from)?
                                && existing.service_id != service_id
                            {
                                errors.push(ImportIssue::error(
                                    "IMPORT_CONFLICT",
                                    &format!("{}.id", rpath),
                                    format!("rule id {} belongs to another service", id),
                                ));
                            }
                            if !seen_rule_ids.insert(id.clone()) {
                                errors.push(ImportIssue::error(
                                    "IMPORT_CONFLICT",
                                    &format!("{}.id", rpath),
                                    format!("duplicate rule id in document: {}", id),
                                ));
                            }
                            id.clone()
                        }
                        None => {
                            let id = format!("rule-{}", Uuid::new_v4());
                            seen_rule_ids.insert(id.clone());
                            id
                        }
                    };
                    let mk = rule_match_key(
                        &scenario_id,
                        &is_regex,
                        &pattern,
                        &method.to_string(),
                        &rdoc.match_info.conditions,
                    );
                    if let Some(existing_id) = match_keys.get(&mk)
                        && existing_id != &rule_id
                    {
                        errors.push(ImportIssue::error(
                            "IMPORT_CONFLICT",
                            &format!("{}.match.pattern", rpath),
                            format!("duplicate match conflicts with rule {}", existing_id),
                        ));
                    }
                    match_keys.insert(mk, rule_id.clone());
                    let mut variants = Vec::new();
                    let mut variant_ids = HashSet::new();
                    for (vi, vdoc) in rdoc.response_variants.iter().enumerate() {
                        let vpath = format!("{}.responseVariants[{}]", rpath, vi);
                        if vdoc.name.trim().is_empty() {
                            errors.push(ImportIssue::error(
                                "IMPORT_VALIDATION_FAILED",
                                &format!("{}.name", vpath),
                                "variant name must not be empty",
                            ));
                        }
                        if let Err(e) =
                            validate_response_spec(&vdoc.response, profile_default_charset)
                        {
                            errors.push(ImportIssue::error(
                                e.code,
                                &format!("{}.response", vpath),
                                e.message,
                            ));
                        }
                        if vdoc.response.kind == crate::domain::ResponseKind::Script
                            && let Err(e) = self.scripts.validate(&vdoc.response.body)
                        {
                            errors.push(ImportIssue::error(
                                "INVALID_SCRIPT",
                                &format!("{}.response.body", vpath),
                                e.to_string(),
                            ));
                        }
                        let vid = match &vdoc.id {
                            Some(id) => {
                                if !seen_variant_ids.insert(id.clone()) {
                                    errors.push(ImportIssue::error(
                                        "IMPORT_CONFLICT",
                                        &format!("{}.id", vpath),
                                        format!("duplicate variant id: {}", id),
                                    ));
                                }
                                if existing_rules.iter().any(|r| {
                                    r.id != rule_id
                                        && r.response_variants.iter().any(|v| &v.id == id)
                                }) {
                                    errors.push(ImportIssue::error(
                                        "IMPORT_CONFLICT",
                                        &format!("{}.id", vpath),
                                        format!("variant id {} belongs to another rule", id),
                                    ));
                                }
                                id.clone()
                            }
                            None => {
                                let id = format!("var-{}", Uuid::new_v4());
                                seen_variant_ids.insert(id.clone());
                                id
                            }
                        };
                        variant_ids.insert(vid.clone());
                        variants.push(MockResponseVariant {
                            id: vid,
                            rule_id: rule_id.clone(),
                            name: vdoc.name.clone(),
                            response: vdoc.response.clone(),
                        });
                    }
                    if let Some(selected) = &rdoc.selected_variant_id {
                        let existing_variant_ok = !variant_ids.contains(selected)
                            && existing_rules.iter().any(|r| {
                                r.id == rule_id
                                    && r.response_variants.iter().any(|v| &v.id == selected)
                            });
                        if !variant_ids.contains(selected) && !existing_variant_ok {
                            errors.push(ImportIssue::error(
                                "IMPORT_VALIDATION_FAILED",
                                &format!("{}.selectedVariantId", rpath),
                                "selectedVariantId does not belong to this rule",
                            ));
                        }
                    }
                    doc_variant_ids_by_rule.insert(rule_id.clone(), variant_ids);
                    let rule = MockRule {
                        group_id: None,
                        id: rule_id.clone(),
                        service_id: service_id.clone(),
                        scenario_id: scenario_id.clone(),
                        name: rdoc.name.clone(),
                        url_pattern: pattern,
                        is_regex,
                        method,
                        priority: rdoc.priority,
                        enabled: rdoc.enabled,
                        mode: rdoc.mode,
                        delay_ms: rdoc.delay_ms,
                        conditions: rdoc.match_info.conditions.clone(),
                        fault: rdoc.fault.clone(),
                        response: rdoc.response.clone(),
                        response_variants: Vec::new(),
                        selected_variant_id: rdoc.selected_variant_id.clone(),
                        source: rdoc.source,
                        requires_mode_choice: false,
                        created_at: existing_rules
                            .iter()
                            .find(|r| r.id == rule_id)
                            .map(|r| r.created_at)
                            .unwrap_or(now),
                        updated_at_ms: now,
                        revision: 0,
                    };
                    let existed = existing_rules.iter().any(|r| r.id == rule_id);
                    plan.actions.push(ImportAction {
                        action: if existed {
                            "update".into()
                        } else {
                            "create".into()
                        },
                        entity: "rule".into(),
                        path: rpath.clone(),
                        id: Some(rule_id.clone()),
                        key: None,
                    });
                    if existed {
                        stats.rules_updated += 1;
                    } else {
                        stats.rules_created += 1;
                    }
                    stats.variants_upserted += variants.len();
                    all_doc_rules.push(rule.clone());
                    rule_data_list.push(ImportRuleData {
                        rule,
                        variants,
                        selected_variant_id: rdoc.selected_variant_id.clone(),
                    });
                }
                scenario_data_list.push(ImportScenarioData {
                    scenario,
                    rules: rule_data_list,
                });
            }
            // 不删除未列出场景；仅 prune 规则/变体
            if input.prune {
                let doc_rule_ids: HashSet<String> =
                    all_doc_rules.iter().map(|r| r.id.clone()).collect();
                doc_rule_ids_by_service.insert(service_id.clone(), doc_rule_ids.clone());
                for r in &existing_rules {
                    if !doc_rule_ids.contains(&r.id) {
                        plan.actions.push(ImportAction {
                            action: "delete".into(),
                            entity: "rule".into(),
                            path: format!("{}.prune.rule", spath),
                            id: Some(r.id.clone()),
                            key: r.name.clone(),
                        });
                        stats.pruned_rules += 1;
                    } else if let Some(vids) = doc_variant_ids_by_rule.get(&r.id) {
                        for v in &r.response_variants {
                            if !vids.contains(&v.id) {
                                plan.actions.push(ImportAction {
                                    action: "delete".into(),
                                    entity: "variant".into(),
                                    path: format!("{}.prune.variant", spath),
                                    id: Some(v.id.clone()),
                                    key: Some(v.name.clone()),
                                });
                                stats.pruned_variants += 1;
                            }
                        }
                    }
                }
            }
            service_batch.push(ImportServiceData {
                service,
                scenarios: scenario_data_list,
            });
        }

        // prune delete lists
        let mut delete_rule_ids = Vec::new();
        let mut delete_variant_ids = Vec::new();
        if input.prune {
            let existing_services_map: HashMap<String, MockService> = existing_services
                .iter()
                .map(|s| (s.id.clone(), s.clone()))
                .collect();
            for sid in &service_ids_in_doc {
                let Some(svc) = existing_services_map.get(sid) else {
                    continue;
                };
                let existing_rules = self
                    .repo
                    .list_rules(&svc.id)
                    .await
                    .map_err(ControlError::from)?;
                let doc_ids = doc_rule_ids_by_service
                    .get(&svc.id)
                    .cloned()
                    .unwrap_or_default();
                for r in existing_rules {
                    if !doc_ids.contains(&r.id) {
                        delete_rule_ids.push(r.id.clone());
                    } else if let Some(vids) = doc_variant_ids_by_rule.get(&r.id) {
                        for v in r.response_variants {
                            if !vids.contains(&v.id) {
                                delete_variant_ids.push(v.id);
                            }
                        }
                    }
                }
            }
        }

        plan.warnings = warnings.clone();
        plan.errors = errors.clone();
        if !errors.is_empty() {
            let has_conflict = errors.iter().any(|e| e.code == "IMPORT_CONFLICT");
            let code = if has_conflict {
                "IMPORT_CONFLICT"
            } else {
                "IMPORT_VALIDATION_FAILED"
            };
            return Err(ControlError::new(code, "import validation failed")
                .with_details(serde_json::json!({ "errors": errors, "warnings": warnings })));
        }
        stats.affected_services = service_ids_in_doc.iter().cloned().collect();
        stats.affected_services.sort();
        let report = ImportReport {
            dry_run: input.dry_run,
            plan,
            applied: None,
            warnings,
            errors: Vec::new(),
        };
        if input.dry_run {
            Ok(PreparedImport {
                report,
                batch: None,
                stats,
            })
        } else {
            Ok(PreparedImport {
                report,
                batch: Some(ImportBatch {
                    profiles: profile_batch,
                    key_refs: key_ref_batch,
                    nacos_connections: connection_batch,
                    services: service_batch,
                    delete_rule_ids,
                    delete_variant_ids,
                }),
                stats,
            })
        }
    }
}

fn match_type(rule: &MockRule) -> &'static str {
    if rule.is_regex {
        "regex"
    } else if rule.url_pattern.contains('?') {
        "fullUrl"
    } else {
        "path"
    }
}

fn upstream_to_doc(
    upstream: &UpstreamConfig,
    conn_key_by_id: &HashMap<String, String>,
    path: &str,
) -> ControlResult<UpstreamDoc> {
    Ok(match upstream {
        UpstreamConfig::None => UpstreamDoc {
            kind: "none".into(),
            ..Default::default()
        },
        UpstreamConfig::Fixed { url } => {
            scan_url(&format!("{}.url", path), url)?;
            UpstreamDoc {
                kind: "fixed".into(),
                url: Some(url.clone()),
                ..Default::default()
            }
        }
        UpstreamConfig::Nacos {
            connection_id,
            service_name,
            namespace,
            group,
            healthy_only,
            cache_ttl_ms,
        } => UpstreamDoc {
            kind: "nacos".into(),
            connection_key: Some(conn_key_by_id.get(connection_id).cloned().ok_or_else(|| {
                ControlError::validation(
                    format!("{} references missing Nacos connection", path),
                    None,
                )
            })?),
            service_name: Some(service_name.clone()),
            namespace: namespace.clone(),
            group: group.clone(),
            healthy_only: Some(*healthy_only),
            cache_ttl_ms: Some(*cache_ttl_ms),
            ..Default::default()
        },
    })
}

fn convert_upstream_doc(
    doc: &UpstreamDoc,
    conn_id_by_key: &HashMap<String, String>,
    path: &str,
) -> ControlResult<UpstreamConfig> {
    match doc.kind.as_str() {
        "none" => {
            if doc.url.is_some() || doc.connection_key.is_some() || doc.service_name.is_some() {
                return Err(ControlError::validation(
                    format!("{}: type none accepts no other fields", path),
                    None,
                ));
            }
            Ok(UpstreamConfig::None)
        }
        "fixed" => {
            if doc.connection_key.is_some() || doc.service_name.is_some() {
                return Err(ControlError::validation(
                    format!("{}: type fixed only accepts url", path),
                    None,
                ));
            }
            let url = doc.url.clone().ok_or_else(|| {
                ControlError::validation(format!("{}: url is required for type fixed", path), None)
            })?;
            crate::proxy::client::build_forward_uri(&url, "/")
                .map_err(|e| ControlError::validation(format!("{}: {}", path, e), None))?;
            Ok(UpstreamConfig::Fixed { url })
        }
        "nacos" => {
            if doc.url.is_some() {
                return Err(ControlError::validation(
                    format!("{}: type nacos does not accept url", path),
                    None,
                ));
            }
            let key = doc.connection_key.clone().ok_or_else(|| {
                ControlError::validation(format!("{}: connectionKey is required", path), None)
            })?;
            let connection_id = conn_id_by_key.get(&key).cloned().ok_or_else(|| {
                ControlError::validation(
                    format!("{}: connectionKey not found: {}", path, key),
                    None,
                )
            })?;
            let service_name = doc.service_name.clone().ok_or_else(|| {
                ControlError::validation(format!("{}: serviceName is required", path), None)
            })?;
            if service_name.trim().is_empty() || service_name.contains("@@") {
                return Err(ControlError::validation(
                    format!("{}: invalid serviceName", path),
                    None,
                ));
            }
            Ok(UpstreamConfig::Nacos {
                connection_id,
                service_name,
                namespace: doc.namespace.clone(),
                group: doc.group.clone(),
                healthy_only: doc.healthy_only.unwrap_or(true),
                cache_ttl_ms: doc.cache_ttl_ms.unwrap_or(5000),
            })
        }
        other => Err(ControlError::validation(
            format!("{}: unknown upstream type: {}", path, other),
            None,
        )),
    }
}

fn export_response(
    spec: &MockResponseSpec,
    path: &str,
    warnings: &mut Vec<ImportIssue>,
) -> ControlResult<MockResponseSpec> {
    let mut out = spec.clone();
    let sensitive: Vec<String> = crate::domain::DEFAULT_SENSITIVE_HEADERS
        .iter()
        .map(|s| s.to_string())
        .collect();
    for (i, h) in out.headers.iter_mut().enumerate() {
        let lower = h.name.to_ascii_lowercase();
        if sensitive.contains(&lower) && !h.value.is_empty() {
            h.value = "***".into();
            warnings.push(ImportIssue::warning(
                "SECRET_HEADER_REDACTED",
                &format!("{}.headers[{}]", path, i),
                format!("sensitive header '{}' value replaced with ***", h.name),
            ));
        }
        if !h.value.is_empty() && h.value != "***" {
            scan_secret_text(&format!("{}.headers[{}]", path, i), Some(&h.value))?;
        }
    }
    if out.body_encoding == crate::domain::BodyEncoding::Text {
        scan_secret_text(&format!("{}.body", path), Some(&out.body))?;
    } else if let Ok(bytes) =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, out.body.trim())
        && let Ok(text) = String::from_utf8(bytes)
    {
        scan_secret_text(&format!("{}.body", path), Some(&text))?;
    }
    Ok(out)
}

fn scan_url(path: &str, url: &str) -> ControlResult<()> {
    if let Ok(parsed) = url::Url::parse(url)
        && (!parsed.username().is_empty() || parsed.password().is_some())
    {
        return Err(ControlError::new(
            "SECRET_FIELD_FORBIDDEN",
            format!(
                "{} contains URL userinfo; remove credentials before export",
                path
            ),
        ));
    }
    scan_secret_text(path, Some(url))
}

fn scan_secret_text(path: &str, text: Option<&str>) -> ControlResult<()> {
    let Some(text) = text else { return Ok(()) };
    if text.is_empty() {
        return Ok(());
    }
    let looks_private_key = text.contains("BEGIN") && text.contains("PRIVATE KEY");
    let jwt_re =
        regex::Regex::new(r"eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{4,}").unwrap();
    let bearer_re = regex::Regex::new(r"(?i)bearer\s+[A-Za-z0-9._~+/=-]{8,}").unwrap();
    let aws_re = regex::Regex::new(r"AKIA[0-9A-Z]{16}").unwrap();
    let sk_re = regex::Regex::new(r"sk-[A-Za-z0-9]{20,}").unwrap();
    if looks_private_key
        || jwt_re.is_match(text)
        || bearer_re.is_match(text)
        || aws_re.is_match(text)
        || sk_re.is_match(text)
    {
        return Err(ControlError::new(
            "SECRET_FIELD_FORBIDDEN",
            format!(
                "{} appears to contain hardcoded secret material; remove before export",
                path
            ),
        ));
    }
    Ok(())
}

fn scan_forbidden_keys(value: &serde_json::Value, path: &str) -> ControlResult<()> {
    const FORBIDDEN: &[&str] = &[
        "password",
        "accesstoken",
        "access_token",
        "secretref",
        "secret_ref",
        "secret",
        "privatekey",
        "private_key",
        "token",
        "material",
    ];
    const ALLOWED: &[&str] = &[
        "passwordenv",
        "password_env",
        "accesstokenenv",
        "access_token_env",
    ];
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if ALLOWED.contains(&lower.as_str()) {
                    continue;
                }
                if FORBIDDEN.contains(&lower.as_str()) {
                    return Err(ControlError::new(
                        "SECRET_FIELD_FORBIDDEN",
                        format!(
                            "{}.{} is a forbidden secret field in import/config documents",
                            path, k
                        ),
                    ));
                }
                scan_forbidden_keys(v, &format!("{}.{}", path, k))?;
            }
            Ok(())
        }
        serde_json::Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                scan_forbidden_keys(v, &format!("{}[{}]", path, i))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn rule_match_key(
    scenario_id: &str,
    is_regex: &bool,
    pattern: &str,
    method: &str,
    conditions: &RuleConditions,
) -> (String, String) {
    let conditions_json = serde_json::to_string(conditions).unwrap_or_default();
    (
        scenario_id.to_string(),
        format!(
            "{}|{}|{}|{}",
            is_regex,
            pattern,
            method.to_uppercase(),
            conditions_json
        ),
    )
}

fn validate_conditions(conditions: &RuleConditions) -> std::result::Result<(), String> {
    for c in conditions.headers.iter().chain(conditions.query.iter()) {
        if c.name.trim().is_empty() {
            return Err("condition name must not be empty".into());
        }
        match c.op {
            crate::domain::ConditionOp::Equals => {
                if c.value.is_none() {
                    return Err(format!(
                        "condition {} with op=equals requires value",
                        c.name
                    ));
                }
            }
            crate::domain::ConditionOp::Exists => {
                if c.value.as_deref().is_some_and(|v| !v.is_empty()) {
                    return Err(format!(
                        "condition {} with op=exists must not have value",
                        c.name
                    ));
                }
            }
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn _unused(_: ScenarioDeletePolicy, _: HeaderEntry, _: ScriptEngine) {}

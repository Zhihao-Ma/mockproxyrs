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

//! SQLite 数据仓库实现

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use r2d2::Pool;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use tokio::sync::RwLock;

use super::migrations::MIGRATIONS;
use super::{ImportBatch, MockRepository};
use crate::conflict::RuleMeta;
use crate::domain::{
    BankProfile, BodyEncoding, CallbackTemplate, Charset, EventDirection, EventFilter, EventPage,
    EventQuery, FaultConfig, HeaderEntry, KeyRefMeta, KeyType, Method, MockResponseSpec,
    MockResponseVariant, MockRule, MockService, NacosAuthMode, NacosConnection, NacosEnvironment,
    RedactionConfig, RequestEvent, RuleConditions, RuleGroup, RuleGroupSummary, RuleMode,
    RuleSource, Scenario, UpstreamConfig, now_ms,
};
use crate::error::{MockproxyrsError, Result};

fn db_err(e: impl std::fmt::Display) -> MockproxyrsError {
    MockproxyrsError::Database(e.to_string())
}

fn json_err(context: &str, e: serde_json::Error) -> MockproxyrsError {
    MockproxyrsError::Database(format!("invalid json in {}: {}", context, e))
}

/// SQLite 数据仓库实现
pub struct SqliteRepository {
    pool: Pool<SqliteConnectionManager>,
    write_lock: Arc<RwLock<()>>,
}

impl SqliteRepository {
    fn open(pool: Pool<SqliteConnectionManager>) -> Result<Self> {
        let mut conn = pool.get().map_err(db_err)?;
        conn.execute_batch("PRAGMA foreign_keys = OFF;")
            .map_err(db_err)?;
        MIGRATIONS.to_latest(&mut conn).map_err(db_err)?;
        // 完整性检查
        let mut stmt = conn.prepare("PRAGMA foreign_key_check").map_err(db_err)?;
        let violations: i64 = stmt.query_map([], |_| Ok(1_i64)).map_err(db_err)?.count() as i64;
        drop(stmt);
        if violations > 0 {
            return Err(MockproxyrsError::Database(format!(
                "foreign_key_check failed: {} violation(s)",
                violations
            )));
        }
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(db_err)?;
        Ok(Self {
            pool,
            write_lock: Arc::new(RwLock::new(())),
        })
    }

    /// 创建文件数据库仓库
    pub fn new<P: AsRef<Path>>(path: P) -> Result<Self> {
        let is_file = path.as_ref().to_string_lossy() != ":memory:";
        let manager = SqliteConnectionManager::file(path)
            .with_init(|c| c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;"));
        let pool = Pool::builder().max_size(4).build(manager).map_err(db_err)?;
        if is_file {
            let conn = pool.get().map_err(db_err)?;
            let _: String = conn
                .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
                .unwrap_or_else(|_| "memory".to_string());
        }
        Self::open(pool)
    }

    /// 创建内存数据库（测试）
    pub fn in_memory() -> Result<Self> {
        let manager = SqliteConnectionManager::memory()
            .with_init(|c| c.execute_batch("PRAGMA foreign_keys=ON;"));
        let pool = Pool::builder().max_size(1).build(manager).map_err(db_err)?;
        Self::open(pool)
    }

    fn get_conn(&self) -> Result<r2d2::PooledConnection<SqliteConnectionManager>> {
        self.pool.get().map_err(db_err)
    }
}

/// 分配单调递增的创建时间戳（毫秒）：同毫秒内多次创建也能保证「较新者优先」的确定性顺序
fn allocate_created_at(tx: &rusqlite::Transaction<'_>, table: &str) -> Result<i64> {
    debug_assert!(matches!(table, "mock_rule" | "mock_rule_group"));
    let max: i64 = tx
        .query_row(
            &format!("SELECT COALESCE(MAX(created_at_ms), 0) FROM {table}"),
            [],
            |row| row.get(0),
        )
        .map_err(db_err)?;
    Ok(now_ms().max(max.saturating_add(1)))
}

/// 分组摘要查询（单条 / 列表共用聚合列）
const GROUP_SUMMARY_SELECT: &str = "SELECT g.id, g.service_id, g.name, g.created_at_ms,
            COUNT(r.id),
            COALESCE(SUM(CASE WHEN r.enabled = 1 THEN 1 ELSE 0 END), 0)
     FROM mock_rule_group g
     LEFT JOIN mock_rule r ON r.group_id = g.id";

fn row_to_group_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuleGroupSummary> {
    Ok(RuleGroupSummary {
        id: row.get(0)?,
        service_id: row.get(1)?,
        name: row.get(2)?,
        created_at: row.get(3)?,
        rule_count: row.get(4)?,
        enabled_count: row.get(5)?,
    })
}

fn bump_revision(tx: &rusqlite::Transaction<'_>, service_id: &str) -> Result<u64> {
    let now = now_ms();
    let changed = tx
        .execute(
            "UPDATE mock_service SET revision = revision + 1, updated_at_ms = ? WHERE id = ?",
            params![now, service_id],
        )
        .map_err(db_err)?;
    if changed == 0 {
        return Err(MockproxyrsError::NotFound(format!(
            "service not found: {}",
            service_id
        )));
    }
    let revision: i64 = tx
        .query_row(
            "SELECT revision FROM mock_service WHERE id = ?",
            params![service_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    Ok(revision.max(0) as u64)
}

fn parse_upstream(s: &str) -> UpstreamConfig {
    serde_json::from_str(s).unwrap_or_default()
}

fn parse_redaction(s: Option<String>) -> Option<RedactionConfig> {
    s.and_then(|v| serde_json::from_str(&v).ok())
}

fn parse_nacos_register(s: Option<String>) -> Option<crate::domain::NacosRegisterConfig> {
    s.and_then(|v| serde_json::from_str(&v).ok())
}

fn service_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MockService> {
    let upstream_json: String = row.get("upstream_json")?;
    let nacos_register_json: Option<String> = row.get("nacos_register_json")?;
    let redaction_json: Option<String> = row.get("redaction_json")?;
    Ok(MockService {
        id: row.get("id")?,
        key: row.get("service_key")?,
        name: row.get("name")?,
        listen_addr: row.get("listen_addr")?,
        profile_id: row.get("profile_id")?,
        upstream: parse_upstream(&upstream_json),
        tls_verify: row.get::<_, i64>("tls_verify")? != 0,
        connect_timeout_ms: row.get::<_, i64>("connect_timeout_ms")? as u64,
        read_timeout_ms: row.get::<_, i64>("read_timeout_ms")? as u64,
        nacos_register: parse_nacos_register(nacos_register_json),
        redaction: parse_redaction(redaction_json),
        revision: row.get::<_, i64>("revision")?.max(0) as u64,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

const SERVICE_COLUMNS: &str = "id, name, listen_addr, target_url, service_key, profile_id, upstream_json, tls_verify, connect_timeout_ms, read_timeout_ms, nacos_register_json, redaction_json, revision, created_at_ms, updated_at_ms";

fn rule_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MockRule> {
    let method_str: String = row.get("method")?;
    let mode_str: String = row.get("mode")?;
    let source_str: String = row.get("source")?;
    let conditions_json: String = row.get("conditions_json")?;
    let fault_json: Option<String> = row.get("fault_json")?;
    let response_json: String = row.get("response_json")?;
    let conditions: RuleConditions = serde_json::from_str(&conditions_json).unwrap_or_default();
    let fault: Option<FaultConfig> = fault_json.and_then(|s| serde_json::from_str(&s).ok());
    let response: MockResponseSpec = serde_json::from_str(&response_json).unwrap_or_default();
    Ok(MockRule {
        id: row.get("id")?,
        service_id: row.get("service_id")?,
        scenario_id: row.get("scenario_id")?,
        group_id: row.get("group_id")?,
        name: row.get("name")?,
        url_pattern: row.get("url_pattern")?,
        is_regex: row.get::<_, i64>("is_regex")? != 0,
        method: Method::parse(&method_str).unwrap_or(Method::All),
        priority: row.get::<_, i64>("priority")? as i32,
        enabled: row.get::<_, i64>("enabled")? != 0,
        mode: match mode_str.as_str() {
            "forward" => RuleMode::Forward,
            "record" => RuleMode::Record,
            "mock_and_record" => RuleMode::MockAndRecord,
            _ => RuleMode::Mock,
        },
        delay_ms: row
            .get::<_, Option<i64>>("delay_ms")?
            .map(|v| v.max(0) as u64),
        conditions,
        fault,
        response,
        response_variants: Vec::new(),
        selected_variant_id: row.get("selected_variant_id")?,
        source: match source_str.as_str() {
            "recorded" => RuleSource::Recorded,
            "har" => RuleSource::Har,
            "openapi" => RuleSource::OpenApi,
            _ => RuleSource::Manual,
        },
        requires_mode_choice: row.get::<_, i64>("requires_mode_choice")? != 0,
        created_at: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        revision: 0,
    })
}

const RULE_COLUMNS: &str = "id, service_id, scenario_id, group_id, name, url_pattern, is_regex, method, enabled, priority, mode, delay_ms, conditions_json, fault_json, response_json, source, requires_mode_choice, selected_variant_id, created_at_ms, updated_at_ms";

fn variant_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MockResponseVariant> {
    let response_json: String = row.get("response_json")?;
    Ok(MockResponseVariant {
        id: row.get("id")?,
        rule_id: row.get("rule_id")?,
        name: row.get("name")?,
        response: serde_json::from_str(&response_json).unwrap_or_default(),
    })
}

fn scenario_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Scenario> {
    Ok(Scenario {
        id: row.get("id")?,
        service_id: row.get("service_id")?,
        name: row.get("name")?,
        is_default: row.get::<_, i64>("is_default")? != 0,
        is_active: row.get::<_, i64>("is_active")? != 0,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        rule_count: None,
        revision: 0,
    })
}

fn service_revision(conn: &Connection, service_id: &str) -> Result<u64> {
    let rev: Option<i64> = conn
        .query_row(
            "SELECT revision FROM mock_service WHERE id = ?",
            params![service_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    Ok(rev.unwrap_or(0).max(0) as u64)
}

fn load_variants(conn: &Connection, rule_id: &str) -> Result<Vec<MockResponseVariant>> {
    let mut stmt = conn
        .prepare("SELECT id, rule_id, name, response_json FROM mock_response_variant WHERE rule_id = ? ORDER BY position ASC, rowid ASC")
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![rule_id], variant_from_row)
        .map_err(db_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db_err)?;
    Ok(rows)
}

fn load_service(conn: &Connection, where_clause: &str, param: &str) -> Result<Option<MockService>> {
    let sql = format!(
        "SELECT {} FROM mock_service WHERE {}",
        SERVICE_COLUMNS, where_clause
    );
    conn.query_row(&sql, params![param], service_from_row)
        .optional()
        .map_err(db_err)
}

fn mode_to_str(mode: RuleMode) -> &'static str {
    match mode {
        RuleMode::Mock => "mock",
        RuleMode::Forward => "forward",
        RuleMode::Record => "record",
        RuleMode::MockAndRecord => "mock_and_record",
    }
}

fn source_to_str(source: RuleSource) -> &'static str {
    match source {
        RuleSource::Manual => "manual",
        RuleSource::Recorded => "recorded",
        RuleSource::Har => "har",
        RuleSource::OpenApi => "openapi",
    }
}

fn event_to_values(e: &RequestEvent) -> Vec<Value> {
    let opt_text = |v: &Option<String>| v.clone().map(Value::Text).unwrap_or(Value::Null);
    let headers = |h: &[HeaderEntry]| {
        Value::Text(serde_json::to_string(h).unwrap_or_else(|_| "[]".to_string()))
    };
    let charset = |c: Option<Charset>| {
        c.map(|c| Value::Text(c.as_str().to_string()))
            .unwrap_or(Value::Null)
    };
    let encoding = |b: BodyEncoding| {
        Value::Text(match b {
            BodyEncoding::Text => "text".to_string(),
            BodyEncoding::Base64 => "base64".to_string(),
        })
    };
    vec![
        Value::Text(e.id.clone()),
        Value::Integer(e.schema_version as i64),
        Value::Text(e.request_id.clone()),
        Value::Text(match e.direction {
            EventDirection::Inbound => "inbound".to_string(),
            EventDirection::Callback => "callback".to_string(),
        }),
        Value::Text(e.service_id.clone()),
        Value::Text(e.service_name.clone()),
        opt_text(&e.profile_id),
        opt_text(&e.scenario_id),
        opt_text(&e.scenario_name),
        opt_text(&e.matched_rule_id),
        opt_text(&e.matched_rule_name),
        opt_text(&e.matched_variant_id),
        opt_text(&e.match_reason),
        opt_text(&e.unmatched_reason),
        e.mode
            .map(|m| Value::Text(mode_to_str(m).to_string()))
            .unwrap_or(Value::Null),
        Value::Integer(e.is_mock as i64),
        Value::Integer(e.forwarded as i64),
        Value::Text(e.method.clone()),
        Value::Text(e.url.clone()),
        Value::Text(e.path.clone()),
        Value::Text(e.query.clone()),
        headers(&e.request_headers),
        opt_text(&e.request_body),
        encoding(e.request_body_encoding),
        charset(e.request_body_charset),
        Value::Integer(e.request_body_truncated as i64),
        Value::Integer(e.request_body_omitted as i64),
        e.response_status
            .map(|s| Value::Integer(s as i64))
            .unwrap_or(Value::Null),
        headers(&e.response_headers),
        opt_text(&e.response_body),
        encoding(e.response_body_encoding),
        charset(e.response_body_charset),
        Value::Integer(e.response_body_truncated as i64),
        Value::Integer(e.response_body_omitted as i64),
        opt_text(&e.response_source),
        opt_text(&e.upstream_address),
        e.upstream_status
            .map(|s| Value::Integer(s as i64))
            .unwrap_or(Value::Null),
        e.upstream_duration_ms
            .map(|v| Value::Integer(v as i64))
            .unwrap_or(Value::Null),
        opt_text(&e.upstream_error),
        Value::Integer(e.total_duration_ms as i64),
        opt_text(&e.fault_type),
        opt_text(&e.error_code),
        opt_text(&e.error_message),
        Value::Integer(e.is_recording as i64),
        Value::Integer(e.redacted as i64),
        Value::Integer(e.created_at_ms),
        Value::Integer(e.completed_at_ms),
    ]
}

fn event_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestEvent> {
    let parse_headers =
        |s: String| -> Vec<HeaderEntry> { serde_json::from_str(&s).unwrap_or_default() };
    let parse_charset = |s: Option<String>| s.and_then(|v| Charset::parse(&v));
    let parse_encoding = |s: String| -> BodyEncoding {
        if s == "base64" {
            BodyEncoding::Base64
        } else {
            BodyEncoding::Text
        }
    };
    let mode_str: Option<String> = row.get("mode")?;
    Ok(RequestEvent {
        id: row.get("id")?,
        request_id: row.get("request_id")?,
        direction: match row.get::<_, String>("direction")?.as_str() {
            "callback" => EventDirection::Callback,
            _ => EventDirection::Inbound,
        },
        service_id: row.get("service_id")?,
        service_name: row.get("service_name")?,
        profile_id: row.get("profile_id")?,
        scenario_id: row.get("scenario_id")?,
        scenario_name: row.get("scenario_name")?,
        matched_rule_id: row.get("matched_rule_id")?,
        matched_rule_name: row.get("matched_rule_name")?,
        matched_variant_id: row.get("matched_variant_id")?,
        mode: mode_str.and_then(|m| match m.as_str() {
            "mock" => Some(RuleMode::Mock),
            "forward" => Some(RuleMode::Forward),
            "record" => Some(RuleMode::Record),
            "mock_and_record" => Some(RuleMode::MockAndRecord),
            _ => None,
        }),
        is_mock: row.get::<_, i64>("is_mock")? != 0,
        forwarded: row.get::<_, i64>("forwarded")? != 0,
        method: row.get("method")?,
        url: row.get("url")?,
        path: row.get("path")?,
        query: row.get("query")?,
        request_headers: parse_headers(row.get("request_headers_json")?),
        request_body: row.get("request_body")?,
        request_body_encoding: parse_encoding(row.get("request_body_encoding")?),
        request_body_charset: parse_charset(row.get("request_body_charset")?),
        request_body_truncated: row.get::<_, i64>("request_body_truncated")? != 0,
        request_body_omitted: row.get::<_, i64>("request_body_omitted")? != 0,
        response_status: row
            .get::<_, Option<i64>>("response_status")?
            .map(|v| v as u16),
        response_headers: parse_headers(row.get("response_headers_json")?),
        response_body: row.get("response_body")?,
        response_body_encoding: parse_encoding(row.get("response_body_encoding")?),
        response_body_charset: parse_charset(row.get("response_body_charset")?),
        response_body_truncated: row.get::<_, i64>("response_body_truncated")? != 0,
        response_body_omitted: row.get::<_, i64>("response_body_omitted")? != 0,
        response_source: row.get("response_source")?,
        upstream_address: row.get("upstream_address")?,
        upstream_status: row
            .get::<_, Option<i64>>("upstream_status")?
            .map(|v| v as u16),
        upstream_duration_ms: row
            .get::<_, Option<i64>>("upstream_duration_ms")?
            .map(|v| v as u64),
        upstream_error: row.get("upstream_error")?,
        total_duration_ms: row.get::<_, i64>("total_duration_ms")?.max(0) as u64,
        fault_type: row.get("fault_type")?,
        error_code: row.get("error_code")?,
        error_message: row.get("error_message")?,
        match_reason: row.get("match_reason")?,
        unmatched_reason: row.get("unmatched_reason")?,
        is_recording: row.get::<_, i64>("is_recording")? != 0,
        redacted: row.get::<_, i64>("redacted")? != 0,
        schema_version: row.get::<_, i64>("schema_version")?.max(0) as u32,
        created_at_ms: row.get("created_at_ms")?,
        completed_at_ms: row.get("completed_at_ms")?,
    })
}

fn event_filter_sql(filter: &EventFilter) -> (Vec<String>, Vec<Value>) {
    let mut clauses = Vec::new();
    let mut args = Vec::new();
    if let Some(service_id) = &filter.service_id {
        clauses.push("service_id = ?".to_string());
        args.push(Value::Text(service_id.clone()));
    }
    if let Some(rule_id) = &filter.rule_id {
        clauses.push("matched_rule_id = ?".to_string());
        args.push(Value::Text(rule_id.clone()));
    }
    if let Some(mode) = &filter.mode {
        if mode == "none" {
            clauses.push("mode IS NULL".to_string());
        } else {
            clauses.push("mode = ?".to_string());
            args.push(Value::Text(mode.clone()));
        }
    }
    if let Some(status) = filter.status {
        clauses.push("response_status = ?".to_string());
        args.push(Value::Integer(status as i64));
    }
    if let Some(is_recording) = filter.is_recording {
        clauses.push("is_recording = ?".to_string());
        args.push(Value::Integer(is_recording as i64));
    }
    if let Some(direction) = filter.direction {
        clauses.push("direction = ?".to_string());
        args.push(Value::Text(match direction {
            EventDirection::Inbound => "inbound".to_string(),
            EventDirection::Callback => "callback".to_string(),
        }));
    }
    if let Some(unmatched_reason) = &filter.unmatched_reason {
        clauses.push("unmatched_reason = ?".to_string());
        args.push(Value::Text(unmatched_reason.clone()));
    }
    if let Some(from_ms) = filter.from_ms {
        clauses.push("created_at_ms >= ?".to_string());
        args.push(Value::Integer(from_ms));
    }
    if let Some(to_ms) = filter.to_ms {
        clauses.push("created_at_ms <= ?".to_string());
        args.push(Value::Integer(to_ms));
    }
    (clauses, args)
}

fn encode_cursor(e: &RequestEvent) -> String {
    format!("{}:{}", e.created_at_ms, e.id)
}

fn decode_cursor(cursor: &str) -> Option<(i64, String)> {
    let (ts, id) = cursor.split_once(':')?;
    Some((ts.parse().ok()?, id.to_string()))
}

#[async_trait]
impl MockRepository for SqliteRepository {
    async fn list_services(&self) -> Result<Vec<MockService>> {
        let conn = self.get_conn()?;
        let sql = format!(
            "SELECT {} FROM mock_service ORDER BY created_at_ms ASC, id ASC",
            SERVICE_COLUMNS
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map([], service_from_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }

    async fn get_service(&self, id: &str) -> Result<Option<MockService>> {
        let conn = self.get_conn()?;
        load_service(&conn, "id = ?", id)
    }

    async fn get_service_by_key(&self, key: &str) -> Result<Option<MockService>> {
        let conn = self.get_conn()?;
        load_service(&conn, "service_key = ?", key)
    }

    async fn save_service(&self, service: &MockService) -> Result<MockService> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let now = now_ms();
        let existing: Option<(i64, i64)> = tx
            .query_row(
                "SELECT revision, created_at_ms FROM mock_service WHERE id = ?",
                params![service.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        let target_url = service.legacy_target_url();
        let upstream_json =
            serde_json::to_string(&service.upstream).map_err(|e| json_err("upstream", e))?;
        let nacos_json = service
            .nacos_register
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| json_err("nacos_register", e))?;
        let redaction_json = service
            .redaction
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| json_err("redaction", e))?;

        let stored = if let Some((old_rev, created)) = existing {
            let new_rev = old_rev.max(0) as u64 + 1;
            tx.execute(
                r#"UPDATE mock_service SET name=?2, listen_addr=?3, target_url=?4, service_key=?5,
                    profile_id=?6, upstream_json=?7, tls_verify=?8, connect_timeout_ms=?9, read_timeout_ms=?10,
                    nacos_register_json=?11, redaction_json=?12, revision=?13, updated_at_ms=?14 WHERE id=?1"#,
                params![
                    service.id,
                    service.name,
                    service.listen_addr,
                    target_url,
                    service.key,
                    service.profile_id,
                    upstream_json,
                    service.tls_verify as i64,
                    service.connect_timeout_ms as i64,
                    service.read_timeout_ms as i64,
                    nacos_json,
                    redaction_json,
                    new_rev as i64,
                    now,
                ],
            )
            .map_err(db_err)?;
            let mut s = service.clone();
            s.revision = new_rev;
            s.created_at_ms = created;
            s.updated_at_ms = now;
            s
        } else {
            tx.execute(
                r#"INSERT INTO mock_service (id, name, listen_addr, target_url, service_key, profile_id,
                    upstream_json, tls_verify, connect_timeout_ms, read_timeout_ms, nacos_register_json,
                    redaction_json, revision, created_at_ms, updated_at_ms)
                    VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,0,?13,?14)"#,
                params![
                    service.id,
                    service.name,
                    service.listen_addr,
                    target_url,
                    service.key,
                    service.profile_id,
                    upstream_json,
                    service.tls_verify as i64,
                    service.connect_timeout_ms as i64,
                    service.read_timeout_ms as i64,
                    nacos_json,
                    redaction_json,
                    now,
                    now,
                ],
            )
            .map_err(db_err)?;
            // 默认场景
            let scenario_id = Scenario::default_id(&service.id);
            tx.execute(
                r#"INSERT INTO mock_scenario (id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms)
                    VALUES (?1, ?2, 'default', 1, 1, ?3, ?4)"#,
                params![scenario_id, service.id, now, now],
            )
            .map_err(db_err)?;
            let mut s = service.clone();
            s.revision = 0;
            s.created_at_ms = now;
            s.updated_at_ms = now;
            s
        };
        tx.commit().map_err(db_err)?;
        Ok(stored)
    }

    async fn delete_service(&self, id: &str) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        tx.execute("DELETE FROM mock_response_variant WHERE rule_id IN (SELECT id FROM mock_rule WHERE service_id = ?)", params![id]).map_err(db_err)?;
        tx.execute("DELETE FROM mock_rule WHERE service_id = ?", params![id])
            .map_err(db_err)?;
        tx.execute(
            "DELETE FROM mock_scenario WHERE service_id = ?",
            params![id],
        )
        .map_err(db_err)?;
        // 分组随服务一并删除（依赖 ON DELETE CASCADE；这里显式清理避免 PRAGMA 差异）
        tx.execute(
            "DELETE FROM mock_rule_group WHERE service_id = ?",
            params![id],
        )
        .map_err(db_err)?;
        tx.execute("DELETE FROM mock_service WHERE id = ?", params![id])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    async fn list_rules(&self, service_id: &str) -> Result<Vec<MockRule>> {
        let conn = self.get_conn()?;
        let sql = format!(
            "SELECT {} FROM mock_rule WHERE service_id = ? ORDER BY created_at_ms DESC, rowid DESC",
            RULE_COLUMNS
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let mut rules = stmt
            .query_map(params![service_id], rule_from_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let rev = service_revision(&conn, service_id)?;
        for rule in &mut rules {
            rule.response_variants = load_variants(&conn, &rule.id)?;
            rule.revision = rev;
        }
        Ok(rules)
    }

    async fn list_rules_scenario(
        &self,
        service_id: &str,
        scenario_id: &str,
    ) -> Result<Vec<MockRule>> {
        let conn = self.get_conn()?;
        let sql = format!(
            "SELECT {} FROM mock_rule WHERE service_id = ? AND scenario_id = ? ORDER BY created_at_ms DESC, rowid DESC",
            RULE_COLUMNS
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let mut rules = stmt
            .query_map(params![service_id, scenario_id], rule_from_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let rev = service_revision(&conn, service_id)?;
        for rule in &mut rules {
            rule.response_variants = load_variants(&conn, &rule.id)?;
            rule.revision = rev;
        }
        Ok(rules)
    }

    async fn get_rule(&self, id: &str) -> Result<Option<MockRule>> {
        let conn = self.get_conn()?;
        let sql = format!("SELECT {} FROM mock_rule WHERE id = ?", RULE_COLUMNS);
        let rule = conn
            .query_row(&sql, params![id], rule_from_row)
            .optional()
            .map_err(db_err)?;
        match rule {
            Some(mut r) => {
                r.response_variants = load_variants(&conn, &r.id)?;
                r.revision = service_revision(&conn, &r.service_id)?;
                Ok(Some(r))
            }
            None => Ok(None),
        }
    }

    async fn save_rule(&self, rule: &MockRule) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let now = now_ms();
        let existing_created: Option<i64> = tx
            .query_row(
                "SELECT created_at_ms FROM mock_rule WHERE id = ?",
                params![rule.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        // 插入路径一律由仓库在当前事务内分配单调 created_at（同毫秒/时钟回拨/克隆/导入都稳定）；
        // 更新路径保持原 created_at 不变。
        let created_at = match existing_created {
            Some(v) => v,
            None => allocate_created_at(&tx, "mock_rule")?,
        };
        // 分组归属校验：必须存在且与规则同服务（外键只防不存在，防不了跨服务）
        if let Some(group_id) = rule.group_id.as_deref() {
            let group_service: Option<String> = tx
                .query_row(
                    "SELECT service_id FROM mock_rule_group WHERE id = ?1",
                    params![group_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(db_err)?;
            let Some(group_service) = group_service else {
                return Err(MockproxyrsError::Validation(format!(
                    "rule group not found: {}",
                    group_id
                )));
            };
            if group_service != rule.service_id {
                return Err(MockproxyrsError::Validation(format!(
                    "rule group {} does not belong to rule service",
                    group_id
                )));
            }
        }
        let conditions_json =
            serde_json::to_string(&rule.conditions).map_err(|e| json_err("conditions", e))?;
        let fault_json = rule
            .fault
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| json_err("fault", e))?;
        let response_json =
            serde_json::to_string(&rule.response).map_err(|e| json_err("response", e))?;
        let name = rule
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        tx.execute(
            r#"INSERT INTO mock_rule (id, service_id, scenario_id, name, url_pattern, is_regex, method, enabled,
                priority, mode, delay_ms, conditions_json, fault_json, response_json, source, requires_mode_choice,
                selected_variant_id, created_at_ms, updated_at_ms, group_id)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,NULL,?17,?18,?19)
                ON CONFLICT(id) DO UPDATE SET
                    scenario_id=excluded.scenario_id, name=excluded.name, url_pattern=excluded.url_pattern,
                    is_regex=excluded.is_regex, method=excluded.method, enabled=excluded.enabled,
                    priority=excluded.priority, mode=excluded.mode, delay_ms=excluded.delay_ms,
                    conditions_json=excluded.conditions_json, fault_json=excluded.fault_json,
                    response_json=excluded.response_json, source=excluded.source,
                    requires_mode_choice=excluded.requires_mode_choice, updated_at_ms=excluded.updated_at_ms"#,
            params![
                rule.id,
                rule.service_id,
                rule.scenario_id,
                name,
                rule.url_pattern,
                rule.is_regex as i64,
                rule.method.as_str(),
                rule.enabled as i64,
                rule.priority as i64,
                mode_to_str(rule.mode),
                rule.delay_ms.map(|v| v as i64),
                conditions_json,
                fault_json,
                response_json,
                source_to_str(rule.source),
                rule.requires_mode_choice as i64,
                created_at,
                now,
                rule.group_id,
            ],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &rule.service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn delete_rule(&self, id: &str) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: Option<String> = tx
            .query_row(
                "SELECT service_id FROM mock_rule WHERE id = ?",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(service_id) = service_id else {
            return Err(MockproxyrsError::NotFound(format!(
                "rule not found: {}",
                id
            )));
        };
        tx.execute(
            "DELETE FROM mock_response_variant WHERE rule_id = ?",
            params![id],
        )
        .map_err(db_err)?;
        tx.execute("DELETE FROM mock_rule WHERE id = ?", params![id])
            .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn delete_rules_by_service(&self, service_id: &str) -> Result<Vec<String>> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let rule_ids: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM mock_rule WHERE service_id = ?")
                .map_err(db_err)?;
            let rows = stmt
                .query_map(params![service_id], |row| row.get(0))
                .map_err(db_err)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        tx.execute("DELETE FROM mock_response_variant WHERE rule_id IN (SELECT id FROM mock_rule WHERE service_id = ?)", params![service_id]).map_err(db_err)?;
        tx.execute(
            "DELETE FROM mock_rule WHERE service_id = ?",
            params![service_id],
        )
        .map_err(db_err)?;
        if !rule_ids.is_empty() {
            let _ = bump_revision(&tx, service_id)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(rule_ids)
    }

    async fn list_rule_groups(&self, service_id: &str) -> Result<Vec<RuleGroupSummary>> {
        let conn = self.get_conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "{} WHERE g.service_id = ?1 GROUP BY g.id ORDER BY g.created_at_ms DESC, g.rowid DESC",
                GROUP_SUMMARY_SELECT
            ))
            .map_err(db_err)?;
        let groups = stmt
            .query_map(params![service_id], row_to_group_summary)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(groups)
    }

    async fn get_rule_group(&self, id: &str) -> Result<Option<RuleGroup>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT id, service_id, name, created_at_ms FROM mock_rule_group WHERE id = ?1",
            params![id],
            |row| {
                Ok(RuleGroup {
                    id: row.get(0)?,
                    service_id: row.get(1)?,
                    name: row.get(2)?,
                    created_at: row.get(3)?,
                })
            },
        )
        .optional()
        .map_err(db_err)
    }

    async fn get_rule_group_summary(&self, id: &str) -> Result<Option<RuleGroupSummary>> {
        let conn = self.get_conn()?;
        conn.query_row(
            &format!("{} WHERE g.id = ?1 GROUP BY g.id", GROUP_SUMMARY_SELECT),
            params![id],
            row_to_group_summary,
        )
        .optional()
        .map_err(db_err)
    }

    async fn create_rule_group(&self, group: &RuleGroup) -> Result<RuleGroupSummary> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM mock_service WHERE id = ?1)",
                params![group.service_id],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        if !service_exists {
            return Err(MockproxyrsError::NotFound(format!(
                "service not found: {}",
                group.service_id
            )));
        }
        let created_at = allocate_created_at(&tx, "mock_rule_group")?;
        let name = crate::domain::normalize_group_name(group.name.clone());
        tx.execute(
            "INSERT INTO mock_rule_group (id, service_id, name, created_at_ms) VALUES (?1, ?2, ?3, ?4)",
            params![group.id, group.service_id, name, created_at],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(RuleGroupSummary {
            id: group.id.clone(),
            service_id: group.service_id.clone(),
            name,
            created_at,
            rule_count: 0,
            enabled_count: 0,
        })
    }

    async fn rename_rule_group(&self, id: &str, name: Option<&str>) -> Result<RuleGroupSummary> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        let name = crate::domain::normalize_group_name(name.map(str::to_string));
        let changed = conn
            .execute(
                "UPDATE mock_rule_group SET name = ?1 WHERE id = ?2",
                params![name, id],
            )
            .map_err(db_err)?;
        if changed == 0 {
            return Err(MockproxyrsError::NotFound(format!(
                "rule group not found: {}",
                id
            )));
        }
        drop(conn);
        self.get_rule_group_summary(id)
            .await?
            .ok_or_else(|| MockproxyrsError::NotFound(format!("rule group not found: {}", id)))
    }

    async fn delete_rule_group(
        &self,
        id: &str,
        delete_rules: bool,
    ) -> Result<(String, Vec<String>, u64)> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: Option<String> = tx
            .query_row(
                "SELECT service_id FROM mock_rule_group WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(service_id) = service_id else {
            return Err(MockproxyrsError::NotFound(format!(
                "rule group not found: {}",
                id
            )));
        };
        let rule_ids: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM mock_rule WHERE group_id = ?1")
                .map_err(db_err)?;
            let rows = stmt
                .query_map(params![id], |row| row.get(0))
                .map_err(db_err)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        if delete_rules {
            // 先删规则（响应变体随 CASCADE 删除），再删分组；顺序不可颠倒
            tx.execute("DELETE FROM mock_rule WHERE group_id = ?1", params![id])
                .map_err(db_err)?;
        } else {
            tx.execute(
                "UPDATE mock_rule SET group_id = NULL WHERE group_id = ?1",
                params![id],
            )
            .map_err(db_err)?;
        }
        tx.execute("DELETE FROM mock_rule_group WHERE id = ?1", params![id])
            .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok((service_id, rule_ids, revision))
    }

    async fn set_rule_group(&self, rule_id: &str, group_id: Option<&str>) -> Result<(String, u64)> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let rule_service: Option<String> = tx
            .query_row(
                "SELECT service_id FROM mock_rule WHERE id = ?1",
                params![rule_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(rule_service) = rule_service else {
            return Err(MockproxyrsError::NotFound(format!(
                "rule not found: {}",
                rule_id
            )));
        };
        if let Some(group_id) = group_id {
            let group_service: Option<String> = tx
                .query_row(
                    "SELECT service_id FROM mock_rule_group WHERE id = ?1",
                    params![group_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(db_err)?;
            let Some(group_service) = group_service else {
                return Err(MockproxyrsError::NotFound(format!(
                    "rule group not found: {}",
                    group_id
                )));
            };
            if group_service != rule_service {
                return Err(MockproxyrsError::Validation(format!(
                    "rule group {} does not belong to rule service",
                    group_id
                )));
            }
        }
        tx.execute(
            "UPDATE mock_rule SET group_id = ?1 WHERE id = ?2",
            params![group_id, rule_id],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &rule_service)?;
        tx.commit().map_err(db_err)?;
        Ok((rule_service, revision))
    }

    async fn set_rules_enabled_by_group(
        &self,
        group_id: &str,
        enabled: bool,
    ) -> Result<(String, Vec<String>, u64)> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: Option<String> = tx
            .query_row(
                "SELECT service_id FROM mock_rule_group WHERE id = ?1",
                params![group_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(service_id) = service_id else {
            return Err(MockproxyrsError::NotFound(format!(
                "rule group not found: {}",
                group_id
            )));
        };
        let rule_ids: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM mock_rule WHERE group_id = ?1")
                .map_err(db_err)?;
            let rows = stmt
                .query_map(params![group_id], |row| row.get(0))
                .map_err(db_err)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        tx.execute(
            "UPDATE mock_rule SET enabled = ?1 WHERE group_id = ?2",
            params![enabled as i32, group_id],
        )
        .map_err(db_err)?;
        let revision = if rule_ids.is_empty() {
            0
        } else {
            bump_revision(&tx, &service_id)?
        };
        tx.commit().map_err(db_err)?;
        Ok((service_id, rule_ids, revision))
    }

    async fn set_rules_enabled_by_service(
        &self,
        service_id: &str,
        enabled: bool,
    ) -> Result<(Vec<String>, u64)> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM mock_service WHERE id = ?1)",
                params![service_id],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        if !exists {
            return Err(MockproxyrsError::NotFound(format!(
                "service not found: {}",
                service_id
            )));
        }
        let rule_ids: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM mock_rule WHERE service_id = ?1")
                .map_err(db_err)?;
            let rows = stmt
                .query_map(params![service_id], |row| row.get(0))
                .map_err(db_err)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        tx.execute(
            "UPDATE mock_rule SET enabled = ?1 WHERE service_id = ?2",
            params![enabled as i32, service_id],
        )
        .map_err(db_err)?;
        let revision = if rule_ids.is_empty() {
            0
        } else {
            bump_revision(&tx, service_id)?
        };
        tx.commit().map_err(db_err)?;
        Ok((rule_ids, revision))
    }

    async fn conflict_snapshot(&self, service_id: &str) -> Result<(Vec<RuleMeta>, Vec<RuleGroup>)> {
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM mock_service WHERE id = ?1)",
                params![service_id],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        if !exists {
            return Err(MockproxyrsError::NotFound(format!(
                "service not found: {}",
                service_id
            )));
        }
        let rules: Vec<RuleMeta> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, name, url_pattern, is_regex, method, enabled, group_id, created_at_ms, priority,
                            scenario_id, conditions_json
                     FROM mock_rule WHERE service_id = ?1
                     ORDER BY scenario_id ASC, priority DESC, created_at_ms DESC, id DESC",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map(params![service_id], |row| {
                    let method: String = row.get(4)?;
                    let is_regex: i32 = row.get(3)?;
                    let enabled: i32 = row.get(5)?;
                    let conditions_json: String = row.get(10)?;
                    // 条件指纹：空条件归一为 ""，否则保留规范化 JSON 作为分组键
                    let conditions =
                        serde_json::from_str::<crate::domain::RuleConditions>(&conditions_json)
                            .ok()
                            .filter(|c| !c.is_empty())
                            .map(|_| conditions_json)
                            .unwrap_or_default();
                    Ok(RuleMeta {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        url_pattern: row.get(2)?,
                        is_regex: is_regex != 0,
                        method: Method::parse(&method).unwrap_or(Method::All),
                        enabled: enabled != 0,
                        group_id: row.get(6)?,
                        created_at: row.get(7)?,
                        priority: row.get::<_, i64>(8)? as i32,
                        scenario_id: row.get(9)?,
                        conditions,
                    })
                })
                .map_err(db_err)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        let groups: Vec<RuleGroup> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, service_id, name, created_at_ms FROM mock_rule_group
                     WHERE service_id = ?1 ORDER BY created_at_ms DESC, rowid DESC",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map(params![service_id], |row| {
                    Ok(RuleGroup {
                        id: row.get(0)?,
                        service_id: row.get(1)?,
                        name: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                })
                .map_err(db_err)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(db_err)?
        };
        tx.commit().map_err(db_err)?;
        Ok((rules, groups))
    }

    async fn add_variant(&self, variant: &MockResponseVariant) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: String = tx
            .query_row(
                "SELECT service_id FROM mock_rule WHERE id = ?",
                params![variant.rule_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| {
                MockproxyrsError::NotFound(format!("rule not found: {}", variant.rule_id))
            })?;
        let response_json = serde_json::to_string(&variant.response)
            .map_err(|e| json_err("variant response", e))?;
        let now = now_ms();
        tx.execute(
            r#"INSERT INTO mock_response_variant (id, rule_id, name, position, response_json, updated_at_ms)
                VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position), -1) + 1 FROM mock_response_variant WHERE rule_id = ?2), ?4, ?5)"#,
            params![variant.id, variant.rule_id, variant.name, response_json, now],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn get_variant(&self, id: &str) -> Result<Option<MockResponseVariant>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT id, rule_id, name, response_json FROM mock_response_variant WHERE id = ?",
            params![id],
            variant_from_row,
        )
        .optional()
        .map_err(db_err)
    }

    async fn update_variant(&self, variant: &MockResponseVariant) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: Option<String> = tx
            .query_row(
                "SELECT r.service_id FROM mock_rule r JOIN mock_response_variant v ON v.rule_id = r.id WHERE v.id = ?",
                params![variant.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(service_id) = service_id else {
            return Err(MockproxyrsError::NotFound(format!(
                "variant not found: {}",
                variant.id
            )));
        };
        let response_json = serde_json::to_string(&variant.response)
            .map_err(|e| json_err("variant response", e))?;
        let now = now_ms();
        tx.execute(
            "UPDATE mock_response_variant SET name = ?, response_json = ?, updated_at_ms = ? WHERE id = ?",
            params![variant.name, response_json, now, variant.id],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn rename_variant(&self, id: &str, name: &str) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: Option<String> = tx
            .query_row(
                "SELECT r.service_id FROM mock_rule r JOIN mock_response_variant v ON v.rule_id = r.id WHERE v.id = ?",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(service_id) = service_id else {
            return Err(MockproxyrsError::NotFound(format!(
                "variant not found: {}",
                id
            )));
        };
        tx.execute(
            "UPDATE mock_response_variant SET name = ?, updated_at_ms = ? WHERE id = ?",
            params![name, now_ms(), id],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn delete_variant(&self, id: &str) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let info: Option<(String, String)> = tx
            .query_row(
                "SELECT r.service_id, r.id FROM mock_rule r JOIN mock_response_variant v ON v.rule_id = r.id WHERE v.id = ?",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        let Some((service_id, rule_id)) = info else {
            return Err(MockproxyrsError::NotFound(format!(
                "variant not found: {}",
                id
            )));
        };
        tx.execute(
            "DELETE FROM mock_response_variant WHERE id = ?",
            params![id],
        )
        .map_err(db_err)?;
        tx.execute(
            "UPDATE mock_rule SET selected_variant_id = NULL, updated_at_ms = ? WHERE id = ? AND selected_variant_id = ?",
            params![now_ms(), rule_id, id],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn set_selected_variant(&self, rule_id: &str, variant_id: Option<&str>) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: Option<String> = tx
            .query_row(
                "SELECT service_id FROM mock_rule WHERE id = ?",
                params![rule_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(service_id) = service_id else {
            return Err(MockproxyrsError::NotFound(format!(
                "rule not found: {}",
                rule_id
            )));
        };
        if let Some(vid) = variant_id {
            let belongs: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM mock_response_variant WHERE id = ? AND rule_id = ?",
                    params![vid, rule_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if belongs.is_none() {
                return Err(MockproxyrsError::NotFound(format!(
                    "variant {} not found in rule {}",
                    vid, rule_id
                )));
            }
        }
        tx.execute(
            "UPDATE mock_rule SET selected_variant_id = ?, updated_at_ms = ? WHERE id = ?",
            params![variant_id, now_ms(), rule_id],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn list_scenarios(&self, service_id: &str) -> Result<Vec<Scenario>> {
        let conn = self.get_conn()?;
        let mut stmt = conn
            .prepare(
                r#"SELECT s.id, s.service_id, s.name, s.is_default, s.is_active, s.created_at_ms, s.updated_at_ms,
                           (SELECT COUNT(*) FROM mock_rule r WHERE r.scenario_id = s.id) AS rule_count
                    FROM mock_scenario s WHERE s.service_id = ?
                    ORDER BY s.is_default DESC, s.created_at_ms ASC, s.id ASC"#,
            )
            .map_err(db_err)?;
        let mut rows = stmt
            .query_map(params![service_id], |row| {
                let mut s = scenario_from_row(row)?;
                s.rule_count = Some(row.get::<_, i64>("rule_count")?.max(0) as usize);
                Ok(s)
            })
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let rev = service_revision(&conn, service_id)?;
        for s in &mut rows {
            s.revision = rev;
        }
        Ok(rows)
    }

    async fn get_scenario(&self, id: &str) -> Result<Option<Scenario>> {
        let conn = self.get_conn()?;
        let scenario = conn
            .query_row(
                "SELECT id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms FROM mock_scenario WHERE id = ?",
                params![id],
                scenario_from_row,
            )
            .optional()
            .map_err(db_err)?;
        match scenario {
            Some(mut s) => {
                s.revision = service_revision(&conn, &s.service_id)?;
                Ok(Some(s))
            }
            None => Ok(None),
        }
    }

    async fn get_active_scenario(&self, service_id: &str) -> Result<Option<Scenario>> {
        let conn = self.get_conn()?;
        let active = conn
            .query_row(
                "SELECT id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms FROM mock_scenario WHERE service_id = ? AND is_active = 1 LIMIT 1",
                params![service_id],
                scenario_from_row,
            )
            .optional()
            .map_err(db_err)?;
        let mut scenario = if active.is_some() {
            active
        } else {
            conn.query_row(
                "SELECT id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms FROM mock_scenario WHERE service_id = ? AND is_default = 1 LIMIT 1",
                params![service_id],
                scenario_from_row,
            )
            .optional()
            .map_err(db_err)?
        };
        if let Some(s) = &mut scenario {
            s.revision = service_revision(&conn, service_id)?;
        }
        Ok(scenario)
    }

    async fn save_scenario(&self, scenario: &Scenario) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let now = now_ms();
        let existing: Option<(i64, i64)> = tx
            .query_row(
                "SELECT is_default, created_at_ms FROM mock_scenario WHERE id = ?",
                params![scenario.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        if let Some((is_default, created)) = existing {
            tx.execute(
                "UPDATE mock_scenario SET name = ?, updated_at_ms = ? WHERE id = ?",
                params![scenario.name, now, scenario.id],
            )
            .map_err(db_err)?;
            let _ = (is_default, created);
        } else {
            tx.execute(
                r#"INSERT INTO mock_scenario (id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms)
                    VALUES (?1, ?2, ?3, 0, 0, ?4, ?5)"#,
                params![scenario.id, scenario.service_id, scenario.name, now, now],
            )
            .map_err(db_err)?;
        }
        let revision = bump_revision(&tx, &scenario.service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn set_active_scenario(&self, service_id: &str, scenario_id: &str) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let belongs: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM mock_scenario WHERE id = ? AND service_id = ?",
                params![scenario_id, service_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if belongs.is_none() {
            return Err(MockproxyrsError::NotFound(format!(
                "scenario {} not found in service {}",
                scenario_id, service_id
            )));
        }
        let now = now_ms();
        tx.execute(
            "UPDATE mock_scenario SET is_active = 0, updated_at_ms = ? WHERE service_id = ? AND is_active = 1",
            params![now, service_id],
        )
        .map_err(db_err)?;
        tx.execute(
            "UPDATE mock_scenario SET is_active = 1, updated_at_ms = ? WHERE id = ?",
            params![now, scenario_id],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn delete_scenario(&self, id: &str) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let info: Option<(String, i64)> = tx
            .query_row(
                "SELECT service_id, is_default FROM mock_scenario WHERE id = ?",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        let Some((service_id, is_default)) = info else {
            return Err(MockproxyrsError::NotFound(format!(
                "scenario not found: {}",
                id
            )));
        };
        if is_default != 0 {
            return Err(MockproxyrsError::Config(
                "default scenario cannot be deleted".into(),
            ));
        }
        tx.execute("DELETE FROM mock_scenario WHERE id = ?", params![id])
            .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn count_rules_in_scenario(&self, scenario_id: &str) -> Result<usize> {
        let conn = self.get_conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM mock_rule WHERE scenario_id = ?",
                params![scenario_id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(count.max(0) as usize)
    }

    async fn move_rules_to_scenario(
        &self,
        from_scenario_id: &str,
        to_scenario_id: &str,
    ) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let service_id: Option<String> = tx
            .query_row(
                "SELECT service_id FROM mock_scenario WHERE id = ?",
                params![from_scenario_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(service_id) = service_id else {
            return Err(MockproxyrsError::NotFound(format!(
                "scenario not found: {}",
                from_scenario_id
            )));
        };
        tx.execute(
            "UPDATE mock_rule SET scenario_id = ?, updated_at_ms = ? WHERE scenario_id = ?",
            params![to_scenario_id, now_ms(), from_scenario_id],
        )
        .map_err(db_err)?;
        let revision = bump_revision(&tx, &service_id)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT value_json FROM app_setting WHERE key = ?",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)
    }

    async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        conn.execute(
            r#"INSERT INTO app_setting (key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)
                ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms"#,
            params![key, value, now_ms()],
        )
        .map_err(db_err)?;
        Ok(())
    }

    async fn list_settings(&self) -> Result<BTreeMap<String, String>> {
        let conn = self.get_conn()?;
        let mut stmt = conn
            .prepare("SELECT key, value_json FROM app_setting")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(db_err)?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (k, v) = row.map_err(db_err)?;
            out.insert(k, v);
        }
        Ok(out)
    }

    async fn insert_events(&self, events: &[RequestEvent]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        {
            let mut stmt = tx
                .prepare(
                    r#"INSERT OR REPLACE INTO request_event (
                        id, schema_version, request_id, direction, service_id, service_name, profile_id,
                        scenario_id, scenario_name, matched_rule_id, matched_rule_name, matched_variant_id,
                        match_reason, unmatched_reason, mode, is_mock, forwarded, method, url, path, query,
                        request_headers_json, request_body, request_body_encoding, request_body_charset,
                        request_body_truncated, request_body_omitted, response_status, response_headers_json,
                        response_body, response_body_encoding, response_body_charset, response_body_truncated,
                        response_body_omitted, response_source, upstream_address, upstream_status,
                        upstream_duration_ms, upstream_error, total_duration_ms, fault_type, error_code,
                        error_message, is_recording, redacted, created_at_ms, completed_at_ms)
                        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41,?42,?43,?44,?45,?46,?47)"#,
                )
                .map_err(db_err)?;
            for e in events {
                let values = event_to_values(e);
                stmt.execute(params_from_iter(values.iter()))
                    .map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    async fn query_events(&self, query: &EventQuery) -> Result<EventPage> {
        let conn = self.get_conn()?;
        let limit = query.limit.unwrap_or(50).clamp(1, 200) as i64;
        let (mut clauses, mut args) = event_filter_sql(&query.filter);
        if let Some(cursor) = &query.cursor
            && let Some((ts, id)) = decode_cursor(cursor)
        {
            clauses.push("(created_at_ms < ? OR (created_at_ms = ? AND id < ?))".to_string());
            args.push(Value::Integer(ts));
            args.push(Value::Integer(ts));
            args.push(Value::Text(id));
        }
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        let sql = format!(
            "SELECT * FROM request_event {} ORDER BY created_at_ms DESC, id DESC LIMIT ?",
            where_sql
        );
        args.push(Value::Integer(limit + 1));
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let mut items = stmt
            .query_map(params_from_iter(args.iter()), event_from_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        let has_more = items.len() as i64 > limit;
        if has_more {
            items.truncate(limit as usize);
        }
        let next_cursor = if has_more {
            items.last().map(encode_cursor)
        } else {
            None
        };
        let (count_clauses, count_args) = event_filter_sql(&query.filter);
        let count_sql = if count_clauses.is_empty() {
            "SELECT COUNT(*) FROM request_event".to_string()
        } else {
            format!(
                "SELECT COUNT(*) FROM request_event WHERE {}",
                count_clauses.join(" AND ")
            )
        };
        drop(stmt);
        let total: i64 = conn
            .query_row(&count_sql, params_from_iter(count_args.iter()), |r| {
                r.get(0)
            })
            .map_err(db_err)?;
        Ok(EventPage {
            items,
            next_cursor,
            has_more,
            total: total.max(0) as u64,
        })
    }

    async fn count_events(&self, filter: &EventFilter) -> Result<u64> {
        let conn = self.get_conn()?;
        let (clauses, args) = event_filter_sql(filter);
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        let sql = format!("SELECT COUNT(*) FROM request_event {}", where_sql);
        let count: i64 = conn
            .query_row(&sql, params_from_iter(args.iter()), |r| r.get(0))
            .map_err(db_err)?;
        Ok(count.max(0) as u64)
    }

    async fn clear_events(&self, filter: &EventFilter) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        let (clauses, args) = event_filter_sql(filter);
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        let sql = format!("DELETE FROM request_event {}", where_sql);
        let deleted = conn
            .execute(&sql, params_from_iter(args.iter()))
            .map_err(db_err)?;
        Ok(deleted as u64)
    }

    async fn purge_events(&self, cutoff_ms: i64, max_count: u64) -> Result<u64> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let mut deleted = tx
            .execute(
                "DELETE FROM request_event WHERE created_at_ms < ?",
                params![cutoff_ms],
            )
            .map_err(db_err)? as u64;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM request_event", [], |r| r.get(0))
            .map_err(db_err)?;
        if count > max_count as i64 {
            let excess = count - max_count as i64;
            let n = tx
                .execute(
                    "DELETE FROM request_event WHERE id IN (SELECT id FROM request_event ORDER BY created_at_ms ASC, id ASC LIMIT ?)",
                    params![excess],
                )
                .map_err(db_err)? as u64;
            deleted += n;
        }
        tx.commit().map_err(db_err)?;
        Ok(deleted)
    }

    async fn get_event(&self, id: &str) -> Result<Option<RequestEvent>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT * FROM request_event WHERE id = ?",
            params![id],
            event_from_row,
        )
        .optional()
        .map_err(db_err)
    }

    async fn list_nacos_connections(&self) -> Result<Vec<NacosConnection>> {
        let conn = self.get_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM nacos_connection ORDER BY created_at_ms ASC, id ASC")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], nacos_from_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }

    async fn get_nacos_connection(&self, id: &str) -> Result<Option<NacosConnection>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT * FROM nacos_connection WHERE id = ?",
            params![id],
            nacos_from_row,
        )
        .optional()
        .map_err(db_err)
    }

    async fn save_nacos_connection(&self, conn: &NacosConnection) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let db = self.get_conn()?;
        db.execute(
            r#"INSERT INTO nacos_connection (id, key, name, server_addr, namespace, group_name, environment,
                auth_mode, username, password_secret_ref, password_env, access_token_secret_ref, access_token_env,
                tls_verify, timeout_ms, created_at_ms, updated_at_ms)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)
                ON CONFLICT(id) DO UPDATE SET
                    key=excluded.key, name=excluded.name, server_addr=excluded.server_addr, namespace=excluded.namespace,
                    group_name=excluded.group_name, environment=excluded.environment, auth_mode=excluded.auth_mode,
                    username=excluded.username, password_secret_ref=excluded.password_secret_ref, password_env=excluded.password_env,
                    access_token_secret_ref=excluded.access_token_secret_ref, access_token_env=excluded.access_token_env,
                    tls_verify=excluded.tls_verify, timeout_ms=excluded.timeout_ms, updated_at_ms=excluded.updated_at_ms"#,
            params![
                conn.id,
                conn.key,
                conn.name,
                conn.server_addr,
                conn.namespace,
                conn.group_name,
                conn.environment.as_str(),
                conn.auth_mode.as_str(),
                conn.username,
                conn.password_secret_ref,
                conn.password_env,
                conn.access_token_secret_ref,
                conn.access_token_env,
                conn.tls_verify as i64,
                conn.timeout_ms as i64,
                conn.created_at_ms,
                conn.updated_at_ms,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    async fn delete_nacos_connection(&self, id: &str) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        conn.execute("DELETE FROM nacos_connection WHERE id = ?", params![id])
            .map_err(db_err)?;
        Ok(())
    }

    async fn list_profiles(&self) -> Result<Vec<BankProfile>> {
        let conn = self.get_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM bank_profile ORDER BY created_at_ms ASC, id ASC")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], profile_from_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }

    async fn get_profile(&self, id: &str) -> Result<Option<BankProfile>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT * FROM bank_profile WHERE id = ?",
            params![id],
            profile_from_row,
        )
        .optional()
        .map_err(db_err)
    }

    async fn save_profile(&self, profile: &BankProfile) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        let callbacks =
            serde_json::to_string(&profile.callbacks).map_err(|e| json_err("callbacks", e))?;
        conn.execute(
            r#"INSERT INTO bank_profile (id, key, name, description, default_charset, callbacks_json, created_at_ms, updated_at_ms)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                ON CONFLICT(id) DO UPDATE SET key=excluded.key, name=excluded.name, description=excluded.description,
                    default_charset=excluded.default_charset, callbacks_json=excluded.callbacks_json, updated_at_ms=excluded.updated_at_ms"#,
            params![
                profile.id,
                profile.key,
                profile.name,
                profile.description,
                profile.default_charset.as_str(),
                callbacks,
                profile.created_at_ms,
                profile.updated_at_ms,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    async fn delete_profile(&self, id: &str) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        conn.execute("DELETE FROM bank_profile WHERE id = ?", params![id])
            .map_err(db_err)?;
        Ok(())
    }

    async fn list_key_refs(&self, profile_id: &str) -> Result<Vec<KeyRefMeta>> {
        let conn = self.get_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT * FROM key_ref WHERE profile_id = ? ORDER BY created_at_ms ASC, name ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![profile_id], key_ref_from_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }

    async fn get_key_ref(&self, id: &str) -> Result<Option<KeyRefMeta>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT * FROM key_ref WHERE id = ?",
            params![id],
            key_ref_from_row,
        )
        .optional()
        .map_err(db_err)
    }

    async fn get_key_ref_by_name(
        &self,
        profile_id: &str,
        name: &str,
    ) -> Result<Option<KeyRefMeta>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT * FROM key_ref WHERE profile_id = ? AND name = ?",
            params![profile_id, name],
            key_ref_from_row,
        )
        .optional()
        .map_err(db_err)
    }

    async fn save_key_ref(&self, key: &KeyRefMeta, create_only: bool) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM key_ref WHERE id = ?",
                params![key.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if existing.is_some() && create_only {
            return Err(MockproxyrsError::AlreadyExists(format!(
                "key ref already exists: {}",
                key.name
            )));
        }
        tx.execute(
            r#"INSERT INTO key_ref (id, profile_id, name, key_type, algorithm_hint, secret_ref, fingerprint, created_at_ms)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                ON CONFLICT(id) DO UPDATE SET name=excluded.name, key_type=excluded.key_type,
                    algorithm_hint=excluded.algorithm_hint, secret_ref=excluded.secret_ref, fingerprint=excluded.fingerprint"#,
            params![
                key.id,
                key.profile_id,
                key.name,
                key.key_type.as_str(),
                key.algorithm_hint,
                key.secret_ref,
                key.fingerprint,
                key.created_at_ms,
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    async fn delete_key_ref(&self, id: &str) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        conn.execute("DELETE FROM key_ref WHERE id = ?", params![id])
            .map_err(db_err)?;
        Ok(())
    }

    async fn services_using_profile(&self, profile_id: &str) -> Result<Vec<String>> {
        let conn = self.get_conn()?;
        let mut stmt = conn
            .prepare("SELECT id FROM mock_service WHERE profile_id = ? ORDER BY id")
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![profile_id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<String>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }

    async fn put_secret(&self, secret_ref: &str, value: &[u8]) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        conn.execute(
            r#"INSERT INTO secret_blob (secret_ref, value, updated_at_ms) VALUES (?1, ?2, ?3)
                ON CONFLICT(secret_ref) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms"#,
            params![secret_ref, value, now_ms()],
        )
        .map_err(db_err)?;
        Ok(())
    }

    async fn get_secret(&self, secret_ref: &str) -> Result<Option<Vec<u8>>> {
        let conn = self.get_conn()?;
        conn.query_row(
            "SELECT value FROM secret_blob WHERE secret_ref = ?",
            params![secret_ref],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)
    }

    async fn delete_secret(&self, secret_ref: &str) -> Result<()> {
        let _lock = self.write_lock.write().await;
        let conn = self.get_conn()?;
        conn.execute(
            "DELETE FROM secret_blob WHERE secret_ref = ?",
            params![secret_ref],
        )
        .map_err(db_err)?;
        Ok(())
    }

    async fn apply_import_batch(&self, batch: &ImportBatch) -> Result<Vec<String>> {
        let _lock = self.write_lock.write().await;
        let mut conn = self.get_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let now = now_ms();

        // profiles
        for profile in &batch.profiles {
            let callbacks =
                serde_json::to_string(&profile.callbacks).map_err(|e| json_err("callbacks", e))?;
            tx.execute(
                r#"INSERT INTO bank_profile (id, key, name, description, default_charset, callbacks_json, created_at_ms, updated_at_ms)
                    VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                    ON CONFLICT(id) DO UPDATE SET key=excluded.key, name=excluded.name, description=excluded.description,
                        default_charset=excluded.default_charset, callbacks_json=excluded.callbacks_json, updated_at_ms=excluded.updated_at_ms"#,
                params![profile.id, profile.key, profile.name, profile.description, profile.default_charset.as_str(), callbacks, profile.created_at_ms.max(1), now],
            )
            .map_err(db_err)?;
        }
        for key_ref in &batch.key_refs {
            tx.execute(
                r#"INSERT INTO key_ref (id, profile_id, name, key_type, algorithm_hint, secret_ref, fingerprint, created_at_ms)
                    VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                    ON CONFLICT(id) DO UPDATE SET algorithm_hint=excluded.algorithm_hint, fingerprint=excluded.fingerprint"#,
                params![key_ref.id, key_ref.profile_id, key_ref.name, key_ref.key_type.as_str(), key_ref.algorithm_hint, key_ref.secret_ref, key_ref.fingerprint, key_ref.created_at_ms.max(1)],
            )
            .map_err(db_err)?;
        }
        // nacos connections
        for c in &batch.nacos_connections {
            tx.execute(
                r#"INSERT INTO nacos_connection (id, key, name, server_addr, namespace, group_name, environment,
                    auth_mode, username, password_secret_ref, password_env, access_token_secret_ref, access_token_env,
                    tls_verify, timeout_ms, created_at_ms, updated_at_ms)
                    VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)
                    ON CONFLICT(id) DO UPDATE SET key=excluded.key, name=excluded.name, server_addr=excluded.server_addr,
                        namespace=excluded.namespace, group_name=excluded.group_name, environment=excluded.environment,
                        auth_mode=excluded.auth_mode, username=excluded.username, password_secret_ref=excluded.password_secret_ref,
                        password_env=excluded.password_env, access_token_secret_ref=excluded.access_token_secret_ref,
                        access_token_env=excluded.access_token_env, tls_verify=excluded.tls_verify,
                        timeout_ms=excluded.timeout_ms, updated_at_ms=excluded.updated_at_ms"#,
                params![c.id, c.key, c.name, c.server_addr, c.namespace, c.group_name, c.environment.as_str(), c.auth_mode.as_str(), c.username, c.password_secret_ref, c.password_env, c.access_token_secret_ref, c.access_token_env, c.tls_verify as i64, c.timeout_ms as i64, c.created_at_ms.max(1), now],
            )
            .map_err(db_err)?;
        }
        // delete pruned variants/rules first
        for id in &batch.delete_variant_ids {
            tx.execute(
                "DELETE FROM mock_response_variant WHERE id = ?",
                params![id],
            )
            .map_err(db_err)?;
            tx.execute(
                "UPDATE mock_rule SET selected_variant_id = NULL WHERE selected_variant_id = ?",
                params![id],
            )
            .map_err(db_err)?;
        }
        for id in &batch.delete_rule_ids {
            let service_id: Option<String> = tx
                .query_row(
                    "SELECT service_id FROM mock_rule WHERE id = ?",
                    params![id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if service_id.is_some() {
                tx.execute(
                    "DELETE FROM mock_response_variant WHERE rule_id = ?",
                    params![id],
                )
                .map_err(db_err)?;
                tx.execute("DELETE FROM mock_rule WHERE id = ?", params![id])
                    .map_err(db_err)?;
            }
        }
        let mut affected = Vec::new();
        for svc_data in &batch.services {
            let service = &svc_data.service;
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM mock_service WHERE id = ?",
                    params![service.id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            let new_rev = existing.unwrap_or(0).max(0) + 1;
            let target_url = service.legacy_target_url();
            let upstream_json =
                serde_json::to_string(&service.upstream).map_err(|e| json_err("upstream", e))?;
            let nacos_json = service
                .nacos_register
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| json_err("nacos_register", e))?;
            let redaction_json = service
                .redaction
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| json_err("redaction", e))?;
            tx.execute(
                r#"INSERT INTO mock_service (id, name, listen_addr, target_url, service_key, profile_id, upstream_json,
                    tls_verify, connect_timeout_ms, read_timeout_ms, nacos_register_json, redaction_json, revision, created_at_ms, updated_at_ms)
                    VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
                    ON CONFLICT(id) DO UPDATE SET name=excluded.name, listen_addr=excluded.listen_addr, target_url=excluded.target_url,
                        service_key=excluded.service_key, profile_id=excluded.profile_id, upstream_json=excluded.upstream_json,
                        tls_verify=excluded.tls_verify, connect_timeout_ms=excluded.connect_timeout_ms, read_timeout_ms=excluded.read_timeout_ms,
                        nacos_register_json=excluded.nacos_register_json, redaction_json=excluded.redaction_json,
                        revision=excluded.revision, updated_at_ms=excluded.updated_at_ms"#,
                params![service.id, service.name, service.listen_addr, target_url, service.key, service.profile_id, upstream_json, service.tls_verify as i64, service.connect_timeout_ms as i64, service.read_timeout_ms as i64, nacos_json, redaction_json, { new_rev }, if service.created_at_ms > 0 { service.created_at_ms } else { now }, now],
            )
            .map_err(db_err)?;
            // ensure default scenario
            let default_id = Scenario::default_id(&service.id);
            tx.execute(
                r#"INSERT OR IGNORE INTO mock_scenario (id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms)
                    VALUES (?1, ?2, 'default', 1, 1, ?3, ?4)"#,
                params![default_id, service.id, now, now],
            )
            .map_err(db_err)?;
            // 先处理场景激活冲突：若有场景声明 active，清空全部 active
            let has_active = svc_data.scenarios.iter().any(|s| s.scenario.is_active);
            if has_active {
                tx.execute(
                    "UPDATE mock_scenario SET is_active = 0 WHERE service_id = ?",
                    params![service.id],
                )
                .map_err(db_err)?;
            }
            for scen_data in &svc_data.scenarios {
                let scen = &scen_data.scenario;
                let is_default = scen.is_default;
                let is_active = scen.is_active || is_default && !has_active;
                tx.execute(
                    r#"INSERT INTO mock_scenario (id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms)
                        VALUES (?1,?2,?3,?4,?5,?6,?7)
                        ON CONFLICT(id) DO UPDATE SET name=excluded.name, is_default=excluded.is_default, is_active=excluded.is_active, updated_at_ms=excluded.updated_at_ms"#,
                    params![scen.id, service.id, scen.name, is_default as i64, is_active as i64, if scen.created_at_ms > 0 { scen.created_at_ms } else { now }, now],
                )
                .map_err(db_err)?;
                for rule_data in &scen_data.rules {
                    let rule = &rule_data.rule;
                    let conditions_json = serde_json::to_string(&rule.conditions)
                        .map_err(|e| json_err("conditions", e))?;
                    let fault_json = rule
                        .fault
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()
                        .map_err(|e| json_err("fault", e))?;
                    let response_json = serde_json::to_string(&rule.response)
                        .map_err(|e| json_err("response", e))?;
                    let name = rule
                        .name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let existing_created: Option<i64> = tx
                        .query_row(
                            "SELECT created_at_ms FROM mock_rule WHERE id = ?",
                            params![rule.id],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(db_err)?;
                    // 与 save_rule 一致：新导入规则在同一事务内逐条分配单调 created_at；更新保持原值
                    let created_at = match existing_created {
                        Some(v) => v,
                        None => allocate_created_at(&tx, "mock_rule")?,
                    };
                    tx.execute(
                        r#"INSERT INTO mock_rule (id, service_id, scenario_id, name, url_pattern, is_regex, method, enabled,
                            priority, mode, delay_ms, conditions_json, fault_json, response_json, source, requires_mode_choice,
                            selected_variant_id, created_at_ms, updated_at_ms)
                            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,NULL,?17,?18)
                            ON CONFLICT(id) DO UPDATE SET
                                service_id=excluded.service_id, scenario_id=excluded.scenario_id, name=excluded.name,
                                url_pattern=excluded.url_pattern, is_regex=excluded.is_regex, method=excluded.method,
                                enabled=excluded.enabled, priority=excluded.priority, mode=excluded.mode, delay_ms=excluded.delay_ms,
                                conditions_json=excluded.conditions_json, fault_json=excluded.fault_json, response_json=excluded.response_json,
                                source=excluded.source, requires_mode_choice=excluded.requires_mode_choice, updated_at_ms=excluded.updated_at_ms"#,
                        params![rule.id, service.id, scen.id, name, rule.url_pattern, rule.is_regex as i64, rule.method.as_str(), rule.enabled as i64, rule.priority as i64, mode_to_str(rule.mode), rule.delay_ms.map(|v| v as i64), conditions_json, fault_json, response_json, source_to_str(rule.source), rule.requires_mode_choice as i64, created_at, now],
                    )
                    .map_err(db_err)?;
                    for variant in &rule_data.variants {
                        let resp_json = serde_json::to_string(&variant.response)
                            .map_err(|e| json_err("variant response", e))?;
                        tx.execute(
                            r#"INSERT INTO mock_response_variant (id, rule_id, name, position, response_json, updated_at_ms)
                                VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position), -1) + 1 FROM mock_response_variant WHERE rule_id = ?2), ?4, ?5)
                                ON CONFLICT(id) DO UPDATE SET name=excluded.name, response_json=excluded.response_json, updated_at_ms=excluded.updated_at_ms"#,
                            params![variant.id, rule.id, variant.name, resp_json, now],
                        )
                        .map_err(db_err)?;
                    }
                    let selected = match rule_data.selected_variant_id.as_deref() {
                        Some(sid) => {
                            let exists: Option<i64> = tx
                                .query_row(
                                    "SELECT 1 FROM mock_response_variant WHERE id = ? AND rule_id = ?",
                                    params![sid, rule.id],
                                    |r| r.get(0),
                                )
                                .optional()
                                .map_err(db_err)?;
                            exists.map(|_| sid)
                        }
                        None => None,
                    };
                    tx.execute(
                        "UPDATE mock_rule SET selected_variant_id = ? WHERE id = ?",
                        params![selected, rule.id],
                    )
                    .map_err(db_err)?;
                }
            }
            affected.push(service.id.clone());
        }
        tx.commit().map_err(db_err)?;
        Ok(affected)
    }
}

fn nacos_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<NacosConnection> {
    let env: String = row.get("environment")?;
    let auth: String = row.get("auth_mode")?;
    Ok(NacosConnection {
        id: row.get("id")?,
        key: row.get("key")?,
        name: row.get("name")?,
        server_addr: row.get("server_addr")?,
        namespace: row.get("namespace")?,
        group_name: row.get("group_name")?,
        environment: match env.as_str() {
            "dev" => NacosEnvironment::Dev,
            "test" => NacosEnvironment::Test,
            "prod" => NacosEnvironment::Prod,
            _ => NacosEnvironment::Unknown,
        },
        auth_mode: match auth.as_str() {
            "username_password" => NacosAuthMode::UsernamePassword,
            "access_token" => NacosAuthMode::AccessToken,
            _ => NacosAuthMode::None,
        },
        username: row.get("username")?,
        password_secret_ref: row.get("password_secret_ref")?,
        password_env: row.get("password_env")?,
        access_token_secret_ref: row.get("access_token_secret_ref")?,
        access_token_env: row.get("access_token_env")?,
        tls_verify: row.get::<_, i64>("tls_verify")? != 0,
        timeout_ms: row.get::<_, i64>("timeout_ms")?.max(0) as u64,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn profile_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BankProfile> {
    let charset: String = row.get("default_charset")?;
    let callbacks_json: String = row.get("callbacks_json")?;
    Ok(BankProfile {
        id: row.get("id")?,
        key: row.get("key")?,
        name: row.get("name")?,
        description: row.get("description")?,
        default_charset: Charset::parse(&charset).unwrap_or(Charset::Utf8),
        callbacks: serde_json::from_str::<Vec<CallbackTemplate>>(&callbacks_json)
            .unwrap_or_default(),
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn key_ref_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<KeyRefMeta> {
    let key_type: String = row.get("key_type")?;
    Ok(KeyRefMeta {
        id: row.get("id")?,
        profile_id: row.get("profile_id")?,
        name: row.get("name")?,
        key_type: KeyType::parse(&key_type).unwrap_or(KeyType::RawSecret),
        algorithm_hint: row.get("algorithm_hint")?,
        secret_ref: row.get("secret_ref")?,
        fingerprint: row.get("fingerprint")?,
        created_at_ms: row.get("created_at_ms")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MockResponseSpec, default_service_key};

    #[tokio::test]
    async fn test_service_roundtrip_and_default_scenario() {
        let repo = SqliteRepository::in_memory().unwrap();
        let svc = MockService::new(
            "s1".into(),
            "Demo".into(),
            "127.0.0.1:0".into(),
            "http://example.com".into(),
        );
        let saved = repo.save_service(&svc).await.unwrap();
        assert_eq!(saved.revision, 0);
        let loaded = repo.get_service("s1").await.unwrap().unwrap();
        assert_eq!(loaded.key, default_service_key("s1", "Demo"));
        assert!(matches!(loaded.upstream, UpstreamConfig::Fixed { .. }));
        let scenarios = repo.list_scenarios("s1").await.unwrap();
        assert_eq!(scenarios.len(), 1);
        assert!(scenarios[0].is_default && scenarios[0].is_active);
        let updated = repo.save_service(&loaded).await.unwrap();
        assert_eq!(updated.revision, 1);
    }

    #[tokio::test]
    async fn test_rule_and_variant_crud_bumps_revision() {
        let repo = SqliteRepository::in_memory().unwrap();
        let svc = MockService::new(
            "s1".into(),
            "Demo".into(),
            "127.0.0.1:0".into(),
            String::new(),
        );
        repo.save_service(&svc).await.unwrap();
        let mut rule = MockRule::new(
            "r1".into(),
            "s1".into(),
            Scenario::default_id("s1"),
            "/api".into(),
            false,
            Method::Get,
            true,
            RuleMode::Mock,
            MockResponseSpec::legacy_static("{\"ok\":true}"),
        );
        rule.name = Some("demo".into());
        let rev = repo.save_rule(&rule).await.unwrap();
        assert_eq!(rev, 1);
        let got = repo.get_rule("r1").await.unwrap().unwrap();
        assert_eq!(got.method, Method::Get);
        assert_eq!(got.response.body, "{\"ok\":true}");

        let variant = MockResponseVariant {
            id: "v1".into(),
            rule_id: "r1".into(),
            name: "alt".into(),
            response: MockResponseSpec::legacy_static("alt"),
        };
        let rev = repo.add_variant(&variant).await.unwrap();
        assert_eq!(rev, 2);
        let rev = repo.set_selected_variant("r1", Some("v1")).await.unwrap();
        assert_eq!(rev, 3);
        let got = repo.get_rule("r1").await.unwrap().unwrap();
        assert_eq!(got.selected_variant_id.as_deref(), Some("v1"));
        assert_eq!(got.effective_response().body, "alt");
        let rev = repo.delete_variant("v1").await.unwrap();
        assert_eq!(rev, 4);
        let got = repo.get_rule("r1").await.unwrap().unwrap();
        assert!(got.selected_variant_id.is_none());
    }

    #[tokio::test]
    async fn test_event_insert_query_and_filter_none_mode() {
        let repo = SqliteRepository::in_memory().unwrap();
        let mut e1 = RequestEvent::new("s1".into(), "Demo".into(), "GET".into(), "/a".into());
        e1.id = "e1".into();
        e1.created_at_ms = 1000;
        e1.response_status = Some(200);
        e1.request_headers = vec![HeaderEntry::new("X-A", "1"), HeaderEntry::new("X-A", "2")];
        let mut e2 = RequestEvent::new("s1".into(), "Demo".into(), "POST".into(), "/b".into());
        e2.id = "e2".into();
        e2.created_at_ms = 2000;
        e2.mode = Some(RuleMode::Mock);
        e2.response_headers = vec![
            HeaderEntry::new("Set-Cookie", "a=1"),
            HeaderEntry::new("Set-Cookie", "b=2"),
        ];
        repo.insert_events(&[e1.clone(), e2.clone()]).await.unwrap();
        let page = repo.query_events(&EventQuery::default()).await.unwrap();
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].id, "e2");
        assert_eq!(page.items[0].response_headers.len(), 2);
        assert_eq!(page.items[1].request_headers.len(), 2);
        let none = repo
            .count_events(&EventFilter {
                mode: Some("none".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(none, 1);
    }
}

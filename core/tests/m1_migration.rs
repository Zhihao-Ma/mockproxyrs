//! AC-01 / CMP-05：旧版本数据库升级迁移验证
//!
//! 用 v0.4 之前的 SQL（001–008）构造旧库（含 forward_and_record、旧响应集），再用
//! 新版 SqliteRepository 打开，验证迁移 009–011 的字段映射与数据保留。

use std::path::PathBuf;
use std::sync::Arc;

use mockproxyrs_core::control::service::ControlService;
use mockproxyrs_core::domain::{Charset, ResponseKind, RuleMode, UpstreamConfig};
use mockproxyrs_core::repository::SqliteRepository;

fn sql_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/repository/migrations/sql")
}

fn build_old_db(db_path: &PathBuf) {
    let conn = rusqlite::Connection::open(db_path).unwrap();
    for f in [
        "001_init.sql",
        "002_add_script_and_delay.sql",
        "003_add_use_script.sql",
        "004_add_created_at.sql",
        "005_add_response_variants.sql",
        "006_extract_response_variants.sql",
        "007_unify_response_kind.sql",
        "008_add_rule_name.sql",
    ] {
        let sql = std::fs::read_to_string(sql_dir().join(f)).unwrap();
        conn.execute_batch(&sql)
            .unwrap_or_else(|e| panic!("apply {}: {}", f, e));
    }
    // rusqlite_migration 用 PRAGMA user_version 记录已应用数量（此处 001–008 = 8）
    conn.pragma_update(None, "user_version", 8_i64).unwrap();
    conn.execute(
        "INSERT INTO mock_service (id, name, listen_addr, target_url) VALUES ('svc-old', '旧服务', '127.0.0.1:18081', 'https://real.example.com')",
        [],
    )
    .unwrap();
    // r1：旧语义 forward_and_record=1（返回旧 Mock 同时转发记录）
    conn.execute(
        "INSERT INTO mock_rule (id, service_id, name, url_pattern, is_regex, method, enabled, forward_and_record, mock_response, delay_ms, use_script, created_at, selected_variant_id) \
         VALUES ('r1', 'svc-old', 'legacy-fr', '/legacy/fr', 0, 'POST', 1, 1, '{\"old\":1}', 50, 0, 10, NULL)",
        [],
    )
    .unwrap();
    // r2：脚本默认响应 + 一个脚本变体，且选中了变体
    conn.execute(
        "INSERT INTO mock_rule (id, service_id, name, url_pattern, is_regex, method, enabled, forward_and_record, mock_response, delay_ms, use_script, created_at, selected_variant_id) \
         VALUES ('r2', 'svc-old', 'legacy-script', '/legacy/s', 0, 'GET', 1, 0, 'return { status: 200, body: \"x\" };', NULL, 1, 20, 'v2')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mock_response_variant (id, rule_id, name, content, position, kind) VALUES ('v2', 'r2', '脚本变体', 'return { status: 201, body: \"variant\" };', 0, 'script')",
        [],
    )
    .unwrap();
}

#[tokio::test]
async fn legacy_v04_database_migrates_and_keeps_behavior() {
    let dir = std::env::temp_dir().join(format!("mockproxyrs-migrate-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("data.db");
    build_old_db(&db_path);

    let repo = Arc::new(SqliteRepository::new(&db_path).unwrap());
    let control = ControlService::new(repo, dir.clone()).await.unwrap();

    let services = control.list_services().await.unwrap();
    assert_eq!(services.len(), 1);
    let svc = &services[0];
    assert_eq!(svc.id, "svc-old");
    assert_eq!(svc.name, "旧服务");
    assert_eq!(svc.listen_addr, "127.0.0.1:18081");
    assert!(!svc.key.is_empty(), "legacy service must get a stable key");
    match &svc.upstream {
        UpstreamConfig::Fixed { url } => assert_eq!(url, "https://real.example.com"),
        other => panic!(
            "legacy target_url must become fixed upstream, got {:?}",
            other
        ),
    }

    let scenarios = control.list_scenarios("svc-old").await.unwrap();
    assert_eq!(scenarios.len(), 1);
    assert!(scenarios[0].is_default && scenarios[0].is_active);
    assert_eq!(scenarios[0].id, "scn:svc-old:default");

    let rules = control.list_rules("svc-old").await.unwrap();
    assert_eq!(rules.len(), 2);
    let r1 = rules.iter().find(|r| r.id == "r1").unwrap();
    // forward_and_record=1 → 不再静默保留旧语义：模式默认 mock、禁用、必须选择模式
    assert!(r1.requires_mode_choice);
    assert!(
        !r1.enabled,
        "legacy forward_and_record rule must be disabled until mode chosen"
    );
    assert_eq!(r1.mode, RuleMode::Mock);
    assert_eq!(r1.name.as_deref(), Some("legacy-fr"));
    assert_eq!(r1.delay_ms, Some(50));
    assert_eq!(r1.scenario_id, "scn:svc-old:default");
    assert_eq!(r1.response.kind, ResponseKind::Static);
    assert_eq!(r1.response.status, 200);
    assert_eq!(r1.response.body, "{\"old\":1}");
    assert_eq!(r1.response.charset, Some(Charset::Utf8));
    assert_eq!(
        r1.response.body_encoding,
        mockproxyrs_core::domain::BodyEncoding::Text
    );
    assert!(r1.response.headers.is_empty());

    let r2 = rules.iter().find(|r| r.id == "r2").unwrap();
    assert!(!r2.requires_mode_choice);
    assert!(r2.enabled);
    assert_eq!(r2.mode, RuleMode::Mock);
    assert_eq!(r2.response.kind, ResponseKind::Script);
    assert!(r2.response.body.contains("return { status: 200"));
    assert_eq!(r2.selected_variant_id.as_deref(), Some("v2"));
    assert_eq!(r2.response_variants.len(), 1);
    let v2 = &r2.response_variants[0];
    assert_eq!(v2.id, "v2");
    assert_eq!(v2.response.kind, ResponseKind::Script);
    assert!(v2.response.body.contains("status: 201"));

    // 012 规则分组迁移：存量规则未分组，可建组并归入
    assert!(r1.group_id.is_none() && r2.group_id.is_none());
    let group = control
        .create_rule_group("svc-old", Some("旧库分组".into()))
        .await
        .unwrap();
    let grouped = control
        .set_rule_group(&r1.id, Some(group.id.clone()))
        .await
        .unwrap();
    assert_eq!(grouped.group_id.as_deref(), Some(group.id.as_str()));
    let summary = control.get_rule_group_summary(&group.id).await.unwrap();
    assert_eq!(summary.rule_count, 1);
    // 选择模式后才能启用（CMP-05）
    let err = control
        .set_rule_enabled(&r1.id, true, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "RULE_REQUIRES_MODE_CHOICE");
    let after = control.set_rule_mode(&r1.id, "record", None).await.unwrap();
    assert!(!after.requires_mode_choice);
    assert_eq!(after.mode, RuleMode::Record);
    let enabled = control.set_rule_enabled(&r1.id, true, None).await.unwrap();
    assert!(enabled.enabled);

    // 清空规则保留分组（单事务 + 分组不删除）
    control.clear_service_rules("svc-old", None).await.unwrap();
    let groups_after = control.list_rule_groups("svc-old").await.unwrap();
    assert_eq!(groups_after.len(), 1);
    assert_eq!(groups_after[0].rule_count, 0);
    assert!(control.list_rules("svc-old").await.unwrap().is_empty());

    control.shutdown().await;
    drop(control);

    // 再次打开（迁移幂等）
    let repo2 = Arc::new(SqliteRepository::new(&db_path).unwrap());
    let control2 = ControlService::new(repo2, dir).await.unwrap();
    let rules2 = control2.list_rules("svc-old").await.unwrap();
    assert!(rules2.is_empty());
    // 迁移幂等后分组仍保留
    let groups2 = control2.list_rule_groups("svc-old").await.unwrap();
    assert_eq!(groups2.len(), 1);
    assert_eq!(groups2[0].rule_count, 0);
    control2.shutdown().await;
}

#[tokio::test]
async fn migration_013_rebuilds_rule_table_and_preserves_group_and_data() {
    use mockproxyrs_core::domain::RuleMode;

    let dir =
        std::env::temp_dir().join(format!("mockproxyrs-migrate-013-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("data.db");

    // 构造停在 012 的数据库（001–012 已应用）并插入带分组/模式/响应的规则
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        for f in [
            "001_init.sql",
            "002_add_script_and_delay.sql",
            "003_add_use_script.sql",
            "004_add_created_at.sql",
            "005_add_response_variants.sql",
            "006_extract_response_variants.sql",
            "007_unify_response_kind.sql",
            "008_add_rule_name.sql",
            "009_m1_service_extend.sql",
            "010_m1_scenario_and_rule_rebuild.sql",
            "011_m1_events_settings_profiles_nacos.sql",
            "012_add_rule_groups.sql",
        ] {
            let sql = std::fs::read_to_string(sql_dir().join(f)).unwrap();
            conn.execute_batch(&sql)
                .unwrap_or_else(|e| panic!("apply {}: {}", f, e));
        }
        conn.pragma_update(None, "user_version", 12_i64).unwrap();
        conn.execute(
            "INSERT INTO mock_service (id, name, listen_addr, target_url, service_key, revision, created_at_ms, updated_at_ms) \
             VALUES ('svc-m12', 'm12', '127.0.0.1:0', '', 'm12', 0, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mock_scenario (id, service_id, name, is_default, is_active, created_at_ms, updated_at_ms) \
             VALUES ('scn:svc-m12:default', 'svc-m12', 'default', 1, 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mock_rule_group (id, service_id, name, created_at_ms) VALUES ('g1', 'svc-m12', 'G', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mock_rule (id, service_id, scenario_id, name, url_pattern, is_regex, method, enabled, priority, mode, delay_ms, conditions_json, fault_json, response_json, source, requires_mode_choice, selected_variant_id, created_at_ms, updated_at_ms, group_id) \
             VALUES ('r-m12', 'svc-m12', 'scn:svc-m12:default', 'before-013', '/m', 0, 'GET', 1, 0, 'record', NULL, '{}', NULL, \
             '{\"kind\":\"static\",\"status\":200,\"headers\":[],\"contentType\":null,\"charset\":\"utf-8\",\"bodyEncoding\":\"text\",\"body\":\"{}\"}', \
             'manual', 0, NULL, 10, 10, 'g1')",
            [],
        )
        .unwrap();
    }

    let repo = Arc::new(SqliteRepository::new(&db_path).unwrap());
    let control = ControlService::new(repo, dir.clone()).await.unwrap();
    let rules = control.list_rules("svc-m12").await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].name.as_deref(), Some("before-013"));
    assert_eq!(rules[0].mode, RuleMode::Record);
    assert_eq!(rules[0].group_id.as_deref(), Some("g1"));
    assert_eq!(rules[0].response.status, 200);
    let groups = control.list_rule_groups("svc-m12").await.unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].rule_count, 1);

    // 013 后 CHECK 允许 mock_and_record，且不丢分组归属
    let updated = control
        .set_rule_mode("r-m12", "mock_and_record", None)
        .await
        .unwrap();
    assert_eq!(updated.mode, RuleMode::MockAndRecord);
    assert_eq!(updated.group_id.as_deref(), Some("g1"));
    control.shutdown().await;
}

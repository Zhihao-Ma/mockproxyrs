//! M1 契约测试：文档/指令同步、schema 关键字段与边界（NFR-MAINT-01）

use std::path::PathBuf;

use mockproxyrs_core::domain::{MockResponseSpec, RequestEvent};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{}: {}", rel, e))
}

#[test]
fn docs_and_instructions_are_synced() {
    let readme = read("README.md");
    let changelog = read("CHANGELOG.md");
    let protocol = read("core/src/mcp/protocol.rs");
    for link in [
        "docs/guides/third-party-base-url.md",
        "docs/guides/nacos-local.md",
    ] {
        assert!(readme.contains(link), "README missing {}", link);
        assert!(protocol.contains(link), "MCP instructions missing {}", link);
        assert!(root().join(link).is_file(), "missing guide {}", link);
    }
    assert!(readme.contains("docs/design/templates/README.md"));
    let unreleased: String = changelog
        .split("## [Unreleased]")
        .nth(1)
        .unwrap()
        .split("## [")
        .next()
        .unwrap()
        .to_string();
    assert!(unreleased.contains("M1"));
    assert!(unreleased.contains("Nacos"));
    for required in ["mode", "场景", "结构化响应", "record"] {
        assert!(
            readme.contains(required),
            "README missing keyword {}",
            required
        );
    }
    // 旧语义不得作为当前功能出现在 README 配置说明中
    assert!(!readme.contains("转发并记录：启用状态下"));
}

#[test]
fn response_spec_serde_contract() {
    let spec: MockResponseSpec = serde_json::from_str(r#"{"body":"hi"}"#).unwrap();
    assert_eq!(spec.status, 200);
    assert!(spec.headers.is_empty());
    assert_eq!(spec.body, "hi");
    assert!(spec.content_type.is_none());
    assert!(spec.charset.is_none());
    let v = serde_json::to_value(MockResponseSpec::default()).unwrap();
    for key in [
        "kind",
        "status",
        "headers",
        "contentType",
        "charset",
        "bodyEncoding",
        "body",
    ] {
        assert!(v.get(key).is_some(), "response spec missing {}", key);
    }
    // 默认序列化为 camelCase 且不出现 snake_case 键
    assert!(v.get("body_encoding").is_none());
}

#[test]
fn request_event_json_contract() {
    let mut event = RequestEvent::new("svc".into(), "Demo".into(), "GET".into(), "/x".into());
    event.response_status = Some(200);
    let v = serde_json::to_value(&event).unwrap();
    for key in [
        "serviceId",
        "responseHeaders",
        "requestHeaders",
        "isRecording",
        "unmatchedReason",
        "matchReason",
        "upstreamAddress",
        "totalDurationMs",
        "responseBodyEncoding",
    ] {
        assert!(v.get(key).is_some(), "request event missing {}", key);
    }
    assert!(
        v["requestHeaders"].is_array(),
        "headers must be ordered HeaderEntry[]"
    );
    assert!(v.get("is_recording").is_none());
}

#[test]
fn core_has_no_tauri_and_migrations_exist() {
    let cargo = read("core/Cargo.toml");
    assert!(!cargo.contains("tauri"));
    for f in [
        "009_m1_service_extend.sql",
        "010_m1_scenario_and_rule_rebuild.sql",
        "011_m1_events_settings_profiles_nacos.sql",
        "012_add_rule_groups.sql",
        "013_add_mock_and_record_mode.sql",
    ] {
        assert!(
            root()
                .join("core/src/repository/migrations/sql")
                .join(f)
                .is_file(),
            "missing migration {}",
            f
        );
    }
    let web_files = std::fs::read_dir(root().join("web/src")).unwrap();
    assert!(web_files.count() > 0);
}

#[tokio::test]
async fn fresh_repo_schema_roundtrip() {
    use mockproxyrs_core::control::service::ControlService;
    use mockproxyrs_core::control::types::CreateServiceInput;
    use mockproxyrs_core::repository::SqliteRepository;
    use std::sync::Arc;

    let dir = std::env::temp_dir().join(format!("mockproxyrs-schema-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let repo = Arc::new(SqliteRepository::new(dir.join("data.db")).unwrap());
    let control = ControlService::new(repo, dir).await.unwrap();
    let svc = control
        .create_service(CreateServiceInput {
            key: Some("contract".into()),
            name: "contract".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(svc.key, "contract");
    assert_eq!(svc.state, mockproxyrs_core::domain::ServiceState::Stopped);
    let scenarios = control.list_scenarios(&svc.id).await.unwrap();
    assert_eq!(scenarios.len(), 1);
    assert!(scenarios[0].is_default && scenarios[0].is_active);
    let settings = control.get_settings();
    assert!(settings.mcp_auto_start, "MCP auto-start default must be on");
    assert_eq!(
        settings.mcp_port,
        mockproxyrs_core::domain::DEFAULT_MCP_PORT
    );
    control.shutdown().await;
}

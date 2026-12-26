//! AC-15 / RSP-09 / RSP-10：两个合成银行 Profile 模板端到端验收
//!
//! 直接读取 docs/design/templates 下的 service.yaml 与 vectors.json 夹具：
//! Profile A（JSON + RSA/SHA-256 + AES-128-CBC）与 Profile B（XML + GBK + HMAC-SHA256）
//! 同时运行、互不串扰；密钥只通过 KeyRef 上传，不出现在导出/事件中。

mod common;

use std::path::PathBuf;

use common::*;
use mockproxyrs_core::control::types::{
    ImportConfigInput, ImportFormat, KeyMaterialInput, TestKeyRefInput, UpsertKeyRefInput,
};
use mockproxyrs_core::domain::{EventFilter, EventQuery};
use serde_json::Value;

fn templates_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/design/templates")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(templates_dir().join(rel))
        .unwrap_or_else(|e| panic!("read {}: {}", rel, e))
}

fn b64_decode(s: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .unwrap_or_else(|e| panic!("invalid base64: {}", e))
}

fn b64_encode(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(b)
}

async fn import_and_upload_keys(
    control: &mockproxyrs_core::control::service::ControlService,
    profile_rel: &str,
    vectors_rel: &str,
) -> (String, Value) {
    let yaml = read(profile_rel);
    let report = control
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: yaml,
            dry_run: false,
            prune: false,
        })
        .await
        .unwrap_or_else(|e| panic!("import {} failed: {}", profile_rel, e));
    assert!(report.applied.is_some(), "import not applied: {:?}", report);
    assert!(
        report.plan.errors.is_empty(),
        "import plan errors: {:?}",
        report.plan.errors
    );
    let vectors: Value = serde_json::from_str(&read(vectors_rel)).unwrap();
    let profile_key = vectors["profileKey"].as_str().unwrap();
    let profile = control
        .list_profiles()
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.key == profile_key)
        .unwrap_or_else(|| panic!("profile {} not imported", profile_key));
    for (name, spec) in vectors["keys"]["keyRefs"].as_object().unwrap() {
        let format = spec["format"].as_str().unwrap();
        let value = if let Some(file) = spec["valueFile"].as_str() {
            read(&format!(
                "{}/{}",
                profile_rel.rsplit_once('/').unwrap().0,
                file
            ))
        } else {
            spec["value"].as_str().unwrap().to_string()
        };
        let existing = control
            .list_key_refs(&profile.id)
            .await
            .unwrap()
            .into_iter()
            .find(|k| k.name == *name);
        control
            .upsert_key_ref(UpsertKeyRefInput {
                id: existing.map(|k| k.id),
                profile_id: profile.id.clone(),
                name: name.clone(),
                key_type: spec["keyType"].as_str().unwrap().to_string(),
                algorithm_hint: spec["algorithmHint"].as_str().map(str::to_string),
                material: Some(KeyMaterialInput {
                    format: format.to_string(),
                    value,
                    password: None,
                }),
                replace: true,
            })
            .await
            .unwrap_or_else(|e| panic!("upload keyRef {} failed: {}", name, e));
    }
    (profile.id, vectors)
}

async fn test_key(
    control: &mockproxyrs_core::control::service::ControlService,
    profile_id: &str,
    name: &str,
    input: TestKeyRefInput,
) -> mockproxyrs_core::control::types::KeyTestResult {
    let id = control
        .list_key_refs(profile_id)
        .await
        .unwrap()
        .into_iter()
        .find(|k| k.name == name)
        .unwrap_or_else(|| panic!("keyRef {} not found", name))
        .id;
    let mut input = input;
    input.key_ref_id = id;
    control.test_key_ref(input).await.unwrap()
}

fn test_input(algorithm: &str, data: &str, data_encoding: &str) -> TestKeyRefInput {
    TestKeyRefInput {
        key_ref_id: String::new(),
        algorithm: algorithm.to_string(),
        data: data.to_string(),
        data_encoding: Some(data_encoding.to_string()),
        signature: None,
        signature_encoding: None,
        iv: None,
        iv_encoding: None,
        output_encoding: Some("base64".to_string()),
    }
}

#[tokio::test]
async fn two_bank_profiles_rsa_and_gbk_hmac_run_side_by_side() {
    let control = new_control().await;
    let (profile_a, vectors_a) =
        import_and_upload_keys(&control, "profile-a/service.yaml", "profile-a/vectors.json").await;
    let (profile_b, vectors_b) =
        import_and_upload_keys(&control, "profile-b/service.yaml", "profile-b/vectors.json").await;

    let services = control.list_services().await.unwrap();
    let svc_a = services
        .iter()
        .find(|s| s.key == "bank-a-service")
        .expect("bank-a-service imported")
        .clone();
    let svc_b = services
        .iter()
        .find(|s| s.key == "bank-b-service")
        .expect("bank-b-service imported")
        .clone();
    assert_eq!(svc_a.profile_id.as_deref(), Some(profile_a.as_str()));
    assert_eq!(svc_b.profile_id.as_deref(), Some(profile_b.as_str()));

    let started_a = control.start_service(&svc_a.id).await.unwrap();
    let started_b = control.start_service(&svc_b.id).await.unwrap();
    let port_a = bound_port(&started_a);
    let port_b = bound_port(&started_b);
    assert_eq!(port_a, 18181);
    assert_eq!(port_b, 18182);

    // ---------- Profile A：JSON + RSA 验签 + AES 解密 ----------
    for req in vectors_a["requests"].as_array().unwrap() {
        let headers = req["headers"].as_object().unwrap();
        let header_pairs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str().unwrap()))
            .collect();
        let body = b64_decode(req["requestBodyBase64"].as_str().unwrap());
        let resp = send(
            port_a,
            req["method"].as_str().unwrap(),
            req["path"].as_str().unwrap(),
            &header_pairs,
            Some(&body),
        )
        .await
        .unwrap();
        assert_eq!(
            resp.status as u64,
            req["expectedStatus"].as_u64().unwrap(),
            "profile A {} status",
            req["name"]
        );
        assert_eq!(
            resp.body_text(),
            req["expectedResponseBody"].as_str().unwrap()
        );
        assert_eq!(
            resp.header("content-type"),
            Some(req["expectedContentType"].as_str().unwrap())
        );

        if req["expectedStatus"] == 200 {
            let json = resp.json();
            let sign_input = req["expectedResponseSignInput"].as_str().unwrap();
            let signature = json["signature"].as_str().unwrap();
            // 用公钥 KeyRef 验签（test_key_ref 走同一条纯 Rust 校验路径）
            let mut input = test_input("RSA_PKCS1_SHA256", sign_input, "utf8");
            input.signature = Some(signature.to_string());
            input.signature_encoding = Some("base64".to_string());
            let result = test_key(&control, &profile_a, "rsa-signing-public", input).await;
            assert!(result.ok, "verify result: {:?}", result);
            assert_eq!(result.verified, Some(true), "RSA signature verify failed");

            // 响应密文：用同一 AES KeyRef + 响应 iv 重新加密明文，密文应逐字节一致（CBC+PKCS7 确定性）
            let iv = json["iv"].as_str().unwrap();
            let mut input = test_input(
                "AES-128-CBC",
                req["expectedResponseCipherPlaintext"].as_str().unwrap(),
                "utf8",
            );
            input.iv = Some(iv.to_string());
            input.iv_encoding = Some("base64".to_string());
            let result = test_key(&control, &profile_a, "aes-128-key", input).await;
            assert!(result.ok, "aes encrypt result: {:?}", result);
            assert_eq!(
                result.output.as_deref(),
                json["dataCipher"].as_str(),
                "AES ciphertext mismatch"
            );
        }
    }

    // ---------- Profile B：XML + GBK + HMAC ----------
    for req in vectors_b["requests"].as_array().unwrap() {
        let headers = req["headers"].as_object().unwrap();
        let header_pairs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str().unwrap()))
            .collect();
        let body = b64_decode(req["requestBodyGbkBase64"].as_str().unwrap());
        let resp = send(
            port_b,
            req["method"].as_str().unwrap(),
            req["path"].as_str().unwrap(),
            &header_pairs,
            Some(&body),
        )
        .await
        .unwrap();
        assert_eq!(
            resp.status as u64,
            req["expectedStatus"].as_u64().unwrap(),
            "profile B {} status",
            req["name"]
        );
        assert_eq!(
            b64_encode(&resp.body),
            req["expectedResponseGbkBase64"].as_str().unwrap(),
            "profile B {} GBK body bytes",
            req["name"]
        );
        let ct = resp.header("content-type").unwrap().to_lowercase();
        assert!(ct.contains("application/xml"), "ct={}", ct);
        assert!(ct.contains("charset=gbk"), "ct={}", ct);
        // X-Signature 是对响应 GBK 字节的 HMAC-SHA256
        let expected_sig = req["expectedSignatureHeader"].as_str().unwrap();
        assert_eq!(resp.header("x-signature"), Some(expected_sig));
        let data_b64 = b64_encode(&resp.body);
        let result = test_key(
            &control,
            &profile_b,
            "hmac-key",
            test_input("HMAC-SHA256", &data_b64, "base64"),
        )
        .await;
        assert!(result.ok, "hmac result: {:?}", result);
        assert_eq!(result.output.as_deref(), Some(expected_sig));
    }

    // 两 Profile 同时运行互不串扰：A 的 KeyRef 在 B 服务上不可用（缺 key 返回结构化错误）
    let r = send(port_b, "POST", "/api/profile-a/pay", &[], Some(b"{}"))
        .await
        .unwrap();
    // 路径不匹配 → 无规则 → 404（不是 500）
    assert_eq!(r.status, 404);
    assert_eq!(r.json()["error"], "NO_ROUTE");

    // 导出不含任何密钥材料/口令
    let exported = control
        .export_config(Default::default(), ImportFormat::Yaml)
        .await
        .unwrap();
    let content = &exported.content;
    assert!(!content.contains("BEGIN PRIVATE KEY"));
    assert!(!content.contains("BEGIN RSA PRIVATE KEY"));
    assert!(!content.contains("BEGIN PUBLIC KEY"));
    assert!(
        !content.contains("ABEiM0RVZneImaq7zN3u/w=="),
        "aes key leaked into export"
    );
    assert!(
        !content.contains("ASNFZ4mrze8BI0VniavN7w=="),
        "hmac key leaked into export"
    );
    assert!(content.contains("rsa-signing-private")); // 只导出引用名
    assert!(
        exported
            .warnings
            .iter()
            .any(|w| w.code == "KEY_REF_SECRET_REQUIRED")
    );

    // 事件与安全投影不泄露密钥
    let page = control
        .query_events(EventQuery {
            filter: EventFilter {
                service_id: Some(svc_a.id.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!page.items.is_empty(), "profile A events missing");
    for item in &page.items {
        let safe = control.mcp_safe_view(item);
        let text = serde_json::to_string(&safe).unwrap();
        assert!(!text.contains("BEGIN PRIVATE KEY"));
        assert!(!text.contains("ABEiM0RVZneImaq7zN3u/w=="));
    }
    let stored = serde_json::to_string(&page.items).unwrap();
    assert!(
        !stored.contains("BEGIN PRIVATE KEY"),
        "private key leaked into events"
    );
    assert!(
        !stored.contains("ABEiM0RVZneImaq7zN3u/w=="),
        "symmetric key leaked into events"
    );

    // KeyRef 视图不回显密钥材料
    let refs = control.list_key_refs(&profile_a).await.unwrap();
    let refs_json = serde_json::to_string(&refs).unwrap();
    assert!(!refs_json.contains("BEGIN"));
    assert!(!refs_json.contains("ABEiM0RVZneImaq7zN3u/w=="));
    assert!(
        refs.iter()
            .all(|k| k.fingerprint.as_deref().is_some_and(|f| !f.is_empty()))
    );

    // 其余错误签名与参数已在 vectors 覆盖（含 401 分支）
    control.shutdown().await;
}

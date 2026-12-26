//! AC-09：脚本并发隔离与稳定性（正常/超时/异常脚本并发，互不影响）

mod common;

use std::time::{Duration, Instant};

use common::*;
use mockproxyrs_core::control::settings::SettingsPatch;
use mockproxyrs_core::control::types::RuleFields;
use mockproxyrs_core::domain::{LimitsSettings, MockResponseSpec, ResponseKind};

#[tokio::test]
async fn concurrent_scripts_timeout_and_normal_are_isolated() {
    let control = new_control().await;
    let limits = LimitsSettings {
        script_timeout_ms: 300,
        script_max_concurrency: 4,
        script_queue_timeout_ms: 1500,
        ..Default::default()
    };
    control
        .update_settings(SettingsPatch {
            limits: Some(limits),
            ..Default::default()
        })
        .await
        .unwrap();
    let svc = create_and_start_service(&control, "concurrency", None).await;
    let port = bound_port(&svc);

    let script = |body: &str| MockResponseSpec {
        kind: ResponseKind::Script,
        body: body.to_string(),
        ..Default::default()
    };
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/ok".into()),
                method: Some("GET".into()),
                response: Some(script(
                    r#"return { status: 200, contentType: "application/json", body: JSON.stringify({ n: request.query.n }) };"#,
                )),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/loop".into()),
                method: Some("GET".into()),
                response: Some(script("while (true) {}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/throw".into()),
                method: Some("GET".into()),
                response: Some(script("throw new Error('boom');")),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // 并发：3 个死循环 + 2 个抛异常 + 8 个正常请求
    let started = Instant::now();
    let mut tasks = Vec::new();
    for i in 0..8 {
        let path = format!("/ok?n={}", i);
        tasks.push(tokio::spawn(async move {
            (
                format!("ok{}", i),
                send(port, "GET", &path, &[], None).await,
            )
        }));
    }
    for _ in 0..3 {
        tasks.push(tokio::spawn(async move {
            (
                "loop".to_string(),
                send(port, "GET", "/loop", &[], None).await,
            )
        }));
    }
    for _ in 0..2 {
        tasks.push(tokio::spawn(async move {
            (
                "throw".to_string(),
                send(port, "GET", "/throw", &[], None).await,
            )
        }));
    }
    let mut ok_count = 0;
    let mut timeout_count = 0;
    let mut throw_count = 0;
    for task in tasks {
        let (kind, result) = task.await.unwrap();
        match kind.as_str() {
            k if k.starts_with("ok") => {
                let resp = result.expect("normal script must succeed");
                assert_eq!(resp.status, 200);
                let n = kind.trim_start_matches("ok");
                assert_eq!(resp.json()["n"], n);
                ok_count += 1;
            }
            "loop" => {
                if let Ok(resp) = result {
                    assert_eq!(resp.status, 500);
                    assert_eq!(resp.json()["error"], "SCRIPT_TIMEOUT");
                }
                timeout_count += 1;
            }
            _ => {
                if let Ok(resp) = result {
                    assert_eq!(resp.status, 500);
                    assert_eq!(resp.json()["error"], "SCRIPT_ERROR");
                }
                throw_count += 1;
            }
        }
    }
    assert_eq!(ok_count, 8);
    assert_eq!(timeout_count, 3);
    assert_eq!(throw_count, 2);
    // 超时脚本不拖垮其他请求：总耗时远小于 3×1500ms
    assert!(
        started.elapsed() < Duration::from_millis(1600),
        "elapsed too long: {:?}",
        started.elapsed()
    );

    // 并发静态 Mock 稳定性（30 并发 × 10 轮）
    let mut static_tasks = Vec::new();
    for i in 0..30 {
        static_tasks.push(tokio::spawn(async move {
            for _ in 0..10 {
                let r = send(port, "GET", "/ok?n=static", &[], None).await;
                assert!(r.is_ok(), "concurrent static request failed: {:?}", r);
                let _ = i;
            }
        }));
    }
    for t in static_tasks {
        t.await.unwrap();
    }

    // 事件统计可见且队列不阻塞代理
    let status = control.get_runtime_status().await.unwrap();
    assert!(
        status.events.persisted >= 300,
        "events persisted: {:?}",
        status.events
    );
    control.shutdown().await;
}

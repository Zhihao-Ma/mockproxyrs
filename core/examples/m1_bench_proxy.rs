//! M1 轻量基准：静态 Mock 吞吐/延迟（NFR-PERF-01）
//!
//! 用法：
//!   cargo run --release -p mockproxyrs-core --example m1_bench_proxy -- \
//!     --concurrency 50 --duration 20 --body-bytes 1024

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{Method, Request};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

use mockproxyrs_core::control::service::ControlService;
use mockproxyrs_core::control::types::{CreateServiceInput, RuleFields};
use mockproxyrs_core::domain::{BodyEncoding, Charset, MockResponseSpec, ResponseKind};
use mockproxyrs_core::repository::SqliteRepository;

fn arg(args: &[String], name: &str, default: usize) -> usize {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let concurrency = arg(&args, "--concurrency", 50).max(1);
    let duration_s = arg(&args, "--duration", 20).max(1);
    let body_bytes = arg(&args, "--body-bytes", 1024).max(2);

    let dir = std::env::temp_dir().join(format!("mockproxyrs-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let repo = Arc::new(SqliteRepository::in_memory().unwrap());
    let control = ControlService::new(repo, dir).await.unwrap();
    let svc = control
        .create_service(CreateServiceInput {
            key: Some("bench".into()),
            name: "bench".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let body = format!(
        "{{\"ok\":true,\"pad\":\"{}\"}}",
        "x".repeat(body_bytes.saturating_sub(20))
    );
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/bench".into()),
                method: Some("GET".into()),
                mode: Some("mock".into()),
                response: Some(MockResponseSpec {
                    kind: ResponseKind::Static,
                    status: 200,
                    headers: vec![],
                    content_type: Some("application/json".into()),
                    charset: Some(Charset::Utf8),
                    body_encoding: BodyEncoding::Text,
                    body: body.clone(),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let started = control.start_service(&svc.id).await.unwrap();
    let port: u16 = started
        .bound_addr
        .as_deref()
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let url = format!("http://127.0.0.1:{}/bench", port);

    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    for _ in 0..20 {
        let req = Request::builder()
            .method(Method::GET)
            .uri(&url)
            .body(Full::new(Bytes::new()))
            .unwrap();
        let _ = client
            .request(req)
            .await
            .unwrap()
            .into_body()
            .collect()
            .await;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let total = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(AtomicU64::new(0));
    let deadline = Instant::now() + Duration::from_secs(duration_s as u64);
    let mut workers = Vec::with_capacity(concurrency);
    for _ in 0..concurrency {
        let client = client.clone();
        let url = url.clone();
        let stop = stop.clone();
        let total = total.clone();
        let errors = errors.clone();
        workers.push(tokio::spawn(async move {
            let mut latencies: Vec<u64> = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                let start = Instant::now();
                let req = Request::builder()
                    .method(Method::GET)
                    .uri(&url)
                    .body(Full::new(Bytes::new()))
                    .unwrap();
                match client.request(req).await {
                    Ok(resp) => {
                        let status = resp.status();
                        match resp.into_body().collect().await {
                            Ok(body) => {
                                if status.is_success() && body.to_bytes().len() == body_bytes {
                                    total.fetch_add(1, Ordering::Relaxed);
                                    latencies.push(start.elapsed().as_micros() as u64);
                                } else {
                                    errors.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            Err(_) => {
                                errors.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    Err(_) => {
                        errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            latencies
        }));
    }

    let started_at = Instant::now();
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.store(true, Ordering::Relaxed);
    let mut latencies: Vec<u64> = Vec::new();
    for w in workers {
        if let Ok(mut v) = w.await {
            latencies.append(&mut v);
        }
    }
    let elapsed = started_at.elapsed().as_secs_f64();
    latencies.sort_unstable();
    let requests = total.load(Ordering::Relaxed);
    let rps = requests as f64 / elapsed;
    let out = serde_json::json!({
        "mode": "static_mock",
        "concurrency": concurrency,
        "duration_s": duration_s,
        "body_bytes": body_bytes,
        "requests": requests,
        "rps": (rps * 10.0).round() / 10.0,
        "errors": errors.load(Ordering::Relaxed),
        "p50_ms": percentile(&latencies, 0.50) as f64 / 1000.0,
        "p95_ms": percentile(&latencies, 0.95) as f64 / 1000.0,
        "p99_ms": percentile(&latencies, 0.99) as f64 / 1000.0,
        "max_ms": latencies.last().copied().unwrap_or(0) as f64 / 1000.0,
    });
    println!("{}", out);
    control.shutdown().await;
}

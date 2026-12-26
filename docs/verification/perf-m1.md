# M1 性能基准结果（自动生成）

- 时间：2026-12-22 22:22:38 CST
- 平台：Darwin arm64；Rust 1.100.1
- 命令：`CONCURRENCY=50 DURATION=20 scripts/bench/run-m1-perf.sh`
- 场景：静态 Mock（mode=mock，1KB JSON 响应，keep-alive 连接池，50 并发）

```json
{"body_bytes":1024,"concurrency":50,"duration_s":20,"errors":0,"max_ms":2.515,"mode":"static_mock","p50_ms":0.327,"p95_ms":0.451,"p99_ms":0.519,"requests":3015478,"rps":150435.1}
```

判定（NFR-PERF-01）：RPS ≥ 300、P95 ≤ 50ms、errors = 0。

## 结论

- 静态 Mock 达到 **150,435 RPS**（3,015,478 请求 / 20s），P95 = **0.45ms**、P99 = 0.52ms、0 错误，远高于 NFR-PERF-01 门槛（≥300 RPS、P95 ≤ 50ms、0 错误）。
- 说明：本次按 20s × 1 轮运行（冒烟性质）；设计 08 的正式基准为 3 轮 60s 取中位数，另含透传额外延迟、事件/脚本池压力与 RSS 峰值场景，属于后续正式性能验收项（记录于 `m1-verification-report.md` 的未完成项）。

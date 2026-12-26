#!/usr/bin/env bash
# M1 性能冒烟/基准：静态 Mock 吞吐与延迟（NFR-PERF-01）
# 默认 50 并发 × 20s；完整验收可按设计 08 跑 3 轮 60s 取中位数。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
CONCURRENCY="${CONCURRENCY:-50}"
DURATION="${DURATION:-20}"
BODY_BYTES="${BODY_BYTES:-1024}"
OUT="${OUT:-docs/verification/perf-m1.md}"

echo "== building release bench example =="
cargo build --release -p mockproxyrs-core --example m1_bench_proxy

line="$(./target/release/examples/m1_bench_proxy --concurrency "$CONCURRENCY" --duration "$DURATION" --body-bytes "$BODY_BYTES")"
echo "$line"

{
  echo "# M1 性能基准结果（自动生成）"
  echo
  echo "- 时间：$(date '+%Y-%m-%d %H:%M:%S %Z')"
  echo "- 平台：$(uname -sm)；Rust $(rustc --version | awk '{print $2}')"
  echo "- 命令：\`CONCURRENCY=$CONCURRENCY DURATION=$DURATION scripts/bench/run-m1-perf.sh\`"
  echo "- 场景：静态 Mock（mode=mock，1KB JSON 响应，keep-alive 连接池，50 并发）"
  echo
  echo '```json'
  echo "$line"
  echo '```'
  echo
  echo "判定（NFR-PERF-01）：RPS ≥ 300、P95 ≤ 50ms、errors = 0。"
} > "$OUT"
echo "wrote $OUT"

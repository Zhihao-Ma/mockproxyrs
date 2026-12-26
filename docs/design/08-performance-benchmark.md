# 08 性能基准方法（NFR-PERF-01/02）

版本：v0.3（2026-12-21，评审轮次 1 新增，轮次 2 修订）

本文定义 M1 性能基准的**可执行方案**：工具、负载模型、测量时长、P95 定义、脚本落点与结果模板。目标来自需求 NFR-PERF-01/02：

- 静态 Mock：50 并发、持续 60 秒，≥ 300 RPS，P95 ≤ 50 ms，错误率 0。
- 本机上游透传：100 RPS、持续 60 秒，mockproxy 额外延迟 P95 ≤ 20 ms（不含上游耗时）。
- 事件采集不阻塞代理；事件队列/脚本池/单请求内存有界。

## 1. 工具与落点（实现时新增，均不依赖外部压测二进制）

| 交付物 | 路径 | 说明 |
|---|---|---|
| 负载生成器 | `bench/loadgen/`（workspace member，Rust bin `mockproxyrs-loadgen`） | 使用 `tokio` + `hyper` 客户端，支持 `--url/--method/--header/--body-file/--concurrency/--rate/--warmup/--duration/--timeout/--output`；`hdrhistogram` 记录延迟；输出 JSON 摘要（RPS、P50/P95/P99/P99.9、错误分类/数量、状态码分布）；可校验期望响应字节/状态 |
| 基准夹具服务 | `core/examples/m1_bench_proxy.rs` | 使用生产 `ControlService`/`ServiceRuntimeManager`/`ProxyRuntime`/`EventService`/`ScriptRuntimePool` 路径，临时 dataDir + 内存/文件 SQLite，动态端口；提供 `--scenario static|passthrough|script|event-burst`；`passthrough` 同时启动一个零延迟本地 hyper mock upstream 并打印直连 URL |
| 一键脚本 | `scripts/bench/run-m1-perf.sh` | 构建 release、启动夹具、按顺序运行各场景（3 轮 warmup 10s + measure 60s），调用 loadgen 并汇总 `docs/verification/perf-m1.md`（或指定 `--output`）；失败时非零退出 |
| 结果模板/报告 | `docs/verification/perf-m1.md`、`scripts/bench/README.md` | 记录 commit/日期/OS/CPU/内存/Rust 版本/参数/原始 JSON/结论；结果模板见 §5 |
| CI 烟测 | `.github/workflows/ci.yml` | 运行 `cargo build --release -p mockproxyrs-loadgen` + 夹具 2s 烟测（不设性能门槛，避免 runner 噪声）；基准门槛在参考机手动/定时跑并归档 |

## 2. 负载模型与场景

- **并发模型**：
  - 静态 Mock：闭环 50 个 worker（每个发完一个请求立即发下一个），持续 60s，统计成功响应 RPS 与延迟。
  - 透传：开环恒定 100 RPS（loadgen 用 token bucket，每 10ms 发 1 个请求），持续 60s；另跑同参数直连 mock upstream 作为基线。
  - 事件/脚本压力：使用 `event-burst` / `script` 场景（NFR-PERF-02，非 NFR-PERF-01 门槛）。`event-burst` 默认参数：并发 P=20、每请求 body 8 MiB（`maxRedactionBytes` 上限）、worker 模拟慢存储每批延迟 2s、连续 3 个相同 burst（每 burst 持续 30s 或 N 个请求）、`events.queueMaxBytes=64 MiB`、`events.queueMaxCount=4096`；验证 capture 同步、不阻塞代理、队列有界、RSS 峰值有界且重复 burst 不持续增长；`script` 场景验证脚本池并发/`SCRIPT_BUSY`/重建后内存。
- **Warmup**：每场景至少 10s warmup，warmup 数据不计入统计；每场景 3 轮独立测量，报告各轮与中位数（RPS 取中位数、延迟取 3 轮中的中位值）。
- **参考环境**：4 vCPU / 8 GiB / SSD，Linux/macOS 之一；必须记录实际环境。测试时关闭其他重负载，mockproxy 与 loadgen 同机但独立进程（避免 CPU 争抢时需记录 CPU 亲和/限制）。
- **配置**：默认 `events` 开启（采集/持久化不关闭）、默认脚本池（脚本场景）、默认脱敏；静态场景使用 1 条精确方法+路径规则、200 JSON 响应（不含大 body，body 约 100 bytes）；透传上游返回 200 JSON + 固定字节。
- **预热/连接**：HTTP/1.1 keep-alive；loadgen 每个 worker 复用一个连接（透传开环可复用固定连接池），连接建立不计入单请求延迟（但错误计入）。

## 3. 指标定义与门槛

| 指标 | 定义 | 门槛 |
|---|---|---|
| RPS | 测量窗口内成功完成（收到完整响应）的请求数 / 测量秒数 | 静态 ≥ 300 RPS @ 50 并发 |
| P95 / P99 | 从 loadgen 写入请求到收到完整响应体的端到端延迟的 95/99 分位（hdrhistogram 最近秩/插值，报告说明实现）；warmup 与错误请求不计入延迟分布 | 静态 P95 ≤ 50 ms |
| 错误率 | `errors / total_requests`（连接失败、超时、非期望状态码分别统计） | 静态 0% |
| 透传额外延迟 | 两种口径都报告：① 端到端 P95(proxy) − 端到端 P95(直连 upstream 基线)；② 事件 `total_duration_ms − upstream_duration_ms` 的 P95（代理自身耗时，不含上游） | 额外延迟 P95 ≤ 20 ms @ 100 RPS |
| 内存/队列（NFR-PERF-02） | 夹具进程 RSS 峰值（`/proc/<pid>/status` 或平台等价）；`event_stats` 的 `queued/queued_bytes/dropped/store_errors`；脚本池并发/`SCRIPT_BUSY`；capture 高并发 RSS 场景见下 | 队列不无界增长；RSS 随事件量有界（不随请求数线性增长）；事件存储慢/失败不阻塞代理 |
| capture 高并发 RSS（NFR-PERF-02，评审轮次 2 第 6/10 项） | P=20 并发请求，每请求 body 8 MiB（`maxRedactionBytes`），worker 慢存储（每批 2s），连续 3 个相同 burst；记录 `RSS_baseline`、每 burst 峰值 `RSS_peak`、`queued_bytes/dropped` | 所有代理响应成功；`queued_bytes <= 64 MiB` 且 `queued <= 4096`；`dropped` 有计数；`RSS_peak <= RSS_baseline + P×maxRedactionBytes(8MiB) + queueMaxBytes(64MiB) + 128MiB`（P=20 时约 +352 MiB，含运行开销）；第 2/3 个相同 burst 的峰值不得比第 1 个增长超过 `queueMaxBytes`（64 MiB），否则视为泄漏/无界 |

- P95 计算：loadgen 使用 `hdrhistogram::Histogram`（微秒精度，3 位有效数字）记录成功请求延迟；`snapshot.value_at_quantile(0.95)` 转为毫秒；同时输出 P50/P99/P99.9。测量窗口固定为 warmup 结束后 `duration` 秒，不丢弃慢请求。
- 透传额外延迟口径①可能受基线噪声影响，口径②直接来自事件（`total_duration_ms` 为整数毫秒，P95 精度有限）；两者都报告，门槛以两者均满足为准；若事件耗时字段只有毫秒精度，基准报告注明分辨率限制。
- capture RSS 口径：测试进程为独立 `m1_bench_proxy --scenario event-burst`，预热 5s 后记录 `RSS_baseline`；每 burst 期间用平台 RSS 采样（Linux `/proc/<pid>/status` 或等价）记录峰值；同时抓取 `event_stats` 与 loadgen 成功/错误计数；`maxRedactionBytes=8MiB` 是单体上限，P=20 并行时在途请求缓存允许 O(P×8MiB)，队列只允许额外 64MiB。

## 4. 执行步骤（实现后）

```bash
# 1. 构建（release）
cargo build --release -p mockproxyrs-core --example m1_bench_proxy
cargo build --release -p mockproxyrs-loadgen

# 2. 一键运行静态/透传（脚本内部启动夹具、动态端口、3 轮）
scripts/bench/run-m1-perf.sh --output docs/verification/perf-m1.md

# 3. 单独运行某场景（示意）
./target/release/examples/m1_bench_proxy --scenario static --port 0 --print-json
./target/release/mockproxyrs-loadgen --url http://127.0.0.1:<port>/bench --concurrency 50 \
  --warmup 10s --duration 60s --output /tmp/static.json
# capture 高并发 RSS（NFR-PERF-02）：夹具 event-burst 模式，P=20、8MiB、慢存储 2s/batch、3 bursts
./target/release/examples/m1_bench_proxy --scenario event-burst --print-json
```

- `run-m1-perf.sh` 必须清理夹具/临时 dataDir；失败返回非零；不写 `/home/dev` 之外、不访问网络。
- 需要记录提交 SHA、`cargo --version`、OS/内核、CPU 型号/核数、内存、电源模式、loadgen 参数、每轮原始 JSON。

## 5. 结果模板（`docs/verification/perf-m1.md` 示例结构）

```markdown
# M1 性能基准报告

- 日期/commit：
- 环境：OS / CPU / 核数 / 内存 / 电源模式 / Rust
- 构建：`cargo build --release`（profile 说明）

## 场景 A：静态 Mock（50 并发，60s × 3）
| 轮次 | RPS | P50 ms | P95 ms | P99 ms | errors | 备注 |
|---|---|---|---|---|---|---|
| 1 | | | | | | |
| 2 | | | | | | |
| 3 | | | | | | |
| 中位数 | | | | | | 门槛：≥300 RPS, P95≤50ms, 0 错误 |

结论：通过/失败 + 失败原因/后续。

## 场景 B：本机透传（100 RPS 开环，60s × 3）
| 轮次 | 端到端 P95(proxy) | 端到端 P95(直连) | 额外延迟① | 事件 total-upstream P95② | errors | 备注 |
...
结论：额外延迟 P95 ≤ 20ms 通过/失败。

## 场景 C：事件 capture 高并发/脚本压力（NFR-PERF-02）
- 配置：P=20 并发、body=8MiB、慢存储 2s/batch、3 个 burst；maxRedactionBytes=8MiB、queueMaxBytes=64MiB。
- 指标：每 burst 代理成功/错误、capture 阻塞（延迟）、RSS_baseline/RSS_peak（增长）、event_stats(queued/queued_bytes/dropped/store_errors)、SCRIPT_BUSY。
- 结论：队列/字节有界、重复 burst 峰值增长 ≤ 64MiB、代理不被慢存储阻塞；通过/失败与实测值。

## 原始输出
（附各轮 loadgen JSON 路径或内嵌；脚本自动生成）
```

## 6. 与验收/追溯关系

- `NFR-PERF-01` → T-NFR-PERF-01：`scripts/bench/run-m1-perf.sh` + `docs/verification/perf-m1.md`。
- `NFR-PERF-02` → T-NFR-PERF-02：夹具 `event-burst`/`script` + `scripts/bench/run-m1-perf.sh` + `core/tests/script_pool_m1.rs` + `core/tests/events_m1.rs`（队列 count+bytes、慢/失败存储不回压、脚本池并发上限、capture 高并发 RSS 峰值有界断言）。
- AC-09/AC-12 相关证据引用本报告与上述自动化测试；性能不达标时不得仅以“功能通过”关闭 NFR-PERF-01。

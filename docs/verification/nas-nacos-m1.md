# AC-08 / NAC-08：NAS Nacos 2.3.0 端到端验证记录

- 日期：2026-12-22（Asia/Shanghai）
- 环境：NAS（`192.168.5.8`，rootless Docker 28.1.1，/home/dev 隔离）上的 Nacos 2.3.0（**鉴权开启**）
  + Spring Boot 2.7.18 / Spring Cloud 2021.0.9 / Spring Cloud Alibaba 2021.0.6.2 / JDK 8 的 A/B
  示例服务；mockproxyrs 运行在 Mac（`192.168.5.128`）上，直接执行 `core` 控制层端到端测试。
- 环境准备记录见 [`nas-env-report.md`](./nas-env-report.md)（Nacos 部署、namespace、A/B 服务注册、镜像）。
- 可复现脚本：`scripts/nas/verify-nacos.sh`（默认跑 NAS 鉴权开启；`--local` 跑本机未鉴权）。

## 1. 拓扑

| 角色 | 位置 | namespace / group | 说明 |
| --- | --- | --- | --- |
| Nacos 2.3.0（鉴权开启） | NAS `192.168.5.8:8848` | — | 数据 `/home/dev/.../nacos-data`，容器内存 1g |
| a-service（调用方，Feign） | NAS `192.168.5.8:8080` | `mock-personal` / `MOCK_PERSONAL` | 业务代码零改动，lb 缓存 TTL 5s |
| b-service（真实被调方） | NAS `192.168.5.8:18080` | `dev-real` / `DEFAULT_GROUP` | 直接访问返回 `{"source":"real-b"}` |
| mockproxyrs（被测桌面内核） | Mac `192.168.5.128` | 注册到 `mock-personal` / `MOCK_PERSONAL`；上游发现 `dev-real` / `DEFAULT_GROUP` | advertise_ip=`192.168.5.128`，服务端口 18081 |

mockproxyrs 的注册与上游发现分别配置为两个 Nacos 连接（同一 Nacos 地址、不同 namespace/group），
验证「注册目标与上游发现可分离配置」（NAC-01）。

## 2. 主流程结果（`core/tests/nas_nacos_e2e.rs`，鉴权开启）

命令：

```bash
scripts/nas/verify-nacos.sh            # 内部：cargo test -p mockproxyrs-core --test nas_nacos_e2e -- --ignored --nocapture
```

实际输出（2026-12-22）：

```text
[nas-e2e] registered in nacos as b-service@192.168.5.128
[nas-e2e] A Feign -> mockproxy mock response OK: {"body":{"b":{"mockproxy":true,"service":"b-service","source":"mock-b"},"group":"MOCK_PERSONAL","nacosServerAddr":"192.168.5.8:8848","namespace":"mock-personal","ok":true,"port":8080,"source":"a-service"},"status":200}
[nas-e2e] record mode forwarded to real B OK: {"body":{"b":{"group":"DEFAULT_GROUP","namespace":"dev-real","port":18080,"service":"b-service","source":"real-b","timestamp":"..."},"group":"MOCK_PERSONAL","nacosServerAddr":"192.168.5.8:8848","namespace":"mock-personal","ok":true,"port":8080,"source":"a-service"},"status":200}
[nas-e2e] self/mock instances excluded from discovery OK
[nas-e2e] deregistered on stop OK
[nas-e2e] A falls back to 503 after deregister OK
test nas_nacos_auth_enabled_register_mock_record_and_deregister ... ok
```

对应验收点：

| 验收点 | 结果 |
| --- | --- |
| 连接鉴权测试（用户名+密码登录获取 accessToken） | PASS（`test_nacos_connection.ok=true`） |
| a-service Feign 零代码命中 Mock（命名为 `b-service` 的 mockproxy 实例） | PASS（`ok=true`，`b.source=mock-b`，`b.mockproxy=true`） |
| 录制模式经 Nacos 上游发现真实 B，排除 mockproxy 实例 | PASS（`b.source=real-b`，事件 `upstreamAddress=192.168.5.8:18080`，`isRecording=true`） |
| 无真实实例 / 仅 mockproxy 实例时不自循环，返回 503 结构化错误 | PASS（`NACOS_NO_UPSTREAM_INSTANCE`，事件 `errorCode` 一致） |
| 停止服务自动注销 | PASS（状态回到 Disabled，Nacos 实例列表移除） |
| 注销后调用方回到 503 无实例（LB 缓存 5s 内收敛） | PASS |
| 数据仅写入 `/home/dev`，容器内存 1g，鉴权默认开启 | PASS（见 `nas-env-report.md`） |
| `advertise_ip` 反向可达（NAS → Mac 192.168.5.128:18081） | PASS（A 的 Feign 请求到达 Mac mockproxy 并返回 Mock） |

## 3. 鉴权关闭模式（本机/回环自动化验证）

`core/tests/local_nacos_noauth_e2e.rs`（`#[ignore]`，`scripts/nas/verify-nacos.sh --local`）针对本机
Nacos 2.3.0 **未开启鉴权** 实例运行：创建个人 namespace → 无鉴权连接测试 → 注册 `b-service`
（metadata `mockproxy=true`）→ 未鉴权 OpenAPI 查实例列表确认存在 → 上游发现指向同一
namespace/group 仅含 mockproxy 实例时返回 503 → 停止服务注销后实例消失。

运行方式（先在本机启动 auth 关闭的 Nacos 2.3.0，例如 Docker）：

```bash
docker run -d --name mockproxy-nacos-noauth -p 8848:8848 -p 9848:9848 \
  -e MODE=standalone -e NACOS_AUTH_ENABLE=false \
  docker.m.daocloud.io/nacos/nacos-server:v2.3.0
scripts/nas/verify-nacos.sh --local
```

> 协议层（未开鉴权不登录、直接带 accessToken 被拒等）另有 `core/tests/m1_nacos_mcp.rs` 用本地桩
> Nacos 服务器覆盖（无需 Docker）。本机 Docker Nacos 鉴权关闭的实跑结果见
> [`m1-verification-report.md`](./m1-verification-report.md) §Nacos。

## 4. 说明与限制

- **混部风险（NAC-05）**：`mock-personal` 里只放 mockproxy 实例、`dev-real` 里只放真实 B，二者
  物理隔离；如果把 mockproxy 与真实实例注册进同一个调用方 namespace/group，调用方 LoadBalancer
  会同时看到两者并轮询混流。推荐：个人场景把 mockproxy 注册进个人 namespace/group，真实上游用
  独立连接（本验证做法）或 fixed URL。
- **LoadBalancer 缓存**：a-service 的 `spring.cloud.loadbalancer.cache.ttl=5s`，注册/注销后最多数秒
  收敛；测试用轮询等待。
- **Nacos 2.3.0 启动较慢**：2 vCPU 环境首次启动约 90–100s（脚本等待上限 180s），不是挂起。
- **凭证**：Nacos 管理员密码由 NAS `.env`（mode 600）生成，脚本通过 ssh 读取进环境变量、不落仓库、
  不打印；连接视图/导出/事件/日志均不回显密码（`core/tests/m1_nacos_mcp.rs` 断言）。

# NAS Nacos 2.3.0 验证环境报告（草稿）

- 日期：2026-12-22（NAS 时区 Asia/Shanghai）
- 范围：AC-08 / NAC-01~08 的 NAS 侧环境准备与实测；不含 mockproxy 客户端本身
- 结论：**环境可用，当前阶段性验证通过**。Nacos 2.3.0（鉴权开启）运行中，
  `b-service` 注册在 `dev-real`，`a-service` 注册在 `mock-personal`；B 可直接
  访问，A 在 mockproxy 未注册时按预期返回无实例 503。

## 1. 结论摘要

| 检查项 | 结果 |
| --- | --- |
| Nacos 2.3.0 单机启动，鉴权开启 | PASS |
| Nacos admin 密码已从默认值改为 `.env` 随机值 | PASS |
| namespace `dev-real` / `mock-personal` 创建 | PASS |
| B（`b-service`）注册到 `dev-real` / `DEFAULT_GROUP` | PASS，`healthy=true` |
| A（`a-service`）注册到 `mock-personal` / `MOCK_PERSONAL` | PASS，`healthy=true` |
| B `GET /hello` | PASS，`source=real-b` |
| A `GET /call-b`（mockproxy 未注册） | PASS（预期隔离），HTTP 503 无实例 |
| 个人域中没有真实 B | PASS，`mock-personal` 仅 `a-service` |
| 未鉴权 API 被拒绝 | PASS，403 |
| NAS→Mac `advertise_ip:18081` 反向可达 | PASS（临时 HTTP 服务验证；mockproxy 尚未运行） |
| 所有数据在 `/home/dev`，容器内存受限 | PASS |
| Boot 2.7.18 + Cloud 2021.0.9 + SCA 2021.0.6.2 兼容 | PASS，无需调版本 |

## 2. NAS 环境

| 项 | 实测值 |
| --- | --- |
| 主机 | `mazao-C92`，Ubuntu 22.04，kernel 6.8.0-149-generic |
| 账号 | `dev`（uid/gid 1002），无 sudo |
| CPU / 内存 | 2 vCPU / 7.6 GiB |
| 磁盘 | 部署前约 41 GiB 可用；部署后约 39 GiB 可用 |
| Docker | rootless 28.1.1，overlay2，`/usr/bin/docker` |
| 镜像源 | `docker.m.daocloud.io` |
| NAS 地址 / Mac 地址 | `192.168.5.8` / `192.168.5.128` |
| 验证目录 | `/home/dev/projects/mockproxyrs-verify/` |
| 项目文件/数据未写 `/home/dev` 之外 | 是（Docker 自身存储在 `/home/dev/.local/share/docker`） |

运行中的容器（报告生成时）：

| 容器 | 镜像 | 端口 | 内存限制 |
| --- | --- | --- | --- |
| `mockproxy-verify-nacos` | `docker.m.daocloud.io/nacos/nacos-server:v2.3.0` | 8848, 9848 | 1g |
| `mockproxy-verify-demo-b` | `docker.m.daocloud.io/library/eclipse-temurin:8-jre` | 18080 | 384m |
| `mockproxy-verify-demo-a` | `docker.m.daocloud.io/library/eclipse-temurin:8-jre` | 8080 | 384m |

## 3. 镜像与版本

| 组件 | 版本 / 镜像 ID | 大小 |
| --- | --- | --- |
| Nacos server | `2.3.0`；`sha256:c056b930e4dd...` | 816 MB |
| Maven 构建镜像 | `maven:3.8.6-jdk-8`；`sha256:4edc8c438f43...` | 536 MB |
| JRE 运行镜像 | `eclipse-temurin:8-jre`；`sha256:6d599edac258...` | 264 MB |
| Spring Boot | 2.7.18 | - |
| Spring Cloud | 2021.0.9（commons 3.1.8，openfeign 3.1.9，loadbalancer 3.1.8） | - |
| Spring Cloud Alibaba | 2021.0.6.2 | - |
| nacos-client | 2.2.0（SCA 传递依赖） | - |
| JDK | `1.8.0_514`（build/runtime 容器） | - |

镜像均通过 `docker.m.daocloud.io` 拉取，未使用 Docker Hub 直连。Nacos 服务端
`/nacos/v1/console/server/state` 返回：`version=2.3.0`、
`auth_enabled=true`、`startup_mode=standalone`、`server_port=8848`。

## 4. 部署与启动记录

实际使用脚本（不是手工 `docker run`）：

```bash
# Mac
scripts/nas/sync_to_nas.sh
# NAS
.../scripts/deploy_nacos.sh
.../scripts/build_and_run_demo.sh
.../scripts/verify_demo.sh
```

目录：

```
/home/dev/projects/mockproxyrs-verify/
  .env                 # mode 600；token/identity/admin 密码，未入库
  nacos-data/          # 439 MB（Derby/embedded storage）
  nacos-spring-demo/   # 75 MB（含 target jar）
  m2/                  # 85 MB Maven 缓存
  logs/                # Nacos、A/B、构建、验证日志
  run/                 # mode 600 的运行时 env
```

时间线（NAS 时间）：

| 事件 | 时间 / 耗时 |
| --- | --- |
| Nacos 容器启动 | 01:10:53 |
| Nacos 内部 `Started Nacos` | 01:12:25，86.6s |
| 脚本判定 ready（含改密/建 namespace） | 01:12:30，总计 97s |
| Maven 构建 | 68s（`BUILD SUCCESS`，含依赖下载） |
| b-service 健康 | 77s（应用日志 `Started ... in 70.191s`） |
| a-service 健康 | 87s（应用日志 `Started ... in 78.802s`） |

Nacos 首次启动约 90 秒，脚本等待上限 180 秒；启动慢主要是 JVM/2 vCPU 环境，
不是挂起。

**幂等复跑：** 再次执行 `deploy_nacos.sh` 时，脚本先 graceful stop 旧 Nacos 容器，
保留 `nacos-data/` 和 `.env`，重新启动后直接使用 `.env` 密码登录（没有走默认密码
引导），两个 namespace 均返回 already exists；本次 ready 用时 100s。A/B 进程未
重启，Nacos 恢复后两者自动重新注册（实例列表仍为 healthy）。

## 5. 鉴权验证

使用 NAS 上 `.env` 中的账号密码通过 OpenAPI 登录：

- 登录成功：`tokenTtl=18000`，`globalAdmin=true`，用户名 `nacos`；
- admin 密码已由脚本从镜像默认值改为 `.env` 随机值，默认密码登录返回
  **HTTP 403**；
- 已存在用户 `nacos` 的错误密码登录返回 **HTTP 403**；不存在的用户名返回
  **HTTP 500**（见问题记录，客户端应按无 token 统一处理）；
- 不带 `accessToken` 调用实例 API 返回 **HTTP 403**（`user not found!`）；
- Nacos 启动参数/服务端状态确认 `nacos.core.auth.enabled=true`；
- `NACOS_AUTH_TOKEN`、`NACOS_AUTH_IDENTITY_KEY/VALUE` 由 `.env` 注入，未写入
  仓库；日志扫描未发现 `NACOS_AUTH_TOKEN=` / `NACOS_PASSWORD=` 字面值；
- `.env` 权限 600；`run/*.env` 权限 600。

> 说明：Nacos 对“用户不存在/密码错误/无 token”的错误体可能是
> `user not found!` 或 Spring Security 的 403 JSON；验证时以 HTTP 状态和是否能
> 拿到 token 为准。

## 6. 注册、隔离与调用验证

`verify_demo.sh` 的实测输出（证据文件：
`logs/verify-20261222-013230.log`）：

### 6.1 namespace 与服务列表

- namespace：`public`、`dev-real`、`mock-personal`；
- `dev-real` / `DEFAULT_GROUP`：`{"count":1,"doms":["b-service"]}`；
- `mock-personal` / `MOCK_PERSONAL`：`{"count":1,"doms":["a-service"]}`。

### 6.2 实例

| namespace / group / service | 实例 | 关键字段 |
| --- | --- | --- |
| `dev-real` / `DEFAULT_GROUP` / `b-service` | `192.168.5.8:18080` | `healthy=true`, `enabled=true`, `ephemeral=true`；metadata `source=real-b`、`demo=b-service` |
| `mock-personal` / `MOCK_PERSONAL` / `b-service` | 无 | `hosts=[]`（mockproxy 尚未注册） |
| `mock-personal` / `MOCK_PERSONAL` / `a-service` | `192.168.5.8:8080` | `healthy=true`, `ephemeral=true`；metadata `demo=a-service` |

Nacos 返回的心跳参数（2.x 临时实例）：`instanceHeartBeatInterval=5000`、
`instanceHeartBeatTimeOut=15000`、`ipDeleteTimeout=30000`（毫秒）。实例持续
健康超过 7 分钟，说明心跳保活正常；停止进程后的摘除时间以 15/30 秒参数为准。

### 6.3 调用结果

B 直接调用：

```json
{"source":"real-b","service":"b-service","port":18080,
 "namespace":"dev-real","group":"DEFAULT_GROUP"}
```

HTTP 200（Mac 直接访问 `http://192.168.5.8:18080/hello` 也为 200）。

A 调用 B（mockproxy 未启动，预期隔离）：

```http
GET http://192.168.5.8:8080/call-b
HTTP/1.1 503
```

```json
{"source":"a-service","port":8080,
 "nacosServerAddr":"192.168.5.8:8848",
 "namespace":"mock-personal","group":"MOCK_PERSONAL","ok":false,
 "errorType":"feign.FeignException$ServiceUnavailable",
 "error":"[503] during [GET] to [http://b-service/hello] [BServiceClient#hello()]:
 [Load balancer does not contain an instance for the service b-service]"}
```

A 的注册域确实是 `mock-personal` / `MOCK_PERSONAL`，且该域没有 `b-service`
实例；因此这是个人隔离的预期结果。没有把真实 B 注册进个人域。

## 7. 网络可达性

| 路径 | 结果 |
| --- | --- |
| Mac → NAS Nacos 控制台 `http://192.168.5.8:8848/nacos/` | HTTP 200 |
| Mac → NAS Nacos 登录接口（已知用户错误密码） | HTTP 403，接口可达 |
| Mac → NAS Nacos gRPC `9848` | TCP 连接成功 |
| Mac → B `192.168.5.8:18080/hello` | HTTP 200，`source=real-b` |
| Mac → A `192.168.5.8:8080/call-b` | HTTP 503（预期隔离） |
| NAS 宿主 → Mac `192.168.5.128:18081` | HTTP 200（临时 HTTP 服务） |
| NAS 容器 → Mac `192.168.5.128:18081` | HTTP/1.0 200（临时 HTTP 服务，bridge 网络） |

反向可达性验证时在 Mac 上临时启动 `python3 -m http.server 18081`，验证后已停止；
当前 18081 尚未有 mockproxy 监听。结论：`advertise_ip=192.168.5.128` 在 NAS
宿主和容器网络都可达，满足后续 mockproxy 注册条件。

Demo 服务注册的是 NAS LAN IP（`NACOS_REGISTER_IP=192.168.5.8`），不是 Docker
bridge IP；这是 mockproxy 能从 Mac 访问真实 B 的前提。

## 8. 资源使用

| 容器 | 实测内存（报告时） | 限制 | CPU（idle） |
| --- | --- | --- | --- |
| Nacos | 约 500–526 MiB | 1 GiB | 约 1.6% |
| a-service | 约 190–217 MiB | 384 MiB | 约 3.2% |
| b-service | 约 181–199 MiB | 384 MiB | 约 0.5% |

NAS 总内存 7.6 GiB，报告时 available 约 4.4–4.6 GiB；三容器合计约 900 MiB。
Nacos JVM 参数为 `-Xms256m -Xmx768m -Xmn128m`，容器 `--memory 1g`。

## 9. 兼容性与问题记录

1. **版本兼容：通过。** Spring Boot 2.7.18 + Spring Cloud 2021.0.9 + SCA
   2021.0.6.2 + JDK 8 正常启动；SCA 内置 nacos-client 2.2.0 与 Nacos server
   2.3.0 的登录、注册、发现均可用。没有切换 Boot 3/JDK 17，也没有覆盖
   nacos-client。
2. **首次启动慢：** Nacos 2.3.0 在 2 vCPU 上约 86.6s 完成 Spring 启动，脚本
   readiness 总计 97s（幂等重启约 100s）。Boot 应用在 `--cpus 0.5` 下约
   70–87s 启动；这是资源限制下的正常现象。
3. **健康检查首调慢：** `/actuator/health` 第一次触发 Nacos health indicator
   耗时 12–17s，之后为 0.13–0.29s；不影响 `/hello` 和注册。脚本据此把健康
   等待上限设为 120s。
4. **rootless 绑定目录权限：** 容器 root 映射到 subuid，Nacos 无法写宿主
   `dev` 的 700 目录；脚本仅对 `nacos-data/`、`logs/`、`run/`、`m2/` 等隔离
   目录设 0777，`/home/dev` 仍为 750。
5. **Maven：** Docker Hub 直连不可用，构建镜像从 daocloud 拉取；Maven 使用
   工程内 `settings.xml` 的阿里云 public mirror
   （`https://maven.aliyun.com/repository/public`，`mvn -s`），未改 NAS 全局
   配置。构建成功，耗时 68s。
6. **Nacos 鉴权错误状态不完全统一：** 已存在的 `nacos` 用户输错密码返回
   **403**；不存在的用户名返回 **500**（body `caused: User <name> not found`）。
   mockproxy 不应只把 401/403 当鉴权失败，应按“非 200 或响应中没有 accessToken”
   归类为 `NACOS_AUTH_FAILED`，并保留可读错误；不要依赖错误文案。
7. **未验证项：** mockproxy 自身的登录/token 刷新/`passwordEnv`、未鉴权模式、
   Nacos 重启恢复、实例停止后的自动摘除计时，需要主线程在 mockproxy 就绪后
   或本机回环环境继续验证。NAS 只跑开启鉴权的主路径。

## 10. 清理与复现

```bash
# 停止本项目的 Nacos + A/B（保留数据/日志）
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/stop_stack.sh'

# 重新部署
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/deploy_nacos.sh'
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/build_and_run_demo.sh'
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/verify_demo.sh'
```

构建容器使用 `--rm`，已自动清理；`maven:3.8.6-jdk-8` 镜像（536 MB）和
`m2/` 缓存（85 MB）保留以便复现，如需回收可显式删除该镜像/目录。Nacos 数据
439 MB、demo 目录 75 MB（含 jar）。未删除 NAS 上其他镜像/容器。

## 11. 主线程后续联调

1. 在 Mac 启动 mockproxy，注册 `b-service` 到 NAS Nacos 的
   `mock-personal` / `MOCK_PERSONAL`，监听 18081，
   `advertise_ip=192.168.5.128`，metadata 至少 `mockproxy=true`；
2. 上游发现使用独立连接指向 `dev-real` / `DEFAULT_GROUP` 的 `b-service`，
   排除自身 `ip:port` 与 `mockproxy=true`；
3. 等待约 5s（A 的 LoadBalancer 缓存 TTL）后调用
   `http://192.168.5.8:8080/call-b`，预期从 503 变为 mock 响应；
4. 验证未命中/forward/record 时 mockproxy 能访问真实 B，并产生
   `upstream_address` 事件；
5. 停止 mockproxy，确认实例注销/心跳摘除后 A 回到 503；
6. 用 NAS `.env` 中的凭据配置 mockproxy，禁止把密码/token 写入仓库或日志。

当前环境已保持运行，可直接开始上述联调。

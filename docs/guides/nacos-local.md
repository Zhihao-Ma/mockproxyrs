# Nacos 2.3.0 本地接入与 NAS 隔离验证指南

本文对应 NAC-01~08 / AC-08，描述如何在 NAS 的受限 `dev` 账号下部署开启鉴权的
Nacos 2.3.0、运行 Spring Boot 2.7 A/B 示例，并解释个人 namespace 隔离、
`advertise_ip` 与后续 mockproxy 联调方式。设计依据见
`docs/design/04-nacos.md` §7 与 `docs/requirements/01-m1-desktop-backend-and-nacos.md`。

> 状态：已按 2026-12-22 的 NAS 实测结果整理并通过端到端验证；环境准备证据见
> `docs/verification/nas-env-report.md`，mockproxy 联调结果见
> `docs/verification/nas-nacos-m1.md`（`scripts/nas/verify-nacos.sh` 可复现）。
>
> [!WARNING]
> 该环境在家庭/实验 LAN 上以 HTTP 暴露 Nacos 8848（鉴权开启）和 demo 服务，
> 仅用于 mockproxyrs 的隔离验收。不要接入共享/生产 Nacos，不要在本环境存放
> 真实业务凭据；验证结束用 `stop_stack.sh` 停止，避免长期开放。

## 1. 目标与拓扑

NAS 上只跑隔离验证环境，不接共享/生产 Nacos：

- Nacos 2.3.0 单机，**开启鉴权**，HTTP `8848` + gRPC `9848`；
- `b-service`（真实 B）：Spring Boot 2.7.18，`dev-real` / `DEFAULT_GROUP`，端口
  `18080`，返回 `{"source":"real-b",...}`；
- `a-service`（调用方 A）：Spring Boot 2.7.18 + Feign + LoadBalancer，
  `mock-personal` / `MOCK_PERSONAL`，端口 `8080`，`GET /call-b` 调
  `@FeignClient(name="b-service")`；
- mockproxy 稍后由主线程跑在 Mac，注册 `b-service` 到 `mock-personal` /
  `MOCK_PERSONAL`，监听 `18081`，`advertise_ip=192.168.5.128`；其上游发现指向
  `dev-real` / `DEFAULT_GROUP`。

```mermaid
flowchart LR
  A["a-service\nmock-personal / MOCK_PERSONAL\nNAS 8080"] -->|"Feign + LoadBalancer\nb-service"| M["mockproxy desktop\nMac 18081\nadvertise_ip 192.168.5.128"]
  M -->|"upstream discovery\ndev-real / DEFAULT_GROUP"| B["b-service 真实实例\nNAS 192.168.5.8:18080"]
  A -.->|"注册/发现"| N["Nacos 2.3.0\nNAS 8848 / 9848\n鉴权开启"]
  M -.->|"注册 mock 实例"| N
  B -.->|"注册真实实例"| N
```

当前（mockproxy 尚未就绪）的预期结果是：A 在个人域看不到 B，`/call-b` 返回
`503` / `No instances available for b-service`。这是隔离验收项，不是故障。

## 2. NAS 环境与边界

| 项 | 值 |
| --- | --- |
| NAS 主机 | `mazao-C92`，Ubuntu 22.04，2 vCPU / 7.6 GiB |
| NAS 地址 | `192.168.5.8` |
| Mac 地址 | `192.168.5.128` |
| Docker | rootless Docker 28.1.1，无 sudo；镜像源 `docker.m.daocloud.io` |
| 可用磁盘 | 部署前约 41 GiB，部署后约 39 GiB（`/home/dev` 在根分区） |
| 数据根目录 | `/home/dev/projects/mockproxyrs-verify/` |
| 端口 | Nacos 8848/9848；B 18080；A 8080；mockproxy 18081 |

约束：

- 所有文件、卷、日志、Maven 缓存、构建产物只能放 `/home/dev`；
- 容器必须设内存限制（Nacos 1g、A/B 384m）；
- 不能绑定小于 1024 的端口，不使用 sudo，不碰 NAS 上其他容器；
- Nacos 在 NAS 上必须开启鉴权，不跑未鉴权对外端口；未鉴权模式只在 Mac 回环或
  自动化环境验证。

目录布局：

```
/home/dev/projects/mockproxyrs-verify/
  .env                       # 生成的密码/token，600，禁止入库
  nacos-data/                # Nacos Derby 数据（0777，见 rootless 说明）
  nacos-spring-demo/         # 从 examples/nacos-spring-demo 同步
  scripts/                   # 从 scripts/nas 同步
  run/                       # 运行时 env（600）
  m2/                        # Maven 本地缓存
  logs/                      # Nacos/Boot/构建/验证日志
```

rootless Docker 把容器 root 映射到 subuid，宿主 `dev` 用户无法让容器直接写
`700` 的绑定目录。因此脚本只对上述隔离目录设置 `0777`；`/home/dev` 本身是
`750`，仍是访问边界。不要把该做法扩大到其他目录。

## 3. 部署 Nacos

### 3.1 同步工程

在 Mac 仓库根目录执行：

```bash
scripts/nas/sync_to_nas.sh
```

脚本会把 `examples/nacos-spring-demo/` 和 `scripts/nas/` rsync 到 NAS；不会同步
`.env`，不会删除 NAS 上的数据目录。

### 3.2 启动（幂等）

```bash
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/deploy_nacos.sh'
```

脚本行为：

1. 首次运行生成 `.env`（mode 600），包含：
   - `NACOS_AUTH_TOKEN`（base64 随机 key）、`NACOS_AUTH_IDENTITY_KEY` / `VALUE`；
   - `NACOS_PASSWORD`（随机 admin 密码）；
   - `NACOS_SERVER_ADDR=192.168.5.8:8848`、`NACOS_REGISTER_IP=192.168.5.8`；
2. 只清理带 `mockproxy.verify=nacos` 标签的同名容器；
3. 检查 8848/9848 未被其他服务占用；镜像缺失时自动 `docker pull`；
4. 以 `MODE=standalone`、`NACOS_AUTH_ENABLE=true`、1g 内存、`-Xmx768m` 启动；
5. 等待 readiness，首次用 `nacos/nacos` 登录后把 admin 密码改为 `.env` 中的值；
6. 通过 OpenAPI 幂等创建 `dev-real`、`mock-personal` 两个 namespace。

重复运行会 graceful stop 旧容器并从 `nacos-data/` 恢复；已实测密码、namespace
和 A/B 实例在重启后仍正常（A/B 自动重新注册）。Nacos 2.3.0 在该 NAS 上首次
启动约 **90–100 秒**才 ready；脚本最多等 180 秒，不要因为控制台暂时打不开就
重复启动。

### 3.3 验证鉴权与控制台

Mac 浏览器打开 `http://192.168.5.8:8848/nacos/`，用户名/密码从 NAS 的
`/home/dev/projects/mockproxyrs-verify/.env` 读取（不要贴到聊天/提交）。

```bash
ssh nas-dev 'grep -E "^NACOS_(USERNAME|SERVER_ADDR)=" \
  /home/dev/projects/mockproxyrs-verify/.env'
# 密码单独读取，不要 echo 到共享日志
```

服务端状态（需先登录拿 accessToken）应显示 `"version":"2.3.0"`、
`"auth_enabled":"true"`、`"startup_mode":"standalone"`。

### 3.4 停止/重启

```bash
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/stop_stack.sh'
# 或只重启 Nacos：stop_stack.sh 后重新 deploy_nacos.sh
```

数据保留在 `nacos-data/`；`.env` 与数据必须成对保留，否则 admin 密码会与数据
不匹配。需要完全重置时，显式删除 `nacos-data/` 和 `.env` 后再部署（会丢失
namespace/服务实例）。

## 4. 构建并运行 A/B

```bash
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/build_and_run_demo.sh'
```

- 构建：`maven:3.8.6-jdk-8` 容器，挂载工程和 `m2/`，使用工程内
  `settings.xml` 的阿里云 public mirror；不修改 NAS 全局 Maven；镜像缺失时
  自动拉取；
- 运行：`eclipse-temurin:8-jre` 容器，`-Xmx224m`，容器内存 384m；
- B 先启动，健康后启动 A；日志分别落 `logs/demo-b/`、`logs/demo-a/`；
- 脚本最后打印 B `/hello` 和 A `/call-b` 的当前结果。

排查时：

```bash
ssh nas-dev 'docker logs -f --tail 100 mockproxy-verify-demo-a'
ssh nas-dev 'tail -f /home/dev/projects/mockproxyrs-verify/logs/demo-a/a-service.log'
```

可用环境变量调整：

| 变量 | 默认 | 说明 |
| --- | --- | --- |
| `SKIP_BUILD` | `0` | `1` 时复用已有 jar |
| `NACOS_IMAGE` / `MAVEN_IMAGE` / `JRE_IMAGE` | daocloud 镜像 | 镜像源替换 |
| `BASE_DIR` | `/home/dev/projects/mockproxyrs-verify` | 数据根目录 |

## 5. A/B 配置如何做到“只改配置不改源码”

`application.yml` 中所有环境相关项都是占位符：

```yaml
spring:
  cloud:
    nacos:
      discovery:
        server-addr: ${NACOS_SERVER_ADDR:127.0.0.1:8848}
        namespace: ${NACOS_NAMESPACE:dev-real}
        group: ${NACOS_GROUP:DEFAULT_GROUP}
        username: ${NACOS_USERNAME:nacos}
        password: ${NACOS_PASSWORD:}
        ip: ${NACOS_REGISTER_IP:}
```

| 服务 | namespace | group | 端口 | 注册 IP |
| --- | --- | --- | --- | --- |
| B | `dev-real` | `DEFAULT_GROUP` | 18080 | NAS LAN IP |
| A | `mock-personal` | `MOCK_PERSONAL` | 8080 | NAS LAN IP |

切换环境只需改 `server-addr` / `namespace` / `group` / 凭据；Feign 接口仍为
`@FeignClient(name="b-service")`，业务代码不变。`NACOS_REGISTER_IP` 必须显式
设置为 Nacos 客户端和 mockproxy 能访问的地址；容器默认的 bridge IP 不可用。

> NAC-06 约束：M1 一个 Nacos serviceName 对应一个 MockService/监听端口。
> A/B 示例也遵循一服务一端口，不要复用 `b-service` 端口承载多个 serviceName。

## 6. 隔离基线验证（mockproxy 未启动时的预期状态）

```bash
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/verify_demo.sh'
```

应观察到：

- `dev-real` / `DEFAULT_GROUP` 只有 B 的实例（`192.168.5.8:18080`，
  `healthy=true`）；
- `mock-personal` / `MOCK_PERSONAL` 只有 A（`a-service`），没有 `b-service`；
- `curl http://192.168.5.8:18080/hello` 返回 `source=real-b`；
- `curl -i http://192.168.5.8:8080/call-b` 返回 `503`，错误为
  `No instances available for b-service`（或等价的 LoadBalancer 无实例异常）；
- 无 accessToken 的实例 API 返回 403，错误密码登录失败。

把 `b-service` 强行注册进 `mock-personal` 可以让 A “通”，但这会绕过 mock，
破坏 AC-08 的个人隔离前提，**不要这样做**。

## 7. 个人 namespace 隔离的限制与替代方案

1. **隔离的是发现可见性，不是权限边界**。Nacos 2.3.0 的鉴权默认是全局 admin
   账号；拿到凭据的人/程序仍可查询其他 namespace。个人 namespace 能避免 A 的
   Spring Discovery 意外看到真实 B，但不能替代独立 Nacos、独立账号/网络或生产
   环境 ACL。
2. **A 的个人域里没有真实依赖**。任何 B 之外的依赖（DB、第三方服务）也不会
   因为 mockproxy 自动出现；需要在个人域同样可见，或改用 fixed URL/直连配置。
3. **需要 A 在 mockproxy 不可用时直连真实 B** 时，只能把 A 的 discovery 指向
   `dev-real`，并让 mockproxy 也注册到同一域；此时 A 的 LoadBalancer 会同时看到
   真实 B 和 mockproxy，可能轮询绕过 Mock。共享域混部需要 M3 的 metadata 过滤，
   M1 默认个人域拓扑不提供该能力。
4. **不要用 `public` / `DEFAULT_GROUP` 作为个人域**。mockproxy 注册配置应把
   `public`/空 namespace 或 `DEFAULT_GROUP` 视为共享默认值，按 NAC-04 强警示/
   显式确认；本 NAS 演示使用 `mock-personal` + `MOCK_PERSONAL`。

## 8. mockproxy 联调步骤与已验证结果

Mac 侧（主线程）：

1. 启动 mockproxy，服务 `b-service` 监听 `18081`；
2. 注册连接指向 NAS Nacos：`192.168.5.8:8848`，namespace
   `mock-personal`，group `MOCK_PERSONAL`，service `b-service`，凭据取 NAS `.env`；
3. `advertise_ip=192.168.5.128`（禁止 `0.0.0.0`）；
4. 上游发现使用独立连接：同 Nacos、namespace `dev-real`、group
   `DEFAULT_GROUP`、service `b-service`；排除 `metadata.mockproxy=true` 与自身
   `ip:port`；
5. 确认 NAS 到 Mac 的反向可达：

```bash
# Mac 上 mockproxy 已监听后，在 NAS 上执行
ssh nas-dev 'curl -sS -m 3 -o /dev/null -w "%{http_code}\n" \
  http://192.168.5.128:18081/'
```

若不通，按设计 04 §7.3 采用本机 demo 备选（A/B 跑 Mac，`advertise_ip=127.0.0.1`）
或做端口转发/VPN；不要用不可达的容器 bridge IP。

验证顺序：

1. Nacos `mock-personal` 出现 `b-service` 实例，metadata `mockproxy=true`，IP 为
   `192.168.5.128:18081`；
2. A 的 LoadBalancer 缓存 TTL 已设为 5s，等待约 5s 后 `GET /call-b` 应命中
   mockproxy 并返回 mock 响应（`source=mock`）；
3. 让 mockproxy 未命中规则/forward/record，确认其从 `dev-real` 找到真实 B 并
   转发；mockproxy 事件中应有 `upstream_address`，响应可区分 `real-b`；
4. 停止 mockproxy：正常停止应先注销实例；异常停止则心跳停止后约 15–30 秒被
   摘除，A 回到无实例/503；
5. 运行中修改/停止 mockproxy 服务，确认旧实例注销、新端口/服务名注册，且不会
   留下悬挂实例。

### 8.1 自动化验证（已通过，2026-12-22）

Mac 上执行（脚本从 `nas-dev` 的 `.env` 读取密码进环境变量，不打印、不入库）：

```bash
scripts/nas/verify-nacos.sh
# 等价于：
# cargo test -p mockproxyrs-core --test nas_nacos_e2e -- --ignored --nocapture
```

测试 `nas_nacos_auth_enabled_register_mock_record_and_deregister` 覆盖：
连接鉴权测试 → 注册 `b-service`（metadata `mockproxy=true`）→ A 的 `GET /call-b`
命中 mock（`source=mock-b`）→ 规则切 `record` 后经 `dev-real` 发现真实 B 并返回
`source=real-b`（事件 `upstreamAddress=192.168.5.8:18080`、`isRecording=true`）
→ 上游指向 `mock-personal`（只有 mockproxy 自己）返回 503
`NACOS_NO_UPSTREAM_INSTANCE`（不自循环）→ 停止服务自动注销 → A 回到 503。
输出与逐项结果见 `docs/verification/nas-nacos-m1.md`。

### 8.2 未开启鉴权模式验证

同一套控制层代码还需在 **Nacos 2.3.0 鉴权关闭** 下验证（NAC-01/NAC-07/AC-08）：

- 本地桩 Nacos 单元测试：`core/tests/m1_nacos_mcp.rs`（不登录直接调 OpenAPI、
  注册/心跳/注销、发现排除、token 失效重登等）；
- 本机/回环自动化：`core/tests/local_nacos_noauth_e2e.rs` + `scripts/nas/verify-nacos.sh --local`
  （对 `LOCAL_NACOS_ADDR`，默认 `http://127.0.0.1:8848/nacos`）：创建个人
  namespace → `auth_mode=none` 连接测试 → 注册 → 未鉴权 OpenAPI 查实例 →
  自排除 503 → 停止注销。
  可用 SSH 隧道把远端 auth-off 实例映射到本机回环（本次验证即如此：`ssh -N -L 18848:127.0.0.1:18848 nas-dev`，
  然后 `LOCAL_NACOS_ADDR=http://127.0.0.1:18848/nacos`）。

## 9. 常见问题

### 鉴权/登录

- **控制台 403 / API 401/403**：确认 `NACOS_AUTH_ENABLE=true`，请求带
  `accessToken`；Nacos 2.3.0 的实例 API 不匿名开放。注意 Nacos 对“已知用户
  错误密码”返回 403，对“不存在的用户名”可能返回 500（body
  `caused: User ... not found`）；客户端应按“非 200 或无 accessToken”统一
  判为鉴权失败，而不是只认 401/403。
- **首次部署密码不对**：脚本会先用 `nacos/nacos` 引导登录并改成 `.env` 中的
  随机密码；若手工改过密码，更新 `.env` 或删除数据+`.env` 重置。
- **token 过期**：默认 TTL 18000 秒；mockproxy 的 `username_password` 模式应
  自动重新登录，`access_token` 预配置模式不自动刷新（NAC-07 P1 边界）。
- **不要在日志/导出/聊天中输出 accessToken 或密码**。

### Spring Cloud Alibaba / Boot 兼容

- 基线是 Boot 2.7.18 + Cloud 2021.0.9 + SCA 2021.0.6.2 + JDK 8；SCA 2021.x
  官方适配 Boot 2.6.13，2.7.18 为社区组合。若启动报 `NoSuchMethodError` /
  `ClassNotFoundException`，先记录完整堆栈和版本，再考虑微调 Boot 2.7.x 小版本
  或覆盖 `nacos-client` 2.3.0；**不要切 Boot 3/JDK 17**。
- SCA 内置 nacos-client 2.2.0 连接 Nacos 2.3.0 server 在当前实测中可用；仍应在
  报告中记录实际客户端版本。

### 心跳/实例状态

- Nacos 2.x 临时实例通过 gRPC 长连接心跳；实例刚注册时 `healthy` 可能短暂为
  false，等待 15 秒再看；停止进程后约 30 秒摘除。实测 Nacos 容器重启后，A/B
  无需重启即可重新注册。
- A 的 LoadBalancer 缓存 TTL 在示例中调成 5s，避免 mockproxy 启动后长时间仍拿
  旧空列表；生产默认通常更长，排障时先考虑缓存。

### 端口/网络

- 客户端用 `8848` 登录/OpenAPI，用 `9848` 建 gRPC 连接；只开 8848 会出现注册
  超时/连接失败。`9849` 仅集群用，单机不发布。
- 容器内注册的 IP 默认是 bridge 地址；必须设 `NACOS_REGISTER_IP` 为 NAS LAN IP，
  否则 Mac 上的 mockproxy 无法访问 B。
- NAS 端口被其他服务占用时脚本会拒绝启动，不会杀其他容器。

### 构建/资源

- Docker Hub 直连不通时使用 `docker.m.daocloud.io`；Maven 直连慢时使用工程内
  `settings.xml` 的阿里云 mirror（只影响该次 `mvn -s`）。
- Nacos 1g 上限下 JVM `-Xmx768m` 实测可用（约 500–526 MiB RSS）；若 OOM，先看
  `docker stats` / `logs/nacos/nacos.log`，再调低 `JVM_XMX`，不要去掉内存限制。
- Boot 应用首次触发 `/actuator/health` 时 Nacos health indicator 可能耗时
  12–17s，之后恢复正常；启动脚本的健康等待已留足超时，不要据此判断注册失败。
- rootless 绑定目录写权限问题见 §2。

## 10. 清理

```bash
# 只停止本项目的 Nacos/A/B，保留数据和日志
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/stop_stack.sh'

# 查看残留
ssh nas-dev 'docker ps -a --filter label=mockproxy.verify'
```

完全清空验证数据（不可恢复）：

```bash
ssh nas-dev 'docker rm -f mockproxy-verify-nacos mockproxy-verify-demo-a \
  mockproxy-verify-demo-b 2>/dev/null; rm -rf \
  /home/dev/projects/mockproxyrs-verify/nacos-data \
  /home/dev/projects/mockproxyrs-verify/m2 \
  /home/dev/projects/mockproxyrs-verify/run \
  /home/dev/projects/mockproxyrs-verify/.env'
```

不要删除 `/home/dev` 下其他项目，不要动 NAS 上其他容器。

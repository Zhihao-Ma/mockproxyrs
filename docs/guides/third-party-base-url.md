# 第三方接口接入：通过配置覆盖 Base URL（不改业务源码）

本文说明在 **M1（桌面端）** 里，如何把后端服务（Spring Cloud + Nacos 或纯 Spring Boot）的第三方 HTTP/HTTPS 调用，在 dev/test 环境指向 mockproxyrs 的 Mock 监听地址，实现"不改源码就能挡板"。

Nacos 服务发现方式的接入（mockproxy 注册为实例、调用方零改动）见 [`docs/guides/nacos-local.md`](./nacos-local.md)；两篇配合使用。

## 0. 适用范围与边界（先看这里）

- **支持**：所有 endpoint / base URL 可通过配置（`application-*.yml`、环境变量、启动参数、系统属性、`-D`）改变的 HTTP/HTTPS 客户端：OpenFeign、`RestTemplate`、`WebClient`、`RestClient`、OkHttp/HttpClient 自建客户端、以及绝大多数银行/第三方 SDK 中可配置的 `endpoint`/`gatewayUrl`/`basePath` 等。
- **不支持（M1 明确不做）**：
  - SDK 把域名/证书库写死在代码或 JAR 里、不提供 endpoint 配置的情况；
  - 双向 TLS（mTLS）客户端证书认证（mockproxy 上游 TLS 仅校验或跳过服务端证书，不代持客户端证书）；
  - 非 HTTP 通道（Dubbo、gRPC、WebSocket、自定义 TCP 协议）。
- **前提**：mockproxyrs 桌面应用已启动；在它的某个 MockService 上配置了对应监听端口（例如 `127.0.0.1:18081`）与规则；把业务服务的 base URL 改为 `http://127.0.0.1:18081`。

> 不要把生产配置指向 mockproxy；建议只在 `dev`/`local`/`test` profile 或 CI 环境变量里覆盖。

---

## 1. Spring Boot / Spring Cloud：OpenFeign

### 1.1 只覆盖某个 Feign Client（推荐）

业务接口保持 `@FeignClient(name = "bank-a-client")` 不动，在 `application-dev.yml` 增加：

```yaml
spring:
  cloud:
    openfeign:
      client:
        config:
          bank-a-client:
            url: http://127.0.0.1:18081
            connect-timeout: 2000
            read-timeout: 5000
```

- `url` 指定后，Feign 不再走负载均衡（`lb`），直接请求 mockproxy 的监听地址；Mock 未命中时由 mockproxy 按 MockService 的 `upstream`（fixed URL 或 Nacos 发现）转发到真实地址。
- 生效环境用 `--spring.profiles.active=dev` 或 `SPRING_PROFILES_ACTIVE=dev` 控制。
- **Spring Cloud 旧版本（2021.x / Boot 2.7）** 也支持该写法；某些老版本配置前缀为 `feign.client.config.bank-a-client.url`（SCA/SC 2.2 之前），以实际依赖版本为准，两者都是把该 Client 的 base URL 从 `http://bank-a-client/...` 改为 `http://127.0.0.1:18081`。

### 1.2 全部 Feign Client 走 mockproxy（共享测试环境）

```yaml
feign:
  client:
    config:
      default:
        url: ${MOCKPROXY_BASE_URL:http://127.0.0.1:18081}
```

## 2. `@LoadBalanced` RestTemplate / WebClient

`@LoadBalanced` 的 RestTemplate/WebClient 使用 `http://service-name/path`，默认走 Spring Cloud LoadBalancer + 服务发现。M1 有两条路：

### 2.1 改为直连 base URL（本地单服务，最省事）

只在 dev profile 的 `@Configuration` 里换成普通 `RestTemplate`/`WebClient` 并指定 base URL，或用占位符：

```java
@Bean
@Profile("!dev") // 非 dev 才启用负载均衡版本
@LoadBalanced
RestTemplate loadBalancedRestTemplate() { return new RestTemplate(); }

@Bean
@Profile("dev")
RestTemplate directRestTemplate(RestTemplateBuilder builder,
                                @Value("${mockproxy.base-url:http://127.0.0.1:18081}") String baseUrl) {
    return builder.rootUri(baseUrl).build(); // 业务代码仍用 "/bank/xxx"
}
```

WebClient：

```java
@Bean
@Profile("dev")
WebClient mockWebClient(@Value("${mockproxy.base-url:http://127.0.0.1:18081}") String baseUrl) {
    return WebClient.builder().baseUrl(baseUrl).build();
}
```

> 业务代码用相对路径（`/bank/xxx`）才能只改 base URL；若业务代码里写死了 `http://bank-a/...`，需要改用 Nacos 实例注册方式（见 `nacos-local.md`）或改代码为常量/配置。

### 2.2 保留 LoadBalancer 但改指向（Nacos 方式）

把 mockproxy 注册进 Nacos 的隔离 namespace/group（metadata `mockproxy=true`），业务方保持 `@LoadBalanced` 零改动；见 [`nacos-local.md`](./nacos-local.md)。

## 3. 自建 HTTP 客户端（OkHttp / Apache HttpClient / Spring `RestClient`）

用一个配置项收口 base URL，例如：

```yaml
bank:
  endpoint: ${BANK_ENDPOINT:http://127.0.0.1:18081}   # dev 默认指向 mockproxy，生产由环境变量注入真实地址
```

```java
OkHttpClient client = new OkHttpClient.Builder().build();
HttpUrl url = HttpUrl.parse(bankEndpoint + "/transfer"); // 业务路径拼接
```

`application-local.yml`（或 IDE 运行配置的环境变量）把它设为 `http://127.0.0.1:18081` 即可。测试/CI 中用环境变量覆盖，无需改代码。

## 4. 常见银行/第三方 SDK 的可配置入口

大多数 SDK 允许在初始化时传入 endpoint / gateway，示例（以各 SDK 文档为准）：

| 类型 | 常见配置点 | 本地覆盖方式 |
|---|---|---|
| 支付/银行 SDK | `BankClientConfig.setGatewayUrl(...)`、`init(endpoint, ...)`、`payment.base-url` | 用配置项或 bean 里读取 `bank.endpoint`，dev 值指向 mockproxy |
| 短信/邮件/对象存储 SDK | `endpoint` / `region` + `baseUrl` | 同上 |
| 老式 SDK 只认系统属性 | `System.getProperty("xxx.endpoint")` | 启动参数 `-Dxxx.endpoint=http://127.0.0.1:18081` |
| SDK 硬编码域名、无法配置 | 无 | **不在 M1 范围**：可尝试在测试机把该域名 host 指向 mockproxy 端口（hosts + mockproxy 监听 80/443 需要权限），或用 Nacos 注册方式；建议推动改用可配置 endpoint |

**关键检查**：SDK 发出的 Host/SNI/证书校验是否受改 endpoint 影响；mockproxy 的监听是 HTTP（`http://`），若 SDK 强制 HTTPS，请确认其允许自定义协议/关闭 TLS，否则不在 M1 支持范围。

## 5. 前端开发（Vite）

```ts
// vite.config.ts
export default defineConfig({
  server: {
    proxy: {
      "/api": {
        target: process.env.VITE_API_BASE_URL ?? "http://127.0.0.1:18081",
        changeOrigin: true,
      },
    },
  },
});
```

或让 axios 的 `baseURL` 读取 `import.meta.env.VITE_API_BASE_URL`（`web/.env.development` 中设为 `http://127.0.0.1:18081`）。M1 前端改动只影响本地开发，不改变生产构建。

## 6. 验证步骤（照着做一遍）

1. 启动 mockproxyrs 桌面应用，创建 MockService：`listenAddr=127.0.0.1:18081`、`upstream=fixed(真实服务地址)`（或 Nacos 上游），启动服务。
2. 在规则页为 `bank-a-client` 的接口添加 Mock 规则（`mode=mock`），再用 `mode=record` 录制一次真实响应。
3. 业务服务加 `--spring.profiles.active=dev`，`application-dev.yml` 里按 §1.1 配 `url: http://127.0.0.1:18081`。
4. 调业务接口：命中规则返回 Mock；未命中规则且 `mode=record` 时转发真实服务并记录（网络监控页可见事件与上游地址）。
5. 把规则改成 `mode=mock` 并把录制结果转为响应/变体，停掉真实上游后再调，仍返回同样状态/头/体（GBK、二进制、重复头都保留）。
6. 验证完成后把 `application-dev.yml` 的覆盖或 `SPRING_PROFILES_ACTIVE` 去掉即可，无代码遗留。

## 7. 常见问题

- **为什么 Mock 服务不直接指向所有流量？** mockproxy 按 MockService 的 `listenAddr` 分端口，一个服务一个端口（NAC-06）；上游是否转发由服务配置和规则 `mode` 决定。
- **和 `forward_and_record` 的区别**：M1 已移除 `forward_and_record`，改为显式 `mode: mock | forward | record`；`record` 返回真实响应并保存录制结果，供事件列表一键转规则。
- **未命中规则时返回什么？** 配置了上游则透传；没有上游返回 404 `NO_ROUTE` 结构化错误并记录事件（不会静默 200）。
- **上游异常**：不可达 502 `UPSTREAM_UNREACHABLE`、读超时 504 `UPSTREAM_TIMEOUT`、Nacos 无实例 503 `NACOS_NO_UPSTREAM_INSTANCE`，事件中可查。

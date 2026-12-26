# Nacos 2.3.0 Spring Boot demo (A/B)

Minimal two-service project used by the NAS verification for mockproxyrs. It is
not production code; it exists to prove:

- `b-service` registers as a **real** instance in `dev-real` / `DEFAULT_GROUP`
  on Nacos 2.3.0 and serves `GET /hello` on port `18080`.
- `a-service` registers in `mock-personal` / `MOCK_PERSONAL`, calls
  `b-service` through a plain `@FeignClient` on port `8080`, and therefore sees
  **no instances** until mockproxy registers `b-service` in that personal
  namespace. This is the expected isolation result, not a bug.

No business source change is needed to switch environments: everything is
read from `application.yml` placeholders and environment variables.

## Version baseline

| Component | Version |
| --- | --- |
| JDK | 8 |
| Spring Boot | 2.7.18 |
| Spring Cloud | 2021.0.9 |
| Spring Cloud Alibaba | 2021.0.6.2 |
| Nacos server | 2.3.0 (SCA embeds nacos-client 2.2.0) |

## Configuration

| Variable | b-service | a-service |
| --- | --- | --- |
| `SERVER_PORT` | `18080` | `8080` |
| `NACOS_SERVER_ADDR` | `192.168.5.8:8848` | same |
| `NACOS_REGISTER_IP` | `192.168.5.8` | same |
| `NACOS_NAMESPACE` | `dev-real` | `mock-personal` |
| `NACOS_GROUP` | `DEFAULT_GROUP` | `MOCK_PERSONAL` |
| `NACOS_USERNAME` / `NACOS_PASSWORD` | from NAS `.env` | same |

The `NACOS_REGISTER_IP` must be an address the Nacos clients/mockproxy can
reach. Containers otherwise register their bridge IP, which is useless outside
the Docker network; the scripts therefore set it to the NAS LAN IP.

## Endpoints

- `b-service`: `GET /hello` -> `{"source":"real-b",...}`;
  `GET /actuator/health`.
- `a-service`: `GET /call-b` -> `200` with `{"source":"a-service","b":...}`
  when an instance is discoverable, `503` with the root Feign/LoadBalancer
  error otherwise; `GET /actuator/health`.

## Build/run

The supported path is the NAS script (Maven + JDK8 build container, JRE8
runtime container), because the NAS has no host Java/Maven:

```bash
# on the Mac, from the repository root
scripts/nas/sync_to_nas.sh
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/deploy_nacos.sh'
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/build_and_run_demo.sh'
ssh nas-dev '/home/dev/projects/mockproxyrs-verify/scripts/verify_demo.sh'
```

`settings.xml` points Maven at the Aliyun public mirror and is passed explicitly
with `-s`; it does not change NAS-global Maven configuration. To build manually:

```bash
# On the NAS, with the project synced to the verify directory:
VERIFY=/home/dev/projects/mockproxyrs-verify
docker run --rm -v "$VERIFY/nacos-spring-demo":/workspace \
  -v "$VERIFY/m2":/root/.m2 -w /workspace \
  docker.m.daocloud.io/library/maven:3.8.6-jdk-8 \
  mvn -B -s settings.xml -DskipTests package
```

See `docs/guides/nacos-local.md` for the full NAS walkthrough, namespace
isolation limits and mockproxy hand-off steps.

#!/usr/bin/env bash
#
# Build the Spring Boot 2.7/JDK8 demo with a Maven container and run
# b-service (dev-real) and a-service (mock-personal). Run this ON THE NAS.
#
# All build caches, jars, logs and containers stay below
# /home/dev/projects/mockproxyrs-verify. Credentials are read from .env and
# written to mode-600 runtime env files; they are never printed.
set -euo pipefail

BASE_DIR="${BASE_DIR:-/home/dev/projects/mockproxyrs-verify}"
ENV_FILE="$BASE_DIR/.env"
DEMO_DIR="${DEMO_DIR:-$BASE_DIR/nacos-spring-demo}"
LOG_DIR="$BASE_DIR/logs"
RUN_DIR="$BASE_DIR/run"
M2_DIR="$BASE_DIR/m2"
MAVEN_IMAGE="${MAVEN_IMAGE:-docker.m.daocloud.io/library/maven:3.8.6-jdk-8}"
JRE_IMAGE="${JRE_IMAGE:-docker.m.daocloud.io/library/eclipse-temurin:8-jre}"
A_NAME="mockproxy-verify-demo-a"
B_NAME="mockproxy-verify-demo-b"
BUILD_NAME="mockproxy-verify-maven"

log() { printf '[%s] %s\n' "$(date '+%H:%M:%S')" "$*"; }
die() { log "ERROR: $*" >&2; exit 1; }

mkdir -p "$LOG_DIR" "$RUN_DIR" "$M2_DIR"
exec > >(tee -a "$LOG_DIR/build-and-run-demo.log") 2>&1

[ -f "$ENV_FILE" ] || die "missing $ENV_FILE; run scripts/nas/deploy_nacos.sh first"
[ -f "$DEMO_DIR/pom.xml" ] || die "missing demo sources in $DEMO_DIR; run scripts/nas/sync_to_nas.sh from the Mac"

env_get() { sed -n "s/^$1=//p" "$ENV_FILE" | tail -n 1; }
NACOS_SERVER_ADDR="$(env_get NACOS_SERVER_ADDR)"
NACOS_REGISTER_IP="$(env_get NACOS_REGISTER_IP)"
NACOS_USERNAME="$(env_get NACOS_USERNAME)"
NACOS_PASSWORD="$(env_get NACOS_PASSWORD)"
[ -n "$NACOS_SERVER_ADDR" ] || die "NACOS_SERVER_ADDR missing from $ENV_FILE"
[ -n "$NACOS_PASSWORD" ] || die "NACOS_PASSWORD missing from $ENV_FILE"

port_in_use() { ss -H -ltn "sport = :$1" 2>/dev/null | grep -q .; }
remove_managed_container() {
  local name="$1" expected="$2"
  if docker inspect "$name" >/dev/null 2>&1; then
    local label
    label="$(docker inspect -f '{{ index .Config.Labels "mockproxy.verify" }}' "$name" 2>/dev/null || true)"
    if [ "$label" = "$expected" ]; then
      log "stopping previous container $name"
      docker stop -t 20 "$name" >/dev/null 2>&1 || true
      docker rm -f "$name" >/dev/null
    else
      die "container $name exists but is not managed by this project (mockproxy.verify=$label)"
    fi
  fi
}

# Rootless Docker containers write build output as a subuid. The synced demo
# tree and caches are isolated below /home/dev (mode 750); make them writable
# by the container mapping without touching anything outside the verify root.
chmod -R a+rwX "$DEMO_DIR"
chmod 0777 "$M2_DIR" "$RUN_DIR" "$LOG_DIR"

if [ "${SKIP_BUILD:-0}" != "1" ]; then
  if ! docker image inspect "$MAVEN_IMAGE" >/dev/null 2>&1; then
    log "image $MAVEN_IMAGE is missing; pulling it"
    docker pull "$MAVEN_IMAGE" || die "failed to pull $MAVEN_IMAGE"
  fi
  if docker inspect "$BUILD_NAME" >/dev/null 2>&1; then
    label="$(docker inspect -f '{{ index .Config.Labels "mockproxy.verify" }}' "$BUILD_NAME" 2>/dev/null || true)"
    if [ "$label" = build ]; then
      docker rm -f "$BUILD_NAME" >/dev/null
    else
      die "container $BUILD_NAME exists but is not managed by this project (mockproxy.verify=$label)"
    fi
  fi
  log "building with $MAVEN_IMAGE (Aliyun mirror, JDK 8)"
  BUILD_START="$(date +%s)"
  docker run --rm --name "$BUILD_NAME" --label mockproxy.verify=build \
    --memory 1536m --memory-swap 1536m --cpus 1.5 --pids-limit 512 \
    -v "$DEMO_DIR:/workspace" \
    -v "$M2_DIR:/root/.m2" \
    -w /workspace \
    "$MAVEN_IMAGE" \
    mvn -B -ntp -s settings.xml -DskipTests clean package
  log "build finished in $(( $(date +%s) - BUILD_START ))s"
else
  log "SKIP_BUILD=1; reusing existing jars"
fi

A_JAR="$DEMO_DIR/a-service/target/a-service-1.0.0.jar"
B_JAR="$DEMO_DIR/b-service/target/b-service-1.0.0.jar"
[ -f "$A_JAR" ] || die "missing $A_JAR"
[ -f "$B_JAR" ] || die "missing $B_JAR"

remove_managed_container "$A_NAME" demo-a
remove_managed_container "$B_NAME" demo-b
for port in 8080 18080; do
  port_in_use "$port" && die "port $port is already in use by another service"
done

if ! docker image inspect "$JRE_IMAGE" >/dev/null 2>&1; then
  log "image $JRE_IMAGE is missing; pulling it"
  docker pull "$JRE_IMAGE" || die "failed to pull $JRE_IMAGE"
fi

write_env_file() {
  local dest="$1" port="$2" namespace="$3" group="$4" service="$5"
  umask 077
  cat > "$dest" <<EOF
SERVER_PORT=$port
NACOS_SERVER_ADDR=$NACOS_SERVER_ADDR
NACOS_REGISTER_IP=$NACOS_REGISTER_IP
NACOS_NAMESPACE=$namespace
NACOS_GROUP=$group
NACOS_USERNAME=$NACOS_USERNAME
NACOS_PASSWORD=$NACOS_PASSWORD
JAVA_TOOL_OPTIONS=-Xms128m -Xmx224m -XX:MaxMetaspaceSize=96m -XX:ReservedCodeCacheSize=32m
LOG_FILE=/app/logs/$service.log
EOF
  chmod 600 "$dest"
}

write_env_file "$RUN_DIR/b-service.env" 18080 dev-real DEFAULT_GROUP b-service
write_env_file "$RUN_DIR/a-service.env" 8080 mock-personal MOCK_PERSONAL a-service

mkdir -p "$LOG_DIR/demo-a" "$LOG_DIR/demo-b"
chmod 0777 "$LOG_DIR/demo-a" "$LOG_DIR/demo-b"

start_service() {
  local name="$1" label="$2" port="$3" jar="$4" envfile="$5" logdir="$6"
  docker run -d \
    --name "$name" \
    --label "mockproxy.verify=$label" \
    --restart unless-stopped \
    --memory 384m --memory-swap 384m --cpus 0.5 --pids-limit 256 \
    --log-driver json-file --log-opt max-size=20m --log-opt max-file=3 \
    -p "$port:$port" \
    --env-file "$envfile" \
    -v "$jar:/app/app.jar:ro" \
    -v "$logdir:/app/logs" \
    "$JRE_IMAGE" \
    java -jar /app/app.jar >/dev/null
  log "started $name on port $port (memory 384m)"
}

wait_health() {
  local name="$1" port="$2"
  for _ in $(seq 1 90); do
    if ! docker inspect -f '{{.State.Running}}' "$name" 2>/dev/null | grep -q true; then
      docker logs --tail 100 "$name" 2>&1 || true
      die "$name exited during startup"
    fi
    # The first Nacos health indicator call can take ~15s on this NAS.
    if curl -fsS -m 20 "http://127.0.0.1:$port/actuator/health" 2>/dev/null | grep -q '"status":"UP"'; then
      log "$name health UP"
      return 0
    fi
    sleep 2
  done
  docker logs --tail 120 "$name" 2>&1 || true
  die "$name did not become healthy"
}

B_START="$(date +%s)"
start_service "$B_NAME" demo-b 18080 "$B_JAR" "$RUN_DIR/b-service.env" "$LOG_DIR/demo-b"
wait_health "$B_NAME" 18080
log "b-service ready in $(( $(date +%s) - B_START ))s"

A_START="$(date +%s)"
start_service "$A_NAME" demo-a 8080 "$A_JAR" "$RUN_DIR/a-service.env" "$LOG_DIR/demo-a"
wait_health "$A_NAME" 8080
log "a-service ready in $(( $(date +%s) - A_START ))s"

log "b-service /hello:"
curl -sS -m 5 "http://127.0.0.1:18080/hello" || true
printf '\n'
log "a-service /call-b (503/no-instance is the expected isolated result):"
A_CODE="$(curl -sS -m 10 -o "$LOG_DIR/a-call-b.json" -w '%{http_code}' "http://127.0.0.1:8080/call-b" || true)"
log "HTTP $A_CODE"
cat "$LOG_DIR/a-call-b.json" 2>/dev/null || true
printf '\n'

log "containers:"
docker ps --filter label=mockproxy.verify --format 'table {{.Names}}\t{{.Status}}\t{{.Ports}}'
log "memory:"
docker stats --no-stream --format 'table {{.Name}}\t{{.MemUsage}}\t{{.MemPerc}}' "$A_NAME" "$B_NAME"
log "next: scripts/nas/verify_demo.sh; NAS keeps both services running"

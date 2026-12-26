#!/usr/bin/env bash
#
# Deploy the isolated Nacos 2.3.0 instance used by the mockproxyrs NAS checks.
# Run this ON THE NAS (the file is copied there by scripts/nas/sync_to_nas.sh).
#
# - data/logs live below /home/dev/projects/mockproxyrs-verify
# - auth is always enabled; credentials are generated into .env on first run
# - only containers labelled mockproxy.verify=nacos are removed
# - ports 8848/9848 are checked before start; memory is capped at 1g
set -euo pipefail

BASE_DIR="${BASE_DIR:-/home/dev/projects/mockproxyrs-verify}"
ENV_FILE="$BASE_DIR/.env"
LOG_DIR="$BASE_DIR/logs"
DATA_DIR="$BASE_DIR/nacos-data"
NAME="mockproxy-verify-nacos"
LABEL="nacos"
IMAGE="${NACOS_IMAGE:-docker.m.daocloud.io/nacos/nacos-server:v2.3.0}"
LOCAL_URL="http://127.0.0.1:8848"

log() { printf '[%s] %s\n' "$(date '+%H:%M:%S')" "$*"; }
die() { log "ERROR: $*" >&2; exit 1; }

mkdir -p "$BASE_DIR" "$LOG_DIR" "$DATA_DIR"
exec > >(tee -a "$LOG_DIR/deploy-nacos.log") 2>&1

env_get() {
  [ -f "$ENV_FILE" ] || return 0
  sed -n "s/^$1=//p" "$ENV_FILE" | tail -n 1
}

ensure_env() {
  local key="$1" value="$2"
  if [ -z "$(env_get "$key")" ]; then
    if [ -s "$ENV_FILE" ] && [ -n "$(tail -c 1 "$ENV_FILE")" ]; then
      printf '\n' >> "$ENV_FILE"
    fi
    printf '%s=%s\n' "$key" "$value" >> "$ENV_FILE"
    log "generated $key in $ENV_FILE"
  fi
}

nas_ip() {
  ip route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i <= NF; i++) if ($i == "src") { print $(i + 1); exit }}'
}

if [ ! -f "$ENV_FILE" ]; then
  umask 077
  : > "$ENV_FILE"
  log "created $ENV_FILE (mode 600)"
fi
chmod 600 "$ENV_FILE"

DETECTED_IP="$(nas_ip)"
[ -n "$DETECTED_IP" ] || DETECTED_IP="$(hostname -I | awk '{print $1}')"
ensure_env "NACOS_IMAGE" "$IMAGE"
ensure_env "NACOS_SERVER_ADDR" "$DETECTED_IP:8848"
ensure_env "NACOS_REGISTER_IP" "$DETECTED_IP"
ensure_env "NACOS_USERNAME" "nacos"
ensure_env "NACOS_PASSWORD" "$(openssl rand -hex 16)"
ensure_env "NACOS_AUTH_TOKEN" "$(openssl rand -base64 32 | tr -d '\n')"
ensure_env "NACOS_AUTH_IDENTITY_KEY" "$(openssl rand -hex 8)"
ensure_env "NACOS_AUTH_IDENTITY_VALUE" "$(openssl rand -hex 16)"

NACOS_SERVER_ADDR="$(env_get NACOS_SERVER_ADDR)"
NACOS_REGISTER_IP="$(env_get NACOS_REGISTER_IP)"
NACOS_USERNAME="$(env_get NACOS_USERNAME)"
NACOS_PASSWORD="$(env_get NACOS_PASSWORD)"
NACOS_AUTH_TOKEN="$(env_get NACOS_AUTH_TOKEN)"
NACOS_AUTH_IDENTITY_KEY="$(env_get NACOS_AUTH_IDENTITY_KEY)"
NACOS_AUTH_IDENTITY_VALUE="$(env_get NACOS_AUTH_IDENTITY_VALUE)"
IMAGE="$(env_get NACOS_IMAGE)"

# Rootless Docker maps container root to a subuid, so bind mounts must be
# writable by that mapping. /home/dev itself is mode 750 and remains the
# boundary; only these isolated data/log directories are 0777.
chmod 0777 "$DATA_DIR" "$LOG_DIR"
mkdir -p "$LOG_DIR/nacos"
chmod 0777 "$LOG_DIR/nacos"

remove_managed_container() {
  local name="$1" expected="$2"
  if docker inspect "$name" >/dev/null 2>&1; then
    local label
    label="$(docker inspect -f '{{ index .Config.Labels "mockproxy.verify" }}' "$name" 2>/dev/null || true)"
    if [ "$label" = "$expected" ]; then
      log "stopping previous container $name"
      docker stop -t 30 "$name" >/dev/null 2>&1 || true
      docker rm -f "$name" >/dev/null
    else
      die "container $name already exists but is not managed by this project (mockproxy.verify=$label)"
    fi
  fi
}

port_in_use() {
  ss -H -ltn "sport = :$1" 2>/dev/null | grep -q .
}

remove_managed_container "$NAME" "$LABEL"
for port in 8848 9848; do
  if port_in_use "$port"; then
    die "port $port is already in use by another service; refusing to start Nacos"
  fi
done

if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  log "image $IMAGE is missing; pulling it"
  docker pull "$IMAGE" || die "failed to pull $IMAGE"
fi

log "starting Nacos 2.3.0 ($IMAGE)"
START_EPOCH="$(date +%s)"
docker run -d \
  --name "$NAME" \
  --label "mockproxy.verify=$LABEL" \
  --restart unless-stopped \
  --memory 1g --memory-swap 1g --cpus 1.0 --pids-limit 512 \
  --log-driver json-file --log-opt max-size=20m --log-opt max-file=3 \
  -e MODE=standalone \
  -e NACOS_AUTH_ENABLE=true \
  -e "NACOS_AUTH_TOKEN=$NACOS_AUTH_TOKEN" \
  -e "NACOS_AUTH_IDENTITY_KEY=$NACOS_AUTH_IDENTITY_KEY" \
  -e "NACOS_AUTH_IDENTITY_VALUE=$NACOS_AUTH_IDENTITY_VALUE" \
  -e JVM_XMS=256m -e JVM_XMX=768m -e JVM_XMN=128m \
  -p 8848:8848 -p 9848:9848 \
  -v "$DATA_DIR:/home/nacos/data" \
  -v "$LOG_DIR/nacos:/home/nacos/logs" \
  "$IMAGE" >/dev/null

log "waiting for Nacos readiness (up to 180s)"
READY=0
for _ in $(seq 1 90); do
  if ! docker inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null | grep -q true; then
    docker logs --tail 80 "$NAME" 2>&1 || true
    die "Nacos container exited during startup"
  fi
  if curl -fsS -m 2 "$LOCAL_URL/nacos/v1/console/health/readiness" >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 2
done
[ "$READY" = 1 ] || { docker logs --tail 120 "$NAME" 2>&1 || true; die "Nacos did not become ready"; }

login_token() {
  local password="$1" tmp token
  tmp="$(mktemp "$LOG_DIR/.login.XXXXXX")"
  curl -sS -m 5 -o "$tmp" -X POST "$LOCAL_URL/nacos/v1/auth/login" \
    --data-urlencode "username=$NACOS_USERNAME" \
    --data-urlencode "password=$password" >/dev/null || true
  token="$(sed -n 's/.*"accessToken":"\([^"]*\)".*/\1/p' "$tmp" | head -n 1)"
  rm -f "$tmp"
  if [ -n "$token" ]; then
    printf '%s' "$token"
  fi
}

TOKEN="$(login_token "$NACOS_PASSWORD")"
if [ -z "$TOKEN" ]; then
  log "configured password rejected; trying bootstrap admin password nacos/nacos"
  BOOTSTRAP_TOKEN="$(login_token nacos)"
  [ -n "$BOOTSTRAP_TOKEN" ] || die "cannot log in with NACOS_PASSWORD or bootstrap nacos/nacos"
  CHANGE_CODE="$(curl -sS -m 5 -o /dev/null -w '%{http_code}' -X PUT "$LOCAL_URL/nacos/v1/auth/users" \
    --data-urlencode "username=$NACOS_USERNAME" \
    --data-urlencode "newPassword=$NACOS_PASSWORD" \
    --data-urlencode "accessToken=$BOOTSTRAP_TOKEN" || true)"
  [ "$CHANGE_CODE" = 200 ] || die "failed to set the admin password (HTTP $CHANGE_CODE)"
  TOKEN="$(login_token "$NACOS_PASSWORD")"
  [ -n "$TOKEN" ] || die "admin password change did not take effect"
  log "admin password set from .env"
fi

namespace_exists() {
  local ns="$1" body
  body="$(curl -sS -m 5 --get "$LOCAL_URL/nacos/v1/console/namespaces" --data-urlencode "accessToken=$TOKEN")"
  printf '%s' "$body" | grep -q "\"namespace\":\"$ns\""
}

create_namespace() {
  local ns="$1" desc="$2" code
  if namespace_exists "$ns"; then
    log "namespace $ns already exists"
    return 0
  fi
  code="$(curl -sS -m 5 -o /dev/null -w '%{http_code}' -X POST "$LOCAL_URL/nacos/v1/console/namespaces" \
    --data-urlencode "customNamespaceId=$ns" \
    --data-urlencode "namespaceName=$ns" \
    --data-urlencode "namespaceDesc=$desc" \
    --data-urlencode "accessToken=$TOKEN" || true)"
  case "$code" in
    200|201) ;;
    *) die "creating namespace $ns failed (HTTP $code)" ;;
  esac
  namespace_exists "$ns" || die "namespace $ns is not visible after creation"
  log "namespace $ns created"
}

create_namespace "dev-real" "Real backend services for mockproxy NAS verification"
create_namespace "mock-personal" "Personal mock/mockproxy instances"

SERVER_STATE="$(curl -sS -m 5 --get "$LOCAL_URL/nacos/v1/console/server/state" --data-urlencode "accessToken=$TOKEN" || true)"
ELAPSED=$(( $(date +%s) - START_EPOCH ))

log "Nacos ready in ${ELAPSED}s"
log "container: $NAME (memory 1g, JVM -Xmx768m)"
log "ports: 8848/9848; data: $DATA_DIR; logs: $LOG_DIR/nacos"
log "namespaces: dev-real (DEFAULT_GROUP), mock-personal (MOCK_PERSONAL)"
log "credentials: $ENV_FILE (mode 600, not printed)"
log "server state: ${SERVER_STATE:-unavailable}"

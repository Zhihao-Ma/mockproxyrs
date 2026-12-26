#!/usr/bin/env bash
#
# Read-only verification of the NAS Nacos/demo state. Writes a timestamped
# evidence log under logs/ and never prints the password or access token.
# Run this ON THE NAS after deploy_nacos.sh and build_and_run_demo.sh.
set -euo pipefail

BASE_DIR="${BASE_DIR:-/home/dev/projects/mockproxyrs-verify}"
ENV_FILE="$BASE_DIR/.env"
LOG_DIR="$BASE_DIR/logs"
LOCAL_URL="http://127.0.0.1:8848"
STAMP="$(date '+%Y%m%d-%H%M%S')"
OUT="$LOG_DIR/verify-$STAMP.log"

log() { printf '[%s] %s\n' "$(date '+%H:%M:%S')" "$*"; }
die() { log "ERROR: $*" >&2; exit 1; }
mkdir -p "$LOG_DIR"
exec > >(tee "$OUT") 2>&1

[ -f "$ENV_FILE" ] || die "missing $ENV_FILE"
env_get() { sed -n "s/^$1=//p" "$ENV_FILE" | tail -n 1; }
NACOS_USERNAME="$(env_get NACOS_USERNAME)"
NACOS_PASSWORD="$(env_get NACOS_PASSWORD)"

login_token() {
  local password="$1" tmp token
  tmp="$(mktemp "$LOG_DIR/.login.XXXXXX")"
  curl -sS -m 5 -o "$tmp" -X POST "$LOCAL_URL/nacos/v1/auth/login" \
    --data-urlencode "username=$NACOS_USERNAME" \
    --data-urlencode "password=$password" >/dev/null || true
  token="$(sed -n 's/.*"accessToken":"\([^"]*\)".*/\1/p' "$tmp" | head -n 1)"
  rm -f "$tmp"
  printf '%s' "$token"
}

TOKEN="$(login_token "$NACOS_PASSWORD")"
[ -n "$TOKEN" ] || die "cannot log in to Nacos with credentials from $ENV_FILE"

get() { curl -sS -m 5 --get "$1" --data-urlencode "accessToken=$TOKEN"; }

log "Nacos server state"
get "$LOCAL_URL/nacos/v1/console/server/state"
printf '\n'
log "namespaces"
get "$LOCAL_URL/nacos/v1/console/namespaces"
printf '\n'

for pair in "dev-real:DEFAULT_GROUP" "mock-personal:MOCK_PERSONAL"; do
  ns="${pair%%:*}"; group="${pair#*:}"
  log "services: namespace=$ns group=$group"
  get "$LOCAL_URL/nacos/v1/ns/service/list?namespaceId=$ns&groupName=$group&pageNo=1&pageSize=50"
  printf '\n'
done

for pair in "dev-real:DEFAULT_GROUP:b-service" "mock-personal:MOCK_PERSONAL:b-service" "mock-personal:MOCK_PERSONAL:a-service"; do
  ns="${pair%%:*}"; rest="${pair#*:}"; group="${rest%%:*}"; service="${rest##*:}"
  log "instances: namespace=$ns group=$group service=$service"
  get "$LOCAL_URL/nacos/v1/ns/instance/list?serviceName=$service&groupName=$group&namespaceId=$ns"
  printf '\n'
done

log "auth negative check: API without accessToken"
NOAUTH_CODE="$(curl -sS -m 5 -o "$LOG_DIR/noauth.json" -w '%{http_code}' --get "$LOCAL_URL/nacos/v1/ns/instance/list" --data-urlencode "serviceName=b-service" --data-urlencode "groupName=DEFAULT_GROUP" --data-urlencode "namespaceId=dev-real" || true)"
log "HTTP $NOAUTH_CODE (expect 403 when auth is enabled)"
cat "$LOG_DIR/noauth.json" 2>/dev/null || true
printf '\n'

log "auth negative check: wrong password"
WRONG_CODE="$(curl -sS -m 5 -o "$LOG_DIR/wrong-password.json" -w '%{http_code}' -X POST "$LOCAL_URL/nacos/v1/auth/login" --data-urlencode "username=$NACOS_USERNAME" --data-urlencode "password=definitely-wrong" || true)"
log "HTTP $WRONG_CODE (expect 401/403 for an existing user)"
cat "$LOG_DIR/wrong-password.json" 2>/dev/null || true
printf '\n'

log "auth negative check: unknown username"
UNKNOWN_CODE="$(curl -sS -m 5 -o "$LOG_DIR/unknown-user.json" -w '%{http_code}' -X POST "$LOCAL_URL/nacos/v1/auth/login" --data-urlencode "username=mockproxy-probe-missing" --data-urlencode "password=whatever" || true)"
log "HTTP $UNKNOWN_CODE (Nacos 2.3.0 may return 500 for an unknown user; any non-200 is a failure)"
cat "$LOG_DIR/unknown-user.json" 2>/dev/null || true
printf '\n'

log "b-service direct call"
B_CODE="$(curl -sS -m 5 -o "$LOG_DIR/verify-b-hello.json" -w '%{http_code}' "http://127.0.0.1:18080/hello" || true)"
log "HTTP $B_CODE"
cat "$LOG_DIR/verify-b-hello.json" 2>/dev/null || true
printf '\n'

log "a-service call-b (503/no-instance is expected before mockproxy registers)"
A_CODE="$(curl -sS -m 10 -o "$LOG_DIR/verify-a-call-b.json" -w '%{http_code}' "http://127.0.0.1:8080/call-b" || true)"
log "HTTP $A_CODE"
cat "$LOG_DIR/verify-a-call-b.json" 2>/dev/null || true
printf '\n'

log "containers"
docker ps -a --filter label=mockproxy.verify --format 'table {{.Names}}\t{{.Status}}\t{{.Ports}}'
log "memory"
docker stats --no-stream --format 'table {{.Name}}\t{{.MemUsage}}\t{{.MemPerc}}' \
  mockproxy-verify-nacos mockproxy-verify-demo-a mockproxy-verify-demo-b 2>/dev/null || true

log "evidence log: $OUT"

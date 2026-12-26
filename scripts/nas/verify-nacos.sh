#!/usr/bin/env bash
# M1 AC-08 验证入口：在 Mac 上运行真实 Nacos 2.3.0 端到端测试。
#
# 用法：
#   scripts/nas/verify-nacos.sh                 # NAS 鉴权开启环境（读取 NAS .env，不打印密码）
#   scripts/nas/verify-nacos.sh --local         # 本机回环、未开启鉴权的 Nacos（需先启动 http://127.0.0.1:8848）
#   scripts/nas/verify-nacos.sh --all           # 两者都跑（local 需先自行启动本机 Nacos）
#
# 环境变量：
#   NAS_SSH_HOST (default nas-dev)
#   NAS_BASE_DIR (default /home/dev/projects/mockproxyrs-verify)
#   NAS_NACOS_ADDR (default http://192.168.5.8:8848/nacos)
#   NAS_DEMO_A_URL (default http://192.168.5.8:8080)
#   MOCKPROXY_ADVERTISE_IP (default 本机 en0 局域网 IP)
#   MOCKPROXY_VERIFY_PORT (default 18081)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

mode="${1:-nas}"
SSH_HOST="${NAS_SSH_HOST:-nas-dev}"
NAS_BASE_DIR="${NAS_BASE_DIR:-/home/dev/projects/mockproxyrs-verify}"

detect_ip() {
  ipconfig getifaddr en0 2>/dev/null \
    || ifconfig 2>/dev/null | awk '/inet / && $2 != "127.0.0.1" {print $2; exit}' \
    || hostname -I 2>/dev/null | awk '{print $1}'
}

run_nas() {
  echo "== NAS Nacos 2.3.0 (auth enabled) E2E =="
  local advertise_ip="${MOCKPROXY_ADVERTISE_IP:-$(detect_ip)}"
  [ -n "$advertise_ip" ] || { echo "cannot detect advertise IP; set MOCKPROXY_ADVERTISE_IP" >&2; exit 1; }
  local password
  password="$(ssh -o BatchMode=yes "$SSH_HOST" "sed -n 's/^NACOS_PASSWORD=//p' '$NAS_BASE_DIR/.env' | tail -1")"
  [ -n "$password" ] || { echo "cannot read NACOS_PASSWORD from $SSH_HOST:$NAS_BASE_DIR/.env" >&2; exit 1; }
  NAS_NACOS_PASSWORD="$password" \
  NAS_NACOS_ADDR="${NAS_NACOS_ADDR:-http://192.168.5.8:8848/nacos}" \
  NAS_NACOS_USER="${NAS_NACOS_USER:-nacos}" \
  NAS_DEMO_A_URL="${NAS_DEMO_A_URL:-http://192.168.5.8:8080}" \
  MOCKPROXY_ADVERTISE_IP="$advertise_ip" \
  MOCKPROXY_VERIFY_PORT="${MOCKPROXY_VERIFY_PORT:-18081}" \
    cargo test -p mockproxyrs-core --test nas_nacos_e2e -- --ignored --nocapture
}

run_local() {
  echo "== Local Nacos 2.3.0 (auth disabled) E2E =="
  curl -fsS -m 2 "${LOCAL_NACOS_ADDR:-http://127.0.0.1:8848/nacos}/v1/console/health/readiness" >/dev/null \
    || { echo "local Nacos not ready at ${LOCAL_NACOS_ADDR:-http://127.0.0.1:8848/nacos}; start it first (see docs/guides/nacos-local.md)" >&2; exit 1; }
  LOCAL_NACOS_ADDR="${LOCAL_NACOS_ADDR:-http://127.0.0.1:8848/nacos}" \
    cargo test -p mockproxyrs-core --test local_nacos_noauth_e2e -- --ignored --nocapture
}

case "$mode" in
  nas) run_nas ;;
  --local|local) run_local ;;
  --all|all) run_nas; run_local ;;
  *) echo "usage: $0 [nas|--local|--all]" >&2; exit 2 ;;
esac

#!/usr/bin/env bash
# 架构边界检查（ARC-04 / NFR-MAINT-01）
# - web 只允许 web/src/api/tauri.ts import @tauri-apps
# - core 不依赖 tauri / openssl / native-tls
# - M1 不新增对外/对内管理 HTTP 端口（无 axum/warp/actix 管理面）
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
fail=0
err() { printf 'check-boundaries: FAIL: %s\n' "$*" >&2; fail=1; }
ok() { printf 'check-boundaries: ok: %s\n' "$*"; }

# 1. @tauri-apps 只在 web/src/api/tauri.ts
if [ -d web/src ]; then
  bad=$(grep -rln '@tauri-apps' web/src | grep -v '^web/src/api/tauri\.ts$' || true)
  if [ -n "$bad" ]; then
    err "@tauri-apps imported outside web/src/api/tauri.ts: $bad"
  else
    ok "@tauri-apps confined to web/src/api/tauri.ts"
  fi
fi

# 2. core 无 Tauri 依赖
if grep -rn "tauri" core/Cargo.toml core/src >/dev/null 2>&1; then
  err "core references tauri"
else
  ok "core has no tauri dependency"
fi

# 3. core 纯 Rust TLS：不引入 openssl / native-tls
if cargo tree -p mockproxyrs-core -e normal --prefix none 2>/dev/null | grep -qiE '(^| )(openssl|native-tls|tokio-native-tls)( |$)'; then
  err "core depends on openssl/native-tls"
else
  ok "core tree has no openssl/native-tls"
fi

# 4. M1 无管理 HTTP 服务框架
if grep -rnE '^(axum|warp|actix-web|rocket|tower-http) *=' core/Cargo.toml server/Cargo.toml 2>/dev/null | grep -v '^.*#'; then
  err "unexpected management HTTP framework dependency in core/server"
else
  ok "no HTTP admin framework in core"
fi

# 5. server crate 仍为占位（M1 不做服务端化）
if [ -f server/src/main.rs ] && grep -qE 'TcpListener|axum::|warp::serve' server/src/main.rs; then
  err "server crate unexpectedly implements an HTTP server in M1"
else
  ok "server crate remains a stub in M1"
fi

if [ "$fail" -ne 0 ]; then
  echo "check-boundaries: FAILED" >&2
  exit 1
fi
echo "check-boundaries: PASS"

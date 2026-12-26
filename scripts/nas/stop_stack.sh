#!/usr/bin/env bash
# Stop/remove only the containers managed by this verification project.
# Nacos data, Maven cache, jars and logs are kept for the next run.
set -euo pipefail

log() { printf '[%s] %s\n' "$(date '+%H:%M:%S')" "$*"; }

remove_managed() {
  local name="$1" expected="$2"
  if docker inspect "$name" >/dev/null 2>&1; then
    local label
    label="$(docker inspect -f '{{ index .Config.Labels "mockproxy.verify" }}' "$name" 2>/dev/null || true)"
    if [ "$label" = "$expected" ]; then
      docker stop -t 30 "$name" >/dev/null 2>&1 || true
      docker rm -f "$name" >/dev/null
      log "removed $name"
    else
      log "skipped $name (not managed by this project)"
    fi
  else
    log "not running: $name"
  fi
}

remove_managed mockproxy-verify-demo-a demo-a
remove_managed mockproxy-verify-demo-b demo-b
remove_managed mockproxy-verify-maven build
remove_managed mockproxy-verify-nacos nacos
log "data/logs kept under /home/dev/projects/mockproxyrs-verify"

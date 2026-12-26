#!/usr/bin/env bash
# Run this ON THE MAC from the repository root (or any directory).
# Copies the example project and NAS scripts to the isolated verify directory.
set -euo pipefail

NAS_HOST="${NAS_HOST:-nas-dev}"
REMOTE_DIR="${REMOTE_DIR:-/home/dev/projects/mockproxyrs-verify}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

ssh "$NAS_HOST" "mkdir -p '$REMOTE_DIR'"
rsync -az --delete \
  --exclude target --exclude .git \
  "$REPO_ROOT/examples/nacos-spring-demo/" \
  "$NAS_HOST:$REMOTE_DIR/nacos-spring-demo/"
rsync -az --delete \
  "$REPO_ROOT/scripts/nas/" \
  "$NAS_HOST:$REMOTE_DIR/scripts/"
ssh "$NAS_HOST" "chmod +x '$REMOTE_DIR/scripts/'*.sh"

echo "synced to $NAS_HOST:$REMOTE_DIR"
echo "next: ssh $NAS_HOST '$REMOTE_DIR/scripts/deploy_nacos.sh'"
echo "then: ssh $NAS_HOST '$REMOTE_DIR/scripts/build_and_run_demo.sh'"

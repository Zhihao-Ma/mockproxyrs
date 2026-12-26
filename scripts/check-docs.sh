#!/usr/bin/env bash
# M1 文档同步检查（IMP-05 / NFR-MAINT-01）
# 检查接入指南/模板/README/CHANGELOG 存在、关键标题与关键字，以及旧语义是否残留为当前功能。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
fail=0
err() { printf 'check-docs: FAIL: %s\n' "$*" >&2; fail=1; }
ok() { printf 'check-docs: ok: %s\n' "$*"; }

# 1. 交付文件
for f in \
  docs/guides/third-party-base-url.md \
  docs/guides/nacos-local.md \
  docs/design/templates/README.md \
  docs/design/templates/profile-a/service.yaml \
  docs/design/templates/profile-a/vectors.json \
  docs/design/templates/profile-b/service.yaml \
  docs/design/templates/profile-b/vectors.json \
  README.md CHANGELOG.md; do
  [ -s "$f" ] && ok "exists $f" || err "missing $f"
done

# 2. 指南关键章节
has_heading() { grep -qE "^#+ .*$2" "$1" && ok "$1 has heading /$2/" || err "$1 missing heading /$2/"; }
has_text() { grep -q -- "$2" "$1" && ok "$1 mentions $2" || err "$1 missing $2"; }

has_heading docs/guides/third-party-base-url.md "OpenFeign"
has_heading docs/guides/third-party-base-url.md "LoadBalanced"
has_heading docs/guides/third-party-base-url.md "Vite"
has_text docs/guides/third-party-base-url.md "mTLS"
has_text docs/guides/third-party-base-url.md "application-dev.yml"

has_heading docs/guides/nacos-local.md "namespace"
has_text docs/guides/nacos-local.md "advertise"
has_text docs/guides/nacos-local.md "Spring Boot 2.7"
has_text docs/guides/nacos-local.md "8848"

# 3. README/instructions 同步
has_text README.md "docs/guides/third-party-base-url.md"
has_text README.md "docs/guides/nacos-local.md"
has_text README.md "Nacos"
has_text README.md "场景"
has_text core/src/mcp/protocol.rs "docs/guides/third-party-base-url.md"
has_text core/src/mcp/protocol.rs "docs/guides/nacos-local.md"

# 4. 旧语义不得作为当前功能出现（README/指南作为"已移除"说明允许）
if grep -n "开启「转发并记录」\|forward_and_record: true" README.md docs/guides/*.md; then
  err "legacy forward_and_record presented as an active feature"
fi

# 5. CHANGELOG 未发布区有 M1 条目
if awk '/^## \[Unreleased\]/{f=1;next} /^## \[/{f=0} f' CHANGELOG.md | grep -q "M1"; then
  ok "CHANGELOG Unreleased has M1 entry"
else
  err "CHANGELOG [Unreleased] missing M1 entry"
fi

if [ "$fail" -ne 0 ]; then
  echo "check-docs: FAILED" >&2
  exit 1
fi
echo "check-docs: PASS"

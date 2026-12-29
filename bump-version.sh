#!/bin/bash
set -euo pipefail

# ===================== 版本号升级 =====================
# 用法: ./bump-version.sh [major|minor|patch|<版本号>]  (默认 patch)
#   major / minor / patch : 在当前版本（忽略预发布后缀）上递增，得到正式版号
#   <版本号>               : 直接使用，如 0.4.0-beta.8 或 0.4.0
#
# 测试版约定：tag 带预发布后缀（v0.4.0-beta.8）时版本文件里也写 0.4.0-beta.8，
# 这样应用内的「版本更新」提示在测试版之间升级时也能触发（它比较的是编译进应用的版本号）。
# 同时会把 CHANGELOG.md 的 [Unreleased] 小节改名为该版本，并维护 Windows MSI 专用版本号（见下）。

VERSION_RE='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'

BUMP="${1:-patch}"
if [[ "$BUMP" =~ ^[0-9]+\.[0-9]+\.[0-9]+ ]]; then
  # 显式版本号：校验格式后直接使用
  [[ "$BUMP" =~ $VERSION_RE ]] || { echo "❌ 版本号格式无效: $BUMP（应形如 0.4.0 或 0.4.0-beta.8）" >&2; exit 1; }
  NEW_VER="$BUMP"
  echo "🔍 使用指定版本: $NEW_VER"
else
  echo "🔍 读取当前版本..."
  TAURI_CONF="desktop/src-tauri/tauri.conf.json"
  CURR_VER=$(grep -oE '"version": "[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?"' "$TAURI_CONF" | cut -d'"' -f4)
  [ -n "$CURR_VER" ] || { echo "❌ 无法从 $TAURI_CONF 读取版本号" >&2; exit 1; }

  # 递增只看 X.Y.Z 部分：从测试版发正式版时，patch 模式得到的是不带后缀的下一个正式版号
  BASE_CURR="${CURR_VER%%-*}"
  MAJOR=$(echo "$BASE_CURR" | cut -d. -f1)
  MINOR=$(echo "$BASE_CURR" | cut -d. -f2)
  PATCH=$(echo "$BASE_CURR" | cut -d. -f3)

  case "$BUMP" in
    major) MAJOR=$((MAJOR + 1)); MINOR=0; PATCH=0 ;;
    minor) MINOR=$((MINOR + 1)); PATCH=0 ;;
    patch) PATCH=$((PATCH + 1)) ;;
    *) echo "❌ 未知参数: $BUMP（可选: major / minor / patch / 具体版本号）" >&2; exit 1 ;;
  esac
  NEW_VER="${MAJOR}.${MINOR}.${PATCH}"

  echo "✅ 当前版本: $CURR_VER"
  echo "✅ 升级级别: $BUMP"
  echo "✅ 新版本:   $NEW_VER"
fi

# ===================== Windows MSI 版本号 =====================
# Tauri 打 MSI 时要求版本号纯数字（预发布标识如 beta.8 会直接报错），
# 所以测试版需要单独在 bundle.windows.wix.version 指定 X.Y.Z.N（N 取预发布标识末尾的数字，如 beta.8 → 0.4.0.8）；
# 正式版不需要该字段，移除后由 Tauri 从应用版本推导。NSIS（.exe）没有这个限制。
# 先校验再改文件，非法输入不会留下改了一半的版本文件。
MSI_VER=""
if [[ "$NEW_VER" == *-* ]]; then
  PRE_NUM="${NEW_VER#*-}"
  PRE_NUM="${PRE_NUM##*[.-]}"
  if ! [[ "$PRE_NUM" =~ ^[0-9]+$ ]] || [ "$PRE_NUM" -gt 65535 ]; then
    echo "❌ 预发布标识末尾必须是 1~65535 的数字（MSI 需要），如 beta.8 / rc.1；收到: $NEW_VER" >&2
    exit 1
  fi
  MSI_VER="${NEW_VER%%-*}.${PRE_NUM}"
fi
echo ""

# 要更新的文件
# core 的版本随应用一起 bump：MCP 工具签名由 core 定义，serverInfo.version 取的就是 core 的版本，
# 这个数字必须真的随工具变化而变，AI 客户端才能凭它判断是否需要重新读取 tools/list
FILES=(
  "web/package.json"
  "desktop/package.json"
  "desktop/src-tauri/tauri.conf.json"
  "desktop/src-tauri/Cargo.toml"
  "core/Cargo.toml"
)

# 批量替换版本（允许替换掉带预发布后缀的旧版本号）
for f in "${FILES[@]}"; do
  echo "🔄 更新: $f"
  sed -i.bak -E "s/\"version\": \"[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?\"/\"version\": \"${NEW_VER}\"/g" "$f"
  sed -i.bak -E "s/version = \"[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?\"/version = \"${NEW_VER}\"/g" "$f"
  rm -f "${f}.bak"
done

# ===================== Windows MSI 版本号（写入 tauri.conf.json） =====================
TAURI_CONF="desktop/src-tauri/tauri.conf.json"
node -e '
  const fs = require("fs");
  const [file, msi] = process.argv.slice(1);
  const cfg = JSON.parse(fs.readFileSync(file, "utf8"));
  if (msi) {
    cfg.bundle = cfg.bundle || {};
    cfg.bundle.windows = cfg.bundle.windows || {};
    cfg.bundle.windows.wix = cfg.bundle.windows.wix || {};
    cfg.bundle.windows.wix.version = msi;
  } else if (cfg.bundle && cfg.bundle.windows && cfg.bundle.windows.wix) {
    delete cfg.bundle.windows.wix.version;
    if (Object.keys(cfg.bundle.windows.wix).length === 0) delete cfg.bundle.windows.wix;
    if (Object.keys(cfg.bundle.windows).length === 0) delete cfg.bundle.windows;
  }
  fs.writeFileSync(file, JSON.stringify(cfg, null, 2) + "\n");
' "$TAURI_CONF" "$MSI_VER"
if [ -n "$MSI_VER" ]; then
  echo "🔄 更新: $TAURI_CONF (bundle.windows.wix.version = $MSI_VER)"
fi

# Cargo.lock 单独精确处理：只改 workspace 自有 crate（mockproxyrs / mockproxyrs-core）块内的 version，
# 避免误改 alloc-stdlib / rand_chacha 等恰好同版本的第三方依赖
CARGO_LOCK="Cargo.lock"
if [ -f "$CARGO_LOCK" ]; then
  echo "🔄 更新: $CARGO_LOCK"
  awk -v new="$NEW_VER" '
    /^name = "mockproxyrs(-core)?"$/ { found=1; print; next }
    found && /^version = / {
      gsub(/"[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?"/, "\"" new "\"")
      found=0
    }
    { print }
  ' "$CARGO_LOCK" > "$CARGO_LOCK.tmp" && mv "$CARGO_LOCK.tmp" "$CARGO_LOCK"
fi

# ===================== CHANGELOG =====================
# 应用内「版本更新」弹窗按版本号从 CHANGELOG.md 抽取对应小节，所以发布时 [Unreleased] 要改成正式版本号；
# 同时留一个新的空 [Unreleased] 给下一个周期
CHANGELOG="CHANGELOG.md"
if [ -f "$CHANGELOG" ] && grep -q '^## \[Unreleased\]' "$CHANGELOG"; then
  echo "🔄 更新: $CHANGELOG ([Unreleased] → [$NEW_VER])"
  TODAY=$(date +%F)
  awk -v ver="$NEW_VER" -v today="$TODAY" '
    !done && /^## \[Unreleased\]/ {
      print "## [Unreleased]"
      print ""
      print "## [" ver "] - " today
      done = 1
      next
    }
    { print }
  ' "$CHANGELOG" > "$CHANGELOG.tmp" && mv "$CHANGELOG.tmp" "$CHANGELOG"
fi

echo ""

# ===================== 自动安装依赖 =====================
echo "📦 安装 web 依赖..."
(cd web && npm install)

echo "📦 安装 desktop 依赖..."
(cd desktop && npm install)

echo ""
echo "🎉 版本升级完成！新版本: $NEW_VER"
if [ -n "$MSI_VER" ]; then
  echo "   Windows MSI 版本号: ${MSI_VER}（已写入 tauri.conf.json 的 bundle.windows.wix.version）"
fi
echo ""
echo "👉 提交命令（精确 add，勿用 git add . 以免卷入无关文件）："
echo "   git add web/package.json web/package-lock.json desktop/package.json desktop/package-lock.json desktop/src-tauri/tauri.conf.json desktop/src-tauri/Cargo.toml core/Cargo.toml Cargo.lock CHANGELOG.md"
echo "   git commit -m \"chore: bump version to $NEW_VER\""
echo "   git tag v$NEW_VER && git push origin v$NEW_VER"

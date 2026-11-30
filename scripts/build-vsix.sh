#!/usr/bin/env bash
# 本地打 VSIX（与 CI 产出的包保持同一套命名与目录约定）。
#
#   bash scripts/build-vsix.sh                 # 按当前主机推导平台（linux-x64 / win32-x64 / darwin-*）
#   VSIX_TARGET=linux-x64 bash scripts/build-vsix.sh
#
# 跨平台出包请用 GitHub Actions（.github/workflows/release.yml），它会在
# Linux runner 与 Windows runner 上并行编译各自的 flowsightd。
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(node -p "require('./extension/package.json').version")"
OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)  PLAT="linux" ;;
  Darwin) PLAT="darwin" ;;
  MINGW*|MSYS*|CYGWIN*) PLAT="win32" ;;
  *) PLAT="linux" ;;
esac

case "$ARCH" in
  x86_64|amd64) ARCH_KEY="x64" ;;
  aarch64|arm64) ARCH_KEY="arm64" ;;
  *) ARCH_KEY="x64" ;;
esac

# 目标平台：显式指定时以 VSIX_TARGET 为准（决定 VSIX 的 TargetPlatform 与 bin 子目录）
TARGET="${VSIX_TARGET:-${PLAT}-${ARCH_KEY}}"
PLAT="${TARGET%%-*}"
ARCH_KEY="${TARGET##*-}"

if [ "$PLAT" = "win32" ]; then
  BIN_NAME="flowsightd.exe"
else
  BIN_NAME="flowsightd"
fi

echo "[1/5] Building Rust daemon (flowsightd)..."
cargo build --release -p flowsightd

echo "[2/5] Staging daemon into extension/bin/${TARGET}..."
mkdir -p "extension/bin/${TARGET}"
cp -f "target/release/${BIN_NAME}" "extension/bin/${TARGET}/${BIN_NAME}"
chmod +x "extension/bin/${TARGET}/${BIN_NAME}" 2>/dev/null || true

echo "[3/5] Building Webview UI -> extension/media..."
npm --prefix webview-ui run build

echo "[4/5] Compiling VS Code Extension -> extension/out..."
npm --prefix extension run compile

echo "[5/5] Packaging VSIX (target: ${TARGET})..."
OUT_FILE="${ROOT_DIR}/flowsight-${VERSION}-${TARGET}.vsix"
(cd extension && npx vsce package --target "$TARGET" --no-dependencies --out "$OUT_FILE")

PY="$(command -v python || command -v python3 || true)"
if [ -n "$PY" ]; then
  "$PY" scripts/verify-vsix.py "$OUT_FILE" "$TARGET"
fi

echo "Done: $OUT_FILE"

#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(node -e "console.log(require('./extension/package.json').version)")"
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

echo "[1/4] Building Rust daemon (flowsightd)..."
cargo build --release -p flowsightd

mkdir -p "extension/bin/${PLAT}-${ARCH_KEY}"
if [ "$PLAT" = "win32" ]; then
  cp -f "target/release/flowsightd.exe" "extension/bin/${PLAT}-${ARCH_KEY}/flowsightd.exe"
else
  cp -f "target/release/flowsightd" "extension/bin/${PLAT}-${ARCH_KEY}/flowsightd"
  chmod +x "extension/bin/${PLAT}-${ARCH_KEY}/flowsightd"
fi

echo "[2/4] Building Webview UI..."
npm --prefix webview-ui run build

echo "[3/4] Compiling VS Code Extension..."
npm --prefix extension run compile

echo "[4/4] Packaging VSIX..."
OUT_FILE="${ROOT_DIR}/flowsight-${VERSION}.vsix"
(cd extension && npx vsce package --no-dependencies -o "$OUT_FILE")

echo "Done: $OUT_FILE"

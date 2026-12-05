#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

cd "$ROOT_DIR"

echo "==> Building release binary (dictor)..."
cargo build --release --locked

BIN_PATH="$ROOT_DIR/target/release/dictor"
APP_DIR="$ROOT_DIR/dist/Dictor.app"
INSTALL_DIR="/Applications/Dictor.app"
INSTALL_APP=0

for arg in "$@"; do
  case "$arg" in
    --install)
      INSTALL_APP=1
      ;;
    *)
      echo "Unknown option: $arg" >&2
      echo "Usage: $0 [--install]" >&2
      exit 1
      ;;
  esac
done

rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/dictor"
chmod 755 "$APP_DIR/Contents/MacOS/dictor"
cp "$ROOT_DIR/assets/macos/Info.plist" "$APP_DIR/Contents/Info.plist"
cp "$ROOT_DIR/assets/macos/Dictor.icns" "$APP_DIR/Contents/Resources/Dictor.icns"

echo "==> Ad-hoc signing Dictor.app..."
codesign --force --deep --sign - --identifier com.tinyasr.dictor "$APP_DIR"
codesign --verify --deep --strict "$APP_DIR"

echo "==> Checking dynamic library dependencies..."
otool -L "$APP_DIR/Contents/MacOS/dictor"

if [ "$INSTALL_APP" -eq 1 ]; then
  echo "==> Installing to $INSTALL_DIR..."
  rm -rf "$INSTALL_DIR"
  ditto "$APP_DIR" "$INSTALL_DIR"
  codesign --verify --deep --strict "$INSTALL_DIR"
  echo "==> Done: $INSTALL_DIR"
else
  echo "==> Built: $APP_DIR (run with --install to copy to $INSTALL_DIR)"
fi

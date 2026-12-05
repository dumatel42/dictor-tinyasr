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

echo "==> Staging Dictor.app..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/dictor"
chmod 755 "$APP_DIR/Contents/MacOS/dictor"
cp "$ROOT_DIR/assets/macos/Info.plist" "$APP_DIR/Contents/Info.plist"
cp "$ROOT_DIR/assets/macos/Dictor.icns" "$APP_DIR/Contents/Resources/Dictor.icns"

DEFAULT_CERT_NAME="Dictor Local Signing"
if [ -n "${CODESIGN_IDENTITY:-}" ]; then
  SIGN_ID="$CODESIGN_IDENTITY"
elif security find-identity -v -p codesigning 2>/dev/null | grep -Fq "\"$DEFAULT_CERT_NAME\""; then
  SIGN_ID="$DEFAULT_CERT_NAME"
else
  SIGN_ID="-"
fi

if [ "$SIGN_ID" = "-" ]; then
  echo "==> Ad-hoc signing Dictor.app (trusted '$DEFAULT_CERT_NAME' identity not found)..."
else
  echo "==> Signing Dictor.app with identity: $SIGN_ID..."
fi

codesign --force --deep --sign "$SIGN_ID" --identifier com.tinyasr.dictor "$APP_DIR"
codesign --verify --deep --strict "$APP_DIR"

echo "==> Checking dynamic library dependencies..."
otool -L "$APP_DIR/Contents/MacOS/dictor"

stop_running_installed_app() {
  local bin_pattern="$INSTALL_DIR/Contents/MacOS/dictor"
  if ! pgrep -f "$bin_pattern" >/dev/null 2>&1; then
    return 0
  fi

  echo "==> Stopping running Dictor.app safely before update..."
  osascript -e 'tell application id "com.tinyasr.dictor" to quit' >/dev/null 2>&1 || true

  local i
  for i in 1 2 3 4 5 6 7 8 9 10; do
    if ! pgrep -f "$bin_pattern" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done

  pkill -TERM -f "$bin_pattern" >/dev/null 2>&1 || true
  for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
    if ! pgrep -f "$bin_pattern" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done

  echo "ERROR: $INSTALL_DIR is still running; refusing unsafe live overwrite." >&2
  return 1
}

if [ "$INSTALL_APP" -eq 1 ]; then
  stop_running_installed_app

  echo "==> Installing atomically to $INSTALL_DIR..."
  INSTALL_PARENT="$(dirname "$INSTALL_DIR")"
  STAGING_DIR="$INSTALL_PARENT/.Dictor.app.staging.$$"
  BACKUP_DIR="$INSTALL_PARENT/.Dictor.app.backup.$$"
  cleanup_install_temps() {
    rm -rf "$STAGING_DIR"
  }
  trap cleanup_install_temps EXIT

  rm -rf "$STAGING_DIR" "$BACKUP_DIR"
  ditto "$APP_DIR" "$STAGING_DIR"
  codesign --verify --deep --strict "$STAGING_DIR"

  OLD_CDHASH=""
  if [ "$SIGN_ID" = "-" ] && [ -d "$INSTALL_DIR" ]; then
    OLD_CDHASH="$(codesign -dvvv "$INSTALL_DIR" 2>&1 | awk -F= '/^CDHash=/{print $2; exit}' || true)"
  fi
  NEW_CDHASH="$(codesign -dvvv "$STAGING_DIR" 2>&1 | awk -F= '/^CDHash=/{print $2; exit}' || true)"

  if [ -d "$INSTALL_DIR" ]; then
    mv "$INSTALL_DIR" "$BACKUP_DIR"
  fi
  if mv "$STAGING_DIR" "$INSTALL_DIR"; then
    rm -rf "$BACKUP_DIR"
  else
    if [ -d "$BACKUP_DIR" ] && [ ! -e "$INSTALL_DIR" ]; then
      mv "$BACKUP_DIR" "$INSTALL_DIR" || true
    fi
    exit 1
  fi

  codesign --verify --deep --strict "$INSTALL_DIR"

  if [ "$SIGN_ID" = "-" ] && [ -n "$OLD_CDHASH" ] && [ "$OLD_CDHASH" != "$NEW_CDHASH" ]; then
    echo "==> Ad-hoc CDHash changed; resetting stale Accessibility TCC entry..."
    tccutil reset Accessibility com.tinyasr.dictor >/dev/null 2>&1 || true
  fi

  echo "==> Done: $INSTALL_DIR"
else
  echo "==> Built: $APP_DIR (run with --install to copy to $INSTALL_DIR)"
fi

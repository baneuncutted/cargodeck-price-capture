#!/usr/bin/env bash
# SC CargoDeck Capture entfernen / remove. Systempakete wie tesseract bleiben installiert.
set -euo pipefail
APP=cargodeck-scanner
APPID=io.github.baneuncutted.CargoDeckScanner

TARGET_USER="$(id -un)"
TARGET_HOME="$HOME"
AS_ROOT=0
if [ "$(id -u)" -eq 0 ]; then
  AS_ROOT=1
  if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
    TARGET_USER="$SUDO_USER"
    TARGET_HOME="$(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6 || true)"
    [ -n "$TARGET_HOME" ] || TARGET_HOME="/home/$SUDO_USER"
  elif [ "${CARGODECK_ALLOW_ROOT:-0}" != "1" ]; then
    echo "Bitte nicht direkt als root ausführen. Starte als normaler Benutzer: ./uninstall.sh" >&2
    exit 1
  fi
fi
TARGET_UID="$(id -u "$TARGET_USER")"
DATA_HOME="${XDG_DATA_HOME:-$TARGET_HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$TARGET_HOME/.config}"
[ "$AS_ROOT" -eq 1 ] && DATA_HOME="$TARGET_HOME/.local/share" && CONFIG_HOME="$TARGET_HOME/.config"

run_as_user(){
  if [ "$AS_ROOT" -eq 1 ] && [ "$TARGET_USER" != "root" ]; then
    if command -v sudo >/dev/null 2>&1; then
      sudo -u "$TARGET_USER" -H env HOME="$TARGET_HOME" XDG_DATA_HOME="$DATA_HOME" XDG_CONFIG_HOME="$CONFIG_HOME" XDG_RUNTIME_DIR="/run/user/$TARGET_UID" "$@"
    else
      su -s /bin/sh -c 'export HOME="$1" XDG_DATA_HOME="$2" XDG_CONFIG_HOME="$3"; shift 3; exec "$@"' -- "$TARGET_USER" _ "$TARGET_HOME" "$DATA_HOME" "$CONFIG_HOME" "$@"
    fi
  else
    "$@"
  fi
}

pkill -u "$TARGET_UID" -f '^([^ ]*/)?python[0-9.]* .*cargodeck-scanner\.py' 2>/dev/null || true
pkill -u "$TARGET_UID" -f '^[^ ]*cargodeck-scanner\.py' 2>/dev/null || true
pkill -u "$TARGET_UID" -f '^([^ ]*/)?cargodeck-scanner-bin([[:space:]]|$)' 2>/dev/null || true
pkill -u "$TARGET_UID" -f '^([^ ]*/)?cargodeck-capture([[:space:]]|$)' 2>/dev/null || true
sleep 0.3

rm -rf "$DATA_HOME/$APP" "$DATA_HOME/$APP.new" "$DATA_HOME/$APP.old" \
       "$DATA_HOME/cargodeck-price-capture" "$DATA_HOME/CargoDeckPriceCapture" "$DATA_HOME/CargoDeckScanner" \
       "$TARGET_HOME/.local/bin/$APP" "$TARGET_HOME/.local/bin/cargodeck-price-capture" \
       "$DATA_HOME/applications/$APP.desktop" "$DATA_HOME/applications/cargodeck-price-capture.desktop" \
       "$DATA_HOME/applications/$APPID.desktop" \
       "$DATA_HOME/icons/hicolor/256x256/apps/$APP.png" \
       "$DATA_HOME/icons/hicolor/256x256/apps/cargodeck-price-capture.png" \
       "$CONFIG_HOME/autostart/$APP.desktop" \
       "/run/user/$TARGET_UID/$APP-$TARGET_UID.sock" \
       "/run/user/$TARGET_UID/cargodeck-sounds" \
       "/run/user/$TARGET_UID/cargodeck" \
       "/tmp/$APP-$TARGET_UID.sock" \
       "/tmp/$APP-$TARGET_UID" \
       "/tmp/cargodeck-sounds-$TARGET_UID" \
       "/tmp/cargodeck-$TARGET_UID"
rm -f "/run/user/$TARGET_UID"/cd-kwin-*.js 2>/dev/null || true
if [ -O "/tmp/cargodeck-screenshot-test.png" ] 2>/dev/null; then
  rm -f "/tmp/cargodeck-screenshot-test.png" 2>/dev/null || true
fi
if [ -e "/usr/local/bin/$APP" ]; then
  if [ "$AS_ROOT" -eq 1 ]; then rm -f "/usr/local/bin/$APP" 2>/dev/null || true
  elif command -v sudo >/dev/null 2>&1; then sudo rm -f "/usr/local/bin/$APP" 2>/dev/null || true
  fi
fi

run_as_user update-desktop-database "$DATA_HOME/applications" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && run_as_user gtk-update-icon-cache -f -t "$DATA_HOME/icons/hicolor" 2>/dev/null || true
command -v kbuildsycoca6 >/dev/null 2>&1 && run_as_user kbuildsycoca6 --noincremental 2>/dev/null || true
command -v kbuildsycoca5 >/dev/null 2>&1 && run_as_user kbuildsycoca5 --noincremental 2>/dev/null || true

echo "Entfernt. Deine Einstellungen liegen noch in $CONFIG_HOME/cargodeck (einfach löschen, wenn du sie nicht mehr brauchst)."

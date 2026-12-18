#!/usr/bin/env bash
# Cargo Deck Price Capture entfernen / remove. Systempakete wie tesseract bleiben installiert.
set -euo pipefail
APP=cargodeck-scanner
APPID=io.github.baneuncutted.CargoDeckScanner

TARGET_USER="$(id -un)"
TARGET_HOME="$HOME"
if [ "$(id -u)" -eq 0 ] && [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
  TARGET_USER="$SUDO_USER"
  TARGET_HOME="$(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6 || echo "/home/$SUDO_USER")"
fi
TARGET_UID="$(id -u "$TARGET_USER")"
DATA_HOME="${XDG_DATA_HOME:-$TARGET_HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$TARGET_HOME/.config}"
[ "$(id -u)" -eq 0 ] && DATA_HOME="$TARGET_HOME/.local/share" && CONFIG_HOME="$TARGET_HOME/.config"

pkill -f "python.*/cargodeck-scanner\.py" 2>/dev/null || true
pkill -f "^[^ ]*cargodeck-scanner\.py" 2>/dev/null || true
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
       "/run/user/$TARGET_UID/cargodeck-sounds"

update-desktop-database "$DATA_HOME/applications" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$DATA_HOME/icons/hicolor" 2>/dev/null || true
command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 --noincremental 2>/dev/null || true
command -v kbuildsycoca5 >/dev/null 2>&1 && kbuildsycoca5 --noincremental 2>/dev/null || true

echo "Entfernt. Deine Einstellungen liegen noch in $CONFIG_HOME/cargodeck (einfach löschen, wenn du sie nicht mehr brauchst)."

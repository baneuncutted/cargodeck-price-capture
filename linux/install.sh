#!/usr/bin/env bash
# SC CargoDeck Capture v2.0 für Linux installieren / install SC CargoDeck Capture for Linux
# Natives Rust-Programm: benötigt kein Python, Qt6, PySide6, pip oder venv.
# Installiert für deinen Benutzer nach ~/.local (funktioniert auch bei versehentlichem sudo).
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$SCRIPT_DIR"

APP=cargodeck-scanner
APPID=io.github.baneuncutted.CargoDeckScanner

say(){ printf '\033[1;36m%s\033[0m\n' "$*"; }
warn(){ printf '\033[1;33m%s\033[0m\n' "$*"; }
err(){ printf '\033[1;31m%s\033[0m\n' "$*" >&2; }
sh_quote(){ printf "'%s'" "${1//\'/\'\\\'\'}"; }
# Freedesktop Desktop Entry Exec escaping (string-value unescaping runs before double-quote unescaping).
desktop_exec_escape(){
  local s="$1"
  s="${s//\\/\\\\\\\\}"
  s="${s//\"/\\\\\"}"
  s="${s//\$/\\\\\$}"
  s="${s//\`/\\\\\`}"
  s="${s//%/%%}"
  printf '%s' "$s"
}

# ---- Echten Zielbenutzer ermitteln (auch wenn jemand sudo ./install.sh nutzt)
TARGET_USER="$(id -un)"
TARGET_HOME="$HOME"
AS_ROOT=0
if [ "$(id -u)" -eq 0 ]; then
  AS_ROOT=1
  if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
    TARGET_USER="$SUDO_USER"
    TARGET_HOME="$(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6 || true)"
    [ -n "$TARGET_HOME" ] || TARGET_HOME="/home/$SUDO_USER"
    warn "Mit sudo gestartet: Installiere die App sauber für Benutzer '$TARGET_USER' ($TARGET_HOME) statt in /root."
  elif [ "${CARGODECK_ALLOW_ROOT:-0}" != "1" ]; then
    err "Bitte nicht direkt als root ausführen. Starte einfach als normaler Benutzer: ./install.sh"
    exit 1
  fi
fi

TARGET_UID="$(id -u "$TARGET_USER")"
TARGET_GID="$(id -g "$TARGET_USER")"
DATA_HOME="${XDG_DATA_HOME:-$TARGET_HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$TARGET_HOME/.config}"
[ "$AS_ROOT" -eq 1 ] && DATA_HOME="$TARGET_HOME/.local/share" && CONFIG_HOME="$TARGET_HOME/.config"

DEST="$DATA_HOME/$APP"
BIN="$TARGET_HOME/.local/bin"
APPS_DIR="$DATA_HOME/applications"
ICONS_BASE="$DATA_HOME/icons/hicolor"
ICONS_DIR="$ICONS_BASE/256x256/apps"
ICON_PATH="$ICONS_DIR/$APP.png"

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

say "SC CargoDeck Capture v2.0, Installation"

# ---- Natives Binary im Archiv (oder lokalem Build) prüfen, bevor Altinstallationen entfernt werden
BIN_SRC=""
for cand in "ocr/cargodeck-scanner-bin" "cargodeck-scanner-bin" "../target/release/cargodeck-capture"; do
  if [ -f "$cand" ]; then
    BIN_SRC="$cand"
    break
  fi
done
if [ -z "$BIN_SRC" ]; then
  err "Fehlt: ocr/cargodeck-scanner-bin. Bitte das vollständige Linux-Release-Archiv verwenden."
  exit 1
fi

# ---- Laufende Instanzen (v1.x Python & v2.0 Rust) sauber beenden (nie install.sh selbst)
say "Entferne alte Versionen von SC CargoDeck Capture..."
pkill -u "$TARGET_UID" -f '^([^ ]*/)?python[0-9.]* .*cargodeck-scanner\.py' 2>/dev/null || true
pkill -u "$TARGET_UID" -f '^[^ ]*cargodeck-scanner\.py' 2>/dev/null || true
pkill -u "$TARGET_UID" -f '^([^ ]*/)?cargodeck-scanner-bin([[:space:]]|$)' 2>/dev/null || true
pkill -u "$TARGET_UID" -f '^([^ ]*/)?cargodeck-capture([[:space:]]|$)' 2>/dev/null || true
sleep 0.3

run_as_user rm -rf "$DEST" "$DEST.new" "$DEST.old" \
       "$DATA_HOME/cargodeck-price-capture" \
       "$DATA_HOME/CargoDeckPriceCapture" \
       "$DATA_HOME/CargoDeckScanner"
run_as_user rm -f "$BIN/$APP" \
      "$BIN/cargodeck-price-capture" \
      "$APPS_DIR/$APP.desktop" \
      "$APPS_DIR/cargodeck-price-capture.desktop" \
      "$APPS_DIR/$APPID.desktop" \
      "$ICON_PATH" \
      "$ICONS_DIR/cargodeck-price-capture.png"
if [ -e "/usr/local/bin/$APP" ] && [ -w "/usr/local/bin" ]; then
  rm -f "/usr/local/bin/$APP" 2>/dev/null || true
fi

# ---- Dateien für den Zielbenutzer installieren
run_as_user mkdir -p "$DEST" "$DEST/ocr" "$DEST/fonts" "$BIN" "$APPS_DIR" "$ICONS_DIR"

cp -L "$BIN_SRC" "$DEST/ocr/cargodeck-scanner-bin"
chmod 0755 "$DEST/ocr/cargodeck-scanner-bin"

# Gebündelte ONNX Runtime (libonnxruntime.so) mitkopieren, falls im Paket vorhanden
ORT_SRC=""
for cand in "ocr/libonnxruntime.so" "libonnxruntime.so"; do
  if [ -f "$cand" ]; then
    ORT_SRC="$cand"
    break
  fi
done
if [ -n "$ORT_SRC" ]; then
  cp -L "$ORT_SRC" "$DEST/ocr/libonnxruntime.so"
  chmod 0755 "$DEST/ocr/libonnxruntime.so"
else
  warn "Hinweis: ocr/libonnxruntime.so fehlt im Ordner. OCR nutzt stattdessen eine installierte System-Bibliothek."
fi

# PaddleOCR-Modelle kopieren (auch bei Aufruf direkt aus git/linux/ finden)
OCR_MISSING=0
for f in det.onnx rec.onnx dict.txt LICENSES.txt; do
  if [ -f "ocr/$f" ]; then cp -L "ocr/$f" "$DEST/ocr/"
  elif [ -f "$f" ]; then cp -L "$f" "$DEST/ocr/"
  elif [ -f "../ocr/$f" ]; then cp -L "../ocr/$f" "$DEST/ocr/"
  elif [ "$f" = "det.onnx" ] || [ "$f" = "rec.onnx" ]; then OCR_MISSING=1
  fi
done
[ "$OCR_MISSING" -eq 1 ] && warn "Hinweis: PaddleOCR-Modelle (det.onnx / rec.onnx) fehlen im Ordner. Nutze das vollständige Release-Archiv."

# Schriften & Lizenztexte kopieren
for fdir in fonts ../fonts; do
  if [ -d "$fdir" ]; then
    find "$fdir" -maxdepth 1 -type f -exec cp -L {} "$DEST/fonts/" \;
    break
  fi
done

# Icons, Deinstaller und v1->v2 Upgrade-Shim mitkopieren
if [ -f cargodeck-scanner.png ]; then
  cp -L cargodeck-scanner.png "$DEST/cargodeck-scanner.png"
  cp -L cargodeck-scanner.png "$ICON_PATH"
fi
[ -f cargodeck-scanner-36.png ] && cp -L cargodeck-scanner-36.png "$DEST/cargodeck-scanner-36.png"
if [ -f uninstall.sh ]; then
  cp -L uninstall.sh "$DEST/uninstall.sh"
  chmod 0755 "$DEST/uninstall.sh"
fi
if [ -f cargodeck-scanner.py ]; then
  cp -L cargodeck-scanner.py "$DEST/cargodeck-scanner.py"
  chmod 0755 "$DEST/cargodeck-scanner.py"
elif [ -f v2-shim.py ]; then
  cp -L v2-shim.py "$DEST/cargodeck-scanner.py"
  chmod 0755 "$DEST/cargodeck-scanner.py"
fi

# ---- Direkter Starter in ~/.local/bin (startet direkt das Rust-Binary ohne Python)
BIN_Q="$(sh_quote "$DEST/ocr/cargodeck-scanner-bin")"
ORT_Q="$(sh_quote "$DEST/ocr/libonnxruntime.so")"
OCR_Q="$(sh_quote "$DEST/ocr")"
cat > "$BIN/$APP" <<EOF
#!/bin/sh
if [ -z "\${ORT_DYLIB_PATH:-}" ] && [ -f $ORT_Q ]; then
  export ORT_DYLIB_PATH=$ORT_Q
fi
if [ -z "\${CD_OCR_DIR:-}" ] && [ -d $OCR_Q ]; then
  export CD_OCR_DIR=$OCR_Q
fi
exec $BIN_Q "\$@"
EOF
chmod 0755 "$BIN/$APP"

# ---- Desktop-Eintrag: App-ID als Dateiname (Portal-Zuordnung), korrekte StartupWMClass
STARTER_EXEC="$(desktop_exec_escape "$BIN/$APP")"
ICON_ENTRY="$APP"
[ -f "$ICON_PATH" ] && ICON_ENTRY="$ICON_PATH"

cat > "$APPS_DIR/$APPID.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=SC CargoDeck Capture
GenericName=Star Citizen Trade Scanner
GenericName[de]=Star Citizen Handels-Scanner
Comment=Read Star Citizen trade terminals and send prices to Cargo Deck
Comment[de]=Star Citizen Handelsterminal lesen und Preise an Cargo Deck senden
Comment[fr]=Lire les terminaux commerciaux Star Citizen et envoyer les prix sur Cargo Deck
Keywords=cargodeck;cargo deck;star citizen;uex;scanner;price capture;trade;ocr;
Exec="$STARTER_EXEC"
Icon=$ICON_ENTRY
Terminal=false
Categories=Game;Utility;
StartupWMClass=cargodeck-scanner-bin
EOF
chmod 0644 "$APPS_DIR/$APPID.desktop"

# Falls Autostart aktiv war, Exec-Pfad sauber aktualisieren
if [ -f "$CONFIG_HOME/autostart/$APP.desktop" ]; then
  cat > "$CONFIG_HOME/autostart/$APP.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=SC CargoDeck Capture
Comment=Read Star Citizen trade terminals and send prices to Cargo Deck
Comment[de]=Star Citizen Handelsterminal lesen und Preise an Cargo Deck senden
Exec="$STARTER_EXEC" --minimized
Icon=$ICON_ENTRY
X-GNOME-Autostart-enabled=true
EOF
  chmod 0644 "$CONFIG_HOME/autostart/$APP.desktop"
fi

# Dateieigentümer sicherstellen, falls mit sudo gestartet
if [ "$AS_ROOT" -eq 1 ] && [ "$TARGET_USER" != "root" ]; then
  chown -R "$TARGET_UID:$TARGET_GID" "$DEST" "$BIN/$APP" "$APPS_DIR/$APPID.desktop" 2>/dev/null || true
  [ -f "$ICON_PATH" ] && chown "$TARGET_UID:$TARGET_GID" "$ICON_PATH" 2>/dev/null || true
  [ -f "$CONFIG_HOME/autostart/$APP.desktop" ] && chown "$TARGET_UID:$TARGET_GID" "$CONFIG_HOME/autostart/$APP.desktop" 2>/dev/null || true
fi

# Menü- & Icon-Caches aktualisieren (KDE Plasma 6/5, GNOME, XFCE)
run_as_user update-desktop-database "$APPS_DIR" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && run_as_user gtk-update-icon-cache -f -t "$ICONS_BASE" 2>/dev/null || true
if command -v kbuildsycoca6 >/dev/null 2>&1; then
  run_as_user kbuildsycoca6 --noincremental 2>/dev/null || true
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
  run_as_user kbuildsycoca5 --noincremental 2>/dev/null || true
fi

if [ ! -x "$DEST/ocr/cargodeck-scanner-bin" ]; then
  err "Installation fehlgeschlagen: $DEST/ocr/cargodeck-scanner-bin ist nicht ausführbar."
  exit 1
fi

say "Fertig. Starten über das Menü (Suche: cargodeck oder Cargo Deck) oder im Terminal mit: $APP"
USER_PATH="$(run_as_user sh -c 'printf "%s" "$PATH"' 2>/dev/null || printf "%s" "$PATH")"
case ":$USER_PATH:" in *":$BIN:"*) ;; *) warn "Hinweis: $BIN ist nicht im PATH, sonst direkt starten mit: $BIN/$APP" ;; esac
if [ -n "${WAYLAND_DISPLAY:-}" ] || [ -S "/run/user/$TARGET_UID/wayland-0" ] || [ -S "/run/user/$TARGET_UID/wayland-1" ]; then
  say "Wayland: Beim ersten Start fragt das System einmal nach den Tastenkürzeln, dort bestätigen."
  say "Alternativ in den Systemeinstellungen ein Tastenkürzel anlegen mit dem Befehl: $BIN/$APP --scan"
fi

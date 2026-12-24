#!/usr/bin/env bash
# SC CargoDeck Capture für Linux installieren / install SC CargoDeck Capture for Linux
# Installiert für deinen Benutzer nach ~/.local (funktioniert auch, falls versehentlich mit sudo gestartet).
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$SCRIPT_DIR"

APP=cargodeck-scanner
APPID=io.github.baneuncutted.CargoDeckScanner

say(){ printf '\033[1;36m%s\033[0m\n' "$*"; }
warn(){ printf '\033[1;33m%s\033[0m\n' "$*"; }
err(){ printf '\033[1;31m%s\033[0m\n' "$*" >&2; }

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

say "SC CargoDeck Capture, Installation"

# ---- Pakete: Python mit Qt 6 (PySide6), Pillow, Tesseract mit Englisch, ONNX Runtime, Meldungen
SUDO=""
if [ "$AS_ROOT" -eq 0 ]; then
  if command -v sudo >/dev/null 2>&1; then SUDO="sudo"
  elif command -v pkexec >/dev/null 2>&1; then SUDO="pkexec"
  else warn "Weder root noch sudo gefunden. Überspringe Systempakete, prüfe Python-Pakete direkt."
  fi
fi

IMMUTABLE_OS=0
if [ -f /run/ostree-booted ] || [ -f /etc/steamos-release ] || { [ "$AS_ROOT" -eq 1 ] && [ ! -w /usr ]; }; then
  IMMUTABLE_OS=1
  warn "Unveränderliches System erkannt (z. B. SteamOS / Bazzite): Überspringe System-Paketverwaltung und prüfe Python-Pakete im Benutzerordner."
fi

if [ "$IMMUTABLE_OS" -eq 0 ] && { [ "$AS_ROOT" -eq 1 ] || [ -n "$SUDO" ]; }; then
  if command -v apt-get >/dev/null 2>&1; then
    $SUDO apt-get update -qq || true
    $SUDO apt-get install -y python3 python3-pil python3-pip tesseract-ocr tesseract-ocr-eng libnotify-bin || true
    for pkg in libxcb-cursor0 qt6-wayland liblayershellqtinterface6 python3-jeepney python3-xlib python3-numpy python3-pynput; do
      $SUDO apt-get install -y "$pkg" 2>/dev/null || true
    done
    $SUDO apt-get install -y python3-pyside6.qtwidgets python3-pyside6.qtgui python3-pyside6.qtcore 2>/dev/null || true
  elif command -v dnf >/dev/null 2>&1; then
    $SUDO dnf install -y python3 python3-pillow python3-pip tesseract tesseract-langpack-eng libnotify || true
    for pkg in python3-pyside6 qt6-qtwayland layer-shell-qt python3-jeepney python3-xlib python3-numpy python3-pynput; do
      $SUDO dnf install -y "$pkg" 2>/dev/null || true
    done
  elif command -v pacman >/dev/null 2>&1; then
    $SUDO pacman -S --needed --noconfirm python python-pillow python-pip tesseract tesseract-data-eng libnotify || true
    for pkg in pyside6 qt6-wayland layer-shell-qt python-jeepney python-xlib python-numpy python-onnxruntime python-pynput; do
      $SUDO pacman -S --needed --noconfirm "$pkg" 2>/dev/null || true
    done
  elif command -v zypper >/dev/null 2>&1; then
    $SUDO zypper install -y python3 python3-Pillow python3-pip tesseract-ocr tesseract-ocr-traineddata-english libnotify-tools || true
    for pkg in python3-pyside6 qt6-wayland layer-shell-qt6 python3-jeepney python3-xlib python3-numpy python3-pynput; do
      $SUDO zypper install -y "$pkg" 2>/dev/null || true
    done
  else
    warn "Paketverwaltung nicht erkannt. Bitte selbst installieren: python3, PySide6, Pillow, tesseract (mit Englisch), notify-send"
  fi
fi

pipu(){
  run_as_user env -u VIRTUAL_ENV python3 -m pip install --user "$@" 2>/dev/null \
    || run_as_user env -u VIRTUAL_ENV python3 -m pip install --user --break-system-packages "$@" 2>/dev/null
}

# Bildverarbeitung (Pillow)
if ! run_as_user python3 -c "import PIL" 2>/dev/null; then
  say "Installiere Pillow für Screenshots und Texterkennung"
  pipu pillow || warn "Pillow konnte nicht installiert werden. Bitte manuell installieren: pip install --user pillow"
fi

# Moderne Qt-6-Oberfläche (PySide6)
if ! run_as_user python3 -c "import PySide6.QtWidgets" 2>/dev/null; then
  say "Installiere die Qt-6-Oberfläche (PySide6), das kann einen Moment dauern"
  pipu PySide6 || warn "PySide6 konnte nicht installiert werden. Bitte manuell installieren: pip install --user PySide6"
fi

# Neue Texterkennung (PaddleOCR, wie auf der Website) braucht numpy und onnxruntime
if ! run_as_user python3 -c "import numpy, onnxruntime" 2>/dev/null; then
  say "Installiere die Texterkennung (numpy, onnxruntime), das kann einen Moment dauern"
  pipu numpy onnxruntime || pipu onnxruntime || \
    warn "onnxruntime ging nicht zu installieren. CargoDeck Capture liest dann mit Tesseract als Fallback."
fi

# Tastenkürzel unter Wayland (KDE, GNOME 48+, Hyprland) laufen über das System-Portal (jeepney)
if ! run_as_user python3 -c "import jeepney" 2>/dev/null; then
  pipu jeepney || warn "jeepney nicht installiert. Tastenkürzel unter Wayland dann über die Systemeinstellungen mit: $BIN/$APP --scan"
fi

# Tastenkürzel unter X11 / XWayland (python-xlib + pynput)
if ! run_as_user python3 -c "import Xlib" 2>/dev/null; then
  pipu python-xlib || true
fi
if ! run_as_user python3 -c "import pynput" 2>/dev/null; then
  pipu pynput || pipu --no-deps pynput python-xlib six || \
    warn "pynput nicht installiert. Tastenkürzel dann über die Systemeinstellungen mit: $BIN/$APP --scan"
fi

# Unter Wayland ein passendes Screenshot-Werkzeug sicherstellen (GNOME nutzt das XDG-Portal)
DETECT_WAYLAND="${WAYLAND_DISPLAY:-}"
DETECT_DESKTOP="${XDG_CURRENT_DESKTOP:-}"
if [ -z "$DETECT_WAYLAND" ] && [ -S "/run/user/$TARGET_UID/wayland-0" -o -S "/run/user/$TARGET_UID/wayland-1" ]; then
  DETECT_WAYLAND="wayland"
fi
if [ -z "$DETECT_DESKTOP" ] && command -v pgrep >/dev/null 2>&1; then
  if pgrep -u "$TARGET_UID" -x kwin_wayland >/dev/null 2>&1 || pgrep -u "$TARGET_UID" -x plasmashell >/dev/null 2>&1; then
    DETECT_DESKTOP="KDE"
  elif pgrep -u "$TARGET_UID" -x gnome-shell >/dev/null 2>&1; then
    DETECT_DESKTOP="GNOME"
  fi
fi
if [ "$IMMUTABLE_OS" -eq 0 ] && [ -n "$DETECT_WAYLAND" ] && { [ "$AS_ROOT" -eq 1 ] || [ -n "$SUDO" ]; }; then
  PKG=""
  case "${DETECT_DESKTOP,,}" in
    *kde*) command -v spectacle >/dev/null 2>&1 || PKG=spectacle ;;
    *gnome*) PKG="" ;; # GNOME 42+ nutzt direkt org.freedesktop.portal.Screenshot
    *) if ! command -v grim >/dev/null 2>&1 && ! command -v spectacle >/dev/null 2>&1; then PKG=grim; fi ;;
  esac
  if [ -n "$PKG" ]; then
    warn "Wayland erkannt, installiere $PKG für Screenshots"
    if command -v apt-get >/dev/null 2>&1; then $SUDO apt-get install -y "$PKG" || true
    elif command -v dnf >/dev/null 2>&1; then $SUDO dnf install -y "$PKG" || true
    elif command -v pacman >/dev/null 2>&1; then $SUDO pacman -S --needed --noconfirm "$PKG" || true
    elif command -v zypper >/dev/null 2>&1; then $SUDO zypper install -y "$PKG" || true; fi
  fi
fi

# ---- Laufende Instanzen und alte Varianten sauber entfernen (nie install.sh selbst beenden!)
say "Entferne alte Versionen von SC CargoDeck Capture…"
pkill -u "$TARGET_UID" -f "python.*/cargodeck-scanner\.py" 2>/dev/null || true
pkill -u "$TARGET_UID" -f "^[^ ]*cargodeck-scanner\.py" 2>/dev/null || true
sleep 0.4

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
if [ -e "/usr/local/bin/$APP" ] && { [ "$AS_ROOT" -eq 1 ] || [ -n "$SUDO" ]; }; then
  $SUDO rm -f "/usr/local/bin/$APP" 2>/dev/null || true
fi

# ---- Dateien für den Zielbenutzer installieren
run_as_user mkdir -p "$DEST" "$DEST/ocr" "$DEST/fonts" "$BIN" "$APPS_DIR" "$ICONS_DIR"
cp cargodeck-scanner.py cargodeck-scanner.png "$DEST/"
[ -f cargodeck-scanner-36.png ] && cp cargodeck-scanner-36.png "$DEST/"
[ -f uninstall.sh ] && cp uninstall.sh "$DEST/"

# Schriften für das lokale Flight Deck (Inter & JetBrains Mono)
for f in inter-400.woff2 inter-500.woff2 inter-600.woff2 inter-700.woff2 jbmono-400.woff2 jbmono-600.woff2 OFL-Inter.txt OFL-JetBrainsMono.txt; do
  if [ -f "fonts/$f" ]; then cp "fonts/$f" "$DEST/fonts/"
  elif [ -f "../fonts/$f" ]; then cp "../fonts/$f" "$DEST/fonts/"
  fi
done

# Modelle der Texterkennung (auch bei Ausführung direkt aus git/linux/ finden)
OCR_MISSING=0
for f in det.onnx rec.onnx dict.txt LICENSES.txt; do
  if [ -f "ocr/$f" ]; then cp "ocr/$f" "$DEST/ocr/"
  elif [ -f "$f" ]; then cp "$f" "$DEST/ocr/"
  elif [ -f "../ocr/$f" ]; then cp "../ocr/$f" "$DEST/ocr/"
  elif [ "$f" = "det.onnx" ] || [ "$f" = "rec.onnx" ]; then OCR_MISSING=1
  fi
done
[ "$OCR_MISSING" -eq 1 ] && warn "Hinweis: PaddleOCR-Modelle (det.onnx / rec.onnx) fehlen im Ordner. Nutze das vollständige Release-Archiv für beste Erkennung."

cp cargodeck-scanner.png "$ICON_PATH"

DEST_PY="$DEST/cargodeck-scanner.py"
DEST_SH="'${DEST_PY//\'/\'\\\'\'}'"
cat > "$BIN/$APP" <<EOF
#!/bin/sh
exec python3 $DEST_SH "\$@"
EOF
chmod 0755 "$BIN/$APP" "$DEST/cargodeck-scanner.py"
[ -f "$DEST/uninstall.sh" ] && chmod 0755 "$DEST/uninstall.sh"

# Desktop-Eintrag: App-ID als Dateiname (Portal-Zuordnung), Keywords für KDE/GNOME-Suche, korrekte StartupWMClass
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
Exec="$BIN/$APP"
Icon=$ICON_PATH
Terminal=false
Categories=Game;Utility;
StartupWMClass=cargodeck-scanner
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
Exec="$BIN/$APP" --minimized
Icon=$ICON_PATH
X-GNOME-Autostart-enabled=true
EOF
  chmod 0644 "$CONFIG_HOME/autostart/$APP.desktop"
fi

# Dateieigentümer sicherstellen, falls mit sudo gestartet
if [ "$AS_ROOT" -eq 1 ] && [ "$TARGET_USER" != "root" ]; then
  chown -R "$TARGET_UID:$TARGET_GID" "$DEST" "$BIN/$APP" "$APPS_DIR/$APPID.desktop" "$ICON_PATH" 2>/dev/null || true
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

if ! run_as_user python3 -c "import PIL, PySide6.QtWidgets" 2>/dev/null; then
  err "Installation unvollständig: PySide6 oder Pillow fehlen für Benutzer '$TARGET_USER'. Bitte manuell nachinstallieren: pip install --user PySide6 pillow"
  exit 1
fi

say "Fertig. Starten über das Menü (Suche: cargodeck oder Cargo Deck) oder im Terminal mit: $APP"
USER_PATH="$(run_as_user sh -c 'printf "%s" "$PATH"' 2>/dev/null || printf "%s" "$PATH")"
case ":$USER_PATH:" in *":$BIN:"*) ;; *) warn "Hinweis: $BIN ist nicht im PATH, sonst direkt starten mit: $BIN/$APP" ;; esac
if [ -n "$DETECT_WAYLAND" ]; then
  say "Wayland: Beim ersten Start fragt das System einmal nach den Tastenkürzeln, dort bestätigen."
  say "Alternativ in den Systemeinstellungen ein Tastenkürzel anlegen mit dem Befehl: $BIN/$APP --scan"
fi

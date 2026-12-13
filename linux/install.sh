#!/usr/bin/env bash
# Cargo Deck Price Capture für Linux installieren / install Cargo Deck Price Capture for Linux
# Installiert nur für deinen Benutzer, nach ~/.local. Pakete kommen aus deiner Distribution.
set -e
cd "$(dirname "$0")"
APP=cargodeck-scanner
DEST="$HOME/.local/share/$APP"
APPID=io.github.baneuncutted.CargoDeckScanner
BIN="$HOME/.local/bin"

say(){ printf '\033[1;36m%s\033[0m\n' "$*"; }
warn(){ printf '\033[1;33m%s\033[0m\n' "$*"; }

say "Cargo Deck Price Capture, Installation"

# ---- Pakete: Python mit Qt 6 (PySide6), Pillow, Tesseract mit Englisch, Meldungen
SUDO=""; [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null && SUDO=sudo
if command -v apt-get >/dev/null; then
  $SUDO apt-get update -qq || true
  $SUDO apt-get install -y python3 python3-pil tesseract-ocr tesseract-ocr-eng libnotify-bin
  $SUDO apt-get install -y python3-pyside6.qtwidgets python3-pyside6.qtgui python3-pyside6.qtcore 2>/dev/null || true
  $SUDO apt-get install -y python3-jeepney python3-xlib python3-numpy 2>/dev/null || true
  $SUDO apt-get install -y python3-pynput 2>/dev/null || true
elif command -v dnf >/dev/null; then
  $SUDO dnf install -y python3 python3-pillow tesseract tesseract-langpack-eng libnotify
  $SUDO dnf install -y python3-pyside6 2>/dev/null || true
  $SUDO dnf install -y python3-jeepney python3-xlib python3-numpy python3-onnxruntime 2>/dev/null || true
  $SUDO dnf install -y python3-pynput 2>/dev/null || true
elif command -v pacman >/dev/null; then
  $SUDO pacman -S --needed --noconfirm python python-pillow tesseract tesseract-data-eng libnotify
  $SUDO pacman -S --needed --noconfirm pyside6 2>/dev/null || true
  $SUDO pacman -S --needed --noconfirm python-jeepney python-xlib python-numpy python-onnxruntime 2>/dev/null || true
  $SUDO pacman -S --needed --noconfirm python-pynput 2>/dev/null || true
elif command -v zypper >/dev/null; then
  $SUDO zypper install -y python3 python3-Pillow tesseract-ocr tesseract-ocr-traineddata-english libnotify-tools
  $SUDO zypper install -y python3-pyside6 2>/dev/null || true
  $SUDO zypper install -y python3-jeepney python3-xlib python3-numpy python3-onnxruntime 2>/dev/null || true
  $SUDO zypper install -y python3-pynput 2>/dev/null || true
else
  warn "Paketverwaltung nicht erkannt. Bitte selbst installieren: python3, PySide6, Pillow, tesseract (mit Englisch), notify-send"
fi

pipu(){ python3 -m pip install --user "$@" 2>/dev/null || python3 -m pip install --user --break-system-packages "$@" 2>/dev/null; }

# Moderne Qt-6-Oberfläche (PySide6)
if ! python3 -c "import PySide6.QtWidgets" 2>/dev/null; then
  say "Installiere die neue Oberfläche (PySide6 / Qt 6), das kann einen Moment dauern"
  pipu PySide6 || warn "PySide6 konnte nicht installiert werden. Bitte manuell installieren: pip install --user PySide6"
fi

# Neue Texterkennung (PaddleOCR, wie auf der Website) braucht numpy und onnxruntime
if ! python3 -c "import numpy, onnxruntime" 2>/dev/null; then
  say "Installiere die Texterkennung (numpy, onnxruntime), das kann einen Moment dauern"
  pipu numpy onnxruntime || pipu onnxruntime || \
    warn "onnxruntime ging nicht zu installieren. Price Capture liest dann mit Tesseract, das klappt schlechter."
fi

# Tastenkürzel unter Wayland (KDE, GNOME 48+) laufen über das System Portal, dafür braucht es jeepney (reines Python)
if ! python3 -c "import jeepney" 2>/dev/null; then
  pipu jeepney || warn "jeepney nicht installiert. Tastenkürzel unter Wayland dann über die Systemeinstellungen mit dem Befehl: $APP --scan"
fi

# Tastenkürzel unter X11 brauchen pynput. Ohne evdev, das müsste sonst kompiliert werden (Fedora hat kein fertiges Paket)
if ! python3 -c "import pynput" 2>/dev/null; then
  pipu pynput || pipu --no-deps pynput python-xlib six || \
    warn "pynput nicht installiert. Tastenkürzel dann über die Systemeinstellungen mit dem Befehl: $APP --scan"
fi

# Unter Wayland braucht es ein Screenshot Werkzeug des Desktops
if [ -n "$WAYLAND_DISPLAY" ]; then
  if ! command -v grim >/dev/null && ! command -v spectacle >/dev/null && ! command -v gnome-screenshot >/dev/null && ! command -v flameshot >/dev/null; then
    case "${XDG_CURRENT_DESKTOP,,}" in
      *kde*) PKG=spectacle ;;
      *gnome*) PKG=gnome-screenshot ;;
      *) PKG=grim ;;
    esac
    warn "Wayland erkannt, installiere $PKG für Screenshots"
    if command -v apt-get >/dev/null; then $SUDO apt-get install -y $PKG || true
    elif command -v dnf >/dev/null; then $SUDO dnf install -y $PKG || true
    elif command -v pacman >/dev/null; then $SUDO pacman -S --needed --noconfirm $PKG || true
    elif command -v zypper >/dev/null; then $SUDO zypper install -y $PKG || true; fi
  fi
fi

# ---- Alte Varianten sauber entfernen (Einstellungen in ~/.config/cargodeck bleiben erhalten)
say "Entferne alte Versionen von Cargo Deck Price Capture…"
pkill -f "cargodeck-scanner\.py" 2>/dev/null || true
pkill -f "cargodeck-price-capture" 2>/dev/null || true
sleep 0.4
rm -rf "$DEST" \
       "$HOME/.local/share/cargodeck-price-capture" \
       "$HOME/.local/share/CargoDeckPriceCapture" \
       "$HOME/.local/share/CargoDeckScanner"
rm -f "$BIN/$APP" \
      "$BIN/cargodeck-price-capture" \
      "$HOME/.local/share/applications/$APP.desktop" \
      "$HOME/.local/share/applications/cargodeck-price-capture.desktop" \
      "$HOME/.local/share/applications/$APPID.desktop" \
      "$HOME/.local/share/icons/hicolor/256x256/apps/$APP.png" \
      "$HOME/.local/share/icons/hicolor/256x256/apps/cargodeck-price-capture.png"
if [ -e "/usr/local/bin/$APP" ] && [ -n "$SUDO" ]; then
  $SUDO rm -f "/usr/local/bin/$APP" 2>/dev/null || true
fi

# ---- Dateien
mkdir -p "$DEST" "$BIN" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/256x256/apps"
cp cargodeck-scanner.py cargodeck-scanner.png "$DEST/"
[ -f cargodeck-scanner-36.png ] && cp cargodeck-scanner-36.png "$DEST/"
# Modelle der Texterkennung
mkdir -p "$DEST/ocr"
for f in det.onnx rec.onnx dict.txt LICENSES.txt; do
  if [ -f "ocr/$f" ]; then cp "ocr/$f" "$DEST/ocr/"; elif [ -f "$f" ]; then cp "$f" "$DEST/ocr/"; fi
done
cp cargodeck-scanner.png "$HOME/.local/share/icons/hicolor/256x256/apps/$APP.png"
cat > "$BIN/$APP" <<EOF
#!/bin/sh
exec python3 "$DEST/cargodeck-scanner.py" "\$@"
EOF
chmod +x "$BIN/$APP" "$DEST/cargodeck-scanner.py"
# Name der Desktop Datei = App ID, damit das System die Tastenkürzel und die Screenshot Erlaubnis zuordnen kann
rm -f "$HOME/.local/share/applications/$APP.desktop"
cat > "$HOME/.local/share/applications/$APPID.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Cargo Deck Price Capture
Comment=Star Citizen Handelsterminal lesen und an Cargo Deck senden
Exec=$BIN/$APP
Icon=$APP
Terminal=false
Categories=Game;Utility;
StartupWMClass=Cargodeck-scanner
EOF
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true

say "Fertig. Starten über das Menü (Cargo Deck Price Capture) oder mit: $APP"
case ":$PATH:" in *":$BIN:"*) ;; *) warn "Hinweis: $BIN ist nicht im PATH, sonst mit $BIN/$APP starten" ;; esac
if [ -n "$WAYLAND_DISPLAY" ]; then
  say "Wayland: Beim ersten Start fragt das System nach den Tastenkürzeln, dort bestätigen."
  say "Geht das nicht (älteres GNOME), in den Systemeinstellungen ein Tastenkürzel anlegen mit dem Befehl  $BIN/$APP --scan"
fi

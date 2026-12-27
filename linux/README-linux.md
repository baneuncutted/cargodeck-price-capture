# SC CargoDeck Capture v2.0 für Linux

Native Rust Companion App für [SC CargoDeck](https://sccargodeck.com) unter Linux (Wayland & X11): lokaler Terminal Preis Scanner (PaddleOCR über gebündelte ONNX Runtime), offizielle Star Citizen 5.0 Live Telemetrie, natives Ingame Overlay mit 3D SCU Ladeplan sowie Handy, iPad und Zweitmonitor Flight Deck per QR Code. Benötigt kein Python, kein Qt6 / PySide6, kein pip, kein venv und kein Tesseract. 100 % EAC Safe (kein Memory Read, keine DLL Injection, keine Tastensimulation).

## Funktionen im Überblick

- **Lokaler Terminal Scanner & Game.log Auto Preise:** Liest Handelsterminals vollständig lokal per PaddleOCR (`det.onnx` / `rec.onnx` mit gebündelter `libonnxruntime.so`) oder wertet abgeschlossene Käufe und Verkäufe aus `Game.log` aus. Nur erkannte Preise und ein kleines Kontrollbild verlassen den PC.
- **Star Citizen 5.0 Live Telemetrie (lokal über `127.0.0.1:2942`):** Erkennt Schiff, Standort, System, Orbit, Quantum Flug, Schilde, Treibstoff, Fahrwerk, Rampe, Aufträge, Server FPS (Aufzug Risiko) und Session Gewinn. Passphrase, Pausenmenü, Kampf und Mausposition bleiben 100 % lokal.
- **Natives Ingame Overlay (Wayland LayerShell & X11):** Liegt über Star Citizen (Fullscreen, Borderless & Windowed) auf dem erkannten Spiel Monitor. Zeigt Live Fortschritts Timeline (Standort -> Wegpunkte -> Ziel), Auto Load Status, Schiffs Statusleiste, SCU Kisten Chips, automatischen 3D Ladeplan bei offener Rampe, Smart Lock (Click Through), `5 %` Ghost Transparenz bei Mauskontakt, Auto Hide (Menü, Ladebildschirm, Kampf, Alt Tab), 1 Zeilen Zen HUD, Hold to Peek und OLED Schutz.
- **Handy, iPad & Zweitmonitor Flight Deck:** Lokaler Web Server (standardmäßig nur `127.0.0.1`, optional im Heimnetz per WLAN Schalter und QR Code) mit interaktivem 3D CargoGrid, Live Navigation, Session Ledger, geparkten Schiffen, Raffinerie Timern und CMAT Rechner.
- **6 Seiten Flight Deck Oberfläche (Rust / egui):** Obsidian Dark und ROG White (DE / EN / FR), inklusive Always on Top Nadel, Kompakt Modus und 3 Stufen Telemetrie Doktor.

## Installieren

```bash
tar xzf CargoDeckPriceCapture-linux.tar.gz
cd cargodeck-price-capture-linux
./install.sh
```

Starte `./install.sh` einfach als normaler Benutzer ohne `sudo` (es werden keine Systempakete, kein Python und kein root Zugriff benötigt). Falls du das Skript doch mit `sudo` startest, erkennt es deinen echten Benutzer über `SUDO_USER` und installiert sauber in deinen Benutzerordner (`~/.local`).

Das Skript installiert das native Rust Programm (`cargodeck-scanner-bin`), die gebündelte `libonnxruntime.so`, die PaddleOCR Modelle, den direkten Starter `~/.local/bin/cargodeck-scanner` sowie den Startmenü Eintrag (`io.github.baneuncutted.CargoDeckScanner.desktop`) und aktualisiert die Menü und Icon Caches (inklusive `kbuildsycoca6` unter KDE Plasma 6). Für Screenshots unter Wayland oder X11 nutzt die App automatisch das vorhandene Desktop Portal oder Systemwerkzeuge wie `grim`, `spectacle`, `gnome-screenshot` bzw. `scrot`. Im Startmenü findest du die App unter `cargodeck` oder `SC CargoDeck Capture`.

## Schnellstart

1. Auf [sccargodeck.com](https://sccargodeck.com) unter Einstellungen den 12 stelligen Kopplungscode kopieren und in der App unter **Verbindung & App** eintragen.
2. Für Live Flugdaten und Ingame Overlay in Star Citizen 5.0 unter **Options > Comms / FOIP > Game Telemetry** aktivieren und die Passphrase in der App unter **Telemetrie & Sync** einfügen.
3. Optional **Ingame Overlay** oder **Handy & Tablet** direkt auf der Übersicht einschalten.
4. Am Handelsterminal im Spiel **Strg + Ö** drücken (auf US, UK oder FR Tastaturen automatisch **Strg + F9**). Bei langen Listen einfach runterscrollen und erneut drücken.

## Wayland Tastenkürzel & CLI Befehle

Unter KDE Plasma 6, GNOME 48+ und Hyprland werden globale Tastenkürzel über das XDG Desktop Portal (`GlobalShortcuts`) und parallel über X11 RECORD (XWayland) gebunden. Neue Tasten kannst du direkt in der App setzen oder im System auf folgende Befehle legen:

- `cargodeck-scanner --scan` (Terminal scannen)
- `cargodeck-scanner --overlay` (Ingame Overlay ein/aus)
- `cargodeck-scanner --overlay-lock` (Smart Lock umschalten)
- `cargodeck-scanner --overlay-zen` (1 Zeilen Zen HUD umschalten)
- `cargodeck-scanner --minimized` oder `--tray` (im System Tray starten)

## Entfernen

```bash
./uninstall.sh
```

---

# SC CargoDeck Capture v2.0 for Linux

Native Rust companion app (Wayland & X11) for [SC CargoDeck](https://sccargodeck.com): local trade terminal OCR (PaddleOCR via bundled ONNX Runtime), official Star Citizen 5.0 live telemetry, native ingame overlay with 3D SCU load plan, and a QR powered Phone, iPad & 2nd monitor Flight Deck. Requires zero Python, Qt6 / PySide6, pip, venv, or Tesseract. 100% EAC safe (no memory reads, no DLL injection, no key injection).

## Highlights

- **Local PaddleOCR & Game.log Auto Prices:** Scans terminals locally via bundled ONNX Runtime (`det.onnx` / `rec.onnx` + `libonnxruntime.so`) or watches completed terminal buys and sells in `Game.log`.
- **SC 5.0 Live Telemetry (`127.0.0.1:2942`):** Tracks active ship, location, system, orbit, Quantum travel, shields, fuel, landing gear, cargo ramp, tracked contracts, server FPS (elevator risk) and session profit. Passphrase, pause menu, combat state and mouse position stay 100% local.
- **Native Ingame Overlay (Wayland LayerShell & X11):** Renders directly over Star Citizen (Fullscreen, Borderless & Windowed) on the detected game display with live dashed progress timeline, Auto Load badges, ship status bar, SCU crate breakdown, automatic 3D cargo hold plan when landed with ramp open, click through Smart Lock, 5% hover Ghost fade, Auto Hide, 1 line Zen HUD, Hold to Peek and OLED protection.
- **Phone, iPad & 2nd Monitor Flight Deck:** Local web companion (bound to `127.0.0.1` by default, optional LAN Wi-Fi QR toggle) with interactive 3D CargoGrid, live flight director, session ledger, parked ship breadcrumbs and timers.

## Install & Use

Run `./install.sh` as your normal user without `sudo` (no system packages or Python needed; even under `sudo`, `SUDO_USER` is detected automatically). It installs the native Rust binary, bundled `libonnxruntime.so`, OCR models, `~/.local/bin/cargodeck-scanner`, and desktop entry into `~/.local`. Paste your 12 character pairing code from website Settings, optionally add your Star Citizen 5.0 telemetry passphrase, and press **Ctrl + Ö** (or **Ctrl + F9** on non DE layouts) at trade terminals. On Wayland you can also bind system shortcuts to `cargodeck-scanner --scan`, `--overlay`, `--overlay-lock`, or `--overlay-zen`. Remove cleanly anytime with `./uninstall.sh`.

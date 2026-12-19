# SC CargoDeck Price Capture für Linux

Liest Handelsterminals in Star Citizen lokal auf deinem PC aus (PaddleOCR, bei Bedarf Tesseract als Rückfall) und schickt die erkannten Preise an [SC CargoDeck](https://sccargodeck.com). Hochgeladen werden nur der erkannte Text und ein verkleinertes Kontrollbild für deinen Scan-Check.

## Installieren

```bash
tar xzf CargoDeckPriceCapture-linux.tar.gz
cd cargodeck-price-capture-linux
./install.sh
```

Starte `./install.sh` am besten normal ohne `sudo`. Das Skript holt sich bei Bedarf selbst Rechte für Pakete. Falls du es doch mit `sudo` startest, erkennt es deinen echten Benutzer über `SUDO_USER` und installiert trotzdem sauber in deinen Benutzerordner.

Das Skript richtet Qt 6 (`PySide6`), `Pillow`, `numpy`, `onnxruntime`, `tesseract` und das passende Screenshot-Tool für Wayland ein. Danach aktualisiert es den Menü-Cache (auch `kbuildsycoca6` unter KDE Plasma 6). Im Startmenü findest du die App sofort unter `cargodeck` oder `Cargo Deck Price Capture`.

## Benutzen

1. Auf [sccargodeck.com](https://sccargodeck.com) unter Einstellungen den 12-stelligen Kopplungscode holen und in die App einfügen.
2. Auf Starten klicken.
3. Im Spiel am Terminal **Strg + Ö** drücken (auf US-, UK- oder FR-Tastaturen automatisch **Strg + F9**). Ein kurzer Ton bestätigt den Scan.
4. Gibt es weiter unten noch mehr Waren, einfach runterscrollen und nochmal drücken. Alle Bilder landen zusammen im selben Scan-Check.

Mit der Nadel oben rechts bleibt das Fenster normal gross im Vordergrund (unter KDE Plasma 6 Wayland über KWin und unter X11 direkt). Direkt daneben liegt der Knopf für den kleinen Kompakt-Modus.

Unter Wayland (KDE Plasma, GNOME 48+, Hyprland) fragt dein Desktop beim ersten Start einmal nach der Freigabe für das globale Tastenkürzel. Alternativ kannst du dir im System ein eigenes Kürzel auf `cargodeck-scanner --scan` legen.

## Entfernen

```bash
./uninstall.sh
```

---

# SC CargoDeck Price Capture for Linux

Reads Star Citizen trade terminals locally on your PC using PaddleOCR (with Tesseract as fallback) and sends recognized prices and stock to [SC CargoDeck](https://sccargodeck.com). Only the extracted text and a small preview image for your scan check leave your machine.

Run `./install.sh` as your normal user. Even if you run it with `sudo`, it detects `SUDO_USER`, installs into your home folder, adds `cargodeck` as a search keyword and refreshes the KDE and GNOME menu cache.

Paste the 12-character pairing code from website Settings, click Start, and press **Ctrl + Ö** (or **Ctrl + F9** on non-DE keyboards) at a trade terminal in game. Scroll down and press again for long lists. Use the pin button to keep the full window on top, or the compact toggle next to it for the small card.

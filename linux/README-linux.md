# Cargo Deck Price Capture für Linux

Liest Handelsterminals in Star Citizen lokal per Texterkennung (PaddleOCR, Fallback Tesseract) und schickt Preise und Bestand an [SC CargoDeck](https://sccargodeck.com). An die Seite gehen nur der erkannte Text und ein verkleinertes Nachweisbild.

## Installieren

```bash
tar xzf CargoDeckPriceCapture-linux.tar.gz
cd cargodeck-price-capture-linux
./install.sh
```

Starte `./install.sh` als normaler Benutzer (ohne `sudo`, das Skript fragt bei Bedarf selbst danach). Falls du es doch mit `sudo ./install.sh` startest, erkennt das Skript deinen Benutzer über `SUDO_USER` und installiert trotzdem sauber in dein Home-Verzeichnis.

Das Skript richtet Python mit Qt 6 (`PySide6`), `Pillow`, `numpy`, `onnxruntime`, `Tesseract` und unter Wayland das passende Screenshot-Werkzeug ein, aktualisiert die Menü- und Icon-Caches (inkl. KDE Plasma 6 `kbuildsycoca6`) und legt die App unter `~/.local` ab. Im Startmenü findest du sie sofort unter `cargodeck` oder `Cargo Deck Price Capture`.

## Benutzen

1. Auf [sccargodeck.com](https://sccargodeck.com) unter Einstellungen den 12-stelligen Code kopieren und in der App eintragen.
2. Starten drücken.
3. Im Spiel am Terminal **Strg + Ö** (auf US/UK/FR-Tastaturen automatisch **Strg + F9**) drücken. Ein kurzer Ton bestätigt die Aufnahme.
4. Weitere Waren weiter unten einfach runterscrollen und erneut drücken. Alle Bilder einer Serie landen zusammen im selben Scan-Check auf Cargo Deck.

- **Anpinnen (Nadel-Symbol)**: Fixiert das Fenster im Vordergrund (bleibt in voller Größe offen). Unter KDE Plasma 6 Wayland über KWin und unter X11 direkt.
- **Kompakt-Modus (Symbol neben der Nadel)**: Verkleinert die App optional auf eine kompakte Karte immer im Vordergrund.
- **Wayland (KDE Plasma, GNOME 48+, Hyprland)**: Beim ersten Start fragt dein Desktop einmal nach der Freigabe für das globale Tastenkürzel. Alternativ ein System-Tastenkürzel mit dem Befehl `cargodeck-scanner --scan` anlegen.

## Entfernen

```bash
./uninstall.sh
```

---

# Cargo Deck Price Capture for Linux

Reads Star Citizen trade terminals locally using PaddleOCR (with Tesseract fallback) and sends prices and stock to [SC CargoDeck](https://sccargodeck.com). Only recognized text and a downscaled proof image are uploaded.

Run `./install.sh` as your normal user (even if started with `sudo ./install.sh`, the script resolves `SUDO_USER` and installs into your user home, adds desktop search keywords including `cargodeck`, and refreshes KDE/GNOME caches). Paste the 12-character pairing code from website Settings, press Start, and press **Ctrl + Ö** (or **Ctrl + F9** on non-DE keyboards) at any trade terminal in game. Scroll down and repeat for more rows. Use the **Pin** button to keep the window fixed on top in full size, or the **Compact** toggle next to it for the small always-on-top card.

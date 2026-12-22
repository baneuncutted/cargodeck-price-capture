# SC CargoDeck Capture

Kleine App für Windows und Linux zu [SC CargoDeck](https://sccargodeck.com). Sie liest Preise und Bestand direkt vom Handelsterminal in Star Citizen und schickt die Zeilen an deine offene Browser-Seite.

Die Texterkennung läuft komplett auf deinem PC. Es geht nichts an UEX.

## Herunterladen

- Windows, am einfachsten im [Microsoft Store](https://apps.microsoft.com/detail/9NBLSBNSKGFL). Updates kommen dort von selbst.
- Windows ohne Store, rechts unter **Releases** die `CargoDeckPriceCapture.exe` laden und direkt starten. Eine Installation braucht es nicht.
- Linux, rechts unter **Releases** die `CargoDeckPriceCapture-linux.tar.gz` laden, entpacken und `./install.sh` ausführen. Die Details stehen in `linux/README-linux.md`.

Bei der Datei von GitHub zeigt Windows beim ersten Start oft eine SmartScreen-Warnung, weil die Datei kein teures Zertifikat hat. Dort auf **Weitere Informationen** und **Trotzdem ausführen** klicken. Die exe wird direkt von GitHub aus genau diesem Code gebaut, die Prüfsumme steht beim Release in `SHA256.txt`.

## So funktioniert es

1. Auf SC CargoDeck unter **Einstellungen** den Kopplungscode kopieren.
2. Code in CargoDeck Capture einfügen und auf **Starten** klicken.
3. Im Spiel am Handelsterminal **Linke Strg + Ö** drücken (auf US- oder FR-Tastaturen **Strg + F9**).

Ein kurzer Ton sagt dir, dass das Bild gemacht wurde. Hat das Terminal weiter unten noch mehr Waren, einfach runterscrollen und nochmal drücken. Alle Scans landen zusammen im selben Scan-Check auf der Seite.

Alternativ kannst du die Automatik einschalten (**Linke Strg + Ä** bzw. **Strg + F10**). Sie schaut alle paar Sekunden kurz aufs Bild und scannt nur, wenn wirklich ein Handelsterminal offen ist.

Star Citizen sollte im Modus **Rahmenloses Fenster** laufen. Im echten Vollbild bleibt der Screenshot schwarz.

## Fenster anpinnen und Kompakt-Modus

Oben rechts kannst du die Sprache zwischen Deutsch, Englisch und Französisch umschalten.

Mit der Nadel bleibt das Fenster in normaler Grösse im Vordergrund. Direkt daneben liegt der Knopf für den kleinen Kompakt-Modus, falls die App nur eine kleine Karte über dem Spiel sein soll.

## Overlay im Spiel (Windows, Beta)

Das Overlay zeigt deine aktive Route von SC CargoDeck klein über dem Spiel. Ein Klick auf einen Stopp zeigt Ware, SCU und Preise. Über **Routen** kannst du auch angepinnte Routen direkt starten.

Mit **Strg + Alt + O** schaltest du das Overlay ein und aus. Mit **Strg + Alt** und den Pfeiltasten bedienst du es ohne Maus. Das Spiel verliert dabei nie den Fokus.

## Was die App macht und was nicht

- Macht nur einen Screenshot vom aktiven Fenster, wenn du die Taste drückst oder die Automatik läuft.
- Liest den Text lokal auf deinem PC mit PaddleOCR (die Modelle liegen im Ordner `ocr`). Klappt das mal nicht, springt unter Windows die eingebaute OCR ein und unter Linux Tesseract.
- Schickt nur den erkannten Text und ein verkleinertes Kontrollbild an deinen Browser. Dauerhaft gespeichert wird kein Screenshot.
- Greift nicht ins Spiel ein, drückt keine Tasten und liest keinen Spielspeicher aus.
- Liest keine Spieldateien, ausser du schaltest das Einlesen von Käufen aus der `Game.log` selbst ein. Dann gehen nur Ort, Shop, Ware, Preis, Menge und Uhrzeit raus.
- Speichert deine Einstellungen lokal in `%APPDATA%\CargoDeck\scanner.json` (Windows) bzw. `~/.config/cargodeck-scanner/config.json` (Linux).

## Selbst bauen (Windows)

.NET 8 SDK installieren und folgenden Befehl ausführen.

```
dotnet publish CargoDeckScanner.csproj -c Release -o out
```

## Hinweis

Privates Fanprojekt, nicht mit Cloud Imperium Games verbunden.

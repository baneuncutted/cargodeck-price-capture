#!/usr/bin/env python3
# SC CargoDeck Capture für Linux
# Liest das Star Citizen Handelsterminal per Texterkennung (PaddleOCR, bei Bedarf Tesseract) und schickt die Preise an Cargo Deck.
# Alles läuft lokal, an die Seite gehen nur der erkannte Text und ein verkleinertes Bild.
import base64, codecs, fcntl, hashlib, heapq, hmac, http.server, importlib.util, io, json, math, os, queue, re, shlex, shutil, signal, socket, struct, subprocess, sys, tarfile, tempfile, threading, time, urllib.error, urllib.parse, urllib.request, wave, zlib
from collections import deque
from concurrent.futures import ThreadPoolExecutor

# SC 5.0 Live-Telemetrie, 2D Cargo Grid & Phone/Tablet QR-Co-Pilot direkt eingebettet (1-Datei-Auto-Update-kompatibel)

VERSION = "1.14.1"
GITHUB_REPO = "baneuncutted/cargodeck-price-capture"
APP = "cargodeck-scanner"
WHATS_NEW = {
    "de": [
        "Automatischer 3D SCU Ladeplan im Overlay bei offener Frachtrampe (Deck, Multi Bay, Caterpillar, Hull Spindel)",
        "Handy, iPad & Zweitmonitor Flight Deck per QR Code (Opt In, 0 Overlay Pixel, interaktives Cargo Grid)",
        "SC 5.0 Server Health & Aufzug Risiko, Pre Flight Chips, 1 Zeilen Zen HUD, Hold to Peek & OLED Schutz",
        "True Net Profit Session Ledger, Auto Schiffsorte, leiser Audio Co Pilot, HDR OCR Schutz & Telemetrie Doktor",
    ],
    "en": [
        "Automatic 3D SCU load plan in the overlay when landed with cargo ramp open (Deck, Multi Bay, Caterpillar, Hull spindle)",
        "Phone, iPad & 2nd monitor QR Flight Deck (Opt In, 0 overlay pixels, interactive cargo grid)",
        "SC 5.0 Server Health & freight elevator risk, pre flight chips, 1 line Zen HUD, Hold to Peek & OLED protection",
        "True Net Profit session ledger, auto parked ship breadcrumbs, quiet audio co pilot, HDR OCR guard & telemetry doctor",
    ],
    "fr": [
        "Plan de chargement 3D SCU automatique dans l'overlay rampe ouverte (Pont, Multi Baies, Caterpillar, Hull)",
        "Flight Deck QR pour mobile, iPad et 2e écran (Opt In, 0 pixel d'overlay, grille cargo interactive)",
        "Santé serveur SC 5.0 & risque ascenseur, alertes pré vol, HUD Zen 1 ligne, Hold to Peek & protection OLED",
        "Journal profit net réel, repères vaisseaux garés, co pilote audio discret, garde HDR OCR & docteur télémétrie",
    ],
}
CODE_RE = re.compile(r"^[A-Z2-9]{12}$")
TERMINAL_WORDS = re.compile(r"COMMODIT|SHOP INVENTOR|LOCAL MARKET|IN DEMAND|YOUR INVENTOR|SHOP QUANTIT", re.I)
TERM_WORD = re.compile(r"SCU|INVENT|QUANTIT|CARGO|DEMAND|COMMODIT|BALANCE|MARKET|SHOP", re.I)
PRICE_LINE = re.compile(r"\S\s*/\s*[S5$s][CcGgOo]?|[¤Ä]\s*\S")

CONF_DIR = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "cargodeck")
CONF_FILE = os.path.join(CONF_DIR, "scanner.json")
RUN_DIR = os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir()

def _private_run_dir():
    """Gibt ein privates, UID-eigenes 0o700 Laufzeitverzeichnis zurück (sicher auch bei /tmp Fallback)."""
    uid = os.getuid()
    base = os.environ.get("XDG_RUNTIME_DIR")
    cand = os.path.join(base, "cargodeck") if (base and os.path.isdir(base)) else os.path.join(tempfile.gettempdir(), f"cargodeck-{uid}")
    try:
        if os.path.lexists(cand):
            st = os.lstat(cand)
            if not os.path.isdir(cand) or os.path.islink(cand) or st.st_uid != uid:
                cand = tempfile.mkdtemp(prefix=f"cargodeck-{uid}-")
            else:
                try: os.chmod(cand, 0o700)
                except OSError: pass
        else:
            os.makedirs(cand, mode=0o700, exist_ok=True)
            try: os.chmod(cand, 0o700)
            except OSError: pass
        return cand
    except Exception:
        return tempfile.mkdtemp(prefix=f"cargodeck-{uid}-")

SOCK = os.path.join(RUN_DIR, APP + "-" + str(os.getuid()) + ".sock")

# ---------------------------------------------------------------- Sprache (DE / EN / FR)
TEXT = {
    "title": ("SC CargoDeck Capture", "SC CargoDeck Capture", "SC CargoDeck Capture"),
    "subtitle": ("Capture", "Capture", "Capture"),
    "scan_now": ("Jetzt scannen", "Scan now", "Scanner maintenant"),
    "scan_short": ("Scannen", "Scan", "Scanner"),
    "last_title": ("Letzter Scan", "Last scan", "Dernier scan"),
    "last_none": ("Noch nichts gescannt", "Nothing scanned yet", "Aucun scan pour l'instant"),
    "last_ok": ("{n} Preise um {t}", "{n} prices at {t}", "{n} prix à {t}"),
    "last_look": ("Im Browser auf Cargo Deck prüfen und übernehmen.", "Review and apply on Cargo Deck in your browser.", "Vérifie et valide sur Cargo Deck dans ton navigateur."),
    "conn_title": ("Verbindung", "Connection", "Connexion"),
    "code_lbl": ("Kopplungscode", "Pairing code", "Code d'appairage"),
    "code_hint": ("Findest du auf sccargodeck.com unter Einstellungen und CargoDeck Capture.", "Found on sccargodeck.com under Settings and CargoDeck Capture.", "Disponible sur sccargodeck.com dans Paramètres et CargoDeck Capture."),
    "keys_hint": ("Unter Wayland fragt dein Desktop beim Start einmal nach der Taste. Alternativ ein System-Tastenkürzel mit diesem Befehl anlegen.", "On Wayland your desktop asks once for shortcut permission on start. Alternatively create a system shortcut with this command.", "Sous Wayland, ton bureau demande une fois l'autorisation au démarrage. Sinon crée un raccourci système avec cette commande."),
    "copy_cmd": ("Kopieren", "Copy", "Copier"),
    "copied": ("Kopiert", "Copied", "Copié"),
    "engine_load": ("Wird geladen…", "Loading…", "Chargement…"),
    "engine_paddle_s": ("PaddleOCR aktiv, läuft komplett lokal auf deinem PC", "PaddleOCR active, runs completely locally on your PC", "PaddleOCR actif, tourne uniquement sur ton PC"),
    "engine_tess_s": ("Tesseract aktiv, führe install.sh für PaddleOCR aus", "Tesseract active, run install.sh for PaddleOCR", "Tesseract actif, lance install.sh pour PaddleOCR"),
    "sub_hot": ("Drücke {k} am Handelsterminal im Spiel.", "Press {k} at the trade terminal in game.", "Appuie sur {k} devant un terminal en jeu."),
    "sub_stopped": ("Drücke auf Starten, dann wartet CargoDeck Capture auf deine Taste.", "Press Start, then CargoDeck Capture waits for your hotkey.", "Clique sur Démarrer pour attendre ta touche de scan."),
    "badge_idle": ("Standby", "Standby", "Veille"),
    "badge_live": ("Aktiv", "Active", "Actif"),
    "badge_busy": ("Liest…", "Reading…", "Lecture…"),
    "badge_err": ("Prüfen", "Check", "Vérifier"),
    "badge_wait": ("Wartet", "Waiting", "En attente"),
    "pin_on_tip": ("Immer im Vordergrund anpinnen (Fenstergröße bleibt)", "Pin always on top (keeps window size)", "Épingler au premier plan (garde la taille)"),
    "pin_off_tip": ("Vordergrund-Fixierung lösen", "Unpin from top", "Détacher du premier plan"),
    "compact_tip": ("Kompakt-Modus (kleine schwebende Karte)", "Compact mode (small floating card)", "Mode compact (mini-carte flottante)"),
    "expand_tip": ("Zurück zum großen Fenster", "Back to full window", "Revenir à la fenêtre complète"),
    "topmost_wayland_note": ("Fixiert im Vordergrund. Falls dein Wayland-Desktop das blockiert, in den Fensterregeln „Immer im Vordergrund“ aktivieren.", "Pinned on top. If your Wayland desktop blocks programmatic pinning, enable Keep Above in window rules.", "Épinglé au premier plan. Si ton bureau Wayland le bloque, active « Toujours au-dessus » dans les règles de fenêtre."),

    "help_title": ("In 4 Schritten startklar", "Ready in 4 steps", "Prêt en 4 étapes"),
    "stat1_v": ("100 % lokal", "100% local", "100 % local"),
    "stat1_l": ("Keine Bild-Ablage", "No saved shots", "Sans stockage"),
    "stat2_v": ("PaddleOCR", "PaddleOCR", "PaddleOCR"),
    "stat2_l": ("Stanton, Pyro, Nyx", "Stanton, Pyro, Nyx", "Stanton, Pyro, Nyx"),
    "stat3_v": ("4 Min Serie", "4 min batch", "Lot 4 min"),
    "stat3_l": ("Scrollen kombiniert", "Scroll combines", "Défilement combiné"),
    "h1_t": ("Code holen", "Get your pairing code", "Récupérer le code"),
    "h1": ("Öffne sccargodeck.com im Browser, geh auf Einstellungen und kopiere den 12-stelligen Code unter CargoDeck Capture.", "Open sccargodeck.com in your browser, open Settings and copy the 12-character code under CargoDeck Capture.", "Ouvre sccargodeck.com, va dans Paramètres et copie le code à 12 caractères sous CargoDeck Capture."),
    "h2_t": ("Code eintragen und starten", "Paste code and start", "Coller le code et démarrer"),
    "h2": ("Füge den Code hier unter Einstellungen ein und drücke Starten. Unter Wayland einmal den System-Dialog für die Taste bestätigen.", "Paste the code under Settings and press Start. On Wayland confirm the system shortcut prompt once.", "Colle le code dans Paramètres puis clique sur Démarrer. Sous Wayland, confirme le raccourci système une fois."),
    "h3_t": ("Am Terminal scannen", "Scan at the terminal", "Scanner au terminal"),
    "h3": ("Drücke {k} vor dem Handelsterminal. Ein leiser Ton bestätigt die Aufnahme. Bei langen Listen einfach runterscrollen und erneut drücken.", "Press {k} in front of the trade terminal. A soft tone confirms capture. Scroll down and press again for long lists.", "Appuie sur {k} devant le terminal. Un son discret confirme la capture. Fais défiler et réappuie pour les longues listes."),
    "h4_t": ("Im Browser übernehmen", "Review and apply", "Valider sur le site"),
    "h4": ("Der Scan-Check öffnet sich auf Cargo Deck und fasst alle Bilder einer Serie zusammen. Kurz prüfen, übernehmen, fertig.", "Scan Check opens on Cargo Deck and merges every shot in your series. Review once, apply, done.", "Le Scan Check s'ouvre sur Cargo Deck et regroupe toutes tes captures. Vérifie, valide, terminé."),
    "tips_title": ("Wichtige Hinweise", "Quick reference", "À savoir"),
    "tip1_k": ("Anpinnen (Nadel)", "Pin (pushpin)", "Épingle"),
    "tip1": ("Fixiert das große Fenster im Vordergrund. Der Kompakt-Knopf direkt daneben verkleinert es optional zur Mini-Karte.", "Keeps the full window fixed on top. The compact icon right next to it optionally shrinks it to a mini card.", "Garde la fenêtre complète au premier plan. Le bouton compact juste à côté réduit en mini-carte si tu veux."),
    "tip2_k": ("Station sofort klar", "Instant station match", "Station détectée"),
    "tip2": ("Auf der Website einmal „Ich bin hier“ setzen, dann erkennt der Scan-Check deine Station ohne Nachfragen.", "Click “I'm here” on your station on the website so Scan Check matches your station immediately.", "Indique « Je suis ici » sur ta station sur le site pour une reconnaissance immédiate."),
    "tip3_k": ("Wayland-Fallback", "Wayland fallback", "Secours Wayland"),
    "tip3": ("Falls dein Desktop keine Portal-Tasten zeigt, in den Systemeinstellungen ein Kürzel mit cargodeck-scanner --scan anlegen.", "If your desktop does not show portal shortcuts, bind cargodeck-scanner --scan in system keyboard settings.", "Si ton bureau n'affiche pas le portail, lie cargodeck-scanner --scan dans les raccourcis système."),
    "tip4_k": ("Multi-Monitor", "Multi-monitor", "Multi-écrans"),
    "tip4": ("Der Bildschirm mit dem Terminal wird automatisch gewählt. Unter Einstellungen kannst du auch fest einen Bildschirm wählen.", "The display showing the terminal is picked automatically, or choose a fixed display under Settings.", "L'écran du terminal est choisi automatiquement, ou fixe un écran précis dans Paramètres."),
    "open_site": ("sccargodeck.com öffnen", "Open sccargodeck.com", "Ouvrir sccargodeck.com"),

    "site": ("Website Adresse", "Website address", "Adresse du site"),
    "code": ("Code von der Website", "Code from website", "Code du site"),
    "k_scan": ("Scan Taste", "Scan key", "Touche de scan"),
    "record": ("Taste setzen", "Set key", "Définir"),
    "press": ("Drücken…", "Press key…", "Appuie…"),
    "sounds": ("Leise Bestätigungstöne", "Soft confirmation sounds", "Sons de confirmation discrets"),
    "notify": ("Desktop Benachrichtigungen", "Desktop notifications", "Notifications bureau"),
    "topmost": ("Immer im Vordergrund", "Always on top", "Toujours au premier plan"),
    "autostart": ("Mit dem System starten", "Start with system", "Lancer au démarrage"),
    "start": ("Starten", "Start", "Démarrer"),
    "stop": ("Stoppen", "Stop", "Arrêter"),
    "testshot": ("Screenshot testen", "Test screenshot", "Tester capture"),
    "shot": ("Aufnahme und Bildschirm", "Capture and display", "Capture et écran"),
    "screen": ("Bildschirm", "Display", "Écran"),
    "scr_auto": ("Automatisch (mit Spiel)", "Automatic (game display)", "Automatique (écran du jeu)"),
    "scr_all": ("Alle Bildschirme", "All displays", "Tous les écrans"),
    "stopped": ("Gestoppt", "Stopped", "Arrêté"),
    "ready": ("Bereit", "Ready", "Prêt"),
    "running_hot": ("Läuft", "Running", "En cours"),
    "reading": ("Lese Terminal…", "Reading terminal…", "Lecture du terminal…"),
    "bad_url": ("Website-Adresse prüfen", "Check website address", "Vérifie l'adresse du site"),
    "bad_code": ("Code fehlt oder falsch (12 Zeichen von der Website)", "Code missing or invalid (12 characters from website)", "Code manquant ou invalide (12 caractères)"),
    "no_tess": ("Tesseract fehlt. Bitte install.sh ausführen.", "Tesseract missing. Please run install.sh.", "Tesseract manquant. Lance install.sh."),
    "no_shot": ("Kein Screenshot-Tool gefunden (grim, spectacle oder Portal aktivieren).", "No screenshot tool found (install grim, spectacle or enable desktop portal).", "Aucun outil de capture trouvé (installe grim, spectacle ou active le portail)."),
    "held": ("Bild gemacht, wird gleich gelesen ({n} warten)", "Screenshot taken, reading next ({n} queued)", "Capture prise, lecture en attente ({n})"),
    "sent_ok": ("{n} Preise erkannt{st}", "{n} prices recognized{st}", "{n} prix reconnus{st}"),
    "sent_look": ("{n} Preise erkannt{st}, schau auf die Seite", "{n} prices recognized{st}, check the website", "{n} prix reconnus{st}, vérifie sur le site"),
    "q_title": ("{n} Scans warten", "{n} scans waiting", "{n} scans en attente"),
    "q_title1": ("1 Scan wartet", "1 scan waiting", "1 scan en attente"),
    "q_sub": ("Öffne Cargo Deck im Browser, dann werden sie automatisch übertragen.", "Open Cargo Deck in your browser to upload them automatically.", "Ouvre Cargo Deck dans ton navigateur pour les envoyer automatiquement."),
    "q_log": ("Website nicht offen, Scan zwischengespeichert ({n} warten)", "Website closed, scan queued ({n} waiting)", "Site fermé, scan en file ({n} en attente)"),
    "q_code": ("{n} gespeicherte Scans warten auf den Browser", "{n} queued scans waiting for browser", "{n} scans en attente du navigateur"),
    "q_notify": ("Scan zwischengespeichert. Öffne Cargo Deck im Browser zum Übertragen.", "Scan queued. Open Cargo Deck in your browser to upload.", "Scan en attente. Ouvre Cargo Deck dans ton navigateur."),
    "q_sent": ("{n} gespeicherte Scans übertragen, prüf sie auf der Website", "{n} queued scans uploaded, review on the website", "{n} scans en attente envoyés, vérifie sur le site"),
    "rate_wait": ("Zu viele Anfragen, kurze Pause (60 s)", "Too many requests, pausing briefly (60s)", "Trop de requêtes, courte pause (60 s)"),
    "no_term": ("Kein Terminal erkannt", "No terminal recognized", "Aucun terminal reconnu"),
    "send_fail": ("Senden fehlgeschlagen", "Sending failed", "Échec de l'envoi"),
    "ocr_fail": ("Texterkennung fehlgeschlagen", "Text recognition failed", "Échec de la reconnaissance"),
    "paddle_fail": ("PaddleOCR ging nicht, nutze Tesseract", "PaddleOCR failed, using Tesseract", "Échec PaddleOCR, passage sur Tesseract"),
    "engine_paddle": ("Texterkennung bereit (PaddleOCR, lokal)", "Text recognition ready (PaddleOCR, local)", "Reconnaissance prête (PaddleOCR, local)"),
    "engine_tess": ("Nutze Tesseract. Für PaddleOCR bitte install.sh ausführen.", "Using Tesseract. Run install.sh for PaddleOCR.", "Utilise Tesseract. Lance install.sh pour PaddleOCR."),
    "saved": ("Gespeichert", "Saved", "Enregistré"),
    "shot_ok": ("Screenshot mit {m}, {w} × {h} Pixel", "Screenshot via {m}, {w} × {h} px", "Capture via {m}, {w} × {h} px"),
    "shot_saved": ("Zum Prüfen gespeichert in {p}", "Saved for checking at {p}", "Enregistré pour test dans {p}"),
    "hk_x11": ("Tastenkürzel aktiv", "Hotkeys active", "Raccourcis actifs"),
    "hk_none": ("Globale Tasten gehen hier nicht direkt. System-Kürzel anlegen mit", "Global hotkeys unavailable here. Create a system shortcut with", "Raccourcis globaux indisponibles ici. Crée un raccourci système avec"),
    "hk_portal": ("System-Tastenkürzel aktiv ({k})", "System hotkeys active ({k})", "Raccourcis système actifs ({k})"),
    "hk_portal_wait": ("Tastenkürzel werden beim System angemeldet. Falls ein Fenster erscheint, dort bestätigen.", "Registering hotkeys with the system. Confirm the dialog if one appears.", "Inscription des raccourcis système. Confirme la fenêtre si elle apparaît."),
    "hk_portal_no": ("Tastenkürzel im System-Fenster abgelehnt.", "Hotkeys declined in system dialog.", "Raccourcis refusés dans la fenêtre système."),
    "hk_portal_unset": ("noch keine Taste gesetzt", "no key bound yet", "aucune touche définie"),
    "hk_portal_err": ("System-Tastenkürzel gingen nicht", "System hotkeys failed", "Échec des raccourcis système"),
    "hk_game": ("Zusätzlich direkt im Spiel-Fenster aktiv", "Also active directly in game window", "Également actif dans la fenêtre du jeu"),
    "log": ("Verlauf", "Activity", "Journal"),
    "keys_swapped": ("Taste nicht auf deiner Tastatur, jetzt {k} zum Scannen", "Key missing on keyboard, now using {k} to scan", "Touche absente, utilisation de {k} pour scanner"),
    "lang": ("Sprache", "Language", "Langue"),
    "already": ("CargoDeck Capture läuft schon.", "CargoDeck Capture is already running.", "CargoDeck Capture est déjà lancé."),
    "started": ("Gestartet", "Started", "Démarré"),
    "tray_open": ("Fenster öffnen", "Open window", "Ouvrir la fenêtre"),
    "tray_pin": ("Immer im Vordergrund", "Always on top", "Toujours au premier plan"),
    "tray_compact": ("Kompakt-Modus", "Compact mode", "Mode compact"),
    "tray_quit": ("Beenden", "Quit", "Quitter"),
    "upd_title": ("Version und Updates", "Version and updates", "Version et mises à jour"),
    "upd_avail": ("Update verfügbar · v{v}", "Update available · v{v}", "Mise à jour · v{v}"),
    "upd_btn": ("Jetzt updaten", "Update now", "Mettre à jour"),
    "upd_check": ("Auf Updates prüfen", "Check for updates", "Vérifier les mises à jour"),
    "upd_checking": ("Prüfe…", "Checking…", "Vérification…"),
    "upd_current": ("Aktuell", "Up to date", "À jour"),
    "upd_badge_new": ("v{v} neu", "v{v} new", "v{v} dispo"),
    "upd_dl": ("Lade v{v}… {p} %", "Downloading v{v}… {p}%", "Téléchargement v{v}… {p} %"),
    "upd_inst": ("Alte Version entfernen und installieren…", "Removing old version and installing…", "Nettoyage et installation…"),
    "upd_done": ("Update auf v{v} installiert, starte neu…", "Updated to v{v}, restarting…", "Mis à jour vers v{v}, redémarrage…"),
    "upd_fail": ("Update fehlgeschlagen ({e})", "Update failed ({e})", "Échec de la mise à jour ({e})"),
    "upd_none": ("Du nutzt bereits die neueste Version (v{v}).", "You are already on the latest version (v{v}).", "Tu utilises déjà la dernière version (v{v})."),
    "upd_err": ("Update-Prüfung fehlgeschlagen.", "Could not check for updates.", "Impossible de vérifier les mises à jour."),
    "news_title": ("Neu in v{v}", "What's new in v{v}", "Nouveautés v{v}"),
    "news_btn": ("Neuheiten", "What's new", "Nouveautés"),
    "news_ok": ("Verstanden", "Got it", "Compris"),

    # In-Game Overlay & SC 5.0 Live-Telemetrie
    "ov_active": ("Aktive Route", "Active route", "Route active"),
    "ov_contract_head": ("Aktiver Auftrag", "Active contract", "Contrat actif"),
    "ov_orbit_live": ("Live Flug", "Live flight", "Vol en direct"),
    "ov_qt_head": ("Quantum Flug", "Quantum travel", "Vol Quantum"),
    "ov_near_dest": ("Im Anflug", "Approaching", "Approche"),
    "ov_act_load": ("Vor Ort · Fracht einladen", "On site · Load cargo", "Sur place · Charger le fret"),
    "ov_act_deliver": ("Vor Ort · Fracht abgeben", "On site · Deliver cargo", "Sur place · Livrer le fret"),
    "ov_act_grid_hint": ("Landen & Rampe öffnen für 3D Ladeplan", "Land & open ramp for 3D load plan", "Atterrir & ouvrir rampe pour plan 3D"),
    "ov_alt_short": ("Höhe {a}", "Alt {a}", "Alt {a}"),
    "ov_nav_head": ("Flug · Navigation", "Flight · Navigation", "Vol · Navigation"),
    "ov_nav_go": ("Anfliegen", "Fly to", "Cap sur"),
    "ov_nav_goal": ("Ziel", "Goal", "Cible"),
    "ov_nav_here_tag": ("Vor Ort", "On site", "Sur place"),
    "ov_nav_climb": ("Steigen", "Climb", "Monter"),
    "ov_autoload": ("Auto Load", "Auto Load", "Auto Load"),
    "ov_sys_keys": ("System Kürzel", "System keys", "Raccourcis OS"),
    "hk_need_mod": ("Mit Strg/Alt oder F1 bis F12", "Use Ctrl/Alt or F1 to F12", "Avec Ctrl/Alt ou F1 à F12"),
    "hk_saved": ("Tastenkürzel gespeichert: {k}", "Shortcut saved: {k}", "Raccourci enregistré : {k}"),
    "hk_dup": ("Tastenkürzel schon belegt: {k}", "Shortcut already in use: {k}", "Raccourci déjà utilisé : {k}"),
    "ov_on": ("AN", "ON", "ON"),
    "ov_off": ("AUS", "OFF", "OFF"),
    "ov_zen_prev": ("ZEN HUD · 1 ZEILE", "ZEN HUD · 1 LINE", "ZEN HUD · 1 LIGNE"),
    "ov_free_prev": ("Frei bewegbar", "Free move", "Déplacement libre"),
    "ov_nav_then": ("danach", "next", "ensuite"),
    "ov_nav_jump": ("Sprung", "Jump", "Saut"),
    "ov_nav_tunnel": ("Jump → {s}", "Jump → {s}", "Saut → {s}"),
    "ov_esc_drag": ("ESC · Ziehen", "ESC · Drag", "ESC · Glisser"),
    "ov_pos_reset": ("Standard", "Reset", "Défaut"),
    "ov_nav_orbit_up": ("In Orbit steigen", "Climb to orbit", "Monter en orbite"),
    "ov_nav_om_tip": ("Planet im Weg? Kurz über OM 1 bis 6 springen", "Planet in the way? Hop via OM 1 to 6 first", "Planète devant ? Saute via OM 1 à 6 d'abord"),
    "ov_nav_tun_tip": ("Wurmloch anfliegen und nach {sys} springen", "Approach the wormhole and jump to {sys}", "Approche le vortex et saute vers {sys}"),
    "ov_nav_land_load": ("Landen & Fracht einladen", "Land & load cargo", "Atterrir & charger"),
    "ov_nav_land_deliv": ("Landen & Fracht abgeben", "Land & deliver cargo", "Atterrir & livrer"),
    "ov_nav_land_buy": ("Landen & einkaufen", "Land & buy cargo", "Atterrir & acheter"),
    "ov_nav_land_sell": ("Landen & verkaufen", "Land & sell cargo", "Atterrir & vendre"),
    "ov_mining": ("Mining", "Mining", "Minage"),
    "ov_salvage": ("Salvage", "Salvage", "Récupération"),
    "ov_mining_hint": ("Kompakt-Modus aktiv", "Compact mode active", "Mode compact actif"),
    "ov_pins": ("Angepinnte Routen", "Pinned routes", "Routes épinglées"),
    "ov_nopins": ("Noch keine Route auf der Website angepinnt.", "No route pinned on the website yet.", "Aucune route épinglée sur le site."),
    "ov_none": ("Keine aktive Route", "No active route", "Aucune route active"),
    "ov_none_sub": ("Starte eine Route auf sccargodeck.com.", "Start a route on sccargodeck.com.", "Lance une route sur sccargodeck.com."),
    "ov_next": ("Aktuelles Ziel", "Current target", "Cible actuelle"),
    "ov_after": ("Danach", "Next", "Ensuite"),
    "ov_sell": ("Verkauf", "Sell", "Vente"),
    "ov_buy": ("Kauf", "Buy", "Achat"),
    "ov_prev": ("Zurück", "Back", "Préc."),
    "ov_replan": ("Neu rechnen", "Recalc", "Recalculer"),
    "ov_nextbtn": ("Nächster", "Next stop", "Suivant"),
    "ov_finish": ("Fertig", "Done", "Terminer"),
    "ov_back": ("Zurück", "Back", "Retour"),
    "ov_routes": ("Routen", "Routes", "Routes"),
    "ov_stops_n": ("{n} Stopps", "{n} stops", "{n} étapes"),
    "ov_sess": ("Session", "Session", "Session"),
    "ov_locked_short": ("Gesperrt", "Locked", "Verrouillé"),
    "ov_lock_btn": ("Sperren", "Lock", "Verrouiller"),
    "keys_ovl_cmds": ("Wayland-Befehle: --scan · --overlay · --overlay-lock", "Wayland commands: --scan · --overlay · --overlay-lock", "Commandes Wayland : --scan · --overlay · --overlay-lock"),

    "tel_card": ("Star Citizen 5.0 Live Telemetrie", "Star Citizen 5.0 Live Telemetry", "Télémétrie Star Citizen 5.0"),
    "tel_on": ("Live Telemetrie aktivieren (127.0.0.1:2942)", "Enable live telemetry (127.0.0.1:2942)", "Activer la télémétrie (127.0.0.1:2942)"),
    "tel_pass": ("Telemetrie Passphrase (aus SC Einstellungen)", "Telemetry passphrase (from SC Settings)", "Phrase secrète (paramètres SC)"),
    "tel_pass_ph": ("Passphrase aus Star Citizen 5.0 einfügen", "Paste Star Citizen 5.0 passphrase", "Colle la phrase secrète Star Citizen 5.0"),
    "tel_privacy_hint": ("Passphrase, Pausenmenü, Kampf und Mausposition bleiben 100 % lokal auf deinem PC.", "Passphrase, pause menu, combat and mouse stay 100% local on your PC.", "Phrase secrète, menu, combat et souris restent 100 % locaux."),
    "tel_unit": ("Geschwindigkeit", "Speed unit", "Unité de vitesse"),
    "tel_st_off": ("Aus", "Off", "Arrêt"),
    "tel_st_wait": ("Wartet auf SC", "Waiting for SC", "Attente SC"),
    "tel_st_live": ("Live 20 Hz", "Live 20 Hz", "Live 20 Hz"),
    "tel_st_auth": ("Passphrase prüfen", "Check passphrase", "Vérifier phrase"),
    "tel_st_need": ("Passphrase fehlt", "Passphrase needed", "Phrase requise"),
    "ovl_show_pw": ("Zeigen", "Show", "Voir"),
    "ovl_hide_pw": ("Verbergen", "Hide", "Cacher"),

    "ovl_on": ("Ingame Overlay anzeigen", "Show ingame overlay", "Afficher l'overlay en jeu"),
    "ovl_theme": ("Design Stil", "Theme", "Style"),
    "ovl_dark": ("Obsidian Dark", "Obsidian Dark", "Obsidian Dark"),
    "ovl_light": ("ROG White", "ROG White", "ROG White"),
    "ovl_op": ("Transparenz · {t} % (Deckkraft {p} %)", "Transparency · {t}% (Opacity {p}%)", "Transparence · {t} % (Opacité {p} %)"),
    "r_ovl_ship_t": ("Schiff Status über Route", "Ship status above route", "Statut vaisseau sur la route"),
    "r_ovl_ship_d": ("Zeigt im Schiff Schilde, Waffen/Modus sowie QT und H2 Fuel direkt über der Route.", "Shows shields, weapons/mode, QT and H2 fuel above the route while seated in ship.", "Affiche boucliers, armes/mode, QT et H2 au-dessus de la route en vaisseau."),
    "ov_empty": ("Leer", "Empty", "Vide"),
    "glog_sent": ("Game.log: {n} Preise aktualisiert", "Game.log: {n} prices updated", "Game.log : {n} prix mis à jour"),
    "ovl_ghost": ("Ghost Transparenz bei Mauskontakt (5 %)", "Ghost fade on mouse hover (5%)", "Transparence Ghost au survol (5 %)"),
    "ovl_autohide": ("Auto Hide im Menü, Ladebildschirm, Kampf & Alt-Tab", "Auto-hide in menu, loading, combat & Alt-Tab", "Masquage auto menu, chargement, combat & Alt-Tab"),
    "ovl_btn_on": ("Overlay aus", "Hide overlay", "Masquer overlay"),
    "ovl_btn_off": ("Overlay an", "Show overlay", "Afficher overlay"),
    "ovl_lock_on": ("Entsperren", "Unlock", "Déverrouiller"),
    "ovl_lock_off": ("Sperren", "Lock", "Verrouiller"),
    "k_ovl": ("Overlay an/aus", "Toggle overlay", "Afficher overlay"),
    "k_lock": ("Overlay sperren", "Lock overlay", "Verrouiller overlay"),
    "tray_ovl": ("Ingame Overlay", "Ingame Overlay", "Overlay en jeu"),
    "tray_lock": ("Overlay sperren (Click Through)", "Lock overlay (click-through)", "Verrouiller overlay"),
    "sync_card": ("Website & OBS Co Pilot Sync (Opt In)", "Website & OBS Co-Pilot Sync (Opt-In)", "Synchro Site & OBS Co-Pilot (Opt-In)"),
    "sync_ship": ("Aktives Schiff synchronisieren", "Sync active ship", "Synchroniser le vaisseau actif"),
    "sync_loc": ("Standort, System & Orbit Phase", "Location, system & orbit phase", "Lieu, système et phase orbitale"),
    "sync_autostep": ("Auto Stopp bei Landung am Ziel", "Auto-advance stop on landing", "Étape auto à l'atterrissage"),
    "sync_contract": ("Getrackter Hauling Auftrag", "Tracked hauling contract", "Contrat de fret suivi"),
    "sync_session": ("Session Gewinn (aUEC)", "Session profit (aUEC)", "Profit de session (aUEC)"),
    "sync_budget": ("Kontostand als Budget (Standard: Aus)", "Sync wallet as budget (Default: Off)", "Solde comme budget (Défaut : Off)"),
    "sync_budget_hint": ("Dein Kontostand wird nie gespeichert und nie im OBS Stream Overlay angezeigt.", "Your wallet is never saved to disk and never exposed in OBS stream overlays.", "Ton solde n'est jamais enregistré ni exposé dans l'overlay OBS."),
    "tel_autostep_log": ("Ankunft erkannt ({s}), nächster Routen Stopp aktiviert", "Arrival detected ({s}), advanced to next stop", "Arrivée détectée ({s}), étape suivante activée"),
    "k_peek": ("Hold to Peek", "Hold to Peek", "Aperçu maintenu"),
    "ov_zone": ("Overlay Position", "Overlay position", "Position overlay"),
    "ov_mon": ("Overlay Monitor", "Overlay monitor", "Écran overlay"),
    "ov_mon_auto": ("Automatisch (Spiel Monitor)", "Automatic (game monitor)", "Automatique (écran du jeu)"),
    "zone_mid_right": ("Mitte Rechts (SC 5.0 Safe)", "Mid-Right (SC 5.0 safe)", "Milieu-Droite (sûr SC 5.0)"),
    "zone_top_left": ("Oben Links", "Top-Left", "Haut-Gauche"),
    "zone_mid_left": ("Mitte Links", "Mid-Left", "Milieu-Gauche"),
    "zone_bot_right": ("Unten Rechts", "Bottom-Right", "Bas-Droite"),
    "zone_uw_left": ("Ultrawide Flügel Links", "Ultrawide Wing Left", "Aile Ultrawide Gauche"),
    "zone_uw_right": ("Ultrawide Flügel Rechts", "Ultrawide Wing Right", "Aile Ultrawide Droite"),
    "zone_custom": ("Frei verschoben", "Custom position", "Position libre"),
    "ov_grid_btn": ("Ladeplan", "Load Plan", "Plan SCU"),
    "ov_grid_head": ("SCU Ladeplan", "SCU Load Plan", "Plan SCU"),
    "ov_bow": ("BUG ▲", "BOW ▲", "PROUE ▲"),
    "ov_ramp": ("RAMPE ▼", "RAMP ▼", "RAMPE ▼"),
    "ov_srv_ok": ("SRV {f} FPS", "SRV {f} FPS", "SRV {f} FPS"),
    "ov_srv_warn": ("SRV TRÄGE · {f}", "SRV SLOW · {f}", "SRV LENT · {f}"),
    "ov_srv_bad": ("AUFZUG RISIKO · {f}", "ELEVATOR RISK · {f}", "RISQUE ASC. · {f}"),
    "ov_unlocked": ("UNVERRIEGELT", "UNLOCKED", "NON VERROUILLÉ"),
    "ov_eng_on": ("TRIEBWERKE AN", "ENGINES ON", "MOTEURS ON"),
    "ov_cruise": ("CRUISE", "CRUISE", "CRUISE"),
    "ov_vtol": ("VTOL", "VTOL", "VTOL"),
    "ov_prox": ("PROX!", "PROX!", "PROX!"),
    "ov_esc_head": ("FLUCHT · SCHILDE", "ESCAPE · SHIELDS", "FUITE · BOUCLIERS"),
    "audio_copilot": ("Minimaler Audio Co Pilot (leise Töne, im Kampf stumm)", "Minimal audio co-pilot (soft chimes, muted in combat)", "Co-pilote audio discret (tons doux, muet en combat)"),
    "deck_on": ("Lokales Flight Deck aktivieren (0 Overlay Pixel)", "Enable local Flight Deck (0 overlay pixels)", "Activer le Flight Deck local (0 pixel overlay)"),
    "deck_lan": ("Im Heimnetz (WLAN) für Handy & iPad freigeben", "Allow LAN / Wi-Fi access for Phone & iPad", "Autoriser le réseau local (Wi-Fi) pour mobile/iPad"),
    "deck_open": ("Im Browser öffnen", "Open in browser", "Ouvrir navigateur"),
    "deck_copy": ("Link kopieren", "Copy link", "Copier le lien"),
    "glog_card": ("Game.log Auto Preise", "Game.log Auto Prices", "Prix auto Game.log"),
    "glog_on_t": ("Preise automatisch aus Game.log melden", "Auto update prices from Game.log", "Mettre à jour les prix via Game.log"),
    "glog_on_d": ("Liest nur abgeschlossene Käufe und Verkäufe am Terminal mit. Keine Spielernamen oder IDs.", "Reads completed terminal buys and sells only. No player names or IDs.", "Lit uniquement les achats et ventes au terminal. Aucun nom ni ID joueur."),
    "glog_pick": ("Ordner wählen", "Pick folder", "Choisir dossier"),
    "glog_auto": ("Auto", "Auto", "Auto"),
    "glog_off": ("Aus", "Off", "Off"),
    "glog_none": ("Star Citizen Ordner nicht gefunden", "Star Citizen folder not found", "Dossier Star Citizen introuvable"),
    "glog_found": ("Erkannt · {ch}", "Detected · {ch}", "Détecté · {ch}"),
    "doc_btn": ("Telemetrie Doktor (3 Stufen Test)", "Telemetry Doctor (3-step check)", "Docteur Télémétrie (3 étapes)"),
    "doc_disp_hint": ("Tipp für Server-FPS: server.game.telemetry.debug.displayinfo = 1 in USER.cfg setzen.", "Tip for Server FPS: add server.game.telemetry.debug.displayinfo = 1 to USER.cfg.", "Astuce FPS serveur : ajoute server.game.telemetry.debug.displayinfo = 1 dans USER.cfg."),
    "gamescope_warn": ("Gamescope erkannt: Linux Overlays sind in Gamescope eingeschränkt. Nutze --expose-wayland oder das Handy und Tablet QR Deck.", "Gamescope detected: Linux overlays are limited inside Gamescope. Use --expose-wayland or the Phone and Tablet QR Deck.", "Gamescope détecté : utilise --expose-wayland ou le Deck QR mobile et tablette."),
    "hdr_black": ("Schwarzes Bild erkannt (Exclusive Fullscreen?). In SC auf Borderless Windowed wechseln.", "Black frame detected (Exclusive Fullscreen?). Switch SC to Borderless Windowed.", "Image noire détectée (plein écran exclusif ?). Passe SC en fenêtre sans bordure."),
    "hdr_norm": ("HDR Kontrast automatisch für OCR normalisiert.", "HDR contrast auto-normalized for OCR.", "Contraste HDR normalisé automatiquement pour l'OCR."),

    # Flight Deck 6-Seiten Navigation, Dual Theme & Dashboard
    "sec_start": ("START", "START", "DÉPART"),
    "sec_modules": ("MODULE", "MODULES", "MODULES"),
    "sec_system": ("SYSTEM", "SYSTEM", "SYSTÈME"),
    "nav_overview": ("Übersicht", "Overview", "Aperçu"),
    "nav_scanner": ("Verbindung & App", "Connection & App", "Connexion & App"),
    "nav_overlay": ("Ingame Overlay", "Ingame Overlay", "Overlay en jeu"),
    "nav_telemetry": ("Telemetrie & Sync", "Telemetry & Sync", "Télémétrie & Sync"),
    "nav_deck": ("Handy & Tablet", "Phone & Tablet", "Mobile & Tablette"),
    "nav_help_sys": ("Hilfe & Updates", "Guide & Updates", "Guide & Mises à jour"),
    "theme_to_light": ("Auf ROG White (Hell) wechseln", "Switch to ROG White (Light)", "Passer en ROG White (Clair)"),
    "theme_to_dark": ("Auf Obsidian Dark (Dunkel) wechseln", "Switch to Obsidian Dark (Dark)", "Passer en Obsidian Dark (Sombre)"),
    "pg_ov_sub": ("Scanner starten und deine Module direkt auf einen Blick schalten.", "Start the scanner and toggle your modules directly at a glance.", "Démarre le scanner et active tes modules directement."),
    "pg_sc_sub": ("Kopplungscode, Terminal Scan Taste, Bildschirm und allgemeine App Optionen.", "Pairing code, terminal scan hotkey, display capture and general app options.", "Code d'appairage, touche de scan, écran et options générales."),
    "pg_ovl_sub": ("Position, Stil, Tasten und Schutzfunktionen für das Ingame Overlay.", "Position, style, hotkeys and protection modes for the ingame overlay.", "Position, style, raccourcis et protections de l'overlay en jeu."),
    "pg_tel_sub": ("Lokale Star Citizen 5.0 Live Telemetrie und freiwilliger Website Sync.", "Local Star Citizen 5.0 live telemetry and opt-in website sync.", "Télémétrie locale Star Citizen 5.0 et synchro volontaire."),
    "pg_dk_sub": ("Zweitmonitor, Handy oder iPad per QR Code steuern, ganz ohne Overlay Pixel.", "Use a 2nd monitor, phone or iPad via QR code with zero overlay pixels.", "Pilote un 2e écran, mobile ou iPad par QR code sans aucun pixel overlay."),
    "pg_hlp_sub": ("Updates, 4 Schritte Schnellstart, wichtige Hinweise und Datenschutz.", "Updates, 4-step quick start, tips and privacy.", "Mises à jour, démarrage rapide, astuces et confidentialité."),
    "mod_configure": ("Anpassen →", "Configure →", "Régler →"),
    "mod_setup": ("Einrichten →", "Set up →", "Configurer →"),
    "mod_open_qr": ("QR Code →", "QR code →", "QR code →"),
    "mod_ovl_off": ("Ausgeschaltet", "Turned off", "Désactivé"),
    "mod_tel_idle": ("Schiff, Orbit und Gewinn live im Spiel.", "Live ship, orbit and session profit in game.", "Vaisseau, orbite et profit en direct."),
    "mod_dk_idle": ("Zweitmonitor oder Handy ohne Overlay Pixel.", "Second monitor or phone with zero overlay pixels.", "2e écran ou mobile sans pixel overlay."),
    "hero_need_code": ("Kopplungscode fehlt noch für den Upload zu Cargo Deck.", "Pairing code is still needed to upload prices to Cargo Deck.", "Code d'appairage requis pour envoyer sur Cargo Deck."),
    "hero_enter_code": ("Code eingeben →", "Enter code →", "Saisir le code →"),
    # Klare Titel + Untertitel für Einstellungszeilen
    "r_ovl_on_t": ("Overlay anzeigen", "Show overlay", "Afficher l'overlay"),
    "r_ovl_on_d": ("Route, Flugphase und 3D Ladeplan im Spiel einblenden.", "Display route, flight phase and 3D load plan in game.", "Affiche route, vol et plan 3D en jeu."),
    "r_ovl_lck_t": ("Smart Lock", "Smart Lock", "Smart Lock"),
    "r_ovl_lck_d": ("Klicks gehen direkt durch das Overlay ins Spiel.", "Mouse clicks pass straight through to the game.", "Les clics traversent l'overlay vers le jeu."),
    "r_ovl_zen_t": ("1 Zeilen Zen HUD", "1-line Zen HUD", "HUD Zen 1 ligne"),
    "r_ovl_zen_d": ("Ultraminimale einzeilige Ansicht während des Flugs.", "Ultra minimal single-line HUD during flight.", "Affichage minimaliste sur une ligne en vol."),
    "r_ovl_ghost_t": ("Ghost Transparenz", "Ghost fade", "Transparence Ghost"),
    "r_ovl_ghost_d": ("Blendet bei Mauskontakt sanft auf 5 % Deckkraft ab.", "Softly fades to 5% opacity when your mouse hovers.", "S'estompe à 5 % au passage de la souris."),
    "r_ovl_hide_t": ("Auto Hide", "Auto-hide", "Masquage auto"),
    "r_ovl_hide_d": ("Versteckt sich im Menü, Ladebildschirm, Kampf und außerhalb des Spiels.", "Hides in menus, loading screens, combat and outside the game.", "Se masque dans les menus, chargements, combats et hors du jeu."),
    "r_ovl_oled_t": ("OLED Schutz", "OLED protection", "Protection OLED"),
    "r_ovl_oled_d": ("Sanftes Dimmen und Pixel Shift gegen Einbrennen.", "Gentle dimming and pixel shift against burn-in.", "Atténuation et décalage de pixels anti-marquage."),
    "r_audio_t": ("Audio Co Pilot", "Audio co-pilot", "Co-pilote audio"),
    "r_audio_d": ("Leise Töne bei offener Rampe, QT oder Server Risiko.", "Soft chimes for open ramp, QT arrival or server risk.", "Tons doux pour rampe, QT ou risque serveur."),
    "r_tel_on_t": ("Live Telemetrie aktivieren", "Enable live telemetry", "Activer la télémétrie"),
    "r_tel_on_d": ("Liest lokal offizielle SC 5.0 Daten über 127.0.0.1:2942.", "Reads official SC 5.0 data locally via 127.0.0.1:2942.", "Lit les données SC 5.0 en local via 127.0.0.1:2942."),
    "r_dk_on_t": ("Flight Deck Server starten", "Start Flight Deck server", "Démarrer le serveur"),
    "r_dk_on_d": ("Lokale Web Ansicht ohne Overlay Pixel auf dem Spielschirm.", "Local web view with zero overlay pixels on your screen.", "Vue web locale sans aucun pixel sur l'écran du jeu."),
    "r_dk_lan_t": ("Im WLAN freigeben", "Allow Wi-Fi / LAN access", "Autoriser sur le Wi-Fi"),
    "r_dk_lan_d": ("Für Handy oder iPad im selben Heimnetz per QR Code.", "Scan via QR code from phone or iPad on the same Wi-Fi.", "Accessible sur mobile ou iPad via QR sur le même Wi-Fi."),
    "r_top_t": ("Immer im Vordergrund", "Always on top", "Toujours au-dessus"),
    "r_top_d": ("Hält das Fenster über anderen Programmen sichtbar.", "Keeps this window above other applications.", "Garde cette fenêtre au-dessus des autres."),
    "r_snd_t": ("Bestätigungstöne", "Confirmation sounds", "Sons de confirmation"),
    "r_snd_d": ("Leiser Ton nach jedem erkannten Terminal Scan.", "Soft sound after each recognized terminal scan.", "Son discret après chaque scan réussi."),
    "r_not_t": ("Benachrichtigungen", "Desktop notifications", "Notifications bureau"),
    "r_not_d": ("Kurzer System Hinweis wenn Preise erkannt wurden.", "Brief desktop notice when prices are recognized.", "Notification rapide quand des prix sont détectés."),
    "r_auto_t": ("Mit dem System starten", "Start with system", "Lancer au démarrage"),
    "r_auto_d": ("Startet CargoDeck Capture minimiert beim Anmelden.", "Starts CargoDeck Capture minimized on login.", "Lance CargoDeck Capture réduit à la connexion."),
    "ovl_keys_card": ("Overlay Tastenkürzel", "Overlay Shortcuts", "Raccourcis Overlay"),
    "ovl_base_card": ("Darstellung & Position", "Appearance & Position", "Affichage & Position"),
    "ovl_prot_card": ("Schutzfunktionen", "Protection", "Protections"),
    "col_ovl_adv_t": ("Erweiterte Modi", "Advanced Modes", "Modes avancés"),
    "col_ovl_adv_s": ("1 Zeilen Zen HUD, OLED Schutz und Audio Co Pilot", "1-line Zen HUD, OLED protection and audio co-pilot", "HUD Zen 1 ligne, protection OLED et audio"),
    "col_diag_t": ("Diagnose & Profi Tipps", "Diagnostics & Pro Tips", "Diagnostic & Astuces"),
    "col_diag_s": ("3 Stufen Telemetrie Doktor und USER.cfg Server FPS", "3-step telemetry doctor and USER.cfg Server FPS", "Docteur télémétrie 3 étapes et FPS serveur"),
    "col_wl_t": ("Wayland Systembefehl (Erweitert)", "Wayland System Command (Advanced)", "Commande système Wayland (Avancé)"),
    "col_wl_s": ("Nur nötig falls globale Tasten manuell gebunden werden", "Only needed for manual Wayland hotkey bindings", "Utile seulement pour lier les touches sous Wayland"),
    "col_tips_s": ("Anpinnen, Stationserkennung, Wayland und Multi Monitor", "Pinning, station matching, Wayland and multi-monitor", "Épinglage, station, Wayland et multi-écrans"),
    "col_eac_s": ("0 % Memory Read · 0 % DLL Injection · 100 % lokal", "0% memory read · 0% DLL injection · 100% local", "0 % lecture mémoire · 0 % DLL · 100 % local"),
    "scan_card": ("Terminal Scan & Texterkennung", "Terminal Scan & OCR", "Scan Terminal & OCR"),
    "app_opt_card": ("App Verhalten", "App Behavior", "Comportement"),
    "tile_tel": ("Telemetrie SC 5.0", "Telemetry SC 5.0", "Télémétrie SC 5.0"),
    "tile_ovl": ("Ingame Overlay", "Ingame Overlay", "Overlay en jeu"),
    "tile_deck": ("Handy & Tablet", "Phone & Tablet", "Mobile & Tablette"),
    "tile_on": ("An", "On", "Actif"),
    "tile_off": ("Aus", "Off", "Arrêt"),
    "tile_ovl_locked": ("An · Gesperrt", "On · Locked", "Actif · Verr."),
    "tile_ovl_free": ("An · Frei", "On · Free", "Actif · Libre"),
    "tile_deck_lan": ("WLAN QR aktiv", "Wi-Fi QR active", "QR Wi-Fi actif"),
    "tile_deck_local": ("Nur dieser PC", "This PC only", "Ce PC seul."),
    "tile_deck_off": ("QR Server aus", "QR server off", "Serveur QR off"),
    "pair_ok": ("Gekoppelt", "Paired", "Appairé"),
    "pair_missing": ("Code fehlt", "Code missing", "Code manquant"),
    "pair_stale": ("Code veraltet", "Code outdated", "Code expiré"),
    "pair_stale_ovl": ("Kopplungscode veraltet · auf sccargodeck.com unter Scan hochladen neu kopieren", "Pairing code outdated · copy new code under Upload Scan on sccargodeck.com", "Code expiré · recopie le code sous Envoyer scan sur sccargodeck.com"),
    "ovl_prev_card": ("Position & Echt Vorschau", "Position & Live Test", "Position & Aperçu réel"),
    "ovl_prev_off": ("Overlay ist ausgeschaltet", "Overlay is turned off", "Overlay désactivé"),
    "ovl_test_on": ("Echtes Overlay testen", "Test real overlay", "Tester le vrai overlay"),
    "ovl_test_off": ("Test beenden", "Stop test", "Arrêter le test"),
    "ovl_test_hint": ("Zeigt das echte Ingame Overlay 1:1 mit Beispieldaten direkt auf deinem Monitor.", "Shows the real 1:1 ingame overlay with sample data right on your screen.", "Affiche le vrai overlay 1:1 avec des données d'exemple sur ton écran."),
    "ovl_m_orbit": ("Orbit", "Orbit", "Orbite"),
    "ovl_m_qt": ("Quantum", "Quantum", "Quantum"),
    "ovl_m_grid": ("Ladeplan", "Load Plan", "Plan SCU"),
    "deck_srv_card": ("Lokaler Flight Deck Server", "Local Flight Deck Server", "Serveur Flight Deck local"),
    "deck_link_card": ("Direktzugriff & Browser Link", "Direct Access & Browser Link", "Accès direct & Lien"),
    "deck_qr_card": ("QR Code für Handy & iPad", "QR Code for Phone & iPad", "QR Code Mobile & iPad"),
    "deck_qr_idle": ("Aktiviere links den Flight Deck Server, um den QR Code anzuzeigen.", "Enable the Flight Deck server on the left to generate the QR code.", "Active le serveur Flight Deck à gauche pour afficher le QR code."),
    "deck_qr_lan_cap": ("Mit Handy oder iPad im selben WLAN scannen.", "Scan with your phone or iPad on the same Wi-Fi.", "Scanne avec ton mobile ou iPad sur le même Wi-Fi."),
    "deck_qr_loc_cap": ("Läuft nur auf diesem PC (127.0.0.1). WLAN Schalter links für Handy aktivieren.", "Local PC only (127.0.0.1). Enable the Wi-Fi switch on the left for phones.", "PC local uniquement (127.0.0.1). Active le Wi-Fi à gauche pour mobile."),
    "eac_card": ("EAC Safe & Datenschutz", "EAC Safe & Privacy", "EAC Safe & Confidentialité"),
    "eac_p1": ("0 % Memory Read und 0 % DLL Injection im Spielprozess", "0% memory reading and 0% DLL injection into the game", "0 % lecture mémoire et 0 % injection DLL dans le jeu"),
    "eac_p2": ("0 % Tastensimulation oder Makros, rein passives Lesen", "0% key injection or macros, strictly read-only", "0 % macro ou simulation de touches, lecture seule"),
    "eac_p3": ("Offizielle Star Citizen 5.0 Telemetrie lokal über 127.0.0.1", "Official Star Citizen 5.0 telemetry locally via 127.0.0.1", "Télémétrie officielle Star Citizen 5.0 en local (127.0.0.1)"),
    "eac_p4": ("Passphrase, Pausenmenü, Kampf und Bilder bleiben lokal", "Passphrase, pause menu, combat and full screenshots stay local", "Phrase secrète, menu, combat et captures restent locaux"),
}
LANG = "de"
def T(_key, **kw):
    row = TEXT.get(_key)
    if not row: s = _key
    else: s = row[0 if LANG == "de" else 2 if LANG == "fr" else 1]
    return s.format(**kw) if kw else s

# ---------------------------------------------------------------- Einstellungen
DEFAULTS = {"url": "https://sccargodeck.com", "code": "", "mode": "hotkey", "interval": 5,
            "scan_key": "<ctrl>+ö", "auto_key": "<ctrl>+ä", "ovl_key": "<ctrl>+<alt>+o", "lock_key": "<ctrl>+<alt>+l",
            "peek_key": "<f8>",
            "sounds": True, "notify": True, "autostart": False, "app_theme": "dark",
            "shot": "auto", "screen": "auto", "lang": "", "topmost": False, "compact": False, "pinned": False,
            "pin_x": None, "pin_y": None, "last_seen_ver": "", "pending_notes": {},
            "ovl_on": False, "ovl_locked": True, "ovl_theme": "dark", "ovl_opacity": 60, "ovl_opacity_v": 2,
            "ovl_ship_bar": True,
            "ovl_ghost": True, "ovl_autohide": True, "ovl_x": None, "ovl_y": None,
            "ovl_zone": "mid_right", "ovl_zone_v": 2, "ovl_monitor": "auto", "ovl_zen": False, "ovl_oled": False,
            "audio_copilot": True, "deck_on": False, "deck_lan": False, "deck_port": 29430, "ship_locs": [],
            "tel_on": False, "tel_pass": "", "tel_addr": "127.0.0.1:2942", "tel_speed_unit": "kmh",
            "tel_sync_ship": True, "tel_sync_loc": True, "tel_sync_session": True,
            "tel_sync_contract": True, "tel_sync_budget": False, "tel_autostep": True,
            "gamelog_on": False, "gamelog_path": ""}
_conf_lock = threading.Lock()

def load_conf():
    c = dict(DEFAULTS)
    try:
        with open(CONF_FILE, encoding="utf-8") as f:
            raw = json.load(f)
            if isinstance(raw, dict): c.update(raw)
    except Exception: pass
    url = str(c.get("url") or "").strip().rstrip("/")
    if url.startswith("http://"):
        parsed_u = urllib.parse.urlparse(url)
        if (parsed_u.hostname or "").lower() not in ("127.0.0.1", "localhost", "::1"):
            url = "https://" + url[7:]
    if not url or url.lower() in ("https://cargodeck.onrender.com", "https://www.sccargodeck.com"):
        url = "https://sccargodeck.com"
    if not re.match(r"^https?://[^/]+", url):
        url = DEFAULTS["url"]
    c["url"] = url
    def _safe_int(val, default):
        try: return int(val)
        except Exception: return default
    c["interval"] = max(3, min(60, _safe_int(c.get("interval"), 5)))
    c["mode"] = "hotkey"
    c["code"] = re.sub(r"[^A-Z2-9]", "", str(c.get("code") or "").upper())[:12]
    # Bestehende Konfigurationsberechtigungen beim Laden nachhärten (0o700 / 0o600)
    try:
        uid = os.getuid()
        if os.path.isdir(CONF_DIR) and os.lstat(CONF_DIR).st_uid == uid:
            os.chmod(CONF_DIR, 0o700)
        if os.path.isfile(CONF_FILE) and os.lstat(CONF_FILE).st_uid == uid:
            os.chmod(CONF_FILE, 0o600)
    except OSError:
        pass
    # Migration: früher schrumpfte pinned automatisch -> jetzt trennen wir topmost (Nadel) und compact (Mini-Karte)
    if c.get("pinned") and not c.get("topmost") and "compact" not in raw if "raw" in locals() and isinstance(raw, dict) else False:
        c["topmost"] = True
    # Migration: neuer Standard 40 % Transparenz (60 % Deckkraft) statt altem 92 % Standard
    if "raw" in locals() and isinstance(raw, dict) and _safe_int(raw.get("ovl_opacity_v"), 0) < 2:
        if _safe_int(raw.get("ovl_opacity"), 92) == 92:
            c["ovl_opacity"] = 60
        c["ovl_opacity_v"] = 2
    # Migration: SC 5.0 Safe ist Mitte Rechts (Oben Links liegt beim Rumlaufen die FPS-Minimap)
    if "raw" in locals() and isinstance(raw, dict) and _safe_int(raw.get("ovl_zone_v"), 0) < 2:
        if str(c.get("ovl_zone") or "") == "top_left":
            c["ovl_zone"] = "mid_right"
        c["ovl_zone_v"] = 2
    return c

def save_conf(c):
    with _conf_lock:
        os.makedirs(CONF_DIR, mode=0o700, exist_ok=True)
        try: os.chmod(CONF_DIR, 0o700)
        except OSError: pass
        fd, tmp_p = tempfile.mkstemp(prefix=".scanner-", suffix=".json", dir=CONF_DIR)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                json.dump(dict(c), f, indent=2, ensure_ascii=False)
            os.chmod(tmp_p, 0o600)
            os.replace(tmp_p, CONF_FILE)
        except Exception:
            try: os.remove(tmp_p)
            except Exception: pass
            raise
        set_autostart(c.get("autostart"))

def _data_home():
    return os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")

def _icon_install_path():
    return os.path.join(_data_home(), "icons/hicolor/256x256/apps", f"{APP}.png")

def set_autostart(on):
    d = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "autostart")
    f = os.path.join(d, APP + ".desktop")
    try:
        if on:
            os.makedirs(d, exist_ok=True)
            starter = os.path.expanduser(f"~/.local/bin/{APP}")
            exec_cmd = f"\"{starter}\" --minimized" if os.path.isfile(starter) else f"\"{sys.executable}\" \"{os.path.abspath(__file__)}\" --minimized"
            icon_val = _icon_install_path() if os.path.isfile(_icon_install_path()) else APP
            fd, tmp_a = tempfile.mkstemp(prefix=".autostart-", suffix=".desktop", dir=d)
            try:
                with os.fdopen(fd, "w", encoding="utf-8") as fh:
                    fh.write(
                        "[Desktop Entry]\nType=Application\nName=SC CargoDeck Capture\n"
                        "Comment=Read Star Citizen trade terminals and send prices to Cargo Deck\n"
                        "Comment[de]=Star Citizen Handelsterminal lesen und Preise an Cargo Deck senden\n"
                        f"Exec={exec_cmd}\nIcon={icon_val}\nX-GNOME-Autostart-enabled=true\n"
                    )
                os.chmod(tmp_a, 0o644)
                os.replace(tmp_a, f)
            except Exception:
                try: os.remove(tmp_a)
                except Exception: pass
        elif os.path.lexists(f): os.remove(f)
    except Exception: pass

# ---------------------------------------------------------------- Auto-Updater & Alt-Bereinigung
def ver_tuple(v):
    m = re.search(r"(\d+)\.(\d+)(?:\.(\d+))?", str(v or ""))
    return (int(m.group(1)), int(m.group(2)), int(m.group(3) or 0)) if m else (0, 0, 0)

def ver_gt(a, b):
    return ver_tuple(a) > ver_tuple(b)

def clean_ver(v):
    m = re.search(r"(\d+\.\d+(?:\.\d+)?)", str(v or ""))
    return m.group(1) if m else ""

def parse_release_notes(body, lang="de"):
    """Extrahiert 1–5 kurze, übersichtliche Stichpunkte in der gewünschten Sprache."""
    if not body:
        return []
    text = str(body).replace("\r\n", "\n")
    # Sprachabschnitte erkennen (## Deutsch, ## English, ## Français)
    sec_map = {
        "de": re.compile(r"^#{1,3}\s*(?:deutsch|german|de)\b", re.I),
        "en": re.compile(r"^#{1,3}\s*(?:english|englisch|en)\b", re.I),
        "fr": re.compile(r"^#{1,3}\s*(?:fran[cç]ais|french|fr)\b", re.I),
    }
    any_hdr = re.compile(r"^#{1,3}\s+\S")
    lines = text.splitlines()
    picked = []
    in_sec = False
    has_lang_secs = any(any(p.match(l.strip()) for p in sec_map.values()) for l in lines)
    for raw in lines:
        s = raw.strip()
        if has_lang_secs:
            if sec_map.get(lang, sec_map["en"]).match(s):
                in_sec = True; continue
            if any_hdr.match(s):
                in_sec = False; continue
            if not in_sec:
                continue
        if not s or s.startswith("#") or s.startswith("```") or s.startswith("---"):
            continue
        if re.search(r"\b(sha256|checksum|download|\.exe|\.tar\.gz)\b", s, re.I):
            continue
        is_bullet = bool(re.match(r"^[-*•]\s+", s))
        s = re.sub(r"^[-*•]\s+", "", s)
        s = re.sub(r"\*\*(.+?)\*\*", r"\1", s)
        s = re.sub(r"`(.+?)`", r"\1", s).strip()
        if len(s) < 4:
            continue
        if is_bullet or has_lang_secs:
            picked.append(s[:140])
            if len(picked) >= 5:
                break
    return picked

def fetch_latest_release(site_url="https://sccargodeck.com"):
    """Fragt zuerst sccargodeck.com/api/scanner-latest ab (nur HTTPS), Fallback direkt GitHub Releases."""
    urls = []
    base = str(site_url or "https://sccargodeck.com").strip().rstrip("/")
    bp = urllib.parse.urlparse(base)
    if bp.scheme == "https" and (bp.hostname or "").lower() in ("sccargodeck.com", "www.sccargodeck.com"):
        urls.append((base + "/api/scanner-latest", False))
    else:
        urls.append(("https://sccargodeck.com/api/scanner-latest", False))
    urls.append((f"https://api.github.com/repos/{GITHUB_REPO}/releases/latest", True))
    last_err = None
    for u, is_gh in urls:
        try:
            req = urllib.request.Request(u, headers={"User-Agent": f"CargoDeckPriceCapture/{VERSION}", "Accept": "application/json"})
            with urllib.request.urlopen(req, timeout=10) as r:
                d = json.loads(r.read(512 * 1024).decode("utf-8", "replace"))
            tag = d.get("tag_name") if is_gh else d.get("tag")
            ver = clean_ver(tag)
            if not ver:
                continue
            raw_assets = d.get("assets") or []
            assets = []
            for a in raw_assets:
                nm = a.get("name") or ""
                dl = a.get("browser_download_url") if is_gh else a.get("url")
                if nm and dl:
                    assets.append({"name": nm, "url": dl, "size": int(a.get("size") or 0)})
            if not is_gh and not any(a["name"].endswith(".tar.gz") for a in assets):
                continue
            return {
                "ver": ver,
                "tag": tag or f"V{ver}",
                "body": str(d.get("body") or ""),
                "assets": assets,
            }
        except Exception as e:
            last_err = e
    if last_err:
        raise last_err
    return None

def cleanup_old_linux_remnants():
    """Entfernt alte/veraltete Installationsreste, ohne die aktive Installation oder Einstellungen anzutasten."""
    home = os.path.expanduser("~")
    data_h = _data_home()
    cur_dir = os.path.realpath(os.path.dirname(os.path.abspath(__file__)))
    old_dirs = [
        os.path.join(data_h, "cargodeck-price-capture"),
        os.path.join(data_h, "CargoDeckPriceCapture"),
        os.path.join(data_h, "CargoDeckScanner"),
    ]
    for d in old_dirs:
        try:
            if os.path.isdir(d) and os.path.realpath(d) != cur_dir:
                shutil.rmtree(d, ignore_errors=True)
        except Exception:
            pass
    old_files = [
        os.path.join(home, ".local/bin/cargodeck-price-capture"),
        os.path.join(data_h, "applications/cargodeck-scanner.desktop"),
        os.path.join(data_h, "applications/cargodeck-price-capture.desktop"),
        os.path.join(data_h, "icons/hicolor/256x256/apps/cargodeck-price-capture.png"),
    ]
    for f in old_files:
        try:
            if os.path.lexists(f):
                os.remove(f)
        except Exception:
            pass

def _trusted_dl_url(u, allow_cdn=False):
    try:
        p = urllib.parse.urlparse(str(u or ""))
        host = (p.hostname or "").lower()
        path = (p.path or "").lower()
        if p.scheme != "https":
            return False
        if host == "github.com":
            return path.startswith(f"/{GITHUB_REPO.lower()}/releases/download/")
        if host in ("sccargodeck.com", "www.sccargodeck.com"):
            return True
        if allow_cdn and host in ("objects.githubusercontent.com", "release-assets.githubusercontent.com"):
            return True
        return False
    except Exception:
        return False

class _TrustedRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not _trusted_dl_url(newurl, allow_cdn=True):
            raise urllib.error.URLError("Untrusted redirect URL")
        return super().redirect_request(req, fp, code, msg, headers, newurl)

def _open_trusted_url(url, timeout=30):
    if not _trusted_dl_url(url, allow_cdn=False):
        raise RuntimeError("Untrusted download URL")
    opener = urllib.request.build_opener(_TrustedRedirectHandler())
    req = urllib.request.Request(url, headers={"User-Agent": f"CargoDeckPriceCapture/{VERSION}"})
    return opener.open(req, timeout=timeout)

def install_linux_update(rel, conf, on_progress=None):
    """Lädt das neueste Linux-Paket von GitHub, prüft SHA256 verbindlich, entfernt alte Versionen und installiert sauber neu."""
    assets = rel.get("assets") or []
    tgz = next((a for a in assets if a["name"].endswith(".tar.gz")), None)
    sha_asset = next((a for a in assets if "sha256" in a["name"].lower() and "linux" in a["name"].lower()), None)
    if not tgz:
        raise RuntimeError("Linux package not found in release")
    if not sha_asset:
        raise RuntimeError("SHA-256 checksum file missing in release")
    if not _trusted_dl_url(tgz["url"]) or not _trusted_dl_url(sha_asset["url"]):
        raise RuntimeError("Untrusted download URL")

    tmp = tempfile.mkdtemp(prefix="cargodeck-upd-")
    try:
        arc = os.path.join(tmp, "update.tar.gz")
        h = hashlib.sha256()
        total = tgz.get("size") or 0
        got = 0
        last_pct = -1
        max_bytes = 250 * 1024 * 1024
        with _open_trusted_url(tgz["url"], timeout=90) as r, open(arc, "wb") as out:
            if not total:
                try: total = int(r.headers.get("Content-Length") or 0)
                except Exception: total = 0
            while True:
                chunk = r.read(65536)
                if not chunk:
                    break
                got += len(chunk)
                if got > max_bytes:
                    raise RuntimeError("Update archive exceeds size limit")
                out.write(chunk); h.update(chunk)
                if total > 0:
                    pct = min(99, int(got * 100 / total))
                    if pct != last_pct:
                        last_pct = pct
                        if on_progress: on_progress("dl", pct)

        # SHA-256 verbindlich prüfen (kein stiller Bypass, Dateinamen-Zuordnung bevorzugt)
        with _open_trusted_url(sha_asset["url"], timeout=15) as sr:
            stxt = sr.read(65536).decode("utf-8", "ignore").strip()
        want_sha = ""
        tgz_base = os.path.basename(tgz["name"]).lower()
        for sln in stxt.splitlines():
            m = re.match(r"^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$", sln)
            if m and os.path.basename(m.group(2)).lower() == tgz_base:
                want_sha = m.group(1).lower(); break
        if not want_sha:
            all_hashes = re.findall(r"\b([0-9a-fA-F]{64})\b", stxt)
            if len(all_hashes) == 1:
                want_sha = all_hashes[0].lower()
            elif len(all_hashes) > 1:
                raise RuntimeError("SHA-256 ambiguous (no filename match)")
        if not want_sha:
            raise RuntimeError("SHA-256 invalid")
        if want_sha != h.hexdigest().lower():
            raise RuntimeError("SHA-256 mismatch")
        if on_progress: on_progress("inst", 100)

        ext = os.path.join(tmp, "ext")
        os.makedirs(ext, exist_ok=True)
        with tarfile.open(arc, "r:gz") as tf:
            base_real = os.path.realpath(ext)
            for mem in tf.getmembers():
                if mem.issym() or mem.islnk() or mem.isdev():
                    raise RuntimeError("Unsafe archive link")
                target = os.path.realpath(os.path.join(ext, mem.name))
                if not (target == base_real or target.startswith(base_real + os.sep)):
                    raise RuntimeError("Unsafe archive path")
            try: tf.extractall(ext, filter="data")
            except TypeError: tf.extractall(ext)

        # Quelle finden
        src_dir = None
        for root, _dirs, files in os.walk(ext):
            if "cargodeck-scanner.py" in files:
                src_dir = root; break
        if not src_dir:
            raise RuntimeError("cargodeck-scanner.py missing in archive")

        home = os.path.expanduser("~")
        data_h = _data_home()
        dest = os.path.join(data_h, APP)
        dest_new = dest + ".new"
        dest_old = dest + ".old"
        bin_dir = os.path.join(home, ".local/bin")
        apps_dir = os.path.join(data_h, "applications")
        icons_dir = os.path.join(data_h, "icons/hicolor/256x256/apps")

        # Atomares Staging in dest.new -> sicherer Tausch, bei Fehler bleibt die laufende Version heil!
        cur_src_dir = os.path.dirname(os.path.abspath(__file__))
        for d_tmp in (dest_new, dest_old):
            if os.path.isdir(d_tmp): shutil.rmtree(d_tmp, ignore_errors=True)
        os.makedirs(dest_new, exist_ok=True)
        os.makedirs(bin_dir, exist_ok=True)
        os.makedirs(apps_dir, exist_ok=True)
        os.makedirs(icons_dir, exist_ok=True)

        for fn in os.listdir(src_dir):
            if fn.endswith(".py") or fn in ("cargodeck-scanner.png", "cargodeck-scanner-36.png", "install.sh", "uninstall.sh"):
                sp = os.path.join(src_dir, fn)
                if os.path.isfile(sp):
                    shutil.copy2(sp, os.path.join(dest_new, fn))
        os.chmod(os.path.join(dest_new, "cargodeck-scanner.py"), 0o755)

        dst_fonts = os.path.join(dest_new, "fonts")
        src_fonts = os.path.join(src_dir, "fonts")
        if os.path.isdir(src_fonts):
            shutil.copytree(src_fonts, dst_fonts, dirs_exist_ok=True)
        elif os.path.isdir(os.path.join(dest, "fonts")):
            shutil.copytree(os.path.join(dest, "fonts"), dst_fonts, dirs_exist_ok=True)
        elif os.path.isdir(os.path.join(cur_src_dir, "fonts")):
            shutil.copytree(os.path.join(cur_src_dir, "fonts"), dst_fonts, dirs_exist_ok=True)

        dst_ocr = os.path.join(dest_new, "ocr")
        src_ocr = os.path.join(src_dir, "ocr")
        copied_ocr = False
        if os.path.isdir(src_ocr):
            os.makedirs(dst_ocr, exist_ok=True)
            for fn in os.listdir(src_ocr):
                sp = os.path.join(src_ocr, fn)
                if os.path.isfile(sp):
                    shutil.copy2(sp, os.path.join(dst_ocr, fn)); copied_ocr = True
        if not copied_ocr:
            for fn in ("det.onnx", "rec.onnx", "dict.txt", "LICENSES.txt"):
                sp = os.path.join(src_dir, fn)
                if os.path.isfile(sp):
                    os.makedirs(dst_ocr, exist_ok=True)
                    shutil.copy2(sp, os.path.join(dst_ocr, fn)); copied_ocr = True
        if not copied_ocr and os.path.isdir(os.path.join(dest, "ocr")):
            shutil.copytree(os.path.join(dest, "ocr"), dst_ocr, dirs_exist_ok=True); copied_ocr = True
        if not copied_ocr and os.path.isdir(os.path.join(cur_src_dir, "ocr")):
            shutil.copytree(os.path.join(cur_src_dir, "ocr"), dst_ocr, dirs_exist_ok=True)

        autostart_f = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "autostart", APP + ".desktop")
        had_autostart = os.path.isfile(autostart_f)
        try:
            if os.path.isdir(dest): os.replace(dest, dest_old)
            os.replace(dest_new, dest)

            icon_src = os.path.join(dest, "cargodeck-scanner.png")
            icon_dst = os.path.join(icons_dir, f"{APP}.png")
            if os.path.isfile(icon_src):
                shutil.copy2(icon_src, icon_dst)

            starter = os.path.join(bin_dir, APP)
            script_q = shlex.quote(os.path.join(dest, "cargodeck-scanner.py"))
            fd_s, tmp_s = tempfile.mkstemp(prefix=".starter-", dir=bin_dir)
            try:
                with os.fdopen(fd_s, "w", encoding="utf-8") as fh:
                    fh.write(f"#!/bin/sh\nexec python3 {script_q} \"$@\"\n")
                os.chmod(tmp_s, 0o755)
                os.replace(tmp_s, starter)
            except Exception:
                try: os.remove(tmp_s)
                except Exception: pass
                raise

            appid = "io.github.baneuncutted.CargoDeckScanner"
            desktop_path = os.path.join(apps_dir, f"{appid}.desktop")
            starter_exec = starter.replace("\\", "\\\\").replace('"', '\\"')
            fd_d, tmp_d = tempfile.mkstemp(prefix=".desktop-", suffix=".desktop", dir=apps_dir)
            try:
                with os.fdopen(fd_d, "w", encoding="utf-8") as fh:
                    fh.write(
                        "[Desktop Entry]\nType=Application\nName=SC CargoDeck Capture\n"
                        "GenericName=Star Citizen Trade Scanner\nGenericName[de]=Star Citizen Handels-Scanner\n"
                        "Comment=Read Star Citizen trade terminals and send prices to Cargo Deck\n"
                        "Comment[de]=Star Citizen Handelsterminal lesen und Preise an Cargo Deck senden\n"
                        "Comment[fr]=Lire les terminaux commerciaux Star Citizen et envoyer les prix sur Cargo Deck\n"
                        "Keywords=cargodeck;cargo deck;star citizen;uex;scanner;price capture;trade;ocr;\n"
                        f"Exec=\"{starter_exec}\"\nIcon={icon_dst if os.path.isfile(icon_dst) else APP}\n"
                        "Terminal=false\nCategories=Game;Utility;\nStartupWMClass=cargodeck-scanner\n"
                    )
                os.chmod(tmp_d, 0o644)
                os.replace(tmp_d, desktop_path)
            except Exception:
                try: os.remove(tmp_d)
                except Exception: pass
                raise

            # Release-Notes für die "Was ist neu"-Anzeige nach dem Neustart sichern (in-memory + Datei konsistent!)
            body = rel.get("body") or ""
            notes_map = {lg: parse_release_notes(body, lg) for lg in ("de", "en", "fr")}
            pending = {k: v for k, v in notes_map.items() if v}
            with _conf_lock:
                conf["pending_notes"] = pending
                conf["last_seen_ver"] = VERSION
                upd_conf = dict(conf)
            save_conf(upd_conf)
            if had_autostart and not upd_conf.get("autostart"):
                set_autostart(True)
        except Exception:
            if os.path.isdir(dest_old):
                try:
                    if os.path.isdir(dest): shutil.rmtree(dest, ignore_errors=True)
                    os.replace(dest_old, dest)
                except Exception: pass
            shutil.rmtree(dest_new, ignore_errors=True)
            raise

        if os.path.isdir(dest_old):
            shutil.rmtree(dest_old, ignore_errors=True)
        cleanup_old_linux_remnants()
        for cmd in (
            ["update-desktop-database", apps_dir],
            ["gtk-update-icon-cache", "-f", "-t", os.path.join(data_h, "icons/hicolor")],
            ["kbuildsycoca6", "--noincremental"],
            ["kbuildsycoca5", "--noincremental"],
        ):
            if shutil.which(cmd[0]):
                try: subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=8)
                except Exception: pass
        return os.path.join(dest, "cargodeck-scanner.py")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

# ---------------------------------------------------------------- Töne
def make_wav(notes, vol=0.07, rate=44100):
    total = max(s + l for _, s, l in notes) + 0.03
    n = int(total * rate); buf = [0.0] * n
    for f, s, l in notes:
        s0, cnt = int(s * rate), int(l * rate)
        for i in range(min(cnt, n - s0)):
            t = i / rate
            env = min(1, t / 0.008) * math.exp(-t * 18 / max(l, 0.05) * 0.35) * min(1, (cnt - i) / (0.02 * rate))
            buf[s0 + i] += env * (math.sin(2 * math.pi * f * t) + 0.25 * math.sin(4 * math.pi * f * t))
    out = io.BytesIO()
    with wave.open(out, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(rate)
        w.writeframes(b"".join(struct.pack("<h", max(-32767, min(32767, int(v * vol * 32767)))) for v in buf))
    return out.getvalue()

SOUNDS = {"on": [(660, 0, .09), (880, .07, .14)], "off": [(740, 0, .09), (554, .07, .14)],
          "ok": [(784, 0, .08), (988, .06, .08), (1319, .12, .18)], "err": [(330, 0, .16)], "queued": [(698, 0, .12)],
          "shot": [(1175, 0, .05), (1568, .04, .06)],
          "ramp": [(440, 0, .08), (587, .10, .11)],
          "qt10": [(880, 0, .06), (1175, .07, .12)],
          "fuel": [(392, 0, .10), (349, .12, .14)],
          "srv_bad": [(294, 0, .11), (262, .13, .16)],
          "hdr_warn": [(370, 0, .09), (311, .11, .14)]}
_sound_files = {}
_sound_lock = threading.Lock()
def _spawn_reap(args):
    p = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    threading.Thread(target=p.wait, daemon=True).start()

def play(kind):
    player = next((p for p in ("pw-play", "paplay", "aplay") if shutil.which(p)), None)
    if not player: return
    try:
        with _sound_lock:
            path = _sound_files.get(kind)
            if not path:
                sdir = os.path.join(_private_run_dir(), "sounds")
                os.makedirs(sdir, mode=0o700, exist_ok=True)
                path = os.path.join(sdir, f"{kind}.wav")
                if not os.path.isfile(path):
                    fd, tmp_w = tempfile.mkstemp(prefix=".snd-", suffix=".wav", dir=sdir)
                    with os.fdopen(fd, "wb") as f: f.write(make_wav(SOUNDS[kind]))
                    os.replace(tmp_w, path)
                _sound_files[kind] = path
        args = [player, path] if player != "aplay" else [player, "-q", path]
        _spawn_reap(args)
    except Exception: pass

def notify(text):
    if shutil.which("notify-send"):
        try: _spawn_reap(["notify-send", "-a", "SC CargoDeck Capture", "-t", "3500", "Cargo Deck", text])
        except Exception: pass

# ---------------------------------------------------------------- Screenshot
def _run_png(cmd, use_file=False):
    if use_file:
        fd, path = tempfile.mkstemp(prefix="cds-", suffix=".png", dir=_private_run_dir()); os.close(fd)
        try:
            subprocess.run([a.replace("{file}", path) for a in cmd], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15, check=True)
            from PIL import Image
            im = Image.open(path); im.load(); return im
        finally:
            try: os.remove(path)
            except Exception: pass
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=15, check=True)
    from PIL import Image
    im = Image.open(io.BytesIO(r.stdout)); im.load(); return im

def _pil_grab():
    from PIL import ImageGrab
    return ImageGrab.grab()

# ---------------------------------------------------------------- Nur der Bildschirm mit dem Spiel
_last_mon = None   # zuletzt erkannter Bildschirm des Spiels
_SELF_TITLE = "SC CargoDeck Capture"

def monitors():
    """Alle Bildschirme als (Name, x, y, Breite, Höhe) in X11 Koordinaten, auch unter XWayland."""
    out = []
    if os.environ.get("DISPLAY") and shutil.which("xrandr"):
        try:
            r = subprocess.run(["xrandr", "--listactivemonitors"], capture_output=True, text=True, timeout=5).stdout
            for line in r.splitlines()[1:]:
                m = re.search(r"(\d+)/\d+x(\d+)/\d+\+(-?\d+)\+(-?\d+)\s+(\S+)\s*$", line)
                if m: out.append((m.group(5), int(m.group(3)), int(m.group(4)), int(m.group(1)), int(m.group(2))))
        except Exception: pass
    if not out and os.environ.get("DISPLAY"):
        d = None
        try:
            from Xlib import display
            from Xlib.ext import randr
            d = display.Display()
            for mo in randr.get_monitors(d.screen().root).monitors:
                out.append((d.get_atom_name(mo.name), mo.x, mo.y, mo.width_in_pixels, mo.height_in_pixels))
        except Exception: pass
        finally:
            if d is not None:
                try: d.close()
                except Exception: pass
    return out

def _game_point():
    """Mitte des aktiven Fensters, wenn es nicht der Scanner selbst ist. Sonst die Maus."""
    if not os.environ.get("DISPLAY"): return None
    try:
        from Xlib import display, X
        d = display.Display(); root = d.screen().root
        try:
            prop = root.get_full_property(d.intern_atom("_NET_ACTIVE_WINDOW"), X.AnyPropertyType)
            wid = prop.value[0] if prop and len(prop.value) else 0
            if wid:
                w = d.create_resource_object("window", wid)
                nm = w.get_full_property(d.intern_atom("_NET_WM_NAME"), 0)
                name = (nm.value.decode("utf-8", "ignore") if nm and isinstance(nm.value, bytes) else str(nm.value) if nm else "") or (w.get_wm_name() or "")
                if _SELF_TITLE not in str(name):
                    g = w.get_geometry(); t = root.translate_coords(w, 0, 0)
                    if g.width > 100 and g.height > 100: return (t.x + g.width // 2, t.y + g.height // 2)
            p = root.query_pointer(); return (p.root_x, p.root_y)
        finally: d.close()
    except Exception: pass
    if shutil.which("xdotool"):
        try:
            r = subprocess.run(["xdotool", "getmouselocation", "--shell"], capture_output=True, text=True, timeout=3).stdout
            v = dict(l.split("=", 1) for l in r.split() if "=" in l); return (int(v["X"]), int(v["Y"]))
        except Exception: pass
    return None

_mon_lock = threading.Lock()
_last_mon_t = 0.0

def forget_monitor():
    """Beim nächsten Bild neu suchen, auf welchem Bildschirm das Terminal ist."""
    global _last_mon_t
    with _mon_lock:
        _last_mon_t = 0.0

def _terminal_center(im):
    """Kurz und grob lesen, wo auf dem Gesamtbild die Terminal Wörter stehen."""
    if not tesseract_ok():
        return None
    try:
        from PIL import Image
        sc = min(1.0, 2400 / im.width)
        small = im.resize((max(1, int(im.width * sc)), max(1, int(im.height * sc))), Image.BILINEAR) if sc < 1 else im
        lines = _tsv_lines(_tess(_gray(small, mx=True, invert=True, k=1.3), 11), sc, 0, 0)
        hits = [l for l in lines if TERM_WORD.search(l["t"])]
        if len(hits) < 2: return None
        xs = sorted(l["x"] + l["w"] / 2 for l in hits); ys = sorted(l["y"] + l["h"] / 2 for l in hits)
        return (xs[len(xs) // 2], ys[len(ys) // 2])
    except Exception:
        return None

def pick_monitor(im, want="auto"):
    """Bildschirm wählen: fest eingestellt, sonst der, auf dem das Terminal zu sehen ist."""
    global _last_mon, _last_mon_t
    mons = monitors()
    if len(mons) <= 1 or want == "all": return None, mons
    # Wenn das gelieferte Bild bereits exakt zu einem einzelnen Monitor passt (z. B. Portal Einzelmonitor-Auswahl), nie halbieren!
    x0 = min(m[1] for m in mons); y0 = min(m[2] for m in mons)
    vx_w = max(1, max(m[1] + m[3] for m in mons) - x0)
    vx_h = max(1, max(m[2] + m[4] for m in mons) - y0)
    for m in mons:
        if abs(im.width - m[3]) <= max(32, m[3] * 0.05) and abs(im.height - m[4]) <= max(32, m[4] * 0.05):
            if abs(im.width - vx_w) > max(64, vx_w * 0.12) or abs(im.height - vx_h) > max(64, vx_h * 0.12):
                return None, mons
    if want not in ("auto", "", None):
        for m in mons:
            if m[0] == want: return m, mons
    by = {m[0]: m for m in mons}
    with _mon_lock:
        lm, lmt = _last_mon, _last_mon_t
    if lm in by and time.time() - lmt < 120: return by[lm], mons
    # 1. Aktives Fenster (wenn nicht der Scanner) bevorzugen -> 0 ms statt 2 s Tesseract-Vollbildscan!
    pt = _game_point()
    if pt:
        for m in mons:
            if m[1] <= pt[0] < m[1] + m[3] and m[2] <= pt[1] < m[2] + m[4]:
                with _mon_lock:
                    _last_mon, _last_mon_t = m[0], time.time()
                return m, mons
    # 2. Fallback: grober Terminal-Check per Tesseract (nur wenn PaddleOCR nicht aktiv)
    c = None if paddle_available() else _terminal_center(im)
    if c:
        sx = im.width / float(vx_w); sy = im.height / float(vx_h)
        px, py = c[0] / sx + x0, c[1] / sy + y0
        for m in mons:
            if m[1] <= px < m[1] + m[3] and m[2] <= py < m[2] + m[4]:
                with _mon_lock:
                    _last_mon, _last_mon_t = m[0], time.time()
                return m, mons
    if lm in by: return by[lm], mons
    return mons[0], mons

def crop_to(im, mon, mons):
    """Aus einem Bild aller Bildschirme nur den gewählten ausschneiden, auch bei Skalierung."""
    if not mon or not mons: return im
    x0 = min(m[1] for m in mons); y0 = min(m[2] for m in mons)
    x1 = max(m[1] + m[3] for m in mons); y1 = max(m[2] + m[4] for m in mons)
    sx, sy = im.width / max(1, x1 - x0), im.height / max(1, y1 - y0)
    box = (round((mon[1] - x0) * sx), round((mon[2] - y0) * sy), round((mon[1] - x0 + mon[3]) * sx), round((mon[2] - y0 + mon[4]) * sy))
    return im.crop(box)

SHOT_METHODS = [
    # Name, nötiges Programm, Aufruf, nur Wayland. Immer der ganze Desktop, den richtigen Bildschirm schneiden wir selbst aus.
    ("grim", "grim", lambda: _run_png(["grim", "-t", "png", "-"]), True),
    ("spectacle", "spectacle", lambda: _run_png(["spectacle", "-b", "-n", "-f", "-o", "{file}"], True), True),
    ("portal", None, lambda: portal_screenshot(), True),
    ("gnome-screenshot", "gnome-screenshot", lambda: _run_png(["gnome-screenshot", "-f", "{file}"], True), True),
    ("flameshot", "flameshot", lambda: _run_png(["flameshot", "full", "-r"]), False),
    ("x11", None, _pil_grab, False),
    ("maim", "maim", lambda: _run_png(["maim"]), False),
    ("scrot", "scrot", lambda: _run_png(["scrot", "-o", "{file}"], True), False),
    ("import", "import", lambda: _run_png(["import", "-window", "root", "png:-"]), False),
]
_shot_ok = None
def screenshot(pref="auto", screen="auto"):
    """Nur den Bildschirm mit dem Spiel aufnehmen. Unter Wayland über die Werkzeuge des Desktops, unter X11 direkt."""
    global _shot_ok
    wayland = bool(os.environ.get("WAYLAND_DISPLAY"))
    order = [m for m in SHOT_METHODS if (m[0] == pref if pref != "auto" else True)]
    if pref == "auto":
        with _mon_lock:
            sok = _shot_ok
        if sok: order = [m for m in SHOT_METHODS if m[0] == sok] + [m for m in SHOT_METHODS if m[0] != sok]
        elif not wayland: order = [m for m in SHOT_METHODS if not m[3]]
    last = None
    for name, need, fn, _ in order:
        if need and not shutil.which(need): continue
        if name == "x11" and not os.environ.get("DISPLAY"): continue
        if name == "portal" and not portal_ok(): continue
        try:
            raw_im = fn()
            full = raw_im.convert("RGB") if raw_im.mode != "RGB" else raw_im
            if full is not raw_im: raw_im.close()
            if full.width < 200 or full.height < 200: full.close(); continue
            if max(full.resize((32, 18)).convert("L").tobytes()) < 8: full.close(); continue
            im = full
            mon, mons = pick_monitor(full, screen)
            if mon:
                im2 = crop_to(full, mon, mons); name = f"{name}, {mon[0]}"
                if max(im2.resize((32, 18)).convert("L").tobytes()) < 8:
                    im2.close(); name = name.split(",")[0]
                else:
                    full.close(); im = im2
            if max(im.resize((32, 18)).convert("L").tobytes()) < 8: im.close(); continue
            with _mon_lock:
                _shot_ok = name.split(",")[0]
            return im, name
        except Exception as e: last = e
    raise RuntimeError(T("no_shot") + (f" ({last})" if last else ""))

def _prepare_ocr_image(im):
    """Black-frame guard (Exclusive Fullscreen) + gentle HDR-to-SDR contrast normalization before OCR."""
    from PIL import ImageOps
    sample = im.resize((96, 54)).convert("L").tobytes()
    n = len(sample) or 1
    mean = sum(sample) / n
    var = sum((b - mean) ** 2 for b in sample) / n
    if mean < 4.0 and var < 9.0:
        return None, "black"
    s_sorted = sorted(sample)
    p5, p95 = s_sorted[int(n * 0.05)], s_sorted[int(n * 0.95)]
    hdr_env = bool(os.environ.get("DXVK_HDR") or os.environ.get("PROTON_ENABLE_HDR") or os.environ.get("ENABLE_HDR_WSI"))
    # Washed-out PQ/HDR capture in SDR grabber has lifted blacks & compressed highlights (preserve_tone verhindert Farbstich!)
    if (p95 < 162 and p5 > 26) or (hdr_env and p95 < 190):
        try: norm = ImageOps.autocontrast(im, cutoff=1, preserve_tone=True)
        except TypeError: norm = ImageOps.autocontrast(im, cutoff=1)
        return norm, "hdr"
    return im, "ok"

def is_gamescope():
    return bool(os.environ.get("GAMESCOPE_WAYLAND_DISPLAY") or "gamescope" in (os.environ.get("XDG_CURRENT_DESKTOP") or "").lower())

def find_sc_game_logs(custom=""):
    """Find live Star Citizen Game.log files across custom folder, running SC process, LUG, Lutris, Heroic, Bottles, Steam/Proton & Wine."""
    channels = ("LIVE", "HOTFIX", "PTU", "EPTU", "TECH-PREVIEW")
    found = []
    seen = set()

    def add_file(p, ch=""):
        try:
            ap = os.path.abspath(p)
            if ap in seen or not os.path.isfile(ap):
                return
            seen.add(ap)
            if not ch:
                par = os.path.basename(os.path.dirname(ap)).upper()
                ch = par if par in channels else "LIVE"
            found.append((os.path.getmtime(ap), ch, ap))
        except OSError:
            pass

    def add_root(r):
        if not r or not os.path.isdir(r):
            return
        add_file(os.path.join(r, "Game.log"))
        for ch in channels:
            add_file(os.path.join(r, ch, "Game.log"), ch)
            add_file(os.path.join(r, "StarCitizen", ch, "Game.log"), ch)
        for sub in (
            os.path.join("drive_c", "Program Files", "Roberts Space Industries", "StarCitizen"),
            os.path.join("pfx", "drive_c", "Program Files", "Roberts Space Industries", "StarCitizen"),
            os.path.join("Roberts Space Industries", "StarCitizen"),
        ):
            sr = os.path.join(r, sub)
            if os.path.isdir(sr):
                for ch in channels:
                    add_file(os.path.join(sr, ch, "Game.log"), ch)

    # 1. Benutzerdefinierter Ordner oder direkter Game.log-Pfad
    c = str(custom or "").strip().strip('"').strip("'")
    if c:
        c = os.path.expanduser(c)
        if os.path.isfile(c):
            add_file(c)
        elif os.path.isdir(c):
            add_root(c)
        if found:
            found.sort(reverse=True)
            return found

    home = os.path.expanduser("~")
    roots = [
        os.path.join(home, "Games", "star-citizen"),
        os.path.join(home, "Games", "starcitizen"),
        os.path.join(home, "Games", "StarCitizen"),
        os.path.join(home, "Games", "Heroic", "Prefixes", "StarCitizen"),
        os.path.join(home, "Games", "Heroic", "Prefixes", "star-citizen"),
        os.path.join(home, "StarCitizen"),
    ]
    # 2. Laufender StarCitizen.exe Prozess (/proc/<pid>/cmdline, cwd, WINEPREFIX)
    try:
        for pid in os.listdir("/proc"):
            if not pid.isdigit():
                continue
            try:
                with open(f"/proc/{pid}/cmdline", "rb") as f:
                    cl = f.read(4096).decode("utf-8", "ignore").lower()
                if "starcitizen.exe" not in cl and "rsilauncher" not in cl and "rsi launcher" not in cl:
                    continue
                try:
                    cwd = os.readlink(f"/proc/{pid}/cwd")
                    roots.append(cwd)
                    roots.append(os.path.dirname(cwd))
                except OSError:
                    pass
                try:
                    with open(f"/proc/{pid}/environ", "rb") as ef:
                        for kv in ef.read(65536).split(b"\x00"):
                            if kv.startswith(b"WINEPREFIX="):
                                roots.append(kv[11:].decode("utf-8", "ignore"))
                except OSError:
                    pass
            except OSError:
                continue
    except Exception:
        pass
    # 3. LUG Helper & Lutris & Bottles & Steam Proton Prefixes (inkl. Flatpak & libraryfolders.vdf)
    try:
        lug_cfg = os.path.join(home, ".config", "starcitizen-lug", "config.sh")
        if os.path.isfile(lug_cfg):
            with open(lug_cfg, "r", encoding="utf-8", errors="ignore") as f:
                for m in re.finditer(r'(?:wine_prefix|install_dir|sc_dir)\s*=\s*["\']?([^"\'\n]+)', f.read()):
                    roots.append(os.path.expanduser(m.group(1).strip()))
    except Exception:
        pass
    for lg_dir in (
        os.path.join(home, ".config", "lutris", "games"),
        os.path.join(home, ".var", "app", "net.lutris.Lutris", "config", "lutris", "games"),
    ):
        try:
            if os.path.isdir(lg_dir):
                for fn in os.listdir(lg_dir):
                    if "star" in fn.lower() and "citizen" in fn.lower():
                        with open(os.path.join(lg_dir, fn), "r", encoding="utf-8", errors="ignore") as f:
                            for m in re.finditer(r'(?:prefix|working_dir)\s*:\s*([^\n]+)', f.read()):
                                roots.append(os.path.expanduser(m.group(1).strip().strip('"\'')))
        except Exception:
            pass
    for bot_dir in (
        os.path.join(home, ".local", "share", "bottles", "bottles"),
        os.path.join(home, ".var", "app", "com.usebottles.bottles", "data", "bottles", "bottles"),
    ):
        try:
            if os.path.isdir(bot_dir):
                for fn in os.listdir(bot_dir):
                    roots.append(os.path.join(bot_dir, fn))
        except Exception:
            pass
    steam_bases = [
        os.path.join(home, ".local", "share", "Steam"),
        os.path.join(home, ".steam", "steam"),
        os.path.join(home, ".var", "app", "com.valvesoftware.Steam", ".local", "share", "Steam"),
    ]
    compat_dirs = []
    for sb in list(steam_bases):
        cd = os.path.join(sb, "steamapps", "compatdata")
        if os.path.isdir(cd):
            compat_dirs.append(cd)
        vdf = os.path.join(sb, "steamapps", "libraryfolders.vdf")
        if os.path.isfile(vdf):
            try:
                with open(vdf, "r", encoding="utf-8", errors="ignore") as f:
                    for m in re.finditer(r'"path"\s+"([^"]+)"', f.read()):
                        cd2 = os.path.join(m.group(1).replace("\\\\", "/"), "steamapps", "compatdata")
                        if os.path.isdir(cd2):
                            compat_dirs.append(cd2)
            except Exception:
                pass
    seen_cd = set()
    for st_dir in compat_dirs:
        rcd = os.path.realpath(st_dir)
        if rcd in seen_cd:
            continue
        seen_cd.add(rcd)
        try:
            for fn in os.listdir(st_dir):
                pfx = os.path.join(st_dir, fn, "pfx")
                if not os.path.isdir(pfx):
                    continue
                if os.path.isdir(os.path.join(pfx, "drive_c", "Program Files", "Roberts Space Industries", "StarCitizen")):
                    roots.append(pfx)
        except Exception:
            pass

    # 4. RSI Launcher log.log nach custom libraryFolder durchsuchen (dedupliziert, inkl. Wine dosdevices/{drv}:)
    uniq_roots, seen_r = [], set()
    for r in roots:
        if not r:
            continue
        rr = os.path.realpath(os.path.expanduser(r))
        if rr not in seen_r:
            seen_r.add(rr); uniq_roots.append(r)
    roots = uniq_roots
    rsi_rel = os.path.join("drive_c", "users")
    for r in list(roots):
        ud = os.path.join(r, rsi_rel)
        if not os.path.isdir(ud):
            continue
        try:
            for u in os.listdir(ud):
                rl = os.path.join(ud, u, "AppData", "Roaming", "rsilauncher", "logs", "log.log")
                if os.path.isfile(rl):
                    with open(rl, "rb") as f:
                        f.seek(max(0, os.path.getsize(rl) - 262144))
                        txt = f.read().decode("utf-8", "ignore")
                    for m in re.finditer(r'"libraryFolder"\s*:\s*"([^"]+)"', txt, re.I):
                        win_p = m.group(1).replace("\\\\", "/").replace("\\", "/")
                        if len(win_p) >= 2 and win_p[1] == ":":
                            drv = win_p[0].lower()
                            rest = win_p[2:].lstrip("/")
                            if drv == "z":
                                roots.append("/" + rest)
                            else:
                                dd = os.path.join(r, "dosdevices", f"{drv}:")
                                if os.path.isdir(dd):
                                    roots.append(os.path.join(os.path.realpath(dd), rest))
                                else:
                                    roots.append(os.path.join(r, f"drive_{drv}", rest))
        except Exception:
            pass

    for r in roots:
        add_root(r)
    found.sort(reverse=True)
    return found


class GameLogWatcher:
    """Liest Star Citizen Game.log mit und erkennt abgeschlossene Käufe & Verkäufe am Terminal (1:1 Port von GameLog.cs)."""
    _RE_LOC = re.compile(r"<RequestLocationInventory>[^\n]{0,300}?Location\[([^\]]{1,120})\]")
    _RE_INV = re.compile(r"LoadShopInventoryData[^\n]{0,300}?shopId\[(\d+)\][^\n]{0,300}?commodityName\[([^\]]{1,60})\]")
    _RE_BUY = re.compile(r"SendCommodityBuyRequest[^\n]{0,240}?shopId\[(\d+)\][^\n]{0,240}?shopName\[([^\]]{1,80})\][^\n]{0,240}?shopPricePerCentiSCU\[([\d.]+)\][^\n]{0,240}?resourceGUID\[([0-9a-fA-F-]{36})\][^\n]{0,240}?quantity\[([\d.]+)\s*cSCU\]")
    _RE_SELL = re.compile(r"SendCommoditySellRequest[^\n]{0,240}?shopId\[(\d+)\][^\n]{0,240}?shopName\[([^\]]{1,80})\][^\n]{0,240}?amount\[([\d.]+)\][^\n]{0,240}?resourceGUID\[([0-9a-fA-F-]{36})\][^\n]{0,240}?quantity\[([\d.]+)\]")
    _RE_ADD = re.compile(r"AddPlayerCommodityItem[^\n]{0,240}?shopId\[(\d+)\]")
    _RE_ISO_FRAC = re.compile(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})\.(\d+)(.*)$")

    def __init__(self, path, channel="LIVE"):
        self.path = path
        self.channel = channel
        self._lock = threading.Lock()
        self.pos = -1
        self._ino = None
        self._dec = codecs.getincrementaldecoder("utf-8")("ignore")
        self.rest = ""
        self.loc = None
        self.inv = {}
        self.wait_buy = []
        self.ready = []
        self.last_event = 0.0

    @classmethod
    def _time_ms(cls, line):
        if len(line) > 12 and line[0] == "<":
            end = line.find(">", 1)
            if end > 10:
                s = line[1:end].replace("Z", "+00:00")
                mf = cls._RE_ISO_FRAC.match(s)
                if mf:
                    frac = (mf.group(2)[:6]).ljust(6, "0")
                    s = f"{mf.group(1)}.{frac}{mf.group(3)}"
                try:
                    import datetime
                    dt = datetime.datetime.fromisoformat(s)
                    if dt.tzinfo is None:
                        dt = dt.replace(tzinfo=datetime.timezone.utc)
                    return int(dt.timestamp() * 1000)
                except Exception:
                    pass
        return int(time.time() * 1000)

    def poll(self):
        if not self.path or not os.path.isfile(self.path):
            return
        try:
            st_f = os.stat(self.path)
            ln = st_f.st_size
            ino = (st_f.st_dev, st_f.st_ino)
        except OSError:
            return
        with self._lock:
            if self.pos < 0:
                # Erststart: letzte 256 KB (bei Miss bis 2 MB) nach Standort scannen, keine alten Trades senden
                try:
                    with open(self.path, "rb") as f:
                        for win_sz in (262144, 2 * 1024 * 1024):
                            f.seek(max(0, ln - win_sz))
                            tail = f.read(min(ln, win_sz)).decode("utf-8", "ignore")
                            for line in tail.splitlines():
                                if "<RequestLocationInventory>" in line:
                                    m = self._RE_LOC.search(line[:2048])
                                    if m:
                                        self.loc = m.group(1)
                            if self.loc or ln <= win_sz:
                                break
                except OSError:
                    pass
                self.pos = ln
                self._ino = ino
                self._dec.reset()
                return
            if (self._ino is not None and ino != self._ino) or ln < self.pos:
                self.pos = 0; self._ino = ino; self.rest = ""; self.loc = None
                self.inv.clear(); self.wait_buy.clear(); self._dec.reset()
            if ln == self.pos:
                self._expire(); return
            try:
                with open(self.path, "rb") as f:
                    f.seek(self.pos)
                    chunk = f.read(min(ln - self.pos, 4 * 1024 * 1024))
                self.pos += len(chunk)
                text = self.rest + self._dec.decode(chunk, False)
                cut = text.rfind("\n")
                if cut < 0:
                    self.rest = text[-65536:] if len(text) > 65536 else text
                    return
                self.rest = text[cut + 1:][-65536:]
                for line in text[:cut].splitlines():
                    if len(line) <= 4096:
                        self._line(line)
            except OSError:
                pass
            self._expire()

    def _line(self, l):
        if "<RequestLocationInventory>" in l:
            m = self._RE_LOC.search(l)
            if m:
                self.loc = m.group(1)
                self.inv.clear()
            return
        if "LoadShopInventoryData" in l:
            m = self._RE_INV.search(l)
            if m:
                if len(self.inv) >= 64 and m.group(1) not in self.inv:
                    self.inv.pop(next(iter(self.inv)), None)
                s = self.inv.setdefault(m.group(1), set())
                if len(s) < 40: s.add(m.group(2))
            return
        if "SendCommodityBuyRequest" in l:
            m = self._RE_BUY.search(l)
            if not m or not self.loc: return
            try:
                pc, qc = float(m.group(3)), float(m.group(5))
            except ValueError:
                return
            if qc <= 0: return
            t = self._trade("buy", m.group(2), m.group(4), pc * 100.0, qc / 100.0, self._time_ms(l), m.group(1))
            self.wait_buy.append((t, m.group(1), time.monotonic()))
            if len(self.wait_buy) > 60:
                del self.wait_buy[:-60]
            self.last_event = time.monotonic()
            return
        if "AddPlayerCommodityItem" in l:
            m = self._RE_ADD.search(l)
            if not m: return
            sid = m.group(1)
            for i, (t, wsid, _at) in enumerate(self.wait_buy):
                if wsid == sid:
                    self.ready.append(t)
                    if len(self.ready) > 200:
                        del self.ready[:-200]
                    self.wait_buy.pop(i)
                    self.last_event = time.monotonic()
                    break
            return
        if "SendCommoditySellRequest" in l:
            m = self._RE_SELL.search(l)
            if not m or not self.loc: return
            try:
                amt, q = float(m.group(3)), float(m.group(5))
            except ValueError:
                return
            if q <= 0: return
            self.ready.append(self._trade("sell", m.group(2), m.group(4), amt / q, q, self._time_ms(l), m.group(1)))
            if len(self.ready) > 200:
                del self.ready[:-200]
            self.last_event = time.monotonic()

    def _trade(self, kind, shop, guid, price, qty, ts_ms, shop_id):
        return {
            "kind": kind, "loc": self.loc, "shop": shop, "guid": guid.lower(),
            "inv": list(self.inv.get(shop_id) or ())[:40],
            "price": round(price, 2), "qty": round(qty, 3), "time": ts_ms,
        }

    def _expire(self):
        now = time.monotonic()
        self.wait_buy = [w for w in self.wait_buy if now - w[2] < 30.0]

    def take(self):
        with self._lock:
            now = time.monotonic()
            if not self.ready or (now - self.last_event) < 1.5:
                return None
            if self.wait_buy and (now - self.last_event) < 6.0:
                return None
            out = list(self.ready[:30])
            self.ready = self.ready[30:]
            return out

    def requeue(self, batch):
        if not batch:
            return
        with self._lock:
            self.ready = (list(batch) + self.ready)[:200]

def _parse_tel_addr(addr):
    raw_a = str(addr or "127.0.0.1:2942").replace("http://", "").replace("https://", "").strip()
    if raw_a.startswith("["):
        host, _, rest = raw_a[1:].partition("]")
        port_s = rest.lstrip(":")
    elif raw_a == "::1":
        host, port_s = "::1", ""
    elif ":" in raw_a:
        host, _, port_s = raw_a.rpartition(":")
    else:
        host, port_s = raw_a, ""
    host = host if host in ("127.0.0.1", "localhost", "::1") else "127.0.0.1"
    try: port = int(port_s or 2942)
    except Exception: port = 2942
    return host, port

def diagnose_telemetry(addr, passphrase):
    """3-step Telemetry Doctor: (1) SC process/channel, (2) TCP 127.0.0.1:2942, (3) Passphrase/Auth."""
    steps = []
    # Step 1: SC process or Game.log (comm + cmdline für Wine/Proton)
    sc_proc = False
    try:
        for pid in os.listdir("/proc"):
            if not pid.isdigit(): continue
            try:
                with open(f"/proc/{pid}/comm", "rb") as f:
                    if b"starcitizen" in f.read(64).lower():
                        sc_proc = True; break
                with open(f"/proc/{pid}/cmdline", "rb") as f:
                    if b"starcitizen.exe" in f.read(4096).lower():
                        sc_proc = True; break
            except OSError: continue
    except Exception: pass
    logs = find_sc_game_logs()
    ch = logs[0][1] if logs else ""
    if sc_proc:
        steps.append(("ok", f"1. Star Citizen aktiv" + (f" ({ch})" if ch else "")))
    elif logs:
        steps.append(("warn", f"1. SC nicht aktiv (Installation gefunden: {ch})"))
    else:
        steps.append(("warn", "1. Star Citizen Prozess nicht erkannt"))
    # Step 2: Port reachability (strikter Loopback-Clamp wie TelemetryClient)
    host, port = _parse_tel_addr(addr)
    port_ok = False
    try:
        s = socket.create_connection((host, port), timeout=1.8)
        s.close(); port_ok = True
        steps.append(("ok", f"2. Telemetrie-Port {host}:{port} erreichbar"))
    except OSError as e:
        steps.append(("bad", f"2. Port {host}:{port} geschlossen (SC: Options > Comms/FOIP > Game Telemetry > Yes)"))
    # Step 3: Passphrase sanity
    clean_p, err = validate_passphrase(passphrase)
    if not clean_p:
        steps.append(("bad", "3. Passphrase fehlt oder enthält ungültige Zeichen (nur ASCII)" if err else "3. Passphrase noch nicht eingetragen"))
    elif port_ok:
        steps.append(("ok", "3. Passphrase gesetzt & Format gültig"))
    else:
        steps.append(("warn", "3. Passphrase gesetzt (wartet auf SC-Port)"))
    return steps

# ---------------------------------------------------------------- Texterkennung
_tess_ok_cache = None
def tesseract_ok():
    global _tess_ok_cache
    if _tess_ok_cache is not None:
        return _tess_ok_cache
    if not shutil.which("tesseract"):
        _tess_ok_cache = False
        return False
    try:
        r = subprocess.run(["tesseract", "--list-langs"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, timeout=5)
        langs = {ln.strip().lower() for ln in (r.stdout or "").splitlines() if ln.strip()}
        _tess_ok_cache = (r.returncode == 0 and "eng" in langs)
    except Exception:
        _tess_ok_cache = False
    return _tess_ok_cache

def _gray(im, mx=True, invert=False, k=1.0):
    """Hellster Farbkanal (rote und orange Schrift bleibt hell) oder Grau, optional umgedreht und mit mehr Kontrast."""
    from PIL import ImageChops, ImageOps
    if mx:
        r, g, b = im.split(); g2 = ImageChops.lighter(ImageChops.lighter(r, g), b)
    else:
        g2 = im.convert("L")
    if invert: g2 = ImageOps.invert(g2)
    if k != 1.0: g2 = g2.point(lambda v: max(0, min(255, int((v - 128) * k + 128))))
    return g2

def _otsu(g):
    h = g.histogram(); tot = sum(h)
    s = sum(i * h[i] for i in range(256)); sb = 0; wb = 0; best = -1; th = 128
    for t in range(256):
        wb += h[t]
        if wb == 0: continue
        wf = tot - wb
        if wf == 0: break
        sb += t * h[t]
        mb, mf = sb / wb, (s - sb) / wf
        v = wb * wf * (mb - mf) ** 2
        if v > best: best, th = v, t
    bright = sum(h[th + 1:])
    return th, bright < tot / 2

def _tess(img, psm=11):
    buf = io.BytesIO(); img.save(buf, "PNG")
    env = dict(os.environ, OMP_THREAD_LIMIT="1")
    r = subprocess.run(["tesseract", "stdin", "stdout", "-l", "eng", "--psm", str(psm), "tsv"], input=buf.getvalue(),
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=90, env=env)
    if r.returncode != 0:
        err = (r.stderr or b"").decode("utf-8", "replace").strip().splitlines()
        raise RuntimeError(f"tesseract rc={r.returncode}" + (f": {err[-1][:120]}" if err else ""))
    return r.stdout.decode("utf-8", "replace")

def _tsv_lines(tsv, scale, ox, oy):
    groups = {}
    for row in tsv.split("\n")[1:]:
        c = row.split("\t")
        if len(c) < 12 or c[0] != "5": continue
        t = c[11].strip()
        try: conf = float(c[10])
        except ValueError: conf = 0
        # Preise in der Terminal Schrift bekommen oft sehr tiefe Sicherheit, die trotzdem behalten
        if not t or (conf < 20 and not re.search(r"\d.*/\s*[S5$]", t, re.I) and not re.fullmatch(r"[\d.,]{3,}", t)): continue
        k = (c[2], c[3], c[4]); x, y, w, h = int(c[6]), int(c[7]), int(c[8]), int(c[9])
        g = groups.get(k)
        if not g: groups[k] = {"t": t, "x1": x, "y1": y, "x2": x + w, "y2": y + h}
        else:
            g["t"] += " " + t; g["x1"] = min(g["x1"], x); g["y1"] = min(g["y1"], y); g["x2"] = max(g["x2"], x + w); g["y2"] = max(g["y2"], y + h)
    return [{"t": g["t"], "x": round(g["x1"] / scale + ox), "y": round(g["y1"] / scale + oy),
             "w": round((g["x2"] - g["x1"]) / scale), "h": round((g["y2"] - g["y1"]) / scale)} for g in groups.values()]

def _read(src, box, scale, mx=True, invert=True, k=1.0, binar=False, psm=11):
    from PIL import Image
    x, y, w, h = box
    crop = src.crop((x, y, x + w, y + h))
    nw, nh = max(1, int(w * scale)), max(1, int(h * scale))
    crop = crop.resize((nw, nh), Image.BICUBIC)
    g = _gray(crop, mx=mx, invert=invert and not binar, k=k)
    if binar:
        th, text_bright = _otsu(g)
        g = g.point(lambda v: 0 if (v > th) == text_bright else 255)
        pad = max(8, nh // 4)
        canvas = Image.new("L", (nw + pad * 2, nh + pad * 2), 255); canvas.paste(g, (pad, pad)); g = canvas
        lines = _tsv_lines(_tess(g, psm), scale, x - pad / scale, y - pad / scale)
    else:
        lines = _tsv_lines(_tess(g, psm), scale, x, y)
    return lines

def _find_terminal(lines, W, H):
    hits = [l for l in lines if TERM_WORD.search(l["t"])]
    if len(hits) < 3: return None
    x1 = min(l["x"] for l in hits); y1 = min(l["y"] for l in hits)
    x2 = max(l["x"] + l["w"] for l in hits); y2 = max(l["y"] + l["h"] for l in hits)
    px, py = int(W * .06), int(H * .05)
    r = (max(0, x1 - px), max(0, y1 - py), min(W, x2 + px), min(H, y2 + py))
    w, h = r[2] - r[0], r[3] - r[1]
    if w < W * .2 or h < H * .2 or w * h > W * H * .85: return None
    return (r[0], r[1], w, h)

def _price_regions(lines, W, H):
    boxes = []
    for l in lines:
        if not PRICE_LINE.search(l["t"]) or not (4 < l["h"] < H / 8) or l["w"] > W / 3: continue
        r = [max(0, l["x"] - l["h"]), max(0, l["y"] - l["h"] // 3), l["w"] + l["h"] * 2, l["h"] + l["h"] * 2 // 3]
        r[2] = min(r[2], W - r[0]); r[3] = min(r[3], H - r[1])
        for b in boxes:
            if b[0] < r[0] + r[2] and r[0] < b[0] + b[2] and b[1] < r[1] + r[3] and r[1] < b[1] + b[3] and abs((b[1] + b[3] / 2) - (r[1] + r[3] / 2)) < max(b[3], r[3]) / 2:
                nx, ny = min(b[0], r[0]), min(b[1], r[1]); b[2] = max(b[0] + b[2], r[0] + r[2]) - nx; b[3] = max(b[1] + b[3], r[1] + r[3]) - ny; b[0], b[1] = nx, ny
                break
        else: boxes.append(r)
    return [tuple(b) for b in boxes if b[2] > 8 and b[3] > 6][:24]

def _overlap(a, b):
    x1, x2 = max(a["x"], b["x"]), min(a["x"] + a["w"], b["x"] + b["w"])
    y1, y2 = max(a["y"], b["y"]), min(a["y"] + a["h"], b["y"] + b["h"])
    return x2 > x1 and y2 > y1 and (y2 - y1) > min(a["h"], b["h"]) * .4

def run_ocr(shots, quick=False):
    """Mehrere Durchgänge, gleiches Format wie die Windows App, damit die Website es gleich auswertet."""
    src = shots[0]; W, H = src.size
    zoom = lambda sw, z: max(.5, min(z, 3000 / max(sw, 1)))
    plan = [("rechts", (W // 2, 0, W - W // 2, H), 2, True, True, 1.0),
            ("rechts-k", (int(W * .55), 0, W - int(W * .55), H), 2.4, True, True, 1.7),
            ("links", (0, 0, W // 2, H), 2, True, True, 1.0),
            ("invert", (0, 0, W, H), 1.6 if W < 2000 else 1, True, True, 1.0),
            ("normal", (0, 0, W, H), 1.6 if W < 2000 else 1, False, False, 1.0)]
    if quick: plan = [plan[3]]
    passes = []
    with ThreadPoolExecutor(max_workers=min(4, os.cpu_count() or 2)) as ex:
        futs = [(p[0], ex.submit(_read, src, p[1], zoom(p[1][2], p[2]), p[3], p[4], p[5])) for p in plan]
        for name, f in futs: passes.append((name, f.result()))
        if not quick:
            allLines = [l for _, ls in passes for l in ls]
            term = _find_terminal(allLines, W, H)
            if term:
                x, y, w, h = term; half = w // 2
                tf = [(n, ex.submit(_read, src, b, min(3, 2600 / max(b[2], b[3])), True, True, 1.6))
                      for n, b in (("terminal-l", (x, y, half, h)), ("terminal-r", (x + half, y, w - half, h)))]
                for n, f in tf: passes.append((n, f.result()))
            regions = _price_regions([l for _, ls in passes for l in ls], W, H)
            if regions:
                tpl = [l for n, ls in passes if n.startswith("terminal") for l in ls] or max((ls for n, ls in passes if n in ("invert", "normal")), key=len)
                for i, img in enumerate(shots):
                    if img.size != src.size: continue
                    jobs = [ex.submit(_read, img, r, max(2, min(8, 64 / max(1, r[3] / 1.6))), True, False, 1.0, True, 7) for r in regions]
                    fresh = []
                    for f in jobs:
                        got = f.result()
                        if not got: continue
                        got.sort(key=lambda g: g["x"])
                        x1 = min(g["x"] for g in got); y1 = min(g["y"] for g in got)
                        fresh.append({"t": " ".join(g["t"] for g in got), "x": x1, "y": y1, "w": max(g["x"] + g["w"] for g in got) - x1, "h": max(g["y"] + g["h"] for g in got) - y1})
                    if fresh:
                        merged = [l for l in tpl if not any(_overlap(l, f) for f in fresh)] + fresh
                        merged.sort(key=lambda l: (l["y"], l["x"]))
                        passes.append((f"preise-{i + 1}", merged))
    return {"ok": True, "passes": [{"name": n, "w": W, "h": H, "lines": ls} for n, ls in passes], "shots": len(shots)}

# ---------------------------------------------------------------- PaddleOCR (gleiche Technik wie die Website)
# PP-OCRv6 Tiny findet die Textzeilen, PP-OCRv6 Small liest sie (mit ASCII/Latein-Maske). Liest die Terminal Schrift
# viel besser als Tesseract, auch rote Pyro Terminals, schräge Aufnahmen und kleine Auflösungen. Braucht numpy und onnxruntime.
OCR_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "ocr")
PADDLE_TERM = re.compile(r"SHOP|INVENT|QUANTIT|CARGO|DEMAND|COMMODIT|BALANCE|MARKET|STOCK|SCU|UNIT", re.I)
PADDLE_PRICE = re.compile(r"^([^0-9]{0,2}?)([0-9][0-9.,' ]*[kKmM]?)(\s*/\s*(?:[S5$][CcGgOo0][UuVv0l1]?|[Uu][NnMmRr][Ii1l][Tt]).*)$", re.I)
PADDLE_SCU_QTY = re.compile(r"^[0-9Oo][\d.,' ]*\s*[S5$][CcGgOo0][UuVv]$", re.I)
PADDLE_CLEAN_PRICE = re.compile(r"^[¤$€£]?(?:\d{1,3}(?:[.,']\d{3})*(?:[.,]\d{1,2})?|\d{1,7}(?:[.,]\d{1,9})?)[kKmM]?\s*/\s*(?:SCU|UNIT)$", re.I)
PADDLE_PRICE_OR_QTY = re.compile(r"/\s*(?:[S5$]|UNIT)|[S5$]C[UO0V]", re.I)

class Paddle:
    DET_MAX, DET_MIN, DET_TH, BOX_TH, UNCLIP, REC_H, MAX_DIM = 2000, 736, 0.22, 0.38, 1.6, 48, 2400

    def __init__(self, base=OCR_DIR):
        self._last_roi = None  # (X, Y, cw, ch, W, H, ts) fuer schnellen Scroll-Serien-Scan
        import numpy as np, onnxruntime as ort
        self.np = np
        so = ort.SessionOptions()
        so.intra_op_num_threads = max(1, min(4, (os.cpu_count() or 2) - 1))
        so.inter_op_num_threads = 1
        so.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
        so.enable_cpu_mem_arena = False
        so.enable_mem_pattern = False
        try:
            so.add_session_config_entry("session.intra_op.allow_spinning", "0")
            so.add_session_config_entry("session.inter_op.allow_spinning", "0")
        except Exception:
            pass
        so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
        so.log_severity_level = 3
        prov = ["CPUExecutionProvider"]
        self.det = ort.InferenceSession(os.path.join(base, "det.onnx"), so, providers=prov)
        self.rec = ort.InferenceSession(os.path.join(base, "rec.onnx"), so, providers=prov)
        dict_path = os.path.join(base, "dict.txt")
        if os.path.isfile(dict_path):
            with open(dict_path, encoding="utf-8") as f: lines = f.read().replace("\r", "").split("\n")
        else:
            meta = self.rec.get_modelmeta().custom_metadata_map
            lines = meta.get("character", "").replace("\r", "").split("\n")
        if lines and lines[-1] == "": lines.pop()
        self.chars = [""] + lines + [" "]
        out_cls = self.rec.get_outputs()[0].shape[-1]
        if isinstance(out_cls, int) and out_cls > 0 and len(self.chars) > out_cls:
            self.chars = self.chars[:out_cls]
        self.allow_idx = None
        if len(self.chars) > 300:
            allowed = {0} | {i for i, ch in enumerate(self.chars) if i > 0 and len(ch) == 1 and (32 <= ord(ch) <= 126 or ch in "¤€£°äöüÄÖÜßéèêàç")}
            self.allow_idx = np.array(sorted(allowed), dtype=np.int64)

    # ---- Textzeilen finden (optional direkt auf einem ROI, 1x Float32-Puffer statt 2x Kopien!)
    def detect(self, im, roi=None, det_max=None):
        np = self.np
        from PIL import Image
        if roi is not None:
            rx, ry, rw, rh = roi
            rx0 = max(0, min(im.width, round(rx)))
            ry0 = max(0, min(im.height, round(ry)))
            rx1 = max(rx0, min(im.width, round(rx + rw)))
            ry1 = max(ry0, min(im.height, round(ry + rh)))
            if rx1 - rx0 < 8 or ry1 - ry0 < 8: return []
            src = im.crop((rx0, ry0, rx1, ry1))
            w0, h0 = src.size
        else:
            rx0 = ry0 = 0; src = im; w0, h0 = im.size
            if w0 < 8 or h0 < 8: return []
        dmax = det_max or self.DET_MAX
        r = 1.0
        if max(w0, h0) > dmax: r = dmax / max(w0, h0)
        if min(w0, h0) * r < self.DET_MIN: r = self.DET_MIN / min(w0, h0)
        r = min(r, 2400.0 / max(w0, h0))
        W, H = max(32, round(w0 * r / 32) * 32), max(32, round(h0 * r / 32) * 32)
        rsz = src.resize((W, H), Image.BILINEAR)
        if roi is not None: src.close()
        u8 = np.asarray(rsz)
        t = np.empty((1, 3, H, W), dtype=np.float32)
        t[0, 0] = u8[:, :, 2]; t[0, 1] = u8[:, :, 1]; t[0, 2] = u8[:, :, 0]
        rsz.close(); del u8
        t *= (1.0 / 127.5); t -= 1.0
        pred = self.det.run(None, {self.det.get_inputs()[0].name: t})[0][0, 0]
        b = pred > self.DET_TH
        bm = b.copy(); bm[:, 1:] |= b[:, :-1]; bm[1:, :] |= b[:-1, :]; bm[1:, 1:] |= b[:-1, :-1]
        pad = np.zeros((H, W + 2), np.int8); pad[:, 1:-1] = bm
        d = np.diff(pad, axis=1)
        idx = np.flatnonzero(d)
        W1 = W + 1
        runs = list(zip((idx[0::2] // W1).tolist(), (idx[0::2] % W1).tolist(), (idx[1::2] % W1 - 1).tolist()))
        parent = list(range(len(runs)))
        def find(i):
            while parent[i] != i: parent[i] = parent[parent[i]]; i = parent[i]
            return i
        prev_start = prev_end = 0; i = 0; n = len(runs)
        while i < n:
            y = runs[i][0]; j = i
            while j < n and runs[j][0] == y: j += 1
            if prev_end > prev_start and runs[prev_start][0] == y - 1:
                k = prev_start
                for q in range(i, j):
                    _, a0, a1 = runs[q]
                    while k < prev_end and runs[k][2] < a0 - 1: k += 1
                    kk = k
                    while kk < prev_end and runs[kk][1] <= a1 + 1:
                        ra, rb = find(q), find(kk)
                        if ra != rb: parent[ra] = rb
                        kk += 1
            prev_start, prev_end = i, j; i = j
        comps = {}
        for idx_r, (y, x0, x1) in enumerate(runs):
            comps.setdefault(find(idx_r), []).append((y, x0, x1))
        sx, sy = w0 / W, h0 / H
        boxes = []
        for rs in comps.values():
            cnt = sum(x1 - x0 + 1 for _, x0, x1 in rs)
            if cnt < 6: continue
            csum = 0.0; ccnt = 0
            for y, x0, x1 in rs:
                sl_b = b[y, x0:x1 + 1]
                k_n = int(sl_b.sum())
                if k_n:
                    csum += float(pred[y, x0:x1 + 1][sl_b].sum()); ccnt += k_n
            score = (csum / ccnt) if ccnt else 0.0
            if score < self.BOX_TH: continue
            s_x = s_y = s_xx = s_yy = s_xy = 0.0
            for y, x0, x1 in rs:
                c = x1 - x0 + 1; sxr = c * (x0 + x1) / 2
                sxx = (x1 * (x1 + 1) * (2 * x1 + 1) - (x0 - 1) * x0 * (2 * x0 - 1)) / 6
                s_x += sxr; s_y += c * y; s_xx += sxx; s_yy += c * y * y; s_xy += y * sxr
            mx, my = s_x / cnt, s_y / cnt
            cxx = s_xx - cnt * mx * mx; cyy = s_yy - cnt * my * my; cxy = s_xy - cnt * mx * my
            ang = 0.5 * math.atan2(2 * cxy, cxx - cyy)
            if ang > math.pi / 4: ang -= math.pi / 2
            elif ang < -math.pi / 4: ang += math.pi / 2
            def ext(ca, sa):
                u0 = v0 = 1e18; u1 = v1 = -1e18
                for y, x0, x1 in rs:
                    dy = y - my
                    for x in (x0, x1):
                        dx = x - mx; u = dx * ca + dy * sa; v = -dx * sa + dy * ca
                        if u < u0: u0 = u
                        if u > u1: u1 = u
                        if v < v0: v0 = v
                        if v > v1: v1 = v
                return u0, u1 + 1, v0, v1 + 1
            ca, sa = math.cos(ang), math.sin(ang)
            u0, u1, v0, v1 = ext(ca, sa)
            if (u1 - u0) < (v1 - v0) * 1.6:
                ang, ca, sa = 0.0, 1.0, 0.0; u0, u1, v0, v1 = ext(ca, sa)
            bw, bh = u1 - u0, v1 - v0
            if min(bw, bh) < 3: continue
            dd = bw * bh * self.UNCLIP / (2 * (bw + bh))
            cu, cv = (u0 + u1) / 2, (v0 + v1) / 2
            bw += 2 * dd; bh += 2 * dd
            if min(bw, bh) < 5 or bh > bw * 2.2 or bh > H * 0.22: continue
            cx, cy = mx + cu * ca - cv * sa, my + cu * sa + cv * ca
            boxes.append({"cx": rx0 + cx * sx, "cy": ry0 + cy * sy, "w": bw * math.hypot(ca * sx, sa * sy), "h": bh * math.hypot(sa * sx, ca * sy),
                          "a": math.atan2(sa * sy, ca * sx), "score": score})
        boxes.sort(key=lambda b: (b["cy"] - b["h"] / 2, b["cx"]))
        return boxes

    # ---- Zeilen lesen mit Width-Bounded Batching (verhindert Outlier-Padding-Spikes)
    def recognize(self, im, boxes):
        np = self.np
        from PIL import Image
        H = self.REC_H; out = [None] * len(boxes)
        if not boxes: return out
        order = sorted(range(len(boxes)), key=lambda i: boxes[i]["w"] / boxes[i]["h"])
        MAX_BATCH, MAX_COLS, MIN_W = 14, 2560, 192
        widths = [min(3200, max(MIN_W, math.ceil(H * boxes[i]["w"] / boxes[i]["h"] / 8) * 8)) for i in order]
        k = 0; n_ord = len(order)
        while k < n_ord:
            w0 = widths[k]; ids = [order[k]]; IW = w0; k += 1
            while k < n_ord and len(ids) < MAX_BATCH:
                wn = widths[k]
                if wn > w0 * 1.35 or (len(ids) + 1) * wn > MAX_COLS: break
                IW = wn; ids.append(order[k]); k += 1
            t = np.zeros((len(ids), 3, H, IW), np.float32)
            for n, i in enumerate(ids):
                b = boxes[i]; ww = max(1, min(IW, math.ceil(H * b["w"] / b["h"])))
                ca, sa = math.cos(b["a"]), math.sin(b["a"]); su, sv = b["w"] / ww, b["h"] / H
                coef = (su * ca, -sv * sa, b["cx"] - ww / 2 * su * ca + H / 2 * sv * sa,
                        su * sa, sv * ca, b["cy"] - ww / 2 * su * sa - H / 2 * sv * ca)
                c = im.transform((ww, H), Image.AFFINE, coef, resample=Image.BICUBIC)
                a = np.array(c, dtype=np.float32)
                c.close()
                a *= (1.0 / 127.5); a -= 1.0
                t[n, :, :, :ww] = a[:, :, ::-1].transpose(2, 0, 1)
            p = self.rec.run(None, {self.rec.get_inputs()[0].name: t})[0]
            if self.allow_idx is not None:
                sub = p[:, :, self.allow_idx]
                best = self.allow_idx[sub.argmax(axis=2)]; prob = sub.max(axis=2)
            else:
                best = p.argmax(axis=2); prob = p.max(axis=2)
            for n, i in enumerate(ids):
                txt = []; conf = []; last = 0
                for s, c_idx in enumerate(best[n].tolist()):
                    if c_idx and c_idx != last: txt.append(self.chars[c_idx] if c_idx < len(self.chars) else ""); conf.append(float(prob[n, s]))
                    last = c_idx
                out[i] = ("".join(txt), sum(conf) / len(conf) if conf else 0.0)
        return out

    @staticmethod
    def tidy(t):
        t = re.sub(r"[\u3000-\u9fff\uff00-\uffef]", "", t).strip()
        m = PADDLE_PRICE.match(t)
        if m:
            had_cur = bool(re.search(r"[¤$€£]", m.group(1)))
            raw_n = m.group(2).strip()
            if re.search(r"[kKmM]$", raw_n):
                n = re.sub(r"^0+(?=\d)", "", re.sub(r"[^0-9.kKmM]", "", raw_n.replace(",", ".")))
            elif re.match(r"^0[.,]\d{1,4}$", raw_n):
                n = raw_n.replace(",", ".")
            elif re.match(r"^\d{1,3}(?:[.,' ]\d{3})+[.,]\d{1,2}$", raw_n):
                sep = max(raw_n.rfind("."), raw_n.rfind(","))
                int_p = re.sub(r"^0+(?=\d)", "", re.sub(r"[.,' ]", "", raw_n[:sep])) or "0"
                n = int_p + "." + raw_n[sep + 1:]
            elif re.match(r"^\d{1,3}(?:[.,' ]\d{3})+$", raw_n):
                n = re.sub(r"[.,' ]", "", raw_n).lstrip("0")
            elif re.match(r"^\d+[.,]\d{1,2}$", raw_n):
                n = re.sub(r"^0+(?=[1-9]|0\.)", "", raw_n.replace(",", "."))
            else:
                n = re.sub(r"[^0-9]", "", raw_n).lstrip("0")
            if n:
                suf = re.sub(r"^(\s*/\s*)[S5$][CcGgOo0][A-Za-z0-9]{0,2}", r"\1SCU", m.group(3), flags=re.I)
                suf = re.sub(r"^(\s*/\s*)[Uu][NnMmRr][Ii1l][Tt]", r"\1UNIT", suf, flags=re.I)
                t = ("¤" if had_cur else "") + n + suf
        return t

    def lines(self, boxes, texts):
        out = []
        for i, b in enumerate(boxes):
            r = texts[i]
            if not r or not r[0] or r[1] < 0.35: continue
            t = self.tidy(r[0])
            if not t: continue
            w, h = b["w"], b["h"]
            out.append({"t": t, "x": round(b["cx"] - w / 2), "y": round(b["cy"] - h / 2), "w": round(w), "h": round(h), "c": round(r[1], 2), "a": round(b["a"], 4), "i": i})
        return out

    @staticmethod
    def _near_angle(b1, b, fallback):
        if b["w"] >= b["h"] * 3.5: return b["a"]
        best_d = 1e9; best_a = fallback
        for o in b1:
            if o["w"] < o["h"] * 3.0: continue
            d = abs(o["cy"] - b["cy"]) + abs(o["cx"] - b["cx"]) * 0.25
            if d < best_d: best_d = d; best_a = o["a"]
        return best_a

    def read(self, im):
        """2400px-Limit für Fullscreen-Detect (spart ~340 MB RAM bei 4K), aber natives Vollbild für Ultrawide-ROI (paddle-t)!"""
        from PIL import Image
        orig_owned = False
        if im.mode != "RGB":
            im = im.convert("RGB"); orig_owned = True
        orig_im = im
        W, H = im.size
        det_im = im
        det_owned = False
        orig_scale = 1.0
        if max(W, H) > self.MAX_DIM:
            k = self.MAX_DIM / max(W, H)
            det_im = im.resize((max(1, round(W * k)), max(1, round(H * k))), Image.LANCZOS)
            det_owned = True
            orig_scale = det_im.size[0] / float(max(1, W))
        try:
            return self._read_core(det_im, det_im.size[0], det_im.size[1], orig_im=(orig_im if det_owned else None), orig_scale=orig_scale)
        finally:
            if det_owned:
                try: det_im.close()
                except Exception: pass
            if orig_owned:
                try: orig_im.close()
                except Exception: pass

    def _find_missing_geo(self, bs, ls, ang):
        scu_lines = [l for l in ls if PADDLE_SCU_QTY.match(l["t"].strip())]
        out = []
        for l in scu_lines:
            b = bs[l["i"]]; a = self._near_angle(bs, b, ang); ca, sa = math.cos(a), math.sin(a)
            dy = b["h"] * 0.88; pw = max(b["w"] * 1.45, b["h"] * 5.2); su = (b["w"] - pw) / 2.0
            gx, gy = b["cx"] + su * ca - dy * sa, b["cy"] + su * sa + dy * ca
            if not any(o is not l and o["c"] >= 0.90 and PADDLE_CLEAN_PRICE.match(o["t"].strip())
                       and abs((o["x"] + o["w"] / 2) - gx) < pw * 0.75 and abs((o["y"] + o["h"] / 2) - gy) < b["h"] * 1.0 for o in ls):
                out.append(l)
        return out

    def _read_core(self, im, W, H, orig_im=None, orig_scale=1.0):
        passes = []
        used_cached_roi = False
        b1 = l1 = None
        roi_im = orig_im if orig_im is not None else im
        rW, rH = roi_im.size
        inv_k = (rW / float(max(1, W))) if orig_im is not None else 1.0
        inv_ky = (rH / float(max(1, H))) if orig_im is not None else 1.0
        base_im, base_w, base_h = im, W, H
        # Scroll-ROI-Cache (25s, gleiche Auflösung): Rand-Check auf rohen b_try-Boxen VOR recognize!
        lr = self._last_roi
        if lr is not None and lr[4] == rW and lr[5] == rH and (time.time() - lr[6]) < 25.0:
            rx, ry, rw, rh = lr[0], lr[1], lr[2], lr[3]
            b_try = self.detect(roi_im, roi=(rx, ry, rw, rh), det_max=1600)
            clipped = any(
                (rx > 8 and b["cx"] - b["w"] * 0.5 < rx + 6) or (ry > 8 and b["cy"] - b["h"] * 0.5 < ry + 6)
                or (rx + rw < rW - 8 and b["cx"] + b["w"] * 0.5 > rx + rw - 6)
                or (ry + rh < rH - 8 and b["cy"] + b["h"] * 0.5 > ry + rh - 6)
                for b in b_try
            )
            if not clipped and len(b_try) >= 6:
                l_try = self.lines(b_try, self.recognize(roi_im, b_try))
                if sum(1 for l in l_try if PADDLE_TERM.search(l["t"])) >= 3 and sum(1 for l in l_try if PADDLE_CLEAN_PRICE.match(l["t"].strip())) >= 2:
                    b1, l1 = b_try, l_try
                    base_im, base_w, base_h = roi_im, rW, rH
                    used_cached_roi = True
                    self._last_roi = (rx, ry, rw, rh, rW, rH, time.time())
                else:
                    self._last_roi = None
            else:
                self._last_roi = None

        if b1 is None:
            b1 = self.detect(im); l1 = self.lines(b1, self.recognize(im, b1))

        angs = sorted(b["a"] for b in b1 if b["w"] > b["h"] * 2.5)
        ang = round(angs[len(angs) // 2], 4) if len(angs) >= 5 else 0.0
        ang_spread = (angs[-1] - angs[0]) if len(angs) >= 2 else 0.0
        passes.append({"name": "paddle", "w": base_w, "h": base_h, "angle": ang, "lines": [dict(l) for l in l1]})

        base_b, base_l = b1, l1
        clean_prices1 = [l for l in l1 if PADDLE_CLEAN_PRICE.match(l["t"].strip()) and l["c"] >= 0.88]
        bad_prices1 = [l for l in l1 if re.search(r"/\s*(?:SCU|UNIT)", l["t"], re.I) and not PADDLE_CLEAN_PRICE.match(l["t"].strip())]
        status_lines1 = sum(1 for l in l1 if re.match(r"^(?:LOW|MED|HIGH|MAX|OUT|NO|CRIT|IN\s+DEMAND)", l["t"].strip(), re.I) and re.search(r"(?:INVENT|STOCK|DEMAND)", l["t"], re.I))
        missing_geo1 = self._find_missing_geo(b1, l1, ang)
        pi1 = [l for l in l1 if PADDLE_PRICE_OR_QTY.search(l["t"]) and not re.search(r"[A-Za-z]{5,}", l["t"]) and (l["c"] < 0.95 or not PADDLE_CLEAN_PRICE.match(l["t"].strip()))]

        hits = [l for l in l1 if PADDLE_TERM.search(l["t"])]
        if not used_cached_roi and len(hits) >= 3:
            x1 = min(l["x"] for l in hits); y1 = min(l["y"] for l in hits)
            x2 = max(l["x"] + l["w"] for l in hits); y2 = max(l["y"] + l["h"] for l in hits)
            span_w, span_h = x2 - x1, y2 - y1
            px_l = max(W * .08, span_w * .16); px_r = max(W * .08, span_w * .12); py = max(H * .08, span_h * .10)
            X, Y = max(0, x1 - px_l), max(0, y1 - py)
            X2, Y2 = min(W, x2 + px_r), min(H, y2 + py)
            cw, ch = X2 - X, Y2 - Y
            if cw > 100 and ch > 100 and cw * ch < W * H * .85:
                rX, rY = max(0.0, X * inv_k), max(0.0, Y * inv_ky)
                rcw, rch = min(rW - rX, cw * inv_k), min(rH - rY, ch * inv_ky)
                if span_w >= W * 0.35 and cw * ch < W * H * .78:
                    self._last_roi = (rX, rY, rcw, rch, rW, rH, time.time())
                r1 = min(1.0, self.DET_MAX / max(W, H))
                term_det_px = max(cw, ch) * r1
                skip_roi = (orig_im is None) and term_det_px >= 1350 and abs(ang) < 0.04 and ang_spread < 0.08 and len(clean_prices1) >= max(4, status_lines1) and not missing_geo1 and not bad_prices1 and not pi1
                if not skip_roi:
                    b2 = self.detect(roi_im, roi=(rX, rY, rcw, rch), det_max=1600)
                    # Diff-Rec: nur reine Textzeilen (>=3 Zeichen, keine Ziffern, kein SCU/UNIT) übernehmen; Preise/Zahlen immer neu lesen!
                    used_l1 = [False] * len(l1)
                    reused = [None] * len(b2)
                    todo_b = []
                    for bi, b in enumerate(b2):
                        best_j = -1; best_d = 1e9
                        for j, l in enumerate(l1):
                            if used_l1[j]: continue
                            lt = l["t"].strip()
                            if len(lt) < 3 or l["c"] < 0.95 or any(ch2.isdigit() for ch2 in lt) or PADDLE_PRICE_OR_QTY.search(lt): continue
                            lx, ly, lw, lh = l["x"] * inv_k, l["y"] * inv_ky, l["w"] * inv_k, l["h"] * inv_ky
                            mh = max(b["h"], lh)
                            dx = abs((lx + lw * 0.5) - b["cx"]); dy = abs((ly + lh * 0.5) - b["cy"])
                            if dx < mh * 0.55 and dy < mh * 0.42 and b["w"] * 0.85 <= lw <= b["w"] * 1.18 and b["h"] * 0.80 <= lh <= b["h"] * 1.25:
                                d = dx + dy
                                if d < best_d: best_d = d; best_j = j
                        if best_j >= 0:
                            used_l1[best_j] = True
                            nl = dict(l1[best_j])
                            nl["x"] = round(nl["x"] * inv_k); nl["y"] = round(nl["y"] * inv_ky)
                            nl["w"] = round(nl["w"] * inv_k); nl["h"] = round(nl["h"] * inv_ky)
                            nl["i"] = bi
                            reused[bi] = nl
                        else:
                            todo_b.append(b)
                    todo_texts = self.recognize(roi_im, todo_b) if todo_b else []
                    l2 = []; tk = 0
                    for bi, b in enumerate(b2):
                        if reused[bi] is not None:
                            l2.append(reused[bi]); continue
                        r = todo_texts[tk]; tk += 1
                        if not r or not r[0] or r[1] < 0.35: continue
                        t = self.tidy(r[0])
                        if not t: continue
                        bw2, bh2 = b["w"], b["h"]
                        l2.append({"t": t, "x": round(b["cx"] - bw2 / 2), "y": round(b["cy"] - bh2 / 2), "w": round(bw2), "h": round(bh2), "c": round(r[1], 2), "a": round(b["a"], 4), "i": bi})
                    if len(l2) >= 4:
                        passes.append({"name": "paddle-t", "w": rW, "h": rH, "angle": ang, "lines": [dict(l) for l in l2]})
                        base_b, base_l = b2, l2
                        base_im, base_w, base_h = roi_im, rW, rH

        # Selektive Nachlese auf dem BESTEN Pass (paddle-t falls gelaufen, sonst paddle)
        pi = [l for l in base_l if PADDLE_PRICE_OR_QTY.search(l["t"]) and not re.search(r"[A-Za-z]{5,}", l["t"]) and (l["c"] < 0.95 or not PADDLE_CLEAN_PRICE.match(l["t"].strip()))]
        pb = [dict(base_b[l["i"]], w=base_b[l["i"]]["w"] + base_b[l["i"]]["h"] * .6, h=base_b[l["i"]]["h"] * .9) for l in pi]
        missing_geo = self._find_missing_geo(base_b, base_l, ang)
        geo = []
        for l in missing_geo:
            b = base_b[l["i"]]; a = self._near_angle(base_b, b, ang); ca, sa = math.cos(a), math.sin(a)
            dy = b["h"] * 0.88; pw = max(b["w"] * 1.45, b["h"] * 5.2); su = (b["w"] - pw) / 2.0
            geo.append({"cx": b["cx"] + su * ca - dy * sa, "cy": b["cy"] + su * sa + dy * ca, "w": pw, "h": b["h"] * 0.85, "a": a, "score": 0.9})
        if pb or geo:
            all_texts = self.recognize(base_im, pb + geo)
            if pb:
                l3 = self.lines(pb, all_texts[:len(pb)])
                repl = {id(pi[n["i"]]): n for n in l3}
                passes.append({"name": "paddle-p", "w": base_w, "h": base_h, "angle": ang, "lines": [dict(repl.get(id(l), l)) for l in base_l]})
            if geo:
                l4 = self.lines(geo, all_texts[len(pb):])
                if l4:
                    kept = [dict(o) for o in base_l if not any(abs((o["y"] + o["h"] / 2) - (g["y"] + g["h"] / 2)) < max(o["h"], g["h"]) * 0.65 and abs((o["x"] + o["w"] / 2) - (g["x"] + g["w"] / 2)) < max(o["w"], g["w"]) * 0.75 for g in l4)]
                    passes.append({"name": "paddle-geo", "w": base_w, "h": base_h, "angle": ang, "lines": kept + [dict(g) for g in l4]})
        for p in passes:
            for l in p["lines"]: l.pop("i", None)
        return {"ok": True, "engine": "paddle", "passes": passes}

_paddle = None
_paddle_err = None
_paddle_err_ts = 0.0
_paddle_last = 0.0
_paddle_lock = threading.Lock()
_paddle_rt_ok = None
def paddle_available():
    global _paddle_rt_ok
    if not (os.path.isfile(os.path.join(OCR_DIR, "det.onnx")) and os.path.isfile(os.path.join(OCR_DIR, "rec.onnx"))):
        return False
    if _paddle_rt_ok is None:
        # find_spec spart ~284 ms Startzeit + ~60 MB RAM bis zum ersten echten OCR-Scan!
        _paddle_rt_ok = bool(importlib.util.find_spec("numpy") and importlib.util.find_spec("onnxruntime"))
    return bool(_paddle_rt_ok)
def paddle():
    """PaddleOCR einmal laden (mit Idle-Unload nach 180s & 60s Retry bei Fehlern). None, wenn onnxruntime/Modelle fehlen."""
    global _paddle, _paddle_err, _paddle_err_ts, _paddle_last
    with _paddle_lock:
        if _paddle is None and (_paddle_err is None or (time.monotonic() - _paddle_err_ts) >= 60.0):
            try:
                _paddle = Paddle()
                _paddle_err = None
            except Exception as e:
                _paddle_err = str(e)
                _paddle_err_ts = time.monotonic()
        if _paddle is not None: _paddle_last = time.time()
    return _paddle
def paddle_maybe_unload():
    global _paddle
    with _paddle_lock:
        if _paddle is not None and time.time() - _paddle_last > 180:
            _paddle = None
            import gc; gc.collect()

def jpeg64(im):
    from PIL import Image
    s = min(1.0, 1920 / max(1, im.width))
    small = im.resize((max(1, int(im.width * s)), max(1, int(im.height * s))), Image.BILINEAR) if s < 1 else im
    try:
        buf = io.BytesIO(); small.save(buf, "JPEG", quality=72)
        return base64.b64encode(buf.getvalue()).decode()
    finally:
        if small is not im:
            try: small.close()
            except Exception: pass

def fingerprint(im):
    return im.resize((40, 24)).convert("L").point(lambda v: v // 16).tobytes()

# ---------------------------------------------------------------- Netz
def post(url, body, timeout=40, headers=None):
    hdrs = {"content-type": "application/json", "user-agent": f"CargoDeckScanner-Linux/{VERSION}"}
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(url, data=json.dumps(body).encode(), headers=hdrs)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        try: err_body = e.read().decode("utf-8", "replace")
        except Exception: err_body = ""
        return int(e.code), err_body

# ---------------------------------------------------------------- Tastenkürzel
FALLBACK_KEYS = ("<ctrl>+<f9>", "<ctrl>+<f10>")

def key_on_layout(combo):
    """Gibt es die Taste auf der aktuellen Tastaturbelegung? Dvorak oder US haben zum Beispiel kein Ö."""
    _, k = Hotkeys.parse(combo)
    if len(k) != 1 or ord(k) < 128: return True
    try:
        from Xlib import display
        d = display.Display()
        try:
            ks = ord(k) if ord(k) <= 0xFF else (0x01000000 | ord(k))
            return d.keysym_to_keycode(ks) != 0
        finally:
            d.close()
    except Exception:
        return True

class Hotkeys:
    """Globale Tastenkürzel über pynput ODER nativ über python-xlib RECORD (X11 & Spiele unter XWayland) inkl. Hold-to-Peek."""
    MODS = {"ctrl": "ctrl", "ctrl_l": "ctrl", "ctrl_r": "ctrl", "alt": "alt", "alt_l": "alt", "alt_r": "alt",
            "shift": "shift", "shift_l": "shift", "shift_r": "shift", "cmd": "cmd", "cmd_l": "cmd", "cmd_r": "cmd"}
    _XLIB_KS = {
        0xffe3: "ctrl_l", 0xffe4: "ctrl_r", 0xffe9: "alt_l", 0xffea: "alt_r",
        0xffe1: "shift_l", 0xffe2: "shift_r", 0xffeb: "cmd_l", 0xffec: "cmd_r",
        0xff0d: "enter", 0xff8d: "enter", 0x0020: "space", 0xff09: "tab", 0xff08: "backspace", 0xff1b: "esc",
        0xff63: "insert", 0xffff: "delete", 0xff50: "home", 0xff57: "end", 0xff55: "page_up", 0xff56: "page_down",
        0xff51: "left", 0xff52: "up", 0xff53: "right", 0xff54: "down",
        0xff13: "pause", 0xff14: "scroll_lock", 0xff61: "print_screen",
        0x002b: "+", 0xffab: "+", 0x002d: "-", 0xffad: "-",
    }
    def __init__(self, on_scan, on_auto, on_ovl=None, on_lock=None, on_peek=None):
        self.on_scan, self.on_auto, self.on_ovl, self.on_lock, self.on_peek = on_scan, on_auto, on_ovl, on_lock, on_peek
        self.listener, self.ok, self.backend = None, False, ""
        self.held, self.combos = set(), []
        self._held_keys = {}
        self._peek_combo = (set(), "")
        self._peek_active = False
        self._peek_wd = None
        self._peek_deb = None
        self._peek_gen = 0
        self._peek_lock = threading.Lock()
        self._xlib_stop = threading.Event()
        self._xlib_thread = None
        self._xlib_dpy = None
        self._xlib_ctx = None
        self._xlib_started = threading.Event()
    @staticmethod
    def parse(combo):
        s = str(combo or "").strip()
        if s.endswith("++"):
            parts = [p.strip().lower() for p in s[:-1].split("+") if p.strip()] + ["+"]
        else:
            parts = [p.strip().lower() for p in s.split("+") if p.strip()]
        if not parts:
            return set(), ""
        mods = {Hotkeys.MODS.get(p.strip("<>"), p.strip("<>")) for p in parts[:-1]}
        key_raw = parts[-1]
        key = key_raw[1:-1] if (len(key_raw) >= 3 and key_raw.startswith("<") and key_raw.endswith(">")) else key_raw
        if key == "plus": key = "+"
        elif key == "less": key = "<"
        return mods, key
    @classmethod
    def _xlib_ks_name(cls, ks):
        if not ks:
            return None
        if ks in cls._XLIB_KS:
            return cls._XLIB_KS[ks]
        if 0xffbe <= ks <= 0xffd5:
            return f"f{ks - 0xffbe + 1}"
        if 0xffb0 <= ks <= 0xffb9:
            return chr(ord("0") + (ks - 0xffb0))
        if 0x0021 <= ks <= 0x00ff:
            return chr(ks).lower()
        return None
    def _name(self, key):
        from pynput import keyboard
        if isinstance(key, keyboard.Key): return key.name
        ch = getattr(key, "char", None)
        if ch and ch.isprintable(): return ch.lower()
        vk = getattr(key, "vk", None)
        if vk and 32 <= vk < 256: return chr(vk).lower()
        return None
    def _end_peek(self, gen=None):
        fire = False
        with self._peek_lock:
            if gen is not None and gen != self._peek_gen:
                return
            if self._peek_deb:
                try: self._peek_deb.cancel()
                except Exception: pass
                self._peek_deb = None
            if self._peek_wd:
                try: self._peek_wd.cancel()
                except Exception: pass
                self._peek_wd = None
            if self._peek_active:
                self._peek_active = False
                fire = True
        if fire and self.on_peek:
            try: self.on_peek(False)
            except Exception: pass
    @staticmethod
    def _mods_match(mods, eff_mods, key):
        if not (mods <= eff_mods):
            return False
        extra = eff_mods - mods
        if not extra:
            return True
        return extra == {"shift"} and len(key) == 1 and not key.isalnum()
    def _handle_press(self, n, extra_mods=None):
        if n is None:
            return
        now = time.time()
        for pk_h, (mod_h, ts_h) in list(self._held_keys.items()):
            if now - ts_h > 6.0 and not (self._peek_active and mod_h in self._peek_combo[0]):
                self._held_keys.pop(pk_h, None)
        self.held = {m for m, _ in self._held_keys.values()}
        if n in self.MODS:
            mod = self.MODS[n]
            self._held_keys[n] = (mod, now)
            self.held.add(mod)
            return
        eff_mods = (self.held | extra_mods) if extra_mods is not None else self.held
        pmods, pk = self._peek_combo
        # Kombos mit strikt mehr Modifiern (z.B. Shift+F8 vs F8-Peek) vorrangig prüfen
        for (mods, k), fn in self.combos:
            if len(mods) > len(pmods) and n == k and self._mods_match(mods, eff_mods, k):
                threading.Thread(target=fn, daemon=True).start()
                return
        if pk and n == pk and self._mods_match(pmods, eff_mods, pk):
            fire_on = False
            with self._peek_lock:
                self._peek_gen += 1
                gen = self._peek_gen
                if self._peek_deb:
                    try: self._peek_deb.cancel()
                    except Exception: pass
                    self._peek_deb = None
                if not self._peek_active:
                    self._peek_active = True
                    fire_on = True
                if self._peek_wd:
                    try: self._peek_wd.cancel()
                    except Exception: pass
                self._peek_wd = threading.Timer(10.0, self._end_peek, args=(gen,))
                self._peek_wd.daemon = True; self._peek_wd.start()
            if fire_on and self.on_peek:
                try: self.on_peek(True)
                except Exception: pass
            return
        for (mods, k), fn in self.combos:
            if n == k and self._mods_match(mods, eff_mods, k):
                threading.Thread(target=fn, daemon=True).start()
                break
    def _handle_release(self, n):
        if n is None:
            return
        if n in self.MODS:
            mod = self.MODS[n]
            self._held_keys.pop(n, None)
            self.held = {m for m, _ in self._held_keys.values()}
            if self._peek_active and mod in self._peek_combo[0] and mod not in self.held:
                self._end_peek()
            return
        if self._peek_active and n == self._peek_combo[1]:
            # 100ms Debounce gegen X11 Key-Auto-Repeat (KeyRelease + KeyPress Paar)
            with self._peek_lock:
                gen = self._peek_gen
                if self._peek_deb:
                    try: self._peek_deb.cancel()
                    except Exception: pass
                self._peek_deb = threading.Timer(0.10, self._end_peek, args=(gen,))
                self._peek_deb.daemon = True; self._peek_deb.start()
    def _start_xlib(self):
        local_dpy = None; rec_dpy = None; ctx = None
        try:
            import Xlib.display, Xlib.X
            from Xlib.ext import record
            from Xlib.protocol import rq
            local_dpy = Xlib.display.Display()
            rec_dpy = Xlib.display.Display()
            if not rec_dpy.has_extension("RECORD"):
                local_dpy.close(); rec_dpy.close(); return False
            ctx = rec_dpy.record_create_context(
                0, [record.AllClients],
                [{"core_requests": (0, 0), "core_replies": (0, 0), "ext_requests": (0, 0, 0, 0),
                  "ext_replies": (0, 0, 0, 0), "delivered_events": (0, 0),
                  "device_events": (Xlib.X.KeyPress, Xlib.X.KeyRelease), "errors": (0, 0),
                  "client_started": False, "client_died": False}],
            )
            rec_dpy.flush()
            self._xlib_stop = threading.Event()
            self._xlib_started = threading.Event()
            self._xlib_dpy = local_dpy
            self._xlib_ctx = ctx
            stop_ev = self._xlib_stop
            started_ev = self._xlib_started

            def cb(reply):
                if reply.category == record.StartOfData:
                    started_ev.set(); return
                if stop_ev.is_set() or reply.category != record.FromServer or reply.client_swapped:
                    return
                data = reply.data
                while len(data):
                    ev, data = rq.EventField(None).parse_binary_value(data, rec_dpy.display, None, None)
                    if ev.type not in (Xlib.X.KeyPress, Xlib.X.KeyRelease):
                        continue
                    try:
                        ks = local_dpy.keycode_to_keysym(ev.detail, 0)
                    except Exception:
                        ks = 0
                    nm = self._xlib_ks_name(ks)
                    if ev.type == Xlib.X.KeyPress:
                        st = int(getattr(ev, "state", 0) or 0)
                        em = set()
                        if st & Xlib.X.ControlMask: em.add("ctrl")
                        if st & Xlib.X.Mod1Mask: em.add("alt")
                        if st & Xlib.X.ShiftMask: em.add("shift")
                        if st & Xlib.X.Mod4Mask: em.add("cmd")
                        self._handle_press(nm, em)
                    else:
                        self._handle_release(nm)

            def run():
                try:
                    rec_dpy.record_enable_context(ctx, cb)
                except Exception:
                    pass
                finally:
                    started_ev.set()
                    try: rec_dpy.record_free_context(ctx)
                    except Exception: pass
                    try: rec_dpy.close()
                    except Exception: pass
                    try: local_dpy.close()
                    except Exception: pass

            self._xlib_thread = threading.Thread(target=run, daemon=True)
            self._xlib_thread.start()
            started_ev.wait(timeout=0.25)
            self.ok = True; self.backend = "xlib"
            return True
        except Exception:
            for d in (rec_dpy, local_dpy):
                if d is not None:
                    try: d.close()
                    except Exception: pass
            return False
    def start(self, scan_key, auto_key, ovl_key="", lock_key="", peek_key=""):
        self.stop()
        if not os.environ.get("DISPLAY"):
            return False
        self.combos = [(self.parse(scan_key), self.on_scan)] if (scan_key and self.on_scan) else []
        if ovl_key and self.on_ovl:
            self.combos.append((self.parse(ovl_key), self.on_ovl))
        if lock_key and self.on_lock:
            self.combos.append((self.parse(lock_key), self.on_lock))
        self.combos.sort(key=lambda item: len(item[0][0]), reverse=True)
        self._peek_combo = self.parse(peek_key) if (peek_key and self.on_peek) else (set(), "")
        self._held_keys = {}
        try:
            from pynput import keyboard
            self.listener = keyboard.Listener(
                on_press=lambda key: self._handle_press(self._name(key)),
                on_release=lambda key: self._handle_release(self._name(key)),
            )
            self.listener.start(); self.ok = True; self.backend = "pynput"
            return True
        except Exception:
            self.listener = None
        return self._start_xlib()
    def stop(self):
        self._end_peek()
        try:
            if self.listener: self.listener.stop()
        except Exception: pass
        self._xlib_stop.set()
        ctx = self._xlib_ctx
        if ctx is not None:
            ctrl_dpy = None
            try:
                self._xlib_started.wait(timeout=0.15)
                import Xlib.display
                ctrl_dpy = Xlib.display.Display()
                ctrl_dpy.record_disable_context(ctx)
                ctrl_dpy.flush()
            except Exception:
                pass
            finally:
                if ctrl_dpy is not None:
                    try: ctrl_dpy.close()
                    except Exception: pass
        th = self._xlib_thread
        if th and th.is_alive() and th is not threading.current_thread():
            th.join(timeout=0.5)
        self.listener, self._xlib_thread, self._xlib_dpy, self._xlib_ctx = None, None, None, None
        self.ok, self.backend, self.held, self._held_keys = False, "", set(), {}

# ---------------------------------------------------------------- XDG Desktop Portal (Wayland: KDE Plasma, GNOME 48+, Hyprland)
APP_ID = "io.github.baneuncutted.CargoDeckScanner"
PORTAL_PATH = "/org/freedesktop/portal/desktop"

class Portal:
    """Eine D-Bus Verbindung zum Portal. Über jeepney (reines Python, keine Kompilierung nötig)."""
    def __init__(self):
        from jeepney.io.blocking import open_dbus_connection
        self.conn = open_dbus_connection(bus="SESSION")
        self.sender = self.conn.unique_name[1:].replace(".", "_")
        # Ohne App ID merkt sich GNOME keine Erlaubnis und KDE ordnet die Kürzel keiner App zu
        try: self.call("org.freedesktop.host.portal.Registry", "Register", "sa{sv}", (APP_ID, {}))
        except Exception: pass
    def addr(self, iface, path=PORTAL_PATH):
        from jeepney import DBusAddress
        return DBusAddress(path, bus_name="org.freedesktop.portal.Desktop", interface=iface)
    def call(self, iface, method, sig, body, path=PORTAL_PATH):
        from jeepney import new_method_call
        from jeepney.wrappers import unwrap_msg
        return unwrap_msg(self.conn.send_and_get_reply(new_method_call(self.addr(iface, path), method, sig, body), timeout=10))
    def version(self, iface):
        from jeepney import Properties
        from jeepney.wrappers import unwrap_msg
        try: return int(unwrap_msg(self.conn.send_and_get_reply(Properties(self.addr(iface)).get("version"), timeout=5))[0][1])
        except Exception: return 0
    def request(self, iface, method, sig, body, token, timeout=300, stop_ev=None):
        """Portal Aufruf mit Antwort über das Request Signal. Abbrechbar via stop_ev (0 GUI-Block / 0 Thread-Leak)."""
        from jeepney import MatchRule, message_bus
        from jeepney.wrappers import unwrap_msg
        path = f"{PORTAL_PATH}/request/{self.sender}/{token}"
        rule = MatchRule(type="signal", interface="org.freedesktop.portal.Request", member="Response", path=path)
        unwrap_msg(self.conn.send_and_get_reply(message_bus.AddMatch(rule), timeout=5))
        try:
            with self.conn.filter(rule) as q:
                self.call(iface, method, sig, body)
                if stop_ev is None:
                    msg = self.conn.recv_until_filtered(q, timeout=timeout)
                else:
                    deadline = time.monotonic() + float(timeout)
                    msg = None
                    while not stop_ev.is_set():
                        rem = deadline - time.monotonic()
                        if rem <= 0:
                            raise TimeoutError("portal request timeout")
                        try:
                            msg = self.conn.recv_until_filtered(q, timeout=min(0.5, rem))
                            break
                        except TimeoutError:
                            continue
                    if msg is None:
                        raise InterruptedError("portal request cancelled")
        finally:
            try: unwrap_msg(self.conn.send_and_get_reply(message_bus.RemoveMatch(rule), timeout=2))
            except Exception: pass
        code, res = msg.body
        return code, {k: v[1] for k, v in res.items()}
    def close(self):
        try: self.conn.close()
        except Exception: pass

def portal_ok():
    if not os.environ.get("DBUS_SESSION_BUS_ADDRESS") and not os.path.exists(os.path.join(RUN_DIR, "bus")): return False
    try:
        import jeepney  # noqa
        return True
    except Exception: return False

def _token():
    return "cd" + os.urandom(6).hex()

# Tastenname aus der App (pynput Schreibweise) in die Schreibweise der Freedesktop Kürzel
_SYM = {"ö": "odiaeresis", "ä": "adiaeresis", "ü": "udiaeresis", "ß": "ssharp",
        "é": "eacute", "è": "egrave", "à": "agrave", "ç": "ccedilla", "ù": "ugrave",
        "+": "plus", "plus": "plus", "-": "minus", "#": "numbersign", ";": "semicolon", "'": "apostrophe",
        "/": "slash", "[": "bracketleft", "]": "bracketright", "\\": "backslash", "=": "equal", "`": "grave",
        ".": "period", ",": "comma", "<": "less", ">": "greater", ":": "colon", "?": "question", "!": "exclam",
        "*": "asterisk", "(": "parenleft", ")": "parenright", "_": "underscore", "\"": "quotedbl",
        "~": "asciitilde", "|": "bar", "{": "braceleft", "}": "braceright", "@": "at", "$": "dollar",
        "%": "percent", "^": "asciicircum", "&": "ampersand",
        "space": "space", "enter": "Return", "tab": "Tab", "home": "Home", "end": "End",
        "insert": "Insert", "delete": "Delete", "pause": "Pause", "scroll_lock": "Scroll_Lock", "print_screen": "Print",
        "page_up": "Prior", "page_down": "Next", "backspace": "BackSpace", "esc": "Escape",
        "up": "Up", "down": "Down", "left": "Left", "right": "Right"}
def spec_trigger(combo):
    try:
        mods, key = Hotkeys.parse(combo)
        m = [n for k, n in (("ctrl", "CTRL"), ("alt", "ALT"), ("shift", "SHIFT"), ("cmd", "LOGO")) if k in mods]
        if re.fullmatch(r"f\d{1,2}", key): k = key.upper()
        elif re.fullmatch(r"[a-z0-9]", key): k = key
        else: k = _SYM.get(key)
        return "+".join(m + [k]) if k else ""
    except Exception: return ""

class PortalHotkeys:
    """Globale Tastenkürzel über das Portal inkl. Hold-to-Peek (Activated + Deactivated)."""
    def __init__(self, on_scan, on_auto, log, on_ovl=None, on_lock=None, on_peek=None):
        self.fn = {"scan": on_scan, "toggle": on_auto}
        if on_ovl: self.fn["overlay"] = on_ovl
        if on_lock: self.fn["lock"] = on_lock
        self.on_peek = on_peek
        self.log, self.p, self.stop_ev, self.thread, self.ok, self.bound = log, None, threading.Event(), None, False, {}
        self.ver, self.session = 0, ""
        self._gen = 0
        self._cfg_req = threading.Event()
        self._peek_lock = threading.Lock()
        self._peek_deb = None
        self._peek_wd = None
        self._peek_active = False
        self._peek_gen = 0
    def start(self, scan_key, auto_key, ovl_key="", lock_key="", peek_key=""):
        self.stop()
        if not portal_ok(): return False
        try:
            p = Portal()
            ver = p.version("org.freedesktop.portal.GlobalShortcuts")
            if ver < 1: p.close(); return False
            self.ver = ver
        except Exception: return False
        self._gen += 1
        gen = self._gen
        self.p, self.stop_ev, self.ok = p, threading.Event(), True
        self._cfg_req.clear()
        self.thread = threading.Thread(target=self._run, args=(p, self.stop_ev, gen, scan_key, auto_key, ovl_key, lock_key, peek_key), daemon=True); self.thread.start()
        return True
    def configure(self):
        """Öffnet den nativen KDE/Wayland Tastenkürzel-Dialog (Portal v2 auf eigener Session oder KDE System Settings)."""
        if self.ok and self.ver >= 2 and self.session and self.thread and self.thread.is_alive():
            self._cfg_req.set()
            return
        def go():
            for cmd in (["kcmshell6", "kcm_keys"], ["systemsettings", "kcm_keys"], ["kcmshell5", "kcm_keys"]):
                if shutil.which(cmd[0]):
                    try: _spawn_reap(cmd); return
                    except Exception: pass
        threading.Thread(target=go, daemon=True).start()
    def _set_peek(self, on, gen=None, pgen=None):
        fire = False
        with self._peek_lock:
            if pgen is not None and pgen != self._gen:
                return
            if gen is not None and gen != self._peek_gen:
                return
            if not on:
                if self._peek_deb:
                    try: self._peek_deb.cancel()
                    except Exception: pass
                    self._peek_deb = None
                if self._peek_wd:
                    try: self._peek_wd.cancel()
                    except Exception: pass
                    self._peek_wd = None
                if self._peek_active:
                    self._peek_active = False
                    fire = True
            else:
                if not self._peek_active:
                    self._peek_active = True
                    fire = True
        if fire and self.on_peek:
            try: self.on_peek(bool(on))
            except Exception: pass
    def _run(self, p, stop_ev, gen, scan_key, auto_key, ovl_key="", lock_key="", peek_key=""):
        from jeepney import MatchRule, message_bus
        from jeepney.wrappers import unwrap_msg
        sig_rule = None
        try:
            t = _token()
            code, res = p.request("org.freedesktop.portal.GlobalShortcuts", "CreateSession", "a{sv}",
                                  ({"handle_token": ("s", t), "session_handle_token": ("s", _token())},), t, timeout=30, stop_ev=stop_ev)
            if gen != self._gen or stop_ev.is_set(): return
            if code != 0: raise RuntimeError(f"CreateSession {code}")
            session = str(res.get("session_handle"))
            self.session = session
            # Single MatchRule captures Activated, Deactivated & ShortcutsChanged in strict D-Bus order
            sig_rule = MatchRule(type="signal", interface="org.freedesktop.portal.GlobalShortcuts")
            unwrap_msg(p.conn.send_and_get_reply(message_bus.AddMatch(sig_rule), timeout=5))
            with p.conn.filter(sig_rule, bufsize=64) as q:
                sc = []
                bind_list = []
                if scan_key and "scan" in self.fn:
                    bind_list.append(("scan", T("k_scan"), scan_key))
                if ovl_key and "overlay" in self.fn:
                    bind_list.append(("overlay", T("k_ovl"), ovl_key))
                if lock_key and "lock" in self.fn:
                    bind_list.append(("lock", T("k_lock"), lock_key))
                if peek_key and self.on_peek:
                    bind_list.append(("peek", T("k_peek"), peek_key))
                if not bind_list:
                    if gen == self._gen: self.ok = False
                    return
                for sid, desc, combo in bind_list:
                    o = {"description": ("s", f"Cargo Deck ({desc})")}
                    tr = spec_trigger(combo)
                    if tr: o["preferred_trigger"] = ("s", tr)
                    sc.append((sid, o))
                t = _token()
                code, res = p.request("org.freedesktop.portal.GlobalShortcuts", "BindShortcuts", "oa(sa{sv})sa{sv}",
                                      (session, sc, "", {"handle_token": ("s", t)}), t, timeout=600, stop_ev=stop_ev)
                if gen != self._gen or stop_ev.is_set(): return
                if code != 0:
                    self.ok = False; self.log(T("hk_portal_no")); return
                self.bound = {sid: (o.get("trigger_description", ("s", ""))[1] or "") for sid, o in res.get("shortcuts", [])}
                shown = self.bound.get("scan") or self.bound.get("overlay") or self.bound.get("lock") or T("hk_portal_unset")
                self.log(T("hk_portal", k=shown))
                last = {}
                while not stop_ev.is_set() and gen == self._gen:
                    if self._cfg_req.is_set():
                        self._cfg_req.clear()
                        try:
                            p.call("org.freedesktop.portal.GlobalShortcuts", "ConfigureShortcuts", "osa{sv}", (session, "", {}))
                        except Exception:
                            for cmd in (["kcmshell6", "kcm_keys"], ["systemsettings", "kcm_keys"], ["kcmshell5", "kcm_keys"]):
                                if shutil.which(cmd[0]):
                                    try: _spawn_reap(cmd); break
                                    except Exception: pass
                    try: msg = p.conn.recv_until_filtered(q, timeout=0.5)
                    except TimeoutError: continue
                    if gen != self._gen or stop_ev.is_set(): break
                    member = getattr(msg.header.fields.get(3), "value", None) or msg.header.fields.get(3)
                    if member == "ShortcutsChanged" and msg.body and str(msg.body[0]) == session and len(msg.body) >= 2:
                        try:
                            if gen == self._gen:
                                self.bound = {sid: (o.get("trigger_description", ("s", ""))[1] or "") for sid, o in msg.body[1]}
                        except Exception:
                            pass
                        continue
                    if member not in ("Activated", "Deactivated"): continue
                    if not msg.body or str(msg.body[0]) != session: continue
                    sid = msg.body[1]
                    if sid == "peek" and self.on_peek:
                        if member == "Activated":
                            with self._peek_lock:
                                if gen != self._gen: continue
                                self._peek_gen += 1
                                p_gen = self._peek_gen
                                if self._peek_deb:
                                    try: self._peek_deb.cancel()
                                    except Exception: pass
                                    self._peek_deb = None
                                if self._peek_wd:
                                    try: self._peek_wd.cancel()
                                    except Exception: pass
                                self._peek_wd = threading.Timer(10.0, self._set_peek, args=(False, p_gen, gen))
                                self._peek_wd.daemon = True; self._peek_wd.start()
                            self._set_peek(True, p_gen, gen)
                        else:
                            # 100ms debounce protects against KWin secondary-key Deactivated quirk
                            with self._peek_lock:
                                if gen != self._gen: continue
                                p_gen = self._peek_gen
                                if self._peek_deb:
                                    try: self._peek_deb.cancel()
                                    except Exception: pass
                                self._peek_deb = threading.Timer(0.10, self._set_peek, args=(False, p_gen, gen))
                                self._peek_deb.daemon = True; self._peek_deb.start()
                        continue
                    if member != "Activated": continue
                    if time.time() - last.get(sid, 0) < .4: continue
                    last[sid] = time.time()
                    if gen == self._gen and sid in self.fn:
                        threading.Thread(target=self.fn[sid], daemon=True).start()
        except InterruptedError:
            pass
        except Exception as e:
            if gen == self._gen and not stop_ev.is_set():
                self.ok = False; self.log(T("hk_portal_err") + f" ({e})")
        finally:
            if gen == self._gen:
                self._set_peek(False, pgen=gen)
            if sig_rule is not None:
                try: unwrap_msg(p.conn.send_and_get_reply(message_bus.RemoveMatch(sig_rule), timeout=1.5))
                except Exception: pass
            p.close()
    def stop(self):
        self._gen += 1
        self.stop_ev.set()
        self._set_peek(False)
        th = self.thread
        if th and th.is_alive() and th is not threading.current_thread():
            th.join(timeout=1.2)
        self.p, self.thread, self.ok, self.bound, self.session = None, None, False, {}, ""

def portal_screenshot():
    """Screenshot über das Portal. GNOME fragt beim ersten Mal nach der Erlaubnis und merkt sich das."""
    from PIL import Image
    from urllib.parse import unquote, urlparse
    p = Portal()
    try:
        t = _token()
        code, res = p.request("org.freedesktop.portal.Screenshot", "Screenshot", "sa{sv}",
                              ("", {"handle_token": ("s", t), "interactive": ("b", False), "modal": ("b", False)}), t, timeout=120)
    finally: p.close()
    if code != 0 or not res.get("uri"): raise RuntimeError("portal " + str(code))
    f = unquote(urlparse(res["uri"]).path)
    try:
        im = Image.open(f); im.load(); return im
    finally:
        # nicht den Bilder Ordner mit Scans füllen
        try: os.remove(f)
        except Exception: pass

def pretty_key(k):
    mods, key = Hotkeys.parse(k)
    parts = []
    if "ctrl" in mods: parts.append("Strg" if LANG == "de" else "Ctrl")
    if "alt" in mods: parts.append("Alt")
    if "shift" in mods: parts.append("Umschalt" if LANG == "de" else "Maj" if LANG == "fr" else "Shift")
    if "cmd" in mods: parts.append("Super")
    if key:
        if re.fullmatch(r"f\d{1,2}", key): parts.append(key.upper())
        elif len(key) == 1: parts.append(key.upper())
        else: parts.append(key.replace("_", " ").title())
    return " + ".join(parts)

# ---------------------------------------------------------------- Native Immer-im-Vordergrund-Helfer (Wayland LayerShellQt6 LayerOverlay + KDE KWin + X11 EWMH)
_SC_OUT_CACHE = (0.0, "", "")  # (ts, sc_output_name, active_output_name)

class _LayerShellBridge:
    """Native Wayland zwlr_layer_shell_v1 Bridge über libLayerShellQtInterface.so.6 (LayerOverlay liegt ÜBER Vollbild-Spielen)."""
    ANCHOR_TOP = 1
    ANCHOR_BOTTOM = 2
    ANCHOR_LEFT = 4
    ANCHOR_RIGHT = 8
    LAYER_OVERLAY = 3

    def __init__(self):
        self._inited = False
        self._ok = False
        self._lib = None
        self._fns = {}

    def _init(self):
        if self._inited:
            return self._ok
        self._inited = True
        if not os.environ.get("WAYLAND_DISPLAY"):
            return False
        # GNOME/Mutter unterstützt kein zwlr_layer_shell_v1
        desk = (os.environ.get("XDG_CURRENT_DESKTOP") or "").lower()
        if "gnome" in desk:
            return False
        try:
            import ctypes, ctypes.util, shiboken6, PySide6  # noqa
            from PySide6.QtCore import qVersion
            # ABI-Schutz gegen SIGSEGV: niemals System-libLayerShellQtInterface gegen gebündeltes PyPI-PySide6-Qt laden!
            ps_dir = os.path.dirname(os.path.abspath(PySide6.__file__))
            if os.path.isdir(os.path.join(ps_dir, "Qt", "lib")):
                return False
            try:
                with open("/proc/self/maps", "r", encoding="utf-8", errors="ignore") as mf:
                    maps_txt = mf.read()
                if "PySide6/Qt/lib/libQt6Core" in maps_txt:
                    return False
            except OSError:
                pass
            qver = str(qVersion() or "")
            qm = re.match(r"^(\d+)\.(\d+)", qver)
            want_abi = f"Qt_{qm.group(1)}.{qm.group(2)}_PRIVATE_API".encode("ascii") if qm else b""
            cand = [
                "/lib64/libLayerShellQtInterface.so.6",
                "/usr/lib64/libLayerShellQtInterface.so.6",
                "/usr/lib/libLayerShellQtInterface.so.6",
                "/usr/lib/x86_64-linux-gnu/libLayerShellQtInterface.so.6",
                ctypes.util.find_library("LayerShellQtInterface"),
            ]
            lib = None
            for path in cand:
                if not path:
                    continue
                if want_abi and os.path.isfile(path):
                    try:
                        with open(path, "rb") as sf:
                            raw_so = sf.read(4 * 1024 * 1024)
                        if b"_PRIVATE_API" in raw_so and want_abi not in raw_so:
                            continue
                    except OSError:
                        continue
                try:
                    lib = ctypes.CDLL(path)
                    break
                except Exception:
                    continue
            if lib is None:
                return False
            c_vp, c_i, c_b = ctypes.c_void_p, ctypes.c_int, ctypes.c_bool
            specs = {
                "get": ("_ZN12LayerShellQt6Window3getEP7QWindow", [c_vp], c_vp),
                "layer": ("_ZN12LayerShellQt6Window8setLayerENS0_5LayerE", [c_vp, c_i], None),
                "anchors": ("_ZN12LayerShellQt6Window10setAnchorsE6QFlagsINS0_6AnchorEE", [c_vp, c_i], None),
                "margins": ("_ZN12LayerShellQt6Window10setMarginsERK8QMargins", [c_vp, c_vp], None),
                "ez": ("_ZN12LayerShellQt6Window16setExclusiveZoneEi", [c_vp, c_i], None),
                "kb": ("_ZN12LayerShellQt6Window24setKeyboardInteractivityENS0_21KeyboardInteractivityE", [c_vp, c_i], None),
                "act": ("_ZN12LayerShellQt6Window17setActivateOnShowEb", [c_vp, c_b], None),
                "wact": ("_ZN12LayerShellQt6Window26setWantsToBeOnActiveScreenEb", [c_vp, c_b], None),
                "size": ("_ZN12LayerShellQt6Window14setDesiredSizeERK5QSize", [c_vp, c_vp], None),
            }
            fns = {}
            for k, (sym, at, rt) in specs.items():
                fn = getattr(lib, sym, None)
                if fn is None:
                    return False
                fn.argtypes = at
                if rt is not None:
                    fn.restype = rt
                fns[k] = fn
            scr_fn = getattr(lib, "_ZN12LayerShellQt6Window9setScreenEP7QScreen", None)
            if scr_fn is not None:
                scr_fn.argtypes = [c_vp, c_vp]
                fns["screen"] = scr_fn
            cd_fn = getattr(lib, "_ZN12LayerShellQt6Window19setCloseOnDismissedEb", None)
            if cd_fn is not None:
                cd_fn.argtypes = [c_vp, c_b]
                fns["close_dis"] = cd_fn
            self._lib = lib
            self._fns = fns
            self._ok = True
            return True
        except Exception:
            return False

    def available(self):
        return self._init()

    @classmethod
    def zone_to_anchor_margins(cls, zone, custom_xy=None, screen_h=1080, screen_w=None, size_wh=None):
        z = str(zone or "mid_right")
        sh = max(720, int(screen_h or 1080))
        # Helm-Rand-Abstand (68 px seitlich, 52 px oben/unten) hält die beweglichen SC-Helm-Gradzahlen am Rand frei!
        if z == "custom" and custom_xy is not None:
            cx, cy = max(0, int(custom_xy[0])), max(0, int(custom_xy[1]))
            if screen_w is not None and size_wh is not None:
                cx = min(cx, max(0, int(screen_w) - max(1, int(size_wh[0]))))
                cy = min(cy, max(0, int(sh) - max(1, int(size_wh[1]))))
            return (cls.ANCHOR_TOP | cls.ANCHOR_LEFT, (cx, cy, 0, 0))
        if z == "top_left":
            return (cls.ANCHOR_TOP | cls.ANCHOR_LEFT, (68, 52, 0, 0))
        if z == "mid_left":
            return (cls.ANCHOR_TOP | cls.ANCHOR_LEFT, (68, max(240, round(sh * 0.34)), 0, 0))
        if z == "bot_right":
            return (cls.ANCHOR_BOTTOM | cls.ANCHOR_RIGHT, (0, 0, 68, max(56, round(sh * 0.05))))
        if z == "uw_left":
            return (cls.ANCHOR_LEFT, (68, 0, 0, 0))
        if z == "uw_right":
            return (cls.ANCHOR_RIGHT, (0, 0, 68, 0))
        # SC 5.0 Safe: klar UNTER dem rechten Mission Tracker + Comms Balken (~35 % Höhe auf 1440p/1080p)
        return (cls.ANCHOR_TOP | cls.ANCHOR_RIGHT, (0, max(390, round(sh * 0.40)), 68, 0))

    def apply(self, widget, screen, zone, custom_xy=None, size_wh=None):
        if not self._init():
            return False
        try:
            import shiboken6
            from PySide6.QtCore import QMargins, QSize
            widget.winId()
            wh = widget.windowHandle()
            if wh is None:
                return False
            scr_ok = (screen is not None and shiboken6.isValid(screen))
            if scr_ok:
                wh.setScreen(screen)
            lsw = self._fns["get"](shiboken6.getCppPointer(wh)[0])
            if not lsw:
                return False
            sg = screen.geometry() if scr_ok else None
            sh = sg.height() if sg is not None else 1080
            sw = sg.width() if sg is not None else None
            anch, m4 = self.zone_to_anchor_margins(zone, custom_xy, screen_h=sh, screen_w=sw, size_wh=size_wh)
            self._fns["layer"](lsw, self.LAYER_OVERLAY)
            self._fns["anchors"](lsw, anch)
            m = QMargins(m4[0], m4[1], m4[2], m4[3])
            self._fns["margins"](lsw, shiboken6.getCppPointer(m)[0])
            self._fns["ez"](lsw, -1)
            self._fns["kb"](lsw, 0)
            self._fns["act"](lsw, False)
            self._fns["wact"](lsw, False)
            if "close_dis" in self._fns:
                self._fns["close_dis"](lsw, False)
            if scr_ok and "screen" in self._fns:
                self._fns["screen"](lsw, shiboken6.getCppPointer(screen)[0])
            if size_wh is not None:
                sz = QSize(int(size_wh[0]), int(size_wh[1]))
                self._fns["size"](lsw, shiboken6.getCppPointer(sz)[0])
            return True
        except Exception:
            return False

    def update_size(self, widget, w, h):
        if not self._ok:
            return False
        try:
            import shiboken6
            from PySide6.QtCore import QSize
            wh = widget.windowHandle()
            if wh is None:
                return False
            lsw = self._fns["get"](shiboken6.getCppPointer(wh)[0])
            if not lsw:
                return False
            sz = QSize(int(w), int(h))
            self._fns["size"](lsw, shiboken6.getCppPointer(sz)[0])
            return True
        except Exception:
            return False

    def update_anchors_margins(self, widget, anch, m4):
        if not self._ok:
            return False
        try:
            import shiboken6
            from PySide6.QtCore import QMargins
            wh = widget.windowHandle()
            if wh is None:
                return False
            lsw = self._fns["get"](shiboken6.getCppPointer(wh)[0])
            if not lsw:
                return False
            self._fns["anchors"](lsw, int(anch))
            m = QMargins(int(m4[0]), int(m4[1]), int(m4[2]), int(m4[3]))
            self._fns["margins"](lsw, shiboken6.getCppPointer(m)[0])
            widget.update()
            return True
        except Exception:
            return False

_LAYERSHELL = _LayerShellBridge()

def _find_sc_pids():
    """Findet laufende starcitizen.exe PIDs über /proc (~1 ms) für zuverlässige Borderless/Windowed/Fullscreen Erkennung."""
    pids = []
    try:
        for pid in os.listdir("/proc"):
            if not pid.isdigit():
                continue
            try:
                with open(f"/proc/{pid}/comm", "rb") as f:
                    if b"starcitizen" in f.read(64).lower():
                        pids.append(int(pid)); continue
                with open(f"/proc/{pid}/cmdline", "rb") as f:
                    if b"starcitizen.exe" in f.read(512).lower():
                        pids.append(int(pid))
            except OSError:
                continue
    except Exception:
        pass
    return pids


def _kwin_find_sc_js(sc_pids=None):
    """KWin-JS zur zuverlässigen Erkennung von Star Citizen (Fullscreen, Borderless & Windowed, LUG/Lutris/Heroic/Steam/Wine)."""
    pids_js = json.dumps([int(p) for p in (sc_pids or [])])
    return (
        "var _bad=['chrome','chromium','firefox','brave','vivaldi','opera','msedge','microsoft-edge','zen-browser','app.zen_browser',"
        "'discord','vesktop','rsi launcher','antigravity','vscode','code-oss','codium','konsole','kitty','alacritty','spotify','obsidian','cargodeck'];"
        f"var _scPids={pids_js};"
        "function _outOf(w){"
        "  if(!w) return '';"
        "  if(w.output&&w.output.name) return String(w.output.name);"
        "  try{ if(w.frameGeometry&&workspace.screenAt){ var fg=w.frameGeometry; var s=workspace.screenAt({x:fg.x+fg.width/2,y:fg.y+fg.height/2}); if(s&&s.name) return String(s.name); } }catch(e){}"
        "  return '';"
        "}"
        "function _scoreSc(w){"
        "  if(!w||w.minimized) return -1;"
        "  var fg=w.frameGeometry; var ww=fg?Number(fg.width||0):0; var wh=fg?Number(fg.height||0):0;"
        "  if(ww>0&&wh>0&&(ww<320||wh<200)) return -1;"
        "  var cls=String(w.resourceClass||'').toLowerCase();"
        "  var nam=String(w.resourceName||'').toLowerCase();"
        "  var cap=String(w.caption||'').toLowerCase().trim();"
        "  var sc=-1;"
        "  if(cls.indexOf('starcitizen')>=0||nam.indexOf('starcitizen')>=0) sc=120;"
        "  else if(_scPids.indexOf(Number(w.pid||0))>=0&&cap.indexOf('rsi launcher')<0) sc=110;"
        "  else {"
        "    for(var b=0;b<_bad.length;b++){ if(cls.indexOf(_bad[b])>=0||nam.indexOf(_bad[b])>=0) return -1; }"
        "    if(cap.indexOf('rsi launcher')>=0||cap.indexOf('cargodeck')>=0) return -1;"
        "    if(cap==='star citizen'||cap.indexOf('star citizen')===0||cap.indexOf('starcitizen')>=0) sc=95;"
        "  }"
        "  if(sc<=0) return -1;"
        "  if(ww>=1000&&wh>=600) sc+=30;"
        "  if(w.fullScreen||w.noBorder) sc+=15;"
        "  if(workspace.activeWindow===w) sc+=10;"
        "  return sc;"
        "}"
        "var _scWin=null,_scScore=-1,_scArea=-1;"
        "for(var _j=0;_j<list.length;_j++){"
        "  var _sw=list[_j]; var _sc=_scoreSc(_sw); if(_sc<=0) continue;"
        "  var _fg=_sw.frameGeometry; var _ar=_fg?Number(_fg.width||0)*Number(_fg.height||0):0;"
        "  if(_sc>_scScore||(_sc===_scScore&&_ar>_scArea)){ _scScore=_sc; _scArea=_ar; _scWin=_sw; }"
        "}"
    )

_KWIN_FIND_SC_JS = _kwin_find_sc_js()

def _detect_sc_output_linux(force=False):
    """Findet exakt den Wayland-Output von Star Citizen (Fullscreen, Borderless & Windowed) + Fallback KDE Primary Screen."""
    global _SC_OUT_CACHE
    now = time.monotonic()
    if not force and (now - _SC_OUT_CACHE[0]) < 12.0:
        return _SC_OUT_CACHE[1], _SC_OUT_CACHE[2]
    sc_out, act_out, pri_out = "", "", ""
    sc_pids = _find_sc_pids()
    # 1. KDE Plasma KWin Scripting per callDBus (~3 ms, keine Subprozesse)
    if "kde" in (os.environ.get("XDG_CURRENT_DESKTOP") or "").lower() and portal_ok():
        tmp_js = None
        conn = None
        try:
            from jeepney import DBusAddress, new_method_call, MessageType, HeaderFields, new_method_return
            from jeepney.io.blocking import open_dbus_connection
            from jeepney.wrappers import unwrap_msg
            conn = open_dbus_connection(bus="SESSION")
            bus_name = conn.unique_name
            fd, tmp_js = tempfile.mkstemp(prefix="cd-kwin-out-", suffix=".js", dir=RUN_DIR)
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write(
                    "var list=(typeof workspace.windowList==='function')?workspace.windowList():workspace.clientList();\n"
                    + _kwin_find_sc_js(sc_pids) + "\n"
                    "var _out=_scWin?_outOf(_scWin):'';\n"
                    "var _act=(workspace.activeScreen&&workspace.activeScreen.name)?String(workspace.activeScreen.name):'';\n"
                    f"callDBus({json.dumps(bus_name)},'/CDProbe','org.cargodeck.Probe','Result',_out,_act);\n"
                )
            addr = DBusAddress("/Scripting", bus_name="org.kde.KWin", interface="org.kde.kwin.Scripting")
            plugin = f"cargodeck_out_{os.getpid()}_{time.monotonic_ns()}"
            rep = unwrap_msg(conn.send_and_get_reply(new_method_call(addr, "loadScript", "ss", (tmp_js, plugin)), timeout=1.5))
            sid = int(rep[0]) if rep else -1
            if sid >= 0:
                saddr = DBusAddress(f"/Scripting/Script{sid}", bus_name="org.kde.KWin", interface="org.kde.kwin.Script")
                run_serial = next(conn.outgoing_serial)
                conn.send(new_method_call(saddr, "run", "", ()), serial=run_serial)
                got_cb, got_run = False, False
                deadline = time.monotonic() + 1.0
                while time.monotonic() < deadline and not (got_cb and got_run):
                    try:
                        msg = conn.receive(timeout=0.35)
                    except Exception:
                        break
                    if msg.header.message_type == MessageType.method_call and msg.header.fields.get(HeaderFields.path) == "/CDProbe":
                        body = msg.body or ("", "")
                        sc_out = str(body[0] or "")
                        act_out = str(body[1] or "")
                        got_cb = True
                        try: conn.send(new_method_return(msg))
                        except Exception: pass
                    elif msg.header.message_type in (MessageType.method_return, MessageType.error):
                        if msg.header.fields.get(HeaderFields.reply_serial) == run_serial:
                            got_run = True
                try:
                    conn.send_and_get_reply(new_method_call(addr, "unloadScript", "s", (plugin,)), timeout=1.0)
                except Exception:
                    pass
        except Exception:
            pass
        finally:
            if conn:
                try: conn.close()
                except Exception: pass
            if tmp_js:
                try: os.remove(tmp_js)
                except Exception: pass
    # 2. Hyprland Fallback (Fullscreen, Borderless & Windowed)
    elif os.environ.get("HYPRLAND_INSTANCE_SIGNATURE") and shutil.which("hyprctl"):
        try:
            r = subprocess.run(["hyprctl", "clients", "-j"], capture_output=True, text=True, timeout=1.5)
            clients = json.loads(r.stdout or "[]")
            rm = subprocess.run(["hyprctl", "monitors", "-j"], capture_output=True, text=True, timeout=1.5)
            mons = {int(m.get("id", -1)): str(m.get("name") or "") for m in json.loads(rm.stdout or "[]")}
            sc_pid_set = set(sc_pids)
            for cl in clients:
                c_s = (str(cl.get("class") or "") + " " + str(cl.get("initialClass") or "")).lower()
                t_s = str(cl.get("title") or "").lower().strip()
                sz = cl.get("size") or [0, 0]
                if sz[0] and sz[0] < 320:
                    continue
                pid_match = (int(cl.get("pid") or -1) in sc_pid_set) and ("rsi launcher" not in t_s)
                if pid_match or "starcitizen" in c_s or (t_s.startswith("star citizen") and not any(b in c_s for b in ("chrome", "firefox", "brave", "launcher", "cargodeck"))):
                    sc_out = mons.get(int(cl.get("monitor", -1)), "")
                    if sc_out:
                        break
        except Exception:
            pass
    # 3. KDE Primary Screen (priority 1) IMMER bevorzugen vor activeScreen (sonst landet Overlay auf Monitor 2 wo Capture offen ist!)
    if not sc_out and "kde" in (os.environ.get("XDG_CURRENT_DESKTOP") or "").lower() and shutil.which("kscreen-doctor"):
        try:
            r = subprocess.run(["kscreen-doctor", "-o"], capture_output=True, text=True, timeout=1.5)
            cur_name = ""
            for ln in (r.stdout or "").splitlines():
                clean_ln = re.sub(r"\x1b\[[0-9;]*m", "", ln)
                m_o = re.search(r"Output:\s+\d+\s+(\S+)", clean_ln)
                if m_o:
                    cur_name = m_o.group(1)
                elif re.search(r"\bpriority\s+1\b", clean_ln) and cur_name:
                    pri_out = cur_name
                    break
        except Exception:
            pass
    best_fb = pri_out or act_out
    _SC_OUT_CACHE = (now, sc_out, best_fb)
    return sc_out, best_fb


class _DesktopLiveBridge:
    """Event-getriebene Linux-Fokus-, Monitor- & Mauszeiger-Brücke (KDE Plasma 6 KWin Scripting / Hyprland / X11)."""
    def __init__(self, on_focus, on_pos):
        self.on_focus = on_focus
        self.on_pos = on_pos
        self._stop = threading.Event()
        self._th = None
        self._running = False
        self._gen = 0

    def is_running(self):
        return bool(self._running)

    def start(self):
        if self._running:
            return
        self._stop.clear()
        self._gen += 1
        gen = self._gen
        desk = (os.environ.get("XDG_CURRENT_DESKTOP") or "").lower()
        if "kde" in desk and os.environ.get("WAYLAND_DISPLAY") and portal_ok():
            self._running = True
            self._th = threading.Thread(target=self._run_kwin, args=(gen,), daemon=True)
            self._th.start()
        elif os.environ.get("HYPRLAND_INSTANCE_SIGNATURE") and shutil.which("hyprctl"):
            self._running = True
            self._th = threading.Thread(target=self._run_hypr, args=(gen,), daemon=True)
            self._th.start()
        elif os.environ.get("DISPLAY") and not os.environ.get("WAYLAND_DISPLAY"):
            self._running = True
            self._th = threading.Thread(target=self._run_x11, args=(gen,), daemon=True)
            self._th.start()

    def _run_kwin(self, gen):
        conn = None
        addr = None
        plugin = f"cargodeck_live_{os.getpid()}_{gen}"
        tmp_js = None
        try:
            from jeepney import DBusAddress, MatchRule, message_bus, new_method_call, MessageType, HeaderFields, new_method_return
            from jeepney.io.blocking import open_dbus_connection
            from jeepney.wrappers import unwrap_msg
            conn = open_dbus_connection(bus="SESSION")
            bus_name = conn.unique_name
            addr = DBusAddress("/Scripting", bus_name="org.kde.KWin", interface="org.kde.kwin.Scripting")
            kwin_rule = MatchRule(type="signal", interface="org.freedesktop.DBus", member="NameOwnerChanged", path="/org/freedesktop/DBus")
            try:
                unwrap_msg(conn.send_and_get_reply(message_bus.AddMatch(kwin_rule), timeout=2.0))
            except Exception:
                kwin_rule = None

            def _load_script():
                nonlocal tmp_js
                if tmp_js:
                    try: os.remove(tmp_js)
                    except Exception: pass
                    tmp_js = None
                try:
                    conn.send_and_get_reply(new_method_call(addr, "unloadScript", "s", (plugin,)), timeout=1.0)
                except Exception:
                    pass
                fd, tmp_js = tempfile.mkstemp(prefix="cd-kwin-live-", suffix=".js", dir=RUN_DIR)
                sc_pids = _find_sc_pids()
                with os.fdopen(fd, "w", encoding="utf-8") as f:
                    f.write(
                        "var _lastPosTs = 0, _hooked = {}, _posTimer = null;\n"
                        "function _sendPosNow() {\n"
                        "  _lastPosTs = Date.now();\n"
                        "  if (workspace.cursorPos) {\n"
                        f"    callDBus({json.dumps(bus_name)}, '/CDLive', 'org.cargodeck.Live', 'Pos', Math.round(workspace.cursorPos.x), Math.round(workspace.cursorPos.y));\n"
                        "  }\n"
                        "}\n"
                        "function _pushPos() {\n"
                        "  var now = Date.now();\n"
                        "  if (now - _lastPosTs >= 55) {\n"
                        "    if (_posTimer) { try { _posTimer.stop(); } catch(e) {} }\n"
                        "    _sendPosNow();\n"
                        "  } else if (!_posTimer) {\n"
                        "    try {\n"
                        "      _posTimer = new QTimer();\n"
                        "      _posTimer.singleShot = true;\n"
                        "      _posTimer.interval = 65;\n"
                        "      _posTimer.timeout.connect(_sendPosNow);\n"
                        "      _posTimer.start();\n"
                        "    } catch(e) { _sendPosNow(); }\n"
                        "  } else {\n"
                        "    try { _posTimer.start(); } catch(e) {}\n"
                        "  }\n"
                        "}\n"
                        "function _hookWin(w) {\n"
                        "  if (!w) return;\n"
                        "  var id = String(w.internalId || w.windowId || '');\n"
                        "  if (!id || _hooked[id]) return;\n"
                        "  _hooked[id] = true;\n"
                        "  try { if (w.outputChanged && w.outputChanged.connect) w.outputChanged.connect(function(){ _pushFocus(null); }); } catch(e) {}\n"
                        "  try { if (w.captionChanged && w.captionChanged.connect) w.captionChanged.connect(function(){ _pushFocus(null); }); } catch(e) {}\n"
                        "}\n"
                        "function _pushFocus(aw) {\n"
                        "  var list = (typeof workspace.windowList === 'function') ? workspace.windowList() : workspace.clientList();\n"
                        + _kwin_find_sc_js(sc_pids) + "\n"
                        "  if (_scWin) _hookWin(_scWin);\n"
                        "  var _actW = aw || workspace.activeWindow;\n"
                        "  var _f = (_scWin && _actW === _scWin) ? 1 : 0;\n"
                        "  var _out = _scWin ? _outOf(_scWin) : '';\n"
                        f"  callDBus({json.dumps(bus_name)}, '/CDLive', 'org.cargodeck.Live', 'Focus', _f, _out);\n"
                        "}\n"
                        "_pushFocus(null);\n"
                        "_sendPosNow();\n"
                        "if (workspace.windowActivated && workspace.windowActivated.connect) workspace.windowActivated.connect(function(w){ _pushFocus(w); });\n"
                        "if (workspace.windowAdded && workspace.windowAdded.connect) workspace.windowAdded.connect(function(w){ _hookWin(w); _pushFocus(null); });\n"
                        "if (workspace.windowRemoved && workspace.windowRemoved.connect) workspace.windowRemoved.connect(function(){ _pushFocus(null); });\n"
                        "if (workspace.cursorPosChanged && workspace.cursorPosChanged.connect) workspace.cursorPosChanged.connect(_pushPos);\n"
                    )
                rep = unwrap_msg(conn.send_and_get_reply(new_method_call(addr, "loadScript", "ss", (tmp_js, plugin)), timeout=2.0))
                sid = int(rep[0]) if rep else -1
                if sid >= 0:
                    saddr = DBusAddress(f"/Scripting/Script{sid}", bus_name="org.kde.KWin", interface="org.kde.kwin.Script")
                    conn.send(new_method_call(saddr, "run", "", ()))
                    return True
                return False

            if not _load_script():
                return
            while not self._stop.is_set() and self._gen == gen:
                try:
                    msg = conn.receive(timeout=0.45)
                except TimeoutError:
                    continue
                except Exception:
                    break
                if msg.header.message_type == MessageType.signal and msg.header.fields.get(HeaderFields.member) == "NameOwnerChanged":
                    body = msg.body or ()
                    if len(body) >= 3 and body[0] == "org.kde.KWin" and body[2]:
                        try: _load_script()
                        except Exception: pass
                    continue
                if msg.header.message_type == MessageType.method_call and msg.header.fields.get(HeaderFields.path) == "/CDLive":
                    mem = msg.header.fields.get(HeaderFields.member)
                    body = msg.body or ()
                    try:
                        if mem == "Focus" and len(body) >= 1:
                            out_n = str(body[1] or "") if len(body) >= 2 else ""
                            self.on_focus(bool(body[0]), out_n)
                        elif mem == "Pos" and len(body) >= 2:
                            self.on_pos(int(body[0]), int(body[1]))
                    except Exception:
                        pass
                    try:
                        conn.send(new_method_return(msg))
                    except Exception:
                        pass
        except Exception:
            pass
        finally:
            if conn and addr and plugin:
                try:
                    from jeepney import new_method_call
                    conn.send_and_get_reply(new_method_call(addr, "unloadScript", "s", (plugin,)), timeout=1.0)
                except Exception:
                    pass
            if conn:
                try: conn.close()
                except Exception: pass
            if tmp_js:
                try: os.remove(tmp_js)
                except Exception: pass
            if self._gen == gen:
                self._running = False

    def _run_hypr(self, gen):
        last_st = None
        last_xy = None
        while not self._stop.is_set() and self._gen == gen:
            try:
                r = subprocess.run(["hyprctl", "activewindow", "-j"], capture_output=True, text=True, timeout=0.6)
                d = json.loads(r.stdout or "{}")
                c_s = (str(d.get("class") or "") + " " + str(d.get("initialClass") or "")).lower()
                t_s = str(d.get("title") or "").lower().strip()
                f = ("starcitizen" in c_s) or (t_s.startswith("star citizen") and not any(b in c_s for b in ("chrome", "firefox", "brave", "launcher", "cargodeck")))
                sc_o = ""
                if f:
                    rm = subprocess.run(["hyprctl", "monitors", "-j"], capture_output=True, text=True, timeout=0.4)
                    mons = {int(m.get("id", -1)): str(m.get("name") or "") for m in json.loads(rm.stdout or "[]")}
                    sc_o = mons.get(int(d.get("monitor", -1)), "")
                if (f, sc_o) != last_st:
                    last_st = (f, sc_o); self.on_focus(f, sc_o)
                rp = subprocess.run(["hyprctl", "cursorpos"], capture_output=True, text=True, timeout=0.4)
                parts = (rp.stdout or "").strip().split(",")
                if len(parts) == 2:
                    xy = (int(float(parts[0].strip())), int(float(parts[1].strip())))
                    if xy != last_xy:
                        last_xy = xy; self.on_pos(xy[0], xy[1])
            except Exception:
                pass
            self._stop.wait(0.25)
        if self._gen == gen:
            self._running = False

    def _run_x11(self, gen):
        dpy = None
        last_f = None
        bad_cls = ("chrome", "chromium", "firefox", "brave", "vivaldi", "opera", "edge", "discord", "vesktop", "rsi launcher", "vscode", "code", "konsole", "kitty", "alacritty", "cargodeck")
        try:
            import Xlib.display, Xlib.X
            dpy = Xlib.display.Display()
            root = dpy.screen().root
            atom = dpy.intern_atom("_NET_ACTIVE_WINDOW")
            net_name = dpy.intern_atom("_NET_WM_NAME")
            utf8 = dpy.intern_atom("UTF8_STRING")
            while not self._stop.is_set() and self._gen == gen:
                try:
                    prop = root.get_full_property(atom, Xlib.X.AnyPropertyType)
                    wid = prop.value[0] if (prop and prop.value) else 0
                    f = False
                    if wid:
                        w = dpy.create_resource_object("window", wid)
                        cls = " ".join(w.get_wm_class() or ()).lower()
                        np = w.get_full_property(net_name, utf8)
                        raw_nm = np.value if (np and np.value) else w.get_wm_name()
                        if isinstance(raw_nm, bytes):
                            nm = raw_nm.decode("utf-8", "replace").lower().strip()
                        else:
                            nm = str(raw_nm or "").lower().strip()
                        if "starcitizen" in cls:
                            f = True
                        elif not any(b in cls for b in bad_cls) and "rsi launcher" not in nm and "cargodeck" not in nm:
                            f = (nm == "star citizen" or nm.startswith("star citizen "))
                    if f != last_f:
                        last_f = f; self.on_focus(f, "")
                except Exception:
                    pass
                self._stop.wait(0.5)
        except Exception:
            pass
        finally:
            if dpy:
                try: dpy.close()
                except Exception: pass
            if self._gen == gen:
                self._running = False

    def stop(self):
        self._gen += 1
        self._stop.set()
        th = self._th
        if th and th.is_alive() and th is not threading.current_thread():
            th.join(timeout=1.2)
        self._th = None
        self._running = False

def _kwin_apply_window_props(pid, keep_above=None, caption=None, exclude_caption=None, zone=None, mon_rect=None):
    """Setzt keepAbove & optionale Snap-Zone direkt über KDE KWin Scripting (findet exakt starcitizen.exe auf KDE Wayland)."""
    if "kde" not in (os.environ.get("XDG_CURRENT_DESKTOP") or "").lower():
        return False
    if not portal_ok():
        return False
    tmp_js = None
    conn = None
    try:
        from jeepney import DBusAddress, new_method_call
        from jeepney.io.blocking import open_dbus_connection
        from jeepney.wrappers import unwrap_msg
        fd, tmp_js = tempfile.mkstemp(prefix="cd-kwin-", suffix=".js", dir=RUN_DIR)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            cond = f"w && w.pid === {int(pid)}"
            if caption:
                cond += f" && String(w.caption || '') === {json.dumps(str(caption))}"
            elif exclude_caption:
                cond += f" && String(w.caption || '') !== {json.dumps(str(exclude_caption))}"
            actions = []
            if keep_above is not None:
                actions.append(f"w.keepAbove = {'true' if keep_above else 'false'};")
            if zone and zone != "custom":
                mr_js = f"{{x:{int(mon_rect[0])},y:{int(mon_rect[1])},width:{int(mon_rect[2])},height:{int(mon_rect[3])}}}" if mon_rect else "null"
                actions.append(
                    f"var g = {mr_js};"
                    + _kwin_find_sc_js(_find_sc_pids())
                    + "if (!g && _scWin && _scWin.output && _scWin.output.geometry) g = _scWin.output.geometry;"
                    "if (!g && workspace.activeScreen && workspace.activeScreen.geometry) g = workspace.activeScreen.geometry;"
                    "if (!g && w.output && w.output.geometry) g = w.output.geometry;"
                    "if (g) {"
                    "  var fg = w.frameGeometry; var ww = fg.width || 352; var wh = fg.height || 180;"
                    f"  var z = {json.dumps(str(zone))};"
                    "  var nx = g.x + g.width - ww - 68; var ny = g.y + Math.max(390, Math.round(g.height * 0.40));"
                    "  if (z === 'top_left') { nx = g.x + 68; ny = g.y + 52; }"
                    "  else if (z === 'mid_left') { nx = g.x + 68; ny = g.y + Math.max(240, Math.round(g.height * 0.34)); }"
                    "  else if (z === 'bot_right') { nx = g.x + g.width - ww - 68; ny = g.y + g.height - wh - Math.max(56, Math.round(g.height * 0.05)); }"
                    "  else if (z === 'uw_left') { nx = g.x + 68; ny = g.y + Math.round((g.height - wh) / 2); }"
                    "  else if (z === 'uw_right') { nx = g.x + g.width - ww - 68; ny = g.y + Math.round((g.height - wh) / 2); }"
                    "  w.frameGeometry = {x: Math.round(nx), y: Math.round(ny), width: ww, height: wh};"
                    "}"
                )
            f.write(
                "var list = (typeof workspace.windowList === 'function') ? workspace.windowList() : workspace.clientList();\n"
                f"for (var i = 0; i < list.length; i++) {{ var w = list[i]; if ({cond}) {{ {' '.join(actions)} }} }}\n"
            )
        conn = open_dbus_connection(bus="SESSION")
        addr = DBusAddress("/Scripting", bus_name="org.kde.KWin", interface="org.kde.kwin.Scripting")
        plugin = f"cargodeck_tmp_{os.getpid()}_{time.monotonic_ns()}"
        try:
            conn.send_and_get_reply(new_method_call(addr, "unloadScript", "s", (plugin,)), timeout=1.5)
        except Exception:
            pass
        rep = unwrap_msg(conn.send_and_get_reply(new_method_call(addr, "loadScript", "ss", (tmp_js, plugin)), timeout=2.5))
        sid = int(rep[0]) if rep else -1
        if sid >= 0:
            saddr = DBusAddress(f"/Scripting/Script{sid}", bus_name="org.kde.KWin", interface="org.kde.kwin.Script")
            try:
                conn.send_and_get_reply(new_method_call(saddr, "run", "", ()), timeout=2.0)
            except Exception:
                conn.send_and_get_reply(new_method_call(addr, "start", "", ()), timeout=2.0)
            try:
                conn.send_and_get_reply(new_method_call(addr, "unloadScript", "s", (plugin,)), timeout=1.5)
            except Exception:
                pass
            return True
        return False
    except Exception:
        return False
    finally:
        if conn:
            try: conn.close()
            except Exception: pass
        if tmp_js:
            try: os.remove(tmp_js)
            except Exception: pass

def _kwin_set_keep_above(pid, on, caption=None, exclude_caption=None):
    return _kwin_apply_window_props(pid, keep_above=on, caption=caption, exclude_caption=exclude_caption)

def _x11_set_keep_above(win_id, on):
    """Setzt _NET_WM_STATE_ABOVE per EWMH ohne Fenster-Flackern (X11 / XWayland)."""
    if os.environ.get("WAYLAND_DISPLAY") or not os.environ.get("DISPLAY") or not win_id:
        return False
    try:
        from Xlib import display, X, protocol
        d = display.Display()
        try:
            root = d.screen().root
            win = d.create_resource_object("window", int(win_id))
            net_state = d.intern_atom("_NET_WM_STATE")
            above = d.intern_atom("_NET_WM_STATE_ABOVE")
            ev = protocol.event.ClientMessage(
                window=win, client_type=net_state,
                data=(32, [1 if on else 0, above, 0, 1, 0])
            )
            root.send_event(ev, event_mask=X.SubstructureRedirectMask | X.SubstructureNotifyMask)
            d.flush()
            return True
        finally:
            d.close()
    except Exception:
        return False

# ---------------------------------------------------------------- Befehle von aussen (Tastenkürzel unter Wayland)
def send_command(cmd):
    s = None
    try:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.settimeout(2); s.connect(SOCK); s.sendall(cmd.encode()); return True
    except Exception: return False
    finally:
        if s is not None:
            try: s.close()
            except Exception: pass

def serve_commands(handler):
    stop_ev = threading.Event()
    srv = None
    try:
        if os.path.lexists(SOCK): os.remove(SOCK)
        old_u = os.umask(0o177)
        try:
            srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            srv.bind(SOCK)
            os.chmod(SOCK, 0o600)
            srv.listen(4)
            srv.settimeout(0.5)
        finally:
            os.umask(old_u)
    except Exception:
        if srv is not None:
            try: srv.close()
            except Exception: pass
        return lambda: None
    def _handle_client(c):
        try:
            c.settimeout(2.0)
            data = c.recv(64).decode(errors="ignore").strip()
            if data: handler(data)
        except Exception:
            pass
        finally:
            try: c.close()
            except Exception: pass
    def loop():
        while not stop_ev.is_set():
            try:
                c, _ = srv.accept()
                threading.Thread(target=_handle_client, args=(c,), daemon=True).start()
            except TimeoutError:
                continue
            except OSError:
                if stop_ev.is_set(): break
                time.sleep(.2)
            except Exception:
                time.sleep(.2)
    threading.Thread(target=loop, daemon=True).start()
    def stop():
        stop_ev.set()
        try: srv.close()
        except Exception: pass
        try:
            if os.path.lexists(SOCK): os.remove(SOCK)
        except Exception: pass
    return stop

# ---------------------------------------------------------------- Kern: scannen und senden
PENDING_FILE = os.path.join(CONF_DIR, "pending.json")

class Scanner:
    def __init__(self, conf, ui):
        self.c, self.ui = conf, ui
        self.running = False; self.busy = False; self.last_print = None; self.next_ping = 0; self.backlog = []
        # Scans, die warten, weil die Website nicht offen ist. Gehen raus, sobald sie offen ist (persistent gespeichert).
        self.pending = self._load_pending(); self.flushing = False; self.next_web = 0; self.web_seen = 0.0; self._rate_until = 0.0
        self.hot = Hotkeys(lambda: self.trigger("scan"), lambda: self.trigger("toggle"),
                           on_ovl=lambda: self.trigger("overlay"), on_lock=lambda: self.trigger("lock"),
                           on_peek=self._on_xlib_peek)
        self.portal = PortalHotkeys(lambda: self.trigger("scan"), lambda: self.trigger("toggle"), lambda m: self.ui.log(m),
                                    on_ovl=lambda: self.trigger("overlay"), on_lock=lambda: self.trigger("lock"),
                                    on_peek=lambda on: self.ui.event("peek", bool(on)))
        self._last_trig = {}; self.portal_keys = None
        self._scan_lock = threading.Lock()
        self._state_lock = threading.Lock()
        self._pending_lock = threading.Lock()
        self._trig_lock = threading.Lock()
        self._wake = threading.Event()
        threading.Thread(target=self.loop, daemon=True).start()

    def _on_xlib_peek(self, on):
        if self.portal.ok and self.portal.bound.get("peek"):
            return
        self.ui.event("peek", bool(on))

    def _load_pending(self):
        try:
            if os.path.isfile(PENDING_FILE):
                with open(PENDING_FILE, "r", encoding="utf-8") as f:
                    d = json.load(f)
                if isinstance(d, list):
                    return [x for x in d if isinstance(x, dict)][-40:]
        except Exception:
            pass
        return []

    def _save_pending_locked(self):
        try:
            os.makedirs(CONF_DIR, mode=0o700, exist_ok=True)
            if not self.pending:
                if os.path.exists(PENDING_FILE):
                    os.remove(PENDING_FILE)
                return
            fd, tmp = tempfile.mkstemp(prefix=".pending-", suffix=".tmp", dir=CONF_DIR)
            try:
                os.chmod(tmp, 0o600)
                with os.fdopen(fd, "w", encoding="utf-8") as f:
                    json.dump(self.pending[-40:], f)
                    f.flush()
                os.replace(tmp, PENDING_FILE)
            except Exception:
                try: os.remove(tmp)
                except Exception: pass
        except Exception:
            pass

    def trigger(self, what):
        if getattr(self.ui, "recording", None):
            return
        with self._trig_lock:
            if time.time() - self._last_trig.get(what, 0) < .5: return
            self._last_trig[what] = time.time()
        if what == "scan": threading.Thread(target=self.scan, args=(False,), daemon=True).start()
        elif what == "show": self.ui.event("show", None)
        elif what == "overlay": self.ui.event("cmd", "overlay")
        elif what == "lock": self.ui.event("cmd", "overlay-lock")

    def start(self):
        with self._state_lock:
            if self.running: return True
            url = str(self.c.get("url") or "").strip().rstrip("/")
            if not re.match(r"^https?://[^/]+", url): self.ui.state(T("bad_url"), "bad"); return False
            if not CODE_RE.match(str(self.c.get("code") or "")): self.ui.state(T("bad_code"), "bad"); return False
            if not tesseract_ok() and not paddle_available(): self.ui.state(T("no_tess"), "bad"); return False
            self.running = True; self.next_ping = 0
            self._wake.set()
            self.ui.event("running", True)
            # Nur scan_key gegen das Tastaturlayout prüfen (auto_key wird unter Linux nicht genutzt!)
            if not key_on_layout(self.c["scan_key"]):
                self.c["scan_key"] = FALLBACK_KEYS[0]
                self.ui.event("keys", None); self.ui.log(T("keys_swapped", k=pretty_key(FALLBACK_KEYS[0])))
            wayland = bool(os.environ.get("WAYLAND_DISPLAY"))
            ovl_k = self.c.get("ovl_key") or "<ctrl>+<alt>+o"
            lock_k = self.c.get("lock_key") or "<ctrl>+<alt>+l"
            peek_k = self.c.get("peek_key") or "<f8>"
            keys = (self.c["scan_key"], "", ovl_k, lock_k, peek_k)
            pt = wayland and (self.portal.ok and self.portal_keys == keys or self.portal.start(*keys))
            self.portal_keys = keys if pt else None
            hk = self.hot.start(*keys)
            if pt:
                self.ui.log(T("started")); self.ui.log(T("hk_portal_wait"))
                if hk: self.ui.log(T("hk_game") + " " + pretty_key(self.c["scan_key"]))
            else:
                self.ui.log(T("started") + ("" if not hk else ", " + T("hk_x11") + " " + pretty_key(self.c["scan_key"])))
                if not hk or wayland: self.ui.log(T("hk_none") + f"  {APP} --scan")
            def load():
                p = paddle()
                self.ui.event("engine", None)
                self.ui.log(T("engine_paddle") if p else T("engine_tess") + (f" ({_paddle_err})" if _paddle_err else ""))
            threading.Thread(target=load, daemon=True).start()
            self.show_running()
            if self.c["sounds"]: play("on")
            return True

    def stop(self):
        with self._state_lock:
            self.running = False; self.hot.stop(); self.portal.stop(); self.portal_keys = None
        self.ui.event("running", False)
        self.ui.state(T("stopped"), "muted"); self.ui.log(T("stopped"))
        if self.c["sounds"]: play("off")

    def show_running(self):
        with self._pending_lock:
            n_p = len(self.pending)
        if n_p: self.ui.state(T("q_title1") if n_p == 1 else T("q_title", n=n_p), "warn"); return
        self.ui.state(T("running_hot"), "good")

    def mark_web_seen(self):
        now = time.time()
        self.web_seen = now
        with self._pending_lock:
            if self.pending and now >= self._rate_until:
                self.next_web = 0
                self._wake.set()

    def loop(self):
        while True:
            now = time.time()
            with self._pending_lock:
                has_p = bool(self.pending)
                is_fl = self.flushing
                if has_p and not is_fl and now >= self.next_web:
                    self.next_web = now + 10.0; self.flushing = True
                    do_flush = True
                else:
                    do_flush = False
                rem_web = max(1.0, self.next_web - now) if has_p else 0.0
            if do_flush:
                threading.Thread(target=self.flush, daemon=True).start()
            if self.running and not has_p and now >= self.next_ping:
                self.next_ping = now + 60
                threading.Thread(target=self.ping, daemon=True).start()
            paddle_maybe_unload()
            wait_s = min(60.0, rem_web) if has_p else (60.0 if self.running else 180.0)
            self._wake.wait(timeout=wait_s)
            self._wake.clear()

    def ping(self):
        """Meldet sich beim Server und sagt, ob die Website mit diesem Code gerade offen ist."""
        try:
            status, raw = post(self.c["url"] + "/api/pair/ping", {"pair": self.c["code"], "ver": VERSION}, 10)
            if status == 429:
                now = time.time()
                with self._pending_lock:
                    self._rate_until = now + 60.0
                    self.next_web = max(self.next_web, now + 60.0)
                self.ui.log(T("rate_wait"))
                return False
            if status == 404:
                self.ui.event("ovl_pair_err", True)
                return False
            if status == 200:
                self.ui.event("ovl_pair_err", False)
                ok = bool(json.loads(raw).get("web"))
                if ok: self.mark_web_seen()
                return ok
            return False
        except Exception: return False

    def enqueue(self, body):
        body["auto"] = False
        with self._pending_lock:
            self.pending.append(body); del self.pending[:-40]
            self._save_pending_locked()
            n = len(self.pending)
        self._wake.set()
        self.ui.log(T("q_log", n=n))
        if self.c["sounds"]: play("queued")
        if self.c["notify"]: notify(T("q_notify"))
        self.ui.event("queue", n); self.show_running(); self.ui.event("popup", None)

    def flush(self):
        try:
            with self._pending_lock:
                has_p = bool(self.pending)
            if not has_p: return
            if (time.time() - self.web_seen >= 12.0) and not self.ping(): return
            sent = 0
            while True:
                with self._pending_lock:
                    if not self.pending: break
                    body = self.pending[0]
                    cur_code = str(self.c.get("code") or "")
                    if cur_code and body.get("pair") != cur_code:
                        body["pair"] = cur_code
                        self._save_pending_locked()
                try:
                    status, raw = post(self.c["url"] + "/api/pair/scan", body)
                    if status == 429:
                        now = time.time()
                        with self._pending_lock:
                            self._rate_until = now + 60.0
                            self.next_web = max(self.next_web, now + 60.0)
                        self.ui.log(T("rate_wait"))
                        break
                    if status in (401, 403, 404):
                        if status == 404:
                            self.ui.event("ovl_pair_err", True)
                        break
                    if status >= 500: break
                except Exception: break
                with self._pending_lock:
                    if self.pending and self.pending[0] is body:
                        self.pending.pop(0)
                    elif body in self.pending:
                        self.pending.remove(body)
                    self._save_pending_locked()
                if 200 <= status < 300:
                    sent += 1
                    self.ui.event("ovl_pair_err", False)
                    try:
                        if json.loads(raw).get("web"): self.web_seen = time.time()
                    except Exception: pass
                elif 400 <= status < 500:
                    self.ui.log(f"Queue-Scan verworfen (HTTP {status})")
            if sent:
                self.ui.log(T("q_sent", n=sent))
                if self.c["sounds"]: play("ok")
                if self.c["notify"]: notify(T("q_sent", n=sent))
            with self._pending_lock:
                rem = len(self.pending)
            self.ui.event("queue", rem)
            if self.running: self.show_running()
            elif not rem: self.ui.state(T("stopped"), "muted")
        finally:
            with self._pending_lock:
                self.flushing = False

    def _sc_active(self):
        """Schneller 0-CPU-Check fuer Auto-Modus: laeuft StarCitizen.exe (via /proc/comm + 4KB cmdline)?"""
        now = time.time()
        last = getattr(self, "_sc_chk", None)
        if last and now - last[0] < 4.0:
            return last[1]
        ok = True
        try:
            sc_running = False
            for pid in os.listdir("/proc"):
                if not pid.isdigit(): continue
                try:
                    with open(f"/proc/{pid}/comm", "rb") as f:
                        comm = f.read(64).strip().lower()
                    if comm == b"starcitizen.exe":
                        sc_running = True; break
                    with open(f"/proc/{pid}/cmdline", "rb") as f:
                        cmd = f.read(4096).lower()
                    if b"starcitizen.exe" in cmd:
                        sc_running = True; break
                except OSError:
                    continue
            if not sc_running:
                ok = False
            elif not os.environ.get("WAYLAND_DISPLAY") and shutil.which("xdotool"):
                r = subprocess.run(["xdotool", "getactivewindow", "getwindowname"], capture_output=True, text=True, timeout=0.4)
                title = (r.stdout or "").strip()
                if title and not title.lower().startswith("star citizen"):
                    ok = False
        except Exception:
            ok = True
        self._sc_chk = (now, ok)
        return ok

    def scan(self, auto, pre=None):
        if auto and pre is None and not self._sc_active():
            return
        if not auto and not self.running:
            if not self.start(): return
        with self._scan_lock:
            if self.busy:
                if auto or len(self.backlog) >= 6:
                    if pre is not None:
                        try: pre.close()
                        except Exception: pass
                    return
                if pre is not None:
                    self.backlog.append(pre); n_bl = len(self.backlog)
                    self.ui.log(T("held", n=n_bl))
                    return
                is_backlog = True
            else:
                self.busy = True
                is_backlog = False
        if is_backlog:
            try: im, how = screenshot(self.c.get("shot", "auto"), self.c.get("screen", "auto"))
            except Exception as e: self.ui.log(str(e)); return
            if self.c["sounds"]: play("shot")
            take_direct = False
            dropped = False
            with self._scan_lock:
                if not self.busy:
                    self.busy = True; take_direct = True
                elif len(self.backlog) >= 6:
                    dropped = True
                else:
                    self.backlog.append(im); n_bl = len(self.backlog)
            if dropped:
                try: im.close()
                except Exception: pass
                return
            if not take_direct:
                self.ui.log(T("held", n=n_bl))
                return
            pre = im; auto = False
        # Backlog in genau EINEM Worker-Thread abarbeiten ohne self.busy dazwischen freizugeben (0 parallele OCR-Races!)
        cur_auto, cur_pre = auto, pre
        try:
            while True:
                self._scan_one(cur_auto, cur_pre)
                with self._scan_lock:
                    if self.backlog:
                        cur_pre = self.backlog.pop(0); cur_auto = False
                    else:
                        self.busy = False
                        break
        except Exception:
            with self._scan_lock:
                for rem_im in self.backlog:
                    try: rem_im.close()
                    except Exception: pass
                self.backlog.clear()
                self.busy = False
            raise

    def _scan_one(self, auto, pre=None):
        im = None; shots = []
        try:
            if pre is not None: im = pre
            else:
                try: im, how = screenshot(self.c.get("shot", "auto"), self.c.get("screen", "auto"))
                except Exception as e:
                    self.ui.log(str(e))
                    if not auto: self.ui.state(T("no_shot"), "bad"); play("err") if self.c["sounds"] else None
                    return
            if auto:
                fp = fingerprint(im)
                if fp == self.last_print: return
                self.last_print = fp
            else:
                self.ui.state(T("reading"), "warn")
            shots = [im]
            for _ in range(0 if paddle_available() or pre is not None else (1 if auto else 2)):
                time.sleep(.35)
                try: shots.append(screenshot(self.c.get("shot", "auto"), self.c.get("screen", "auto"))[0])
                except Exception: break
            if not auto and pre is None and self.c["sounds"]: play("shot")
            # Black-frame & HDR-to-SDR OCR protection
            prep_im, hdr_st = _prepare_ocr_image(shots[0])
            if hdr_st == "black":
                if not auto:
                    self.ui.log(T("hdr_black")); self.ui.state(T("hdr_black"), "bad")
                    if self.c["sounds"]: play("hdr_warn")
                return
            if hdr_st == "hdr" and prep_im is not None:
                shots[0] = prep_im
                if not auto: self.ui.log(T("hdr_norm"))
            try:
                ocr = None
                p = paddle()
                self.ui.event("engine", None)
                if p:
                    try: ocr = p.read(shots[0])
                    except Exception as e: self.ui.log(T("paddle_fail") + f" {e}")
                if not ocr or not any(ps["lines"] for ps in ocr["passes"]):
                    if tesseract_ok(): ocr = run_ocr(shots, quick=auto)
                    elif not ocr: ocr = {"ok": True, "engine": "paddle", "passes": []}
            except Exception as e:
                self.ui.log(T("ocr_fail") + f" ({e})")
                if not auto: self.ui.state(T("ocr_fail"), "bad")
                return
            if auto:
                txt = " ".join(l["t"] for ps in (ocr.get("passes") or []) for l in ps.get("lines") or [])
                if not TERMINAL_WORDS.search(txt): forget_monitor(); return
            body = {"pair": self.c["code"], "ver": VERSION, "lang": LANG, "auto": auto, "ocr": ocr, "image": jpeg64(im), "time": int(time.time() * 1000)}
            with self._pending_lock:
                has_p = bool(self.pending)
            if has_p or (time.time() - self.web_seen > 60 and not self.ping()):
                if not auto:
                    self.enqueue(body)
                return
            try:
                status, raw = post(self.c["url"] + "/api/pair/scan", body)
            except Exception as e:
                self.ui.log(T("send_fail") + f" ({e})")
                if not auto:
                    self.enqueue(body)
                return
            if status == 429:
                now = time.time()
                with self._pending_lock:
                    self._rate_until = now + 60.0
                    self.next_web = max(self.next_web, now + 60.0)
                self.ui.log(T("rate_wait"))
                if not auto:
                    self.enqueue(body)
                return
            if status >= 500:
                if not auto:
                    self.enqueue(body)
                return
            if status == 404:
                self.ui.event("ovl_pair_err", True)
            elif 200 <= status < 300:
                self.ui.event("ovl_pair_err", False)
            try: r = json.loads(raw)
            except Exception: r = {}
            if r.get("web"): self.mark_web_seen()
            rows = int(r.get("rows") or 0)
            if rows > 0:
                st_raw = (r.get("station") or "").split(" > ")[-1].strip()
                st_sfx = f" · {st_raw}" if st_raw else ""
                self.ui.log(T("sent_ok", n=rows, st=st_sfx))
                self.show_running(); self.ui.event("last", (rows, st_raw))
                if self.c["sounds"]: play("ok")
                if self.c["notify"]: notify(T("sent_look", n=rows, st=st_sfx))
            elif not auto:
                forget_monitor()
                n = r.get("error") or r.get("note") or (f"HTTP {status}" if status >= 400 else T("no_term"))
                self.ui.log(n); self.ui.state(n, "warn")
                if self.c["sounds"]: play("err")
        finally:
            for s_im in shots:
                try: s_im.close()
                except Exception: pass
            if im is not None and im not in shots:
                try: im.close()
                except Exception: pass

# ---------------------------------------------------------------- Star Citizen 5.0 Live-Telemetrie (127.0.0.1:2942, h2c gRPC)
# RFC 7541 Appendix B Huffman codes (symbol -> (code, bit_len)) built into a decode trie
_HUFF_SPEC = [
    (0x1ff8,13),(0x7fffd8,23),(0xfffffe2,28),(0xfffffe3,28),(0xfffffe4,28),(0xfffffe5,28),(0xfffffe6,28),(0xfffffe7,28),
    (0xfffffe8,28),(0xffffea,24),(0x3ffffffc,30),(0xfffffe9,28),(0xfffffea,28),(0x3ffffffd,30),(0xfffffeb,28),(0xfffffec,28),
    (0xfffffed,28),(0xfffffee,28),(0xfffffef,28),(0xffffff0,28),(0xffffff1,28),(0xffffff2,28),(0x3ffffffe,30),(0xffffff3,28),
    (0xffffff4,28),(0xffffff5,28),(0xffffff6,28),(0xffffff7,28),(0xffffff8,28),(0xffffff9,28),(0xffffffa,28),(0xffffffb,28),
    (0x14,6),(0x3f8,10),(0x3f9,10),(0xffa,12),(0x1ff9,13),(0x15,6),(0xf8,8),(0x7fa,11),
    (0x3fa,10),(0x3fb,10),(0xf9,8),(0x7fb,11),(0xfa,8),(0x16,6),(0x17,6),(0x18,6),
    (0x0,5),(0x1,5),(0x2,5),(0x19,6),(0x1a,6),(0x1b,6),(0x1c,6),(0x1d,6),
    (0x1e,6),(0x1f,6),(0x5c,7),(0xfb,8),(0x7ffc,15),(0x20,6),(0xffb,12),(0x3fc,10),
    (0x1ffa,13),(0x21,6),(0x5d,7),(0x5e,7),(0x5f,7),(0x60,7),(0x61,7),(0x62,7),
    (0x63,7),(0x64,7),(0x65,7),(0x66,7),(0x67,7),(0x68,7),(0x69,7),(0x6a,7),
    (0x6b,7),(0x6c,7),(0x6d,7),(0x6e,7),(0x6f,7),(0x70,7),(0x71,7),(0x72,7),
    (0xfc,8),(0x73,7),(0xfd,8),(0x1ffb,13),(0x7fff0,19),(0x1ffc,13),(0x3ffc,14),(0x22,6),
    (0x7ffd,15),(0x3,5),(0x23,6),(0x4,5),(0x24,6),(0x5,5),(0x25,6),(0x26,6),
    (0x27,6),(0x6,5),(0x74,7),(0x75,7),(0x28,6),(0x29,6),(0x2a,6),(0x7,5),
    (0x2b,6),(0x76,7),(0x2c,6),(0x8,5),(0x9,5),(0x2d,6),(0x77,7),(0x78,7),
    (0x79,7),(0x7a,7),(0x7b,7),(0x7ffe,15),(0x7fc,11),(0x3ffd,14),(0x1ffd,13),(0xffffffc,28),
]

def _build_huff_trie():
    root = {}
    for sym, (code, blen) in enumerate(_HUFF_SPEC):
        node = root
        for shift in range(blen - 1, -1, -1):
            bit = (code >> shift) & 1
            node = node.setdefault(bit, {})
        node["s"] = sym
    return root

_HUFF_TRIE = _build_huff_trie()

def _huff_decode(data):
    out = bytearray()
    node = _HUFF_TRIE
    for b in data:
        for shift in range(7, -1, -1):
            bit = (b >> shift) & 1
            node = node.get(bit)
            if node is None:
                return bytes(out)
            if "s" in node:
                out.append(node["s"])
                node = _HUFF_TRIE
    return bytes(out)

_STATIC_TABLE = {
    1: (":authority", ""), 2: (":method", "GET"), 3: (":method", "POST"), 4: (":path", "/"),
    5: (":path", "/index.html"), 6: (":scheme", "http"), 7: (":scheme", "https"), 8: (":status", "200"),
    9: (":status", "204"), 10: (":status", "206"), 11: (":status", "304"), 12: (":status", "400"),
    13: (":status", "404"), 14: (":status", "500"), 15: ("accept-charset", ""), 16: ("accept-encoding", "gzip, deflate"),
    17: ("accept-language", ""), 18: ("accept-ranges", ""), 19: ("accept", ""), 20: ("access-control-allow-origin", ""),
    21: ("age", ""), 22: ("allow", ""), 23: ("authorization", ""), 24: ("cache-control", ""),
    25: ("content-disposition", ""), 26: ("content-encoding", ""), 27: ("content-language", ""), 28: ("content-length", ""),
    29: ("content-location", ""), 30: ("content-range", ""), 31: ("content-type", ""), 32: ("cookie", ""),
    33: ("date", ""), 34: ("etag", ""), 35: ("expect", ""), 36: ("expires", ""),
    37: ("from", ""), 38: ("host", ""), 39: ("if-match", ""), 40: ("if-modified-since", ""),
    41: ("if-none-match", ""), 42: ("if-range", ""), 43: ("if-unmodified-since", ""), 44: ("last-modified", ""),
    45: ("link", ""), 46: ("location", ""), 47: ("max-forwards", ""), 48: ("proxy-authenticate", ""),
    49: ("proxy-authorization", ""), 50: ("range", ""), 51: ("referer", ""), 52: ("refresh", ""),
    53: ("retry-after", ""), 54: ("server", ""), 55: ("set-cookie", ""), 56: ("strict-transport-security", ""),
    57: ("transfer-encoding", ""), 58: ("user-agent", ""), 59: ("vary", ""), 60: ("via", ""),
    61: ("www-authenticate", ""),
}

def _hpack_int(val, prefix_bits, mask):
    max_p = (1 << prefix_bits) - 1
    if val < max_p:
        return bytes([mask | val])
    out = bytearray([mask | max_p])
    val -= max_p
    while val >= 128:
        out.append((val & 0x7F) | 0x80)
        val >>= 7
    out.append(val)
    return bytes(out)

def _hpack_str(s):
    raw = s.encode("ascii") if isinstance(s, str) else s
    return _hpack_int(len(raw), 7, 0x00) + raw

def _encode_grpc_headers(authority, path, passphrase):
    buf = bytearray()
    buf.append(0x83)                                  # :method = POST
    buf.append(0x86)                                  # :scheme = http
    buf += _hpack_int(4, 4, 0x00) + _hpack_str(path)  # :path
    buf += _hpack_int(1, 4, 0x00) + _hpack_str(authority)  # :authority
    buf += _hpack_int(31, 4, 0x00) + _hpack_str("application/grpc")
    buf += b"\x00" + _hpack_str("te") + _hpack_str("trailers")
    buf += b"\x00" + _hpack_str("grpc-accept-encoding") + _hpack_str("identity,gzip")
    if passphrase:
        # Never-indexed literal for sensitive authorization header
        buf += _hpack_int(23, 4, 0x10) + _hpack_str("Bearer " + passphrase)
    return bytes(buf)

def _read_hpack_int(data, pos, prefix_bits):
    max_p = (1 << prefix_bits) - 1
    val = data[pos] & max_p
    pos += 1
    if val < max_p:
        return val, pos
    m = 0
    while pos < len(data):
        b = data[pos]; pos += 1
        val += (b & 0x7F) << m
        if not (b & 0x80):
            break
        m += 7
    return val, pos

def _read_hpack_str(data, pos):
    if pos >= len(data):
        return "", pos
    huff = bool(data[pos] & 0x80)
    ln, pos = _read_hpack_int(data, pos, 7)
    raw = data[pos:pos + ln]
    pos += ln
    if huff:
        raw = _huff_decode(raw)
    return raw.decode("utf-8", "replace"), pos

def _decode_headers_block(data, dyn_state):
    dyn_table = dyn_state["entries"]
    headers = {}
    pos = 0
    n = len(data)
    def lookup(idx):
        if idx in _STATIC_TABLE:
            return _STATIC_TABLE[idx]
        di = idx - 62
        if 0 <= di < len(dyn_table):
            return dyn_table[di]
        return ("", "")
    def evict():
        while dyn_state["size"] > dyn_state["max"] and dyn_table:
            ek, ev = dyn_table.pop()
            dyn_state["size"] -= len(ek.encode("utf-8")) + len(ev.encode("utf-8")) + 32
    while pos < n:
        b = data[pos]
        if b & 0x80:
            idx, pos = _read_hpack_int(data, pos, 7)
            k, v = lookup(idx)
            if k: headers[k.lower()] = v
        elif b & 0x40:
            idx, pos = _read_hpack_int(data, pos, 6)
            k = lookup(idx)[0] if idx else ""
            if not idx:
                k, pos = _read_hpack_str(data, pos)
            v, pos = _read_hpack_str(data, pos)
            esz = len(k.encode("utf-8")) + len(v.encode("utf-8")) + 32
            if esz <= dyn_state["max"]:
                dyn_table.insert(0, (k, v))
                dyn_state["size"] += esz
                evict()
            else:
                dyn_table.clear()
                dyn_state["size"] = 0
            if k: headers[k.lower()] = v
        elif b & 0x20:
            new_max, pos = _read_hpack_int(data, pos, 5)
            dyn_state["max"] = min(new_max, 4096)
            evict()
        else:
            idx, pos = _read_hpack_int(data, pos, 4)
            k = lookup(idx)[0] if idx else ""
            if not idx:
                k, pos = _read_hpack_str(data, pos)
            v, pos = _read_hpack_str(data, pos)
            if k: headers[k.lower()] = v
    return headers

# ---------------------------------------------------------------- Protobuf wire decoder
def _pb_varint(buf, pos):
    res = 0
    shift = 0
    n = len(buf)
    while pos < n:
        b = buf[pos]; pos += 1
        res |= (b & 0x7F) << shift
        if not (b & 0x80):
            return res, pos
        shift += 7
        if shift > 63:
            raise ValueError("varint overflow")
    raise ValueError("truncated varint")

def _pb_fields(buf):
    pos = 0
    n = len(buf)
    while pos < n:
        try:
            tag, pos = _pb_varint(buf, pos)
        except ValueError:
            break
        fn = tag >> 3
        wt = tag & 7
        if wt == 0:
            try:
                val, pos = _pb_varint(buf, pos)
            except ValueError:
                break
            yield fn, wt, val
        elif wt == 1:
            if pos + 8 > n: break
            yield fn, wt, buf[pos:pos + 8]
            pos += 8
        elif wt == 2:
            try:
                ln, pos = _pb_varint(buf, pos)
            except ValueError:
                break
            if pos + ln > n: break
            yield fn, wt, buf[pos:pos + ln]
            pos += ln
        elif wt == 5:
            if pos + 4 > n: break
            yield fn, wt, buf[pos:pos + 4]
            pos += 4
        else:
            break

def _pb_f32(raw):
    v = struct.unpack("<f", raw)[0]
    return v if math.isfinite(v) else 0.0

def _pb_f64(raw):
    v = struct.unpack("<d", raw)[0]
    return v if math.isfinite(v) else 0.0

def _pb_i64(v):
    v &= 0xFFFFFFFFFFFFFFFF
    return v - (1 << 64) if v >= (1 << 63) else v

def _pb_str(raw):
    return raw.decode("utf-8", "replace")

def _dec_loc_name(buf):
    lid = ""
    disp = ""
    for fn, wt, val in _pb_fields(buf):
        if fn == 1 and wt == 2: lid = _pb_str(val)
        elif fn == 2 and wt == 2: disp = _pb_str(val)
    return disp or lid

def _dec_contract_details(buf):
    out = {"id": "", "title": "", "giver": "", "obj": "", "objs": [], "done": 0, "total": 0, "ends_ms": None}
    for fn, wt, val in _pb_fields(buf):
        if fn == 1 and wt == 2: out["id"] = _pb_str(val)
        elif fn == 2 and wt == 2: out["title"] = _pb_str(val)
        elif fn == 3 and wt == 2: out["giver"] = _pb_str(val)
        elif fn == 4 and wt == 2:
            otxt = ""
            for ofn, owt, oval in _pb_fields(val):
                if ofn == 1 and owt == 2: otxt = _pb_str(oval).strip()
            if otxt:
                out["objs"].append(otxt)
                if not out["obj"]:
                    out["obj"] = otxt
        elif fn == 5 and wt == 0: out["done"] = int(val)
        elif fn == 6 and wt == 0: out["total"] = int(val)
        elif fn == 7 and wt == 0: out["ends_ms"] = _pb_i64(val)
    return out

def _dec_avail_active(buf):
    act = False
    for fn, wt, val in _pb_fields(buf):
        if fn == 2 and wt == 0: act = bool(val)
    return act

def _dec_gauge_pct(buf):
    cur, mx = None, None
    for fn, wt, val in _pb_fields(buf):
        if fn == 1 and wt == 5: cur = _pb_f32(val)
        elif fn == 2 and wt == 5: mx = _pb_f32(val)
    if cur is None and mx is not None and mx > 0:
        cur = 0.0
    if cur is None: return None
    if mx and mx > 0: return max(0.0, min(100.0, (cur / mx) * 100.0))
    return max(0.0, min(100.0, cur * 100.0 if cur <= 1.05 else cur))

def decode_telemetry_frame(raw):
    """Decode sc.game.telemetry.v1.TelemetryStreamResponse into a clean Python dict (full SC 5.0 types.proto)."""
    f = {
        "seq": 0, "game_state": 0, "menu_open": False, "game_mode": "",
        "fps": None, "server_fps": None, "server_hitches": None,
        "ping_ms": None, "loss_pct": None, "shard_name": "", "has_debug": False,
        "has_vehicle": False, "ship": "", "ship_class": "", "ship_man": "", "ship_type": 0,
        "doors_open": None, "doors_locked": None,
        "ann_prox": 0, "ann_hit": 0, "ann_misl": 0, "health": None, "shield": None, "shield_faces": [],
        "master_mode": 0, "engines_on": None, "shields_on": None, "weapons_on": None,
        "is_landed": None, "gear_state": 0, "vtol": None, "cruise": None,
        "speed_ms": None, "h2_fuel": None, "qt_fuel": None, "boost_pct": None,
        "alt_m": None, "radar_alt_m": None, "vsi": None, "atmo": 0.0, "heading": None,
        "qt_state": 0, "qt_spool": 0.0, "qt_calib": 0.0,
        "qt_dest": "", "qt_eta": None, "qt_dist_m": None,
        "decoy": None, "noise": None, "events": [],
        "has_actor": False, "locomotion": 0, "crew_role": 0, "op_mode": 0,
        "o2_pct": None, "grav": None, "ext_temp": None, "rad_rate": None, "breathable": None,
        "uec": None, "crime_stat": 0,
        "loc_path": [], "jurisdiction": "", "armistice": False,
        "has_contract": False, "contract_rev": 0, "contract_details": None,
    }
    for fn, wt, val in _pb_fields(raw):
        if fn == 1 and wt == 2:
            for hfn, hwt, hval in _pb_fields(val):
                if hfn == 1 and hwt == 0: f["seq"] = int(hval)
        elif fn == 3 and wt == 2:
            for vfn, vwt, vval in _pb_fields(val):
                if vfn == 2 and vwt == 2:
                    f["has_vehicle"] = True
                    for sfn, swt, sval in _pb_fields(vval):
                        if sfn == 1 and swt == 2: f["ship"] = _pb_str(sval)
                        elif sfn == 2 and swt == 2: f["ship_class"] = _pb_str(sval)
                        elif sfn == 3 and swt == 2: f["ship_man"] = _pb_str(sval)
                        elif sfn == 4 and swt == 0: f["ship_type"] = int(sval)
                        elif sfn == 6 and swt == 2:
                            for dfn, dwt, dval in _pb_fields(sval):
                                if dfn == 1 and dwt == 0: f["doors_open"] = (int(dval) == 1)
                                elif dfn == 2 and dwt == 0: f["doors_locked"] = (int(dval) == 2)
                        elif sfn == 7 and swt == 2:
                            for afn, awt, aval in _pb_fields(sval):
                                if afn == 8 and awt == 0: f["ann_prox"] = int(aval)
                                elif afn == 9 and awt == 0: f["ann_hit"] = int(aval)
                                elif afn == 10 and awt == 0: f["ann_misl"] = int(aval)
                        elif sfn == 8 and swt == 2:
                            if f["is_landed"] is None:
                                f["is_landed"] = False
                            for ffn, fwt, fval in _pb_fields(sval):
                                if ffn == 1 and fwt == 2:
                                    for stfn, stwt, stval in _pb_fields(fval):
                                        if stfn == 1 and stwt == 0: f["is_landed"] = bool(stval)
                                        elif stfn == 2 and stwt == 0: f["gear_state"] = int(stval)
                                        elif stfn == 3 and stwt == 0 and stval: f["vtol"] = (int(stval) in (2, 3))
                                elif ffn == 2 and fwt == 2:
                                    for setfn, setwt, setval in _pb_fields(fval):
                                        if setfn == 5 and setwt == 2: f["cruise"] = _dec_avail_active(setval)
                                elif ffn == 3 and fwt == 2:
                                    if f["speed_ms"] is None: f["speed_ms"] = 0.0
                                    if f["h2_fuel"] is None: f["h2_fuel"] = 0.0
                                    if f["qt_fuel"] is None: f["qt_fuel"] = 0.0
                                    if f["alt_m"] is None: f["alt_m"] = 0.0
                                    for ifn, iwt, ival in _pb_fields(fval):
                                        if ifn == 1 and iwt == 5: f["speed_ms"] = max(0.0, _pb_f32(ival))
                                        elif ifn == 2 and iwt == 5: f["h2_fuel"] = max(0.0, min(1.0, _pb_f32(ival)))
                                        elif ifn == 3 and iwt == 5: f["qt_fuel"] = max(0.0, min(1.0, _pb_f32(ival)))
                                        elif ifn == 5 and iwt == 2:
                                            for bfn, bwt, bval in _pb_fields(ival):
                                                if bfn == 3 and bwt == 5:
                                                    bv = _pb_f32(bval)
                                                    f["boost_pct"] = round(max(0.0, min(100.0, bv * 100.0 if bv <= 1.05 else bv)))
                                        elif ifn == 6 and iwt == 5: f["alt_m"] = _pb_f32(ival)
                                        elif ifn == 7 and iwt == 5: f["radar_alt_m"] = _pb_f32(ival)
                                        elif ifn == 8 and iwt == 5: f["vsi"] = _pb_f32(ival)
                                        elif ifn == 9 and iwt == 5: f["atmo"] = max(0.0, _pb_f32(ival))
                                        elif ifn == 10 and iwt == 5: f["heading"] = _pb_f32(ival)
                        elif sfn == 9 and swt == 2:
                            # SC 5.0 VehiclePowerState: uint32 Pips (2=thrusters, 3=weapons, 8=shield_emitter, 9=shield_gen)
                            f["engines_on"] = False; f["weapons_on"] = False; f["shields_on"] = False
                            for pfn, pwt, pval in _pb_fields(sval):
                                if pwt == 0:
                                    if pfn == 2: f["engines_on"] = bool(pval)
                                    elif pfn == 3: f["weapons_on"] = bool(pval)
                                    elif pfn in (8, 9) and pval: f["shields_on"] = True
                                elif pwt == 2:
                                    if pfn == 2: f["engines_on"] = _dec_avail_active(pval)
                                    elif pfn == 3: f["shields_on"] = _dec_avail_active(pval)
                                    elif pfn == 4: f["weapons_on"] = _dec_avail_active(pval)
                        elif sfn == 10 and swt == 2:
                            if f["shield"] is None:
                                f["shield"] = 0.0
                            for shfn, shwt, shval in _pb_fields(sval):
                                if shfn == 1 and shwt == 5: f["shield"] = max(0.0, min(1.0, _pb_f32(shval)))
                                elif shfn == 2 and shwt == 5:
                                    f["shield_faces"].append(max(0.0, min(1.0, _pb_f32(shval))))
                                elif shfn == 2 and shwt == 2:
                                    for off in range(0, len(shval) - 3, 4):
                                        f["shield_faces"].append(max(0.0, min(1.0, _pb_f32(shval[off:off + 4]))))
                        elif sfn == 11 and swt == 5:
                            f["health"] = max(0.0, min(1.0, _pb_f32(sval)))
                        elif sfn == 12 and swt == 2:
                            for mfn, mwt, mval in _pb_fields(sval):
                                if mfn == 1 and mwt == 0: f["master_mode"] = int(mval)
                        elif sfn == 13 and swt == 2:
                            for qfn, qwt, qval in _pb_fields(sval):
                                if qfn == 1 and qwt == 0: f["qt_state"] = int(qval)
                                elif qfn == 2 and qwt == 5: f["qt_spool"] = max(0.0, min(1.0, _pb_f32(qval)))
                                elif qfn == 3 and qwt == 5: f["qt_calib"] = max(0.0, min(1.0, _pb_f32(qval)))
                                elif qfn == 4 and qwt == 2: f["qt_dest"] = _dec_loc_name(qval)
                                elif qfn == 5 and qwt == 5: f["qt_eta"] = max(0.0, _pb_f32(qval))
                                elif qfn == 6 and qwt == 1: f["qt_dist_m"] = max(0.0, _pb_f64(qval))
        elif fn == 4 and wt == 2:
            for wfn, wwt, wval in _pb_fields(val):
                if wfn == 5 and wwt == 2:
                    ct, amt = 0, 0
                    for cfn, cwt, cval in _pb_fields(wval):
                        if cfn == 1 and cwt == 0: ct = int(cval)
                        elif cfn == 2 and cwt == 0: amt = int(cval)
                    if ct == 1: f["decoy"] = amt
                    elif ct == 2: f["noise"] = amt
        elif fn == 6 and wt == 2:
            for afn, awt, aval in _pb_fields(val):
                if afn == 1 and awt == 2:
                    for vfn, vwt, vval in _pb_fields(aval):
                        if vfn == 2 and vwt == 2: f["o2_pct"] = _dec_gauge_pct(vval)
                        elif vfn == 7 and vwt == 5: f["grav"] = _pb_f32(vval)
                elif afn == 2 and awt == 2:
                    f["has_actor"] = True
                    for sfn, swt, sval in _pb_fields(aval):
                        if sfn == 1 and swt == 0: f["locomotion"] = int(sval)
                        elif sfn == 2 and swt == 0: f["crew_role"] = int(sval)
                        elif sfn == 4 and swt == 0: f["uec"] = _pb_i64(sval)
                        elif sfn == 5 and swt == 0: f["op_mode"] = int(sval)
                        elif sfn == 6 and swt == 2:
                            for lfn, lwt, lval in _pb_fields(sval):
                                if lfn == 1 and lwt == 2:
                                    nm = _dec_loc_name(lval)
                                    if nm: f["loc_path"].append(nm)
                                elif lfn == 2 and lwt == 2: f["jurisdiction"] = _dec_loc_name(lval)
                                elif lfn == 3 and lwt == 0: f["armistice"] = bool(lval)
                        elif sfn == 7 and swt == 2:
                            f["has_contract"] = True
                            for cfn, cwt, cval in _pb_fields(sval):
                                if cfn == 1 and cwt == 0: f["contract_rev"] = int(cval)
                                elif cfn == 2 and cwt == 2: f["contract_details"] = _dec_contract_details(cval)
                        elif sfn == 8 and swt == 0: f["crime_stat"] = int(sval)
                elif afn == 3 and awt == 2:
                    breath = False
                    has_temp = False
                    for envfn, envwt, envval in _pb_fields(aval):
                        if envfn == 1 and envwt == 5:
                            f["ext_temp"] = _pb_f32(envval)
                            has_temp = True
                        elif envfn == 2 and envwt == 5: f["rad_rate"] = _pb_f32(envval)
                        elif envfn == 3 and envwt == 0: breath = bool(envval)
                    if not has_temp and f["ext_temp"] is None:
                        f["ext_temp"] = 0.0
                    if breath or (f["ext_temp"] is not None and f["ext_temp"] > -265.0):
                        f["breathable"] = breath
        elif fn == 9 and wt == 2:
            for gfn, gwt, gval in _pb_fields(val):
                if gfn == 1 and gwt == 0: f["game_state"] = int(gval)
                elif gfn == 2 and gwt == 0: f["menu_open"] = bool(gval)
                elif gfn == 3 and gwt == 2: f["game_mode"] = _pb_str(gval)
                elif gfn == 5 and gwt == 2:
                    f["has_debug"] = True
                    for dfn, dwt, dval in _pb_fields(gval):
                        if dfn == 1 and dwt == 5: f["fps"] = _pb_f32(dval)
                        elif dfn == 7 and dwt == 2:
                            for nfn, nwt, nval in _pb_fields(dval):
                                if nfn == 1 and nwt == 5: f["ping_ms"] = _pb_f32(nval)
                                elif nfn == 2 and nwt == 5: f["loss_pct"] = _pb_f32(nval)
                        elif dfn == 8 and dwt == 2:
                            if f["server_fps"] is None: f["server_fps"] = 0.0
                            if f["server_hitches"] is None: f["server_hitches"] = 0
                            for svfn, svwt, svval in _pb_fields(dval):
                                if svfn == 1 and svwt == 5: f["server_fps"] = _pb_f32(svval)
                                elif svfn == 4 and svwt == 0: f["server_hitches"] = int(svval)
                        elif dfn == 11 and dwt == 2: f["shard_name"] = _pb_str(dval)
    return f

QT_STATE_NAMES = {0: "off", 1: "off", 2: "idle", 3: "aligning", 4: "traveling", 5: "cooldown"}
MASTER_MODE_NAMES = {1: "NAV", 2: "SCM", 3: "STEALTH"}

class ServerHealthTracker:
    """3-tier SC 5.0 30 Hz Server Meshing health evaluator with hysteresis & shard/QT grace-hold."""
    def __init__(self):
        self.reset()
    def reset(self):
        self._tier = ""
        self._cand = ""
        self._cand_dir = 0
        self._cand_since = 0.0
        self._shard = ""
        self._grace_until = 0.0
        self._hitch_samples = deque()  # (ts, total_hitches)
        self._prev_qt = 0
        self.has_debug = False
    def update(self, frame, now=None):
        now = time.monotonic() if now is None else now
        shard = frame.get("shard_name") or ""
        qt = frame.get("qt_state", 0)
        if (shard and self._shard and shard != self._shard) or (self._prev_qt == 4 and qt != 4):
            self._hitch_samples.clear()
            self._grace_until = now + 3.0
        if shard: self._shard = shard
        self._prev_qt = qt
        if not frame.get("has_debug") or frame.get("server_fps") is None:
            return self._tier if self.has_debug else ""
        self.has_debug = True
        if now < self._grace_until and self._tier:
            self._cand = self._tier; self._cand_dir = 0; self._cand_since = now
            return self._tier
        fps = float(frame.get("server_fps") or 0.0)
        loss = float(frame.get("loss_pct") or 0.0)
        hc = frame.get("server_hitches")
        hitch_10s = 0
        if hc is not None:
            hc_i = int(hc)
            if self._hitch_samples and hc_i < self._hitch_samples[-1][1]:
                self._hitch_samples.clear()
            while self._hitch_samples and (now - self._hitch_samples[0][0]) > 10.0:
                self._hitch_samples.popleft()
            if not self._hitch_samples or hc_i != self._hitch_samples[-1][1] or (now - self._hitch_samples[-1][0]) >= 0.5:
                self._hitch_samples.append((now, hc_i))
            if len(self._hitch_samples) >= 2:
                hitch_10s = max(0, self._hitch_samples[-1][1] - self._hitch_samples[0][1])
        # Classify instantaneous state (30 Hz meshing node thresholds)
        if fps < 8.0 or hitch_10s >= 5 or loss >= 3.0:
            raw = "red"
        elif fps < 15.0 or hitch_10s >= 2 or loss >= 1.0:
            raw = "amber"
        else:
            raw = "green"
        if not self._tier:
            self._tier = raw; self._cand = raw; self._cand_dir = 0; self._cand_since = now
            return self._tier
        rank = {"green": 0, "amber": 1, "red": 2}
        if raw == self._tier:
            self._cand = raw; self._cand_dir = 0; self._cand_since = now
            return self._tier
        # Recovery margin prevents oscillation right on threshold boundary (red -> amber fallback if green fails)
        if rank[raw] < rank[self._tier]:
            if raw == "green" and (fps < 16.5 or loss > 0.7 or hitch_10s > 0):
                if self._tier == "red":
                    raw = "amber"
                else:
                    self._cand = self._tier; self._cand_dir = 0; self._cand_since = now
                    return self._tier
            if raw == "amber" and (fps < 9.5 or loss > 2.5 or hitch_10s >= 4):
                self._cand = self._tier; self._cand_dir = 0; self._cand_since = now
                return self._tier
        direction = 1 if rank[raw] > rank[self._tier] else -1
        if direction != self._cand_dir:
            self._cand = raw; self._cand_dir = direction; self._cand_since = now
            return self._tier
        self._cand = raw
        need = 3.0 if direction > 0 else 10.0
        if now - self._cand_since >= need:
            self._tier = raw
            self._cand_dir = 0
            self._cand_since = now
        return self._tier

_SYS_GW_STRIP_RE = re.compile(r"\b(?:stanton|pyro|nyx)(?:\s*[-/]\s*(?:stanton|pyro|nyx))?\s+(?:gateway|jump\s*point)\b", re.I)
_SYS_NYX_RE = re.compile(r"\bnyx\b")

def _infer_system(loc_path, jurisdiction):
    # Root-Knoten im Hierarchie-Pfad gewinnt immer (z.B. Stanton System > Pyro Gateway = Stanton!)
    for seg in list(loc_path or []):
        s = str(seg or "").strip().lower()
        if not s or "gateway" in s or "jump point" in s or "jumppoint" in s:
            continue
        if "stanton" in s: return "Stanton"
        if "pyro" in s: return "Pyro"
        if _SYS_NYX_RE.search(s) or "levski" in s or "delamar" in s: return "Nyx"
    cleaned = _SYS_GW_STRIP_RE.sub(" ", " ".join(list(loc_path or []) + [jurisdiction or ""]).lower())
    if "stanton" in cleaned or any(k in cleaned for k in ("hurston", "crusader", "arccorp", "microtech")): return "Stanton"
    if "pyro" in cleaned: return "Pyro"
    if _SYS_NYX_RE.search(cleaned) or "levski" in cleaned or "delamar" in cleaned: return "Nyx"
    return ""

def _compute_phase(frame, prev_phase=""):
    gs = frame.get("game_state", 0)
    if gs != 3:
        return "loading"
    seated = bool(frame.get("has_vehicle")) and frame.get("locomotion") == 3
    if not seated:
        return "ground"
    op = frame.get("op_mode", 0)
    ship_type = frame.get("ship_type", 0)
    is_landed = frame.get("is_landed")
    if op == 7 and (is_landed is not True or ship_type in (2, 3, 4)):
        return "mining"
    if op == 11 and is_landed is not True:
        return "salvage"
    if ship_type in (2, 3, 4) or is_landed is True:
        return "ground"
    qt_code = frame.get("qt_state", 0)
    if qt_code in (3, 4):
        return "qt"
    atmo = frame.get("atmo") or 0.0
    alt_m = frame.get("alt_m")
    radar_m = frame.get("radar_alt_m")
    speed_ms = frame.get("speed_ms") or 0.0
    armistice = bool(frame.get("armistice"))
    # Schmitt-Hysterese verhindert atmo<->orbit Flackern an der 25 km Grenze
    if prev_phase == "atmo":
        in_atmo = atmo > 0.0005
        low_planet = (alt_m is not None and alt_m < 28000.0 and (radar_m is None or radar_m < 17000.0))
    else:
        in_atmo = atmo > 0.002
        low_planet = (alt_m is not None and alt_m < 25000.0 and (radar_m is None or radar_m < 15000.0))
    near_station_maneuver = armistice and speed_ms < 95.0 and (alt_m is None or alt_m < 8000.0)
    return "atmo" if (in_atmo or low_planet or near_station_maneuver) else "orbit"


def compute_flight_state(frame, contract_latch, session_start_uec, server_health="", prev_phase=""):
    """Derive clean flight phase, visibility flags, and display fields from a decoded frame."""
    gs = frame.get("game_state", 0)
    in_game = (gs == 3)
    in_menu = bool(frame.get("menu_open"))
    # Echtes Gefecht nur bei aktivem Treffer- oder Raketen-Alarm (op_mode 3/4/5 ist in SC 5.0 normaler SCM-Flug!)
    in_combat = (frame.get("ann_hit", 0) >= 3) or (frame.get("ann_misl", 0) >= 3)
    loc_path = frame.get("loc_path") or []
    loc = loc_path[-1] if loc_path else ""
    system = _infer_system(loc_path, frame.get("jurisdiction"))
    qt_code = frame.get("qt_state", 0)
    qt_name = QT_STATE_NAMES.get(qt_code, "off")
    is_landed = frame.get("is_landed")
    atmo = frame.get("atmo") or 0.0
    alt_m = frame.get("alt_m")
    radar_m = frame.get("radar_alt_m")
    speed_ms = frame.get("speed_ms") or 0.0
    armistice = bool(frame.get("armistice"))
    seated = bool(frame.get("has_vehicle")) and frame.get("locomotion") == 3
    crew_role = int(frame.get("crew_role", 0) or 0)
    is_pilot = bool(seated and crew_role in (0, 1))
    phase = _compute_phase(frame, prev_phase=prev_phase)

    uec = frame.get("uec")
    sess_profit = (uec - session_start_uec) if (uec is not None and session_start_uec is not None) else None
    mm_name = MASTER_MODE_NAMES.get(frame.get("master_mode", 0), "")

    return {
        "ts": time.time(),
        "seq": frame.get("seq", 0),
        "in_game": in_game,
        "in_menu": in_menu,
        "in_combat": in_combat,
        "in_ship": seated,
        "crew_role": crew_role,
        "is_pilot": is_pilot,
        "phase": phase,
        "ship": frame.get("ship") or "",
        "ship_class": frame.get("ship_class") or "",
        "system": system,
        "loc": loc,
        "loc_path": loc_path,
        "armistice": armistice,
        "landed": is_landed,
        "gear": frame.get("gear_state", 0),
        "vtol": frame.get("vtol"),
        "cruise": frame.get("cruise"),
        "engines_on": frame.get("engines_on"),
        "shields_on": frame.get("shields_on"),
        "weapons_on": frame.get("weapons_on"),
        "master_mode": mm_name,
        "prox_warn": frame.get("ann_prox", 0) >= 3,
        "hit": frame.get("ann_hit", 0) >= 3,
        "misl": frame.get("ann_misl", 0) >= 3,
        "doors_open": frame.get("doors_open"),
        "doors_locked": frame.get("doors_locked"),
        "speed_ms": speed_ms if seated else None,
        "alt_m": alt_m if seated else None,
        "radar_alt_m": radar_m if seated else None,
        "atmo": atmo if seated else 0.0,
        "in_atmo": bool(seated and atmo > 0.002),
        "h2_pct": round(frame["h2_fuel"] * 100) if frame.get("h2_fuel") is not None else None,
        "qt_pct": round(frame["qt_fuel"] * 100) if frame.get("qt_fuel") is not None else None,
        "boost_pct": frame.get("boost_pct"),
        "decoy": frame.get("decoy"),
        "noise": frame.get("noise"),
        "health_pct": round(frame["health"] * 100) if frame.get("health") is not None else None,
        "shield_pct": round(frame["shield"] * 100) if frame.get("shield") is not None else None,
        "shield_faces": [round(v * 100) for v in (frame.get("shield_faces") or [])[:4]],
        "o2_pct": round(frame["o2_pct"]) if frame.get("o2_pct") is not None else None,
        "grav": round(frame["grav"], 2) if frame.get("grav") is not None else None,
        "ext_temp": round(frame["ext_temp"]) if frame.get("ext_temp") is not None else None,
        "rad_rate": round(frame["rad_rate"], 2) if frame.get("rad_rate") is not None else None,
        "breathable": frame.get("breathable"),
        "server_fps": round(frame["server_fps"], 1) if frame.get("server_fps") is not None else None,
        "server_health": server_health or "",
        "ping_ms": round(frame["ping_ms"]) if frame.get("ping_ms") is not None else None,
        "loss_pct": round(frame["loss_pct"], 1) if frame.get("loss_pct") is not None else None,
        "shard": frame.get("shard_name") or "",
        "has_debug": bool(frame.get("has_debug")),
        "events": list(frame.get("events") or []),
        "qt_state": qt_name,
        "qt_spool": frame.get("qt_spool") or 0.0,
        "qt_calib": frame.get("qt_calib") or 0.0,
        "qt_dest": frame.get("qt_dest") or "",
        "qt_eta": frame.get("qt_eta"),
        "qt_dist_m": frame.get("qt_dist_m"),
        "crime_stat": frame.get("crime_stat", 0),
        "uec": uec,
        "session_profit": sess_profit,
        "contract": dict(contract_latch) if contract_latch else None,
    }

def build_sync_payload(st, conf):
    """Build strictly opted-in RAM relay payload (never includes local-only UI/menu/combat/health/passphrase)."""
    if not st or not st.get("in_game"):
        return None
    sync_ship = bool(conf.get("tel_sync_ship", True))
    sync_loc = bool(conf.get("tel_sync_loc", True))
    sync_sess = bool(conf.get("tel_sync_session", True))
    sync_con = bool(conf.get("tel_sync_contract", True))
    sync_bud = bool(conf.get("tel_sync_budget", False))
    if not (sync_ship or sync_loc or sync_sess or sync_con or sync_bud):
        return None
    out = {
        "speedUnit": "ms" if conf.get("tel_speed_unit") == "ms" else "kmh",
    }
    any_data = False
    if sync_ship and st.get("ship"):
        out["ship"] = st["ship"]
        out["shipClass"] = st["ship_class"]
        any_data = True
    if sync_loc:
        out["phase"] = st["phase"]
        out["qtState"] = st["qt_state"]
        if st.get("system"): out["system"] = st["system"]
        if st.get("loc"): out["loc"] = st["loc"]
        if st.get("loc_path"): out["locPath"] = st["loc_path"][:6]
        out["armistice"] = st.get("armistice")
        out["landed"] = st.get("landed")
        out["doorsOpen"] = st.get("doors_open")
        if st.get("doors_locked") is not None: out["doorsLocked"] = st["doors_locked"]
        if st.get("gear"):
            gm = {1: "retracted", 2: "deploying", 3: "deployed", 4: "retracting"}
            if st["gear"] in gm: out["gear"] = gm[st["gear"]]
        if st.get("vtol") is not None: out["vtol"] = st["vtol"]
        if st.get("master_mode"): out["masterMode"] = str(st["master_mode"]).lower()
        if st.get("cruise") is not None: out["cruise"] = st["cruise"]
        if st.get("engines_on") is not None: out["enginesOn"] = st["engines_on"]
        if st.get("prox_warn"): out["proxWarn"] = True
        if st.get("server_fps") is not None: out["serverFps"] = st["server_fps"]
        if st.get("server_health"):
            shm = {"green": "ok", "amber": "warn", "red": "bad"}
            out["serverHealth"] = shm.get(st["server_health"], st["server_health"])
        if st.get("ping_ms") is not None: out["pingMs"] = st["ping_ms"]
        if st.get("loss_pct") is not None: out["lossPct"] = st["loss_pct"]
        if st.get("shard"): out["shard"] = st["shard"]
        if st.get("speed_ms") is not None: out["speedMs"] = round(st["speed_ms"])
        if st.get("alt_m") is not None: out["altM"] = round(st["alt_m"])
        if st.get("h2_pct") is not None: out["h2Pct"] = st["h2_pct"]
        if st.get("qt_pct") is not None: out["qtPct"] = st["qt_pct"]
        if st.get("qt_dest"): out["qtDest"] = st["qt_dest"]
        if st.get("qt_eta") is not None: out["qtEta"] = round(st["qt_eta"])
        if st.get("qt_dist_m") is not None: out["qtDistM"] = round(st["qt_dist_m"])
        any_data = True
    if sync_sess and st.get("session_profit") is not None:
        out["sessionProfit"] = int(st["session_profit"])
        any_data = True
    if sync_bud and st.get("uec") is not None:
        out["uec"] = int(st["uec"])
        any_data = True
    if sync_con and st.get("contract"):
        c = st["contract"]
        cd = {
            "id": c.get("id", ""), "rev": c.get("rev", 0),
            "title": c.get("title", ""), "giver": c.get("giver", ""),
            "obj": c.get("obj", ""), "done": c.get("done", 0), "total": c.get("total", 0),
        }
        if c.get("ends_ms"): cd["endsMs"] = int(c["ends_ms"])
        out["contract"] = cd
        any_data = True
    return out if any_data else None

_LOC_STOP_SFX = re.compile(r"\b(?:tdd|cbd|admin|terminal|trade|office|division|galleria|plaza)\b", re.I)
_LOC_BARE_BODIES = {
    "stanton", "pyro", "nyx", "arccorp", "crusader", "hurston", "microtech",
    "terminus", "bloom", "monox", "delamar", "orbit", "space", "system", "station",
    "daymar", "cellin", "yela", "lyria", "wala", "arial", "aberdeen", "magda", "ita",
    "calliope", "clio", "euterpe", "ignis", "vatra", "adir", "fairo", "fuego", "vuur",
    "pyro i", "pyro ii", "pyro iii", "pyro iv", "pyro v", "pyro vi",
    "pyro 1", "pyro 2", "pyro 3", "pyro 4", "pyro 5", "pyro 6",
    "nyx i", "nyx ii", "nyx iii", "nyx 1", "nyx 2", "nyx 3",
    "pyroi", "pyroii", "pyroiii", "pyroiv", "pyrov", "pyrovi",
    "nyxi", "nyxii", "nyxiii",
}
_LOC_PAREN_SYS_RE = re.compile(r"\((stanton|pyro|nyx)\)", re.I)
_LOC_PAREN_STRIP_RE = re.compile(r"\s*\([^)]*\)")

def _clean_loc_leaf(s):
    leaf = str(s or "").split(">")[-1]
    stripped = _LOC_PAREN_STRIP_RE.sub("", leaf).strip()
    if stripped:
        leaf = stripped
    leaf = re.sub(r"green\s+imperial\s+housing\s+exchange", "grim hex", leaf, flags=re.I)
    leaf = _LOC_STOP_SFX.sub(" ", leaf)
    return re.sub(r"[^a-z0-9]+", " ", leaf.lower()).strip()

def norm_loc_match(a, b):
    sa, sb = str(a or ""), str(b or "")
    # Explizit unterschiedliche Systeme in Klammern (z.B. Pyro Gateway (Stanton) vs Pyro Gateway (Nyx)) nie matchen
    ma, mb = _LOC_PAREN_SYS_RE.search(sa), _LOC_PAREN_SYS_RE.search(sb)
    if ma and mb and ma.group(1).lower() != mb.group(1).lower():
        return False
    na = _clean_loc_leaf(sa)
    nb = _clean_loc_leaf(sb)
    if not na or not nb:
        return False
    ca = na.replace(" ", "")
    cb = nb.replace(" ", "")
    if len(ca) < 3 or len(cb) < 3:
        return False
    if na == nb or ca == cb:
        return True
    # Sub-Raum mit "·" (z.B. Lorville · L19 Residences) darf nicht als Eltern-Station (Lorville) zählen
    if ("·" in sa) != ("·" in sb):
        return False
    if len(ca) < 4 or len(cb) < 4:
        return False
    # Nackte System- oder Planetennamen dürfen nicht als Teilstring längerer Outpost-/Gateway-Namen matchen
    if (na in _LOC_BARE_BODIES or ca in _LOC_BARE_BODIES) and na != nb:
        return False
    if (nb in _LOC_BARE_BODIES or cb in _LOC_BARE_BODIES) and na != nb:
        return False
    return (na in nb) or (nb in na) or (ca in cb) or (cb in ca)

def validate_passphrase(raw):
    s = str(raw or "").strip()
    if not s:
        return "", None
    if len(s) > 128:
        return "", "too_long"
    if not all(0x20 <= ord(ch) <= 0x7E for ch in s):
        return "", "non_ascii"
    return s, None

# ---------------------------------------------------------------- Background gRPC Stream Client
class TelemetryClient:
    """Streams live Star Citizen 5.0 telemetry from 127.0.0.1:2942 on a daemon thread."""

    def __init__(self, on_state=None, on_status=None):
        self._on_state = on_state
        self._on_status = on_status
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._wake = threading.Event()
        self._thread = None
        self._sock = None
        self._enabled = False
        self._addr = "127.0.0.1:2942"
        self._pass = ""
        self._status = "off"
        self._state = None
        self._session_uec = None
        self._contract_rev = None
        self._contract_det = None
        self._prev_phase = ""
        self._srv_health = ServerHealthTracker()

    def configure(self, enabled, passphrase, addr="127.0.0.1:2942"):
        clean_p, _err = validate_passphrase(passphrase)
        addr = str(addr or "127.0.0.1:2942").strip() or "127.0.0.1:2942"
        with self._lock:
            changed = (bool(enabled) != self._enabled or clean_p != self._pass or addr != self._addr)
            self._enabled = bool(enabled)
            self._pass = clean_p
            self._addr = addr
            sock = self._sock if changed else None
            if enabled and (not self._thread or not self._thread.is_alive()):
                self._stop.clear()
                self._thread = threading.Thread(target=self._loop, name="sc-telemetry", daemon=True)
                self._thread.start()
        if changed and sock:
            try: sock.shutdown(socket.SHUT_RDWR)
            except Exception: pass
        self._wake.set()
        if not enabled:
            with self._lock:
                self._session_uec = None
                self._contract_rev = None
                self._contract_det = None
                self._prev_phase = ""
                self._srv_health.reset()
            self._set_status("off")
            self._publish_state(None)

    def stop(self):
        self._stop.set()
        self._wake.set()
        with self._lock:
            self._enabled = False
            sock = self._sock
        if sock:
            try: sock.shutdown(socket.SHUT_RDWR)
            except Exception: pass

    def status(self):
        with self._lock:
            return self._status

    def latest(self):
        with self._lock:
            return dict(self._state) if self._state else None

    def _set_status(self, st):
        with self._lock:
            if self._status == st:
                return
            self._status = st
        if self._on_status:
            try: self._on_status(st)
            except Exception: pass

    def _publish_state(self, st):
        with self._lock:
            self._state = st
        if self._on_state:
            try: self._on_state(st)
            except Exception: pass

    def _absorb_frame(self, frame, build_state=True):
        # CIG ContractLatch + Session UEC + ServerHealth auf jedem Frame; 53-Key-Dict nur bei echtem UI-Emit (spart 83% CPU bei 30 Hz!)
        with self._lock:
            if not frame.get("has_actor") or not frame.get("has_contract"):
                self._contract_rev = None
                self._contract_det = None
            else:
                rev = frame.get("contract_rev", 0)
                det = frame.get("contract_details")
                if det is not None:
                    self._contract_rev = rev
                    self._contract_det = dict(det, rev=rev)
                elif self._contract_rev != rev:
                    self._contract_rev = rev
                    self._contract_det = None
            uec = frame.get("uec")
            if uec is not None and frame.get("game_state") == 3 and self._session_uec is None:
                self._session_uec = uec
            sh = self._srv_health.update(frame)
            phase = _compute_phase(frame, prev_phase=self._prev_phase)
            self._prev_phase = phase
            if not build_state:
                return phase
            return compute_flight_state(frame, self._contract_det, self._session_uec, sh, prev_phase=phase)

    def _send_frame(self, sock, ftype, flags, stream_id, payload=b""):
        hdr = struct.pack("!I", len(payload))[1:] + bytes([ftype, flags]) + struct.pack("!I", stream_id & 0x7FFFFFFF)
        sock.sendall(hdr + payload)

    def _recv_exact(self, sock, n, allow_idle_timeout=False):
        try:
            chunk = sock.recv(n)
        except socket.timeout:
            if allow_idle_timeout:
                raise
            return None
        if not chunk:
            return None
        if len(chunk) == n:
            return chunk
        buf = bytearray(chunk)
        while len(buf) < n:
            try:
                chunk = sock.recv(n - len(buf))
            except socket.timeout:
                return None
            if not chunk:
                return None
            buf += chunk
        return bytes(buf)

    def _run_session(self, addr, passphrase):
        host, port = _parse_tel_addr(addr)
        sock = socket.create_connection((host, port), timeout=5.0)
        sock.settimeout(12.0)
        with self._lock:
            if not self._enabled or self._stop.is_set() or addr != self._addr or passphrase != self._pass:
                try: sock.close()
                except Exception: pass
                return ("closed", False)
            self._sock = sock
            self._contract_rev = None
            self._contract_det = None
            self._prev_phase = ""
            self._srv_health.reset()
        try:
            sock.sendall(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n")
            # SETTINGS: INITIAL_WINDOW_SIZE=2MiB, MAX_FRAME_SIZE=65536
            self._send_frame(sock, 0x04, 0x00, 0, struct.pack("!HIHI", 4, 2097152, 5, 65536))
            self._send_frame(sock, 0x08, 0x00, 0, struct.pack("!I", 2097152))
            auth_host = f"[{host}]:{port}" if ":" in host else f"{host}:{port}"
            hdr_blk = _encode_grpc_headers(auth_host, "/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream", passphrase)
            self._send_frame(sock, 0x01, 0x04, 1, hdr_blk)
            self._send_frame(sock, 0x00, 0x01, 1, b"\x00\x00\x00\x00\x00")
            self._set_status("connected")

            dyn_state = {"entries": [], "size": 0, "max": 4096}
            hdr_buf = bytearray()
            hdr_end_stream = False
            grpc_buf = bytearray()
            win_conn = 0
            win_s1 = 0
            last_emit = 0.0
            last_phase = None
            saw_live = False
            ping_pending = False

            while not self._stop.is_set():
                with self._lock:
                    if not self._enabled:
                        return ("closed", saw_live)
                try:
                    fh = self._recv_exact(sock, 9, allow_idle_timeout=True)
                except socket.timeout:
                    if ping_pending:
                        return ("closed", saw_live)
                    ping_pending = True
                    self._send_frame(sock, 0x06, 0x00, 0, b"CDKEEPAL")
                    continue
                if not fh:
                    return ("closed", saw_live)
                ping_pending = False
                flen = (fh[0] << 16) | (fh[1] << 8) | fh[2]
                if flen > 65536:
                    return ("closed", saw_live)
                ftype = fh[3]
                flags = fh[4]
                sid = struct.unpack("!I", fh[5:9])[0] & 0x7FFFFFFF
                payload = self._recv_exact(sock, flen) if flen else b""
                if flen and payload is None:
                    return ("closed", saw_live)

                if ftype == 0x04:  # SETTINGS
                    if not (flags & 0x01):
                        self._send_frame(sock, 0x04, 0x01, 0)
                elif ftype == 0x06:  # PING
                    if not (flags & 0x01):
                        self._send_frame(sock, 0x06, 0x01, 0, payload[:8].ljust(8, b"\x00"))
                elif ftype in (0x03, 0x07):  # RST_STREAM / GOAWAY
                    return ("closed", saw_live)
                elif ftype in (0x01, 0x09) and sid == 1:  # HEADERS / CONTINUATION
                    blk = payload
                    if ftype == 0x01:
                        hdr_buf.clear()
                        hdr_end_stream = bool(flags & 0x01)
                        off = 0
                        pad = 0
                        if flags & 0x08 and blk:
                            pad = blk[0]; off += 1
                        if flags & 0x20:
                            off += 5
                        if off + pad > len(blk):
                            return ("closed", saw_live)
                        blk = blk[off:len(blk) - pad if pad else len(blk)]
                    if len(hdr_buf) + len(blk) > 65536:
                        return ("closed", saw_live)
                    hdr_buf += blk
                    if flags & 0x04:  # END_HEADERS
                        hdrs = _decode_headers_block(bytes(hdr_buf), dyn_state)
                        hdr_buf.clear()
                        hs = hdrs.get(":status")
                        if hs is not None and hs != "200":
                            if hs == "401": return ("auth", saw_live)
                            if hs == "429": return ("ratelimit", saw_live)
                            return ("closed", saw_live)
                        gs = hdrs.get("grpc-status")
                        if gs is not None and gs != "0":
                            if gs == "16": return ("auth", saw_live)
                            if gs == "8": return ("ratelimit", saw_live)
                            return ("unavail", saw_live)
                        if hdr_end_stream:
                            return ("closed", saw_live)
                elif ftype == 0x00 and sid == 1:  # DATA
                    data = payload
                    if flags & 0x08 and data:
                        pad = data[0]
                        if 1 + pad > len(data):
                            return ("closed", saw_live)
                        data = data[1:len(data) - pad if pad else len(data)]
                    if flen > 0:
                        win_conn += flen
                        win_s1 += flen
                    if win_conn >= 65536:
                        self._send_frame(sock, 0x08, 0x00, 0, struct.pack("!I", win_conn))
                        win_conn = 0
                    if win_s1 >= 65536:
                        self._send_frame(sock, 0x08, 0x00, 1, struct.pack("!I", win_s1))
                        win_s1 = 0
                    grpc_buf += data
                    while len(grpc_buf) >= 5:
                        comp = grpc_buf[0]
                        if comp not in (0, 1):
                            return ("closed", saw_live)
                        mlen = struct.unpack("!I", grpc_buf[1:5])[0]
                        if mlen > 1048576:
                            return ("closed", saw_live)
                        if len(grpc_buf) < 5 + mlen:
                            break
                        msg = bytes(grpc_buf[5:5 + mlen])
                        del grpc_buf[:5 + mlen]
                        if comp == 1:
                            try:
                                dco = zlib.decompressobj(16 + zlib.MAX_WBITS)
                                msg = dco.decompress(msg, 2097153)
                                if len(msg) > 2097152 or dco.unconsumed_tail:
                                    return ("closed", saw_live)
                            except Exception:
                                continue
                        frame = decode_telemetry_frame(msg)
                        now = time.monotonic()
                        loc_p = frame.get("loc_path") or []
                        quick_phase = _compute_phase(frame, prev_phase=self._prev_phase)
                        phase_sig = (
                            quick_phase, bool(frame.get("menu_open")),
                            (frame.get("ann_hit", 0) >= 3) or (frame.get("ann_misl", 0) >= 3),
                            frame.get("ship") or "", loc_p[-1] if loc_p else "",
                            QT_STATE_NAMES.get(frame.get("qt_state", 0), "off"),
                        )
                        need_emit = (phase_sig != last_phase) or ((now - last_emit) >= 0.2)
                        if not need_emit:
                            self._absorb_frame(frame, build_state=False)
                            continue
                        st = self._absorb_frame(frame, build_state=True)
                        with self._lock:
                            if not self._enabled or self._stop.is_set():
                                return ("closed", saw_live)
                        last_phase = phase_sig
                        last_emit = now
                        saw_live = True
                        self._set_status("live")
                        self._publish_state(st)
                    if flags & 0x01:
                        return ("closed", saw_live)
        finally:
            with self._lock:
                if self._sock is sock:
                    self._sock = None
            try: sock.close()
            except Exception: pass

    def _loop(self):
        backoff = 1.5
        while not self._stop.is_set():
            self._wake.clear()
            with self._lock:
                en, pw, addr = self._enabled, self._pass, self._addr
            if not en:
                self._set_status("off")
                self._wake.wait()
                continue
            if not pw:
                self._set_status("need_pass")
                self._wake.wait()
                continue
            try:
                reason = self._run_session(addr, pw)
                saw_live = False
                if isinstance(reason, tuple):
                    reason, saw_live = reason
                with self._lock:
                    still_en = self._enabled and not self._stop.is_set()
                if not still_en:
                    self._set_status("off")
                    continue
                if saw_live:
                    backoff = 1.5
                if reason == "auth":
                    self._set_status("auth_err")
                    self._publish_state(None)
                    backoff = 8.0
                elif reason == "ratelimit":
                    self._set_status("waiting")
                    self._publish_state(None)
                    backoff = 4.0
                else:
                    self._set_status("waiting")
                    self._publish_state(None)
                    backoff = min(8.0, backoff * 1.35) if not saw_live else 1.5
            except OSError:
                with self._lock:
                    still_en = self._enabled and not self._stop.is_set()
                if not still_en:
                    self._set_status("off")
                    continue
                self._set_status("waiting")
                self._publish_state(None)
                backoff = min(8.0, backoff * 1.35)
            except Exception:
                with self._lock:
                    still_en = self._enabled and not self._stop.is_set()
                if not still_en:
                    self._set_status("off")
                    continue
                self._set_status("waiting")
                self._publish_state(None)
                backoff = min(8.0, backoff * 1.5)
            self._wake.wait(backoff)

# ---------------------------------------------------------------- Adaptives 3-Phasen Flight-Deck In-Game Overlay (Qt 6)
def _fmt_num(v):
    return f"{round(v):,}".replace(",", "'")


def _fmt_big(v):
    av = abs(v)
    sgn = "-" if v < 0 else ""
    if av >= 1e6:
        return f"{sgn}{av / 1e6:.2f} M"
    if av >= 1e4:
        return f"{sgn}{round(av / 1e3)} k"
    return f"{sgn}{_fmt_num(av)}"


def _fmt_eta(sec):
    s = max(0, round(float(sec or 0)))
    m, r = divmod(s, 60)
    return f"{m}:{r:02d}" if m > 0 else f"{r}s"


def _fmt_dist(m):
    v = max(0.0, float(m or 0))
    if v >= 1e9: return f"{v / 1e9:.1f} Gm"
    if v >= 1e6: return f"{v / 1e6:.1f} Mm"
    if v >= 1e5: return f"{round(v / 1e3)} km"
    if v >= 1e3: return f"{v / 1e3:.1f} km"
    return f"{round(v)} m"


_CONTRACT_DEST_TO_RE = re.compile(r".*?\bto\s+([A-Z0-9][^\n\r.;!?]{2,56})", re.I)
_CONTRACT_DEST_RE = re.compile(r".*?\b(?:to|at|from|in|near|above)\s+([A-Z0-9][^\n\r.;!?]{2,56})", re.I)
_CONTRACT_LEAF_RE = re.compile(r"(?:\s+(?:on|near|at|in|around|above)\s+|,\s*)", re.I)
_CONTRACT_PROG_RE = re.compile(r"\s*\(\s*\d+\s*/\s*\d+[^)]*\)\s*$")
_CONTRACT_SPLIT_RE = re.compile(r"\s*(?:[.;!?]+\s+|\band\s+then\s+|\bthen\s+|\band\s+(?=(?:deliver|drop\s*off|unload|sell|collect|pick\s*up|retrieve|load)))", re.I)
_CONTRACT_LOAD_RE = re.compile(r"\b(?:collect|pick\s*up|retrieve|load|gather|fetch|abholen|laden|einsammeln|récup)\b", re.I)
_CONTRACT_DELIV_RE = re.compile(r"\b(?:deliver|drop\s*off|unload|sell|abgeben|liefern|entladen|livrer)\b", re.I)


def _parse_contract_nav(contract):
    """Liest Zielort (inkl. Kernort ohne 'on <Mond>') und Aktion (load/deliver) aus dem aktiven SC-5.0-Auftragsziel."""
    if not contract:
        return "", "", ""
    obj = str(contract.get("obj") or "").strip()
    if not obj:
        return "", "", ""
    clean = _CONTRACT_PROG_RE.sub("", obj).strip().rstrip(".!? ")
    clauses = [c.strip() for c in _CONTRACT_SPLIT_RE.split(clean) if c.strip()]
    chosen = clean
    if len(clauses) > 1:
        deliv_c = [c for c in clauses if _CONTRACT_DELIV_RE.search(c)]
        chosen = deliv_c[-1] if deliv_c else clauses[-1]
    m = _CONTRACT_DEST_TO_RE.match(chosen) or _CONTRACT_DEST_RE.match(chosen)
    dest = _CONTRACT_PROG_RE.sub("", m.group(1)).strip(" .,!?") if m else ""
    leaf = _CONTRACT_LEAF_RE.split(dest, maxsplit=1)[0].strip(" .,!?") if dest else ""
    act = "deliver" if _CONTRACT_DELIV_RE.search(chosen) else ("load" if _CONTRACT_LOAD_RE.search(chosen) else "")
    return dest, leaf or dest, act


# ---------------------------------------------------------------- SC 5.0 Astro-Navigator (Stanton / Pyro / Nyx + Gateways + OM-Umgehung)
_SC_MOONS = {
    "arial": ("Stanton", "Hurston", "Arial"), "aberdeen": ("Stanton", "Hurston", "Aberdeen"),
    "magda": ("Stanton", "Hurston", "Magda"), "ita": ("Stanton", "Hurston", "Ita"),
    "cellin": ("Stanton", "Crusader", "Cellin"), "daymar": ("Stanton", "Crusader", "Daymar"), "yela": ("Stanton", "Crusader", "Yela"),
    "lyria": ("Stanton", "ArcCorp", "Lyria"), "wala": ("Stanton", "ArcCorp", "Wala"),
    "calliope": ("Stanton", "microTech", "Calliope"), "clio": ("Stanton", "microTech", "Clio"), "euterpe": ("Stanton", "microTech", "Euterpe"),
    "ignis": ("Pyro", "Pyro V", "Ignis"), "vatra": ("Pyro", "Pyro V", "Vatra"), "adir": ("Pyro", "Pyro V", "Adir"),
    "fairo": ("Pyro", "Pyro V", "Fairo"), "fuego": ("Pyro", "Pyro V", "Fuego"), "vuur": ("Pyro", "Pyro V", "Vuur"),
}
_SC_PLACES = (
    # Spezifische Sonderfälle zuerst (ArcCorp Mining Area 141/157 liegen auf Daymar/Yela bei Crusader!)
    ("arccorp mining area 141", "Stanton", "Crusader"), ("arccorp mining area 157", "Stanton", "Crusader"),
    # Stanton
    ("hurston", "Stanton", "Hurston"), ("lorville", "Stanton", "Hurston"), ("everus", "Stanton", "Hurston"), ("hdms", "Stanton", "Hurston"), ("hur-l", "Stanton", "Hurston"),
    ("crusader", "Stanton", "Crusader"), ("orison", "Stanton", "Crusader"), ("seraphim", "Stanton", "Crusader"), ("grim hex", "Stanton", "Crusader"), ("grimhex", "Stanton", "Crusader"), ("cru-l", "Stanton", "Crusader"), ("kareah", "Stanton", "Crusader"),
    ("arccorp", "Stanton", "ArcCorp"), ("area18", "Stanton", "ArcCorp"), ("area 18", "Stanton", "ArcCorp"), ("baijini", "Stanton", "ArcCorp"), ("arc-l", "Stanton", "ArcCorp"),
    ("microtech", "Stanton", "microTech"), ("new babbage", "Stanton", "microTech"), ("tressler", "Stanton", "microTech"), ("mic-l", "Stanton", "microTech"),
    # Pyro (längere römische Ziffern vor kürzeren!)
    ("terminus", "Pyro", "Terminus"), ("pyro vi", "Pyro", "Terminus"), ("pyro 6", "Pyro", "Terminus"), ("ruin station", "Pyro", "Terminus"), ("endgame", "Pyro", "Terminus"), ("last landings", "Pyro", "Terminus"), ("bloodshot", "Pyro", "Terminus"),
    ("bloom", "Pyro", "Bloom"), ("pyro iii", "Pyro", "Bloom"), ("pyro 3", "Pyro", "Bloom"), ("orbituary", "Pyro", "Bloom"), ("shepherd", "Pyro", "Bloom"), ("bueno ravine", "Pyro", "Bloom"), ("golden riviera", "Pyro", "Bloom"),
    ("monox", "Pyro", "Monox"), ("pyro ii", "Pyro", "Monox"), ("pyro 2", "Pyro", "Monox"), ("checkmate", "Pyro", "Monox"), ("jackson", "Pyro", "Monox"), ("sunset mesa", "Pyro", "Monox"),
    ("pyro iv", "Pyro", "Pyro IV"), ("pyro 4", "Pyro", "Pyro IV"), ("chawla", "Pyro", "Pyro IV"), ("sacren", "Pyro", "Pyro IV"),
    ("pyro v", "Pyro", "Pyro V"), ("pyro 5", "Pyro", "Pyro V"), ("ashland", "Pyro", "Pyro V"), ("gaslight", "Pyro", "Pyro V"), ("rod's fuel", "Pyro", "Pyro V"), ("rods fuel", "Pyro", "Pyro V"), ("rat's nest", "Pyro", "Pyro V"), ("rats nest", "Pyro", "Pyro V"),
    ("pyro i", "Pyro", "Pyro I"), ("pyro 1", "Pyro", "Pyro I"), ("rustville", "Pyro", "Pyro I"), ("gray gardens", "Pyro", "Pyro I"),
    ("patch city", "Pyro", ""), ("dudley", "Pyro", ""), ("starlight service", "Pyro", ""), ("megumi", "Pyro", ""),
    # Nyx (Nyx III / II vor Nyx I!)
    ("delamar", "Nyx", "Delamar"), ("levski", "Nyx", "Delamar"),
    ("nyx iii", "Nyx", "Nyx III"), ("nyx 3", "Nyx", "Nyx III"),
    ("nyx ii", "Nyx", "Nyx II"), ("nyx 2", "Nyx", "Nyx II"),
    ("nyx i", "Nyx", "Nyx I"), ("nyx 1", "Nyx", "Nyx I"),
    ("people's service", "Nyx", ""), ("peoples service", "Nyx", ""),
)
_SC_PLACES_RE = tuple(
    (re.compile(r"(?<![a-z0-9])" + re.escape(kw) + (r"" if kw.endswith("-l") else r"(?![a-z0-9])"), re.I), ksys, kplan)
    for kw, ksys, kplan in _SC_PLACES
)
_SC_SURFACE_RE = re.compile(
    r"\b(?:lorville|area\s*18|orison|new\s+babbage|levski|hdms|shubin|rayari|brio|ashland|rustville|shepherd|"
    r"last\s+landings|bloodshot|sunset\s+mesa|jackson|chawla|sacren|gray\s+gardens|bueno|golden\s+riviera|"
    r"reclamation|salvage|scrap|picker'?s|dunboro|rappel|zephyr|canard|fallow\s+field|arid\s+reach|windfall|"
    r"frostbite|astor|kabir|kinder|ostler|prophet|rough\s+landing|scarper|seer|stag'?s\s+rut|yang|blackrock|"
    r"bullock|carver|frigid|goner|narena|the\s+yard|wreck\s+site|outpost|facility|depot|farm|mine)\b",
    re.I,
)


_SC_MOON_RE = re.compile(r"\b(" + "|".join(re.escape(k) for k in _SC_MOONS) + r")\b")
_SC_STATION_LOC_RE = re.compile(
    r"\b(station|point|gateway|rest\s*stop|port\s+tressler|port\s+olisar|tressler|seraphim|everus|baijini|grim\s*hex|ruin|checkmate|orbituary|patch\s*city|starlight|gaslight|dudley|endgame|rod'?s|rat'?s\s*nest|megumi|cru-l\d|hur-l\d|arc-l\d|mic-l\d)\b",
    re.I,
)
_SHOP_PAREN_RE = re.compile(r"\s*\([^)]*\)")
_SHOP_SFX_RE = re.compile(r"\s+(?:tdd|admin|trade\s*&?\s*dev.*|cargo\s+center|galleria)\b", re.I)
_WS_RE = re.compile(r"\s+")
_COMM_ORE_RE = re.compile(r"\s*\((?:ore|raw)\)\s*$", re.I)
_COMM_SIZE_RE = re.compile(r"\s*-\s*size\s*\d+$", re.I)
_CLEAN_ITEM_PAREN_RE = re.compile(r"\s*\([^)]*\)\s*$")
_INLINE_CRATE_RE = re.compile(r"\(([^)]*\bSCU\b[^)]*)\)", re.I)
_CRATE_SCU_RE = re.compile(r"\bSCU\b", re.I)
_CRATE_SPLIT_RE = re.compile(r"\s*\+\s*")
_CRATE_PAIR_RE = re.compile(r"^(\d+)\s*[×x*]\s*(\d+)$", re.I)


def _clean_item_name(name):
    return _CLEAN_ITEM_PAREN_RE.sub("", str(name or "").strip()).strip()


def _extract_inline_crates(name):
    m = _INLINE_CRATE_RE.search(str(name or ""))
    return m.group(1).strip() if m else ""


def _infer_max_box(ship_name="", cap=0):
    sn = str(ship_name or "").lower()
    if any(k in sn for k in ("hull c", "hull d", "hull e", "c2", "m2", "a2", "ironclad", "caterpillar", "starlancer", "railen", "polaris", "idris", "merchantman", "liberator", "kraken", "arrastra", "galaxy", "odyssey", "reclaimer", "carrack", "perseus", "pioneer", "endeavor")):
        return 32
    if any(k in sn for k in ("taurus", "andromeda", "aquila", "phoenix", "corsair", "freelancer max", "zeus", "c1", "spirit", "raft", "hull b", "mercury", "msra", "valkyrie", "asgard", "apollo")):
        return 24 if "raft" in sn or "taurus" in sn or "c1" in sn or "zeus" in sn else 16
    if any(k in sn for k in ("hull a", "cutlass", "freelancer", "nomad", "vulture", "fortune")):
        return 16
    c = int(cap or 0)
    if c >= 256: return 32
    if c >= 96: return 16
    if c >= 32: return 8
    return 4


def _fallback_crate_chips(qty, max_box=32):
    rem = max(0, int(round(float(qty or 0))))
    if rem <= 0:
        return []
    mb = int(max_box or 32)
    sizes = [s for s in (32, 24, 16, 8, 4, 2, 1) if s <= mb] or [1]
    out = []
    for sz in sizes:
        cnt = rem // sz
        if cnt > 0:
            out.append(f"{cnt}× {sz} SCU")
            rem -= cnt * sz
    return out


def _resolve_astro(*parts, explicit_sys=""):
    """Bestimmt (system, planet, moon) aus beliebigen SC-5.0-Ortsangaben (loc_path, stop.key, stop.place, contract)."""
    sys_n = str(explicit_sys or "").strip()
    if sys_n.lower().startswith("stanton"): sys_n = "Stanton"
    elif sys_n.lower().startswith("pyro"): sys_n = "Pyro"
    elif sys_n.lower().startswith("nyx"): sys_n = "Nyx"
    else: sys_n = ""
    blob = " ".join(str(p or "") for p in parts).lower()
    planet, moon = "", ""
    mm = _SC_MOON_RE.search(blob)
    if mm:
        msys, mplan, mdisp = _SC_MOONS[mm.group(1)]
        moon = mdisp
        planet = mplan
        if not sys_n:
            sys_n = msys
    if not planet or not sys_n:
        for rx, ksys, kplan in _SC_PLACES_RE:
            if rx.search(blob):
                if not sys_n:
                    sys_n = ksys
                if not planet and kplan:
                    planet = kplan
                break
    if not sys_n:
        cleaned = _SYS_GW_STRIP_RE.sub(" ", blob)
        if re.search(r"\bstanton\b", cleaned): sys_n = "Stanton"
        elif re.search(r"\bpyro\b", cleaned): sys_n = "Pyro"
        elif re.search(r"\bnyx\b", cleaned): sys_n = "Nyx"
    return sys_n, planet, moon


_AUTOLOAD_LOCK = threading.Lock()
_AUTOLOAD_YES = set()
_AUTOLOAD_NO = set()
_AUTOLOAD_SYS_YES = set()
_AUTOLOAD_SYS_NO = set()
_AUTOLOAD_VER = 0
_AUTOLOAD_RES_CACHE = {}
_AUTOLOAD_TS = 0.0
_AUTOLOAD_URL = ""
_SC_AUTOLOAD_RE = re.compile(
    r"\b(station|point|gateway|rest\s*stop|port\s+tressler|port\s+olisar|tressler|seraphim|everus|baijini|grim\s*hex|levski|area\s*18|lorville|new\s+babbage|orison|ruin\s+station|checkmate|orbituary|patch\s*city|starlight|gaslight|dudley|endgame|rod'?s|megumi|rat'?s\s*nest|cru-l\d|hur-l\d|arc-l\d|mic-l\d|tdd|admin|hangar)\b",
    re.I,
)
_SC_NO_AUTOLOAD_RE = re.compile(
    r"\b(mining|outpost|salvage|scrapyard|farm|hydroponics|research|depot|bunker|shelter|aid\s+shelter|settlement|breakers|reclamation|sm[o0]-\d|hdms-|shubin|arccorp\s+mining|rayari|hickes|deakins|kudre|bountiful|gallete|terra\s+mills|picker'?s|ashland|sacren|shepherd|bueno|canard|jackson'?s|seers|chawla|sunset|rustville)\b",
    re.I,
)


def _norm_shop_al(name):
    s = _SHOP_PAREN_RE.sub("", str(name or "")).strip().lower()
    s = _SHOP_SFX_RE.sub("", s).strip()
    return _WS_RE.sub(" ", s)


def _refresh_autoload_cache(url, _already_claimed=False):
    """Lädt einmalig die echte Auto-Load-Stationsliste aus /api/data (nicht blockierend, gzip, 30 min Cache, 60 s Retry bei Fehler)."""
    global _AUTOLOAD_TS, _AUTOLOAD_VER, _AUTOLOAD_URL
    u = str(url or "").strip().rstrip("/")
    if not u.startswith("http"):
        return
    now = time.time()
    with _AUTOLOAD_LOCK:
        _AUTOLOAD_URL = u
        if not _already_claimed:
            if _AUTOLOAD_YES and (now - _AUTOLOAD_TS) < 1800:
                return
            if not _AUTOLOAD_YES and _AUTOLOAD_TS > 0 and (now - _AUTOLOAD_TS) < 60:
                return
            _AUTOLOAD_TS = now
    try:
        req = urllib.request.Request(
            u + "/api/data",
            headers={"Accept-Encoding": "gzip", "User-Agent": f"CargoDeckScanner-Linux/{VERSION}"},
        )
        with urllib.request.urlopen(req, timeout=12) as resp:
            raw = resp.read()
            if (resp.headers.get("Content-Encoding") or "").lower() == "gzip":
                import gzip
                raw = gzip.decompress(raw)
        data = json.loads(raw.decode("utf-8", errors="ignore"))
        yes, no = set(), set()
        sys_yes, sys_no = set(), set()
        for t in (data.get("tx") or []):
            if not isinstance(t, dict):
                continue
            sh = _norm_shop_al(t.get("shop") or "")
            if not sh:
                continue
            sy = str(t.get("sys") or t.get("system") or "").strip().lower()
            if not sy:
                sy = _resolve_astro(t.get("place") or "", t.get("key") or "", t.get("shop") or "")[0].lower()
            if t.get("autoLoad"):
                yes.add(sh)
                if sy: sys_yes.add((sh, sy))
            else:
                no.add(sh)
                if sy: sys_no.add((sh, sy))
        sys_no -= sys_yes
        # Bei System-Kollisionen (z.B. Pyro Gateway in Stanton=1 vs Nyx=0) nur den (sh, sy)-Key maßgeblich lassen
        ambig = yes & no
        no -= yes
        with _AUTOLOAD_LOCK:
            _AUTOLOAD_YES.clear(); _AUTOLOAD_YES.update(yes - ambig)
            _AUTOLOAD_NO.clear(); _AUTOLOAD_NO.update(no)
            _AUTOLOAD_SYS_YES.clear(); _AUTOLOAD_SYS_YES.update(sys_yes)
            _AUTOLOAD_SYS_NO.clear(); _AUTOLOAD_SYS_NO.update(sys_no)
            _AUTOLOAD_VER += 1
            _AUTOLOAD_RES_CACHE.clear()
            _AUTOLOAD_TS = time.time()
    except Exception:
        pass


def _stop_auto_load(stop):
    """Prüft ob ein Stopp (Station / Stadt) in SC 5.0 Auto-Load unterstützt (live aus /api/data + (name, sys) Key + Fallback)."""
    global _AUTOLOAD_TS
    if not isinstance(stop, dict):
        return False
    for k in ("autoLoad", "auto_load", "al"):
        if k in stop and stop[k] is not None:
            return bool(stop[k])
    nm = str(stop.get("name") or "").strip()
    pl = str(stop.get("place") or "").strip()
    if not nm:
        return False
    norm = _norm_shop_al(nm)
    sy = str(stop.get("sys") or stop.get("system") or "").strip().lower()
    if not sy:
        m_sy = _LOC_PAREN_SYS_RE.search(nm + " " + pl)
        sy = m_sy.group(1).lower() if m_sy else _resolve_astro(nm, pl, stop.get("key") or "")[0].lower()
    with _AUTOLOAD_LOCK:
        now_al = time.time()
        if not _AUTOLOAD_YES and _AUTOLOAD_URL and (now_al - _AUTOLOAD_TS) >= 60:
            _AUTOLOAD_TS = now_al
            threading.Thread(target=_refresh_autoload_cache, args=(_AUTOLOAD_URL, True), daemon=True).start()
        ckey = (_AUTOLOAD_VER, norm, sy)
        hit = _AUTOLOAD_RES_CACHE.get(ckey)
        if hit is not None:
            return hit
        res = None
        if _AUTOLOAD_YES or _AUTOLOAD_SYS_YES:
            if sy:
                if (norm, sy) in _AUTOLOAD_SYS_YES: res = True
                elif (norm, sy) in _AUTOLOAD_SYS_NO: res = False
            if res is None:
                if norm in _AUTOLOAD_YES: res = True
                elif norm in _AUTOLOAD_NO: res = False
            if res is None and len(norm) >= 3 and "gateway" not in norm:
                for yn in _AUTOLOAD_YES:
                    if len(yn) >= 5 and (yn in norm or norm in yn):
                        res = True; break
        if res is None:
            comb = f"{nm} {pl}"
            if _SC_NO_AUTOLOAD_RE.search(comb):
                res = False
            else:
                res = bool(_SC_AUTOLOAD_RE.search(nm))
        if len(_AUTOLOAD_RES_CACHE) >= 512:
            _AUTOLOAD_RES_CACHE.clear()
        _AUTOLOAD_RES_CACHE[ckey] = res
        return res


def _update_leg_progress(tracker, nav, tel):
    """Berechnet den Live-Fortschritt (0.0 .. 0.94) des grünen Punkts von Standort-Knoten 0 zu Ziel-Knoten 1."""
    if not nav or not tel or nav.get("at_final"):
        tracker.clear()
        return 0.0
    dst_n = str(nav.get("step1") or "").strip().lower()
    if not dst_n:
        return 0.0
    key = f"{nav.get('target_idx', '')}|{dst_n}"
    if tracker.get("key") != key:
        tracker.clear()
        tracker["key"] = key
        tracker["start_dist"] = None
        tracker["max_prog"] = 0.0
    dist = nav.get("show_dist")
    if dist is None:
        dist = tel.get("qt_dist_m")
    qt_st = str(tel.get("qt_state") or "off")
    prog = 0.0
    if nav.get("is_climb") and tel.get("alt_m") is not None and dist is None:
        alt = max(0.0, float(tel.get("alt_m") or 0.0))
        prog = max(0.0, min(0.92, alt / 25000.0))
    elif dist is not None and float(dist) > 0:
        d = float(dist)
        sd = tracker.get("start_dist")
        if sd is None or d > sd * 1.15:
            sd = max(d, 25000.0) if nav.get("near_final") else d
            tracker["start_dist"] = sd
        if sd > 2000.0:
            p_dist = (sd - d) / max(1.0, sd - 1500.0)
            prog = max(0.0, min(0.94, p_dist))
        if qt_st == "aligning":
            sp = max(0.0, min(1.0, float(tel.get("qt_spool") or 0.0)))
            prog = max(prog, 0.08 + 0.12 * sp)
        elif qt_st == "traveling":
            prog = max(prog, 0.16)
        elif nav.get("near_final"):
            prog = max(prog, 0.78)
    elif qt_st == "aligning":
        sp = max(0.0, min(1.0, float(tel.get("qt_spool") or 0.0)))
        prog = 0.08 + 0.12 * sp
    elif qt_st == "traveling":
        prog = max(float(tracker.get("max_prog") or 0.0), 0.35)
    elif nav.get("near_final"):
        prog = 0.80
    elif bool(tel.get("in_ship")) and float(tel.get("speed_ms") or 0.0) > 25.0 and not bool(tel.get("landed")):
        prog = max(float(tracker.get("max_prog") or 0.0), 0.16)
    prev = float(tracker.get("max_prog") or 0.0)
    if qt_st == "traveling":
        prog = max(prog, prev)
    elif prog < prev and prev - prog < 0.06:
        prog = prev
    tracker["max_prog"] = prog
    return round(prog, 3)


def _build_nav_plan(tel, stop, c_dest, c_leaf, tr_fn, c_act="", after_stop=None):
    """Berechnet Live-Standort (Knoten 0) + nächste 2 Wegpunkte (Knoten 1 & 2) + Auto-Load + OM-Hilfe."""
    tel = tel or {}
    loc_cur = str(tel.get("loc") or "").strip()
    loc_path = list(tel.get("loc_path") or [])
    cur_sys, cur_planet, cur_moon = _resolve_astro(loc_cur, " ".join(loc_path), explicit_sys=tel.get("system") or "")
    cur_node = loc_cur
    if not cur_node or cur_node.lower().endswith(" system"):
        cur_node = cur_moon or cur_planet or cur_sys or loc_cur
    cur_place_s = cur_node
    if cur_planet and "gateway" not in cur_place_s.lower():
        parent_s = cur_moon if (cur_moon and cur_moon.lower() not in cur_place_s.lower()) else (cur_planet if cur_planet.lower() not in cur_place_s.lower() else "")
        if parent_s:
            cur_place_s = f"{cur_place_s} ({parent_s})"
    elif cur_sys and "gateway" in cur_place_s.lower() and cur_sys.lower() not in cur_place_s.lower():
        cur_place_s = f"{cur_place_s} ({cur_sys})"

    dst_name = str((stop or {}).get("name") or "").strip() if stop else ""
    dst_place = str((stop or {}).get("place") or "").strip() if stop else ""
    dst_key = str((stop or {}).get("key") or "").strip() if stop else ""
    dst_sys_raw = str((stop or {}).get("sys") or "").strip() if stop else ""
    if not dst_name:
        dst_name = c_leaf or c_dest
        dst_place = c_dest
    dst_sys, dst_planet, dst_moon = _resolve_astro(dst_name, dst_place, dst_key, explicit_sys=dst_sys_raw)
    dst_is_surface = bool(_SC_SURFACE_RE.search(dst_name + " " + dst_place))
    dst_auto = _stop_auto_load(stop) if stop else False

    final_action = ""
    if stop:
        sells = stop.get("sell") or []
        buys = stop.get("buy") or []
        if sells:
            final_action = tr_fn("ov_nav_land_sell")
        elif buys:
            final_action = tr_fn("ov_nav_land_buy")
    elif c_act == "deliver":
        final_action = tr_fn("ov_nav_land_deliv")
    elif c_act == "load":
        final_action = tr_fn("ov_nav_land_load")

    qt_dest = str(tel.get("qt_dest") or "").strip()
    qt_dist = tel.get("qt_dist_m")
    qt_state = str(tel.get("qt_state") or "off")
    in_ship = bool(tel.get("in_ship"))
    landed = bool(tel.get("landed"))
    is_station_loc = bool(_SC_STATION_LOC_RE.search(loc_cur))
    in_atmo = bool(tel.get("in_atmo")) or (not is_station_loc and tel.get("alt_m") is not None and float(tel.get("alt_m") or 0) < 22000.0 and in_ship)
    need_orbit_up = bool(in_ship and not is_station_loc and (in_atmo or (landed and bool(_SC_SURFACE_RE.search(loc_cur)))))

    loc_matches_dst = bool(dst_name and (not cur_sys or not dst_sys or cur_sys == dst_sys) and norm_loc_match(loc_cur, dst_name))
    # Vor Ort (at_final) erst bei Landung ODER zu Fuß an der Station — im Anflug/Orbit durch die Stationszone bleibt es "Im Anflug" (near_final)!
    on_site_phys = (not in_ship) or landed
    at_final = bool(
        dst_name
        and (not cur_sys or not dst_sys or cur_sys == dst_sys)
        and on_site_phys
        and (
            loc_matches_dst
            or (qt_dest and norm_loc_match(qt_dest, dst_name) and qt_dist is not None and qt_dist <= 1500)
        )
    )
    near_final = bool(
        at_final
        or loc_matches_dst
        or (
            dst_name
            and (not cur_sys or not dst_sys or cur_sys == dst_sys)
            and qt_dest and norm_loc_match(qt_dest, dst_name)
            and qt_dist is not None and qt_dist <= 20000
        )
    )
    # Im Anflug auf die Station (noch nicht gelandet): Knoten 0 nicht doppelt mit Ziel-Stationsname füllen
    if loc_matches_dst and not at_final:
        cur_node = cur_moon or cur_planet or cur_sys or cur_node

    cross_sys = bool(cur_sys and dst_sys and cur_sys != dst_sys)
    gw_name = f"{dst_sys} Gateway" if cross_sys else ""
    at_gw = bool(cross_sys and gw_name and (
        norm_loc_match(loc_cur, gw_name)
        or (qt_dest and norm_loc_match(qt_dest, gw_name) and qt_dist is not None and (qt_dist <= 3000 or (qt_state not in ("aligning", "traveling") and qt_dist <= 25000)))
    ))

    step1 = dst_name or qt_dest
    step2 = ""
    badge_mode = "flight"   # qt | at | near | jump | atmo | flight
    nav_tip = ""
    cur_auto = False
    step1_auto = False
    step2_auto = False
    step2_is_final = False

    dst_with_body = f"{dst_name} ({dst_moon or dst_planet})" if ((dst_moon or dst_planet) and (dst_moon or dst_planet).lower() not in dst_name.lower()) else dst_name
    after_name = str((after_stop or {}).get("name") or "").strip() if isinstance(after_stop, dict) else ""
    after_auto = _stop_auto_load(after_stop) if isinstance(after_stop, dict) else False

    def _first_leg_to(target_stop):
        tn = str((target_stop or {}).get("name") or "").strip()
        tp = str((target_stop or {}).get("place") or "").strip()
        tk = str((target_stop or {}).get("key") or "").strip()
        tsr = str((target_stop or {}).get("sys") or "").strip()
        ts, t_pl, t_mn = _resolve_astro(tn, tp, tk, explicit_sys=tsr)
        if cur_sys and ts and cur_sys != ts:
            return f"{ts} Gateway", tn, "jump", False, _stop_auto_load(target_stop)
        if t_pl and (not cur_planet or cur_planet.lower() != t_pl.lower()) and t_pl.lower() not in tn.lower():
            return t_pl, tn, "flight", False, _stop_auto_load(target_stop)
        return tn, "", "flight", _stop_auto_load(target_stop), False

    if cross_sys:
        badge_mode = "jump"
        if at_gw:
            cur_node = gw_name
            step1 = tr_fn("ov_nav_tunnel", s=dst_sys)
            step2 = dst_with_body or dst_sys
            step2_auto = dst_auto
            step2_is_final = True
            nav_tip = tr_fn("ov_nav_tun_tip", sys=dst_sys)
        elif need_orbit_up:
            step1 = tr_fn("ov_nav_orbit_up")
            step2 = gw_name
            if cur_planet and qt_state not in ("aligning", "traveling"):
                nav_tip = tr_fn("ov_nav_om_tip")
        else:
            step1 = gw_name
            step2 = dst_with_body or dst_sys
            step2_auto = dst_auto
            step2_is_final = True
            if in_ship and cur_planet and qt_state not in ("aligning", "traveling"):
                nav_tip = tr_fn("ov_nav_om_tip")
    elif dst_name:
        if at_final:
            # Ziel erreicht -> Ziel ersetzt Knoten 0 (nie doppelt anzeigen!), Knoten 1 zeigt nächsten Stopp oder Aktion
            cur_node = dst_name
            cur_auto = dst_auto
            badge_mode = "at"
            if after_name:
                step1, step2, bm_a, step1_auto, step2_auto = _first_leg_to(after_stop)
                step2_is_final = bool(step2)
                if bm_a == "jump":
                    badge_mode = "jump"
            else:
                step1 = final_action
                step2 = ""
        elif near_final:
            step1 = dst_name
            step1_auto = dst_auto
            step2 = after_name or final_action
            step2_auto = after_auto if after_name else False
            badge_mode = "near"
        else:
            same_planet = bool(cur_planet and dst_planet and cur_planet.lower() == dst_planet.lower())
            same_moon = bool(cur_moon and dst_moon and cur_moon.lower() == dst_moon.lower())
            if need_orbit_up and not same_moon and not (same_planet and not dst_moon):
                step1 = tr_fn("ov_nav_orbit_up")
                step2 = dst_moon or dst_planet or dst_name
                step2_auto = dst_auto if step2 == dst_name else False
                step2_is_final = (step2 == dst_name)
                badge_mode = "atmo"
            elif dst_planet and not same_planet and dst_planet.lower() not in dst_name.lower():
                step1 = dst_planet
                step2 = f"{dst_name} ({dst_moon})" if (dst_moon and dst_moon.lower() not in dst_name.lower()) else dst_name
                step2_auto = dst_auto
                step2_is_final = True
                badge_mode = "flight"
            elif dst_moon and not same_moon and dst_moon.lower() not in dst_name.lower():
                step1 = dst_moon
                step2 = dst_name
                step2_auto = dst_auto
                step2_is_final = True
                badge_mode = "flight"
            else:
                # Bereits am Ziel-Planeten/Mond (z. B. ArcCorp ersetzt Pyro Gateway!) -> direkt zur Station!
                if same_planet and (not cur_node or cur_node.lower() == cur_sys.lower()):
                    cur_node = cur_moon or cur_planet
                step1 = dst_name
                step1_auto = dst_auto
                step2 = after_name or final_action
                step2_auto = after_auto if after_name else False
                step2_is_final = False
                badge_mode = "atmo" if (in_atmo and not dst_is_surface) else "flight"

            if in_ship and qt_state not in ("aligning", "traveling"):
                if (same_planet or same_moon) and (dst_is_surface or not near_final):
                    nav_tip = tr_fn("ov_nav_om_tip")
                elif cur_planet and not same_planet and (in_atmo or (tel.get("alt_m") is not None and tel.get("alt_m") < 90000)):
                    nav_tip = tr_fn("ov_nav_om_tip")
    elif qt_dest:
        step1 = qt_dest
        badge_mode = "atmo" if in_atmo else "flight"

    if qt_state in ("aligning", "traveling") and not at_final:
        badge_mode = "qt"
        if qt_dest:
            if cross_sys and at_gw and norm_loc_match(qt_dest, gw_name):
                step1 = tr_fn("ov_nav_tunnel", s=dst_sys)
                step1_auto = False
                step2 = dst_with_body or dst_sys
                step2_auto = dst_auto
                step2_is_final = True
            else:
                step1 = qt_dest
                step1_auto = dst_auto if (dst_name and norm_loc_match(qt_dest, dst_name)) else False
                if cross_sys:
                    if norm_loc_match(qt_dest, gw_name):
                        step2 = dst_with_body or dst_sys
                        step2_auto = dst_auto
                        step2_is_final = True
                    elif not at_gw:
                        step2 = gw_name
                        step2_auto = False
                        step2_is_final = False
                    else:
                        step2 = dst_with_body or dst_sys
                        step2_auto = dst_auto
                        step2_is_final = True
                elif dst_name and not norm_loc_match(qt_dest, dst_name):
                    step2 = dst_with_body
                    step2_auto = dst_auto
                    step2_is_final = True
                elif dst_name and norm_loc_match(qt_dest, dst_name):
                    step2 = ""
                    step2_auto = False
                    step2_is_final = False

    show_dist = qt_dist if (not at_final and qt_dist is not None and qt_dist > 0 and (not cross_sys or not qt_dest or norm_loc_match(qt_dest, gw_name) or qt_state in ("aligning", "traveling"))) else None
    steps_pair = [s for s in (step1, step2) if s][:2]
    is_climb = (step1 == tr_fn("ov_nav_orbit_up"))
    return {
        "cur_sys": cur_sys,
        "cur_planet": cur_planet,
        "cur_node": cur_node or cur_sys or "",
        "cur_place": cur_place_s,
        "cur_auto_load": cur_auto,
        "dst_sys": dst_sys,
        "dst_name": dst_name,
        "dst_planet": dst_planet,
        "dst_moon": dst_moon,
        "dst_auto_load": dst_auto,
        "cross_sys": cross_sys,
        "gw_name": gw_name,
        "at_gw": at_gw,
        "at_final": at_final,
        "near_final": near_final,
        "is_climb": is_climb,
        "next_wp": step1,
        "step1": step1,
        "step1_auto_load": step1_auto,
        "step2": step2,
        "step2_auto_load": step2_auto,
        "step2_is_final": step2_is_final,
        "badge_mode": badge_mode,
        "steps": steps_pair,
        "tip": nav_tip,
        "show_dist": show_dist,
    }


def _fmt_alt(m):
    v = float(m or 0)
    if abs(v) >= 1000:
        return f"{v / 1000:.1f} km"
    return f"{round(v)} m"


def _fmt_speed(ms, unit):
    v = max(0.0, float(ms or 0))
    if v >= 3e6:
        return f"{v / 299792458.0:.2f} c"
    if unit == "ms":
        return f"{round(v)} m/s"
    return f"{_fmt_num(v * 3.6)} km/h"


PALETTE = {
    "dark": {
        "bg": "#0a0b0d", "card": "#111215", "card2": "#161619",
        "line": "#202024", "line2": "#2e2e34",
        "text": "#f3f3f4", "muted": "#b2b2ba", "dim": "#86868f",
        "accent": "#e2a84b", "accent_bg": "#161619", "accent_bd": "#2e2e34",
        "good": "#38c97a", "good_bg": "#161619", "good_bd": "#2e2e34",
        "bad": "#e05a5a", "bad_bg": "#161619", "bad_bd": "#2e2e34",
        "info": "#84b6cc", "info_bg": "#161619", "info_bd": "#2e2e34",
        "track": "#1e1e22",
    },
    "light": {
        "bg": "#f2f5f9", "card": "#ffffff", "card2": "#e4eaf2",
        "line": "#d4dce7", "line2": "#b8c4d4",
        "text": "#0d1117", "muted": "#475569", "dim": "#556479",
        "accent": "#9a5a06", "accent_bg": "#e4eaf2", "accent_bd": "#b8c4d4",
        "good": "#0c7540", "good_bg": "#e4eaf2", "good_bd": "#b8c4d4",
        "bad": "#c23030", "bad_bg": "#e4eaf2", "bad_bd": "#b8c4d4",
        "info": "#255d78", "info_bg": "#e4eaf2", "info_bd": "#b8c4d4",
        "track": "#d8e0ec",
    },
}

STOP_COLS = ["#38c97a", "#e2a84b", "#5ba4cf", "#96bd68", "#e07a5f", "#d97736", "#84b6cc", "#d98290"]

# 1:1 permanente Industrie-Farben je Ware wie auf sccargodeck.com (index.html COMMODITY_COLORS)
COMMODITY_COLORS = {
    "medical supplies": "#df626e", "lifecure medsticks": "#cf5b8f", "stims": "#e37b54",
    "detatrine": "#b86cc4", "dcsr2": "#c97488",
    "thermalfoam": "#49b4c4", "compboard": "#58a4b0", "audio-visual equipment": "#6594c7",
    "audio visual equipment": "#6594c7", "consumer goods": "#7299bf", "bioplastic": "#68b59a",
    "dynaflex": "#5da68a", "omnapoxy": "#c79458", "carbon-silk": "#7c8ea6",
    "diamond laminate": "#75b5d9", "hexapolymesh coating": "#5e9eb8",
    "construction materials": "#6d8ea8", "recycled material composite": "#d89648", "neograph": "#74869c",
    "gold": "#e2b444", "laranite": "#d98245", "agricium": "#7ea84c", "titanium": "#8fa6bc",
    "aluminum": "#adb8c4", "aluminium": "#adb8c4", "tungsten": "#828ea1", "copper": "#cf7b52",
    "iron": "#a87665", "steel": "#7892ad", "tin": "#8cb8b2", "cobalt": "#5e89c7",
    "mercury": "#9ea2c2", "silicon": "#9ca298", "carbon": "#798594", "potassium": "#c49464",
    "atlasium": "#6d98c2", "dymantium": "#9685bf", "lindinium": "#b5856c", "savrilium": "#c27d57",
    "stileron": "#8295c4", "riccite": "#c78e52", "partillium": "#9d82c7", "torite": "#a38c6d",
    "ouratite": "#b08f5c", "aslarite": "#7e9cb0", "sadaryx": "#b57489", "elespo": "#7ea39b",
    "jaclium": "#c2865e", "saldynium": "#6fa6c7",
    "beryl": "#46b582", "beryllium": "#46b582", "diamond": "#7cc6e0", "quartz": "#c4a8d4", "corundum": "#d46a72",
    "quantainium": "#e69138", "bexalite": "#d66b56", "taranite": "#5fb5a8", "hephaestanite": "#db7d3b",
    "borase": "#60a8c7", "hadanite": "#b86ec2", "aphorite": "#5bb37e", "dolivine": "#88b354",
    "janalite": "#4fb0c9", "feynmaline": "#7aa8d4", "glacosite": "#79c2cf", "beradom": "#b8945e",
    "marok gem": "#c47498", "carinite": "#58a8c7", "inert materials": "#88919c",
    "hydrogen": "#5ca8db", "hydrogen fuel": "#4e98cc", "quantum fuel": "#57b8c9", "nitrogen": "#6e90d4",
    "helium": "#70c2bc", "argon": "#7e90cc", "methane": "#6ca88a", "ammonia": "#56b59b",
    "chlorine": "#9cb84f", "fluorine": "#c2be4a", "iodine": "#a870b8", "astatine": "#8d7dc9",
    "tritium": "#53b8a6", "pressurized ice": "#8ecae0",
    "processed food": "#73b868", "fresh food": "#5cb86a", "human food bars": "#94b362",
    "agricultural supplies": "#50ab72", "ck13-gid seed blend": "#6bb364", "distilled spirits": "#b37352",
    "sunset berries": "#d66b78", "golden medmon": "#d9a94c", "pitambu": "#d49844", "prota": "#82ad5e",
    "degnous root": "#a8875a", "heart of the woods": "#5b9e6d", "revenant pod": "#8d9c56",
    "revenant tree pollen": "#b8ad54", "organics": "#6aa368", "osoian hides": "#ad8563",
    "kopion horn": "#a89d76", "ranta dung": "#917d5c",
    "widow": "#b464cf", "slam": "#e05e7c", "neon": "#45c4b0", "e'tam": "#cca443", "etam": "#cca443",
    "maze": "#d4729f", "altruciatoxin": "#88b84a", "gasping weevil eggs": "#cc7d62",
    "amioshi plague": "#b86678", "xa'pyen": "#9b72c9", "glow": "#7ec45a", "freeze": "#66b2d6",
    "scrap": "#968878", "waste": "#7f8c68",
    "ship ammunition": "#c98b44", "ship decoy countermeasures": "#6c8db8",
    "ship noise countermeasures": "#7f8eb8", "luminalia gift": "#d46a6a",
    "party favors": "#d484b0", "souvenirs": "#c99b5d", "year of the rat envelope": "#d6635c",
}
_COMM_COL_CACHE = {}


def _hsl_to_hex(h, s, l):
    s /= 100.0; l /= 100.0
    a = s * min(l, 1.0 - l)
    def f(n):
        k = (n + h / 30.0) % 12.0
        c = l - a * max(-1.0, min(k - 3.0, 9.0 - k, 1.0))
        return f"{round(255 * c):02x}"
    return f"#{f(0)}{f(8)}{f(4)}"


def commodity_color(name):
    raw = _clean_item_name(name).lower()
    if not raw:
        return "#94a3b8"
    hit = _COMM_COL_CACHE.get(raw)
    if hit:
        return hit
    col = COMMODITY_COLORS.get(raw)
    if not col:
        base = _COMM_SIZE_RE.sub("", _COMM_ORE_RE.sub("", raw)).strip()
        col = COMMODITY_COLORS.get(base)
    if not col:
        h = 2166136261
        for ch in raw:
            h ^= ord(ch)
            h = (h * 16777619) & 0xFFFFFFFF
        hue = (h * 137.50776405) % 360.0
        sat = 45 + (h % 13)
        base_l = 66 if 210 <= hue <= 295 else (48 if 48 <= hue <= 100 else (51 if 100 < hue <= 170 else (54 if 170 < hue < 210 else 59)))
        lig = base_l + ((h >> 8) % 5) - 2
        col = _hsl_to_hex(hue, sat, lig)
    if len(_COMM_COL_CACHE) >= 512:
        _COMM_COL_CACHE.clear()
    _COMM_COL_CACHE[raw] = col
    return col


def _fmt_cd(ends_ms):
    if not ends_ms:
        return ""
    rem = int(ends_ms / 1000.0 - time.time())
    if rem < -300:
        return ""
    if rem <= 0:
        return "0:00"
    h, r = divmod(rem, 3600)
    m, s = divmod(r, 60)
    return f"{h}h {m:02d}m" if h else f"{m}:{s:02d}"


class StopVisitTracker:
    """Verhindert verfrühtes Weiterschalten zum nächsten Stopp beim Orbit-Anflug oder kurzen Umparken.
    Ein Stopp gilt erst als erledigt, wenn:
      1. Ein echter Kauf/Verkauf via Game.log (oder Terminal-Scan) an diesem Stopp stattfand, ODER
      2. Der Spieler mindestens ON_FOOT_MIN_SECS zu Fuß außerhalb des Schiffs an der Station war,
    UND danach wieder im Schiff sitzt und wirklich abhebt (nicht gelandet & Fahrwerk eingezogen / im Flug).
    """
    ON_FOOT_MIN_SECS = 20.0

    def __init__(self):
        self._lock = threading.Lock()
        self._route_id = ""
        self._stops = {}

    def reset(self, aid=""):
        aid = str(aid or "")
        with self._lock:
            if aid != self._route_id:
                self._route_id = aid
                self._stops.clear()

    def mark_trade(self, aid, stops, step, shop_or_loc=""):
        """Markiert den aktuellen Stopp als gehandelt (Game.log Kauf/Verkauf oder Terminal-Scan)."""
        aid = str(aid or "")
        if not stops:
            return
        st_i = max(0, min(len(stops) - 1, int(step or 0)))
        cur_nm = str(stops[st_i].get("name") or "").strip()
        if shop_or_loc and cur_nm and not norm_loc_match(shop_or_loc, cur_nm):
            return
        with self._lock:
            if aid != self._route_id:
                self._route_id = aid
                self._stops.clear()
            rec = self._stops.setdefault((aid, st_i), {"on_foot_secs": 0.0, "foot_last_ts": None, "trade_ok": False, "departed": False})
            rec["trade_ok"] = True

    def rewind_to(self, aid, step):
        aid = str(aid or "")
        st_min = int(step or 0)
        with self._lock:
            for k in list(self._stops.keys()):
                if k[0] == aid and k[1] >= st_min:
                    self._stops.pop(k, None)

    def has_visited_or_traded(self, aid, step):
        with self._lock:
            rec = self._stops.get((str(aid or ""), int(step or 0)))
            return bool(rec and (rec.get("trade_ok") or rec.get("departed") or float(rec.get("on_foot_secs") or 0.0) > 0.0))

    def update(self, aid, stops, step, tel, now=None):
        """Aktualisiert Aufenthaltszeit zu Fuß am Stopp & Abflug-Erkennung mit eingezogenem Fahrwerk."""
        if not tel or not stops:
            return False
        if not tel.get("in_game", True) or tel.get("in_menu", False):
            return False
        aid = str(aid or "")
        st_i = max(0, min(len(stops) - 1, int(step or 0)))
        cur_nm = str(stops[st_i].get("name") or "").strip()
        if not cur_nm:
            return False
        now = time.monotonic() if now is None else float(now)
        loc_cur = str(tel.get("loc") or "").strip()
        in_ship = bool(tel.get("in_ship"))
        landed = tel.get("landed")
        gear = int(tel.get("gear") or 0)  # 1=retracted, 2=deploying, 3=deployed, 4=retracting, 0=unknown
        speed_ms = float(tel.get("speed_ms") or 0.0)
        alt_m = tel.get("alt_m")
        radar_m = tel.get("radar_alt_m")
        ph = str(tel.get("phase") or "")
        at_cur = bool(loc_cur and norm_loc_match(loc_cur, cur_nm))

        with self._lock:
            if aid != self._route_id:
                self._route_id = aid
                self._stops.clear()
            rec = self._stops.setdefault((aid, st_i), {"on_foot_secs": 0.0, "foot_last_ts": None, "trade_ok": False, "departed": False})
            if rec["departed"]:
                return True
            # 1. Zeit zu Fuß außerhalb des Schiffs an der Zielstation aufsummieren (Umparken im Schiff zählt nicht!)
            if at_cur and not in_ship:
                if rec["foot_last_ts"] is not None:
                    dt = max(0.0, min(5.0, now - rec["foot_last_ts"]))
                    rec["on_foot_secs"] += dt
                rec["foot_last_ts"] = now
            else:
                rec["foot_last_ts"] = None
            # 2. Erst weiterschalten nach echtem Handel ODER >= 20 s zu Fuß + Einsteigen + Abheben mit eingezogenem Fahrwerk!
            ready = rec["trade_ok"] or (rec["on_foot_secs"] >= self.ON_FOOT_MIN_SECS)
            if ready and in_ship and landed is not True:
                gear_up = (gear in (1, 4)) and (landed is False or speed_ms >= 25.0 or ph == "qt")
                airborne_no_gear = (gear == 0) and (
                    ph in ("orbit", "qt")
                    or speed_ms >= 25.0
                    or (radar_m is not None and radar_m >= 60.0)
                    or (radar_m is None and alt_m is not None and alt_m >= 150.0 and speed_ms >= 5.0)
                )
                clearly_flying = gear_up or airborne_no_gear or (ph == "qt") or (not at_cur and speed_ms >= 35.0)
                if clearly_flying:
                    rec["departed"] = True
                    return True
            return False

    def is_departed(self, aid, step):
        with self._lock:
            rec = self._stops.get((str(aid or ""), int(step or 0)))
            return bool(rec and rec.get("departed"))


def _pick_nav_stop_idx(stops, step, tel, ph, visit_tracker=None, aid=""):
    """Bleibt strikt auf dem aktuellen Stopp, bis dort wirklich gekauft/zu Fuß verweilt UND mit eingezogenem Fahrwerk abgehoben wurde."""
    if not stops:
        return 0
    if step >= len(stops) - 1:
        return step
    if not tel:
        return step
    s_cur = stops[step]
    s_nxt = stops[step + 1]
    cur_nm = str(s_cur.get("name") or "").strip()
    nxt_nm = str(s_nxt.get("name") or "").strip()
    loc_cur = str(tel.get("loc") or "").strip()
    qt_dest = str(tel.get("qt_dest") or "").strip()
    qt_state = str(tel.get("qt_state") or "off")

    cur_sys, _, _ = _resolve_astro(loc_cur, " ".join(tel.get("loc_path") or []), explicit_sys=tel.get("system") or "")
    cur_stop_sys, _, _ = _resolve_astro(cur_nm, str(s_cur.get("place") or ""), str(s_cur.get("key") or ""), explicit_sys=str(s_cur.get("sys") or ""))
    nxt_sys, _, _ = _resolve_astro(nxt_nm, str(s_nxt.get("place") or ""), str(s_nxt.get("key") or ""), explicit_sys=str(s_nxt.get("sys") or ""))
    sys_ok_nxt = (not cur_sys) or (not nxt_sys) or (cur_sys == nxt_sys)

    # 1. Physisch bereits am nächsten Stopp (im passenden Sternensystem!)
    if nxt_nm and loc_cur and sys_ok_nxt and norm_loc_match(loc_cur, nxt_nm):
        return step + 1
    # 2. Bereits im Ziel-Sternensystem des nächsten Stopps (bei Stopp 0 nur, wenn Stopp 0 bereits besucht/gehandelt wurde!)
    if cur_sys and nxt_sys and cur_stop_sys and cur_sys == nxt_sys and cur_sys != cur_stop_sys:
        if step > 0 or (visit_tracker is not None and visit_tracker.has_visited_or_traded(aid, step)):
            return step + 1
    # 3. Stopp per StopVisitTracker sauber abgeschlossen & im Schiff abgehoben (Fahrwerk eingezogen)
    if visit_tracker is not None and visit_tracker.is_departed(aid, step):
        return step + 1
    # 4. Aktiv im Quantum-Sprung (traveling, nie bloß Nase kurz ausgerichtet!) direkt zum Folgestopp
    if qt_state == "traveling" and qt_dest and nxt_nm and sys_ok_nxt and norm_loc_match(qt_dest, nxt_nm):
        return step + 1
    return step


def build_overlay_class(qt_dict, tr_fn, keep_above_fn=None):
    """Build the QWidget subclass using the already-imported PySide6 objects."""
    from PySide6.QtCore import QPoint, QPointF, QRect, QRectF, QSize, Qt, QTimer, Signal
    from PySide6.QtGui import QBrush, QColor, QCursor, QFont, QFontMetrics, QGuiApplication, QPainter, QPainterPath, QPen, QPixmap, QPolygonF, QRadialGradient, QTransform
    from PySide6.QtWidgets import QApplication, QWidget

    class _DragGhost(QWidget):
        """Klickdurchlässiger Zielrahmen beim Verschieben auf Wayland LayerShell (verhindert Rückkopplungs-Sprünge)."""
        def __init__(self):
            super().__init__(None)
            self.setWindowTitle("Cargo Deck Placement")
            self.setAttribute(Qt.WA_TranslucentBackground, True)
            self.setAttribute(Qt.WA_ShowWithoutActivating, True)
            self.setAttribute(Qt.WA_TransparentForMouseEvents, True)
            self.setWindowFlags(Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus | Qt.WindowTransparentForInput)
            self._pos_txt = ""

        def show_at(self, screen, x, y, w, h):
            self._pos_txt = f"Cargo Deck · {x}, {y}"
            self.setFixedSize(int(w), int(h))
            if not self.isVisible():
                _LAYERSHELL.apply(self, screen, "custom", custom_xy=(x, y), size_wh=(w, h))
                self.show()
            else:
                _LAYERSHELL.update_anchors_margins(self, _LAYERSHELL.ANCHOR_TOP | _LAYERSHELL.ANCHOR_LEFT, (int(x), int(y), 0, 0))
            self.update()

        def paintEvent(self, _ev):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing, True)
            r = QRectF(1.5, 1.5, self.width() - 3.0, self.height() - 3.0)
            p.setBrush(QColor(16, 16, 18, 128))
            p.setPen(QPen(QColor("#e2a84b"), 2, Qt.DashLine))
            p.drawRoundedRect(r, 12, 12)
            f = QFont("Inter", -1); f.setPixelSize(12); f.setWeight(QFont.DemiBold)
            p.setFont(f); p.setPen(QColor("#e2a84b"))
            p.drawText(r, Qt.AlignCenter, self._pos_txt)
            p.end()

    class FlightOverlay(QWidget):
        command = Signal(str, str)
        moved = Signal(int, int)
        resized = Signal()
        _focus_sig = Signal(bool, str)
        _pos_sig = Signal(int, int)

        W_CARD = 388
        W_COMPACT = 340
        W_ZEN = 488

        def __init__(self, conf, parent=None, visit_tracker=None):
            super().__init__(parent)
            self.c = conf
            self.data = None
            self.note = None
            self.tel = None
            self.picker = False
            self.sel = 0
            self.active_id = None
            self._visit_tracker = visit_tracker if visit_tracker is not None else StopVisitTracker()
            self._leg_track = {}
            self.locked = bool(conf.get("ovl_locked", True))
            self._was_locked_before_picker = False
            self._esc_drag = False
            self._hits = []
            self._drag_off = None
            self._ls_active = False
            self._ls_screen = None
            self._ls_zone = None
            self._ls_drag_pt = None
            self._ls_drag_start = None
            self._ls_drag_target = None
            self._ls_ghost = None
            self._ls_custom_xy = None
            self._hover_ghost = False
            self._peeking = False
            self._test_mode = False
            self._sc_focused = None
            self._sc_out_name = ""
            self._kwin_xy = None
            self._kwin_xy_ts = 0.0
            self._x11_ptr_dpy = None
            self._x11_scale = (1.0, 1.0, 0.0)
            self._focus_sig.connect(self._on_sc_focus_changed, Qt.QueuedConnection)
            self._pos_sig.connect(self._on_kwin_pos_qt, Qt.QueuedConnection)
            self._grid_manual = False
            self._grid_stage = 0
            self._grid_stage_manual = False
            self._grid_cam = 0
            self._grid_hold_until = 0.0
            self._cm_rev = 0
            self._grid_pm_key = None
            self._grid_pm = None
            self._ghost_mul = 1.0
            self._oled_dim = False
            self._oled_shift = (0, 0)
            self._oled_tick = 0
            self._last_change_ts = time.monotonic()
            self._user_visible = False
            self._auto_hidden = False
            self._layout_key = None
            self._vis_key = None
            self._idle_key = None
            # Pre-allokierte Fonts & FontMetrics (0 QFont/QFontMetrics-Allokationen im Paint-Loop!)
            f14b = QFont("Inter", -1); f14b.setPixelSize(14); f14b.setWeight(QFont.Bold)
            self._fonts = {
                "10": self._font(10, False),
                "11s": self._font(11, True),
                "11": self._font(12, False), "11b": self._font(12, True),
                "12": self._font(12, False), "12b": self._font(12, True),
                "13b": self._font(13, True),
                "14b": f14b,
            }
            self._fm_by_id = {id(f): QFontMetrics(f) for f in self._fonts.values()}
            self._qcol_cache = {}

            self.setWindowTitle("Cargo Deck Overlay")
            self.setAttribute(Qt.WA_TranslucentBackground, True)
            self.setAttribute(Qt.WA_ShowWithoutActivating, True)
            self.setMouseTracking(True)
            self._apply_flags(initial=True)
            self.setFixedWidth(self.W_CARD)
            self.resize(self.W_CARD, 130)

            self._hover_timer = QTimer(self)
            self._hover_timer.setInterval(65)
            self._hover_timer.timeout.connect(self._tick_ghost)

            self._oled_timer = QTimer(self)
            self._oled_timer.setInterval(15000)
            self._oled_timer.timeout.connect(self._tick_oled)

            gapp = QGuiApplication.instance()
            if gapp is not None:
                try:
                    gapp.screenRemoved.connect(self._on_screen_removed)
                except Exception:
                    pass

        @staticmethod
        def _valid_screen(sc):
            if sc is None:
                return None
            try:
                import shiboken6
                return sc if shiboken6.isValid(sc) else None
            except Exception:
                return sc

        def _on_screen_removed(self, sc):
            if self._ls_screen is sc:
                self._ls_screen = None
                self._cancel_drag()
                if self.isVisible() and self._use_layer_shell():
                    fb = QGuiApplication.primaryScreen()
                    if fb is not None:
                        zone = str(self.c.get("ovl_zone") or "mid_right")
                        cxy = (self.c.get("ovl_x"), self.c.get("ovl_y")) if zone == "custom" and isinstance(self.c.get("ovl_x"), int) and isinstance(self.c.get("ovl_y"), int) else None
                        self.apply_wayland_placement(fb, zone, custom_xy=cxy, force_recreate=True, ensure_show=True)

        def _cancel_drag(self):
            self._drag_off = None
            self._ls_drag_pt = None
            self._ls_drag_start = None
            self._ls_drag_target = None
            if self._ls_ghost is not None:
                try: self._ls_ghost.hide()
                except Exception: pass

        def hideEvent(self, ev):
            self._cancel_drag()
            if self._oled_timer.isActive():
                self._oled_timer.stop()
            super().hideEvent(ev)

        def _sync_oled_timer(self):
            want = self.isVisible() and bool(self.c.get("ovl_oled", False)) and not os.environ.get("CD_OVL_SHOT")
            if want and not self._oled_timer.isActive():
                self._oled_timer.start()
            elif not want and self._oled_timer.isActive():
                self._oled_timer.stop()
                if self._oled_dim or self._oled_shift != (0, 0):
                    self._oled_dim = False
                    self._oled_shift = (0, 0)
                    if self.isVisible():
                        self.update()

        def _base_alpha(self):
            v = int(self.c.get("ovl_opacity", 60) or 60)
            return max(0.30, min(0.98, v / 100.0))

        def _phase(self):
            if self.tel:
                return self.tel.get("phase") or "ground"
            return "ground"

        def _target_bg_alpha(self):
            ph = self._phase()
            base = self._base_alpha()
            if self.c.get("ovl_theme") == "light":
                return max(0.86, base)
            if ph in ("mining", "salvage"):
                return min(base, 0.78)
            if self.locked and ph == "atmo":
                return min(base, 0.86)
            return base

        def set_test_mode(self, on):
            self._test_mode = bool(on)
            self._sync_visibility()

        def _resolve_auto_screen(self):
            if str(self.c.get("ovl_monitor") or "auto") == "auto" and self._sc_out_name:
                hit = next((s for s in QGuiApplication.screens() if s.name() == self._sc_out_name), None)
                if hit is not None:
                    return hit
            return self._valid_screen(self._ls_screen)

        def _on_sc_focus_changed(self, focused, sc_out=""):
            f = bool(focused)
            out_s = str(sc_out or "").strip()
            screen_switched = False
            if out_s and out_s != self._sc_out_name:
                self._sc_out_name = out_s
                if str(self.c.get("ovl_monitor") or "auto") == "auto":
                    hit = next((s for s in QGuiApplication.screens() if s.name() == out_s), None)
                    if hit is not None and hit != self._valid_screen(self._ls_screen):
                        self._ls_screen = hit
                        screen_switched = True
            focus_changed = (self._sc_focused != f)
            self._sc_focused = f
            if screen_switched and self.isVisible() and self._use_layer_shell():
                zone = str(self.c.get("ovl_zone") or "mid_right")
                cxy = (self.c.get("ovl_x"), self.c.get("ovl_y")) if zone == "custom" and isinstance(self.c.get("ovl_x"), int) and isinstance(self.c.get("ovl_y"), int) else None
                self.apply_wayland_placement(self._valid_screen(self._ls_screen), zone, custom_xy=cxy, force_recreate=True, ensure_show=True)
            if focus_changed or screen_switched:
                self._sync_visibility()

        def _on_live_pos(self, x, y):
            # Thread-safe: niemals Qt-Widget-Methoden oder Zustand vom Bridge-Worker-Thread mutieren!
            self._pos_sig.emit(int(x), int(y))

        def _on_kwin_pos_qt(self, x, y):
            self._kwin_xy = (int(x), int(y))
            self._kwin_xy_ts = time.monotonic()
            if self._x11_ptr_dpy is not None:
                try: self._x11_ptr_dpy.close()
                except Exception: pass
                self._x11_ptr_dpy = None
            if not self.isVisible() or not (self._eff_locked() and self.c.get("ovl_ghost", True) and not self._peeking):
                return
            try:
                ghost = self._overlay_screen_rect().adjusted(-14, -14, 14, 14).contains(int(x), int(y))
            except Exception:
                ghost = False
            target_mul = 0.05 if ghost else 1.0
            if ghost != self._hover_ghost or abs(self._ghost_mul - target_mul) > 0.008:
                self._hover_ghost = ghost
                if not self._hover_timer.isActive():
                    self._hover_timer.start()

        def _overlay_screen_rect(self):
            """Exakte globale Bildschirm-Koordinaten der Overlay-Karte (Wayland LayerShell, Wayland Fallback & X11)."""
            if not self._ls_active and not os.environ.get("WAYLAND_DISPLAY"):
                return self.frameGeometry()
            sc = self._valid_screen(self._ls_screen) or self._valid_screen(self.screen()) or QGuiApplication.primaryScreen()
            if sc is None:
                return self.frameGeometry()
            sg = sc.geometry()
            zone = str(self._ls_zone or self.c.get("ovl_zone") or "mid_right")
            cxy = self._ls_custom_xy if zone == "custom" else None
            ww, wh = max(1, self.width()), max(1, self.height())
            anch, (ml, mt, mr, mb) = _LAYERSHELL.zone_to_anchor_margins(zone, cxy, screen_h=sg.height(), screen_w=sg.width(), size_wh=(ww, wh))
            if anch & _LayerShellBridge.ANCHOR_LEFT:
                ox = sg.x() + ml
            elif anch & _LayerShellBridge.ANCHOR_RIGHT:
                ox = sg.x() + sg.width() - mr - ww
            else:
                ox = sg.x() + (sg.width() - ww) // 2
            if anch & _LayerShellBridge.ANCHOR_TOP:
                oy = sg.y() + mt
            elif anch & _LayerShellBridge.ANCHOR_BOTTOM:
                oy = sg.y() + sg.height() - mb - wh
            else:
                oy = sg.y() + (sg.height() - wh) // 2
            return QRect(int(ox), int(oy), int(ww), int(wh))

        def _read_global_pointer(self):
            """Liest echte globale Mauskoordinaten (Wayland KWin Live-Bridge mit 0 X11-IPC; Xlib-Fallback auf XWayland/X11)."""
            if not os.environ.get("WAYLAND_DISPLAY"):
                gp = QCursor.pos()
                return (gp.x(), gp.y())
            # 1. KWin/Hyprland Live-Bridge: exakte logische Wayland-Koordinaten ohne X11-IPC!
            if self._kwin_xy is not None:
                return self._kwin_xy
            # 2. Xlib-Fallback nur wenn keine Wayland-Bridge aktiv ist
            if os.environ.get("DISPLAY"):
                try:
                    if self._x11_ptr_dpy is None:
                        import Xlib.display
                        self._x11_ptr_dpy = Xlib.display.Display()
                    root = self._x11_ptr_dpy.screen().root
                    qp = root.query_pointer()
                    rx, ry = int(qp.root_x), int(qp.root_y)
                    if (rx, ry) != (0, 0):
                        now = time.monotonic()
                        sx, sy, sts = self._x11_scale
                        min_x, min_y = getattr(self, "_x11_origin", (0, 0))
                        if (now - sts) >= 5.0:
                            rg = root.get_geometry()
                            screens = QGuiApplication.screens()
                            sx, sy, min_x, min_y = 1.0, 1.0, 0, 0
                            if screens and rg.width > 0 and rg.height > 0:
                                min_x = min(s.geometry().left() for s in screens)
                                min_y = min(s.geometry().top() for s in screens)
                                qtw = max(s.geometry().right() + 1 for s in screens) - min_x
                                qth = max(s.geometry().bottom() + 1 for s in screens) - min_y
                                if qtw > 0 and abs(rg.width / float(qtw) - 1.0) > 0.08:
                                    sx = qtw / float(rg.width)
                                if qth > 0 and abs(rg.height / float(qth) - 1.0) > 0.08:
                                    sy = qth / float(rg.height)
                            self._x11_scale = (sx, sy, now)
                            self._x11_origin = (min_x, min_y)
                        return (round(min_x + rx * sx), round(min_y + ry * sy))
                except Exception:
                    if self._x11_ptr_dpy is not None:
                        try: self._x11_ptr_dpy.close()
                        except Exception: pass
                    self._x11_ptr_dpy = None
            return None

        def _is_autoload_here(self):
            act = (self.data or {}).get("active") or {}
            stops = act.get("stops") or []
            tel = self.tel or {}
            loc_cur = str(tel.get("loc") or "").strip()
            if stops:
                step = max(0, min(len(stops) - 1, int(act.get("step") or 0)))
                idx = self._pick_nav_stop_idx(stops, step, tel, self._phase())
                if loc_cur and norm_loc_match(loc_cur, str(stops[idx].get("name") or "")):
                    return _stop_auto_load(stops[idx])
                if loc_cur and norm_loc_match(loc_cur, str(stops[step].get("name") or "")):
                    return _stop_auto_load(stops[step])
            if loc_cur:
                return _stop_auto_load({"name": loc_cur, "sys": tel.get("system") or ""})
            return False

        def _want_cargo_grid(self):
            cm = (self.data or {}).get("cargoMap")
            if not (isinstance(cm, dict) and cm.get("bays")):
                return False
            if self._grid_manual:
                return True
            # An Auto-Load-Stationen NIEMALS automatisch den 3D Frachtraum öffnen (weder bei Landung noch bei offener Rampe!)
            if self._is_autoload_here():
                self._grid_hold_until = 0.0
                return False
            tel = self.tel or {}
            now = time.monotonic()
            if tel.get("landed") is True and tel.get("doors_open") is True:
                self._grid_hold_until = now + 4.0
                return True
            # Bei Landung an einem Stopp ohne Auto-Load sofort 3D Ladeplan zeigen
            if tel.get("landed") is True and tel.get("loc"):
                act = (self.data or {}).get("active") or {}
                stops = act.get("stops") or []
                step = max(0, min(len(stops) - 1, int(act.get("step") or 0))) if stops else 0
                if stops and norm_loc_match(tel.get("loc"), stops[step].get("name")) and not _stop_auto_load(stops[step]):
                    return True
            # 4 s close-hysteresis prevents flickering when ramp door animates
            if self._grid_hold_until > now and tel.get("landed") is True:
                return True
            return False

        def _eff_locked(self):
            return bool(self.locked and not self._esc_drag)

        def _is_zen(self):
            return bool(self.c.get("ovl_zen", False)) and self._eff_locked() and not self._peeking and not self.picker and not self._want_cargo_grid()

        def _in_escape_mode(self):
            tel = self.tel or {}
            if not tel.get("in_ship"):
                return False
            # Nur bei echtem Beschuss oder Raketenwarnung (nie bei friedlichem SCM-Flug!)
            return bool(tel.get("hit") or tel.get("misl"))

        def _use_layer_shell(self):
            return bool(
                not os.environ.get("CD_OVL_SHOT")
                and QGuiApplication.platformName().startswith("wayland")
                and _LAYERSHELL.available()
            )

        def apply_wayland_placement(self, screen, zone, custom_xy=None, force_recreate=False, ensure_show=False):
            """Nutzt Wayland zwlr_layer_shell_v1 LayerOverlay (liegt über Vollbild-Star-Citizen auf exakt dem richtigen Monitor)."""
            if not self._use_layer_shell():
                return False
            scr = self._valid_screen(screen) or self._valid_screen(self._ls_screen) or QGuiApplication.primaryScreen()
            want_vis = ensure_show or self.isVisible()
            zone_changed = (zone != self._ls_zone)
            need_recreate = force_recreate or zone_changed or (not self._ls_active) or (scr != self._valid_screen(self._ls_screen)) or (not self.isVisible())
            self._ls_screen = scr
            self._ls_zone = zone
            if zone != "custom":
                self._ls_custom_xy = None
            elif custom_xy is not None:
                self._ls_custom_xy = (int(custom_xy[0]), int(custom_xy[1]))
            if not want_vis:
                self._ls_active = False
                return True
            cxy = self._ls_custom_xy if zone == "custom" else None
            eff_lck = self._eff_locked()
            if need_recreate:
                if self.isVisible():
                    self.hide()
                flags = Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus
                if eff_lck:
                    flags |= Qt.WindowTransparentForInput
                self.setAttribute(Qt.WA_TransparentForMouseEvents, eff_lck)
                self.setWindowFlags(flags)
                self._ls_active = _LAYERSHELL.apply(self, scr, zone, custom_xy=cxy, size_wh=(self.width(), self.height()))
                if want_vis:
                    self.show()
            else:
                sg = scr.geometry() if scr is not None else None
                sh = sg.height() if sg is not None else 1080
                sw = sg.width() if sg is not None else None
                anch, m4 = _LAYERSHELL.zone_to_anchor_margins(zone, cxy, screen_h=sh, screen_w=sw, size_wh=(self.width(), self.height()))
                _LAYERSHELL.update_anchors_margins(self, anch, m4)
                _LAYERSHELL.update_size(self, self.width(), self.height())
            return self._ls_active

        def _apply_flags(self, initial=False):
            was_vis = self.isVisible() and not initial
            eff_lck = self._eff_locked()
            if self._use_layer_shell():
                if not initial:
                    zone = str(self.c.get("ovl_zone") or "mid_right")
                    cxy = (self.c.get("ovl_x"), self.c.get("ovl_y")) if zone == "custom" and isinstance(self.c.get("ovl_x"), int) and isinstance(self.c.get("ovl_y"), int) else None
                    self.apply_wayland_placement(self._valid_screen(self._ls_screen), zone, custom_xy=cxy, force_recreate=True, ensure_show=was_vis)
                else:
                    flags = Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus
                    if eff_lck:
                        flags |= Qt.WindowTransparentForInput
                    self.setAttribute(Qt.WA_TransparentForMouseEvents, eff_lck)
                    self.setWindowFlags(flags)
                return
            pos = self.pos() if was_vis else None
            flags = (
                Qt.FramelessWindowHint
                | Qt.WindowStaysOnTopHint
                | Qt.Tool
                | Qt.WindowDoesNotAcceptFocus
            )
            if eff_lck:
                flags |= Qt.WindowTransparentForInput
            self.setAttribute(Qt.WA_TransparentForMouseEvents, eff_lck)
            self.setWindowFlags(flags)
            if was_vis:
                self.show()
                if pos is not None and not os.environ.get("WAYLAND_DISPLAY"):
                    self.move(pos)
                if keep_above_fn:
                    QTimer.singleShot(90, lambda: keep_above_fn(True))

        def set_locked(self, on):
            on = bool(on)
            if on == self.locked:
                return
            self.locked = on
            if on:
                self.picker = False
                self._was_locked_before_picker = False
                self._cancel_drag()
            else:
                self._hover_ghost = False
                self._ghost_mul = 1.0
            self._layout_key = None
            self._apply_flags(initial=False)
            self._sync_visibility()
            self._sync_hover_timer()
            self._relayout()

        def set_peeking(self, on):
            on = bool(on)
            if on == self._peeking:
                return
            self._peeking = on
            self._last_change_ts = time.monotonic()
            self._oled_dim = False
            self._layout_key = None
            self._sync_visibility()
            if not on and self.isVisible() and self._kwin_xy is not None:
                self._on_kwin_pos_qt(self._kwin_xy[0], self._kwin_xy[1])
            if self.isVisible():
                self._relayout()

        def set_user_visible(self, on):
            self._user_visible = bool(on)
            self._sync_visibility()

        def set_data(self, d, note=None):
            if d == self.data and note == self.note:
                return
            prev_cm = (self.data or {}).get("cargoMap")
            new_cm = (d or {}).get("cargoMap")
            if new_cm != prev_cm:
                self._cm_rev += 1
                self._grid_pm = None
                self._grid_pm_key = None
            prev_act = (self.data or {}).get("active") or {}
            prev_step = int(prev_act.get("step") or 0)
            self.data = d
            self.note = note
            self._last_change_ts = time.monotonic()
            self._oled_dim = False
            pins = (d or {}).get("pins") or []
            if pins and self.sel >= len(pins):
                self.sel = max(0, len(pins) - 1)
            act_n = (d or {}).get("active") or {}
            aid = act_n.get("id")
            new_step = int(act_n.get("step") or 0)
            if aid != self.active_id:
                self.active_id = aid
                self._visit_tracker.reset(aid or "")
                self._grid_stage = 0
                self._grid_stage_manual = False
                self._grid_pm_key = None
                self._grid_pm = None
            elif new_step < prev_step:
                self._visit_tracker.rewind_to(aid or "", new_step)
            self._layout_key = None
            self._relayout()

        def _tel_vis_key(self, tel):
            if not tel:
                return None
            sp = tel.get("speed_ms")
            sp_k = None if sp is None else (round(sp / 2997924.58) if sp >= 3e6 else round(sp))
            alt = tel.get("alt_m")
            if alt is None:
                alt = tel.get("radar_alt_m")
            alt_k = None if alt is None else (round(alt / 100.0) if abs(alt) >= 1000 else round(alt))
            rad_alt = tel.get("radar_alt_m")
            rad_alt_k = None if rad_alt is None else round(rad_alt / 50.0)
            eta = tel.get("qt_eta")
            dist = tel.get("qt_dist_m")
            dist_k = None if dist is None else (round(dist / 1e5) if dist >= 1e6 else (round(dist / 1e3) if dist >= 1e4 else round(dist / 100.0)))
            c = tel.get("contract")
            c_k = (c.get("title"), c.get("giver"), c.get("obj"), tuple(c.get("objs") or ()), c.get("done"), c.get("total"), _fmt_cd(c.get("ends_ms"))) if c else None
            act = (self.data or {}).get("active") or {}
            st_i = int(act.get("step") or 0)
            dep_k = self._visit_tracker.is_departed(str(act.get("id") or ""), st_i)
            return (
                tel.get("in_game", True), tel.get("in_menu", False), tel.get("in_combat", False),
                tel.get("in_ship", False), tel.get("gear", 0), dep_k, self._want_cargo_grid(),
                tel.get("phase"), tel.get("in_atmo"), tel.get("ship"), tel.get("loc"), tel.get("system"),
                tel.get("landed"), tel.get("doors_open"), tel.get("doors_locked"), tel.get("armistice"),
                tel.get("engines_on"), tel.get("shields_on"), tel.get("weapons_on"),
                tel.get("cruise"), tel.get("vtol"), tel.get("prox_warn"), tel.get("hit"), tel.get("misl"), tel.get("master_mode"),
                tel.get("server_health"), round(tel.get("server_fps") or 0),
                tel.get("o2_pct"), tel.get("ext_temp"), tel.get("grav"), tel.get("breathable"), tel.get("rad_rate"),
                tel.get("shield_pct"), tuple(tel.get("shield_faces") or ()), tel.get("boost_pct"), tel.get("decoy"), tel.get("noise"),
                sp_k, alt_k, rad_alt_k, tel.get("h2_pct"), tel.get("qt_pct"), tel.get("qt_state"), tel.get("qt_dest"),
                None if eta is None else round(eta), dist_k,
                round(tel.get("qt_spool") or 0.0, 2), round(tel.get("qt_calib") or 0.0, 2),
                tel.get("session_profit"), c_k,
                self.c.get("ovl_theme"), self.c.get("tel_speed_unit"), self.c.get("ovl_zen"), self.c.get("ovl_ship_bar", True),
            )

        def _calc_layout_key(self):
            act = (self.data or {}).get("active")
            stops = (act or {}).get("stops") or []
            c_live = self.tel.get("contract") if self.tel else None
            ores = (self.data or {}).get("pinnedOres") or []
            st_i = int((act or {}).get("step") or 0) if stops else 0
            return (
                self._phase(), self.picker, self.locked, self._esc_drag, str(self.c.get("ovl_zone") or "") == "custom", self._is_zen(),
                self._want_cargo_grid(), self._grid_stage, self._grid_stage_manual, self._grid_cam, self._in_escape_mode(),
                bool(self.c.get("ovl_ship_bar", True)), self._cm_rev,
                len(stops), st_i, self._visit_tracker.is_departed(str((act or {}).get("id") or ""), st_i),
                bool(self.note), bool(c_live and c_live.get("title")),
                (c_live.get("obj") or "") if c_live else "",
                (self.tel.get("system") or "") if self.tel else "",
                (self.tel.get("loc") or "") if self.tel else "",
                (self.tel.get("qt_state") or "") if self.tel else "",
                (self.tel.get("qt_dest") or "") if self.tel else "",
                bool(self.tel and self.tel.get("landed")),
                bool(self.tel and self.tel.get("in_atmo")),
                bool(self.tel and self.tel.get("in_ship")),
                bool(self.tel and self.tel.get("qt_dist_m") is not None and self.tel.get("qt_dist_m") <= 20000),
                bool(self.tel and self.tel.get("h2_pct") is not None),
                bool(self.tel and self.tel.get("server_health")),
                len(ores), bool(self.tel),
            )

        def _pick_nav_stop_idx(self, stops, step, tel, ph):
            aid = str(((self.data or {}).get("active") or {}).get("id") or "")
            return _pick_nav_stop_idx(stops, step, tel, ph, visit_tracker=self._visit_tracker, aid=aid)

        def _tel_idle_key(self, tel):
            if not tel:
                return None
            sp = tel.get("speed_ms")
            sp_k = None if sp is None else (round(sp / 100.0) if sp >= 100 else (0 if sp < 2.0 else round(sp / 10.0)))
            alt = tel.get("alt_m")
            alt_k = None if alt is None else round(alt / 500.0)
            c = tel.get("contract")
            c_k = (c.get("title"), c.get("obj"), c.get("done"), c.get("total")) if c else None
            return (
                tel.get("in_game", True), tel.get("in_menu", False), tel.get("in_combat", False),
                tel.get("in_ship", False), tel.get("phase"), tel.get("ship"), tel.get("loc"), tel.get("system"),
                tel.get("landed"), tel.get("doors_open"), tel.get("engines_on"), tel.get("master_mode"),
                tel.get("server_health"), tel.get("qt_state"), tel.get("qt_dest"),
                sp_k, alt_k, tel.get("session_profit"), c_k,
            )

        def set_telemetry(self, tel):
            prev_esc = self._esc_drag
            self.tel = tel
            if tel:
                act = (self.data or {}).get("active") or {}
                stops = act.get("stops") or []
                if stops:
                    st_i = max(0, min(len(stops) - 1, int(act.get("step") or 0)))
                    self._visit_tracker.update(str(act.get("id") or ""), stops, st_i, tel)
            vk = self._tel_vis_key(tel)
            ik = self._tel_idle_key(tel)
            # Im ESC-Menü von Star Citizen automatisch greif- & verschiebbar machen (nur wenn Auto Hide aus ist)
            esc_now = bool(tel and tel.get("in_game", True) and tel.get("in_menu", False) and not self.c.get("ovl_autohide", True))
            if esc_now != prev_esc:
                self._esc_drag = esc_now
                if not esc_now:
                    self._cancel_drag()
                self._layout_key = None
                if not self._should_auto_hide():
                    self._apply_flags(initial=False)
                self._sync_hover_timer()
            if ik != self._idle_key:
                self._idle_key = ik
                self._last_change_ts = time.monotonic()
                self._oled_dim = False
            if vk == self._vis_key and esc_now == prev_esc and self._auto_hidden == self._should_auto_hide():
                return
            self._vis_key = vk
            self._sync_visibility()
            if not self.isVisible():
                return
            lk = self._calc_layout_key()
            want_h = self._measure_h(self.width())
            if lk == self._layout_key and want_h == self.height():
                self.update()
            else:
                self._relayout()

        def _sync_hover_timer(self):
            want_ghost = self.isVisible() and self._eff_locked() and bool(self.c.get("ovl_ghost", True)) and not self._peeking and not os.environ.get("CD_OVL_SHOT")
            # Bei aktiver Wayland Live-Bridge nur während der Fade-Animation timern (0 Hz im Leerlauf!)
            use_event_pos = bool(os.environ.get("WAYLAND_DISPLAY")) and self._kwin_xy is not None
            target_mul = 0.05 if (want_ghost and self._hover_ghost) else 1.0
            animating = abs(self._ghost_mul - target_mul) > 0.008
            want_timer = want_ghost and (animating or not use_event_pos)
            if not want_ghost and (self._hover_ghost or self._ghost_mul < 0.99):
                self._hover_ghost = False
                self._ghost_mul = 1.0
                if self.isVisible():
                    self.update()
            if want_timer and not self._hover_timer.isActive():
                self._hover_timer.start()
            elif not want_timer and self._hover_timer.isActive():
                self._hover_timer.stop()

        def _should_auto_hide(self):
            if self._peeking or self._test_mode:
                return False
            if not self.c.get("ovl_autohide", True):
                return False
            # Wenn entsperrt (Smart Lock aus), sichtbar lassen zum freien Verschieben!
            if not self.locked:
                return False
            # 1. Außerhalb des Spiels (Alt-Tab auf Browser/Desktop) -> sofort verstecken (KWin, Hyprland & X11!)
            if self._sc_focused is False:
                return True
            if not self.tel:
                return False
            # 2. Ladebildschirm / Hauptmenü -> verstecken!
            if not self.tel.get("in_game", True):
                return True
            # 3. Ingame ESC Menü (bei aktivem Auto Hide + Smart Lock) -> verstecken!
            if self.tel.get("in_menu", False):
                return True
            # 4. Aktiver Kampf (Treffer/Rakete) -> verstecken, außer im Escape Strip!
            if self.tel.get("in_combat", False) and not self._in_escape_mode():
                return True
            return False

        def _sync_visibility(self):
            self._auto_hidden = self._should_auto_hide()
            want = (self._user_visible or self._peeking or self._test_mode) and not self._auto_hidden
            if want and not self.isVisible():
                self._hover_ghost = False
                self._ghost_mul = 1.0
                self._layout_key = None
                self._relayout()
                if self._use_layer_shell():
                    zone = str(self.c.get("ovl_zone") or "mid_right")
                    cxy = (self.c.get("ovl_x"), self.c.get("ovl_y")) if zone == "custom" and isinstance(self.c.get("ovl_x"), int) and isinstance(self.c.get("ovl_y"), int) else None
                    self.apply_wayland_placement(self._resolve_auto_screen(), zone, custom_xy=cxy, force_recreate=True, ensure_show=True)
                else:
                    self.show()
                    if keep_above_fn:
                        QTimer.singleShot(90, lambda: keep_above_fn(True))
                self._sync_hover_timer()
                self._sync_oled_timer()
            elif not want and self.isVisible():
                self._cancel_drag()
                self._hover_timer.stop()
                self._oled_timer.stop()
                self._hover_ghost = False
                self._ghost_mul = 1.0
                self.hide()
            else:
                self._sync_hover_timer()
                self._sync_oled_timer()

        def _tick_ghost(self):
            if not self.isVisible():
                self._hover_timer.stop()
                return
            ghost = False
            if self._eff_locked() and self.c.get("ovl_ghost", True) and not self._peeking:
                try:
                    pos = self._read_global_pointer()
                    if pos is not None:
                        g = self._overlay_screen_rect().adjusted(-14, -14, 14, 14)
                        ghost = g.contains(int(pos[0]), int(pos[1]))
                except Exception:
                    ghost = False
            self._hover_ghost = ghost
            target_mul = 0.05 if ghost else 1.0
            if abs(self._ghost_mul - target_mul) > 0.008:
                self._ghost_mul += (target_mul - self._ghost_mul) * 0.42
                if abs(self._ghost_mul - target_mul) <= 0.012:
                    self._ghost_mul = target_mul
                self.update()
            elif os.environ.get("WAYLAND_DISPLAY") and self._kwin_xy is not None:
                # Animation fertig -> auf Wayland mit Live-Bridge Timer stoppen (0 Hz im Leerlauf!)
                self._hover_timer.stop()

        def _tick_oled(self):
            if not self.isVisible() or not self.c.get("ovl_oled", False):
                if self._oled_dim or self._oled_shift != (0, 0):
                    self._oled_dim = False
                    self._oled_shift = (0, 0)
                    if self.isVisible():
                        self.update()
                return
            idle = time.monotonic() - self._last_change_ts
            want_dim = idle >= 180.0 and not self._peeking
            self._oled_tick = (self._oled_tick + 1) % 16
            if self._oled_tick % 4 == 0:
                idx = (self._oled_tick // 4) % 4
                self._oled_shift = [(0, 0), (2, 1), (0, -1), (-2, 0)][idx]
            if want_dim != self._oled_dim or self._oled_tick % 4 == 0:
                self._oled_dim = want_dim
                self.update()

        def toggle_picker(self):
            if not self.picker:
                self._was_locked_before_picker = bool(self.locked)
                if self.locked:
                    self.set_locked(False)
                self.picker = True
                self.sel = 0
                self._relayout()
            else:
                self.close_picker()

        def close_picker(self):
            if self.picker:
                self.picker = False
                was_lck = self._was_locked_before_picker
                self._was_locked_before_picker = False
                if was_lck and not self.locked:
                    self.set_locked(True)
                else:
                    self._relayout()

        def _measure_h(self, want_w):
            h = self._draw_content(None, want_w)
            scr = self._valid_screen(self._ls_screen) or self._valid_screen(self.screen()) or QApplication.primaryScreen()
            max_h = (scr.availableGeometry().height() - 48) if scr else 820
            return max(34, min(h, max_h))

        def _relayout(self):
            ph = self._phase()
            if self._is_zen():
                want_w = self.W_ZEN
            elif ph in ("mining", "salvage") and not self.picker and not self._want_cargo_grid():
                want_w = self.W_COMPACT
            else:
                want_w = self.W_CARD
            size_changed = False
            if self.width() != want_w:
                self.setFixedWidth(want_w)
                size_changed = True
            h = self._measure_h(want_w)
            if self.height() != h:
                self.setFixedHeight(h)
                size_changed = True
            self._layout_key = self._calc_layout_key()
            if size_changed:
                if self._ls_active:
                    _LAYERSHELL.update_size(self, want_w, h)
                self.resized.emit()
            self.update()

        def paintEvent(self, _ev):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing, True)
            p.setRenderHint(QPainter.TextAntialiasing, True)
            # Decoupled Alpha: normal slider dims ONLY surface fills; global opacity only for Ghost hover (5%) or OLED idle dim!
            mul = float(self._ghost_mul) * (0.55 if self._oled_dim else 1.0)
            p.setOpacity(max(0.04, min(1.0, mul)))
            if self._oled_shift != (0, 0):
                p.translate(self._oled_shift[0], self._oled_shift[1])
            self._draw_content(p, self.width())
            p.end()

        def _pal(self):
            th = "light" if self.c.get("ovl_theme") == "light" else "dark"
            return PALETTE[th]

        def _font(self, px, bold=False):
            f = QFont("Inter", -1)
            f.setPixelSize(px)
            f.setWeight(QFont.DemiBold if bold else QFont.Normal)
            return f

        def _moves(self, stop):
            out = []
            for m in (stop or {}).get("sell") or []:
                out.append((True, str(m.get("item") or "?"), int(m.get("qty") or 0), float(m.get("price") or 0), str(m.get("bx") or "")))
            for m in (stop or {}).get("buy") or []:
                out.append((False, str(m.get("item") or "?"), int(m.get("qty") or 0), float(m.get("price") or 0), str(m.get("bx") or "")))
            return out

        @staticmethod
        def _parse_crate_chips(bx, scu=0):
            raw = _CRATE_SCU_RE.sub("", str(bx or "")).strip()
            if not raw:
                return [f"{_fmt_num(scu)} SCU"] if int(scu or 0) > 0 else []
            out = []
            for part in _CRATE_SPLIT_RE.split(raw):
                part = part.strip()
                if not part:
                    continue
                m = _CRATE_PAIR_RE.match(part)
                if m:
                    out.append(f"{m.group(1)}× {m.group(2)} SCU")
                elif part.isdigit():
                    out.append(f"1× {part} SCU")
                else:
                    out.append(part if _CRATE_SCU_RE.search(part) else f"{part} SCU")
            return out

        def _draw_cargo_grid_block(self, p, pal, cm, x, y, w, f11, f11b, f12, f12b, box_fn, txt_fn, tw_fn):
            """Echter CargoDeck 3D-Frachtraum-Renderer im Flight Deck CAD Stil (Deck, Multi-Bay, Caterpillar, Hull Spindel)."""
            bays = cm.get("bays") or []
            kind = cm.get("kind") or "deck"
            max_h = max(1, min(16, int(cm.get("maxH") or 1)))
            seq_all = [q for q in (cm.get("seq") or []) if isinstance(q, dict)]
            max_stage = len(seq_all)
            if not self._grid_stage_manual:
                # Wenn noch gar nicht am Start-Stopp gelandet/zu Fuß angekommen (target_idx == 0) -> LEER starten!
                act = (self.data or {}).get("active") or {}
                stops_g = act.get("stops") or []
                step_g = max(0, min(len(stops_g) - 1, int(act.get("step") or 0))) if stops_g else 0
                ph_g = self._phase()
                t_idx_g = self._pick_nav_stop_idx(stops_g, step_g, self.tel, ph_g) if stops_g else 0
                cur_loc_g = str((self.tel or {}).get("loc") or "").strip()
                phys_at_start = bool(self.tel) and ((not self.tel.get("in_ship")) or (self.tel.get("landed") is True))
                at_start_g = bool(stops_g and phys_at_start and cur_loc_g and norm_loc_match(cur_loc_g, str(stops_g[0].get("name") or "")))
                has_cargo = (not self.tel) or (t_idx_g > 0) or at_start_g
                eff_stage = max_stage if has_cargo else 0
                if p is not None:
                    self._grid_stage = eff_stage
            else:
                eff_stage = max(0, min(max_stage, int(self._grid_stage)))
                if p is not None:
                    self._grid_stage = eff_stage

            def step_idx_of(step_val):
                sv = int(step_val or 0)
                for idx_s, sq_s in enumerate(seq_all):
                    if int(sq_s.get("s") or (idx_s + 1)) == sv:
                        return idx_s + 1
                return max(1, sv) if sv > 0 else 1

            # Header: Schiffsname + Ladeplan | Auto Load (falls Stopp unterstützt) | neutrale SCU Pill
            ship_n = str(cm.get("ship") or "").strip()
            head_lbl = f"{ship_n} · {tr_fn('ov_grid_head')}" if ship_n else tr_fn("ov_grid_head")
            loaded_scu = sum(int(q.get("scu") or 0) for q in seq_all[:eff_stage]) if seq_all else int(cm.get("used") or 0)
            cap_scu = max(1, int(cm.get("cap") or 1))
            meta_s = f"{_fmt_num(loaded_scu)} / {_fmt_num(cap_scu)} SCU"
            mpw = tw_fn(meta_s, f11b) + 14
            act_g = (self.data or {}).get("active") or {}
            stops_hdr = act_g.get("stops") or []
            st_hdr_i = max(0, min(len(stops_hdr) - 1, int(act_g.get("step") or 0))) if stops_hdr else 0
            cur_stop_al = _stop_auto_load(stops_hdr[st_hdr_i]) if stops_hdr else False
            al_w = (tw_fn(tr_fn("ov_autoload"), f11b) + 14) if cur_stop_al else 0
            txt_fn(head_lbl, f12b, pal["text"], x, y, max(40, w - mpw - al_w - (14 if cur_stop_al else 8)), 22)
            if cur_stop_al:
                alr = QRect(int(x + w - mpw - al_w - 5), int(y + 1), int(al_w), 20)
                box_fn(alr, pal["card2"], pal["line2"], 6)
                txt_fn(tr_fn("ov_autoload"), f11b, pal["good"], alr.x(), alr.y(), alr.width(), alr.height(), Qt.AlignCenter)
            mr = QRect(int(x + w - mpw), int(y + 1), int(mpw), 20)
            box_fn(mr, pal["card2"], pal["line2"], 6)
            txt_fn(meta_s, f11b, pal["text"], mr.x(), mr.y(), mr.width(), mr.height(), Qt.AlignCenter)
            y += 24

            # Dezenter Kapazitätsbalken (3px) + Schritt-für-Schritt Ladestufen (Leer -> 1. Ware -> 2. Ware, KEIN L1/L2/L3!)
            if p is not None:
                pct = max(0.0, min(1.0, loaded_scu / float(cap_scu)))
                tr_p = QPainterPath(); tr_p.addRoundedRect(QRectF(x, y, w, 3), 1.5, 1.5)
                p.fillPath(tr_p, QColor(pal["track"]))
                if pct > 0.01:
                    fp = QPainterPath(); fp.addRoundedRect(QRectF(x, y, max(4.0, w * pct), 3), 1.5, 1.5)
                    p.fillPath(fp, QColor(pal["accent"]))
            y += 8

            if seq_all:
                sx = x
                if not self._eff_locked():
                    # Kompakte ‹ / › Stepper zum Durchschalten der Ladestufen
                    for dlt, slbl in ((-1, "‹"), (1, "›")):
                        sr_b = QRect(int(sx), int(y), 22, 22)
                        en_b = (0 <= eff_stage + dlt <= max_stage)
                        box_fn(sr_b, pal["card2"] if en_b else pal["bg"], pal["line2"] if en_b else pal["line"], 6)
                        txt_fn(slbl, f12b, pal["text"] if en_b else pal["dim"], sr_b.x(), sr_b.y(), sr_b.width(), sr_b.height(), Qt.AlignCenter)
                        if p is not None and en_b:
                            self._hits.append((sr_b, "grid_stage", str(eff_stage + dlt)))
                        sx += 25
                # Leer-Pill + Stufen-Pills (1. Beryl, 2. Gold, ...) mit exakter Website-Warenfarbe
                stage_items = [(0, tr_fn("ov_empty"), None)]
                for si_q, q in enumerate(seq_all[:4], 1):
                    it_n = _clean_item_name(q.get("item") or f"#{si_q}")
                    col_q = commodity_color(it_n) if q.get("item") else (q.get("col") or STOP_COLS[(si_q - 1) % len(STOP_COLS)])
                    stage_items.append((si_q, f"{si_q}. {it_n[:11]}", col_q))
                for stg_i, stg_lbl, stg_col in stage_items:
                    sw_p = tw_fn(stg_lbl, f11b) + (22 if stg_col else 14)
                    if sx + sw_p > x + w:
                        break
                    pr_s = QRect(int(sx), int(y), int(sw_p), 22)
                    is_on = (eff_stage == stg_i)
                    box_fn(pr_s, pal["card2"] if is_on else pal["bg"], pal["line2"] if is_on else pal["line"], 6)
                    if stg_col and p is not None:
                        p.setPen(Qt.NoPen); p.setBrush(QColor(stg_col))
                        p.drawRoundedRect(QRectF(sx + 6, y + 7.5, 7, 7), 2, 2)
                    tx_off = 17 if stg_col else 0
                    txt_fn(stg_lbl, f11b, pal["text"] if is_on else (pal["muted"] if stg_i < eff_stage else pal["dim"]),
                           pr_s.x() + tx_off, pr_s.y(), pr_s.width() - tx_off - (4 if stg_col else 0), pr_s.height(),
                           Qt.AlignLeft | Qt.AlignVCenter if stg_col else Qt.AlignCenter)
                    if p is not None and not self._eff_locked():
                        self._hits.append((pr_s, "grid_stage", str(stg_i)))
                    sx += sw_p + 4
                y += 28

            gh = 204
            gr = QRect(x, y, w, gh)
            cam_m = self._grid_cam % 3
            f_tiny = self._fonts["10"]
            f_ch = self._fonts["11s"]

            if p is not None:
                is_light = (self.c.get("ovl_theme") == "light")
                dpr = max(1.0, float(self.devicePixelRatioF() or 1.0))
                pm_key = (self._cm_rev, cm.get("id"), cm.get("used"), len(cm.get("blocks") or ()), eff_stage, cam_m, is_light, int(w), int(gh), round(dpr, 2), tr_fn("ov_bow"), tr_fn("ov_ramp"))
                if self._grid_pm is not None and self._grid_pm_key == pm_key:
                    p.drawPixmap(QPointF(x, y), self._grid_pm)
                else:
                    p_orig = p
                    pm = QPixmap(max(1, round(w * dpr)), max(1, round(gh * dpr)))
                    pm.setDevicePixelRatio(dpr)
                    pm.fill(Qt.transparent)
                    p = QPainter(pm)
                    p.setRenderHint(QPainter.Antialiasing, True)
                    p.setRenderHint(QPainter.TextAntialiasing, True)
                    p.translate(-x, -y)

                    tok = {
                        "stage_bg": "#eef2f7", "stage_glow": (255, 255, 255, 210), "stage_dot": (13, 17, 23, 22),
                        "dk_top": "#e2e8f0", "dk_rim_l": "#c2cedd", "dk_rim_r": "#a7b6c9",
                        "dk_edge": (13, 17, 23, 58), "dk_in": (13, 17, 23, 26),
                        "dk_bulk": (154, 90, 6, 108), "dk_aisle": (13, 17, 23, 15),
                        "dk_ramp": (12, 117, 64, 178), "dk_lbl": (13, 17, 23, 138),
                        "bfl_top": "#edf2f8", "bfl_edge": "#cbd5e1", "bfl_grid": (13, 17, 23, 28),
                        "bfl_brk": (154, 90, 6, 170),
                        "sp_t": "#d6dfe9", "sp_bh": "#e9eef5", "sp_l": "#bcc8d8", "sp_r": "#9aa9bd",
                        "sp_b": "#7d8da3", "sp_bb": "#8a9ab0", "sp_cap": "#94a3b8", "sp_inset": "#475569",
                        "sp_edge": (13, 17, 23, 54), "sp_seam": (13, 17, 23, 44),
                        "sp_ct": "#8d9db3", "sp_cbh": "#aebcd0", "sp_cl": "#728298", "sp_cr": "#5b6a80", "sp_cb": "#465368",
                        "sp_cedge": (154, 90, 6, 95), "sp_gold": (154, 90, 6, 230),
                        "slot_plate": (154, 90, 6, 24), "slot_fill": (154, 90, 6, 12),
                        "slot_edge": (154, 90, 6, 118), "slot_bk": (13, 17, 23, 34),
                        "slot_brk": (154, 90, 6, 225), "slot_lbl": (154, 90, 6, 195),
                        "bx_hi": (255, 255, 255, 165), "bx_rib": (13, 17, 23, 52),
                        "bx_lbl": (10, 12, 16, 215), "bx_lbl_inv": (255, 255, 255, 235),
                    } if is_light else {
                        "stage_bg": "#09090a", "stage_glow": (226, 168, 75, 16), "stage_dot": (243, 243, 244, 15),
                        "dk_top": "#141416", "dk_rim_l": "#222226", "dk_rim_r": "#18181b",
                        "dk_edge": (243, 243, 244, 42), "dk_in": (243, 243, 244, 20),
                        "dk_bulk": (226, 168, 75, 88), "dk_aisle": (243, 243, 244, 12),
                        "dk_ramp": (56, 201, 122, 175), "dk_lbl": (243, 243, 244, 130),
                        "bfl_top": "#18191d", "bfl_edge": "#101114", "bfl_grid": (243, 243, 244, 24),
                        "bfl_brk": (226, 168, 75, 158),
                        "sp_t": "#3c3c42", "sp_bh": "#505058", "sp_l": "#2d2d32", "sp_r": "#202024",
                        "sp_b": "#161619", "sp_bb": "#1b1b1f", "sp_cap": "#27272c", "sp_inset": "#111114",
                        "sp_edge": (243, 243, 244, 38), "sp_seam": (7, 7, 8, 128),
                        "sp_ct": "#313136", "sp_cbh": "#46464d", "sp_cl": "#232327", "sp_cr": "#19191c", "sp_cb": "#111114",
                        "sp_cedge": (226, 168, 75, 68), "sp_gold": (226, 168, 75, 224),
                        "slot_plate": (226, 168, 75, 20), "slot_fill": (226, 168, 75, 9),
                        "slot_edge": (226, 168, 75, 96), "slot_bk": (243, 243, 244, 28),
                        "slot_brk": (226, 168, 75, 210), "slot_lbl": (226, 168, 75, 185),
                        "bx_hi": (255, 252, 245, 98), "bx_rib": (7, 7, 8, 78),
                        "bx_lbl": (10, 12, 16, 212), "bx_lbl_inv": (248, 248, 250, 225),
                    }

                    def qcol(v):
                        return QColor(*v) if isinstance(v, tuple) else QColor(v)

                    _mix_memo = {}
                    def mix_rgb(hx, pct, tr, tg, tb):
                        mk = (hx, pct, tr, tg, tb)
                        hit_m = _mix_memo.get(mk)
                        if hit_m is not None:
                            return hit_m
                        c = QColor(hx)
                        w1 = pct / 100.0
                        w0 = 1.0 - w1
                        res_c = QColor(
                            max(0, min(255, round(c.red() * w1 + tr * w0))),
                            max(0, min(255, round(c.green() * w1 + tg * w0))),
                            max(0, min(255, round(c.blue() * w1 + tb * w0))),
                        )
                        _mix_memo[mk] = res_c
                        return res_c

                    def is_dark_qcol(c):
                        lum = (0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue()) / 255.0
                        return lum < 0.48

                    stop_col = {int(st.get("n") or 0): st.get("col") for st in (cm.get("stops") or []) if isinstance(st, dict)}
                    seq_by_step = {}
                    for si, q in enumerate(cm.get("seq") or []):
                        if isinstance(q, dict):
                            seq_by_step[int(q.get("s") or (si + 1))] = q
                    def block_hex(stn, stepn=0):
                        sq = seq_by_step.get(int(stepn or 0))
                        if sq and sq.get("item"):
                            return commodity_color(sq["item"])
                        if sq and sq.get("col"):
                            return sq["col"]
                        return stop_col.get(int(stn or 0)) or STOP_COLS[max(0, int(stn or 1) - 1) % len(STOP_COLS)]

                    by_bay = {}
                    for bl in (cm.get("blocks") or []):
                        if not isinstance(bl, list) or len(bl) < 10:
                            continue
                        by_bay.setdefault(int(bl[0]), []).append(bl)

                    p.save()
                    stage_path = QPainterPath()
                    stage_path.addRoundedRect(QRectF(gr).adjusted(0.5, 0.5, -0.5, -0.5), 10, 10)
                    p.fillPath(stage_path, QColor(tok["stage_bg"]))
                    p.setClipPath(stage_path)

                    # Subtiler CargoDeck Radial-Lichtkegel + 18px CAD-Punktraster (.cdd-stage)
                    rad_g = QRadialGradient(QPointF(x + w * 0.5, y + gh * 0.48), max(w, gh) * 0.62)
                    rad_g.setColorAt(0.0, qcol(tok["stage_glow"]))
                    rad_g.setColorAt(0.75, QColor(0, 0, 0, 0))
                    p.fillRect(gr, rad_g)
                    p.setPen(Qt.NoPen)
                    p.setBrush(qcol(tok["stage_dot"]))
                    for dy_d in range(y + 12, y + gh - 6, 18):
                        for dx_d in range(x + 12, x + w - 6, 18):
                            p.drawEllipse(QPointF(dx_d, dy_d), 0.75, 0.75)

                    # Kamera-Winkel (Standard 3D Iso, Gegenwinkel, Draufsicht)
                    if cam_m == 2:
                        yaw_deg, pitch_deg = 0.0, 82.0
                    elif cam_m == 1:
                        yaw_deg, pitch_deg = (40.0, 26.0) if kind in ("cat", "hull") else (34.0, 29.0)
                    else:
                        if kind == "cat":
                            yaw_deg, pitch_deg = -46.0, 26.0
                        elif kind == "hull":
                            yaw_deg, pitch_deg = -42.0, 25.0
                        else:
                            yaw_deg, pitch_deg = -34.0, 29.0

                    ry_r, rp_r = math.radians(yaw_deg), math.radians(pitch_deg)
                    sy, cyw = math.sin(ry_r), math.cos(ry_r)
                    sp, cp = math.sin(rp_r), math.cos(rp_r)
                    vx, vy, vz = sy * cp, sp, cyw * cp
                    f0 = 1 if vx >= 0 else 0
                    f1 = 1 if vy >= 0 else 0
                    f2 = 1 if vz >= 0 else 0

                    def raw3d(wx, wy, wz):
                        px = wx * cyw - wz * sy
                        py = wx * sy * sp - wy * cp + wz * cyw * sp
                        return px, py

                    def side_shade(nx, ny, nz):
                        n_r = nx * cyw - nz * sy
                        n_v = nx * sy + nz * cyw
                        sh = max(60, min(84, round(71 - n_r * 11 + n_v * 3)))
                        return sh, min(92, sh + 8)

                    def draw_face_label(p0, p1, p2, p3, text, color, is_side=False, scale_cap=1.18, min_sc=0.34):
                        if not text:
                            return
                        u0x, u0y = p1.x() - p0.x(), p1.y() - p0.y()
                        v0x, v0y = p3.x() - p0.x(), p3.y() - p0.y()
                        l0 = math.hypot(u0x, u0y)
                        l1 = math.hypot(v0x, v0y)
                        if is_side:
                            # Bei Seitenwänden ist p0->p1 immer die horizontale Längsachse, p0->p3 die vertikale Achse
                            ux, uy, vx_l, vy_l, lu, lv = u0x, u0y, v0x, v0y, l0, l1
                        else:
                            if l0 >= l1:
                                ux, uy, vx_l, vy_l, lu, lv = u0x, u0y, v0x, v0y, l0, l1
                            else:
                                ux, uy, vx_l, vy_l, lu, lv = v0x, v0y, u0x, u0y, l1, l0
                        if lu < 13.0 or lv < 7.5:
                            return
                        ux /= lu; uy /= lu; vx_l /= lv; vy_l /= lv
                        sin_t = abs(ux * vy_l - uy * vx_l)
                        eff_v = lv * sin_t
                        if sin_t < 0.28 or eff_v < 7.5:
                            return
                        if is_side:
                            if vy_l < 0:
                                vx_l, vy_l = -vx_l, -vy_l
                            if ux * vy_l - uy * vx_l < 0:
                                ux, uy = -ux, -uy
                        else:
                            if ux < -0.001 or (abs(ux) <= 0.001 and uy < 0):
                                ux, uy = -ux, -uy
                            if ux * vy_l - uy * vx_l < 0:
                                vx_l, vy_l = -vx_l, -vy_l
                        cx = (p0.x() + p2.x()) * 0.5
                        cy = (p0.y() + p2.y()) * 0.5
                        base_px = 14.0
                        ref_w = max(len(text) * 8.4, 15.0)
                        ref_h = 13.0
                        sc = min((lu * 0.72) / ref_w, (eff_v * 0.72) / ref_h, scale_cap)
                        if sc < min_sc:
                            return
                        xf = QTransform(sc * ux, sc * uy, sc * vx_l, sc * vy_l, cx, cy)
                        p.save()
                        p.setTransform(xf, True)
                        p.setFont(self._fonts["14b"])
                        p.setPen(color)
                        p.drawText(QRectF(-ref_w, -10.0, ref_w * 2.0, 20.0), Qt.AlignCenter, text)
                        p.restore()

                    def topo_sort_3d(items):
                        n = len(items)
                        if n <= 1:
                            return items
                        v_arr = (vx, vy, vz)
                        adj = [[] for _ in range(n)]
                        indeg = [0] * n
                        eps = 1e-3
                        depths = []
                        for it in items:
                            a1, a2 = it[0], it[1]
                            depths.append(((a1[0] + a2[0]) * 0.5 * vx) + ((a1[1] + a2[1]) * 0.5 * vy) + ((a1[2] + a2[2]) * 0.5 * vz))
                        for i in range(n):
                            a1, a2 = items[i][0], items[i][1]
                            for j in range(i + 1, n):
                                b1, b2 = items[j][0], items[j][1]
                                i_beh = False
                                j_beh = False
                                for k in range(3):
                                    vk = v_arr[k]
                                    if vk > 1e-4:
                                        if a2[k] <= b1[k] + eps: i_beh = True
                                        elif b2[k] <= a1[k] + eps: j_beh = True
                                    elif vk < -1e-4:
                                        if a1[k] >= b2[k] - eps: i_beh = True
                                        elif b1[k] >= a2[k] - eps: j_beh = True
                                if i_beh and not j_beh:
                                    adj[i].append(j); indeg[j] += 1
                                elif j_beh and not i_beh:
                                    adj[j].append(i); indeg[i] += 1
                        avail = [(depths[i], i) for i in range(n) if indeg[i] == 0]
                        heapq.heapify(avail)
                        out = []
                        while avail:
                            _d, u = heapq.heappop(avail)
                            out.append(items[u])
                            for nxt in adj[u]:
                                indeg[nxt] -= 1
                                if indeg[nxt] == 0:
                                    heapq.heappush(avail, (depths[nxt], nxt))
                        if len(out) < n:
                            seen = set(id(it) for it in out)
                            rem = sorted([i for i in range(n) if id(items[i]) not in seen], key=lambda i: depths[i])
                            for i in rem:
                                out.append(items[i])
                        return out

                    def draw_crate_3d(proj, x0, y0, z0, x1, y1, z1, hx, scu_val, ghost=False, stamp_side=False):
                        if ghost:
                            gc = QColor(hx); gc.setAlpha(68)
                            gf = QColor(hx); gf.setAlpha(16)
                            fx = x1 if f0 else x0; fy = y1 if f1 else y0; fz = z1 if f2 else z0
                            p.setBrush(gf)
                            p.setPen(QPen(gc, 0.75, Qt.DashLine))
                            p.drawPolygon(QPolygonF([proj(x0, fy, z0), proj(x1, fy, z0), proj(x1, fy, z1), proj(x0, fy, z1)]))
                            p.setBrush(Qt.NoBrush)
                            p.drawPolygon(QPolygonF([proj(fx, y0, z0), proj(fx, y0, z1), proj(fx, y1, z1), proj(fx, y1, z0)]))
                            p.drawPolygon(QPolygonF([proj(x0, y0, fz), proj(x1, y0, fz), proj(x1, y1, fz), proj(x0, y1, fz)]))
                            return

                        fx = x1 if f0 else x0; fy = y1 if f1 else y0; fz = z1 if f2 else z0
                        s0_n = 1.0 if f0 else -1.0
                        s2_n = 1.0 if f2 else -1.0
                        sh0, sh0l = side_shade(s0_n, 0.0, 0.0)
                        sh2, sh2l = side_shade(0.0, 0.0, s2_n)

                        top_col = mix_rgb(hx, 82 if is_light else 86, 255, 255 if is_light else 248, 255 if is_light else 235)
                        col_x = mix_rgb(hx, sh0l if is_light else sh0, 23 if is_light else 12, 27 if is_light else 15, 36 if is_light else 20)
                        col_z = mix_rgb(hx, sh2l if is_light else sh2, 23 if is_light else 12, 27 if is_light else 15, 36 if is_light else 20)
                        str_col = mix_rgb(hx, 36 if is_light else 26, 21 if is_light else 9, 23 if is_light else 10, 28 if is_light else 12)

                        q_x = [proj(fx, y0, z0), proj(fx, y0, z1), proj(fx, y1, z1), proj(fx, y1, z0)]
                        q_z = [proj(x0, y0, fz), proj(x1, y0, fz), proj(x1, y1, fz), proj(x0, y1, fz)]
                        q_t = [proj(x0, fy, z0), proj(x1, fy, z0), proj(x1, fy, z1), proj(x0, fy, z1)]

                        faces = sorted([(sh0, q_x, col_x, "x"), (sh2, q_z, col_z, "z"), (100, q_t, top_col, "t")], key=lambda ff: ff[0])
                        pen_s = QPen(str_col, 0.85, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin)
                        for _ord, qpts, fcol, _ax in faces:
                            p.setBrush(fcol)
                            p.setPen(pen_s)
                            p.drawPolygon(QPolygonF(qpts))

                        # Vordere Deckel-Glanzkante (.bx-hi)
                        p_mid = proj(fx, fy, fz)
                        p_a = proj(x0 if f0 else x1, fy, fz)
                        p_b = proj(fx, fy, z0 if f2 else z1)
                        p.setBrush(Qt.NoBrush)
                        p.setPen(QPen(qcol(tok["bx_hi"]), 0.95, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
                        p.drawLine(p_a, p_mid)
                        p.drawLine(p_mid, p_b)

                        # Feine Industrie-Container-Sicken (.bx-rib) ab 8 SCU
                        dx_u, dy_u, dz_u = x1 - x0, y1 - y0, z1 - z0
                        if scu_val >= 8 and max(dx_u, dz_u) >= 1.6:
                            p.setPen(QPen(qcol(tok["bx_rib"]), 0.7))
                            if dz_u >= dx_u:
                                for fr in (0.14, 0.86):
                                    zz = z0 + dz_u * fr
                                    p.drawLine(proj(x0, fy, zz), proj(x1, fy, zz))
                                n_rib = 3 if dz_u >= 3.2 else 1
                                for ri in range(1, n_rib + 1):
                                    zz = z0 + dz_u * ri / (n_rib + 1)
                                    p.drawLine(proj(fx, y0 + dy_u * 0.14, zz), proj(fx, y1 - dy_u * 0.14, zz))
                            else:
                                for fr in (0.14, 0.86):
                                    xx = x0 + dx_u * fr
                                    p.drawLine(proj(xx, fy, z0), proj(xx, fy, z1))
                                n_rib = 3 if dx_u >= 3.2 else 1
                                for ri in range(1, n_rib + 1):
                                    xx = x0 + dx_u * ri / (n_rib + 1)
                                    p.drawLine(proj(xx, y0 + dy_u * 0.14, fz), proj(xx, y1 - dy_u * 0.14, fz))

                        # Perspektivisch aufgedruckter SCU-Stempel (Kontrast gegen echte schattierte Flächenfarbe!)
                        lbl_t = str(int(scu_val))
                        lbl_c_top = qcol(tok["bx_lbl_inv"] if is_dark_qcol(top_col) else tok["bx_lbl"])
                        draw_face_label(q_t[0], q_t[1], q_t[2], q_t[3], lbl_t, lbl_c_top, is_side=False)
                        if stamp_side:
                            # p0->p1 = obere horizontale Kante (Z bei q_x, X bei q_z), p0->p3 = vertikale Kante (oben -> unten)
                            if dz_u >= dx_u:
                                lbl_c_side = qcol(tok["bx_lbl_inv"] if is_dark_qcol(col_x) else tok["bx_lbl"])
                                draw_face_label(q_x[3], q_x[2], q_x[1], q_x[0], lbl_t, lbl_c_side, is_side=True, scale_cap=0.86)
                            else:
                                lbl_c_side = qcol(tok["bx_lbl_inv"] if is_dark_qcol(col_z) else tok["bx_lbl"])
                                draw_face_label(q_z[3], q_z[2], q_z[1], q_z[0], lbl_t, lbl_c_side, is_side=True, scale_cap=0.86)

                    def draw_slot_box_3d(proj, x1, y1, z1, x2, y2, z2, full=True, arm_plate=-1, scu_wm=0):
                        C = [
                            proj(x1, y1, z1), proj(x2, y1, z1), proj(x2, y2, z1), proj(x1, y2, z1),
                            proj(x1, y1, z2), proj(x2, y1, z2), proj(x2, y2, z2), proj(x1, y2, z2),
                        ]
                        def corner(i0, i1, i2):
                            return C[(4 if i2 else 0) + ((2 if i0 else 3) if i1 else (1 if i0 else 0))]

                        if full:
                            p.setPen(Qt.NoPen)
                            if arm_plate >= 0:
                                p.setBrush(qcol(tok["slot_plate"]))
                                if arm_plate == 0:
                                    bq = [corner(0, 0, 0), corner(1, 0, 0), corner(1, 0, 1), corner(0, 0, 1)]
                                elif arm_plate == 1:
                                    bq = [corner(0, 0, 0), corner(0, 1, 0), corner(0, 1, 1), corner(0, 0, 1)]
                                elif arm_plate == 2:
                                    bq = [corner(0, 1, 0), corner(1, 1, 0), corner(1, 1, 1), corner(0, 1, 1)]
                                else:
                                    bq = [corner(1, 0, 0), corner(1, 1, 0), corner(1, 1, 1), corner(1, 0, 1)]
                                p.drawPolygon(QPolygonF(bq))
                            p.setBrush(qcol(tok["slot_fill"]))
                            p.drawPolygon(QPolygonF([corner(f0, 0, 0), corner(f0, 1, 0), corner(f0, 1, 1), corner(f0, 0, 1)]))
                            p.drawPolygon(QPolygonF([corner(0, f1, 0), corner(1, f1, 0), corner(1, f1, 1), corner(0, f1, 1)]))
                            p.drawPolygon(QPolygonF([corner(0, 0, f2), corner(1, 0, f2), corner(1, 1, f2), corner(0, 1, f2)]))

                        # Hintere Kanten gestrichelt
                        p.setBrush(Qt.NoBrush)
                        p.setPen(QPen(qcol(tok["slot_bk"]), 0.65, Qt.DashLine))
                        c_bk = corner(1 - f0, 1 - f1, 1 - f2)
                        p.drawLine(c_bk, corner(f0, 1 - f1, 1 - f2))
                        p.drawLine(c_bk, corner(1 - f0, f1, 1 - f2))
                        p.drawLine(c_bk, corner(1 - f0, 1 - f1, f2))

                        # Sichtbare Blueprint-Kanten
                        ed_col = qcol(tok["slot_edge"])
                        if not full:
                            ed_col.setAlpha(int(ed_col.alpha() * 0.55))
                        p.setPen(QPen(ed_col, 0.85, Qt.DashLine))
                        edges = [
                            ((0, 0, 0), (1, 0, 0)), ((0, 1, 0), (1, 1, 0)), ((0, 0, 1), (1, 0, 1)), ((0, 1, 1), (1, 1, 1)),
                            ((0, 0, 0), (0, 1, 0)), ((1, 0, 0), (1, 1, 0)), ((0, 0, 1), (0, 1, 1)), ((1, 0, 1), (1, 1, 1)),
                            ((0, 0, 0), (0, 0, 1)), ((1, 0, 0), (1, 0, 1)), ((0, 1, 0), (0, 1, 1)), ((1, 1, 0), (1, 1, 1)),
                        ]
                        for ea, eb in edges:
                            if (ea == (1 - f0, 1 - f1, 1 - f2)) or (eb == (1 - f0, 1 - f1, 1 - f2)):
                                continue
                            p.drawLine(corner(*ea), corner(*eb))

                        # Goldene CAD-Eckklammern (.bslot-brk)
                        bl = min(0.58, 0.26 * min(max(0.2, x2 - x1), max(0.2, y2 - y1), max(0.2, z2 - z1)))
                        brk_c = qcol(tok["slot_brk"])
                        if not full:
                            brk_c.setAlpha(int(brk_c.alpha() * 0.72))
                        p.setPen(QPen(brk_c, 1.35 if full else 1.05, Qt.SolidLine, Qt.SquareCap))
                        for ix in (0, 1):
                            for iy in (0, 1):
                                for iz in (0, 1):
                                    if ix == 1 - f0 and iy == 1 - f1 and iz == 1 - f2:
                                        continue
                                    if not full and iy == 0:
                                        continue
                                    cx = x2 if ix else x1; cy = y2 if iy else y1; cz = z2 if iz else z1
                                    op = proj(cx, cy, cz)
                                    p.drawLine(proj(cx + (-bl if ix else bl), cy, cz), op)
                                    p.drawLine(op, proj(cx, cy + (-bl if iy else bl), cz))
                                    p.drawLine(op, proj(cx, cy, cz + (-bl if iz else bl)))

                        if full and scu_wm >= 16 and arm_plate < 0:
                            wm_c = qcol(tok["slot_lbl"]); wm_c.setAlpha(int(wm_c.alpha() * 0.85))
                            draw_face_label(corner(0, f1, 0), corner(1, f1, 0), corner(1, f1, 1), corner(0, f1, 1), f"+{scu_wm}", wm_c, is_side=False, scale_cap=0.72)

                    ax, ay, aw, ah = float(x + 8), float(y + 8), float(w - 16), float(gh - 16)

                    if kind == "hull":
                        # Echte 3D-isometrische MISC Hull Spindel mit 8-Eck-Träger, Gold-Collars, Mag-Lock-Klemmen & 3D-Container-Armen
                        rings = {}
                        for bi, b in enumerate(bays):
                            rings.setdefault(int(b.get("ring") or 0), []).append((bi, b, by_bay.get(bi, [])))
                        r_list = sorted(rings.items())[:3]
                        if not r_list:
                            r_list = [(0, [])]

                        sp_r = 1.02
                        col_r = 1.32
                        arm_r0 = 1.62
                        arm_depth = 2.40
                        arm_w = 2.40
                        arm_len = 3.80
                        ring_gap = 2.15
                        nose_l = 2.40
                        stern_l = 2.10

                        total_r = len(r_list)
                        total_z = nose_l + total_r * arm_len + max(0, total_r - 1) * ring_gap + stern_l
                        z_cur = -total_z * 0.5

                        # 8-Eck-Profil für Spindel & Collars
                        def oct_ring(r):
                            s = r * 0.70
                            verts = [(-s, r), (s, r), (r, s), (r, -s), (s, -r), (-s, -r), (-r, -s), (-r, s)]
                            inv_s = 0.7071
                            norms = [(0, 1, False), (inv_s, inv_s, True), (1, 0, False), (inv_s, -inv_s, True),
                                     (0, -1, False), (-inv_s, -inv_s, True), (-1, 0, False), (-inv_s, inv_s, True)]
                            return verts, norms

                        def spine_col(nx, ny, is_bev, is_col):
                            if is_col:
                                if ny > 0.8: return tok["sp_ct"]
                                if is_bev and ny > 0: return tok["sp_cbh"]
                                if nx < -0.8: return tok["sp_cl"]
                                if nx > 0.8: return tok["sp_cr"]
                                return tok["sp_cb"]
                            if ny > 0.8: return tok["sp_t"]
                            if is_bev and ny > 0: return tok["sp_bh"]
                            if nx < -0.8: return tok["sp_l"]
                            if nx > 0.8: return tok["sp_r"]
                            if is_bev and ny < 0: return tok["sp_bb"]
                            return tok["sp_b"]

                        world_pts = []
                        items = []
                        ring_centers = []

                        def add_slice(r1, r2, z1, z2, stype, cap_f=False, cap_b=False):
                            rm = max(r1, r2)
                            for sx in (-rm, rm):
                                for sy_p in (-rm, rm):
                                    world_pts.append((sx, sy_p, z1))
                                    world_pts.append((sx, sy_p, z2))
                            def draw_fn(proj):
                                v1, n1 = oct_ring(r1)
                                v2, _n2 = oct_ring(r2)
                                is_col = (stype == "collar")
                                dz = max(0.1, z2 - z1)
                                edge_c = qcol(tok["sp_cedge"] if is_col else tok["sp_edge"])
                                for i in range(8):
                                    j = (i + 1) % 8
                                    nx, ny, is_bev = n1[i]
                                    slope = (r2 - r1) / dz
                                    nlen = math.hypot(nx, ny, slope) or 1.0
                                    ux, uy, uz = nx / nlen, ny / nlen, -slope / nlen
                                    if ux * vx + uy * vy + uz * vz <= 0.001:
                                        continue
                                    poly = QPolygonF([proj(v1[i][0], v1[i][1], z1), proj(v1[j][0], v1[j][1], z1),
                                                      proj(v2[j][0], v2[j][1], z2), proj(v2[i][0], v2[i][1], z2)])
                                    p.setBrush(QColor(spine_col(nx, ny, is_bev, is_col)))
                                    p.setPen(QPen(edge_c, 0.7))
                                    p.drawPolygon(poly)
                                    if is_col:
                                        ma = proj((v1[i][0] + v2[i][0]) * 0.5, (v1[i][1] + v2[i][1]) * 0.5, (z1 + z2) * 0.5)
                                        mb = proj((v1[j][0] + v2[j][0]) * 0.5, (v1[j][1] + v2[j][1]) * 0.5, (z1 + z2) * 0.5)
                                        p.setPen(QPen(qcol(tok["sp_gold"]), 1.25, Qt.SolidLine, Qt.RoundCap))
                                        p.drawLine(ma, mb)
                                    elif stype == "beam" and not is_bev and dz >= 1.4:
                                        p.setPen(QPen(qcol(tok["sp_seam"]), 0.65))
                                        for fr in (0.34, 0.66):
                                            qa = proj(v1[i][0] + (v1[j][0] - v1[i][0]) * fr, v1[i][1] + (v1[j][1] - v1[i][1]) * fr, z1)
                                            qb = proj(v2[i][0] + (v2[j][0] - v2[i][0]) * fr, v2[i][1] + (v2[j][1] - v2[i][1]) * fr, z2)
                                            p.drawLine(qa, qb)
                                    if stype == "nose" and ny > 0.75:
                                        def lerp_n(u, t):
                                            xa = v1[i][0] + (v1[j][0] - v1[i][0]) * u
                                            ya = v1[i][1] + (v1[j][1] - v1[i][1]) * u
                                            xb = v2[i][0] + (v2[j][0] - v2[i][0]) * u
                                            yb = v2[i][1] + (v2[j][1] - v2[i][1]) * u
                                            return proj(xa + (xb - xa) * t, ya + (yb - ya) * t, z1 + dz * t)
                                        p.setPen(QPen(qcol(tok["sp_gold"]), 1.45, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
                                        for t0 in (0.28, 0.56):
                                            p.drawPolyline(QPolygonF([lerp_n(0.22, t0 + 0.22), lerp_n(0.50, t0), lerp_n(0.78, t0 + 0.22)]))
                                if cap_f and vz < -0.015:
                                    p.setBrush(QColor(tok["sp_cap"])); p.setPen(QPen(edge_c, 0.8))
                                    p.drawPolygon(QPolygonF([proj(vx0, vy0, z1) for vx0, vy0 in v1]))
                                    p.setBrush(QColor(tok["sp_inset"])); p.setPen(QPen(qcol(tok["sp_cedge"]), 0.7))
                                    p.drawPolygon(QPolygonF([proj(vx0 * 0.56, vy0 * 0.56, z1) for vx0, vy0 in v1]))
                                if cap_b and vz > 0.015:
                                    p.setBrush(QColor(tok["sp_cap"])); p.setPen(QPen(edge_c, 0.8))
                                    p.drawPolygon(QPolygonF([proj(vx0, vy0, z2) for vx0, vy0 in v2]))
                                    p.setBrush(QColor(tok["sp_inset"])); p.setPen(QPen(qcol(tok["sp_cedge"]), 0.7))
                                    p.drawPolygon(QPolygonF([proj(vx0 * 0.56, vy0 * 0.56, z2) for vx0, vy0 in v2]))
                            items.append(((-rm, -rm, z1), (rm, rm, z2), draw_fn))

                        def add_clamp(a1, a2):
                            def draw_fn(proj):
                                x0c, y0c, z0c = a1; x1c, y1c, z1c = a2
                                fxc = x1c if f0 else x0c; fyc = y1c if f1 else y0c; fzc = z1c if f2 else z0c
                                p.setPen(QPen(qcol(tok["sp_cedge"]), 0.7))
                                p.setBrush(QColor(tok["sp_cr"]))
                                p.drawPolygon(QPolygonF([proj(fxc, y0c, z0c), proj(fxc, y1c, z0c), proj(fxc, y1c, z1c), proj(fxc, y0c, z1c)]))
                                p.setBrush(QColor(tok["sp_cl"]))
                                p.drawPolygon(QPolygonF([proj(x0c, y0c, fzc), proj(x1c, y0c, fzc), proj(x1c, y1c, fzc), proj(x0c, y1c, fzc)]))
                                p.setBrush(QColor(tok["sp_ct"]))
                                p.drawPolygon(QPolygonF([proj(x0c, fyc, z0c), proj(x1c, fyc, z0c), proj(x1c, fyc, z1c), proj(x0c, fyc, z1c)]))
                            items.append((a1, a2, draw_fn))

                        # Bug-Nase
                        add_slice(0.76, sp_r, z_cur, z_cur + nose_l, "nose", cap_f=True)
                        z_cur += nose_l

                        for ri, (rk, arms) in enumerate(r_list):
                            rz0 = z_cur
                            rz1 = z_cur + arm_len
                            rz_mid = (rz0 + rz1) * 0.5
                            ring_centers.append((f"R{rk + 1}", rz_mid))
                            # Spindel + vorderer/hinterer Collar im Ring
                            col_t = 0.56
                            add_slice(col_r, col_r, rz0, rz0 + col_t, "collar")
                            add_slice(sp_r, sp_r, rz0 + col_t, rz1 - col_t, "beam")
                            add_slice(col_r, col_r, rz1 - col_t, rz1, "collar")

                            # Arm-Zuordnung 0=Oben(+Y), 1=Rechts(+X), 2=Unten(-Y), 3=Links(-X); arm>=4 sauber modulo 4
                            def _safe_int(val, fb):
                                if val is None or val == "": return fb
                                try: return int(val)
                                except (TypeError, ValueError): return fb
                            arm_map = {}
                            arm_counts = {}
                            for ai, (bi, ab, ablks) in enumerate(arms):
                                raw_a = _safe_int(ab.get("arm"), -1)
                                a_idx = (raw_a % 4) if raw_a >= 0 else (ai % 4)
                                col = _safe_int(ab.get("col"), arm_counts.get(a_idx, 0))
                                if col < 0: col = arm_counts.get(a_idx, 0)
                                while (a_idx, col) in arm_map:
                                    col += 1
                                arm_counts[a_idx] = max(arm_counts.get(a_idx, 0), col + 1)
                                arm_map[(a_idx, col)] = (ab, ablks)

                            cl_a, cl_b, cl_th = 1.06, arm_r0 - 0.04, 0.34
                            for a_idx in range(4):
                                # Mag-Lock Klemme an jedem Ring-Arm
                                if a_idx == 0:
                                    add_clamp((-cl_th, cl_a, rz_mid - cl_th), (cl_th, cl_b, rz_mid + cl_th))
                                elif a_idx == 1:
                                    add_clamp((cl_a, -cl_th, rz_mid - cl_th), (cl_b, cl_th, rz_mid + cl_th))
                                elif a_idx == 2:
                                    add_clamp((-cl_th, -cl_b, rz_mid - cl_th), (cl_th, -cl_a, rz_mid + cl_th))
                                else:
                                    add_clamp((-cl_b, -cl_th, rz_mid - cl_th), (-cl_a, cl_th, rz_mid + cl_th))

                                col_entries = sorted((col, v[0], v[1]) for (aa, col), v in arm_map.items() if aa == a_idx)
                                if not col_entries:
                                    col_entries = [(0, None, [])]
                                col_gap = 0.22
                                for ci, (_col, ab, ablks) in enumerate(col_entries):
                                    r_lo_b = arm_r0 + ci * (arm_depth + col_gap)
                                    r_hi_b = r_lo_b + arm_depth
                                    if a_idx == 0:
                                        bx1, by1, bz1 = -arm_w * 0.5, r_lo_b, rz0 + 0.14
                                        bx2, by2, bz2 = arm_w * 0.5, r_hi_b, rz1 - 0.14
                                    elif a_idx == 1:
                                        bx1, by1, bz1 = r_lo_b, -arm_w * 0.5, rz0 + 0.14
                                        bx2, by2, bz2 = r_hi_b, arm_w * 0.5, rz1 - 0.14
                                    elif a_idx == 2:
                                        bx1, by1, bz1 = -arm_w * 0.5, -r_hi_b, rz0 + 0.14
                                        bx2, by2, bz2 = arm_w * 0.5, -r_lo_b, rz1 - 0.14
                                    else:
                                        bx1, by1, bz1 = -r_hi_b, -arm_w * 0.5, rz0 + 0.14
                                        bx2, by2, bz2 = -r_lo_b, arm_w * 0.5, rz1 - 0.14

                                    for wx_p in (bx1, bx2):
                                        for wy_p in (by1, by2):
                                            world_pts.append((wx_p, wy_p, bz1))
                                            world_pts.append((wx_p, wy_p, bz2))

                                    if not ablks:
                                        # Freier Arm: CargoDeck goldener CAD-Blueprint-Slot
                                        scu_slot = int(round(float(ab.get("w") or 4) * float(ab.get("h") or 2) * float(ab.get("l") or 4))) if ab else 128
                                        def make_slot_fn(s1=bx1, s2=by1, s3=bz1, e1=bx2, e2=by2, e3=bz2, ap=a_idx, swm=scu_slot):
                                            return lambda proj: draw_slot_box_3d(proj, s1, s2, s3, e1, e2, e3, full=True, arm_plate=ap, scu_wm=swm)
                                        items.append(((bx1, by1, bz1), (bx2, by2, bz2), make_slot_fn()))
                                    else:
                                        gap_c = 0.08
                                        def _arm_crate_box(l_lo, l_hi, r_lo, r_hi, z_lo, z_hi):
                                            if a_idx == 0:
                                                x0_ = bx1 + (bx2 - bx1) * l_lo + gap_c; x1_ = bx1 + (bx2 - bx1) * l_hi - gap_c
                                                y0_ = by1 + (by2 - by1) * r_lo + gap_c; y1_ = by1 + (by2 - by1) * r_hi - gap_c
                                            elif a_idx == 2:
                                                x0_ = bx1 + (bx2 - bx1) * l_lo + gap_c; x1_ = bx1 + (bx2 - bx1) * l_hi - gap_c
                                                y1_ = by2 - (by2 - by1) * r_lo - gap_c; y0_ = by2 - (by2 - by1) * r_hi + gap_c
                                            elif a_idx == 1:
                                                x0_ = bx1 + (bx2 - bx1) * r_lo + gap_c; x1_ = bx1 + (bx2 - bx1) * r_hi - gap_c
                                                y0_ = by1 + (by2 - by1) * l_lo + gap_c; y1_ = by1 + (by2 - by1) * l_hi - gap_c
                                            else:
                                                x1_ = bx2 - (bx2 - bx1) * r_lo - gap_c; x0_ = bx2 - (bx2 - bx1) * r_hi + gap_c
                                                y0_ = by1 + (by2 - by1) * l_lo + gap_c; y1_ = by1 + (by2 - by1) * l_hi - gap_c
                                            z0_ = bz1 + (bz2 - bz1) * z_lo + gap_c * 0.5
                                            z1_ = bz1 + (bz2 - bz1) * z_hi - gap_c * 0.5
                                            return x0_, y0_, z0_, x1_, y1_, z1_

                                        if len(ablks) == 1 and int(ablks[0][7]) >= 64:
                                            b0 = ablks[0]
                                            stn = int(b0[8])
                                            stepn = int(b0[9]) if len(b0) > 9 else 0
                                            hx = block_hex(stn, stepn)
                                            scu0 = int(b0[7])
                                            n_rad = 2 if n_cols == 1 else 1
                                            n_lat = 2
                                            per_scu = max(1, round(scu0 / float(n_rad * n_lat)))
                                            in_l = (not seq_all) or (step_idx_of(stepn) <= eff_stage)
                                            for ir in range(n_rad):
                                                for il in range(n_lat):
                                                    cx0, cy0, cz0, cx1, cy1, cz1 = _arm_crate_box(
                                                        il / float(n_lat), (il + 1) / float(n_lat),
                                                        ir / float(n_rad), (ir + 1) / float(n_rad),
                                                        0.0, 1.0,
                                                    )
                                                    if cx1 > cx0 and cy1 > cy0 and cz1 > cz0:
                                                        def make_c_fn(a=cx0, b_=cy0, c_=cz0, d=cx1, e=cy1, f=cz1, h_=hx, sv=per_scu, gh_=(not in_l)):
                                                            return lambda proj: draw_crate_3d(proj, a, b_, c_, d, e, f, h_, sv, ghost=gh_, stamp_side=True)
                                                        items.append(((cx0, cy0, cz0), (cx1, cy1, cz1), make_c_fn()))
                                        else:
                                            bw_b = max(1.0, float(ab.get("w") or 4)) if ab else 4.0
                                            bh_b = max(1.0, float(ab.get("h") or 2)) if ab else 2.0
                                            bl_b = max(1.0, float(ab.get("l") or 4)) if ab else 4.0
                                            has_coords = len(ablks) > 1 and any(
                                                float(k[1]) > 0 or float(k[2]) > 0 or float(k[3]) > 0 or float(k[4]) < bw_b or float(k[6]) < bl_b
                                                for k in ablks
                                            )
                                            for bk_i, bk in enumerate(ablks):
                                                stn = int(bk[8])
                                                stepn = int(bk[9]) if len(bk) > 9 else 0
                                                hx = block_hex(stn, stepn)
                                                sv_k = int(bk[7])
                                                in_l = (not seq_all) or (step_idx_of(stepn) <= eff_stage)
                                                if has_coords:
                                                    l_lo = max(0.0, min(0.95, float(bk[1]) / bw_b))
                                                    l_hi = max(l_lo + 0.05, min(1.0, (float(bk[1]) + float(bk[4])) / bw_b))
                                                    r_lo = max(0.0, min(0.95, float(bk[2]) / bh_b))
                                                    r_hi = max(r_lo + 0.05, min(1.0, (float(bk[2]) + float(bk[5])) / bh_b))
                                                    z_lo = max(0.0, min(0.95, float(bk[3]) / bl_b))
                                                    z_hi = max(z_lo + 0.05, min(1.0, (float(bk[3]) + float(bk[6])) / bl_b))
                                                else:
                                                    l_lo, l_hi, r_lo, r_hi = 0.0, 1.0, 0.0, 1.0
                                                    z_lo = bk_i / float(len(ablks))
                                                    z_hi = (bk_i + 1) / float(len(ablks))
                                                cx0, cy0, cz0, cx1, cy1, cz1 = _arm_crate_box(l_lo, l_hi, r_lo, r_hi, z_lo, z_hi)
                                                if cx1 > cx0 and cy1 > cy0 and cz1 > cz0:
                                                    def make_c_fn(a=cx0, b_=cy0, c_=cz0, d=cx1, e=cy1, f=cz1, h_=hx, sv=sv_k, gh_=(not in_l)):
                                                        return lambda proj: draw_crate_3d(proj, a, b_, c_, d, e, f, h_, sv, ghost=gh_, stamp_side=True)
                                                    items.append(((cx0, cy0, cz0), (cx1, cy1, cz1), make_c_fn()))

                            z_cur = rz1
                            if ri + 1 < total_r:
                                add_slice(sp_r, sp_r, z_cur, z_cur + ring_gap, "beam")
                                z_cur += ring_gap

                        # Heck-Konus
                        add_slice(sp_r, 0.78, z_cur, z_cur + stern_l, "stern", cap_b=True)
                        # Platz für R1/R2-Ring-Labels sauber über den oberen Armen einplanen
                        for _rl, rz_m in ring_centers:
                            world_pts.append((0.0, arm_r0 + arm_depth + 1.65, rz_m))

                        # Auto-Fit auf die Stage
                        pts_r = [raw3d(*wp) for wp in world_pts]
                        min_x = min(q[0] for q in pts_r); max_x = max(q[0] for q in pts_r)
                        min_y = min(q[1] for q in pts_r); max_y = max(q[1] for q in pts_r)
                        span_x = max(1.0, max_x - min_x); span_y = max(1.0, max_y - min_y)
                        scale = min((aw - 16.0) / span_x, (ah - 18.0) / span_y)
                        ox = ax + (aw - span_x * scale) * 0.5 - min_x * scale
                        oy = ay + (ah - span_y * scale) * 0.5 - min_y * scale

                        def proj_h(wx, wy, wz):
                            sx, sy_p = raw3d(wx, wy, wz)
                            return QPointF(ox + sx * scale, oy + sy_p * scale)

                        for _a1, _a2, fn in topo_sort_3d(items):
                            fn(proj_h)

                        # Dezente Ring-Tags (R1 / R2) mit sauberem Abstand oberhalb der Ringe
                        p.setFont(f_tiny)
                        p.setPen(QColor(pal["muted"]))
                        for rlbl, rz_m in ring_centers:
                            rp_pt = proj_h(0.0, arm_r0 + arm_depth + 1.45, rz_m)
                            rx_t = max(ax + 2, min(ax + aw - 28, rp_pt.x() - 14))
                            ry_t = max(ay + 1, rp_pt.y() - 7)
                            p.drawText(QRectF(rx_t, ry_t, 28, 14), Qt.AlignCenter, rlbl)

                    else:
                        # Einheitliches 3D-Schiffsdeck für Deck, Multi-Bay & Caterpillar (echter 3D-Rumpfsockel + 1-SCU-Grids + CAD-Klammern)
                        norm_bays = []
                        if kind == "cat":
                            # Prüfe ob echte Z-Offsets vorliegen, sonst 5 Module Bug->Heck in Linie anordnen
                            z_vals = {round(float(b.get("z") or 0.0), 1) for b in bays}
                            use_real_cat = len(z_vals) >= 2
                            z_acc = 0.0
                            for bi, b in enumerate(bays[:14]):
                                bw_b = max(1.0, float(b.get("w") or 4))
                                bl_b = max(1.0, float(b.get("l") or 6))
                                bh_b = max(1.0, float(b.get("h") or max_h or 2))
                                if use_real_cat:
                                    bx_b = float(b.get("x") or 0.0)
                                    bz_b = float(b.get("z") or 0.0)
                                else:
                                    bx_b = -bw_b * 0.5
                                    bz_b = z_acc
                                    z_acc += bl_b + 1.15
                                mlbl = str(b.get("lbl") or f"M{bi + 1}").strip()
                                if not use_real_cat and len(bays) == 5:
                                    mlbl = "NOSE" if bi == 0 else f"M{5 - bi}"
                                norm_bays.append({"bi": bi, "x": bx_b, "y": 0.0, "z": bz_b, "w": bw_b, "l": bl_b, "h": bh_b, "lbl": mlbl})
                        else:
                            same_pos = len(bays) > 1 and len({(round(float(b.get("x") or 0), 1), round(float(b.get("z") or 0), 1), int(b.get("lvl") or 0)) for b in bays}) <= 1
                            x_acc = 0.0
                            for bi, b in enumerate(bays[:24]):
                                bw_b = max(1.0, float(b.get("w") or 4))
                                bl_b = max(1.0, float(b.get("l") or 6))
                                bh_b = max(1.0, float(b.get("h") or max_h or 2))
                                bx_b = x_acc if same_pos else float(b.get("x") or 0.0)
                                bz_b = 0.0 if same_pos else float(b.get("z") or 0.0)
                                by_b = float(b.get("lvl") or 0) * 3.0
                                if same_pos:
                                    x_acc += bw_b + 1.2
                                norm_bays.append({"bi": bi, "x": bx_b, "y": by_b, "z": bz_b, "w": bw_b, "l": bl_b, "h": bh_b, "lbl": str(b.get("lbl") or f"B{bi + 1}")})

                        if not norm_bays:
                            norm_bays = [{"bi": 0, "x": 0.0, "y": 0.0, "z": 0.0, "w": 4.0, "l": 6.0, "h": 2.0, "lbl": "Main"}]

                        # Zentrieren um (0, 0) in XZ
                        bx_min = min(b["x"] for b in norm_bays); bx_max = max(b["x"] + b["w"] for b in norm_bays)
                        bz_min = min(b["z"] for b in norm_bays); bz_max = max(b["z"] + b["l"] for b in norm_bays)
                        cx_w = (bx_min + bx_max) * 0.5; cz_w = (bz_min + bz_max) * 0.5
                        for b in norm_bays:
                            b["x"] -= cx_w; b["z"] -= cz_w

                        span_w = max(2.0, bx_max - bx_min)
                        span_l = max(2.0, bz_max - bz_min)
                        pad_x = max(1.35 if kind == "cat" else 1.0, min(1.7, span_w * 0.22))
                        pad_f = max(2.05, min(2.75, span_l * 0.19))
                        pad_b = max(1.35, min(2.0, span_l * 0.14))
                        dx1, dx2 = -span_w * 0.5 - pad_x, span_w * 0.5 + pad_x
                        dz1, dz2 = -span_l * 0.5 - pad_f, span_l * 0.5 + pad_b
                        max_y_w = max(b["y"] + b["h"] for b in norm_bays)
                        dy_top, dy_bot = -0.26, -0.62

                        # Querschotte & Catwalk-Mittelgang automatisch erkennen (wie bayArchMeta)
                        z_rows = []
                        for b in sorted(norm_bays, key=lambda o: o["z"]):
                            if z_rows and b["z"] <= z_rows[-1][1] + 0.6:
                                z_rows[-1][1] = max(z_rows[-1][1], b["z"] + b["l"])
                                z_rows[-1][2].append(b)
                            else:
                                z_rows.append([b["z"], b["z"] + b["l"], [b]])
                        bulkheads = [(z_rows[i][1] + z_rows[i + 1][0]) * 0.5 for i in range(len(z_rows) - 1)] if 2 <= len(z_rows) <= 6 else []

                        lefts = [b for b in norm_bays if b["x"] + b["w"] <= -0.25]
                        rights = [b for b in norm_bays if b["x"] >= 0.25]
                        crosses = any(b["x"] < 0.2 and b["x"] + b["w"] > -0.2 for b in norm_bays)
                        has_aisle = False; aisle_x1 = 0.0; aisle_x2 = 0.0
                        if lefts and rights and not crosses:
                            aisle_x1 = max(b["x"] + b["w"] for b in lefts) + 0.12
                            aisle_x2 = min(b["x"] for b in rights) - 0.12
                            if 0.4 <= aisle_x2 - aisle_x1 <= 5.5:
                                has_aisle = True

                        dual_ramp = ("front" in (cm.get("ramps") or [])) or ("hercules" in ship_n.lower())

                        # Auto-Fit auf die Stage
                        ch = min(1.35, (dx2 - dx1) * 0.14, (dz2 - dz1) * 0.11)
                        ch_f = min(ch * 1.35, (dx2 - dx1) * 0.22)
                        ch_b = ch * 0.72
                        hull_v = [
                            (dx1 + ch_f, dz1), (dx2 - ch_f, dz1), (dx2, dz1 + ch_f), (dx2, dz2 - ch_b),
                            (dx2 - ch_b, dz2), (dx1 + ch_b, dz2), (dx1, dz2 - ch_b), (dx1, dz1 + ch_f),
                        ]
                        fit_pts = []
                        for vx0, vz0 in hull_v:
                            fit_pts.append(raw3d(vx0, dy_top, vz0))
                            fit_pts.append(raw3d(vx0, dy_bot, vz0))
                        for b in norm_bays:
                            for cx0 in (b["x"], b["x"] + b["w"]):
                                for cz0 in (b["z"], b["z"] + b["l"]):
                                    fit_pts.append(raw3d(cx0, b["y"] + b["h"], cz0))
                        min_x = min(q[0] for q in fit_pts); max_x = max(q[0] for q in fit_pts)
                        min_y = min(q[1] for q in fit_pts); max_y = max(q[1] for q in fit_pts)
                        span_x = max(1.0, max_x - min_x); span_y = max(1.0, max_y - min_y)
                        scale = min((aw - 14.0) / span_x, (ah - 14.0) / span_y)
                        ox = ax + (aw - span_x * scale) * 0.5 - min_x * scale
                        oy = ay + (ah - span_y * scale) * 0.5 - min_y * scale

                        def proj_d(wx, wy, wz):
                            sx, sy_p = raw3d(wx, wy, wz)
                            return QPointF(ox + sx * scale, oy + sy_p * scale)

                        # 1. 3D-extrudierter Schiffsrumpf-Sockel (enclosedDeckSvg)
                        top_p = [proj_d(vx0, dy_top, vz0) for vx0, vz0 in hull_v]
                        bot_p = [proj_d(vx0, dy_bot, vz0) for vx0, vz0 in hull_v]
                        for i in range(len(hull_v)):
                            va, vb = hull_v[i], hull_v[(i + 1) % len(hull_v)]
                            ex, ez = vb[0] - va[0], vb[1] - va[1]
                            elen = math.hypot(ex, ez) or 1.0
                            nx_e, nz_e = ez / elen, -ex / elen
                            if nx_e * sy + nz_e * cyw > 0.001:
                                lit = (-nx_e * 0.65 + nz_e * 0.75) >= 0.0
                                p.setBrush(QColor(tok["dk_rim_l"] if lit else tok["dk_rim_r"]))
                                p.setPen(QPen(qcol(tok["dk_edge"]), 0.75))
                                p.drawPolygon(QPolygonF([top_p[i], top_p[(i + 1) % len(hull_v)], bot_p[(i + 1) % len(hull_v)], bot_p[i]]))

                        p.setBrush(QColor(tok["dk_top"]))
                        p.setPen(QPen(qcol(tok["dk_edge"]), 0.95))
                        p.drawPolygon(QPolygonF(top_p))

                        # Technischer Innenrahmen (.bdeck-in)
                        ins = 0.30
                        if dx2 - dx1 > 3.0 and dz2 - dz1 > 3.0:
                            chi = min(1.0, (dx2 - dx1 - 2 * ins) * 0.14, (dz2 - dz1 - 2 * ins) * 0.10)
                            chif, chib = min(chi * 1.35, (dx2 - dx1 - 2 * ins) * 0.20), chi * 0.72
                            vi_h = [
                                (dx1 + ins + chif, dz1 + ins), (dx2 - ins - chif, dz1 + ins), (dx2 - ins, dz1 + ins + chif), (dx2 - ins, dz2 - ins - chib),
                                (dx2 - ins - chib, dz2 - ins), (dx1 + ins + chib, dz2 - ins), (dx1 + ins, dz2 - ins - chib), (dx1 + ins, dz1 + ins + chif),
                            ]
                            p.setBrush(Qt.NoBrush); p.setPen(QPen(qcol(tok["dk_in"]), 0.75))
                            p.drawPolygon(QPolygonF([proj_d(vx0, dy_top + 0.01, vz0) for vx0, vz0 in vi_h]))

                        # Catwalk-Mittelgang bei Zwillings-Bays
                        if has_aisle:
                            az1, az2 = dz1 + 1.2, dz2 - 1.0
                            if az2 > az1 + 1.0:
                                p.setBrush(qcol(tok["dk_aisle"])); p.setPen(QPen(qcol(tok["dk_in"]), 0.65))
                                p.drawPolygon(QPolygonF([proj_d(aisle_x1, dy_top + 0.01, az1), proj_d(aisle_x2, dy_top + 0.01, az1),
                                                         proj_d(aisle_x2, dy_top + 0.01, az2), proj_d(aisle_x1, dy_top + 0.01, az2)]))
                                zz = az1 + 1.4
                                while zz < az2 - 0.6:
                                    p.drawLine(proj_d(aisle_x1 + 0.08, dy_top + 0.02, zz), proj_d(aisle_x2 - 0.08, dy_top + 0.02, zz))
                                    zz += 2.0

                        # Goldene Querschotte (.bdeck-bulk)
                        if bulkheads:
                            p.setPen(QPen(qcol(tok["dk_bulk"]), 1.05, Qt.DashLine))
                            for zm in bulkheads:
                                p.drawLine(proj_d(dx1 + 0.35, dy_top + 0.02, zm), proj_d(dx2 - 0.35, dy_top + 0.02, zm))

                        # Goldener Doppel-Chevron am Bug (-Z)
                        bw_c = min(1.25, max(0.55, (dx2 - dx1) * 0.13))
                        bh_c = min(0.58, max(0.30, bw_c * 0.52))
                        p.setBrush(Qt.NoBrush)
                        p.setPen(QPen(qcol(tok["sp_gold"]), 1.5, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
                        p.drawPolyline(QPolygonF([proj_d(-bw_c, dy_top + 0.02, dz1 + 0.42 + bh_c), proj_d(0.0, dy_top + 0.02, dz1 + 0.42), proj_d(bw_c, dy_top + 0.02, dz1 + 0.42 + bh_c)]))
                        p.drawPolyline(QPolygonF([proj_d(-bw_c * 0.68, dy_top + 0.02, dz1 + 0.78 + bh_c * 0.68), proj_d(0.0, dy_top + 0.02, dz1 + 0.78), proj_d(bw_c * 0.68, dy_top + 0.02, dz1 + 0.78 + bh_c * 0.68)]))

                        # Smaragdgrüne Doppel-Rampen-Schwelle am Heck (+Z; bei Hercules zusätzlich Bug-Rampe)
                        rw_r = min((dx2 - dx1) * 0.32, 3.8)
                        p.setPen(QPen(qcol(tok["dk_ramp"]), 1.4, Qt.SolidLine, Qt.RoundCap))
                        p.drawLine(proj_d(-rw_r, dy_top + 0.02, dz2 - 0.38), proj_d(rw_r, dy_top + 0.02, dz2 - 0.38))
                        p.drawLine(proj_d(-rw_r * 0.74, dy_top + 0.02, dz2 - 0.66), proj_d(rw_r * 0.74, dy_top + 0.02, dz2 - 0.66))
                        if dual_ramp:
                            p.drawLine(proj_d(-rw_r * 0.68, dy_top + 0.02, dz1 + 0.20), proj_d(rw_r * 0.68, dy_top + 0.02, dz1 + 0.20))

                        # Perspektivische Sektions-Labels bei Caterpillar / Multi-Row auf der gut sichtbaren Decks-Seite
                        if kind == "cat" and len(z_rows) >= 2:
                            if not f0:
                                rx_a, rx_b = dx1 + 0.12, dx1 + 1.15
                            else:
                                rx_a, rx_b = dx2 - 1.15, dx2 - 0.12
                            for row_z0, row_z1, row_bs in z_rows:
                                zc_r = (row_z0 + row_z1) * 0.5
                                hz_r = min(1.75, (row_z1 - row_z0) * 0.45)
                                draw_face_label(proj_d(rx_a, dy_top + 0.03, zc_r - hz_r), proj_d(rx_b, dy_top + 0.03, zc_r - hz_r),
                                                proj_d(rx_b, dy_top + 0.03, zc_r + hz_r), proj_d(rx_a, dy_top + 0.03, zc_r + hz_r),
                                                row_bs[0]["lbl"][:5], qcol(tok["dk_lbl"]), is_side=False, scale_cap=0.68, min_sc=0.22)

                        # 2. Pro Bay: 1-SCU Floor-Grid + 3D-Podest + 4 Goldene CAD-Eckklammern (.bfl)
                        crate_items = []
                        empty_bays = []
                        for b in norm_bays:
                            x0b, y0b, z0b = b["x"], b["y"], b["z"]
                            wb, hb, lb = b["w"], b["h"], b["l"]
                            t_p = 0.16
                            ex_b = (x0b + wb) if f0 else x0b
                            ez_b = (z0b + lb) if f2 else z0b
                            p.setBrush(QColor(tok["bfl_edge"])); p.setPen(QPen(qcol(tok["dk_edge"]), 0.55))
                            p.drawPolygon(QPolygonF([proj_d(ex_b, y0b - t_p, z0b), proj_d(ex_b, y0b - t_p, z0b + lb), proj_d(ex_b, y0b, z0b + lb), proj_d(ex_b, y0b, z0b)]))
                            p.drawPolygon(QPolygonF([proj_d(x0b, y0b - t_p, ez_b), proj_d(x0b + wb, y0b - t_p, ez_b), proj_d(x0b + wb, y0b, ez_b), proj_d(x0b, y0b, ez_b)]))
                            p.setBrush(QColor(tok["bfl_top"])); p.setPen(QPen(qcol(tok["dk_edge"]), 0.7))
                            p.drawPolygon(QPolygonF([proj_d(x0b, y0b, z0b), proj_d(x0b + wb, y0b, z0b), proj_d(x0b + wb, y0b, z0b + lb), proj_d(x0b, y0b, z0b + lb)]))
                            p.setPen(QPen(qcol(tok["bfl_grid"]), 0.65))
                            for gi in range(1, int(wb)):
                                p.drawLine(proj_d(x0b + gi, y0b + 0.01, z0b), proj_d(x0b + gi, y0b + 0.01, z0b + lb))
                            for gj in range(1, int(lb)):
                                p.drawLine(proj_d(x0b, y0b + 0.01, z0b + gj), proj_d(x0b + wb, y0b + 0.01, z0b + gj))
                            # 4 goldene Boden-Eckklammern (.bfl-brk)
                            bl_f = min(0.45, wb * 0.25, lb * 0.25)
                            p.setPen(QPen(qcol(tok["bfl_brk"]), 1.2, Qt.SolidLine, Qt.SquareCap))
                            for cx_e, sx_d in ((x0b, bl_f), (x0b + wb, -bl_f)):
                                for cz_e, sz_d in ((z0b, bl_f), (z0b + lb, -bl_f)):
                                    p.drawPolyline(QPolygonF([proj_d(cx_e + sx_d, y0b + 0.02, cz_e), proj_d(cx_e, y0b + 0.02, cz_e), proj_d(cx_e, y0b + 0.02, cz_e + sz_d)]))

                            bblks = by_bay.get(b["bi"], [])
                            if not bblks:
                                empty_bays.append(b)
                            else:
                                gap_u = 0.06
                                for k in bblks:
                                    gx, gy, gz = float(k[1]), float(k[2]), float(k[3])
                                    bw_u, bh_u, bl_u = float(k[4]), float(k[5]), float(k[6])
                                    step_k = int(k[9]) if len(k) > 9 else 1
                                    in_l = (not seq_all) or (step_idx_of(step_k) <= eff_stage)
                                    kx0, kx1 = x0b + gx + gap_u, x0b + gx + bw_u - gap_u
                                    ky0, ky1 = y0b + gy + 0.02, y0b + gy + bh_u - 0.05
                                    kz0, kz1 = z0b + gz + gap_u, z0b + gz + bl_u - gap_u
                                    if kx1 <= kx0 or ky1 <= ky0 or kz1 <= kz0:
                                        continue
                                    hx = block_hex(int(k[8]), int(k[9]) if len(k) > 9 else 0)
                                    sv = int(k[7])
                                    def make_dc(a=kx0, b_=ky0, c_=kz0, d=kx1, e=ky1, f=kz1, h_=hx, s_=sv, gh_=(not in_l)):
                                        return lambda proj: draw_crate_3d(proj, a, b_, c_, d, e, f, h_, s_, ghost=gh_, stamp_side=False)
                                    crate_items.append(((kx0, ky0, kz0), (kx1, ky1, kz1), make_dc()))

                        # 3. Leere Bays als goldene Blueprint-Slots + alle Kisten in exakter topologischer 3D-Tiefe
                        for eb in empty_bays:
                            x0b, y0b, z0b, wb, hb, lb = eb["x"], eb["y"], eb["z"], eb["w"], eb["h"], eb["l"]
                            scu_e = int(round(wb * hb * lb))
                            def make_es(a=x0b, b_=y0b, c_=z0b, d=x0b + wb, e=y0b + hb, f=z0b + lb, sv=scu_e):
                                return lambda proj: draw_slot_box_3d(proj, a, b_, c_, d, e, f, full=True, arm_plate=-1, scu_wm=sv)
                            crate_items.append(((x0b, y0b, z0b), (x0b + wb, y0b + hb, z0b + lb), make_es()))

                        for _a1, _a2, fn in topo_sort_3d(crate_items):
                            fn(proj_d)

                    # Mini-Orientierungslegende links unten
                    p.setFont(f_tiny)
                    leg_y = y + gh - 16
                    p.setPen(QPen(qcol(tok["sp_gold"]), 1.4, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
                    p.drawPolyline(QPolygonF([QPointF(x + 10, leg_y + 7), QPointF(x + 14, leg_y + 3), QPointF(x + 18, leg_y + 7)]))
                    bow_t = tr_fn("ov_bow").replace("▲", "").strip()
                    p.setPen(QColor(pal["dim"]))
                    p.drawText(QRectF(x + 21, leg_y - 1, 40, 14), Qt.AlignLeft | Qt.AlignVCenter, bow_t)
                    if kind != "hull":
                        rmp_x = x + 22 + tw_fn(bow_t, f_tiny) + 8
                        p.setPen(QPen(qcol(tok["dk_ramp"]), 2.0, Qt.SolidLine, Qt.RoundCap))
                        p.drawLine(QPointF(rmp_x, leg_y + 5), QPointF(rmp_x + 9, leg_y + 5))
                        rmp_t = tr_fn("ov_ramp").replace("▼", "").strip()
                        p.setPen(QColor(pal["dim"]))
                        p.drawText(QRectF(rmp_x + 13, leg_y - 1, 56, 14), Qt.AlignLeft | Qt.AlignVCenter, rmp_t)

                    p.restore()
                    # Sauberer Stage-Außenrahmen über dem Clip
                    p.setBrush(Qt.NoBrush)
                    p.setPen(QPen(QColor(pal["line2"]), 1.0))
                    p.drawPath(stage_path)
                    p.end()
                    p = p_orig
                    self._grid_pm_key = pm_key
                    self._grid_pm = pm
                    p.drawPixmap(QPointF(x, y), pm)

                if not self._eff_locked():
                    cam_lbl = ("3D ↻" if cam_m == 0 else ("3D ↺" if cam_m == 1 else "Top"))
                    cw_b = tw_fn(cam_lbl, f_tiny) + 12
                    cr_b = QRect(int(x + w - cw_b - 7), int(y + gh - 23), int(cw_b), 17)
                    box_fn(cr_b, pal["card2"], pal["line2"], 5)
                    txt_fn(cam_lbl, f_tiny, pal["muted"], cr_b.x(), cr_b.y(), cr_b.width(), cr_b.height(), Qt.AlignCenter)
                    self._hits.append((cr_b, "grid_cam", ""))

            y += gh + 8

            # Übersichtliche Schritt-Karte mit sauberen SCU-Kisten-Chips (wie auf sccargodeck.com, kein 1×4+4×2+1×1!)
            seq = seq_all
            if seq:
                cur_idx_q = max(0, eff_stage - 1) if eff_stage > 0 else 0
                cur_q = seq[min(cur_idx_q, len(seq) - 1)]
                nxt_q = seq[cur_idx_q + 1] if (eff_stage > 0 and cur_idx_q + 1 < len(seq)) else (seq[0] if eff_stage == 0 and len(seq) > 1 else None)
                chips_q = self._parse_crate_chips(cur_q.get("bx"), cur_q.get("scu"))
                chip_rows = 1 if chips_q else 0
                if chips_q:
                    cx_t = 0
                    for ch_s in chips_q:
                        cw_t = tw_fn(ch_s, f_ch) + 12
                        if cx_t > 0 and cx_t + cw_t > w - 34:
                            chip_rows += 1; cx_t = cw_t + 5
                        else:
                            cx_t += cw_t + 5
                chips_h = chip_rows * 21 if chip_rows else 0
                nxt_h = 20 if (nxt_q and eff_stage > 0) else 0
                sc_h = 26 + chips_h + nxt_h + 6
                sc_box = QRect(int(x), int(y), int(w), int(sc_h))
                box_fn(sc_box, pal["card"], pal["line"], 8)
                cur_col = commodity_color(cur_q["item"]) if cur_q.get("item") else (cur_q.get("col") or STOP_COLS[0])
                if p is not None:
                    p.setPen(Qt.NoPen); p.setBrush(QColor(cur_col))
                    p.drawRoundedRect(QRectF(x + 10, y + 9, 8, 8), 2, 2)
                pos_lbl = str(cur_q.get("pos") or "").strip()
                pw_pos = (tw_fn(pos_lbl, f11b) + 12) if pos_lbl else 0
                if pos_lbl:
                    pr = QRect(int(x + w - pw_pos - 8), int(y + 4), int(pw_pos), 18)
                    box_fn(pr, pal["card2"], pal["line2"], 5)
                    txt_fn(pos_lbl, f11b, pal["text"], pr.x(), pr.y(), pr.width(), pr.height(), Qt.AlignCenter)
                dest_s = f" → {cur_q['dest']}" if cur_q.get("dest") else ""
                scu_s = f" · {_fmt_num(cur_q.get('scu') or 0)} SCU" if cur_q.get("scu") else ""
                stg_pre = f"{tr_fn('ov_empty')} › 1/{len(seq)}" if eff_stage == 0 else f"{cur_idx_q + 1}/{len(seq)}"
                line1 = f"{stg_pre} · {cur_q.get('item', '')}{scu_s}{dest_s}"
                txt_fn(line1, f12b, pal["text"], x + 24, y + 3, w - 34 - pw_pos, 20)
                cy_c = y + 25
                if chips_q:
                    cx_c = x + 24
                    for ch_s in chips_q:
                        cw_c = tw_fn(ch_s, f_ch) + 12
                        if cx_c > x + 24 and cx_c + cw_c > x + w - 10:
                            cx_c = x + 24; cy_c += 21
                        cr_c = QRect(int(cx_c), int(cy_c), int(cw_c), 17)
                        box_fn(cr_c, pal["card2"], pal["line2"], 5)
                        txt_fn(ch_s, f_ch, pal["text"], cr_c.x(), cr_c.y(), cr_c.width(), cr_c.height(), Qt.AlignCenter)
                        cx_c += cw_c + 5
                    cy_c += 21
                if nxt_q and eff_stage > 0:
                    nxt_col = commodity_color(nxt_q["item"]) if nxt_q.get("item") else (nxt_q.get("col") or STOP_COLS[1])
                    if p is not None:
                        nc = QColor(nxt_col); nc.setAlpha(165)
                        p.setPen(Qt.NoPen); p.setBrush(nc)
                        p.drawRoundedRect(QRectF(x + 11, cy_c + 5, 6, 6), 1.5, 1.5)
                    nbx = " · ".join(self._parse_crate_chips(nxt_q.get("bx"), nxt_q.get("scu")))
                    line2 = f"{tr_fn('ov_after')} › {nxt_q.get('item', '')} ({nbx})"
                    txt_fn(line2, f11, pal["muted"], x + 24, cy_c, w - 32, 18)
                y += sc_box.height() + 6
            return y + 2

        def _draw_content(self, p, width):
            pal = self._pal()
            if p is not None:
                self._hits = []
            pad = 14
            x = pad
            w = max(160, width - 2 * pad)
            y = 12
            f11 = self._fonts["11"]; f11b = self._fonts["11b"]
            f12 = self._fonts["12"]; f12b = self._fonts["12b"]
            f13b = self._fonts["13b"]
            f11s = self._fonts["11s"]
            fms = self._fm_by_id
            bg_a = int(round(max(0.35, min(0.98, float(self._target_bg_alpha()))) * 255))
            qcc = self._qcol_cache
            if len(qcc) > 256:
                qcc.clear()

            def col_fill(hex_s, alpha=None):
                aa = bg_a if alpha is None else int(alpha)
                k = (hex_s, aa)
                c = qcc.get(k)
                if c is None:
                    c = QColor(hex_s); c.setAlpha(aa); qcc[k] = c
                return c

            def col_crisp(hex_s):
                k = (hex_s, 252)
                c = qcc.get(k)
                if c is None:
                    c = QColor(hex_s); c.setAlpha(252); qcc[k] = c
                return c

            def box(rect, fill, border, rad=8):
                if p is None: return
                p.setBrush(col_fill(fill))
                p.setPen(QPen(col_crisp(border), 1))
                p.drawRoundedRect(QRectF(rect).adjusted(0.5, 0.5, -0.5, -0.5), rad, rad)

            def txt(s, font, color, tx, ty, tw, th=20, align=Qt.AlignLeft | Qt.AlignVCenter):
                if p is None or tw <= 0: return
                p.setFont(font)
                p.setPen(col_crisp(color))
                fm = fms.get(id(font)) or QFontMetrics(font)
                el = fm.elidedText(str(s or ""), Qt.ElideRight, int(tw))
                p.drawText(QRect(int(tx), int(ty), int(tw), int(th)), align, el)

            def tw_of(s, font):
                fm = fms.get(id(font)) or QFontMetrics(font)
                return fm.horizontalAdvance(str(s or ""))

            def pill(tx, ty, label, bg, bd, fg, font=f11b, h=20):
                pw = tw_of(label, font) + 14
                r = QRect(int(tx), int(ty), int(pw), int(h))
                box(r, bg, bd, 6)
                txt(label, font, fg, r.x(), r.y(), r.width(), r.height(), Qt.AlignCenter)
                return pw

            def bar(tx, ty, bw, frac, fill_col):
                if p is None or bw <= 4: return
                frac = max(0.0, min(1.0, float(frac)))
                p.setPen(Qt.NoPen)
                p.setBrush(col_fill(pal["track"], min(255, bg_a + 20)))
                p.drawRoundedRect(QRectF(tx, ty, bw, 4), 2, 2)
                fw = round(bw * frac)
                if fw >= 2:
                    p.setBrush(col_crisp(fill_col))
                    p.drawRoundedRect(QRectF(tx, ty, fw, 4), 2, 2)

            def btn(rect, label, active, cmd, cid=""):
                if active:
                    box(rect, pal["accent_bg"], pal["accent_bd"], 8)
                    fg = pal["accent"]
                else:
                    box(rect, pal["card2"], pal["line2"], 8)
                    fg = pal["text"]
                txt(label, f12b, fg, rect.x(), rect.y(), rect.width(), rect.height(), Qt.AlignCenter)
                if p is not None:
                    self._hits.append((rect, cmd, cid))

            def lock_pill(ty):
                lbl = tr_fn("ov_lock_btn")
                pw = tw_of(lbl, f11b) + 14
                r = QRect(int(x + w - pw), int(ty), int(pw), 20)
                box(r, pal["card2"], pal["line2"], 6)
                txt(lbl, f11b, pal["text"], r.x(), r.y(), r.width(), r.height(), Qt.AlignCenter)
                if p is not None:
                    self._hits.append((r, "lock", ""))
                return pw

            # Outer shell background with decoupled alpha (2.5px inset when OLED pixel-shift is on)
            if p is not None:
                ins = 2.5 if self.c.get("ovl_oled", False) else 0.5
                p.setBrush(col_fill(pal["bg"]))
                p.setPen(QPen(col_crisp(pal["line2"]), 1))
                p.drawRoundedRect(QRectF(ins, ins, width - ins * 2, self.height() - ins * 2), 12, 12)

            ph = self._phase()
            tel = self.tel
            unit = "ms" if self.c.get("tel_speed_unit") == "ms" else "kmh"
            act = (self.data or {}).get("active")
            stops = (act or {}).get("stops") or []
            step = int((act or {}).get("step") or 0) if stops else 0
            if stops:
                step = max(0, min(len(stops) - 1, step))

            # ---- 1-Line Zen HUD (~36 px flat strip, zero chrome when locked)
            if self._is_zen():
                c_z = tel.get("contract") if tel else None
                cz_d, cz_l, _cz_a = _parse_contract_nav(c_z)
                z_idx = self._pick_nav_stop_idx(stops, step, tel, ph) if stops else 0
                z_stop = stops[z_idx] if stops else None
                z_nav = _build_nav_plan(tel, z_stop, cz_d, cz_l, tr_fn, _cz_a) if tel else None
                segs = []
                dest_seen = ""
                if ph == "qt" and tel:
                    eta_s = _fmt_eta(tel["qt_eta"]) if tel.get("qt_eta") is not None else "QT"
                    segs.append(f"QT {eta_s}")
                    if tel.get("qt_dist_m"): segs.append(_fmt_dist(tel["qt_dist_m"]))
                    if tel.get("qt_dest"):
                        segs.append(tel["qt_dest"])
                        dest_seen = str(tel["qt_dest"]).strip().lower()
                elif z_nav and z_nav["cross_sys"]:
                    segs.append(f"→ {z_nav['next_wp']}")
                    if z_nav["show_dist"]: segs.append(_fmt_dist(z_nav["show_dist"]))
                    dest_seen = z_nav["next_wp"].lower()
                elif tel and tel.get("speed_ms") is not None:
                    segs.append(_fmt_speed(tel["speed_ms"], unit))
                    if z_nav and z_nav["show_dist"]: segs.append(_fmt_dist(z_nav["show_dist"]))
                if stops:
                    st_nm = str(stops[z_idx].get("name") or "").strip()
                    if st_nm and st_nm.lower() != dest_seen:
                        segs.append(st_nm)
                if act and float(act.get("profit") or 0) > 0:
                    segs.append(f"+{_fmt_big(float(act['profit']))}")
                if tel and tel.get("server_health") == "red" and tel.get("server_fps") is not None:
                    segs.append(tr_fn("ov_srv_bad", f=f"{tel['server_fps']:.0f}"))
                line = "  ·  ".join([s for s in segs if s]) or tr_fn("ov_active")
                txt(line, f12b, pal["text"], 12, 7, width - 24, 22)
                return 36

            # ---- Pyro/Nyx Escape Strip (ambush / SCM outside armistice / under fire)
            if self._in_escape_mode() and not self.picker:
                pw = pill(x, y, tr_fn("ov_esc_head"), pal["bad_bg"], pal["bad_bd"], pal["bad"])
                mm = (tel or {}).get("master_mode") or "SCM"
                txt("MISSILE!" if tel.get("misl") else ("HIT!" if tel.get("hit") else mm), f12b, pal["bad"], x + pw + 8, y, w - pw - 8, 20, Qt.AlignRight | Qt.AlignVCenter)
                y += 28
                sp_raw = tel.get("shield_pct")
                sp_fb = 100 if sp_raw is None else int(sp_raw)
                faces = tel.get("shield_faces") or ([sp_fb] * 4)
                flbls = ["F", "R", "B", "L"]
                cw = (w - 18) // 4
                for i in range(4):
                    fv = int(faces[i]) if i < len(faces) else (0 if sp_raw is None else int(sp_raw))
                    fc = pal["bad"] if fv < 25 else (pal["accent"] if fv < 60 else pal["good"])
                    fr = QRect(x + i * (cw + 6), y, cw, 34)
                    box(fr, pal["card"], pal["bad_bd"] if fv < 25 else pal["line"], 8)
                    txt(f"{flbls[i]} {fv}%", f12b, fc, fr.x(), fr.y(), fr.width(), fr.height(), Qt.AlignCenter)
                y += 42
                meta = []
                if tel.get("boost_pct") is not None: meta.append(f"Boost {tel['boost_pct']}%")
                if tel.get("decoy") is not None or tel.get("noise") is not None:
                    meta.append(f"Decoy {tel.get('decoy', '-')} · Noise {tel.get('noise', '-')}")
                if tel.get("speed_ms") is not None: meta.append(_fmt_speed(tel["speed_ms"], unit))
                txt("  ·  ".join(meta) or "SCM", f12, pal["muted"], x, y, w, 18)
                return y + 26

            # ---- Phase: Mining / Salvage compact strip + Pinned SC 5.0 Blueprint Ores
            if ph in ("mining", "salvage") and not self.picker and not self._want_cargo_grid():
                mode_lbl = tr_fn("ov_mining" if ph == "mining" else "ov_salvage")
                pw = pill(x, y, mode_lbl, pal["card2"], pal["line2"], pal["text"])
                loc_s = (tel or {}).get("loc") or (tel or {}).get("system") or ""
                eff_lck_m = self._eff_locked()
                rw = (tw_of(tr_fn("ov_locked_short"), f11) + 12) if eff_lck_m else (lock_pill(y) + 8)
                if loc_s:
                    txt(loc_s, f12b, pal["text"], x + pw + 8, y, max(20, w - pw - rw - 8), 20)
                if eff_lck_m:
                    txt(tr_fn("ov_locked_short"), f11, pal["dim"], x, y, w, 20, Qt.AlignRight | Qt.AlignVCenter)
                y += 28
                meta = []
                if tel and tel.get("speed_ms") is not None:
                    meta.append(_fmt_speed(tel["speed_ms"], unit))
                if tel and tel.get("h2_pct") is not None:
                    meta.append(f"H2 {tel['h2_pct']}%")
                if tel and tel.get("session_profit"):
                    sgn = "+" if tel["session_profit"] > 0 else ""
                    meta.append(f"{sgn}{_fmt_big(tel['session_profit'])} aUEC")
                txt("  ·  ".join(meta) or tr_fn("ov_mining_hint"), f12, pal["muted"], x, y, w, 18)
                y += 22
                ores = (self.data or {}).get("pinnedOres") or []
                if ores:
                    ore_s = " · ".join(f"{o.get('n', '')} {o.get('s', '')}" if o.get("s") else str(o.get("n", "")) for o in ores[:4])
                    txt("★ " + ore_s, f11b, pal["info"], x, y, w, 18)
                    y += 20
                return y + 8

            # ---- Header row (shared for Ground, Atmo, Orbit, Quantum, Picker — NIE mehr im Normalflug abbrechen!)
            c_live = tel.get("contract") if tel else None
            c_dest, c_leaf, c_act = _parse_contract_nav(c_live)
            nxt_stop_idx = self._pick_nav_stop_idx(stops, step, tel, ph) if stops else 0
            nav_stop = stops[nxt_stop_idx] if stops else None
            after_stop = stops[nxt_stop_idx + 1] if (stops and nxt_stop_idx + 1 < len(stops)) else None
            nav = _build_nav_plan(tel, nav_stop, c_dest, c_leaf, tr_fn, c_act, after_stop=after_stop) if tel else None
            if nav is not None:
                nav["target_idx"] = nxt_stop_idx
                if p is not None:
                    nav["progress"] = _update_leg_progress(self._leg_track, nav, tel)
                else:
                    nav["progress"] = float(self._leg_track.get("max_prog") or 0.0)
            if self.picker:
                head = tr_fn("ov_pins")
            elif ph == "qt":
                head = tr_fn("ov_qt_head")
            elif ph in ("orbit", "atmo"):
                head = tr_fn("ov_nav_head") if (nav and (nav["cross_sys"] or nav["dst_name"] or nav["next_wp"])) else tr_fn("ov_orbit_live")
            else:
                head = tr_fn("ov_active") if stops else (tr_fn("ov_contract_head") if (c_live and c_live.get("title")) else tr_fn("ov_active"))

            # Server Health / aktuelles Sternensystem / ESC-Verschiebe-Hinweis rechts im Header
            sh = (tel or {}).get("server_health") or ""
            sfps = (tel or {}).get("server_fps")
            srv_w = 0
            eff_locked = self._eff_locked()
            if eff_locked:
                srv_warn = bool(sh in ("red", "amber") and sfps is not None)
                if srv_warn or (sh and sfps is not None and not (nav and nav["cross_sys"])):
                    slbl = tr_fn("ov_srv_bad" if sh == "red" else "ov_srv_warn" if sh == "amber" else "ov_srv_ok", f=f"{sfps:.0f}")
                    sbg = pal["bad_bg"] if sh == "red" else pal["accent_bg"] if sh == "amber" else pal["good_bg"]
                    sbd = pal["bad_bd"] if sh == "red" else pal["accent_bd"] if sh == "amber" else pal["good_bd"]
                    sfg = pal["bad"] if sh == "red" else pal["accent"] if sh == "amber" else pal["good"]
                    spw = tw_of(slbl, f11b) + 14
                    pill(x + w - spw, y, slbl, sbg, sbd, sfg)
                    srv_w = spw + 8
                elif nav and nav["cur_sys"]:
                    sys_lbl = f"{nav['cur_sys']} → {nav['dst_sys']}" if nav["cross_sys"] else nav["cur_sys"]
                    spw = tw_of(sys_lbl, f11b) + 14
                    pill(x + w - spw, y, sys_lbl, pal["card2"], pal["line2"], pal["accent"] if nav["cross_sys"] else pal["muted"])
                    srv_w = spw + 8
                txt(head, f13b, pal["text"], x, y, max(60, w - srv_w), 20)
            elif self._esc_drag and self.locked:
                dlbl = tr_fn("ov_esc_drag")
                dpw = tw_of(dlbl, f11b) + 14
                pill(x + w - dpw, y, dlbl, pal["card2"], pal["line2"], pal["accent"])
                rw_esc = dpw + 8
                if str(self.c.get("ovl_zone") or "") == "custom":
                    rlbl = tr_fn("ov_pos_reset")
                    rpw = tw_of(rlbl, f11b) + 14
                    rr = QRect(int(x + w - dpw - rpw - 6), int(y), int(rpw), 20)
                    box(rr, pal["card2"], pal["line2"], 6)
                    txt(rlbl, f11b, pal["text"], rr.x(), rr.y(), rr.width(), rr.height(), Qt.AlignCenter)
                    if p is not None:
                        self._hits.append((rr, "reset_pos", ""))
                    rw_esc += rpw + 6
                txt(head, f13b, pal["text"], x, y, max(40, w - rw_esc), 20)
            else:
                lpw = lock_pill(y)
                has_cm = bool(isinstance((self.data or {}).get("cargoMap"), dict) and ((self.data or {}).get("cargoMap") or {}).get("bays"))
                gw_btn = 0
                if has_cm and not self.picker:
                    glbl = tr_fn("ov_grid_btn")
                    gpw = tw_of(glbl, f11b) + 14
                    gr = QRect(int(x + w - lpw - gpw - 6), int(y), int(gpw), 20)
                    box(gr, pal["accent_bg"] if self._grid_manual else pal["card2"], pal["accent_bd"] if self._grid_manual else pal["line2"], 6)
                    txt(glbl, f11b, pal["accent"] if self._grid_manual else pal["text"], gr.x(), gr.y(), gr.width(), gr.height(), Qt.AlignCenter)
                    if p is not None:
                        self._hits.append((gr, "grid_toggle", ""))
                    gw_btn = gpw + 8
                elif str(self.c.get("ovl_zone") or "") == "custom":
                    rlbl = tr_fn("ov_pos_reset")
                    rpw = tw_of(rlbl, f11b) + 14
                    rr = QRect(int(x + w - lpw - rpw - 6), int(y), int(rpw), 20)
                    box(rr, pal["card2"], pal["line2"], 6)
                    txt(rlbl, f11b, pal["text"], rr.x(), rr.y(), rr.width(), rr.height(), Qt.AlignCenter)
                    if p is not None:
                        self._hits.append((rr, "reset_pos", ""))
                    gw_btn = rpw + 8
                txt(head, f13b, pal["text"], x, y, max(40, w - lpw - gw_btn - 10), 20)
            y += 28

            if self.note:
                txt(self.note, f12, pal["muted"], x, y, w, 18)
                y += 22

            # ---- Pre-Flight / Piracy Safety Chips & Moon Environment on Foot
            if tel and not self.picker:
                chips = []
                if tel.get("in_ship"):
                    if tel.get("doors_locked") is False and tel.get("armistice") is False:
                        chips.append((tr_fn("ov_unlocked"), pal["bad_bg"], pal["bad_bd"], pal["bad"]))
                    if tel.get("landed") and tel.get("engines_on"):
                        chips.append((tr_fn("ov_eng_on"), pal["accent_bg"], pal["accent_bd"], pal["accent"]))
                    if tel.get("cruise") and (tel.get("radar_alt_m") or 9999) < 1500:
                        chips.append((tr_fn("ov_cruise"), pal["accent_bg"], pal["accent_bd"], pal["accent"]))
                    if tel.get("vtol"):
                        chips.append((tr_fn("ov_vtol"), pal["info_bg"], pal["info_bd"], pal["info"]))
                    if tel.get("prox_warn"):
                        chips.append((tr_fn("ov_prox"), pal["bad_bg"], pal["bad_bd"], pal["bad"]))
                else:
                    if tel.get("o2_pct") is not None and tel["o2_pct"] < 85:
                        chips.append((f"O2 {tel['o2_pct']}%", pal["bad_bg"] if tel["o2_pct"] < 35 else pal["card2"], pal["bad_bd"] if tel["o2_pct"] < 35 else pal["line2"], pal["bad"] if tel["o2_pct"] < 35 else pal["text"]))
                    # -273 °C ohne breathable-Flag ist CIGs uninitialisierter 0-K-Standardwert
                    if tel.get("ext_temp") is not None and tel["ext_temp"] > -265 and abs(tel["ext_temp"]) > 55:
                        chips.append((f"{tel['ext_temp']} °C", pal["accent_bg"], pal["accent_bd"], pal["accent"]))
                    if tel.get("grav") is not None and tel["grav"] > 0.05 and (tel["grav"] < 0.75 or tel["grav"] > 1.25):
                        chips.append((f"{tel['grav']:.2f}G", pal["card2"], pal["line2"], pal["muted"]))
                    if tel.get("breathable") is False:
                        chips.append(("NO O2", pal["accent_bg"], pal["accent_bd"], pal["accent"]))
                    if (tel.get("rad_rate") or 0) > 0.5:
                        chips.append((f"RAD {tel['rad_rate']:.1f}", pal["bad_bg"], pal["bad_bd"], pal["bad"]))
                if chips:
                    cx = x
                    for lbl, cbg, cbd, cfg in chips[:4]:
                        cw_p = tw_of(lbl, f11b) + 14
                        if cx + cw_p > x + w:
                            break
                        pill(cx, y, lbl, cbg, cbd, cfg)
                        cx += cw_p + 5
                    y += 26

            # ---- Auto 3D SCU Cargo Grid Load Plan (landed && doorsOpen / am Stopp gelandet / manuell)
            if self._want_cargo_grid() and not self.picker:
                y = self._draw_cargo_grid_block(p, pal, (self.data or {}).get("cargoMap"), x, y, w, f11, f11b, f12, f12b, box, txt, tw_of)
                return y + 10

            # ---- In-Ship Status Bar ÜBER der Route (Schilde · Waffen/Modus · QT · H2, Standard: An, in Einstellungen abschaltbar)
            ship_bar_shown = False
            if tel and tel.get("in_ship") and bool(self.c.get("ovl_ship_bar", True)) and not self.picker:
                sb_cells = []
                shd_v = tel.get("shield_pct")
                if shd_v is not None or tel.get("shields_on") is not None:
                    shd_s = tr_fn("ov_off") if tel.get("shields_on") is False else (f"{int(shd_v)}%" if shd_v is not None else tr_fn("ov_on"))
                    shd_c = pal["dim"] if tel.get("shields_on") is False else (pal["bad"] if (shd_v is not None and shd_v < 30) else (pal["accent"] if (shd_v is not None and shd_v < 65) else pal["good"]))
                    sb_cells.append(("SHD", shd_s, shd_c, (shd_v / 100.0) if shd_v is not None else None))
                if tel.get("weapons_on") is not None:
                    wpn_on = bool(tel.get("weapons_on"))
                    sb_cells.append(("WPN", (tel.get("master_mode") or tr_fn("ov_on")) if wpn_on else tr_fn("ov_off"), pal["accent"] if wpn_on else pal["dim"], None))
                elif tel.get("master_mode"):
                    mm = str(tel.get("master_mode") or "")
                    sb_cells.append(("MOD", mm, pal["accent"] if mm == "SCM" else pal["text"], None))
                elif tel.get("decoy") is not None or tel.get("noise") is not None:
                    sb_cells.append(("CM", f"{tel.get('decoy') or 0}/{tel.get('noise') or 0}", pal["text"], None))
                if tel.get("qt_pct") is not None:
                    qv = int(tel["qt_pct"])
                    sb_cells.append(("QT", f"{qv}%", pal["bad"] if qv < 18 else pal["accent"], qv / 100.0))
                if tel.get("h2_pct") is not None:
                    hv = int(tel["h2_pct"])
                    sb_cells.append(("H2", f"{hv}%", pal["bad"] if hv < 20 else pal["info"], hv / 100.0))
                if sb_cells:
                    sb_h = 32
                    n_c = len(sb_cells)
                    gap_c = 6
                    cw_s = (w - gap_c * (n_c - 1)) / float(n_c)
                    for ci, (clbl, cval, ccol, cpct) in enumerate(sb_cells):
                        cx_s = int(round(x + ci * (cw_s + gap_c)))
                        cr_s = QRect(cx_s, int(y), int(round(cw_s)), sb_h)
                        box(cr_s, pal["card"], pal["line"], 8)
                        txt(clbl, f11, pal["dim"], cr_s.x() + 8, cr_s.y() + 4, 28, 16)
                        txt(cval, f11s, ccol, cr_s.x() + 36, cr_s.y() + 4, max(16, cr_s.width() - 44), 16, Qt.AlignRight | Qt.AlignVCenter)
                        if cpct is not None and p is not None:
                            bx_t = cr_s.x() + 8; by_t = cr_s.y() + 24; bw_t = cr_s.width() - 16
                            p.setPen(Qt.NoPen); p.setBrush(QColor(pal["track"]))
                            p.drawRoundedRect(QRectF(bx_t, by_t, bw_t, 3), 1.5, 1.5)
                            p.setBrush(QColor(ccol))
                            p.drawRoundedRect(QRectF(bx_t, by_t, max(3.0, bw_t * max(0.0, min(1.0, cpct))), 3), 1.5, 1.5)
                    y += sb_h + 8
                    ship_bar_shown = True

            # ---- Picker mode (only when unlocked)
            if self.picker:
                pins = (self.data or {}).get("pins") or []
                if not pins:
                    txt(tr_fn("ov_nopins"), f12, pal["muted"], x, y, w, 20)
                    y += 28
                else:
                    for i, pin in enumerate(pins[:6]):
                        pid = str((pin or {}).get("id") or "")
                        pt = str((pin or {}).get("title") or "?").replace("➜", "›").replace("→", "›")
                        pr = float((pin or {}).get("profit") or 0)
                        sh_n = str((pin or {}).get("ship") or "")
                        p_stops = (pin or {}).get("stops") or []
                        r = QRect(x, y, w, 50)
                        active_p = (i == self.sel)
                        box(r, pal["card"], pal["accent_bd"] if active_p else pal["line"], 10)
                        txt(pt, f12b, pal["text"], x + 12, y + 6, w - 24, 18)
                        sub = f"{sh_n} · {tr_fn('ov_stops_n', n=len(p_stops))}" + (f" · +{_fmt_big(pr)} aUEC" if pr > 0 else "")
                        txt(sub, f11, pal["muted"], x + 12, y + 26, w - 24, 18)
                        if p is not None:
                            self._hits.append((r, "pick", pid))
                        y += 58
                btn(QRect(x, y, w, 32), tr_fn("ov_back"), False, "picker")
                return y + 44

            # ---- Live Fortschritts-Timeline (Standort Knoten 0 mit grünem Punkt -> gestrichelte Bahn -> Ziel 1 -> Ziel 2)
            loc_cur = str((tel or {}).get("loc") or "").strip()
            route_dest = str(stops[nxt_stop_idx].get("name") or "").strip() if stops else ""
            qt_dest = str((tel or {}).get("qt_dest") or "").strip()
            nav_dest = (nav["step1"] if nav else "") or qt_dest or route_dest or c_dest
            nav_leaf = (nav["dst_name"] if nav else "") or qt_dest or route_dest or c_leaf
            dist_m = nav["show_dist"] if nav else (tel or {}).get("qt_dist_m")
            at_dest = bool(nav["at_final"]) if nav else bool(nav_leaf and norm_loc_match(loc_cur, nav_leaf))
            near_dest = bool(nav["near_final"]) if nav else at_dest

            if tel and nav and (ph in ("atmo", "orbit", "qt") or (ph == "ground" and (nav["cross_sys"] or nav["step1"] or nav["step2"]))):
                is_qt = (ph == "qt")
                is_flying = ph in ("atmo", "orbit", "qt")
                has_cm_avail = bool(isinstance((self.data or {}).get("cargoMap"), dict) and ((self.data or {}).get("cargoMap") or {}).get("bays"))
                cur_node_s = str(nav.get("cur_node") or loc_cur or nav.get("cur_sys") or tel.get("ship") or "Star Citizen").strip()
                step1_s = str(nav.get("step1") or "").strip()
                step2_s = str(nav.get("step2") or "").strip()
                if is_flying and near_dest and has_cm_avail and not step2_s:
                    step2_s = tr_fn("ov_act_grid_hint")
                tip_line = nav["tip"] if is_flying else ""
                prog = float(nav.get("progress") or 0.0) if (step1_s and not at_dest) else 0.0
                in_transit = bool(step1_s and not at_dest and prog > 0.06)

                # Knoten 0 rechte Info (System ohne Doppelung mit Transit-Zeile; bei Ankunft Vor Ort + Auto Load)
                cur_meta_parts = []
                if not at_dest:
                    if nav.get("cur_sys") and nav["cur_sys"].lower() not in cur_node_s.lower():
                        cur_meta_parts.append(nav["cur_sys"])
                cur_meta_s = " · ".join(cur_meta_parts)

                # Transitzwischenzeile neben der gestrichelten Strecke (null Doppelung mit Zeile 1 ETA/Distanz!)
                transit_parts = []
                if in_transit or is_qt or is_flying:
                    if is_qt:
                        if tel.get("qt_state") == "aligning":
                            transit_parts.append(f"Spooling {round(tel.get('qt_spool', 0) * 100)}%")
                        if dist_m:
                            transit_parts.append(_fmt_dist(dist_m))
                    elif is_flying:
                        if tel.get("speed_ms") is not None and float(tel["speed_ms"] or 0) > 1.0:
                            transit_parts.append(_fmt_speed(tel["speed_ms"], unit))
                        if not dist_m and (tel.get("alt_m") is not None or tel.get("radar_alt_m") is not None):
                            av = tel.get("radar_alt_m") if (tel.get("radar_alt_m") is not None and tel.get("radar_alt_m") < 2500) else tel.get("alt_m")
                            if av is not None and av < 35000:
                                transit_parts.append(tr_fn("ov_alt_short", a=_fmt_alt(av)))
                    if is_flying and not ship_bar_shown and tel.get("qt_pct") is not None:
                        transit_parts.append(f"QT {tel['qt_pct']}%")
                transit_s = " · ".join(transit_parts)

                # Exakte vertikale Geometrie mit garantierter Kollisionsfreiheit (>= 12 px Abstand zum grünen Punkt!)
                gap_01 = 26 if step1_s else 0
                y0 = y + 9
                y1 = y0 + 20 + gap_01
                y2 = y1 + 30
                cur_bottom = y0 + 20
                if step1_s:
                    cur_bottom = y1 + 20
                if step2_s:
                    cur_bottom = y2 + 20
                row_tip_h = 20 if tip_line else 0
                row_bar_h = 12 if is_qt else 0
                card_h = (cur_bottom - y) + row_tip_h + row_bar_h + 10
                fr = QRect(x, y, w, card_h)
                box(fr, pal["card"], pal["good_bd"] if near_dest else (pal["accent_bd"] if (is_qt or nav["cross_sys"]) else pal["line2"]), 10)

                tx_dot = x + 16
                s_x = x + 30
                y0_c = y0 + 10.0
                y1_c = y1 + 10.0
                y2_c = y2 + 10.0
                bm = nav["badge_mode"]

                if p is not None:
                    dash_dim = QPen(col_fill(pal["dim"], 155), 1.6, Qt.CustomDashLine)
                    dash_dim.setDashPattern([3.5, 3.0])
                    dash_dim.setCapStyle(Qt.FlatCap)
                    dash_ok = QPen(col_crisp(pal["good"]), 1.7, Qt.CustomDashLine)
                    dash_ok.setDashPattern([3.5, 2.5])
                    dash_ok.setCapStyle(Qt.FlatCap)

                    # Gestrichelte Strecke Knoten 0 -> Knoten 1 + wandernder grüner Punkt!
                    if step1_s:
                        if in_transit:
                            norm_p = max(0.0, min(1.0, (prog - 0.06) / 0.88))
                            y_dot = y0_c + 12.0 + (y1_c - y0_c - 24.0) * norm_p
                            # Oberer zurückgelegter Teil (grün gestrichelt)
                            if y_dot - 6.0 > y0_c + 5.0:
                                p.setPen(dash_ok)
                                p.drawLine(QPointF(tx_dot, y0_c + 5.0), QPointF(tx_dot, y_dot - 6.0))
                            # Unterer verbleibender Teil (neutral gestrichelt)
                            if y1_c - 6.0 > y_dot + 6.0:
                                p.setPen(dash_dim)
                                p.drawLine(QPointF(tx_dot, y_dot + 6.0), QPointF(tx_dot, y1_c - 6.0))
                            # Ruhiger Start-Anker auf Knoten 0 (kein weißer Punkt!)
                            p.setBrush(QBrush(col_fill(pal["card"])))
                            p.setPen(QPen(col_fill(pal["good"], 140), 1.4))
                            p.drawEllipse(QPointF(tx_dot, y0_c), 3.0, 3.0)
                            # Lebendiger grüner Live-Punkt auf der Bahn
                            p.setPen(Qt.NoPen); p.setBrush(QBrush(col_fill(pal["good"], 52)))
                            p.drawEllipse(QPointF(tx_dot, y_dot), 6.6, 6.6)
                            p.setBrush(QBrush(col_crisp(pal["good"])))
                            p.drawEllipse(QPointF(tx_dot, y_dot), 4.1, 4.1)
                        else:
                            p.setPen(dash_dim)
                            p.drawLine(QPointF(tx_dot, y0_c + 6.5), QPointF(tx_dot, y1_c - 6.0))
                            # Grüner Live-Punkt direkt auf Knoten 0 (Standort)
                            p.setPen(Qt.NoPen); p.setBrush(QBrush(col_fill(pal["good"], 48)))
                            p.drawEllipse(QPointF(tx_dot, y0_c), 6.6, 6.6)
                            p.setBrush(QBrush(col_crisp(pal["good"])))
                            p.drawEllipse(QPointF(tx_dot, y0_c), 4.1, 4.1)
                    else:
                        p.setPen(Qt.NoPen); p.setBrush(QBrush(col_fill(pal["good"], 48)))
                        p.drawEllipse(QPointF(tx_dot, y0_c), 6.6, 6.6)
                        p.setBrush(QBrush(col_crisp(pal["good"])))
                        p.drawEllipse(QPointF(tx_dot, y0_c), 4.1, 4.1)

                    # Gestrichelte Strecke Knoten 1 -> Knoten 2
                    if step1_s and step2_s:
                        p.setPen(dash_dim)
                        p.drawLine(QPointF(tx_dot, y1_c + 6.0), QPointF(tx_dot, y2_c - 5.0))

                    # Knoten 1 Marker: hohle Ziel-Raute in Bernstein/Grün (NIEMALS ein weißer Punkt!)
                    if step1_s:
                        m1_c = pal["good"] if near_dest else pal["accent"]
                        dia = QPolygonF([
                            QPointF(tx_dot, y1_c - 4.3), QPointF(tx_dot + 4.3, y1_c),
                            QPointF(tx_dot, y1_c + 4.3), QPointF(tx_dot - 4.3, y1_c),
                        ])
                        p.setBrush(QBrush(col_fill(pal["card"])))
                        p.setPen(QPen(col_crisp(m1_c), 1.6))
                        p.drawPolygon(dia)

                    # Knoten 2 Marker: dezenter hohler Ziel-Ring
                    if step2_s:
                        p.setBrush(QBrush(col_fill(pal["card"])))
                        p.setPen(QPen(col_crisp(pal["dim"]), 1.4))
                        p.drawEllipse(QPointF(tx_dot, y2_c), 3.1, 3.1)
                    p.setBrush(Qt.NoBrush)

                # ---- Zeile 0: Aktueller Standort (gleiches Design wie Wegpunkte, KEIN "Hier:"-Präfix!)
                r0_w = 0
                if at_dest:
                    ht_s = tr_fn("ov_nav_here_tag")
                    hw = tw_of(ht_s, f11b) + 14
                    pill(x + w - 10 - hw, y0, ht_s, pal["card2"], pal["line2"], pal["good"])
                    r0_w = hw + 8
                elif cur_meta_s:
                    r0_w = tw_of(cur_meta_s, f11) + 10
                    txt(cur_meta_s, f11, pal["dim"], x + 10, y0, w - 20, 20, Qt.AlignRight | Qt.AlignVCenter)
                txt(cur_node_s, f12b if in_transit else f13b, pal["muted"] if in_transit else pal["text"],
                    s_x, y0, max(40, w - (s_x - x) - r0_w - 10), 20)

                # ---- Transit-Zwischenzeile auf Höhe der gestrichelten Bahn (y0 + 22..40, null Überlappung!)
                if step1_s and transit_s:
                    txt(transit_s, f11, pal["good"] if in_transit else pal["dim"], s_x, y0 + 23, w - (s_x - x) - 10, 18)

                # ---- Zeile 1: Nächster Wegpunkt (NIEMALS "jetzt" -> Distanz / ETA / Anfliegen / Sprung / Auto Load)
                if step1_s:
                    lead_w = 0
                    if bm == "qt":
                        lead_w = pill(s_x, y1, "QT", pal["card2"], pal["line2"], pal["accent"]) + 7
                    elif bm == "near":
                        lead_w = pill(s_x, y1, tr_fn("ov_near_dest"), pal["card2"], pal["line2"], pal["good"]) + 7
                    elif bm == "jump":
                        lead_w = pill(s_x, y1, tr_fn("ov_nav_jump"), pal["card2"], pal["line2"], pal["accent"]) + 7

                    right_s = ""
                    right_c = pal["accent"]
                    if is_qt:
                        right_s = _fmt_eta(tel["qt_eta"]) if tel.get("qt_eta") is not None else f"{round(tel.get('qt_calib', 0) * 100)}%"
                    elif dist_m is not None and dist_m > 0:
                        right_s = _fmt_dist(dist_m)
                        right_c = pal["good"] if near_dest else pal["accent"]
                    elif bm == "atmo":
                        right_s = tr_fn("ov_nav_climb")
                        right_c = pal["accent"]
                    elif at_dest:
                        right_s = tr_fn("ov_nav_then")
                        right_c = pal["dim"]
                    else:
                        right_s = tr_fn("ov_nav_go")
                        right_c = pal["accent"]

                    r1_x = x + w - 10
                    if right_s:
                        rw_txt = tw_of(right_s, f12b)
                        txt(right_s, f12b, right_c, x + 10, y1, w - 20, 20, Qt.AlignRight | Qt.AlignVCenter)
                        r1_x -= rw_txt + 6
                    txt(step1_s, f13b, pal["text"], s_x + lead_w, y1, max(40, r1_x - (s_x + lead_w)), 20)

                # ---- Zeile 2: Übernächstes Ziel (rein Navigation, kein doppeltes Auto Load)
                cy_n = cur_bottom + 4
                if step2_s:
                    end_lbl = tr_fn("ov_nav_goal") if nav.get("step2_is_final") else tr_fn("ov_nav_then")
                    tw_end = tw_of(end_lbl, f11) + 10
                    txt(step2_s, f12, pal["muted"], s_x, y2, max(40, w - (s_x - x) - tw_end - 10), 20)
                    txt(end_lbl, f11, pal["dim"], x + 10, y2, w - 20, 20, Qt.AlignRight | Qt.AlignVCenter)

                if tip_line:
                    txt("· " + tip_line, f11, pal["dim"], s_x, cy_n, w - (s_x - x) - 10, 17)
                    cy_n += row_tip_h

                if is_qt:
                    bar_y = y + card_h - 10
                    qbar_p = tel.get("qt_spool", 0.0) if tel.get("qt_state") == "aligning" else prog
                    bar(x + 12, bar_y, w - 24, qbar_p, pal["accent"] if tel.get("qt_state") == "aligning" else pal["good"])
                y += card_h + 8

            # ---- Live Tracked SC Contract Card (IMMER sofort sichtbar in ALLEN Phasen: Boden, Normalflug, Orbit, QT!)
            if c_live and c_live.get("title"):
                obj_s = str(c_live.get("obj") or c_live.get("giver") or "").strip()
                objs_extra = [o for o in (c_live.get("objs") or []) if o and o != obj_s][:1]
                # Dynamische Höhe für mehrzeilige Ziel-Texte (damit Stationsnamen nie abgeschnitten werden)
                fm11 = fms.get(id(f11)) or QFontMetrics(f11)
                obj_rect = fm11.boundingRect(QRect(0, 0, max(80, w - 20), 60), Qt.AlignLeft | Qt.TextWordWrap, obj_s) if obj_s else QRect(0, 0, 0, 0)
                obj_h = min(36, max(18, obj_rect.height() + 2)) if obj_s else 0
                extra_h = 18 if objs_extra else 0
                c_at = bool(c_leaf and (norm_loc_match(loc_cur, c_leaf) or (dist_m is not None and dist_m <= 2000 and norm_loc_match(nav_leaf, c_leaf))))
                c_near = bool(c_at or (near_dest and c_leaf and norm_loc_match(nav_leaf, c_leaf)))
                c_hint = ""
                if c_at or c_near or (ph == "ground" and tel and tel.get("doors_open")):
                    c_hint = tr_fn("ov_act_deliver" if c_act == "deliver" else "ov_act_load") if c_act else ""
                hint_h = 20 if c_hint else 0
                cr_h = 34 + obj_h + extra_h + hint_h + 6
                cr = QRect(x, y, w, cr_h)
                box(cr, pal["card"], pal["good_bd"] if c_at else pal["line"], 10)
                prog_s = f"{c_live['done']}/{c_live['total']}" if c_live.get("total") else "SC"
                pw = pill(x + 10, y + 7, prog_s, pal["good_bg"], pal["good_bd"], pal["good"])
                cd_s = _fmt_cd(c_live.get("ends_ms"))
                cd_w = (tw_of(cd_s, f11b) + 10) if cd_s else 0
                txt(c_live["title"], f12b, pal["text"], x + 10 + pw + 8, y + 7, max(40, w - pw - cd_w - 28), 20)
                if cd_s:
                    txt(cd_s, f11b, pal["accent"], x + 10, y + 7, w - 20, 20, Qt.AlignRight | Qt.AlignVCenter)
                cy_c = y + 31
                if obj_s and p is not None:
                    p.setFont(f11)
                    p.setPen(col_crisp(pal["muted"]))
                    p.drawText(QRect(int(x + 10), int(cy_c), int(w - 20), int(obj_h)), Qt.AlignLeft | Qt.AlignTop | Qt.TextWordWrap, obj_s)
                cy_c += obj_h
                if objs_extra:
                    txt("· " + objs_extra[0], f11, pal["dim"], x + 10, cy_c, w - 20, 16)
                    cy_c += extra_h
                if c_hint:
                    txt("› " + c_hint, f11b, pal["good"], x + 10, cy_c + 1, w - 20, 18)
                y += cr_h + 8

            # ---- Active Route Stops (auch im Normalflug & Anflug immer sichtbar!)
            if not stops:
                if not (c_live and c_live.get("title")) and not (ph in ("atmo", "orbit", "qt") and self.locked):
                    r_emp = QRect(x, y, w, 56)
                    box(r_emp, pal["card"], pal["line"], 10)
                    txt(tr_fn("ov_none"), f13b, pal["text"], x + 12, y + 9, w - 24, 20)
                    txt(tr_fn("ov_none_sub"), f11, pal["muted"], x + 12, y + 30, w - 24, 18)
                    y += 64
                if not self.locked:
                    btn(QRect(x, y, w, 32), tr_fn("ov_pins"), True, "picker")
                    y += 40
            else:
                if ph in ("atmo", "orbit", "qt"):
                    indices = [nxt_stop_idx]
                else:
                    indices = [step]

                cm_obj = (self.data or {}).get("cargoMap") or {}
                cm_seq = cm_obj.get("seq") or []
                ship_for_box = str((act or {}).get("ship") or cm_obj.get("ship") or (tel or {}).get("ship") or "")
                max_box_ship = _infer_max_box(ship_for_box, cm_obj.get("cap") or 0)

                def bx_for_move(it_name, qty_val):
                    k_it = _clean_item_name(it_name).lower()
                    if not k_it:
                        return ""
                    fallback_bx = ""
                    for q_cm in cm_seq:
                        if isinstance(q_cm, dict) and q_cm.get("bx") and _clean_item_name(q_cm.get("item") or "").lower() == k_it:
                            if abs(int(q_cm.get("scu") or 0) - int(qty_val or 0)) <= 2:
                                return str(q_cm["bx"])
                            if not fallback_bx:
                                fallback_bx = str(q_cm["bx"])
                    return fallback_bx
                f_ch = f11s

                for idx in indices:
                    s = stops[idx]
                    here = (idx == step and ph == "ground" and (not tel or norm_loc_match(loc_cur, str(s.get("name") or "")))) or (at_dest and norm_loc_match(str(s.get("name") or ""), nav_leaf))
                    is_nxt = (not here) and (idx == nxt_stop_idx)
                    moves = self._moves(s)
                    # Vorab exakte Höhe inkl. SCU-Kisten-Chips je Ware berechnen (IMMER für Kauf UND Verkauf!)
                    move_rows = []
                    extra_h = 0
                    for sell, item, qty, _pr, bx_raw in moves:
                        clean_it = _clean_item_name(item) or item
                        bx_eff = bx_raw or _extract_inline_crates(item) or bx_for_move(clean_it, qty)
                        chips_m = self._parse_crate_chips(bx_eff, qty) if bx_eff else (_fallback_crate_chips(qty, max_box_ship) if int(qty or 0) > 0 else [])
                        c_rows = 0
                        if chips_m:
                            c_rows = 1
                            cx_m = 0
                            for ch_s in chips_m:
                                cw_m = tw_of(ch_s, f_ch) + 12
                                if cx_m > 0 and cx_m + cw_m > w - 78:
                                    c_rows += 1; cx_m = cw_m + 4
                                else:
                                    cx_m += cw_m + 4
                        extra_h += c_rows * 20 + (3 if c_rows else 0)
                        move_rows.append((sell, clean_it, qty, chips_m, c_rows))
                    ch = 36 + len(move_rows) * 21 + extra_h + (6 if move_rows else 0)
                    sr = QRect(x, y, w, ch)
                    box(sr, pal["card"], pal["accent_bd"] if (here or is_nxt) else pal["line"], 10)
                    col = STOP_COLS[idx % len(STOP_COLS)]
                    if p is not None:
                        p.setPen(Qt.NoPen)
                        p.setBrush(QBrush(col_crisp(col)))
                        p.drawEllipse(x + 12, y + 14, 7, 7)
                        p.setBrush(Qt.NoBrush)
                    tag = tr_fn("ov_nav_here_tag") if here else (tr_fn("ov_near_dest") if near_dest and is_nxt else (tr_fn("ov_next") if is_nxt else ""))
                    s_auto = _stop_auto_load(s)
                    rx_st = x + w - 12
                    if tag:
                        tag_col = pal["good"] if (here or (near_dest and is_nxt)) else (pal["accent"] if is_nxt else pal["muted"])
                        tw_t = tw_of(tag, f11b)
                        txt(tag, f11b, tag_col, x + 12, y + 8, w - 24, 20, Qt.AlignRight | Qt.AlignVCenter)
                        rx_st -= tw_t + 6
                    if s_auto:
                        al_s = tr_fn("ov_autoload")
                        aw_s = tw_of(al_s, f11b) + 14
                        if rx_st - aw_s > x + 90:
                            rx_st -= aw_s
                            pill(rx_st, y + 8, al_s, pal["card2"], pal["line2"], pal["good"])
                            rx_st -= 6
                    txt(str(s.get("name") or "?"), f13b, pal["text"], x + 26, y + 8, max(40, rx_st - (x + 26)), 20)
                    my = y + 33
                    for sell, item, qty, chips_m, c_rows in move_rows:
                        act_lbl = tr_fn("ov_sell") if sell else tr_fn("ov_buy")
                        act_col = pal["good"] if sell else pal["muted"]
                        qty_s = f"{_fmt_num(qty)} SCU"
                        qw = tw_of(qty_s, f12b) + 8
                        txt(act_lbl, f12b, act_col, x + 12, my, 52, 18)
                        if p is not None:
                            p.setPen(Qt.NoPen)
                            p.setBrush(QBrush(QColor(commodity_color(item))))
                            p.drawRoundedRect(QRectF(x + 66, my + 5.5, 7, 7), 2, 2)
                            p.setBrush(Qt.NoBrush)
                        txt(item, f12, pal["text"], x + 78, my, w - 90 - qw, 18)
                        txt(qty_s, f12b, pal["text"], x + 12, my, w - 24, 18, Qt.AlignRight | Qt.AlignVCenter)
                        my += 21
                        if chips_m:
                            cx_c = x + 66
                            for ch_s in chips_m:
                                cw_c = tw_of(ch_s, f_ch) + 12
                                if cx_c > x + 66 and cx_c + cw_c > x + w - 12:
                                    cx_c = x + 66; my += 20
                                cr_c = QRect(int(cx_c), int(my), int(cw_c), 17)
                                box(cr_c, pal["card2"], pal["line2"], 5)
                                txt(ch_s, f_ch, pal["muted"], cr_c.x(), cr_c.y(), cr_c.width(), cr_c.height(), Qt.AlignCenter)
                                cx_c += cw_c + 4
                            my += 23
                    y += ch + 8

                if ph == "ground" and step + 1 < len(stops):
                    nxt_name = str(stops[step + 1].get("name") or "?")
                    txt(f"{tr_fn('ov_after')} › {nxt_name}", f11, pal["muted"], x + 2, y - 2, w - 4, 18)
                    y += 20

                if not self.locked:
                    b1 = int((w - 16) * 0.27)
                    b2 = int((w - 16) * 0.33)
                    b3 = max(60, w - 16 - b1 - b2)
                    btn(QRect(x, y, b1, 32), tr_fn("ov_prev"), False, "prev")
                    btn(QRect(x + b1 + 8, y, b2, 32), tr_fn("ov_replan"), False, "replan")
                    is_last = (step >= len(stops) - 1)
                    btn(QRect(x + b1 + b2 + 16, y, b3, 32), tr_fn("ov_finish" if is_last else "ov_nextbtn"), True, "stop" if is_last else "next")
                    y += 40

            # Clean footer (no noisy hotkey chrome in locked flight unless profit/session exists)
            foot_l = []
            if act and float(act.get("profit") or 0) > 0:
                foot_l.append(f"+{_fmt_big(float(act['profit']))} aUEC")
            if tel and tel.get("session_profit") and ph == "ground":
                sgn = "+" if tel["session_profit"] > 0 else ""
                foot_l.append(f"{tr_fn('ov_sess')} {sgn}{_fmt_big(tel['session_profit'])}")
            if foot_l or not self.locked:
                hint_r = "" if self.locked else (tr_fn("ov_routes") + " ›")
                hint_w = (tw_of(hint_r, f11) + 8) if hint_r else 0
                if foot_l:
                    txt("  ·  ".join(foot_l), f11, pal["good"], x, y, max(0, w - hint_w), 18)
                if hint_r:
                    txt(hint_r, f11, pal["accent"], x, y, w, 18, Qt.AlignRight | Qt.AlignVCenter)
                    if p is not None:
                        self._hits.append((QRect(x + max(0, w - hint_w), y - 2, hint_w, 22), "picker", ""))
                y += 22
            return y + 8

        def mousePressEvent(self, ev):
            if self._eff_locked() or ev.button() != Qt.LeftButton:
                return
            raw_pt = ev.position().toPoint()
            pt = QPoint(raw_pt.x() - self._oled_shift[0], raw_pt.y() - self._oled_shift[1])
            for r, cmd, cid in self._hits:
                if r.contains(pt):
                    if cmd == "picker": self.toggle_picker()
                    elif cmd == "grid_toggle":
                        self._grid_manual = not self._grid_manual
                        self._layout_key = None; self._relayout()
                    elif cmd == "grid_stage":
                        self._grid_stage = int(cid or 0)
                        self._grid_stage_manual = True
                        self._layout_key = None; self._relayout()
                    elif cmd == "grid_cam":
                        self._grid_cam = (self._grid_cam + 1) % 3
                        self._layout_key = None; self._relayout()
                    else:
                        self.command.emit(cmd, cid)
                    return
            # Gesamte freie Fläche der Karte ist greifbar (besonders bequem im ESC-Menü!)
            if self._ls_active:
                sc = self._valid_screen(self._ls_screen) or self._valid_screen(self.screen()) or QGuiApplication.primaryScreen()
                sw = sc.geometry().width() if sc else 1920
                sh = sc.geometry().height() if sc else 1080
                z = str(self.c.get("ovl_zone") or "mid_right")
                if z == "custom" and self._ls_custom_xy:
                    sx, sy = self._ls_custom_xy
                elif z == "top_left": sx, sy = 68, 52
                elif z == "mid_left": sx, sy = 68, max(240, round(sh * 0.34))
                elif z == "bot_right": sx, sy = max(0, sw - self.width() - 68), max(0, sh - self.height() - max(56, round(sh * 0.05)))
                elif z == "uw_left": sx, sy = 68, max(0, (sh - self.height()) // 2)
                elif z == "uw_right": sx, sy = max(0, sw - self.width() - 68), max(0, (sh - self.height()) // 2)
                else: sx, sy = max(0, sw - self.width() - 68), max(390, round(sh * 0.40))
                self._ls_drag_start = (int(sx), int(sy))
                self._ls_drag_target = (int(sx), int(sy))
                self._ls_drag_pt = raw_pt
                if self._ls_ghost is None:
                    self._ls_ghost = _DragGhost()
                self._ls_ghost.show_at(sc, sx, sy, self.width(), self.height())
            elif os.environ.get("WAYLAND_DISPLAY") and self.windowHandle():
                self.c["ovl_zone"] = "custom"
                self.windowHandle().startSystemMove()
            else:
                self._drag_off = ev.globalPosition().toPoint() - self.frameGeometry().topLeft()

        def mouseMoveEvent(self, ev):
            if self._eff_locked():
                if self._ls_drag_pt is not None or self._drag_off is not None:
                    self._cancel_drag()
                return
            if self._ls_active and self._ls_drag_pt is not None and self._ls_drag_start is not None:
                # Original-Overlay bleibt während des Ziehens ortsfest -> ev.position() ist 100% exaktes Pixel-Delta ohne Sprünge!
                pt = ev.position().toPoint()
                dx = pt.x() - self._ls_drag_pt.x()
                dy = pt.y() - self._ls_drag_pt.y()
                sc = self._valid_screen(self._ls_screen) or self._valid_screen(self.screen()) or QGuiApplication.primaryScreen()
                sw = sc.geometry().width() if sc else 1920
                sh = sc.geometry().height() if sc else 1080
                nx = max(0, min(sw - self.width(), self._ls_drag_start[0] + dx))
                ny = max(0, min(sh - self.height(), self._ls_drag_start[1] + dy))
                self._ls_drag_target = (int(nx), int(ny))
                if self._ls_ghost is not None:
                    self._ls_ghost.show_at(sc, nx, ny, self.width(), self.height())
                return
            if self._drag_off is not None:
                np = ev.globalPosition().toPoint() - self._drag_off
                self.move(np)
                return
            raw_pt = ev.position().toPoint()
            pt = QPoint(raw_pt.x() - self._oled_shift[0], raw_pt.y() - self._oled_shift[1])
            over = any(r.contains(pt) for r, _, _ in self._hits)
            self.setCursor(Qt.PointingHandCursor if over else Qt.SizeAllCursor)

        def mouseReleaseEvent(self, ev):
            if ev.button() != Qt.LeftButton:
                return
            if self._ls_drag_pt is not None:
                self._ls_drag_pt = None
                tgt = self._ls_drag_target
                start = self._ls_drag_start
                self._ls_drag_start = None
                self._ls_drag_target = None
                if self._ls_ghost is not None:
                    self._ls_ghost.hide()
                if tgt is not None and start is not None and (abs(tgt[0] - start[0]) >= 3 or abs(tgt[1] - start[1]) >= 3):
                    self._ls_custom_xy = tgt
                    self.apply_wayland_placement(self._valid_screen(self._ls_screen), "custom", custom_xy=tgt, force_recreate=True, ensure_show=True)
                    self.moved.emit(tgt[0], tgt[1])
                return
            if self._drag_off is not None:
                self._drag_off = None
                p = self.pos()
                self.moved.emit(p.x(), p.y())

    return FlightOverlay

# ---------------------------------------------------------------- Pure-Python ISO-18004 QR Encoder & Opt-In Local Deck Server (Paket E)
def _qr_gf_mul(a, b):
    r = 0
    for _ in range(8):
        if b & 1: r ^= a
        hi = a & 0x80; a = (a << 1) & 0xFF
        if hi: a ^= 0x1D
        b >>= 1
    return r

def _qr_rs_ec(data, ec_len):
    gen = [1]
    for i in range(ec_len):
        p = 1
        for _ in range(i): p = _qr_gf_mul(p, 2)
        nxt = [0] * (len(gen) + 1)
        for j, g in enumerate(gen):
            nxt[j] ^= g; nxt[j + 1] ^= _qr_gf_mul(g, p)
        gen = nxt
    rem = list(data) + [0] * ec_len
    for i in range(len(data)):
        f = rem[i]
        if f:
            for j in range(1, len(gen)): rem[i + j] ^= _qr_gf_mul(gen[j], f)
    return rem[len(data):]

def qr_encode_matrix(text):
    """ISO-18004 Byte-Mode ECC-L QR encoder (Versions 1..5, up to 106 UTF-8 bytes, 0 deps)."""
    raw = str(text or "").encode("utf-8")
    specs = [(1, 21, 19, 7, []), (2, 25, 34, 10, [6, 18]), (3, 29, 55, 15, [6, 22]), (4, 33, 80, 20, [6, 26]), (5, 37, 108, 26, [6, 30])]
    spec = next((s for s in specs if len(raw) <= s[2] - 2), None)
    if not spec: return None
    _ver, sz, data_cw, ec_cw, align = spec
    bits = []
    def put(v, n):
        for i in range(n - 1, -1, -1): bits.append((v >> i) & 1)
    put(0b0100, 4); put(len(raw), 8)
    for b in raw: put(b, 8)
    put(0, min(4, data_cw * 8 - len(bits)))
    while len(bits) % 8: bits.append(0)
    cw = [sum(bits[i + k] << (7 - k) for k in range(8)) for i in range(0, len(bits), 8)]
    pad_b = [0xEC, 0x11]
    while len(cw) < data_cw: cw.append(pad_b[len(cw) % 2])
    cw += _qr_rs_ec(cw, ec_cw)

    mat = [[False] * sz for _ in range(sz)]
    fn = [[False] * sz for _ in range(sz)]
    def set_fn(r, c, v):
        if 0 <= r < sz and 0 <= c < sz: mat[r][c] = bool(v); fn[r][c] = True
    def finder(r0, c0):
        for dr in range(-1, 8):
            for dc in range(-1, 8):
                r, c = r0 + dr, c0 + dc
                if 0 <= r < sz and 0 <= c < sz:
                    on = (0 <= dr <= 6 and 0 <= dc <= 6) and (dr in (0, 6) or dc in (0, 6) or (2 <= dr <= 4 and 2 <= dc <= 4))
                    set_fn(r, c, on)
    finder(0, 0); finder(0, sz - 7); finder(sz - 7, 0)
    for i in range(8, sz - 8):
        set_fn(6, i, i % 2 == 0); set_fn(i, 6, i % 2 == 0)
    for ar in align:
        for ac in align:
            if fn[ar][ac]: continue
            for dr in range(-2, 3):
                for dc in range(-2, 3):
                    set_fn(ar + dr, ac + dc, max(abs(dr), abs(dc)) != 1)
    set_fn(sz - 8, 8, True)
    for i in range(9):
        if i != 6: fn[8][i] = True; fn[i][8] = True
    for i in range(sz - 8, sz): fn[8][i] = True
    for i in range(sz - 7, sz): fn[i][8] = True

    all_bits = [(b >> k) & 1 for b in cw for k in range(7, -1, -1)]
    bi, up, col = 0, True, sz - 1
    while col > 0:
        if col == 6: col -= 1
        for r in (range(sz - 1, -1, -1) if up else range(sz)):
            for dc in (0, -1):
                c = col + dc
                if not fn[r][c]:
                    mat[r][c] = bool(all_bits[bi]) if bi < len(all_bits) else False
                    bi += 1
        up = not up; col -= 2

    def fmt_bits(mask):
        d = (0b01 << 3) | mask
        rem = d << 10
        for i in range(4, -1, -1):
            if rem & (1 << (i + 10)): rem ^= 0x537 << i
        return ((d << 10) | rem) ^ 0x5412

    masks = [
        lambda r, c: (r + c) % 2 == 0, lambda r, c: r % 2 == 0, lambda r, c: c % 3 == 0,
        lambda r, c: (r + c) % 3 == 0, lambda r, c: (r // 2 + c // 3) % 2 == 0,
        lambda r, c: (r * c) % 2 + (r * c) % 3 == 0, lambda r, c: ((r * c) % 2 + (r * c) % 3) % 2 == 0,
        lambda r, c: ((r + c) % 2 + (r * c) % 3) % 2 == 0,
    ]
    best, best_pen = None, 1e9
    for mi, mfn in enumerate(masks):
        cand = [row[:] for row in mat]
        for r in range(sz):
            for c in range(sz):
                if not fn[r][c] and mfn(r, c): cand[r][c] = not cand[r][c]
        fb = fmt_bits(mi)
        for i in range(15):
            bit = bool((fb >> i) & 1)
            r1 = i if i < 6 else (i + 1 if i < 8 else 8)
            c1 = 8 if i < 8 else (14 - i if i > 8 else 7)
            cand[r1][c1] = bit
            if i < 8: cand[8][sz - 1 - i] = bit
            else: cand[sz - 15 + i][8] = bit
        pen = 0
        for r in range(sz):
            run = 1
            for c in range(1, sz):
                if cand[r][c] == cand[r][c - 1]: run += 1
                else:
                    if run >= 5: pen += 3 + run - 5
                    run = 1
            if run >= 5: pen += 3 + run - 5
        for c in range(sz):
            run = 1
            for r in range(1, sz):
                if cand[r][c] == cand[r - 1][c]: run += 1
                else:
                    if run >= 5: pen += 3 + run - 5
                    run = 1
            if run >= 5: pen += 3 + run - 5
        for r in range(sz - 1):
            for c in range(sz - 1):
                if cand[r][c] == cand[r][c + 1] == cand[r + 1][c] == cand[r + 1][c + 1]: pen += 3
        dark = sum(sum(1 for x in row if x) for row in cand)
        pen += abs(dark * 100 // (sz * sz) - 50) // 5 * 10
        if pen < best_pen: best_pen, best = pen, cand
    return best

def _local_lan_ip():
    s = None
    try:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(("192.0.2.1", 80))
        return s.getsockname()[0]
    except Exception:
        return "127.0.0.1"
    finally:
        if s is not None:
            try: s.close()
            except Exception: pass

_DECK_UI_B64 = 'H4sIAAAAAAAC/9S9zXYbSZIuuM+n8IQqK4FMAAQC/2CK2RRJSewkRTVJKVtSq7ICiACBJP4yIkASYuqeu5pzepaz6TOrmcWcuVMv0HfTq6s3uU8yn5m7R3j8AAQpVVfdUiUR4eG/5uZm5uZm5j987cz6wXLuimEwGe989QP9iLE9vXicc9yccOzALgVDd+Li3fYuc5TFtR38TNzAFv2h7flu8Di3CAaldk4nT20qcDVyr+czL8iJ/mwauFNkux45wfCx416N+m6JX4qj6SgY2eOS37fH7uNqUZcqDUbB4/7syvUS1XJ3Sv3ZeOYZNT+qtPAv2YXJrDcaoyW3V7Ln81Lfntu9sWsUW7p+ogjyocSXKugHdrDwSz3bw+MyVkNvbPcvS4FnT/3xoo+kTeoLRkGskj3bu5jtu32emfFoeik8d4xx29PRwPUB+qHnDh7ntnRCGRWFH2NFRqgzJwgX8DyxL9wt/+ri+5vJOKyDcpSRGC8nuxnMFv1hSdaRkZ27vcOdFdRb8T/+u3g6Hl0MA379YUtm+OoHBtLOV/8wwABLA7vv3qqnyWi87OYOMWwvt81pnLU7nXkTeyxTrl2qsVuvVOS7M/LnY3vZ9a/t+bbv9bsLb5zPbdE3f2tEVZWQt3w9GwysXEEMqKogn1PvHz+vF4179KLxV+tF8x69aP7VetG6Ry9aD+6FeGqPxz0sqhxXPZ6BouRzux6oS65QVK/P3fGVG4z6tnjhLtwo/XTWmwWz6P3MvZi54tVhrrDtjz64Jdv5deEH3Wql9c227dNyLRFt8kaO2+1Uvtl23ESiZX2zjVXili7seZRa+Wb1IP7RDZ549mjqi+PZdPZlsPzX3gR1PQzN79ef5n36sxbVvup6s1lw+5UQW9+Jo5O9nw72xUnPHzkjeyr2wYXE+ezSRbfy+wdnh89e/HL25uz84Lg8ccT/+G+VslUQ322hcKnUu+gqtrBNLxbe+vjn4G1uT91x91G1gn+WfkeGahP/OjqhhgS36lrWNtdH09l9ZFXwr74tX1HEci23pt9RojaoDeotWSJwb4LuowEnIcdkEbhO91HPwj8b785o0n3UbuLfQOa3+4RE3UeuZbfrvW2dgFb6jXbHilJKg2hsXPJiNkPNtXa/06Kar21vioZ7vQF3tWfjo1tp2A1bZgdfmgYzZEEzzX6fBrz0Zt1HTqfdarTwOl3edB91HLver4clLlwJ0g7+2WbqxXh23fUuenbesprFarNdbDWK5UqjYGaajByVp13E/2vVYtmqxHI4s0DlqNeK8r86VSPrATIc3Nj9QFS7VfGzC4QIXFHbF8xVnmF1ibPXz0LUGE0d96ZM4kyIDj7YJ0DUr/XrNOV47Q27jxoV/GvLd2CE5VhOTX32jMmm3AZ60Cu99/BvIN8hIyB/C//6MgErx0WDVfqfBuK85DoXbsYoq/WCLOW79kR+bxVbxXaxXG8XwsJ9GkAV/5qqTRpBvYl/jkqgIdTwr6XeMYZqB//6ukCqQ32jR8bsWbpDF7Oxk/7ctnSvxrOghAUfuFkY0OBKKMtgNB5n5LCsMEd2P2p1s6HeZRbsKmEdzlW6hmoz/NzzLtPfW+3w+7iX0ceWHmrvpjQcqe+NRtFqWGhfdZG/eqNebOqspvqAeoEOum91LAD6r1EBHPXsOpAFZ8Cgah3/aHqR4I0mjJP0PyOJ5rSNfz2ZtAqjGPb4PppmrapW1G5vMc4Ai9VW5e2RP85qoFJXGTx7MpffG82iVakWq5ZVLDea6nMEVLN0vamhOhhnz0tDw93D2vKcbtWa32zzWzDuttUzCEe3iWfOiA+lYbfW5G+QP0u+fJH4A0FbyyvFpMRQ9Jd+4E5Ki1GxJCVamVCMBIGiFBGKVA9WqTdSNJsYWopZFhcj/uDPwVZRyVOVfOxOx7Pi3mzqz8a2XwyzbH/18SsiVu/MHRcLyLn3cU54evJM7C17rjdfQAT/eUhU8B78cGANGoOO5odux3UHjYgfDvh/Bj906649sAx+6LTdits3+aFTd/puK+KHvXa/7hj8sFO3a722yQ8rDghQK+KH9Vaj0exofojneqsT54cdMK5K0+SHrX69VanH+aHqvcEPK/1Wo14J+WHHrttSGCB+2LdqlVolwQ+xsJ1WO+SHtlN3rYrmh/VOw2o1kvwQILQGrRX8kOmE/K/crqxgiEB6kGysi4pJ7+I8sVorVlvIhnXXbkQcAcBxms7A7UQcLZxUydF6/X7baYccrWPbnZ4TcrSW03bsWsTR2nbH7lUMjqamz+Roar7SHC3qo1VJsbPoY7UZ52htp+P0agZHs91e36lEHK1lta1OO+JojV7TblcijlZvNmrNdhZHqzbqxU6l2NREOsbPoo8hFU5ysyhLpZXFy4zvtQxGFn2uZ7IxAya1FA+LChtMMqSURuebaf4VfW21V3EvhZWNdpJ7Gb1qZzIws3jHSjAwiMPtQSXGwPoWpsSJMTC7Bbmzk2RgBgJZCe5l4H8ni3UlZzrOuIzS9UaKbVWtIghSsVnX0DC5VlQ0lMRiLCtqmMqCjn/1XfG7brfnYmPj0pM9AKu57c1uSthJjqYX3d7Mc7DTRco2KXYuRwHY2ByzczFkki+VW11WDc1tD+Tt41dQpNzqnVUPe9TL7cHYRY1DD5qYbkVyj9sJZGEArLI9tx2HmqpsE3u78GaLqdO9sr08Ef7CtmxAvhNNVilQwhHn6ZKqb9vcC8qcxPkKahuIPXG3Wgdv5T3uUO4Bq+V6NCJUW4pvnWnzu5LJxTrAiTJzGdtFhoT4rph4D4GcSpcg51doF0HXp7Op+/VoQopFm8DZmznLz4DWZDQNx1ypOFfDbdrhD0D2Szfd/ng0//hVmXj7bRqIlKyAiARsaYPSdDGBONHvBjbQGZpCvPuoAD+3G+TrLQJwLuhR54ug6Ltjtx9wse5oOkT2QHVfvQE9IUtA9wHgjEWoPhQQSQJvNoYQcboYu+JRpyumMzFZOM5ScAWuI+YgeyKCkM+ChWyeZJT+wvPR0HzGipxtieXd6vxGQNjB9kyOn6WEQhrQUuLIAjaqVivGs53RwlcfWQ4sbKtpkGksABai+RQsM8ZQlKrTC2k05U+0krZt4Ny0BGlq4ndJosAICG1Hg2VJaVt1MhQ6LHJek+xVYvEN+HXtQd2Bug2ki8YoV7QoVy2/qMZipESPRD7+YeJC0yHyQ0KpLv8tCHvqiLyCbHeAThcI4hL2Ms+tWW83gnVtFaxrULXoKspzb6SrSWZWIldhO6MB/e3jVxoPu9ihj67c2xnAMgqWXbDW8BPATlp0J/qIjbjCmim4F4Tx2bXr6PzUqVXdWdObOAqF4mEhqa0Km7kYzvzgNmPlZ4+ZgBpvg8XYQlgfVsNK7F5Rn5XV6dU9hvhaCm6CW7MM0qIu+JNbhe+1CjDVWA/0alBwWh7ZiwvSZ1Qf9lK3fFyjPvPeKrH2VFpESxOr7AIqmm0k4OTHXGVmG9Rv2Qx32xzCZp0UxCZlDdVmVAM9xwnfS5AyX/xRPLEhe0REjylamejc7RchEw25+VTdsOqxuWivHVZylpK61hRR+2L0NouufZRQKTOq36aRf+VC0QWB0rcZKK4/zy5jX2n3Fn6jvVvsKyWEX4H3GetAfsMeXu/sYnlUWiwf7fdimSghlgNbwFgGvBckVkFHMKFJd4BPnshDnQ0xxje4q1ZXln33oiaRDE/3wDFCJsvAHksi1hq+uI6eZSIJy67Ura47mQfLUNok0Ul+EBGv1xjdTlOXVBOGHGv2ykwm6SGNU2tWAJ2urVk7X8U6XJZ9/kyiLBdHchmmWlqN6YQpz3F4Dr1T3mVNtoEg6MKEjjZIY1OVGILdFHV7PlPiBKhM/3K5TZusyvaHEmu4u1KBoedqUxLFi7vUc4Nr150ycvHUUWtqMuldMA1VKby5w9FYP8+fvhfu9Crv2wPI955rS9UA5SlIgS0T1iGooUgLZpM1aNgDcji3dw0r7DjJ45LsV3Rh4kcEPsVPLIOfrGZ6D145qYW8gtvxro2XVDTMUpxxWQbro+cwG9kG3Boj3Y6Bh7eDzsiD+E/IAgxcTKaaboR1eLPrjaDaTgF1TALHPahVPS5oNBMLmI6Ex25AJ76EjIRypQqOA9xJgrNtwp9U9wTSpiu4TM9f9G4TBCWD5GTwPr2z6w5HjoPVwhvbMNEdY7fnj/zEPtj6yOuXdHwxQpoBLZXT22heGIwahSRJebqAKNP3sJDFltjzbH8oXsxAKlxiRhBt/AB7xkBMleQTk3R69nQKmd9AX+6k2hjzQpdLvr5yyXs04kJBVO7MOXYHyLgdpzBr1iJ0/oWHCjZc8OGEkBcTzX43FH8kqMr+MLGCwk8skRsYVsvGMHMB80xWYzWIXkqaUdMhId1lUbY88GEKNP/bTFz7jnkLxndN25eftXZ6W5MB+69CyGXOo/wEohH4D12Mu4tgKJ5BfczL6wIPtyH/HoxuXGdb6tAjBl6trNA63UE2Vm079CzxpFp3sGpxVy6NJHflkwx9g4wSlz5K2GTOAn3gxR9xb1IdArdv1MKptVnOXCtirCIXq4VmJjehfE0tbMhfGdu+MnsuhlakXDTQspVmgrFi86jUenG4No9BSrDyLwEvxYvqVlxE/6yFa62SjtbqOSNl8WwR8KFhKAAlhtAdzPoL/3a1bkeusmMctJLIfMmEgJbaIwdS9M+g1bemDFtXMqzgnbeeThbNeOIo1VxZ2Bd6QUKJx49koyTKbV+4tu8WcfxDh8flpnyngYTtl2dQcNFBZpG4uvHWm9pX4eutrKLb4/U1dX0/TwfiUhSQeW/v1QeUBLRu74OxMfGOoIrdiOMz3dKr7wFLrHAXNzcnZ/uB/WXUoRrLAxzmQSFBmSqxnUq1amxd9HajysvGKCh2BGke8+X+0CnEBDXzsIC+3n7+FkvL1IY2SNZtyH4bCNYJrsPDkScqNKb3GBL3N6GNX/gkafPpgC5I2Uu9YBrRDcvQmVlNk26s22xvuPOJ41NMKbBOY2ASAaycQmIHpQdhav7qhuaPnrNXUrUeLR0DI+I1hvlhkwhTbjdf6lQcl5SO91DTh1WuUrHfoYjI0EN85BXgONJKoBxAdS4gRS6pz2roQLV8q4mzKZxrgpsV4hjNBte3d+gYeasTgWAxn7tenyheYucGQy/s2zJYVnwrl7G5Mhf1Zhst0rewZQTMc+awq7+XpBbJ9FyNOy8Rpb3frtYoqRVi2br2zv1U7bJW0jZuJn3WV47pnvprrajO1ul11mup7y3os7hwf2Vfgpx9ZY71C5y4ZCr3Ym3MbT9+4CKLrNF79+9QORA1k5z3CCdm4qU3u/AgCYSOEcwJcTB4Ppq4VKfIn2H1OljD4icwLez3K6K0I3B+QTv8oQuBAFv+4RSS94X36T+woeSKSy9hKBZQzrcjdyyq4ZM0DCsPHLJEyGT3dym+rCS3z9YiWvSnujm7l/xd9qtMRwFsIZIlFepzAuQNIulHCnj4gzmasDFPSdaODvLmdeBty4RSuOPP1MugWq9/b86vkvVyYvlb7wHhMmPT+aisfFKJeG8nWoHpJdeAPJ+aHR68XIBkCGI7oJIVQf9qtP1ne4rJ6Aam0MKHpUrRKAWB+JuiwWWlZJbsZLhHtfSETCple9qPOt2KOt3K2pIxAhkkotwIsWh9/5qVdP+MYUbsHxzQvahUb9OdN8mZEgzaUncCEbw0uyzKB8+dxLTsdg/9A0napp0qAz5igNJZC/j0z3n47HxT2DblUVXtrdTPq9ZDwYlrq5ZpM+JARefqZSQnMXHWEnZM1qXE1zV1rQImkRjRbMdhKRsYE2lwpJ/FusGjByuAwDAoSkD8HaFxeDIS16CYQuBsLmDeHO3eGLWrEVq3o0G0tfxoCoH1BsmA23eSTJ4ik2jqg/0NV1u1PHVt7w7CB/yvWqvxnyXgJP5zGW0+xbY7inblctt3IIOBjmsWRqRm+UxkDWFhraY6d+NYig7VExPDO4sNpgTnJ5WieqjqB+sLbg41RTE3ilY4bZUS+YbeJrQqSbF9oyP9hx1rJA6Foj5J+ehu9XdCrlO8W65NszizivTm78sOxGQRd0xhrKNlIp63q9ZjtTTeSIBvJaY8PA2QlfyNZ1r1w0r1o/alT85SKIUldT+VSCPbGi/SFNwphYfNCnq6sscxwZ1xcR3so3PGZD0sv65ClXjOlbY12WtmpLXFrO8yT+qZ5Fp3HInwcorPea0hq/4toH21UbnB1Ospgmut1MXD9DCBAkb9YpSwZ47saVcKCemGDa7OKAS+3iAVwdi9KN1XsdZIH+f89PJQsGvhH3HMii0Tn6jSpulyPvI32W947tyFc6tVBJLjACNfKWLzgbM0RfI/ck23D7A4WKPCj53Tpa0j0KDw4b07TtqTG8T3blyxHr7gVR96q9vPInUGOtZSZudfoDfZJmjq2yqbHvV5hQ0asHwjJAFK8J40QgqKF0Gb8r8uYqiGyM4oxq/WSysZq+fuk1c1e0p0bCYnMOpJ4vx7lV6Gc3uXWvPWSFGl2v2okqrvfkRJmxFmNL2KLoXtlH8LVto2x/KhmxloIBGsPwQKZxz6RJYLSvmpDnjIxl/ZnTmRmeIJoIHyMPYfByPGIt4OUE6pIeoH3oNVRBtriDZVDjXVYSt16ksdy+jqxg+xjYrkNlmH6CWlpb+i1KZanfV+3cC4KeGqE5W1bh8gKFBZux/cdYaQIfoQLp7iKNgVZ1jxkqF6hGAbooCcsbE0oL3LnCjbJvVuFXXSqvJujESHylBT367WOK9SUocCy2fS4RhwpOD+IIS+56bDaE+a4H0OOlNNpJbK1MSkt/rmSSgVnaBOf1NEqoWwmlx9oT18fDWEtTNJ3rRbdbPg+KH2mrJ4uEJNUSrMWG9nUopYcZg3Q1bM2sGoPKOsc5HPomg0/wnBXbLjDZDCShyPq07+Bov2B9HhZF19D6Lb3Uy3ntyPNaThng+WXaIDm/k9tg+1rO2DUR/JAbdfxAy8GXNYyTjQ/JI2f5HlUMQ+klYe4fjUniVtDhDftmQc4YU19FIY8DlYGjMT/KwtINWUOEquJ/y0allDIz7KcSykz10YDEc6dEZhcei4XLscREYDYuDNJiIRJ6fMY6AQf6XPOFmXgJjNxpucz29IV5NthOO4zVSmG4Zw95MHrNT2YFvpx2F01sVAILgIjoIF0WMkfVeSjp7R/oBDRCROCkocXq+LNCGoUwh+eEG/GHxe4pcrWs1vSBUu7ECAy4k6tOJmnRRgApa78UTYmhdEI34iItr1bwrFzKb6I68/dmM1gO4WBIASqwHvyQFInARsBf0pkoJaWKFLUniKwxafOMchMFdEOnRApdYoFHWmEh/NktZKPXL+SpH+lesy4kXSiCl0Nk99WBNOxVgCtys6a+nmjbABjYKJdKGxjUF1TRZlWmDWeDErAwaAv7ctoyXa/dA1ffteIzMMfxzPvsDG+iLsj9FMD+lrM4vvktm3lX1Fyb3C1PuK720WeauPgDa+mw69VUa0hNvMeukL+hLccjyNVcdCSkYWHUuju9omC6D2Nlgpgt+sLMxsXdSSx4SylGI01XW4EuuiDoejGk2GrGgX1JjmdjCUJXjKNupjdW0fy80QXO56cMnarBBYID8hlGJglzEs0t1UxeTnJKgQVUqnELGkCDH+bwv0mKolG9jSBcxX/Tm+4Rd9RJwCehgj1gZ9QJCSVbjApUkXxT1SHJ5TCvGuqYghSQh1Yj37dUaBQ4hahXVzMJJE7Zy2Wf3NTer3Mur3vlD9o+mqyeIwKcn6WmHBHlRIK0qqeDipaa6nppn7chcEMMtr+kifUy1ZD2qJ4r6saYk+p1qqhC3RQbTteaDZdYHDnbBWDhiTmEFOK2wA72ZYDULH3K6NnmKGzIw1hpIFKXHCzGYIwgye7ozdbWcG4ZFCgPRgscAW9EQB4c7Fnm202iACjZcXECCT03tfVJO1lSm0lAkJeoe+2/jcGya+94bxDOPE93H8s5f47CWqT9ae+Jz63ivEuw9USmRBSmF7E/i0GvGqWDZIVMZp6er6mfXFq6OYWGsWJH1Oz1i8iocs6XuuM0m8NV5pIr4Sz7IHfmf1jGhh5Vlo12e8M7KnEK8vMc/IMo7VmETE/jiR3YtlTyJm30t2IJa9l+pNMnsvo8I4BDJwdbwpbjWS0PTY3cQAqDea3BdZqtlUmZEQPFzIn9Ig1msdGi0lb5hFeivptvqcQv001QbNFjVJt82qcXq+ruos6LUzWEJ25WtkJf09BcXaGmHJrPuBDEOXvT/LwGlPuXeT8BGJPuhFXh7Q0kym+bcbLvI1UnW6nXtkDjsQxhFqto3OlznS3UrBlj6m0OA+Qsj2CgHWaB6h9Na0j68ZHHltrTJIUUh81+4A+tACZO4ldJCsQhrpayQHbSfBWm+vhVOcoMc6KuegmJGKwWclU4DBi2TMEZ0Nir6JGTaqUZcfpe+W3tYWKK9M4noL0t0mybEoTGiK3K2sT1aVqOku8Ffb2Xu5KCgWkxc96oyZTysEeImjNuitSBt74c4QDwJ2/y9xgDDyoUjYxlzO3bVZZKN+f3E/aiP3udBbIkwixZus35/gcKvlKJCkyTeiVKjeNIQ6oZ+PDI6QaaXMjn6kXPHUKT0etclmY3tTJxrp3b/szybzNcbQSm8oHQnjDd3P1aa50tWGjzAronm3x02kSV+rNZFKkxgm3ukdfT/XnGbaNYc653iYNO3jOl54+SYrESNArw3UpSZ+iPqyJ8SY7qwZqWfRUhrbXSZOeirI8Lz1BWehXd98FgpmDMDI571BHumFonI3pAEVbk04xSgnaf3omErHiLjDpJuBt8aYW8O1uQqud4Uq0Naud0aN2gDU9/D1v4dlQhhpMstHMZwEFf4Ieu8Su5QXNjVx/cqckXjUA4NiyBNGNxn4KNukJ+Ok+aI0un04LWreJzjdw0yB1lt2NVQ4LYzDv77dwJ0kedTru7+hIT+4vYfhBk2uhgAfd4aBXJddexHMVLUUN+meFiGRaUpHG2KuCzr1IAuVpFl2nBIbJu51HaNCDQaOJYhW8yBLFaohZTL44HO96LhET+Dn2WBx7x5ugLKRsQu1Qb6dd5hq1+XxMwF8A+OsyFj9futXSlebWQI2kkYJFJEkquAexCPm3BgSjdYX9hVWVD4rkk+Kma+Pj7kipqW5GkQIhnuFgrUyvfPLjjuZ0bVvtxuwx4ecgJv0pb0JfXlQULvNQirpsWaF8+HDQ9zthysGEZ1sNunZ2vx0Nh0vxWyKW+QQlQzTg++Tke/jtjt5bIgLtWQYoAzAK/tXf8jRJu5hhVFn44uY/Yy8+UpuaGhukoGUCLrNL028o5YfYotvlO7d4SKkHcz9wC+KpxDvKOrt+YwifROQ78ku0XAWJ3wwTt8XiT/LvKimWCB53YxvM7kHf8r2TPhCVkOyhbQtU/ZWK2Fa8BntkmSfjv640oJHZ48iS0kYGUy3ZYRZqdU3lei/jKVYLSuWVLzPq0NJSapNEjks4LVh+6ZCR4IKb0Ag/+oo/pUxlGQksGZ75bar/TnM2tqMWxtC/vrgYHpthuPo3a4MiG6EQONgYHxDqniJuBi4gCkQT1gjIF7YVyNEFwMNE/tYPNIShaK9JBlyIj4fy0UVpWIwnJ1Dt/LGPTUwzcy9vwxStYrv6llqKoyRYfWad4bfCxd0phKGalJaGCN4TbS29V6hvrEokY7ilL675GFKpbVG2yEW1xVvTozJ1C4Zegct7UYZv1ysfomL5zN4QavgzeQPbepeDPRiH3WJWDyxrfrdM7uBfqZdebiuJFMZEtvA3oEVd/i8pCOVaqVKp3J1vZ0Wv776qIAYlyqZE0pgP6b/iWpZnJ+82nsu9g9eH+4diBe7569Od4/E01dHR2d7pwcHLwR+To6ORJ4PSedko7Y3hO0rhCcG7ha5nb06PQLkEMJL1oop1Do4Hc6rP6O7ruW9G3x7TLS71nqh8dUQ00gGkxSfK+qjVRYvn5+8OBAvT07PT3cPz0X+h8ew8QQ+irmiWxktRzDirCq82Mwj802mbN2wcNHMDXgjN3VU3qSqL8bjha0vxquzAyCCk9FePm0/m3aruXcccK59nIiK21CtQl5xS/OVIfeEiCI6rnSaTHdSbLycdOAf7gxvM8LKaLDxz0ZkRalqkom44qdXAgWJ73jwrWdGFQtT08ajRqS2Rh2B2jiwaSGeeWVstybdO1SsN5Ox3VA4y6C8njIo56xGWP8Vslw1Q9doIndNI/fR7ov9s73dlweIOT2kKFUqKrWsVwDjG4R02H/ggnmH94RF4ZYvytCP129qnQp2gJ1q46ZetVYsBu3tyfHs0qshrDYD9+OXQtYN3Gfj6NULoKnxX+ZLLoLm3bHwo1JM/OXase6Kthwr6BlkxrorWC8VlWgYxsFX4R0TwmA8k8k0jYxVnTG5kjUMk5HVqxFsY+HPw3XAS3+8ZunH18860mACicXrDUF0Z8jreDzjDWfLvEcBb5lkSzmBWB3kw+L9psCe32rGoiiyYx8yskPF+nAxD8QjlJdx4VLwXF/omZcxBeuLsHYgRfDSZVj1spI4ry5jDKa4Jsd9unGfoQZc71pP/DUF13c+yhLrzOrORwXiw1VqEz+DPYUMmdCtM7+LtxCyUZmiFlLANXB8VW0QDS2sAekdddYz6qyFdSr51xRyq3dvX+KMpQ7JbvfJ0cE5+MLhy919gXCmWOPlcrXawbiLgjmjO50tLoZZDCPSVFAxxS8iKUnWopMjYa5Rryrp6S4RRK3lmsVruSrXMkM0nE8uKPPDd2ILri3b9wwIIRnuuilmqSEOukYZ4vDZT+cnL9Hm2cHeyYt9cXzy4vD85FTkdyA0WyQibg5Bmf9zYFUj/0ehIMZCC2tiRY1vYzFmpc3B3XUcdEFncLFDonWQqNcUJH7YYg+tHTyQLxt+SWTHz1Dev8O+Ko9zYFG5HdT4gzO60mnMDzkV6eTNHPtAjDIn6D7GktS4oRJv4ar8VAJuNVcj9/rJ7OZxjoLYWTAxr+cE2bs8zhEhCPMiN21vBTLC+ConluqXR/s416ZnOTD14lFOXRXO+mh3vUf7ttxWRp3V2n2rjG1oM+vU/aS6v1g34QKgKuUnXa9Rq6yzWsaDtKRK1Cvi9lWPc+VamLWk6kNAsah94MfVhZrjLZpk9ZzEA75zJ5rc1GdoG83p7OmvJCvldtg/inFoh1wyVUs/bPWMIiaG8f2arB4RcnuUEyMHQ51Np3RfXW6H47/2lmaXaQDoVmYXIZjJGoaOd4bnndeu1yNVAdYhncLMg4Xn/s//+v8aNYSP6oGevi6VxJEWrcXLIXBYyONBQdxC+NcjBBIReRyxUNRvX22rhUNqN38mPrjeTG8CRr64BmOAAgjX6CaXnpIYc+nJwC5FjmTs4661aEKUuidYzoES8iWnyyAdqJwTbFM69gmOLOPoivbU6456wLxwBesrD2sjMqerImaf24FH3FO44g6xI19M7lkbywG6OmYduR3+ideTNT0JAHpZtEtiFpSuCrHkz1g26HtXjF7Sq/VxzpRagHOnr2NLZB3ImThSlYh1/hTD4SDjj3OvoXeBjtZRhHNs99yxkRqjnVQa1VDpO8joelKgVr0VJijD3sc5Vo3FksmOVafv/EDOewK9OG6L2vOGbQmLg5FWSni6qk2qbVF5HUsuWcNSbYKdcntYi9IF0q9KteMabqC4iqULa1gDKYrRoNgkbwrin+1LNwTyvpw1LC+sxaENre80Du+sDPdhW391eFcBGbslWgqudUgp5dbrasuuImi1hB2ehk3zvVS9Klnl2m5YTFAtbwm8Yb0dYaHU50A8a9UA/ie4zSOE/8nRwb446w8XwYc43M0Pf3fwtvw2AN0uVYHT41K7VCsB669afVihijaOHvjPhy+Credk1h+hK112uCVOT56Jn+lYMw4zziuu3f4QpsTTTAqhqvsbAVE6z4s+iSUo3l/KX+9xrh7DPYLxlUXEoXllHdfLnZqgP2O4YwGL8WeCSKc1S6i/OvUYz9bQmlSbojK0jpu4015UW+Vmc1yK8lQ75UpLVhelrp4qxTKkROx6YB4m65B3X8nJGvjnIyUYMxMJ085Jqnn66T88gZlBFBShabiYDSENPIE4BLP1sQujAle4o+mASA2UNiNcHDGNuEi6Xb5zK7cBQvkTgVuhDSbzbAaxRvXinosadbFxv1Hb3njmJ1ARK3c8cj/9X/+p1NLAoKZojquEDsfgPM2jJtjMBnMspYOYNMhXzCmJkm4JfCITUvuf8Co69KIXZT+ndZvb2T8RL07Oxd7R7uHx1yTKRijC2fZhtpPb2e15izndT7TbwxOQgAROKRwJ17tEE0FZHHg4KzsbkjHQqdsno4WlsHu43BecqRwKy1rguQMr1JXY4VzyRYi7/UsWeilQn0MYqCGVBSC6ikoWx55zSHe4pWAT3lZliqgJqemuu0oNLLrv5nLD7eUX3FV+wc3kl9tD/o22jsaSi+8a8Ta0GHEIP56DQqoLPCgMz5XacgH5hlZCiMfjPCz3EqJ2n9aeQGbxT6cwlnNonxUL6cM7NjEjFcbFqMc5z0bBh8X0wsfZ8yVeQXWxduaqerYGUWuGjlglfgezy0MsHt6tDenWI7AtWTr/ofykLOz2wOp3sDEs5Fj/Qg4buPEHdcwGAwBnDrsiRI7sX4J822Pf3YRwm1QbbTHZjkCzmoJN6Ko3Kqf1S2GNCdW1XKy0V907OXp1/ALBSiCCn50fvBRPjw6fPT8X+4enB3vQgBXF+cHRwfHB+ekbnEXt7p0fvj6AIPLq/EDvSX1pdaBbgg5LyKM+vSFXGmC1gQvsHiAhUxQouB/S2nFL2z+eUdQvfR8r2z6uNoCUHUFFoIYjljRUV4haastI2Ru87fFL5vYtQy+A28FyOzHqI2+DCmtIWloqrDkgyv70CGft5+J//Hecqj8/PNo/0IQ6td1EybCDx5io3M7zw/MkWU9t9KVFp9qYDuXGemVuisJsUsf4Jxok2dntPJmBy6NlfomUNLQfDnvIeXI7JWZpZnurq8WanC0xaS9mI9+9o/q9SVbdMcWLmmne1CsMAv7i/iGhFBSpi4G+lxcHne1B31sR53AWJH+/5VrkUShLN5IlcDYDSbLVVBpbGCnUQiC8eCb+CJfzbVhgvD58tnt+ePIiTiVXarvUbC/9u7Vc+o2gczgtnVFYN6yzOUUnQrlg4etlhk/uGPcZAlN/du35bOpvERbS+95xUfBBIMQNiB3C41ik49Glq2PhRgswiZ46ep/G0NH8TL6uW30ZlZCheYhJZ8/31+GP75/RbNyFm6l6VeGf59Oj3M7xyR1tINsD2tjZO15f7VrMzwCxvPZJbUQcyDkroMhXPuls52MjVyqf10/QO77JSJc9rhCFSZOlrIpw+4cudkrPZt4EekdXY+gStJZR5GcScMFXB4SwntiD3cEHsF69fEductVkVc03B4RdIVyORmH2PwbmjBHx5UlhB+XLekzO6g3de6Qr2YfcfXKZ1ZmscrjkyCx4iteNSurbi3RhIoT7s2ANDFaCQIXqFhHSAp9k2gpY3AlVIJyemv4qgKYQMpyG4+p9ELJqIORmk5fAAFxXksiRRahZla7WpI1AGqu0xXMPwmjWDGYsj2pqeVRXzH4SDJssiOpDFwQpcsIFUbXWI0GiIlVuvqKYeSnTPfHI2hSPwt4fW/fBI8vAI+shREBdFWNOp7XZYk7PnbXBQl7DpeT1KOFiXsme11fB15ToSv4peGJ7q6oZhZmemgcpyr3kG2potJb/8REbyXIgPP1LnP8pmS6M2J8tjqjA/GpXEnjELe8hiMgQ+is5pwxnv27WmTLMLg3SiTJ0jyUIwV7mzPd0LqVOKsVOQ7OIdRYlijd4BBOslROcEEBXT7gKhR/WeoLnnbvzW2YB6/54pqLoh7Xs9oNNKlktP222J+LmLs/mDiTDc9hqzNYJcZQvt1MRl5Ot4eb7I1l0dxygieef/n1IDoCQwBf+2qaQ/46dUlJd6a0arrpEBf1JJLLZhzyXf25pCpnRmaH1sh/vTaom7zJc/kPLpBBZa38N3Dbp6z+dr+nrb8GmfVVJvwW64L26vXIi2ANZCf0w7wqWezLhLlzO3PjuyoDW8pKIP4p/WoxI/UXEkMzlNt7f8sbus7a3p7KG3Z8iJdHaTa2cEDXmNZemyfusEk4Ssk0vAAUdjFKy7ErIeyEL4PGu3jKxtUoigYQ/RZWnMx7teW7nJ5eMO+zLaBKkpj9c1irrGW/W9XbG7/dJVUmKOljHTwRX8pw075gz1lk+txdjij/MhcshHbgHlhnnRJupHBkb+hPCSmhXFZmdOKRqjTO+VZp1rQNuRkplev7PPKitiZZhcVAlywI6G6zQ2aCZrI8aK1dGMpktDEvWcQun4IY5Q7XE9gkWKbbZlOem+jjXgjK9Kk8ybyz80rvF7wn1d4T3BjzPtQZ7mma7cWOYteYwPFnQcMFmNJyuU/n6v8qEWTiLteyO6EiTBZyqN8utI6S2Y4fDSKhdNYalxp3gleMHgF+4C+iL+8MvAuS5516FIH5JL/+LAHhSbeAYtNQs4XC01LwTejQ0wO7tAreih2Z4nwG3aXiSgtcX9LKyafqKpn92cRboZWxp/o5h3BF04Fzif2kQp+zbMjk6H5TJw5TIllCdz1hdcXoAR73DF+cHp+oUhoLK754+O9k/2PtJPolnp4f7q89lwgMZPikwjmP4FGFDMcHI+zApIbL/w0Cew8Pv1XEKy8xj5OiOjdz6vY5Wq1GJXZzErbHTo8/iaGY7WViWZQoY1XzMRq7kflXBxvPV2k3T6o2HjgKSU8d1kxkJlknw6W9HvTFD7PXM8/tDewFPrmFC5iisg2FoEUqVmTahG9iFqsmnkvJcETaglnjuev3F2PXT9GAtRZC1DBd0cvEcf8Xegyro22wwDCpBE2R7GVRps2kw715ZdQDBYeNgozOP50nmcufQ6FwlFQB3m9WEB72kA2K+oq2+YEzjjYJAfJCkOGVpE/uY1h/+7Y3m7uY8WQzlIXBjvqLh9uLT/wNTODKoOYLtli8BFYdedpa/Sxiu5yyrQLhWh8nISitHb0Hx/iSY+mndS8Ye/B4WPOlgKavXj6ZQfXsiu7I5PkTyhj0BdvizsKZDPO/gz32QLKoJpgZeWNUpvew8Z8+Eh1RGqgld1zmpKU56cVuOTRS3qwlZ5OUDJ5+IWfFtVkmTqFDNQd5AulPYi57RG8RcWCVeubswXOkHp+Qr/Dh3czxy3uA/MXFdudWOSTdmP3TcxtB2DntkPgBdc0waRa7dnDEliMDbk0VEAMCc7IX/YYaoBQmz7tiXpK72r2+nGO4dm4m9Y3vt3nFjFrkCNmS/FIEGmoYVoIm+/A1BQzBZShDdWOpVgmjrbwVAkljPbRImFRQhiu3iyJMMNGECceF9+neYvHoJgK7K9J8N2zU8BhG6x/I6FETtwLjBrxHbvCr/dHj7nczSCb/DV6MRmxOrKielpuakruakEstVk5ko8438KnPV/xozt0eEG06z4czpGQGqz+kGrsScpT//Hc3WF1WYrJeY74CyiksdgZmMivzIh+nJ4iLEfSWgYhI+uBlaRLkjncyZ+dxprKtiykcIaxXJZahYxV/EWwcIimQpu8KoNqM0wbKhi9NlFp1UBRRD8A6tCfrPW7Qnr55toDBJsT6KSa0lMbw/p9edtyN3CEuXD4uJ2Pf4EcZY5+wcIB4Ltrxia9CNxAMZKTmSC47k+84agWIYGUmq++gpjIc1v9lok3/m/pbbOdrdP3iJQCdQXRw+P3jx9OTo2d0HAqIfemJST+UBKW+3N9Tw68DGCqLubxTPcdUpyjqdS60Lb/CzM5jmCXglPTuALSyZcT59egCj2MPjg1Mctjw5enXw8hRambMN1C7SVdHQu0hHxg0VL2O6ksX7LNXLkaoiPqwHn9Fknsigmy9ISIQ3+quDvQ3n7D7nsJDEx7AbPyCnGm6DzlmzDklDhRC69NL1nt/LYFW1taCtyNPxp/+4oBNZGGGPEapzrf0qGpOlFM5uejarAzJuemBjunFIz9gZk+bFRUiWj5ACUszG49RvgZdNFbjrW2HvlVg77EIStcSvX6at+cgLnU1UYy9HXtTUS/q+RsOaoIQhZZDraR1x2Gxd+nx0+znL8kzW8POJgAU+7MWPDw5fKFLz44ZWwYaSkvqzRxxkU4JpEEsUPZr1Px8mwWjiep8HlHNVhaS04H2nu0+fHr44OD08kGbJu+dk9ZOCz3oMC9GINMANqQgeQw8sGpONUShrpa7wHZm8YCOvmPPI3umr0lGVxvBPC5svSh4t0C9E9Ri70wsSDuuVVVVPF5Oe9ksLJscjDG1CMmKVy6MkwqtAjLLHC2SuNwwOfmMEor0HiYl5okx2HUcdYj9gvTFOpFArgRwqommmJjzYm5DeV1t7EQLk/0vbEt9oulzoprBhFfCoocMk9HCnQgQ9BFBJ9gJNvxL/83/7P9I4l2YD1ADpJHb+C9R3fE7Q28SRIXNhMfzne8lF1pt/1gJ7guK7L54dvDx8gUMlQ5K5P8np3Y/gGNYvvfnG0tkPW+TeRG5OJKPJyBrJOLYcvJYEsR8obKnerZBenluDX9ILeo6pgsPQt7k7XSdDlZ7pxCRtPOyrpzGfpr/xtt7c5mBzA3sHsmWo8sYdb3ig1IRvbLjSwtGck/CDzZz0VVHGLaFnsumJtlr9GZ0w6rqfGceNfy8b6ubrthGmAqESyi14irdK9VhMiwqSRH03ik9RE+0royDtx6kgMsWCWFTGqMkoxi1+yFSwwDmzJZrlTlOwI3O5grmroE5Oi2lStKbMQqZ2QltmrZlaVmelIrA8ZFaNQCyo99zczfwN51V7vEov3MhxthWZB7SUp2vMQbb+oPzV+qYFahvmXzFtDF42GxqOBgO1JFXYm/Tk/bCFIgmnbQ4zp71abYPsfvUDoo+O5sHOV/k8QpvtCApSlsOtekL6X+ZkWOopuaAjTNov2CCfQQnxLveo1u53WnaumHvkWna73qOnRs+u9wf01Gn2nGabv1ZadoPTnE6rVWvSE7I34SjBaW3EeMy9p2a2tuCMWhVz15sgFDPOkuC6BjtY8vUpPbU9nJqIX10BvyCEvBhl29LlOcJzmS7JxF7+GM5ch+dvqNMnp2eFcCTJLxiQDJGZo4huMCES/mI+RzgDP9dFFwdNq+mis+PRwO2TYzFy4dYGaLboc3/Q6LVpfEiacIpba/UadaQ4MBhA74HwSO21MWRO7fuexSU7rXobMJJN4zpPjHs8mNkT+ljv9OqcnVRMvRlJAEhttO16r4JUe+GMZqWrkb9Ab93fFqM5lPcBZWk2OvV+S2cR67LIhgkmiwm5SsPYkgfQsjqdHg2pN5pBgKWxcrF2r9GhGXeWU5tO97hHjt1sU+JsMoX74M2SR9bq1Bs0+5id3mwKxcH4kivut127qRtG8DwIEg7C3NKNiAFDqdXoNZwOSg7dG5so5MT1h5g2sOnpBbfndtweV01TiaAJrHKZkEXACE7W3E8HrYRwxRpcQqRwwjyCIEpxbLlBp91p1qm+qTu7wDnlkHtRbzc7fV0D3fzL82r16nWaEtgd2FNdHggMcRvgBqPrkzxP5dF+nfAbUpc9VYntgd3sUSKkTAxYJtpOr83TLBNH8VSFGeS3TmGIqBILY6vy8KEP9CQCAt0sJI28Geex261ms8EY6bpj7k+7Y8HNmPoja+n32j2La+khwpGEa7sT4cSEjDw8nsuOa1t9yotJhI6dy3f6ttWJ5peb6LSBVUiazwKQHDWQfr1Tb/LwAuCRSmwCZlyjs5xQ1BOZ2mm2G4R0sgOg7U4Ijl6j3WgS5Hz7ykMvVN1Wy2m05MIbu2rsoCYNhicmo6+mqN9quwygOYmXY12+47QtXijwEVY5bRC1pqP7MFtAvaC+9CrtQYMnDyHldfaW2+nzavRtx/aWN7KvQB5CYPgp+vOZwoZah+jjr3Y/6ny72XC56BjLSUMGKBJNArYsS56+ehMQoAFwiq4iTFXrSC6wftOlHtH9yQikxFNgtx1JSOBz5siyTr1ptyyZL9yIEoo3O9VaO+rADc73FZ430RwR78BA/sag16CVhtU6H9ouxQ/R2Xstp0ZjRih83HPKg6vYbYb3ENDS+UAVXcYFrLxwGhq9Xq3lhmQCUfivFBFtt3s1Jq2/2tOwa/VBr9InkA/cJeJmjlXelq0GfoE9eLjeW52+xSwKsLRxF6vsBMhV2B503vDVuXAVArfqGtNH4bDbaiRoCfG7Y8Sn3e5UI9IxXOJ2iQu5dBt99IdAohPFYCGXZ93Fgujr2YDaX39otEAHaGRoOayn6XYqPK6hq1GhVelbvbBR4ohThZ8VrhcOs0NbQqWJXjC9tidAmpHNzWBqGUERw2em+RVQu10nQA3GizARzbh1Kj2aOSoJ1KbSC1EGzIJItZwsp+Vw78ED9Spv1Hpt4gBkVOv7Cw8aZUeM+jI/hDxCXlnT3JshSKKPzwPwJR4OyrJMMfCIKejkBjrapD4NFyAnnCzY3YUGUe/Vmpamzosx4oIkuHujYvdoJSheeFmtlS5g7uC7aLg3duWyagIhmYzB9oUoCL75UE6OAq4CyFpj+uIvKEyvAGZ5WnbAqmlRl4mHYMYhOUzk3Dgdu1MPpwxhC+xJbyGXZqfNXAYACGxJ02yHaYXjXiAGrS8oYrsEfbvV4JHDRCUQs4GAECGuNRtv9DouUTOwQNxDCszCTsORE9PpN5oRg1RfA4Shp7ubxxLPMFEOr7WZd4H12pe81bZrPAczfzYCtCnUmy9ZFmh0DR8uZ3PiyFjNihl1nBZNuEeERjgLycY7VRDvcPiQiqFUozbBLXh1gspKglRpuK2+ZM9cXx3knWmu+20gs0AErNepZTeZMLE/SGJUh0QTshYwPIgNIzuY3Shu2AamExgvbMwq/C5w99bVCDLTxYWU8PotRyLRZDSDopSUehcLTb6aPL839rfzpYRbB/hEaK+Eh7EcWcvt13mugLyu7BZww3IINBDBYSAleWCbq+Pgn1xsAI4Uri7S0gos3MWUo/BLIbLdY3Thbw7H2uhjOwSSNHFtrDA5Pc0+aE9bZ5tSKI6sbGjOjRYziySgpzai6AwCzTd4rRErXYqBfTWTC82pt+W0+LMF0GkkU/uQIxuEgUsgqMZPMFWKbu2OZ3PNWWpABYrtHm02foGQNtnDHtWFcD51r8WxPc8Xou/kO/XcvcHHPu1a8lt/evSuUupAQfb+tlZsf/zD1qiMyGtBnsJOTC/yffH77yKXK5TxOskjYP2PQn/RaaIriGDYoDI5oyXIjvb0EAZupNClzvDPji7Or6puFdk1v/Uv/nf/kn/3p8L77/6lgOc/bF0UjcajuqEuJrfVQ44Su0eHHb7RgtyTyJwTpG/9S15V2oNa8V96/FxQLYzK7o3bz6d7pYLuey5oHwgQBj55V31vjJm3eAz6wWIqxemhjxNLgDc/LArch4frmWRffLGFoNi4pkaM9ZPRRxt9xHV5mKpgWKarN8ZFaEVKYlwwcw1ohDw8lXCJhPwUUVqGODarVQrQ6latbQ19fByjDhv1QlNbqeYvC9t6MNwQ7/3zVqOBHDSXMwWCarNQRjB41lnnLcC/glmV4wyBShWigUvqjuw1om6XqsVoCNApiloRBhclcYnRJKD550d/uB3kK4WP9NOWP/XCxz/riwpCgBI2g2PC2480HTw9hdj8evY14bKJazIXBnQ0u3a9PUhRmC/MaQbiycmMZ5UdHQ1E/mtUXtBdDlHcBARFVXpsrLnyhRvkqVRUyZCu3lF14Fl+QLQrurMKZeHVC11HmXjWjHRG5aHtn1xPcYaPXUqwRGz+8Tif3HcXBffsx9SG/B3S34e4qUaBhjTMdL97GCkaR+7E2sN9J+7vVLleHcXUAi3hPzrQpvzO92GWaInKZj5jcNS7zNHRB3N4H1cMksA7RPtWtdmsQo5pVnW/cBAl8vR5hM9YjiPxA0NBniPh/fvvUQ0K/0lCB64DHgVK2w3yI6wCqpRRfDRZjGmRV5utVqtZ7RTEzs4OVfgxBufhgsCcH2KJVWutcqOCzPVKg5ZqrVkBjbAJf+oNLGJkwvqtGRDUE3XEVaCmHRpRRfzxj1wv7rvBno3g1GwCJjpHvW1kAKGhDEjTGSjJzNDiDI2qkaEVZaD2+Hsd3xud+OxGxG7h8lCKqrsYDEZDAGnTSNFHhJoqJKfMWDWETtT3Bt3MY6TTsvY0Upn55SorUkfihAUJmoZIAB5W2y9CNZXjdkMcgUTa7+aeISKOi2iRdLZ4HXqaqkB4OVBweIt0cxQ6AS++DBzVzakIUord0/12bNCRk0GqjABVKMQ+s92c6eGLVFLud3Mxjx5qwP0NjWWYAIUtyRN49CBmjkJF6YCom8s8EMdnebrczd1xNBy205ujy1knXajLJcCl4rSFRf05RsY+/8gLmbGbi3nnE0jIHKWbM81RKBWbANSbNByJ6oXvJwYuPUCRn7wLuznldId38poDANgTjhshl8ZuzvBoDKvSnsjdXNoTmWpS3sc80Q/1PjYaI2MFdGSGOKWXXOzChRh4GVB0RdZMI5itN4DyJzBLPZnr7j3B6SpOlXHWgWC3KDui8KbRVOEi1hzM6GhmJvMA6HnkKgjYDt6eHpyeHz4Ls+MU4imBmY6owhEj8ZlEx/B4Q6aeE8Sl8lwqziNM9Pe6OR3jHgvFz6gAynegQqyYdDHo5sjPoCiUlwBQxOU5lJb+3RxZ+kcTry38MNsbWfiFJZUjGHdsnSNYtJApCjGg88AQxBjBwIcvRjcKPq9rvsCYd6cgFGRGSARgZo95PGMa9ng06RG24WiDv1JUTPK1QxntdkfzgQF3c9ABoU28/rqYoK8yIhKVCRAbN6CmPXHiBbwibE+mUcuwagqRC0vljGwTc7uXAVQm0LgJ1ZXeAijzExCeydEYfXxNAXUXg7DwYkpXJLro2ytsRmjHfuGOqTkPxysnc+riKZ4QRhSITYMBaz1B4jly9iBlIQqeTcl9b4HNFHCIf5FwBbsSNHd+csSre3bTzUFSuKGDiykPUXXgGqfXiGaGtX5XpLMIheiK6NwTd+AOx1h9eMURA3XN83iAFCeUlMX0ndaORtYwMHE3FwtMzN1X0YgBxM+ORmzWB2uibu6W6PlH8Q/iFsD+2F1b8ws2GvZnA7oTD+dWIPVTGtoG7SGAMY9fBTCOFrc0g+Nv2gyO1rO2Wos+SCM2+QlmZdEHtjELKySEbkhsVrZDhM8Tpq+KzHLCvjsg9BkMSEM4YtI0eYnmsi2A8JUMXFDBGgOXsA+QvoGFpwewRiWOqWKhorndnw7OI/7FQXaJQmYE2aWFS7F0NR/6/Fi6usZhd1WIXJnh2SxEVGOeoFZ5KkkWEcGueAvCyMAk2gNyN/ImGPb0w2JAXJXpE/Rpu1C6gv2iv1tid+Ff4tJSSbzAy+S3o0//jtKc1qeQ5TLVCFUeMh+Kam6SO6Hujehm3gfBn+lag27s2gJO5oD73XTg/ogNSGfPbsqRs8jfXjD/z3ZTLIoPsCzqxp2ZkHg47ca9eOSVVd2VnigA4IjpadLpoUh8mB0numts+aUILEcEQpkQRgExuosHWyboSVkgHdHpHW9aHi6ScmziFULpXrZQKj3jn58c7YdC6cnu/uGLZ+LkdJ8Wz6bS6POD0wNxeCaO34iz54cvU5LoGYuiByyJvlkpiJIQCmRJC6EH8jpQEkKfHx4c7Z/FhdCzOZTRWghF4KdRsHCUHOpGYug5QqAnpVAyR0ZGMpx1/QwJNBQ/2ftYy57sUhtJniqoSFrofDFDkDEWP7xsiRNaG4hQ6CsmfqikShlElu6ejguiWYKmIPGSdO00DdQfulbZEUs3JWBSXoiTrLPXQmZStDz5ORItD+gnki0RYGH/TUq0ZMKZIVwydRTPZ0wnlHBJWtUNRctY8c1FS3ZDjURL8iTNkCz3PftCQNSis4OAo/ie23PBzpikSQPPcp1MuZLwAEY70MTFZzUlVFJ9tJIp5D4UXHAlltfX4narIQqInhQt6QgmkiOfhvlikuRTRPYOZqEY+Qx/IzFyj37uECKnElWlCPmP+GsIkCfAsZFEy0iAnEMgY7EzJULuSVMkTKh3wUIVi5BPFstQgjzD30zxUT6lREcxm5uC48EUrjSQUGf3khoh6UyzRMaIpMaExkBHt07IjPDTmtCthPSmBcY9SaRJP4n32QPlRSb6sibGAcHLGrgVMAMoC+ord9RnKc7TUtwAhwTB3SLj/h3V789AA5TAKEYTvpMRUFgWGVoZDcelxmcoOwrSEiPRzLS4yKkpWZFTX0pnhYdJii4LisuHyonfcF+SMiLiyJvy4fEhuNtRSkBUWCAMQTEuHvKhDYTD/mrhELtMOkninOA0PqFUQGJghlzIN1lnyoWqJ9lSIfYOjkOU7TndSH+maIkhB+6pW+vpIoGbOV1OaQiC+y5dzBAXA+UlNgkJ0CRUkQz4k4vw8irugbCv6T6xpAiIxRrIxXRfMZD+juhYl5LiQiD+Ms2mpa6+SgHwLcQ8AWqrhT9+H0Vy38F0TGSMAgURVdfyHgt2OiUS9GQy3uUnU7obeCnp7tNf1Hr89BdCUDsI2FYvKdkdTFHA4/mMxLvXLp2ep6S71ydHK0Q7ed+EFPBC0e6ME2uhVAdpDvLZ/oHYew6JD1dWvDhPyXb/ePLq9AXCKCkZLxLuTj79n+Lg7JzufRWvd7FGDnZfCVPC23t+evLi5GxDbSOpPM/Ep3+FsPfs6NO/RorGV4fnXOrJyau9o0PIjHEh7zWQw2dOsF7MkxKe8D79hfUcUs57TeEetwRc3YJMOW/KijQt6mECQ1nvbDG6Ssl6C1N5EMl7u4v+YqqvAZAyQkzmA2bAdgb0IMqFg+W7BT2uF84XIFQuFFsXNnoIguK5F9BO4Tkp7Mn8WItT8ekvdGA/NvOwsPcSeHMQiXuvRxqEJO29PP30v58npD1AMCXqnfEQGM2klPdad/GPAqtwdIeoZxRnKS9RZIWYtwtN1Kf/j9eRFvWgkA2yZL1nY+qOB5MNQDnAH0wzS3wzqFjwiPNEML6LT39JC3y7OLj69N8WRB/ydnpa00KfqpKbwiU3IwI9mChELESAJ1kP0z6V/hTuwhD8Xhp5Y6IfyAVhRyj77Y16YzcS/o7pYm/vDunPheGqlPCUDpEBFQqAZ9xXnPelRUAMJksEpD4QCFiXqEXAXUAxMNSIU4OKR1IgkJ+0iLMFCBxBPK1GhF2Ex51V8uDxjEDlM8gH/oYy4e6YKuGXtFQIkqupMSgH6DN6Mvn0F1IhxqTEbNnQJauM2RKERQuIB5hVwBBLkLD+vuKhZhQ3JA1AVARnAnCv3D6YCtiNg44xE3HLYpd6jUtIxjY11l/MP/3FY8cc2AtJ6e0uORHnerH2wnagV3S50jGdl0PLQSslIPgw7hQlxDZrmwVGinjgjfy0xMjUNy0yyuSUzCiT7yU0avrqfWEVIx1i46A6qWEEn3r+6V83lyBBHlbKkKAv40iIdIhmZIiRgDcoLO4+Rt5fXXI/cUJ50pQk/5G/5WHov1aQNJhYJEru+sGi7wJddn8lgueJT/+3GH+riJnzLWJGLCCjxCTLU5esBT0wWMwAP5qi5RmMCT0SFeLS5VMyrPKS4mWcHEYC5jOgGVoIOwIhbjFhMhJKmZGAKUjgvK+U+elfA7pca044/ukvjqRihqypvmNRXNnym5Q0MWTWKXqmqClRkCXN3Qu6km/k0fq5Wih+J5WLvy5YgSk/xAXOT38hY1rYzI78MAcRNeQLj9dhqvOVtIEAp78AN4P9o+GOcq4Nd/J0Nv6O8rwnexh6Kztu4d2l+areLqPyf0B5GHqiAlzAvSDXCLJ6OaDt8zR4sjx08iPHNNXy+2zeFFl++eLHH+NWJe/++MNO7tv3ZO0lrdJuRe6PMHFjhx1Ywf1Az+OAHnfo8YIev819i8ffFjNO/5bSH9U62znxsfCu/97owWASgPAREYUdBfvqSLg8BmQoms2P9FN6dZYjG4jo08DjTwOv9PSUPgGKpb3nuXjF2ibLsKh6wT6z+SnbHFWkcRG1rkYf9iZfiFf1U9K+y9bGJnbPT9ZaFGzwBguNCnWylJNWMdoMwicbDJtMKqpuExnwvEWP1JunoxsXdl8FZMkdUzmVrxblq0X5qpzvkvIZY7QL2iQs7D7UDQSNSdIA7ypjFBM1ishI6Ur2oROaSiFlixMSPRbPJrlUsWayWDM5AHGcLlYh45hYOUpJFrzUBdO2c1cyxyQyBAyhgRsNCNsmMAIkm9PCSqiQ4RwMgTRg/GzI1JJDhKNRqwP/mXYKPn1jnNS0RGY4WBXWjGDLjw8SI0Az34lauamhAO14epgHAdsuuv3k+PzE+NLrA4XUWGNWjhNdcDCeweCPdmdNQnePicg3eEmYZQI6TVoDf/7DrVFuIst9HIo/3KqFN+HSadvGj5M/A7lRfPKxG2b2MvL9OW3viespEQe1f8kmqHwhQd7vL4pkIAkvTnS5ZmmrNKLHuI1KDy8Oi/4iNe+UFwZaEYq+e2/CCW6dJohN08uaFeET94PrRk9igCabK5qld5TdqpMpWxGxoASekABDV7idBtQ3mlqfuoImYzWQOPg47BZb1qmqP5DJMjeQNDzsT4P4BNMwt1AitHujsVOuHRr6LTVSni/8YR4ThOSPn/4NM+p/+EgBAv7MFq0TUXrM9X6HarQB3scYHLkusyYkUk1VVYuJUciWskKFmYfrHTMs8/2J1IC8SJmiujfz4x5Gp2Dfn5AZXX9SNiahEs2vzL1jTPDKyeSsBQM3ZNXY8drL8sjnX6TBLO63gmoTj8qmMW4VOblhu0fTGlJ2/jeaMl3HbRjIwDSyVUsj/xu18Vu5J4cUNw+VBtZbF5lGoaZVLSqGIn7hRt+MzsyVVwZZYEJ3OAqkder3+LNVMLsXs/L+U/7HLixSkendp3+7+e49Hgo/5pFSCK28qWJtyb5t1ML9mmT1KlwuH6KZJTtwczqjOpBrh2AMAOHxB7n+GeZAzTCvthH9aKA8Mpm4MLlJmkuumPMe7aN9Pe3y7X4z3xurqddVJWffHDoyo6Xe+F0rBYFNx7/xqFXr0wj19LqjlqP1RakhKq4w5QZmAjsoirawf+8vyKnS/508SiDv9V3v9w/uwv99OpvYzu/YAcPIzqNcoH+/I8wW3Kl+9+AzBvn+91q1Mf+9Cr+L3/0l1H3T36FRAvqPnN+v2EvK/R3SOAeCnXm/k0UOVEQFrAjpVOFPC+Fgq80Y3alZKbIDbPVdg7X0bkB6VrCXjIXau7nX+kxZvK9nbjFWQOvKVwblqQULmjZXbESvPc1ccCsuWe5vxlY0VeDGkoxFUQBa7SYBSC//GKOZxNkCLWzJYSbvrPcfTe4Aew3cRC1x6U9s9y5nlKs0a6lyeUrOKh/m48F8L6IpGRn1kUjPEj3VEHqifFzBpiQAoDp1CXB5uFsMiA1hfuVugq7svTXkzjFtP6C4w4k3OyyQ34TpHYI82FrQUvmRauqKK3BVcP8Adjy3IXL0KNGQBsf+Wdj+VazlWHu+bo9yGfV+VNtWxDKQ513wu3TY8CE/QEHaW4pHweNyuQwbWnfuy2MyRhagxPPz85fo2W8Ll3pCp8VR0IKhrzyhXp0enUGb2R++hCfuxM/nqWO00MgtYZhaK396tFUM/YBkVQsPFu+XbPrOnh65IKcIz7bacctePdY58Y3nJY9o07+QIv8XZMhxtVSCZXTOGUqJBMVkbq5UIYEE6RCbrRlOZFVn6WZiuL1gyqjqoggHRvFa2BvGhDSjTeQwRjEfMh3GQjqEOXuOTNjXFwXl1p1lK/6wOEMEW3/ecMhsEleU+X6U0eeMqi5z6bvkVvAHrT9QchLqccdlMlLxnp8fkzMEldvWoyCo+4E005AQoLOumhO+kkKQg3oT/zNej+0pBXh4LPiOeXyA6yDGfujw2pHviHR06BChJd8mlbAbRGXgbrgbSJOdMI10kRQv5gyn7hitE30Z2KPxHgvAFdZOur9plkyDoDOGn2DeJxU2rAgMSEsV9jOJSfTxlwnrw3it0z6vSmp8dtJ1WMXFY9EtgNY6J9N0TZSek5scXct2qEHyAz7DQKl9ALk8nV3nCywBDxBvrn8pB0Mnu0czfpNAp4Sf7WkMVJfuS3fKR7IqUS/4J9D9ByXo93Cqsg8oEAr6sNOm++sX5Mh8TZbeCfsaac+AnBCPsRqMBb9/cHzyy/HuyzPD7wMK6JBhXHUxmXQcyjeKkBM9C/RQf0aXdCDtEnPR1TPRp9j8HeyQqD/dGkLfEht83q3J8wq/+w6KohmZiMgY+O9D/SVCxnff3Y7p8OjYppPmm26l+AH/XXebxXEXNQ1Ry/hqjCTbm3SBacS9u5WP7yNl5IxauJ2i41zRLtpA/O5in445dHiNj0VksGSGEyja6UBdZlABD6IKpaTXfRfKbu8qRfkP4X2L9WKNfqrF3C7G8Y4S05+eyE/1FZ/iNVv8XxV5sMmM15z+lC5OzazsmPGpigezY1mfkjW3E3mMmtura5afLOpz8lNVjsdCHv1JtRnNJ87eI9jf+phWHLBZ8dkq0t0QZLNOsSyKjrTMUtMKMaxbhf9YDwdb9U//VrMgSVif/q3aZHmhiCAtbISaA57ldree5D4WzdYsaq0aRx7V2jM2rpONaSTjxhpWrDG09L1oG63xUV3Unh6xaRFBwveqRcjX2+hlKG+5CVeg+kYrsN6stNUSbDXbagla8aUWjZRXwml1F3YG19061lodS81Sq4vXWgVrRueqrsxVNcGns1srs1tGpbWVuWrpSq3MnlYTPbUye1pd1VMrs6fVRE+tzJ5WVU9T+JukRwc4oSXPLolSKl6PSY9eLr2ZeMYndjKPireyCUmq8yKsWrSesPRppVVXfoqKW6uL1zYoXk/lofXOxRurPm22zqtxMKmVd64DHqnVp0FKqw9ukbz6qk1efsaqI2Za5WWXtcatOLBVS/sq6o1qyJgaastqNLmtdlZTlmoqa3lDulzJYqUZgOSx0RVU4QqX32mBN1qaxVotK3t9S4yFXdFBDGM1Kh/XdXIzllzLTrayk6vx5E05sQreY2L+0cy7kqZbcWb9JXnxbgxzq6uLV1cWV6XqEV/LqNlK1hzxPitZcwbDra0uXltV/H6sczUzi6aB2Vm9nmRnEaYTapEVAGES8bN13FNHa5INPo8Fc8pio6AVUbtRk7iBlRqUyyvFPsMj3XBDRhL+kuX7fDCkZWLuZOIaIZLAYfzLYr0Kvvpj+ESHmjgBN06M5HFRbAcBJdvXsoX4hk4p9IfkkkqblkB8nSgq8yW2I4GhxpZlI1VOeKCsH9SpcpmjMVLY27LtOHnEwsRt07CFyIXKlZUlsdeEkYw3QpBHN5+TcTipJ7S7CktfzXCgvbIK+DGilp8pAOX25h3FEQOsprP6mtzjp7oTabTCdqDZ8Jawo2e9Yv5bWKrb72hj/zjHxUt893Pu/bdJ7dYkAQBScEtL9iCJE48G1qAx6DBWPKq08K+dS3SJroqhDTrdGcPzmYu1h1RTe4zX2LY91qKhOP9RfBsFlkUE15qNy+9U1NeO+ievbemUOm8R7vNbo3AXhfsjjwNA38horv2l/EXg8HrsepdqeINx88o6rpc7NUF/xtVynYLQ1quTarWMhan+6tRjCipLFyI36ULk42a5VkeQhHKzOS5FeaqdcqUlq4tSqa9Zam+locDKkk/lPqZKPTrQoeZTwRL0ArxN6ATImWQ7E6O0ZqDK0VuUqtAgHFnaBMrPBIGUXibB4dinOJ2+SJx4SX2NCo2KdqCooVDuexLLyBzAv+DUxAL2hwjupFU/FOSBQtdjV5/nmsq/YC0I/cgHzIHOIA04YjXqlSYrxfElHeOH+iFSKJLHTWSgLnZfHoLo7w09GORsndkDRKgT7D9nj2fs06nshaKTbv9gHBqPhGsy8uFRq5/UfeHXa7d3OQqeJvNEysSRb7SpK7+GQDS7hsYcqqNj8sjI5/LKfr6EQDiIXxG1WigmPvlhfYVcQdaBI150StWq7ExnXtk3Wn6ssCim8VtO+0/9V6N8fL5npDz6+msCh0ZRzD6baKHBaEaC2cUFDFxybNM/m0ZZQRI4q0kWGM4pOoAlVh82r5q4hrxUrQxLzdd1LNymaJVaxxSSG9GhWwYp6Jpl26Jm3EROQaitq9oEQeUrr2PJuOa8VCNy0B7WzNjTdHF57ZhuSbqKpeOi81q0pGlZAiAArzmTFCILA2Xz3xhM4liqdfc2QdpcZwS4CGnyOP7ouyfTxCkPwtiZzCHBhOJmApgbnrQ8lSorHbmxGNB//iLx9TT53Twc4sqYBjE5OMd8KvNAIhhaOFBUixXVBs2TSMPSRGJQOkc4Hij0zB6Q4wjsWFZ8No+XwyOaxCo8SFS49nNU4ceoQoXzyS5nw1T3OPsrjNumYQD9V4fgthQLkMzWMgaydmrWTpwJF4lWZDGZp6VeiPOk2MmAMNa+RtIQXKDd2JdOA0JoFysYeB62J4U52uep8lx8TVHZ77sqAPk+W/RgMm26TOKIFf4JoBx99ojFHQUwsw0dKPNTBGYk57XZNZluGGRxCyL5JbZwBXX2kkVtOag8HF8QOhmnryYhJdSNL3VKivjowP8F9JiMfpVG/mupS6dc+ZUSY+aKXJl7FSpoxMwkPQmWq9niz1ppT/xQatttOJPgkocx+6v5Mmg3i4w3gb8tJFydBeT5Ph24kBU8ztrGhu6dtPxk2IuDb94UxLgagMdV7skaGS45fXSQoyZDDhUej30dq1FRV2X+i0HyZS1l7WEGcHOY/O1VlJWXQIL8ZLdyu1E7CZonKYWsnkcXnosQEzYOQNQrnZAYNCV5aKKXaawnaY4CLhsTw3WjhfDU95qkF528nTyt2VaHipJoXY9RMUQytp+Inc+qJsw9YDTsFSONbxmNAWqRQyQOhqJ0k4EYw5C9jEQZ3bBeSPmcckOMweTrsGnVPw2gjYYen2VhAvB6fMcs8eIzpwitpImhaheEQ90mEAcqCWnXEP9TMxcbW2EjTAkZTThAE04G9n5twimFmxu2pVoaUDzU8TKG6qnTwFDbsZ5xIDL/CAQfQSFDlpE3DGx5GGFx8FbHNUQNDVYeS3yQq7ikR9GCPHm5lrkz+1jQB5jsyLoLYlh6AjwpHcJIFyPCvYzkN03+qTgoXQqIxQhCiwPeAdnrijJdshNRTjqEPWcXej+km+8AY9qd/UxhbrGzWaEOyFHN9B3Z1X09hfdZJjYhNaRBk3dEKN9nn/OmTHBcthUzukqkMnMzRnnoHtBI1H2XU6wVrGBK8Y7dpXrCgoUPcg5dnnkHsBDIu1c0+tTMu1fFsOdF4CSFXiGXWRlS4aO01CADE2oFd1Ll8ym76+CCwRsbgSHhyhNywvfUoKkkfbhrtJRBcgtW+9DNZ/IQXiTpiKwdpWi+I6BT4Fc9GwWKx9jGflbZ2ZnH7vnoBRpMCrRYNyX/gCym/8x9GJN1yB9ulfa4ZL1/FxZ9/3F+U+RP1SJOniuJT4U/r0ABBY3QtClr86dhUqQxGmZQGeAJPGNZIWpsRW/hJZGhCV+zwZSTphcje1cIuVzpXpPSBJMEKt9nGxebdH1+zCZJ/OPZyYsyG9sJlyMsQPLBCUm0Ns+Pf/np4A1NY6gu4ep/uaoajjVkWaKafRyScdP4imzlo7bymXZYsilpVfTufS6yyopbftpkI2Zj2ws7ubRxlkz8GBolcadQUEUyMUmZjgp95YZdt1XPjVJ22YfM55Ilf7VR0Aon2deiHJPPRoejwTIfFlROIinN9RGodkh5Voq6ynmJfuKxh8nwXZ8BvMsF6hKxor5cDMcJuUA5JOdkgB1O4iu0ivJaLU6gC3eLdNutfFU3vRb1rbHhmcM7fd1kUV1cydnVZYtFfXEjJ+KCuCJdMscvBz7FX4f/k1nVJTxDjqimuezFJRzWj/gaE9lzdVcrm5HgVybR5ahIoR+jqv7EIRfBc6agUPZRXqSR29q5vCjgSqeRq9o5B4O/CXSadFk/56Y4UJFRtXGbGV1c0XvKhcKLsDjtmU5Ttyxx4rlZC5y7tWc3PXN+bJfkPOBBJagoPvQUGx77efMNEvzA3Zbe3jLxVBracCpH9dEPRiXR7dBF45kKKZduvh1APnFV6l5qun/j2qyId1XnN4xnvMGi3Kz5ejbjNHhtx3of+vpSv6IXbkT74+pP+xJJuMI95TCrv9GjUa9xRy0gpp5U0ehSWflJPhsf6RJY+Yme4rXK2z3p9iP6VYXk/ZWYWelKK/Ga75Qsql+jEvZq5dsA6Jeyst+pSnkZ1jm7ZJBJp1N1xJe29n1HFoJwPgSzwZKP9jKGjaBpHxhXO5+zPWu0OyEdtbxYVG4g9UvZuGaUi+XIFzhniASs3b7EvZeqoHxOl5MutrmYOSM8pL3jBLmSytKi+lUgYSG6GD6pVOZ6xfBJg08q6qPH+DQ+9VV4llzoU6tLnimfVnnBkXw0PsnoZTnt2Zqo9y3dzFnMkW+rLvT2kIQ3+LbqBCYONlnr5MjHNcRoWqq+y0tnFJYmd3Db9+VKk983QAUF0qT1d9JwNDIdZYGN7/AM0YIkkNihWHS3JaQJylOIuxFli927iF2eK5O3cwnDAU5o6bVH/LO3vo2c9pIGXkVKGdPi9tzu5UFQU2wyow90YXrUPPvi9TOEJWwNSjKGVpnOQdFGGQ3IAwA79C9a09AjubkQ6lbD1IhXyGe91c19TAz6yKegLXk6zoirvK/lQVO0GVK6gwxZfOzzcQiORCPeI1MuNOeRr/IqxoyaeMuuc+UgXXN/7gYPSUUXK6ATx1c+SInggiA0BBZqRuNvb91xSuZXm24sik5bPsZ0fY8z/icO/hnxgfjqwJ8PnpxRmJ2z18+Ejv/47PRwXxy8eIa4PbQQ5yO6UcjjcEn6qsBCZr2hVPlk980vTxEDiDzOK+Vao8gpr14cnv9CtrnV9nYs68vD873nv+wfPOXsTatopB4fvuBUqxJL3f1nqqdcr8dr2ts9/uXl7j5/q8Ch8eyfTqu/WNrxEG/neI2KwLBoD1Eu5i/JYBu55rFrLWKdMDzzYt3QHpcQ0J/ydVf5OUnoc0josaElD1bRNIVyeELeoOReE1NK+nz5Cn5wXuYH5nPo4aUE/lvcbtoVJYDsxuqS/+YH9fqBXuOXd9yQjK/rGWBvSAb/M1Y3zMozuBjRXyD9rHz9PsbOPqwt+IELfuCC43hBQOufQ2dVQA5OHDd+gc27/tl0Yg3TR9O3ifwfVP63ifxIjzm1In4ZVck1l7jhIie+lYlvZeLbWO9uzLaq5WqjaLgul5uNoqr2O8K/hBft5KlZ2GIkNwp3Grr5zMJP4i0344VbscK4liXuqCrnnGGLQd3IqeeBf8+vH+RXHvJTiQkMge+p3Y9pngNl2gRurmTo9xJqEQ98ArEAL2n3bifO/Smig4deXW6nfM/evfOKpT54vFekv/2ih78l9SPTSioHUkse58HP+0RVL7gutkpDFrmAi+qnypZwVf5SSn8q6VL6WylWrlQ1q4y+vTf0QHLIIaCvuuzZRn5s+XcA7fK9VM/dEIwAULwjUlJX9vtjfJZCi0ijCjjRXakq8guUh7/Ud4pIqRqRXDKT0YCOuiSbUTVNUdUUarGeG1Y4pRqnsSoprZRI4xKSU5iM4uDGpoCRbo9CgIqlfb01J6oI74wrEmEgXYM/9IhckepWX0clSjvi7cHpiaCQJ8LxoEKSThscThU5v04QPZL+IBel6J7y9GMlXYYL4IwdyyUJSsqAywop9sq4xsv0SzUK31DhDBpn5llyniW4DKqj78P49w+6jgS5oy5Lxz7GDyy39ykbHvSbrklzkx3355Ku8sciX+vkz8uEguAgIAN0eQt+rIwh+ayMyyM762fY2OPd+0Lah/eiKqOamSvcx3FHlUhMWS101Spw+cLKzm5lZc904b6ijl1Uy1cmaK7eYeWJK3hZovS4/KH6fl1ha31h633yHNvknGDE7EdAnsgJnhmHvkO+kik2vBJ9nF75BkCjHysLdUpScsFPrZKFOij4QZanAWyCNl9TnhS/7990yfGqv5Q/H/jn9Aa/cEl6A0LPDygKFaG0KH7/XpMmdgeXPPlwOiBxZRky45KRMpq+SWZ5k8ryNpnlrZklvZfT42RPXlOJTGO9QUAb6llB9+9mW6XvcAcLups35j5vKUu9KeguL7dVOpd6U9A9X5qlPshSbwt6FB+2VTqXelvQg/mQdkrv33B0F+rj96pjxKMbTL3llzfyy5voywf15a388lZ9ieYE0yfd6Wj+Im/9jaCnGCfXwDLEcIkLhQG4EjqLEvT7ASsbgRzNgDxLSl/Gds1Uxw71paA6hIS4Geh8ODLFsA0FZNkmrCcsaoJ7UigkDEyXV7I9fRmej2rQGsWgoY6rVFxKy6kxHECcHIZbQUNveZXhNn3L0CAC1v+g1ksUdoNmicatF1D8C1fOSypLegIFeY0YsHCMf4o9kiIkT4riJUrYZAlh7EvizO7dnLo07y/fI9fL/JMyvT5hIou/H2IS41XvZ7rWDIB4Uj5lMFHl3xn7qnju52FuBspd2YnpojckeqAhhbfoGSc81wn4Rn+ev88WdHqRswRi4F71WFLhA70rI7ZSofwrTgPzOZELJZv5zRnFxeqKulWh8K0h9OmmNLSXlFZM2FNwtUMQHDpWiOYaTp+gtVNJKqdEKlE8rnRA2V06k6AK8h/kDWave4igENuJfSDGGi4aXNHBdg5VOqvDHwThKlcq1ZA6h3VsJyI+hR9UkAQaPYNHbh5jU03C9BWiEAASaK7IV89dvaupdzPnmE8QqU84LITIYMZdytM9klVZRtEbursydv3k9MZczSVUZyxifvtQnt5kxGqaLjcouIwV5JpgvAC6zt/wuNxOElbi9CQV0+i/E9gJ0f14U1p8TF1JBODPNfPzMr47esdofG2Q5ZIY6jfcHDd8z4DngGvTbLyMuZgDTxA7+5xdwd36HaZt6kA7MuaISiNmJJ15UtQRdcZOB5635P1E0UPkWXYxdbS9ncBZungMtgpDBDDJ+1eIm4cyJJIaPCG6QPCMz4KRLVQ4YaljVijlIqalvJIkzFSAf61qMMOCaGMNxXRU5ajqidoY4AoCAAQnTEE8ukj5mrwoWJPhlYcunTCtrlddUqna32DJwLaMz8VXD4ta1uPZoEK/b5k7dN39LWoJyAnfbzUIlVSL6z04REtYqqRKUZyqvhWKBbOlzKQqKqmKYrlii252nYlGIZSJEPzAmq8q26BRgVKIgbjSsVEpZAHdLc/5RmsEAR7gzpFw5kIdDgUozBOGUbX0S0D5SYYBYt0FqEBGHiRynnpih79PA4dNHS4Ps0nryypQol8q7Q3Fn7NArJJ5rHieOi60DDO9MRtx4vSpVqmYgbXojbuRIGqXZiEaoVGIBlNkUqtEEYTmypdYMmEW0CiYYbpChjGl23CZAv+A4ISl+mqcZ2UUYQBTwDxdgUkriVQ8HjYBA0IQiiW2RdgRK7hUBauxgm+4IBkeodwyo1z/pqLWmGySnxhJFd0MP1fDz7X3abTsM+Wm2r4nFNT8AhlVjaiLqXd/qbMs41lq75O3HROctzAhEUSnGrWJ295yhseUQfOVSshWwqtY2ZRaCycqG8WdKqm/6Dh1YcCCcoUgpDq8HZWRMv2Sy7DEDJFZl1lGZWpGGdUxQwIlsuRnkqViphRCNCrO07RtpBG95QkKTqUFUdrYSYXLSIR1MVV+RD/GeVhiJTcSFOBVlee4LpQl5url8Iksl6cOsDE7LqaDYxGfzKqiDl8fIUvHdulhF2DUQJ+LfLRAoW7oCIMroof9GWlEHKbrVrNi9DLqeXwH4cvLxsOlF8zKNGNUe3mp1x8RJzPHXOeY6xzmWH0VcSxuJu7hMkHPL3mug7DIDs6KaDjQzfF7wv+GBiBjOUZ6GQ0u6iCNuzxPxMmToy8oKJjm/KZJrUjcOBxUVnOHEEY44pX+eDspRdFlTCVdJI/QEiolHMcoIIK5xBJJquRcc9RelXd814we6sFJsNN6T8zDd6inqGCuPpuTQJ8T4LikmSloxPIlThZ10KcEDtIIC0l/ittMrMwEdRSiT9dx/3aT+07GWL54Qu1hCnl5GBSu5BNc7xcklzLHN0Io7yi80QIxrynufjyF7ZEMpUG4xsm97hnlyMd1LVEpXsqmF57xaTtZe9yRUfeFqggFYnkSm5CJwY9kcHNdpCiklW1qQCsoBWJRyGGAkBqEwBieniuzQmlKGvfaQQWsFwRBJucGROXxYVtalhdYse0/3sjVny4qt6WjDiEFUlMiUgiO7K58THkMp3cLKyFjDkdPgOEKGbUHn0erEkO7uMHdyxG8a/IpbZFSs+MYDUrIwPPLsJkFUucL703yF6kfSXiUp5DlOdVYSFAiVSupmlGI1bVzS71U38dzOTJctKGqmltl4sfzapnUIRaTC7zE+Q4XAyGo8P5FdqMcJmZ3iHRYfrk/4F0BX/jzY/w9T1tixrzU3etq66QaUilFvTUx01WIYpVC9/fE/A9Yg6D3UnIDpLZBq7dE8e7EBdOKcVoISo1Dbt00yaYSTlsxCKWUbZORQ6rUPEEcNJjgH+5K8O2N+raU35axvciDxbGEQBYO7lqLmazxmIKfTIc6qfbeEAPN3dkL9zp7fza9ju3NpsNCsvDs5kV8cza95i0XqjS2Zi8Se7PpMJEpWe3ni9MGTNzrvRsDp8BAhjOPtgL5PM9dbE/wQgr3BBI1GNL1ZNW5TNX5RtcZ3y7EqxymqoxLuaZ8Lbu+SqKOZGrZnVVStMYYuVg/Q35O0MTZFDeqe6wqpFMKnL7Q4g9puZHv9cjnbDGfUu1SckfZY7JGcuM892vm5ExC8SCJLoJPYrumfCMOnUJy9YflQiiM/L3wmliKhBuWPl/OXRXvHfeiuex56JalQZI0MaoU0qNOejdFXSNpx+ga6aluaKutNqU4i4je3hgOrMxko1oQCJzCtFum+MufSUxwYk5fUfuEnvsjL1imvkcA8exBVjRoH9cCMqv0fTNAsy5CRwyZ0pspdoWFUJcqFIv2rAZJX6OuEmwTSZG/lMmJkScmOoiY92+Uvkons3oXwHaP0ZSxD6oCqJPNVzi+palo4Ozgwc7S+PBGf1im8VJOo95TSW7ucAW0nWqsRmguuCFWqJ1uWe38wgWBYDuTn4xtoKqE1woZfCft+hBf4wL3iV7kEvuLsNRsyrbOBZFMiXlUs1tHbFVisbyUYFf38sRW9XbSzTq5cZsu2X7m/2/uzZbbTLI0wft4CggVWQUEAYgARQaDkigTKSlCk9pKVERkBpsjYSMBERvxgxRJJdvmah5g5rbN5qYfoO/GbKyvOt+knmS+7/juv/8gJMW0TWWFiN+X4/vx42dVc9wmxu1dKrZScz0iBGZaTy3QW9MHTrLWSpYltW077TrbX1BUVWGLNQ0tLNVLnLvCU7fkzH3FiSs6b/a09YKD1gvPmKRxjHiGKz8q3mG6qcaHpeh4Rbhco8sULk/t7b5CuwuLjKGIvdA7QbP5y7EjgfDIKu/LtE5c/ZrwnBX0v7Cq1+lcL6redaDfzcG2jkFEaF94uvndAi2x/pgXCv68mWZHR2bnS00sCAJzZZUc9aIY/HYjn+iNXM3dHT3ZcWjhvsZm6htNNS510pVLuorqq5OIxvjrfsk7WCpVft/37in7cM1fXYEh94p4Q3qewhjLWT+ZOX8+vyD3/kw+zvWCMkd0iEm7BBaWMgzvBK0E7nwmIa14eKIn7UrVFaYvAqF9CiQBIJb5XMZBOm/FRhNWxUL/OcxoVyxZP3HITc9DukjjzzTzVOViBS0ODG72YHPxtKVoQkGOt5Ig1RhybwWgMbotwLXp69co6Odv4OUIyBhR+gsg1vIrXrfRODXR4dhJBmy0TOrmfwo70JL3YQEkb4oOQq9OKjg6KL+cR6WQviLN/RgYMQntUHlyUQJKPlHVrynI2Pz2J9s9GxY0Oi6vgse//ZGQ4EJZmDlGlM/LCTk5y/g4eU6OmcRQEG5Sl0iNy+UUUCeeRk+WC6ppqwuJIy1o19U/R+nrrbJCbzw+UpmuqQCN/5WXC7VDkb3XTLHY3ue27PPG1PwS7BDLFnn0ZRJyTEQzz43ZLxSV73v8mP1iWfl+AUfGcrmEI6k4XcKPTHG7VJkrV+YqB3Wlh6v1PG8DgC92Al6n7gFZnLpfNdukS7yq1jwomv+z48mH82ygfcWz2c9X/PuOJx/O8XpS9aA+dY3VJZtHFKkC9qfEvsao5o6+jsmcr34Z5V576YfeF7/xguddwcvu657cqbeAf6iT5KrBf/PMk9EeHn4BMj06Ch5u3HZsCnsJzpdLASA2U1sCrEZl/x1D9RIClmTH0bs4Jdz0Oyaeg5AC9stRGzYJBIzo3UmWwssriUO+nhYthLUCIVpYdyUqNF/7FhJ0Ja82If1pTlO+6u2kZySLFDIFDrqzxyLV3NF6ancUezIlnXzfZRCotyedXKSYms57ObxcHkVGSr2h54tf+peVQf/Sj4xI7ciwDVE7YCkvFKbVm7mIQ0YiWk/lcL3+U7t+fPR568aFfNKxsADIRgjzw7+ZwG+fpQeHzXvwBb+1UWtu34MLjahDmeqQClxkOxLohdOsU5x7wAWNhIljWEXdlDQAhcPdXaaV/hWKWJs0zWHCtv2eqB+eMVLcC81NhVP4atxDITQNflnSe383XOTscM1y6mWiBvACOP/kLf/5mf/shTqGEIjT18z3n1H65h8IftVd8A9qqD8/qz97Nx+crruK8hVunUjTRCTz505BUIe8sjwEXETAdB3yDvJ7qyYKtOiJ5qFht3/SiguffChvw4CctGr7RMHMyVv8Gn4CnJ/DEie2xM+mxF5YomNL7KkSqj014vK/0KC4AqWJB5CmQhMM/Pu3/M09gd8/8/c2f+4xmJ3evsjUHlia1Xhn2NlTOwP6cD9tVeOZTewMV8/oNHCyb42FKXWfwfvBM/hT52zD+hzYpkt08oJkGX/snwf608c0R8/0E6McstF0Yd2iv/cE8E+MR8qDYf7x3HJJDd0qXwJx3e1WXBd0TL7UlimAw19qbWymcOaSVjC4bDBiTfz3I/RgtpLNSDGgAwZXZWPr1fTUYsUR7stW0w2bObu9OxscTlN3ZzvZlRaK/MQnCLtT0A0Ufp4xPLqPqVc5eMEGgpgakYpxCubY9CCjt3/E7xP53Wzeo+afKFwpS/DEXIzh4HRQaaMxkC7+jrqk4Lltt40XV/WSyLHjoizej5zhi0lMm9QuDip/hSp26BP/q2wgj5YTi2rxCXjZx+nswhaFVE6TSgv4b4NrdgCPrvgtOmKPEZ7Kv+rOgVHPcdouiIvxF7oVv8q/v7lBKAjuoJyTgTlrkurH42Adf+8Dhkpr6jRoWAisUKtCteY83QugdQ1oQwBdXKm0pk7TgH4LAanuWteBgRRfO+Fo5noJdbFmrpsYbDOEjZpSMqKM+y0BuBECbF2pxABgKwLYupSSEUDIREU5xa6L5bUj9LmXqiSlEg6+ye00agXMFYIhySCrgr7rtcAA7AqMmvfVXKMneobRHTuvo1asD6GBtSywlgesZYA1LbCmB6yZj3osNXGyJAIhi4nynN7kjkViQkFP3vk6k9g0OB4EwddvBQ3K1280d6mcXwV5lyYvNk4/x1PDwuEe3CnZqtz8OyVblxtrp2Sb8Y9ETTqHtTw+/m1HjeQH1d+b4nP5gm5WDi5OcgezO+WxNMdzmD2n6XT3HKpe4/1RJuYT/qktWQ6k5wNbXJPoURqmkKNDvwY3+JSo6Jk2zOpt2E8u4E8F7WI6XjAugwItNsMbymYY4UaY+8swzN1al9x724HCdbvXPxhOzBg06hXYGkiN0SQw9V6HTSUqt8LThuou14rdbWzmOkz8xzpvuJubHpk3W2iDgYa2Aot11c6lip6aH/yS2D06TxoO8mKFJzlOzJefNOES7o8cI538lECY43F9bJf9qREQJC5/qpX0b8SNqLGnPBpR0d+8or+Zouh4gFh0O3o2c7N3Y+fwc3SLACFjAnKGVBWF6am/dUhr5MBGVWF8yWseBWyu1A0k7y8a2kpUdsFG9QuDjeoXV6E04Zyi6wtyss4piL64NBUFy9XPDZarn185H7HBlaKhPKAlNdTLRM/FIqhzzLCaJGXjcq46tryBW3pWPCT/gYdp6Z6LGFAjDUXUdi7riO8TnEqc7999hT0iDqNH+UNpq0Hiq9loVclHO6ad5k+N7dBz/0ydWrT3qCQRSXaoahdYXWS++lvFng54C7hHCod9wBPTngwv/RcJuFXNYwAy+4PNC2wCehGbg8b/8c7+ifupuSFMVGklNICaiaxI4YgfXAM/6BPlIwBlRbldgOPoOjNDPW77jvlNK179m8egZ35fhX0gE13OtzTx0zam8wO+2l3wWh6Wv/88nVn7v1b1pvyBAXCCxi8pifsAMd18eAk/qm1bfKN6g1jPnei7G3334vxLz95QEq78BONzVW+Dlnpauw1HNobebzfff5ZLjGfA7JRyCZkIPUaPHRLLp2ye3XpiPzw4KQm/9GFZlzyRSeA03ZSsV1bOzOXxTXn3gfhq1zXQkdZNuYRIO+vlEmYPt0gZBuqTRZ2vT+bbfmw3tqX97QZCj5Z3v/8MJ4dyCqo3D+4S5u6Duye7HxLOz+CE/U1b2FmPH+/tZRVG18oYF4Co6xMdT+DHLHyU8OKScvqMeTZDoqNq95UqpB7ToW216FoSKXRnNYUE2NCFiJyuPkl6bNB7aIj4i2uSpjOeR2c+YgUQT2znKJMZiuFFBX8b7abCz/xpULS2ftXZTZfd1NlNL7vlsls6u2WQedWfg108b9fzVj4cs/IsS9MLhKZQswd2Lc1SK+9BsAhr0DO27102uELof630UTIpTXhyODwS50r49fFIhFRq3ZCux1FXc4BslVDNPeUBWiZIWtSVq3nvC+3ex+XdVp5wQmNMei070cxJcOc2WsqR7sR3cs2rdaik7kMgC+hEDtfW4klrN81qqqHBk0ErSAkdtRAmuzukl+b7+ClwP/pwrUTRQf6oIHdaQUrLiSIItr3XH6iA0Zrl3gkTIt8qrHKqRkdjmg38CXthd/apWFmfHsUKWPYCvjCmjOB10IRiOPHlYJpaOFVy7c85rUlsVnhzxKnsNPljjQen6o0mlKoF8VA6pmrbr9oprHoTq5ubPqQBrdSHdPeX9CGh2ClwdA1K+HVtEiLY3dxG4hXmIw2UuHGx/GtrvjKbmxEPSjuE8lFDGVoowwBKnrzpqVhUPCO/AgFvmzNS09zLQ0p0+8qHSOCeqeDkCCWpWzavaqlvO6acLw4Yv4XMXmdp4vnsF/t7KA+aUOyBtxKBFrv2UXUQWzFUI7RdncvzA38elHwASDG9FkQmeYdwTiauYmzCjBprVQ1+7sC7PiqglMXjlkE50EjVQyfwz+1KM8InnjOdRLcLZvgOl40zjD1gUPEDBa8q0h4FWGfd9/o5jDdDSbbAoS5x5F5pwr/Wqyb4yBRJuUqagGCgs1bsQVtMa9GrvqKA9LZeV7tDvvP7A8mR3WjMmI5decxpoblo5zyKTZRZqGanw7Gi8guVmb+NiTbyLIcufHsIs8fY1hQx/afOYXd81PpP2dpAR4n/Tx2ImRYMOsLq6tIL/bQDtsSHr+qG5APuqLqjc8Qiquig8aEFujEuMp4WVRwHcbRYsf7N9ANoM6g5g0dTrZJiDpJSSwEdpsEFrwcTpYf1DEmkL3fyXOUabdPLGfwH4E/QFoMtLXPSJrDju/Na+2i7pntC/VO5UBOOiHj/AdxD/mNGAP8loT0ay2E2AeuB8PIuGtcv25fCVN7a5D5zad77yyayaewq+aZHWO2Aa1qNWHLSB8mCZdPLIWx7r/FmIwT8wt0sdaHUMz1yEVX8VTwfnQ6wlf1JUhG93NBoFCGqNF4axrTlpi119KPJ0YjAtqf6LO3wHtFzoz5JgzBpOAlpRL/j4qT423pt3soI9qwOTtdFfU6cGWzNU7k6+ZRmMGhLF7IF40aXHilBIVZTVsuLy4U8ltngI1qnXypswneIhIrGAfjw8vvP4dSh2M0HYfPO1U4Ain7UwIsoQAQ2NK6KWKUaEf0nmdq6/MD7dpeWcHi/qvmzO2d9RxdQHjnneg8C2g7/cYEVsHU9DfXUwkDHJzOn1ccKzpkh1wEMk1aIFuaUFRXX3BXHumEVOLDJoAyw3+crzGIIxMv06vE1LRvBa39Xmq86bh90zx8PM/G+rYnUNj//1lSeztRHy13Tinl97GxOOdPSfy/hTtA9t+8caN9HrAI3Ns5qXW+rVSWJstb+rje+71ndfACgSl64X1UIOl29bjsiU3tvk33OZ/LMkEfqTZEjHSONDXMP1eRM1Nxpr+n9VrNg7Ay72U34zEK8PfqH79HtIVnlWVf5Klu4h3Z4g9LdLH3M1gT5XbeE5YiTK/FQlL8zpZmY9KRoXCQ+VJ4RoWzUUb/pLPHypSjsVy6bWI/LlNMbxjvWzbX1Fa8b8298uk2aB65D9T0nDz93pRETtKlf53FdakxqBkkvwNrJl+pEpUJuzSD06HuPGh6XXPTLphpWE/LsyjVTrk1KMzx5g8ClcHegmMU5QC2yDruDPXHUqXh7gWOX3/ywAzKzgMzFAwl/KJCCb7mQpYz9VmX2XBwAXWuPeVJK1fC+/Vr620D1fftrpA0De1mt37QzW2GmXCs/tm9E4CiclSoG2pkubi3bUYWLXyW/WTI/9awncFyYir/422FlaMIqmWqRBXuf5EVHySbbSjR5LSlNlSJyyf4kEkxSLnktt14zsuoSAd+1koFBD4iw6n0tIguMrsnBzqijOqEDQLKmdo0DuvheHCl/EvWJMiXb2jS16F26KujJXXJyeNS99eHBbDq6OhH3EZrvR1C4TTs87nWoUNVHwt1z33Nw+UqihiblgUkqh2qJZVb1z8S0mtVdmjfEi+sGwXc/JJ2+Luu66iEjpEW9Uz0KoBpWUaY81t/z1ArU2cNUb6hLT59hlRBvpu7geeRU3B1frViARvIYIZe3HkmwAThCD89z+CEGAlUTYornClU8D3CFxRbPPXRhEAbnYU2a1OcYCRZ7MLO+JNOlahhRZgDDIZlSDH7PlbU4xwItyEyADzKjjumm7fm+fTcNJ/Fm+u15MWISKoMqaERPwX7zArzjDmuYKzyHm+SxJN1WS92+JpEig6TD+oAIQequ1GDhwOb69nEJwZA7xW9U7yxZ4QaEZrC3gvzWl+W34vxmnB+fe0vVnk9O/Ls+wPrXRJ9mEjbv8/uBzBqptm35XsMzhvMjcNSsgFCohJ1RBKLtEq/F69yIFCkYFapGzwfVjGFUhUvBwOW5/dXj/KtayiVleQkCtFvIPQNjntgtTbKibjQCxH19PeZ+VvNzqWaF+9Ab8Vim5VJNRi7P+tUsJ/a/fjB/ClFmFEphM09KtYQyCEguRVB61Tbo6l57w4jCLyDu0GPuH/SaBCh4HJ+CXqth3uOd2Rmo0b1kJKJEEZvLssugHEUd2Is6oK7p7QSE7XsCQRdY1p3te2F3VoapO5dDEyP4pY82C4KjRViCsylr+0VV9hLX7zzYCOGa8+lwzz4wdXlE3RFEoLenmst5uAxqX95r+VNTVARlIlDqztxKFP8xgri0ZNXjqMghM8+6qhqEj4WitluJ5WvdS7VdUNLs/VvQABmUBvdIl1LH1vZf8zrSnvXnl7y1NEZgJJT5ZcslNFPxDEYdiffmQOdJ2muK/Csj+M+nH0n+bVrFlsF1FFClpkqSJJIaquS9e7nL5Eydw/mlQ+PQz0Fb8BqsEP78srV61prLaqaycqZ/VFfz1cesCtuZvCzO5DVxJhZ1Z7B4q3E44B7VDFNF/9GLCBZWzL0isODakYTUVZJQExCgJ5ThKwB2TxRI8I9H0+mc0eA4gqljLByDGjq+DvkKl5olfFmLInjUfG7xQkV/aoXc7tGV8i5GEuVSYnawkjoUKnzHp6WJivWss6LEUHoME6BRViT0aqrnJQDrl6WU1mfspSWipPWh7dCRcBiSebYLNx+qy9ob3dKeB2+YaC+ciaHfnvfEPb7Eu8+Ux5OPYOWleyzGgbqzJbLHg7oIovo3tzx9tb7wJWlXI0zy1kJlFCZGS8OG/oj3gYLav84te2GGl2g/w4Y6o5DSuNeqyZT8oDUtOQvqd7WA+4Rn2J/PgEKpbr5UdxmbqjM/9Z57+r7hXHRGOvCNvj3WvRm5NVXqV63JqgeWs1QvBO4tzmp5X9xQcM6LQK5UQqAnm17e6Bfn6YYU18wi3EJFruNReTf3pAtecnIeLX22tNgfyWKLgHxDpipFCkLIBYWEfHIhJC+OR3XsO01b4JeUSN8f9CfxVDOoD0ZT2KdfVjqiDgPKrHue41SnVcKO151Cl7C6qEdZEpvU46Zod8WpLU/VK8gL7M7kShfWJuXj7JfwS6+E1JOk4Jra944aH0811NXPYlQLP1r2o2k+4potv2bLr9nya7aqeYZrdzqfiDSnMsRoh7SJawk+2gfrjV7V73GsVdEua4ocjRNAvdMNkZIN7XxUqykG+ww4buZY7LMEipslcNwsgeRmS9nsls2vJyfPzciwa+rHOU6GmoHKsQREqtbcZzP+bPqfSDBsiNpXNrleO/bbaCY+XZPr6vObmwScltdG9Nn0P9fVp24yv3c68Y1hwNQ5XXX2t34sIgk3iTY1wJe3VJT0r64o6azoj6D4ySMT2LFI6TT52jFkhtZ/Iob0N58Jr1XT0Qrxw0YnbMpflbIu8Qeb8teUaeoyTMmBW7eVm7aBGNy6rnyoAS8Ft+4VXc/1ZT0C50aAlKLIzG2xA8SbTWYlrwGw1+6eCvWDIw6JPNfoX/+VOEB9NPnR0h+t6j/+Uen4BTt+wY5XMHBKp1pBFPCeez/rPSFyGRHFsBm3V9hKjdBrhFoN/YTesl0QilttF7RXvF1iYpFsKUrZTeAIpmrOBq8O/Lgy0jNg/WqCWsu9PLSH3SEl8S3+5VPAZWu3u8MrnX0VZl/r7Gudfe2LxERv71JH5KjzJqXmw5VLELMLwjAJrbwiqGeIMpQ3BG8SDlfsTwDtEQe+IwOX4GhDeVAw6ToSjk3fSGwsF7sr9qHxN50vdxcbq3f4JOmMqrYG7qa/e1Ck5FVUUkr9EbUlJa/9krZ1LI337Ppb4h77W/6+m77Jl0Na/l78ewLe36NyL78A3h8JeH/E92xOMsEx3s62VpjUp+8KOUeg4ERZJqcwNKKa3aF3Ia172D3/2XSf6saOBLQjOYN5lspoJjwV/GmqPy31h2yVD2vffz4eL9hHmGYc7P/6Ic9ikaEGLBZhsGBfBPyVzihlSO4T7QS0OlNFwoNyIDACgRCYAc1oTrgHZzWBiaJNMtaeV4aULWezemcgYlv+6pQ9A4ErESL/2HL2NyiyCEuIMVZUJAGk5ez+JsqYTbe9ME2PEnALa81th8vB8ycsNTKl5uX81A1gxXnA6XtO1dXiMNs6PKsJIRbSuGGUVlGC1RSBKNVH6hd8whxQtUsiUo1ST5bh5A03cPammg8Q7xmjoIAxR5EavkEK8sI9v1KcV9nJq0Z5VYUjdGvVbMgpb9uJoGuVQCKn50I88DNkK50IjyQAKr3YjVSyc5QK7wTQECwz99VUKcH62ROkSeYBtL4mcW7GxPL9JYqT25Hih+nfR3kSGd0DcHIOg+PFJx0i2U6oO51zivZM9A5Riu8lMttPXZBl5TUrkwDJjOohc6umYC5Ma1QXRwS9axVOMOetPac/YjomQEM1EmspqwLs0e29aJKcqyh77ls0S1SvVFrIKVYWkrxJlYUkb8pz6oxg4xmjy5TVhxf94U2FkX8xX4JozW8b9beq40LoYh+9Yh/9YjnYG6pSy6vUCivxPTC754oNvWJDv9iqai/FWLeaV3fxDb1n9/KCa+3vZDpKWd2M29Jtb+rW3BCqP4iAo+Lmcs2NyWTKrK2p8f0Quuq3jXS8Rj66Rj7mGvnoGvm4ciNEAI4gGicYAOMEA2CcYACMOwWESeTrOEABHeAi8V55Rx1J/MLR2tWCfn/KvTfMscRlprYPKfStraPYZElLiNrRxl7zJrHukqs/HPtbfs2bzbpLllLxLvca60RbeM3b9XV/Wxz7m9uVarpSXmOtqDHB3W69zhLrdZZYr7PEep0tW69iGyiN6JUNN4mHTVGWXYaEqlKu2UqdoRG0zImRK+ARLhLe/LXI6bHC6LctJIBc+UWXrOZ5ahUvKd1fYQ3Zjl90yUJG7WhKBVy/x3yloEE8KB/zallI35F2xbQrkyZbjv7hr61vm4T7xuB8IKKYPiDrYga+XXBAui/oi4QLQK8/OEwLxdVW6mcvvczNdWYy9a2XSqG5qxKOM8Qr3RcJeceLhFjkZaLcy0S5t4lyb79wP4feINvjFXR9QK1mgrHkyaQqpVV9xP6Ac3ArTBpgy5HS5D61LhRhzPpU0ZTGBFi6LUe/7osLgsoJ5dbwpzZcDJ5P4CwsOlfL7k80Cy8D8T150rhwQaGhIydX9IVcztfdSEPOjN5r/ZYGhyy1QpO8vLY1pbtWYfN1+V3VGYmu3AQulkfwTgpsA3RFykgcVSAAqJk5YIqaI3a5JNV87T1dWxR4g8otjbEtuRsbS3sPSa45qWmq52oSWlRzhXZRtvdFT0w7Ju/AZyMx4Jop05R8jPmxb19hHhckbd0AxdZdWcC4VczkCWYiHLdhDHNYn4/1ClDVZawn7Igm1ch1mWs2s+VpinKyIJa47WVln2K3vsOWGN8cdoG0uiLxYZcYduNg1p6QAj9Ewlx6Ote6Xgx2OuLN0V23qozdkejfNkX5hQmLgVIy3nJvYZbZlapryp8OjQZ1a39ERmF6Ma71WpkyAXMW5Gr76sgv8Xg+TujUiEk7ivMNg3935VXNbuyU6ugThT/1xcAtRqV9JUWviorSqwmtBj2ledtWK9nWngLwmACWNxWWVC2thS0l919iB3Kf+Q6PV9xQqdvPEzaiWFLcCCBLBI5xrRRBcWikh9yGbS14FGmfJDCipmhsrPvc1mNx2N/0ua3Hor7RynNbczxVrVQBxR0tqFS/W+HvlvktIsmjJEkrzFejowEZzZUGgRHEvwWcLlMI7o8AHFqGYlHNCEbd75b53dS/Y3AJvpyclLw8XfGivHslKU5XvCiv1B8FpcI76u+BODxBZizT1ZL9btled++W6GdaTKtnffwzWZS26gwtOu3C7jgjR2zczk4ZJlaxR8HkHS5gy7r+sA6v0M2Ha/i39bAOn9AbD9fw772H9T9goPhwDQimS5+hPalbgf0VOKfTNqJWwgt3NXDGNh3P4LeeUU273a3KCM6KKbvHf1I0ENRns7fCWzPG2DykjNGof1q0GkvilU+CyFkBWzJkUrEpkFeq0BqIZTyejyjXwwEaEJEeQ8wDYRsysZ5ZzWqeN/R4iCYQ6FYzosBEmLZMSktScsgUxvKPw7CQvFrQTzipmCpDJDpbmSrfMTq95dJbR76euu0snHur7vKHyIfwI3YWIk4LRtPuaT/hccSw+oM1xW+Ov1XwgGDw+FMbBt4uP+4BwZbd1zZ/PZ+fQhLH4Nu8ES8NFQ7kUUnGD58dO2r4p0c04+z+NYlg8Cx5feEL8aSyBDvm/HVf85J6WzWRkDn7AjQoUWeRfNw4DXzXWNBWpH/4YXos5OSmn7L7UIAJ+bClXA3ciSrJ+zmA8lDOlljGV6vxrJe81cu7O7n5Lv1bWOa6YgwxcHizrpzdBCftY7yHLB9AlvVj2puMJwo1x/Lj0f0ElM7S4xmCOpHHjdoWqKjcwNTNDhF9l7ZN7ejUVKMEpKj/Ta4KP3fFBOK2HvSaud01Je3b0b/yW8tkqwNdALWVh9qyUFspqC0LtZUeYq+pBTvCUWt5H8z6AUliS6iwkWhYb4vjkXB7QVrab5+GYQ+X7zO7zQSr/uNhSbnNrjDEbYtcjOG8moibeOM8lojfGal+f0UvIlZemG08qZz9/0rV7KzRziubnVm3ULor30IBau7jutKGd1RfySPvzEcr+miGOmFnTW3aYmm9kk/slXxqr+STewGQlgWiqbqST+KVfBqv5BN5oX9UuB0cwOGgRJwlC/86IXGbvFViE2VRW1dmslx0cQ6aN7oN2SXZwL+Ft9a90Mzb92q+d/gfeT9M6F2+SUacOAPdqOZ8oSHcFV9Bg9GOg/QTmQKM7ojTdRO83k0nZBua4VaOzaaqY8XJb8sGraCA2oimTOgM0tNwgjcp+KmVfYsThwAc+HG2g21SEx38HaHDz4ShN8rIbCqzqR32p2FHoT7wAJ/Oe+YLztqiJpqmiaZqohk00bRNLHQTP61r8JwbgcxQSDmwLQO2pcC2ArCtRM9bfs9bQc9b0vO8itxMuTGQA4EzJ6YOaOexSpMTyYnm8XW5e2ENOZEsZXn1dj8ca/sJqUq4NWlRYCQcPMxJ+c/3ic2eI1zYXGGzYfbzYJoZH/01vgheAjkWojnabS/aIwGTeS7+xTrn9WwRosHusa9wcQsCDTVTR4LK8DfY0OILHzl3dL+Nw/siJ/mx504+6F/PexKAp3FMLi/WkGSRfLbU5yMwd1RuzaTrH1B8Y9iuMHHdy/X8nDC2QznHSzvukvuiuxHFDzVj4jWq1wHBP/QVh3AB3Lr6osOX3HXVPE3hg8o/KeDsJVCCuS1og7tMBzSQTQhEw1gO5DkeK72O44zcZTYoxfAXn2oFhb0tvwKZKUAZPfIPha7RlvfjdniRNpM/697W5p7YbHneCk2zvo7TZX0wFP45ZRAI8vw4ITaQ5LyEAck4q+nyzEjW2EuX34tK+8P9MrpBHFT8YSzJrwPHepWzRnatXY2BPtlOTNjGpugFCgwU2QiFrMb3UCc20v6f55QlPoxzLclqiqh3Oxb1agPDa2NrLwODr+K5TxNzQIGdZlOhgytrGs55dinVZGBvQ3MM5UWjJ/BHvN4elTbCAHkJn4UPpaJ2VrjCAObUMZG21kqhvDkeDLtNO6umSA6VVqrzUqHHZwoxO1koPWQxgmd7RoaVPmIoYuxPWTiQUcWR18Dp2p8PQVzjPZ3N+hLMqg4xzwyPDujuwXs/ox9mCKRF9yNArhJkC56WSALJKzmjszAwyIbwFo8y4ibzsjFYjEfVUJN5crGn3PJF0VGASGMXHdOe52rQnCLPnZjzfjOXmNnOwhl7wPkGgqd+fyfkLhUuQxxGetVrpFB9Z5j91p+Tq2YqMn58TsVopjpuyhiOjRlSOgin8lT90E4l+RTqLrmj7pJcK8N+t5/U4EQ9ZRcrP5rmR8v8oCanifXA8dhYD8ZxtiNgVCSGSNgoLesNKr+X8F4HPt9173w46sFsso24U5/6nQyM2dKHrPsBzCqEauNteN5lfLYS3RYLj5Ql99vzkym9ZpU+dPkTsdM+BJqfrPwMNfZ1bqU7jiJwKc+z3bFypMf9RpvdMkM1XmXWWbLxSolyTOce0z9J5gTELCiWvdFpuipf5bayfOSqw1n5TCn4fU4IGMU7KEGxmLgNg7Pmqql0CIbRRARt7WOh8fDtjpm5Pc5SXUOy7hcL5DrVP9u7gjB1FsavQzI8lOZzVFXkOheE2RmFQcHrUamQnqWDP2ZU31MxWFG3kSm+XTYMELHtlkTiyqCiB3Bepu2cy/cB3IQTg3LPicRe84Ty61X+rRt0i0WkX+th3wfiOypo/0Taj5+qLOji6PBrxz2FKRs2NW4ikl+6iA68qpV0L/I9PVN98DqQ73coWD8TlvNZg0IRq8trthKO3Hjag3dd7LOprIkUS0PgposB6ORoCtxONTv41RG7dvDu9Zv3+69fHBw6Dj3Y83YIagBN8uSE5W/LG/9XqZmjG1etcDsbAS329q6eq6Ro65JqUIx3EwveksHO3yZ1o8s5Gf9Q+daJAJYEnbjjAIPmzjDpkHM+dDus0yC4cIvpcyPt0O0RKAMgAPXJXT6HLfyhz4xUWSeSVTXONaX9hNdMfxgIGWviSysYCHXHyNI5P7dk80b1sV7Uiw4ELDUL1fPBGtVTAi34n6DTi678JH8CIcdfH3PPQx1xU8ERHQL6gVTZL0Tf9x6/xEhmu7EeUw2gwEmxV0zfRFj0g6m8Zvv8A6kt3UBdZ1e1oY2GEkQ2NrofVPkIfIF9Fr+l9YoYwmw06HPkumUT6PIUQ2kyNglj282RheGDbwCtzB2rs01NGSN3p96LjeJaS7ejwAbtNHU7865qhX91I1ZvPN8Mfy9ppWla6V4r6NL3eBCiV2qgazuQYBSxBzGN4kQnI3j9OGr+RIlI8PfBQ7No/EwJBsURxpxr6i1p1zhRFpNxtcBeLGpZSOuFtqm9F7d2/OLGb8rXD7y6vMVcS9KB5p/Uoppf1WKurdj91gl9uKtpTmpfC+9OXk2JcxMHAQ9HG8gz9NCbaqxjceKjHGLpMZtAUHrk5nPV8dcSrfmtmFbXvFa/7ciE7ax57RRN1581Vq8LS8Q8yaVQHZYz0topmdP+LRuvloNtYHotbP95OMpBtPA3eDEEI0B+yzahLGCSY1BNfBfNpSEO4F942D5xVcC5mJtG4L9a3Vs1PdE1fe70X678DnXg3poL7kjnUNdsRwyQteGzGBjX+VEXO2aSNQHC7FxBXyRFdujXiKU8aNm3G71974SvAZrj0UXwyIWUaK7HVLpt2CdXRhKIJ0GtSPeEWumQWlGfpFY6MbWisk4kS1MrnVGCTLGkhHNyfkrCIElTqVtgGN8COb+IyGRscClsiabTal53ZPxrJtJZTvdBP4h0b4u86l8uUitSsu24vluCjNIVPLgVro0U5uzz8rEokloaEW0FrCm8pp9gU04nYMz8wqcFCoBb02Yt0K2IY4ar9Jy6vqWKhHAD36ckIrb6fNqBP/a2OAmHTwvu8h6YPgKAesTUG+JxHPbQwVzXpAVgNdVDEc3SB7n6JNeTL0z9CSUBO1KQ7/eCEYh+TPtKPYM7fDbYZxIAmgSKDQDQJzDtnMgDRLFgd2ToXA1ZT85W+Pbx4qjolZWditBh+LzZAY9UugI99qruFULBeHVNJYSXT1WKikpHMtURz99isos1MwskVRM2SeL4cYPO2sSXY0t+Kcs3faGLv7gt8nRGP4vaBq+g+4lN1VP0tSa010zDoIU7lJuq+rlFou+xKXAeZFODWIPJ7DeJETiV+DPGneR9VBIpPtWTpen7EnS8AzdgHEhnEOo6uABCGmbTwjTVDUDrCnJTgxxokJ9uAdla1s26maG6ALy1rwZSUOtLu2higvCWIZ40kz291gQio/6puQdXbkdWnu7t+NPFYpC7RT2ZcKue2i0VGK1IuBQTzCNvGzTUz+bEDtSsrgBtK7ZUarvu+Q/CpndeP0mle+KVtLDQQApR5twZFRYaaUj55uXdgClLdGzEC0LG4sUa8hmwz4B7gLaarW1T0FyOioVLSaS9BdcPfzyqOgEQKgUUYVS2acsqG9HNuEDrtgIbcYFlzd3zu8YVERQRl9oMSg0KSm0FpUa6VIwI/NlL6y+KuwEAJDcrICe2VQNNxeYKsn6yWUoELlyxiujKomhVWH0Pfaae8L0iJS37qGyrN2VbqWy2A4cfXZXXVXndlCKeZgHwNH8yDzZRbBnk3z+CO4fmvH1W5hwSWKNNTZlP+HHCg06sy4SBTlABf06MiYfUqLQNFyOj5o2pV+na5IFOVrXlcqgLkAxYhC5+zYxxwtRc3lSX6DOmosJprmcbpjTQCsjiE7KrD4hKlFAoQoVGc+KWlieCNgtYXpfYSiVu2MQImNulsuF3FSkSJj7g9q8urbuZqrup6g5uqbuVqrul6sLcI6gYzXgnINkrdJDXeZ4L4BOa058Hp0MjILXA/1OPlDrzdjPkz4o99OK/1KferLqWRUu1aFcIssk16B5BxRAHCYit2yFeF0McJSBu3A6xHSqdt3LD7lyu16KdytcYtmox0M4SoDLyzlUAVKN37uFioN0lQGXwnesAqL4NuLkLgYpjY4W6uP531RH8oSRYz2BOcXasCkkpUqNVv2zdlC1q5kqaEVTITXFXndYfSgO/mauWLSSl0Eyn6pe9tRk/EluFe+WujB6VBNF6bUnUAVNSiqK1bjWqsKRBHUljlzMIjHLFn1dNHU5jV8TeuUvF02XRl4anyKJuAPEJefsVUID4I+63XOIYxt2AMvPvguoqM0lUx6tLQBbNoRQyl5yUXDJ56evW3JYn/gxJjn+X6gv0K2YsvEQLjKBLgSRKHoZw+8wO+3y7fHSzcDmETDmf/+Hbz+iFQag4ZcghAihzJasb2bAvJItGvh3RJ/r+s6d1a2+0xiW8zK1XfwAviIpDySLXQRFHk1+MmMEXdIPRriWu9P2w73/z+76qsOzT7e+J0fKHwhaKDG57cMTcHXnJVYLhaToYGsmN9TDWsDzbrkOGWBi0L7wj1cvRPUHFaRHW9r5aYShWjFQIgs20Ww+14AmYnGQNb/2+mvK1h4J5Ee0kBytXHRvAE1Z7u4Iq0J/yR08awpZIVbpmJRmU/9ZSG9iuBL85dVTHkk6up7WjJu5wh89k+zbOv4qTok8Vc9cZweW222UmWjjk3I3ai5cmrN2hcsLuwuPRX+J1cdnrmhe+8yi3u8TvX8WPo3eZ0bWsH5kPKdZ3vwgmg/LXufLXtnxSv08Cj7KzwgThOOrYL5f3VT/5+/p+ElGRd5sTK3iAO2IRr5nQ1a/iOxcpXOU5z7ljags0qMW06J+w6FAiyqK2YVB2aNborTs2Kr8OO8OjnEKWdHta3CnNY7gXp1/q+40bJCRp5f4ResUPUbsWkaleVAp7B4ZkJ+DkGpWgEc2g6D0xY+JN2dIU0FVYYPNIBWhcNzfudZi/5QCE04LWHkhzGMGV/L6S39fy+3qJ56vCh4jnasrfe2QzTatfSurkHkfyBNopfBrxbt/Jv3bkut/RbyOppJ9HBYbGvAJ87V97y6WPn190jZ6h8wPXWl/GNNBXYeoKsxCyo88St3lH9LkGw5lBejXRdwM3kMGUJVd+KYjU9aO8YKcU6bjUSsZ134SEj9+lWum91+Od0ObhPZQq92n0vOOkIIbvGMW/VEGbpXkcP7kudooiYgaxLIsq+tEtXbXMujIkbybn29DrGlBWG8Ssr9ABNCpYwoYzxeazjhG0AHCq3XPYG8FE5OCZtTSmvShq0aGfNgbB3YA9ZR05o/lwCL4dDXM6ZiqFw6uMyKOpM0pX3YT1ntaQfAZGMWxswS9eeMqSgve6TissNBb5WlXJzrfoSX6VHqNoTaaqMcNUlEKuqjFSaTW3tpobW62twORvLN6EM6FOkwbzWWQtD1j/Kyo04D5yvg9V28eLyrB63xGhw/H5qIJt0Nz68ccft5o/gYu0u0tgN+bsoEkKmtDVodJYLd/8Qz7dUdcJVqfVJJxTbsndpr8h47aflRAdmLhjtXIUTMUYFANnqQWW/gAAiEExKWhcqz+f1J+R+jPQXxf6m3Iy+UHRhPrFh9SjR+xtqkEhJTpCR9gWee9LXV6m+kfL/NgwP+6ZH5vmx5b58aP5sW1+/HSUav1MfMFwc5m2oZQq7tuwX9Rf6kPqyZZvjsb7JItOplq+Opc6L9GW0vLVW9I0R9VeVlUqvVFl44ojtym8R598uqc4P6mh674GsAPRuvcbW9oSRHCEmBgoXWuGJtp44mtQUy+b+qAXJ09H2kfFU89L42IwBM9XQjRJkftBOksLS1FqBXndsdW99Gt0U6nvsy50ATw7MpMOVP28l0gXx0bDk3zOVZtPyr3Hf3//7O3rV++CvNlwIVGKmfvm+bv9X94/efosKHE9nY4V/v0Dv55Php5mgBQYTC/6c6MtnRsFZO+9pxewqcgqgR8l0NqwDiDFrQK/hxqnohDPa/9qx44Bl7TcgvvUJnnDflfcEKpO9qeIE1PbDluqB8MMHXixG4o+GGbTcv6dtLDv8jfPFaV5ahI0x4CdblAUatskL2zxyaPhE/2ik1h63/u0rIMrrIV2C6e3ZqPXXsCsYtG4APvPJiLh8QKnoYNrtFK+gFsYxFJRZgGPZ7ORQK3YlmqlFLRqZJsXzh1s+uepycM56y/8XWjecm+e175kahWgJfOqW1plUpMDYGRgv/8OsuqDAEQo75YHR//tTbvnY+z0xtl5f3510B/1iUUej0aV8r902+O9BWLMYuYX00m56nSXeMl2GoKORH9mMT05GWF1ptTd6tiZBwDpoJwWO3IIqB9P4LsPgUErYuOx0UMt9pSmuqDE2F/FZfJxwdX98PTP9DdRSIWP3/ioysY4jTAg90jjNGSob216HPV7DcdLP9W67aETQw8M2Wc6bLUHfqLDGngpOpLBTagrhkn6jRKDxJb1W1TlvuFIaADxBIVmOD66744jLfKhss0BXaYvJu96822WdWBFZFEtyMP9wfYMrgQU/iKMsRR/hxN8KndRAUHtd5gFXYflEst32NxtKBz1Ri5DzA54GAWkN3L0b8fbSNtE7SwZD0bSs9uFV3VDAkxli0q5wbzQnb+UZsP4651VPv7beD9VysfTUQ+hQKqxSqG8Mej2ag6fWhyLWCVWqtXgwHl7KbgwY/MXITnM1tWESTAIq8qJnQ3VLYHDnvYZFqEsttH9eW/6ibilHzKfP7VP+69HMJiNbpR+Q+Esyn3zCpN2aJ3+CU48Xos+j9X1Eq9E4Cks+k7J4imvIFA2nZRBra2qH6FX9L3nXf3EVEuv/6oPL7PwHAIMXcguQ4ZByT8Hq8/7YxwzweqhIPEmmgYeUzMNDu34LOgJ3KvNF6bM95WyWES+G+LeSjSYDeDzNZibeV87NnRtqG24RDRTtKM+Dfr90Wp7CUv3S5ual7+zTkW2Rr/mjRF4H5fGX3dK6hbBfYLf9/zOsMgMA8QJyhsALN3ynIt8N7m9E2eTqLjf0DXf0Z246GWOp3holgt1hnlR9RuK/DC4hCgjTquUT/BQKsdY+D0XCov4dATxcN71v7BALj1xw6W94BSjLsXUnWQOE1ssb+/XAO9n+hC8b/PS+4VZT4bjis8IX22mR/22THUlOnSr7dMEMeu6ybFwkOkRcPTfOoYuhK6n+X3yzSus9MXldXxHUwYcxIpzYnacJx9aYctoY8/CDZMKFqH4T7qHwmyKtB6FDdS7VFaYjWNcVcJHrlwK1tZNXWrLVlwXpFiVaWYU9qDHMFUooID5yiiq3/VE/ItswetvqGTkKxIxJeeQ8mV7gvjaOe92Nl8CSbsP6flJNVLGZh/EOpNc9JxwgrzTJ1g8PC2gdizoxBIkvq68OOMh20G4uXq+a7pyjBl8GiH2RhxugYhcWAw5G8EmC8gSqcFSX7D1Vt9bNa2/5WcqbhH1d5UyljGU9crkPSioTWlmSRyPuA0a6eWGZsKyQVfYm0xA8cP0NoyAL8QCIjuzi/SILCoMTQJElf7H/13CV8A4k+9eX/wVlUv/8b//H/h3rWTSdmwR2A5ICYDQBZgi+R9saztxa7LpyUJDf52nE67qkI6efnn3kp74PzwYGq8ao5N69om+eK5GcMXTQbC8E3llQ78fkw//4A/uDncfZDAogafwftatYMT0ES4pQQNu29BMIEDhentGmDjaoIOsFN9OuaVXNrD+6ofPAn8v8LB63+Z5sJPTH+EJR4fUhU+XK/bYa+VGl/BAd+J+xPtLkIPE+jsThOVpnIj7JY8ePEldKL4S40n+BK3nXWY8kYBKg8xehfRWmS3kc5CJWUg0NkY/OUm+WKCJUGdbAT16kmBE9Ibjcb8nkZYAtwARCZLCaEVhSgWJuu3x0rWfMIuTp7JeuwBJ6XBc6sJMMDrlJvd3OtPSWOvLnnx31Gj0o++rHn9ab09eGdFTRku0km+Z+1HUTHHJRe+k5iVifjwd9eX7JOBhcCPB6TqyygrJlUcEUI7OgEwgcIn3ICfD3O58fpi2tTNKJmEI1rXSvSpTpNNRWnioHVoKJ1b6YFkFelljhYqYmfk1TJsiFmYpWrCbAoY6OhrZcl9ZliVctVcwKdQkvjJpcO6u07ozv5xa35qKHmdLmtQDzR/99dXzd+8PwgbfiGcgSP8h/BfK+rDinFMq35QSaQyEd8U6p9S+KUWdcEbHTOJfVMpFl9pMArgpm5hdpVpIifCMX7PQwRbgQnyGf2ehly0jWivxGEXnTrOgflMLRT6NFeIaES9cSUUb3/jkEf7r7PIAPpko/G8j9Iv6qPG9+Cu4sZvy6+nx8W90+Ai3WTcpCmIlsWoYZ1TwBT1DvGnL4+bx47091WkrSy/yZBg4YM2uYoevJmpfyse/787c65NGh1oxoMoCSl2kr2OjU6+A/pCITyM3i9V4TULtDY7IS/nG29Lcu4ZS82jzh4HrkUBAKAQTRITTeS9GAcxqaK2ESAfQzIEUkUuoyMFkbDwVae3cJPSsBOg0Z1Hb/qQNajFthaos0eMvtW7HI1gT8BXARZu6NRO/ntfV+P2o200o8llFrQOhuD3BCdQxcNqhgSH/jqqxGZPU2FX2s6ZbnMWneksdICYpTmylUPfjC/Q+aoFWC63OdqTHxT5Bv3TJupqrjFtt2ugMw+vsQ6TB2u0CEei9b3R61AoKmHj2Vflo9xkYUXgDvVIqwoELiJB3h++1LCrEu6UtrESQ3gVDZV4J6ob1bI9ruj9LPAzi7fyyPUsbcKfUPMItp5U9FBDll0flw622aRw/c+/2zjSFRd0kFeDPvKpCZ5ra9caFJ51YisN3O+Mpo0e4NU2hMKlK9LSsMqlMmueu5EtXTxN31JmxfP5at7r5vvTkJRA4jS1ilyXwMLPO3Esj9WhQDmATLYcv99D/VYCS/Rgql6Qljc/eckneR2Xz9FWLwnT7JjFZHCYz9BtEJdu3a73eNY/WklC9rEtfkWpsNrV7rhOvTRLqMEm9d9EDLqMKg5X0LOIxDR0ZKeIwalbNfabil5KmGkQ14Ez67xnOp3F7GV3iNqQTnUYzHJ/y633YoZ5o56rlZ9Rjr1QTFVJXLguMadICF4bOJgmzDtsh+X0lGtbN7XVj//LmeezeEj4/5GVHPpP6iERnKrFqijZk8RqLeXuS4YBzG3+YY/tjur7/zE75nlt7/ZPqB/fOlJU4obqOcVThKfBU2AN+Shdq7BCLymHWj9xP4AdNPzXev+8KsfSzgaRA3g90B2P2XeBhccSssdLyWai3DH80phej4KNhBKYuqpeummNkqHQn4/S+7ZVvvX93ISNSBQzX0ApEIj/hLPnk6cvX718+fnNw2EPJv2ISxB2dTW5QIucAKe8wRT7ELdvScSzjJ3+kWPnNGo5gyRkOrSMvwwJK/h0L1Cu6f48odBxPBX9w2vhUxzPmH3zG+GVUgbIXnV5BJr4EJqOU3xe/2yQJKoG/VgUpx3MO4uF8amePFyLFi3MI8VX74rlwxevNKPlxVN6PSDdpX+S3IxLv+76uZaC0kWpfxOwZoF7VqmZIoYgWa7wf0ko37xESNaRDd+6wbHvxHtzW9ig4+hrmQ22UIDWq4fB9ZrwcDzcDxpbBwNn1p4er68H3ckxDco3ZmQsD3tyyQJ5mUKI/utkHXqPVQPhZtLq3t5vaBqq51FaQYd6PXZpHbbiu0YcONwC2agafwJPppM5dw7s4o5z/pFH6XRCk84sjG6XXP26fj0Sp7likbDxCpRcgxi9l22ULCQDfH88WV/DBsxiOcBDhYHkdXjrmwwsME3Qcgo+hFJzdfhfZ179Ad/s9wbMSPF26SJaf2sv8xUa43pUle7Oq9BNYPNiPTHErkjugZKeGfXjk0I19k2urB69S0nzaVPSJfnNn0x1wf97vDuBiq326OO+DMINbot4QOpBzzNf5cR/i/xH6gQJg7Vst7ZH0Tb3s1otDmNlO2KZrHrKsatrdAVtzLl8h+RgeUTjjn3LZ+45KfuhmhcfKgxx0UIPUStk+PIOl5vOpeJRQN7EQOr8Pe2IYdW9Dl9U3N28Z8NAXcCG0j8cfA9c91BC+80Qvtv0bECmhAjgn0ohOdrQmsdUnP8CP8o0S2NwGwy3iQXcwHy4W9eN//vd5XX+UXqB2/Q1iHOAcvehjPeswRm2g7BxQ8LvVKL0bgsYano/5CauHqmBo1GzefdG6+2Ljjh85RACB9/PhgVa9oUc3UNFKy8QGDQSJW2fZkvfMtfHQqGliyGVNG588LK+XtUznXaUs5xU3IeheBXn3w1GBk+Nh5KdhiTzWMHPcbewJw6AyI5ItyFWxrnMRzn9X/LgwNR+VChz1isDDKqU797rsU8p9btyaTHNO5utmr8KvB14J5EABRT9dLDRZMPPoWXXJVLgKtzQU4Z1Q+vZ1gjpWbpTU4g6dvM6tbeQfGu+UX+DXviJ9ohJTuabHYR4bVXsYO4sJn43Q177AeewNM3I+e8HUPbDIyZWn76+i8h5CcWfrd4QMm9SftecofkJiE7fSJZBlv/S78p5ep43QMfLhVTIgKvuT5wvfdR1DWZxwfJ6LJ98YwVk+fF5l35bL8XZVBNVCSY7ZurhXG1Jq9mL6CdwBPBIrKdf6ujQFprnS0e70TkK0/7HAVafuLgM124+r7m2g4aobKiH35TYKZddaMs1MnawUVt1uU0LiWDtW7TTi9BeysGW7Pv5u83H/m/n0JIf781jOoTGF3x27T/C42WKG+WefE3ti/T2cHPfnL+VLXjP6dsidEAiAwakqqwuVcpGvRIqa+SRFfFaTsHzkBtK5DxJ8qD8VQYr7edm9MopVcCUmhtgSVFzWF07VPlMIqHNJH/UNcSKh5rYqs9QVxwvBjkTABQIqjaeTqbmKuk65oOpxOgIysd/uvQTzUPF2gwtF+FnmUlHblWom3m49Hi8qKlUefbzP9c0Yxcnhfj4474h2h9nzH0Rfw56Cmw+BgraNFtwbXlgc3z+rk8bx+FoTIsL8ZWwwvn0dxGBoi+B7lAqmkgVGX35ddPRdcdc7HbgkdnOwF2Z9zORjmeIy2XnHlNKTV41Qgf6zbBBzgrDqL+F+kbtyDFZaz7SjCrot45iI+gQ9Kv1bHsT0tLz7H//l/9SV/i1AWm7672L+3SemTfb8o3B99RbO2CH5caPq6Z5858MyrKtqeKkWsVXetCfQjA05TeTg1G5XK/u+IhyOPVrfJHQ4RDUnUjArZOfofMUUazjjhqKuvxuOEVanEnB/FpIG/o4TVzmEKpkapZbzWmYSY9ToOgyGvR5dbudZSRN5SDwRPsf0UyXG2n4jrjfES4s81h71j4UZ0cCAGJBx+sm3JoOHjYBFwcIPxAnoSLz84RaC3VPvyqEtxz5gWUbD2lrn/yUso6aLl1ZFoD8cqRp3S1LeY0arlowbGxEdVqQui1ZvBtiu8vkXfN6MiwOopeAETdLPq6aAvCKqzF90GRRu8i/8FcgthdAJ4DjjdeHF2rpZgiOBH4GOwgRBZh2jctYQOyeFmeQo5c80bnv06cHD9UdlHO+dcrvbxXPO3CwYp0VFy0jyYXdaysZGIiHIudcfLcZEz6onwx7CTYGVMWzXRSBjct7xyMEF5LDNRxQ6Tw0nzfDHSwv0Sese/t8EwQO7pe8i4IF1g8OzkNvapNY/8SH8sNyyCSMIvPEQ5fwAkTMGPaNjMeTcVmlr1GxBivqyuV3aerEFHr1EjEcfHM3/xUjoQNjw1qeJ4sDgOnQsAfCi23BuDB7A8+b2q0P1eSQcR5WjWKXiVV/+srrkwAMl5R8v8NOpZCtcQV0lzRAjuy9rSIqvuyR0tp/cQ7QtcnEF5jumm2o1zYv2UcWiL1RTg38B6TMsCcipZxL/6iQGX3rIjIbCsSZds1Ybmg3l1IsV8POJvBoAGxHI+/3er/ItFgOZRETkH9wNp+NB2b11fgHC6M/9CDhGWXc6mZCVYJBJdxZRwWyIhaB4KNcd9qHiaaORd3zPwcqic+VVl53+SiwcS+roAKn264psqsTgeJjYXXXrBtM46M3fCKsPjyoZrmalYLrkd42GlBeawdzAFn8v6hHCBmJ5OD0wP7MrvDvHR9DQHUEiXNmbTiHnnrjLDE2Bmsi9AEwPjK4RSTwBj4F/ag8X7/qjssdxO+jPIfIsPXtzIG9b/8moZzubX6jJpm/Tt0pTj92TilijEc6bPADDyLrcD6o415kzhok7meNtx7nzsj614YOfmW0yxqLMTrsneXMl2pQc76gpDRrbm2ezTPE4P1t//VqWhhc2JlpsxYcT4oz68ah/WXZ+/RNbgHjS7AP5M1LbIVPef81g7H4w6Xocj8zQdtQwvCAC0ZJ9OHj7WylwrRYMqXrD5fkQeIBLDUzQp1vZJ9P6q+miDgVKSIjBZkP3Ts6hn/mdszXJBnttsheXEUR37kDhlEXBephUfTRnUxVuk88X066bfdPIE9wFuX36zstELeTP+3IWKuXPPCk3fEwqoAcBP9IviOPilWPjST95K3fE6WabWYRHlU6bV//TDNdMn9LUXqly8O7t8/13L/4OU7PRFW6G9kjCeN2Fkh1sr6h3N+nzWE0gvUXewf7L0rGg6TvVIC6Vhk4Jkaz5QPFL+BOQRu6wo2/7on+bW3YLhIFluadLO3YrOO9mqkywNAD5En5IEvNhmhfMrAYkUNG7+NmpQkLG4kqN+fqjnoQ1rtpT6tKcYWqUQdGmS3qDCweuQUBK1UrfmhopdIL8ETRdfgZlzbf4bw//vSgfOTaUYW4M+AKg0bh0XNxOUqhxT73hKwiTmHZTOCuSgkgXveOuZQIXxots3jecdHVGV9SMeKrQ4o4kbAkrm5QdlwiYKNbcjd7egzqHQVoMO3OkyMAM0o1//GNIalASH3RMccGBmhOLsrObvzh609Gx1ZgjajYYLq1skdthXJwOc7g2zk3ghxwKNIWqN3+Rt2O9HILfH+dgU10bNSGuh54dncrUy4rRxdTJdAisoFM/xEe9VRdOyT78DkHfuPRMDixiaszFfsG/3K6yNypMNK9H9eFLxP0bniE13mdXnhM8XSHfb0MRoMCN5qkwqZctJMlOtwGQv7G4CwIEGPdGQc/ZHYh3FZcf8lzvL+23V+32/qnrs6uuydnVfCq3JMrX1cdOyWROri5tnvzeUb9JuokdcRLPp7uIq2o2YABVXiGW9sMgf0Xc24JBJqgBIfbiPfOCRDA5sXDUksVbpsRnP4kNXBhsFvp9pb/C+gX2OusUcp2AITQfQkURBB7MxAfiOnj+z/9OHToCrr85n5wuWPIPYDJoQJtfreAWyf5dNG31IGX6ztR7gHv+bBGEQsyeja7i0lNa9+oHhJfcXlAfhAxQtOADOe4p5jB2v/wkaXjce7lukl6uqxQeJ5soHyr9LWfJZqivkIxG8f7JetPW5Yeq+wQ39etTk6G+XM7b/tjPwqfK42w+mS5Mnv5Uee+oZjW0efoz7s/bru0NfuoR26SXOuXt9JMrht8qda/dE4m4mi9+ePPQDOahmZiHZsubh2ZLz+3MS56Z1Lfdlutly/ap5fWp5bXdCtpuJXBYxZzvCYM082mHb8rDmubDvWFitNIZa/zQ4ZDfjzWE8nHK2Ka9eCa6CEXKMlah5pWKFh33y3s8eSjJvqUsBQlOTGl/uIAq8SQ295FRPQxHWE4UanmFWqlCM+ADFaiVUKgMoEcXm8paggBB3jZrvl7RTKMUQxHkjR+GE7dxQT3m2uJv6cguvXpuWQwnJzZB7p9Mp716n3uzppdgArVqtQhOqxIoz2CwHaOkIcoZGr1VAIsYLYMeDUyCJtBioGjyZEZMBrL4tA8RRfmXYX++U66/mf/zvx4PL+9UbdderoeY97hXH68rFTQ7XMot2pNuJGDWCCZXPVuvk0+WgJGQUhsg4f2hN53P37Tr6Ug+Sy5ajFZLcerJZrfMsfYCs7RQCgaBWDDBldSCufUoIo8+q3bDcwfoDofXOBRJuqNzyCAqhTc9ttl4XUlJfWrh/tIxooYl5cPx+hIslPL5EZFwwvOg6vbZz/7tCHYrFDD7wfWpf9NP7ac2eXP8L3GBxupUB005MnJivJXnHZN7XanipLjpjjJ+W5Xc9VFcM/UoK6kb5Ssq4VL50lo6MMdBM2c0ZM5DymaAT9c3hQ8Y8LEEudQVcgGFDc/k2yll+JmwDMGCXYPlBjSlBa5fzNzieYaGmvMlZQd9bfcJ6hnt+GrRf/mQrwdywKhWT2cr1dKEwmpdCwuv0kTC53rxbARrWjwoiBhWHEMEMLaEWVhGZoRuSA6GO0Y8kQiteaD44UI+4pqfQEYC7qMCpfUvDmbgZDL8XxhMQNdnpnWq36Sw5S8fcmZBcvuCPfW+Rysz4fj5TUCc/QQZYTF/b3qvIyGI06MRVrUfgVDfzzaPCpXNXNMHs54rUhPedzU3gjuJMaSDZAlnnfAQVK4NK/qFsccJ0sgYWF/X3BSbuiOf4NCG/prkBrswcPDrQWljU4RWqVmEfmtBEAv3y6HB+P5d6BtXLoP8JSxs+fAO8KFFfIM8Y9sSJj5pAk/MfCbV37bxZqO7NdAcn/rDf/5fuBbkRgB7DmRJ+WN/cb0o36l6Db9s5gmQpvQ7pIik8/zMdV6CWL4TDxj04tHZF9ZN/D63zvbG9sFWtdX+/Z1Xyu5UU3Si/Uea4qAjmKQoifthg2QHecuUg/XxfDxzDQOSSvCXQt4rOeQhNR6FzPTcxeOqh+vIyvdtnj/f7Px93yGSosiaOTaPvrxju9NmAboy5+Vs8RTOw5WbtmZKHwzrTW1sn3TBOXhKFzSmeopaKwXslhg33dqUYvREu4sEuVGJcV1JIbal/TFLLa/55X3xKFO4eRp3yreAtlTw8gH6uikADRHkZBnkFXt4Mi0AEhOpzTJDQOc5lDf5Nw28tP/zvwDFT/75X7uDjIbfwm6pzIlBYFIwPGlTFFwrPT6Hpj+1abgRQYF0+sPSX9vnx3d/689P8Vf01oFtHp9SSjopvYWlQL+aI0Rb6u2m6DcxScGLshrQpM1WktxrLaVJyRD4impgGRTXWkKRfnEtQ5G2qqH7M3XaW8nT3ipe4ZZ9auntYV/n74eZPVGyZ7CFtBC4cBvehBaE2n2UWikxq8AH1koRDh4/GreWSKfiuTAAimdeiTKlVNWHFE5CWSvr6T5Y5CcV/n2h9Jpy0iEiv+Utx+Sck10Uk3R0qlNAsKEN+2SQJ8IPTiJztnh23h/FYZj1AJ4JF12PQPQ8PC0cQmstkaDAEt4nrW9S3OGY82EceTnOh3f00pyIVbkNyxkKsT5BJZb8J7lVet96MvziR3nI00i+bPVGWPKCXeXB6qAkX6Y5xJREaA5IEnGtgqaCftwGYslhNXCWHiofWiQK4CLPqSWzbyTtmnG5mLuFlxKO1co82swt5jjXi1E/FKAv5sJhz3ciUGBQJZMq4QKXxvNKxMbPHvqvTHfuqgTJV5q7B/sR0HfsUxoqc8LCrzsfk0WnnY9skD9PhpSMJ9im/cu83auqqkJ06N9GIUZisYit5lRUqnR+1bON9XrVSkxh/9KxrpZhSFuuGsJL4+f+5WEsap6LWIIdhA5Z9jIzbGCtOOhl1D1tTatDyEhrP/30k98lQtwt1TfW183WUQCiCxUZL6ABmNo+KTWYqE44PtUk35iaIp4r7fny+s76ehGIAq0aeVERIOXX655EWwTZMRN0+UDio42icNKQKOkJQq3p4/KFT9SoBk1EO+A//rf/p2Qfi1Y84DN6A7Hl0uMdafM8n9RFDYYRfohfeCufZ2KIM4N4UVQdMr6Jf++3Z9h0d6nbwe/9l4EdEMgMVcfqnAwnApjCnlBrwnA+jEIK+OWwBfHkLZ9UU68ncVElfdeJnpUULzZpvYBMUj0TPbFhL6XIYgvlRNiDntFLy/X/0RcpYQQwrEJG5DyYY8kOBr08pTrohRoNSEgpL5jaaha61HHVtZ3bwrKyr0Ma+DNySC7g56Zex1GpKn0z5mxtuhzqm0mW/iZlUw19TSTXLcIaWfb7bPIiv71/f/MqPOdSMKne4ZrQ5E24e8qvXylH/q+fPUuDDCcmBqnHB2SBJv0RwwtKtVwoQ1kytpevn6w6tmgo9VUH4NUTahpaYeVlY2HL3mD8zZNQfKnkDp45jUrrxS71o5yOzHpCQ2ZdqIHKN6jq5FTpQLVC+Xgxvyr99c1zhLkr8TFgUMMp2Ka5McXcVO0jSFiqvpgcHM6X38IlrWg2qb7fzNeOfabYZmKeuLBB2LowekyBiIGK/KonWg/3QlwrylXVLMtFXgoUdvXieuUXj189efqk7LDtKQaXm1JbKVYPln3sazK3vlB7TfQXW5EKm3ZNtfgKWOqxGMGj3nPrTTetU6ZvMtmeg1aEdlHzbLFKzbNFvuag5b8EvMdpUBlTRhegeIb6dXwSCCWwBwWXj6Bd61nKSfdWaeRs4Tdi6gR0FrV/QIScccND8CZ8dtOar/oNE0m4o/jX0q+T84yWBU8nF8P5dEKjopKYLoKQ6Z/jtTIqvT0f9Uv/8hMY59MSccSVRKL5mW4r6q0fN/7Hf9sPNFtFo8w/IyGhIdgHpG/2ekbDJToJzHP8tAWL2/G+niPJxRuPG8gAdgSW4OgsaR4Kw6d9FfJSuQbSmYhRh4Mroc0fWsc9S3rJ3ri+nE9GAnflvujh6S+8NECY455b2qSolnueCiYnr1cffHd+PnSjvQVlNjf5BFm9Kwr4yn25WMA72jLwMf+YFVaGDg7UpSiur758rFIA/05iKg0fx9FQpifTli881CkPStubK+x4Kbnh6/qKGOB1K28nMG1VqZUbcTFNJ4Dq3sH+O+6JScYbsgUKEqnKy1kn82tRwLm5udLiR50yAOA85L/tF3buZI4HVtQzSROdpU37JpE0BENo/LhpiBpdDCHMN6urbR/vamHlqhXKY/5+LuxiB8r9iwG9M6yIC9SEvHpdet0qBIrTJUPcvH1bvn38pBT0HXWrvj5B0qEAiUTB7oLGU6+trsf6SDHpnfa7B0f8k8buCHCTaKeIIuUQx0a4OR6/+P3x3w/kWUcDiZ5MIR3yS6gFbSxPhxN757yD4CZ+RNt4+HmmbkDWFbdw9LqGIzYOLxc2oLyKhtwiMbIyEV3tR85XmvXj5T3vna8kj8qNMnbSJEwYEkF1zUwugyNYvT7VI+O6PqSQZrPBb6L9yEL4EMt9+T2fHg8tamYK2jynaErRqt6584r/QLOAu37xao6a7Y4PVNgI3wlf3umen2tDCMSJuTmecyu8THmR8KvWrF2cz/oOetm5fCYPKHFfXAP1c5XwKHG6T9M4stj4lx5QSApJlWpamT32myqTkQtUL8Fd7tB9Q3EU87N029q7RLp1Bd7UBFrRA/DRsCGFz5zbKUZgt8mcCK0bCkPrlvV8yN4WGBgbWvMmWCkxa305Fb/VFbFw51lMzLLiGO5JjJ9L4WE/lxTllLUyViMOOZ+dS2UxONaRby0M/Jal1dVw9Bsc0moeNQSqrlLz99qf7VWDCFNT1bbnj6KVHls/IurXMs8XcOlSH1/UP8HpVWjdrTLKoQ23Lj1KJ2P+6dOBiyUkfoYfkb7Au4rLt9md8yuPvHHOMbo9aMQnfWMUuNjRA6/6fnGiPg6tiwwzkznvF4laWFW7UHRNoraGuBmzlWmAVOB+glDkkilyQBEafdv3F7wvC/bMv5kdYkVTa9Kpv3roFl1r//p0H6p+CouHnlX+WlHJ4lrl7sA4VvHefvZa4tX5WIyu9T1yqO6qI4CkwmqY2IB601SUEHZ8H4lELdpFENUUlHFStZRLytEErgPLFXuUt/bwpvPMmwzhIMdSefb9Ms8GVGiaCi3xTvtec8ZqYf6B3sjKaE05QVBrW2AflOibHYjyWrQoMubj+clbOkKMnPUVV03/lKsQel/nV8nSSNeF8SsQVYX+izxPbSnfQ/nAN8pxkvLQHfrDdGUeL36Bg0VRC2BxRfvEEo6cM396u8Rr3lMBhHc+mQ6ZszFny90ivELosbQaRFREDc5IUQVFVjtFvKMcPnY8OGNNw5hK5gA8ul3VXhfN6Z7nQ6iZBux8PfoKRX5yFY13o0Rt8jG87Qx0cyBhlQMARa8ZixyH9KBFGW50GlNqUQXXke+ECdvGXiC+O6IIt0JwsRvok+ZwuOhA+H6XkFZ4u6QjamXKv4lwJh+V41tjefODnvKYpPcKXV6pRb1J+FoKPRrRp5Fs+MSdQm0RuVJYIOnSKHJqlLKMdexwYmK4o5JQR7MBJfIzWNDMod6BCN0dupLdeKKcd5d+QfSk0utXsDdHNNFJSfOL6IG2RMZXaQrOVwns39Kr1+9gGxOop4nGWsov922+tz3v2mln28bWRF8aSWaW5fIp0yT0S6J5yKhVqZSb0x+3tt2FkqukPSITm79rd9S1FhmEWmaNa18CS7r+URnBdJ3KtIlW1J3qrZhdDxaMHERpx1S+Yw0YzsNtzAtqFvnWw8rPIyeRGdaDSt8LdYYsaIMufu13ff+wuMGR8aq/SBk9s76OlFNes8EBhPxAlqZQPuQBhWIqH4ovQnRCKRE++mDewAlI3g0hBgDb2l+mCv/pjnip1Zu7g5jJjuy355MsNTrWRAD3TPubvVtSSQjAguBkKjHwX9i/yF++rNCXqNG8gN2Xdwlb+kCtjXaNBWDO6H9LPTEY/lTvzy8jbvoN8ZCkAuieYu8nCBzoSw816gPmK9mKSkOsXM7RPIG5vsWysqhAsKhKf03tf/xjvbpLX1D+yu746yoPh1zxNRSym8nL9FxPKQ/C1RRvCNIm8tjJM838UzDtJugjef+DKy9L5L68JdJaBPuT/CnQLrkI2fp0jnhZCp5eV68gNwS/4mW+/NplvlScjPzaXnIZ6YXx0nfC+J+Nz9DLlBNGFpYdETkYVanOv6i/JZaz0S8b2jiW6l7e5ZpaSyFEVhl7jkZX7lqKKXS7RYj8e6W90Xl/hiVc+PtkOk/4F+HVNZNKr+f9zDCkXEq4XzrLdgvhF+yWzkxvFK8Mm+IXN8c04dr0wiHxqYmjmmMIxGtT/pZX+LQxsU9wNfdMIc1zoVmELlzqRbSxwoilN9Gay6KFyEThCtlKVZ9+ne4FC/3BuU9rZ1eTrnOiluHC3B/34CsRplHCRTIXfRwQnXoC4eTygmpT/bUEjjT8bpfvtmfDu2QR3wU4rJN7skHNYDDtYYxvXh+8K7uHyEBcimU7uPDLeivUGb68TM0z+EkbdoVcuvsxg48JqNH+rc4gKPV38DQ3QZkF//rx6DvT3tVO6X85eP2KEWqwn4bHVxVoB0Ii1GAU9pNJhd4pewzMLqNV17196dwEooE5Y25Sq4tvuHvrTR0AG6TJ4GewMwIvTX442YJgnj07X/MGBwQb4C756xUVeLzCfgTOmqE/eSoxRKfQP6hUhDyr4JqEO3mhU3qNcQa35FqnDclE9LnG/dqqhq6AtV949hez6Wj0ynmlvClJ52zzXgs2rg1tq1hN3GnqMNY1SVGs7HX1sb+Yj7wg19EWtO0GTkRV1JW1NQ1MExOMLMbGwC6o2IY9gaBpTWaNG9a2Dx4uqHlx42cGdpPrXODij3vrC1Y8JjyjdbBqxxLOG1scTO7H7JJoKE/Fal+0kMy8UBWJzsGjQpVQ9c0bAWEH2jGs+E4rupKHRPpcz50Oda/nqFs0PzglW1rh1TWZRwRTFYvzc3CcC44qgIOcFwYWnMcAd5dd6EutfM2Ag4DY4HFtm5Hpr/urYiBxBMm7ApCCU8WNRfVkvbHiALh/6rn3TvFiQA/LXNCnPL5QR1ksZjn2dg5DfEHPj9vD0b5cpeueYmOy01HI9O/8GO/KoWYvxgJf3I+1NV8H2HqIzDt7i7w/xuULXUFSHOtVKXC/SJenw6wbjzJ4IqqBCrNt5O1tH9nowxSshzt7Stsd+zaB7fxAN0tnTjuUyPywycqVMM4u7YHJwjKLvFvaYOq6pG5bt7tLEaSPqT1coPEvxDeZIxNABT7lawzsAF6j35kgCc/4HMSel0zuJcR+mYt5InS24YRA8IpyYfIME5B16ZNRxwkwEH6ergBDTtxxpqxCCnduvilhdd7XF7lpcZ+RQVdqdJQxGAOovvfHGa056W6PhAf9AK3WI7/ldyqk9a3tei5hvzFitsQEo6NZFTeMSYb967r1O0i7lZeRhYMFJFG4ylzKnoOP1N5rSmPvqF/3vRkmnn7PZKJpVe4RZ1psGMpBLA/dZt5LjpCFqrKvF6RTsKCeYBmvfAbrRdY7USLIaNLxudQfJVaTpai8zBWlGDwXAJAx228UJeQv+PR0td2tblK5E8XlE34+p5YybGrP+0HgDp8Y8dFFNI8owZWWcnbmVkb+Ae1nB2Q6lR/Naf8KTELOfV+dGzHLaZwyli0341MGTS1Xo1mROahEZ2Sfvj4fY25unzXzWFH+Qd+3WUkg2UNzdt6fX0HCKu7eHo/waDxUwTPHvSM0YCIEdQits3J7HRtCE3CqKzZJXtg3tFlmfb6hqKwDUmCn5HrBLMzhrR35l/G0AyvpkvYf/hV9EYauaxh88BVa5c48+ZZGX2RUtfbaHWUrNIuwpAwK9NUNu+ABiBrEUMHesrfHVR8FitFPtspVmANaHmbTcgCrPX7LnD8F2B8F57UIjoR21Z8M7to4pXmw6PB5QF+fL74dKvwRrftQSYG9awuJtxq21G8NjTC9OKmJa2HRdh5Ac80V3SITD/uR/hlOTke4mTsI8QRnAnM6JKj8AlqV6nGI7oS3Ld460mXq4pBh2R5BgDFnDL3vTH+fvX7x5P1fn/6dV4bB1ccQH2XvL5pCvhr2a7v3jMlU+gkeZ5pLJTwN0bup+A2RLKDmS8W0o2wHPt8oI4LPN957zkZYlcQb1/ixbth2onLbYaOgqqfwHCv7eI458aLJvVBijj1SrBZoW4jBmBQJmquUd7Iu5GmgeBvdQc93iXgH3ykSGqvt09Bdaoz2NRlVMcEUNByUbfA1Lj6kVI7LCK3J0eE6Ur38MHCyC7dAghG7p0SZYiZ7qB806MdK/rf/72Mw+MlkKOZjM4y3Sj+Vtvi/+paNyfBvgVbagBsEE45FGI566MRh0zMnQHZsAUidqiXLQEane5SxcDjdXREa2+cxGpZp7O2z+QrLh5X9XPamMBMLkFZGidvwCgZ8qQWPCOW1k4DfzJ2bxyzcNULg3rkzndhOFWye/uVMhKGCjEQRmBJPoYdJwns+BHhID3GqjsRsdGrf3oooNLigFnNCpV7EZJyKKNhSbkp4W/hKdkvu+lCNBy88ET3y6tLj4o04gkH1TkRwyhyg4gmRlSu8Q/r+Mik6VSkRozU8CzOLE3bgdKbSMOe8WhtOZueLWiaIqMaIKRGjQ28F4KHbuh4EMrTEL6MfgVJaegH2Y1TKWF9FAzjUsWDG0yO+W2R5O2GvTTRt+nayuJiJOnsJfaW7m6evKJQrXRZdqyrYccfMwdJwwsldp+bLnr4XXkjbi3h2yNxfEnLKxebmNdtNhDTXgb1dZG8jZ7L+XvMDcPGgVwq3a/XPL0LF8/TgHcHkxbNchYY2XfFC4lL7vRoC1AEvvxLgmgfQBuX8E7bzoYk4V7iPgw65ncyIesEZM4EQv6hT81U7NU/Gi5dwinqN50HXPPFjwYy6eK6hGcOJLB6NzOMR8n09ftzrfSEdPdGOuReiNB1xHrSAaDF+0j+me+rxxN/QTW9D39tordsNLeBeDi0fQ+Dc2wwtK9piKOLCmykRP2YUGQ2olAyGxwsI6YY9iY7pvG/c1L//vLa2oF3AzQdGOBpDijCBriKOzY7npQObEt39QYX9crFj2xd9HfQN7SheXjh0zdMJ48PFM01Frs0vnOk/dcBl9oDbRWk+lVPD37x99EtG6YLQ/WkHWaKTFR9l1zk3SdqnjMS9YzwzYZv7NxYghogzOZguDJgKnsRyuycX7CLC3m53W3Bue6+7VyZz1VM50pf6z4E53oU8hpvbVROnW/WXglEv2th3qXElrwjMx3Oy29Cnil+lppzVsIjH3rup8l9Q+F147Vjs4hdl5vw7gJLF7nf/L2ETrYnxvgIA'

_DECK_UI_EMBED_CACHE = None

def _load_deck_html():
    global _DECK_UI_EMBED_CACHE
    # Dev sibling file wins during local development; deployed 1-file app uses embedded gzip/zlib+b64 blob (cached)
    try:
        sib = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "deck-ui.html")
        if os.path.isfile(sib):
            with open(sib, "rb") as f:
                return f.read()
    except Exception:
        pass
    if _DECK_UI_EMBED_CACHE is not None:
        return _DECK_UI_EMBED_CACHE
    if _DECK_UI_B64:
        try:
            _DECK_UI_EMBED_CACHE = zlib.decompress(base64.b64decode(_DECK_UI_B64), zlib.MAX_WBITS | 32)
            return _DECK_UI_EMBED_CACHE
        except Exception:
            pass
    return b"<!doctype html><title>CargoDeck Flight-Deck</title><body style='background:#0c0e13;color:#eef1f6;font-family:sans-serif;padding:24px'>CargoDeck Flight-Deck UI unavailable.</body>"

_DECK_FONTS_ALLOW = {
    "inter-400.woff2", "inter-500.woff2", "inter-600.woff2", "inter-700.woff2",
    "jbmono-400.woff2", "jbmono-600.woff2",
}

_DECK_MANIFEST = json.dumps({
    "name": "Cargo Deck Flight Deck",
    "short_name": "CargoDeck",
    "start_url": "/",
    "scope": "/",
    "display": "fullscreen",
    "display_override": ["fullscreen", "standalone"],
    "orientation": "any",
    "background_color": "#070708",
    "theme_color": "#070708",
    "icons": [{"src": "/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any maskable"}],
}).encode("utf-8")

_DECK_ICON_SVG = (
    b'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" fill="none">'
    b'<rect width="64" height="64" rx="14" fill="#101012"/>'
    b'<rect x="10" y="10" width="19" height="19" rx="4" fill="#f3f3f4"/>'
    b'<rect x="35" y="10" width="19" height="19" rx="4" fill="#e2a84b"/>'
    b'<rect x="10" y="35" width="19" height="19" rx="4" fill="#f3f3f4"/>'
    b'<rect x="36.5" y="36.5" width="16" height="16" rx="3.5" stroke="#f3f3f4" stroke-opacity=".38" stroke-width="3"/>'
    b'</svg>'
)


def _load_deck_font(fname):
    if fname not in _DECK_FONTS_ALLOW:
        return None
    here = os.path.dirname(os.path.abspath(__file__))
    for rel in (os.path.join("fonts", fname), os.path.join("..", "fonts", fname), os.path.join("..", "..", "cargodeck-repo", "fonts", fname)):
        fp = os.path.normpath(os.path.join(here, rel))
        if os.path.isfile(fp):
            try:
                with open(fp, "rb") as f:
                    return f.read()
            except Exception:
                pass
    return None


class DeckServer:
    """Opt-in local HTTP server for Phone / iPad / 2nd-Monitor Flight-Deck (127.0.0.1 default, LAN opt-in, ephemeral token)."""
    def __init__(self, get_state_fn, on_cmd_fn):
        self._get_state = get_state_fn
        self._on_cmd = on_cmd_fn
        self._srv = None
        self._thread = None
        self.token = ""
        self.url = ""
        self.running = False
        self._bind = ""
        self._port = 0

    def start(self, lan=False, port=29430):
        bind = "0.0.0.0" if lan else "127.0.0.1"
        try:
            port = max(1024, min(65535, int(port or 29430)))
        except (ValueError, TypeError):
            port = 29430
        if self.running and self._bind == bind and self._port == port:
            return self.url
        self.stop()
        tok = os.urandom(16).hex()
        tok_b = tok.encode("utf-8")
        get_st, on_cmd = self._get_state, self._on_cmd
        conn_sem = threading.BoundedSemaphore(16)
        ip_lock = threading.Lock()
        ip_counts = {}

        class _H(http.server.BaseHTTPRequestHandler):
            def setup(self):
                super().setup()
                try: self.request.settimeout(10.0)
                except Exception: pass
            def log_message(self, *_a): pass
            def _send(self, code, ctype, body, cache="no-store"):
                try:
                    self.send_response(code)
                    self.send_header("Content-Type", ctype)
                    self.send_header("Content-Length", str(len(body)))
                    self.send_header("Cache-Control", cache)
                    self.send_header("X-Content-Type-Options", "nosniff")
                    self.send_header("Referrer-Policy", "no-referrer")
                    self.end_headers()
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError, TimeoutError, OSError):
                    pass
            def _auth_ok(self):
                got = self.headers.get("X-Deck-Token") or ""
                return hmac.compare_digest(got.encode("utf-8", "replace"), tok_b)
            def do_GET(self):
                p = urllib.parse.urlsplit(self.path).path
                if p in ("/", "/index.html"):
                    self._send(200, "text/html; charset=utf-8", _load_deck_html())
                elif p == "/manifest.webmanifest":
                    self._send(200, "application/manifest+json; charset=utf-8", _DECK_MANIFEST, cache="public, max-age=3600")
                elif p == "/icon.svg":
                    self._send(200, "image/svg+xml", _DECK_ICON_SVG, cache="public, max-age=86400")
                elif p.startswith("/fonts/"):
                    fb = _load_deck_font(p[7:])
                    if fb:
                        self._send(200, "font/woff2", fb, cache="public, max-age=86400")
                    else:
                        self._send(404, "text/plain", b"not found")
                elif p == "/api/deck/state":
                    if not self._auth_ok():
                        self._send(401, "application/json", b'{"error":"unauthorized"}'); return
                    data = json.dumps(get_st(), ensure_ascii=False).encode("utf-8")
                    self._send(200, "application/json; charset=utf-8", data)
                else:
                    self._send(404, "text/plain", b"not found")
            def do_POST(self):
                p = urllib.parse.urlsplit(self.path).path
                if p != "/api/deck/cmd":
                    self._send(404, "text/plain", b"not found"); return
                if not self._auth_ok():
                    self._send(401, "application/json", b'{"error":"unauthorized"}'); return
                cl_vals = self.headers.get_all("Content-Length") or []
                if len(cl_vals) > 1 or self.headers.get("Transfer-Encoding") is not None:
                    self._send(400, "application/json", b'{"error":"bad headers"}'); return
                try:
                    raw_ln = int(cl_vals[0]) if cl_vals else 0
                except ValueError:
                    self._send(400, "application/json", b'{"error":"bad length"}'); return
                if raw_ln < 0:
                    self._send(400, "application/json", b'{"error":"bad length"}'); return
                if raw_ln > 8192:
                    self._send(413, "application/json", b'{"error":"payload too large"}'); return
                raw = self.rfile.read(raw_ln) if raw_ln > 0 else b"{}"
                try: obj = json.loads(raw.decode("utf-8", "replace"))
                except Exception:
                    self._send(400, "application/json", b'{"error":"invalid json"}'); return
                if not isinstance(obj, dict):
                    self._send(400, "application/json", b'{"error":"expected object"}'); return
                res = on_cmd(str(obj.get("cmd") or ""), obj) or {"ok": True}
                self._send(200, "application/json; charset=utf-8", json.dumps(res, ensure_ascii=False).encode("utf-8"))

        class _TServer(http.server.ThreadingHTTPServer):
            allow_reuse_address = True
            daemon_threads = True
            def process_request_thread(self, request, client_address):
                peer_ip = str(client_address[0]) if client_address else ""
                with ip_lock:
                    cur = ip_counts.get(peer_ip, 0)
                    if cur >= 6:
                        try: self.shutdown_request(request)
                        except Exception: pass
                        return
                    ip_counts[peer_ip] = cur + 1
                acquired = False
                try:
                    if not conn_sem.acquire(timeout=2.0):
                        try: self.shutdown_request(request)
                        except Exception: pass
                        return
                    acquired = True
                    super().process_request_thread(request, client_address)
                finally:
                    if acquired:
                        conn_sem.release()
                    with ip_lock:
                        left = ip_counts.get(peer_ip, 1) - 1
                        if left <= 0: ip_counts.pop(peer_ip, None)
                        else: ip_counts[peer_ip] = left
            def handle_error(self, request, client_address):
                pass

        try:
            self._srv = _TServer((bind, port), _H)
        except OSError:
            try:
                self._srv = _TServer((bind, 0), _H)
                port = self._srv.server_address[1]
            except OSError:
                self._srv = None
                self.running = False
                return ""
        self.token = tok
        self._bind = bind
        self._port = port
        host_show = _local_lan_ip() if lan else "127.0.0.1"
        self.url = f"http://{host_show}:{port}/#t={tok}"
        self.running = True
        srv = self._srv
        self._thread = threading.Thread(target=lambda s=srv: s.serve_forever(poll_interval=0.1), name="deck-http", daemon=True)
        self._thread.start()
        return self.url

    def stop(self):
        self.running = False
        srv = self._srv
        self._srv = None
        if srv:
            try: srv.shutdown()
            except Exception: pass
            try: srv.server_close()
            except Exception: pass
        self.url = ""
        self.token = ""

# ---------------------------------------------------------------- Oberfläche (Qt 6 / PySide6 — LOCKED Anti-AI Flight Deck Obsidian & ROG Cyberpunk White)
# Verbindliche Paletten aus DESIGN_SYSTEM.md §0.2 & §2 (LOCKED — nie ändern, nur ergänzen)
APP_PALETTES = {
    "dark": {
        "bg": "#070708", "bg2": "#0c0c0d", "panel": "#101012", "panel2": "#161619", "panel3": "#1e1e22", "sel": "#161619",
        "line": "#202024", "line2": "#2e2e34", "line3": "#3f3f47",
        "text": "#f3f3f4", "muted": "#b2b2ba", "dim": "#86868f",
        "acc": "#e2a84b", "acc2": "#c5892b", "acc3": "#b27820", "acc_fg": "#070708",
        "good": "#38c97a", "warn": "#fbbf24", "bad": "#e05a5a",
        "knob_off": "#f3f3f4",
        "stanton": "#84b6cc", "pyro": "#d98757", "nyx": "#9da4c4",
    },
    "light": {
        "bg": "#f2f5f9", "bg2": "#e9eef5", "panel": "#ffffff", "panel2": "#e4eaf2", "panel3": "#d8e0ec", "sel": "#eef3fb",
        "line": "#d4dce7", "line2": "#b8c4d4", "line3": "#94a3b8",
        "text": "#0d1117", "muted": "#475569", "dim": "#556479",
        "acc": "#9a5a06", "acc2": "#7c4704", "acc3": "#683b03", "acc_fg": "#ffffff",
        "good": "#0c7540", "warn": "#9a4a08", "bad": "#c23030",
        "knob_off": "#ffffff",
        "stanton": "#255d78", "pyro": "#ad4e20", "nyx": "#495275",
    },
}
C = dict(APP_PALETTES["dark"])


def apply_app_palette(theme):
    key = "light" if theme == "light" else "dark"
    C.clear()
    C.update(APP_PALETTES[key])
    return key


def build_qss(p):
    return f"""
* {{ font-family: "Inter", "Noto Sans", "Cantarell", "DejaVu Sans", sans-serif; }}
QMainWindow, QWidget#root, QWidget#page, QWidget#scrollInner {{ background-color: {p['bg']}; color: {p['text']}; }}
QFrame#headerBar {{ background-color: {p['panel']}; border: none; }}
QFrame#sidebar {{ background-color: {p['bg2']}; border: none; }}
QLabel {{ background: transparent; color: {p['text']}; }}
QLabel#brandLeft {{ font-size: 17px; font-weight: 700; color: {p['text']}; letter-spacing: -0.3px; }}
QLabel#brandRight {{ font-size: 17px; font-weight: 700; color: {p['acc']}; letter-spacing: -0.3px; }}
QLabel#brandSub {{ font-size: 12px; font-weight: 500; color: {p['dim']}; }}
QLabel#pageTitle {{ font-size: 20px; font-weight: 600; color: {p['text']}; letter-spacing: -0.3px; }}
QLabel#pageSub {{ font-size: 12px; font-weight: 400; color: {p['muted']}; }}
QLabel#sideSection {{ font-size: 10px; font-weight: 700; color: {p['dim']}; letter-spacing: 0.9px; padding: 8px 8px 3px 8px; }}
QLabel#secLabel {{ font-size: 11px; font-weight: 600; color: {p['dim']}; letter-spacing: 0.6px; }}
QLabel#cardTitle {{ font-size: 12px; font-weight: 600; color: {p['muted']}; }}
QLabel#rowTitle {{ font-size: 13px; font-weight: 500; color: {p['text']}; }}
QLabel#rowDesc {{ font-size: 12px; font-weight: 400; color: {p['dim']}; }}
QLabel#modTitle {{ font-size: 14px; font-weight: 600; color: {p['text']}; }}
QLabel#modVal {{ font-size: 12px; font-weight: 500; color: {p['muted']}; }}
QLabel#modMeta {{ font-size: 12px; font-weight: 400; color: {p['dim']}; }}
QLabel#heroTitle {{ font-size: 16px; font-weight: 600; color: {p['text']}; }}
QLabel#heroSub {{ font-size: 12px; font-weight: 400; color: {p['muted']}; }}
QLabel#lastTitle {{ font-size: 14px; font-weight: 600; color: {p['text']}; }}
QLabel#lastSub {{ font-size: 12px; font-weight: 400; color: {p['muted']}; }}
QLabel#fieldLabel {{ font-size: 12px; font-weight: 500; color: {p['muted']}; }}
QLabel#hint {{ font-size: 12px; font-weight: 400; color: {p['dim']}; }}
QLabel#queueHint {{ font-size: 12px; font-weight: 600; color: {p['warn']}; }}
QLabel#statVal {{ font-size: 14px; font-weight: 600; color: {p['text']}; }}
QLabel#statLbl {{ font-size: 12px; font-weight: 400; color: {p['dim']}; }}
QLabel#stepTitle {{ font-size: 14px; font-weight: 600; color: {p['text']}; }}
QLabel#stepBody {{ font-size: 12px; font-weight: 400; color: {p['muted']}; }}
QLabel#tipKey {{ font-size: 12px; font-weight: 600; color: {p['text']}; }}
QLabel#updTitle {{ font-size: 14px; font-weight: 600; color: {p['text']}; }}
QLabel#updSub {{ font-size: 12px; font-weight: 400; color: {p['muted']}; }}
QLabel#newsTitle {{ font-size: 14px; font-weight: 600; color: {p['good']}; }}
QLabel#newsDot {{ font-size: 14px; font-weight: 600; color: {p['acc']}; }}
QLabel#newsLine {{ font-size: 12px; font-weight: 400; color: {p['muted']}; }}
QLabel#miniTitle {{ font-size: 14px; font-weight: 600; color: {p['text']}; }}
QLabel#miniSub {{ font-size: 12px; font-weight: 400; color: {p['muted']}; }}
QLabel#kbd {{
    background-color: {p['bg2']}; color: {p['acc']}; border: 1px solid {p['line2']}; border-radius: 6px;
    padding: 3px 9px; font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 12px; font-weight: 600;
}}
QLabel#cmdBox {{
    background-color: {p['bg2']}; color: {p['text']}; border: 1px solid {p['line']}; border-radius: 6px;
    padding: 6px 10px; font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 12px;
}}
QFrame#card {{
    background-color: {p['panel']}; border: 1px solid {p['line']}; border-radius: 12px;
}}
QFrame#warnStrip {{
    background-color: {p['bg2']}; border: 1px solid {p['line2']}; border-radius: 8px;
}}
QFrame#collHead {{
    background: transparent; border: none; border-radius: 8px;
}}
QFrame#collHead:hover {{
    background-color: {p['sel']};
}}
QFrame#qrFrame {{
    background-color: #ffffff; border: 1px solid {p['line2']}; border-radius: 10px;
}}
QFrame#qrIdleFrame {{
    background-color: {p['bg2']}; border: 1px solid {p['line']}; border-radius: 10px;
}}
QFrame#bannerWarn {{
    background-color: {p['panel']}; border: 1px solid {p['line2']}; border-radius: 12px;
}}
QFrame#bannerGood {{
    background-color: {p['panel']}; border: 1px solid {p['line2']}; border-radius: 12px;
}}
QFrame#langWrap {{
    background-color: {p['bg2']}; border: 1px solid {p['line']}; border-radius: 8px;
}}
QFrame#divider {{
    background-color: {p['line']}; max-height: 1px; min-height: 1px; border: none;
}}
QFrame#vdivider {{
    background-color: {p['line']}; max-width: 1px; min-width: 1px; border: none;
}}
QPushButton#langBtn {{
    background: transparent; color: {p['dim']}; border: 1px solid transparent; border-radius: 6px;
    font-size: 12px; font-weight: 500; padding: 0px 6px;
}}
QPushButton#langBtn:hover {{ color: {p['text']}; }}
QPushButton#langBtn[active="true"] {{
    background-color: {p['panel2']}; color: {p['text']}; border: 1px solid {p['line2']}; font-weight: 600;
}}
QPushButton#primaryBtn {{
    background-color: {p['acc']}; color: {p['acc_fg']}; border: 1px solid {p['acc']}; border-radius: 8px;
    font-size: 14px; font-weight: 600; padding: 0 16px;
}}
QPushButton#primaryBtn:hover {{ background-color: {p['acc2']}; border-color: {p['acc2']}; }}
QPushButton#primaryBtn:pressed {{ background-color: {p['acc3']}; border-color: {p['acc3']}; }}
QPushButton#primaryBtn:disabled {{ background-color: {p['panel3']}; border-color: {p['line']}; color: {p['dim']}; }}
QPushButton#stopBtn {{
    background-color: {p['panel2']}; color: {p['text']}; border: 1px solid {p['line2']}; border-radius: 8px;
    font-size: 14px; font-weight: 600; padding: 0 16px;
}}
QPushButton#stopBtn:hover {{ background-color: {p['panel3']}; border-color: {p['line3']}; }}
QPushButton#secBtn {{
    background-color: {p['panel']}; color: {p['text']}; border: 1px solid {p['line2']}; border-radius: 8px;
    font-size: 13px; font-weight: 500; padding: 0 14px;
}}
QPushButton#secBtn:hover {{ background-color: {p['panel2']}; border-color: {p['line3']}; }}
QPushButton#smallBtn {{
    background-color: {p['panel2']}; color: {p['text']}; border: 1px solid {p['line2']}; border-radius: 8px;
    font-size: 12px; font-weight: 500; padding: 0 12px;
}}
QPushButton#smallBtn:hover {{ background-color: {p['panel3']}; border-color: {p['line3']}; }}
QPushButton#smallBtn:disabled {{ color: {p['dim']}; background-color: {p['bg2']}; border-color: {p['line']}; }}
QPushButton#linkBtn {{
    background: transparent; color: {p['acc']}; border: none; font-size: 12px; font-weight: 600; padding: 2px 0;
    text-align: left;
}}
QPushButton#linkBtn:hover {{ color: {p['text']}; }}
QLineEdit {{
    background-color: {p['bg2']}; color: {p['text']}; border: 1px solid {p['line']}; border-radius: 8px;
    padding: 7px 11px; font-size: 13px; selection-background-color: {p['acc']}; selection-color: {p['acc_fg']};
}}
QLineEdit:focus {{ border-color: {p['acc']}; }}
QLineEdit#codeEdit {{
    font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 14px; font-weight: 600; letter-spacing: 2px; padding: 8px 12px;
}}
QComboBox {{
    background-color: {p['bg2']}; color: {p['text']}; border: 1px solid {p['line']}; border-radius: 8px;
    padding: 6px 28px 6px 10px; font-size: 12px; min-height: 22px;
}}
QComboBox:hover, QComboBox:focus {{ border-color: {p['line2']}; }}
QComboBox::drop-down {{ border: none; width: 26px; }}
QComboBox QAbstractItemView {{
    background-color: {p['panel']}; color: {p['text']}; border: 1px solid {p['line2']};
    selection-background-color: {p['sel']}; selection-color: {p['text']}; outline: 0; padding: 4px;
}}
QPlainTextEdit#logView {{
    background-color: {p['bg2']}; color: {p['muted']}; border: 1px solid {p['line']}; border-radius: 6px;
    padding: 8px 10px; font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 12px;
}}
QScrollArea {{ background: transparent; border: none; }}
QScrollBar:vertical {{
    background: transparent; width: 6px; margin: 2px 0 2px 2px;
}}
QScrollBar::handle:vertical {{
    background: {p['line2']}; border-radius: 3px; min-height: 28px;
}}
QScrollBar::handle:vertical:hover {{ background: {p['line3']}; }}
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical {{ height: 0px; }}
QScrollBar::add-page:vertical, QScrollBar::sub-page:vertical {{ background: none; }}
QSlider::groove:horizontal {{
    height: 4px; background: {p['panel3']}; border-radius: 2px;
}}
QSlider::sub-page:horizontal {{
    background: {p['acc']}; border-radius: 2px;
}}
QSlider::handle:horizontal {{
    background: {p['panel']}; border: 2px solid {p['acc']}; width: 14px; height: 14px;
    margin: -6px 0; border-radius: 8px;
}}
QSlider::handle:horizontal:hover {{ border-color: {p['text']}; }}
"""


def _build_qt_widgets():
    from PySide6.QtCore import Qt, QRectF, QPointF, QTimer, Signal, QSize, QObject, QUrl, QEvent
    from PySide6.QtGui import QColor, QPainter, QPen, QBrush, QPainterPath, QIcon, QFont, QKeySequence, QGuiApplication, QAction, QDesktopServices
    from PySide6.QtWidgets import (
        QApplication, QMainWindow, QWidget, QFrame, QLabel, QPushButton, QLineEdit,
        QComboBox, QPlainTextEdit, QScrollArea, QVBoxLayout, QHBoxLayout, QGridLayout,
        QStackedWidget, QSizePolicy, QSystemTrayIcon, QMenu, QSlider, QFileDialog,
        QStyle, QStyleOptionButton, QStylePainter,
    )

    class LogoMark(QWidget):
        """Eingefrorenes Cargo Deck 4-Quadrate-Logo als scharfer Vektor (DESIGN_SYSTEM §0.1)."""
        def __init__(self, size=36, parent=None):
            super().__init__(parent)
            self._s = size
            self.setFixedSize(size, size)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            s = self._s
            p.setBrush(QColor(C["panel"]))
            p.setPen(QPen(QColor(C["line"]), 1))
            p.drawRoundedRect(QRectF(0.5, 0.5, s - 1, s - 1), 8, 8)
            pad = s * 0.22
            gap = s * 0.09
            q = (s - 2 * pad - gap) / 2
            r = max(2.0, q * 0.22)
            cells = [
                (pad, pad, C["text"], True),
                (pad + q + gap, pad, C["acc"], True),
                (pad, pad + q + gap, C["text"], True),
                (pad + q + gap, pad + q + gap, C["dim"], False),
            ]
            for x, y, col, fill in cells:
                if fill:
                    p.setBrush(QColor(col)); p.setPen(Qt.NoPen)
                    p.drawRoundedRect(QRectF(x, y, q, q), r, r)
                else:
                    p.setBrush(Qt.NoBrush); p.setPen(QPen(QColor(col), 1.6))
                    p.drawRoundedRect(QRectF(x + 0.8, y + 0.8, q - 1.6, q - 1.6), r, r)
            p.end()

    class StatusDot(QWidget):
        """Ruhiger 8px-Statuspunkt ohne KI-Glow-Halo."""
        def __init__(self, size=12, parent=None):
            super().__init__(parent)
            self._s = size
            self._kind = "muted"
            self.setFixedSize(size, size)

        def set_kind(self, kind):
            if self._kind == kind:
                return
            self._kind = kind
            self.update()

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            col = QColor(C.get(self._kind, C["dim"]) if self._kind != "muted" else C["dim"])
            d = 8.0
            off = (self._s - d) / 2.0
            p.setPen(Qt.NoPen)
            p.setBrush(col)
            p.drawEllipse(QRectF(off, off, d, d))
            p.end()

    class IconButton(QPushButton):
        """Kompakter 32×32px Vektor-Button für Theme (Sonne/Mond), Anpinnen (Nadel), Kompakt und Vollbild."""
        def __init__(self, kind="pin", size=32, active=False, parent=None):
            super().__init__(parent)
            self._kind = kind
            self._active = bool(active)
            self._hov = False
            self.setFixedSize(size, 32)
            self.setCursor(Qt.PointingHandCursor)

        def set_kind(self, kind):
            if self._kind != kind:
                self._kind = kind
                self.update()

        def set_active(self, on):
            val = bool(on)
            if self._active != val:
                self._active = val
                self.update()

        def enterEvent(self, e):
            self._hov = True; self.update(); super().enterEvent(e)

        def leaveEvent(self, e):
            self._hov = False; self.update(); super().leaveEvent(e)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            r = QRectF(0.5, 0.5, self.width() - 1, self.height() - 1)
            if self._active:
                bg = C["panel2"]
                bd = C["line3"] if self._hov else C["line2"]
                fg = C["text"]
            else:
                bg = C["panel2"] if self._hov else C["bg2"]
                bd = C["line2"] if self._hov else C["line"]
                fg = C["text"] if self._hov else C["muted"]
            p.setBrush(QColor(bg))
            p.setPen(QPen(QColor(bd), 1))
            p.drawRoundedRect(r, 8, 8)
            p.setPen(QPen(QColor(fg), 1.6, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.setBrush(Qt.NoBrush)
            cx, cy = self.width() / 2.0, self.height() / 2.0
            if self._kind == "pin":
                path = QPainterPath()
                path.moveTo(cx - 3.8, cy - 6.0)
                path.lineTo(cx + 3.8, cy - 6.0)
                path.lineTo(cx + 2.8, cy - 0.5)
                path.lineTo(cx + 5.5, cy + 2.0)
                path.lineTo(cx - 5.5, cy + 2.0)
                path.lineTo(cx - 2.8, cy - 0.5)
                path.closeSubpath()
                if self._active:
                    p.setBrush(QColor(fg))
                p.drawPath(path)
                p.setBrush(Qt.NoBrush)
                p.drawLine(QPointF(cx, cy + 2.0), QPointF(cx, cy + 6.8))
            elif self._kind == "sun":
                p.drawEllipse(QPointF(cx, cy), 3.3, 3.3)
                for ang in range(0, 360, 45):
                    rad = math.radians(ang)
                    p.drawLine(
                        QPointF(cx + math.cos(rad) * 5.2, cy + math.sin(rad) * 5.2),
                        QPointF(cx + math.cos(rad) * 6.8, cy + math.sin(rad) * 6.8),
                    )
            elif self._kind == "moon":
                path = QPainterPath()
                path.addEllipse(QPointF(cx, cy), 5.6, 5.6)
                cut = QPainterPath()
                cut.addEllipse(QPointF(cx + 3.2, cy - 2.2), 4.8, 4.8)
                cres = path.subtracted(cut)
                p.setBrush(QColor(fg))
                p.setPen(Qt.NoPen)
                p.drawPath(cres)
            elif self._kind == "compact":
                p.drawRoundedRect(QRectF(cx - 6.5, cy - 5.5, 13.0, 11.0), 2.0, 2.0)
                p.drawRoundedRect(QRectF(cx + 0.3, cy + 0.3, 4.4, 3.6), 1.0, 1.0)
                p.drawLine(QPointF(cx - 4.2, cy - 3.2), QPointF(cx - 0.8, cy - 0.4))
            else:
                p.drawRoundedRect(QRectF(cx - 6.5, cy - 5.5, 13.0, 11.0), 2.0, 2.0)
                p.drawLine(QPointF(cx - 1.5, cy + 1.5), QPointF(cx + 4.2, cy - 4.2))
                p.drawLine(QPointF(cx + 0.8, cy - 4.2), QPointF(cx + 4.2, cy - 4.2))
                p.drawLine(QPointF(cx + 4.2, cy - 4.2), QPointF(cx + 4.2, cy - 0.8))
            p.end()

    class SideNavButton(QPushButton):
        """Ruhiger Flight-Deck Sidebar-Eintrag mit zentriertem Vektor-Icon und optionalem Live-Punkt."""
        def __init__(self, text, icon_kind="overview", parent=None):
            super().__init__(text, parent)
            self._icon_kind = icon_kind
            self._active = False
            self._hov = False
            self._dot_kind = None
            self.setFixedHeight(38)
            self.setCursor(Qt.PointingHandCursor)

        def set_active(self, on):
            val = bool(on)
            if self._active != val:
                self._active = val
                self.update()

        def set_dot(self, kind):
            if self._dot_kind != kind:
                self._dot_kind = kind
                self.update()

        def enterEvent(self, e):
            self._hov = True; self.update(); super().enterEvent(e)

        def leaveEvent(self, e):
            self._hov = False; self.update(); super().leaveEvent(e)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            w, h = self.width(), self.height()
            r = QRectF(0.5, 0.5, w - 1, h - 1)
            if self._active:
                p.setBrush(QColor(C["sel"]))
                p.setPen(QPen(QColor(C["line2"]), 1))
                p.drawRoundedRect(r, 8, 8)
            elif self._hov:
                p.setBrush(QColor(C["panel2"]))
                p.setPen(QPen(QColor(C["line"]), 1))
                p.drawRoundedRect(r, 8, 8)

            ico_col = QColor(C["acc"] if self._active else (C["text"] if self._hov else C["muted"]))
            txt_col = QColor(C["text"] if (self._active or self._hov) else C["muted"])
            p.setPen(QPen(ico_col, 1.5, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.setBrush(Qt.NoBrush)
            ix, iy = 18.0, h / 2.0
            k = self._icon_kind
            if k == "overview":
                p.drawRoundedRect(QRectF(ix - 6.0, iy - 6.0, 5.0, 5.0), 1.2, 1.2)
                p.drawRoundedRect(QRectF(ix + 1.0, iy - 6.0, 5.0, 5.0), 1.2, 1.2)
                p.drawRoundedRect(QRectF(ix - 6.0, iy + 1.0, 5.0, 5.0), 1.2, 1.2)
                p.drawRoundedRect(QRectF(ix + 1.0, iy + 1.0, 5.0, 5.0), 1.2, 1.2)
            elif k == "scanner":
                p.drawRoundedRect(QRectF(ix - 6.2, iy - 4.4, 12.4, 9.2), 2.0, 2.0)
                p.drawEllipse(QPointF(ix, iy + 0.2), 2.3, 2.3)
            elif k == "overlay":
                p.drawRoundedRect(QRectF(ix - 6.4, iy - 5.2, 12.8, 10.4), 2.0, 2.0)
                p.drawLine(QPointF(ix - 3.6, iy - 1.6), QPointF(ix + 3.6, iy - 1.6))
                p.drawLine(QPointF(ix - 3.6, iy + 1.8), QPointF(ix + 1.4, iy + 1.8))
            elif k == "telemetry":
                path = QPainterPath()
                path.moveTo(ix - 6.5, iy + 0.5)
                path.lineTo(ix - 3.2, iy + 0.5)
                path.lineTo(ix - 1.4, iy - 4.8)
                path.lineTo(ix + 1.4, iy + 4.8)
                path.lineTo(ix + 3.2, iy + 0.5)
                path.lineTo(ix + 6.5, iy + 0.5)
                p.drawPath(path)
            elif k == "deck":
                p.drawRoundedRect(QRectF(ix - 4.4, iy - 6.4, 8.8, 12.8), 1.8, 1.8)
                p.drawLine(QPointF(ix - 1.5, iy + 3.8), QPointF(ix + 1.5, iy + 3.8))
            else:
                p.drawEllipse(QPointF(ix, iy), 6.0, 6.0)
                p.drawLine(QPointF(ix, iy - 0.8), QPointF(ix, iy + 3.2))
                p.setBrush(ico_col); p.setPen(Qt.NoPen)
                p.drawEllipse(QPointF(ix, iy - 3.0), 0.9, 0.9)

            f = p.font()
            f.setPixelSize(13)
            f.setWeight(QFont.DemiBold if self._active else QFont.Medium)
            p.setFont(f)
            p.setPen(txt_col)
            right_pad = 22 if self._dot_kind else 10
            p.drawText(QRectF(33, 0, w - 33 - right_pad, h), Qt.AlignLeft | Qt.AlignVCenter, self.text())

            if self._dot_kind in ("good", "warn", "bad"):
                p.setPen(Qt.NoPen)
                p.setBrush(QColor(C[self._dot_kind]))
                p.drawEllipse(QRectF(w - 15.0, iy - 3.2, 6.4, 6.4))
            p.end()

    class ChevronIcon(QWidget):
        """Scharfer Vektor-Pfeil (rechts eingeklappt, unten ausgeklappt) für klappbare Sektionen."""
        def __init__(self, expanded=False, parent=None):
            super().__init__(parent)
            self._exp = bool(expanded)
            self.setFixedSize(18, 18)

        def set_expanded(self, val):
            self._exp = bool(val)
            self.update()

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            cx, cy = self.width() / 2.0, self.height() / 2.0
            p.setPen(QPen(QColor(C["muted"]), 1.6, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.setBrush(Qt.NoBrush)
            if self._exp:
                p.drawLine(QPointF(cx - 4.0, cy - 2.0), QPointF(cx, cy + 2.2))
                p.drawLine(QPointF(cx, cy + 2.2), QPointF(cx + 4.0, cy - 2.0))
            else:
                p.drawLine(QPointF(cx - 2.0, cy - 4.0), QPointF(cx + 2.2, cy))
                p.drawLine(QPointF(cx + 2.2, cy), QPointF(cx - 2.0, cy + 4.0))
            p.end()

    class CollapsibleSection(QFrame):
        """Ruhige einklappbare Karte für erweiterte Optionen und Diagnose (Progressive Disclosure)."""
        def __init__(self, title, subtitle="", expanded=False, parent=None):
            super().__init__(parent)
            self.setObjectName("card")
            self._expanded = bool(expanded)
            outer = QVBoxLayout(self)
            outer.setContentsMargins(12, 10, 12, 10)
            outer.setSpacing(0)

            head = QFrame(); head.setObjectName("collHead")
            head.setCursor(Qt.PointingHandCursor)
            hl = QHBoxLayout(head); hl.setContentsMargins(6, 4, 6, 4); hl.setSpacing(10)
            tx = QVBoxLayout(); tx.setContentsMargins(0, 0, 0, 0); tx.setSpacing(1)
            tl = QLabel(title); tl.setObjectName("rowTitle")
            tx.addWidget(tl)
            if subtitle:
                sl = QLabel(subtitle); sl.setObjectName("rowDesc"); sl.setWordWrap(True)
                tx.addWidget(sl)
            hl.addLayout(tx, 1)
            self._chev = ChevronIcon(self._expanded)
            hl.addWidget(self._chev, 0, Qt.AlignVCenter)
            head.mouseReleaseEvent = self._on_toggle
            outer.addWidget(head)

            self._body_wrap = QWidget()
            bl = QVBoxLayout(self._body_wrap)
            bl.setContentsMargins(6, 10, 6, 4)
            bl.setSpacing(10)
            div = QFrame(); div.setObjectName("divider")
            bl.addWidget(div)
            self.body_layout = QVBoxLayout()
            self.body_layout.setContentsMargins(0, 2, 0, 0)
            self.body_layout.setSpacing(10)
            bl.addLayout(self.body_layout)
            self._body_wrap.setVisible(self._expanded)
            outer.addWidget(self._body_wrap)

        def _on_toggle(self, e):
            if e.button() == Qt.LeftButton:
                self.set_expanded(not self._expanded)

        def set_expanded(self, val):
            self._expanded = bool(val)
            self._body_wrap.setVisible(self._expanded)
            self._chev.set_expanded(self._expanded)

    class OverlayPreviewWidget(QWidget):
        """Kompakte 16:9 Live-Vorschau der Ingame Overlay Position, Deckkraft, Zen-Form und Design-Stil."""
        def __init__(self, parent=None):
            super().__init__(parent)
            self._zone = "mid_right"
            self._theme = "dark"
            self._opacity = 60
            self._zen = False
            self._locked = True
            self._on = False
            self.setFixedHeight(152)

        def set_state(self, zone, theme, opacity, zen, locked, on):
            self._zone = str(zone or "mid_right")
            self._theme = "light" if theme == "light" else "dark"
            self._opacity = max(30, min(98, int(opacity or 60)))
            self._zen = bool(zen)
            self._locked = bool(locked)
            self._on = bool(on)
            self.update()

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            w, h = float(self.width()), float(self.height())
            # 16:9 Spiel-Viewport Container (immer dunkler Cockpit-Weltraumhintergrund)
            outer = QRectF(0.5, 0.5, w - 1, h - 1)
            p.setBrush(QColor("#0a0c10"))
            p.setPen(QPen(QColor(C["line2"]), 1))
            p.drawRoundedRect(outer, 8, 8)

            # Dezentes Cockpit-Horizont-Gitter & SC 5.0 Safe-Zone Hinweise
            p.setPen(QPen(QColor(255, 255, 255, 16), 1))
            p.setBrush(Qt.NoBrush)
            p.drawLine(QPointF(16, h * 0.52), QPointF(w - 16, h * 0.52))
            p.drawEllipse(QPointF(w * 0.5, h * 0.52), 16, 16)
            # SC 5.0 echte HUD-Zonen: FPS-Map (oben links), Missions/Comms (oben rechts), Keys (unten rechts), Chat (unten links) -> Mitte Rechts ist SC 5.0 Safe!
            p.setPen(QPen(QColor(255, 255, 255, 24), 1, Qt.DashLine))
            p.drawRoundedRect(QRectF(12, 8, 56, 38), 4, 4)
            p.drawRoundedRect(QRectF(w - 92, 8, 80, 38), 4, 4)
            p.drawRoundedRect(QRectF(w - 76, h - 30, 64, 22), 4, 4)
            p.drawRoundedRect(QRectF(12, h - 34, 78, 24), 4, 4)
            p.drawRoundedRect(QRectF(w * 0.35, h - 20, w * 0.30, 10), 4, 4)
            f_tiny = p.font(); f_tiny.setPixelSize(8); f_tiny.setWeight(QFont.Medium); p.setFont(f_tiny)
            p.setPen(QColor(180, 190, 205, 78))
            p.drawText(QRectF(12, 8, 56, 38), Qt.AlignCenter, "FPS MAP")
            p.drawText(QRectF(w - 92, 8, 80, 38), Qt.AlignCenter, "MISSIONS")
            p.drawText(QRectF(w - 76, h - 30, 64, 22), Qt.AlignCenter, "KEYS")
            p.drawText(QRectF(12, h - 34, 78, 24), Qt.AlignCenter, "CHAT")

            # Mini-Overlay-Karte in gewählter Snap-Zone & Design-Stil
            op = PALETTE[self._theme]
            cw = 136.0 if self._zen else 108.0
            ch = 22.0 if self._zen else 56.0
            pad = 12.0
            z = self._zone
            if z == "top_left":
                ox, oy = pad, pad
            elif z == "mid_left":
                ox, oy = pad, h * 0.36
            elif z == "bot_right":
                ox, oy = w - cw - pad, h - ch - pad
            elif z == "uw_left":
                ox, oy = pad, (h - ch) / 2.0
            elif z == "uw_right":
                ox, oy = w - cw - pad, (h - ch) / 2.0
            elif z == "custom":
                ox, oy = (w - cw) / 2.0, 26.0
            else:
                ox, oy = w - cw - pad, (54.0 if not self._zen else (h - ch) / 2.0)

            alpha_mul = (self._opacity / 100.0) * (1.0 if self._on else 0.42)
            p.save()
            p.setOpacity(alpha_mul)
            card_r = QRectF(ox, oy, cw, ch)
            p.setBrush(QColor(op["card"]))
            p.setPen(QPen(QColor(op["line2"]), 1.2))
            p.drawRoundedRect(card_r, 6, 6)

            f_h = p.font(); f_h.setPixelSize(9); f_h.setWeight(QFont.DemiBold); p.setFont(f_h)
            p.setPen(QColor(op["text"]))
            if self._zen:
                p.drawText(card_r, Qt.AlignCenter, T("ov_zen_prev"))
            else:
                p.drawText(QRectF(ox + 8, oy + 7, cw - 16, 13), Qt.AlignVCenter | Qt.AlignLeft, "Cargo Deck")
                p.setPen(QPen(QColor(op["line"]), 1))
                p.drawLine(QPointF(ox + 8, oy + 22), QPointF(ox + cw - 8, oy + 22))
                f_s = p.font(); f_s.setPixelSize(8); f_s.setWeight(QFont.Medium); p.setFont(f_s)
                p.setPen(QColor(op["muted"]))
                p.drawText(QRectF(ox + 8, oy + 26, cw - 16, 13), Qt.AlignVCenter | Qt.AlignLeft, "388 px · Live HUD")
                p.setPen(QColor(op["dim"]))
                lock_txt = "Smart Lock" if self._locked else T("ov_free_prev")
                p.drawText(QRectF(ox + 8, oy + 41, cw - 16, 13), Qt.AlignVCenter | Qt.AlignLeft, lock_txt)
            p.restore()

            if not self._on:
                pill = QRectF((w - 170) / 2.0, (h - 24) / 2.0, 170, 24)
                p.setBrush(QColor(16, 16, 18, 224))
                p.setPen(QPen(QColor("#2e2e34"), 1))
                p.drawRoundedRect(pill, 6, 6)
                f_p = p.font(); f_p.setPixelSize(11); f_p.setWeight(QFont.DemiBold); p.setFont(f_p)
                p.setPen(QColor("#b2b2ba"))
                p.drawText(pill, Qt.AlignCenter, T("ovl_prev_off"))
            p.end()

    class VecButton(QPushButton):
        """Button mit exakt vertikal zentriertem Vektor-Symbol via QStylePainter (0 Repaint-Loop, 0px Versatz)."""
        def __init__(self, text, icon_kind=None, icon_right=False, parent=None):
            super().__init__(text, parent)
            self._icon_kind = icon_kind
            self._icon_right = bool(icon_right)

        def set_icon_kind(self, kind):
            if self._icon_kind != kind:
                self._icon_kind = kind
                self.update()

        def sizeHint(self):
            sh = super().sizeHint()
            if self._icon_kind:
                sh.setWidth(sh.width() + 22)
            return sh

        def paintEvent(self, e):
            if not self._icon_kind:
                return super().paintEvent(e)
            sp = QStylePainter(self)
            opt = QStyleOptionButton()
            self.initStyleOption(opt)
            saved = opt.text
            opt.text = ""
            sp.drawControl(QStyle.CE_PushButton, opt)
            sp.end()
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            is_prim = self.objectName() == "primaryBtn"
            fg = QColor(C["dim"] if not self.isEnabled() else (C["acc_fg"] if is_prim else C["text"]))
            p.setFont(self.font())
            fm = p.fontMetrics()
            tw = fm.horizontalAdvance(saved)
            ico_s = 13.0
            gap = 7.0
            tot = tw + gap + ico_s
            x0 = (self.width() - tot) / 2.0
            cy = self.height() / 2.0
            if self._icon_right:
                tx, ix = x0, x0 + tw + gap + ico_s / 2.0
            else:
                ix, tx = x0 + ico_s / 2.0, x0 + ico_s + gap
            p.setPen(QPen(fg, 1.8, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.setBrush(Qt.NoBrush)
            if self._icon_kind == "play":
                tri = QPainterPath()
                tri.moveTo(ix - 3.5, cy - 5.0)
                tri.lineTo(ix + 5.0, cy)
                tri.lineTo(ix - 3.5, cy + 5.0)
                tri.closeSubpath()
                p.setBrush(fg); p.setPen(Qt.NoPen)
                p.drawPath(tri)
            elif self._icon_kind == "stop":
                p.setBrush(fg); p.setPen(Qt.NoPen)
                p.drawRoundedRect(QRectF(ix - 4.2, cy - 4.2, 8.4, 8.4), 1.6, 1.6)
            elif self._icon_kind == "scan":
                p.drawRoundedRect(QRectF(ix - 6.0, cy - 4.2, 12.0, 8.8), 2.0, 2.0)
                p.drawEllipse(QPointF(ix, cy + 0.2), 2.2, 2.2)
            elif self._icon_kind == "arrow_r":
                p.drawLine(QPointF(ix - 5.0, cy), QPointF(ix + 4.8, cy))
                p.drawLine(QPointF(ix + 0.8, cy - 4.0), QPointF(ix + 4.8, cy))
                p.drawLine(QPointF(ix + 0.8, cy + 4.0), QPointF(ix + 4.8, cy))
            p.setPen(fg)
            p.drawText(QRectF(tx, 0, tw + 4, self.height()), Qt.AlignLeft | Qt.AlignVCenter, saved)
            p.end()

    class ToggleSwitch(QWidget):
        """Ruhiger Flight-Deck-Schalter (40×22px Track, Theme-aware Obsidian Dark & ROG White)."""
        toggled = Signal(bool)

        def __init__(self, checked=False, parent=None):
            super().__init__(parent)
            self._checked = bool(checked)
            self.setFixedSize(40, 22)
            self.setCursor(Qt.PointingHandCursor)

        def isChecked(self): return self._checked

        def setChecked(self, val):
            val = bool(val)
            if self._checked != val:
                self._checked = val
                self.update()

        def mouseReleaseEvent(self, e):
            if e.button() == Qt.LeftButton:
                self._checked = not self._checked
                self.update()
                self.toggled.emit(self._checked)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            w, h = self.width(), self.height()
            p.setPen(QPen(QColor(C["acc"] if self._checked else C["line2"]), 1))
            p.setBrush(QColor(C["acc"] if self._checked else C["panel3"]))
            p.drawRoundedRect(QRectF(0.5, 0.5, w - 1, h - 1), h / 2, h / 2)
            d = h - 6
            x = w - d - 3 if self._checked else 3
            if self._checked:
                p.setPen(Qt.NoPen)
                p.setBrush(QColor(C["acc_fg"]))
            else:
                p.setPen(QPen(QColor(C["line2"]), 0.8))
                p.setBrush(QColor(C["knob_off"]))
            p.drawEllipse(QRectF(x, 3, d, d))
            p.end()

    class StepBadge(QWidget):
        """Einheitlicher 24×24px Schritt-Kreis nach DESIGN_SYSTEM Durchlauf 10."""
        def __init__(self, num, parent=None):
            super().__init__(parent)
            self._num = str(num)
            self.setFixedSize(24, 24)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            p.setBrush(QColor(C["bg2"]))
            p.setPen(QPen(QColor(C["line2"]), 1))
            p.drawEllipse(QRectF(0.5, 0.5, 23, 23))
            p.setPen(QColor(C["acc"]))
            f = p.font(); f.setPixelSize(12); f.setWeight(QFont.DemiBold); p.setFont(f)
            p.drawText(QRectF(0, 0, 24, 24), Qt.AlignCenter, self._num)
            p.end()

    class StyledComboBox(QComboBox):
        """QComboBox mit scharfem Vektor-Pfeil rechts."""
        def paintEvent(self, e):
            super().paintEvent(e)
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            cx = self.width() - 14
            cy = self.height() / 2.0 + 0.5
            p.setPen(QPen(QColor(C["text"] if self.underMouse() else C["muted"]), 1.6, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.drawLine(QPointF(cx - 3.5, cy - 1.8), QPointF(cx, cy + 1.8))
            p.drawLine(QPointF(cx, cy + 1.8), QPointF(cx + 3.5, cy - 1.8))
            p.end()

    class QrWidget(QWidget):
        """Paints a crisp ISO-18004 QR code with 4-module quiet zone (0 external dependencies)."""
        def __init__(self, size=148, parent=None):
            super().__init__(parent)
            self._text = None
            self._mat = None
            self.setFixedSize(size, size)

        def set_text(self, text):
            t = str(text or "")
            if t == self._text:
                return
            self._text = t
            self._mat = qr_encode_matrix(t) if t else None
            self.update()

        def paintEvent(self, _e):
            p = QPainter(self)
            p.fillRect(self.rect(), QColor("#ffffff" if self._mat else C["bg2"]))
            if not self._mat:
                p.setPen(QColor(C["dim"]))
                p.drawText(self.rect(), Qt.AlignCenter, "QR")
                p.end()
                return
            n = len(self._mat)
            quiet = 4
            tot = n + quiet * 2
            mod = max(1, min(self.width(), self.height()) // tot)
            ox = (self.width() - mod * tot) // 2
            oy = (self.height() - mod * tot) // 2
            p.setPen(Qt.NoPen)
            p.setBrush(QColor("#0a0b0d"))
            for r in range(n):
                row = self._mat[r]
                for c in range(n):
                    if row[c]:
                        p.drawRect(ox + (c + quiet) * mod, oy + (r + quiet) * mod, mod, mod)
            p.end()

    class MainWindow(QMainWindow):
        def __init__(self, app_ctrl):
            super().__init__()
            self._ctrl = app_ctrl
            self.setFocusPolicy(Qt.StrongFocus)

        def moveEvent(self, e):
            super().moveEvent(e)
            self._ctrl.on_moved()

        def closeEvent(self, e):
            e.accept()
            self._ctrl.quit()

    return locals()


class App:
    """Ruhige Qt-6-Oberfläche im eingefrorenen Cargo Deck Flight-Deck-Stil (DE / EN / FR, Dark & ROG White)."""
    W, H, MW, MH = 1020, 748, 336, 178

    def __init__(self, conf, minimized=False, conf_existed=False):
        self.qt = _build_qt_widgets()
        qt = self.qt
        self.c = conf
        self.q = queue.Queue()
        self.demo_mode = bool(os.environ.get("CD_SCREENSHOT") or os.environ.get("CD_OVL_SHOT"))
        self.app_theme = apply_app_palette(os.environ.get("CD_APP_THEME") or conf.get("app_theme") or "dark")
        self.recording = None
        self.upd_info = None
        self.upd_busy = False
        self.upd_checking = False
        self.upd_msg = ""
        self._tray = None
        self._wayland_pin_noted = False
        self._last_engine_state = (False, None)
        self.ovl_data = None
        self.ovl_fetching = False
        self._pair_err = False
        self._ovl_test_on = False
        self._ovl_test_phase = "orbit"
        self._ovl_test_ship = "deck"
        self.tel_status = "off"
        self.tel_state = None
        self._tel_posting = False
        self._tel_last_post = 0.0
        self._tel_last_sig = None
        self._autostep_done = set()
        self._autostep_busy = set()
        self._autostep_route = None
        self._deck_lock = threading.Lock()
        self._session_start_ts = time.time()
        self._ledger_events = []
        self._ledger_runs = 0
        self._ledger_losses = 0
        self._last_uec = None
        self._crash_warn = False
        self._crash_ship = ""
        self._crash_loc = ""
        self._had_cargo_aboard = False
        self._audio_last = {}
        self._prev_srv_health = ""
        self._last_loc_saved = ("", "")
        self._glog = None
        self._glog_posting = False
        self._glog_polling = False
        self._glog_syncing = False
        self._glog_rescan_at = 0.0
        self._stop_cmd_srv = None
        self._portal_declined_keys = None
        self._badge_cache = {}
        self._dash_sync_ts = 0.0
        self._deck_leg_track = {}
        self.visit_tracker = StopVisitTracker()
        self.deck_srv = DeckServer(self._deck_state_payload, self._deck_handle_cmd)
        self._ovl_cls = build_overlay_class(
            self.qt, T,
            keep_above_fn=lambda on: self._kwin_sync_overlay(on),
        )
        self.overlay = None
        self.tel_client = TelemetryClient(
            on_state=lambda st: self._push("tel_state", st),
            on_status=lambda s: self._push("tel_status", s),
        )
        self.show_news = bool(
            "--updated" in sys.argv
            or (conf_existed and conf.get("last_seen_ver") != VERSION)
            or os.environ.get("CD_DEMO_NEWS") == "1"
        )
        if not self.demo_mode and not conf_existed and not conf.get("last_seen_ver"):
            conf["last_seen_ver"] = VERSION
            try: save_conf(conf)
            except Exception: pass

        self.qapp = qt["QApplication"].instance() or qt["QApplication"](sys.argv)
        self.qapp.setApplicationName(APP)
        self.qapp.setDesktopFileName("io.github.baneuncutted.CargoDeckScanner")
        self.qapp.setStyleSheet(build_qss(C))

        self.win = qt["MainWindow"](self)
        self.win.setWindowTitle(T("title"))
        icon_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "cargodeck-scanner.png")
        self._icon = qt["QIcon"](icon_path) if os.path.exists(icon_path) else qt["QIcon"]()
        if not self._icon.isNull():
            self.win.setWindowIcon(self._icon)

        self.logs = []
        self.cur_state = (T("ready"), "muted")
        self.last = None
        self.page = 0
        # Getrennt: topmost (Nadel = immer im Vordergrund bei voller Größe) & compact (optionales Mini-Fenster)
        self.topmost = bool(conf.get("topmost", False))
        self.compact = bool(conf.get("compact", False))
        if os.environ.get("CD_MINI") == "1":
            self.compact = True
        if os.environ.get("CD_PIN") == "1":
            self.topmost = True

        class _Bridge(qt["QObject"]):
            wake = qt["Signal"]()
        self._bridge = _Bridge(self.win)
        self._bridge.wake.connect(self.pump, qt["Qt"].QueuedConnection)

        # Globaler Qt-EventFilter auf QApplication -> fängt beim "Taste setzen" ALLE Tasten ab (auch auf Wayland, egal welcher Button Fokus hat!)
        class _KeyRecFilter(qt["QObject"]):
            def __init__(self, ctrl):
                super().__init__(ctrl.win)
                self._ctrl = ctrl
            def eventFilter(self, _obj, ev):
                if not self._ctrl.recording:
                    return False
                et = ev.type()
                if et == qt["QEvent"].ShortcutOverride:
                    ev.accept()
                    return True
                if et == qt["QEvent"].KeyPress:
                    return bool(self._ctrl.handle_record_key(ev))
                return False
        self._rec_filter = _KeyRecFilter(self)
        self.qapp.installEventFilter(self._rec_filter)

        self.sc = Scanner(conf, self)
        self._init_overlay()
        self.build()
        if not self.demo_mode:
            self._setup_tray()
            self._stop_cmd_srv = serve_commands(lambda cmd: self._push("cmd", cmd))
            self.log(T("ready"))
            if not tesseract_ok() and not paddle_available():
                self.state(T("no_tess"), "bad")
            threading.Thread(target=cleanup_old_linux_remnants, daemon=True).start()
            threading.Thread(target=_refresh_autoload_cache, args=(self.c.get("url"),), daemon=True).start()
            qt["QTimer"].singleShot(1800, lambda: self.check_updates(False))
            self._op_save_timer = qt["QTimer"](self.win)
            self._op_save_timer.setSingleShot(True)
            self._op_save_timer.setInterval(300)
            self._op_save_timer.timeout.connect(self.save)
            self._ovl_timer = qt["QTimer"](self.win)
            self._ovl_timer.setInterval(3000)
            self._ovl_timer.timeout.connect(self._poll_overlay_tick)
            self._ovl_timer.start()
            self._glog_timer = qt["QTimer"](self.win)
            self._glog_timer.setInterval(1000)
            self._glog_timer.timeout.connect(self._poll_gamelog_tick)
            self._apply_telemetry_conf()
            self._sync_gamelog_async()
            self._desktop_bridge = _DesktopLiveBridge(
                on_focus=lambda f, o="": self.overlay._focus_sig.emit(bool(f), str(o or "")) if self.overlay is not None else None,
                on_pos=lambda x, y: self.overlay._on_live_pos(x, y) if self.overlay is not None else None,
            )
            self._apply_overlay_vis(initial=True)
            self._sync_deck_server()
            if is_gamescope():
                self.log(T("gamescope_warn"))
        if os.environ.get("CD_PAGE"):
            try:
                pg = max(0, min(5, int(os.environ["CD_PAGE"])))
                self.show_page(pg)
            except Exception:
                pass
        if self.demo_mode:
            if os.environ.get("CD_DEMO_UPDATE") == "1":
                self.upd_info = {"ver": "1.15.0", "tag": "V1.15.0", "body": "- Schnelleres Scannen am Terminal\n- Neue Stationen automatisch erkannt", "assets": []}
                self.render_update_ui()
            if os.environ.get("CD_DEMO_STATE") == "running" or os.environ.get("CD_DEMO_LIVE") == "1":
                self.c["code"] = "ABCD2345EFGH"
                self.code_edit.setText("ABCD2345EFGH")
                self.c["ovl_on"] = True
                self.c["ovl_locked"] = True
                self.c["tel_on"] = True
                self.c["deck_on"] = True
                self.c["deck_lan"] = True
                for tk_ in ("ovl_on", "ovl_locked", "tel_on", "deck_on", "deck_lan"):
                    if tk_ in self.toggles:
                        self.toggles[tk_].setChecked(True)
                self.deck_srv.running = True
                self.deck_srv.url = "http://192.168.178.42:29430/?t=DEMO8K2A9X"
                self.tel_status = "live"
                self.tel_state = {
                    "in_game": True, "in_ship": True, "phase": "orbit",
                    "ship": "C2 Hercules", "system": "Stanton", "loc": "Seraphim Station",
                    "speed_ms": 240.0, "session_profit": 215000,
                    "contract": {"title": "Covalex Local Cargo (Medium)", "done": 3, "total": 5},
                }
                self.ovl_data = {
                    "active": {
                        "id": "demo-r1", "step": 0, "ship": "C2 Hercules", "profit": 384000,
                        "stops": [
                            {"name": "Seraphim Station"},
                            {"name": "Orison TDD"},
                            {"name": "Area18 TDD"},
                        ],
                    }
                }
                self.sc.running = True
                self.cur_state = (T("running_hot"), "good")
                self.last = (18, "Lorville", "15:42")
                self.logs = [
                    "15:42:18  " + T("sent_ok", n=18, st=" · Lorville"),
                    "15:41:02  " + T("started") + ", " + T("hk_x11") + " " + pretty_key(self.c["scan_key"]),
                    "15:40:55  " + T("engine_paddle"),
                ]
                self.render_state(); self.render_last(); self._sync_logbox()
                self._sync_tel_ui(); self._sync_ovl_ui(); self._sync_deck_ui(); self._sync_dashboard()
            else:
                self.logs = [
                    "15:53:30  " + T("ready"),
                    "15:53:29  " + T("engine_paddle"),
                ]
                self._sync_logbox()
            self._set_engine_pill(True)

        if not self.demo_mode and (minimized or "--was-running" in sys.argv):
            if CODE_RE.match(conf.get("code", "")):
                qt["QTimer"].singleShot(350, self.start_scanner)
            if minimized and not self.compact and not self.topmost:
                qt["QTimer"].singleShot(200, self.win.showMinimized)

    # ------------------------------------------------ System-Tray
    def _setup_tray(self):
        qt = self.qt
        try:
            if not qt["QSystemTrayIcon"].isSystemTrayAvailable():
                return
            if self._tray is None:
                self._tray = qt["QSystemTrayIcon"](self._icon, self.win)
                self._tray.setToolTip(T("title"))
                self._tray.activated.connect(lambda r: self._show_window() if r == qt["QSystemTrayIcon"].Trigger else None)
            menu = qt["QMenu"](self.win)
            a_open = qt["QAction"](T("tray_open"), menu); a_open.triggered.connect(self._show_window)
            a_scan = qt["QAction"](T("scan_now"), menu); a_scan.triggered.connect(lambda: self.sc.trigger("scan"))
            a_pin = qt["QAction"](T("tray_pin"), menu); a_pin.setCheckable(True); a_pin.setChecked(self.topmost)
            a_pin.triggered.connect(lambda ch: self.set_topmost(ch))
            a_cmp = qt["QAction"](T("tray_compact"), menu); a_cmp.setCheckable(True); a_cmp.setChecked(self.compact)
            a_cmp.triggered.connect(lambda ch: self.set_compact(ch))
            a_ovl = qt["QAction"](T("tray_ovl"), menu); a_ovl.setCheckable(True); a_ovl.setChecked(bool(self.c.get("ovl_on")))
            a_ovl.triggered.connect(lambda ch: self.set_ovl_on(ch))
            a_lck = qt["QAction"](T("tray_lock"), menu); a_lck.setCheckable(True); a_lck.setChecked(bool(self.c.get("ovl_locked", True)))
            a_lck.triggered.connect(lambda ch: self.set_ovl_locked(ch))
            a_quit = qt["QAction"](T("tray_quit"), menu); a_quit.triggered.connect(self.quit)
            for a in (a_open, a_scan): menu.addAction(a)
            menu.addSeparator()
            for a in (a_ovl, a_lck): menu.addAction(a)
            menu.addSeparator()
            for a in (a_pin, a_cmp): menu.addAction(a)
            menu.addSeparator()
            menu.addAction(a_quit)
            self._tray_act_pin = a_pin
            self._tray_act_cmp = a_cmp
            self._tray_act_ovl = a_ovl
            self._tray_act_lck = a_lck
            old_menu = self._tray.contextMenu()
            self._tray.setContextMenu(menu)
            if old_menu is not None and old_menu is not menu:
                old_menu.deleteLater()
            self._tray.show()
        except Exception:
            pass

    def _show_window(self):
        self.win.showNormal(); self.win.raise_(); self.win.activateWindow()
        self._sync_dashboard(force=True)
        if self.topmost or self.compact:
            self._apply_topmost_native(True)

    # ------------------------------------------------ Hilfs-Bausteine
    def _card(self, title=None, right_widget=None):
        qt = self.qt
        f = qt["QFrame"](); f.setObjectName("card")
        lay = qt["QVBoxLayout"](f)
        lay.setContentsMargins(16, 14, 16, 14)
        lay.setSpacing(8)
        if title or right_widget:
            hdr = qt["QHBoxLayout"](); hdr.setContentsMargins(0, 0, 0, 2); hdr.setSpacing(8)
            if title:
                tl = qt["QLabel"](title); tl.setObjectName("cardTitle")
                hdr.addWidget(tl, 0, qt["Qt"].AlignVCenter)
            hdr.addStretch(1)
            if right_widget:
                hdr.addWidget(right_widget, 0, qt["Qt"].AlignVCenter)
            lay.addLayout(hdr)
        return f, lay

    def _set_badge(self, w, text, kind):
        if w is None:
            return
        k = (str(text), str(kind), self.app_theme)
        wid = id(w)
        if self._badge_cache.get(wid) == k:
            return
        self._badge_cache[wid] = k
        w.setText(k[0])
        w.setStyleSheet(self._badge_style(kind))

    def _badge_style(self, kind):
        # Neutraler CargoDeck Standard (DESIGN_SYSTEM §1): nie matschige farbige Pill-Füllungen!
        bg, bd = C["panel2"], C["line2"]
        if kind == "good": fg = C["good"]
        elif kind == "warn": fg = C["warn"]
        elif kind == "bad": fg = C["bad"]
        else: fg = C["muted"]
        return (
            f"background-color: {bg}; color: {fg}; border: 1px solid {bd}; "
            f"border-radius: 6px; padding: 2px 9px; font-size: 12px; font-weight: 600;"
        )

    def _open_site(self):
        try:
            _spawn_reap(["xdg-open", self.c.get("url") or "https://sccargodeck.com"])
        except Exception:
            pass

    def _copy_cmd(self):
        self.qt["QGuiApplication"].clipboard().setText(f"{APP} --scan")
        if getattr(self, "copy_btn", None):
            self.copy_btn.setText(T("copied"))
            self.qt["QTimer"].singleShot(1600, lambda: self.copy_btn.setText(T("copy_cmd")) if getattr(self, "copy_btn", None) else None)

    # ------------------------------------------------ Aufbau (Desktop Flight Deck + Sidebar + Dual Theme)
    def _page_header(self, title_key, sub_key, right_widget=None):
        qt = self.qt; Qt = qt["Qt"]
        row = qt["QHBoxLayout"](); row.setContentsMargins(0, 0, 0, 4); row.setSpacing(12)
        col = qt["QVBoxLayout"](); col.setContentsMargins(0, 0, 0, 0); col.setSpacing(2)
        tl = qt["QLabel"](T(title_key)); tl.setObjectName("pageTitle")
        sl = qt["QLabel"](T(sub_key)); sl.setObjectName("pageSub"); sl.setWordWrap(True)
        col.addWidget(tl); col.addWidget(sl)
        row.addLayout(col, 1)
        if right_widget is not None:
            row.addWidget(right_widget, 0, Qt.AlignVCenter)
        return row

    def _two_col_body(self, left_stretch=1, right_stretch=1):
        qt = self.qt; Qt = qt["Qt"]
        row = qt["QHBoxLayout"](); row.setContentsMargins(0, 0, 0, 0); row.setSpacing(14)
        left_col = qt["QVBoxLayout"](); left_col.setContentsMargins(0, 0, 0, 0); left_col.setSpacing(14)
        right_col = qt["QVBoxLayout"](); right_col.setContentsMargins(0, 0, 0, 0); right_col.setSpacing(14)
        row.addLayout(left_col, left_stretch)
        row.addLayout(right_col, right_stretch)
        return row, left_col, right_col

    def _setting_row(self, key, title, desc, val, on_toggle=None):
        qt = self.qt; Qt = qt["Qt"]
        r = qt["QHBoxLayout"](); r.setContentsMargins(0, 0, 0, 0); r.setSpacing(14)
        tx = qt["QVBoxLayout"](); tx.setContentsMargins(0, 0, 0, 0); tx.setSpacing(2)
        tl = qt["QLabel"](title); tl.setObjectName("rowTitle"); tl.setWordWrap(True)
        tx.addWidget(tl)
        if desc:
            dl = qt["QLabel"](desc); dl.setObjectName("rowDesc"); dl.setWordWrap(True)
            tx.addWidget(dl)
        tx.addStretch(1)
        sw = qt["ToggleSwitch"](val)
        if on_toggle is not None:
            sw.toggled.connect(on_toggle)
        else:
            sw.toggled.connect(lambda _v: self.apply())
        self.toggles[key] = sw
        r.addLayout(tx, 1); r.addWidget(sw, 0, Qt.AlignTop)
        return r

    def _sheet_wrap(self, max_w=740):
        qt = self.qt; Qt = qt["Qt"]
        sa = qt["QScrollArea"]()
        sa.setWidgetResizable(True)
        sa.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        outer = qt["QWidget"](); outer.setObjectName("scrollInner")
        ol = qt["QHBoxLayout"](outer); ol.setContentsMargins(0, 0, 4, 8); ol.setSpacing(0)
        sheet = qt["QWidget"](); sheet.setObjectName("scrollInner")
        sheet.setMaximumWidth(max_w)
        lay = qt["QVBoxLayout"](sheet); lay.setContentsMargins(0, 0, 0, 0); lay.setSpacing(14)
        ol.addWidget(sheet, 1)
        ol.addStretch(0)
        sa.setWidget(outer)
        return sa, lay

    def _ov_toggle_tel(self, v):
        if "tel_on" in self.toggles:
            self.toggles["tel_on"].setChecked(bool(v))
        self.apply()

    def _ov_toggle_deck(self, v):
        if "deck_on" in self.toggles:
            self.toggles["deck_on"].setChecked(bool(v))
        self.apply()

    def build(self, rebuild=False):
        qt = self.qt
        Qt = qt["Qt"]
        self.toggles = {}
        self.ov_toggles = {}
        self.key_pills = {}
        self.rec_btns = {}
        self._badge_cache = {}
        self._style_cache = {}
        root = qt["QWidget"](); root.setObjectName("root")
        outer = qt["QVBoxLayout"](root); outer.setContentsMargins(0, 0, 0, 0); outer.setSpacing(0)

        self.mode_stack = qt["QStackedWidget"]()
        outer.addWidget(self.mode_stack)

        # ---- Vollansicht (Desktop Flight Deck: Top Bar + gegliederte Sidebar + klarer Arbeitsbereich)
        full = qt["QWidget"](); full.setObjectName("page")
        fl = qt["QVBoxLayout"](full); fl.setContentsMargins(0, 0, 0, 0); fl.setSpacing(0)

        # Obere Kopfzeile (56px, ruhig, 1px Trennlinie)
        hdr_bar = qt["QFrame"](); hdr_bar.setObjectName("headerBar")
        hdr_bar.setFixedHeight(56)
        hdr = qt["QHBoxLayout"](hdr_bar); hdr.setContentsMargins(16, 0, 16, 0); hdr.setSpacing(8)
        hdr.addWidget(qt["LogoMark"](36), 0, Qt.AlignVCenter)

        brand_w = qt["QWidget"]()
        brand = qt["QVBoxLayout"](brand_w); brand.setContentsMargins(2, 0, 0, 0); brand.setSpacing(1)
        b_row = qt["QHBoxLayout"](); b_row.setContentsMargins(0, 0, 0, 0); b_row.setSpacing(4)
        bl = qt["QLabel"]("Cargo"); bl.setObjectName("brandLeft")
        br = qt["QLabel"]("Deck"); br.setObjectName("brandRight")
        b_row.addWidget(bl); b_row.addWidget(br); b_row.addStretch(1)
        brand.addLayout(b_row)
        sub = qt["QLabel"](f"{T('subtitle')} · v{VERSION}"); sub.setObjectName("brandSub")
        brand.addWidget(sub)
        hdr.addWidget(brand_w, 1, Qt.AlignVCenter)

        # Sprachwahl DE | EN | FR
        lang_wrap = qt["QFrame"](); lang_wrap.setObjectName("langWrap")
        lang_wrap.setFixedHeight(32)
        ll = qt["QHBoxLayout"](lang_wrap); ll.setContentsMargins(2, 2, 2, 2); ll.setSpacing(2)
        for code in ("de", "en", "fr"):
            b = qt["QPushButton"](code.upper()); b.setObjectName("langBtn")
            b.setFixedSize(32, 26); b.setCursor(Qt.PointingHandCursor)
            b.setProperty("active", "true" if LANG == code else "false")
            b.clicked.connect(lambda _=False, lg=code: self.set_lang(lg))
            ll.addWidget(b)
        hdr.addWidget(lang_wrap, 0, Qt.AlignVCenter)

        # 1-Klick Theme-Wechsel Obsidian Dark <-> ROG Cyberpunk White
        self.theme_btn = qt["IconButton"]("sun" if self.app_theme == "dark" else "moon", 32, active=False)
        self.theme_btn.setToolTip(T("theme_to_light" if self.app_theme == "dark" else "theme_to_dark"))
        self.theme_btn.clicked.connect(self.toggle_app_theme)
        hdr.addWidget(self.theme_btn, 0, Qt.AlignVCenter)

        # Nadel-Button (Immer im Vordergrund)
        self.pin_btn = qt["IconButton"]("pin", 32, active=self.topmost)
        self.pin_btn.setToolTip(T("pin_off_tip" if self.topmost else "pin_on_tip"))
        self.pin_btn.clicked.connect(lambda: self.set_topmost(not self.topmost))
        hdr.addWidget(self.pin_btn, 0, Qt.AlignVCenter)

        # Kompakt-Button (schwebende Mini-Karte)
        self.compact_btn = qt["IconButton"]("compact", 32, active=False)
        self.compact_btn.setToolTip(T("compact_tip"))
        self.compact_btn.clicked.connect(lambda: self.set_compact(True))
        hdr.addWidget(self.compact_btn, 0, Qt.AlignVCenter)

        fl.addWidget(hdr_bar)
        fl.addWidget(self._hdiv())

        # Hauptbereich: Linke gegliederte Sidebar (216px) | 1px Trenner | Rechter Content
        body = qt["QHBoxLayout"](); body.setContentsMargins(0, 0, 0, 0); body.setSpacing(0)

        sidebar = qt["QFrame"](); sidebar.setObjectName("sidebar")
        sidebar.setFixedWidth(216)
        sbl = qt["QVBoxLayout"](sidebar); sbl.setContentsMargins(12, 10, 12, 14); sbl.setSpacing(2)

        self.nav_btns = []
        nav_groups = [
            ("sec_start", [
                (0, "nav_overview", "overview"),
            ]),
            ("sec_modules", [
                (1, "nav_overlay", "overlay"),
                (2, "nav_telemetry", "telemetry"),
                (3, "nav_deck", "deck"),
            ]),
            ("sec_system", [
                (4, "nav_scanner", "scanner"),
                (5, "nav_help_sys", "help"),
            ]),
        ]
        for g_idx, (sec_key, items) in enumerate(nav_groups):
            if g_idx > 0:
                sbl.addSpacing(8)
            slbl = qt["QLabel"](T(sec_key)); slbl.setObjectName("sideSection")
            sbl.addWidget(slbl)
            for pg_idx, nkey, nico in items:
                nb = qt["SideNavButton"](T(nkey), nico)
                nb.clicked.connect(lambda _=False, i=pg_idx: self.show_page(i))
                sbl.addWidget(nb)
                self.nav_btns.append(nb)

        sbl.addStretch(1)
        sbl.addWidget(self._hdiv())
        sbl.addSpacing(8)

        # Ruhiger Sidebar-Statusfuß (klickbar zum Kopplungscode)
        sf_row = qt["QHBoxLayout"](); sf_row.setContentsMargins(6, 0, 6, 0); sf_row.setSpacing(6)
        self.side_pair_dot = qt["StatusDot"](10)
        self.side_pair_lbl = qt["QLabel"](T("pair_missing")); self.side_pair_lbl.setObjectName("fieldLabel")
        sf_row.addWidget(self.side_pair_dot, 0, Qt.AlignVCenter)
        sf_row.addWidget(self.side_pair_lbl, 1)
        sbl.addLayout(sf_row)

        self.side_eng_lbl = qt["QLabel"]("OCR: " + T("engine_load")); self.side_eng_lbl.setObjectName("hint")
        self.side_eng_lbl.setContentsMargins(6, 0, 6, 2)
        sbl.addWidget(self.side_eng_lbl)

        sf_link = qt["QPushButton"](T("open_site")); sf_link.setObjectName("linkBtn")
        sf_link.setContentsMargins(6, 0, 0, 0); sf_link.setCursor(Qt.PointingHandCursor)
        sf_link.clicked.connect(self._open_site)
        sbl.addWidget(sf_link)

        body.addWidget(sidebar)
        vdiv = qt["QFrame"](); vdiv.setObjectName("vdivider")
        body.addWidget(vdiv)

        # Rechter Hauptbereich
        main_w = qt["QWidget"](); main_w.setObjectName("page")
        ml = qt["QVBoxLayout"](main_w); ml.setContentsMargins(24, 18, 22, 14); ml.setSpacing(0)

        # Kompaktes 1-Klick-Update-Banner
        self.upd_banner = qt["QFrame"](); self.upd_banner.setObjectName("bannerWarn")
        ubl = qt["QHBoxLayout"](self.upd_banner); ubl.setContentsMargins(14, 12, 14, 12); ubl.setSpacing(12)
        utx = qt["QVBoxLayout"](); utx.setContentsMargins(0, 0, 0, 0); utx.setSpacing(2)
        self.upd_b_title = qt["QLabel"](""); self.upd_b_title.setObjectName("updTitle")
        self.upd_b_sub = qt["QLabel"](""); self.upd_b_sub.setObjectName("updSub"); self.upd_b_sub.setWordWrap(True)
        utx.addWidget(self.upd_b_title); utx.addWidget(self.upd_b_sub)
        ubl.addLayout(utx, 1)
        self.upd_b_btn = qt["QPushButton"](T("upd_btn")); self.upd_b_btn.setObjectName("smallBtn")
        self.upd_b_btn.setFixedHeight(32); self.upd_b_btn.setCursor(Qt.PointingHandCursor)
        self.upd_b_btn.clicked.connect(self.start_update)
        ubl.addWidget(self.upd_b_btn, 0, Qt.AlignVCenter)
        self.upd_banner.hide()
        ml.addWidget(self.upd_banner)
        self.upd_gap = qt["QWidget"](); self.upd_gap.setFixedHeight(12); self.upd_gap.hide()
        ml.addWidget(self.upd_gap)

        # "Was ist neu"-Karte
        self.news_card = qt["QFrame"](); self.news_card.setObjectName("bannerGood")
        ncl = qt["QVBoxLayout"](self.news_card); ncl.setContentsMargins(16, 12, 14, 12); ncl.setSpacing(6)
        nhdr = qt["QHBoxLayout"](); nhdr.setContentsMargins(0, 0, 0, 4); nhdr.setSpacing(8)
        ntitle = qt["QLabel"](T("news_title", v=VERSION)); ntitle.setObjectName("newsTitle")
        nok = qt["QPushButton"](T("news_ok")); nok.setObjectName("smallBtn")
        nok.setFixedHeight(28); nok.setCursor(Qt.PointingHandCursor)
        nok.clicked.connect(self.dismiss_news)
        nhdr.addWidget(ntitle, 1); nhdr.addWidget(nok)
        ncl.addLayout(nhdr)
        for line in self._current_notes():
            nr = qt["QHBoxLayout"](); nr.setContentsMargins(0, 0, 0, 0); nr.setSpacing(8)
            nd = qt["QLabel"]("·"); nd.setObjectName("newsDot")
            nt = qt["QLabel"](line); nt.setObjectName("newsLine"); nt.setWordWrap(True)
            nr.addWidget(nd, 0, Qt.AlignTop); nr.addWidget(nt, 1)
            ncl.addLayout(nr)
        self.news_card.setVisible(self.show_news)
        ml.addWidget(self.news_card)
        self.news_gap = qt["QWidget"](); self.news_gap.setFixedHeight(12); self.news_gap.setVisible(self.show_news)
        ml.addWidget(self.news_gap)

        # 6 logisch geordnete Inhaltsseiten
        self.page_stack = qt["QStackedWidget"]()
        self.page_stack.addWidget(self.build_overview())        # 0: Übersicht (Cockpit)
        self.page_stack.addWidget(self.build_overlay_page())    # 1: Ingame Overlay
        self.page_stack.addWidget(self.build_telemetry_page())  # 2: Telemetrie & Sync
        self.page_stack.addWidget(self.build_deck_page())       # 3: Handy & Tablet
        self.page_stack.addWidget(self.build_scanner())         # 4: Verbindung & App
        self.page_stack.addWidget(self.build_help_page())       # 5: Hilfe & Updates
        ml.addWidget(self.page_stack, 1)

        body.addWidget(main_w, 1)
        fl.addLayout(body, 1)

        self.mode_stack.addWidget(full)
        self.mode_stack.addWidget(self.build_mini())

        self.win.setCentralWidget(root)
        self.show_page(self.page)
        self._apply_window_mode(initial=True, preserve_size=rebuild)
        self.render_state()
        self.render_last()
        self.render_update_ui()
        self._sync_logbox()
        self.show_engine()
        self._sync_tel_ui()
        self._sync_ovl_ui()
        self._sync_deck_ui()
        self._sync_dashboard(force=True)
        if self.overlay is not None:
            self.overlay._sync_visibility()
            self.overlay._sync_hover_timer()
            self.overlay._layout_key = None
            self.overlay._vis_key = None
            self.overlay._relayout()

    def _scroll_wrap(self):
        qt = self.qt; Qt = qt["Qt"]
        sa = qt["QScrollArea"]()
        sa.setWidgetResizable(True)
        sa.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        inner = qt["QWidget"](); inner.setObjectName("scrollInner")
        lay = qt["QVBoxLayout"](inner); lay.setContentsMargins(0, 0, 4, 4); lay.setSpacing(14)
        sa.setWidget(inner)
        return sa, lay

    # ---- Seite 0: Übersicht (3 ruhige Zonen: Scanner Hero | 3 direkt schaltbare Module | Letzter Scan & Verlauf)
    def build_overview(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._scroll_wrap()
        lay.addLayout(self._page_header("nav_overview", "pg_ov_sub"))

        # Zone 1: Scanner Aktionsleiste (1 klare Karte, keine Doppelung)
        self.hero_card = qt["QFrame"](); self.hero_card.setObjectName("card")
        hl = qt["QVBoxLayout"](self.hero_card); hl.setContentsMargins(18, 16, 18, 16); hl.setSpacing(12)

        hero_main = qt["QHBoxLayout"](); hero_main.setContentsMargins(0, 0, 0, 0); hero_main.setSpacing(14)
        hero_tx = qt["QVBoxLayout"](); hero_tx.setContentsMargins(0, 0, 0, 0); hero_tx.setSpacing(5)

        top = qt["QHBoxLayout"](); top.setContentsMargins(0, 0, 0, 0); top.setSpacing(8)
        self.dot_big = qt["StatusDot"](12)
        self.st_title = qt["QLabel"](""); self.st_title.setObjectName("heroTitle")
        self.st_badge = qt["QLabel"](T("badge_idle")); self.st_badge.setFixedHeight(24)
        self.hero_kbd = qt["QLabel"](pretty_key(self.c["scan_key"])); self.hero_kbd.setObjectName("kbd")
        self.hero_kbd.setFixedHeight(24)
        top.addWidget(self.dot_big, 0, Qt.AlignVCenter)
        top.addWidget(self.st_title, 0, Qt.AlignVCenter)
        top.addWidget(self.st_badge, 0, Qt.AlignVCenter)
        top.addWidget(self.hero_kbd, 0, Qt.AlignVCenter)
        top.addStretch(1)
        hero_tx.addLayout(top)

        self.st_sub = qt["QLabel"](""); self.st_sub.setObjectName("heroSub"); self.st_sub.setWordWrap(True)
        hero_tx.addWidget(self.st_sub)
        hero_main.addLayout(hero_tx, 1)

        # Primary + Secondary sauber rechts ausgerichtet
        self.startbtn = qt["VecButton"](T("start"), "play")
        self.startbtn.setObjectName("primaryBtn"); self.startbtn.setFixedHeight(38); self.startbtn.setMinimumWidth(134)
        self.startbtn.setCursor(Qt.PointingHandCursor); self.startbtn.clicked.connect(self.toggle_run)
        scanbtn = qt["VecButton"](T("scan_now"), "scan")
        scanbtn.setObjectName("secBtn"); scanbtn.setFixedHeight(38); scanbtn.setMinimumWidth(144)
        scanbtn.setCursor(Qt.PointingHandCursor); scanbtn.clicked.connect(lambda: self.sc.trigger("scan"))
        hero_main.addWidget(self.startbtn, 0, Qt.AlignVCenter)
        hero_main.addWidget(scanbtn, 0, Qt.AlignVCenter)
        hl.addLayout(hero_main)

        # Warnhinweis nur sichtbar, wenn noch kein Kopplungscode eingetragen ist (neutraler CargoDeck Stil)
        self.hero_warn = qt["QFrame"](); self.hero_warn.setObjectName("warnStrip")
        hwl = qt["QHBoxLayout"](self.hero_warn); hwl.setContentsMargins(12, 8, 12, 8); hwl.setSpacing(8)
        hw_dot = qt["StatusDot"](10); hw_dot.set_kind("warn")
        hw_t = qt["QLabel"](T("hero_need_code")); hw_t.setObjectName("rowTitle"); hw_t.setWordWrap(True)
        hw_btn = qt["QPushButton"](T("hero_enter_code")); hw_btn.setObjectName("linkBtn")
        hw_btn.setCursor(Qt.PointingHandCursor); hw_btn.clicked.connect(lambda: self.show_page(4))
        hwl.addWidget(hw_dot, 0, Qt.AlignVCenter); hwl.addWidget(hw_t, 1); hwl.addWidget(hw_btn, 0, Qt.AlignVCenter)
        self.hero_warn.hide()
        hl.addWidget(self.hero_warn)
        lay.addWidget(self.hero_card)

        # Zone 2: Deine 3 Module direkt mit echtem An/Aus Schalter
        mod_lbl = qt["QLabel"](T("sec_modules")); mod_lbl.setObjectName("secLabel")
        lay.addWidget(mod_lbl)

        mods_row = qt["QHBoxLayout"](); mods_row.setContentsMargins(0, 0, 0, 0); mods_row.setSpacing(12)

        # Modul 1: Ingame Overlay
        m_ov = qt["QFrame"](); m_ov.setObjectName("card")
        m_ov.setMinimumHeight(148)
        mol = qt["QVBoxLayout"](m_ov); mol.setContentsMargins(16, 14, 16, 14); mol.setSpacing(8)
        mo_top = qt["QHBoxLayout"](); mo_top.setSpacing(8)
        mo_t = qt["QLabel"](T("tile_ovl")); mo_t.setObjectName("modTitle")
        sw_ov = qt["ToggleSwitch"](bool(self.c.get("ovl_on", False)))
        sw_ov.toggled.connect(lambda v: self.set_ovl_on(v))
        self.ov_toggles["ovl_on"] = sw_ov
        mo_top.addWidget(mo_t, 1); mo_top.addWidget(sw_ov, 0, Qt.AlignVCenter)
        mol.addLayout(mo_top)
        self.mod_ov_val = qt["QLabel"](T("mod_ovl_off")); self.mod_ov_val.setObjectName("modVal"); self.mod_ov_val.setWordWrap(True)
        self.mod_ov_sub = qt["QLabel"](""); self.mod_ov_sub.setObjectName("modMeta"); self.mod_ov_sub.setWordWrap(True)
        mol.addWidget(self.mod_ov_val); mol.addWidget(self.mod_ov_sub); mol.addStretch(1)
        mo_bot = qt["QHBoxLayout"](); mo_bot.setSpacing(8)
        self.ovl_lock_btn = qt["QPushButton"](T("ovl_lock_on" if self.c.get("ovl_locked", True) else "ovl_lock_off"))
        self.ovl_lock_btn.setObjectName("smallBtn"); self.ovl_lock_btn.setFixedHeight(28); self.ovl_lock_btn.setCursor(Qt.PointingHandCursor)
        self.ovl_lock_btn.clicked.connect(lambda: self.set_ovl_locked(not bool(self.c.get("ovl_locked", True))))
        mo_lnk = qt["QPushButton"](T("mod_configure")); mo_lnk.setObjectName("linkBtn"); mo_lnk.setCursor(Qt.PointingHandCursor)
        mo_lnk.clicked.connect(lambda: self.show_page(1))
        mo_bot.addWidget(self.ovl_lock_btn, 0, Qt.AlignVCenter); mo_bot.addStretch(1); mo_bot.addWidget(mo_lnk, 0, Qt.AlignVCenter)
        mol.addLayout(mo_bot)
        mods_row.addWidget(m_ov, 1)

        # Modul 2: SC 5.0 Telemetrie (inkl. Live Schiff / Ort / Gewinn!)
        m_tl = qt["QFrame"](); m_tl.setObjectName("card")
        m_tl.setMinimumHeight(148)
        mtl = qt["QVBoxLayout"](m_tl); mtl.setContentsMargins(16, 14, 16, 14); mtl.setSpacing(8)
        mt_top = qt["QHBoxLayout"](); mt_top.setSpacing(8)
        mt_t = qt["QLabel"](T("tile_tel")); mt_t.setObjectName("modTitle")
        sw_tl = qt["ToggleSwitch"](bool(self.c.get("tel_on", False)))
        sw_tl.toggled.connect(self._ov_toggle_tel)
        self.ov_toggles["tel_on"] = sw_tl
        mt_top.addWidget(mt_t, 1); mt_top.addWidget(sw_tl, 0, Qt.AlignVCenter)
        mtl.addLayout(mt_top)
        self.mod_tl_val = qt["QLabel"](T("mod_tel_idle")); self.mod_tl_val.setObjectName("modVal"); self.mod_tl_val.setWordWrap(True)
        self.mod_tl_sub = qt["QLabel"](""); self.mod_tl_sub.setObjectName("modMeta"); self.mod_tl_sub.setWordWrap(True)
        mtl.addWidget(self.mod_tl_val); mtl.addWidget(self.mod_tl_sub); mtl.addStretch(1)
        mt_bot = qt["QHBoxLayout"](); mt_bot.setSpacing(8)
        self.tel_dash_pill = qt["QLabel"](T("tel_st_off")); self.tel_dash_pill.setFixedHeight(24)
        self.tel_dash_pill.setStyleSheet(self._badge_style("muted"))
        mt_lnk = qt["QPushButton"](T("mod_setup")); mt_lnk.setObjectName("linkBtn"); mt_lnk.setCursor(Qt.PointingHandCursor)
        mt_lnk.clicked.connect(lambda: self.show_page(2))
        mt_bot.addWidget(self.tel_dash_pill, 0, Qt.AlignVCenter); mt_bot.addStretch(1); mt_bot.addWidget(mt_lnk, 0, Qt.AlignVCenter)
        mtl.addLayout(mt_bot)
        mods_row.addWidget(m_tl, 1)

        # Modul 3: Handy & Tablet Deck
        m_dk = qt["QFrame"](); m_dk.setObjectName("card")
        m_dk.setMinimumHeight(148)
        mdl = qt["QVBoxLayout"](m_dk); mdl.setContentsMargins(16, 14, 16, 14); mdl.setSpacing(8)
        md_top = qt["QHBoxLayout"](); md_top.setSpacing(8)
        md_t = qt["QLabel"](T("tile_deck")); md_t.setObjectName("modTitle")
        sw_dk = qt["ToggleSwitch"](bool(self.c.get("deck_on", False)))
        sw_dk.toggled.connect(self._ov_toggle_deck)
        self.ov_toggles["deck_on"] = sw_dk
        md_top.addWidget(md_t, 1); md_top.addWidget(sw_dk, 0, Qt.AlignVCenter)
        mdl.addLayout(md_top)
        self.mod_dk_val = qt["QLabel"](T("mod_dk_idle")); self.mod_dk_val.setObjectName("modVal"); self.mod_dk_val.setWordWrap(True)
        self.mod_dk_sub = qt["QLabel"](""); self.mod_dk_sub.setObjectName("modMeta"); self.mod_dk_sub.setWordWrap(True)
        mdl.addWidget(self.mod_dk_val); mdl.addWidget(self.mod_dk_sub); mdl.addStretch(1)
        md_bot = qt["QHBoxLayout"](); md_bot.setSpacing(8)
        self.deck_dash_pill = qt["QLabel"](T("tile_off")); self.deck_dash_pill.setFixedHeight(24)
        self.deck_dash_pill.setStyleSheet(self._badge_style("muted"))
        md_lnk = qt["QPushButton"](T("mod_open_qr")); md_lnk.setObjectName("linkBtn"); md_lnk.setCursor(Qt.PointingHandCursor)
        md_lnk.clicked.connect(lambda: self.show_page(3))
        md_bot.addWidget(self.deck_dash_pill, 0, Qt.AlignVCenter); md_bot.addStretch(1); md_bot.addWidget(md_lnk, 0, Qt.AlignVCenter)
        mdl.addLayout(md_bot)
        mods_row.addWidget(m_dk, 1)

        lay.addLayout(mods_row)

        # Zone 3: Letzter Scan (links) | Verlauf (rechts)
        bot_row, bot_l, bot_r = self._two_col_body(2, 3)

        site_link = qt["QPushButton"](T("open_site")); site_link.setObjectName("linkBtn")
        site_link.setCursor(Qt.PointingHandCursor); site_link.clicked.connect(self._open_site)
        last_card, ll = self._card(T("last_title"), site_link)
        self.last_t = qt["QLabel"](T("last_none")); self.last_t.setObjectName("lastTitle"); self.last_t.setWordWrap(True)
        self.last_s = qt["QLabel"](""); self.last_s.setObjectName("lastSub"); self.last_s.setWordWrap(True)
        self.last_s.hide()
        ll.addWidget(self.last_t); ll.addWidget(self.last_s); ll.addStretch(1)
        bot_l.addWidget(last_card, 1)

        self.eng_pill = qt["QLabel"](T("engine_load")); self.eng_pill.setFixedHeight(24)
        self.eng_pill.setStyleSheet(self._badge_style("muted"))
        log_card, lg = self._card(T("log"), self.eng_pill)
        self.logbox = qt["QPlainTextEdit"](); self.logbox.setObjectName("logView")
        self.logbox.setReadOnly(True)
        self.logbox.setMinimumHeight(130)
        self.logbox.setSizePolicy(qt["QSizePolicy"].Expanding, qt["QSizePolicy"].Ignored)
        lg.addWidget(self.logbox, 1)
        bot_r.addWidget(log_card, 1)

        lay.addLayout(bot_row, 1)
        return sa

    # ---- Seite 1: Ingame Overlay (Links: Basis + Overlay-Tasten | Rechts: 16:9 Live Vorschau + Schutz & Modi)
    def build_overlay_page(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._scroll_wrap()
        lay.addLayout(self._page_header("nav_overlay", "pg_ovl_sub"))

        cols, col_l, col_r = self._two_col_body(1, 1)
        col_l.setSpacing(12); col_r.setSpacing(12)

        # Links 1: Darstellung & Position (Wichtigstes zuerst!)
        c_pos, pos_l = self._card(T("ovl_base_card"))
        pos_l.setSpacing(10)
        pos_l.addLayout(self._setting_row("ovl_on", T("r_ovl_on_t"), T("r_ovl_on_d"), bool(self.c.get("ovl_on", False)), lambda v: self.set_ovl_on(v)))
        pos_l.addWidget(self._hdiv())
        pos_l.addLayout(self._setting_row("ovl_locked", T("r_ovl_lck_t"), T("r_ovl_lck_d"), bool(self.c.get("ovl_locked", True)), lambda v: self.set_ovl_locked(v)))
        pos_l.addWidget(self._hdiv())

        z_lbl = qt["QLabel"](T("ov_zone")); z_lbl.setObjectName("fieldLabel")
        self.zone_map = {
            T("zone_mid_right"): "mid_right", T("zone_top_left"): "top_left",
            T("zone_mid_left"): "mid_left", T("zone_bot_right"): "bot_right",
            T("zone_uw_left"): "uw_left", T("zone_uw_right"): "uw_right",
            T("zone_custom"): "custom",
        }
        self.ovl_zone_cb = qt["StyledComboBox"]()
        self.ovl_zone_cb.addItems(list(self.zone_map.keys()))
        cur_z = next((k for k, v in self.zone_map.items() if v == self.c.get("ovl_zone", "mid_right")), T("zone_mid_right"))
        self.ovl_zone_cb.setCurrentText(cur_z)
        self.ovl_zone_cb.activated.connect(lambda _i: self._on_ovl_zone_changed())
        pos_l.addWidget(z_lbl); pos_l.addWidget(self.ovl_zone_cb)

        screens = qt["QGuiApplication"].screens()
        self.ovl_mon_cb = None; self.ovl_mon_map = {}
        if len(screens) > 1:
            ml_o = qt["QLabel"](T("ov_mon")); ml_o.setObjectName("fieldLabel")
            self.ovl_mon_map = {T("ov_mon_auto"): "auto"}
            saved_m = str(self.c.get("ovl_monitor", "auto"))
            cur_m = T("ov_mon_auto")
            for si, sc in enumerate(screens):
                g = sc.geometry()
                lbl_m = f"Monitor {si + 1}: {sc.name()} ({g.width()}×{g.height()})"
                self.ovl_mon_map[lbl_m] = sc.name()
                if saved_m == sc.name() or (saved_m.isdigit() and int(saved_m) == si):
                    cur_m = lbl_m
            self.ovl_mon_cb = qt["StyledComboBox"]()
            self.ovl_mon_cb.addItems(list(self.ovl_mon_map.keys()))
            self.ovl_mon_cb.setCurrentText(cur_m)
            self.ovl_mon_cb.currentIndexChanged.connect(lambda _i: self._on_ovl_zone_changed())
            pos_l.addWidget(ml_o); pos_l.addWidget(self.ovl_mon_cb)

        th_row = qt["QHBoxLayout"](); th_row.setSpacing(8)
        th_lbl = qt["QLabel"](T("ovl_theme")); th_lbl.setObjectName("rowTitle")
        th_wrap = qt["QFrame"](); th_wrap.setObjectName("langWrap"); th_wrap.setFixedHeight(32)
        thl = qt["QHBoxLayout"](th_wrap); thl.setContentsMargins(2, 2, 2, 2); thl.setSpacing(2)
        self.ovl_theme_btns = {}
        cur_th = "light" if self.c.get("ovl_theme") == "light" else "dark"
        for tk_, tlb in (("dark", T("ovl_dark")), ("light", T("ovl_light"))):
            tb = qt["QPushButton"](tlb); tb.setObjectName("langBtn")
            tb.setFixedHeight(26); tb.setMinimumWidth(94); tb.setCursor(Qt.PointingHandCursor)
            tb.setProperty("active", "true" if cur_th == tk_ else "false")
            tb.clicked.connect(lambda _=False, v=tk_: self._set_ovl_theme(v))
            thl.addWidget(tb); self.ovl_theme_btns[tk_] = tb
        th_row.addWidget(th_lbl, 1); th_row.addWidget(th_wrap)
        pos_l.addLayout(th_row)

        op_val = max(30, min(98, int(self.c.get("ovl_opacity", 60) or 60)))
        self.ovl_op_lbl = qt["QLabel"](T("ovl_op", p=op_val, t=100 - op_val)); self.ovl_op_lbl.setObjectName("fieldLabel")
        self.ovl_op_sl = qt["QSlider"](Qt.Horizontal)
        self.ovl_op_sl.setRange(30, 98); self.ovl_op_sl.setValue(op_val)
        self.ovl_op_sl.valueChanged.connect(self._on_ovl_opacity)
        pos_l.addWidget(self.ovl_op_lbl); pos_l.addWidget(self.ovl_op_sl)
        col_l.addWidget(c_pos)

        # Links 2: Overlay-Tasten (gehören direkt zum Overlay!)
        sys_k_btn = None
        if os.environ.get("WAYLAND_DISPLAY"):
            sys_k_btn = qt["QPushButton"](T("ov_sys_keys")); sys_k_btn.setObjectName("smallBtn")
            sys_k_btn.setFixedHeight(26); sys_k_btn.setCursor(Qt.PointingHandCursor)
            sys_k_btn.clicked.connect(lambda: self.sc.portal.configure())
        c_okey, okl = self._card(T("ovl_keys_card"), sys_k_btn)
        okl.setSpacing(8)
        for idx, (kname, klb, kval) in enumerate((
            ("ovl_key", T("k_ovl"), self.c.get("ovl_key") or "<ctrl>+<alt>+o"),
            ("lock_key", T("k_lock"), self.c.get("lock_key") or "<ctrl>+<alt>+l"),
            ("peek_key", T("k_peek"), self.c.get("peek_key") or "<f8>"),
        )):
            if idx > 0: okl.addWidget(self._hdiv())
            kr = qt["QHBoxLayout"](); kr.setSpacing(8)
            klbl = qt["QLabel"](klb); klbl.setObjectName("rowTitle")
            kp = qt["QLabel"](pretty_key(kval)); kp.setObjectName("kbd")
            rb = qt["QPushButton"](T("record")); rb.setObjectName("smallBtn")
            rb.setFixedHeight(28); rb.setCursor(Qt.PointingHandCursor)
            rb.clicked.connect(lambda _=False, n=kname: self.start_record(n))
            self.key_pills[kname] = kp
            self.rec_btns[kname] = rb
            kr.addWidget(klbl, 1); kr.addWidget(kp); kr.addWidget(rb)
            okl.addLayout(kr)
        col_l.addWidget(c_okey)
        col_l.addStretch(1)

        # Rechts 1: Positions-Schema + 1-Klick Echt-Test direkt auf dem Monitor
        self.ovl_test_btn = qt["QPushButton"](T("ovl_test_off" if self._ovl_test_on else "ovl_test_on"))
        self.ovl_test_btn.setObjectName("smallBtn"); self.ovl_test_btn.setFixedHeight(26)
        self.ovl_test_btn.setCursor(Qt.PointingHandCursor)
        self.ovl_test_btn.clicked.connect(self._toggle_ovl_test)
        c_prev, pl = self._card(T("ovl_prev_card"), self.ovl_test_btn)
        pl.setSpacing(8)
        self.ovl_preview = qt["OverlayPreviewWidget"]()
        self.ovl_preview.setFixedHeight(134)
        pl.addWidget(self.ovl_preview)

        tm_row = qt["QHBoxLayout"](); tm_row.setSpacing(8)
        tm_wrap = qt["QFrame"](); tm_wrap.setObjectName("langWrap"); tm_wrap.setFixedHeight(30)
        tml = qt["QHBoxLayout"](tm_wrap); tml.setContentsMargins(2, 2, 2, 2); tml.setSpacing(2)
        self.ovl_test_mode_btns = {}
        for mk, mlb in (("orbit", T("ovl_m_orbit")), ("qt", T("ovl_m_qt")), ("grid", T("ovl_m_grid"))):
            mb = qt["QPushButton"](mlb); mb.setObjectName("langBtn")
            mb.setFixedHeight(24); mb.setCursor(Qt.PointingHandCursor)
            mb.setProperty("active", "true" if self._ovl_test_phase == mk else "false")
            mb.clicked.connect(lambda _=False, m=mk: self._set_ovl_test_phase(m))
            tml.addWidget(mb, 1); self.ovl_test_mode_btns[mk] = mb
        tm_row.addWidget(tm_wrap, 1)
        pl.addLayout(tm_row)

        # Schiffs-Auswahl für den 3D Ladeplan Test (nur sichtbar wenn Ladeplan aktiv)
        self.ovl_ship_wrap = qt["QFrame"](); self.ovl_ship_wrap.setObjectName("langWrap"); self.ovl_ship_wrap.setFixedHeight(28)
        shl = qt["QHBoxLayout"](self.ovl_ship_wrap); shl.setContentsMargins(2, 2, 2, 2); shl.setSpacing(2)
        self.ovl_test_ship_btns = {}
        for sk, slb in (("deck", "C2 Hercules"), ("hull", "Hull C"), ("cat", "Caterpillar")):
            sb = qt["QPushButton"](slb); sb.setObjectName("langBtn")
            sb.setFixedHeight(22); sb.setCursor(Qt.PointingHandCursor)
            sb.setProperty("active", "true" if self._ovl_test_ship == sk else "false")
            sb.clicked.connect(lambda _=False, s=sk: self._set_ovl_test_ship(s))
            shl.addWidget(sb, 1); self.ovl_test_ship_btns[sk] = sb
        self.ovl_ship_wrap.setVisible(self._ovl_test_phase == "grid")
        pl.addWidget(self.ovl_ship_wrap)

        th_hint = qt["QLabel"](T("ovl_test_hint")); th_hint.setObjectName("hint"); th_hint.setWordWrap(True)
        pl.addWidget(th_hint)
        col_r.addWidget(c_prev)

        # Rechts 2: Kern-Schutzfunktionen (direkt sichtbar)
        c_prot, prl = self._card(T("ovl_prot_card"))
        prl.setSpacing(10)
        prl.addLayout(self._setting_row("ovl_ship_bar", T("r_ovl_ship_t"), T("r_ovl_ship_d"), bool(self.c.get("ovl_ship_bar", True))))
        prl.addWidget(self._hdiv())
        prl.addLayout(self._setting_row("ovl_ghost", T("r_ovl_ghost_t"), T("r_ovl_ghost_d"), bool(self.c.get("ovl_ghost", True))))
        prl.addWidget(self._hdiv())
        prl.addLayout(self._setting_row("ovl_autohide", T("r_ovl_hide_t"), T("r_ovl_hide_d"), bool(self.c.get("ovl_autohide", True))))
        col_r.addWidget(c_prot)

        # Rechts 3: Erweiterte Modi (einklappbar, standardmäßig zu!)
        col_oadv = qt["CollapsibleSection"](T("col_ovl_adv_t"), T("col_ovl_adv_s"), expanded=False)
        adv_rows = [
            ("ovl_zen", T("r_ovl_zen_t"), T("r_ovl_zen_d"), bool(self.c.get("ovl_zen", False))),
            ("ovl_oled", T("r_ovl_oled_t"), T("r_ovl_oled_d"), bool(self.c.get("ovl_oled", False))),
            ("audio_copilot", T("r_audio_t"), T("r_audio_d"), bool(self.c.get("audio_copilot", True))),
        ]
        for idx, (key, title, desc, val) in enumerate(adv_rows):
            if idx > 0: col_oadv.body_layout.addWidget(self._hdiv())
            col_oadv.body_layout.addLayout(self._setting_row(key, title, desc, val))
        col_r.addWidget(col_oadv)
        col_r.addStretch(1)

        lay.addLayout(cols)
        lay.addStretch(1)
        return sa

    # ---- Seite 2: Telemetrie & Sync (ruhiger 1-Spalten-Settings-Flow, max 740px, kein Zick-Zack!)
    def build_telemetry_page(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._sheet_wrap(740)
        lay.addLayout(self._page_header("nav_telemetry", "pg_tel_sub"))

        # 1. SC 5.0 Verbindung
        self.tel_pill = qt["QLabel"](T("tel_st_off")); self.tel_pill.setFixedHeight(24)
        self.tel_pill.setStyleSheet(self._badge_style("muted"))
        c_tel, tl_lay = self._card(T("tel_card"), self.tel_pill)
        tl_lay.setSpacing(10)
        tl_lay.addLayout(self._setting_row("tel_on", T("r_tel_on_t"), T("r_tel_on_d"), bool(self.c.get("tel_on", False))))
        tl_lay.addWidget(self._hdiv())

        pw_unit = qt["QHBoxLayout"](); pw_unit.setSpacing(14)
        pw_col = qt["QVBoxLayout"](); pw_col.setSpacing(5)
        lpw = qt["QLabel"](T("tel_pass")); lpw.setObjectName("fieldLabel")
        pw_row = qt["QHBoxLayout"](); pw_row.setSpacing(8)
        self.tel_pass_edit = qt["QLineEdit"](str(self.c.get("tel_pass") or ""))
        self.tel_pass_edit.setEchoMode(qt["QLineEdit"].Password)
        self.tel_pass_edit.setPlaceholderText(T("tel_pass_ph"))
        self.tel_pass_edit.setMaxLength(128)
        self.tel_pass_edit.editingFinished.connect(self.apply)
        self._pw_shown = False
        self.pw_eye_btn = qt["QPushButton"](T("ovl_show_pw")); self.pw_eye_btn.setObjectName("smallBtn")
        self.pw_eye_btn.setFixedHeight(34); self.pw_eye_btn.setCursor(Qt.PointingHandCursor)
        self.pw_eye_btn.clicked.connect(self._toggle_pw_vis)
        pw_row.addWidget(self.tel_pass_edit, 1); pw_row.addWidget(self.pw_eye_btn)
        pw_col.addWidget(lpw); pw_col.addLayout(pw_row)

        unit_col = qt["QVBoxLayout"](); unit_col.setSpacing(5)
        ulbl = qt["QLabel"](T("tel_unit")); ulbl.setObjectName("fieldLabel")
        unit_wrap = qt["QFrame"](); unit_wrap.setObjectName("langWrap"); unit_wrap.setFixedHeight(34)
        uwl = qt["QHBoxLayout"](unit_wrap); uwl.setContentsMargins(2, 2, 2, 2); uwl.setSpacing(2)
        self.unit_btns = {}
        cur_u = "ms" if self.c.get("tel_speed_unit") == "ms" else "kmh"
        for uk, ulb in (("kmh", "km/h"), ("ms", "m/s")):
            ub = qt["QPushButton"](ulb); ub.setObjectName("langBtn")
            ub.setFixedSize(52, 28); ub.setCursor(Qt.PointingHandCursor)
            ub.setProperty("active", "true" if cur_u == uk else "false")
            ub.clicked.connect(lambda _=False, v=uk: self._set_speed_unit(v))
            uwl.addWidget(ub); self.unit_btns[uk] = ub
        unit_col.addWidget(ulbl); unit_col.addWidget(unit_wrap)

        pw_unit.addLayout(pw_col, 1); pw_unit.addLayout(unit_col, 0)
        tl_lay.addLayout(pw_unit)

        priv_l = qt["QLabel"](T("tel_privacy_hint")); priv_l.setObjectName("hint"); priv_l.setWordWrap(True)
        tl_lay.addWidget(priv_l)
        lay.addWidget(c_tel)

        # 2. Website & OBS Sync (sauberes 2-Spalten-Raster innerhalb 1 ruhiger Karte)
        c_syn, syn_l = self._card(T("sync_card"))
        syn_l.setSpacing(10)
        syn_grid = qt["QGridLayout"](); syn_grid.setContentsMargins(0, 2, 0, 2)
        syn_grid.setHorizontalSpacing(24); syn_grid.setVerticalSpacing(12)
        syn_rows = [
            ("tel_sync_ship", T("sync_ship"), bool(self.c.get("tel_sync_ship", True))),
            ("tel_sync_loc", T("sync_loc"), bool(self.c.get("tel_sync_loc", True))),
            ("tel_autostep", T("sync_autostep"), bool(self.c.get("tel_autostep", True))),
            ("tel_sync_contract", T("sync_contract"), bool(self.c.get("tel_sync_contract", True))),
            ("tel_sync_session", T("sync_session"), bool(self.c.get("tel_sync_session", True))),
            ("tel_sync_budget", T("sync_budget"), bool(self.c.get("tel_sync_budget", False))),
        ]
        for idx, (key, label, val) in enumerate(syn_rows):
            r = qt["QHBoxLayout"](); r.setSpacing(10)
            tl = qt["QLabel"](label); tl.setObjectName("rowTitle"); tl.setWordWrap(True)
            sw = qt["ToggleSwitch"](val)
            sw.toggled.connect(lambda _v: self.apply())
            self.toggles[key] = sw
            r.addWidget(tl, 1); r.addWidget(sw, 0, Qt.AlignVCenter)
            syn_grid.addLayout(r, idx // 2, idx % 2)
        syn_grid.setColumnStretch(0, 1); syn_grid.setColumnStretch(1, 1)
        syn_l.addLayout(syn_grid)
        bhint = qt["QLabel"](T("sync_budget_hint")); bhint.setObjectName("hint"); bhint.setWordWrap(True)
        syn_l.addWidget(bhint)
        lay.addWidget(c_syn)

        # 2b. Game.log Auto Preise (Opt-In, automatische Linux Star Citizen Ordner-Erkennung)
        self.glog_pill = qt["QLabel"](T("glog_off")); self.glog_pill.setFixedHeight(24)
        self.glog_pill.setStyleSheet(self._badge_style("muted"))
        c_gl, gl_l = self._card(T("glog_card"), self.glog_pill)
        gl_l.setSpacing(10)
        gl_l.addLayout(self._setting_row("gamelog_on", T("glog_on_t"), T("glog_on_d"), bool(self.c.get("gamelog_on", False))))
        gl_l.addWidget(self._hdiv())
        gl_row = qt["QHBoxLayout"](); gl_row.setSpacing(8)
        self.glog_path_lbl = qt["QLabel"](T("glog_none")); self.glog_path_lbl.setObjectName("cmdBox")
        self.glog_path_lbl.setWordWrap(True)
        gl_pick = qt["QPushButton"](T("glog_pick")); gl_pick.setObjectName("smallBtn")
        gl_pick.setFixedHeight(32); gl_pick.setCursor(Qt.PointingHandCursor)
        gl_pick.clicked.connect(self._pick_gamelog_dir)
        gl_auto = qt["QPushButton"](T("glog_auto")); gl_auto.setObjectName("smallBtn")
        gl_auto.setFixedHeight(32); gl_auto.setCursor(Qt.PointingHandCursor)
        gl_auto.clicked.connect(self._reset_gamelog_dir)
        gl_row.addWidget(self.glog_path_lbl, 1); gl_row.addWidget(gl_pick); gl_row.addWidget(gl_auto)
        gl_l.addLayout(gl_row)
        lay.addWidget(c_gl)
        self._sync_gamelog_ui()

        # 3. Diagnose & Profi-Tipp (einklappbar, standardmäßig zu!)
        col_diag = qt["CollapsibleSection"](T("col_diag_t"), T("col_diag_s"), expanded=False)
        disp_l = qt["QLabel"](T("doc_disp_hint")); disp_l.setObjectName("hint"); disp_l.setWordWrap(True)
        doc_btn = qt["QPushButton"](T("doc_btn")); doc_btn.setObjectName("smallBtn")
        doc_btn.setFixedHeight(34); doc_btn.setCursor(Qt.PointingHandCursor)
        doc_btn.clicked.connect(self._run_tel_doctor)
        self.doc_out = qt["QLabel"](""); self.doc_out.setObjectName("cmdBox"); self.doc_out.setWordWrap(True)
        self.doc_out.hide()
        col_diag.body_layout.addWidget(disp_l)
        col_diag.body_layout.addWidget(doc_btn)
        col_diag.body_layout.addWidget(self.doc_out)
        lay.addWidget(col_diag)
        lay.addStretch(1)
        return sa

    # ---- Seite 3: Handy & Tablet Deck (Links: Server & Link | Rechts: Großer QR Code)
    def build_deck_page(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._scroll_wrap()
        lay.addLayout(self._page_header("nav_deck", "pg_dk_sub"))

        cols, col_l, col_r = self._two_col_body(1, 1)
        col_l.setSpacing(12); col_r.setSpacing(12)

        # Links 1: Server-Steuerung
        self.deck_status_pill = qt["QLabel"](T("tile_off")); self.deck_status_pill.setFixedHeight(24)
        self.deck_status_pill.setStyleSheet(self._badge_style("muted"))
        c_dk, dkl = self._card(T("deck_srv_card"), self.deck_status_pill)
        dkl.setSpacing(10)
        dkl.addLayout(self._setting_row("deck_on", T("r_dk_on_t"), T("r_dk_on_d"), bool(self.c.get("deck_on", False))))
        dkl.addWidget(self._hdiv())
        dkl.addLayout(self._setting_row("deck_lan", T("r_dk_lan_t"), T("r_dk_lan_d"), bool(self.c.get("deck_lan", False))))
        col_l.addWidget(c_dk)

        # Links 2: Direktlink & Aktionen
        c_lnk, lnkl = self._card(T("deck_link_card"))
        lnkl.setSpacing(10)
        self.deck_url_lbl = qt["QLabel"]("—"); self.deck_url_lbl.setObjectName("cmdBox"); self.deck_url_lbl.setWordWrap(True)
        lnkl.addWidget(self.deck_url_lbl)
        act_r = qt["QHBoxLayout"](); act_r.setSpacing(8)
        self.btn_dk_open = qt["QPushButton"](T("deck_open")); self.btn_dk_open.setObjectName("smallBtn")
        self.btn_dk_open.setFixedHeight(34); self.btn_dk_open.setCursor(Qt.PointingHandCursor)
        self.btn_dk_open.clicked.connect(self._open_deck_url)
        self.btn_dk_cp = qt["QPushButton"](T("deck_copy")); self.btn_dk_cp.setObjectName("smallBtn")
        self.btn_dk_cp.setFixedHeight(34); self.btn_dk_cp.setCursor(Qt.PointingHandCursor)
        self.btn_dk_cp.clicked.connect(self._copy_deck_url)
        act_r.addWidget(self.btn_dk_open, 1); act_r.addWidget(self.btn_dk_cp, 1)
        lnkl.addLayout(act_r)
        col_l.addWidget(c_lnk)
        col_l.addStretch(1)

        # Rechts: Große scannbare QR-Code-Karte
        c_qr, qrl = self._card(T("deck_qr_card"))
        qrl.setSpacing(12)

        self.deck_qr_box = qt["QFrame"](); self.deck_qr_box.setObjectName("qrFrame")
        qfb = qt["QVBoxLayout"](self.deck_qr_box); qfb.setContentsMargins(10, 10, 10, 10)
        self.deck_qr = qt["QrWidget"](212)
        qfb.addWidget(self.deck_qr, 0, Qt.AlignCenter)

        self.deck_qr_idle = qt["QFrame"](); self.deck_qr_idle.setObjectName("qrIdleFrame")
        self.deck_qr_idle.setMinimumHeight(232)
        qib = qt["QVBoxLayout"](self.deck_qr_idle); qib.setContentsMargins(24, 24, 24, 24)
        qil = qt["QLabel"](T("deck_qr_idle")); qil.setObjectName("hint"); qil.setWordWrap(True)
        qil.setAlignment(Qt.AlignCenter)
        qib.addWidget(qil, 1, Qt.AlignCenter)

        qrl.addWidget(self.deck_qr_box, 0, Qt.AlignHCenter)
        qrl.addWidget(self.deck_qr_idle)
        self.deck_qr_cap = qt["QLabel"](""); self.deck_qr_cap.setObjectName("hint"); self.deck_qr_cap.setWordWrap(True)
        self.deck_qr_cap.setAlignment(Qt.AlignCenter)
        qrl.addWidget(self.deck_qr_cap)
        col_r.addWidget(c_qr)
        col_r.addStretch(1)

        lay.addLayout(cols)
        lay.addStretch(1)
        return sa

    # ---- Seite 4: Verbindung & App (ruhiger 1-Spalten-Settings-Flow, max 740px!)
    def build_scanner(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._sheet_wrap(740)
        lay.setSpacing(11)
        lay.addLayout(self._page_header("nav_scanner", "pg_sc_sub"))

        # 1. Verbindung zu Cargo Deck (Kopplungscode prominent links, URL rechts)
        self.conn_pair_pill = qt["QLabel"](T("pair_missing")); self.conn_pair_pill.setFixedHeight(24)
        self.conn_pair_pill.setStyleSheet(self._badge_style("warn"))
        c_conn, cl = self._card(T("conn_title"), self.conn_pair_pill)
        cl.setSpacing(8)
        in_row = qt["QHBoxLayout"](); in_row.setSpacing(12)
        c_col = qt["QVBoxLayout"](); c_col.setSpacing(4)
        l2 = qt["QLabel"](T("code_lbl")); l2.setObjectName("fieldLabel")
        self.code_edit = qt["QLineEdit"](self.c["code"]); self.code_edit.setObjectName("codeEdit")
        self.code_edit.setMaxLength(16); self.code_edit.setPlaceholderText("XXXX XXXX XXXX")
        self.code_edit.editingFinished.connect(self.apply)
        c_col.addWidget(l2); c_col.addWidget(self.code_edit)

        u_col = qt["QVBoxLayout"](); u_col.setSpacing(4)
        l1 = qt["QLabel"](T("site")); l1.setObjectName("fieldLabel")
        self.url_edit = qt["QLineEdit"](self.c["url"])
        self.url_edit.editingFinished.connect(self.apply)
        u_col.addWidget(l1); u_col.addWidget(self.url_edit)

        in_row.addLayout(c_col, 3); in_row.addLayout(u_col, 2)
        cl.addLayout(in_row)
        hint = qt["QLabel"](T("code_hint")); hint.setObjectName("hint"); hint.setWordWrap(True)
        with self.sc._pending_lock:
            n_pend = len(self.sc.pending)
        self.qlbl = qt["QLabel"](T("q_code", n=n_pend) if n_pend else "")
        self.qlbl.setObjectName("queueHint"); self.qlbl.setWordWrap(True)
        if not n_pend: self.qlbl.hide()
        cl.addWidget(hint); cl.addWidget(self.qlbl)
        lay.addWidget(c_conn)

        # 2. Terminal Scan, Bildschirm & lokale OCR Engine vereint in 1 ruhiger Karte
        c_scan, sl = self._card(T("scan_card"))
        sl.setSpacing(8)

        kr = qt["QHBoxLayout"](); kr.setSpacing(8)
        klbl = qt["QLabel"](T("k_scan")); klbl.setObjectName("rowTitle")
        kp = qt["QLabel"](pretty_key(self.c.get("scan_key") or "<ctrl>+ö")); kp.setObjectName("kbd")
        rb = qt["QPushButton"](T("record")); rb.setObjectName("smallBtn")
        rb.setFixedHeight(30); rb.setCursor(Qt.PointingHandCursor)
        rb.clicked.connect(lambda: self.start_record("scan_key"))
        self.key_pills["scan_key"] = kp
        self.rec_btns["scan_key"] = rb
        self.key_pill = kp
        kr.addWidget(klbl, 1); kr.addWidget(kp); kr.addWidget(rb)
        sl.addLayout(kr)
        sl.addWidget(self._hdiv())

        sr = qt["QHBoxLayout"](); sr.setSpacing(8)
        sh_l = qt["QLabel"](T("shot")); sh_l.setObjectName("rowTitle")
        self.shot_cb = qt["StyledComboBox"](); self.shot_cb.setMinimumWidth(140)
        opts = ["auto"] + [mm[0] for mm in SHOT_METHODS if not mm[1] or shutil.which(mm[1])]
        self.shot_cb.addItems(opts)
        cur_shot = self.c.get("shot", "auto")
        if cur_shot in opts: self.shot_cb.setCurrentText(cur_shot)
        self.shot_cb.currentIndexChanged.connect(lambda _i: self.apply())
        test_btn = qt["QPushButton"](T("testshot")); test_btn.setObjectName("smallBtn")
        test_btn.setFixedHeight(32); test_btn.setCursor(Qt.PointingHandCursor)
        test_btn.clicked.connect(self.test_shot)
        sr.addWidget(sh_l, 1); sr.addWidget(self.shot_cb); sr.addWidget(test_btn)
        sl.addLayout(sr)

        qt_screens = qt["QGuiApplication"].screens()
        self.screen_cb = None; self.scr_names = {}
        if len(qt_screens) > 1:
            mr = qt["QHBoxLayout"](); mr.setSpacing(8)
            ml = qt["QLabel"](T("screen")); ml.setObjectName("rowTitle")
            self.scr_names = {T("scr_auto"): "auto", T("scr_all"): "all"}
            for sc in qt_screens:
                g = sc.geometry()
                self.scr_names[f"{sc.name()}  ({g.width()} × {g.height()})"] = sc.name()
            self.screen_cb = qt["StyledComboBox"](); self.screen_cb.setMinimumWidth(220)
            self.screen_cb.addItems(list(self.scr_names.keys()))
            cur = next((k for k, v in self.scr_names.items() if v == self.c.get("screen", "auto")), T("scr_auto"))
            self.screen_cb.setCurrentText(cur)
            self.screen_cb.currentIndexChanged.connect(lambda _i: self.apply())
            mr.addWidget(ml, 1); mr.addWidget(self.screen_cb)
            sl.addLayout(mr)

        sl.addWidget(self._hdiv())
        er = qt["QHBoxLayout"](); er.setSpacing(8)
        self.eng_dot = qt["StatusDot"](12)
        self.engine_l = qt["QLabel"](T("engine_load")); self.engine_l.setWordWrap(True); self.engine_l.setObjectName("stepBody")
        er.addWidget(self.eng_dot, 0, Qt.AlignVCenter); er.addWidget(self.engine_l, 1)
        sl.addLayout(er)
        lay.addWidget(c_scan)

        # 3. App Verhalten (sauberes 2×2 Raster mit Titel + Untertitel)
        c_opt, ol = self._card(T("app_opt_card"))
        ol.setSpacing(8)
        opt_grid = qt["QGridLayout"](); opt_grid.setContentsMargins(0, 0, 0, 0)
        opt_grid.setHorizontalSpacing(24); opt_grid.setVerticalSpacing(10)
        opt_rows = [
            ("topmost", T("r_top_t"), T("r_top_d"), self.topmost, lambda v: self.set_topmost(v)),
            ("sounds", T("r_snd_t"), T("r_snd_d"), self.c["sounds"], None),
            ("notify", T("r_not_t"), T("r_not_d"), self.c["notify"], None),
            ("autostart", T("r_auto_t"), T("r_auto_d"), self.c["autostart"], None),
        ]
        for idx, (key, title, desc, val, cb) in enumerate(opt_rows):
            opt_grid.addLayout(self._setting_row(key, title, desc, val, cb), idx // 2, idx % 2)
        opt_grid.setColumnStretch(0, 1); opt_grid.setColumnStretch(1, 1)
        ol.addLayout(opt_grid)
        lay.addWidget(c_opt)

        # 4. Wayland Systembefehl (einklappbar, standardmäßig zu!)
        col_wl = qt["CollapsibleSection"](T("col_wl_t"), T("col_wl_s"), expanded=False)
        kh = qt["QLabel"](T("keys_hint")); kh.setObjectName("hint"); kh.setWordWrap(True)
        cmd_row = qt["QHBoxLayout"](); cmd_row.setSpacing(8)
        cmd_lbl = qt["QLabel"](f"{APP} --scan"); cmd_lbl.setObjectName("cmdBox")
        self.copy_btn = qt["QPushButton"](T("copy_cmd")); self.copy_btn.setObjectName("smallBtn")
        self.copy_btn.setFixedHeight(32); self.copy_btn.setCursor(Qt.PointingHandCursor); self.copy_btn.clicked.connect(self._copy_cmd)
        cmd_row.addWidget(cmd_lbl, 1); cmd_row.addWidget(self.copy_btn)
        koc = qt["QLabel"](T("keys_ovl_cmds")); koc.setObjectName("hint"); koc.setWordWrap(True)
        col_wl.body_layout.addWidget(kh)
        col_wl.body_layout.addLayout(cmd_row)
        col_wl.body_layout.addWidget(koc)
        lay.addWidget(col_wl)
        lay.addStretch(1)
        return sa

    # ---- Seite 5: Hilfe & Updates (ruhiger 1-Spalten-Flow, max 760px!)
    def build_help_page(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._sheet_wrap(760)
        lay.addLayout(self._page_header("nav_help_sys", "pg_hlp_sub"))

        # 1. Version & Updates (1 kompakte horizontale Leiste)
        c_upd = qt["QFrame"](); c_upd.setObjectName("card")
        ul = qt["QHBoxLayout"](c_upd); ul.setContentsMargins(16, 14, 16, 14); ul.setSpacing(10)
        utx = qt["QVBoxLayout"](); utx.setContentsMargins(0, 0, 0, 0); utx.setSpacing(3)
        uh = qt["QHBoxLayout"](); uh.setSpacing(8)
        ut = qt["QLabel"](T("upd_title")); ut.setObjectName("modTitle")
        self.upd_pill = qt["QLabel"](T("upd_current")); self.upd_pill.setFixedHeight(24)
        self.upd_pill.setStyleSheet(self._badge_style("good"))
        uh.addWidget(ut); uh.addWidget(self.upd_pill); uh.addStretch(1)
        self.upd_ver_l = qt["QLabel"](f"SC CargoDeck Capture · v{VERSION}"); self.upd_ver_l.setObjectName("hint")
        utx.addLayout(uh); utx.addWidget(self.upd_ver_l)
        ul.addLayout(utx, 1)

        self.upd_set_btn = qt["QPushButton"](T("upd_check")); self.upd_set_btn.setObjectName("smallBtn")
        self.upd_set_btn.setFixedHeight(32); self.upd_set_btn.setCursor(Qt.PointingHandCursor)
        self.upd_set_btn.clicked.connect(self._on_upd_set_click)
        news_btn = qt["QPushButton"](T("news_btn")); news_btn.setObjectName("smallBtn")
        news_btn.setFixedHeight(32); news_btn.setCursor(Qt.PointingHandCursor)
        news_btn.clicked.connect(self.reopen_news)
        site_btn = qt["VecButton"](T("open_site"), "arrow_r", icon_right=True)
        site_btn.setObjectName("secBtn"); site_btn.setFixedHeight(32); site_btn.setCursor(Qt.PointingHandCursor)
        site_btn.clicked.connect(self._open_site)
        ul.addWidget(self.upd_set_btn, 0, Qt.AlignVCenter)
        ul.addWidget(news_btn, 0, Qt.AlignVCenter)
        ul.addWidget(site_btn, 0, Qt.AlignVCenter)
        lay.addWidget(c_upd)

        # 2. Schnellstart in 4 Schritten (inkl. 3 ruhige Kennzahlen oben)
        steps_card, stl = self._card(T("help_title"))
        stl.setSpacing(10)
        kpi_row = qt["QHBoxLayout"](); kpi_row.setContentsMargins(0, 0, 0, 4); kpi_row.setSpacing(12)
        for idx, (vk, lk) in enumerate((("stat1_v", "stat1_l"), ("stat2_v", "stat2_l"), ("stat3_v", "stat3_l"))):
            if idx > 0:
                vd = qt["QFrame"](); vd.setObjectName("vdivider"); kpi_row.addWidget(vd)
            col = qt["QVBoxLayout"](); col.setContentsMargins(0, 0, 0, 0); col.setSpacing(1)
            sv = qt["QLabel"](T(vk)); sv.setObjectName("statVal")
            sb = qt["QLabel"](T(lk)); sb.setObjectName("statLbl")
            col.addWidget(sv); col.addWidget(sb)
            kpi_row.addLayout(col, 1)
        stl.addLayout(kpi_row)
        stl.addWidget(self._hdiv())

        steps = [("h1_t", "h1"), ("h2_t", "h2"), ("h3_t", "h3"), ("h4_t", "h4")]
        for i, (tk_, dk_) in enumerate(steps, 1):
            if i > 1:
                stl.addWidget(self._hdiv())
            row = qt["QHBoxLayout"](); row.setContentsMargins(0, 0, 0, 0); row.setSpacing(12)
            row.addWidget(qt["StepBadge"](i), 0, Qt.AlignTop)
            tx = qt["QVBoxLayout"](); tx.setContentsMargins(0, 0, 0, 0); tx.setSpacing(2)
            tt = qt["QLabel"](T(tk_)); tt.setObjectName("stepTitle"); tt.setMinimumHeight(24)
            tt.setAlignment(Qt.AlignVCenter | Qt.AlignLeft)
            dd = qt["QLabel"](T(dk_, k=pretty_key(self.c["scan_key"]))); dd.setObjectName("stepBody"); dd.setWordWrap(True)
            tx.addWidget(tt); tx.addWidget(dd)
            row.addLayout(tx, 1)
            stl.addLayout(row)
        lay.addWidget(steps_card)

        # 3. Einklappbare Kurz-Referenz & EAC Safe Datenschutz nebeneinander (beide direkt sichtbar)
        bot_cols, b_l, b_r = self._two_col_body(1, 1)
        col_tips = qt["CollapsibleSection"](T("tips_title"), T("col_tips_s"), expanded=False)
        for idx, (kk, dk) in enumerate((("tip1_k", "tip1"), ("tip2_k", "tip2"), ("tip3_k", "tip3"), ("tip4_k", "tip4"))):
            if idx > 0: col_tips.body_layout.addWidget(self._hdiv())
            tb = qt["QVBoxLayout"](); tb.setSpacing(2)
            kl = qt["QLabel"](T(kk)); kl.setObjectName("tipKey")
            dl = qt["QLabel"](T(dk)); dl.setObjectName("stepBody"); dl.setWordWrap(True)
            tb.addWidget(kl); tb.addWidget(dl)
            col_tips.body_layout.addLayout(tb)
        b_l.addWidget(col_tips); b_l.addStretch(1)

        col_eac = qt["CollapsibleSection"](T("eac_card"), T("col_eac_s"), expanded=False)
        for ek in ("eac_p1", "eac_p2", "eac_p3", "eac_p4"):
            er = qt["QHBoxLayout"](); er.setSpacing(8)
            ed = qt["QLabel"]("·"); ed.setObjectName("newsDot")
            et = qt["QLabel"](T(ek)); et.setObjectName("stepBody"); et.setWordWrap(True)
            er.addWidget(ed, 0, Qt.AlignTop); er.addWidget(et, 1)
            col_eac.body_layout.addLayout(er)
        b_r.addWidget(col_eac); b_r.addStretch(1)
        lay.addLayout(bot_cols)
        lay.addStretch(1)
        return sa

    def build_mini(self):
        """Optionale kompakte Karte immer im Vordergrund (clean, Theme-aware, Start/Stop, Scan, Pin & Vollbild)."""
        qt = self.qt; Qt = qt["Qt"]
        wrap = qt["QWidget"](); wrap.setObjectName("page")
        wl = qt["QVBoxLayout"](wrap); wl.setContentsMargins(8, 8, 8, 8); wl.setSpacing(0)

        self.mini_card = qt["QFrame"](); self.mini_card.setObjectName("card")
        ml = qt["QVBoxLayout"](self.mini_card); ml.setContentsMargins(14, 12, 12, 12); ml.setSpacing(10)

        top = qt["QHBoxLayout"](); top.setSpacing(8)
        tx = qt["QVBoxLayout"](); tx.setContentsMargins(0, 0, 0, 0); tx.setSpacing(4)
        tline = qt["QHBoxLayout"](); tline.setContentsMargins(0, 0, 0, 0); tline.setSpacing(8)
        self.dot_mini = qt["StatusDot"](12)
        self.mini_t = qt["QLabel"](""); self.mini_t.setObjectName("miniTitle")
        tline.addWidget(self.dot_mini, 0, Qt.AlignVCenter)
        tline.addWidget(self.mini_t, 1, Qt.AlignVCenter)
        self.mini_s = qt["QLabel"](""); self.mini_s.setObjectName("miniSub"); self.mini_s.setWordWrap(True)
        tx.addLayout(tline); tx.addWidget(self.mini_s)
        top.addLayout(tx, 1)

        self.mini_pin_btn = qt["IconButton"]("pin", 32, active=self.topmost)
        self.mini_pin_btn.setToolTip(T("pin_off_tip" if self.topmost else "pin_on_tip"))
        self.mini_pin_btn.clicked.connect(lambda: self.set_topmost(not self.topmost))
        top.addWidget(self.mini_pin_btn, 0, Qt.AlignTop)

        expand = qt["IconButton"]("expand", 32)
        expand.setToolTip(T("expand_tip"))
        expand.clicked.connect(lambda: self.set_compact(False))
        top.addWidget(expand, 0, Qt.AlignTop)
        ml.addLayout(top)

        act = qt["QHBoxLayout"](); act.setSpacing(8)
        self.mini_scan_btn = qt["VecButton"](T("scan_short"), "scan")
        self.mini_scan_btn.setObjectName("primaryBtn")
        self.mini_scan_btn.setFixedHeight(36); self.mini_scan_btn.setCursor(Qt.PointingHandCursor)
        self.mini_scan_btn.clicked.connect(lambda: self.sc.trigger("scan"))
        self.mini_run_btn = qt["VecButton"](T("start"), "play")
        self.mini_run_btn.setObjectName("secBtn")
        self.mini_run_btn.setFixedHeight(36); self.mini_run_btn.setCursor(Qt.PointingHandCursor)
        self.mini_run_btn.clicked.connect(self.toggle_run)
        act.addWidget(self.mini_scan_btn, 3); act.addWidget(self.mini_run_btn, 2)
        ml.addLayout(act)

        self.mini_last = qt["QLabel"](T("last_none")); self.mini_last.setObjectName("hint")
        ml.addWidget(self.mini_last)
        wl.addWidget(self.mini_card)
        return wrap

    # ------------------------------------------------ Seiten, Dual-Theme & Fenster
    def show_page(self, i):
        if self.recording:
            old_p = (getattr(self, "key_pills", None) or {}).get(self.recording)
            if old_p: old_p.setText(pretty_key(self.c.get(self.recording) or ""))
            self._stop_record()
        i = max(0, min(self.page_stack.count() - 1, int(i)))
        self.page = i
        self.page_stack.setCurrentIndex(i)
        for idx, b in enumerate(self.nav_btns):
            b.set_active(idx == i)
        if i == 0:
            self._sync_dashboard(force=True)

    def toggle_app_theme(self):
        self.set_app_theme("light" if self.app_theme == "dark" else "dark")

    def set_app_theme(self, theme):
        self.app_theme = apply_app_palette(theme)
        self.c["app_theme"] = self.app_theme
        self.save()
        self.qapp.setStyleSheet(build_qss(C))
        if getattr(self, "theme_btn", None):
            self.theme_btn.set_kind("sun" if self.app_theme == "dark" else "moon")
            self.theme_btn.setToolTip(T("theme_to_light" if self.app_theme == "dark" else "theme_to_dark"))
        self.render_state()
        self.render_update_ui()
        is_p, err = getattr(self, "_last_engine_state", (False, None))
        self._set_engine_pill(is_p, err)
        self._sync_tel_ui()
        self._sync_ovl_ui()
        self._sync_deck_ui()
        self._sync_gamelog_ui()
        self._sync_dashboard(force=True)
        for w in self.win.findChildren(self.qt["QWidget"]):
            w.update()
        self.win.update()

    def _sync_ovl_preview(self):
        if getattr(self, "ovl_preview", None) is None:
            return
        self.ovl_preview.set_state(
            self.c.get("ovl_zone", "mid_right"),
            self.c.get("ovl_theme", "dark"),
            self.c.get("ovl_opacity", 60),
            self.c.get("ovl_zen", False),
            self.c.get("ovl_locked", True),
            bool(self.c.get("ovl_on", False) or self._ovl_test_on),
        )
        if self._ovl_test_on and self.overlay is not None:
            self._push_ovl_test_sample()

    def _toggle_ovl_test(self):
        self._ovl_test_on = not self._ovl_test_on
        if getattr(self, "ovl_test_btn", None):
            self.ovl_test_btn.setText(T("ovl_test_off" if self._ovl_test_on else "ovl_test_on"))
        self._sync_desktop_bridge()
        if self._ovl_test_on:
            if self.overlay is not None:
                self.overlay.set_test_mode(True)
            self._push_ovl_test_sample()
        else:
            if self.overlay is not None:
                self.overlay.set_test_mode(False)
                self.overlay.set_data(self.ovl_data, note=T("pair_stale_ovl") if self._pair_err else None)
                self.overlay.set_telemetry(self.tel_state)
                self.overlay.set_user_visible(bool(self.c.get("ovl_on", False)))
        self._sync_ovl_preview()

    def _set_ovl_test_phase(self, phase):
        self._ovl_test_phase = phase
        for k, b in (getattr(self, "ovl_test_mode_btns", None) or {}).items():
            b.setProperty("active", "true" if k == phase else "false")
            b.style().unpolish(b); b.style().polish(b)
        if getattr(self, "ovl_ship_wrap", None) is not None:
            self.ovl_ship_wrap.setVisible(phase == "grid")
        if not self._ovl_test_on:
            self._ovl_test_on = True
            self._sync_desktop_bridge()
            if self.overlay is not None:
                self.overlay.set_test_mode(True)
            if getattr(self, "ovl_test_btn", None):
                self.ovl_test_btn.setText(T("ovl_test_off"))
        self._push_ovl_test_sample()
        self._sync_ovl_preview()

    def _set_ovl_test_ship(self, sk):
        self._ovl_test_ship = sk
        for k, b in (getattr(self, "ovl_test_ship_btns", None) or {}).items():
            b.setProperty("active", "true" if k == sk else "false")
            b.style().unpolish(b); b.style().polish(b)
        if self._ovl_test_phase != "grid":
            self._set_ovl_test_phase("grid")
            return
        if not self._ovl_test_on:
            self._ovl_test_on = True
            self._sync_desktop_bridge()
            if self.overlay is not None:
                self.overlay.set_test_mode(True)
            if getattr(self, "ovl_test_btn", None):
                self.ovl_test_btn.setText(T("ovl_test_off"))
        self._push_ovl_test_sample()
        self._sync_ovl_preview()

    @staticmethod
    def _demo_cargo_map(kind="deck"):
        if kind == "hull":
            return {
                "v": 1, "id": "demo-hull", "ship": "Hull C", "kind": "hull", "cap": 4608, "used": 768, "maxH": 2,
                "bays": [{"lbl": f"R1A{a}", "w": 4, "l": 4, "h": 2, "ring": 0, "arm": a} for a in range(4)]
                      + [{"lbl": f"R2A{a}", "w": 4, "l": 4, "h": 2, "ring": 1, "arm": a} for a in range(4)],
                "stops": [{"n": 1, "lbl": "Everus", "col": "#8fa6bc"}, {"n": 2, "lbl": "Pyro Gate", "col": "#7cc6e0"}],
                "blocks": [
                    [0, 0, 0, 0, 2, 2, 2, 128, 1, 1, ""], [1, 0, 0, 0, 2, 2, 2, 128, 1, 1, ""],
                    [2, 0, 0, 0, 2, 2, 2, 128, 1, 1, ""], [3, 0, 0, 0, 2, 2, 2, 128, 1, 1, ""],
                    [4, 0, 0, 0, 2, 2, 2, 128, 2, 2, ""], [5, 0, 0, 0, 2, 2, 2, 128, 2, 2, ""],
                ],
                "seq": [
                    {"s": 1, "st": 1, "col": "#8fa6bc", "item": "Titanium", "dest": "Everus", "scu": 512, "bx": "16×32 SCU", "pos": "Ring 1", "z": "", "done": 0},
                    {"s": 2, "st": 2, "col": "#7cc6e0", "item": "Diamond", "dest": "Pyro Gate", "scu": 256, "bx": "8×32 SCU", "pos": "Ring 2", "z": "", "done": 0},
                ],
            }
        if kind == "cat":
            return {
                "v": 1, "id": "demo-cat", "ship": "Caterpillar", "kind": "cat", "cap": 576, "used": 272, "maxH": 2,
                "bays": [{"lbl": "NOSE", "w": 4, "l": 4, "h": 2}] + [{"lbl": f"M{5 - i}", "w": 4, "l": 6, "h": 2} for i in range(1, 5)],
                "stops": [{"n": 1, "lbl": "Area18", "col": "#db7d3b"}, {"n": 2, "lbl": "Lorville", "col": "#e2b444"}],
                "blocks": [
                    [0, 0, 0, 0, 2, 2, 4, 32, 2, 1, "A"], [0, 2, 0, 0, 2, 2, 4, 32, 2, 1, "A"],
                    [1, 0, 0, 0, 2, 2, 4, 32, 2, 1, "A"], [1, 2, 0, 0, 2, 2, 4, 32, 2, 1, "A"], [1, 0, 0, 4, 2, 2, 2, 16, 2, 1, "A"],
                    [2, 0, 0, 0, 2, 2, 4, 32, 1, 2, "B"], [2, 2, 0, 0, 2, 2, 4, 32, 1, 2, "B"],
                    [3, 0, 0, 0, 2, 2, 4, 32, 1, 2, "B"], [3, 2, 0, 0, 2, 2, 4, 32, 1, 2, "B"],
                ],
                "seq": [
                    {"s": 1, "st": 2, "col": "#e2b444", "item": "Gold", "dest": "Lorville", "scu": 144, "bx": "4×32 + 16 SCU", "pos": "NOSE · M4", "z": "", "done": 0},
                    {"s": 2, "st": 1, "col": "#db7d3b", "item": "Hephaestanite", "dest": "Area18", "scu": 128, "bx": "4×32 SCU", "pos": "M3 · M2", "z": "", "done": 0},
                ],
            }
        return {
            "v": 1, "id": "demo-r1", "ship": "C2 Hercules", "kind": "deck", "cap": 696, "used": 328, "maxH": 3,
            "ramps": ["front", "rear"], "bays": [{"lbl": "Main", "x": 0, "z": 0, "w": 6, "l": 12, "h": 3, "lvl": 0, "arm": -1, "ring": 0}],
            "stops": [{"n": 1, "lbl": "Area18", "col": "#e2b444"}, {"n": 2, "lbl": "Orison", "col": "#46b582"}],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 32, 2, 1, "A"], [0, 2, 0, 0, 2, 2, 4, 32, 2, 1, "B"],
                [0, 4, 0, 0, 2, 2, 4, 32, 2, 1, "B"], [0, 0, 2, 0, 2, 1, 4, 16, 2, 1, "A"],
                [0, 2, 2, 0, 2, 1, 4, 16, 2, 1, "B"],
                [0, 0, 0, 4, 2, 2, 4, 32, 2, 1, "A"], [0, 2, 0, 4, 2, 2, 4, 32, 1, 2, "B"],
                [0, 4, 0, 4, 2, 2, 4, 32, 1, 2, "B"],
                [0, 0, 0, 8, 2, 2, 4, 32, 1, 2, "A"], [0, 2, 0, 8, 2, 2, 4, 32, 1, 2, "B"],
                [0, 4, 0, 8, 2, 2, 2, 16, 1, 2, "B"], [0, 4, 0, 10, 2, 1, 2, 8, 1, 2, "B"],
            ],
            "seq": [
                {"s": 1, "st": 2, "col": "#46b582", "item": "Beryl", "dest": "Orison", "scu": 160, "bx": "4×32 + 2×16 SCU", "pos": "Bug", "z": "", "done": 0},
                {"s": 2, "st": 1, "col": "#e2b444", "item": "Gold", "dest": "Area18", "scu": 168, "bx": "4×32 + 16 + 8 SCU", "pos": "Rampe", "z": "", "done": 0},
            ],
        }

    def _push_ovl_test_sample(self):
        if self.overlay is None:
            return
        ph = self._ovl_test_phase
        is_grid = (ph == "grid")
        demo_cm = self._demo_cargo_map(self._ovl_test_ship) if is_grid else None
        ship_name = demo_cm["ship"] if demo_cm else "C2 Hercules"
        demo_data = {
            "active": {
                "id": "demo-r1", "step": 0, "ship": ship_name, "profit": 384000,
                "stops": [
                    {"name": "Seraphim Station", "buy": [{"item": "Gold", "qty": 696, "price": 6210}], "sell": []},
                    {"name": "Orison TDD", "sell": [{"item": "Gold", "qty": 696, "price": 6762}], "buy": [{"item": "Beryl", "qty": 696, "price": 2380}]},
                    {"name": "Area18 TDD", "sell": [{"item": "Beryl", "qty": 696, "price": 2740}], "buy": []},
                ],
            },
            "cargoMap": demo_cm,
            "pins": [],
        }
        demo_tel = {
            "in_game": True, "in_menu": False, "in_combat": False, "in_ship": not is_grid,
            "phase": "ground" if is_grid else ("qt" if ph == "qt" else "orbit"),
            "in_atmo": False, "ship": "C2 Hercules", "system": "Stanton",
            "loc": "Seraphim Station" if is_grid else "Crusader Orbit",
            "landed": is_grid, "doors_open": is_grid, "doors_locked": True, "armistice": True,
            "server_fps": 24.5, "server_health": "green",
            "speed_ms": 0.0 if is_grid else (240000000.0 if ph == "qt" else 240.0),
            "h2_pct": 84, "qt_pct": 68,
            "qt_state": "traveling" if ph == "qt" else "idle",
            "qt_dest": "Orison TDD" if ph == "qt" else "",
            "qt_eta": 42.0 if ph == "qt" else None,
            "qt_dist_m": 18500000.0 if ph == "qt" else None,
            "session_profit": 215000,
            "contract": None if is_grid else {"id": "c1", "title": "Covalex Local Cargo (Medium)", "giver": "Covalex", "obj": "Deliver Gold to Orison TDD", "done": 3, "total": 5, "ends_ms": int((time.time() + 1840) * 1000)},
        }
        self.overlay.set_locked(bool(self.c.get("ovl_locked", True)))
        self.overlay.set_data(demo_data)
        self.overlay.set_telemetry(demo_tel)
        self.overlay._layout_key = None
        self.overlay._vis_key = None
        self._position_overlay(force_detect=True)
        self.overlay.set_user_visible(True)

    def _sync_deck_ui(self):
        running = bool(self.deck_srv.running)
        lan = bool(self.c.get("deck_lan", False))
        url = self.deck_srv.url if running else ""
        lbl = T("tile_deck_lan" if lan else "tile_deck_local") if running else T("tile_off")
        self._set_badge(getattr(self, "deck_status_pill", None), lbl, "good" if running else "muted")
        if getattr(self, "deck_qr_box", None):
            self.deck_qr_box.setVisible(running)
        if getattr(self, "deck_qr_idle", None):
            self.deck_qr_idle.setVisible(not running)
        if getattr(self, "deck_qr", None):
            self.deck_qr.set_text(url)
        if getattr(self, "deck_url_lbl", None):
            self.deck_url_lbl.setText(url if running else "—")
        if getattr(self, "btn_dk_open", None):
            self.btn_dk_open.setEnabled(running)
        if getattr(self, "btn_dk_cp", None):
            self.btn_dk_cp.setEnabled(running)
        if getattr(self, "deck_qr_cap", None):
            self.deck_qr_cap.setText(T("deck_qr_lan_cap" if lan else "deck_qr_loc_cap") if running else "")
            self.deck_qr_cap.setVisible(running)

    def _sync_dashboard(self, force=False):
        if getattr(self, "mod_ov_val", None) is None:
            return
        if not force and not self.demo_mode:
            if not (self.win.isVisible() and not self.win.isMinimized() and self.page == 0):
                return
        self._dash_sync_ts = time.monotonic()
        # 1. Pairing-Status (Sidebar-Fuß, Hero-Warnung & Verbindungs-Karte)
        has_code = bool(CODE_RE.match(str(self.c.get("code") or "")))
        paired = has_code and not self._pair_err
        p_txt = T("pair_stale") if (has_code and self._pair_err) else T("pair_ok" if paired else "pair_missing")
        if getattr(self, "hero_warn", None):
            self.hero_warn.setVisible(not paired)
        self._set_badge(getattr(self, "conn_pair_pill", None), p_txt, "good" if paired else "warn")
        if getattr(self, "side_pair_dot", None):
            self.side_pair_dot.set_kind("good" if paired else "warn")
        if getattr(self, "side_pair_lbl", None):
            self.side_pair_lbl.setText(p_txt)

        # 2. Modul-Karte 1: Ingame Overlay
        ov_on = bool(self.c.get("ovl_on", False))
        ov_lck = bool(self.c.get("ovl_locked", True))
        if "ovl_on" in self.ov_toggles:
            self.ov_toggles["ovl_on"].setChecked(ov_on)
        z_code = self.c.get("ovl_zone", "mid_right")
        z_name = next((k for k, v in (getattr(self, "zone_map", None) or {}).items() if v == z_code), "Mitte Rechts")
        if ov_on:
            self.mod_ov_val.setText(T("tile_ovl_locked" if ov_lck else "tile_ovl_free"))
            self.mod_ov_sub.setText(z_name.split(" (")[0] + " · " + T("ovl_light" if self.c.get("ovl_theme") == "light" else "ovl_dark"))
        else:
            self.mod_ov_val.setText(T("mod_ovl_off"))
            self.mod_ov_sub.setText(T("r_ovl_on_d"))
        if getattr(self, "ovl_lock_btn", None):
            self.ovl_lock_btn.setVisible(ov_on)

        # 3. Modul-Karte 2: Telemetrie SC 5.0
        tel_on = bool(self.c.get("tel_on", False))
        if "tel_on" in self.ov_toggles:
            self.ov_toggles["tel_on"].setChecked(tel_on)
        ts = self.tel_status
        tel_kind = "good" if ts == "live" else ("warn" if ts == "need_pass" else ("bad" if ts == "auth_err" else "muted"))
        tel_key = {"off": "tel_st_off", "need_pass": "tel_st_need", "waiting": "tel_st_wait", "connected": "tel_st_wait", "live": "tel_st_live", "auth_err": "tel_st_auth"}.get(ts, "tel_st_off")
        self._set_badge(getattr(self, "tel_dash_pill", None), T(tel_key), tel_kind)
        t_st = self.tel_state if isinstance(self.tel_state, dict) else {}
        if ts == "live" and t_st.get("in_game"):
            ship = t_st.get("ship") or "—"
            loc = t_st.get("loc") or t_st.get("system") or ""
            self.mod_tl_val.setText(f"{ship} · {loc}" if loc else ship)
            ph = str(t_st.get("phase") or "ground").upper()
            sp = _fmt_speed(t_st.get("speed_ms") or 0, self.c.get("tel_speed_unit", "kmh"))
            prof = int(t_st.get("session_profit") or 0)
            sep = "." if LANG == "de" else (" " if LANG == "fr" else ",")
            prof_s = f"{abs(prof):,}".replace(",", sep)
            if prof > 0:
                sub_t = f"{ph} · {sp} · +{prof_s} aUEC"
                sub_st = ("good", self.app_theme)
                sub_css = f"font-size: 12px; font-weight: 600; color: {C['good']};"
            else:
                sub_t = f"{ph} · {sp}"
                sub_st = ("dim", self.app_theme)
                sub_css = f"font-size: 12px; font-weight: 400; color: {C['dim']};"
        else:
            sub_t = "127.0.0.1:2942"
            sub_st = ("dim", self.app_theme)
            sub_css = f"font-size: 12px; font-weight: 400; color: {C['dim']};"
            self.mod_tl_val.setText(T("mod_tel_idle"))
        self.mod_tl_sub.setText(sub_t)
        if self._badge_cache.get(id(self.mod_tl_sub)) != sub_st:
            self._badge_cache[id(self.mod_tl_sub)] = sub_st
            self.mod_tl_sub.setStyleSheet(sub_css)

        # 4. Modul-Karte 3: Handy & Tablet Deck
        dk_on = bool(self.deck_srv.running)
        dk_lan = bool(self.c.get("deck_lan", False))
        if "deck_on" in self.ov_toggles:
            self.ov_toggles["deck_on"].setChecked(bool(self.c.get("deck_on", False)))
        self._set_badge(getattr(self, "deck_dash_pill", None), T("tile_on" if dk_on else "tile_off"), "good" if dk_on else "muted")
        if dk_on:
            self.mod_dk_val.setText(T("tile_deck_lan" if dk_lan else "tile_deck_local"))
            self.mod_dk_sub.setText(re.split(r"/[#?]", self.deck_srv.url, maxsplit=1)[0])
        else:
            self.mod_dk_val.setText(T("mod_dk_idle"))
            self.mod_dk_sub.setText(T("tile_deck_off"))

        # 5. Ruhige Sidebar-Hinweise (nur bei echtem Handlungsbedarf, kein Blink-Punkte-Lärm!)
        if len(getattr(self, "nav_btns", [])) >= 6:
            self.nav_btns[2].set_dot("bad" if ts == "auth_err" else ("warn" if ts == "need_pass" else None))
            self.nav_btns[4].set_dot("warn" if not paired else None)

    def _clamp_to_screens(self, x, y, w, h):
        screens = self.qt["QGuiApplication"].screens()
        if not screens:
            return None
        for sc in screens:
            g = sc.availableGeometry()
            if g.contains(x + 24, y + 24):
                nx = max(g.left(), min(x, g.right() - w + 1))
                ny = max(g.top(), min(y, g.bottom() - h + 1))
                return (nx, ny)
        return None

    def _apply_topmost_native(self, on):
        """Fixiert das Fenster im Vordergrund OHNE es je auszublenden (fixt den Qt6 setWindowFlag-Bug!)."""
        Qt = self.qt["Qt"]
        want = bool(on)
        # 1. Nativ über KDE KWin (nur Hauptfenster, nie Cargo Deck Overlay!)
        if os.environ.get("WAYLAND_DISPLAY"):
            kwin_ok = _kwin_set_keep_above(os.getpid(), want, exclude_caption="Cargo Deck Overlay")
            if kwin_ok:
                return True
        # 2. Nativ über X11 EWMH _NET_WM_STATE_ABOVE (kein Flackern/Verstecken auf X11!)
        if self.win.isVisible():
            try:
                if _x11_set_keep_above(int(self.win.winId()), want):
                    return True
            except Exception:
                pass
        # 3. Qt-Flag als universeller Fallback: Sichtbarkeit & Position VOR setWindowFlag merken!
        cur = bool(self.win.windowFlags() & Qt.WindowStaysOnTopHint)
        if cur != want:
            was_vis = self.win.isVisible()
            geo = self.win.pos() if was_vis else None
            self.win.setWindowFlag(Qt.WindowStaysOnTopHint, want)
            if was_vis:
                self.win.show()
                if geo is not None and not os.environ.get("WAYLAND_DISPLAY"):
                    self.win.move(geo)
                self.win.raise_()
                self.win.activateWindow()
        return not bool(os.environ.get("WAYLAND_DISPLAY"))

    def _sync_pin_controls(self):
        tip = T("pin_off_tip" if self.topmost else "pin_on_tip")
        if getattr(self, "pin_btn", None):
            self.pin_btn.set_active(self.topmost)
            self.pin_btn.setToolTip(tip)
        if getattr(self, "mini_pin_btn", None):
            self.mini_pin_btn.set_active(self.topmost)
            self.mini_pin_btn.setToolTip(tip)
        if getattr(self, "toggles", None) and "topmost" in self.toggles:
            self.toggles["topmost"].setChecked(self.topmost)
        if getattr(self, "_tray_act_pin", None):
            self._tray_act_pin.setChecked(self.topmost)
        if getattr(self, "_tray_act_cmp", None):
            self._tray_act_cmp.setChecked(self.compact)

    def _apply_window_mode(self, initial=False, preserve_size=False):
        want_top = self.topmost or self.compact
        if self.compact:
            self.mode_stack.setCurrentIndex(1)
            self.win.setMinimumSize(self.MW, self.MH)
            self.win.setMaximumSize(380, 240)
            if not preserve_size:
                self.win.resize(self.MW, self.MH)
            x, y = self.c.get("pin_x"), self.c.get("pin_y")
            if not self.demo_mode and not preserve_size and isinstance(x, int) and isinstance(y, int) and not os.environ.get("WAYLAND_DISPLAY"):
                pos = self._clamp_to_screens(x, y, self.MW, self.MH)
                if pos: self.win.move(pos[0], pos[1])
        else:
            self.mode_stack.setCurrentIndex(0)
            self.win.setMinimumSize(840, 580)
            self.win.setMaximumSize(16777215, 16777215)
            if not preserve_size:
                self.win.resize(self.W, self.H)
            if not initial and not preserve_size and not self.demo_mode and not os.environ.get("WAYLAND_DISPLAY"):
                p = self.win.pos()
                pos = self._clamp_to_screens(p.x(), p.y(), self.W, self.H)
                if pos: self.win.move(pos[0], pos[1])
        self._sync_pin_controls()
        if initial and not want_top:
            return
        ok = self._apply_topmost_native(want_top)
        if not initial and want_top and not ok and not self._wayland_pin_noted and not self.demo_mode:
            self._wayland_pin_noted = True
            self.log(T("topmost_wayland_note"))

    def set_topmost(self, on):
        self.topmost = bool(on)
        self.c["topmost"] = self.topmost
        self.c["pinned"] = self.topmost
        self.save()
        self._sync_pin_controls()
        ok = self._apply_topmost_native(self.topmost)
        if self.topmost and not ok and not self._wayland_pin_noted and not self.demo_mode:
            self._wayland_pin_noted = True
            self.log(T("topmost_wayland_note"))

    def set_compact(self, on):
        self.compact = bool(on)
        self.c["compact"] = self.compact
        self.save()
        self._apply_window_mode(initial=False)

    def on_moved(self):
        if self.compact and not self.demo_mode and not os.environ.get("WAYLAND_DISPLAY"):
            p = self.win.pos()
            if p.x() != 0 or p.y() != 0:
                self.c["pin_x"], self.c["pin_y"] = p.x(), p.y()

    # ------------------------------------------------ Zustand
    def _push(self, kind, val):
        self.q.put((kind, val))
        if getattr(self, "_bridge", None) is not None:
            try: self._bridge.wake.emit()
            except Exception: pass
    def log(self, t): self._push("log", t)
    def state(self, t, kind): self._push("state", (t, kind))
    def event(self, what, val): self._push(what, val)

    def sub_text(self, kind):
        with self.sc._pending_lock:
            has_p = bool(self.sc.pending)
        if has_p and kind == "warn": return T("q_sub")
        if self.sc.running and kind in ("good", "warn"):
            return T("sub_hot", k=pretty_key(self.c["scan_key"]))
        if not self.sc.running and kind == "muted": return T("sub_stopped")
        return ""

    def _set_style_cached(self, w, key, css):
        sc = getattr(self, "_style_cache", None)
        if sc is None:
            self._style_cache = sc = {}
        wid = id(w)
        if sc.get(wid) != key:
            sc[wid] = key
            w.setStyleSheet(css)

    def render_state(self):
        t, kind = self.cur_state
        sub = self.sub_text(kind)
        col = C["text"] if kind in ("muted", "good") else C.get(kind, C["text"])
        badge_txt = T("badge_live" if kind == "good" else ("badge_busy" if t == T("reading") else "badge_wait" if sub == T("q_sub") else "badge_err") if kind == "warn" else "badge_err" if kind == "bad" else "badge_idle")

        self.st_title.setText(t)
        self._set_style_cached(self.st_title, (col, self.app_theme), f"font-size: 16px; font-weight: 600; color: {col};")
        self.st_sub.setText(sub); self.st_sub.setVisible(bool(sub))
        self._set_badge(self.st_badge, badge_txt, kind)
        self.dot_big.set_kind(kind)
        self.hero_kbd.setText(pretty_key(self.c["scan_key"]))

        self.mini_t.setText(t)
        self._set_style_cached(self.mini_t, (col, self.app_theme), f"font-size: 14px; font-weight: 600; color: {col};")
        self.mini_s.setText(sub); self.mini_s.setVisible(bool(sub))
        self.dot_mini.set_kind(kind)

        want_obj = "stopBtn" if self.sc.running else "primaryBtn"
        if self.sc.running:
            self.startbtn.setText(T("stop")); self.startbtn.set_icon_kind("stop")
            self.mini_run_btn.setText(T("stop")); self.mini_run_btn.set_icon_kind("stop")
        else:
            self.startbtn.setText(T("start")); self.startbtn.set_icon_kind("play")
            self.mini_run_btn.setText(T("start")); self.mini_run_btn.set_icon_kind("play")
        if self.startbtn.objectName() != want_obj:
            self.startbtn.setObjectName(want_obj)
            self.startbtn.style().unpolish(self.startbtn); self.startbtn.style().polish(self.startbtn)
        self._sync_dashboard()

    def render_last(self):
        if not self.last:
            self.last_t.setText(T("last_none"))
            self.last_s.setText(""); self.last_s.hide()
            self.mini_last.setText(T("last_none"))
            return
        n, st, t = self.last
        title = T("last_ok", n=n, t=t) + (f" · {st}" if st else "")
        self.last_t.setText(title)
        self.last_s.setText(T("last_look")); self.last_s.show()
        self.mini_last.setText(title)

    def _set_engine_pill(self, is_paddle, err=None):
        self._last_engine_state = (bool(is_paddle), err)
        if is_paddle:
            self._set_badge(self.eng_pill, "PaddleOCR", "good")
            self.eng_dot.set_kind("good")
            self.engine_l.setText(T("engine_paddle_s"))
            self._set_style_cached(self.engine_l, ("good", self.app_theme), f"font-size: 12px; color: {C['good']};")
            if getattr(self, "side_eng_lbl", None): self.side_eng_lbl.setText("OCR: PaddleOCR")
        elif err:
            self._set_badge(self.eng_pill, "Tesseract", "warn")
            self.eng_dot.set_kind("warn")
            self.engine_l.setText(T("engine_tess_s") + f" ({err})")
            self._set_style_cached(self.engine_l, ("warn", self.app_theme), f"font-size: 12px; color: {C['warn']};")
            if getattr(self, "side_eng_lbl", None): self.side_eng_lbl.setText("OCR: Tesseract")
        else:
            self._set_badge(self.eng_pill, T("engine_load"), "muted")
            self.eng_dot.set_kind("muted")
            self.engine_l.setText(T("engine_load"))
            self._set_style_cached(self.engine_l, ("muted", self.app_theme), f"font-size: 12px; color: {C['muted']};")
            if getattr(self, "side_eng_lbl", None): self.side_eng_lbl.setText("OCR: " + T("engine_load"))

    def show_engine(self):
        if self.demo_mode: return
        if paddle_available() and _paddle_err is None:
            self._set_engine_pill(True)
        elif _paddle_err:
            self._set_engine_pill(False, _paddle_err)
        elif tesseract_ok():
            self._set_engine_pill(False, "ONNX")
        else:
            self._set_engine_pill(False)

    def _sync_logbox(self):
        self.logbox.setPlainText("\n".join(self.logs))

    def pump(self):
        try:
            while True:
                kind, v = self.q.get_nowait()
                if kind == "log":
                    line = time.strftime("%H:%M:%S  ") + v
                    self.logs.insert(0, line); del self.logs[80:]
                    self._sync_logbox()
                elif kind == "state":
                    self.cur_state = v; self.render_state()
                elif kind == "last":
                    self.last = (v[0], v[1], time.strftime("%H:%M")); self.render_last()
                    act = (self.ovl_data or {}).get("active") or {}
                    stops = act.get("stops") or []
                    if stops and v[1]:
                        self.visit_tracker.mark_trade(str(act.get("id") or ""), stops, int(act.get("step") or 0), str(v[1]))
                elif kind == "engine":
                    self.show_engine()
                elif kind == "keys":
                    self.key_pill.setText(pretty_key(self.c["scan_key"]))
                    self.hero_kbd.setText(pretty_key(self.c["scan_key"]))
                    self.save()
                elif kind == "running":
                    self.render_state()
                    if not v:
                        self._ensure_ovl_hotkeys()
                elif kind == "queue":
                    self.qlbl.setText(T("q_code", n=v) if v else "")
                    self.qlbl.setVisible(bool(v))
                    if v:
                        self.last_s.setText(T("q_sub")); self.last_s.show()
                    else:
                        self.render_last()
                elif kind == "popup":
                    self._show_window()
                    if not (self.topmost or self.compact):
                        self._apply_topmost_native(True)
                        self.qt["QTimer"].singleShot(1500, lambda: self._apply_topmost_native(self.topmost or self.compact))
                elif kind == "show":
                    self._show_window()
                elif kind == "cmd":
                    if v == "scan": self.sc.trigger("scan")
                    elif v == "show": self._show_window()
                    elif v == "pin": self.set_topmost(not self.topmost)
                    elif v == "compact": self.set_compact(not self.compact)
                    elif v == "overlay": self.set_ovl_on(not bool(self.c.get("ovl_on")))
                    elif v == "overlay-lock": self.set_ovl_locked(not bool(self.c.get("ovl_locked", True)))
                    elif v == "overlay-zen":
                        self.c["ovl_zen"] = not bool(self.c.get("ovl_zen", False)); self.save()
                        if getattr(self, "toggles", None) and "ovl_zen" in self.toggles:
                            self.toggles["ovl_zen"].setChecked(self.c["ovl_zen"])
                        self._sync_ovl_preview()
                        if self.overlay is not None:
                            self.overlay._layout_key = None; self.overlay._relayout()
                elif kind == "peek":
                    if not self.recording and self.overlay is not None:
                        self.overlay.set_peeking(bool(v))
                elif kind == "ovl_cmd":
                    self._on_ovl_cmd(v[0], v[1])
                elif kind == "tel_status":
                    prev_ts = self.tel_status
                    self.tel_status = v
                    with self._deck_lock:
                        if prev_ts == "live" and v not in ("live", "off") and self._had_cargo_aboard:
                            self._crash_warn = True
                    self._sync_tel_ui()
                elif kind == "tel_state":
                    self._on_tel_state(v)
                elif kind == "ovl_data":
                    if v == self.ovl_data and not self._pair_err:
                        continue
                    prev_act_d = (self.ovl_data or {}).get("active") or {}
                    prev_step_d = int(prev_act_d.get("step") or 0)
                    prev_aid_d = str(prev_act_d.get("id") or "")
                    self._pair_err = False
                    with self._deck_lock:
                        self.ovl_data = v
                    act_n = (v or {}).get("active") if isinstance(v, dict) else None
                    new_aid_d = str((act_n or {}).get("id") or "")
                    new_step_d = int((act_n or {}).get("step") or 0)
                    if new_aid_d != prev_aid_d:
                        self.visit_tracker.reset(new_aid_d)
                    elif new_step_d < prev_step_d:
                        self.visit_tracker.rewind_to(new_aid_d, new_step_d)
                        for dk in list(self._autostep_done):
                            if dk[0] == new_aid_d and dk[1] >= new_step_d:
                                self._autostep_done.discard(dk)
                    if self.overlay is not None and not self._ovl_test_on:
                        self.overlay.set_data(v, note=None)
                    self._sync_dashboard()
                elif kind == "glog_found":
                    self._apply_gamelog_found(v)
                elif kind == "doc_res":
                    icons = {"ok": "✓", "warn": "!", "bad": "×"}
                    txt = "\n".join(f"{icons.get(k, '·')}  {m}" for k, m in v)
                    if getattr(self, "doc_out", None):
                        self.doc_out.setText(txt)
                        self.doc_out.show()
                    self.log("Telemetrie-Doktor: " + " | ".join(m for _, m in v))
                elif kind == "ovl_pair_err":
                    if v:
                        if not self._pair_err:
                            self._pair_err = True
                            self.log(T("pair_stale_ovl"))
                        if self.overlay is not None and not self._ovl_test_on:
                            self.overlay.set_data(self.ovl_data, note=T("pair_stale_ovl"))
                        self._sync_dashboard()
                    elif self._pair_err:
                        self._pair_err = False
                        if self.overlay is not None and not self._ovl_test_on:
                            self.overlay.set_data(self.ovl_data, note=None)
                        self._sync_dashboard()
                elif kind == "autostep_ok":
                    key, s_name = v
                    self._autostep_busy.discard(key)
                    self._autostep_done.add(key)
                    self.log(T("tel_autostep_log", s=s_name))
                elif kind == "autostep_fail":
                    self._autostep_busy.discard(v)
                elif kind == "upd_found":
                    self.upd_checking = False; self.upd_info = v; self.upd_msg = ""
                    self.render_update_ui()
                elif kind == "upd_none":
                    self.upd_checking = False; self.upd_msg = ""
                    if v: self.log(T("upd_none", v=VERSION))
                    self.render_update_ui()
                elif kind == "upd_err":
                    self.upd_checking = False; self.upd_busy = False; self.upd_msg = ""
                    if v: self.log(v)
                    self.render_update_ui()
                elif kind == "upd_prog":
                    self.upd_msg = v
                    self.render_update_ui()
                elif kind == "upd_restart":
                    self._finish_update_restart(v)
        except queue.Empty:
            pass

    # ------------------------------------------------ Updates & Was ist neu
    def _current_notes(self):
        pn = self.c.get("pending_notes")
        if isinstance(pn, dict):
            lst = pn.get(LANG) or pn.get("en") or pn.get("de")
            if isinstance(lst, list) and lst:
                return lst[:5]
        return WHATS_NEW.get(LANG) or WHATS_NEW["en"]

    def dismiss_news(self):
        self.show_news = False
        self.c["last_seen_ver"] = VERSION
        self.c["pending_notes"] = {}
        self.save()
        if getattr(self, "news_card", None): self.news_card.hide()
        if getattr(self, "news_gap", None): self.news_gap.hide()

    def reopen_news(self):
        self.show_news = True
        if getattr(self, "news_card", None): self.news_card.show()
        if getattr(self, "news_gap", None): self.news_gap.show()

    def render_update_ui(self):
        has = bool(self.upd_info and ver_gt(self.upd_info.get("ver"), VERSION))
        if getattr(self, "upd_banner", None):
            self.upd_banner.setVisible(has)
            self.upd_gap.setVisible(has)
            if getattr(self, "news_card", None):
                show_n = self.show_news and not has
                self.news_card.setVisible(show_n)
                self.news_gap.setVisible(show_n)
            if has:
                v = self.upd_info["ver"]
                self.upd_b_title.setText(T("upd_avail", v=v))
                if self.upd_msg:
                    self.upd_b_sub.setText(self.upd_msg)
                else:
                    pts = parse_release_notes(self.upd_info.get("body") or "", LANG)
                    self.upd_b_sub.setText(pts[0] if pts else f"GitHub Release {self.upd_info.get('tag') or 'v' + v}")
                self.upd_b_btn.setEnabled(not self.upd_busy)
                self.upd_b_btn.setText(T("upd_checking") if self.upd_busy else T("upd_btn"))
        if getattr(self, "upd_pill", None):
            if has:
                self._set_badge(self.upd_pill, T("upd_badge_new", v=self.upd_info["ver"]), "warn")
                self.upd_set_btn.setText(T("upd_btn"))
                want_uobj = "primaryBtn"
            else:
                self._set_badge(self.upd_pill, T("upd_checking") if self.upd_checking else T("upd_current"), "muted" if self.upd_checking else "good")
                self.upd_set_btn.setText(T("upd_checking") if self.upd_checking else T("upd_check"))
                want_uobj = "smallBtn"
            self.upd_set_btn.setEnabled(not self.upd_busy and not self.upd_checking)
            if self.upd_set_btn.objectName() != want_uobj:
                self.upd_set_btn.setObjectName(want_uobj)
                self.upd_set_btn.style().unpolish(self.upd_set_btn); self.upd_set_btn.style().polish(self.upd_set_btn)
            if self.upd_msg:
                self.upd_ver_l.setText(self.upd_msg)
            else:
                self.upd_ver_l.setText(f"SC CargoDeck Capture · v{VERSION}")

    def _on_upd_set_click(self):
        if self.upd_info and ver_gt(self.upd_info.get("ver"), VERSION):
            self.start_update()
        else:
            self.check_updates(True)

    def check_updates(self, manual=False):
        if self.upd_busy or self.upd_checking or self.demo_mode:
            return
        self.upd_checking = True
        if manual:
            self.render_update_ui()
        def go():
            try:
                rel = fetch_latest_release(self.c.get("url") or "https://sccargodeck.com")
                if rel and ver_gt(rel.get("ver"), VERSION):
                    self._push("upd_found", rel)
                else:
                    self._push("upd_none", manual)
            except Exception:
                self._push("upd_err", T("upd_err") if manual else "")
        threading.Thread(target=go, daemon=True).start()

    def start_update(self):
        if self.upd_busy or not self.upd_info or self.demo_mode:
            return
        rel = dict(self.upd_info)
        v = rel["ver"]
        self.upd_busy = True
        self.upd_msg = T("upd_dl", v=v, p=0)
        self.render_update_ui()
        self.log(self.upd_msg)
        def go():
            try:
                def prog(stage, pct):
                    msg = T("upd_dl", v=v, p=pct) if stage == "dl" else T("upd_inst")
                    self._push("upd_prog", msg)
                new_script = install_linux_update(rel, self.c, on_progress=prog)
                self._push("upd_restart", (new_script, v))
            except Exception as e:
                self._push("upd_err", T("upd_fail", e=str(e)))
        threading.Thread(target=go, daemon=True).start()

    def _finish_update_restart(self, info):
        global _INSTANCE_LOCK_FH
        new_script, v = info
        was_run = self.sc.running
        self.log(T("upd_done", v=v))
        # pending_notes / last_seen_ver wurden bereits atomar von install_linux_update() in scanner.json geschrieben!
        cmd = [sys.executable, new_script, "--restart", "--updated"]
        if was_run:
            cmd.append("--was-running")
        try:
            subprocess.Popen(cmd, start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except Exception as e:
            self.upd_busy = False
            self.log(T("upd_fail", e=str(e)))
            self.render_update_ui()
            return
        self._teardown()
        if _INSTANCE_LOCK_FH is not None:
            try: fcntl.flock(_INSTANCE_LOCK_FH.fileno(), fcntl.LOCK_UN)
            except Exception: pass
            try: _INSTANCE_LOCK_FH.close()
            except Exception: pass
            _INSTANCE_LOCK_FH = None
        self.qapp.quit()

    # ------------------------------------------------ Einstellungen
    def read(self):
        self.c["url"] = self.url_edit.text().strip().rstrip("/")
        code = re.sub(r"[^A-Z2-9]", "", self.code_edit.text().strip().upper())[:12]
        self.c["code"] = code
        if self.code_edit.text() != code:
            self.code_edit.setText(code)
        self.c["mode"] = "hotkey"
        for k in ("sounds", "notify", "autostart", "topmost",
                  "tel_on", "ovl_on", "ovl_locked", "ovl_ship_bar", "ovl_zen", "ovl_ghost", "ovl_autohide", "ovl_oled", "audio_copilot",
                  "deck_on", "deck_lan", "gamelog_on",
                  "tel_sync_ship", "tel_sync_loc", "tel_autostep", "tel_sync_contract", "tel_sync_session", "tel_sync_budget"):
            if k in self.toggles:
                self.c[k] = self.toggles[k].isChecked()
        if getattr(self, "ovl_zone_cb", None) is not None:
            self.c["ovl_zone"] = self.zone_map.get(self.ovl_zone_cb.currentText(), "mid_right")
        if getattr(self, "ovl_mon_cb", None) is not None:
            self.c["ovl_monitor"] = self.ovl_mon_map.get(self.ovl_mon_cb.currentText(), "auto")
        if getattr(self, "tel_pass_edit", None) is not None:
            self.c["tel_pass"] = self.tel_pass_edit.text().strip()
        if getattr(self, "ovl_op_sl", None) is not None:
            self.c["ovl_opacity"] = int(self.ovl_op_sl.value())
        self.topmost = self.c["topmost"]
        self.c["compact"] = self.compact
        self.c["pinned"] = self.topmost
        self.c["shot"] = self.shot_cb.currentText() or "auto"
        self.c["lang"] = LANG
        if self.screen_cb is not None:
            self.c["screen"] = self.scr_names.get(self.screen_cb.currentText(), "auto")

    def save(self):
        if self.demo_mode: return
        try: save_conf(self.c)
        except Exception as e: self.log(str(e))

    def apply(self):
        prev_code = str(self.c.get("code") or "")
        self.read(); self.save()
        if str(self.c.get("code") or "") != prev_code:
            self._pair_err = False
            if self.overlay is not None:
                self.overlay.set_data(self.ovl_data, note=None)
        if not self.demo_mode:
            self._apply_telemetry_conf()
            self._sync_gamelog_async()
            self._apply_overlay_vis()
            self._sync_deck_server()
            if self.c.get("ovl_on") or self.c.get("tel_on"):
                self._fetch_overlay_async()
        if self.overlay is not None:
            self.overlay._sync_visibility()
            self.overlay._sync_hover_timer()
            self.overlay._layout_key = None
            self.overlay._vis_key = None
            self.overlay._relayout()
        self._sync_ovl_ui()
        if self.sc.running:
            self.sc.show_running()
            ovl_k = self.c.get("ovl_key") or "<ctrl>+<alt>+o"
            lock_k = self.c.get("lock_key") or "<ctrl>+<alt>+l"
            peek_k = self.c.get("peek_key") or "<f8>"
            keys = (self.c["scan_key"], "", ovl_k, lock_k, peek_k)
            if not self.sc.hot.ok or getattr(self, "_ovl_hot_keys", None) != keys:
                self.sc.hot.start(*keys)
                self._ovl_hot_keys = keys
            if os.environ.get("WAYLAND_DISPLAY") and keys != self.sc.portal_keys and keys != self._portal_declined_keys:
                if self.sc.portal.start(*keys): self.sc.portal_keys = keys; self.log(T("hk_portal_wait"))
                else: self._portal_declined_keys = keys
        else:
            self.render_state()
            self._ensure_ovl_hotkeys(force=False)

    # ------------------------------------------------ In-Game Overlay, QR-Deck & Live-Telemetrie
    def _hdiv(self):
        d = self.qt["QFrame"](); d.setObjectName("divider")
        return d

    def _target_ovl_screen(self, force_detect=False):
        screens = self.qt["QGuiApplication"].screens()
        if not screens:
            return None
        msel = str(self.c.get("ovl_monitor") or "auto")
        if msel != "auto":
            by_name = next((s for s in screens if s.name() == msel), None)
            if by_name is not None:
                return by_name
            if msel.isdigit() and 0 <= int(msel) < len(screens):
                return screens[int(msel)]
        # Automatisch: exakt den Monitor von Star Citizen (Fullscreen, Borderless & Windowed) wählen, sonst KDE Primary Screen
        if os.environ.get("WAYLAND_DISPLAY") and not self.demo_mode:
            live_out = str(getattr(self.overlay, "_sc_out_name", "") or "") if self.overlay is not None else ""
            sc_out, pri_out = _detect_sc_output_linux(force=force_detect)
            for want in (sc_out, live_out, pri_out):
                if want:
                    hit = next((s for s in screens if s.name() == want), None)
                    if hit is not None:
                        return hit
        return self.qt["QGuiApplication"].primaryScreen() or screens[0]

    def _kwin_sync_overlay(self, keep_above=True):
        if not os.environ.get("WAYLAND_DISPLAY"):
            return
        if self.overlay is not None and self.overlay._use_layer_shell():
            self._position_overlay()
            return
        zone = str(self.c.get("ovl_zone") or "mid_right")
        mon_rect = None
        msel = str(self.c.get("ovl_monitor") or "auto")
        if msel != "auto":
            sc = self._target_ovl_screen()
            if sc:
                g = sc.availableGeometry()
                mon_rect = (g.x(), g.y(), g.width(), g.height())
        _kwin_apply_window_props(os.getpid(), keep_above=keep_above, caption="Cargo Deck Overlay", zone=zone, mon_rect=mon_rect)

    def _position_overlay(self, force_detect=False, force_recreate=False):
        if self.overlay is None:
            return
        zone = str(self.c.get("ovl_zone") or "mid_right")
        sc = self._target_ovl_screen(force_detect=force_detect)
        if os.environ.get("WAYLAND_DISPLAY"):
            if self.overlay._use_layer_shell():
                cxy = (self.c.get("ovl_x"), self.c.get("ovl_y")) if zone == "custom" and isinstance(self.c.get("ovl_x"), int) and isinstance(self.c.get("ovl_y"), int) else None
                self.overlay.apply_wayland_placement(sc, zone, custom_xy=cxy, force_recreate=force_recreate)
                return
            self.qt["QTimer"].singleShot(85, lambda: self._kwin_sync_overlay(True))
            return
        if zone == "custom":
            x, y = self.c.get("ovl_x"), self.c.get("ovl_y")
            if isinstance(x, int) and isinstance(y, int):
                if sc is not None and str(self.c.get("ovl_monitor") or "auto") != "auto":
                    g = sc.availableGeometry()
                    nx = max(g.left(), min(x, g.right() - self.overlay.width() + 1))
                    ny = max(g.top(), min(y, g.bottom() - self.overlay.height() + 1))
                    self.overlay.move(nx, ny); return
                pos = self._clamp_to_screens(x, y, self.overlay.width(), self.overlay.height())
                if pos:
                    self.overlay.move(pos[0], pos[1]); return
        if not sc:
            return
        g = sc.availableGeometry()
        ww, wh = self.overlay.width(), self.overlay.height()
        # Helm-Rand-Abstand (68 px seitlich, 52 px oben/unten) hält bewegliche SC-Helm-Gradzahlen am Rand frei
        if zone == "top_left": nx, ny = g.left() + 68, g.top() + 52
        elif zone == "mid_left": nx, ny = g.left() + 68, g.top() + max(240, round(g.height() * 0.34))
        elif zone == "bot_right": nx, ny = g.right() - ww - 68, g.bottom() - wh - max(56, round(g.height() * 0.05))
        elif zone == "uw_left": nx, ny = g.left() + 68, g.top() + max(24, (g.height() - wh) // 2)
        elif zone == "uw_right": nx, ny = g.right() - ww - 68, g.top() + max(24, (g.height() - wh) // 2)
        else: nx, ny = g.right() - ww - 68, g.top() + max(390, round(g.height() * 0.40))
        self.overlay.move(nx, ny)

    def _on_ovl_zone_changed(self):
        self.read()
        if str(self.c.get("ovl_zone") or "mid_right") != "custom":
            self.c["ovl_x"] = None
            self.c["ovl_y"] = None
            if self.overlay is not None:
                self.overlay._ls_custom_xy = None
        self.save()
        self._position_overlay(force_detect=True, force_recreate=True)
        self._sync_ovl_preview()
        self._sync_dashboard()

    def _init_overlay(self):
        self.overlay = self._ovl_cls(self.c, visit_tracker=self.visit_tracker)
        self.overlay.command.connect(self._on_ovl_cmd)
        self.overlay.moved.connect(self._on_ovl_moved)
        self.overlay.resized.connect(lambda: self._position_overlay() if str(self.c.get("ovl_zone") or "mid_right") != "custom" else None)
        if self.c.get("ovl_on"):
            self._position_overlay()

    def _on_ovl_moved(self, x, y):
        if not self.demo_mode:
            self.c["ovl_x"], self.c["ovl_y"] = int(x), int(y)
            self.c["ovl_zone"] = "custom"
            if getattr(self, "ovl_zone_cb", None) is not None:
                self.ovl_zone_cb.blockSignals(True)
                self.ovl_zone_cb.setCurrentText(T("zone_custom"))
                self.ovl_zone_cb.blockSignals(False)
            self.save()
            self._sync_ovl_preview()
            self._sync_dashboard()

    def _sync_deck_server(self):
        if self.demo_mode:
            self._sync_deck_ui()
            return
        if self.c.get("deck_on"):
            self.deck_srv.start(lan=bool(self.c.get("deck_lan", False)), port=int(self.c.get("deck_port", 29430) or 29430))
        else:
            self.deck_srv.stop()
        self._sync_deck_ui()
        self._sync_dashboard()

    def _open_deck_url(self):
        if self.deck_srv.url:
            try:
                if not self.qt["QDesktopServices"].openUrl(self.qt["QUrl"](self.deck_srv.url)):
                    _spawn_reap(["xdg-open", self.deck_srv.url])
            except Exception:
                try: _spawn_reap(["xdg-open", self.deck_srv.url])
                except Exception: pass

    def _copy_deck_url(self):
        if self.deck_srv.url:
            self.qapp.clipboard().setText(self.deck_srv.url)
            self.log(T("copied"))

    def _deck_state_payload(self):
        with self._deck_lock:
            st = dict(self.tel_state) if isinstance(self.tel_state, dict) else {}
            ovl_snap = dict(self.ovl_data) if isinstance(self.ovl_data, dict) else {}
            ship_locs = list(self.c.get("ship_locs") or [])[:8]
            c_warn, c_ship, c_loc = self._crash_warn, self._crash_ship, self._crash_loc
            runs, losses = self._ledger_runs, self._ledger_losses
            evs = list(self._ledger_events[:8])
        tel_out = {
            "connected": self.tel_status == "live",
            "inShip": bool(st.get("in_ship")),
            "ship": st.get("ship") or "",
            "loc": st.get("loc") or "",
            "system": st.get("system") or "",
            "speed": st.get("speed_ms") or 0,
            "speedUnit": "ms" if self.c.get("tel_speed_unit") == "ms" else "kmh",
            "alt": st.get("alt_m") or 0,
            "radarAlt": st.get("radar_alt_m") or 0,
            "h2": st.get("h2_pct") if st.get("h2_pct") is not None else 0,
            "qtFuel": st.get("qt_pct") if st.get("qt_pct") is not None else 0,
            "qt": st.get("qt_state") in ("aligning", "traveling"),
            "qtState": st.get("qt_state") or "off",
            "qtSpool": st.get("qt_spool") or 0,
            "qtDest": st.get("qt_dest") or "",
            "qtDistM": st.get("qt_dist_m") or 0,
            "qtEta": st.get("qt_eta") or 0,
            "landed": bool(st.get("landed")),
            "doorsOpen": bool(st.get("doors_open")),
            "doorsLocked": st.get("doors_locked"),
            "enginesOn": st.get("engines_on"),
            "shieldsOn": st.get("shields_on"),
            "weaponsOn": st.get("weapons_on"),
            "cruise": st.get("cruise"),
            "vtol": st.get("vtol"),
            "proxWarn": bool(st.get("prox_warn")),
            "armistice": st.get("armistice"),
            "masterMode": st.get("master_mode") or "",
            "hit": bool(st.get("hit")),
            "misl": bool(st.get("misl")),
            "shieldPct": st.get("shield_pct"),
            "shieldFaces": st.get("shield_faces") or [],
            "boostPct": st.get("boost_pct"),
            "decoy": st.get("decoy"),
            "noise": st.get("noise"),
            "o2": st.get("o2_pct"),
            "extTemp": st.get("ext_temp"),
            "grav": st.get("grav"),
            "breathable": st.get("breathable"),
            "rad": st.get("rad_rate") or 0,
            "serverFps": st.get("server_fps") or 0,
            "serverHealth": st.get("server_health") or "",
            "contract": {
                "title": (st.get("contract") or {}).get("title", ""),
                "giver": (st.get("contract") or {}).get("giver", ""),
                "obj": (st.get("contract") or {}).get("obj", ""),
                "objs": (st.get("contract") or {}).get("objs") or [],
                "done": (st.get("contract") or {}).get("done", 0),
                "total": (st.get("contract") or {}).get("total", 0),
                "endsMs": (st.get("contract") or {}).get("ends_ms"),
            } if st.get("contract") else None,
        }
        ph_d = st.get("phase") or "standby"
        act_d = ovl_snap.get("active") if isinstance(ovl_snap.get("active"), dict) else {}
        stops_d = act_d.get("stops") or []
        if stops_d:
            stops_enriched = []
            for st_item in stops_d:
                if isinstance(st_item, dict):
                    st_c = dict(st_item)
                    st_c["autoLoad"] = _stop_auto_load(st_item)
                    stops_enriched.append(st_c)
            act_copy = dict(act_d); act_copy["stops"] = stops_enriched
            ovl_snap = dict(ovl_snap); ovl_snap["active"] = act_copy
            stops_d = stops_enriched
        step_d = max(0, min(len(stops_d) - 1, int(act_d.get("step") or 0))) if stops_d else 0
        t_idx = _pick_nav_stop_idx(stops_d, step_d, st if st else None, ph_d, visit_tracker=self.visit_tracker, aid=str(act_d.get("id") or "")) if stops_d else 0
        nav_stop = stops_d[t_idx] if stops_d else None
        after_stop_d = stops_d[t_idx + 1] if (stops_d and t_idx + 1 < len(stops_d)) else None
        c_d, c_l, c_a = _parse_contract_nav(st.get("contract") if st else None)
        nav_out = _build_nav_plan(st, nav_stop, c_d, c_l, T, c_a, after_stop=after_stop_d) if (st or nav_stop) else None
        if nav_out is not None:
            nav_out["target_idx"] = t_idx
            with self._deck_lock:
                nav_out["progress"] = _update_leg_progress(self._deck_leg_track, nav_out, st if st else None)
        elapsed_h = max(0.05, (time.time() - self._session_start_ts) / 3600.0)
        net_uec = int(st.get("session_profit") or 0)
        return {
            "lang": LANG,
            "theme": "light" if self.c.get("app_theme") == "light" else "dark",
            "phase": ph_d,
            "tel": tel_out,
            "nav": nav_out,
            "ovl": ovl_snap,
            "shipLocs": ship_locs,
            "crashWarn": c_warn,
            "crashShip": c_ship,
            "crashLoc": c_loc,
            "ledger": {
                "netUec": net_uec,
                "perHour": round(net_uec / elapsed_h) if net_uec else 0,
                "runs": runs,
                "losses": losses,
                "events": evs,
            },
        }

    def _deck_handle_cmd(self, cmd, obj):
        if cmd == "scan":
            self._push("cmd", "scan"); return {"ok": True, "msg": "Scan"}
        if cmd in ("prev", "next", "recalc"):
            oc = "replan" if cmd == "recalc" else cmd
            self._push("ovl_cmd", (oc, "")); return {"ok": True}
        if cmd == "loss":
            raw_r = str(obj.get("reason") or "bug").strip().lower()
            reason = raw_r if raw_r in ("bug", "crash", "pirate") else "bug"
            with self._deck_lock:
                self._ledger_losses += 1
                loc = (self.tel_state or {}).get("loc") or ""
                self._ledger_events.insert(0, {"kind": "loss", "label": f"Verlust ({reason})", "delta": 0, "loc": loc, "time": time.strftime("%H:%M")})
                del self._ledger_events[20:]
            return {"ok": True, "msg": f"Loss ({reason})"}
        if cmd == "crash_ack":
            with self._deck_lock:
                self._crash_warn = False
            return {"ok": True}
        return {"ok": False}

    def _run_tel_doctor(self):
        self.read()
        addr = self.c.get("tel_addr") or "127.0.0.1:2942"
        pw = self.c.get("tel_pass") or ""
        def go():
            res = diagnose_telemetry(addr, pw)
            self._push("doc_res", res)
        threading.Thread(target=go, daemon=True).start()

    def _audio_copilot_check(self, st):
        """Quiet chimes-first Audio Co-Pilot (auto-muted in combat; ship chimes only for pilot)."""
        if not self.c.get("audio_copilot", True) or not self.c.get("sounds", True):
            return
        if not st or not st.get("in_game") or st.get("in_combat"):
            return
        now = time.monotonic()
        def chime(key, snd, cd):
            if now - self._audio_last.get(key, 0.0) >= cd:
                self._audio_last[key] = now
                play(snd)
        is_pil = st.get("is_pilot", True)
        # 1. Ramp open while flying
        if is_pil and st.get("in_ship") and st.get("doors_open") is True and st.get("landed") is False and (st.get("speed_ms") or 0) > 15:
            chime("ramp", "ramp", 25.0)
        # 2. QT arrival <= 10s
        if is_pil and st.get("phase") == "qt" and st.get("qt_eta") is not None and 1 <= st["qt_eta"] <= 10:
            chime("qt10", "qt10", 30.0)
        # 3. Server Health escalated to Red (Freight Elevator risk)
        sh = st.get("server_health") or ""
        if sh == "red" and self._prev_srv_health != "red":
            chime("srv_bad", "srv_bad", 90.0)
        self._prev_srv_health = sh
        # 4. Low QT or H2 fuel (<15%)
        if is_pil and st.get("in_ship") and ((st.get("h2_pct") is not None and st["h2_pct"] < 15) or (st.get("qt_pct") is not None and st["qt_pct"] < 15)):
            chime("fuel", "fuel", 120.0)

    def _record_ship_breadcrumb(self, st):
        """Remember where every landed ship was parked ('Wo steht mein Schiff?')."""
        if not st.get("is_pilot", True):
            return
        ship = (st.get("ship") or "").strip()
        loc = (st.get("loc") or "").strip()
        if not (ship and loc and st.get("landed") is True):
            return
        if (ship, loc) == self._last_loc_saved:
            return
        self._last_loc_saved = (ship, loc)
        with self._deck_lock:
            locs = [x for x in list(self.c.get("ship_locs") or []) if isinstance(x, dict) and x.get("ship") != ship]
            cm = (self.ovl_data or {}).get("cargoMap") or {}
            scu = int(cm.get("used") or 0) if cm.get("ship") == ship else 0
            locs.insert(0, {"ship": ship, "loc": loc, "sys": st.get("system") or "", "scu": scu, "time": time.strftime("%H:%M")})
            self.c["ship_locs"] = locs[:8]
            conf_snap = dict(self.c)
            conf_snap["ship_locs"] = list(self.c["ship_locs"])
        if not self.demo_mode:
            try: save_conf(conf_snap)
            except Exception as e: self.log(str(e))

    def _update_ledger(self, st):
        with self._deck_lock:
            uec = st.get("uec")
            if uec is not None:
                if self._last_uec is not None:
                    delta = int(uec) - int(self._last_uec)
                    if abs(delta) >= 500:
                        if delta > 0: self._ledger_runs += 1
                        self._ledger_events.insert(0, {
                            "kind": "trade" if delta > 0 else "cost",
                            "label": (st.get("loc") or "Transaction"),
                            "delta": delta, "loc": st.get("system") or "", "time": time.strftime("%H:%M"),
                        })
                        del self._ledger_events[20:]
                self._last_uec = int(uec)
            cm = (self.ovl_data or {}).get("cargoMap") or {}
            self._had_cargo_aboard = bool(st.get("in_game") and (cm.get("used") or ((self.ovl_data or {}).get("active"))))
            if self._had_cargo_aboard:
                self._crash_ship = st.get("ship") or self._crash_ship
                self._crash_loc = st.get("loc") or self._crash_loc

    def _toggle_pw_vis(self):
        self._pw_shown = not self._pw_shown
        self.tel_pass_edit.setEchoMode(self.qt["QLineEdit"].Normal if self._pw_shown else self.qt["QLineEdit"].Password)
        self.pw_eye_btn.setText(T("ovl_hide_pw" if self._pw_shown else "ovl_show_pw"))

    def _set_speed_unit(self, unit):
        self.c["tel_speed_unit"] = "ms" if unit == "ms" else "kmh"
        for k, b in (getattr(self, "unit_btns", None) or {}).items():
            b.setProperty("active", "true" if k == self.c["tel_speed_unit"] else "false")
            b.style().unpolish(b); b.style().polish(b)
        self.save()
        if self.overlay is not None:
            self.overlay._sync_visibility()
            self.overlay._sync_hover_timer()
            self.overlay._layout_key = None
            self.overlay._vis_key = None
            self.overlay._relayout()
        self._sync_dashboard()

    def _set_ovl_theme(self, th):
        self.c["ovl_theme"] = "light" if th == "light" else "dark"
        for k, b in (getattr(self, "ovl_theme_btns", None) or {}).items():
            b.setProperty("active", "true" if k == self.c["ovl_theme"] else "false")
            b.style().unpolish(b); b.style().polish(b)
        self.save()
        if self.overlay is not None:
            self.overlay._sync_visibility()
            self.overlay._sync_hover_timer()
            self.overlay._layout_key = None
            self.overlay._vis_key = None
            self.overlay._relayout()
        self._sync_ovl_preview()

    def _on_ovl_opacity(self, val):
        self.c["ovl_opacity"] = int(val)
        self.c["ovl_opacity_v"] = 2
        if getattr(self, "ovl_op_lbl", None):
            self.ovl_op_lbl.setText(T("ovl_op", p=int(val), t=100 - int(val)))
        if self.overlay is not None and self.overlay.isVisible():
            self.overlay.update()
        if getattr(self, "ovl_preview", None) is not None:
            self.ovl_preview.set_state(
                self.c.get("ovl_zone", "mid_right"),
                self.c.get("ovl_theme", "dark"),
                self.c.get("ovl_opacity", 60),
                self.c.get("ovl_zen", False),
                self.c.get("ovl_locked", True),
                bool(self.c.get("ovl_on", False) or self._ovl_test_on),
            )
        if getattr(self, "_op_save_timer", None) is not None:
            self._op_save_timer.start()
        else:
            self.save()

    # ------------------------------------------------ Game.log Auto Preise (Linux)
    def _sync_gamelog_async(self):
        if self.demo_mode:
            return
        on = bool(self.c.get("gamelog_on", False))
        if getattr(self, "_glog_timer", None) is not None:
            if on and not self._glog_timer.isActive():
                self._glog_timer.start()
            elif not on and self._glog_timer.isActive():
                self._glog_timer.stop()
        if not on:
            self._glog = None
            self._sync_gamelog_ui([])
            return
        if self._glog_syncing:
            return
        self._glog_syncing = True
        self._glog_rescan_at = time.monotonic()
        custom_dir = str(self.c.get("gamelog_path") or "")
        def go():
            try:
                found = find_sc_game_logs(custom_dir)
                self._push("glog_found", found)
            except Exception:
                self._push("glog_found", [])
            finally:
                self._glog_syncing = False
        threading.Thread(target=go, daemon=True).start()

    def _apply_gamelog_found(self, found):
        self._glog_last_found = list(found or [])
        if not self.c.get("gamelog_on"):
            self._glog = None
            self._sync_gamelog_ui(self._glog_last_found)
            return
        if found:
            _mt, ch, p = found[0]
            if self._glog is None or self._glog.path != p:
                self._glog = GameLogWatcher(p, ch)
                self._glog.poll()
        else:
            self._glog = None
        self._sync_gamelog_ui(self._glog_last_found)

    def _sync_gamelog_ui(self, found=None):
        if found is None:
            found = list(getattr(self, "_glog_last_found", []) or [])
            if not found and self._glog is not None:
                found = [(0, self._glog.channel, self._glog.path)]
        on = bool(self.c.get("gamelog_on", False))
        if getattr(self, "glog_pill", None):
            if not on:
                self._set_badge(self.glog_pill, T("glog_off"), "muted")
            elif found:
                self._set_badge(self.glog_pill, T("glog_found", ch=found[0][1]), "good")
            else:
                self._set_badge(self.glog_pill, T("glog_none"), "warn")
        if getattr(self, "glog_path_lbl", None):
            if found:
                p_disp = found[0][2].replace(os.path.expanduser("~"), "~")
                self.glog_path_lbl.setText(f"[{found[0][1]}]  {p_disp}")
            elif self.c.get("gamelog_path"):
                self.glog_path_lbl.setText(str(self.c["gamelog_path"]) + " (" + T("glog_none") + ")")
            else:
                self.glog_path_lbl.setText(T("glog_none"))

    def _pick_gamelog_dir(self):
        start_dir = self.c.get("gamelog_path") or os.path.expanduser("~")
        chosen = self.qt["QFileDialog"].getExistingDirectory(self.win, T("glog_pick"), start_dir)
        if chosen:
            self.c["gamelog_path"] = chosen
            self.save()
            self._sync_gamelog_async()

    def _reset_gamelog_dir(self):
        self.c["gamelog_path"] = ""
        self.save()
        self._sync_gamelog_async()

    def _poll_gamelog_tick(self):
        if self.demo_mode or not self.c.get("gamelog_on"):
            if getattr(self, "_glog_timer", None) is not None:
                self._glog_timer.stop()
            return
        now = time.monotonic()
        if (now - self._glog_rescan_at) >= 30.0:
            self._sync_gamelog_async()
        glog = self._glog
        if glog is None or self._glog_posting or self._glog_polling:
            return
        self._glog_polling = True
        code = str(self.c.get("code") or "")
        url = str(self.c.get("url") or "").rstrip("/")
        with self._deck_lock:
            ovl_snap = dict(self.ovl_data) if isinstance(self.ovl_data, dict) else {}

        def go():
            batch = None
            try:
                glog.poll()
                batch = glog.take()
                if not batch:
                    return
                # Echter Kauf/Verkauf aus Game.log -> aktuellen Routenstopp als gehandelt markieren (StopVisitTracker)!
                act_g = ovl_snap.get("active") or {}
                stops_g = act_g.get("stops") or []
                if stops_g:
                    st_g = int(act_g.get("step") or 0)
                    aid_g = str(act_g.get("id") or "")
                    for tr_ev in batch:
                        loc_tr = str(tr_ev.get("loc") or tr_ev.get("shop") or "").strip()
                        self.visit_tracker.mark_trade(aid_g, stops_g, st_g, loc_tr)
                if not CODE_RE.match(code) or not url.startswith("http"):
                    return
                self._glog_posting = True
                try:
                    st, raw = post(f"{url}/api/pair/trade", {"pair": code, "ver": VERSION, "trades": batch}, timeout=8)
                    if 200 <= st < 300:
                        self._push("ovl_pair_err", False)
                        try:
                            parsed = json.loads(raw) if raw else {}
                        except Exception:
                            parsed = {}
                        if isinstance(parsed, dict) and parsed.get("web"):
                            self.sc.mark_web_seen()
                        res_list = parsed.get("results") if isinstance(parsed, dict) else None
                        if isinstance(res_list, list):
                            n_ok = sum(1 for it in res_list if isinstance(it, dict) and it.get("ok", True))
                        elif isinstance(parsed, dict) and parsed.get("saved") is not None:
                            n_ok = int(parsed.get("saved") or 0)
                        else:
                            n_ok = len(batch)
                        if n_ok > 0:
                            self._push("log", T("glog_sent", n=n_ok))
                    elif st == 404:
                        self._push("ovl_pair_err", True)
                    elif st == 429 or st >= 500:
                        glog.requeue(batch)
                except Exception:
                    glog.requeue(batch)
                finally:
                    self._glog_posting = False
            finally:
                self._glog_polling = False
        threading.Thread(target=go, daemon=True).start()

    def set_ovl_on(self, on):
        self.c["ovl_on"] = bool(on)
        self.save()
        self._apply_overlay_vis()
        self._sync_ovl_ui()
        if self.c["ovl_on"] and not self.demo_mode:
            self._fetch_overlay_async()
            self._ensure_ovl_hotkeys()

    def _ensure_ovl_hotkeys(self, force=False):
        if self.demo_mode or self.sc.running:
            return
        # Overlay- & Scan-Tasten immer aktiv halten, aber Portal niemals unnötig neu starten oder doppelt abfragen!
        scan_k = self.c.get("scan_key") or "<ctrl>+ö"
        ovl_k = self.c.get("ovl_key") or "<ctrl>+<alt>+o"
        lock_k = self.c.get("lock_key") or "<ctrl>+<alt>+l"
        peek_k = self.c.get("peek_key") or "<f8>"
        keys = (scan_k, "", ovl_k, lock_k, peek_k)
        if force or not self.sc.hot.ok or getattr(self, "_ovl_hot_keys", None) != keys:
            self.sc.hot.start(scan_k, "", ovl_k, lock_k, peek_k)
            self._ovl_hot_keys = keys
        if os.environ.get("WAYLAND_DISPLAY"):
            want_portal = force or (self.sc.portal_keys != keys and keys != self._portal_declined_keys) or (not self.sc.portal.ok and self.sc.portal_keys is None and keys != self._portal_declined_keys)
            if want_portal:
                if self.sc.portal.start(scan_k, "", ovl_k, lock_k, peek_k):
                    self.sc.portal_keys = keys
                else:
                    self._portal_declined_keys = keys

    def set_ovl_locked(self, on):
        self.c["ovl_locked"] = bool(on)
        self.save()
        if self.overlay is not None:
            self.overlay.set_locked(self.c["ovl_locked"])
        self._sync_ovl_ui()

    def _sync_desktop_bridge(self):
        br = getattr(self, "_desktop_bridge", None)
        if br is None or self.demo_mode:
            return
        want = bool(self.c.get("ovl_on", False) or self._ovl_test_on)
        if want and not br.is_running():
            br.start()
        elif not want and br.is_running():
            br.stop()
            if self.overlay is not None:
                self.overlay._kwin_xy = None
                self.overlay._sc_focused = None

    def _apply_overlay_vis(self, initial=False):
        if self.overlay is None:
            return
        self._sync_desktop_bridge()
        self.overlay.set_locked(bool(self.c.get("ovl_locked", True)))
        if bool(self.c.get("ovl_on", False) or self._ovl_test_on):
            self._position_overlay(force_detect=not initial)
        self.overlay.set_user_visible(bool(self.c.get("ovl_on", False) or self._ovl_test_on))
        self._ensure_ovl_hotkeys()

    def _sync_ovl_ui(self):
        on = bool(self.c.get("ovl_on", False))
        lck = bool(self.c.get("ovl_locked", True))
        if getattr(self, "ovl_lock_btn", None):
            self.ovl_lock_btn.setText(T("ovl_lock_on" if lck else "ovl_lock_off"))
        if getattr(self, "toggles", None):
            if "ovl_on" in self.toggles: self.toggles["ovl_on"].setChecked(on)
            if "ovl_locked" in self.toggles: self.toggles["ovl_locked"].setChecked(lck)
        if getattr(self, "_tray_act_ovl", None): self._tray_act_ovl.setChecked(on)
        if getattr(self, "_tray_act_lck", None): self._tray_act_lck.setChecked(lck)
        self._sync_ovl_preview()
        self._sync_dashboard(force=True)

    def _apply_telemetry_conf(self):
        self.tel_client.configure(
            bool(self.c.get("tel_on", False)),
            str(self.c.get("tel_pass") or ""),
            str(self.c.get("tel_addr") or "127.0.0.1:2942"),
        )
        self._sync_tel_ui()

    def _sync_tel_ui(self):
        st = self.tel_status
        lbl_map = {
            "off": ("tel_st_off", "muted"),
            "need_pass": ("tel_st_need", "warn"),
            "waiting": ("tel_st_wait", "muted"),
            "connected": ("tel_st_wait", "muted"),
            "live": ("tel_st_live", "good"),
            "auth_err": ("tel_st_auth", "bad"),
        }
        tk_, kind = lbl_map.get(st, ("tel_st_off", "muted"))
        self._set_badge(getattr(self, "tel_pill", None), T(tk_), kind)
        self._sync_dashboard(force=True)

    def _on_tel_state(self, st):
        with self._deck_lock:
            self.tel_state = st
        if self.overlay is not None and not self._ovl_test_on:
            self.overlay.set_telemetry(st)
        elif st and self.ovl_data:
            act_v = (self.ovl_data or {}).get("active") or {}
            stops_v = act_v.get("stops") or []
            if stops_v:
                self.visit_tracker.update(str(act_v.get("id") or ""), stops_v, int(act_v.get("step") or 0), st)
        # Dashboard-Kachel max. 1 Hz aktualisieren und nur wenn Übersicht sichtbar (spart 25 QSS-Reparses/s!)
        if self.win.isVisible() and not self.win.isMinimized() and self.page == 0 and (time.monotonic() - self._dash_sync_ts) >= 1.0:
            self._sync_dashboard()
        if not st or not st.get("in_game") or self.demo_mode:
            return
        self._audio_copilot_check(st)
        self._record_ship_breadcrumb(st)
        self._update_ledger(st)
        # Auto-Stop bei Ankunft an nächster Station ODER sauberem Abflug nach Besuch/Handel (StopVisitTracker)
        if self.ovl_data:
            act = (self.ovl_data or {}).get("active")
            stops = (act or {}).get("stops") or []
            step = int((act or {}).get("step") or 0)
            aid = str((act or {}).get("id") or "")
            if aid != self._autostep_route:
                self._autostep_route = aid
                self._autostep_done.clear()
                self._autostep_busy.clear()
                self.visit_tracker.reset(aid)
            if aid and stops:
                self.visit_tracker.update(aid, stops, step, st)
            if self.c.get("tel_autostep", True) and aid and 0 <= step < len(stops) - 1:
                s_nxt = stops[step + 1]
                nxt_name = str(s_nxt.get("name") or "")
                leaf_loc = st.get("loc") or ""
                cur_sys, _, _ = _resolve_astro(leaf_loc, " ".join(st.get("loc_path") or []), explicit_sys=st.get("system") or "")
                nxt_sys, _, _ = _resolve_astro(nxt_name, str(s_nxt.get("place") or ""), str(s_nxt.get("key") or ""), explicit_sys=str(s_nxt.get("sys") or ""))
                sys_ok = (not cur_sys) or (not nxt_sys) or (cur_sys == nxt_sys)
                on_site = (st.get("landed") is True) or (not st.get("in_ship"))
                on_site_next = bool(on_site and nxt_name and leaf_loc and sys_ok and norm_loc_match(leaf_loc, nxt_name))
                key = (aid, step)
                if (on_site_next or self.visit_tracker.is_departed(aid, step)) and key not in self._autostep_done and key not in self._autostep_busy:
                    self._autostep_busy.add(key)
                    self._on_ovl_cmd("next", "", autostep=(key, nxt_name or str(stops[step].get("name") or "")))
        self._maybe_relay_telemetry(st)

    def _maybe_relay_telemetry(self, st):
        code = str(self.c.get("code") or "")
        url = str(self.c.get("url") or "").rstrip("/")
        if not self.c.get("tel_on") or not CODE_RE.match(code) or not url.startswith("http") or self._tel_posting:
            return
        c_live = st.get("contract") or {}
        sig = (st.get("phase"), st.get("ship"), st.get("loc"), st.get("qt_state"), st.get("qt_dest"), c_live.get("id"), c_live.get("done"))
        now = time.monotonic()
        if sig == self._tel_last_sig and (now - self._tel_last_post) < 1.5:
            return
        payload = build_sync_payload(st, self.c)
        if not payload:
            return
        payload["ver"] = VERSION
        self._tel_posting = True
        self._tel_last_sig = sig
        self._tel_last_post = now
        def go():
            try:
                status, raw = post(f"{url}/api/pair/{code}/telemetry", payload, timeout=6)
                if 200 <= status < 300:
                    self._push("ovl_pair_err", False)
                    try:
                        d = json.loads(raw) if raw else {}
                        if isinstance(d, dict) and d.get("web"):
                            self.sc.mark_web_seen()
                    except Exception:
                        pass
                elif status == 404:
                    self._push("ovl_pair_err", True)
            except Exception:
                pass
            finally:
                self._tel_posting = False
        threading.Thread(target=go, daemon=True).start()

    def _poll_overlay_tick(self):
        if self.demo_mode:
            return
        # Monitor-Wechsel läuft event-getrieben über _DesktopLiveBridge; nur ohne Bridge hier pollen!
        br = getattr(self, "_desktop_bridge", None)
        if (br is None or not br.is_running()) and self.overlay is not None and self.overlay.isVisible() and str(self.c.get("ovl_monitor") or "auto") == "auto" and os.environ.get("WAYLAND_DISPLAY"):
            sc = self._target_ovl_screen()
            if sc is not None and sc != self.overlay._ls_screen:
                self._position_overlay()
        if not (self.c.get("ovl_on") or (self.c.get("tel_on") and self.tel_status == "live")):
            return
        self._fetch_overlay_async()

    def _fetch_overlay_async(self):
        code = str(self.c.get("code") or "")
        url = str(self.c.get("url") or "").rstrip("/")
        if self.ovl_fetching or not CODE_RE.match(code) or not url.startswith("http"):
            return
        self.ovl_fetching = True
        def go():
            try:
                req = urllib.request.Request(f"{url}/api/pair/{code}/overlay", headers={"user-agent": f"CargoDeckScanner-Linux/{VERSION}", "X-CD-Ver": VERSION})
                with urllib.request.urlopen(req, timeout=8) as r:
                    if r.status == 200:
                        d = json.loads(r.read().decode("utf-8", "replace"))
                        if isinstance(d, dict) and d.get("web"):
                            self.sc.mark_web_seen()
                        self._push("ovl_data", d)
            except urllib.error.HTTPError as e:
                if e.code == 404:
                    self._push("ovl_pair_err", True)
            except Exception:
                pass
            finally:
                self.ovl_fetching = False
        threading.Thread(target=go, daemon=True).start()

    def _on_ovl_cmd(self, cmd, cid, autostep=None):
        if cmd == "lock":
            self.set_ovl_locked(True)
            return
        if cmd == "reset_pos":
            self.c["ovl_zone"] = "mid_right"
            self.c["ovl_x"] = None
            self.c["ovl_y"] = None
            if self.overlay is not None:
                self.overlay._ls_custom_xy = None
            if getattr(self, "ovl_zone_cb", None) is not None:
                self.ovl_zone_cb.blockSignals(True)
                self.ovl_zone_cb.setCurrentText(T("zone_mid_right"))
                self.ovl_zone_cb.blockSignals(False)
            self.save()
            self._position_overlay(force_detect=True, force_recreate=True)
            self._sync_ovl_preview()
            self._sync_dashboard()
            return
        code = str(self.c.get("code") or "")
        url = str(self.c.get("url") or "").rstrip("/")
        if not CODE_RE.match(code) or not url.startswith("http"):
            if autostep: self._autostep_busy.discard(autostep[0])
            return
        if cmd in ("prev", "replan"):
            act_c = (self.ovl_data or {}).get("active") or {}
            aid_c = str(act_c.get("id") or "")
            step_c = max(0, int(act_c.get("step") or 0) - (1 if cmd == "prev" else 0))
            if aid_c:
                self.visit_tracker.rewind_to(aid_c, step_c)
                for dk in list(self._autostep_done):
                    if dk[0] == aid_c and dk[1] >= step_c:
                        self._autostep_done.discard(dk)
        if cmd == "pick" and self.overlay is not None:
            self.overlay.close_picker()
        def go():
            try:
                st, raw = post(f"{url}/api/pair/{code}/overlay", {"cmd": cmd, "id": cid or None}, timeout=8, headers={"X-CD-Ver": VERSION})
                if 200 <= st < 300:
                    self._push("ovl_pair_err", False)
                    d = json.loads(raw)
                    if isinstance(d, dict) and d.get("web"):
                        self.sc.mark_web_seen()
                    self._push("ovl_data", d)
                    if autostep:
                        self._push("autostep_ok", autostep)
                    if self.c.get("sounds"): play("on")
                else:
                    if st == 404:
                        self._push("ovl_pair_err", True)
                    if autostep:
                        self._push("autostep_fail", autostep[0])
            except Exception:
                if autostep:
                    self._push("autostep_fail", autostep[0])
        threading.Thread(target=go, daemon=True).start()

    def start_scanner(self):
        if self.sc.running:
            return
        self.read(); self.save()
        if not self.sc.start() and not self.compact:
            self.show_page(4)

    def toggle_run(self):
        self.read(); self.save()
        if self.sc.running: self.sc.stop()
        else:
            if not self.sc.start() and not self.compact:
                self.show_page(4)

    def test_shot(self):
        self.read()
        def go():
            im = None
            try:
                forget_monitor()
                im, how = screenshot(self.c["shot"], self.c.get("screen", "auto"))
                self.log(T("shot_ok", m=how, w=im.width, h=im.height))
                out = os.path.join(_private_run_dir(), "cargodeck-screenshot-test.png")
                im.save(out)
                try: os.chmod(out, 0o600)
                except OSError: pass
                self.log(T("shot_saved", p=out))
            except Exception as e:
                self.log(str(e))
            finally:
                if im is not None:
                    try: im.close()
                    except Exception: pass
        threading.Thread(target=go, daemon=True).start()

    def start_record(self, name):
        # Nochmaliges Klicken auf denselben Button bricht sauber ab
        if self.recording == name:
            pill = (getattr(self, "key_pills", None) or {}).get(name) or getattr(self, "key_pill", None)
            if pill: pill.setText(pretty_key(self.c.get(name) or ""))
            self._stop_record()
            return
        if self.recording:
            old_n = self.recording
            old_p = (getattr(self, "key_pills", None) or {}).get(old_n)
            if old_p: old_p.setText(pretty_key(self.c.get(old_n) or ""))
            self._stop_record()
        self.recording = name
        pill = (getattr(self, "key_pills", None) or {}).get(name) or getattr(self, "key_pill", None)
        if pill: pill.setText(T("press"))
        rb = (getattr(self, "rec_btns", None) or {}).get(name)
        if rb: rb.setText("Esc")
        fw = self.qapp.focusWidget()
        if fw is not None:
            fw.clearFocus()
        self.win.activateWindow()
        self.win.setFocus()

    def _stop_record(self):
        old_n = self.recording
        self.recording = None
        if old_n:
            rb = (getattr(self, "rec_btns", None) or {}).get(old_n)
            if rb: rb.setText(T("record"))

    def handle_record_key(self, e):
        if not self.recording:
            return False
        Qt = self.qt["Qt"]
        k = e.key()
        if (k in (Qt.Key_Control, Qt.Key_Shift, Qt.Key_Alt, Qt.Key_Meta, Qt.Key_AltGr,
                  Qt.Key_Super_L, Qt.Key_Super_R, Qt.Key_Hyper_L, Qt.Key_Hyper_R,
                  Qt.Key_CapsLock, Qt.Key_NumLock, Qt.Key_Multi_key, Qt.Key_Mode_switch, Qt.Key_unknown)
                or (0x01001250 <= int(k) <= 0x010012ff)):
            return True
        if k == Qt.Key_Escape:
            pill = (getattr(self, "key_pills", None) or {}).get(self.recording) or getattr(self, "key_pill", None)
            if pill: pill.setText(pretty_key(self.c.get(self.recording) or ""))
            self._stop_record()
            return True
        mods = e.modifiers()
        held = []
        if mods & Qt.ControlModifier: held.append("<ctrl>")
        if mods & Qt.AltModifier: held.append("<alt>")
        if mods & Qt.ShiftModifier: held.append("<shift>")
        if mods & Qt.MetaModifier: held.append("<cmd>")

        standalone_ok = {
            Qt.Key_Insert: "<insert>", Qt.Key_Delete: "<delete>", Qt.Key_Home: "<home>", Qt.Key_End: "<end>",
            Qt.Key_PageUp: "<page_up>", Qt.Key_PageDown: "<page_down>",
            Qt.Key_Pause: "<pause>", Qt.Key_Print: "<print_screen>", Qt.Key_ScrollLock: "<scroll_lock>",
        }
        special = {
            Qt.Key_Return: "<enter>", Qt.Key_Enter: "<enter>", Qt.Key_Space: "<space>", Qt.Key_Tab: "<tab>", Qt.Key_Backtab: "<tab>",
            Qt.Key_Backspace: "<backspace>", Qt.Key_Up: "<up>", Qt.Key_Down: "<down>", Qt.Key_Left: "<left>", Qt.Key_Right: "<right>",
            Qt.Key_Plus: "<plus>", Qt.Key_Minus: "-", Qt.Key_NumberSign: "#", Qt.Key_Period: ".", Qt.Key_Comma: ",",
            Qt.Key_Less: "<less>", Qt.Key_Semicolon: ";", Qt.Key_Apostrophe: "'", Qt.Key_Slash: "/",
            Qt.Key_BracketLeft: "[", Qt.Key_BracketRight: "]", Qt.Key_Backslash: "\\", Qt.Key_Equal: "=", Qt.Key_QuoteLeft: "`",
            Qt.Key_Odiaeresis: "ö", Qt.Key_Adiaeresis: "ä", Qt.Key_Udiaeresis: "ü", Qt.Key_ssharp: "ß",
            Qt.Key_Eacute: "é", Qt.Key_Egrave: "è", Qt.Key_Agrave: "à", Qt.Key_Ccedilla: "ç", Qt.Key_Ugrave: "ù",
        }
        allow_solo = False
        if Qt.Key_F1 <= k <= Qt.Key_F24:
            key = f"<f{k - Qt.Key_F1 + 1}>"
            allow_solo = True
        elif k in standalone_ok:
            key = standalone_ok[k]
            allow_solo = True
        elif Qt.Key_A <= k <= Qt.Key_Z:
            key = chr(ord("a") + (k - Qt.Key_A))
        elif Qt.Key_0 <= k <= Qt.Key_9:
            key = chr(ord("0") + (k - Qt.Key_0))
        elif k in special:
            key = special[k]
        else:
            txt = e.text()
            if txt and len(txt) == 1 and txt.isprintable() and txt != " " and ord(txt) >= 32:
                key = "<plus>" if txt == "+" else ("<less>" if txt == "<" else txt.lower())
            else:
                seq = self.qt["QKeySequence"](k).toString().lower()
                if len(seq) == 1 and seq.isprintable():
                    key = "<plus>" if seq == "+" else ("<less>" if seq == "<" else seq)
                else:
                    return True
        if allow_solo or held:
            combo = "+".join(held + [key])
            name = self.recording
            parsed_new = Hotkeys.parse(combo)
            for other in ("scan_key", "ovl_key", "lock_key", "peek_key"):
                if other != name and Hotkeys.parse(self.c.get(other) or "") == parsed_new:
                    pill = (getattr(self, "key_pills", None) or {}).get(name) or getattr(self, "key_pill", None)
                    if pill: pill.setText(T("hk_dup", k=pretty_key(combo)))
                    self.log(T("hk_dup", k=pretty_key(combo)))
                    return True
            self._stop_record()
            self.c[name] = combo
            self._portal_declined_keys = None
            pill = (getattr(self, "key_pills", None) or {}).get(name) or getattr(self, "key_pill", None)
            if pill: pill.setText(pretty_key(combo))
            if name == "scan_key":
                self.hero_kbd.setText(pretty_key(combo))
            self.log(T("hk_saved", k=pretty_key(combo)))
            self.apply()
        else:
            pill = (getattr(self, "key_pills", None) or {}).get(self.recording) or getattr(self, "key_pill", None)
            if pill: pill.setText(T("hk_need_mod"))
        return True

    def set_lang(self, lang):
        """Sprache sofort umstellen, ohne Neustart. Einstellungen, Fenstergröße und Verlauf bleiben."""
        global LANG
        if lang == LANG: return
        self._stop_record()
        try: self.read()
        except Exception: pass
        LANG = lang; self.c["lang"] = lang; self.save()
        self.win.setWindowTitle(T("title"))
        if self.sc.running: self.sc.show_running()
        elif self.cur_state[1] == "muted":
            self.cur_state = (T("stopped") if self.cur_state[0] in TEXT["stopped"] else T("ready"), "muted")
        self.build(rebuild=True)
        if self.demo_mode:
            self._set_engine_pill(True)
        if self.overlay is not None:
            if self._pair_err and not self._ovl_test_on:
                self.overlay.note = T("pair_stale_ovl")
            self.overlay._layout_key = None
            self.overlay._vis_key = None
            self.overlay._relayout()
        if not self.demo_mode:
            if self._tray is not None:
                try: self._tray.setToolTip(T("title"))
                except Exception: pass
            self._setup_tray()

    def _teardown(self):
        try: self._stop_record()
        except Exception: pass
        if getattr(self, "_rec_filter", None) is not None:
            try: self.qapp.removeEventFilter(self._rec_filter)
            except Exception: pass
        for tname in ("_ovl_timer", "_glog_timer", "_op_save_timer", "_sig_timer"):
            tm = getattr(self, tname, None)
            if tm is not None:
                try: tm.stop()
                except Exception: pass
        if getattr(self, "_sig_notifier", None) is not None:
            try: self._sig_notifier.setEnabled(False)
            except Exception: pass
            self._sig_notifier = None
        if getattr(self, "_sig_socks", None) is not None:
            try: signal.set_wakeup_fd(getattr(self, "_old_wakeup_fd", -1))
            except Exception: pass
            for sk in self._sig_socks:
                try: sk.close()
                except Exception: pass
            self._sig_socks = None
        try: self.sc.hot.stop(); self.sc.portal.stop()
        except Exception: pass
        try: self.tel_client.stop()
        except Exception: pass
        try: self.deck_srv.stop()
        except Exception: pass
        br = getattr(self, "_desktop_bridge", None)
        if br is not None:
            br.on_focus = lambda *_a: None
            br.on_pos = lambda *_a: None
            try: br.stop()
            except Exception: pass
        if getattr(self, "_stop_cmd_srv", None) is not None:
            try: self._stop_cmd_srv()
            except Exception: pass
        if self.overlay is not None:
            for ot in ("_hover_timer", "_oled_timer"):
                tm = getattr(self.overlay, ot, None)
                if tm is not None:
                    try: tm.stop()
                    except Exception: pass
            if getattr(self.overlay, "_x11_ptr_dpy", None) is not None:
                try: self.overlay._x11_ptr_dpy.close()
                except Exception: pass
                self.overlay._x11_ptr_dpy = None
            if getattr(self.overlay, "_ls_ghost", None) is not None:
                try: self.overlay._ls_ghost.close()
                except Exception: pass
                self.overlay._ls_ghost = None
            try: self.overlay.close()
            except Exception: pass
        if self._tray:
            try: self._tray.hide()
            except Exception: pass
        if not self.demo_mode:
            try:
                if os.path.lexists(SOCK): os.remove(SOCK)
            except Exception: pass

    def quit(self):
        if getattr(self, "_quitting", False):
            return
        self._quitting = True
        try: self.read(); self.save()
        except Exception: pass
        self._teardown()
        self.qapp.quit()

    def run(self):
        ovl_shot = os.environ.get("CD_OVL_SHOT")
        if ovl_shot:
            phase = os.environ.get("CD_OVL_PHASE") or "ground"
            self.c["ovl_theme"] = os.environ.get("CD_OVL_THEME") or "dark"
            self.c["ovl_locked"] = (os.environ.get("CD_OVL_LOCKED", "1") != "0")
            self.c["ovl_zen"] = (phase == "zen")
            demo_cm = None
            if phase == "grid_deck":
                demo_cm = self._demo_cargo_map("deck")
            elif phase == "grid_cat":
                demo_cm = self._demo_cargo_map("cat")
            elif phase == "grid_hull":
                demo_cm = self._demo_cargo_map("hull")
            demo_data = {
                "active": {
                    "id": "demo-r1", "step": 0, "ship": "C2 Hercules", "profit": 384000,
                    "stops": [
                        {"name": "Seraphim Station", "buy": [{"item": "Gold", "qty": 696, "price": 6210}], "sell": []},
                        {"name": "Orison TDD", "sell": [{"item": "Gold", "qty": 696, "price": 6762}], "buy": [{"item": "Beryl", "qty": 696, "price": 2380}]},
                        {"name": "Area18 TDD", "sell": [{"item": "Beryl", "qty": 696, "price": 2740}], "buy": []},
                    ],
                },
                "cargoMap": demo_cm,
                "pinnedOres": [{"n": "Quantainium", "s": 4}, {"n": "Bexalite", "s": 2}] if phase == "mining" else [],
                "pins": [
                    {"id": "p1", "title": "Seraphim Station → Orison TDD", "ship": "C2 Hercules", "profit": 384000, "stops": [{}, {}]},
                    {"id": "p2", "title": "Ruin Station → Checkmate", "ship": "Hull C", "profit": 612000, "stops": [{}, {}, {}]},
                ],
            }
            real_ph = "ground" if phase in ("grid_deck", "grid_cat", "grid_hull", "srv_red") else ("qt" if phase == "zen" else ("orbit" if phase == "escape" else ("atmo" if phase == "depart" else phase)))
            demo_tel = {
                "in_game": True, "in_menu": False, "in_combat": (phase == "escape"), "in_ship": (phase != "ground"),
                "phase": real_ph, "in_atmo": (phase == "atmo"),
                "ship": "C2 Hercules", "system": "Pyro" if phase == "escape" else "Stanton",
                "loc": "Seraphim Station" if real_ph in ("ground", "atmo") else "Crusader Orbit",
                "landed": phase in ("ground", "grid_deck", "grid_cat", "grid_hull", "srv_red"),
                "doors_open": phase in ("grid_deck", "grid_cat", "grid_hull"),
                "doors_locked": False if phase == "srv_red" else True,
                "armistice": phase != "escape" and phase != "srv_red",
                "engines_on": phase == "srv_red",
                "master_mode": "SCM" if phase == "escape" else "NAV",
                "hit": phase == "escape", "misl": False,
                "shield_pct": 62, "shield_faces": [18, 72, 88, 54], "boost_pct": 74, "decoy": 18, "noise": 4,
                "server_fps": 5.4 if phase == "srv_red" else 24.5,
                "server_health": "red" if phase == "srv_red" else ("green" if phase in ("ground", "orbit", "qt") else ""),
                "speed_ms": 0.0 if real_ph == "ground" else 185.0 if phase == "atmo" else 62.0 if phase == "depart" else 240.0 if real_ph == "orbit" else 240000000.0 if real_ph == "qt" else 18.0,
                "alt_m": 4200.0 if phase == "atmo" else None,
                "radar_alt_m": 180.0 if phase == "depart" else None,
                "h2_pct": 84, "qt_pct": 68, "qt_state": "traveling" if real_ph == "qt" else "idle",
                "qt_dest": "Orison TDD" if real_ph == "qt" else "",
                "qt_eta": 42.0 if real_ph == "qt" else None,
                "qt_dist_m": 18500000.0 if real_ph == "qt" else None,
                "session_profit": 215000,
                "contract": {"id": "c1", "title": "Covalex Local Cargo (Medium)", "giver": "Covalex", "obj": "Deliver Gold to Orison TDD", "done": 3, "total": 5, "ends_ms": int((time.time() + 1840) * 1000)} if real_ph in ("ground", "orbit", "qt") and phase not in ("grid_deck", "grid_cat", "grid_hull") else None,
            }
            self.overlay.set_locked(self.c["ovl_locked"])
            self.overlay.set_data(demo_data)
            self.overlay.set_telemetry(demo_tel)
            if phase == "picker":
                self.overlay.set_locked(False)
                self.overlay.picker = True
                self.overlay._relayout()
            self.overlay.set_user_visible(True)
            def snap_ovl():
                self.qapp.processEvents()
                pix = self.overlay.grab()
                pix.save(ovl_shot)
                self.qapp.quit()
            self.qt["QTimer"].singleShot(200, snap_ovl)
            sys.exit(self.qapp.exec())
        if not self.demo_mode:
            self._sig_quit = False
            def _on_posix_sig(*_a):
                self._sig_quit = True
            for sig in (signal.SIGINT, signal.SIGTERM):
                try: signal.signal(sig, _on_posix_sig)
                except Exception: pass
            try:
                from PySide6.QtCore import QSocketNotifier
                rs, ws = socket.socketpair()
                rs.setblocking(False); ws.setblocking(False)
                self._sig_socks = (rs, ws)
                self._old_wakeup_fd = signal.set_wakeup_fd(ws.fileno(), warn_on_full_buffer=False)
                sn = QSocketNotifier(rs.fileno(), QSocketNotifier.Read, self.win)
                def _drain_sig():
                    try: rs.recv(64)
                    except OSError: pass
                    if self._sig_quit:
                        self.quit()
                sn.activated.connect(_drain_sig)
                self._sig_notifier = sn
            except Exception:
                self._sig_timer = self.qt["QTimer"](self.win)
                self._sig_timer.setInterval(250)
                self._sig_timer.timeout.connect(lambda: self.quit() if self._sig_quit else None)
                self._sig_timer.start()
        self.win.show()
        if (self.topmost or self.compact) and not self.demo_mode:
            # Nach dem ersten Rendern erneut nativ anwenden (KWin kennt das Fenster erst nach show())
            self.qt["QTimer"].singleShot(250, lambda: self._apply_topmost_native(self.topmost or self.compact))
        shot_out = os.environ.get("CD_SCREENSHOT")
        if shot_out:
            def snap():
                self.qapp.processEvents()
                pix = self.win.grab()
                pix.save(shot_out)
                self.qapp.quit()
            self.qt["QTimer"].singleShot(180, snap)
        rc = self.qapp.exec()
        sys.exit(rc)

# ---------------------------------------------------------------- Start
_INSTANCE_LOCK_FH = None

def main():
    global LANG, _INSTANCE_LOCK_FH
    args = sys.argv[1:]
    if "--version" in args: print(VERSION); return
    for cmd in ("scan", "show", "pin", "compact", "overlay", "overlay-lock", "overlay-zen"):
        if f"--{cmd}" in args:
            if not send_command(cmd): print("SC CargoDeck Capture läuft nicht / is not running"); sys.exit(1)
            return
    if args[:1] == ["--ocr-test"] and len(args) >= 3:
        from PIL import Image
        im = Image.open(args[1]).convert("RGB")
        try:
            p = paddle()
            t = time.time(); r = p.read(im) if p and "--tesseract" not in args else run_ocr([im]); r["seconds"] = round(time.time() - t, 1)
            if not p: print("PaddleOCR fehlt:", _paddle_err)
            with open(args[2], "w", encoding="utf-8") as f: json.dump(r, f)
            print(f"{sum(len(ps['lines']) for ps in r['passes'])} Zeilen in {r['seconds']} s")
        finally:
            im.close()
        return
    if "--shot-test" in args:
        im, how = screenshot()
        try: print(how, im.size)
        finally: im.close()
        return
    conf_existed = os.path.exists(CONF_FILE)
    conf = load_conf()
    env_lang = os.environ.get("CD_LANG") or conf.get("lang")
    if env_lang in ("de", "en", "fr"):
        LANG = env_lang
    else:
        sys_l = os.environ.get("LANG", "").lower()
        LANG = "de" if sys_l.startswith("de") else "fr" if sys_l.startswith("fr") else "en"
    if not (os.environ.get("CD_SCREENSHOT") or os.environ.get("CD_OVL_SHOT")):
        is_restart = ("--restart" in args)
        if is_restart:
            for _ in range(25):
                if not send_command("show"):
                    break
                time.sleep(0.2)
        os.makedirs(CONF_DIR, mode=0o700, exist_ok=True)
        lock_fh = open(os.path.join(CONF_DIR, ".instance.lock"), "w")
        locked = False
        tries = 25 if is_restart else 1
        for _ in range(tries):
            try:
                fcntl.flock(lock_fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
                locked = True
                break
            except OSError:
                if tries > 1:
                    time.sleep(0.2)
        if not locked:
            try: lock_fh.close()
            except Exception: pass
            send_command("show")
            print(T("already"))
            return
        _INSTANCE_LOCK_FH = lock_fh
        if send_command("show"):
            print(T("already"))
            return
    try:
        import PIL  # noqa: F401
    except ImportError:
        print("Pillow fehlt / is missing: sudo apt install python3-pil  (oder / or: pip install --user pillow)"); sys.exit(1)
    try:
        import PySide6  # noqa: F401
    except ImportError:
        print("PySide6 fehlt / is missing: install.sh ausführen oder pip install --user PySide6"); sys.exit(1)
    App(conf, minimized="--minimized" in args, conf_existed=conf_existed).run()

if __name__ == "__main__":
    main()

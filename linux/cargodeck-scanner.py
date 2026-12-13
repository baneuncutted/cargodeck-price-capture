#!/usr/bin/env python3
# Cargo Deck Price Capture für Linux
# Liest das Star Citizen Handelsterminal per Texterkennung (Tesseract) und schickt die Preise an Cargo Deck.
# Alles läuft lokal, an die Seite gehen nur der erkannte Text und ein verkleinertes Bild.
import base64, hashlib, io, json, math, os, queue, re, shutil, socket, struct, subprocess, sys, tarfile, tempfile, threading, time, urllib.request, wave
from concurrent.futures import ThreadPoolExecutor

VERSION = "1.11.0"
GITHUB_REPO = "baneuncutted/cargodeck-price-capture"
APP = "cargodeck-scanner"
WHATS_NEW = {
    "de": [
        "Neue einheitliche Flight-Deck-Oberfläche für Windows und Linux (Qt 6) inkl. Französisch",
        "1-Klick-Update direkt in der App mit automatischem Entfernen alter Versionen",
        "2 bis 3× schnellere Texterkennung bei 62 % weniger RAM, auch bei schrägen 3D- und Pyro-Terminals",
        "Stabilitätsfixes für Scan-Warteschlange, Windows-Skalierung und Linux-Hotkeys",
    ],
    "en": [
        "Unified Flight Deck UI for Windows and Linux (Qt 6) plus full French support",
        "One-click in-app updates with automatic cleanup of older versions",
        "2 to 3× faster OCR with 62% less RAM, even on angled 3D, curved and dark Pyro terminals",
        "Stability fixes for scan queue retries, Windows high-DPI capture and Wayland shortcuts",
    ],
    "fr": [
        "Nouvelle interface Flight Deck unifiée (Windows & Linux Qt 6) avec français complet",
        "Mise à jour en un clic dans l'app avec nettoyage automatique des anciennes versions",
        "OCR 2 à 3× plus rapide et 62 % moins de RAM, même sur terminaux 3D, courbés ou sombres (Pyro)",
        "Corrections de stabilité pour la file de scans, le DPI Windows et les raccourcis Wayland",
    ],
}
CODE_RE = re.compile(r"^[A-Z2-9]{12}$")
TERMINAL_WORDS = re.compile(r"COMMODIT|SHOP INVENTOR|LOCAL MARKET|IN DEMAND|YOUR INVENTOR|SHOP QUANTIT", re.I)
TERM_WORD = re.compile(r"SCU|INVENT|QUANTIT|CARGO|DEMAND|COMMODIT|BALANCE|MARKET|SHOP", re.I)
PRICE_LINE = re.compile(r"\S\s*/\s*[S5$s][CcGgOo]?|[¤Ä]\s*\S")

CONF_DIR = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "cargodeck")
CONF_FILE = os.path.join(CONF_DIR, "scanner.json")
RUN_DIR = os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir()
SOCK = os.path.join(RUN_DIR, APP + "-" + str(os.getuid()) + ".sock")

# ---------------------------------------------------------------- Sprache (DE / EN / FR)
TEXT = {
    "title": ("Cargo Deck Price Capture", "Cargo Deck Price Capture", "Cargo Deck Price Capture"),
    "subtitle": ("Price Capture", "Price Capture", "Price Capture"),
    "nav_scan": ("Erfassen", "Capture", "Scanner"),
    "nav_set": ("Einstellungen", "Settings", "Paramètres"),
    "nav_help": ("Anleitung", "Guide", "Aide"),
    "scan_now": ("Jetzt scannen", "Scan now", "Scanner maintenant"),
    "auto": ("Automatik", "Auto mode", "Mode auto"),
    "auto_short": ("Auto", "Auto", "Auto"),
    "every": ("alle", "every", "toutes les"),
    "last_title": ("Letzter Scan", "Last scan", "Dernier scan"),
    "last_none": ("Noch nichts gescannt", "Nothing scanned yet", "Aucun scan pour l'instant"),
    "last_ok": ("{n} Preise um {t}", "{n} prices at {t}", "{n} prix à {t}"),
    "last_look": ("Im Browser auf Cargo Deck prüfen und übernehmen.", "Review and apply on Cargo Deck in your browser.", "Vérifie et valide sur Cargo Deck dans ton navigateur."),
    "conn_title": ("Verbindung", "Connection", "Connexion"),
    "code_lbl": ("Kopplungscode", "Pairing code", "Code d'appairage"),
    "code_hint": ("Findest du auf sccargodeck.com unter Einstellungen → Price Capture.", "Found on sccargodeck.com under Settings → Price Capture.", "Disponible sur sccargodeck.com dans Paramètres → Price Capture."),
    "keys_title": ("Tastenkürzel", "Shortcuts", "Raccourcis"),
    "keys_hint": ("Unter Wayland fragt das System beim Start nach der Taste. Alternativ ein System-Tastenkürzel mit diesem Befehl anlegen.", "On Wayland the system asks for the hotkey on start. Alternatively create a system shortcut with this command.", "Sous Wayland, le système demande la touche au démarrage. Sinon crée un raccourci système avec cette commande."),
    "copy_cmd": ("Kopieren", "Copy", "Copier"),
    "copied": ("Kopiert", "Copied", "Copié"),
    "opt_title": ("Optionen", "Options", "Options"),
    "engine_title": ("Texterkennung (lokal)", "Text recognition (local)", "Reconnaissance (locale)"),
    "engine_load": ("wird geladen…", "loading…", "chargement…"),
    "engine_paddle_s": ("PaddleOCR aktiv, läuft komplett lokal auf deinem PC", "PaddleOCR active, runs completely locally on your PC", "PaddleOCR actif, tourne uniquement sur ton PC"),
    "engine_tess_s": ("Tesseract aktiv, führe install.sh für PaddleOCR aus", "Tesseract active, run install.sh for PaddleOCR", "Tesseract actif, lance install.sh pour PaddleOCR"),
    "sub_hot": ("Drücke {k} am Handelsterminal im Spiel.", "Press {k} at the trade terminal in game.", "Appuie sur {k} devant un terminal en jeu."),
    "sub_auto": ("Alle {n} Sekunden, nur wenn ein Terminal sichtbar ist.", "Every {n} seconds, only when a terminal is visible.", "Toutes les {n} s, uniquement devant un terminal."),
    "sub_stopped": ("Drücke auf Starten, dann wartet Price Capture auf deine Taste.", "Press Start, then Price Capture waits for your hotkey.", "Clique sur Démarrer pour attendre ta touche de scan."),
    "badge_idle": ("Standby", "Standby", "Veille"),
    "badge_live": ("Aktiv", "Active", "Actif"),
    "badge_busy": ("Liest…", "Reading…", "Lecture…"),
    "badge_err": ("Prüfen", "Check", "Vérifier"),
    "pin_tip": ("Kleines Fenster immer im Vordergrund", "Compact always-on-top window", "Petite fenêtre toujours au premier plan"),
    "unpin_tip": ("Zurück zum großen Fenster", "Back to full window", "Revenir à la fenêtre complète"),
    "help_title": ("In 5 Schritten startklar", "Ready in 5 steps", "Prêt en 5 étapes"),
    "h1_t": ("Code holen", "Get the code", "Récupérer le code"),
    "h1": ("Öffne Cargo Deck im Browser, geh auf Einstellungen und kopiere den 12-stelligen Code unter Price Capture.", "Open Cargo Deck in your browser, go to Settings and copy the 12-character code under Price Capture.", "Ouvre Cargo Deck dans ton navigateur, va dans Paramètres et copie le code à 12 caractères sous Price Capture."),
    "h2_t": ("Code eintragen", "Enter the code", "Saisir le code"),
    "h2": ("Füge den Code hier unter Einstellungen ein. Die Adresse sccargodeck.com stimmt schon.", "Paste the code here under Settings. The address sccargodeck.com is already set.", "Colle le code ici dans Paramètres. L'adresse sccargodeck.com est déjà prête."),
    "h3_t": ("Starten", "Start", "Démarrer"),
    "h3": ("Drücke auf Starten. Der Status wird grün. Unter Wayland fragt dein Desktop einmal nach der Freigabe für die Taste.", "Press Start. The status turns green. On Wayland your desktop asks once to allow the shortcut.", "Clique sur Démarrer. Le statut passe au vert. Sous Wayland, confirme l'accès au raccourci une fois."),
    "h4_t": ("Im Spiel scannen", "Scan in game", "Scanner en jeu"),
    "h4": ("Am Handelsterminal {k} drücken. Ein kurzer Ton bestätigt die Aufnahme. Für mehr Waren einfach runterscrollen und nochmal {k} drücken.", "Press {k} at the trade terminal. A soft sound confirms the shot. Scroll down and press {k} again for more rows.", "Appuie sur {k} au terminal. Un son léger confirme la capture. Fais défiler et réappuie sur {k} pour la suite."),
    "h5_t": ("Im Browser übernehmen", "Apply in browser", "Valider dans le navigateur"),
    "h5": ("Der Scan-Check öffnet sich auf Cargo Deck und sammelt alle Bilder einer Serie. Einmal prüfen, übernehmen, fertig.", "The Scan Check opens on Cargo Deck and combines all shots of a series. Review once, apply, done.", "Le Scan Check s'ouvre sur Cargo Deck et regroupe toutes tes captures. Vérifie, valide, c'est fini."),
    "tips_title": ("Gut zu wissen", "Good to know", "Bon à savoir"),
    "tip1": ("Alles läuft lokal auf deinem PC, es werden keine Screenshots dauerhaft gespeichert.", "Everything runs locally on your PC, no screenshots are stored permanently.", "Tout tourne sur ton PC, aucune capture n'est sauvegardée durablement."),
    "tip2": ("Setz auf der Website bei deiner Station „Ich bin hier“, dann wird die Station sofort erkannt.", "Click “I'm here” on your station on the website so the station is matched right away.", "Indique ta station sur le site (« Je suis ici ») pour une reconnaissance instantanée."),
    "tip3": ("Mit der Nadel oben rechts schaltest du in das kompakte Mini-Fenster immer im Vordergrund.", "The pin icon at the top right switches to the compact always-on-top mini window.", "L'épingle en haut à droite passe en mini-fenêtre compacte toujours visible."),
    "tip5": ("Bilder mit höchstens 4 Minuten Abstand landen automatisch zusammen im selben Scan-Check.", "Screenshots within 4 minutes automatically combine into the same Scan Check.", "Les captures espacées de moins de 4 min se regroupent dans le même Scan Check."),
    "tip4": ("Mehrere Bildschirme gehen automatisch, Price Capture nimmt den mit Star Citizen.", "Multiple monitors work automatically, Price Capture picks the one with Star Citizen.", "Le multi-écrans fonctionne automatiquement, Price Capture choisit celui du jeu."),
    "open_site": ("Website öffnen ↗", "Open website ↗", "Ouvrir le site ↗"),

    "site": ("Website-Adresse", "Website address", "Adresse du site"),
    "code": ("Code von der Website", "Code from website", "Code du site"),
    "mode": ("Scannen", "Scanning", "Scan"),
    "m_hot": ("Per Tastenkürzel", "By hotkey", "Par raccourci"),
    "m_auto": ("Automatisch alle", "Automatically every", "Auto toutes les"),
    "sec": ("Sekunden", "seconds", "secondes"),
    "k_scan": ("Scan-Taste", "Scan key", "Touche de scan"),
    "k_auto": ("Automatik an/aus", "Auto on/off", "Auto activé/désactivé"),
    "record": ("Taste setzen", "Set key", "Définir"),
    "press": ("Drücken…", "Press key…", "Appuie…"),
    "sounds": ("Leise Bestätigungstöne", "Soft confirmation sounds", "Sons de confirmation discrets"),
    "notify": ("Desktop-Benachrichtigungen", "Desktop notifications", "Notifications bureau"),
    "topmost": ("Immer im Vordergrund", "Always on top", "Toujours au premier plan"),
    "autostart": ("Mit dem System starten", "Start with system", "Lancer au démarrage"),
    "start": ("Starten", "Start", "Démarrer"),
    "stop": ("Stoppen", "Stop", "Arrêter"),
    "save": ("Speichern", "Save", "Enregistrer"),
    "testshot": ("Screenshot testen", "Test screenshot", "Tester capture"),
    "shot": ("Aufnahme & Bildschirm", "Capture & display", "Capture et écran"),
    "screen": ("Bildschirm", "Display", "Écran"),
    "scr_auto": ("Automatisch (mit Spiel)", "Automatic (game display)", "Automatique (écran du jeu)"),
    "scr_all": ("Alle Bildschirme", "All displays", "Tous les écrans"),
    "auto_sel": ("Automatisch wählen", "Pick automatically", "Choix automatique"),
    "stopped": ("Gestoppt", "Stopped", "Arrêté"),
    "ready": ("Bereit", "Ready", "Prêt"),
    "running_hot": ("Läuft", "Running", "En cours"),
    "running_auto": ("Läuft automatisch", "Running automatically", "En cours (auto)"),
    "reading": ("Lese Terminal…", "Reading terminal…", "Lecture du terminal…"),
    "bad_url": ("Website-Adresse prüfen", "Check website address", "Vérifie l'adresse du site"),
    "bad_code": ("Code fehlt oder falsch (12 Zeichen von der Website)", "Code missing or invalid (12 characters from website)", "Code manquant ou invalide (12 caractères)"),
    "no_tess": ("Tesseract fehlt. Bitte install.sh ausführen.", "Tesseract missing. Please run install.sh.", "Tesseract manquant. Lance install.sh."),
    "no_shot": ("Kein Screenshot-Tool gefunden (grim, spectacle oder gnome-screenshot installieren).", "No screenshot tool found (install grim, spectacle or gnome-screenshot).", "Aucun outil de capture trouvé (installe grim, spectacle ou gnome-screenshot)."),
    "busy": ("Noch beschäftigt, einen Moment", "Still busy, one moment", "Occupé, un instant"),
    "held": ("Bild gemacht, wird gleich gelesen ({n} warten)", "Screenshot taken, reading next ({n} queued)", "Capture prise, lecture en attente ({n})"),
    "sent_ok": ("{n} Preise erkannt {st}", "{n} prices recognized {st}", "{n} prix reconnus {st}"),
    "sent_look": ("{n} Preise erkannt {st}, schau auf die Seite", "{n} prices recognized {st}, check the website", "{n} prix reconnus {st}, vérifie sur le site"),
    "q_title": ("{n} Scans warten", "{n} scans waiting", "{n} scans en attente"),
    "q_title1": ("1 Scan wartet", "1 scan waiting", "1 scan en attente"),
    "q_sub": ("Öffne Cargo Deck im Browser, dann werden sie automatisch übertragen.", "Open Cargo Deck in your browser to upload them automatically.", "Ouvre Cargo Deck dans ton navigateur pour les envoyer automatiquement."),
    "q_log": ("Website nicht offen, Scan zwischengespeichert ({n} warten)", "Website closed, scan queued ({n} waiting)", "Site fermé, scan en file ({n} en attente)"),
    "q_code": ("{n} gespeicherte Scans warten auf den Browser", "{n} queued scans waiting for browser", "{n} scans en attente du navigateur"),
    "q_notify": ("Scan zwischengespeichert. Öffne Cargo Deck im Browser zum Übertragen.", "Scan queued. Open Cargo Deck in your browser to upload.", "Scan en attente. Ouvre Cargo Deck dans ton navigateur."),
    "q_sent": ("{n} gespeicherte Scans übertragen, prüf sie auf der Website", "{n} queued scans uploaded, review on the website", "{n} scans en attente envoyés, vérifie sur le site"),
    "last": ("Letzter Scan {t}, {n} Preise", "Last scan {t}, {n} prices", "Dernier scan {t}, {n} prix"),
    "no_term": ("Kein Terminal erkannt", "No terminal recognized", "Aucun terminal reconnu"),
    "send_fail": ("Senden fehlgeschlagen", "Sending failed", "Échec de l'envoi"),
    "unreach": ("Seite nicht erreichbar, Adresse prüfen", "Website unreachable, check address", "Site inaccessible, vérifie l'adresse"),
    "ocr_fail": ("Texterkennung fehlgeschlagen", "Text recognition failed", "Échec de la reconnaissance"),
    "paddle_fail": ("PaddleOCR ging nicht, nutze Tesseract", "PaddleOCR failed, using Tesseract", "Échec PaddleOCR, passage sur Tesseract"),
    "engine_paddle": ("Texterkennung bereit (PaddleOCR, lokal)", "Text recognition ready (PaddleOCR, local)", "Reconnaissance prête (PaddleOCR, local)"),
    "engine_tess": ("Nutze Tesseract. Für PaddleOCR bitte install.sh ausführen.", "Using Tesseract. Run install.sh for PaddleOCR.", "Utilise Tesseract. Lance install.sh pour PaddleOCR."),
    "auto_on": ("Automatik an, alle {n} Sekunden", "Auto on, every {n} seconds", "Mode auto activé, toutes les {n} s"),
    "auto_off": ("Automatik aus", "Auto off", "Mode auto désactivé"),
    "saved": ("Gespeichert", "Saved", "Enregistré"),
    "shot_ok": ("Screenshot mit {m}, {w} × {h} Pixel", "Screenshot via {m}, {w} × {h} px", "Capture via {m}, {w} × {h} px"),
    "shot_saved": ("Zum Prüfen gespeichert: {p}", "Saved for checking: {p}", "Enregistré pour test : {p}"),
    "hk_x11": ("Tastenkürzel aktiv", "Hotkeys active", "Raccourcis actifs"),
    "hk_none": ("Globale Tasten gehen hier nicht direkt. Lege in den Systemeinstellungen ein Tastenkürzel an mit:", "Global hotkeys unavailable here. Create a system shortcut with:", "Raccourcis globaux indisponibles ici. Crée un raccourci système avec :"),
    "hk_portal": ("System-Tastenkürzel aktiv, Scannen mit {k}", "System hotkeys active, scan with {k}", "Raccourcis système actifs, scan avec {k}"),
    "hk_portal_wait": ("Tastenkürzel werden beim System angemeldet. Falls ein Fenster erscheint, dort bestätigen.", "Registering hotkeys with the system. Confirm the dialog if one appears.", "Inscription des raccourcis système. Confirme la fenêtre si elle apparaît."),
    "hk_portal_no": ("Tastenkürzel im System-Fenster abgelehnt.", "Hotkeys declined in system dialog.", "Raccourcis refusés dans la fenêtre système."),
    "hk_portal_unset": ("(noch keine Taste in den Systemeinstellungen gesetzt)", "(no key set in system settings yet)", "(aucune touche définie dans les réglages système)"),
    "hk_portal_err": ("System-Tastenkürzel gingen nicht", "System hotkeys failed", "Échec des raccourcis système"),
    "hk_game": ("Zusätzlich direkt im Spiel-Fenster aktiv", "Also active directly in game window", "Également actif dans la fenêtre du jeu"),
    "hk_hint": ("Tipp: Unter Wayland ein System-Tastenkürzel anlegen mit:", "Tip: on Wayland create a system shortcut with:", "Astuce : sous Wayland crée un raccourci système avec :"),
    "log": ("Verlauf", "Activity", "Journal"),
    "keys_swapped": ("Taste nicht auf deiner Tastatur, jetzt {k} zum Scannen", "Key missing on keyboard, now using {k} to scan", "Touche absente, utilisation de {k} pour scanner"),
    "lang": ("Sprache", "Language", "Langue"),
    "already": ("Price Capture läuft schon.", "Price Capture is already running.", "Price Capture est déjà lancé."),
    "started": ("Gestartet", "Started", "Démarré"),
    "upd_title": ("Version & Updates", "Version & Updates", "Version et mises à jour"),
    "upd_avail": ("Update verfügbar · v{v}", "Update available · v{v}", "Mise à jour · v{v}"),
    "upd_btn": ("Jetzt updaten", "Update now", "Mettre à jour"),
    "upd_check": ("Nach Updates suchen", "Check for updates", "Vérifier les mises à jour"),
    "upd_checking": ("Prüfe…", "Checking…", "Vérification…"),
    "upd_current": ("Aktuell", "Up to date", "À jour"),
    "upd_badge_new": ("v{v} neu", "v{v} new", "v{v} dispo"),
    "upd_dl": ("Lade v{v}… {p}%", "Downloading v{v}… {p}%", "Téléchargement v{v}… {p}%"),
    "upd_inst": ("Alte Version entfernen & installieren…", "Removing old version & installing…", "Nettoyage et installation…"),
    "upd_done": ("Update auf v{v} installiert, starte neu…", "Updated to v{v}, restarting…", "Mis à jour vers v{v}, redémarrage…"),
    "upd_fail": ("Update fehlgeschlagen: {e}", "Update failed: {e}", "Échec de la mise à jour : {e}"),
    "upd_none": ("Du nutzt bereits die neueste Version (v{v}).", "You are already on the latest version (v{v}).", "Tu utilises déjà la dernière version (v{v})."),
    "upd_err": ("Update-Prüfung fehlgeschlagen.", "Could not check for updates.", "Impossible de vérifier les mises à jour."),
    "news_title": ("Neu in v{v}", "What's new in v{v}", "Nouveautés v{v}"),
    "news_btn": ("Was ist neu", "What's new", "Nouveautés"),
    "news_ok": ("Verstanden", "Got it", "Compris"),
}
LANG = "de"
def T(_key, **kw):
    row = TEXT.get(_key)
    if not row: s = _key
    else: s = row[0 if LANG == "de" else 2 if LANG == "fr" else 1]
    return s.format(**kw) if kw else s

# ---------------------------------------------------------------- Einstellungen
DEFAULTS = {"url": "https://sccargodeck.com", "code": "", "mode": "hotkey", "interval": 5,
            "scan_key": "<ctrl>+ö", "auto_key": "<ctrl>+ä", "sounds": True, "notify": True, "autostart": False,
            "shot": "auto", "screen": "auto", "lang": "", "topmost": False, "pinned": False, "pin_x": -1, "pin_y": -1,
            "last_seen_ver": "", "pending_notes": {}}

def load_conf():
    c = dict(DEFAULTS)
    try:
        with open(CONF_FILE, encoding="utf-8") as f: c.update(json.load(f))
    except Exception: pass
    if not c.get("url") or str(c.get("url")).rstrip("/").lower() == "https://cargodeck.onrender.com":
        c["url"] = "https://sccargodeck.com"
    c["interval"] = max(3, min(60, int(c.get("interval") or 5)))
    c["mode"] = "hotkey"   # Automatik gibt es unter Linux nicht mehr, sie hat Stationen verwechselt
    return c

def save_conf(c):
    os.makedirs(CONF_DIR, exist_ok=True)
    with open(CONF_FILE, "w", encoding="utf-8") as f: json.dump(c, f, indent=2, ensure_ascii=False)
    set_autostart(c.get("autostart"))

def set_autostart(on):
    d = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "autostart")
    f = os.path.join(d, APP + ".desktop")
    try:
        if on:
            os.makedirs(d, exist_ok=True)
            starter = os.path.expanduser(f"~/.local/bin/{APP}")
            exec_cmd = f"\"{starter}\" --minimized" if os.path.isfile(starter) else f"\"{sys.executable}\" \"{os.path.abspath(__file__)}\" --minimized"
            with open(f, "w") as fh:
                fh.write(f"[Desktop Entry]\nType=Application\nName=Cargo Deck Price Capture\nComment=Star Citizen Handelsterminal lesen und an Cargo Deck senden\nExec={exec_cmd}\nIcon={APP}\nX-GNOME-Autostart-enabled=true\n")
        elif os.path.exists(f): os.remove(f)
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
    """Fragt zuerst sccargodeck.com/api/scanner-latest ab, Fallback direkt GitHub Releases."""
    urls = []
    base = str(site_url or "https://sccargodeck.com").strip().rstrip("/")
    if base.startswith("http"):
        urls.append((base + "/api/scanner-latest", False))
    urls.append((f"https://api.github.com/repos/{GITHUB_REPO}/releases/latest", True))
    last_err = None
    for u, is_gh in urls:
        try:
            req = urllib.request.Request(u, headers={"User-Agent": f"CargoDeckPriceCapture/{VERSION}", "Accept": "application/json"})
            with urllib.request.urlopen(req, timeout=10) as r:
                d = json.loads(r.read().decode("utf-8", "replace"))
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
            if not assets and not is_gh:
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
    cur_dir = os.path.realpath(os.path.dirname(os.path.abspath(__file__)))
    old_dirs = [
        os.path.join(home, ".local/share/cargodeck-price-capture"),
        os.path.join(home, ".local/share/CargoDeckPriceCapture"),
        os.path.join(home, ".local/share/CargoDeckScanner"),
    ]
    for d in old_dirs:
        try:
            if os.path.isdir(d) and os.path.realpath(d) != cur_dir:
                shutil.rmtree(d, ignore_errors=True)
        except Exception:
            pass
    old_files = [
        os.path.join(home, ".local/bin/cargodeck-price-capture"),
        os.path.join(home, ".local/share/applications/cargodeck-scanner.desktop"),
        os.path.join(home, ".local/share/applications/cargodeck-price-capture.desktop"),
        os.path.join(home, ".local/share/icons/hicolor/256x256/apps/cargodeck-price-capture.png"),
    ]
    for f in old_files:
        try:
            if os.path.lexists(f):
                os.remove(f)
        except Exception:
            pass

def install_linux_update(rel, conf, on_progress=None):
    """Lädt das neueste Linux-Paket von GitHub, prüft SHA256, entfernt alte Versionen und installiert sauber neu."""
    assets = rel.get("assets") or []
    tgz = next((a for a in assets if a["name"].endswith(".tar.gz")), None)
    sha_asset = next((a for a in assets if "sha256" in a["name"].lower() and "linux" in a["name"].lower()), None)
    if not tgz:
        raise RuntimeError("Linux package not found in release")

    tmp = tempfile.mkdtemp(prefix="cargodeck-upd-")
    try:
        arc = os.path.join(tmp, "update.tar.gz")
        req = urllib.request.Request(tgz["url"], headers={"User-Agent": f"CargoDeckPriceCapture/{VERSION}"})
        h = hashlib.sha256()
        total = tgz.get("size") or 0
        got = 0
        last_pct = -1
        with urllib.request.urlopen(req, timeout=90) as r, open(arc, "wb") as out:
            if not total:
                try: total = int(r.headers.get("Content-Length") or 0)
                except Exception: total = 0
            while True:
                chunk = r.read(65536)
                if not chunk:
                    break
                out.write(chunk); h.update(chunk); got += len(chunk)
                if total > 0:
                    pct = min(99, int(got * 100 / total))
                    if pct != last_pct:
                        last_pct = pct
                        if on_progress: on_progress("dl", pct)
        if on_progress: on_progress("inst", 100)

        # SHA-256 verbindlich prüfen, wenn eine .sha256-Datei im Release liegt
        if sha_asset:
            sreq = urllib.request.Request(sha_asset["url"], headers={"User-Agent": f"CargoDeckPriceCapture/{VERSION}"})
            with urllib.request.urlopen(sreq, timeout=15) as sr:
                stxt = sr.read().decode("utf-8", "ignore").strip()
            m = re.search(r"\b([0-9a-fA-F]{64})\b", stxt)
            if not m:
                raise RuntimeError("SHA-256 invalid")
            if m.group(1).lower() != h.hexdigest().lower():
                raise RuntimeError("SHA-256 mismatch")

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
        dest = os.path.join(home, ".local/share", APP)
        dest_new = dest + ".new"
        dest_old = dest + ".old"
        bin_dir = os.path.join(home, ".local/bin")
        apps_dir = os.path.join(home, ".local/share/applications")
        icons_dir = os.path.join(home, ".local/share/icons/hicolor/256x256/apps")

        # Atomares Staging in dest.new -> sicherer Tausch, bei Fehler bleibt die laufende Version heil!
        cleanup_old_linux_remnants()
        for d_tmp in (dest_new, dest_old):
            if os.path.isdir(d_tmp): shutil.rmtree(d_tmp, ignore_errors=True)
        os.makedirs(dest_new, exist_ok=True)
        os.makedirs(bin_dir, exist_ok=True)
        os.makedirs(apps_dir, exist_ok=True)
        os.makedirs(icons_dir, exist_ok=True)

        for fn in ("cargodeck-scanner.py", "cargodeck-scanner.png", "cargodeck-scanner-36.png", "install.sh", "uninstall.sh"):
            sp = os.path.join(src_dir, fn)
            if os.path.isfile(sp):
                shutil.copy2(sp, os.path.join(dest_new, fn))
        os.chmod(os.path.join(dest_new, "cargodeck-scanner.py"), 0o755)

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
            shutil.copytree(os.path.join(dest, "ocr"), dst_ocr, dirs_exist_ok=True)

        try:
            if os.path.isdir(dest): os.replace(dest, dest_old)
            os.replace(dest_new, dest)
            if os.path.isdir(dest_old): shutil.rmtree(dest_old, ignore_errors=True)
        except Exception:
            if not os.path.isdir(dest) and os.path.isdir(dest_old):
                try: os.replace(dest_old, dest)
                except Exception: pass
            shutil.rmtree(dest_new, ignore_errors=True)
            raise

        icon_src = os.path.join(dest, "cargodeck-scanner.png")
        if os.path.isfile(icon_src):
            shutil.copy2(icon_src, os.path.join(icons_dir, f"{APP}.png"))

        starter = os.path.join(bin_dir, APP)
        py_bin = sys.executable or "python3"
        with open(starter, "w", encoding="utf-8") as fh:
            fh.write(f"#!/bin/sh\nexec \"{py_bin}\" \"{os.path.join(dest, 'cargodeck-scanner.py')}\" \"$@\"\n")
        os.chmod(starter, 0o755)

        appid = "io.github.baneuncutted.CargoDeckScanner"
        with open(os.path.join(apps_dir, f"{appid}.desktop"), "w", encoding="utf-8") as fh:
            fh.write(f"[Desktop Entry]\nType=Application\nName=Cargo Deck Price Capture\nComment=Star Citizen Handelsterminal lesen und an Cargo Deck senden\nExec={starter}\nIcon={APP}\nTerminal=false\nCategories=Game;Utility;\nStartupWMClass=Cargodeck-scanner\n")
        try:
            subprocess.run(["update-desktop-database", apps_dir], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5)
        except Exception:
            pass

        # Release-Notes für die "Was ist neu"-Anzeige nach dem Neustart sichern
        body = rel.get("body") or ""
        notes_map = {lg: parse_release_notes(body, lg) for lg in ("de", "en", "fr")}
        conf["pending_notes"] = {k: v for k, v in notes_map.items() if v}
        conf["last_seen_ver"] = VERSION
        save_conf(conf)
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
          "shot": [(1175, 0, .05), (1568, .04, .06)]}
_sound_files = {}
def _spawn_reap(args):
    p = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    threading.Thread(target=p.wait, daemon=True).start()

def play(kind):
    player = next((p for p in ("pw-play", "paplay", "aplay") if shutil.which(p)), None)
    if not player: return
    try:
        if kind not in _sound_files:
            sdir = os.path.join(RUN_DIR, "cargodeck-sounds")
            os.makedirs(sdir, exist_ok=True)
            path = os.path.join(sdir, f"{kind}.wav")
            if not os.path.isfile(path):
                with open(path, "wb") as f: f.write(make_wav(SOUNDS[kind]))
            _sound_files[kind] = path
        args = [player, _sound_files[kind]] if player != "aplay" else [player, "-q", _sound_files[kind]]
        _spawn_reap(args)
    except Exception: pass

def notify(text):
    if shutil.which("notify-send"):
        try: _spawn_reap(["notify-send", "-a", "Cargo Deck Price Capture", "-t", "3500", "Cargo Deck", text])
        except Exception: pass

# ---------------------------------------------------------------- Screenshot
def _run_png(cmd, use_file=False):
    if use_file:
        fd, path = tempfile.mkstemp(prefix="cds-", suffix=".png"); os.close(fd)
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
_SELF_TITLE = "Cargo Deck Price Capture"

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
        try:
            from Xlib import display
            from Xlib.ext import randr
            d = display.Display()
            for mo in randr.get_monitors(d.screen().root).monitors:
                out.append((d.get_atom_name(mo.name), mo.x, mo.y, mo.width_in_pixels, mo.height_in_pixels))
            d.close()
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

_last_mon_t = 0.0

def forget_monitor():
    """Beim nächsten Bild neu suchen, auf welchem Bildschirm das Terminal ist."""
    global _last_mon_t
    _last_mon_t = 0.0

def _terminal_center(im):
    """Kurz und grob lesen, wo auf dem Gesamtbild die Terminal Wörter stehen."""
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
    if want not in ("auto", "", None):
        for m in mons:
            if m[0] == want: return m, mons
    by = {m[0]: m for m in mons}
    if _last_mon in by and time.time() - _last_mon_t < 120: return by[_last_mon], mons
    # 1. wo steht das Terminal? Das ist sicherer als Maus oder Fokus, die oft beim Scanner selbst sind
    c = _terminal_center(im)
    if c:
        x0 = min(m[1] for m in mons); y0 = min(m[2] for m in mons)
        sx = im.width / max(1, max(m[1] + m[3] for m in mons) - x0); sy = im.height / max(1, max(m[2] + m[4] for m in mons) - y0)
        px, py = c[0] / sx + x0, c[1] / sy + y0
        for m in mons:
            if m[1] <= px < m[1] + m[3] and m[2] <= py < m[2] + m[4]:
                _last_mon, _last_mon_t = m[0], time.time(); return m, mons
    # 2. sonst das aktive Fenster, wenn es nicht der Scanner ist, dann der zuletzt benutzte
    pt = _game_point()
    if pt:
        for m in mons:
            if m[1] <= pt[0] < m[1] + m[3] and m[2] <= pt[1] < m[2] + m[4]: return m, mons
    if _last_mon in by: return by[_last_mon], mons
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
        if _shot_ok: order = [m for m in SHOT_METHODS if m[0] == _shot_ok] + [m for m in SHOT_METHODS if m[0] != _shot_ok]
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
            _shot_ok = name.split(",")[0]
            return im, name
        except Exception as e: last = e
    raise RuntimeError(T("no_shot") + (f" ({last})" if last else ""))

# ---------------------------------------------------------------- Texterkennung
def tesseract_ok():
    return bool(shutil.which("tesseract"))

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
                       stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=90, env=env)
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
        so.add_session_config_entry("session.intra_op.allow_spinning", "0")
        so.add_session_config_entry("session.inter_op.allow_spinning", "0")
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
        """2400px-Limit (spart ~340 MB RAM bei 4K), Scroll-ROI-Cache fuer Folgescans, Diff-Rec in paddle-t."""
        from PIL import Image
        owned = False
        if im.mode != "RGB":
            im = im.convert("RGB"); owned = True
        W, H = im.size
        if max(W, H) > self.MAX_DIM:
            k = self.MAX_DIM / max(W, H)
            im2 = im.resize((max(1, round(W * k)), max(1, round(H * k))), Image.LANCZOS)
            if owned: im.close()
            im = im2; owned = True
            W, H = im.size
        try:
            return self._read_core(im, W, H)
        finally:
            if owned: im.close()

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

    def _read_core(self, im, W, H):
        passes = []
        used_cached_roi = False
        b1 = l1 = None
        # Scroll-ROI-Cache (25s, gleiche Aufloesung): Rand-Check auf rohen b_try-Boxen VOR recognize!
        lr = self._last_roi
        if lr is not None and lr[4] == W and lr[5] == H and (time.time() - lr[6]) < 25.0:
            rx, ry, rw, rh = lr[0], lr[1], lr[2], lr[3]
            b_try = self.detect(im, roi=(rx, ry, rw, rh), det_max=1600)
            clipped = any(
                (rx > 8 and b["cx"] - b["w"] * 0.5 < rx + 6) or (ry > 8 and b["cy"] - b["h"] * 0.5 < ry + 6)
                or (rx + rw < W - 8 and b["cx"] + b["w"] * 0.5 > rx + rw - 6)
                or (ry + rh < H - 8 and b["cy"] + b["h"] * 0.5 > ry + rh - 6)
                for b in b_try
            )
            if not clipped and len(b_try) >= 6:
                l_try = self.lines(b_try, self.recognize(im, b_try))
                if sum(1 for l in l_try if PADDLE_TERM.search(l["t"])) >= 3 and sum(1 for l in l_try if PADDLE_CLEAN_PRICE.match(l["t"].strip())) >= 2:
                    b1, l1 = b_try, l_try
                    used_cached_roi = True
                    self._last_roi = (rx, ry, rw, rh, W, H, time.time())
                else:
                    self._last_roi = None
            else:
                self._last_roi = None

        if b1 is None:
            b1 = self.detect(im); l1 = self.lines(b1, self.recognize(im, b1))

        angs = sorted(b["a"] for b in b1 if b["w"] > b["h"] * 2.5)
        ang = round(angs[len(angs) // 2], 4) if len(angs) >= 5 else 0.0
        ang_spread = (angs[-1] - angs[0]) if len(angs) >= 2 else 0.0
        passes.append({"name": "paddle", "w": W, "h": H, "angle": ang, "lines": [dict(l) for l in l1]})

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
                if span_w >= W * 0.35 and cw * ch < W * H * .78:
                    self._last_roi = (X, Y, cw, ch, W, H, time.time())
                r1 = min(1.0, self.DET_MAX / max(W, H))
                term_det_px = max(cw, ch) * r1
                skip_roi = term_det_px >= 1350 and abs(ang) < 0.04 and ang_spread < 0.08 and len(clean_prices1) >= max(4, status_lines1) and not missing_geo1 and not bad_prices1 and not pi1
                if not skip_roi:
                    b2 = self.detect(im, roi=(X, Y, cw, ch), det_max=1600)
                    # Diff-Rec: nur reine Textzeilen (>=3 Zeichen, keine Ziffern, kein SCU/UNIT) uebernehmen; Preise/Zahlen immer neu lesen!
                    used_l1 = [False] * len(l1)
                    reused = [None] * len(b2)
                    todo_b = []
                    for bi, b in enumerate(b2):
                        best_j = -1; best_d = 1e9
                        for j, l in enumerate(l1):
                            if used_l1[j]: continue
                            lt = l["t"].strip()
                            if len(lt) < 3 or l["c"] < 0.95 or any(ch2.isdigit() for ch2 in lt) or PADDLE_PRICE_OR_QTY.search(lt): continue
                            mh = max(b["h"], l["h"])
                            dx = abs((l["x"] + l["w"] * 0.5) - b["cx"]); dy = abs((l["y"] + l["h"] * 0.5) - b["cy"])
                            if dx < mh * 0.55 and dy < mh * 0.42 and b["w"] * 0.85 <= l["w"] <= b["w"] * 1.18 and b["h"] * 0.80 <= l["h"] <= b["h"] * 1.25:
                                d = dx + dy
                                if d < best_d: best_d = d; best_j = j
                        if best_j >= 0:
                            used_l1[best_j] = True
                            nl = dict(l1[best_j]); nl["i"] = bi
                            reused[bi] = nl
                        else:
                            todo_b.append(b)
                    todo_texts = self.recognize(im, todo_b) if todo_b else []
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
                        passes.append({"name": "paddle-t", "w": W, "h": H, "angle": ang, "lines": [dict(l) for l in l2]})
                        base_b, base_l = b2, l2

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
            all_texts = self.recognize(im, pb + geo)
            if pb:
                l3 = self.lines(pb, all_texts[:len(pb)])
                repl = {id(pi[n["i"]]): n for n in l3}
                passes.append({"name": "paddle-p", "w": W, "h": H, "angle": ang, "lines": [dict(repl.get(id(l), l)) for l in base_l]})
            if geo:
                l4 = self.lines(geo, all_texts[len(pb):])
                if l4:
                    kept = [dict(o) for o in base_l if not any(abs((o["y"] + o["h"] / 2) - (g["y"] + g["h"] / 2)) < max(o["h"], g["h"]) * 0.65 and abs((o["x"] + o["w"] / 2) - (g["x"] + g["w"] / 2)) < max(o["w"], g["w"]) * 0.75 for g in l4)]
                    passes.append({"name": "paddle-geo", "w": W, "h": H, "angle": ang, "lines": kept + [dict(g) for g in l4]})
        for p in passes:
            for l in p["lines"]: l.pop("i", None)
        return {"ok": True, "engine": "paddle", "passes": passes}

_paddle = None
_paddle_err = None
_paddle_last = 0.0
_paddle_lock = threading.Lock()
def paddle_available():
    return os.path.isfile(os.path.join(OCR_DIR, "det.onnx")) and os.path.isfile(os.path.join(OCR_DIR, "rec.onnx"))
def paddle():
    """PaddleOCR einmal laden (mit Idle-Unload nach 180s). None, wenn onnxruntime oder die Modelle fehlen."""
    global _paddle, _paddle_err, _paddle_last
    with _paddle_lock:
        if _paddle is None and _paddle_err is None:
            try: _paddle = Paddle()
            except Exception as e: _paddle_err = str(e)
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
    s = min(1.0, 1920 / im.width)
    small = im.resize((int(im.width * s), int(im.height * s)), Image.BILINEAR) if s < 1 else im
    buf = io.BytesIO(); small.save(buf, "JPEG", quality=72)
    return base64.b64encode(buf.getvalue()).decode()

def fingerprint(im):
    return im.resize((40, 24)).convert("L").point(lambda v: v // 16).tobytes()

# ---------------------------------------------------------------- Netz
def post(url, body, timeout=40):
    req = urllib.request.Request(url, data=json.dumps(body).encode(), headers={"content-type": "application/json", "user-agent": f"CargoDeckScanner-Linux/{VERSION}"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.status, r.read().decode("utf-8", "replace")

# ---------------------------------------------------------------- Tastenkürzel
FALLBACK_KEYS = ("<ctrl>+<f9>", "<ctrl>+<f10>")

def key_on_layout(combo):
    """Gibt es die Taste auf der aktuellen Tastaturbelegung? Dvorak oder US haben zum Beispiel kein Ö."""
    k = combo.split("+")[-1]
    if k.startswith("<") or len(k) != 1 or ord(k) < 128: return True
    try:
        from Xlib import display
        d = display.Display(); ok = d.keysym_to_keycode(ord(k)) != 0; d.close(); return ok
    except Exception:
        return True

class Hotkeys:
    """Globale Tastenkürzel über pynput (X11 und Spiele unter XWayland). Unter reinem Wayland über den Befehl mit --scan.
    Eigene Erkennung statt GlobalHotKeys, damit es auch mit Dvorak, Colemak und anderen Belegungen geht."""
    MODS = {"ctrl": "ctrl", "ctrl_l": "ctrl", "ctrl_r": "ctrl", "alt": "alt", "alt_l": "alt", "alt_r": "alt", "alt_gr": "alt",
            "shift": "shift", "shift_l": "shift", "shift_r": "shift", "cmd": "cmd", "cmd_l": "cmd", "cmd_r": "cmd"}
    def __init__(self, on_scan, on_auto):
        self.on_scan, self.on_auto, self.listener, self.ok = on_scan, on_auto, None, False
        self.held, self.combos = set(), []
    @staticmethod
    def parse(combo):
        parts = [p.strip().lower() for p in combo.split("+") if p.strip()]
        mods = {Hotkeys.MODS.get(p.strip("<>"), p.strip("<>")) for p in parts[:-1]}
        key = parts[-1].strip("<>") if parts[-1].startswith("<") else parts[-1]
        return mods, key
    def _name(self, key):
        from pynput import keyboard
        if isinstance(key, keyboard.Key): return key.name
        ch = getattr(key, "char", None)
        if ch and ch.isprintable(): return ch.lower()
        vk = getattr(key, "vk", None)
        # mit gedrückter Strg Taste kommt oft kein Zeichen, dann über den Tastencode
        if vk and 32 <= vk < 256: return chr(vk).lower()
        return None
    def start(self, scan_key, auto_key):
        self.stop()
        try:
            from pynput import keyboard
            if not os.environ.get("DISPLAY"): return False
            self.combos = [(self.parse(scan_key), self.on_scan)]
            self._held_ts = {}
            def press(key):
                n = self._name(key)
                if n is None: return
                now = time.time()
                # XWayland-Fokuswechsel kann release verschlucken -> haengende Modifier nach 6s automatisch loesen
                for mk in [m for m, ts in list(self._held_ts.items()) if now - ts > 6.0]:
                    self.held.discard(mk); self._held_ts.pop(mk, None)
                if n in self.MODS:
                    mod = self.MODS[n]; self.held.add(mod); self._held_ts[mod] = now; return
                for (mods, k), fn in self.combos:
                    if n == k and mods <= self.held and (self.held - mods) <= {"shift"}:
                        threading.Thread(target=fn, daemon=True).start()
            def release(key):
                n = self._name(key)
                if n in self.MODS:
                    mod = self.MODS[n]; self.held.discard(mod); self._held_ts.pop(mod, None)
            self.listener = keyboard.Listener(on_press=press, on_release=release)
            self.listener.start(); self.ok = True
        except Exception:
            self.listener, self.ok = None, False
        return self.ok
    def stop(self):
        try:
            if self.listener: self.listener.stop()
        except Exception: pass
        self.listener, self.ok, self.held = None, False, set()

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
    def request(self, iface, method, sig, body, token, timeout=300):
        """Portal Aufruf mit Antwort über das Request Signal. Die Antwort kann dauern, wenn das System nachfragt."""
        from jeepney import MatchRule, message_bus
        from jeepney.wrappers import unwrap_msg
        path = f"{PORTAL_PATH}/request/{self.sender}/{token}"
        rule = MatchRule(type="signal", interface="org.freedesktop.portal.Request", member="Response", path=path)
        unwrap_msg(self.conn.send_and_get_reply(message_bus.AddMatch(rule), timeout=5))
        with self.conn.filter(rule) as q:
            self.call(iface, method, sig, body)
            msg = self.conn.recv_until_filtered(q, timeout=timeout)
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
_SYM = {"ö": "odiaeresis", "ä": "adiaeresis", "ü": "udiaeresis", "ß": "ssharp", "+": "plus", "-": "minus", "#": "numbersign",
        ".": "period", ",": "comma", "<": "less", "space": "space", "enter": "Return", "tab": "Tab", "home": "Home", "end": "End",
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
    """Globale Tastenkürzel über das Portal. Das System fragt einmal nach und merkt es sich dann."""
    def __init__(self, on_scan, on_auto, log):
        self.fn = {"scan": on_scan, "toggle": on_auto}
        self.log, self.p, self.stop_ev, self.thread, self.ok, self.bound = log, None, threading.Event(), None, False, {}
    def start(self, scan_key, auto_key):
        self.stop()
        if not portal_ok(): return False
        try:
            p = Portal()
            if p.version("org.freedesktop.portal.GlobalShortcuts") < 1: p.close(); return False
        except Exception: return False
        self.p, self.stop_ev, self.ok = p, threading.Event(), True
        self.thread = threading.Thread(target=self._run, args=(p, self.stop_ev, scan_key, auto_key), daemon=True); self.thread.start()
        return True
    def _run(self, p, stop_ev, scan_key, auto_key):
        from jeepney import MatchRule, message_bus
        from jeepney.wrappers import unwrap_msg
        try:
            t = _token()
            code, res = p.request("org.freedesktop.portal.GlobalShortcuts", "CreateSession", "a{sv}",
                                  ({"handle_token": ("s", t), "session_handle_token": ("s", _token())},), t, timeout=30)
            if code != 0: raise RuntimeError(f"CreateSession {code}")
            session = str(res.get("session_handle"))
            act = MatchRule(type="signal", interface="org.freedesktop.portal.GlobalShortcuts", member="Activated")
            unwrap_msg(p.conn.send_and_get_reply(message_bus.AddMatch(act), timeout=5))
            with p.conn.filter(act, bufsize=32) as q:
                sc = []
                for sid, desc, combo in (("scan", T("k_scan"), scan_key),):
                    o = {"description": ("s", "Cargo Deck: " + desc)}
                    tr = spec_trigger(combo)
                    if tr: o["preferred_trigger"] = ("s", tr)
                    sc.append((sid, o))
                t = _token()
                code, res = p.request("org.freedesktop.portal.GlobalShortcuts", "BindShortcuts", "oa(sa{sv})sa{sv}",
                                      (session, sc, "", {"handle_token": ("s", t)}), t, timeout=600)
                if code != 0:
                    self.ok = False; self.log(T("hk_portal_no")); return
                self.bound = {sid: (o.get("trigger_description", ("s", ""))[1] or "") for sid, o in res.get("shortcuts", [])}
                shown = self.bound.get("scan") or T("hk_portal_unset")
                self.log(T("hk_portal", k=shown))
                last = {}
                while not stop_ev.is_set():
                    try: msg = p.conn.recv_until_filtered(q, timeout=1)
                    except TimeoutError: continue
                    if str(msg.body[0]) != session: continue
                    sid = msg.body[1]
                    # manche Desktops schicken das Signal doppelt
                    if time.time() - last.get(sid, 0) < .4: continue
                    last[sid] = time.time()
                    if sid in self.fn: threading.Thread(target=self.fn[sid], daemon=True).start()
        except Exception as e:
            if not stop_ev.is_set(): self.ok = False; self.log(T("hk_portal_err") + f" ({e})")
        finally:
            p.close()
    def stop(self):
        self.stop_ev.set()
        if self.p: self.p.close()
        self.p, self.ok, self.bound = None, False, {}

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
    parts = []
    for p in k.split("+"):
        if p.startswith("<"):
            name = p.strip("<>").lower()
            if name == "ctrl": parts.append("Strg" if LANG == "de" else "Ctrl")
            elif name == "cmd": parts.append("Super")
            elif name == "shift": parts.append("Shift")
            elif name == "alt": parts.append("Alt")
            else: parts.append(name.upper() if re.fullmatch(r"f\d+", name) else name.capitalize())
        else:
            parts.append(p.upper())
    return " + ".join(parts)

# ---------------------------------------------------------------- Befehle von aussen (Tastenkürzel unter Wayland)
def send_command(cmd):
    try:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.settimeout(2); s.connect(SOCK); s.sendall(cmd.encode()); s.close(); return True
    except Exception: return False

def serve_commands(handler):
    try:
        if os.path.exists(SOCK): os.remove(SOCK)
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); srv.bind(SOCK); os.chmod(SOCK, 0o600); srv.listen(4)
    except Exception: return
    def loop():
        while True:
            try:
                c, _ = srv.accept(); data = c.recv(64).decode(errors="ignore").strip(); c.close()
                if data: handler(data)
            except Exception: time.sleep(.2)
    threading.Thread(target=loop, daemon=True).start()

# ---------------------------------------------------------------- Kern: scannen und senden
class Scanner:
    def __init__(self, conf, ui):
        self.c, self.ui = conf, ui
        self.running = False; self.busy = False; self.last_print = None; self.next_auto = 0; self.next_ping = 0; self.backlog = []
        # Scans, die warten, weil die Website nicht offen ist. Gehen raus, sobald sie offen ist.
        self.pending = []; self.flushing = False; self.next_web = 0
        self.hot = Hotkeys(lambda: self.trigger("scan"), lambda: self.trigger("toggle"))
        self.portal = PortalHotkeys(lambda: self.trigger("scan"), lambda: self.trigger("toggle"), lambda m: self.ui.log(m))
        self._last_trig = {}; self.portal_keys = None
        self._scan_lock = threading.Lock()
        self._pending_lock = threading.Lock()
        self._wake = threading.Event()
        threading.Thread(target=self.loop, daemon=True).start()

    def trigger(self, what):
        # gleiches Kürzel kann über Portal und direkt kommen, nur einmal ausführen
        if time.time() - self._last_trig.get(what, 0) < .5: return
        self._last_trig[what] = time.time()
        if what == "scan": threading.Thread(target=self.scan, args=(False,), daemon=True).start()
        elif what == "toggle" and False:   # Automatik entfernt
            self.c["mode"] = "hotkey" if self.c["mode"] == "auto" else "auto"
            on = self.c["mode"] == "auto"
            self.ui.event("mode", self.c["mode"])
            self.ui.log(T("auto_on", n=self.c["interval"]) if on else T("auto_off"))
            if self.c["sounds"]: play("on" if on else "off")
            if self.c["notify"]: notify(T("auto_on", n=self.c["interval"]) if on else T("auto_off"))
            self.next_auto = 0
        elif what == "show": self.ui.event("show", None)

    def start(self):
        if not re.match(r"^https?://[^/]+", self.c["url"]): self.ui.state(T("bad_url"), "bad"); return False
        if not CODE_RE.match(self.c["code"]): self.ui.state(T("bad_code"), "bad"); return False
        if not tesseract_ok() and not paddle_available(): self.ui.state(T("no_tess"), "bad"); return False
        self.running = True; self.next_auto = 0; self.next_ping = 0
        self._wake.set()
        self.ui.event("running", True)
        # Taste gibt es auf dieser Tastatur nicht (z.B. Ö bei Dvorak), dann F9 und F10 nehmen
        if not key_on_layout(self.c["scan_key"]) or not key_on_layout(self.c["auto_key"]):
            self.c["scan_key"], self.c["auto_key"] = FALLBACK_KEYS
            self.ui.event("keys", None); self.ui.log(T("keys_swapped", k=pretty_key(FALLBACK_KEYS[0]), a=pretty_key(FALLBACK_KEYS[1])))
        wayland = bool(os.environ.get("WAYLAND_DISPLAY"))
        # Unter Wayland sieht pynput nur Tasten in X11 Fenstern, darum dort das Portal vom System
        pt = wayland and self.portal.start(self.c["scan_key"], self.c["auto_key"])
        self.portal_keys = (self.c["scan_key"], self.c["auto_key"]) if pt else None
        hk = self.hot.start(self.c["scan_key"], self.c["auto_key"])
        if pt:
            self.ui.log(T("started")); self.ui.log(T("hk_portal_wait"))
            if hk: self.ui.log(T("hk_game") + " " + pretty_key(self.c["scan_key"]))
        else:
            self.ui.log(T("started") + ("" if not hk else ", " + T("hk_x11") + " " + pretty_key(self.c["scan_key"])))
            if not hk or wayland: self.ui.log(T("hk_none") + f"  {APP} --scan")
        # Texterkennung im Hintergrund laden, das dauert beim ersten Mal ein paar Sekunden
        def load():
            p = paddle()
            self.ui.event("engine", None)
            self.ui.log(T("engine_paddle") if p else T("engine_tess") + (f" ({_paddle_err})" if _paddle_err else ""))
        threading.Thread(target=load, daemon=True).start()
        self.show_running()
        if self.c["sounds"]: play("on")
        return True

    def stop(self):
        self.running = False; self.hot.stop(); self.portal.stop(); self.portal_keys = None
        self.ui.event("running", False)
        self.ui.state(T("stopped"), "muted"); self.ui.log(T("stopped"))
        if self.c["sounds"]: play("off")

    def show_running(self):
        if self.pending: self.ui.state(T("q_title1") if len(self.pending) == 1 else T("q_title", n=len(self.pending)), "warn"); return
        self.ui.state(T("running_hot", k=pretty_key(self.c["scan_key"])), "good")

    def loop(self):
        while True:
            now = time.time()
            if self.pending and not self.flushing and now >= self.next_web:
                self.next_web = now + 4; self.flushing = True
                threading.Thread(target=self.flush, daemon=True).start()
            if self.running and now >= self.next_ping:
                self.next_ping = now + 60
                threading.Thread(target=self.ping, daemon=True).start()
            paddle_maybe_unload()
            wait_s = 4.0 if self.pending else (60.0 if self.running else 180.0)
            self._wake.wait(timeout=wait_s)
            self._wake.clear()

    def ping(self):
        """Meldet sich beim Server und sagt, ob die Website mit diesem Code gerade offen ist."""
        try:
            status, raw = post(self.c["url"] + "/api/pair/ping", {"pair": self.c["code"], "ver": VERSION}, 10)
            ok = status == 200 and bool(json.loads(raw).get("web"))
            if ok: self.web_seen = time.time()
            return ok
        except Exception: return False

    def enqueue(self, body):
        body["auto"] = False
        with self._pending_lock:
            self.pending.append(body); del self.pending[:-40]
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
            if not has_p or not self.ping(): return
            sent = 0
            while True:
                with self._pending_lock:
                    if not self.pending: break
                    body = self.pending[0]
                try:
                    status, _ = post(self.c["url"] + "/api/pair/scan", body)
                    if status == 429 or status >= 500: break
                except Exception: break
                with self._pending_lock:
                    if self.pending and self.pending[0] is body:
                        self.pending.pop(0)
                    elif body in self.pending:
                        self.pending.remove(body)
                if 200 <= status < 300: sent += 1
            if sent:
                self.ui.log(T("q_sent", n=sent))
                if self.c["sounds"]: play("ok")
                if self.c["notify"]: notify(T("q_sent", n=sent))
            with self._pending_lock:
                rem = len(self.pending)
            self.ui.event("queue", rem)
            if self.running: self.show_running()
            elif not rem: self.ui.state(T("stopped"), "muted")
        finally: self.flushing = False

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
        with self._scan_lock:
            if self.busy and pre is None:
                if auto: return
                if len(self.backlog) >= 6: return
                is_backlog = True
            else:
                if not self.running and not auto:
                    if not self.start(): return
                self.busy = True
                is_backlog = False
        if is_backlog:
            try: im, how = screenshot(self.c.get("shot", "auto"), self.c.get("screen", "auto"))
            except Exception as e: self.ui.log(str(e)); return
            if self.c["sounds"]: play("shot")
            take_direct = False
            with self._scan_lock:
                if not self.busy:
                    self.busy = True; take_direct = True
                else:
                    self.backlog.append(im); n_bl = len(self.backlog)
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
            for _ in range(0 if paddle() or pre is not None else (1 if auto else 2)):
                time.sleep(.35)
                try: shots.append(screenshot(self.c.get("shot", "auto"), self.c.get("screen", "auto"))[0])
                except Exception: break
            if not auto and pre is None and self.c["sounds"]: play("shot")
            try:
                ocr = None
                p = paddle()
                self.ui.event("engine", None)
                if p:
                    try: ocr = p.read(shots[0])
                    except Exception as e: self.ui.log(T("paddle_fail") + f" {e}")
                if not ocr or not any(ps["lines"] for ps in ocr["passes"]): ocr = run_ocr(shots, quick=auto)
            except Exception as e:
                self.ui.log(T("ocr_fail") + f" {e}")
                if not auto: self.ui.state(T("ocr_fail"), "bad")
                return
            if auto:
                txt = " ".join(l["t"] for ps in (ocr.get("passes") or []) for l in ps.get("lines") or [])
                if not TERMINAL_WORDS.search(txt): forget_monitor(); return
            body = {"pair": self.c["code"], "ver": VERSION, "auto": auto, "ocr": ocr, "image": jpeg64(im), "time": int(time.time() * 1000)}
            with self._pending_lock:
                has_p = bool(self.pending)
            if has_p or (time.time() - getattr(self, "web_seen", 0) > 60 and not self.ping()):
                self.enqueue(body); return
            try: status, raw = post(self.c["url"] + "/api/pair/scan", body)
            except Exception as e:
                self.ui.log(T("send_fail") + f" {e}"); self.ui.state(T("unreach"), "bad")
                if not auto:
                    if self.c["sounds"]: play("err")
                    if self.c["notify"]: notify(T("send_fail"))
                return
            try: r = json.loads(raw)
            except Exception: r = {}
            if r.get("web"): self.web_seen = time.time()
            rows = int(r.get("rows") or 0)
            if rows > 0:
                st = (r.get("station") or "").split(" > ")[-1]
                self.ui.log(T("sent_ok", n=rows, st=st).strip())
                self.show_running(); self.ui.event("last", (rows, st))
                if self.c["sounds"]: play("ok")
                if self.c["notify"]: notify(T("sent_look", n=rows, st=st).replace("  ", " "))
            elif not auto:
                forget_monitor()
                n = r.get("error") or r.get("note") or T("no_term")
                self.ui.log(n); self.ui.state(n, "warn")
                if self.c["sounds"]: play("err")
        finally:
            for s_im in shots:
                try: s_im.close()
                except Exception: pass
            if im is not None and im not in shots:
                try: im.close()
                except Exception: pass

# ---------------------------------------------------------------- Oberfläche (Qt 6 / PySide6 — Flight Deck Obsidian & Gold)
C = {
    "bg": "#090a0c", "bg_in": "#0d0f13", "panel": "#13161b", "panel2": "#191d24", "panel3": "#20252e",
    "line": "#232833", "line2": "#323947", "text": "#f2f4f7", "muted": "#98a0b0", "dim": "#667085",
    "acc": "#e2a84b", "acc_hi": "#edba65", "acc_bd": "#5e4924",
    "good": "#38c97a", "good_bg": "#11281d", "good_bd": "#225a3c",
    "warn": "#e2a84b", "warn_bg": "#2b2112", "warn_bd": "#5e4924",
    "bad": "#e05a5a", "bad_bg": "#2a1417", "bad_bd": "#5e252c",
    "muted_bg": "#181c23", "muted_bd": "#2a303d",
}

QSS = """
* { font-family: "Inter", "Noto Sans", "Cantarell", "DejaVu Sans", sans-serif; }
QMainWindow, QWidget#root, QWidget#page, QWidget#scrollInner { background-color: #090a0c; color: #f2f4f7; }
QLabel { background: transparent; color: #f2f4f7; }
QLabel#brandLeft { font-size: 17px; font-weight: 700; color: #f2f4f7; }
QLabel#brandRight { font-size: 17px; font-weight: 700; color: #e2a84b; }
QLabel#brandSub { font-size: 11px; color: #8c95a6; }
QLabel#cardTitle { font-size: 11px; font-weight: 700; color: #8c95a6; letter-spacing: 0.5px; }
QLabel#heroTitle { font-size: 17px; font-weight: 700; color: #f2f4f7; }
QLabel#heroSub { font-size: 12px; color: #98a0b0; }
QLabel#lastTitle { font-size: 14px; font-weight: 700; color: #f2f4f7; }
QLabel#lastSub { font-size: 12px; color: #98a0b0; }
QLabel#fieldLabel { font-size: 11.5px; font-weight: 600; color: #98a0b0; }
QLabel#hint { font-size: 11px; color: #6c7689; }
QLabel#queueHint { font-size: 11.5px; font-weight: 600; color: #e2a84b; }
QLabel#stepTitle { font-size: 13px; font-weight: 700; color: #f2f4f7; }
QLabel#stepBody { font-size: 12px; color: #98a0b0; }
QLabel#guideHead { font-size: 16px; font-weight: 700; color: #f2f4f7; }
QLabel#kbd {
    background-color: #191d24; color: #e2a84b; border: 1px solid #323947; border-radius: 6px;
    padding: 3px 9px; font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 11.5px; font-weight: 700;
}
QLabel#cmdBox {
    background-color: #0d0f13; color: #d7dce5; border: 1px solid #242a36; border-radius: 7px;
    padding: 7px 10px; font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 11.5px;
}
QFrame#card {
    background-color: #13161b; border: 1px solid #232833; border-radius: 12px;
}
QFrame#segWrap {
    background-color: #13161b; border: 1px solid #232833; border-radius: 10px;
}
QFrame#langWrap {
    background-color: #13161b; border: 1px solid #232833; border-radius: 8px;
}
QFrame#divider {
    background-color: #1e232d; max-height: 1px; min-height: 1px; border: none;
}
QPushButton#navBtn {
    background: transparent; color: #98a0b0; border: 1px solid transparent; border-radius: 7px;
    font-size: 12.5px; font-weight: 600; padding: 6px 8px;
}
QPushButton#navBtn:hover { color: #f2f4f7; background-color: #191d24; }
QPushButton#navBtn[active="true"] {
    background-color: #1d222b; color: #e2a84b; border: 1px solid #5e4924; font-weight: 700;
}
QPushButton#langBtn {
    background: transparent; color: #8c95a6; border: none; border-radius: 6px;
    font-size: 11px; font-weight: 700; padding: 0px;
}
QPushButton#langBtn:hover { color: #f2f4f7; }
QPushButton#langBtn[active="true"] { background-color: #e2a84b; color: #090a0c; }
QPushButton#primaryBtn {
    background-color: #e2a84b; color: #090a0c; border: 1px solid #e2a84b; border-radius: 10px;
    font-size: 14px; font-weight: 700; padding: 0 16px;
}
QPushButton#primaryBtn:hover { background-color: #edba65; border-color: #edba65; }
QPushButton#primaryBtn:pressed { background-color: #d4983b; }
QPushButton#stopBtn {
    background-color: #191d24; color: #f2f4f7; border: 1px solid #353d4d; border-radius: 10px;
    font-size: 14px; font-weight: 700; padding: 0 16px;
}
QPushButton#stopBtn:hover { background-color: #20252e; border-color: #e2a84b; color: #e2a84b; }
QPushButton#secBtn {
    background-color: #191d24; color: #f2f4f7; border: 1px solid #2e3544; border-radius: 10px;
    font-size: 13px; font-weight: 600; padding: 0 14px;
}
QPushButton#secBtn:hover { background-color: #20252e; border-color: #e2a84b; color: #e2a84b; }
QPushButton#smallBtn {
    background-color: #191d24; color: #f2f4f7; border: 1px solid #323947; border-radius: 7px;
    font-size: 11.5px; font-weight: 600; padding: 5px 12px;
}
QPushButton#smallBtn:hover { background-color: #20252e; border-color: #e2a84b; color: #e2a84b; }
QPushButton#linkBtn {
    background: transparent; color: #e2a84b; border: none; font-size: 11.5px; font-weight: 600; padding: 0px;
}
QPushButton#linkBtn:hover { color: #f2c879; }
QLineEdit {
    background-color: #0d0f13; color: #f2f4f7; border: 1px solid #2c3342; border-radius: 8px;
    padding: 7px 11px; font-size: 12.5px; selection-background-color: #e2a84b; selection-color: #090a0c;
}
QLineEdit:focus { border-color: #e2a84b; }
QLineEdit#codeEdit {
    font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 15px; font-weight: 700; letter-spacing: 2px; padding: 8px 12px;
}
QComboBox {
    background-color: #0d0f13; color: #f2f4f7; border: 1px solid #2c3342; border-radius: 8px;
    padding: 6px 10px; font-size: 12px; min-height: 22px;
}
QComboBox:hover, QComboBox:focus { border-color: #e2a84b; }
QComboBox::drop-down { border: none; width: 26px; }
QComboBox QAbstractItemView {
    background-color: #13161b; color: #f2f4f7; border: 1px solid #323947;
    selection-background-color: #e2a84b; selection-color: #090a0c; outline: 0; padding: 4px;
}
QPlainTextEdit#logView {
    background-color: #0d0f13; color: #98a0b0; border: 1px solid #1e232d; border-radius: 8px;
    padding: 8px 10px; font-family: "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
    font-size: 11px;
}
QScrollArea { background: transparent; border: none; }
QScrollBar:vertical {
    background: transparent; width: 7px; margin: 2px 0 2px 2px;
}
QScrollBar::handle:vertical {
    background: #2b3240; border-radius: 3px; min-height: 28px;
}
QScrollBar::handle:vertical:hover { background: #3e485c; }
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical { height: 0px; }
QScrollBar::add-page:vertical, QScrollBar::sub-page:vertical { background: none; }
"""


def _build_qt_widgets():
    from PySide6.QtCore import Qt, QRectF, QPointF, QTimer, Signal, QSize, QObject
    from PySide6.QtGui import QColor, QPainter, QPen, QBrush, QPainterPath, QIcon, QFont, QKeySequence, QGuiApplication
    from PySide6.QtWidgets import (
        QApplication, QMainWindow, QWidget, QFrame, QLabel, QPushButton, QLineEdit,
        QComboBox, QPlainTextEdit, QScrollArea, QVBoxLayout, QHBoxLayout, QStackedWidget,
        QSizePolicy,
    )

    class LogoMark(QWidget):
        """Gestochen scharfes Cargo Deck 4-Quadrate-Logo als Vektor."""
        def __init__(self, size=36, parent=None):
            super().__init__(parent)
            self._s = size
            self.setFixedSize(size, size)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            s = self._s
            p.setBrush(QColor("#13161b"))
            p.setPen(QPen(QColor("#272d3a"), 1))
            p.drawRoundedRect(QRectF(0.5, 0.5, s - 1, s - 1), 9, 9)
            pad = s * 0.22
            gap = s * 0.08
            q = (s - 2 * pad - gap) / 2
            r = max(2.2, q * 0.24)
            p.setPen(Qt.NoPen)
            cells = [
                (pad, pad, "#f2f4f7", True),
                (pad + q + gap, pad, "#e2a84b", True),
                (pad, pad + q + gap, "#f2f4f7", True),
                (pad + q + gap, pad + q + gap, "#323947", False),
            ]
            for x, y, col, fill in cells:
                if fill:
                    p.setBrush(QColor(col)); p.setPen(Qt.NoPen)
                    p.drawRoundedRect(QRectF(x, y, q, q), r, r)
                else:
                    p.setBrush(Qt.NoBrush); p.setPen(QPen(QColor("#98a0b0"), 1.6))
                    p.drawRoundedRect(QRectF(x + 0.8, y + 0.8, q - 1.6, q - 1.6), r, r)

    class StatusDot(QWidget):
        """Ruhiger Statuspunkt mit weichem Hof."""
        def __init__(self, size=18, parent=None):
            super().__init__(parent)
            self._s = size
            self._kind = "muted"
            self.setFixedSize(size, size)

        def set_kind(self, kind):
            self._kind = kind
            self.update()

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            s = self._s
            col = QColor(C.get(self._kind, C["dim"]) if self._kind != "muted" else C["dim"])
            halo = QColor(col); halo.setAlpha(48)
            p.setPen(Qt.NoPen)
            p.setBrush(halo)
            p.drawEllipse(QRectF(1, 1, s - 2, s - 2))
            m = s * 0.28
            p.setBrush(col)
            p.drawEllipse(QRectF(m, m, s - 2 * m, s - 2 * m))

    class AccentCard(QFrame):
        """Karte mit 3px farbiger linker Statuskante wie auf sccargodeck.com."""
        def __init__(self, accent=C["dim"], radius=12, parent=None):
            super().__init__(parent)
            self._accent = accent
            self._radius = radius
            self.setAttribute(Qt.WA_TranslucentBackground, False)

        def set_accent(self, col):
            self._accent = col
            self.update()

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            r = QRectF(0.5, 0.5, self.width() - 1, self.height() - 1)
            path = QPainterPath()
            path.addRoundedRect(r, self._radius, self._radius)
            p.fillPath(path, QColor(C["panel"]))
            p.save()
            p.setClipPath(path)
            p.fillRect(QRectF(0, 0, 3.5, self.height()), QColor(self._accent))
            p.restore()
            p.setPen(QPen(QColor(C["line"]), 1))
            p.drawPath(path)

    class IconButton(QPushButton):
        """Quadratischer Vektor-Button für Pin / Unpin."""
        def __init__(self, kind="pin", size=34, parent=None):
            super().__init__(parent)
            self._kind = kind
            self._hov = False
            self.setFixedSize(size, 32)
            self.setCursor(Qt.PointingHandCursor)

        def enterEvent(self, e):
            self._hov = True; self.update(); super().enterEvent(e)

        def leaveEvent(self, e):
            self._hov = False; self.update(); super().leaveEvent(e)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            r = QRectF(0.5, 0.5, self.width() - 1, self.height() - 1)
            p.setBrush(QColor(C["panel3"] if self._hov else C["panel"]))
            p.setPen(QPen(QColor(C["acc"] if self._hov else C["line2"]), 1))
            p.drawRoundedRect(r, 8, 8)
            col = QColor(C["acc"] if self._hov else C["text"])
            p.setPen(QPen(col, 1.5, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.setBrush(Qt.NoBrush)
            cx, cy = self.width() / 2, self.height() / 2
            if self._kind == "pin":
                path = QPainterPath()
                path.moveTo(cx - 4, cy - 6.5)
                path.lineTo(cx + 4, cy - 6.5)
                path.lineTo(cx + 3, cy - 0.5)
                path.lineTo(cx + 6, cy + 2)
                path.lineTo(cx - 6, cy + 2)
                path.lineTo(cx - 3, cy - 0.5)
                path.closeSubpath()
                p.drawPath(path)
                p.drawLine(QPointF(cx, cy + 2), QPointF(cx, cy + 7.5))
            else:
                p.drawRoundedRect(QRectF(cx - 7, cy - 5, 14, 10.5), 2, 2)
                p.drawLine(QPointF(cx - 1, cy + 1), QPointF(cx + 6.5, cy - 6.5))
                p.drawLine(QPointF(cx + 2.5, cy - 6.5), QPointF(cx + 6.5, cy - 6.5))
                p.drawLine(QPointF(cx + 6.5, cy - 6.5), QPointF(cx + 6.5, cy - 2.5))

    class ToggleSwitch(QWidget):
        """Sauberer Pill-Schalter wie im Cargo Deck Designsystem."""
        toggled = Signal(bool)

        def __init__(self, checked=False, parent=None):
            super().__init__(parent)
            self._checked = bool(checked)
            self.setFixedSize(42, 24)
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
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(C["acc"] if self._checked else C["line2"]))
            p.drawRoundedRect(QRectF(0, 0, w, h), h / 2, h / 2)
            d = h - 6
            x = w - d - 3 if self._checked else 3
            p.setBrush(QColor("#090a0c" if self._checked else "#f2f4f7"))
            p.drawEllipse(QRectF(x, 3, d, d))

    class StepBadge(QWidget):
        """Goldener runder Schritt-Zähler (1–5)."""
        def __init__(self, num, parent=None):
            super().__init__(parent)
            self._num = str(num)
            self.setFixedSize(28, 28)

        def paintEvent(self, _e):
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(C["acc"]))
            p.drawEllipse(QRectF(0, 0, 28, 28))
            p.setPen(QColor("#090a0c"))
            f = p.font(); f.setPointSize(10); f.setBold(True); p.setFont(f)
            p.drawText(QRectF(0, 0, 28, 28), Qt.AlignCenter, self._num)

    class StyledComboBox(QComboBox):
        """QComboBox mit scharfem Vektor-Pfeil rechts."""
        def paintEvent(self, e):
            super().paintEvent(e)
            p = QPainter(self)
            p.setRenderHint(QPainter.Antialiasing)
            cx = self.width() - 15
            cy = self.height() / 2 + 1
            p.setPen(QPen(QColor(C["acc"] if self.underMouse() else C["muted"]), 1.6, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
            p.drawLine(QPointF(cx - 4, cy - 2), QPointF(cx, cy + 2))
            p.drawLine(QPointF(cx, cy + 2), QPointF(cx + 4, cy - 2))

    class MainWindow(QMainWindow):
        def __init__(self, app_ctrl):
            super().__init__()
            self._ctrl = app_ctrl

        def keyPressEvent(self, e):
            if self._ctrl.handle_record_key(e):
                return
            super().keyPressEvent(e)

        def moveEvent(self, e):
            super().moveEvent(e)
            self._ctrl.on_moved()

        def closeEvent(self, e):
            e.accept()
            self._ctrl.quit()

    return locals()


class App:
    """Moderne Qt-6-Oberfläche im Cargo Deck Flight-Deck-Stil (DE / EN / FR)."""
    W, H, MW, MH = 468, 760, 324, 174

    def __init__(self, conf, minimized=False, conf_existed=False):
        self.qt = _build_qt_widgets()
        qt = self.qt
        self.c = conf
        self.q = queue.Queue()
        self.demo_mode = bool(os.environ.get("CD_SCREENSHOT"))
        self.recording = None
        self.upd_info = None
        self.upd_busy = False
        self.upd_checking = False
        self.upd_msg = ""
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
        self.qapp.setStyleSheet(QSS)

        self.win = qt["MainWindow"](self)
        self.win.setWindowTitle(T("title"))
        icon_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "cargodeck-scanner.png")
        if os.path.exists(icon_path):
            self.win.setWindowIcon(qt["QIcon"](icon_path))

        self.logs = []
        self.cur_state = (T("ready"), "muted")
        self.last = None
        self.page = 0
        self.pinned = bool(conf.get("pinned", False))
        if os.environ.get("CD_MINI") == "1":
            self.pinned = True
        # 0-Hz Qt-Signal-Brücke VOR Scanner/serve_commands anlegen, damit kein fruehes Event verloren geht
        class _Bridge(qt["QObject"]):
            wake = qt["Signal"]()
        self._bridge = _Bridge(self.win)
        self._bridge.wake.connect(self.pump, qt["Qt"].QueuedConnection)

        self.sc = Scanner(conf, self)
        self.build()
        if not self.demo_mode:
            serve_commands(lambda cmd: self._push("cmd", cmd))

        if not self.demo_mode:
            self.log(T("ready"))
            if not tesseract_ok() and not paddle_available():
                self.state(T("no_tess"), "bad")
            # Lazy-Load erst bei Start/Scan (0 MB ONNX-RAM solange die App nur im Tray wartet)
            threading.Thread(target=cleanup_old_linux_remnants, daemon=True).start()
            qt["QTimer"].singleShot(1800, lambda: self.check_updates(False))
            if not CODE_RE.match(conf.get("code", "")):
                self.show_page(2)
        if os.environ.get("CD_PAGE"):
            self.show_page(int(os.environ["CD_PAGE"]))
        if self.demo_mode:
            if os.environ.get("CD_DEMO_UPDATE") == "1":
                self.upd_info = {"ver": "1.11.0", "tag": "V1.11.0", "body": "- Schnelleres Scannen am Terminal\n- Neue Stationen automatisch erkannt", "assets": []}
                self.render_update_ui()
            if os.environ.get("CD_DEMO_STATE") == "running":
                self.sc.running = True
                self.cur_state = (T("running_hot"), "good")
                self.last = (18, "Lorville", "15:42")
                self.logs = [
                    "15:42:18  " + T("sent_ok", n=18, st="Lorville"),
                    "15:41:02  " + T("started") + ", " + T("hk_x11") + " " + pretty_key(self.c["scan_key"]),
                    "15:40:55  " + T("engine_paddle"),
                ]
                self.render_state(); self.render_last(); self._sync_logbox()
            else:
                self.logs = [
                    "15:53:30  " + T("ready"),
                    "15:53:29  " + T("engine_paddle"),
                ]
                self._sync_logbox()
            self._set_engine_pill(True)

        if not self.demo_mode and (minimized or conf.get("autostart") or "--was-running" in sys.argv):
            if CODE_RE.match(conf["code"]):
                qt["QTimer"].singleShot(400, self.toggle_run)
            if minimized and not self.pinned:
                qt["QTimer"].singleShot(200, self.win.showMinimized)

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
                tl = qt["QLabel"](title.upper()); tl.setObjectName("cardTitle")
                hdr.addWidget(tl)
            hdr.addStretch(1)
            if right_widget:
                hdr.addWidget(right_widget)
            lay.addLayout(hdr)
        return f, lay

    def _badge_style(self, kind):
        if kind == "good": bg, bd, fg = C["good_bg"], C["good_bd"], C["good"]
        elif kind == "warn": bg, bd, fg = C["warn_bg"], C["warn_bd"], C["warn"]
        elif kind == "bad": bg, bd, fg = C["bad_bg"], C["bad_bd"], C["bad"]
        else: bg, bd, fg = C["muted_bg"], C["muted_bd"], C["muted"]
        return (
            f"background-color: {bg}; color: {fg}; border: 1px solid {bd}; "
            f"border-radius: 10px; padding: 2px 9px; font-size: 11px; font-weight: 700;"
        )

    def _open_site(self):
        try:
            _spawn_reap(["xdg-open", self.c.get("url") or "https://sccargodeck.com"])
        except Exception:
            pass

    def _copy_cmd(self):
        self.qt["QGuiApplication"].clipboard().setText(f"{APP} --scan")
        if getattr(self, "copy_btn", None):
            self.copy_btn.setText("✓ " + T("copied"))
            self.qt["QTimer"].singleShot(1600, lambda: self.copy_btn.setText(T("copy_cmd")) if getattr(self, "copy_btn", None) else None)

    # ------------------------------------------------ Aufbau
    def build(self):
        qt = self.qt
        Qt = qt["Qt"]
        root = qt["QWidget"](); root.setObjectName("root")
        outer = qt["QVBoxLayout"](root); outer.setContentsMargins(0, 0, 0, 0); outer.setSpacing(0)

        self.mode_stack = qt["QStackedWidget"]()
        outer.addWidget(self.mode_stack)

        # ---- Vollansicht
        full = qt["QWidget"](); full.setObjectName("page")
        fl = qt["QVBoxLayout"](full); fl.setContentsMargins(20, 18, 20, 18); fl.setSpacing(0)

        # Kopfzeile
        hdr = qt["QHBoxLayout"](); hdr.setContentsMargins(0, 0, 0, 0); hdr.setSpacing(10)
        hdr.addWidget(qt["LogoMark"](38), 0, Qt.AlignVCenter)

        brand = qt["QVBoxLayout"](); brand.setContentsMargins(0, 0, 0, 0); brand.setSpacing(1)
        b_row = qt["QHBoxLayout"](); b_row.setContentsMargins(0, 0, 0, 0); b_row.setSpacing(4)
        bl = qt["QLabel"]("Cargo"); bl.setObjectName("brandLeft")
        br = qt["QLabel"]("Deck"); br.setObjectName("brandRight")
        b_row.addWidget(bl); b_row.addWidget(br); b_row.addStretch(1)
        brand.addLayout(b_row)
        sub = qt["QLabel"](f"{T('subtitle')} · v{VERSION}"); sub.setObjectName("brandSub")
        brand.addWidget(sub)
        hdr.addLayout(brand, 1)

        # Sprachwahl DE | EN | FR
        lang_wrap = qt["QFrame"](); lang_wrap.setObjectName("langWrap")
        lang_wrap.setFixedHeight(32)
        ll = qt["QHBoxLayout"](lang_wrap); ll.setContentsMargins(3, 3, 3, 3); ll.setSpacing(2)
        for code in ("de", "en", "fr"):
            b = qt["QPushButton"](code.upper()); b.setObjectName("langBtn")
            b.setFixedSize(32, 24); b.setCursor(Qt.PointingHandCursor)
            b.setProperty("active", "true" if LANG == code else "false")
            b.clicked.connect(lambda _=False, lg=code: self.set_lang(lg))
            ll.addWidget(b)
        hdr.addWidget(lang_wrap, 0, Qt.AlignVCenter)

        pin_btn = qt["IconButton"]("pin", 34)
        pin_btn.setToolTip(T("pin_tip"))
        pin_btn.clicked.connect(lambda: self.set_pin(True))
        hdr.addWidget(pin_btn, 0, Qt.AlignVCenter)
        fl.addLayout(hdr)
        fl.addSpacing(14)

        # 3-Tab-Navigation
        nav_wrap = qt["QFrame"](); nav_wrap.setObjectName("segWrap")
        nav_wrap.setFixedHeight(44)
        nl = qt["QHBoxLayout"](nav_wrap); nl.setContentsMargins(4, 4, 4, 4); nl.setSpacing(4)
        self.nav_btns = []
        for idx, key in enumerate(("nav_scan", "nav_set", "nav_help")):
            b = qt["QPushButton"](T(key)); b.setObjectName("navBtn")
            b.setCursor(Qt.PointingHandCursor)
            b.setSizePolicy(qt["QSizePolicy"].Expanding, qt["QSizePolicy"].Expanding)
            b.clicked.connect(lambda _=False, i=idx: self.show_page(i))
            nl.addWidget(b, 1)
            self.nav_btns.append(b)
        fl.addWidget(nav_wrap)
        fl.addSpacing(12)

        # Kompaktes 1-Klick-Update-Banner (nur sichtbar wenn neue Version da ist)
        self.upd_banner = qt["AccentCard"](C["acc"], radius=11)
        ubl = qt["QHBoxLayout"](self.upd_banner); ubl.setContentsMargins(14, 10, 12, 10); ubl.setSpacing(10)
        utx = qt["QVBoxLayout"](); utx.setContentsMargins(0, 0, 0, 0); utx.setSpacing(2)
        self.upd_b_title = qt["QLabel"](""); self.upd_b_title.setStyleSheet("font-size: 12.5px; font-weight: 700; color: #f2f4f7;")
        self.upd_b_sub = qt["QLabel"](""); self.upd_b_sub.setStyleSheet("font-size: 11px; color: #98a0b0;"); self.upd_b_sub.setWordWrap(True)
        utx.addWidget(self.upd_b_title); utx.addWidget(self.upd_b_sub)
        ubl.addLayout(utx, 1)
        self.upd_b_btn = qt["QPushButton"](T("upd_btn")); self.upd_b_btn.setObjectName("primaryBtn")
        self.upd_b_btn.setFixedHeight(32); self.upd_b_btn.setStyleSheet("font-size: 11.5px; padding: 0 12px; border-radius: 8px;")
        self.upd_b_btn.setCursor(Qt.PointingHandCursor)
        self.upd_b_btn.clicked.connect(self.start_update)
        ubl.addWidget(self.upd_b_btn, 0, Qt.AlignVCenter)
        self.upd_banner.hide()
        fl.addWidget(self.upd_banner)
        self.upd_gap = qt["QWidget"](); self.upd_gap.setFixedHeight(10); self.upd_gap.hide()
        fl.addWidget(self.upd_gap)

        # Übersichtliche "Was ist neu"-Karte (direkt nach einem Update)
        self.news_card = qt["AccentCard"](C["good"], radius=11)
        ncl = qt["QVBoxLayout"](self.news_card); ncl.setContentsMargins(14, 11, 12, 11); ncl.setSpacing(6)
        nhdr = qt["QHBoxLayout"](); nhdr.setContentsMargins(0, 0, 0, 2); nhdr.setSpacing(8)
        ntitle = qt["QLabel"](T("news_title", v=VERSION)); ntitle.setStyleSheet("font-size: 12.5px; font-weight: 700; color: #38c97a;")
        nok = qt["QPushButton"](T("news_ok")); nok.setObjectName("smallBtn")
        nok.setFixedHeight(26); nok.setCursor(Qt.PointingHandCursor)
        nok.clicked.connect(self.dismiss_news)
        nhdr.addWidget(ntitle, 1); nhdr.addWidget(nok)
        ncl.addLayout(nhdr)
        for line in self._current_notes():
            nr = qt["QHBoxLayout"](); nr.setContentsMargins(0, 0, 0, 0); nr.setSpacing(7)
            nd = qt["QLabel"]("•"); nd.setStyleSheet("color: #e2a84b; font-size: 13px; font-weight: 700;")
            nt = qt["QLabel"](line); nt.setStyleSheet("font-size: 11.5px; color: #d7dce5;"); nt.setWordWrap(True)
            nr.addWidget(nd, 0, Qt.AlignTop); nr.addWidget(nt, 1)
            ncl.addLayout(nr)
        self.news_card.setVisible(self.show_news)
        fl.addWidget(self.news_card)
        self.news_gap = qt["QWidget"](); self.news_gap.setFixedHeight(10); self.news_gap.setVisible(self.show_news)
        fl.addWidget(self.news_gap)

        # Inhaltsseiten
        self.page_stack = qt["QStackedWidget"]()
        self.page_stack.addWidget(self.build_scan())
        self.page_stack.addWidget(self.build_set())
        self.page_stack.addWidget(self.build_help())
        fl.addWidget(self.page_stack, 1)

        self.mode_stack.addWidget(full)
        self.mode_stack.addWidget(self.build_mini())

        self.win.setCentralWidget(root)
        self.show_page(self.page)
        self.apply_pin()
        self.render_state()
        self.render_last()
        self.render_update_ui()
        self._sync_logbox()
        self.show_engine()

    def build_scan(self):
        qt = self.qt; Qt = qt["Qt"]
        p = qt["QWidget"](); p.setObjectName("page")
        lay = qt["QVBoxLayout"](p); lay.setContentsMargins(0, 0, 0, 0); lay.setSpacing(12)

        # Status-Hero-Karte mit 3px linker Statuskante
        self.hero_card = qt["AccentCard"](C["dim"])
        self.hero_card.setSizePolicy(qt["QSizePolicy"].Expanding, qt["QSizePolicy"].Maximum)
        hl = qt["QVBoxLayout"](self.hero_card); hl.setContentsMargins(18, 16, 16, 16); hl.setSpacing(10)

        top = qt["QHBoxLayout"](); top.setContentsMargins(0, 0, 0, 0); top.setSpacing(10)
        self.dot_big = qt["StatusDot"](18)
        top.addWidget(self.dot_big, 0, Qt.AlignVCenter)
        self.st_title = qt["QLabel"](""); self.st_title.setObjectName("heroTitle")
        top.addWidget(self.st_title, 1)
        self.st_badge = qt["QLabel"](T("badge_idle"))
        top.addWidget(self.st_badge, 0, Qt.AlignVCenter)
        hl.addLayout(top)

        self.st_sub = qt["QLabel"](""); self.st_sub.setObjectName("heroSub"); self.st_sub.setWordWrap(True)
        hl.addWidget(self.st_sub)

        meta = qt["QHBoxLayout"](); meta.setContentsMargins(0, 4, 0, 0); meta.setSpacing(8)
        kl = qt["QLabel"](T("k_scan")); kl.setObjectName("hint")
        self.hero_kbd = qt["QLabel"](pretty_key(self.c["scan_key"])); self.hero_kbd.setObjectName("kbd")
        meta.addWidget(kl); meta.addWidget(self.hero_kbd); meta.addStretch(1)
        hl.addLayout(meta)
        lay.addWidget(self.hero_card)

        # Haupt-Buttons
        self.startbtn = qt["QPushButton"]("▶   " + T("start"))
        self.startbtn.setObjectName("primaryBtn")
        self.startbtn.setFixedHeight(48)
        self.startbtn.setCursor(Qt.PointingHandCursor)
        self.startbtn.clicked.connect(self.toggle_run)
        lay.addWidget(self.startbtn)

        scanbtn = qt["QPushButton"](T("scan_now"))
        scanbtn.setObjectName("secBtn")
        scanbtn.setFixedHeight(42)
        scanbtn.setCursor(Qt.PointingHandCursor)
        scanbtn.clicked.connect(lambda: self.sc.trigger("scan"))
        lay.addWidget(scanbtn)

        # Letzter Scan
        site_link = qt["QPushButton"](T("open_site")); site_link.setObjectName("linkBtn")
        site_link.setCursor(Qt.PointingHandCursor); site_link.clicked.connect(self._open_site)
        last_card, ll = self._card(T("last_title"), site_link)
        self.last_t = qt["QLabel"](T("last_none")); self.last_t.setObjectName("lastTitle"); self.last_t.setWordWrap(True)
        self.last_s = qt["QLabel"](""); self.last_s.setObjectName("lastSub"); self.last_s.setWordWrap(True)
        self.last_s.hide()
        ll.addWidget(self.last_t); ll.addWidget(self.last_s)
        lay.addWidget(last_card)

        # Verlauf + Live-Engine-Pill
        self.eng_pill = qt["QLabel"](T("engine_load"))
        self.eng_pill.setStyleSheet(self._badge_style("muted"))
        log_card, lg = self._card(T("log"), self.eng_pill)
        self.logbox = qt["QPlainTextEdit"](); self.logbox.setObjectName("logView")
        self.logbox.setReadOnly(True)
        self.logbox.setMinimumHeight(92)
        lg.addWidget(self.logbox, 1)
        lay.addWidget(log_card, 1)
        return p

    def _scroll_wrap(self):
        qt = self.qt; Qt = qt["Qt"]
        sa = qt["QScrollArea"]()
        sa.setWidgetResizable(True)
        sa.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        inner = qt["QWidget"](); inner.setObjectName("scrollInner")
        lay = qt["QVBoxLayout"](inner); lay.setContentsMargins(0, 0, 6, 8); lay.setSpacing(12)
        sa.setWidget(inner)
        return sa, lay

    def build_set(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._scroll_wrap()

        # Verbindung
        c_conn, cl = self._card(T("conn_title"))
        l1 = qt["QLabel"](T("site")); l1.setObjectName("fieldLabel")
        self.url_edit = qt["QLineEdit"](self.c["url"])
        self.url_edit.editingFinished.connect(self.apply)
        l2 = qt["QLabel"](T("code_lbl")); l2.setObjectName("fieldLabel")
        self.code_edit = qt["QLineEdit"](self.c["code"]); self.code_edit.setObjectName("codeEdit")
        self.code_edit.setMaxLength(16)
        self.code_edit.setPlaceholderText("XXXX XXXX XXXX")
        self.code_edit.editingFinished.connect(self.apply)
        hint = qt["QLabel"](T("code_hint")); hint.setObjectName("hint"); hint.setWordWrap(True)
        self.qlbl = qt["QLabel"](T("q_code", n=len(self.sc.pending)) if self.sc.pending else "")
        self.qlbl.setObjectName("queueHint"); self.qlbl.setWordWrap(True)
        if not self.sc.pending: self.qlbl.hide()
        cl.addWidget(l1); cl.addWidget(self.url_edit); cl.addSpacing(4)
        cl.addWidget(l2); cl.addWidget(self.code_edit); cl.addWidget(hint); cl.addWidget(self.qlbl)
        lay.addWidget(c_conn)

        # Tastenkürzel
        c_key, kl = self._card(T("keys_title"))
        kr = qt["QHBoxLayout"](); kr.setSpacing(8)
        klbl = qt["QLabel"](T("k_scan")); klbl.setStyleSheet("font-size: 13px; color: #f2f4f7;")
        self.key_pill = qt["QLabel"](pretty_key(self.c["scan_key"])); self.key_pill.setObjectName("kbd")
        self.rec_btn = qt["QPushButton"](T("record")); self.rec_btn.setObjectName("smallBtn")
        self.rec_btn.setCursor(Qt.PointingHandCursor)
        self.rec_btn.clicked.connect(lambda: self.start_record("scan_key"))
        kr.addWidget(klbl, 1); kr.addWidget(self.key_pill); kr.addWidget(self.rec_btn)
        kl.addLayout(kr)
        kh = qt["QLabel"](T("keys_hint")); kh.setObjectName("hint"); kh.setWordWrap(True)
        kl.addWidget(kh)
        cmd_row = qt["QHBoxLayout"](); cmd_row.setSpacing(8)
        cmd_lbl = qt["QLabel"](f"{APP} --scan"); cmd_lbl.setObjectName("cmdBox")
        self.copy_btn = qt["QPushButton"](T("copy_cmd")); self.copy_btn.setObjectName("smallBtn")
        self.copy_btn.setCursor(Qt.PointingHandCursor); self.copy_btn.clicked.connect(self._copy_cmd)
        cmd_row.addWidget(cmd_lbl, 1); cmd_row.addWidget(self.copy_btn)
        kl.addLayout(cmd_row)
        lay.addWidget(c_key)

        # Aufnahme & Bildschirm
        c_shot, sl = self._card(T("shot"))
        sr = qt["QHBoxLayout"](); sr.setSpacing(8)
        self.shot_cb = qt["StyledComboBox"]()
        opts = ["auto"] + [mm[0] for mm in SHOT_METHODS if not mm[1] or shutil.which(mm[1])]
        self.shot_cb.addItems(opts)
        cur_shot = self.c.get("shot", "auto")
        if cur_shot in opts: self.shot_cb.setCurrentText(cur_shot)
        self.shot_cb.currentIndexChanged.connect(lambda _i: self.apply())
        test_btn = qt["QPushButton"](T("testshot")); test_btn.setObjectName("smallBtn")
        test_btn.setFixedHeight(34); test_btn.setCursor(Qt.PointingHandCursor)
        test_btn.clicked.connect(self.test_shot)
        sr.addWidget(self.shot_cb, 1); sr.addWidget(test_btn)
        sl.addLayout(sr)

        mons = monitors()
        self.screen_cb = None; self.scr_names = {}
        if len(mons) > 1:
            ml = qt["QLabel"](T("screen")); ml.setObjectName("fieldLabel")
            sl.addSpacing(4); sl.addWidget(ml)
            self.scr_names = {T("scr_auto"): "auto", T("scr_all"): "all"}
            for m in mons:
                self.scr_names[f"{m[0]}  ({m[3]} × {m[4]})"] = m[0]
            self.screen_cb = qt["StyledComboBox"]()
            self.screen_cb.addItems(list(self.scr_names.keys()))
            cur = next((k for k, v in self.scr_names.items() if v == self.c.get("screen", "auto")), T("scr_auto"))
            self.screen_cb.setCurrentText(cur)
            self.screen_cb.currentIndexChanged.connect(lambda _i: self.apply())
            sl.addWidget(self.screen_cb)
        lay.addWidget(c_shot)

        # Optionen
        c_opt, ol = self._card(T("opt_title"))
        ol.setSpacing(10)
        self.toggles = {}
        rows = [
            ("sounds", T("sounds"), self.c["sounds"]),
            ("notify", T("notify"), self.c["notify"]),
            ("autostart", T("autostart"), self.c["autostart"]),
            ("topmost", T("topmost"), self.c.get("topmost", False)),
        ]
        for idx, (key, label, val) in enumerate(rows):
            if idx > 0:
                div = qt["QFrame"](); div.setObjectName("divider"); ol.addWidget(div)
            r = qt["QHBoxLayout"](); r.setSpacing(10)
            tl = qt["QLabel"](label); tl.setStyleSheet("font-size: 12.5px; color: #f2f4f7;")
            sw = qt["ToggleSwitch"](val)
            sw.toggled.connect(lambda _v: self.apply())
            self.toggles[key] = sw
            r.addWidget(tl, 1); r.addWidget(sw)
            ol.addLayout(r)
        lay.addWidget(c_opt)

        # Texterkennung
        c_eng, el = self._card(T("engine_title"))
        er = qt["QHBoxLayout"](); er.setSpacing(10)
        self.eng_dot = qt["StatusDot"](14)
        self.engine_l = qt["QLabel"](T("engine_load")); self.engine_l.setWordWrap(True)
        self.engine_l.setStyleSheet("font-size: 12px; color: #98a0b0;")
        er.addWidget(self.eng_dot, 0, Qt.AlignTop); er.addWidget(self.engine_l, 1)
        el.addLayout(er)
        lay.addWidget(c_eng)

        # Version & 1-Klick-Updates
        self.upd_pill = qt["QLabel"](T("upd_current"))
        self.upd_pill.setStyleSheet(self._badge_style("good"))
        c_upd, ul = self._card(T("upd_title"), self.upd_pill)
        self.upd_ver_l = qt["QLabel"](f"Cargo Deck Price Capture · v{VERSION}")
        self.upd_ver_l.setStyleSheet("font-size: 12.5px; color: #d7dce5;")
        self.upd_ver_l.setWordWrap(True)
        ul.addWidget(self.upd_ver_l)
        ub_row = qt["QHBoxLayout"](); ub_row.setSpacing(8)
        self.upd_set_btn = qt["QPushButton"](T("upd_check")); self.upd_set_btn.setObjectName("smallBtn")
        self.upd_set_btn.setFixedHeight(34); self.upd_set_btn.setCursor(Qt.PointingHandCursor)
        self.upd_set_btn.clicked.connect(self._on_upd_set_click)
        news_btn = qt["QPushButton"](T("news_btn")); news_btn.setObjectName("smallBtn")
        news_btn.setFixedHeight(34); news_btn.setCursor(Qt.PointingHandCursor)
        news_btn.clicked.connect(self.reopen_news)
        ub_row.addWidget(self.upd_set_btn, 1); ub_row.addWidget(news_btn)
        ul.addLayout(ub_row)
        lay.addWidget(c_upd)
        lay.addStretch(1)
        return sa

    def build_help(self):
        qt = self.qt; Qt = qt["Qt"]
        sa, lay = self._scroll_wrap()
        head = qt["QLabel"](T("help_title")); head.setObjectName("guideHead")
        lay.addWidget(head)

        steps = [("h1_t", "h1"), ("h2_t", "h2"), ("h3_t", "h3"), ("h4_t", "h4"), ("h5_t", "h5")]
        for i, (tk_, dk_) in enumerate(steps, 1):
            card = qt["QFrame"](); card.setObjectName("card")
            cl = qt["QHBoxLayout"](card); cl.setContentsMargins(14, 14, 16, 14); cl.setSpacing(12)
            cl.addWidget(qt["StepBadge"](i), 0, Qt.AlignTop)
            tx = qt["QVBoxLayout"](); tx.setSpacing(4)
            tt = qt["QLabel"](T(tk_)); tt.setObjectName("stepTitle")
            dd = qt["QLabel"](T(dk_, k=pretty_key(self.c["scan_key"]))); dd.setObjectName("stepBody"); dd.setWordWrap(True)
            tx.addWidget(tt); tx.addWidget(dd)
            cl.addLayout(tx, 1)
            lay.addWidget(card)

        tips, tl = self._card(T("tips_title"))
        for key in ("tip1", "tip5", "tip2", "tip3", "tip4"):
            r = qt["QHBoxLayout"](); r.setSpacing(8)
            dot = qt["QLabel"]("•"); dot.setStyleSheet("color: #e2a84b; font-size: 14px; font-weight: 700;")
            txt = qt["QLabel"](T(key)); txt.setObjectName("stepBody"); txt.setWordWrap(True)
            r.addWidget(dot, 0, Qt.AlignTop); r.addWidget(txt, 1)
            tl.addLayout(r)
        lay.addWidget(tips)

        btn = qt["QPushButton"](T("open_site")); btn.setObjectName("primaryBtn")
        btn.setFixedHeight(44); btn.setCursor(Qt.PointingHandCursor)
        btn.clicked.connect(self._open_site)
        lay.addWidget(btn)
        lay.addStretch(1)
        return sa

    def build_mini(self):
        qt = self.qt; Qt = qt["Qt"]
        wrap = qt["QWidget"](); wrap.setObjectName("page")
        wl = qt["QVBoxLayout"](wrap); wl.setContentsMargins(10, 10, 10, 10); wl.setSpacing(0)

        self.mini_card = qt["AccentCard"](C["dim"], radius=12)
        ml = qt["QVBoxLayout"](self.mini_card); ml.setContentsMargins(16, 12, 14, 12); ml.setSpacing(10)

        top = qt["QHBoxLayout"](); top.setSpacing(9)
        self.dot_mini = qt["StatusDot"](16)
        top.addWidget(self.dot_mini, 0, Qt.AlignTop)
        tx = qt["QVBoxLayout"](); tx.setSpacing(1)
        self.mini_t = qt["QLabel"](""); self.mini_t.setStyleSheet("font-size: 14px; font-weight: 700; color: #f2f4f7;")
        self.mini_s = qt["QLabel"](""); self.mini_s.setStyleSheet("font-size: 11px; color: #98a0b0;"); self.mini_s.setWordWrap(True)
        tx.addWidget(self.mini_t); tx.addWidget(self.mini_s)
        top.addLayout(tx, 1)
        unpin = qt["IconButton"]("unpin", 32)
        unpin.setToolTip(T("unpin_tip"))
        unpin.clicked.connect(lambda: self.set_pin(False))
        top.addWidget(unpin, 0, Qt.AlignTop)
        ml.addLayout(top)

        btn = qt["QPushButton"](T("scan_now")); btn.setObjectName("primaryBtn")
        btn.setFixedHeight(40); btn.setCursor(Qt.PointingHandCursor)
        btn.clicked.connect(lambda: self.sc.trigger("scan"))
        ml.addWidget(btn)

        self.mini_last = qt["QLabel"](T("last_none")); self.mini_last.setObjectName("hint")
        ml.addWidget(self.mini_last)
        wl.addWidget(self.mini_card)
        return wrap

    # ------------------------------------------------ Seiten & Fenster
    def show_page(self, i):
        self.page = i
        self.page_stack.setCurrentIndex(i)
        for idx, b in enumerate(self.nav_btns):
            b.setProperty("active", "true" if idx == i else "false")
            b.style().unpolish(b); b.style().polish(b)

    def _set_topmost(self, on):
        Qt = self.qt["Qt"]
        cur = bool(self.win.windowFlags() & Qt.WindowStaysOnTopHint)
        if cur != bool(on):
            self.win.setWindowFlag(Qt.WindowStaysOnTopHint, bool(on))
            if self.win.isVisible():
                self.win.show()

    def apply_pin(self):
        if self.pinned:
            self.mode_stack.setCurrentIndex(1)
            self.win.setMinimumSize(self.MW, self.MH)
            self.win.setMaximumSize(self.MW, self.MH)
            self.win.resize(self.MW, self.MH)
            x, y = self.c.get("pin_x", -1), self.c.get("pin_y", -1)
            if not self.demo_mode and x is not None and x >= 0 and y >= 0:
                self.win.move(x, y)
            self._set_topmost(True)
        else:
            self.mode_stack.setCurrentIndex(0)
            self.win.setMinimumSize(444, 680)
            self.win.setMaximumSize(560, 960)
            self.win.resize(self.W, self.H)
            self._set_topmost(bool(self.c.get("topmost", False)))

    def set_pin(self, on):
        self.pinned = on; self.c["pinned"] = on; self.save(); self.apply_pin()

    def on_moved(self):
        if self.pinned and not self.demo_mode:
            p = self.win.pos()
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
        if self.sc.pending and kind == "warn": return T("q_sub")
        if self.sc.running and kind in ("good", "warn"):
            return T("sub_hot", k=pretty_key(self.c["scan_key"]))
        if not self.sc.running and kind == "muted": return T("sub_stopped")
        return ""

    def render_state(self):
        t, kind = self.cur_state
        sub = self.sub_text(kind)
        col = C["text"] if kind in ("muted", "good") else C.get(kind, C["text"])
        accent = C.get(kind, C["dim"]) if kind != "muted" else C["dim"]
        badge_txt = T("badge_live" if kind == "good" else "badge_busy" if kind == "warn" else "badge_err" if kind == "bad" else "badge_idle")

        self.st_title.setText(t); self.st_title.setStyleSheet(f"font-size: 17px; font-weight: 700; color: {col};")
        self.st_sub.setText(sub); self.st_sub.setVisible(bool(sub))
        self.st_badge.setText(badge_txt); self.st_badge.setStyleSheet(self._badge_style(kind))
        self.hero_card.set_accent(accent); self.dot_big.set_kind(kind)
        self.hero_kbd.setText(pretty_key(self.c["scan_key"]))

        self.mini_t.setText(t); self.mini_t.setStyleSheet(f"font-size: 14px; font-weight: 700; color: {col};")
        self.mini_s.setText(sub); self.mini_s.setVisible(bool(sub))
        self.mini_card.set_accent(accent); self.dot_mini.set_kind(kind)

        if self.sc.running:
            self.startbtn.setText("■   " + T("stop"))
            self.startbtn.setObjectName("stopBtn")
        else:
            self.startbtn.setText("▶   " + T("start"))
            self.startbtn.setObjectName("primaryBtn")
        self.startbtn.style().unpolish(self.startbtn); self.startbtn.style().polish(self.startbtn)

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
        if is_paddle:
            self.eng_pill.setText("● PaddleOCR"); self.eng_pill.setStyleSheet(self._badge_style("good"))
            self.eng_dot.set_kind("good")
            self.engine_l.setText(T("engine_paddle_s")); self.engine_l.setStyleSheet("font-size: 12px; color: #38c97a;")
        elif err:
            self.eng_pill.setText("● Tesseract"); self.eng_pill.setStyleSheet(self._badge_style("warn"))
            self.eng_dot.set_kind("warn")
            self.engine_l.setText(T("engine_tess_s") + f" ({err})"); self.engine_l.setStyleSheet("font-size: 12px; color: #e2a84b;")
        else:
            self.eng_pill.setText(T("engine_load")); self.eng_pill.setStyleSheet(self._badge_style("muted"))
            self.eng_dot.set_kind("muted")
            self.engine_l.setText(T("engine_load")); self.engine_l.setStyleSheet("font-size: 12px; color: #98a0b0;")

    def show_engine(self):
        if self.demo_mode: return
        self._set_engine_pill(paddle_available() and _paddle_err is None, _paddle_err)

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
                elif kind == "engine":
                    self.show_engine()
                elif kind == "mode":
                    if self.sc.running: self.sc.show_running()
                elif kind == "keys":
                    self.key_pill.setText(pretty_key(self.c["scan_key"]))
                    self.hero_kbd.setText(pretty_key(self.c["scan_key"]))
                    self.save()
                elif kind == "running":
                    self.render_state()
                elif kind == "queue":
                    self.qlbl.setText(T("q_code", n=v) if v else "")
                    self.qlbl.setVisible(bool(v))
                    if v:
                        self.last_s.setText(T("q_sub")); self.last_s.show()
                elif kind == "popup":
                    self.win.showNormal(); self.win.raise_(); self.win.activateWindow()
                    self._set_topmost(True)
                    self.qt["QTimer"].singleShot(1500, lambda: self._set_topmost(bool(self.c.get("topmost") or self.c.get("pinned"))))
                elif kind == "show":
                    self.win.showNormal(); self.win.raise_(); self.win.activateWindow()
                elif kind == "cmd":
                    if v == "scan": self.sc.trigger(v)
                    elif v == "show": self.win.showNormal(); self.win.raise_(); self.win.activateWindow()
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
                self.upd_pill.setText(T("upd_badge_new", v=self.upd_info["ver"]))
                self.upd_pill.setStyleSheet(self._badge_style("warn"))
                self.upd_set_btn.setText(T("upd_btn"))
                self.upd_set_btn.setObjectName("primaryBtn")
                self.upd_set_btn.setStyleSheet("font-size: 12px; border-radius: 8px; padding: 0 12px;")
            else:
                self.upd_pill.setText(T("upd_checking") if self.upd_checking else T("upd_current"))
                self.upd_pill.setStyleSheet(self._badge_style("muted" if self.upd_checking else "good"))
                self.upd_set_btn.setText(T("upd_checking") if self.upd_checking else T("upd_check"))
                self.upd_set_btn.setObjectName("smallBtn")
                self.upd_set_btn.setStyleSheet("")
            self.upd_set_btn.setEnabled(not self.upd_busy and not self.upd_checking)
            self.upd_set_btn.style().unpolish(self.upd_set_btn); self.upd_set_btn.style().polish(self.upd_set_btn)
            if self.upd_msg:
                self.upd_ver_l.setText(self.upd_msg)
            else:
                self.upd_ver_l.setText(f"Cargo Deck Price Capture · v{VERSION}")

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
        new_script, v = info
        was_run = self.sc.running
        self.log(T("upd_done", v=v))
        try: self.read(); self.save()
        except Exception: pass
        self.sc.hot.stop(); self.sc.portal.stop()
        try: os.remove(SOCK)
        except Exception: pass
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
        os._exit(0)

    # ------------------------------------------------ Einstellungen
    def read(self):
        self.c["url"] = self.url_edit.text().strip().rstrip("/")
        code = self.code_edit.text().strip().upper().replace(" ", "")
        self.c["code"] = code
        if self.code_edit.text() != code:
            self.code_edit.setText(code)
        self.c["mode"] = "hotkey"
        for k in ("sounds", "notify", "autostart", "topmost"):
            self.c[k] = self.toggles[k].isChecked()
        if not self.pinned:
            self._set_topmost(self.c["topmost"])
        self.c["shot"] = self.shot_cb.currentText() or "auto"
        self.c["lang"] = LANG
        if self.screen_cb is not None:
            self.c["screen"] = self.scr_names.get(self.screen_cb.currentText(), "auto")

    def save(self):
        if self.demo_mode: return
        try: save_conf(self.c)
        except Exception as e: self.log(str(e))

    def apply(self):
        self.read(); self.save()
        if self.sc.running:
            self.sc.show_running()
            self.sc.hot.start(self.c["scan_key"], self.c["auto_key"])
            keys = (self.c["scan_key"], self.c["auto_key"])
            if os.environ.get("WAYLAND_DISPLAY") and keys != self.sc.portal_keys:
                if self.sc.portal.start(*keys): self.sc.portal_keys = keys; self.log(T("hk_portal_wait"))
        else:
            self.render_state()

    def toggle_run(self):
        self.read(); self.save()
        if self.sc.running: self.sc.stop()
        else:
            if not self.sc.start() and not self.pinned:
                self.show_page(1)

    def test_shot(self):
        self.read()
        def go():
            try:
                forget_monitor()
                im, how = screenshot(self.c["shot"], self.c.get("screen", "auto"))
                self.log(T("shot_ok", m=how, w=im.width, h=im.height))
                out = os.path.join(os.path.expanduser("~"), "cargodeck-screenshot-test.png")
                im.save(out); self.log(T("shot_saved", p=out))
            except Exception as e:
                self.log(str(e))
        threading.Thread(target=go, daemon=True).start()

    def start_record(self, name):
        self.recording = name
        self.key_pill.setText(T("press"))
        self.win.setFocus()

    def handle_record_key(self, e):
        if not self.recording:
            return False
        Qt = self.qt["Qt"]
        k = e.key()
        if k in (Qt.Key_Control, Qt.Key_Shift, Qt.Key_Alt, Qt.Key_Meta, Qt.Key_AltGr, Qt.Key_unknown):
            return True
        if k == Qt.Key_Escape:
            self.key_pill.setText(pretty_key(self.c[self.recording]))
            self.recording = None
            return True
        mods = e.modifiers()
        held = []
        if mods & Qt.ControlModifier: held.append("<ctrl>")
        if mods & Qt.AltModifier: held.append("<alt>")
        if mods & Qt.ShiftModifier: held.append("<shift>")
        if mods & Qt.MetaModifier: held.append("<cmd>")

        special = {
            Qt.Key_Return: "<enter>", Qt.Key_Enter: "<enter>", Qt.Key_Space: "<space>", Qt.Key_Tab: "<tab>",
            Qt.Key_Backspace: "<backspace>", Qt.Key_Insert: "<insert>", Qt.Key_Delete: "<delete>",
            Qt.Key_Home: "<home>", Qt.Key_End: "<end>", Qt.Key_PageUp: "<page_up>", Qt.Key_PageDown: "<page_down>",
            Qt.Key_Up: "<up>", Qt.Key_Down: "<down>", Qt.Key_Left: "<left>", Qt.Key_Right: "<right>",
        }
        if Qt.Key_F1 <= k <= Qt.Key_F24:
            key = f"<f{k - Qt.Key_F1 + 1}>"
        elif k in special:
            key = special[k]
        else:
            txt = e.text()
            if txt and len(txt) == 1 and txt.isprintable() and txt != " " and ord(txt) >= 32:
                key = txt.lower()
            else:
                seq = self.qt["QKeySequence"](k).toString().lower()
                if len(seq) == 1 and seq.isprintable():
                    key = seq
                else:
                    return True
        if re.fullmatch(r"<f\d+>", key) or held:
            combo = "+".join(held + [key])
            name = self.recording
            self.recording = None
            self.c[name] = combo
            self.key_pill.setText(pretty_key(combo))
            self.hero_kbd.setText(pretty_key(combo))
            self.apply()
        return True

    def set_lang(self, lang):
        """Sprache sofort umstellen, ohne Neustart. Einstellungen und Verlauf bleiben."""
        global LANG
        if lang == LANG: return
        try: self.read()
        except Exception: pass
        LANG = lang; self.c["lang"] = lang; self.save()
        self.win.setWindowTitle(T("title"))
        if self.sc.running: self.sc.show_running()
        elif self.cur_state[1] == "muted":
            self.cur_state = (T("stopped") if self.cur_state[0] in TEXT["stopped"] else T("ready"), "muted")
        self.build()

    def quit(self):
        try: self.read(); self.save()
        except Exception: pass
        self.sc.hot.stop(); self.sc.portal.stop()
        if not self.demo_mode:
            try: os.remove(SOCK)
            except Exception: pass
        os._exit(0)

    def run(self):
        self.win.show()
        shot_out = os.environ.get("CD_SCREENSHOT")
        if shot_out:
            def snap():
                self.qapp.processEvents()
                pix = self.win.grab()
                pix.save(shot_out)
                self.qapp.quit()
            self.qt["QTimer"].singleShot(180, snap)
        sys.exit(self.qapp.exec())

# ---------------------------------------------------------------- Start
def main():
    global LANG
    args = sys.argv[1:]
    if "--version" in args: print(VERSION); return
    for cmd in ("scan", "toggle", "show"):
        if f"--{cmd}" in args:
            if not send_command(cmd): print("Cargo Deck Price Capture läuft nicht / is not running"); sys.exit(1)
            return
    if args[:1] == ["--ocr-test"] and len(args) >= 3:
        from PIL import Image
        im = Image.open(args[1]).convert("RGB")
        p = paddle()
        t = time.time(); r = p.read(im) if p and "--tesseract" not in args else run_ocr([im]); r["seconds"] = round(time.time() - t, 1)
        if not p: print("PaddleOCR fehlt:", _paddle_err)
        with open(args[2], "w") as f: json.dump(r, f)
        print(f"{sum(len(p['lines']) for p in r['passes'])} Zeilen in {r['seconds']} s"); return
    if "--shot-test" in args:
        im, how = screenshot(); print(how, im.size); return
    conf_existed = os.path.exists(CONF_FILE)
    conf = load_conf()
    env_lang = os.environ.get("CD_LANG") or conf.get("lang")
    if env_lang in ("de", "en", "fr"):
        LANG = env_lang
    else:
        sys_l = os.environ.get("LANG", "").lower()
        LANG = "de" if sys_l.startswith("de") else "fr" if sys_l.startswith("fr") else "en"
    if not os.environ.get("CD_SCREENSHOT"):
        if "--restart" in args:
            for _ in range(25):
                if not send_command("show"):
                    break
                time.sleep(0.2)
        # nur eine Instanz, eine zweite holt das Fenster nach vorne
        if send_command("show"): print(T("already")); return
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

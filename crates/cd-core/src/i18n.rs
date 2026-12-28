/// Complete DE / EN / FR translation table (extracted from Lang.cs + Linux TEXT).
/// Sorted statically for O(log N) binary search with zero heap allocations.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    De,
    En,
    Fr,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "de" | "de-de" | "de_de" | "de-at" | "de-ch" => Some(Self::De),
            "en" | "en-us" | "en_us" | "en-gb" | "en_gb" => Some(Self::En),
            "fr" | "fr-fr" | "fr_fr" | "fr-ca" | "fr-ch" => Some(Self::Fr),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::De => "de",
            Self::En => "en",
            Self::Fr => "fr",
        }
    }
}

pub fn detect_os_lang() -> Lang {
    #[cfg(windows)]
    {
        let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3FF;
        match id {
            0x07 => Lang::De,
            0x0C => Lang::Fr,
            _ => Lang::En,
        }
    }
    #[cfg(not(windows))]
    {
        for var in ["CD_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(v) = std::env::var(var) {
                let low = v.trim().to_ascii_lowercase();
                if low.starts_with("de") { return Lang::De; }
                if low.starts_with("fr") { return Lang::Fr; }
                if low.starts_with("en") { return Lang::En; }
            }
        }
        Lang::En
    }
}

pub fn t(lang: Lang, key: &str) -> &'static str {
    if let Ok(idx) = TABLE.binary_search_by_key(&key, |&(k, _)| k) {
        let (de, en, fr) = TABLE[idx].1;
        match lang {
            Lang::De => de,
            Lang::En => en,
            Lang::Fr => fr,
        }
    } else {
        ""
    }
}

pub fn t_or(lang: Lang, key: &str) -> &str {
    let v = t(lang, key);
    if v.is_empty() { key } else { v }
}

/// Replaces positional `{0}`, `{1}`, ... placeholders in translated strings.
pub fn tf(lang: Lang, key: &str, args: &[&str]) -> String {
    let mut out = t_or(lang, key).to_string();
    for (i, arg) in args.iter().enumerate() {
        let pat = format!("{{{i}}}");
        out = out.replace(&pat, arg);
    }
    out
}

pub fn is_last_none(s: &str) -> bool {
    s == t(Lang::De, "last_none") || s == t(Lang::En, "last_none") || s == t(Lang::Fr, "last_none")
}

static TABLE: &[(&str, (&str, &str, &str))] = &[
    ("already", ("SC CargoDeck Capture läuft schon. Du findest es unten rechts bei den Symbolen neben der Uhr.", "SC CargoDeck Capture is already running. You find it at the bottom right next to the clock.", "SC CargoDeck Capture est déjà lancé près de l'horloge en bas à droite.")),
    ("app_opt_card", ("App Verhalten", "App Behavior", "Comportement")),
    ("audio_copilot", ("Minimaler Audio-Co-Pilot (leise Töne, im Kampf stumm)", "Minimal audio co-pilot (soft chimes, muted in combat)", "Co-pilote audio discret (tons doux, muet en combat)")),
    ("auto", ("Automatik", "Auto mode", "Mode auto")),
    ("auto_off", ("Automatik aus", "Auto mode off", "Mode auto désactivé")),
    ("auto_on", ("Automatik an, alle {0} Sekunden", "Auto mode on, every {0} seconds", "Mode auto activé, toutes les {0} s")),
    ("auto_short", ("Auto", "Auto", "Auto")),
    ("autostart", ("Mit dem System starten", "Start with system", "Lancer au démarrage")),
    ("bad_code", ("Der Kopplungscode hat 12 Zeichen. Du findest ihn auf der Website unter Einstellungen und CargoDeck Capture.", "The pairing code has 12 characters. You find it on the website under Settings and CargoDeck Capture.", "Le code d'appairage compte 12 caractères. Il se trouve sur le site dans Paramètres et CargoDeck Capture.")),
    ("bad_url", ("Bitte die Adresse der Cargo Deck Website eintragen, zum Beispiel https://sccargodeck.com", "Please enter the address of the Cargo Deck website, for example https://sccargodeck.com", "Indique l'adresse du site Cargo Deck, par exemple https://sccargodeck.com")),
    ("badge_busy", ("Liest…", "Reading…", "Lecture…")),
    ("badge_err", ("Prüfen", "Check", "Vérifier")),
    ("badge_idle", ("Standby", "Standby", "Veille")),
    ("badge_live", ("Aktiv", "Active", "Actif")),
    ("badge_wait", ("Wartet", "Waiting", "En attente")),
    ("busy", ("Noch beschäftigt, einen Moment", "Still busy, one moment", "Occupé, un instant")),
    ("code", ("Kopplungscode", "Pairing code", "Code d'appairage")),
    ("code_hint", ("Findest du auf sccargodeck.com unter Einstellungen und CargoDeck Capture.", "Found on sccargodeck.com under Settings and CargoDeck Capture.", "Disponible sur sccargodeck.com dans Paramètres et CargoDeck Capture.")),
    ("code_lbl", ("Kopplungscode", "Pairing code", "Code d'appairage")),
    ("col_diag_s", ("3 Stufen Telemetrie Doktor und USER.cfg Server FPS", "3-step telemetry doctor and USER.cfg Server FPS", "Docteur télémétrie 3 étapes et FPS serveur")),
    ("col_diag_t", ("Diagnose & Profi Tipps", "Diagnostics & Pro Tips", "Diagnostic & Astuces")),
    ("col_eac_s", ("0 % Memory Read · 0 % DLL Injection · 100 % lokal", "0% memory read · 0% DLL injection · 100% local", "0 % lecture mémoire · 0 % DLL · 100 % local")),
    ("col_ovl_adv_s", ("1 Zeilen Zen HUD, OLED Schutz und Audio Co Pilot", "1-line Zen HUD, OLED protection and audio co-pilot", "HUD Zen 1 ligne, protection OLED et audio")),
    ("col_ovl_adv_t", ("Erweiterte Modi", "Advanced Modes", "Modes avancés")),
    ("col_tips_s", ("Anpinnen, Stationserkennung, Wayland und Multi Monitor", "Pinning, station matching, Wayland and multi-monitor", "Épinglage, station, Wayland et multi-écrans")),
    ("col_wl_s", ("Nur nötig falls globale Tasten manuell gebunden werden", "Only needed for manual Wayland hotkey bindings", "Utile seulement pour lier les touches sous Wayland")),
    ("col_wl_t", ("Wayland Systembefehl (Erweitert)", "Wayland System Command (Advanced)", "Commande système Wayland (Avancé)")),
    ("compact_on", ("Kompakt-Modus (kleine schwebende Karte)", "Compact mode (small floating card)", "Mode compact (mini-carte flottante)")),
    ("compact_tip", ("Kompakt-Modus (kleine schwebende Karte)", "Compact mode (small floating card)", "Mode compact (mini-carte flottante)")),
    ("conn_title", ("Verbindung", "Connection", "Connexion")),
    ("copied", ("Kopiert", "Copied", "Copié")),
    ("copy_cmd", ("Kopieren", "Copy", "Copier")),
    ("copy_diag", ("Diagnose kopieren", "Copy diagnostics", "Copier le diagnostic")),
    ("crash", ("Da ist etwas schiefgelaufen, CargoDeck Capture läuft aber weiter.", "Something went wrong, but CargoDeck Capture keeps running.", "Une erreur est survenue, mais CargoDeck Capture continue.")),
    ("crash_log", ("Details stehen in %APPDATA%\\CargoDeck\\scanner-fehler.log", "Details are in %APPDATA%\\CargoDeck\\scanner-fehler.log", "Détails dans %APPDATA%\\CargoDeck\\scanner-fehler.log")),
    ("ctrl", ("Strg +", "Ctrl +", "Ctrl +")),
    ("ctrl_alt", ("Strg+Alt+", "Ctrl+Alt+", "Ctrl+Alt+")),
    ("deck_card", ("Handy · iPad · 2.-Monitor QR-Co-Pilot", "Phone · iPad · 2nd-Monitor QR Co-Pilot", "Co-Pilote QR Mobile · iPad · 2e Écran")),
    ("deck_copy", ("Link kopieren", "Copy link", "Copier")),
    ("deck_hint", ("Standardmäßig nur auf diesem PC (127.0.0.1). Erst mit WLAN-Schalter per QR-Code auf Handy oder iPad erreichbar.", "Localhost only (127.0.0.1) by default. Turn on Wi-Fi access to scan QR on Phone or iPad.", "Local uniquement (127.0.0.1) par défaut. Active le Wi-Fi pour scanner sur mobile ou iPad.")),
    ("deck_lan", ("Im Heimnetz (WLAN) für Handy & iPad freigeben", "Allow LAN / Wi-Fi access for Phone & iPad", "Autoriser le réseau local (Wi-Fi) pour mobile/iPad")),
    ("deck_link_card", ("Direktzugriff & Browser Link", "Direct Access & Browser Link", "Accès direct & Lien")),
    ("deck_on", ("Lokales Flight-Deck aktivieren (0 Overlay-Pixel)", "Enable local Flight-Deck (0 overlay pixels)", "Activer le Flight-Deck local (0 pixel overlay)")),
    ("deck_open", ("Browser öffnen", "Open browser", "Ouvrir")),
    ("deck_qr_card", ("QR Code für Handy & iPad", "QR Code for Phone & iPad", "QR Code Mobile & iPad")),
    ("deck_qr_idle", ("Aktiviere links den Flight Deck Server, um den QR Code anzuzeigen.", "Enable the Flight Deck server on the left to generate the QR code.", "Active le serveur Flight Deck à gauche pour afficher le QR code.")),
    ("deck_qr_lan_cap", ("Mit Handy oder iPad im selben WLAN scannen.", "Scan with your phone or iPad on the same Wi-Fi.", "Scanne avec ton mobile ou iPad sur le même Wi-Fi.")),
    ("deck_qr_loc_cap", ("Läuft nur auf diesem PC (127.0.0.1). WLAN Schalter links für Handy aktivieren.", "Local PC only (127.0.0.1). Enable the Wi-Fi switch on the left for phones.", "PC local uniquement (127.0.0.1). Active le Wi-Fi à gauche pour mobile.")),
    ("deck_srv_card", ("Lokaler Flight Deck Server", "Local Flight Deck Server", "Serveur Flight Deck local")),
    ("diag_copied", ("Diagnose kopiert", "Diagnostics copied", "Diagnostic copié")),
    ("doc_btn", ("Telemetrie-Doktor (3-Stufen-Test)", "Telemetry Doctor (3-step check)", "Docteur Télémétrie (3 étapes)")),
    ("doc_disp_hint", ("Tipp für Server-FPS: server.game.telemetry.debug.displayinfo = 1 in USER.cfg setzen.", "Tip for Server FPS: add server.game.telemetry.debug.displayinfo = 1 to USER.cfg.", "Astuce FPS serveur : ajoute server.game.telemetry.debug.displayinfo = 1 dans USER.cfg.")),
    ("eac_badge", ("EAC-Safe: 0 % Memory-Read · 0 % DLL-Injection · 0 % Tastensimulation · Offizielle SC-5.0-Telemetrie", "EAC-Safe: 0% Memory Read · 0% DLL Injection · 0% Key Injection · Official SC 5.0 Telemetry", "EAC-Safe : 0 % lecture mémoire · 0 % injection DLL · 0 % macro · Télémétrie officielle SC 5.0")),
    ("eac_card", ("EAC Safe & Datenschutz", "EAC Safe & Privacy", "EAC Safe & Confidentialité")),
    ("eac_p1", ("0 % Memory Read und 0 % DLL Injection im Spielprozess", "0% memory reading and 0% DLL injection into the game", "0 % lecture mémoire et 0 % injection DLL dans le jeu")),
    ("eac_p2", ("0 % Tastensimulation oder Makros, rein passives Lesen", "0% key injection or macros, strictly read-only", "0 % macro ou simulation de touches, lecture seule")),
    ("eac_p3", ("Offizielle Star Citizen 5.0 Telemetrie lokal über 127.0.0.1", "Official Star Citizen 5.0 telemetry locally via 127.0.0.1", "Télémétrie officielle Star Citizen 5.0 en local (127.0.0.1)")),
    ("eac_p4", ("Passphrase, Pausenmenü, Kampf und Bilder bleiben lokal", "Passphrase, pause menu, combat and full screenshots stay local", "Phrase secrète, menu, combat et captures restent locaux")),
    ("engine_load", ("Wird geladen…", "Loading…", "Chargement…")),
    ("engine_missing", ("ONNX Runtime nicht gefunden ({0})", "ONNX Runtime not found ({0})", "ONNX Runtime introuvable ({0})")),
    ("engine_paddle", ("PaddleOCR aktiv, läuft komplett lokal auf deinem PC", "PaddleOCR active, runs completely locally on your PC", "PaddleOCR actif, tourne uniquement sur ton PC")),
    ("engine_paddle_s", ("PaddleOCR aktiv, läuft komplett lokal auf deinem PC", "PaddleOCR active, runs completely locally on your PC", "PaddleOCR actif, tourne uniquement sur ton PC")),
    ("engine_paddle_short", ("PaddleOCR", "PaddleOCR", "PaddleOCR")),
    ("engine_rust_paddle", ("PaddleOCR (Rust ONNX) aktiv · lokal", "PaddleOCR (Rust ONNX) active · local", "PaddleOCR (Rust ONNX) actif · local")),
    ("engine_tess", ("Nutze Tesseract. Für PaddleOCR bitte install.sh ausführen.", "Using Tesseract. Run install.sh for PaddleOCR.", "Utilise Tesseract. Lance install.sh pour PaddleOCR.")),
    ("engine_tess_s", ("Tesseract aktiv, führe install.sh für PaddleOCR aus", "Tesseract active, run install.sh for PaddleOCR", "Tesseract actif, lance install.sh pour PaddleOCR")),
    ("engine_title", ("Texterkennung (lokal)", "Text recognition (local)", "Reconnaissance (locale)")),
    ("engine_win", ("Windows-Texterkennung aktiv (PaddleOCR {0})", "Windows text recognition active (PaddleOCR {0})", "Reconnaissance Windows active (PaddleOCR {0})")),
    ("engine_win_short", ("WinOCR", "WinOCR", "WinOCR")),
    ("err", ("Fehler ({0})", "Error ({0})", "Erreur ({0})")),
    ("every", ("alle", "every", "toutes les")),
    ("expand_tip", ("Zurück zum großen Fenster", "Back to full window", "Revenir à la fenêtre complète")),
    ("gamescope_warn", ("Gamescope erkannt: Linux Overlays sind in Gamescope eingeschränkt. Nutze --expose-wayland oder das Handy und Tablet QR Deck.", "Gamescope detected: Linux overlays are limited inside Gamescope. Use --expose-wayland or the Phone and Tablet QR Deck.", "Gamescope détecté : utilise --expose-wayland ou le Deck QR mobile et tablette.")),
    ("gl_buy", ("Kauf", "purchase", "achat")),
    ("gl_fail", ("Game.log senden ging nicht ({0})", "Sending Game.log trades failed ({0})", "Échec envoi Game.log ({0})")),
    ("gl_found", ("Liest {0}", "Reading {0}", "Lecture de {0}")),
    ("gl_hint", ("CargoDeck Capture liest die Game.log von Star Citizen mit. Nach einem Kauf oder Verkauf gehen nur Ort, Shop, Ware, Preis pro SCU, Menge und Uhrzeit an Cargo Deck. Dein Spielername und deine Spieler-ID werden nie gesendet.", "CargoDeck Capture reads the Star Citizen Game.log. After a purchase or sale only location, shop, commodity, price per SCU, amount and time go to Cargo Deck. Your player name and player ID are never sent.", "CargoDeck Capture lit le Game.log de Star Citizen. Seuls le lieu, le shop, la marchandise, le prix/SCU, la quantité et l'heure sont envoyés. Ton pseudo et ton ID ne sont jamais transmis.")),
    ("gl_none", ("Game.log nicht gefunden, bitte Datei wählen", "Game.log not found, please choose the file", "Game.log introuvable, choisis le fichier")),
    ("gl_notify", ("Handel aus der Game.log erkannt, prüf ihn auf der Website", "Trade from Game.log recognized, check it on the website", "Transaction Game.log détectée, vérifie sur le site")),
    ("gl_ok", ("Erkannt {0} {1}, {2} aUEC, {3}", "Recognized {0} {1}, {2} aUEC, {3}", "Reconnu {0} {1}, {2} aUEC, {3}")),
    ("gl_on", ("Käufe und Verkäufe übernehmen", "Use purchases and sales", "Importer achats et ventes")),
    ("gl_out", ("Game.log sendet {0} {1} SCU zu {2} aUEC an {3}", "Game.log sends {0} {1} SCU at {2} aUEC at {3}", "Game.log envoie {0} {1} SCU à {2} aUEC sur {3}")),
    ("gl_pick", ("Datei wählen", "Choose file", "Choisir fichier")),
    ("gl_sell", ("Verkauf", "sale", "vente")),
    ("gl_title", ("Käufe aus der Game.log · Beta", "Trades from Game.log · Beta", "Transactions Game.log · Bêta")),
    ("gl_web", ("Website ist zu, der Scan wartet dort bis zu 15 Minuten", "Website is closed, the scan waits there for up to 15 minutes", "Site fermé, le scan attend jusqu'à 15 minutes")),
    ("glog_auto", ("Auto", "Auto", "Auto")),
    ("glog_card", ("Game.log Auto Preise", "Game.log Auto Prices", "Prix auto Game.log")),
    ("glog_found", ("Erkannt · {ch}", "Detected · {ch}", "Détecté · {ch}")),
    ("glog_none", ("Star Citizen Ordner nicht gefunden", "Star Citizen folder not found", "Dossier Star Citizen introuvable")),
    ("glog_off", ("Aus", "Off", "Off")),
    ("glog_on_d", ("Liest nur abgeschlossene Käufe und Verkäufe am Terminal mit. Keine Spielernamen oder IDs.", "Reads completed terminal buys and sells only. No player names or IDs.", "Lit uniquement les achats et ventes au terminal. Aucun nom ni ID joueur.")),
    ("glog_on_t", ("Preise automatisch aus Game.log melden", "Auto update prices from Game.log", "Mettre à jour les prix via Game.log")),
    ("glog_pick", ("Ordner wählen", "Pick folder", "Choisir dossier")),
    ("glog_sent", ("Game.log: {n} Preise aktualisiert", "Game.log: {n} prices updated", "Game.log : {n} prix mis à jour")),
    ("h1", ("Öffne sccargodeck.com im Browser, geh auf Einstellungen und kopiere den 12-stelligen Code unter CargoDeck Capture.", "Open sccargodeck.com in your browser, go to Settings and copy the 12-character code under CargoDeck Capture.", "Ouvre sccargodeck.com, va dans Paramètres et copie le code à 12 caractères sous CargoDeck Capture.")),
    ("h1_t", ("Code holen", "Get your pairing code", "Récupérer le code")),
    ("h2", ("Füge den Code hier unter Einstellungen ein und drücke Starten. Der Status wird grün, CargoDeck Capture wartet im Hintergrund.", "Paste the code under Settings and press Start. Status turns green and CargoDeck Capture waits in the background.", "Colle le code dans Paramètres puis clique sur Démarrer. Le statut passe au vert et attend en arrière-plan.")),
    ("h2_t", ("Code eintragen und starten", "Paste code and start", "Coller le code et démarrer")),
    ("h3", ("Drücke am Handelsterminal Linke Strg + {0}. Ein leiser Ton bestätigt das Bild. Für weitere Waren runterscrollen und nochmal drücken oder Automatik einschalten.", "Press Left Ctrl + {0} at the trade terminal. A soft sound confirms capture. Scroll down and press again for more goods or enable Auto mode.", "Appuie sur Ctrl gauche + {0} au terminal. Un son discret confirme la capture. Fais défiler et réappuie, ou active le mode auto.")),
    ("h3_t", ("Am Terminal scannen", "Scan at the terminal", "Scanner au terminal")),
    ("h4", ("Der Scan-Check im Browser fasst alle Bilder einer Serie zusammen. Kurz prüfen, übernehmen, fertig.", "Scan Check in your browser merges every shot of a series. Quick check, apply, done.", "Scan Check dans le navigateur regroupe toutes les captures de la série. Vérifie, valide, terminé.")),
    ("h4_t", ("Auf Cargo Deck übernehmen", "Review on Cargo Deck", "Valider sur Cargo Deck")),
    ("hdr_black", ("Schwarzes Bild erkannt (Exclusive Fullscreen?). In SC auf Borderless Windowed wechseln.", "Black frame detected (Exclusive Fullscreen?). Switch SC to Borderless Windowed.", "Image noire détectée (plein écran exclusif ?). Passe SC en fenêtre sans bordure.")),
    ("hdr_norm", ("HDR-Kontrast automatisch für OCR normalisiert.", "HDR contrast auto-normalized for OCR.", "Contraste HDR normalisé automatiquement pour l'OCR.")),
    ("held", ("Bild gemacht, wird gleich gelesen ({0} warten)", "Screenshot taken, reading next ({0} waiting)", "Capture prise, lecture en attente ({0})")),
    ("help_lead", ("Liest jedes Handelsterminal direkt lokal auf deinem PC und sendet nur Text plus ein kleines Nachweisbild.", "Reads every trade terminal locally on your PC and uploads only text plus a small proof image.", "Lit chaque terminal en local sur ton PC et n'envoie que le texte plus une capture réduite.")),
    ("help_title", ("In 4 Schritten startklar", "Ready in 4 steps", "Prêt en 4 étapes")),
    ("hero_enter_code", ("Code eingeben →", "Enter code →", "Saisir le code →")),
    ("hero_need_code", ("Kopplungscode fehlt noch für den Upload zu Cargo Deck.", "Pairing code is still needed to upload prices to Cargo Deck.", "Code d'appairage requis pour envoyer sur Cargo Deck.")),
    ("hk_dup", ("Tastenkürzel schon belegt: {k}", "Shortcut already in use: {k}", "Raccourci déjà utilisé : {k}")),
    ("hk_game", ("Zusätzlich direkt im Spiel-Fenster aktiv", "Also active directly in game window", "Également actif dans la fenêtre du jeu")),
    ("hk_need_mod", ("Mit Strg/Alt oder F1 bis F12", "Use Ctrl/Alt or F1 to F12", "Avec Ctrl/Alt ou F1 à F12")),
    ("hk_none", ("Globale Tasten gehen hier nicht direkt. System-Kürzel anlegen mit", "Global hotkeys unavailable here. Create a system shortcut with", "Raccourcis globaux indisponibles ici. Crée un raccourci système avec")),
    ("hk_portal", ("System-Tastenkürzel aktiv ({k})", "System hotkeys active ({k})", "Raccourcis système actifs ({k})")),
    ("hk_portal_err", ("System-Tastenkürzel gingen nicht", "System hotkeys failed", "Échec des raccourcis système")),
    ("hk_portal_no", ("Tastenkürzel im System-Fenster abgelehnt.", "Hotkeys declined in system dialog.", "Raccourcis refusés dans la fenêtre système.")),
    ("hk_portal_unset", ("noch keine Taste gesetzt", "no key bound yet", "aucune touche définie")),
    ("hk_portal_wait", ("Tastenkürzel werden beim System angemeldet. Falls ein Fenster erscheint, dort bestätigen.", "Registering hotkeys with the system. Confirm the dialog if one appears.", "Inscription des raccourcis système. Confirme la fenêtre si elle apparaît.")),
    ("hk_saved", ("Tastenkürzel gespeichert: {k}", "Shortcut saved: {k}", "Raccourci enregistré : {k}")),
    ("hk_x11", ("Tastenkürzel aktiv", "Hotkeys active", "Raccourcis actifs")),
    ("http_err", ("Website antwortet mit Fehler {0}", "Website answers with error {0}", "Le site répond avec l'erreur {0}")),
    ("k_lock", ("Overlay sperren", "Lock overlay", "Verrouiller overlay")),
    ("k_ovl", ("Overlay an/aus", "Toggle overlay", "Afficher overlay")),
    ("k_peek", ("Hold to Peek", "Hold to Peek", "Aperçu maintenu")),
    ("k_scan", ("Scan Taste", "Scan key", "Touche de scan")),
    ("key_auto", ("Automatik an/aus", "Auto on/off", "Auto activé/désactivé")),
    ("key_lock", ("Overlay sperren", "Lock overlay", "Verrouiller overlay")),
    ("key_ovl", ("Overlay an/aus", "Toggle overlay", "Afficher overlay")),
    ("key_peek", ("Hold to Peek", "Hold to Peek", "Aperçu maintenu")),
    ("key_scan", ("Scan-Taste", "Scan key", "Touche de scan")),
    ("keys_hint", ("Unter Wayland fragt dein Desktop beim Start einmal nach der Taste. Alternativ ein System Tastenkürzel mit diesem Befehl anlegen.", "On Wayland your desktop asks once for shortcut permission on start. Alternatively create a system shortcut with this command.", "Sous Wayland, ton bureau demande une fois l'autorisation au démarrage. Sinon crée un raccourci système avec cette commande.")),
    ("keys_ovl_cmds", ("Wayland Befehle: --scan · --overlay · --overlay-lock", "Wayland commands: --scan · --overlay · --overlay-lock", "Commandes Wayland : --scan · --overlay · --overlay-lock")),
    ("keys_swapped", ("Taste nicht auf deiner Tastatur, jetzt {k} zum Scannen", "Key missing on keyboard, now using {k} to scan", "Touche absente, utilisation de {k} pour scanner")),
    ("keys_title", ("Tastenkürzel", "Shortcuts", "Raccourcis")),
    ("lang", ("Sprache", "Language", "Langue")),
    ("lang_title", ("Sprache", "Language", "Langue")),
    ("last_look", ("Im Browser auf Cargo Deck prüfen und übernehmen.", "Review and apply on Cargo Deck in your browser.", "Vérifie et valide sur Cargo Deck dans ton navigateur.")),
    ("last_none", ("Noch nichts gescannt", "Nothing scanned yet", "Aucun scan pour l'instant")),
    ("last_ok", ("{0} Preise um {1}", "{0} prices at {1}", "{0} prix à {1}")),
    ("last_title", ("Letzter Scan", "Last scan", "Dernier scan")),
    ("log", ("Verlauf", "Activity", "Journal")),
    ("log_title", ("Verlauf", "Activity", "Journal")),
    ("mod_configure", ("Anpassen →", "Configure →", "Régler →")),
    ("mod_dk_idle", ("Zweitmonitor oder Handy ohne Overlay Pixel.", "Second monitor or phone with zero overlay pixels.", "2e écran ou mobile sans pixel overlay.")),
    ("mod_open_qr", ("QR Code →", "QR code →", "QR code →")),
    ("mod_ovl_off", ("Ausgeschaltet", "Turned off", "Désactivé")),
    ("mod_setup", ("Einrichten →", "Set up →", "Configurer →")),
    ("mod_tel_idle", ("Schiff, Orbit und Gewinn live im Spiel.", "Live ship, orbit and session profit in game.", "Vaisseau, orbite et profit en direct.")),
    ("nav_deck", ("Handy & Tablet", "Phone & Tablet", "Mobile & Tablette")),
    ("nav_help", ("Anleitung", "Guide", "Guide")),
    ("nav_help_sys", ("Hilfe & Updates", "Guide & Updates", "Guide & Mises à jour")),
    ("nav_overlay", ("Ingame Overlay", "Ingame Overlay", "Overlay en jeu")),
    ("nav_overview", ("Übersicht", "Overview", "Aperçu")),
    ("nav_scan", ("Erfassen", "Capture", "Scanner")),
    ("nav_scanner", ("Verbindung & App", "Connection & App", "Connexion & App")),
    ("nav_set", ("Einstellungen", "Settings", "Paramètres")),
    ("nav_telemetry", ("Telemetrie & Sync", "Telemetry & Sync", "Télémétrie & Sync")),
    ("new_key", ("Neue Taste {0}, sofort aktiv nach Speichern", "New key {0}, click Save to apply", "Nouvelle touche {0}, enregistre pour appliquer")),
    ("news_btn", ("Was ist neu", "What's new", "Nouveautés")),
    ("news_ok", ("Verstanden", "Got it", "Compris")),
    ("news_title", ("Neu in v{0}", "What's new in v{0}", "Nouveautés v{0}")),
    ("no_shot", ("Kein Screenshot-Tool gefunden (grim, spectacle oder Portal aktivieren).", "No screenshot tool found (install grim, spectacle or enable desktop portal).", "Aucun outil de capture trouvé (installe grim, spectacle ou active le portail).")),
    ("no_term", ("Kein Terminal erkannt", "No terminal recognized", "Aucun terminal reconnu")),
    ("no_tess", ("Tesseract fehlt. Bitte install.sh ausführen.", "Tesseract missing. Please run install.sh.", "Tesseract manquant. Lance install.sh.")),
    ("notify", ("Desktop Benachrichtigungen", "Desktop notifications", "Notifications bureau")),
    ("ocr_err", ("Texterkennung Fehler ({0})", "Text recognition error ({0})", "Erreur reconnaissance ({0})")),
    ("ocr_fail", ("Texterkennung ging nicht", "Text recognition failed", "Échec de la reconnaissance")),
    ("open_site", ("Website öffnen", "Open website", "Ouvrir le site")),
    ("opt_autostart", ("Mit Windows starten", "Start with Windows", "Lancer avec Windows")),
    ("opt_notify", ("Desktop-Benachrichtigungen", "Desktop notifications", "Notifications bureau")),
    ("opt_sound", ("Leise Bestätigungstöne", "Soft confirmation sounds", "Sons de confirmation discrets")),
    ("opt_title", ("Optionen", "Options", "Options")),
    ("opt_top", ("Immer im Vordergrund", "Always on top", "Toujours au premier plan")),
    ("ov_act_deliver", ("Vor Ort · Fracht abgeben", "On site · Deliver cargo", "Sur place · Livrer le fret")),
    ("ov_act_grid_hint", ("Landen & Rampe öffnen für 3D Ladeplan", "Land & open ramp for 3D load plan", "Atterrir & ouvrir rampe pour plan 3D")),
    ("ov_act_load", ("Vor Ort · Fracht einladen", "On site · Load cargo", "Sur place · Charger le fret")),
    ("ov_active", ("Aktive Route", "Active route", "Route active")),
    ("ov_after", ("Danach", "Next", "Ensuite")),
    ("ov_alt", ("Höhe", "Altitude", "Altitude")),
    ("ov_alt_short", ("Höhe {0}", "Alt {0}", "Alt {0}")),
    ("ov_atmo", ("Atmosphäre", "Atmosphere", "Atmosphère")),
    ("ov_atmo_wait", ("Nächstes Ziel erscheint im Orbit", "Next stop appears in orbit", "Prochaine étape en orbite")),
    ("ov_autoload", ("Auto Load", "Auto Load", "Auto Load")),
    ("ov_back", ("Zurück", "Back", "Retour")),
    ("ov_beta", ("Beta", "Beta", "Bêta")),
    ("ov_bow", ("BUG ▲", "BOW ▲", "PROUE ▲")),
    ("ov_buy", ("Kauf", "Buy", "Achat")),
    ("ov_cmd_fail", ("Overlay Befehl ging nicht ({0})", "Overlay command failed ({0})", "Échec commande overlay ({0})")),
    ("ov_contract_head", ("Aktiver Auftrag", "Active contract", "Contrat actif")),
    ("ov_cruise", ("CRUISE", "CRUISE", "CRUISE")),
    ("ov_depart", ("Abflug", "Departure", "Décollage")),
    ("ov_done", ("erledigt", "done", "terminé")),
    ("ov_each", ("je {0} · zusammen {1}", "{0} each · {1} total", "{0} unité · {1} total")),
    ("ov_each_short", ("je {0}", "{0} each", "{0} unité")),
    ("ov_empty", ("Leer", "Empty", "Vide")),
    ("ov_eng_on", ("TRIEBWERKE AN", "ENGINES ON", "MOTEURS ON")),
    ("ov_esc_drag", ("ESC · Ziehen", "ESC · Drag", "ESC · Glisser")),
    ("ov_esc_head", ("FLUCHT · SCHILDE", "ESCAPE · SHIELDS", "FUITE · BOUCLIERS")),
    ("ov_excl_cap", ("Vor Bildschirmaufnahmen verbergen (WDA)", "Hide from screen capture (WDA)", "Masquer des captures écran (WDA)")),
    ("ov_finish", ("Fertig", "Done", "Terminer")),
    ("ov_free_prev", ("Frei bewegbar", "Free move", "Déplacement libre")),
    ("ov_free_short", ("Frei", "Unlocked", "Libre")),
    ("ov_grid_btn", ("2D Grid", "2D Grid", "Grille 2D")),
    ("ov_grid_btn3", ("3D Plan", "3D Plan", "Plan 3D")),
    ("ov_grid_head", ("2D SCU-Ladeplan", "2D SCU Load Plan", "Plan 2D SCU")),
    ("ov_grid_head3", ("SCU Ladeplan", "SCU Load Plan", "Plan SCU")),
    ("ov_here", ("hier", "here", "ici")),
    ("ov_hint", ("Strg+Alt+O ein und aus. Strg+Alt+→ und ← Stopp weiter oder zurück, Strg+Alt+N ab hier neu rechnen, Strg+Alt+R angepinnte Routen. Nimmt dem Spiel nie den Fokus (Borderless-Modus nutzen).", "Ctrl+Alt+O on and off. Ctrl+Alt+→ and ← next or previous stop, Ctrl+Alt+N recalculate from here, Ctrl+Alt+R pinned routes. Never takes focus from the game (use borderless mode).", "Ctrl+Alt+O afficher/masquer. Ctrl+Alt+→/← étape suivante/précédente, Ctrl+Alt+N recalculer, Ctrl+Alt+R routes épinglées. Ne vole jamais le focus (mode sans bordure).")),
    ("ov_keys", ("Klick auf Stopp zeigt Preise", "Click a stop for prices", "Cliquer sur une étape affiche les prix")),
    ("ov_keys_idle", ("Strg+Alt+R Routen, Strg+Alt+O aus", "Ctrl+Alt+R routes, Ctrl+Alt+O hide", "Ctrl+Alt+R routes, Ctrl+Alt+O masquer")),
    ("ov_keys_pick", ("Strg+Alt+↑↓ wählen, Strg+Alt+→ aufklappen, Strg+Alt+Enter starten. Mit freier Maus einfach auf eine Route klicken.", "Ctrl+Alt+↑↓ select, Ctrl+Alt+→ expand, Ctrl+Alt+Enter start. With a free mouse just click a route.", "Ctrl+Alt+↑↓ choisir, Ctrl+Alt+→ déplier, Ctrl+Alt+Entrée lancer. Ou clique directement.")),
    ("ov_lock_btn", ("Sperren", "Lock", "Verrouiller")),
    ("ov_lock_hint", ("Strg+Alt+L entsperren", "Ctrl+Alt+L unlock", "Ctrl+Alt+L déverr.")),
    ("ov_lock_off", ("Overlay entsperrt", "Overlay unlocked", "Overlay déverrouillé")),
    ("ov_lock_on", ("Overlay gesperrt (Click-Through)", "Overlay locked (click-through)", "Overlay verrouillé")),
    ("ov_locked_short", ("Gesperrt", "Locked", "Verrouillé")),
    ("ov_mining", ("Mining", "Mining", "Minage")),
    ("ov_mining_hint", ("Kompakt-Modus aktiv", "Compact mode active", "Mode compact actif")),
    ("ov_mon", ("Overlay Monitor", "Overlay monitor", "Écran overlay")),
    ("ov_mon_auto", ("Automatisch (Spiel Monitor)", "Automatic (game monitor)", "Automatique (écran du jeu)")),
    ("ov_more", ("noch {0} Stopps", "{0} more stops", "encore {0} étapes")),
    ("ov_more_done", ("{0} Stopps erledigt", "{0} stops done", "{0} étapes terminées")),
    ("ov_nav_climb", ("Steigen", "Climb", "Monter")),
    ("ov_nav_go", ("Anfliegen", "Fly to", "Cap sur")),
    ("ov_nav_goal", ("Ziel", "Goal", "Cible")),
    ("ov_nav_head", ("Flug · Navigation", "Flight · Navigation", "Vol · Navigation")),
    ("ov_nav_here_tag", ("Vor Ort", "On site", "Sur place")),
    ("ov_nav_jump", ("Sprung", "Jump", "Saut")),
    ("ov_nav_land_buy", ("Landen & einkaufen", "Land & buy cargo", "Atterrir & acheter")),
    ("ov_nav_land_deliv", ("Landen & Fracht abgeben", "Land & deliver cargo", "Atterrir & livrer")),
    ("ov_nav_land_load", ("Landen & Fracht einladen", "Land & load cargo", "Atterrir & charger")),
    ("ov_nav_land_sell", ("Landen & verkaufen", "Land & sell cargo", "Atterrir & vendre")),
    ("ov_nav_om_tip", ("Planet im Weg? Kurz über OM 1 bis 6 springen", "Planet in the way? Hop via OM 1 to 6 first", "Planète devant ? Saute via OM 1 à 6 d'abord")),
    ("ov_nav_orbit_up", ("In Orbit steigen", "Climb to orbit", "Monter en orbite")),
    ("ov_nav_then", ("danach", "next", "ensuite")),
    ("ov_nav_tun_tip", ("Wurmloch anfliegen und nach {0} springen", "Approach the wormhole and jump to {0}", "Approche le vortex et saute vers {0}")),
    ("ov_nav_tunnel", ("Jump → {0}", "Jump → {0}", "Saut → {0}")),
    ("ov_near_dest", ("Im Anflug", "Approaching", "Approche")),
    ("ov_next", ("nächstes Ziel", "next stop", "prochaine étape")),
    ("ov_nextbtn", ("Nächster Stopp", "Next stop", "Étape suivante")),
    ("ov_none", ("Keine aktive Route", "No active route", "Aucune route active")),
    ("ov_none_sub", ("Starte eine Route auf der Website oder wähle hier eine angepinnte.", "Start a route on the website or pick a pinned one here.", "Lance une route sur le site ou choisis une route épinglée ici.")),
    ("ov_nopins", ("Noch keine Route angepinnt. Pinne sie auf der Website im Routenfenster an, neben Route starten.", "No route pinned yet. Pin them on the website in the route window, next to Start route.", "Aucune route épinglée. Épingle-en une sur le site dans la fenêtre de route.")),
    ("ov_nstops", ("{0} Stopps", "{0} stops", "{0} étapes")),
    ("ov_off", ("Overlay aus", "Overlay off", "Overlay désactivé")),
    ("ov_off_s", ("AUS", "OFF", "OFF")),
    ("ov_offline", ("Keine Verbindung zu Cargo Deck, versuche es weiter", "No connection to Cargo Deck, still trying", "Pas de connexion à Cargo Deck, nouvelle tentative")),
    ("ov_oled", ("OLED-Anti-Burn-In (Dimmen + Pixel-Shift)", "OLED anti-burn-in (dim + pixel shift)", "Anti-marquage OLED (atténuation + décalage)")),
    ("ov_on", ("Overlay an", "Overlay on", "Overlay activé")),
    ("ov_on_s", ("AN", "ON", "ON")),
    ("ov_orbit_head", ("Orbit · Nächstes Ziel", "Orbit · Next stop", "Orbite · Prochaine étape")),
    ("ov_orbit_live", ("Orbit · Live-Flug", "Orbit · Live flight", "Orbite · Vol direct")),
    ("ov_peek_hint", ("F8 halten = Hold-to-Peek · Strg+Alt+O/L = An/Sperren", "Hold F8 = Peek · Ctrl+Alt+O/L = Show/Lock", "Maintenir F8 = Aperçu · Ctrl+Alt+O/L = Afficher/Verr.")),
    ("ov_pick_start", ("Diese Route starten", "Start this route", "Lancer cette route")),
    ("ov_pins", ("Angepinnte Routen", "Pinned routes", "Routes épinglées")),
    ("ov_pos_reset", ("Standard", "Reset", "Défaut")),
    ("ov_prev", ("Zurück", "Back", "Précédent")),
    ("ov_profit", ("Gewinn {0} aUEC", "Profit {0} aUEC", "Gain {0} aUEC")),
    ("ov_prox", ("PROX!", "PROX!", "PROX!")),
    ("ov_qt_align", ("Ausrichten…", "Aligning…", "Alignement…")),
    ("ov_qt_head", ("Quantum Flug", "Quantum travel", "Vol Quantum")),
    ("ov_ramp", ("RAMPE ▼", "RAMP ▼", "RAMPE ▼")),
    ("ov_replan", ("Neu rechnen", "Recalc", "Recalculer")),
    ("ov_replan_wait", ("Cargo Deck rechnet ab hier neu…", "Cargo Deck is recalculating from here…", "Cargo Deck recalcule depuis ici…")),
    ("ov_replan_web", ("Zum Neu rechnen Cargo Deck im Browser öffnen, dort wird gerechnet.", "Open Cargo Deck in your browser to recalculate, it runs there.", "Ouvre Cargo Deck dans ton navigateur pour recalculer la route.")),
    ("ov_routes", ("Routen", "Routes", "Routes")),
    ("ov_salvage", ("Salvage", "Salvage", "Récupération")),
    ("ov_sell", ("Verkauf", "Sell", "Vente")),
    ("ov_sess", ("Session", "Session", "Session")),
    ("ov_show", ("Overlay über dem Spiel zeigen", "Show overlay over the game", "Afficher l'overlay sur le jeu")),
    ("ov_showall", ("alle zeigen", "show all", "tout afficher")),
    ("ov_showless", ("weniger zeigen", "show less", "afficher moins")),
    ("ov_speed", ("Geschwindigkeit", "Speed", "Vitesse")),
    ("ov_srv_bad", ("AUFZUG-RISIKO · {0}", "ELEVATOR RISK · {0}", "RISQUE ASC. · {0}")),
    ("ov_srv_ok", ("SRV {0} FPS", "SRV {0} FPS", "SRV {0} FPS")),
    ("ov_srv_warn", ("SRV TRÄGE · {0}", "SRV SLOW · {0}", "SRV LENT · {0}")),
    ("ov_start", ("Start", "start", "départ")),
    ("ov_stop", ("Stopp {0} von {1}", "Stop {0} of {1}", "Étape {0} sur {1}")),
    ("ov_stops_n", ("{n} Stopps", "{n} stops", "{n} étapes")),
    ("ov_sys_keys", ("System Kürzel", "System keys", "Raccourcis OS")),
    ("ov_tap", ("Klick zeigt Stopps, Waren und SCU", "Click shows stops, goods and SCU", "Cliquer affiche étapes, marchandises et SCU")),
    ("ov_title", ("Overlay im Spiel · Beta", "In-game overlay · Beta", "Overlay en jeu · Bêta")),
    ("ov_tray", ("Overlay", "Overlay", "Overlay")),
    ("ov_tray_lock", ("Overlay sperren (Click-Through)", "Lock overlay (click-through)", "Verrouiller overlay")),
    ("ov_unlocked", ("UNVERRIEGELT", "UNLOCKED", "NON VERROUILLÉ")),
    ("ov_vtol", ("VTOL", "VTOL", "VTOL")),
    ("ov_zen", ("1-Zeilen-Zen-HUD (ultraminimal)", "1-line Zen HUD (ultra minimal)", "HUD Zen 1 ligne (ultra minimal)")),
    ("ov_zen_prev", ("ZEN HUD · 1 ZEILE", "ZEN HUD · 1 LINE", "ZEN HUD · 1 LIGNE")),
    ("ov_zone", ("Overlay-Position", "Overlay position", "Position overlay")),
    ("ovl_autohide", ("Auto-Hide im Menü, Laden & Kampf", "Auto-hide in menu, loading & combat", "Masquage auto menu, chargement & combat")),
    ("ovl_autohide_all", ("Auto Hide im Menü, Laden, Kampf & Alt-Tab", "Auto-hide in menu, loading, combat & Alt-Tab", "Masquage auto menu, chargement, combat & Alt-Tab")),
    ("ovl_base_card", ("Darstellung & Position", "Appearance & Position", "Affichage & Position")),
    ("ovl_btn_off", ("Overlay an", "Show overlay", "Afficher overlay")),
    ("ovl_btn_on", ("Overlay aus", "Hide overlay", "Masquer overlay")),
    ("ovl_dark", ("Obsidian", "Obsidian", "Obsidian")),
    ("ovl_ghost", ("Ghost Transparenz bei Mauskontakt (5 %)", "Ghost fade on mouse hover (5%)", "Transparence Ghost au survol (5 %)")),
    ("ovl_ghost_5", ("Ghost Transparenz bei Mauskontakt (5 %)", "Ghost fade on mouse hover (5%)", "Transparence Ghost au survol (5 %)")),
    ("ovl_hide_pw", ("Verbergen", "Hide", "Cacher")),
    ("ovl_keys_card", ("Overlay Tastenkürzel", "Overlay Shortcuts", "Raccourcis Overlay")),
    ("ovl_light", ("ROG White", "ROG White", "ROG White")),
    ("ovl_lock", ("Smart-Lock (Klicks gehen durch ins Spiel)", "Smart-Lock (click-through to game)", "Smart-Lock (clics traversants)")),
    ("ovl_lock_off", ("Sperren", "Lock", "Verrouiller")),
    ("ovl_lock_on", ("Entsperren", "Unlock", "Déverrouiller")),
    ("ovl_m_grid", ("3D Ladeplan", "3D Load Plan", "Plan 3D SCU")),
    ("ovl_m_orbit", ("Orbit", "Orbit", "Orbite")),
    ("ovl_m_qt", ("Quantum", "Quantum", "Quantum")),
    ("ovl_on", ("Ingame Overlay anzeigen", "Show ingame overlay", "Afficher l'overlay en jeu")),
    ("ovl_op", ("Deckkraft (%)", "Opacity (%)", "Opacité (%)")),
    ("ovl_op_lbl", ("Transparenz · {0} % (Deckkraft {1} %)", "Transparency · {0}% (Opacity {1}%)", "Transparence · {0} % (Opacité {1} %)")),
    ("ovl_prev_card", ("Position & Echt Vorschau", "Position & Live Test", "Position & Aperçu réel")),
    ("ovl_prev_off", ("Overlay ist ausgeschaltet", "Overlay is turned off", "Overlay désactivé")),
    ("ovl_prot_card", ("Schutz & Modi", "Protection & Modes", "Protections & Modes")),
    ("ovl_show_pw", ("Zeigen", "Show", "Voir")),
    ("ovl_test_active", ("Test Overlay aktiv", "Test overlay active", "Test overlay actif")),
    ("ovl_test_hint", ("Zeigt das echte Ingame Overlay 1:1 mit Beispieldaten direkt auf deinem Monitor.", "Shows the real 1:1 ingame overlay with sample data right on your screen.", "Affiche le vrai overlay 1:1 avec des données d'exemple sur ton écran.")),
    ("ovl_test_off", ("Test beenden", "Stop test", "Arrêter le test")),
    ("ovl_test_on", ("Echtes Overlay testen", "Test real overlay", "Tester le vrai overlay")),
    ("ovl_theme", ("Stil", "Theme", "Style")),
    ("paddle_fail", ("PaddleOCR ging nicht, nutze Tesseract", "PaddleOCR failed, using Tesseract", "Échec PaddleOCR, passage sur Tesseract")),
    ("pair_missing", ("Code fehlt", "Code missing", "Code manquant")),
    ("pair_ok", ("Gekoppelt", "Paired", "Appairé")),
    ("pair_stale", ("Code veraltet", "Code outdated", "Code expiré")),
    ("pair_stale_ovl", ("Kopplungscode veraltet · auf sccargodeck.com unter Einstellungen und CargoDeck Capture neu kopieren", "Pairing code outdated · copy new code under Settings and CargoDeck Capture on sccargodeck.com", "Code expiré · recopie le code sous Paramètres et CargoDeck Capture sur sccargodeck.com")),
    ("pg_dk_sub", ("Zweitmonitor, Handy oder iPad per QR Code steuern, ganz ohne Overlay Pixel.", "Use a 2nd monitor, phone or iPad via QR code with zero overlay pixels.", "Pilote un 2e écran, mobile ou iPad par QR code sans aucun pixel overlay.")),
    ("pg_hlp_sub", ("Updates, 4 Schritte Schnellstart, wichtige Hinweise und Datenschutz.", "Updates, 4 step quick start, tips and privacy.", "Mises à jour, démarrage rapide, astuces et confidentialité.")),
    ("pg_ov_sub", ("Scanner starten und deine Module direkt auf einen Blick schalten.", "Start the scanner and toggle your modules directly at a glance.", "Démarre le scanner et active tes modules directement.")),
    ("pg_ovl_sub", ("Position, Stil, Tasten und Schutzfunktionen für das Ingame Overlay.", "Position, style, hotkeys and protection modes for the ingame overlay.", "Position, style, raccourcis et protections de l'overlay en jeu.")),
    ("pg_sc_sub", ("Kopplungscode, Terminal Scan Taste, Automatik und allgemeine App Optionen.", "Pairing code, terminal scan hotkey, auto mode and general app options.", "Code d'appairage, touche de scan, mode auto et options générales.")),
    ("pg_tel_sub", ("Lokale Star Citizen 5.0 Live Telemetrie, Game.log und freiwilliger Website Sync.", "Local Star Citizen 5.0 live telemetry, Game.log and opt-in website sync.", "Télémétrie locale Star Citizen 5.0, Game.log et synchro volontaire.")),
    ("pin", ("Immer im Vordergrund anpinnen (Fenstergröße bleibt)", "Pin always on top (keeps window size)", "Épingler au premier plan (garde la taille)")),
    ("pin_off", ("Vordergrund-Fixierung lösen", "Unpin from top", "Détacher du premier plan")),
    ("pin_off_tip", ("Vordergrund-Fixierung lösen", "Unpin from top", "Détacher du premier plan")),
    ("pin_on_tip", ("Immer im Vordergrund anpinnen (Fenstergröße bleibt)", "Pin always on top (keeps window size)", "Épingler au premier plan (garde la taille)")),
    ("press", ("Drücken…", "Press key…", "Appuie…")),
    ("q_code", ("{0} gespeicherte Scans für diesen Code", "{0} stored scans for this code", "{0} scans enregistrés pour ce code")),
    ("q_log", ("Website nicht offen, Scan gespeichert ({0} warten)", "Website not open, scan stored ({0} waiting)", "Site fermé, scan enregistré ({0} en attente)")),
    ("q_notify", ("Scan gespeichert. Öffne Cargo Deck im Browser, dann wird er hochgeladen.", "Scan stored. Open Cargo Deck in your browser, then it gets uploaded.", "Scan enregistré. Ouvre Cargo Deck dans ton navigateur pour l'envoyer.")),
    ("q_open", ("Website öffnen", "Open website", "Ouvrir le site")),
    ("q_sent", ("{0} gespeicherte Scans hochgeladen, prüf sie auf der Website", "{0} stored scans uploaded, check them on the website", "{0} scans enregistrés envoyés, vérifie sur le site")),
    ("q_sub", ("Öffne Cargo Deck im Browser, dann werden sie automatisch hochgeladen.", "Open Cargo Deck in your browser, then they upload automatically.", "Ouvre Cargo Deck dans ton navigateur pour les envoyer automatiquement.")),
    ("q_title", ("{0} Scans warten", "{0} scans waiting", "{0} scans en attente")),
    ("q_title1", ("1 Scan wartet", "1 scan waiting", "1 scan en attente")),
    ("r_audio_d", ("Leise Töne bei offener Rampe, QT oder Server Risiko.", "Soft chimes for open ramp, QT arrival or server risk.", "Tons doux pour rampe, QT ou risque serveur.")),
    ("r_audio_t", ("Audio Co Pilot", "Audio co-pilot", "Co-pilote audio")),
    ("r_auto_d", ("Startet CargoDeck Capture minimiert beim Anmelden.", "Starts CargoDeck Capture minimized on login.", "Lance CargoDeck Capture réduit à la connexion.")),
    ("r_auto_t", ("Mit dem System starten", "Start with system", "Lancer au démarrage")),
    ("r_dk_lan_d", ("Für Handy oder iPad im selben Heimnetz per QR Code.", "Scan via QR code from phone or iPad on the same Wi-Fi.", "Accessible sur mobile ou iPad via QR sur le même Wi-Fi.")),
    ("r_dk_lan_t", ("Im WLAN freigeben", "Allow Wi-Fi / LAN access", "Autoriser sur le Wi-Fi")),
    ("r_dk_on_d", ("Lokale Web Ansicht ohne Overlay Pixel auf dem Spielschirm.", "Local web view with zero overlay pixels on your screen.", "Vue web locale sans aucun pixel sur l'écran du jeu.")),
    ("r_dk_on_t", ("Flight Deck Server starten", "Start Flight Deck server", "Démarrer le serveur")),
    ("r_not_d", ("Kurzer System Hinweis wenn Preise erkannt wurden.", "Brief desktop notice when prices are recognized.", "Notification rapide quand des prix sont détectés.")),
    ("r_not_t", ("Benachrichtigungen", "Desktop notifications", "Notifications bureau")),
    ("r_ovl_ghost_d", ("Blendet bei Mauskontakt sanft auf 5 % Deckkraft ab.", "Softly fades to 5% opacity when your mouse hovers.", "S'estompe à 5 % au passage de la souris.")),
    ("r_ovl_ghost_t", ("Ghost Transparenz", "Ghost fade", "Transparence Ghost")),
    ("r_ovl_hide_d", ("Versteckt sich im Menü, Ladebildschirm, Kampf und außerhalb des Spiels.", "Hides in menus, loading screens, combat and outside the game.", "Se masque dans les menus, chargements, combats et hors du jeu.")),
    ("r_ovl_hide_t", ("Auto Hide", "Auto-hide", "Masquage auto")),
    ("r_ovl_lck_d", ("Klicks gehen direkt durch das Overlay ins Spiel.", "Mouse clicks pass straight through to the game.", "Les clics traversent l'overlay vers le jeu.")),
    ("r_ovl_lck_t", ("Smart Lock", "Smart Lock", "Smart Lock")),
    ("r_ovl_oled_d", ("Sanftes Dimmen und Pixel Shift gegen Einbrennen.", "Gentle dimming and pixel shift against burn-in.", "Atténuation et décalage de pixels anti-marquage.")),
    ("r_ovl_oled_t", ("OLED Schutz", "OLED protection", "Protection OLED")),
    ("r_ovl_on_d", ("Route, Flugphase und 3D Ladeplan im Spiel einblenden.", "Display route, flight phase and 3D load plan in game.", "Affiche route, vol et plan 3D en jeu.")),
    ("r_ovl_on_t", ("Overlay anzeigen", "Show overlay", "Afficher l'overlay")),
    ("r_ovl_ship_d", ("Zeigt im Schiff Schilde, Waffen/Modus sowie QT und H2 Fuel direkt über der Route.", "Shows shields, weapons/mode, QT and H2 fuel above the route while seated in ship.", "Affiche boucliers, armes/mode, QT et H2 au-dessus de la route en vaisseau.")),
    ("r_ovl_ship_t", ("Schiff Status über Route", "Ship status above route", "Statut vaisseau sur la route")),
    ("r_ovl_zen_d", ("Ultraminimale einzeilige Ansicht während des Flugs.", "Ultra minimal single-line HUD during flight.", "Affichage minimaliste sur une ligne en vol.")),
    ("r_ovl_zen_t", ("1 Zeilen Zen HUD", "1-line Zen HUD", "HUD Zen 1 ligne")),
    ("r_snd_d", ("Leiser Ton nach jedem erkannten Terminal Scan.", "Soft sound after each recognized terminal scan.", "Son discret après chaque scan réussi.")),
    ("r_snd_t", ("Bestätigungstöne", "Confirmation sounds", "Sons de confirmation")),
    ("r_tel_on_d", ("Liest lokal offizielle SC 5.0 Daten über 127.0.0.1:2942.", "Reads official SC 5.0 data locally via 127.0.0.1:2942.", "Lit les données SC 5.0 en local via 127.0.0.1:2942.")),
    ("r_tel_on_t", ("Live Telemetrie aktivieren", "Enable live telemetry", "Activer la télémétrie")),
    ("r_top_d", ("Hält das Fenster über anderen Programmen sichtbar.", "Keeps this window above other applications.", "Garde cette fenêtre au-dessus des autres.")),
    ("r_top_t", ("Immer im Vordergrund", "Always on top", "Toujours au-dessus")),
    ("rate_wait", ("Zu viele Anfragen, warte 60 Sekunden vor dem nächsten Upload", "Too many requests, waiting 60 seconds before next upload", "Trop de requêtes, pause de 60 secondes avant le prochain envoi")),
    ("reading", ("Lese Terminal…", "Reading terminal…", "Lecture du terminal…")),
    ("ready", ("Bereit", "Ready", "Prêt")),
    ("record", ("Taste setzen", "Set key", "Définir")),
    ("rows_notify", ("{0} Preise erkannt{1}, schau auf die Website", "{0} prices recognized{1}, check the website", "{0} prix reconnus{1}, vérifie sur le site")),
    ("rows_ok", ("{0} Preise erkannt{1}", "{0} prices recognized{1}", "{0} prix reconnus{1}")),
    ("rows_state", ("Letzter Scan {0}, {1} Preise", "Last scan {0}, {1} prices", "Dernier scan {0}, {1} prix")),
    ("run_auto", ("Läuft automatisch", "Running automatically", "En cours (auto)")),
    ("run_auto_sub", ("Alle {0} Sekunden, nur wenn ein Terminal sichtbar ist.", "Every {0} seconds, only when a terminal is visible.", "Toutes les {0} s, uniquement devant un terminal.")),
    ("run_hot", ("Läuft", "Running", "En cours")),
    ("run_hot_sub", ("Linke Strg + {0} am Terminal im Spiel drücken.", "Press Left Ctrl + {0} at the terminal in game.", "Appuie sur Ctrl gauche + {0} devant un terminal en jeu.")),
    ("running_hot", ("Läuft", "Running", "En cours")),
    ("same_key", ("Scan-Taste und Automatik-Taste dürfen nicht gleich sein.", "Scan key and Auto key cannot be the same.", "Les touches Scan et Auto doivent être différentes.")),
    ("save_fail", ("Speichern ging nicht ({0})", "Saving failed ({0})", "Échec de l'enregistrement ({0})")),
    ("save_restart", ("Speichern und neu starten", "Save and restart", "Enregistrer et redémarrer")),
    ("saved", ("Gespeichert", "Saved", "Enregistré")),
    ("saved_restart", ("Gespeichert, starte neu", "Saved, restarting", "Enregistré, redémarrage")),
    ("scan_card", ("Terminal Scan & Texterkennung", "Terminal Scan & OCR", "Scan Terminal & OCR")),
    ("scan_now", ("Jetzt scannen", "Scan now", "Scanner maintenant")),
    ("scan_short", ("Scannen", "Scan", "Scanner")),
    ("scr_all", ("Alle Bildschirme", "All displays", "Tous les écrans")),
    ("scr_auto", ("Automatisch (mit Spiel)", "Automatic (game display)", "Automatique (écran du jeu)")),
    ("screen", ("Bildschirm", "Display", "Écran")),
    ("sec_modules", ("MODULE", "MODULES", "MODULES")),
    ("sec_start", ("START", "START", "DÉPART")),
    ("sec_system", ("SYSTEM", "SYSTEM", "SYSTÈME")),
    ("seconds", ("Sek.", "sec", "s")),
    ("send_fail", ("Senden fehlgeschlagen ({0})", "Sending failed ({0})", "Échec de l'envoi ({0})")),
    ("send_fail_n", ("Senden fehlgeschlagen, ist die Adresse richtig?", "Sending failed, is the address correct?", "Échec de l'envoi, l'adresse est-elle correcte\u{00A0}?")),
    ("sending", ("Wird gesendet…", "Sending…", "Envoi…")),
    ("sent_look", ("{n} Preise erkannt{st}, schau auf die Seite", "{n} prices recognized{st}, check the website", "{n} prix reconnus{st}, vérifie sur le site")),
    ("sent_ok", ("{n} Preise erkannt{st}", "{n} prices recognized{st}", "{n} prix reconnus{st}")),
    ("shot", ("Aufnahme und Bildschirm", "Capture and display", "Capture et écran")),
    ("shot_ok", ("Screenshot mit {m}, {w} × {h} Pixel", "Screenshot via {m}, {w} × {h} px", "Capture via {m}, {w} × {h} px")),
    ("shot_saved", ("Zum Prüfen gespeichert in {p}", "Saved for checking at {p}", "Enregistré pour test dans {p}")),
    ("site", ("Website Adresse", "Website address", "Adresse du site")),
    ("sounds", ("Leise Bestätigungstöne", "Soft confirmation sounds", "Sons de confirmation discrets")),
    ("start", ("Starten", "Start", "Démarrer")),
    ("started", ("Gestartet, Linke Strg + {0} scannt", "Started, Left Ctrl + {0} scans", "Démarré, Ctrl gauche + {0} scanne")),
    ("stat1_l", ("Keine Bild-Ablage", "No saved shots", "Sans stockage")),
    ("stat1_v", ("100 % lokal", "100% local", "100 % local")),
    ("stat2_l", ("Stanton, Pyro, Nyx", "Stanton, Pyro, Nyx", "Stanton, Pyro, Nyx")),
    ("stat2_v", ("PaddleOCR", "PaddleOCR", "PaddleOCR")),
    ("stat3_l", ("Scrollen kombiniert", "Scroll combines", "Défilement combiné")),
    ("stat3_v", ("4 Min Serie", "4 min batch", "Lot 4 min")),
    ("stop", ("Stoppen", "Stop", "Arrêter")),
    ("stopped", ("Bereit", "Ready", "Prêt")),
    ("stopped_log", ("Gestoppt", "Stopped", "Arrêté")),
    ("stopped_sub", ("Drücke auf Starten, dann wartet CargoDeck Capture auf deine Taste.", "Press Start, then CargoDeck Capture waits for your hotkey.", "Clique sur Démarrer pour attendre ta touche de scan.")),
    ("sub_hot", ("Drücke {k} am Handelsterminal im Spiel.", "Press {k} at the trade terminal in game.", "Appuie sur {k} devant un terminal en jeu.")),
    ("sub_stopped", ("Drücke auf Starten, dann wartet CargoDeck Capture auf deine Taste.", "Press Start, then CargoDeck Capture waits for your hotkey.", "Clique sur Démarrer pour attendre ta touche de scan.")),
    ("subtitle", ("Capture", "Capture", "Capture")),
    ("sync_autostep", ("Auto-Stopp bei Landung am Ziel", "Auto-advance stop on landing", "Étape auto à l'atterrissage")),
    ("sync_budget", ("Kontostand als Budget (Standard: Aus)", "Sync wallet as budget (Default: Off)", "Solde comme budget (Défaut : Off)")),
    ("sync_budget_hint", ("Kontostand wird nie gespeichert und nie im OBS Stream-Overlay gezeigt.", "Wallet is never saved to disk and never exposed in OBS stream overlays.", "Le solde n'est jamais enregistré ni exposé dans l'overlay OBS.")),
    ("sync_card", ("Website & OBS Co-Pilot Sync (Opt-In)", "Website & OBS Co-Pilot Sync (Opt-In)", "Synchro Site & OBS Co-Pilot (Opt-In)")),
    ("sync_contract", ("Getrackter Hauling-Auftrag", "Tracked hauling contract", "Contrat de fret suivi")),
    ("sync_loc", ("Standort, System & Orbit-Phase", "Location, system & orbit phase", "Lieu, système et phase orbitale")),
    ("sync_session", ("Session-Gewinn (aUEC)", "Session profit (aUEC)", "Profit de session (aUEC)")),
    ("sync_ship", ("Aktives Schiff synchronisieren", "Sync active ship", "Synchroniser le vaisseau actif")),
    ("tel_autostep_log", ("Ankunft erkannt ({0}), nächster Routen-Stopp aktiv", "Arrival detected ({0}), advanced to next stop", "Arrivée détectée ({0}), étape suivante activée")),
    ("tel_card", ("Star Citizen 5.0 Live-Telemetrie", "Star Citizen 5.0 Live Telemetry", "Télémétrie Star Citizen 5.0")),
    ("tel_on", ("Live-Telemetrie aktivieren (127.0.0.1:2942)", "Enable live telemetry (127.0.0.1:2942)", "Activer la télémétrie (127.0.0.1:2942)")),
    ("tel_pass", ("Telemetrie-Passphrase (SC Einstellungen)", "Telemetry passphrase (SC Settings)", "Phrase secrète (paramètres SC)")),
    ("tel_pass_ph", ("Passphrase aus Star Citizen 5.0 einfügen", "Paste Star Citizen 5.0 passphrase", "Colle la phrase secrète Star Citizen 5.0")),
    ("tel_privacy_hint", ("Passphrase, Menü, Kampf und Maus bleiben 100 % lokal auf deinem PC.", "Passphrase, menu, combat and mouse stay 100% local on your PC.", "Phrase secrète, menu, combat et souris restent 100 % locaux.")),
    ("tel_st_auth", ("Passphrase?", "Passphrase?", "Phrase?")),
    ("tel_st_live", ("Live 20 Hz", "Live 20 Hz", "Live 20 Hz")),
    ("tel_st_need", ("Passphrase", "Passphrase", "Phrase")),
    ("tel_st_off", ("Aus", "Off", "Arrêt")),
    ("tel_st_wait", ("Wartet", "Waiting", "Attente")),
    ("tel_unit", ("Einheit", "Unit", "Unité")),
    ("testshot", ("Screenshot testen", "Test screenshot", "Tester capture")),
    ("theme_to_dark", ("Auf Obsidian Dark (Dunkel) wechseln", "Switch to Obsidian Dark (Dark)", "Passer en Obsidian Dark (Sombre)")),
    ("theme_to_light", ("Auf ROG White (Hell) wechseln", "Switch to ROG White (Light)", "Passer en ROG White (Clair)")),
    ("tile_deck", ("Handy & Tablet", "Phone & Tablet", "Mobile & Tablette")),
    ("tile_deck_lan", ("WLAN QR aktiv", "Wi-Fi QR active", "QR Wi-Fi actif")),
    ("tile_deck_local", ("Nur dieser PC", "This PC only", "Ce PC seul.")),
    ("tile_deck_off", ("QR Server aus", "QR server off", "Serveur QR off")),
    ("tile_off", ("Aus", "Off", "Arrêt")),
    ("tile_on", ("An", "On", "Actif")),
    ("tile_ovl", ("Ingame Overlay", "Ingame Overlay", "Overlay en jeu")),
    ("tile_ovl_free", ("An · Frei", "On · Free", "Actif · Libre")),
    ("tile_ovl_locked", ("An · Gesperrt", "On · Locked", "Actif · Verr.")),
    ("tile_tel", ("Telemetrie SC 5.0", "Telemetry SC 5.0", "Télémétrie SC 5.0")),
    ("tip1", ("Fixiert das große Fenster im Vordergrund. Der Kompakt Knopf direkt daneben verkleinert es optional zur Mini Karte.", "Keeps the full window fixed on top. The compact icon right next to it optionally shrinks it to a mini card.", "Garde la fenêtre complète au premier plan. Le bouton compact juste à côté réduit en mini carte si tu veux.")),
    ("tip1_k", ("Anpinnen (Nadel)", "Pin (pushpin)", "Épingle")),
    ("tip2", ("Auf der Website einmal „Ich bin hier“ setzen, dann erkennt der Scan Check deine Station ohne Nachfragen.", "Click “I'm here” on your station on the website so Scan Check matches your station immediately.", "Indique « Je suis ici » sur ta station sur le site pour une reconnaissance immédiate.")),
    ("tip2_k", ("Station sofort klar", "Instant station match", "Station détectée")),
    ("tip3", ("Falls dein Desktop keine Portal Tasten zeigt, in den Systemeinstellungen ein Kürzel mit cargodeck-scanner --scan anlegen.", "If your desktop does not show portal shortcuts, bind cargodeck-scanner --scan in system keyboard settings.", "Si ton bureau n'affiche pas le portail, lie cargodeck-scanner --scan dans les raccourcis système.")),
    ("tip3_k", ("Wayland Fallback", "Wayland fallback", "Secours Wayland")),
    ("tip4", ("Der Bildschirm mit dem Terminal wird automatisch gewählt. Unter Einstellungen kannst du auch fest einen Bildschirm wählen.", "The display showing the terminal is picked automatically, or choose a fixed display under Settings.", "L'écran du terminal est choisi automatiquement, ou fixe un écran précis dans Paramètres.")),
    ("tip4_k", ("Multi Monitor", "Multi monitor", "Multi écrans")),
    ("tips_title", ("Wichtige Hinweise", "Good to know", "Bon à savoir")),
    ("title", ("SC CargoDeck Capture", "SC CargoDeck Capture", "SC CargoDeck Capture")),
    ("topmost", ("Immer im Vordergrund", "Always on top", "Toujours au premier plan")),
    ("topmost_wayland_note", ("Fixiert im Vordergrund. Falls dein Wayland-Desktop das blockiert, in den Fensterregeln „Immer im Vordergrund“ aktivieren.", "Pinned on top. If your Wayland desktop blocks programmatic pinning, enable Keep Above in window rules.", "Épinglé au premier plan. Si ton bureau Wayland le bloque, active « Toujours au-dessus » dans les règles de fenêtre.")),
    ("tray_compact", ("Kompakt-Modus", "Compact mode", "Mode compact")),
    ("tray_lock", ("Overlay sperren (Click Through)", "Lock overlay (click-through)", "Verrouiller overlay")),
    ("tray_open", ("Öffnen", "Open", "Ouvrir")),
    ("tray_ovl", ("Ingame Overlay", "Ingame Overlay", "Overlay en jeu")),
    ("tray_pin", ("Immer im Vordergrund", "Always on top", "Toujours au premier plan")),
    ("tray_quit", ("Beenden", "Quit", "Quitter")),
    ("unpin", ("Zurück zum großen Fenster", "Back to full window", "Revenir à la fenêtre complète")),
    ("unreach", ("Website nicht erreichbar, Adresse prüfen", "Website not reachable, check the address", "Site inaccessible, vérifie l'adresse")),
    ("upd_avail", ("Update verfügbar · v{0}", "Update available · v{0}", "Mise à jour · v{0}")),
    ("upd_badge_new", ("v{0} neu", "v{0} new", "v{0} dispo")),
    ("upd_btn", ("Jetzt updaten", "Update now", "Mettre à jour")),
    ("upd_check", ("Nach Updates suchen", "Check for updates", "Vérifier les mises à jour")),
    ("upd_checking", ("Prüfe…", "Checking…", "Vérification…")),
    ("upd_cleaned", ("{0} alte Versionen automatisch entfernt", "{0} old versions removed automatically", "{0} anciennes versions supprimées automatiquement")),
    ("upd_cleaned1", ("1 alte Version automatisch entfernt", "1 old version removed automatically", "1 ancienne version supprimée automatiquement")),
    ("upd_current", ("Aktuell", "Up to date", "À jour")),
    ("upd_dl", ("Lade v{0}… {1}%", "Downloading v{0}… {1}%", "Téléchargement v{0}… {1}%")),
    ("upd_done", ("Update auf v{0} installiert, starte neu…", "Updated to v{0}, restarting…", "Mis à jour vers v{0}, redémarrage…")),
    ("upd_err", ("Update-Prüfung fehlgeschlagen.", "Could not check for updates.", "Impossible de vérifier les mises à jour.")),
    ("upd_fail", ("Update fehlgeschlagen ({0})", "Update failed ({0})", "Échec de la mise à jour ({0})")),
    ("upd_inst", ("Alte Version entfernen & installieren…", "Removing old version & installing…", "Nettoyage et installation…")),
    ("upd_none", ("Du nutzt bereits die neueste Version (v{0}).", "You are already on the latest version (v{0}).", "Tu utilises déjà la dernière version (v{0}).")),
    ("upd_store", ("Updates laufen über den Microsoft Store.", "Updates arrive via the Microsoft Store.", "Les mises à jour passent par le Microsoft Store.")),
    ("upd_title", ("Version & Updates", "Version & Updates", "Version et mises à jour")),
    ("url", ("Website-Adresse", "Website address", "Adresse du site")),
    ("zone_bot_right", ("Unten-Rechts", "Bottom-Right", "Bas-Droite")),
    ("zone_custom", ("Frei verschoben", "Custom position", "Position libre")),
    ("zone_mid_left", ("Mitte-Links", "Mid-Left", "Milieu-Gauche")),
    ("zone_mid_right", ("Mitte-Rechts (SC 5.0 Safe)", "Mid-Right (SC 5.0 safe)", "Milieu-Droite (sûr SC 5.0)")),
    ("zone_top_left", ("Oben-Links", "Top-Left", "Haut-Gauche")),
    ("zone_uw_left", ("Ultrawide Links", "Ultrawide Left", "Ultrawide Gauche")),
    ("zone_uw_right", ("Ultrawide Rechts", "Ultrawide Right", "Ultrawide Droite")),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_and_has_core_keys() {
        for w in TABLE.windows(2) {
            assert!(w[0].0 < w[1].0, "i18n table not strictly sorted at {}", w[0].0);
        }
        assert!(TABLE.len() >= 370);
        assert!(!t(Lang::De, "nav_overview").is_empty());
        assert!(!t(Lang::En, "nav_overview").is_empty());
        assert!(!t(Lang::Fr, "nav_overview").is_empty());
        assert!(is_last_none(t(Lang::De, "last_none")));
    }

    #[test]
    fn audit_i18n_polish_and_tip_alignment() {
        assert_eq!(t(Lang::De, "ov_mon"), "Overlay Monitor");
        assert_eq!(t(Lang::En, "ov_mon"), "Overlay monitor");
        assert_eq!(t(Lang::Fr, "ov_mon"), "Écran overlay");

        assert_eq!(t(Lang::De, "ov_mon_auto"), "Automatisch (Spiel Monitor)");
        assert_eq!(t(Lang::En, "ov_mon_auto"), "Automatic (game monitor)");
        assert_eq!(t(Lang::Fr, "ov_mon_auto"), "Automatique (écran du jeu)");

        assert_eq!(t(Lang::De, "ov_qt_head"), "Quantum Flug");

        // Page 4 Wayland CLI hint must explain Wayland shortcut binding, not field clicking
        assert!(t(Lang::De, "keys_hint").contains("Wayland"));
        assert!(t(Lang::En, "keys_hint").contains("Wayland"));
        assert!(t(Lang::Fr, "keys_hint").contains("Wayland"));

        // Page 5 tips: each title must match its corresponding body 1:1
        assert!(t(Lang::De, "tip1").contains("Vordergrund"));
        assert!(t(Lang::De, "tip2").contains("Ich bin hier"));
        assert!(t(Lang::De, "tip3").contains("cargodeck-scanner --scan"));
        assert!(t(Lang::De, "tip4").contains("Bildschirm"));
        assert!(!t(Lang::De, "tip3_k").contains('-'));
        assert!(!t(Lang::De, "tip4_k").contains('-'));

        // rows_ok / rows_notify must not insert double/trailing spaces around optional station suffix
        for lang in [Lang::De, Lang::En, Lang::Fr] {
            let no_st = tf(lang, "rows_ok", &["5", ""]);
            assert!(!no_st.ends_with(' '), "trailing space in rows_ok ({lang:?}): {no_st:?}");
            let with_st = tf(lang, "rows_ok", &["5", " · Area18"]);
            assert!(!with_st.contains("  "), "double space in rows_ok ({lang:?}): {with_st:?}");

            let n_no_st = tf(lang, "rows_notify", &["5", ""]);
            assert!(!n_no_st.contains(" ,"), "space before comma in rows_notify ({lang:?}): {n_no_st:?}");
            let n_with_st = tf(lang, "rows_notify", &["5", " · Area18"]);
            assert!(!n_with_st.contains("  "), "double space in rows_notify ({lang:?}): {n_with_st:?}");
        }
        assert_eq!(
            t(Lang::Fr, "send_fail_n"),
            "Échec de l'envoi, l'adresse est-elle correcte\u{00A0}?"
        );
        assert!(!t(Lang::Fr, "send_fail_n").contains("u00A0"));

        assert_eq!(t(Lang::De, "sending"), "Wird gesendet…");
        assert_eq!(t(Lang::En, "sending"), "Sending…");
        assert_eq!(t(Lang::Fr, "sending"), "Envoi…");

        assert_eq!(t(Lang::De, "ovl_test_active"), "Test Overlay aktiv");
        assert_eq!(t(Lang::En, "ovl_test_active"), "Test overlay active");
        assert_eq!(t(Lang::Fr, "ovl_test_active"), "Test overlay actif");
        assert!(!t(Lang::De, "ovl_test_active").contains('-'));

        assert_eq!(t(Lang::De, "copy_diag"), "Diagnose kopieren");
        assert_eq!(t(Lang::En, "copy_diag"), "Copy diagnostics");
        assert_eq!(t(Lang::Fr, "copy_diag"), "Copier le diagnostic");
        assert_eq!(t(Lang::De, "diag_copied"), "Diagnose kopiert");
        assert_eq!(t(Lang::En, "diag_copied"), "Diagnostics copied");
        assert_eq!(t(Lang::Fr, "diag_copied"), "Diagnostic copié");
    }
}

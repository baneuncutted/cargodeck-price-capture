using System.Text.Json;
using System.Text.RegularExpressions;
using Microsoft.Win32;

namespace CargoDeckScanner;

class ShipLocEntry
{
    public string Ship { get; set; } = "";
    public string Loc { get; set; } = "";
    public string Sys { get; set; } = "";
    public int Scu { get; set; }
    public string Time { get; set; } = "";
}

class Config
{
    public string Url { get; set; } = "https://sccargodeck.com";
    public string Code { get; set; } = "";
    public string Mode { get; set; } = "hotkey";   // hotkey oder auto
    public int Interval { get; set; } = 5;
    public string ScanKey { get; set; } = "ö";
    public string AutoKey { get; set; } = "ä";
    public int ScanVk { get; set; }
    public int AutoVk { get; set; }
    public bool Sounds { get; set; } = true;
    public bool Notify { get; set; } = true;
    public bool Autostart { get; set; } = false;
    public bool StartMinimized { get; set; } = false;
    public string Lang { get; set; } = "";          // de, en oder fr, leer = wie Windows
    public string AppTheme { get; set; } = "dark";  // dark (Obsidian Dark) oder light (ROG White)
    public bool Pinned { get; set; } = false;       // Legacy-Spiegel für TopMost
    public bool TopMost { get; set; } = false;      // Nadel: Fenster bleibt in voller Größe immer im Vordergrund
    public bool Compact { get; set; } = false;      // Optionaler Kompakt-Modus (kleine schwebende Karte)
    public int PinX { get; set; } = int.MinValue;
    public int PinY { get; set; } = int.MinValue;
    public bool Overlay { get; set; } = false;      // In-Game Flight-Deck Overlay
    public bool OvlLocked { get; set; } = true;     // Smart-Lock (Click-Through via WS_EX_TRANSPARENT)
    public string OvlTheme { get; set; } = "dark";  // dark (Obsidian) oder light (ROG White)
    public int OvlOpacity { get; set; } = 60;       // 30..98 % Deckkraft (Standard 60 % = 40 % Transparenz)
    public int OvlOpacityV { get; set; } = 2;
    public bool OvlShipBar { get; set; } = true;    // Schiff Statusleiste über der Route (Schilde, Waffen, QT, H2)
    public bool OvlGhost { get; set; } = true;      // 5 % Transparenz bei Mauskontakt im Sperrmodus
    public bool OvlAutoHide { get; set; } = true;   // 100 % lokal ausblenden in Menü, Laden, Kampf & Alt-Tab
    public int OvlX { get; set; } = int.MinValue;
    public int OvlY { get; set; } = int.MinValue;
    public string OvlZone { get; set; } = "mid_right";
    public int OvlZoneV { get; set; } = 2;
    public string OvlMonitor { get; set; } = "auto";
    public bool OvlZen { get; set; } = false;
    public bool OvlOled { get; set; } = false;
    public bool OvlExcludeCapture { get; set; } = true;
    public int OvlKeyVk { get; set; } = (int)Keys.O;     // Strg+Alt+<Taste> Overlay an/aus
    public int LockKeyVk { get; set; } = (int)Keys.L;    // Strg+Alt+<Taste> Overlay sperren
    public int OvlPeekVk { get; set; } = (int)Keys.F8;   // Hold-to-Peek Taste
    public bool AudioCopilot { get; set; } = true;
    public bool DeckOn { get; set; } = false;
    public bool DeckLan { get; set; } = false;
    public int DeckPort { get; set; } = 29430;
    public List<ShipLocEntry> ShipLocs { get; set; } = new();
    public bool TelOn { get; set; } = false;        // Star Citizen 5.0 Live-Telemetrie (127.0.0.1:2942)
    public string TelPass { get; set; } = "";       // bleibt lokal, wird nie an Server gesendet
    public string TelAddr { get; set; } = "127.0.0.1:2942";
    public string TelSpeedUnit { get; set; } = "kmh";
    public bool TelSyncShip { get; set; } = true;
    public bool TelSyncLoc { get; set; } = true;
    public bool TelSyncSession { get; set; } = true;
    public bool TelSyncContract { get; set; } = true;
    public bool TelSyncBudget { get; set; } = false; // Opt-In, Standard AUS
    public bool TelAutoStep { get; set; } = true;
    public bool GameLog { get; set; } = false;      // Käufe aus der Game.log übernehmen (Beta, aus bis man es einschaltet)
    public string GameLogPath { get; set; } = "";   // leer heißt automatisch suchen
    public string LastSeenVersion { get; set; } = "";
    public Dictionary<string, List<string>> PendingNotes { get; set; } = new();
    public static bool ConfigExisted { get; private set; }

    public static bool HasPos(int x, int y) => x != int.MinValue && y != int.MinValue && !(x == -1 && y == -1);

    [System.Runtime.InteropServices.DllImport("kernel32.dll")] static extern ushort GetUserDefaultUILanguage();
    public static string SystemLang()
    {
        try
        {
            int lang = GetUserDefaultUILanguage() & 0x3FF;
            return lang == 0x07 ? "de" : lang == 0x0C ? "fr" : "en";
        }
        catch { return "de"; }
    }

    public static string DataDir => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "CargoDeck");
    static string Dir => DataDir;
    static string FilePath => Path.Combine(Dir, "scanner.json");
    static readonly Regex CleanCodeRe = new("[^A-Z2-9]", RegexOptions.Compiled);
    static readonly JsonSerializerOptions Opt = new() { WriteIndented = true };
    static readonly object SaveLock = new();

    static void NormalizeKeys(Config c)
    {
        if (string.IsNullOrWhiteSpace(c.ScanKey)) c.ScanKey = "ö";
        if (string.IsNullOrWhiteSpace(c.AutoKey)) c.AutoKey = "ä";
        if (c.ScanVk <= 0) c.ScanVk = KeyNames.FromChar(c.ScanKey);
        if (c.ScanVk <= 0) { c.ScanVk = (int)Keys.F9; c.ScanKey = KeyNames.Name(c.ScanVk); }
        if (c.AutoVk <= 0) c.AutoVk = KeyNames.FromChar(c.AutoKey);
        if (c.AutoVk <= 0) { c.AutoVk = (int)Keys.F10; c.AutoKey = KeyNames.Name(c.AutoVk); }
        if (c.ScanVk == c.AutoVk)
        {
            c.AutoVk = c.ScanVk == (int)Keys.F10 ? (int)Keys.F11 : (int)Keys.F10;
            c.AutoKey = KeyNames.Name(c.AutoVk);
        }
    }

    public static Config Load()
    {
        try
        {
            if (File.Exists(FilePath))
            {
                ConfigExisted = true;
                var raw = File.ReadAllText(FilePath);
                var c = JsonSerializer.Deserialize<Config>(raw) ?? new Config();
                c.Url = (c.Url ?? "").Trim().TrimEnd('/');
                if (c.Url.StartsWith("http://", StringComparison.OrdinalIgnoreCase) && Uri.TryCreate(c.Url, UriKind.Absolute, out var cu))
                {
                    var ch = (cu.Host ?? "").ToLowerInvariant();
                    if (ch != "127.0.0.1" && ch != "localhost" && ch != "::1")
                        c.Url = "https://" + c.Url[7..];
                }
                if (string.IsNullOrWhiteSpace(c.Url)
                    || c.Url.Equals("https://cargodeck.onrender.com", StringComparison.OrdinalIgnoreCase)
                    || c.Url.Equals("https://www.sccargodeck.com", StringComparison.OrdinalIgnoreCase))
                    c.Url = "https://sccargodeck.com";
                if (!c.Url.StartsWith("https://", StringComparison.OrdinalIgnoreCase) && !c.Url.StartsWith("http://", StringComparison.OrdinalIgnoreCase))
                    c.Url = "https://sccargodeck.com";
                c.Code = CleanCodeRe.Replace((c.Code ?? "").ToUpperInvariant(), "");
                if (c.Code.Length > 12) c.Code = c.Code[..12];
                c.Interval = Math.Clamp(c.Interval, 3, 60);
                // Migration: neuer Standard 40 % Transparenz (60 % Deckkraft) statt altem 92 % Standard
                if (!raw.Contains("\"OvlOpacityV\"", StringComparison.OrdinalIgnoreCase) || c.OvlOpacityV < 2)
                {
                    if (c.OvlOpacity == 92) c.OvlOpacity = 60;
                    c.OvlOpacityV = 2;
                }
                c.OvlOpacity = Math.Clamp(c.OvlOpacity, 30, 98);
                if (!raw.Contains("\"OvlZoneV\"", StringComparison.OrdinalIgnoreCase) || c.OvlZoneV < 2)
                {
                    if (c.OvlZone == "top_left") c.OvlZone = "mid_right";
                    c.OvlZoneV = 2;
                }
                if (c.AppTheme != "light") c.AppTheme = "dark";
                if (c.OvlTheme != "light") c.OvlTheme = "dark";
                if (c.TelSpeedUnit != "ms") c.TelSpeedUnit = "kmh";
                if (string.IsNullOrWhiteSpace(c.OvlZone)) c.OvlZone = "mid_right";
                if (string.IsNullOrWhiteSpace(c.OvlMonitor)) c.OvlMonitor = "auto";
                if (c.OvlKeyVk <= 0) c.OvlKeyVk = (int)Keys.O;
                if (c.LockKeyVk <= 0) c.LockKeyVk = (int)Keys.L;
                if (c.OvlPeekVk <= 0) c.OvlPeekVk = (int)Keys.F8;
                var reserved = new HashSet<int> { 0x52, 0x4E, 0x25, 0x26, 0x27, 0x28, 0x0D };
                if (reserved.Contains(c.OvlKeyVk)) c.OvlKeyVk = (int)Keys.O;
                if (reserved.Contains(c.LockKeyVk) || c.LockKeyVk == c.OvlKeyVk) c.LockKeyVk = c.OvlKeyVk == (int)Keys.L ? (int)Keys.K : (int)Keys.L;
                if (c.OvlPeekVk == c.OvlKeyVk || c.OvlPeekVk == c.LockKeyVk) c.OvlPeekVk = (int)Keys.F8;
                c.DeckPort = Math.Clamp(c.DeckPort <= 0 ? 29430 : c.DeckPort, 1024, 65535);
                c.ShipLocs ??= new();
                c.PendingNotes ??= new();
                if (c.Lang != "de" && c.Lang != "en" && c.Lang != "fr") c.Lang = SystemLang();
                // Migration: früher schrumpfte Pinned automatisch. Jetzt hält die Nadel (TopMost) die volle Größe, Compact ist optional.
                if (c.Pinned && !c.TopMost && !raw.Contains("\"Compact\"", StringComparison.OrdinalIgnoreCase))
                    c.TopMost = true;
                // Migration v1.12 -> v1.13: Overlay war früher Standard true (hinter Beta-Gate), jetzt opt-in
                if (!raw.Contains("\"OvlLocked\"", StringComparison.OrdinalIgnoreCase))
                    c.Overlay = false;
                NormalizeKeys(c);
                _lastAutostart = c.Autostart;
                return c;
            }
        }
        catch
        {
            try { if (File.Exists(FilePath)) File.Copy(FilePath, FilePath + ".bak", true); } catch { }
        }
        var n = new Config { Lang = SystemLang() };
        NormalizeKeys(n);
        _lastAutostart = n.Autostart;
        return n;
    }

    static bool? _lastAutostart;

    public void Save()
    {
        try
        {
            lock (SaveLock)
            {
                Directory.CreateDirectory(Dir);
                var tmp = FilePath + ".tmp";
                File.WriteAllText(tmp, JsonSerializer.Serialize(this, Opt));
                File.Move(tmp, FilePath, true);
            }
            if (_lastAutostart != Autostart)
            {
                _lastAutostart = Autostart;
                SetAutostart(Autostart);
            }
        }
        catch { }
    }

    static void SetAutostart(bool on)
    {
        if (Packaged.IsPackaged) { Packaged.SetStartup(on); return; }
        try
        {
            using var k = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", true);
            if (k == null) return;
            if (on) k.SetValue("CargoDeckScanner", $"\"{Environment.ProcessPath}\" --tray");
            else if (k.GetValue("CargoDeckScanner") != null) k.DeleteValue("CargoDeckScanner");
        }
        catch { }
    }
}

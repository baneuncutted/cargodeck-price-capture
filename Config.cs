using System.Text.Json;
using Microsoft.Win32;

namespace CargoDeckScanner;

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
    public bool Pinned { get; set; } = false;       // Legacy-Spiegel für TopMost
    public bool TopMost { get; set; } = false;      // Nadel: Fenster bleibt in voller Größe immer im Vordergrund
    public bool Compact { get; set; } = false;      // Optionaler Kompakt-Modus (kleine schwebende Karte)
    public int PinX { get; set; } = int.MinValue;
    public int PinY { get; set; } = int.MinValue;
    public bool Overlay { get; set; } = true;       // Overlay über dem Spiel (Beta)
    public int OvlX { get; set; } = int.MinValue;
    public int OvlY { get; set; } = int.MinValue;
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

    static string Dir => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "CargoDeck");
    static string FilePath => Path.Combine(Dir, "scanner.json");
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
                if (string.IsNullOrWhiteSpace(c.Url) || c.Url.Equals("https://cargodeck.onrender.com", StringComparison.OrdinalIgnoreCase))
                    c.Url = "https://sccargodeck.com";
                c.Interval = Math.Clamp(c.Interval, 3, 60);
                if (c.Lang != "de" && c.Lang != "en" && c.Lang != "fr") c.Lang = SystemLang();
                // Migration: früher schrumpfte Pinned automatisch. Jetzt hält die Nadel (TopMost) die volle Größe, Compact ist optional.
                if (c.Pinned && !c.TopMost && !raw.Contains("\"Compact\"", StringComparison.OrdinalIgnoreCase))
                    c.TopMost = true;
                NormalizeKeys(c);
                return c;
            }
        }
        catch { }
        var n = new Config { Lang = SystemLang() };
        NormalizeKeys(n);
        return n;
    }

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
            SetAutostart(Autostart);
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

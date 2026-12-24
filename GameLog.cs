using System.Globalization;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace CargoDeckScanner;

// Liest die Game.log von Star Citizen mit und erkennt Käufe und Verkäufe am Handelsterminal (Beta, nur Admins).
// Aus jeder Zeile wird nur das genommen, was für den Preis nötig ist: interner Ort, interner Shop Name,
// Kennung der Ware, Preis pro SCU, Menge und Uhrzeit. Spielername und Spieler ID werden nie gelesen oder gesendet.
class GameLogWatcher
{
    public string Path { get; private set; }
    public string LastLoc => loc;
    long pos = -1;
    DateTime createdUtc = DateTime.MinValue;
    string rest = "";
    string loc;
    Decoder utf8 = Encoding.UTF8.GetDecoder();
    readonly Dictionary<string, HashSet<string>> inv = new();
    // Kauf wartet auf die Bestätigung im Log (AddPlayerCommodityItem am selben Shop)
    readonly List<(JsonObject t, string shopId, DateTime at)> waitBuy = new();
    readonly List<JsonObject> ready = new();
    DateTime lastEvent = DateTime.MinValue;

    static readonly Regex ReLoc = new(@"<RequestLocationInventory>.*?Location\[([^\]]{1,120})\]");
    static readonly Regex ReInv = new(@"LoadShopInventoryData.*?shopId\[(\d+)\].*?commodityName\[([^\]]{1,60})\]");
    static readonly Regex ReBuy = new(@"SendCommodityBuyRequest.*?shopId\[(\d+)\].*?shopName\[([^\]]{1,80})\].*?shopPricePerCentiSCU\[([\d.]+)\].*?resourceGUID\[([0-9a-fA-F-]{36})\].*?quantity\[([\d.]+) cSCU\]");
    static readonly Regex ReSell = new(@"SendCommoditySellRequest.*?shopId\[(\d+)\].*?shopName\[([^\]]{1,80})\].*?amount\[([\d.]+)\].*?resourceGUID\[([0-9a-fA-F-]{36})\].*?quantity\[([\d.]+)\]");
    static readonly Regex ReAdd = new(@"AddPlayerCommodityItem.*?shopId\[(\d+)\]");

    static readonly Regex ReRsiLib = new("\"libraryFolder\"\\s*:\\s*\"([^\"]+)\"", RegexOptions.IgnoreCase);

    public static string Find(string custom)
    {
        if (!string.IsNullOrWhiteSpace(custom))
        {
            var c = custom.Trim().Trim('"');
            if (Directory.Exists(c)) c = System.IO.Path.Combine(c, "Game.log");
            if (File.Exists(c)) return c;
        }
        var roots = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        // Auto-discover custom install folders from RSI Launcher log.log
        try
        {
            var rsiLog = System.IO.Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "rsilauncher", "logs", "log.log");
            if (File.Exists(rsiLog))
            {
                using var fs = new FileStream(rsiLog, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                long rlen = fs.Length;
                long start = Math.Max(0, rlen - 256 * 1024);
                fs.Seek(start, SeekOrigin.Begin);
                var buf = new byte[Math.Max(0, rlen - start)];
                int n = buf.Length > 0 ? fs.Read(buf, 0, buf.Length) : 0;
                foreach (Match m in ReRsiLib.Matches(Encoding.UTF8.GetString(buf, 0, n)))
                {
                    var p = m.Groups[1].Value.Replace(@"\\", @"\").Trim();
                    if (Directory.Exists(p))
                    {
                        roots.Add(System.IO.Path.Combine(p, "StarCitizen"));
                        roots.Add(p);
                    }
                }
            }
        }
        catch { }
        try
        {
            foreach (var d in DriveInfo.GetDrives().Where(x => x.DriveType == DriveType.Fixed).Select(x => x.Name))
                foreach (var sub in new[] { @"Program Files\Roberts Space Industries\StarCitizen", @"Roberts Space Industries\StarCitizen", @"Games\Roberts Space Industries\StarCitizen", @"StarCitizen" })
                    roots.Add(System.IO.Path.Combine(d, sub));
        }
        catch { }

        string best = null;
        DateTime bestTime = DateTime.MinValue;
        foreach (var root in roots)
            foreach (var ch in new[] { "LIVE", "HOTFIX", "PTU", "EPTU", "TECH-PREVIEW" })
            {
                var f = System.IO.Path.Combine(root, ch, "Game.log");
                try
                {
                    if (!File.Exists(f)) continue;
                    var wt = File.GetLastWriteTimeUtc(f);
                    if (best == null || wt > bestTime) { best = f; bestTime = wt; }
                }
                catch { }
            }
        return best;
    }

    public GameLogWatcher(string path) { Path = path; }

    // Neue Zeilen lesen. Beim ersten Mal ab dem Ende, alte Käufe werden nicht nachgeschickt.
    public void Poll()
    {
        if (Path == null) return;
        try
        {
            using var fs = new FileStream(Path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            long len = fs.Length;
            DateTime cUtc = DateTime.MinValue;
            try { cUtc = File.GetCreationTimeUtc(Path); } catch { }
            if (pos < 0)
            {
                // Beim Erststart letzte 256 KB nach aktuellem Standort (<RequestLocationInventory>) scannen, keine alten Trades
                long start = Math.Max(0, len - 256 * 1024);
                fs.Seek(start, SeekOrigin.Begin);
                var tail = new byte[Math.Max(0, len - start)];
                int tn = tail.Length > 0 ? fs.Read(tail, 0, tail.Length) : 0;
                foreach (var l in Encoding.UTF8.GetString(tail, 0, tn).Split('\n'))
                {
                    if (l.Contains("<RequestLocationInventory>")) { var m = ReLoc.Match(l); if (m.Success) loc = m.Groups[1].Value; }
                }
                pos = len;
                createdUtc = cUtc;
                return;
            }
            if (len < pos || (createdUtc != DateTime.MinValue && cUtc != DateTime.MinValue && Math.Abs((cUtc - createdUtc).TotalSeconds) > 2))
            {
                pos = 0; createdUtc = cUtc; rest = ""; loc = null; utf8 = Encoding.UTF8.GetDecoder(); inv.Clear(); waitBuy.Clear();
            }   // neues Spiel, neue Datei
            if (len > pos)
            {
                fs.Seek(pos, SeekOrigin.Begin);
                var buf = new byte[Math.Min(len - pos, 8 * 1024 * 1024)];
                int n = fs.Read(buf, 0, buf.Length);
                pos += n;
                var chars = new char[Encoding.UTF8.GetMaxCharCount(n)];
                int cn = utf8.GetChars(buf, 0, n, chars, 0, false);
                var text = rest + new string(chars, 0, cn);
                int cut = text.LastIndexOf('\n');
                if (cut < 0)
                {
                    rest = text.Length > 1_048_576 ? "" : text;
                }
                else
                {
                    rest = text[(cut + 1)..];
                    foreach (var line in text[..cut].Split('\n')) Line(line);
                }
            }
        }
        catch { }
        Expire();
    }

    static long TimeOf(string line)
    {
        if (line.Length > 10 && line[0] == '<')
        {
            int end = line.IndexOf('>', 1);
            if (end > 10 && DateTime.TryParse(line.Substring(1, end - 1), CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal, out var t))
                return new DateTimeOffset(t, TimeSpan.Zero).ToUnixTimeMilliseconds();
        }
        return DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
    }

    static bool TryD(string s, out double v) =>
        double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out v) && !double.IsNaN(v) && !double.IsInfinity(v);

    void Line(string l)
    {
        if (l.Contains("<RequestLocationInventory>")) { var m = ReLoc.Match(l); if (m.Success) loc = m.Groups[1].Value; return; }
        if (l.Contains("LoadShopInventoryData")) { var m = ReInv.Match(l); if (m.Success) { if (!inv.TryGetValue(m.Groups[1].Value, out var set)) inv[m.Groups[1].Value] = set = new(); if (set.Count < 40) set.Add(m.Groups[2].Value); } return; }
        if (l.Contains("SendCommodityBuyRequest"))
        {
            var m = ReBuy.Match(l); if (!m.Success || loc == null) return;
            if (!TryD(m.Groups[3].Value, out var pc) || !TryD(m.Groups[5].Value, out var qc) || qc <= 0) return;
            var t = Trade("buy", m.Groups[2].Value, m.Groups[4].Value, pc * 100, qc / 100, TimeOf(l), m.Groups[1].Value);
            waitBuy.Add((t, m.Groups[1].Value, DateTime.Now)); lastEvent = DateTime.Now; return;
        }
        if (l.Contains("AddPlayerCommodityItem"))
        {
            var m = ReAdd.Match(l); if (!m.Success) return;
            int i = waitBuy.FindIndex(w => w.shopId == m.Groups[1].Value);
            if (i >= 0) { ready.Add(waitBuy[i].t); waitBuy.RemoveAt(i); lastEvent = DateTime.Now; }
            return;
        }
        if (l.Contains("SendCommoditySellRequest"))
        {
            var m = ReSell.Match(l); if (!m.Success || loc == null) return;
            if (!TryD(m.Groups[3].Value, out var amt) || !TryD(m.Groups[5].Value, out var q) || q <= 0) return;
            ready.Add(Trade("sell", m.Groups[2].Value, m.Groups[4].Value, amt / q, q, TimeOf(l), m.Groups[1].Value)); lastEvent = DateTime.Now;
        }
    }

    JsonObject Trade(string kind, string shop, string guid, double price, double qty, long time, string shopId)
    {
        var a = new JsonArray(); if (inv.TryGetValue(shopId, out var set)) foreach (var s in set) a.Add(s);
        return new JsonObject { ["kind"] = kind, ["loc"] = loc, ["shop"] = shop, ["guid"] = guid.ToLowerInvariant(), ["inv"] = a, ["price"] = Math.Round(price, 2), ["qty"] = Math.Round(qty, 2), ["time"] = time };
    }

    // Kauf ohne Bestätigung nach 15 Sekunden verwerfen, dann ging er wohl nicht durch
    void Expire() { waitBuy.RemoveAll(w => DateTime.Now - w.at > TimeSpan.FromSeconds(15)); }

    // Fertige Käufe und Verkäufe, sobald 12 Sekunden nichts Neues kam. So landen mehrere Käufe an einer Station in einem Scan.
    public List<JsonObject> Take()
    {
        if (ready.Count == 0 || waitBuy.Count > 0 || DateTime.Now - lastEvent < TimeSpan.FromSeconds(12)) return null;
        var list = ready.ToList(); ready.Clear(); return list;
    }

    // Bei vorübergehendem Netzwerkfehler Trades sauber wieder vorne einreihen (max. 40, kein Verlust)
    public void Requeue(IEnumerable<JsonObject> items)
    {
        if (items == null) return;
        var copy = items.Select(x => x.DeepClone() as JsonObject).Where(x => x != null).ToList();
        if (copy.Count == 0) return;
        ready.InsertRange(0, copy);
        if (ready.Count > 40) ready.RemoveRange(0, ready.Count - 40);
        lastEvent = DateTime.Now;
    }
}

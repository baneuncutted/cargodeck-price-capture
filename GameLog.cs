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
    byte[] firstLineSig;
    string rest = "";
    string loc;
    Decoder utf8 = Encoding.UTF8.GetDecoder();
    readonly Dictionary<string, HashSet<string>> inv = new();
    readonly Queue<string> invOrder = new();
    // Kauf wartet auf die Bestätigung im Log (AddPlayerCommodityItem am selben Shop)
    readonly List<(JsonObject t, string shopId, long at)> waitBuy = new();
    readonly List<JsonObject> ready = new();
    long lastEvent = 0;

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

    static int ReadAll(FileStream fs, byte[] buf)
    {
        int total = 0;
        while (total < buf.Length)
        {
            int n = fs.Read(buf, total, buf.Length - total);
            if (n <= 0) break;
            total += n;
        }
        return total;
    }

    static byte[] ReadSig(FileStream fs)
    {
        long len = fs.Length;
        if (len <= 0) return Array.Empty<byte>();
        fs.Seek(0, SeekOrigin.Begin);
        var buf = new byte[(int)Math.Min(128, len)];
        int n = ReadAll(fs, buf);
        if (n == buf.Length) return buf;
        var trimmed = new byte[n];
        Array.Copy(buf, trimmed, n);
        return trimmed;
    }

    static bool SigChanged(byte[] prev, byte[] cur)
    {
        if (prev == null || prev.Length == 0 || cur == null || cur.Length == 0) return false;
        int n = Math.Min(prev.Length, cur.Length);
        for (int i = 0; i < n; i++)
            if (prev[i] != cur[i]) return true;
        return false;
    }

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
                // Erststart: letzte 256 KB (bei Miss bis 2 MB) nach Standort (<RequestLocationInventory>) scannen, keine alten Trades
                foreach (long winSz in new long[] { 256 * 1024, 2 * 1024 * 1024 })
                {
                    long start = Math.Max(0, len - winSz);
                    fs.Seek(start, SeekOrigin.Begin);
                    var tail = new byte[Math.Max(0, len - start)];
                    int tn = tail.Length > 0 ? ReadAll(fs, tail) : 0;
                    foreach (var l in Encoding.UTF8.GetString(tail, 0, tn).Split('\n'))
                    {
                        if (l.Contains("<RequestLocationInventory>")) { var m = ReLoc.Match(l); if (m.Success) loc = m.Groups[1].Value; }
                    }
                    if (loc != null || len <= winSz) break;
                }
                firstLineSig = ReadSig(fs);
                pos = len;
                createdUtc = cUtc;
                return;
            }
            var curSig = ReadSig(fs);
            bool rotated = len < pos
                || (createdUtc != DateTime.MinValue && cUtc != DateTime.MinValue && Math.Abs((cUtc - createdUtc).TotalSeconds) > 2)
                || SigChanged(firstLineSig, curSig);
            if (rotated)
            {
                // neues Spiel, neue Datei (auch bei NTFS creation-time tunneling erkannt)
                pos = 0; createdUtc = cUtc; firstLineSig = curSig; rest = ""; loc = null;
                utf8 = Encoding.UTF8.GetDecoder(); inv.Clear(); invOrder.Clear(); waitBuy.Clear();
            }
            else if (curSig.Length > (firstLineSig?.Length ?? 0))
            {
                firstLineSig = curSig;
            }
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
        if (l.Contains("<RequestLocationInventory>"))
        {
            var m = ReLoc.Match(l);
            if (m.Success)
            {
                var nextLoc = m.Groups[1].Value;
                if (!string.Equals(loc, nextLoc, StringComparison.Ordinal))
                {
                    loc = nextLoc;
                    inv.Clear();
                    invOrder.Clear();
                }
            }
            return;
        }
        if (l.Contains("LoadShopInventoryData"))
        {
            var m = ReInv.Match(l);
            if (m.Success)
            {
                var sid = m.Groups[1].Value;
                if (!inv.TryGetValue(sid, out var set))
                {
                    while (inv.Count >= 64 && invOrder.Count > 0)
                        inv.Remove(invOrder.Dequeue());
                    if (inv.Count >= 64) { inv.Clear(); invOrder.Clear(); }
                    inv[sid] = set = new();
                    invOrder.Enqueue(sid);
                }
                if (set.Count < 40) set.Add(m.Groups[2].Value);
            }
            return;
        }
        if (l.Contains("SendCommodityBuyRequest"))
        {
            var m = ReBuy.Match(l); if (!m.Success || loc == null) return;
            if (!TryD(m.Groups[3].Value, out var pc) || !TryD(m.Groups[5].Value, out var qc) || qc <= 0) return;
            long now = Environment.TickCount64;
            var t = Trade("buy", m.Groups[2].Value, m.Groups[4].Value, pc * 100, qc / 100, TimeOf(l), m.Groups[1].Value);
            waitBuy.Add((t, m.Groups[1].Value, now));
            if (waitBuy.Count > 60) waitBuy.RemoveRange(0, waitBuy.Count - 60);
            lastEvent = now; return;
        }
        if (l.Contains("AddPlayerCommodityItem"))
        {
            var m = ReAdd.Match(l); if (!m.Success) return;
            int i = waitBuy.FindIndex(w => w.shopId == m.Groups[1].Value);
            if (i >= 0)
            {
                ready.Add(waitBuy[i].t);
                if (ready.Count > 200) ready.RemoveRange(0, ready.Count - 200);
                waitBuy.RemoveAt(i);
                lastEvent = Environment.TickCount64;
            }
            return;
        }
        if (l.Contains("SendCommoditySellRequest"))
        {
            var m = ReSell.Match(l); if (!m.Success || loc == null) return;
            if (!TryD(m.Groups[3].Value, out var amt) || !TryD(m.Groups[5].Value, out var q) || q <= 0) return;
            ready.Add(Trade("sell", m.Groups[2].Value, m.Groups[4].Value, amt / q, q, TimeOf(l), m.Groups[1].Value));
            if (ready.Count > 200) ready.RemoveRange(0, ready.Count - 200);
            lastEvent = Environment.TickCount64;
        }
    }

    JsonObject Trade(string kind, string shop, string guid, double price, double qty, long time, string shopId)
    {
        var a = new JsonArray(); if (inv.TryGetValue(shopId, out var set)) foreach (var s in set) a.Add(s);
        return new JsonObject { ["kind"] = kind, ["loc"] = loc, ["shop"] = shop, ["guid"] = guid.ToLowerInvariant(), ["inv"] = a, ["price"] = Math.Round(price, 2), ["qty"] = Math.Round(qty, 2), ["time"] = time };
    }

    // Kauf ohne Bestätigung nach 30 Sekunden verwerfen, dann ging er wohl nicht durch
    void Expire()
    {
        long now = Environment.TickCount64;
        waitBuy.RemoveAll(w => now - w.at > 30_000);
    }

    // Fertige Käufe und Verkäufe nach kurzer Ruhepause (1,5s); bei offenen Käufen max. 6s warten
    public List<JsonObject> Take()
    {
        if (ready.Count == 0) return null;
        long elapsed = Environment.TickCount64 - lastEvent;
        if (elapsed < 1500) return null;
        if (waitBuy.Count > 0 && elapsed < 6000) return null;
        int take = Math.Min(30, ready.Count);
        var list = ready.GetRange(0, take);
        ready.RemoveRange(0, take);
        return list;
    }

    // Bei vorübergehendem Netzwerkfehler Trades sauber wieder vorne einreihen (max. 200, kein Verlust)
    public void Requeue(IEnumerable<JsonObject> items)
    {
        if (items == null) return;
        var copy = items.Select(x => x.DeepClone() as JsonObject).Where(x => x != null).ToList();
        if (copy.Count == 0) return;
        ready.InsertRange(0, copy);
        if (ready.Count > 200) ready.RemoveRange(200, ready.Count - 200);
        lastEvent = Environment.TickCount64;
    }
}

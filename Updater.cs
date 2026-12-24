using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace CargoDeckScanner;

class ReleaseAsset
{
    public string Name { get; set; } = "";
    public string Url { get; set; } = "";
    public long Size { get; set; }
}

class ReleaseInfo
{
    public string Ver { get; set; } = "";
    public string Tag { get; set; } = "";
    public string Body { get; set; } = "";
    public List<ReleaseAsset> Assets { get; set; } = new();
}

static class Updater
{
    public const string GithubRepo = "baneuncutted/cargodeck-price-capture";
    const long MaxDownloadBytes = 250L * 1024 * 1024;
    static readonly HttpClient Http = new(new HttpClientHandler { AllowAutoRedirect = false }) { Timeout = TimeSpan.FromSeconds(15) };
    static readonly Regex ExeNameRe = new(@"^CargoDeck(PriceCapture|Scanner).*\.exe$", RegexOptions.IgnoreCase);
    static readonly string AsmVer = typeof(Updater).Assembly.GetName().Version is Version v ? $"{v.Major}.{v.Minor}.{v.Build}" : "1.14.1";

    static Updater()
    {
        try { Http.DefaultRequestHeaders.UserAgent.ParseAdd($"CargoDeckPriceCapture/{AsmVer}"); } catch { }
    }

    static async Task<HttpResponseMessage> GetTrustedAsync(HttpClient client, string url, HttpCompletionOption opt, bool acceptJson = false)
    {
        string cur = url;
        for (int hop = 0; hop < 6; hop++)
        {
            if (!IsTrustedDownloadUrl(cur, allowCdn: hop > 0)) throw new InvalidOperationException("Untrusted download URL");
            using var req = new HttpRequestMessage(HttpMethod.Get, cur);
            if (acceptJson) req.Headers.Accept.ParseAdd("application/json");
            var res = await client.SendAsync(req, opt);
            int sc = (int)res.StatusCode;
            if (sc is 301 or 302 or 303 or 307 or 308 && res.Headers.Location != null)
            {
                var next = res.Headers.Location.IsAbsoluteUri ? res.Headers.Location.ToString() : new Uri(new Uri(cur), res.Headers.Location).ToString();
                res.Dispose();
                cur = next;
                continue;
            }
            return res;
        }
        throw new InvalidOperationException("Too many redirects");
    }

    public static bool IsTrustedDownloadUrl(string url, bool allowCdn = false)
    {
        if (string.IsNullOrWhiteSpace(url) || !Uri.TryCreate(url, UriKind.Absolute, out var uri)) return false;
        if (!string.Equals(uri.Scheme, "https", StringComparison.OrdinalIgnoreCase)) return false;
        if (!string.IsNullOrEmpty(uri.UserInfo)) return false;
        var host = (uri.Host ?? "").ToLowerInvariant();
        var path = (uri.AbsolutePath ?? "").ToLowerInvariant();
        var repo = GithubRepo.ToLowerInvariant();
        if (host == "github.com")
            return path.StartsWith($"/{repo}/releases/download/", StringComparison.Ordinal);
        if (host == "api.github.com")
            return path.StartsWith($"/repos/{repo}/releases/", StringComparison.Ordinal);
        if (host is "sccargodeck.com" or "www.sccargodeck.com")
            return true;
        if (allowCdn && host is "objects.githubusercontent.com" or "release-assets.githubusercontent.com")
            return true;
        return false;
    }

    public static List<string> DefaultWhatsNew(string lang) => lang switch
    {
        "fr" => new()
        {
            "Plan de chargement 3D SCU automatique dans l'overlay rampe ouverte (Pont, Multi Baies, Caterpillar, Hull)",
            "Flight Deck QR pour mobile, iPad et 2e écran (Opt In, 0 pixel d'overlay, grille cargo 3D interactive)",
            "Santé serveur SC 5.0 & risque ascenseur, alertes pré vol, HUD Zen 1 ligne, Hold to Peek & OLED",
            "Overlay alpha dissocié (texte net sur neige), journal profit net, co pilote audio discret & docteur télémétrie",
        },
        "en" => new()
        {
            "Automatic 3D SCU load plan in the overlay when landed with cargo ramp open (Deck, Multi Bay, Caterpillar, Hull)",
            "Phone, iPad & 2nd monitor QR Flight Deck (Opt In, 0 overlay pixels, interactive 3D cargo grid)",
            "SC 5.0 Server Health & freight elevator risk, pre flight chips, 1 line Zen HUD, Hold to Peek & OLED",
            "Decoupled layered alpha (crisp text on snow), True Net Profit ledger, quiet audio co pilot & telemetry doctor",
        },
        _ => new()
        {
            "Automatischer 3D SCU Ladeplan im Overlay bei offener Frachtrampe (Einzeldeck, Multi Bay, Caterpillar, Hull)",
            "Handy, iPad & Zweitmonitor Flight Deck per QR Code (Opt In, 0 Overlay Pixel, interaktiver 3D Frachtraum)",
            "SC 5.0 Server Health & Aufzug Risiko, Pre Flight Chips, 1 Zeilen Zen HUD, Hold to Peek & OLED Schutz",
            "Getrenntes Flächen und Text Alpha (knackscharf auf Schnee), Net Profit Ledger, Audio Co Pilot & Doktor",
        },
    };

    public static string CleanVer(string raw)
    {
        var m = Regex.Match(raw ?? "", @"(\d+\.\d+(?:\.\d+){0,2})");
        return m.Success ? m.Groups[1].Value : "";
    }

    public static (int, int, int, int) VerTuple(string raw)
    {
        var m = Regex.Match(raw ?? "", @"(\d+)\.(\d+)(?:\.(\d+))?(?:\.(\d+))?");
        if (!m.Success) return (0, 0, 0, 0);
        static int ParsePart(Group g) => g.Success && int.TryParse(g.Value, NumberStyles.None, CultureInfo.InvariantCulture, out var n) ? n : 0;
        return (ParsePart(m.Groups[1]), ParsePart(m.Groups[2]), ParsePart(m.Groups[3]), ParsePart(m.Groups[4]));
    }

    public static bool VerGt(string a, string b)
    {
        var x = VerTuple(a);
        var y = VerTuple(b);
        if (x.Item1 != y.Item1) return x.Item1 > y.Item1;
        if (x.Item2 != y.Item2) return x.Item2 > y.Item2;
        if (x.Item3 != y.Item3) return x.Item3 > y.Item3;
        return x.Item4 > y.Item4;
    }

    public static List<string> ParseReleaseNotes(string body, string lang = "de")
    {
        var picked = new List<string>();
        if (string.IsNullOrWhiteSpace(body)) return picked;
        var lines = body.Replace("\r\n", "\n").Split('\n');
        var secDe = new Regex(@"^#{1,3}\s*(?:deutsch|german|de)\b", RegexOptions.IgnoreCase);
        var secEn = new Regex(@"^#{1,3}\s*(?:english|englisch|en)\b", RegexOptions.IgnoreCase);
        var secFr = new Regex(@"^#{1,3}\s*(?:fran[cç]ais|french|fr)\b", RegexOptions.IgnoreCase);
        var anyHdr = new Regex(@"^#{1,3}\s+\S");
        var skipTech = new Regex(@"\b(sha256|checksum|download|\.exe|\.tar\.gz)\b", RegexOptions.IgnoreCase);
        var bullet = new Regex(@"^[-*•]\s+");

        var want = lang == "de" ? secDe : lang == "fr" ? secFr : secEn;
        bool hasLangSecs = lines.Any(l => { var s = l.Trim(); return secDe.IsMatch(s) || secEn.IsMatch(s) || secFr.IsMatch(s); });
        bool inSec = false;

        foreach (var raw in lines)
        {
            var s = raw.Trim();
            if (hasLangSecs)
            {
                if (want.IsMatch(s)) { inSec = true; continue; }
                if (anyHdr.IsMatch(s)) { inSec = false; continue; }
                if (!inSec) continue;
            }
            if (string.IsNullOrEmpty(s) || s.StartsWith("#") || s.StartsWith("```") || s.StartsWith("---")) continue;
            if (skipTech.IsMatch(s)) continue;
            bool isBullet = bullet.IsMatch(s);
            s = bullet.Replace(s, "");
            s = Regex.Replace(s, @"\*\*(.+?)\*\*", "$1");
            s = Regex.Replace(s, @"`(.+?)`", "$1").Trim();
            if (s.Length < 4) continue;
            if (isBullet || hasLangSecs)
            {
                picked.Add(s.Length > 140 ? s[..140] : s);
                if (picked.Count >= 5) break;
            }
        }
        return picked;
    }

    public static async Task<ReleaseInfo> FetchLatestAsync(string siteUrl)
    {
        var urls = new List<(string url, bool isGh)>();
        var baseUrl = (siteUrl ?? "https://sccargodeck.com").Trim().TrimEnd('/');
        if (baseUrl.StartsWith("https://", StringComparison.OrdinalIgnoreCase))
            urls.Add((baseUrl + "/api/scanner-latest", false));
        urls.Add(($"https://api.github.com/repos/{GithubRepo}/releases/latest", true));

        Exception lastErr = null;
        foreach (var (u, isGh) in urls)
        {
            try
            {
                using var res = await GetTrustedAsync(Http, u, HttpCompletionOption.ResponseContentRead, acceptJson: true);
                if (!res.IsSuccessStatusCode) continue;
                var txt = await res.Content.ReadAsStringAsync();
                var d = JsonNode.Parse(txt);
                if (d == null) continue;
                var tag = (string)(isGh ? d["tag_name"] : d["tag"]) ?? "";
                var ver = CleanVer(tag);
                if (string.IsNullOrEmpty(ver)) continue;
                var assets = new List<ReleaseAsset>();
                if (d["assets"] is JsonArray arr)
                {
                    foreach (var a in arr)
                    {
                        var nm = (string)a?["name"] ?? "";
                        var dl = (string)(isGh ? a?["browser_download_url"] : a?["url"]) ?? "";
                        long sz = 0; try { sz = a?["size"]?.GetValue<long>() ?? 0; } catch { }
                        if (!string.IsNullOrEmpty(nm) && !string.IsNullOrEmpty(dl))
                            assets.Add(new ReleaseAsset { Name = nm, Url = dl, Size = sz });
                    }
                }
                if (!isGh && !assets.Any(a => a.Name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))) continue;
                return new ReleaseInfo
                {
                    Ver = ver,
                    Tag = string.IsNullOrEmpty(tag) ? "V" + ver : tag,
                    Body = (string)d["body"] ?? "",
                    Assets = assets,
                };
            }
            catch (Exception ex) { lastErr = ex; }
        }
        if (lastErr != null) throw lastErr;
        return null;
    }

    // Beendet laufende ältere Versionen, damit eine neu heruntergeladene .exe sofort starten kann
    public static bool StopOlderRunningInstances(string currentVer)
    {
        bool stopped = false;
        int myPid = Environment.ProcessId;
        foreach (var pname in new[] { "CargoDeckPriceCapture", "CargoDeckScanner" })
        {
            Process[] procs;
            try { procs = Process.GetProcessesByName(pname); } catch { continue; }
            foreach (var p in procs)
            {
                try
                {
                    if (p.Id == myPid) continue;
                    string path = null;
                    try { path = p.MainModule?.FileName; } catch { }
                    string pver = "";
                    if (!string.IsNullOrEmpty(path) && File.Exists(path))
                    {
                        try { pver = CleanVer(FileVersionInfo.GetVersionInfo(path).FileVersion); } catch { }
                    }
                    if (!string.IsNullOrEmpty(pver) && VerGt(currentVer, pver))
                    {
                        try { p.CloseMainWindow(); } catch { }
                        if (!p.WaitForExit(2500)) { try { p.Kill(); p.WaitForExit(2000); } catch { } }
                        stopped = true;
                    }
                }
                catch { }
                finally { try { p.Dispose(); } catch { } }
            }
        }
        return stopped;
    }

    // Entfernt alte .exe-Versionen (im selben Ordner, Downloads und LocalAppData) sowie ggf. alte Store-Pakete
    public static int CleanupOldVersions(string currentVer)
    {
        int removed = 0;
        string self = "";
        try { self = Path.GetFullPath(Environment.ProcessPath ?? ""); } catch { }
        if (string.IsNullOrEmpty(self)) return 0;

        var dirs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        try { var d = Path.GetDirectoryName(self); if (!string.IsNullOrEmpty(d)) dirs.Add(d); } catch { }
        try
        {
            var local = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "CargoDeckPriceCapture");
            if (Directory.Exists(local)) dirs.Add(local);
        }
        catch { }
        try
        {
            var dl = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
            if (Directory.Exists(dl)) dirs.Add(dl);
        }
        catch { }

        foreach (var dir in dirs)
        {
            IEnumerable<string> files;
            try { files = Directory.EnumerateFiles(dir, "*.exe", SearchOption.TopDirectoryOnly); } catch { continue; }
            foreach (var f in files)
            {
                try
                {
                    var full = Path.GetFullPath(f);
                    if (string.Equals(full, self, StringComparison.OrdinalIgnoreCase)) continue;
                    var name = Path.GetFileName(full);
                    if (!ExeNameRe.IsMatch(name)) continue;
                    string fv = "";
                    try { fv = CleanVer(FileVersionInfo.GetVersionInfo(full).FileVersion); } catch { }
                    // Niemals neuere oder unlesbare Dateien löschen! Nur ältere/gleichalte Cargo-Deck-Duplikate entfernen.
                    if (string.IsNullOrEmpty(fv) || VerGt(fv, currentVer)) continue;
                    File.Delete(full);
                    removed++;
                }
                catch { }
            }
        }

        // PowerShell nur starten, wenn tatsächlich ein altes Store-Paket existiert (kein AV-Trigger / Start-Delay im Normalbetrieb!)
        if (!Packaged.IsPackaged)
        {
            try
            {
                var pkgRoot = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Packages");
                if (Directory.Exists(pkgRoot) && Directory.EnumerateDirectories(pkgRoot, "*CargoDeck*").Any())
                {
                    var psi = new ProcessStartInfo("powershell.exe",
                        "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command \"Get-AppxPackage -Name '*CargoDeck*' -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue\"")
                    {
                        UseShellExecute = false,
                        CreateNoWindow = true,
                        WindowStyle = ProcessWindowStyle.Hidden,
                    };
                    using var p = Process.Start(psi);
                }
            }
            catch { }
        }
        return removed;
    }

    public static async Task DownloadAndLaunchUpdateAsync(ReleaseInfo rel, string currentVer, Config cfg, bool wasRunning, Action<string, int> onProgress)
    {
        if (Packaged.IsPackaged)
            throw new InvalidOperationException("Store version cannot self-update");

        var exeAsset = rel.Assets.FirstOrDefault(a => a.Name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase));
        var shaAsset = rel.Assets.FirstOrDefault(a => a.Name.Contains("sha256", StringComparison.OrdinalIgnoreCase) && !a.Name.Contains("linux", StringComparison.OrdinalIgnoreCase));
        if (exeAsset == null) throw new InvalidOperationException("Windows executable not found in release");
        if (shaAsset == null) throw new InvalidOperationException("SHA-256 checksum missing in release");
        if (!IsTrustedDownloadUrl(exeAsset.Url) || !IsTrustedDownloadUrl(shaAsset.Url))
            throw new InvalidOperationException("Untrusted release download URL");

        var self = Path.GetFullPath(Environment.ProcessPath ?? throw new InvalidOperationException("Process path unknown"));
        var dir = Path.GetDirectoryName(self);
        if (string.IsNullOrEmpty(dir)) throw new InvalidOperationException("Install directory unknown");

        bool dirWritable = false;
        try
        {
            var probe = Path.Combine(dir, $".cd-write-test-{Guid.NewGuid():N}.tmp");
            using (new FileStream(probe, FileMode.CreateNew, FileAccess.Write, FileShare.None)) { }
            try { File.Delete(probe); } catch { }
            dirWritable = true;
        }
        catch (UnauthorizedAccessException) { dirWritable = false; }
        catch (IOException) { dirWritable = false; }

        string updId = Guid.NewGuid().ToString("N");
        var tmpExe = dirWritable
            ? Path.Combine(dir, "CargoDeckPriceCapture.new.exe")
            : Path.Combine(Path.GetTempPath(), $"cargodeck-upd-{updId}.exe");
        if (dirWritable && File.Exists(tmpExe)) try { File.Delete(tmpExe); } catch { }

        string actualHash;
        try
        {
            using (var dlClient = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false }) { Timeout = TimeSpan.FromMinutes(5) })
            {
                dlClient.DefaultRequestHeaders.UserAgent.ParseAdd($"CargoDeckPriceCapture/{currentVer}");
                using var res = await GetTrustedAsync(dlClient, exeAsset.Url, HttpCompletionOption.ResponseHeadersRead);
                res.EnsureSuccessStatusCode();
                long total = res.Content.Headers.ContentLength ?? exeAsset.Size;
                if (total > MaxDownloadBytes) throw new InvalidOperationException("Release file exceeds 250 MB safety cap");
                long got = 0;
                int lastPct = -1;
                using var sha = SHA256.Create();
                using var src = await res.Content.ReadAsStreamAsync();
                var dlMode = dirWritable ? FileMode.Create : FileMode.CreateNew;
                using (var dst = new FileStream(tmpExe, dlMode, FileAccess.Write, FileShare.None, 65536, true))
                {
                    var buf = new byte[65536];
                    int n;
                    while ((n = await src.ReadAsync(buf, 0, buf.Length)) > 0)
                    {
                        got += n;
                        if (got > MaxDownloadBytes) throw new InvalidOperationException("Release download exceeded 250 MB safety cap");
                        await dst.WriteAsync(buf, 0, n);
                        sha.TransformBlock(buf, 0, n, null, 0);
                        if (total > 0)
                        {
                            int pct = (int)Math.Min(99, got * 100 / total);
                            if (pct != lastPct) { lastPct = pct; onProgress?.Invoke("dl", pct); }
                        }
                    }
                    sha.TransformFinalBlock(Array.Empty<byte>(), 0, 0);
                }
                actualHash = Convert.ToHexString(sha.Hash).ToLowerInvariant();
            }
        }
        catch
        {
            try { if (File.Exists(tmpExe)) File.Delete(tmpExe); } catch { }
            throw;
        }

        onProgress?.Invoke("inst", 100);

        // SHA-256 verbindlich gegen Release-Prüfsumme verifizieren (mit Dateinamen-Zuordnung, kein stiller Bypass!)
        try
        {
            using var shaRes = await GetTrustedAsync(Http, shaAsset.Url, HttpCompletionOption.ResponseContentRead);
            shaRes.EnsureSuccessStatusCode();
            var stxt = await shaRes.Content.ReadAsStringAsync();
            string expectedHash = ExtractExpectedSha256(stxt, exeAsset.Name);
            if (string.IsNullOrEmpty(expectedHash)) throw new InvalidOperationException("SHA-256 checksum invalid");
            if (!string.Equals(expectedHash, actualHash, StringComparison.OrdinalIgnoreCase))
                throw new InvalidOperationException("SHA-256 mismatch");
        }
        catch
        {
            try { if (File.Exists(tmpExe)) File.Delete(tmpExe); } catch { }
            throw;
        }

        // Release-Notes für "Was ist neu" nach dem Neustart sichern
        var notes = new Dictionary<string, List<string>>();
        foreach (var lg in new[] { "de", "en", "fr" })
        {
            var pts = ParseReleaseNotes(rel.Body, lg);
            if (pts.Count > 0) notes[lg] = pts;
        }
        cfg.PendingNotes = notes;
        cfg.LastSeenVersion = currentVer;
        cfg.Save();

        // Zielname immer sauber "CargoDeckPriceCapture.exe" im selben Ordner
        var targetExe = Path.Combine(dir, "CargoDeckPriceCapture.exe");
        var psPath = Path.Combine(Path.GetTempPath(), $"cargodeck-upd-{updId}.ps1");
        var cfgPath = psPath + ".json";
        var argsVal = wasRunning ? "--restart --updated --run" : "--restart --updated";
        bool hasOldAppx = false;
        if (!Packaged.IsPackaged)
        {
            try
            {
                var pkgRoot = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Packages");
                hasOldAppx = Directory.Exists(pkgRoot) && Directory.EnumerateDirectories(pkgRoot, "*CargoDeck*").Any();
            }
            catch { }
        }

        // Paths and args are passed via environment variables (normal) or companion JSON (elevated runas), never interpolated into PS source.
        var ps = new StringBuilder();
        ps.AppendLine("$ErrorActionPreference = 'SilentlyContinue'");
        ps.AppendLine("$cfgPath = $MyInvocation.MyCommand.Path + '.json'");
        ps.AppendLine("if (-not [string]::IsNullOrEmpty($env:CD_UPD_SRC)) {");
        ps.AppendLine("  $newExe = $env:CD_UPD_SRC");
        ps.AppendLine("  $target = $env:CD_UPD_DST");
        ps.AppendLine("  $self = if (-not [string]::IsNullOrEmpty($env:CD_UPD_SELF)) { $env:CD_UPD_SELF } else { $target }");
        ps.AppendLine("  $argStr = $env:CD_UPD_ARGS");
        ps.AppendLine("  $pid0 = [int]$env:CD_UPD_PID");
        ps.AppendLine("} elseif (Test-Path -LiteralPath $cfgPath) {");
        ps.AppendLine("  $cfg = Get-Content -LiteralPath $cfgPath -Raw -Encoding UTF8 | ConvertFrom-Json");
        ps.AppendLine("  $newExe = [string]$cfg.src");
        ps.AppendLine("  $target = [string]$cfg.dst");
        ps.AppendLine("  $self = if (-not [string]::IsNullOrEmpty([string]$cfg.self)) { [string]$cfg.self } else { $target }");
        ps.AppendLine("  $argStr = [string]$cfg.args");
        ps.AppendLine("  $pid0 = [int]$cfg.pid");
        ps.AppendLine("} else { exit 1 }");
        ps.AppendLine("$argArr = @($argStr -split '\\s+' | Where-Object { $_ })");
        ps.AppendLine("for ($i = 0; $i -lt 60; $i++) { if (-not (Get-Process -Id $pid0)) { break }; Start-Sleep -Milliseconds 250 }");
        if (hasOldAppx)
            ps.AppendLine("Get-AppxPackage -Name '*CargoDeck*' | Remove-AppxPackage");
        ps.AppendLine("$moved = $false");
        ps.AppendLine("for ($i = 0; $i -lt 30; $i++) {");
        ps.AppendLine("  try {");
        ps.AppendLine("    Move-Item -LiteralPath $newExe -Destination $target -Force -ErrorAction Stop");
        ps.AppendLine("    if (-not (Test-Path -LiteralPath $newExe)) {");
        ps.AppendLine("      $moved = $true");
        ps.AppendLine("      if (($self -ne $target) -and (Test-Path -LiteralPath $self)) { Remove-Item -LiteralPath $self -Force -ErrorAction SilentlyContinue }");
        ps.AppendLine("      break");
        ps.AppendLine("    }");
        ps.AppendLine("  } catch { Start-Sleep -Milliseconds 300 }");
        ps.AppendLine("}");
        ps.AppendLine("if ($moved) { Start-Process -FilePath $target -ArgumentList $argArr } elseif (Test-Path -LiteralPath $newExe) { Start-Process -FilePath $newExe -ArgumentList $argArr }");
        ps.AppendLine("if (Test-Path -LiteralPath $cfgPath) { Remove-Item -LiteralPath $cfgPath -Force }");
        ps.AppendLine("Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force");

        var utf8NoBom = new UTF8Encoding(false);
        using (var fs = new FileStream(psPath, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        using (var sw = new StreamWriter(fs, utf8NoBom))
            sw.Write(ps.ToString());

        if (dirWritable)
        {
            var psi = new ProcessStartInfo("powershell.exe",
                $"-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{psPath}\"")
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                WindowStyle = ProcessWindowStyle.Hidden,
            };
            psi.Environment["CD_UPD_SRC"] = tmpExe;
            psi.Environment["CD_UPD_DST"] = targetExe;
            psi.Environment["CD_UPD_SELF"] = self;
            psi.Environment["CD_UPD_ARGS"] = argsVal;
            psi.Environment["CD_UPD_PID"] = Environment.ProcessId.ToString(CultureInfo.InvariantCulture);
            try { using var p = Process.Start(psi); }
            catch
            {
                try { if (File.Exists(psPath)) File.Delete(psPath); } catch { }
                try { if (File.Exists(tmpExe)) File.Delete(tmpExe); } catch { }
                throw;
            }
        }
        else
        {
            // UseShellExecute=true (required for Verb="runas") forbids psi.Environment; pass params via private GUID JSON file.
            var cfgJson = new JsonObject
            {
                ["src"] = tmpExe,
                ["dst"] = targetExe,
                ["self"] = self,
                ["args"] = argsVal,
                ["pid"] = Environment.ProcessId,
            }.ToJsonString();
            using (var fs = new FileStream(cfgPath, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            using (var sw = new StreamWriter(fs, utf8NoBom))
                sw.Write(cfgJson);

            var psi = new ProcessStartInfo("powershell.exe",
                $"-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{psPath}\"")
            {
                UseShellExecute = true,
                Verb = "runas",
                WindowStyle = ProcessWindowStyle.Hidden,
            };
            try { using var p = Process.Start(psi); }
            catch (Win32Exception ex) when (ex.NativeErrorCode == 1223)
            {
                try { if (File.Exists(cfgPath)) File.Delete(cfgPath); } catch { }
                try { if (File.Exists(psPath)) File.Delete(psPath); } catch { }
                try { if (File.Exists(tmpExe)) File.Delete(tmpExe); } catch { }
                throw new InvalidOperationException("Administrator permission required to update in this folder (UAC cancelled).");
            }
            catch
            {
                try { if (File.Exists(cfgPath)) File.Delete(cfgPath); } catch { }
                try { if (File.Exists(psPath)) File.Delete(psPath); } catch { }
                try { if (File.Exists(tmpExe)) File.Delete(tmpExe); } catch { }
                throw;
            }
        }
    }

    static string ExtractExpectedSha256(string text, string fileName)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        string single = null, singleLine = null;
        int hashCount = 0;
        var fnRx = !string.IsNullOrEmpty(fileName)
            ? new Regex(@"(^|[\s*/\\])" + Regex.Escape(fileName) + @"(\s|$)", RegexOptions.IgnoreCase)
            : null;
        foreach (var rawLine in text.Replace("\r\n", "\n").Split('\n'))
        {
            var line = rawLine.Trim();
            if (string.IsNullOrEmpty(line)) continue;
            var m = Regex.Match(line, @"\b([0-9a-fA-F]{64})\b");
            if (!m.Success) continue;
            hashCount++;
            single = m.Groups[1].Value;
            singleLine = line;
            if (fnRx != null && fnRx.IsMatch(line))
                return single;
        }
        return hashCount == 1 && singleLine != null && Regex.IsMatch(singleLine, @"^[0-9a-fA-F]{64}$") ? single : null;
    }
}

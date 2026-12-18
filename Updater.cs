using System.Diagnostics;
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
    static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(15) };
    static readonly Regex ExeNameRe = new(@"^CargoDeck(PriceCapture|Scanner).*\.exe$", RegexOptions.IgnoreCase);
    static readonly string AsmVer = typeof(Updater).Assembly.GetName().Version is Version v ? $"{v.Major}.{v.Minor}.{v.Build}" : "1.12.0";

    static Updater()
    {
        try { Http.DefaultRequestHeaders.UserAgent.ParseAdd($"CargoDeckPriceCapture/{AsmVer}"); } catch { }
    }

    public static bool IsTrustedDownloadUrl(string url)
    {
        if (string.IsNullOrWhiteSpace(url) || !Uri.TryCreate(url, UriKind.Absolute, out var uri)) return false;
        if (!string.Equals(uri.Scheme, "https", StringComparison.OrdinalIgnoreCase)) return false;
        var host = (uri.Host ?? "").ToLowerInvariant();
        return host == "github.com"
            || host.EndsWith(".githubusercontent.com")
            || host == "sccargodeck.com"
            || host.EndsWith(".sccargodeck.com");
    }

    public static List<string> DefaultWhatsNew(string lang) => lang switch
    {
        "fr" => new()
        {
            "L'épingle garde désormais la fenêtre complète toujours au premier plan",
            "Nouveau bouton compact à côté de l'épingle pour une mini-carte flottante",
            "Design Flight Deck aligné sur sccargodeck.com et guide repensé en 4 étapes",
            "Correctifs pour AltGr, claviers US/FR, exclusion de capture et mise à l'échelle DPI",
        },
        "en" => new()
        {
            "Pin button now keeps the full window fixed always on top",
            "Optional compact mode button next to Pin for a floating mini card",
            "Refined Flight Deck design matching sccargodeck.com plus a cleaner 4-step guide",
            "Fixes for AltGr hotkeys, US/FR keyboards, capture exclusion and high-DPI overlay scaling",
        },
        _ => new()
        {
            "Nadel-Anpinnen hält das Fenster jetzt in voller Größe im Vordergrund",
            "Neuer optionaler Kompakt-Modus direkt neben der Nadel für eine schwebende Mini-Karte",
            "Ruhiges Flight-Deck-Design wie auf sccargodeck.com und überarbeitete 4-Schritte-Anleitung",
            "Wichtige Fixes für AltGr-Tasten, US/FR-Tastaturen, Screenshot-Schutz und Overlay-Skalierung",
        },
    };

    public static string CleanVer(string raw)
    {
        var m = Regex.Match(raw ?? "", @"(\d+\.\d+(?:\.\d+)?)");
        return m.Success ? m.Groups[1].Value : "";
    }

    public static (int, int, int) VerTuple(string raw)
    {
        var m = Regex.Match(raw ?? "", @"(\d+)\.(\d+)(?:\.(\d+))?");
        if (!m.Success) return (0, 0, 0);
        return (int.Parse(m.Groups[1].Value), int.Parse(m.Groups[2].Value), m.Groups[3].Success ? int.Parse(m.Groups[3].Value) : 0);
    }

    public static bool VerGt(string a, string b)
    {
        var x = VerTuple(a);
        var y = VerTuple(b);
        if (x.Item1 != y.Item1) return x.Item1 > y.Item1;
        if (x.Item2 != y.Item2) return x.Item2 > y.Item2;
        return x.Item3 > y.Item3;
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
                using var req = new HttpRequestMessage(HttpMethod.Get, u);
                req.Headers.Accept.ParseAdd("application/json");
                using var res = await Http.SendAsync(req);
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
                if (assets.Count == 0 && !isGh) continue;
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
        var tmpExe = Path.Combine(dir, "CargoDeckPriceCapture.new.exe");
        if (File.Exists(tmpExe)) try { File.Delete(tmpExe); } catch { }

        string actualHash;
        try
        {
            using (var dlClient = new HttpClient { Timeout = TimeSpan.FromMinutes(5) })
            {
                dlClient.DefaultRequestHeaders.UserAgent.ParseAdd($"CargoDeckPriceCapture/{currentVer}");
                using var res = await dlClient.GetAsync(exeAsset.Url, HttpCompletionOption.ResponseHeadersRead);
                res.EnsureSuccessStatusCode();
                if (res.RequestMessage?.RequestUri != null && !IsTrustedDownloadUrl(res.RequestMessage.RequestUri.ToString()))
                    throw new InvalidOperationException("Untrusted redirect URL");
                long total = res.Content.Headers.ContentLength ?? exeAsset.Size;
                long got = 0;
                int lastPct = -1;
                using var sha = SHA256.Create();
                using var src = await res.Content.ReadAsStreamAsync();
                using (var dst = new FileStream(tmpExe, FileMode.Create, FileAccess.Write, FileShare.None, 65536, true))
                {
                    var buf = new byte[65536];
                    int n;
                    while ((n = await src.ReadAsync(buf, 0, buf.Length)) > 0)
                    {
                        await dst.WriteAsync(buf, 0, n);
                        sha.TransformBlock(buf, 0, n, null, 0);
                        got += n;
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

        // SHA-256 verbindlich gegen Release-Prüfsumme verifizieren (kein stiller Bypass!)
        try
        {
            using var shaRes = await Http.GetAsync(shaAsset.Url);
            shaRes.EnsureSuccessStatusCode();
            if (shaRes.RequestMessage?.RequestUri != null && !IsTrustedDownloadUrl(shaRes.RequestMessage.RequestUri.ToString()))
                throw new InvalidOperationException("Untrusted checksum redirect URL");
            var stxt = await shaRes.Content.ReadAsStringAsync();
            var m = Regex.Match(stxt ?? "", @"\b([0-9a-fA-F]{64})\b");
            if (!m.Success) throw new InvalidOperationException("SHA-256 checksum invalid");
            if (!string.Equals(m.Groups[1].Value, actualHash, StringComparison.OrdinalIgnoreCase))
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
        var psPath = Path.Combine(Path.GetTempPath(), $"cargodeck-upd-{Environment.ProcessId}.ps1");
        static string PsEsc(string s) => "'" + (s ?? "").Replace("'", "''") + "'";
        var argsList = wasRunning ? "'--restart','--updated','--run'" : "'--restart','--updated'";
        var ps = new StringBuilder();
        ps.AppendLine("$ErrorActionPreference = 'SilentlyContinue'");
        ps.AppendLine($"$pid0 = {Environment.ProcessId}");
        ps.AppendLine($"$self = {PsEsc(self)}");
        ps.AppendLine($"$newExe = {PsEsc(tmpExe)}");
        ps.AppendLine($"$target = {PsEsc(targetExe)}");
        ps.AppendLine("for ($i = 0; $i -lt 60; $i++) { if (-not (Get-Process -Id $pid0)) { break }; Start-Sleep -Milliseconds 250 }");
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
        ps.AppendLine($"if ($moved) {{ Start-Process -FilePath $target -ArgumentList @({argsList}) }} elseif (Test-Path -LiteralPath $newExe) {{ Start-Process -FilePath $newExe -ArgumentList @({argsList}) }}");
        ps.AppendLine("Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force");
        File.WriteAllText(psPath, ps.ToString(), new UTF8Encoding(false));

        var psi = new ProcessStartInfo("powershell.exe",
            $"-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{psPath}\"")
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            WindowStyle = ProcessWindowStyle.Hidden,
        };
        Process.Start(psi);
    }
}

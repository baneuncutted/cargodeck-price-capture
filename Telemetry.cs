using System.Buffers.Binary;
using System.Diagnostics;
using System.IO.Compression;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace CargoDeckScanner;

class TelemetryContract
{
    public string Id { get; set; } = "";
    public uint Rev { get; set; }
    public string Title { get; set; } = "";
    public string Giver { get; set; } = "";
    public string Obj { get; set; } = "";
    public List<string> Objs { get; set; } = new();
    public uint Done { get; set; }
    public uint Total { get; set; }
    public long? EndsMs { get; set; }
}

class TelemetryState
{
    public ulong Seq { get; set; }
    public bool InGame { get; set; }
    public bool InMenu { get; set; }
    public bool InCombat { get; set; }
    public bool InShip { get; set; }
    public int CrewRole { get; set; }
    public bool IsPilot { get; set; }
    public string Phase { get; set; } = "ground";
    public bool InAtmo { get; set; }
    public string Ship { get; set; } = "";
    public string ShipClass { get; set; } = "";
    public string System { get; set; } = "";
    public string Loc { get; set; } = "";
    public List<string> LocPath { get; set; } = new();
    public bool Armistice { get; set; }
    public bool? Landed { get; set; }
    public bool? DoorsOpen { get; set; }
    public bool? DoorsLocked { get; set; }
    public int Gear { get; set; }
    public bool? Vtol { get; set; }
    public bool? Cruise { get; set; }
    public bool? EnginesOn { get; set; }
    public bool? ShieldsOn { get; set; }
    public bool? WeaponsOn { get; set; }
    public string MasterMode { get; set; } = "";
    public bool ProxWarn { get; set; }
    public bool Hit { get; set; }
    public bool Misl { get; set; }
    public float? SpeedMs { get; set; }
    public float? AltM { get; set; }
    public float? RadarAltM { get; set; }
    public float Atmo { get; set; }
    public int? H2Pct { get; set; }
    public int? QtPct { get; set; }
    public int? BoostPct { get; set; }
    public int? Decoy { get; set; }
    public int? Noise { get; set; }
    public int? HealthPct { get; set; }
    public int? ShieldPct { get; set; }
    public int[] ShieldFaces { get; set; } = Array.Empty<int>();
    public int? O2Pct { get; set; }
    public float? Grav { get; set; }
    public int? ExtTemp { get; set; }
    public float? RadRate { get; set; }
    public bool? Breathable { get; set; }
    public float? ServerFps { get; set; }
    public string ServerHealth { get; set; } = "";
    public int? PingMs { get; set; }
    public float? LossPct { get; set; }
    public string Shard { get; set; } = "";
    public bool HasDebug { get; set; }
    public string QtState { get; set; } = "off";
    public float QtSpool { get; set; }
    public float QtCalib { get; set; }
    public string QtDest { get; set; } = "";
    public float? QtEta { get; set; }
    public double? QtDistM { get; set; }
    public int CrimeStat { get; set; }
    public long? Uec { get; set; }
    public long? SessionProfit { get; set; }
    public TelemetryContract Contract { get; set; }
}

// 3-tier SC 5.0 30 Hz Server Meshing health evaluator with hysteresis and shard/QT grace-hold.
class ServerHealthTracker
{
    string tier = "";
    string cand = "";
    int candDir;
    long candSinceMs;
    string shard = "";
    long graceUntilMs;
    int prevQt;
    readonly List<(long ms, int hitches)> hitchSamples = new();
    public bool HasDebug { get; private set; }

    public void Reset()
    {
        tier = ""; cand = ""; candDir = 0; candSinceMs = 0; shard = ""; graceUntilMs = 0; prevQt = 0;
        hitchSamples.Clear(); HasDebug = false;
    }

    static int Rank(string t) => t == "red" ? 2 : t == "amber" ? 1 : 0;

    public string Update(bool hasDebug, float? serverFps, int? serverHitches, float? lossPct, string shardName, int qtState)
    {
        long now = Environment.TickCount64;
        if ((!string.IsNullOrEmpty(shardName) && !string.IsNullOrEmpty(shard) && shardName != shard) || (prevQt == 4 && qtState != 4))
        {
            hitchSamples.Clear();
            graceUntilMs = now + 3000;
        }
        if (!string.IsNullOrEmpty(shardName)) shard = shardName;
        prevQt = qtState;
        if (!hasDebug || !serverFps.HasValue) return HasDebug ? tier : "";
        HasDebug = true;
        if (now < graceUntilMs && !string.IsNullOrEmpty(tier))
        {
            cand = tier; candDir = 0; candSinceMs = now;
            return tier;
        }

        float fps = serverFps.Value;
        float loss = lossPct ?? 0f;
        int hitch10s = 0;
        if (serverHitches.HasValue)
        {
            int hc = serverHitches.Value;
            if (hitchSamples.Count > 0 && hc < hitchSamples[^1].hitches) hitchSamples.Clear();
            while (hitchSamples.Count > 0 && now - hitchSamples[0].ms > 10000) hitchSamples.RemoveAt(0);
            if (hitchSamples.Count == 0 || hc != hitchSamples[^1].hitches || now - hitchSamples[^1].ms >= 500)
                hitchSamples.Add((now, hc));
            if (hitchSamples.Count >= 2) hitch10s = Math.Max(0, hitchSamples[^1].hitches - hitchSamples[0].hitches);
        }
        string raw = (fps < 8f || hitch10s >= 5 || loss >= 3f) ? "red"
            : (fps < 15f || hitch10s >= 2 || loss >= 1f) ? "amber" : "green";
        if (string.IsNullOrEmpty(tier)) { tier = raw; cand = raw; candDir = 0; candSinceMs = now; return tier; }
        if (raw == tier) { cand = raw; candDir = 0; candSinceMs = now; return tier; }
        if (Rank(raw) < Rank(tier))
        {
            if (raw == "green" && (fps < 16.5f || loss > 0.7f || hitch10s > 0))
            {
                if (tier == "red") raw = "amber";
                else { cand = tier; candDir = 0; candSinceMs = now; return tier; }
            }
            if (raw == "amber" && (fps < 9.5f || loss > 2.5f || hitch10s >= 4))
            {
                cand = tier; candDir = 0; candSinceMs = now; return tier;
            }
        }
        int dir = Rank(raw) > Rank(tier) ? 1 : -1;
        if (dir != candDir) { cand = raw; candDir = dir; candSinceMs = now; return tier; }
        cand = raw;
        long need = dir > 0 ? 3000 : 10000;
        if (now - candSinceMs >= need) { tier = cand; candDir = 0; candSinceMs = now; }
        return tier;
    }
}

// Star Citizen Alpha 5.0 local gRPC telemetry client (127.0.0.1:2942, sc.game.telemetry.v1).
// Uses built-in .NET 8 SocketsHttpHandler HTTP/2 cleartext (h2c) with zero external NuGet dependencies.
class TelemetryClient : IDisposable
{
    static readonly Regex LocCleanRe = new("[^a-z0-9]+", RegexOptions.Compiled);
    static readonly Regex LocSfxRe = new(@"\b(?:tdd|cbd|admin|terminal|trade|office|division|galleria|plaza)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex GrimAliasRe = new(@"green\s+imperial\s+housing\s+exchange", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex LocParenSysRe = new(@"\((stanton|pyro|nyx)\)", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex LocParenSuffixRe = new(@"\s*\([^)]*\)", RegexOptions.Compiled);
    static readonly Regex SysGwStripRe = new(@"\b(?:stanton|pyro|nyx)(?:\s*[-/]\s*(?:stanton|pyro|nyx))?\s+(?:gateway|jump\s*point)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex NyxWordRe = new(@"\bnyx\b", RegexOptions.Compiled);
    static readonly HashSet<string> BareBodies = new(StringComparer.Ordinal)
    {
        "stanton", "pyro", "nyx", "arccorp", "crusader", "hurston", "microtech",
        "terminus", "bloom", "monox", "delamar", "orbit", "space", "system", "station",
        "daymar", "cellin", "yela", "lyria", "wala", "arial", "aberdeen", "magda", "ita",
        "calliope", "clio", "euterpe", "ignis", "vatra", "adir", "fairo", "fuego", "vuur",
        "pyro i", "pyro ii", "pyro iii", "pyro iv", "pyro v", "pyro vi",
        "pyro 1", "pyro 2", "pyro 3", "pyro 4", "pyro 5", "pyro 6",
        "nyx i", "nyx ii", "nyx iii", "nyx 1", "nyx 2", "nyx 3",
        "pyroi", "pyroii", "pyroiii", "pyroiv", "pyrov", "pyrovi",
        "nyxi", "nyxii", "nyxiii",
    };

    readonly object gate = new();
    readonly SocketsHttpHandler handler;
    readonly HttpClient http;
    CancellationTokenSource stopCts;
    CancellationTokenSource sessionCts;
    Task worker;
    bool disposed;

    bool enabled;
    long configGen;
    string addr = "127.0.0.1:2942";
    string pass = "";
    string status = "off";
    TelemetryState latest;

    long? sessionStartUec;
    uint? contractRev;
    TelemetryContract contractDet;
    string prevPhase = "";
    readonly ServerHealthTracker srvHealth = new();

    static (string host, int port) ParseLoopbackAddr(string address)
    {
        var clean = (address ?? "127.0.0.1:2942").Replace("http://", "", StringComparison.OrdinalIgnoreCase).Replace("https://", "", StringComparison.OrdinalIgnoreCase).Trim();
        string host, portS = "";
        if (clean == "::1")
        {
            host = "::1";
        }
        else if (clean.StartsWith('['))
        {
            int close = clean.IndexOf(']');
            host = close > 1 ? clean[1..close] : "127.0.0.1";
            if (close >= 0 && close + 1 < clean.Length) portS = clean[(close + 1)..].TrimStart(':');
        }
        else
        {
            int idx = clean.LastIndexOf(':');
            if (idx > 0) { host = clean[..idx]; portS = clean[(idx + 1)..]; }
            else host = clean;
        }
        host = string.IsNullOrWhiteSpace(host) ? "127.0.0.1" : host.Trim();
        if (!host.Equals("127.0.0.1", StringComparison.OrdinalIgnoreCase) && !host.Equals("localhost", StringComparison.OrdinalIgnoreCase) && host != "::1")
            host = "127.0.0.1";
        int port = int.TryParse(portS, out var p) && p is >= 1 and <= 65535 ? p : 2942;
        return (host, port);
    }

    public static async Task<List<(string kind, string text)>> DiagnoseAsync(string address, string passphrase)
    {
        var steps = new List<(string, string)>();
        bool scProc = false;
        try { scProc = Process.GetProcessesByName("StarCitizen").Length > 0; } catch { }
        var log = await Task.Run(() => GameLogWatcher.Find(""));
        steps.Add(scProc
            ? ("ok", "1. Star Citizen aktiv" + (log != null ? $" ({Path.GetFileName(Path.GetDirectoryName(log))})" : ""))
            : (log != null ? ("warn", $"1. SC nicht aktiv (Installation gefunden: {Path.GetFileName(Path.GetDirectoryName(log))})") : ("warn", "1. Star Citizen Prozess nicht erkannt")));
        var (host, port) = ParseLoopbackAddr(address);
        bool portOk = false;
        try
        {
            using var tcp = new TcpClient();
            using var cts = new CancellationTokenSource(1500);
            await tcp.ConnectAsync(host, port, cts.Token);
            portOk = tcp.Connected;
        }
        catch { }
        steps.Add(portOk
            ? ("ok", $"2. Telemetrie-Port {host}:{port} erreichbar")
            : ("bad", $"2. Port {host}:{port} geschlossen (SC: Options > Comms/FOIP > Game Telemetry > Yes)"));
        var cleanP = ValidatePassphrase(passphrase);
        steps.Add(string.IsNullOrEmpty(cleanP)
            ? ("bad", "3. Passphrase fehlt oder ungültig (nur ASCII)")
            : (portOk ? ("ok", "3. Passphrase gesetzt & Format gültig") : ("warn", "3. Passphrase gesetzt (wartet auf SC-Port)")));
        return steps;
    }

    public event Action<TelemetryState> StateChanged;
    public event Action<string> StatusChanged;

    public TelemetryClient()
    {
        handler = new SocketsHttpHandler
        {
            EnableMultipleHttp2Connections = true,
            ConnectTimeout = TimeSpan.FromSeconds(5),
            KeepAlivePingDelay = TimeSpan.FromSeconds(15),
            KeepAlivePingTimeout = TimeSpan.FromSeconds(8),
            KeepAlivePingPolicy = HttpKeepAlivePingPolicy.Always,
        };
        http = new HttpClient(handler) { Timeout = Timeout.InfiniteTimeSpan };
    }

    public string Status { get { lock (gate) return status; } }
    public TelemetryState Latest { get { lock (gate) return latest; } }

    public static string ValidatePassphrase(string raw)
    {
        var s = (raw ?? "").Trim();
        if (s.Length == 0 || s.Length > 128) return "";
        foreach (var ch in s) if (ch < 0x20 || ch > 0x7E) return "";
        return s;
    }

    static string CleanLocLeaf(string s)
    {
        var leaf = (s ?? "").Split('>').LastOrDefault() ?? "";
        var stripped = LocParenSuffixRe.Replace(leaf, " ");
        if (!string.IsNullOrWhiteSpace(stripped)) leaf = stripped;
        leaf = GrimAliasRe.Replace(leaf, "grim hex");
        leaf = LocSfxRe.Replace(leaf, " ");
        return LocCleanRe.Replace(leaf.ToLowerInvariant(), " ").Trim();
    }

    public static bool NormLocMatch(string a, string b)
    {
        var sa = a ?? "";
        var sb = b ?? "";
        var ma = LocParenSysRe.Match(sa);
        var mb = LocParenSysRe.Match(sb);
        if (ma.Success && mb.Success && !ma.Groups[1].Value.Equals(mb.Groups[1].Value, StringComparison.OrdinalIgnoreCase))
            return false;
        var na = CleanLocLeaf(sa);
        var nb = CleanLocLeaf(sb);
        if (na.Length == 0 || nb.Length == 0) return false;
        var ca = na.Replace(" ", "");
        var cb = nb.Replace(" ", "");
        if (ca.Length < 3 || cb.Length < 3) return false;
        if (na == nb || ca == cb) return true;
        if (sa.Contains('·') != sb.Contains('·')) return false;
        if (ca.Length < 4 || cb.Length < 4) return false;
        if ((BareBodies.Contains(na) || BareBodies.Contains(ca)) && na != nb) return false;
        if ((BareBodies.Contains(nb) || BareBodies.Contains(cb)) && na != nb) return false;
        return na.Contains(nb, StringComparison.Ordinal) || nb.Contains(na, StringComparison.Ordinal)
            || ca.Contains(cb, StringComparison.Ordinal) || cb.Contains(ca, StringComparison.Ordinal);
    }

    public static JsonObject BuildSyncPayload(TelemetryState st, Config cfg)
    {
        if (st == null || !st.InGame) return null;
        if (!cfg.TelSyncShip && !cfg.TelSyncLoc && !cfg.TelSyncSession && !cfg.TelSyncContract && !cfg.TelSyncBudget)
            return null;
        var o = new JsonObject
        {
            ["speedUnit"] = cfg.TelSpeedUnit == "ms" ? "ms" : "kmh",
        };
        bool any = false;
        if (cfg.TelSyncShip && !string.IsNullOrEmpty(st.Ship))
        {
            o["ship"] = st.Ship;
            o["shipClass"] = st.ShipClass ?? "";
            any = true;
        }
        if (cfg.TelSyncLoc)
        {
            o["phase"] = st.Phase;
            o["qtState"] = st.QtState;
            if (!string.IsNullOrEmpty(st.System)) o["system"] = st.System;
            if (!string.IsNullOrEmpty(st.Loc)) o["loc"] = st.Loc;
            if (st.LocPath != null && st.LocPath.Count > 0)
            {
                var lp = new JsonArray();
                foreach (var p in st.LocPath.Take(6)) lp.Add(p);
                o["locPath"] = lp;
            }
            o["armistice"] = st.Armistice;
            o["landed"] = st.Landed.HasValue ? JsonValue.Create(st.Landed.Value) : null;
            o["doorsOpen"] = st.DoorsOpen.HasValue ? JsonValue.Create(st.DoorsOpen.Value) : null;
            if (st.DoorsLocked.HasValue) o["doorsLocked"] = st.DoorsLocked.Value;
            if (st.Gear is >= 1 and <= 4) o["gear"] = st.Gear switch { 1 => "retracted", 2 => "deploying", 3 => "deployed", _ => "retracting" };
            if (st.Vtol.HasValue) o["vtol"] = st.Vtol.Value;
            if (!string.IsNullOrEmpty(st.MasterMode)) o["masterMode"] = st.MasterMode.ToLowerInvariant();
            if (st.Cruise.HasValue) o["cruise"] = st.Cruise.Value;
            if (st.EnginesOn.HasValue) o["enginesOn"] = st.EnginesOn.Value;
            if (st.ProxWarn) o["proxWarn"] = true;
            if (st.ServerFps.HasValue) o["serverFps"] = Math.Round(st.ServerFps.Value, 1);
            if (!string.IsNullOrEmpty(st.ServerHealth)) o["serverHealth"] = st.ServerHealth switch { "green" => "ok", "amber" => "warn", "red" => "bad", _ => st.ServerHealth };
            if (st.PingMs.HasValue) o["pingMs"] = st.PingMs.Value;
            if (st.LossPct.HasValue) o["lossPct"] = Math.Round(st.LossPct.Value, 1);
            if (!string.IsNullOrEmpty(st.Shard)) o["shard"] = st.Shard;
            if (st.SpeedMs.HasValue && float.IsFinite(st.SpeedMs.Value)) o["speedMs"] = SafeInt(st.SpeedMs.Value);
            if (st.AltM.HasValue && float.IsFinite(st.AltM.Value)) o["altM"] = SafeInt(st.AltM.Value);
            if (st.H2Pct.HasValue) o["h2Pct"] = st.H2Pct.Value;
            if (st.QtPct.HasValue) o["qtPct"] = st.QtPct.Value;
            if (!string.IsNullOrEmpty(st.QtDest)) o["qtDest"] = st.QtDest;
            if (st.QtEta.HasValue && float.IsFinite(st.QtEta.Value)) o["qtEta"] = SafeInt(st.QtEta.Value);
            if (st.QtDistM.HasValue && double.IsFinite(st.QtDistM.Value)) o["qtDistM"] = SafeLong(st.QtDistM.Value);
            any = true;
        }
        if (cfg.TelSyncSession && st.SessionProfit.HasValue) { o["sessionProfit"] = st.SessionProfit.Value; any = true; }
        if (cfg.TelSyncBudget && st.Uec.HasValue) { o["uec"] = st.Uec.Value; any = true; }
        if (cfg.TelSyncContract && st.Contract != null)
        {
            var co = new JsonObject
            {
                ["id"] = st.Contract.Id ?? "",
                ["rev"] = (long)st.Contract.Rev,
                ["title"] = st.Contract.Title ?? "",
                ["giver"] = st.Contract.Giver ?? "",
                ["obj"] = st.Contract.Obj ?? "",
                ["done"] = (long)st.Contract.Done,
                ["total"] = (long)st.Contract.Total,
            };
            if (st.Contract.EndsMs.HasValue) co["endsMs"] = st.Contract.EndsMs.Value;
            o["contract"] = co;
            any = true;
        }
        return any ? o : null;
    }

    static int SafeInt(double v) => double.IsFinite(v) ? (int)Math.Clamp(Math.Round(v), (double)int.MinValue, (double)int.MaxValue) : 0;
    static long SafeLong(double v) => double.IsFinite(v) ? (long)Math.Clamp(Math.Round(v), -9_000_000_000_000_000_000d, 9_000_000_000_000_000_000d) : 0L;

    public void Configure(bool isEnabled, string passphrase, string address = "127.0.0.1:2942")
    {
        var cleanPass = ValidatePassphrase(passphrase);
        var cleanAddr = string.IsNullOrWhiteSpace(address) ? "127.0.0.1:2942" : address.Trim();
        CancellationTokenSource oldSession = null;
        long gen;
        lock (gate)
        {
            if (disposed) return;
            bool changed = isEnabled != enabled || cleanPass != pass || cleanAddr != addr;
            enabled = isEnabled;
            pass = cleanPass;
            addr = cleanAddr;
            gen = ++configGen;
            if (changed)
            {
                oldSession = sessionCts;
                sessionCts = null;
            }
            if (!isEnabled)
            {
                sessionStartUec = null; contractRev = null; contractDet = null; prevPhase = ""; srvHealth.Reset();
            }
            else if (worker == null || worker.IsCompleted)
            {
                try { stopCts?.Dispose(); } catch { }
                stopCts = new CancellationTokenSource();
                var tok = stopCts.Token;
                worker = Task.Run(() => LoopAsync(tok));
            }
        }
        if (oldSession != null)
        {
            try { oldSession.Cancel(); } catch (ObjectDisposedException) { } catch { }
        }
        if (!isEnabled)
        {
            bool stillOff;
            lock (gate) stillOff = !enabled && !disposed && configGen == gen;
            if (stillOff)
            {
                SetStatus("off", gen);
                PublishState(null, gen);
            }
        }
    }

    void SetStatus(string s, long? expectedGen = null)
    {
        lock (gate)
        {
            if (expectedGen.HasValue && configGen != expectedGen.Value) return;
            if (status == s) return;
            status = s;
        }
        try { StatusChanged?.Invoke(s); } catch { }
    }

    void PublishState(TelemetryState st, long? expectedGen = null)
    {
        lock (gate)
        {
            if (expectedGen.HasValue && configGen != expectedGen.Value) return;
            latest = st;
        }
        try { StateChanged?.Invoke(st); } catch { }
    }

    async Task LoopAsync(CancellationToken stopTok)
    {
        int backoffMs = 1500;
        while (!stopTok.IsCancellationRequested)
        {
            bool en; string pw; string ad;
            CancellationTokenSource sessCts = null;
            try
            {
                lock (gate)
                {
                    if (disposed || stopTok.IsCancellationRequested) break;
                    en = enabled; pw = pass; ad = addr;
                    sessCts = CancellationTokenSource.CreateLinkedTokenSource(stopTok);
                    sessionCts = sessCts;
                }
                if (!en)
                {
                    SetStatus("off");
                    try { await Task.Delay(1500, sessCts.Token); } catch { }
                    continue;
                }
                if (string.IsNullOrEmpty(pw))
                {
                    SetStatus("need_pass");
                    try { await Task.Delay(1500, sessCts.Token); } catch { }
                    continue;
                }
                try
                {
                    var (reason, sawLive) = await RunSessionAsync(ad, pw, sessCts.Token);
                    if (sawLive) backoffMs = 1500;
                    if (stopTok.IsCancellationRequested) break;
                    bool stillOn;
                    lock (gate) stillOn = enabled && !disposed;
                    if (!stillOn)
                    {
                        SetStatus("off");
                        PublishState(null);
                        continue;
                    }
                    if (reason == "auth")
                    {
                        SetStatus("auth_err");
                        PublishState(null);
                        backoffMs = 8000;
                    }
                    else
                    {
                        SetStatus("waiting");
                        PublishState(null);
                        backoffMs = reason == "ratelimit" ? 4000
                            : sawLive ? 1500
                            : Math.Min(8000, Math.Max(1500, (int)(backoffMs * 1.35)));
                    }
                }
                catch (OperationCanceledException) when (stopTok.IsCancellationRequested)
                {
                    break;
                }
                catch (OperationCanceledException)
                {
                    backoffMs = 500;
                    continue;
                }
                catch
                {
                    if (stopTok.IsCancellationRequested) break;
                    bool stillOn;
                    lock (gate) stillOn = enabled && !disposed;
                    if (!stillOn) continue;
                    SetStatus("waiting");
                    PublishState(null);
                    backoffMs = Math.Min(8000, (int)(backoffMs * 1.35));
                }
                try { await Task.Delay(backoffMs, sessCts.Token); } catch { }
            }
            catch (ObjectDisposedException)
            {
                break;
            }
            finally
            {
                lock (gate)
                {
                    if (ReferenceEquals(sessionCts, sessCts)) sessionCts = null;
                }
                try { sessCts?.Dispose(); } catch { }
            }
        }
    }

    static string GetGrpcStatus(HttpResponseMessage resp)
    {
        if (resp.Headers.TryGetValues("grpc-status", out var hv))
            foreach (var v in hv) if (!string.IsNullOrEmpty(v)) return v.Trim();
        try
        {
            if (resp.TrailingHeaders.TryGetValues("grpc-status", out var tv))
                foreach (var v in tv) if (!string.IsNullOrEmpty(v)) return v.Trim();
        }
        catch { }
        return null;
    }

    async Task<(string reason, bool sawLive)> RunSessionAsync(string address, string passphrase, CancellationToken ct)
    {
        var (host, port) = ParseLoopbackAddr(address);
        string uriHost = host.Contains(':') ? $"[{host}]" : host;
        lock (gate) { contractRev = null; contractDet = null; prevPhase = ""; srvHealth.Reset(); }

        using var req = new HttpRequestMessage(HttpMethod.Post, $"http://{uriHost}:{port}/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream")
        {
            Version = HttpVersion.Version20,
            VersionPolicy = HttpVersionPolicy.RequestVersionExact,
            Content = new ByteArrayContent(new byte[] { 0, 0, 0, 0, 0 }),
        };
        req.Content.Headers.ContentType = new MediaTypeHeaderValue("application/grpc");
        req.Headers.TryAddWithoutValidation("te", "trailers");
        req.Headers.TryAddWithoutValidation("grpc-accept-encoding", "identity,gzip");
        req.Headers.TryAddWithoutValidation("authorization", "Bearer " + passphrase);

        using var resp = await http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead, ct);
        var initGs = GetGrpcStatus(resp);
        if (initGs != null && initGs != "0")
            return (initGs == "16" ? "auth" : initGs == "8" ? "ratelimit" : "closed", false);
        if (resp.StatusCode == HttpStatusCode.Unauthorized) return ("auth", false);
        if (resp.StatusCode == HttpStatusCode.TooManyRequests) return ("ratelimit", false);
        if (!resp.IsSuccessStatusCode)
            return ("closed", false);

        bool IsActive()
        {
            if (ct.IsCancellationRequested) return false;
            lock (gate) return enabled && !disposed;
        }
        if (!IsActive()) return ("closed", false);
        SetStatus("connected");
        await using var stream = await resp.Content.ReadAsStreamAsync(ct);
        var hdr = new byte[5];
        // Reusable receive buffer eliminates 20 Hz heap byte[] allocations on uncompressed frames
        var msgBuf = new byte[4096];
        long lastEmitMs = 0;
        string lastSig = null;
        bool sawLive = false;

        while (!ct.IsCancellationRequested)
        {
            if (!await ReadExactAsync(stream, hdr, 5, ct)) break;
            byte comp = hdr[0];
            if (comp > 1) break;
            uint mlen = BinaryPrimitives.ReadUInt32BigEndian(hdr.AsSpan(1, 4));
            if (mlen > 1048576) break;
            if (mlen > msgBuf.Length) msgBuf = new byte[Math.Min(1048576, Math.Max((int)mlen, msgBuf.Length * 2))];
            if (mlen > 0 && !await ReadExactAsync(stream, msgBuf, (int)mlen, ct)) break;

            if (!IsActive()) break;
            RawFrame f;
            if (comp == 1)
            {
                try
                {
                    using var ms = new MemoryStream(msgBuf, 0, (int)mlen, writable: false);
                    using var gz = new GZipStream(ms, CompressionMode.Decompress);
                    using var dst = new MemoryStream();
                    var tmp = new byte[4096];
                    int rd, total = 0;
                    while ((rd = gz.Read(tmp, 0, tmp.Length)) > 0)
                    {
                        total += rd;
                        if (total > 2 * 1024 * 1024) throw new InvalidDataException("gzip frame too large");
                        dst.Write(tmp, 0, rd);
                    }
                    f = DecodeFrame(dst.GetBuffer().AsSpan(0, (int)dst.Length));
                }
                catch (InvalidDataException) { break; }
                catch { continue; }
            }
            else
            {
                f = DecodeFrame(msgBuf.AsSpan(0, (int)mlen));
            }
            var st = AbsorbFrame(f);
            sawLive = true;
            long nowMs = Environment.TickCount64;
            var sig = $"{st.Phase}|{st.InMenu}|{st.InCombat}|{st.Ship}|{st.Loc}|{st.QtState}";
            if (sig != lastSig || nowMs - lastEmitMs >= 200)
            {
                lastSig = sig;
                lastEmitMs = nowMs;
                if (!IsActive()) break;
                SetStatus("live");
                PublishState(st);
            }
        }

        var trailGs = GetGrpcStatus(resp);
        if (trailGs != null && trailGs != "0")
            return (trailGs == "16" ? "auth" : trailGs == "8" ? "ratelimit" : "closed", sawLive);
        return ("closed", sawLive);
    }

    static async Task<bool> ReadExactAsync(Stream s, byte[] buf, int count, CancellationToken ct)
    {
        int got = 0;
        while (got < count)
        {
            int n = await s.ReadAsync(buf.AsMemory(got, count - got), ct);
            if (n <= 0) return false;
            got += n;
        }
        return true;
    }

    // ---- Protobuf wire decoder (exact field tags from CIG types.proto)
    struct RawFrame
    {
        public ulong Seq;
        public int GameState;
        public bool MenuOpen;
        public bool HasDebug;
        public float? ServerFps, PingMs, LossPct;
        public int? ServerHitches;
        public string ShardName;
        public bool HasVehicle;
        public string Ship, ShipClass;
        public int ShipType;
        public bool? DoorsOpen, DoorsLocked;
        public int AnnProx, AnnHit, AnnMisl;
        public float? Health, Shield;
        public List<float> ShieldFaces;
        public int MasterMode;
        public bool? EnginesOn, ShieldsOn, WeaponsOn;
        public bool? IsLanded, Vtol, Cruise;
        public int GearState;
        public float? SpeedMs, H2Fuel, QtFuel, AltM, RadarAltM, BoostPct;
        public float Atmo;
        public int? Decoy, Noise;
        public int QtState;
        public float QtSpool, QtCalib;
        public string QtDest;
        public float? QtEta;
        public double? QtDistM;
        public bool HasActor;
        public int Locomotion, CrewRole, OpMode, CrimeStat;
        public float? O2Pct, Grav, ExtTemp, RadRate;
        public bool? Breathable;
        public long? Uec;
        public List<string> LocPath;
        public string Jurisdiction;
        public bool Armistice;
        public bool HasContract;
        public uint ContractRev;
        public TelemetryContract ContractDetails;
    }

    static bool DecAvailActive(ReadOnlySpan<byte> buf)
    {
        bool act = false;
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (wt == 0 && fn == 2) { if (!ReadVarint(buf, ref pos, out var v)) break; act = v != 0; }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
        return act;
    }

    static float? DecGaugePct(ReadOnlySpan<byte> buf)
    {
        float? cur = null, mx = null;
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (wt == 5 && (fn == 1 || fn == 2)) { if (pos + 4 > buf.Length) break; var v = ReadF32(buf, ref pos); if (fn == 1) cur = v; else mx = v; }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
        if (!cur.HasValue && mx.HasValue && mx.Value > 0f) cur = 0f;
        if (!cur.HasValue) return null;
        if (mx.HasValue && mx.Value > 0f) return Math.Clamp(cur.Value / mx.Value * 100f, 0f, 100f);
        return Math.Clamp(cur.Value <= 1.05f ? cur.Value * 100f : cur.Value, 0f, 100f);
    }

    static bool ReadVarint(ReadOnlySpan<byte> buf, ref int pos, out ulong val)
    {
        val = 0; int shift = 0;
        while (pos < buf.Length)
        {
            byte b = buf[pos++];
            val |= (ulong)(b & 0x7F) << shift;
            if ((b & 0x80) == 0) return true;
            shift += 7;
            if (shift > 63) return false;
        }
        return false;
    }

    static bool SkipField(ReadOnlySpan<byte> buf, ref int pos, int wt)
    {
        if (wt == 0) return ReadVarint(buf, ref pos, out _);
        if (wt == 1) { if (pos + 8 > buf.Length) return false; pos += 8; return true; }
        if (wt == 2) { if (!ReadVarint(buf, ref pos, out var ln)) return false; if (ln > (ulong)(buf.Length - pos)) return false; pos += (int)ln; return true; }
        if (wt == 5) { if (pos + 4 > buf.Length) return false; pos += 4; return true; }
        return false;
    }

    static bool ReadBytes(ReadOnlySpan<byte> buf, ref int pos, out ReadOnlySpan<byte> slice)
    {
        slice = default;
        if (!ReadVarint(buf, ref pos, out var ln)) return false;
        if (ln > (ulong)(buf.Length - pos)) return false;
        slice = buf.Slice(pos, (int)ln);
        pos += (int)ln;
        return true;
    }

    static float ReadF32(ReadOnlySpan<byte> buf, ref int pos)
    {
        var v = BinaryPrimitives.ReadSingleLittleEndian(buf.Slice(pos, 4));
        pos += 4;
        return float.IsFinite(v) ? v : 0f;
    }

    static double ReadF64(ReadOnlySpan<byte> buf, ref int pos)
    {
        var v = BinaryPrimitives.ReadDoubleLittleEndian(buf.Slice(pos, 8));
        pos += 8;
        return double.IsFinite(v) ? v : 0d;
    }

    static string DecLocName(ReadOnlySpan<byte> buf)
    {
        string lid = "", disp = "";
        int pos = 0;
        while (pos < buf.Length)
        {
            if (!ReadVarint(buf, ref pos, out var tag)) break;
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (wt == 2 && (fn == 1 || fn == 2))
            {
                if (!ReadBytes(buf, ref pos, out var sl)) break;
                var s = Encoding.UTF8.GetString(sl);
                if (fn == 1) lid = s; else disp = s;
            }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
        return !string.IsNullOrEmpty(disp) ? disp : lid;
    }

    static TelemetryContract DecContractDetails(ReadOnlySpan<byte> buf)
    {
        var c = new TelemetryContract();
        int pos = 0;
        while (pos < buf.Length)
        {
            if (!ReadVarint(buf, ref pos, out var tag)) break;
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (wt == 2 && fn is 1 or 2 or 3 or 4)
            {
                if (!ReadBytes(buf, ref pos, out var sl)) break;
                if (fn == 1) c.Id = Encoding.UTF8.GetString(sl);
                else if (fn == 2) c.Title = Encoding.UTF8.GetString(sl);
                else if (fn == 3) c.Giver = Encoding.UTF8.GetString(sl);
                else if (fn == 4)
                {
                    int opos = 0;
                    string otxt = "";
                    while (opos < sl.Length)
                    {
                        if (!ReadVarint(sl, ref opos, out var otag)) break;
                        int ofn = (int)(otag >> 3), owt = (int)(otag & 7);
                        if (ofn == 1 && owt == 2) { if (!ReadBytes(sl, ref opos, out var osl)) break; otxt = Encoding.UTF8.GetString(osl).Trim(); }
                        else if (!SkipField(sl, ref opos, owt)) break;
                    }
                    if (!string.IsNullOrEmpty(otxt))
                    {
                        c.Objs.Add(otxt);
                        if (string.IsNullOrEmpty(c.Obj)) c.Obj = otxt;
                    }
                }
            }
            else if (wt == 0 && (fn == 5 || fn == 6 || fn == 7))
            {
                if (!ReadVarint(buf, ref pos, out var v)) break;
                if (fn == 5) c.Done = (uint)v; else if (fn == 6) c.Total = (uint)v; else c.EndsMs = unchecked((long)v);
            }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
        return c;
    }

    static RawFrame DecodeFrame(ReadOnlySpan<byte> buf)
    {
        var f = new RawFrame { LocPath = new List<string>(), ShieldFaces = new List<float>() };
        int pos = 0;
        while (pos < buf.Length)
        {
            if (!ReadVarint(buf, ref pos, out var tag)) break;
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (wt != 2) { if (!SkipField(buf, ref pos, wt)) break; continue; }
            if (!ReadBytes(buf, ref pos, out var sl)) break;

            if (fn == 1)
            {
                int p = 0;
                while (p < sl.Length && ReadVarint(sl, ref p, out var ht))
                {
                    int hfn = (int)(ht >> 3), hwt = (int)(ht & 7);
                    if (hfn == 1 && hwt == 0) { if (!ReadVarint(sl, ref p, out var seq)) break; f.Seq = seq; }
                    else if (!SkipField(sl, ref p, hwt)) break;
                }
            }
            else if (fn == 3) DecodeVehicle(sl, ref f);
            else if (fn == 4) DecodeWeapons(sl, ref f);
            else if (fn == 6) DecodeActor(sl, ref f);
            else if (fn == 9) DecodeGame(sl, ref f);
        }
        return f;
    }

    static void DecodeWeapons(ReadOnlySpan<byte> buf, ref RawFrame f)
    {
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (fn == 5 && wt == 2)
            {
                if (!ReadBytes(buf, ref pos, out var sl)) break;
                int p = 0, ct = 0, amt = 0;
                while (p < sl.Length && ReadVarint(sl, ref p, out var ctTag))
                {
                    int cfn = (int)(ctTag >> 3), cwt = (int)(ctTag & 7);
                    if (cwt == 0 && (cfn == 1 || cfn == 2))
                    {
                        if (!ReadVarint(sl, ref p, out var v)) break;
                        if (cfn == 1) ct = (int)v; else amt = (int)v;
                    }
                    else if (!SkipField(sl, ref p, cwt)) break;
                }
                if (ct == 1) f.Decoy = amt;
                else if (ct == 2) f.Noise = amt;
            }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
    }

    static void DecodeVehicle(ReadOnlySpan<byte> buf, ref RawFrame f)
    {
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (fn == 2 && wt == 2)
            {
                if (!ReadBytes(buf, ref pos, out var sl)) break;
                f.HasVehicle = true;
                f.Health ??= 0f;
                int p = 0;
                while (p < sl.Length && ReadVarint(sl, ref p, out var st))
                {
                    int sfn = (int)(st >> 3), swt = (int)(st & 7);
                    if (swt == 2 && (sfn == 1 || sfn == 2))
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        var str = Encoding.UTF8.GetString(sv);
                        if (sfn == 1) f.Ship = str; else f.ShipClass = str;
                    }
                    else if (swt == 0 && sfn == 4)
                    {
                        if (!ReadVarint(sl, ref p, out var stv)) break;
                        f.ShipType = (int)stv;
                    }
                    else if (swt == 2 && sfn == 6)
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        int dp = 0;
                        while (dp < sv.Length && ReadVarint(sv, ref dp, out var dt))
                        {
                            int dfn = (int)(dt >> 3), dwt = (int)(dt & 7);
                            if (dfn == 1 && dwt == 0) { if (!ReadVarint(sv, ref dp, out var dv)) break; f.DoorsOpen = dv == 1; }
                            else if (dfn == 2 && dwt == 0) { if (!ReadVarint(sv, ref dp, out var lv)) break; f.DoorsLocked = lv == 2; }
                            else if (!SkipField(sv, ref dp, dwt)) break;
                        }
                    }
                    else if (swt == 2 && sfn == 7)
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        int ap = 0;
                        while (ap < sv.Length && ReadVarint(sv, ref ap, out var at))
                        {
                            int afn = (int)(at >> 3), awt = (int)(at & 7);
                            if (awt == 0 && (afn == 8 || afn == 9 || afn == 10))
                            {
                                if (!ReadVarint(sv, ref ap, out var av)) break;
                                if (afn == 8) f.AnnProx = (int)av;
                                else if (afn == 9) f.AnnHit = (int)av;
                                else f.AnnMisl = (int)av;
                            }
                            else if (!SkipField(sv, ref ap, awt)) break;
                        }
                    }
                    else if (swt == 2 && sfn == 8)
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        f.IsLanded ??= false;
                        DecodeFlight(sv, ref f);
                    }
                    else if (swt == 2 && sfn == 9)
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        // SC 5.0 VehiclePowerState: uint32 Pips (2=thrusters, 3=weapons, 8=shield_emitter, 9=shield_gen)
                        f.EnginesOn = false; f.WeaponsOn = false; f.ShieldsOn = false;
                        int pp = 0;
                        while (pp < sv.Length && ReadVarint(sv, ref pp, out var pt))
                        {
                            int pfn = (int)(pt >> 3), pwt = (int)(pt & 7);
                            if (pwt == 0)
                            {
                                if (!ReadVarint(sv, ref pp, out var pv)) break;
                                if (pfn == 2) f.EnginesOn = pv != 0;
                                else if (pfn == 3) f.WeaponsOn = pv != 0;
                                else if (pfn is 8 or 9 && pv != 0) f.ShieldsOn = true;
                            }
                            else if (pwt == 2)
                            {
                                if (!ReadBytes(sv, ref pp, out var ev)) break;
                                if (pfn == 2) f.EnginesOn = DecAvailActive(ev);
                                else if (pfn == 3) f.ShieldsOn = DecAvailActive(ev);
                                else if (pfn == 4) f.WeaponsOn = DecAvailActive(ev);
                            }
                            else if (!SkipField(sv, ref pp, pwt)) break;
                        }
                    }
                    else if (swt == 2 && sfn == 10)
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        f.Shield ??= 0f;
                        int sp = 0;
                        while (sp < sv.Length && ReadVarint(sv, ref sp, out var sht))
                        {
                            int shfn = (int)(sht >> 3), shwt = (int)(sht & 7);
                            if (shfn == 1 && shwt == 5) { if (sp + 4 > sv.Length) break; f.Shield = Math.Clamp(ReadF32(sv, ref sp), 0f, 1f); }
                            else if (shfn == 2 && shwt == 5) { if (sp + 4 > sv.Length) break; f.ShieldFaces.Add(Math.Clamp(ReadF32(sv, ref sp), 0f, 1f)); }
                            else if (shfn == 2 && shwt == 2)
                            {
                                if (!ReadBytes(sv, ref sp, out var fsl)) break;
                                int fp = 0;
                                while (fp + 4 <= fsl.Length) f.ShieldFaces.Add(Math.Clamp(ReadF32(fsl, ref fp), 0f, 1f));
                            }
                            else if (!SkipField(sv, ref sp, shwt)) break;
                        }
                    }
                    else if (swt == 5 && sfn == 11)
                    {
                        if (p + 4 > sl.Length) break;
                        f.Health = Math.Clamp(ReadF32(sl, ref p), 0f, 1f);
                    }
                    else if (swt == 2 && sfn == 12)
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        int mp = 0;
                        while (mp < sv.Length && ReadVarint(sv, ref mp, out var mt))
                        {
                            int mfn = (int)(mt >> 3), mwt = (int)(mt & 7);
                            if (mfn == 1 && mwt == 0) { if (!ReadVarint(sv, ref mp, out var mv)) break; f.MasterMode = (int)mv; }
                            else if (!SkipField(sv, ref mp, mwt)) break;
                        }
                    }
                    else if (swt == 2 && sfn == 13)
                    {
                        if (!ReadBytes(sl, ref p, out var sv)) break;
                        DecodeQuantum(sv, ref f);
                    }
                    else if (!SkipField(sl, ref p, swt)) break;
                }
            }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
    }

    static void DecodeFlight(ReadOnlySpan<byte> buf, ref RawFrame f)
    {
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (wt != 2) { if (!SkipField(buf, ref pos, wt)) break; continue; }
            if (!ReadBytes(buf, ref pos, out var sl)) break;
            if (fn == 1)
            {
                f.IsLanded ??= false;
                int p = 0;
                while (p < sl.Length && ReadVarint(sl, ref p, out var st))
                {
                    int sfn = (int)(st >> 3), swt = (int)(st & 7);
                    if (sfn == 1 && swt == 0) { if (!ReadVarint(sl, ref p, out var v)) break; f.IsLanded = v != 0; }
                    else if (sfn == 2 && swt == 0) { if (!ReadVarint(sl, ref p, out var gv)) break; f.GearState = (int)gv; }
                    else if (sfn == 3 && swt == 0) { if (!ReadVarint(sl, ref p, out var vv)) break; if (vv != 0) f.Vtol = vv is 2 or 3; }
                    else if (!SkipField(sl, ref p, swt)) break;
                }
            }
            else if (fn == 2)
            {
                int p = 0;
                while (p < sl.Length && ReadVarint(sl, ref p, out var st))
                {
                    int sfn = (int)(st >> 3), swt = (int)(st & 7);
                    if (sfn == 5 && swt == 2) { if (!ReadBytes(sl, ref p, out var cv)) break; f.Cruise = DecAvailActive(cv); }
                    else if (!SkipField(sl, ref p, swt)) break;
                }
            }
            else if (fn == 3)
            {
                f.SpeedMs ??= 0f;
                f.H2Fuel ??= 0f;
                f.QtFuel ??= 0f;
                f.AltM ??= 0f;
                int p = 0;
                while (p < sl.Length && ReadVarint(sl, ref p, out var it))
                {
                    int ifn = (int)(it >> 3), iwt = (int)(it & 7);
                    if (iwt == 5)
                    {
                        if (p + 4 > sl.Length) break;
                        float fv = ReadF32(sl, ref p);
                        if (ifn == 1) f.SpeedMs = Math.Max(0f, fv);
                        else if (ifn == 2) f.H2Fuel = Math.Clamp(fv, 0f, 1f);
                        else if (ifn == 3) f.QtFuel = Math.Clamp(fv, 0f, 1f);
                        else if (ifn == 6) f.AltM = fv;
                        else if (ifn == 7) f.RadarAltM = fv;
                        else if (ifn == 9) f.Atmo = Math.Max(0f, fv);
                    }
                    else if (ifn == 5 && iwt == 2)
                    {
                        if (!ReadBytes(sl, ref p, out var bsl)) break;
                        int bp = 0;
                        while (bp < bsl.Length && ReadVarint(bsl, ref bp, out var bt))
                        {
                            int bfn = (int)(bt >> 3), bwt = (int)(bt & 7);
                            if (bfn == 3 && bwt == 5)
                            {
                                if (bp + 4 > bsl.Length) break;
                                var bv = ReadF32(bsl, ref bp);
                                f.BoostPct = Math.Clamp(bv <= 1.05f ? bv * 100f : bv, 0f, 100f);
                            }
                            else if (!SkipField(bsl, ref bp, bwt)) break;
                        }
                    }
                    else if (!SkipField(sl, ref p, iwt)) break;
                }
            }
        }
    }

    static void DecodeQuantum(ReadOnlySpan<byte> buf, ref RawFrame f)
    {
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (fn == 1 && wt == 0) { if (!ReadVarint(buf, ref pos, out var v)) break; f.QtState = (int)v; }
            else if (fn == 2 && wt == 5) { if (pos + 4 > buf.Length) break; f.QtSpool = Math.Clamp(ReadF32(buf, ref pos), 0f, 1f); }
            else if (fn == 3 && wt == 5) { if (pos + 4 > buf.Length) break; f.QtCalib = Math.Clamp(ReadF32(buf, ref pos), 0f, 1f); }
            else if (fn == 4 && wt == 2) { if (!ReadBytes(buf, ref pos, out var sl)) break; f.QtDest = DecLocName(sl); }
            else if (fn == 5 && wt == 5) { if (pos + 4 > buf.Length) break; f.QtEta = Math.Max(0f, ReadF32(buf, ref pos)); }
            else if (fn == 6 && wt == 1) { if (pos + 8 > buf.Length) break; f.QtDistM = Math.Max(0d, ReadF64(buf, ref pos)); }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
    }

    static void DecodeActor(ReadOnlySpan<byte> buf, ref RawFrame f)
    {
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (fn == 1 && wt == 2)
            {
                if (!ReadBytes(buf, ref pos, out var vsl)) break;
                int vp = 0;
                while (vp < vsl.Length && ReadVarint(vsl, ref vp, out var vt))
                {
                    int vfn = (int)(vt >> 3), vwt = (int)(vt & 7);
                    if (vfn == 2 && vwt == 2) { if (!ReadBytes(vsl, ref vp, out var osl)) break; f.O2Pct = DecGaugePct(osl); }
                    else if (vfn == 7 && vwt == 5) { if (vp + 4 > vsl.Length) break; f.Grav = ReadF32(vsl, ref vp); }
                    else if (!SkipField(vsl, ref vp, vwt)) break;
                }
            }
            else if (fn == 2 && wt == 2)
            {
                if (!ReadBytes(buf, ref pos, out var sl)) break;
                f.HasActor = true;
                f.Uec ??= 0L;
                int p = 0;
                while (p < sl.Length && ReadVarint(sl, ref p, out var st))
                {
                    int sfn = (int)(st >> 3), swt = (int)(st & 7);
                    if (swt == 0)
                    {
                        if (!ReadVarint(sl, ref p, out var v)) break;
                        if (sfn == 1) f.Locomotion = (int)v;
                        else if (sfn == 2) f.CrewRole = (int)v;
                        else if (sfn == 4) f.Uec = unchecked((long)v);
                        else if (sfn == 5) f.OpMode = (int)v;
                        else if (sfn == 8) f.CrimeStat = (int)v;
                    }
                    else if (swt == 2 && sfn == 6)
                    {
                        if (!ReadBytes(sl, ref p, out var lsl)) break;
                        int lp = 0;
                        while (lp < lsl.Length && ReadVarint(lsl, ref lp, out var lt))
                        {
                            int lfn = (int)(lt >> 3), lwt = (int)(lt & 7);
                            if (lfn == 1 && lwt == 2)
                            {
                                if (!ReadBytes(lsl, ref lp, out var nsl)) break;
                                var nm = DecLocName(nsl);
                                if (!string.IsNullOrEmpty(nm)) f.LocPath.Add(nm);
                            }
                            else if (lfn == 2 && lwt == 2)
                            {
                                if (!ReadBytes(lsl, ref lp, out var jsl)) break;
                                f.Jurisdiction = DecLocName(jsl);
                            }
                            else if (lfn == 3 && lwt == 0)
                            {
                                if (!ReadVarint(lsl, ref lp, out var av)) break;
                                f.Armistice = av != 0;
                            }
                            else if (!SkipField(lsl, ref lp, lwt)) break;
                        }
                    }
                    else if (swt == 2 && sfn == 7)
                    {
                        if (!ReadBytes(sl, ref p, out var csl)) break;
                        f.HasContract = true;
                        int cp = 0;
                        while (cp < csl.Length && ReadVarint(csl, ref cp, out var ct))
                        {
                            int cfn = (int)(ct >> 3), cwt = (int)(ct & 7);
                            if (cfn == 1 && cwt == 0) { if (!ReadVarint(csl, ref cp, out var cv)) break; f.ContractRev = (uint)cv; }
                            else if (cfn == 2 && cwt == 2) { if (!ReadBytes(csl, ref cp, out var dsl)) break; f.ContractDetails = DecContractDetails(dsl); }
                            else if (!SkipField(csl, ref cp, cwt)) break;
                        }
                    }
                    else if (!SkipField(sl, ref p, swt)) break;
                }
            }
            else if (fn == 3 && wt == 2)
            {
                if (!ReadBytes(buf, ref pos, out var esl)) break;
                bool envPresent = true;
                bool breath = false;
                int ep = 0;
                while (ep < esl.Length && ReadVarint(esl, ref ep, out var et))
                {
                    int efn = (int)(et >> 3), ewt = (int)(et & 7);
                    if (efn == 1 && ewt == 5) { if (ep + 4 > esl.Length) break; f.ExtTemp = ReadF32(esl, ref ep); }
                    else if (efn == 2 && ewt == 5) { if (ep + 4 > esl.Length) break; f.RadRate = ReadF32(esl, ref ep); }
                    else if (efn == 3 && ewt == 0) { if (!ReadVarint(esl, ref ep, out var bv)) break; breath = bv != 0; }
                    else if (!SkipField(esl, ref ep, ewt)) break;
                }
                if (envPresent)
                {
                    f.ExtTemp ??= 0f;
                    if (breath || f.ExtTemp.Value > -265f) f.Breathable = breath;
                }
            }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
    }

    static void DecodeGame(ReadOnlySpan<byte> buf, ref RawFrame f)
    {
        int pos = 0;
        while (pos < buf.Length && ReadVarint(buf, ref pos, out var tag))
        {
            int fn = (int)(tag >> 3), wt = (int)(tag & 7);
            if (wt == 0 && (fn == 1 || fn == 2))
            {
                if (!ReadVarint(buf, ref pos, out var v)) break;
                if (fn == 1) f.GameState = (int)v;
                else if (fn == 2) f.MenuOpen = v != 0;
            }
            else if (fn == 5 && wt == 2)
            {
                if (!ReadBytes(buf, ref pos, out var dsl)) break;
                f.HasDebug = true;
                int dp = 0;
                while (dp < dsl.Length && ReadVarint(dsl, ref dp, out var dt))
                {
                    int dfn = (int)(dt >> 3), dwt = (int)(dt & 7);
                    if (dfn == 7 && dwt == 2)
                    {
                        if (!ReadBytes(dsl, ref dp, out var nsl)) break;
                        if (nsl.Length > 0) f.LossPct ??= 0f;
                        int np = 0;
                        while (np < nsl.Length && ReadVarint(nsl, ref np, out var nt))
                        {
                            int nfn = (int)(nt >> 3), nwt = (int)(nt & 7);
                            if (nfn == 1 && nwt == 5) { if (np + 4 > nsl.Length) break; f.PingMs = ReadF32(nsl, ref np); }
                            else if (nfn == 2 && nwt == 5) { if (np + 4 > nsl.Length) break; f.LossPct = ReadF32(nsl, ref np); }
                            else if (!SkipField(nsl, ref np, nwt)) break;
                        }
                    }
                    else if (dfn == 8 && dwt == 2)
                    {
                        if (!ReadBytes(dsl, ref dp, out var svsl)) break;
                        f.ServerFps ??= 0f; f.ServerHitches ??= 0;
                        int svp = 0;
                        while (svp < svsl.Length && ReadVarint(svsl, ref svp, out var svt))
                        {
                            int svfn = (int)(svt >> 3), svwt = (int)(svt & 7);
                            if (svfn == 1 && svwt == 5) { if (svp + 4 > svsl.Length) break; f.ServerFps = ReadF32(svsl, ref svp); }
                            else if (svfn == 4 && svwt == 0) { if (!ReadVarint(svsl, ref svp, out var hv)) break; f.ServerHitches = (int)hv; }
                            else if (!SkipField(svsl, ref svp, svwt)) break;
                        }
                    }
                    else if (dfn == 11 && dwt == 2)
                    {
                        if (!ReadBytes(dsl, ref dp, out var shsl)) break;
                        f.ShardName = Encoding.UTF8.GetString(shsl);
                    }
                    else if (!SkipField(dsl, ref dp, dwt)) break;
                }
            }
            else if (!SkipField(buf, ref pos, wt)) break;
        }
    }

    static string InferSystem(List<string> path, string jur)
    {
        // Root-Knoten im Hierarchie-Pfad gewinnt immer (z.B. Stanton System > Pyro Gateway = Stanton!)
        if (path != null)
        {
            foreach (var seg in path)
            {
                var s = (seg ?? "").Trim().ToLowerInvariant();
                if (s.Length == 0 || s.Contains("gateway") || s.Contains("jump point") || s.Contains("jumppoint")) continue;
                if (s.Contains("stanton")) return "Stanton";
                if (s.Contains("pyro")) return "Pyro";
                if (NyxWordRe.IsMatch(s) || s.Contains("levski") || s.Contains("delamar")) return "Nyx";
            }
        }
        var joined = (string.Join(" ", path ?? new List<string>()) + " " + (jur ?? "")).ToLowerInvariant();
        var cleaned = SysGwStripRe.Replace(joined, " ");
        if (cleaned.Contains("stanton") || cleaned.Contains("hurston") || cleaned.Contains("crusader") || cleaned.Contains("arccorp") || cleaned.Contains("microtech"))
            return "Stanton";
        if (cleaned.Contains("pyro")) return "Pyro";
        if (NyxWordRe.IsMatch(cleaned) || cleaned.Contains("levski") || cleaned.Contains("delamar")) return "Nyx";
        return "";
    }

    static string ComputePhase(RawFrame f, string prev)
    {
        if (f.GameState != 3) return "loading";
        bool seated = f.HasVehicle && f.Locomotion == 3;
        if (!seated) return "ground";
        bool groundVeh = f.ShipType is 2 or 3 or 4;
        if (f.OpMode == 7 && (f.IsLanded != true || groundVeh)) return "mining";
        if (f.OpMode == 11 && f.IsLanded != true) return "salvage";
        if (groundVeh || f.IsLanded == true) return "ground";
        if (f.QtState is 3 or 4) return "qt";
        float speedMs = f.SpeedMs ?? 0f;
        bool inAtmo, lowPlanet;
        // Schmitt-Hysterese verhindert atmo<->orbit Flackern an der 25 km Grenze
        if (prev == "atmo")
        {
            inAtmo = f.Atmo > 0.0005f;
            lowPlanet = f.AltM.HasValue && f.AltM.Value < 28000f && (!f.RadarAltM.HasValue || f.RadarAltM.Value < 17000f);
        }
        else
        {
            inAtmo = f.Atmo > 0.002f;
            lowPlanet = f.AltM.HasValue && f.AltM.Value < 25000f && (!f.RadarAltM.HasValue || f.RadarAltM.Value < 15000f);
        }
        bool nearStation = f.Armistice && speedMs < 95f && (!f.AltM.HasValue || f.AltM.Value < 8000f);
        return (inAtmo || lowPlanet || nearStation) ? "atmo" : "orbit";
    }

    TelemetryState AbsorbFrame(RawFrame f)
    {
        long? startUec;
        TelemetryContract cSnap;
        string srvTier;
        string phase;
        lock (gate)
        {
            // CIG ContractLatch: details are sent once per revision; retain until untracked
            if (!f.HasActor || !f.HasContract)
            {
                contractRev = null;
                contractDet = null;
            }
            else if (f.ContractDetails != null)
            {
                contractRev = f.ContractRev;
                f.ContractDetails.Rev = f.ContractRev;
                contractDet = f.ContractDetails;
            }
            else if (contractRev != f.ContractRev)
            {
                contractRev = f.ContractRev;
                contractDet = null;
            }

            if (f.Uec.HasValue && f.GameState == 3 && !sessionStartUec.HasValue)
                sessionStartUec = f.Uec.Value;

            startUec = sessionStartUec;
            cSnap = contractDet != null ? new TelemetryContract
            {
                Id = contractDet.Id, Rev = contractDet.Rev, Title = contractDet.Title,
                Giver = contractDet.Giver, Obj = contractDet.Obj, Objs = new List<string>(contractDet.Objs ?? new()),
                Done = contractDet.Done, Total = contractDet.Total, EndsMs = contractDet.EndsMs,
            } : null;
            srvTier = srvHealth.Update(f.HasDebug, f.ServerFps, f.ServerHitches, f.LossPct, f.ShardName, f.QtState);
            phase = ComputePhase(f, prevPhase);
            prevPhase = phase;
        }

        bool inGame = f.GameState == 3;
        // Echtes Gefecht nur bei aktivem Treffer- oder Raketen-Alarm (op_mode 3/4/5 ist in SC 5.0 normaler SCM-Flug!)
        bool inCombat = f.AnnHit >= 3 || f.AnnMisl >= 3;
        bool seated = f.HasVehicle && f.Locomotion == 3;
        bool isPilot = seated && f.CrewRole is 0 or 1;
        float speedMs = f.SpeedMs ?? 0f;

        string qtName = f.QtState switch { 2 => "idle", 3 => "aligning", 4 => "traveling", 5 => "cooldown", _ => "off" };
        string mmName = f.MasterMode switch { 1 => "NAV", 2 => "SCM", 3 => "STEALTH", _ => "" };
        string loc = f.LocPath.Count > 0 ? f.LocPath[^1] : "";
        return new TelemetryState
        {
            Seq = f.Seq,
            InGame = inGame,
            InMenu = f.MenuOpen,
            InCombat = inCombat,
            InShip = seated,
            CrewRole = f.CrewRole,
            IsPilot = isPilot,
            Phase = phase,
            InAtmo = seated && f.Atmo > 0.002f,
            Ship = f.Ship ?? "",
            ShipClass = f.ShipClass ?? "",
            System = InferSystem(f.LocPath, f.Jurisdiction),
            Loc = loc,
            LocPath = f.LocPath,
            Armistice = f.Armistice,
            Landed = f.IsLanded,
            DoorsOpen = f.DoorsOpen,
            DoorsLocked = f.DoorsLocked,
            Gear = f.GearState,
            Vtol = f.Vtol,
            Cruise = f.Cruise,
            EnginesOn = f.EnginesOn,
            ShieldsOn = f.ShieldsOn,
            WeaponsOn = f.WeaponsOn,
            MasterMode = mmName,
            ProxWarn = f.AnnProx >= 3,
            Hit = f.AnnHit >= 3,
            Misl = f.AnnMisl >= 3,
            SpeedMs = seated ? speedMs : null,
            AltM = seated ? f.AltM : null,
            RadarAltM = seated ? f.RadarAltM : null,
            Atmo = seated ? f.Atmo : 0f,
            H2Pct = f.H2Fuel.HasValue ? (int)Math.Round(f.H2Fuel.Value * 100f) : null,
            QtPct = f.QtFuel.HasValue ? (int)Math.Round(f.QtFuel.Value * 100f) : null,
            BoostPct = f.BoostPct.HasValue ? (int)Math.Round(f.BoostPct.Value) : null,
            Decoy = f.Decoy,
            Noise = f.Noise,
            HealthPct = f.Health.HasValue ? (int)Math.Round(f.Health.Value * 100f) : null,
            ShieldPct = f.Shield.HasValue ? (int)Math.Round(f.Shield.Value * 100f) : null,
            ShieldFaces = f.ShieldFaces != null && f.ShieldFaces.Count > 0 ? f.ShieldFaces.Take(4).Select(v => (int)Math.Round(v * 100f)).ToArray() : Array.Empty<int>(),
            O2Pct = f.O2Pct.HasValue ? (int)Math.Round(f.O2Pct.Value) : null,
            Grav = f.Grav.HasValue ? (float)Math.Round(f.Grav.Value, 2) : null,
            ExtTemp = f.ExtTemp.HasValue ? (int)Math.Round(f.ExtTemp.Value) : null,
            RadRate = f.RadRate.HasValue ? (float)Math.Round(f.RadRate.Value, 2) : null,
            Breathable = f.Breathable,
            ServerFps = f.ServerFps.HasValue ? (float)Math.Round(f.ServerFps.Value, 1) : null,
            ServerHealth = srvTier,
            PingMs = f.PingMs.HasValue ? (int)Math.Round(f.PingMs.Value) : null,
            LossPct = f.LossPct.HasValue ? (float)Math.Round(f.LossPct.Value, 1) : null,
            Shard = f.ShardName ?? "",
            HasDebug = f.HasDebug,
            QtState = qtName,
            QtSpool = f.QtSpool,
            QtCalib = f.QtCalib,
            QtDest = f.QtDest ?? "",
            QtEta = f.QtEta,
            QtDistM = f.QtDistM,
            CrimeStat = f.CrimeStat,
            Uec = f.Uec,
            SessionProfit = (f.Uec.HasValue && startUec.HasValue) ? f.Uec.Value - startUec.Value : null,
            Contract = cSnap,
        };
    }

    public void Dispose()
    {
        CancellationTokenSource sc, ss;
        Task w;
        lock (gate)
        {
            if (disposed) return;
            disposed = true;
            enabled = false;
            sc = stopCts;
            ss = sessionCts;
            w = worker;
        }
        try { ss?.Cancel(); } catch { }
        try { sc?.Cancel(); } catch { }
        try { w?.Wait(500); } catch { }
        try { http.Dispose(); } catch { }
        if (w == null || w.IsCompleted) { try { sc?.Dispose(); } catch { } }
        else _ = w.ContinueWith(_ => { try { sc?.Dispose(); } catch { } }, TaskScheduler.Default);
    }
}

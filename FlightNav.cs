using System.Drawing;
using System.Globalization;
using System.Net;
using System.Net.Http;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace CargoDeckScanner;

class NavPlan
{
    public string CurSys { get; set; } = "";
    public string CurPlanet { get; set; } = "";
    public string CurNode { get; set; } = "";
    public string CurPlace { get; set; } = "";
    public bool CurAutoLoad { get; set; }
    public string DstSys { get; set; } = "";
    public string DstName { get; set; } = "";
    public string DstPlanet { get; set; } = "";
    public string DstMoon { get; set; } = "";
    public bool DstAutoLoad { get; set; }
    public bool CrossSys { get; set; }
    public string GwName { get; set; } = "";
    public bool AtGw { get; set; }
    public bool AtFinal { get; set; }
    public bool NearFinal { get; set; }
    public bool IsClimb { get; set; }
    public string NextWp { get; set; } = "";
    public string Step1 { get; set; } = "";
    public bool Step1AutoLoad { get; set; }
    public string Step2 { get; set; } = "";
    public bool Step2AutoLoad { get; set; }
    public bool Step2IsFinal { get; set; }
    public string BadgeMode { get; set; } = "flight";
    public string Tip { get; set; } = "";
    public double? ShowDist { get; set; }
    public int TargetIdx { get; set; }
    public double Progress { get; set; }
}

class LegProgressTracker
{
    public string Key = "";
    public double? StartDist;
    public double MaxProg;
    public void Clear() { Key = ""; StartDist = null; MaxProg = 0; }
}

// Verhindert verfrühtes Weiterschalten beim Orbit-Anflug oder kurzen Umparken.
// Ein Stopp gilt erst als erledigt nach echtem Handel (Game.log/Scan) ODER >= 20 s zu Fuß am Stopp + Abheben mit eingezogenem Fahrwerk.
class StopVisitTracker
{
    const double OnFootMinSecs = 20.0;
    class Rec { public double OnFootSecs; public long? FootLastMs; public bool TradeOk; public bool Departed; }

    readonly object sync = new();
    string routeId = "";
    readonly Dictionary<(string aid, int st), Rec> stops = new();

    public void Reset(string aid = "")
    {
        aid ??= "";
        lock (sync)
        {
            routeId = aid;
            stops.Clear();
        }
    }

    public void MarkTrade(string aid, JsonArray stopArr, int step, string shopOrLoc = "")
    {
        aid ??= "";
        if (stopArr == null || stopArr.Count == 0) return;
        int stI = Math.Clamp(step, 0, stopArr.Count - 1);
        string curNm = FlightNav.JStr(stopArr[stI]?["name"]).Trim();
        if (!string.IsNullOrEmpty(shopOrLoc) && !string.IsNullOrEmpty(curNm) && !TelemetryClient.NormLocMatch(shopOrLoc, curNm))
            return;
        lock (sync)
        {
            if (aid != routeId) { routeId = aid; stops.Clear(); }
            if (!stops.TryGetValue((aid, stI), out var rec)) stops[(aid, stI)] = rec = new Rec();
            rec.TradeOk = true;
        }
    }

    public void RewindTo(string aid, int step)
    {
        aid ??= "";
        lock (sync)
        {
            foreach (var k in stops.Keys.Where(x => x.aid == aid && x.st >= step).ToList())
                stops.Remove(k);
        }
    }

    public bool HasVisitedOrTraded(string aid, int step)
    {
        lock (sync)
            return stops.TryGetValue((aid ?? "", step), out var rec) && (rec.TradeOk || rec.Departed || rec.OnFootSecs > 0);
    }

    public bool IsDeparted(string aid, int step)
    {
        lock (sync)
            return stops.TryGetValue((aid ?? "", step), out var rec) && rec.Departed;
    }

    public bool Update(string aid, JsonArray stopArr, int step, TelemetryState tel)
    {
        if (tel == null || stopArr == null || stopArr.Count == 0 || !tel.InGame || tel.InMenu) return false;
        aid ??= "";
        int stI = Math.Clamp(step, 0, stopArr.Count - 1);
        string curNm = FlightNav.JStr(stopArr[stI]?["name"]).Trim();
        if (string.IsNullOrEmpty(curNm)) return false;

        long nowMs = Environment.TickCount64;
        string locCur = (tel.Loc ?? "").Trim();
        bool inShip = tel.InShip;
        bool? landed = tel.Landed;
        int gear = tel.Gear;
        float speedMs = tel.SpeedMs ?? 0f;
        float? altM = tel.AltM;
        float? radarM = tel.RadarAltM;
        string ph = tel.Phase ?? "";
        bool atCur = !string.IsNullOrEmpty(locCur) && TelemetryClient.NormLocMatch(locCur, curNm);

        lock (sync)
        {
            if (aid != routeId) { routeId = aid; stops.Clear(); }
            if (!stops.TryGetValue((aid, stI), out var rec)) stops[(aid, stI)] = rec = new Rec();
            if (rec.Departed) return true;
            if (atCur && !inShip)
            {
                if (rec.FootLastMs.HasValue)
                {
                    double dt = Math.Clamp((nowMs - rec.FootLastMs.Value) / 1000.0, 0.0, 5.0);
                    rec.OnFootSecs += dt;
                }
                rec.FootLastMs = nowMs;
            }
            else rec.FootLastMs = null;

            bool ready = rec.TradeOk || rec.OnFootSecs >= OnFootMinSecs;
            bool notLanded = landed != true && (landed == false || speedMs >= 25f || ph == "qt");
            if (ready && inShip && notLanded)
            {
                bool gearUp = gear is 1 or 4;
                bool airborneNoGear = gear == 0 && (
                    ph is "orbit" or "qt"
                    || speedMs >= 25f
                    || (radarM.HasValue && radarM.Value >= 60f)
                    || (!radarM.HasValue && altM.HasValue && altM.Value >= 150f && speedMs >= 5f));
                bool clearlyFlying = gearUp || airborneNoGear || ph == "qt" || (!atCur && speedMs >= 35f);
                if (clearlyFlying) { rec.Departed = true; return true; }
            }
            return false;
        }
    }
}

static class FlightNav
{
    static readonly HttpClient DataHttp = new(new HttpClientHandler { AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate }) { Timeout = TimeSpan.FromSeconds(12) };
    static readonly Regex CleanItemParenRe = new(@"\s*\([^)]*\)\s*$", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex InlineCrateRe = new(@"\(([^)]*(?:\d+\s*[×x*]\s*\d+|\bSCU\b)[^)]*)\)", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex CrateScuRe = new(@"\bSCU\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex CrateSplitRe = new(@"\s*\+\s*", RegexOptions.Compiled);
    static readonly Regex CratePairRe = new(@"^(\d+)\s*[×x*]\s*(\d+)$", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex CommOreRe = new(@"\s*\((?:ore|raw)\)\s*$", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex CommSizeRe = new(@"\s*-\s*size\s*\d+$", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ShopParenRe = new(@"\s*\([^)]*\)", RegexOptions.Compiled);
    static readonly Regex ShopSfxRe = new(@"\s+(?:tdd|admin|trade\s*&?\s*dev.*|cargo\s+center|galleria)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex WsRe = new(@"\s+", RegexOptions.Compiled);
    static readonly Regex ParenSysRe = new(@"\((stanton|pyro|nyx)\)", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex SysGwStripRe = new(@"\b(?:stanton|pyro|nyx)(?:\s*[-/]\s*(?:stanton|pyro|nyx))?\s+(?:gateway|jump\s*point)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);

    static readonly Regex ContractDestToRe = new(@".*?\bto\s+([A-Z0-9][^\n\r.;!?]{2,56})", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ContractDestRe = new(@".*?\b(?:to|at|from|in|near|above)\s+([A-Z0-9][^\n\r.;!?]{2,56})", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ContractLeafRe = new(@"(?:\s+(?:on|near|at|in|around|above)\s+|,\s*)", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ContractProgRe = new(@"\s*\(\s*\d+\s*/\s*\d+[^)]*\)\s*$", RegexOptions.Compiled);
    static readonly Regex ContractSplitRe = new(@"\s*(?:[.;!?]+\s+|\band\s+then\s+|\bthen\s+|\band\s+(?=(?:deliver|drop\s*off|unload|sell|collect|pick\s*up|retrieve|load)))", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ContractLoadRe = new(@"\b(?:collect|pick\s*up|retrieve|load|gather|fetch|abholen|laden|einsammeln|récup)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ContractDelivRe = new(@"\b(?:deliver|drop\s*off|unload|sell|abgeben|liefern|entladen|livrer)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);

    static readonly Regex ScSurfaceRe = new(@"\b(mining|outpost|farm|facility|depot|bunker|shelter|settlement|salvage|scrapyard|research|shubin|rayari|brio|reclamation|scrap|mine|sm[o0]-\d|hdms|lorville|area\s*18|new\s+babbage|orison|levski|ashland|rustville|shepherd|bueno|chawla|jackson|sacren|sunset|golden\s+riviera|bloodshot|last\s+landings|picker'?s|gray\s+gardens|canard|dunboro|rappel|zephyr|fallow\s+field|arid\s+reach|windfall|frostbite|astor|kabir|kinder|ostler|prophet|rough\s+landing|scarper|seer|stag'?s\s+rut|yang|blackrock|bullock|carver|frigid|goner|narena|the\s+yard|wreck\s+site)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ScStationLocRe = new(@"\b(station|jump\s*point|lagrange\s*point|gateway|rest\s*stop|port\s+tressler|port\s+olisar|tressler|seraphim|everus|baijini|grim\s*hex|ruin|checkmate|orbituary|patch\s*city|starlight|gaslight|dudley|endgame|rod'?s|megumi|rat'?s\s*nest|cru-l\d|hur-l\d|arc-l\d|mic-l\d)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ScAutoLoadRe = new(@"\b(station|point|gateway|rest\s*stop|port\s+tressler|port\s+olisar|tressler|seraphim|everus|baijini|grim\s*hex|levski|area\s*18|lorville|new\s+babbage|orison|ruin\s+station|checkmate|orbituary|patch\s*city|starlight|gaslight|dudley|endgame|rod'?s|megumi|rat'?s\s*nest|cru-l\d|hur-l\d|arc-l\d|mic-l\d|tdd|admin|hangar)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex ScNoAutoLoadRe = new(@"\b(mining|outpost|salvage|scrapyard|farm|hydroponics|research|depot|bunker|shelter|aid\s+shelter|settlement|breakers|reclamation|sm[o0]-\d|hdms-|shubin|arccorp\s+mining|rayari|hickes|deakins|kudre|bountiful|gallete|terra\s+mills|picker'?s|ashland|sacren|shepherd|bueno|canard|jackson'?s|seers|chawla|sunset|rustville)\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);

    static readonly Dictionary<string, (string sys, string planet, string disp)> ScMoons = new(StringComparer.OrdinalIgnoreCase)
    {
        ["arial"] = ("Stanton", "Hurston", "Arial"), ["aberdeen"] = ("Stanton", "Hurston", "Aberdeen"),
        ["magda"] = ("Stanton", "Hurston", "Magda"), ["ita"] = ("Stanton", "Hurston", "Ita"),
        ["cellin"] = ("Stanton", "Crusader", "Cellin"), ["daymar"] = ("Stanton", "Crusader", "Daymar"), ["yela"] = ("Stanton", "Crusader", "Yela"),
        ["lyria"] = ("Stanton", "ArcCorp", "Lyria"), ["wala"] = ("Stanton", "ArcCorp", "Wala"),
        ["calliope"] = ("Stanton", "microTech", "Calliope"), ["clio"] = ("Stanton", "microTech", "Clio"), ["euterpe"] = ("Stanton", "microTech", "Euterpe"),
        ["ignis"] = ("Pyro", "Pyro V", "Ignis"), ["vatra"] = ("Pyro", "Pyro V", "Vatra"), ["adir"] = ("Pyro", "Pyro V", "Adir"),
        ["fairo"] = ("Pyro", "Pyro V", "Fairo"), ["fuego"] = ("Pyro", "Pyro V", "Fuego"), ["vuur"] = ("Pyro", "Pyro V", "Vuur"),
    };
    static readonly Regex ScMoonRe = new(@"\b(" + string.Join("|", ScMoons.Keys) + @")\b", RegexOptions.IgnoreCase | RegexOptions.Compiled);

    static readonly (Regex rx, string sys, string planet)[] ScPlaces = new (string key, string sys, string planet)[]
    {
        ("arccorp mining area 141", "Stanton", "Crusader"), ("arccorp mining area 157", "Stanton", "Crusader"),
        ("hurston", "Stanton", "Hurston"), ("lorville", "Stanton", "Hurston"), ("everus", "Stanton", "Hurston"), ("hdms", "Stanton", "Hurston"), ("hur-l", "Stanton", "Hurston"),
        ("crusader", "Stanton", "Crusader"), ("orison", "Stanton", "Crusader"), ("seraphim", "Stanton", "Crusader"), ("grim hex", "Stanton", "Crusader"), ("grimhex", "Stanton", "Crusader"), ("cru-l", "Stanton", "Crusader"), ("kareah", "Stanton", "Crusader"),
        ("arccorp", "Stanton", "ArcCorp"), ("area18", "Stanton", "ArcCorp"), ("area 18", "Stanton", "ArcCorp"), ("baijini", "Stanton", "ArcCorp"), ("arc-l", "Stanton", "ArcCorp"),
        ("microtech", "Stanton", "microTech"), ("new babbage", "Stanton", "microTech"), ("tressler", "Stanton", "microTech"), ("mic-l", "Stanton", "microTech"),
        ("terminus", "Pyro", "Terminus"), ("pyro vi", "Pyro", "Terminus"), ("pyro 6", "Pyro", "Terminus"), ("ruin station", "Pyro", "Terminus"), ("endgame", "Pyro", "Terminus"), ("last landings", "Pyro", "Terminus"), ("bloodshot", "Pyro", "Terminus"),
        ("bloom", "Pyro", "Bloom"), ("pyro iii", "Pyro", "Bloom"), ("pyro 3", "Pyro", "Bloom"), ("orbituary", "Pyro", "Bloom"), ("shepherd", "Pyro", "Bloom"), ("bueno ravine", "Pyro", "Bloom"), ("golden riviera", "Pyro", "Bloom"),
        ("monox", "Pyro", "Monox"), ("pyro ii", "Pyro", "Monox"), ("pyro 2", "Pyro", "Monox"), ("checkmate", "Pyro", "Monox"), ("jackson", "Pyro", "Monox"), ("sunset mesa", "Pyro", "Monox"),
        ("pyro iv", "Pyro", "Pyro IV"), ("pyro 4", "Pyro", "Pyro IV"), ("chawla", "Pyro", "Pyro IV"), ("sacren", "Pyro", "Pyro IV"),
        ("pyro v", "Pyro", "Pyro V"), ("pyro 5", "Pyro", "Pyro V"), ("ashland", "Pyro", "Pyro V"), ("gaslight", "Pyro", "Pyro V"), ("rod's fuel", "Pyro", "Pyro V"), ("rods fuel", "Pyro", "Pyro V"), ("rat's nest", "Pyro", "Pyro V"), ("rats nest", "Pyro", "Pyro V"),
        ("pyro i", "Pyro", "Pyro I"), ("pyro 1", "Pyro", "Pyro I"), ("rustville", "Pyro", "Pyro I"), ("gray gardens", "Pyro", "Pyro I"),
        ("patch city", "Pyro", ""), ("dudley", "Pyro", ""), ("starlight service", "Pyro", ""), ("megumi", "Pyro", ""),
        ("delamar", "Nyx", "Delamar"), ("levski", "Nyx", "Delamar"),
        ("nyx iii", "Nyx", "Nyx III"), ("nyx 3", "Nyx", "Nyx III"),
        ("nyx ii", "Nyx", "Nyx II"), ("nyx 2", "Nyx", "Nyx II"),
        ("nyx i", "Nyx", "Nyx I"), ("nyx 1", "Nyx", "Nyx I"),
        ("people's service", "Nyx", ""), ("peoples service", "Nyx", ""),
    }.Select(p => (new Regex(p.key.EndsWith("-l") ? @"(?<![a-z0-9])" + Regex.Escape(p.key) : @"(?<![a-z0-9])" + Regex.Escape(p.key) + @"(?![a-z0-9])", RegexOptions.IgnoreCase | RegexOptions.Compiled), p.sys, p.planet)).ToArray();

    // 1:1 permanente Industrie-Farben je Ware wie auf sccargodeck.com & Linux
    static readonly Dictionary<string, string> CommodityHex = new(StringComparer.OrdinalIgnoreCase)
    {
        ["medical supplies"] = "#df626e", ["lifecure medsticks"] = "#cf5b8f", ["stims"] = "#e37b54",
        ["detatrine"] = "#b86cc4", ["dcsr2"] = "#c97488",
        ["thermalfoam"] = "#49b4c4", ["compboard"] = "#58a4b0", ["audio-visual equipment"] = "#6594c7",
        ["audio visual equipment"] = "#6594c7", ["consumer goods"] = "#7299bf", ["bioplastic"] = "#68b59a",
        ["dynaflex"] = "#5da68a", ["omnapoxy"] = "#c79458", ["carbon-silk"] = "#7c8ea6",
        ["diamond laminate"] = "#75b5d9", ["hexapolymesh coating"] = "#5e9eb8",
        ["construction materials"] = "#6d8ea8", ["recycled material composite"] = "#d89648", ["neograph"] = "#74869c",
        ["gold"] = "#e2b444", ["laranite"] = "#d98245", ["agricium"] = "#7ea84c", ["titanium"] = "#8fa6bc",
        ["aluminum"] = "#adb8c4", ["aluminium"] = "#adb8c4", ["tungsten"] = "#828ea1", ["copper"] = "#cf7b52",
        ["iron"] = "#a87665", ["steel"] = "#7892ad", ["tin"] = "#8cb8b2", ["cobalt"] = "#5e89c7",
        ["mercury"] = "#9ea2c2", ["silicon"] = "#9ca298", ["carbon"] = "#798594", ["potassium"] = "#c49464",
        ["atlasium"] = "#6d98c2", ["dymantium"] = "#9685bf", ["lindinium"] = "#b5856c", ["savrilium"] = "#c27d57",
        ["stileron"] = "#8295c4", ["riccite"] = "#c78e52", ["partillium"] = "#9d82c7", ["torite"] = "#a38c6d",
        ["ouratite"] = "#b08f5c", ["aslarite"] = "#7e9cb0", ["sadaryx"] = "#b57489", ["elespo"] = "#7ea39b",
        ["jaclium"] = "#c2865e", ["saldynium"] = "#6fa6c7",
        ["beryl"] = "#46b582", ["beryllium"] = "#46b582", ["diamond"] = "#7cc6e0", ["quartz"] = "#c4a8d4", ["corundum"] = "#d46a72",
        ["quantainium"] = "#e69138", ["bexalite"] = "#d66b56", ["taranite"] = "#5fb5a8", ["hephaestanite"] = "#db7d3b",
        ["borase"] = "#60a8c7", ["hadanite"] = "#b86ec2", ["aphorite"] = "#5bb37e", ["dolivine"] = "#88b354",
        ["janalite"] = "#4fb0c9", ["feynmaline"] = "#7aa8d4", ["glacosite"] = "#79c2cf", ["beradom"] = "#b8945e",
        ["marok gem"] = "#c47498", ["carinite"] = "#58a8c7", ["inert materials"] = "#88919c",
        ["hydrogen"] = "#5ca8db", ["hydrogen fuel"] = "#4e98cc", ["quantum fuel"] = "#57b8c9", ["nitrogen"] = "#6e90d4",
        ["helium"] = "#70c2bc", ["argon"] = "#7e90cc", ["methane"] = "#6ca88a", ["ammonia"] = "#56b59b",
        ["chlorine"] = "#9cb84f", ["fluorine"] = "#c2be4a", ["iodine"] = "#a870b8", ["astatine"] = "#8d7dc9",
        ["tritium"] = "#53b8a6", ["pressurized ice"] = "#8ecae0",
        ["processed food"] = "#73b868", ["fresh food"] = "#5cb86a", ["human food bars"] = "#94b362",
        ["agricultural supplies"] = "#50ab72", ["ck13-gid seed blend"] = "#6bb364", ["distilled spirits"] = "#b37352",
        ["sunset berries"] = "#d66b78", ["golden medmon"] = "#d9a94c", ["pitambu"] = "#d49844", ["prota"] = "#82ad5e",
        ["degnous root"] = "#a8875a", ["heart of the woods"] = "#5b9e6d", ["revenant pod"] = "#8d9c56",
        ["revenant tree pollen"] = "#b8ad54", ["organics"] = "#6aa368", ["osoian hides"] = "#ad8563",
        ["kopion horn"] = "#a89d76", ["ranta dung"] = "#917d5c",
        ["widow"] = "#b464cf", ["slam"] = "#e05e7c", ["neon"] = "#45c4b0", ["e'tam"] = "#cca443", ["etam"] = "#cca443",
        ["maze"] = "#d4729f", ["altruciatoxin"] = "#88b84a", ["gasping weevil eggs"] = "#cc7d62",
        ["amioshi plague"] = "#b86678", ["xa'pyen"] = "#9b72c9", ["glow"] = "#7ec45a", ["freeze"] = "#66b2d6",
        ["scrap"] = "#968878", ["waste"] = "#7f8c68",
        ["ship ammunition"] = "#c98b44", ["ship decoy countermeasures"] = "#6c8db8",
        ["ship noise countermeasures"] = "#7f8eb8", ["luminalia gift"] = "#d46a6a",
        ["party favors"] = "#d484b0", ["souvenirs"] = "#c99b5d", ["year of the rat envelope"] = "#d6635c",
    };

    static readonly object CommLock = new();
    static readonly Dictionary<string, Color> CommCache = new(StringComparer.OrdinalIgnoreCase);

    // Live Auto-Load Station Cache from /api/data (non-blocking, 30 min cache, 60 s retry on error)
    static readonly object AlLock = new();
    static readonly HashSet<string> AlYes = new(StringComparer.Ordinal);
    static readonly HashSet<string> AlNo = new(StringComparer.Ordinal);
    static readonly HashSet<(string sh, string sy)> AlSysYes = new();
    static readonly HashSet<(string sh, string sy)> AlSysNo = new();
    static readonly Dictionary<(int ver, string norm, string sy), bool> AlResCache = new();
    static int AlVer;
    static long AlTsMs;
    static string AlUrl = "";

    static bool JBool(JsonNode n)
    {
        if (n == null) return false;
        try
        {
            var k = n.GetValueKind();
            if (k == System.Text.Json.JsonValueKind.True) return true;
            if (k == System.Text.Json.JsonValueKind.Number) return n.GetValue<double>() != 0;
            if (k == System.Text.Json.JsonValueKind.String)
            {
                var s = (n.GetValue<string>() ?? "").Trim();
                return s.Equals("true", StringComparison.OrdinalIgnoreCase) || s == "1";
            }
        }
        catch { }
        return false;
    }

    public static string JStr(JsonNode n, string fb = "")
    {
        try
        {
            var s = n?.GetValue<string>();
            return string.IsNullOrEmpty(s) ? fb : s;
        }
        catch { return fb; }
    }
    public static int JInt(JsonNode n, int fb = 0) { try { return n == null ? fb : n.GetValue<int>(); } catch { return fb; } }
    public static double JDbl(JsonNode n, double fb = 0) { try { return n == null ? fb : n.GetValue<double>(); } catch { return fb; } }

    public static string CleanItemName(string name) => CleanItemParenRe.Replace((name ?? "").Trim(), "").Trim();

    public static string ExtractInlineCrates(string name)
    {
        var m = InlineCrateRe.Match(name ?? "");
        return m.Success ? m.Groups[1].Value.Trim() : "";
    }

    public static int InferMaxBox(string shipName = "", int cap = 0)
    {
        var sn = (shipName ?? "").ToLowerInvariant();
        foreach (var k in new[] { "hull c", "hull d", "hull e", "c2", "m2", "a2", "ironclad", "caterpillar", "starlancer", "railen", "polaris", "idris", "merchantman", "liberator", "kraken", "arrastra", "galaxy", "odyssey", "reclaimer", "carrack", "perseus", "pioneer", "endeavor" })
            if (sn.Contains(k)) return 32;
        foreach (var k in new[] { "taurus", "andromeda", "aquila", "phoenix", "corsair", "freelancer max", "zeus", "c1", "spirit", "raft", "hull b", "mercury", "msra", "valkyrie", "asgard", "apollo" })
            if (sn.Contains(k)) return (sn.Contains("raft") || sn.Contains("taurus") || sn.Contains("c1") || sn.Contains("zeus")) ? 24 : 16;
        foreach (var k in new[] { "hull a", "cutlass", "freelancer", "nomad", "vulture", "fortune" })
            if (sn.Contains(k)) return 16;
        if (cap >= 256) return 32;
        if (cap >= 96) return 16;
        if (cap >= 32) return 8;
        return 4;
    }

    public static List<string> ParseCrateChips(string bx, int scu = 0)
    {
        var raw = CrateScuRe.Replace(bx ?? "", "").Trim();
        if (string.IsNullOrEmpty(raw))
            return scu > 0 ? new List<string> { $"{FmtNum(scu)} SCU" } : new List<string>();
        var outL = new List<string>();
        foreach (var part0 in CrateSplitRe.Split(raw))
        {
            var part = part0.Trim();
            if (part.Length == 0) continue;
            var m = CratePairRe.Match(part);
            if (m.Success) outL.Add($"{m.Groups[1].Value}× {m.Groups[2].Value} SCU");
            else if (part.All(char.IsDigit)) outL.Add($"1× {part} SCU");
            else outL.Add(CrateScuRe.IsMatch(part) ? part : $"{part} SCU");
        }
        return outL;
    }

    public static List<string> FallbackCrateChips(int qty, int maxBox = 32)
    {
        var outL = new List<string>();
        int rem = Math.Max(0, qty);
        if (rem <= 0) return outL;
        int mb = maxBox > 0 ? maxBox : 32;
        int[] all = { 32, 24, 16, 8, 4, 2, 1 };
        foreach (int sz in all)
        {
            if (sz > mb && sz > 1) continue;
            int cnt = rem / sz;
            if (cnt > 0) { outL.Add($"{cnt}× {sz} SCU"); rem -= cnt * sz; }
        }
        return outL;
    }

    static readonly NumberFormatInfo Nf = new() { NumberGroupSeparator = "'", NumberDecimalSeparator = "." };
    public static string FmtNum(double v) => Math.Round(v).ToString("#,0", Nf);

    static Color HslToColor(double h, double s, double l)
    {
        s /= 100.0; l /= 100.0;
        double a = s * Math.Min(l, 1.0 - l);
        int F(double n)
        {
            double k = (n + h / 30.0) % 12.0;
            double c = l - a * Math.Max(-1.0, Math.Min(Math.Min(k - 3.0, 9.0 - k), 1.0));
            return Math.Clamp((int)Math.Round(255.0 * c), 0, 255);
        }
        return Color.FromArgb(F(0), F(8), F(4));
    }

    public static Color CommodityColor(string name)
    {
        var raw = CleanItemName(name).ToLowerInvariant();
        if (string.IsNullOrEmpty(raw)) return Color.FromArgb(0x94, 0xa3, 0xb8);
        lock (CommLock)
        {
            if (CommCache.TryGetValue(raw, out var hit)) return hit;
        }
        Color col;
        if (CommodityHex.TryGetValue(raw, out var hx)) col = ColorTranslator.FromHtml(hx);
        else
        {
            var baseNm = CommSizeRe.Replace(CommOreRe.Replace(raw, ""), "").Trim();
            if (CommodityHex.TryGetValue(baseNm, out var hx2)) col = ColorTranslator.FromHtml(hx2);
            else
            {
                uint h = 2166136261u;
                foreach (char ch in raw) { h ^= ch; h *= 16777619u; }
                double hue = (h * 137.50776405) % 360.0;
                double sat = 45 + (h % 13);
                double baseL = (hue >= 210 && hue <= 295) ? 66 : (hue >= 48 && hue <= 100) ? 48 : (hue > 100 && hue <= 170) ? 51 : (hue > 170 && hue < 210) ? 54 : 59;
                double lig = baseL + ((h >> 8) % 5) - 2;
                col = HslToColor(hue, sat, lig);
            }
        }
        lock (CommLock)
        {
            if (CommCache.Count >= 512) CommCache.Clear();
            CommCache[raw] = col;
        }
        return col;
    }

    public static (string dest, string leaf, string act) ParseContractNav(TelemetryContract c)
    {
        if (c == null || string.IsNullOrWhiteSpace(c.Obj)) return ("", "", "");
        string clean = ContractProgRe.Replace(c.Obj.Trim(), "").Trim().TrimEnd('.', '!', '?', ' ');
        var clauses = ContractSplitRe.Split(clean).Select(x => x.Trim()).Where(x => x.Length > 0).ToList();
        string chosen = clean;
        if (clauses.Count > 1)
        {
            var deliv = clauses.Where(x => ContractDelivRe.IsMatch(x)).ToList();
            chosen = deliv.Count > 0 ? deliv[^1] : clauses[^1];
        }
        var m = ContractDestToRe.Match(chosen);
        if (!m.Success) m = ContractDestRe.Match(chosen);
        string dest = m.Success ? ContractProgRe.Replace(m.Groups[1].Value, "").Trim(' ', '.', ',', '!', '?') : "";
        string leaf = !string.IsNullOrEmpty(dest) ? ContractLeafRe.Split(dest, 2)[0].Trim(' ', '.', ',', '!', '?') : "";
        string act = ContractDelivRe.IsMatch(chosen) ? "deliver" : ContractLoadRe.IsMatch(chosen) ? "load" : "";
        return (dest, string.IsNullOrEmpty(leaf) ? dest : leaf, act);
    }

    public static (string sys, string planet, string moon) ResolveAstro(string explicitSys, params string[] parts)
    {
        string sysN = (explicitSys ?? "").Trim();
        if (sysN.StartsWith("stanton", StringComparison.OrdinalIgnoreCase)) sysN = "Stanton";
        else if (sysN.StartsWith("pyro", StringComparison.OrdinalIgnoreCase)) sysN = "Pyro";
        else if (sysN.StartsWith("nyx", StringComparison.OrdinalIgnoreCase)) sysN = "Nyx";
        else sysN = "";

        string blob = string.Join(" ", parts.Where(p => !string.IsNullOrWhiteSpace(p))).ToLowerInvariant();
        string planet = "", moon = "";
        var mm = ScMoonRe.Match(blob);
        if (mm.Success && ScMoons.TryGetValue(mm.Groups[1].Value, out var mv))
        {
            moon = mv.disp; planet = mv.planet;
            if (string.IsNullOrEmpty(sysN)) sysN = mv.sys;
        }
        if (string.IsNullOrEmpty(planet) || string.IsNullOrEmpty(sysN))
        {
            foreach (var (rx, ksys, kplan) in ScPlaces)
            {
                if (rx.IsMatch(blob))
                {
                    if (string.IsNullOrEmpty(sysN)) sysN = ksys;
                    if (string.IsNullOrEmpty(planet) && !string.IsNullOrEmpty(kplan)) planet = kplan;
                    break;
                }
            }
        }
        if (string.IsNullOrEmpty(sysN))
        {
            var cleaned = SysGwStripRe.Replace(blob, " ");
            if (Regex.IsMatch(cleaned, @"\bstanton\b")) sysN = "Stanton";
            else if (Regex.IsMatch(cleaned, @"\bpyro\b")) sysN = "Pyro";
            else if (Regex.IsMatch(cleaned, @"\bnyx\b")) sysN = "Nyx";
        }
        return (sysN, planet, moon);
    }

    static string NormShopAl(string name)
    {
        var s = ShopParenRe.Replace(name ?? "", "").Trim().ToLowerInvariant();
        s = ShopSfxRe.Replace(s, "").Trim();
        return WsRe.Replace(s, " ");
    }

    public static void RefreshAutoLoadCacheAsync(string siteUrl)
    {
        var u = (siteUrl ?? "").Trim().TrimEnd('/');
        if (!u.StartsWith("http", StringComparison.OrdinalIgnoreCase)) return;
        long now = Environment.TickCount64;
        lock (AlLock)
        {
            AlUrl = u;
            if (AlYes.Count > 0 && now - AlTsMs < 1_800_000) return;
            if (AlYes.Count == 0 && AlTsMs > 0 && now - AlTsMs < 60_000) return;
            AlTsMs = now;
        }
        _ = Task.Run(async () =>
        {
            try
            {
                using var req = new HttpRequestMessage(HttpMethod.Get, u + "/api/data");
                req.Headers.UserAgent.ParseAdd("CargoDeckPriceCapture/1.14.1");
                using var resp = await DataHttp.SendAsync(req);
                if (!resp.IsSuccessStatusCode) return;
                var txt = await resp.Content.ReadAsStringAsync();
                var data = JsonNode.Parse(txt);
                if (data?["tx"] is not JsonArray tx) return;
                var yes = new HashSet<string>(StringComparer.Ordinal);
                var no = new HashSet<string>(StringComparer.Ordinal);
                var sysYes = new HashSet<(string, string)>();
                var sysNo = new HashSet<(string, string)>();
                foreach (var t in tx)
                {
                    if (t is not JsonObject obj) continue;
                    var sh = NormShopAl(JStr(obj["shop"]));
                    if (string.IsNullOrEmpty(sh)) continue;
                    var sy = JStr(obj["sys"], JStr(obj["system"])).Trim().ToLowerInvariant();
                    if (string.IsNullOrEmpty(sy))
                        sy = ResolveAstro("", JStr(obj["place"]), JStr(obj["key"]), JStr(obj["shop"])).sys.ToLowerInvariant();
                    bool al = JBool(obj["autoLoad"]);
                    if (al) { yes.Add(sh); if (!string.IsNullOrEmpty(sy)) sysYes.Add((sh, sy)); }
                    else { no.Add(sh); if (!string.IsNullOrEmpty(sy)) sysNo.Add((sh, sy)); }
                }
                sysNo.ExceptWith(sysYes);
                var ambig = new HashSet<string>(yes, StringComparer.Ordinal);
                ambig.IntersectWith(no);
                no.ExceptWith(yes);
                yes.ExceptWith(ambig);
                lock (AlLock)
                {
                    AlYes.Clear(); foreach (var s in yes) AlYes.Add(s);
                    AlNo.Clear(); foreach (var s in no) AlNo.Add(s);
                    AlSysYes.Clear(); foreach (var k in sysYes) AlSysYes.Add(k);
                    AlSysNo.Clear(); foreach (var k in sysNo) AlSysNo.Add(k);
                    AlVer++;
                    AlResCache.Clear();
                    AlTsMs = Environment.TickCount64;
                }
            }
            catch { }
        });
    }

    public static bool StopAutoLoad(JsonNode stop)
    {
        if (stop is not JsonObject obj) return false;
        foreach (var k in new[] { "autoLoad", "auto_load", "al" })
        {
            if (obj[k] != null) return JBool(obj[k]);
        }
        return StopAutoLoadByName(JStr(obj["name"]), JStr(obj["place"]), JStr(obj["key"]), JStr(obj["sys"], JStr(obj["system"])));
    }

    public static bool StopAutoLoadByName(string name, string place = "", string key = "", string sysRaw = "")
    {
        string nm = (name ?? "").Trim();
        if (string.IsNullOrEmpty(nm)) return false;
        string pl = (place ?? "").Trim();
        string norm = NormShopAl(nm);
        string sy = (sysRaw ?? "").Trim().ToLowerInvariant();
        if (string.IsNullOrEmpty(sy))
        {
            var mSy = ParenSysRe.Match(nm + " " + pl);
            sy = mSy.Success ? mSy.Groups[1].Value.ToLowerInvariant() : ResolveAstro("", nm, pl, key).sys.ToLowerInvariant();
        }
        string retryUrl = null;
        bool result;
        lock (AlLock)
        {
            if (AlYes.Count == 0 && !string.IsNullOrEmpty(AlUrl) && Environment.TickCount64 - AlTsMs >= 60_000)
                retryUrl = AlUrl;
            var ck = (AlVer, norm, sy);
            if (AlResCache.TryGetValue(ck, out var hit))
            {
                result = hit;
            }
            else
            {
                bool? res = null;
                if (AlYes.Count > 0 || AlSysYes.Count > 0)
                {
                    if (!string.IsNullOrEmpty(sy))
                    {
                        if (AlSysYes.Contains((norm, sy))) res = true;
                        else if (AlSysNo.Contains((norm, sy))) res = false;
                    }
                    if (!res.HasValue)
                    {
                        if (AlYes.Contains(norm)) res = true;
                        else if (AlNo.Contains(norm)) res = false;
                    }
                    if (!res.HasValue && norm.Length >= 3 && !norm.Contains("gateway"))
                    {
                        foreach (var yn in AlYes)
                            if (yn.Length >= 5 && (yn.Contains(norm, StringComparison.Ordinal) || norm.Contains(yn, StringComparison.Ordinal))) { res = true; break; }
                    }
                }
                if (!res.HasValue)
                {
                    var comb = nm + " " + pl;
                    res = !ScNoAutoLoadRe.IsMatch(comb) && ScAutoLoadRe.IsMatch(nm);
                }
                if (AlResCache.Count >= 512) AlResCache.Clear();
                AlResCache[ck] = res.Value;
                result = res.Value;
            }
        }
        if (retryUrl != null) RefreshAutoLoadCacheAsync(retryUrl);
        return result;
    }

    public static double UpdateLegProgress(LegProgressTracker tracker, NavPlan nav, TelemetryState tel)
    {
        if (tracker == null || nav == null || tel == null || nav.AtFinal) { tracker?.Clear(); return 0; }
        string dstN = (nav.Step1 ?? "").Trim().ToLowerInvariant();
        if (string.IsNullOrEmpty(dstN)) return 0;
        string key = $"{nav.TargetIdx}|{dstN}";
        if (tracker.Key != key) { tracker.Clear(); tracker.Key = key; }
        double? dist = nav.ShowDist ?? tel.QtDistM;
        string qtSt = tel.QtState ?? "off";
        double prog = 0;
        if (nav.IsClimb && tel.AltM.HasValue && !dist.HasValue)
        {
            prog = Math.Clamp(Math.Max(0, tel.AltM.Value) / 25000.0, 0, 0.92);
        }
        else if (dist.HasValue && dist.Value > 0)
        {
            double d = dist.Value;
            if (!tracker.StartDist.HasValue || d > tracker.StartDist.Value * 1.15)
                tracker.StartDist = nav.NearFinal ? Math.Max(d, 25000.0) : d;
            double sd = tracker.StartDist.Value;
            if (sd > 2000.0) prog = Math.Clamp((sd - d) / Math.Max(1.0, sd - 1500.0), 0, 0.94);
            if (qtSt == "aligning") prog = Math.Max(prog, 0.08 + 0.12 * Math.Clamp(tel.QtSpool, 0f, 1f));
            else if (qtSt == "traveling") prog = Math.Max(prog, 0.16);
            else if (nav.NearFinal) prog = Math.Max(prog, 0.78);
        }
        else if (qtSt == "aligning") prog = 0.08 + 0.12 * Math.Clamp(tel.QtSpool, 0f, 1f);
        else if (qtSt == "traveling") prog = Math.Max(tracker.MaxProg, 0.35);
        else if (nav.NearFinal) prog = 0.80;
        else if (tel.InShip && (tel.SpeedMs ?? 0f) > 25f && tel.Landed != true) prog = Math.Max(tracker.MaxProg, 0.16);

        double prev = tracker.MaxProg;
        if (qtSt == "traveling") prog = Math.Max(prog, prev);
        else if (prog < prev && prev - prog < 0.06) prog = prev;
        tracker.MaxProg = prog;
        return Math.Round(prog, 3);
    }

    public static int PickNavStopIdx(JsonArray stops, int step, TelemetryState tel, string ph, StopVisitTracker visitTracker = null, string aid = "")
    {
        if (stops == null || stops.Count == 0) return 0;
        step = Math.Clamp(step, 0, stops.Count - 1);
        if (step >= stops.Count - 1 || tel == null) return step;
        var sCur = stops[step];
        var sNxt = stops[step + 1];
        string curNm = JStr(sCur?["name"]).Trim();
        string nxtNm = JStr(sNxt?["name"]).Trim();
        string locCur = (tel.Loc ?? "").Trim();
        string qtDest = (tel.QtDest ?? "").Trim();
        string qtState = tel.QtState ?? "off";

        var curSys = ResolveAstro(tel.System, locCur, string.Join(" ", tel.LocPath ?? new())).sys;
        var curStopSys = ResolveAstro(JStr(sCur?["sys"]), curNm, JStr(sCur?["place"]), JStr(sCur?["key"])).sys;
        var nxtSys = ResolveAstro(JStr(sNxt?["sys"]), nxtNm, JStr(sNxt?["place"]), JStr(sNxt?["key"])).sys;
        bool sysOkNxt = string.IsNullOrEmpty(curSys) || string.IsNullOrEmpty(nxtSys) || curSys == nxtSys;

        if (!string.IsNullOrEmpty(nxtNm) && !string.IsNullOrEmpty(locCur) && sysOkNxt && TelemetryClient.NormLocMatch(locCur, nxtNm))
            return step + 1;
        if (!string.IsNullOrEmpty(curSys) && !string.IsNullOrEmpty(nxtSys) && !string.IsNullOrEmpty(curStopSys) && curSys == nxtSys && curSys != curStopSys)
            if (visitTracker != null && visitTracker.HasVisitedOrTraded(aid, step))
                return step + 1;
        if (visitTracker != null && visitTracker.IsDeparted(aid, step))
            return step + 1;
        if (qtState == "traveling" && !string.IsNullOrEmpty(qtDest) && !string.IsNullOrEmpty(nxtNm) && sysOkNxt && TelemetryClient.NormLocMatch(qtDest, nxtNm))
            return step + 1;
        return step;
    }

    public static NavPlan BuildNavPlan(TelemetryState tel, JsonNode stop, string cDest, string cLeaf, string cAct = "", JsonNode afterStop = null)
    {
        string locCur = (tel?.Loc ?? "").Trim();
        var (curSys, curPlanet, curMoon) = ResolveAstro(tel?.System, locCur, string.Join(" ", tel?.LocPath ?? new()));
        string curNode = locCur;
        if (string.IsNullOrEmpty(curNode) || curNode.EndsWith(" system", StringComparison.OrdinalIgnoreCase))
            curNode = !string.IsNullOrEmpty(curMoon) ? curMoon : !string.IsNullOrEmpty(curPlanet) ? curPlanet : !string.IsNullOrEmpty(curSys) ? curSys : locCur;

        string curPlaceS = curNode;
        if (!string.IsNullOrEmpty(curPlanet) && !curPlaceS.Contains("gateway", StringComparison.OrdinalIgnoreCase))
        {
            string parentS = (!string.IsNullOrEmpty(curMoon) && !curPlaceS.Contains(curMoon, StringComparison.OrdinalIgnoreCase)) ? curMoon
                : (!curPlaceS.Contains(curPlanet, StringComparison.OrdinalIgnoreCase) ? curPlanet : "");
            if (!string.IsNullOrEmpty(parentS)) curPlaceS = $"{curPlaceS} ({parentS})";
        }
        else if (!string.IsNullOrEmpty(curSys) && curPlaceS.Contains("gateway", StringComparison.OrdinalIgnoreCase) && !curPlaceS.Contains(curSys, StringComparison.OrdinalIgnoreCase))
            curPlaceS = $"{curPlaceS} ({curSys})";

        string dstName = stop != null ? JStr(stop["name"]).Trim() : "";
        string dstPlace = stop != null ? JStr(stop["place"]).Trim() : "";
        string dstKey = stop != null ? JStr(stop["key"]).Trim() : "";
        string dstSysRaw = stop != null ? JStr(stop["sys"]).Trim() : "";
        if (string.IsNullOrEmpty(dstName)) { dstName = !string.IsNullOrEmpty(cLeaf) ? cLeaf : (cDest ?? ""); dstPlace = cDest ?? ""; }
        var (dstSys, dstPlanet, dstMoon) = ResolveAstro(dstSysRaw, dstName, dstPlace, dstKey);
        bool dstIsSurface = ScSurfaceRe.IsMatch(dstName + " " + dstPlace);
        bool dstAuto = stop != null && StopAutoLoad(stop);

        string finalAction = "";
        if (stop != null)
        {
            if (stop["sell"] is JsonArray sa && sa.Count > 0) finalAction = Lang.T("ov_nav_land_sell");
            else if (stop["buy"] is JsonArray ba && ba.Count > 0) finalAction = Lang.T("ov_nav_land_buy");
        }
        else if (cAct == "deliver") finalAction = Lang.T("ov_nav_land_deliv");
        else if (cAct == "load") finalAction = Lang.T("ov_nav_land_load");

        string qtDest = (tel?.QtDest ?? "").Trim();
        double? qtDist = tel?.QtDistM;
        string qtState = tel?.QtState ?? "off";
        bool inShip = tel?.InShip == true;
        bool landed = tel?.Landed == true;
        bool isStationLoc = ScStationLocRe.IsMatch(locCur) && !ScSurfaceRe.IsMatch(locCur);
        bool inAtmo = (tel?.InAtmo == true) || (!isStationLoc && tel?.AltM != null && tel.AltM.Value < 22000f && inShip);
        bool needOrbitUp = inShip && !isStationLoc && (inAtmo || (landed && ScSurfaceRe.IsMatch(locCur)));

        bool locMatchesDst = !string.IsNullOrEmpty(dstName) && (string.IsNullOrEmpty(curSys) || string.IsNullOrEmpty(dstSys) || curSys == dstSys) && TelemetryClient.NormLocMatch(locCur, dstName);
        bool onSitePhys = !inShip || landed;
        bool atFinal = !string.IsNullOrEmpty(dstName)
            && (string.IsNullOrEmpty(curSys) || string.IsNullOrEmpty(dstSys) || curSys == dstSys)
            && onSitePhys
            && (locMatchesDst || (!string.IsNullOrEmpty(qtDest) && TelemetryClient.NormLocMatch(qtDest, dstName) && qtDist.HasValue && qtDist.Value <= 1500));
        bool nearFinal = atFinal || locMatchesDst
            || (!string.IsNullOrEmpty(dstName) && (string.IsNullOrEmpty(curSys) || string.IsNullOrEmpty(dstSys) || curSys == dstSys)
                && !string.IsNullOrEmpty(qtDest) && TelemetryClient.NormLocMatch(qtDest, dstName) && qtDist.HasValue && qtDist.Value <= 20000);

        if (locMatchesDst && !atFinal)
            curNode = !string.IsNullOrEmpty(curMoon) ? curMoon : !string.IsNullOrEmpty(curPlanet) ? curPlanet : !string.IsNullOrEmpty(curSys) ? curSys : curNode;

        bool crossSys = !string.IsNullOrEmpty(curSys) && !string.IsNullOrEmpty(dstSys) && curSys != dstSys;
        string gwName = crossSys ? $"{dstSys} Gateway" : "";
        bool atGw = crossSys && !string.IsNullOrEmpty(gwName) && (
            TelemetryClient.NormLocMatch(locCur, gwName)
            || (!string.IsNullOrEmpty(qtDest) && TelemetryClient.NormLocMatch(qtDest, gwName) && qtDist.HasValue && (qtDist.Value <= 3000 || (qtState is not "aligning" and not "traveling" && qtDist.Value <= 25000))));

        string step1 = !string.IsNullOrEmpty(dstName) ? dstName : qtDest;
        string step2 = "";
        string badgeMode = "flight";
        string navTip = "";
        bool curAuto = false, step1Auto = false, step2Auto = false, step2IsFinal = false;

        string bodyLbl = !string.IsNullOrEmpty(dstMoon) ? dstMoon : dstPlanet;
        string dstWithBody = (!string.IsNullOrEmpty(bodyLbl) && !dstName.Contains(bodyLbl, StringComparison.OrdinalIgnoreCase)) ? $"{dstName} ({bodyLbl})" : dstName;
        string afterName = afterStop != null ? JStr(afterStop["name"]).Trim() : "";
        bool afterAuto = afterStop != null && StopAutoLoad(afterStop);

        (string s1, string s2, string bm, bool a1, bool a2) FirstLegTo(JsonNode ts)
        {
            string tn = JStr(ts?["name"]).Trim();
            var (tSys, tPl, _) = ResolveAstro(JStr(ts?["sys"]), tn, JStr(ts?["place"]), JStr(ts?["key"]));
            if (!string.IsNullOrEmpty(curSys) && !string.IsNullOrEmpty(tSys) && curSys != tSys)
                return ($"{tSys} Gateway", tn, "jump", false, StopAutoLoad(ts));
            if (!string.IsNullOrEmpty(tPl) && (string.IsNullOrEmpty(curPlanet) || !curPlanet.Equals(tPl, StringComparison.OrdinalIgnoreCase)) && !tn.Contains(tPl, StringComparison.OrdinalIgnoreCase))
                return (tPl, tn, "flight", false, StopAutoLoad(ts));
            return (tn, "", "flight", StopAutoLoad(ts), false);
        }

        if (crossSys)
        {
            badgeMode = "jump";
            if (atGw)
            {
                curNode = gwName;
                step1 = Lang.T("ov_nav_tunnel", dstSys);
                step2 = !string.IsNullOrEmpty(dstWithBody) ? dstWithBody : dstSys;
                step2Auto = dstAuto; step2IsFinal = true;
                navTip = Lang.T("ov_nav_tun_tip", dstSys);
            }
            else if (needOrbitUp)
            {
                step1 = Lang.T("ov_nav_orbit_up");
                step2 = gwName;
                if (!string.IsNullOrEmpty(curPlanet) && qtState is not "aligning" and not "traveling") navTip = Lang.T("ov_nav_om_tip");
            }
            else
            {
                step1 = gwName;
                step2 = !string.IsNullOrEmpty(dstWithBody) ? dstWithBody : dstSys;
                step2Auto = dstAuto; step2IsFinal = true;
                if (inShip && !string.IsNullOrEmpty(curPlanet) && qtState is not "aligning" and not "traveling") navTip = Lang.T("ov_nav_om_tip");
            }
        }
        else if (!string.IsNullOrEmpty(dstName))
        {
            if (atFinal)
            {
                curNode = dstName; curAuto = dstAuto; badgeMode = "at";
                if (!string.IsNullOrEmpty(afterName))
                {
                    var (aS1, aS2, aBm, aA1, aA2) = FirstLegTo(afterStop);
                    step1 = aS1; step2 = aS2; step1Auto = aA1; step2Auto = aA2; step2IsFinal = !string.IsNullOrEmpty(aS2);
                    if (aBm == "jump") badgeMode = "jump";
                }
                else { step1 = finalAction; step2 = ""; }
            }
            else if (nearFinal)
            {
                step1 = dstName; step1Auto = dstAuto;
                step2 = !string.IsNullOrEmpty(afterName) ? afterName : finalAction;
                step2Auto = !string.IsNullOrEmpty(afterName) && afterAuto;
                badgeMode = "near";
            }
            else
            {
                bool samePlanet = !string.IsNullOrEmpty(curPlanet) && !string.IsNullOrEmpty(dstPlanet) && curPlanet.Equals(dstPlanet, StringComparison.OrdinalIgnoreCase);
                bool sameMoon = !string.IsNullOrEmpty(curMoon) && !string.IsNullOrEmpty(dstMoon) && curMoon.Equals(dstMoon, StringComparison.OrdinalIgnoreCase);
                if (needOrbitUp && !sameMoon && !(samePlanet && string.IsNullOrEmpty(dstMoon)))
                {
                    step1 = Lang.T("ov_nav_orbit_up");
                    step2 = !string.IsNullOrEmpty(dstMoon) ? dstMoon : !string.IsNullOrEmpty(dstPlanet) ? dstPlanet : dstName;
                    step2Auto = step2 == dstName && dstAuto;
                    step2IsFinal = step2 == dstName;
                    badgeMode = "atmo";
                }
                else if (!string.IsNullOrEmpty(dstPlanet) && !samePlanet && !dstName.Contains(dstPlanet, StringComparison.OrdinalIgnoreCase))
                {
                    step1 = dstPlanet;
                    step2 = (!string.IsNullOrEmpty(dstMoon) && !dstName.Contains(dstMoon, StringComparison.OrdinalIgnoreCase)) ? $"{dstName} ({dstMoon})" : dstName;
                    step2Auto = dstAuto; step2IsFinal = true; badgeMode = "flight";
                }
                else if (!string.IsNullOrEmpty(dstMoon) && !sameMoon && !dstName.Contains(dstMoon, StringComparison.OrdinalIgnoreCase))
                {
                    step1 = dstMoon; step2 = dstName; step2Auto = dstAuto; step2IsFinal = true; badgeMode = "flight";
                }
                else
                {
                    if (samePlanet && (string.IsNullOrEmpty(curNode) || curNode.Equals(curSys, StringComparison.OrdinalIgnoreCase)))
                        curNode = !string.IsNullOrEmpty(curMoon) ? curMoon : curPlanet;
                    step1 = dstName; step1Auto = dstAuto;
                    step2 = !string.IsNullOrEmpty(afterName) ? afterName : finalAction;
                    step2Auto = !string.IsNullOrEmpty(afterName) && afterAuto;
                    step2IsFinal = false;
                    badgeMode = (inAtmo && !dstIsSurface) ? "atmo" : "flight";
                }
                if (inShip && qtState is not "aligning" and not "traveling")
                {
                    if ((samePlanet || sameMoon) && (dstIsSurface || !nearFinal)) navTip = Lang.T("ov_nav_om_tip");
                    else if (!string.IsNullOrEmpty(curPlanet) && !samePlanet && (inAtmo || (tel?.AltM != null && tel.AltM.Value < 90000f))) navTip = Lang.T("ov_nav_om_tip");
                }
            }
        }
        else if (!string.IsNullOrEmpty(qtDest))
        {
            step1 = qtDest;
            badgeMode = inAtmo ? "atmo" : "flight";
        }

        if (qtState is "aligning" or "traveling" && !atFinal)
        {
            badgeMode = "qt";
            if (!string.IsNullOrEmpty(qtDest))
            {
                if (crossSys && atGw && TelemetryClient.NormLocMatch(qtDest, gwName))
                {
                    step1 = Lang.T("ov_nav_tunnel", dstSys); step1Auto = false;
                    step2 = !string.IsNullOrEmpty(dstWithBody) ? dstWithBody : dstSys;
                    step2Auto = dstAuto; step2IsFinal = true;
                }
                else
                {
                    step1 = qtDest;
                    step1Auto = !string.IsNullOrEmpty(dstName) && TelemetryClient.NormLocMatch(qtDest, dstName) && dstAuto;
                    if (crossSys)
                    {
                        if (TelemetryClient.NormLocMatch(qtDest, gwName) || atGw)
                        {
                            step2 = !string.IsNullOrEmpty(dstWithBody) ? dstWithBody : dstSys;
                            step2Auto = dstAuto; step2IsFinal = true;
                        }
                        else { step2 = gwName; step2Auto = false; step2IsFinal = false; }
                    }
                    else if (!string.IsNullOrEmpty(dstName) && !TelemetryClient.NormLocMatch(qtDest, dstName))
                    {
                        step2 = dstWithBody; step2Auto = dstAuto; step2IsFinal = true;
                    }
                    else if (!string.IsNullOrEmpty(dstName))
                    {
                        step2 = !string.IsNullOrEmpty(afterName) ? afterName : finalAction;
                        step2Auto = !string.IsNullOrEmpty(afterName) && afterAuto;
                        step2IsFinal = false;
                    }
                }
            }
        }

        double? showDist = (!atFinal && qtDist.HasValue && qtDist.Value > 0 && (!crossSys || string.IsNullOrEmpty(qtDest) || TelemetryClient.NormLocMatch(qtDest, gwName) || qtState is "aligning" or "traveling")) ? qtDist : null;
        return new NavPlan
        {
            CurSys = curSys, CurPlanet = curPlanet, CurNode = !string.IsNullOrEmpty(curNode) ? curNode : curSys,
            CurPlace = curPlaceS, CurAutoLoad = curAuto,
            DstSys = dstSys, DstName = dstName, DstPlanet = dstPlanet, DstMoon = dstMoon, DstAutoLoad = dstAuto,
            CrossSys = crossSys, GwName = gwName, AtGw = atGw, AtFinal = atFinal, NearFinal = nearFinal,
            IsClimb = step1 == Lang.T("ov_nav_orbit_up"),
            NextWp = step1, Step1 = step1, Step1AutoLoad = step1Auto,
            Step2 = step2, Step2AutoLoad = step2Auto, Step2IsFinal = step2IsFinal,
            BadgeMode = badgeMode, Tip = navTip, ShowDist = showDist,
        };
    }

    public static JsonObject ToJson(NavPlan n)
    {
        if (n == null) return null;
        var steps = new JsonArray();
        if (!string.IsNullOrEmpty(n.Step1)) steps.Add(n.Step1);
        if (!string.IsNullOrEmpty(n.Step2)) steps.Add(n.Step2);
        var o = new JsonObject
        {
            ["cur_sys"] = n.CurSys, ["cur_planet"] = n.CurPlanet, ["cur_node"] = n.CurNode,
            ["cur_place"] = n.CurPlace, ["cur_auto_load"] = n.CurAutoLoad,
            ["dst_sys"] = n.DstSys, ["dst_name"] = n.DstName, ["dst_planet"] = n.DstPlanet, ["dst_moon"] = n.DstMoon,
            ["dst_auto_load"] = n.DstAutoLoad, ["cross_sys"] = n.CrossSys, ["gw_name"] = n.GwName, ["at_gw"] = n.AtGw,
            ["at_final"] = n.AtFinal, ["near_final"] = n.NearFinal, ["is_climb"] = n.IsClimb,
            ["next_wp"] = n.NextWp, ["step1"] = n.Step1, ["step1_auto_load"] = n.Step1AutoLoad,
            ["step2"] = n.Step2, ["step2_auto_load"] = n.Step2AutoLoad, ["step2_is_final"] = n.Step2IsFinal,
            ["badge_mode"] = n.BadgeMode, ["steps"] = steps, ["tip"] = n.Tip,
            ["target_idx"] = n.TargetIdx, ["progress"] = n.Progress,
        };
        if (n.ShowDist.HasValue) o["show_dist"] = n.ShowDist.Value;
        return o;
    }
}

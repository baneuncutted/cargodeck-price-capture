using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using static CargoDeckScanner.Lang;

namespace CargoDeckScanner;

class MainForm : Form
{
    static readonly Regex TerminalWords = new("COMMODIT|SHOP INVENTOR|LOCAL MARKET|IN DEMAND|YOUR INVENTOR|SHOP QUANTIT", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    static readonly Regex CodeRe = new("^[A-Z2-9]{12}$", RegexOptions.Compiled);
    static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(30) };

    // Großzügiges Desktop Flight-Deck Cockpit (identisch zur Linux Qt6 v1.14.1 Version)
    const int FW = 1020, FH = 748, SBW = 216, HDRH = 56, MW = 336, MH = 176;
    static readonly string Ver = typeof(MainForm).Assembly.GetName().Version is Version v ? $"{v.Major}.{v.Minor}.{v.Build}" : "1.14.1";

    readonly Config cfg = Config.Load();
    readonly bool startInTray, startRun, uiShot;
    readonly Dictionary<(string fam, float size, FontStyle style), Font> fontCache = new();
    bool excludeCaptureOk;
    AppPal P => AppPal.Of(cfg.AppTheme == "light");

    bool running, busy, wasScan, wasAuto;
    string lastPrint = "";
    DateTime nextAuto = DateTime.MinValue, lastPing = DateTime.MinValue;
    readonly List<JsonObject> queue = new();
    bool flushing, popped, pingBusy, rateWaitLogged;
    DateTime nextWebCheck = DateTime.MinValue, rateLimitUntil = DateTime.MinValue, lastWebTrueUtc = DateTime.MinValue;
    int paddleUnloading;
    Icon appIcon;
    readonly List<string> logLines = new();
    string lastTitle, lastSub, stateTitle, stateSub;
    string stateKind = "idle"; // idle | live | warn | bad
    int page;
    bool pairStale;

    // UI-Elemente (bei Sprach-, Theme- oder DPI-Wechsel sauber neu aufgebaut)
    Panel full, mini;
    readonly Panel[] pages = new Panel[6];
    readonly SideNavButton[] navBtns = new SideNavButton[6];
    Seg langSeg;
    RButton bTheme, bPin, bCompact, bMiniPin, bUnpin, bStart, bNow, bSave, bMiniScan, bMiniAuto, bMiniStart;
    TextBox tUrl, tCode;
    KeyBox kScan, kAuto, kOvlKey, kLockKey, kPeekKey;
    NumBox nInt;
    Toggle cAutoMode, cSound, cNotify, cAutostart, cTop;
    Toggle cOvOvl, cOvTel, cOvDeck;
    Label lState, lStateSub, lLast, lLastSub, lEngine, lMiniState, lMiniSub, lMiniLast, lQueue;
    Label lSidePair, lSideEng, lModOvlSub, lModTelSub, lModDeckSub, lOvlOpLbl;
    Panel sidePairDot, dot, miniDot;
    RButton bQueueOpen, bHeroCode;
    CardPanel updBanner, newsCard, logCard;
    PillBadge stBadge, kbdBadge, engBadge, updBadge, telBadge, ovTelBadge;
    Label lUpdTitle, lUpdSub, lUpdVer;
    RButton bUpdBanner, bUpdSet, bOvlTest;
    Seg segTestMode;
    OverlayPreviewBox ovlPreview;
    ReleaseInfo updInfo;
    bool updBusy, updChecking, showNews;
    string updMsg = "";
    ListBox log;
    NotifyIcon tray;
    ToolStripMenuItem miAuto, miPin, miCompact, miOvl, miOvlLock;
    ToolTip tips;
    System.Windows.Forms.Timer timer;
    bool loading;

    // Overlay, Astro Navigation & Star Citizen 5.0 Live-Telemetrie
    OverlayForm ovl;
    readonly StopVisitTracker visitTracker = new();
    readonly LegProgressTracker deckLegTrack = new();
    bool ovlAllowed, ovlBusy;
    bool ovlTestOn;
    int ovlTestMode; // 0=Orbit, 1=QT, 2=3D Grid
    DateTime nextOvl = DateTime.MinValue, nextFocusChk = DateTime.MinValue;
    JsonNode ovlData;
    readonly Dictionary<string, bool> keyWas = new();
    bool peekWaitRelease;
    Toggle cOvl, cGlog, cTelOn, cOvlLock, cOvlShipBar, cOvlGhost, cOvlAutoHide, cOvlZen, cOvlOled, cOvlExclCap, cAudioCo, cDeckOn, cDeckLan;
    Toggle cSyncShip, cSyncLoc, cSyncStep, cSyncContract, cSyncSess, cSyncBudget;
    ComboBox cbOvlZone, cbOvlMon;
    string[] monDeviceNames = Array.Empty<string>();
    TextBox tTelPass, tDeckUrl;
    RButton bTelEye, bDeckCopy;
    Label lDocOut, lDeckQrCap;
    QrBox qrBox;
    DeckServer deckSrv;
    bool telPassShown;
    Seg segUnit, segOvlTheme;
    NumBox nOvlOp;
    Label lGlog;
    TelemetryClient telClient;
    TelemetryState latestTel;
    string telStatus = "off";
    bool telPosting;
    DateTime lastTelPost = DateTime.MinValue;
    string lastTelSig;
    readonly HashSet<(string, int)> autostepDone = new();
    readonly HashSet<(string, int)> autostepBusy = new();
    readonly Dictionary<(string, int), long> autostepRetryMs = new();
    string autostepRoute;
    readonly object deckLock = new();
    readonly DateTime sessionStartUtc = DateTime.UtcNow;
    readonly List<(string kind, string label, long delta, string loc, string time)> ledgerEvents = new();
    int ledgerRuns, ledgerLosses;
    long? lastUec;
    bool crashWarn, hadCargoAboard;
    string crashShip = "", crashLoc = "", prevSrvHealth = "";
    (string ship, string loc) lastLocSaved = ("", "");
    readonly Dictionary<string, long> audioLastMs = new();
    GameLogWatcher glog;
    readonly object glogLock = new();
    bool glogSearching, glogPolling;
    int glogSearchGen;
    DateTime nextGlog = DateTime.MinValue;
    DateTime nextGlogSwitch = DateTime.MinValue;
    bool glogBusy;
    string ovlNote; long ovlNoteRev = -1; DateTime ovlNoteUntil;

    float k;
    int S(float v) => (int)Math.Round(v * k);

    Font F(string fam, float size, FontStyle style = FontStyle.Regular)
    {
        var key = (fam, size, style);
        if (!fontCache.TryGetValue(key, out var f))
            fontCache[key] = f = new Font(fam, size, style);
        return f;
    }

    Color StateColor() => stateKind switch { "live" => P.Good, "warn" => P.Warn, "bad" => P.Bad, _ => P.Dim };

    public MainForm(bool trayStart, bool run = false, bool updated = false, bool uiShot = false)
    {
        startInTray = trayStart; startRun = run; this.uiShot = uiShot;
        Lang.Code = cfg.Lang;
        showNews = updated || (Config.ConfigExisted && !string.Equals(cfg.LastSeenVersion, Ver, StringComparison.OrdinalIgnoreCase));
        if (!Config.ConfigExisted && string.IsNullOrEmpty(cfg.LastSeenVersion))
        {
            cfg.LastSeenVersion = Ver;
            cfg.Save();
        }
        LoadPendingQueue();
        AutoScaleMode = AutoScaleMode.None;
        k = DeviceDpi / 96f;
        Text = "SC CargoDeck Capture";
        BackColor = P.Bg; ForeColor = P.Text;
        Font = F("Segoe UI", 9.75f);
        FormBorderStyle = FormBorderStyle.FixedSingle; MaximizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        using (var s = typeof(MainForm).Assembly.GetManifestResourceStream("CargoDeckScanner.app.ico"))
            if (s != null) Icon = appIcon = new Icon(s);
        stateTitle = T("stopped"); stateSub = T("stopped_sub");
        lastTitle = T("last_none"); lastSub = "";
        Build();
        LoadForm();
        SetupTray();
        ApplyCompact(cfg.Compact, false);
        ApplyTopMost(cfg.TopMost, false);
        ovl = new OverlayForm(cfg, visitTracker);
        ovl.Command += (c, id) =>
        {
            if (c == "lock") { SetOvlLocked(true); return; }
            if (c == "reset_pos") { ResetOverlayPosition(); return; }
            _ = OvlCmd(c, id);
        };
        ovl.Moved2 += () => { if (IsDisposed || ovl == null || ovl.IsDisposed) return; cfg.OvlX = ovl.Left; cfg.OvlY = ovl.Top; cfg.OvlZone = "custom"; cfg.Save(); SyncOvlZoneCombo(); UpdateOvlPreview(); };
        ovl.Resized2 += () => { if (cfg.OvlZone != "custom") PositionOverlay(); };
        deckSrv = new DeckServer(BuildDeckStateJson, HandleDeckCmd);
        telClient = new TelemetryClient();
        telClient.StatusChanged += s =>
        {
            if (IsDisposed || !IsHandleCreated) return;
            try
            {
                BeginInvoke(new Action(() =>
                {
                    if (IsDisposed || Disposing) return;
                    var prev = telStatus;
                    telStatus = s;
                    lock (deckLock) { if (prev == "live" && s != "live" && hadCargoAboard) crashWarn = true; }
                    SyncTelBadge();
                }));
            }
            catch { }
        };
        telClient.StateChanged += st =>
        {
            if (IsDisposed || !IsHandleCreated) return;
            try { BeginInvoke(new Action(() => { if (!IsDisposed && !Disposing) OnTelState(st); })); } catch { }
        };
        if (!uiShot)
        {
            FlightNav.RefreshAutoLoadCacheAsync(cfg.Url);
            timer = new System.Windows.Forms.Timer { Interval = 50 };
            timer.Tick += Tick;
            timer.Start();
            ApplyTelemetryConf();
            ApplyOvl();
            SyncDeckServer();
        }
    }

    [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr h, int attr, ref int val, int size);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out RECT val, int size);
    [DllImport("user32.dll")] static extern bool SetWindowDisplayAffinity(IntPtr hWnd, uint dwAffinity);
    [DllImport("user32.dll", SetLastError = true)] static extern bool ChangeWindowMessageFilterEx(IntPtr hWnd, uint msg, uint action, IntPtr changeInfo);

    void ApplyTitleBarTheme()
    {
        if (!IsHandleCreated || IsDisposed) return;
        int dark = P.IsLight ? 0 : 1;
        int capBgr = P.IsLight ? 0x00F9F5F2 : 0x00080707;
        try { DwmSetWindowAttribute(Handle, 20, ref dark, 4); } catch { }
        try { DwmSetWindowAttribute(Handle, 35, ref capBgr, 4); } catch { }
        try { int r = 2; DwmSetWindowAttribute(Handle, 33, ref r, 4); } catch { }
    }

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        ApplyTitleBarTheme();
        try { excludeCaptureOk = SetWindowDisplayAffinity(Handle, 0x00000011); } catch { excludeCaptureOk = false; }
        if (Program.WM_SHOWME != 0) try { ChangeWindowMessageFilterEx(Handle, (uint)Program.WM_SHOWME, 1, IntPtr.Zero); } catch { }
        if (Program.WM_SCAN != 0) try { ChangeWindowMessageFilterEx(Handle, (uint)Program.WM_SCAN, 1, IntPtr.Zero); } catch { }
    }

    protected override void WndProc(ref Message m)
    {
        if (Program.WM_SHOWME != 0 && m.Msg == Program.WM_SHOWME) { ShowWindow(); return; }
        if (Program.WM_SCAN != 0 && m.Msg == Program.WM_SCAN)
        {
            if (!running) StartScanner();
            if (running) _ = Scan(false);
            return;
        }
        base.WndProc(ref m);
    }

    protected override void OnDpiChanged(DpiChangedEventArgs e)
    {
        base.OnDpiChanged(e);
        float nk = DeviceDpi / 96f;
        if (Math.Abs(nk - k) < 0.01f) return;
        ReadForm();
        k = nk;
        Build();
        LoadForm();
        ApplyCompact(cfg.Compact, false);
        ApplyTopMost(cfg.TopMost, false);
        ovl?.ApplySettings();
        PositionOverlay();
    }

    [DllImport("uxtheme.dll", CharSet = CharSet.Unicode)] static extern int SetWindowTheme(IntPtr h, string app, string id);
    void ApplyScrollbarTheme(Control c)
    {
        c.HandleCreated += (s, e) => { try { SetWindowTheme(c.Handle, P.IsLight ? "Explorer" : "DarkMode_Explorer", null); } catch { } };
    }
    void ApplyComboTheme(ComboBox cb)
    {
        cb.HandleCreated += (s, e) => { try { SetWindowTheme(cb.Handle, P.IsLight ? "Explorer" : "DarkMode_CFD", null); } catch { } };
    }

    // ---------------- UI Bausteine ----------------
    static Color FillOf(Control p) => p is CardPanel cp ? cp.Fill : p.BackColor;

    Label L(Control parent, string text, int x, int y, Color? col = null, float size = 9.5f, bool bold = false, int w = 0, int h = 0)
    {
        var l = new Label { Text = text, Left = S(x), Top = S(y), AutoSize = w == 0, ForeColor = col ?? P.Text, BackColor = FillOf(parent), Font = F("Segoe UI", size, bold ? FontStyle.Bold : FontStyle.Regular), UseMnemonic = false };
        if (w > 0) { l.Width = S(w); l.Height = S(h > 0 ? h : 22); }
        parent.Controls.Add(l); return l;
    }

    int Wrap(Control parent, string text, int x, int y, int w, Color col, float size = 8.75f, bool bold = false)
    {
        var f = F("Segoe UI", size, bold ? FontStyle.Bold : FontStyle.Regular);
        var sz = TextRenderer.MeasureText(text, f, new Size(S(w), int.MaxValue), TextFormatFlags.WordBreak);
        var l = new Label { Text = text, Left = S(x), Top = S(y), Width = S(w), Height = sz.Height + S(2), ForeColor = col, BackColor = FillOf(parent), Font = f, UseMnemonic = false };
        parent.Controls.Add(l);
        return y + (int)Math.Ceiling(l.Height / k);
    }

    TextBox Tb(Control parent, int x, int y, int w, bool mono = false)
    {
        var t = new TextBox { Left = S(x), Top = S(y), Width = S(w), BackColor = P.BgIn, ForeColor = P.Text, BorderStyle = BorderStyle.FixedSingle, Font = mono ? F("Consolas", 11.5f, FontStyle.Bold) : F("Segoe UI", 10f) };
        parent.Controls.Add(t); return t;
    }

    RButton Btn(Control parent, string text, int x, int y, int w, int h, bool primary, string iconKind = null, float size = 9.5f, bool iconRight = false)
    {
        var b = new RButton { Text = text, Left = S(x), Top = S(y), Width = S(w), Height = S(h), Primary = primary, LightTheme = P.IsLight, IconKind = iconKind, IconRight = iconRight, ForeColor = P.Text, Font = F("Segoe UI", size, FontStyle.Bold), Accent = P.Accent, Fill = P.Panel2, Line = P.Line2 };
        parent.Controls.Add(b); return b;
    }

    Toggle Tg(Control parent, string text, int x, int y, int maxW = 0)
    {
        var t = new Toggle { Text = text, Left = S(x), Top = S(y), LightTheme = P.IsLight, BackColor = FillOf(parent), ForeColor = P.Text, OnColor = P.Accent, OffColor = P.Panel3, Font = F("Segoe UI", 9.5f) };
        var sz = t.Measure(k);
        if (maxW > 0 && sz.Width > S(maxW)) sz.Width = S(maxW);
        t.Size = sz;
        parent.Controls.Add(t); return t;
    }

    KeyBox KB(Control parent, int x, int y, int w = 96)
    {
        var kb = new KeyBox { Left = S(x), Top = S(y), Width = S(w), Height = S(30), LightTheme = P.IsLight, FlatStyle = FlatStyle.Flat, Font = F("Segoe UI", 9.5f, FontStyle.Bold), Cursor = Cursors.Hand, UseVisualStyleBackColor = false, BackColor = P.Panel2, ForeColor = P.Accent, TabStop = true };
        kb.FlatAppearance.BorderColor = P.Line2; kb.FlatAppearance.MouseOverBackColor = P.Panel3;
        parent.Controls.Add(kb); return kb;
    }

    CardPanel Card(Control parent, int x, int y, int w, int h, string title = null)
    {
        var p = new CardPanel { Left = S(x), Top = S(y), Width = S(w), Height = S(h), Fill = P.Panel, LineColor = P.Line, BackColor = P.Panel, Radius = 12 };
        parent.Controls.Add(p);
        if (title != null) L(p, title, 16, 12, P.Muted, 9f, true);
        return p;
    }

    // Neutraler CargoDeck PillBadge (DESIGN_SYSTEM §1 Regel 9: immer Panel2 + Line2, niemals braun/grün/rot-getönte Füllung!)
    PillBadge Badge(Control parent, string text, int x, int y, int w, int h, Color fg, bool mono = false, float size = 8.5f)
    {
        var b = new PillBadge { Text = text, Left = S(x), Top = S(y), Width = S(w), Height = S(h), Fill = P.Panel2, Border = P.Line2, ForeColor = fg, Radius = 6, Font = F(mono ? "Consolas" : "Segoe UI", size, FontStyle.Bold) };
        parent.Controls.Add(b); return b;
    }

    void SetBadge(PillBadge b, string text, string kind)
    {
        if (b == null || b.IsDisposed) return;
        var fg = kind switch { "good" => P.Good, "warn" => P.Warn, "bad" => P.Bad, "acc" => P.Accent, _ => P.Muted };
        if (b.Text == text && b.ForeColor == fg && b.Fill == P.Panel2 && b.Border == P.Line2) return;
        b.Text = text;
        b.Fill = P.Panel2;
        b.Border = P.Line2;
        b.ForeColor = fg;
        b.Invalidate();
    }

    Panel Dot(Control parent, int x, int y, int size, Func<Color> colFn)
    {
        var d = new Panel { Left = S(x), Top = S(y), Width = S(size), Height = S(size), BackColor = FillOf(parent) };
        d.Paint += (s, e) =>
        {
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            using var b = new SolidBrush(colFn());
            e.Graphics.FillEllipse(b, 0.5f, 0.5f, d.Width - 1.5f, d.Height - 1.5f);
        };
        parent.Controls.Add(d); return d;
    }

    Panel HLine(Control parent, int x, int y, int w)
    {
        var ln = new Panel { Left = S(x), Top = S(y), Width = S(w), Height = 1, BackColor = P.Line };
        parent.Controls.Add(ln); return ln;
    }

    int PageHeader(Control parent, string titleKey, string subKey)
    {
        L(parent, T(titleKey), 0, 0, P.Text, 14f, true);
        return Wrap(parent, T(subKey), 0, 26, 740, P.Muted, 9f) + 12;
    }

    void OnScanKeyChanged(KeyBox kb)
    {
        if (kb == kScan && kAuto != null && kb.Vk == kAuto.Vk) { kb.Vk = cfg.ScanVk; Log(T("same_key")); Beep(Sound.Error); return; }
        if (kb == kAuto && kScan != null && kb.Vk == kScan.Vk) { kb.Vk = cfg.AutoVk; Log(T("same_key")); Beep(Sound.Error); return; }
        ReadForm();
        wasScan = wasAuto = true;
        if (running) ShowRunning();
        if (bSave != null && !bSave.IsDisposed) { bSave.Primary = true; bSave.Invalidate(); }
        Log(T("new_key", KeyNames.Name(kb.Vk)));
    }

    static readonly int[] ReservedOvlVks = { 0x52, 0x4E, 0x25, 0x26, 0x27, 0x28, 0x0D };

    void OnOverlayKeyChanged(KeyBox kb, int curVk, Action<int> setter)
    {
        int vk = kb.Vk;
        if (vk <= 0) { kb.Vk = curVk; return; }
        bool dup = (kb != kOvlKey && vk == cfg.OvlKeyVk)
            || (kb != kLockKey && vk == cfg.LockKeyVk)
            || (kb != kPeekKey && vk == cfg.OvlPeekVk)
            || (kb != kPeekKey && ReservedOvlVks.Contains(vk));
        if (dup)
        {
            kb.Vk = curVk;
            Log(T("same_key"));
            Beep(Sound.Error);
            return;
        }
        setter(vk);
        cfg.Save();
        keyWas["ovl"] = true;
        keyWas["lock"] = true;
        if (kb == kPeekKey) peekWaitRelease = true;
        Log(T("new_key", KeyNames.Name(vk)));
    }

    // ---------------- Aufbau (6-Seiten Flight-Deck Cockpit + Sidebar + Dual Theme) ----------------
    void Build()
    {
        SuspendLayout();
        while (Controls.Count > 0) { var c0 = Controls[0]; Controls.RemoveAt(0); c0.Dispose(); }
        tips?.Dispose(); tips = new ToolTip();
        BackColor = P.Bg; ForeColor = P.Text;
        ApplyTitleBarTheme();

        full = new Panel { Left = 0, Top = 0, Width = S(FW), Height = S(FH), BackColor = P.Bg };
        mini = new Panel { Left = 0, Top = 0, Width = S(MW), Height = S(MH), BackColor = P.Bg, Visible = false };
        Controls.Add(full); Controls.Add(mini);

        // ---- Obere Kopfzeile (56 px)
        var hdr = new Panel { Left = 0, Top = 0, Width = S(FW), Height = S(HDRH), BackColor = P.Panel };
        full.Controls.Add(hdr);
        var logo = new LogoMark { Left = S(16), Top = S(11), Width = S(34), Height = S(34), LightTheme = P.IsLight, BackColor = P.Panel };
        hdr.Controls.Add(logo);
        var brand = new Wordmark { Left = S(60), Top = S(8), BackColor = P.Panel, ForeColor = P.Text, Accent = P.Accent, Font = F("Segoe UI", 13f, FontStyle.Bold) };
        using (var mg = CreateGraphics()) brand.Size = brand.Measure(mg, k);
        hdr.Controls.Add(brand);
        L(hdr, $"{T("subtitle")} · v{Ver}", 60, 32, P.Dim, 8.25f);

        langSeg = new Seg { Left = S(FW - 234), Top = S(13), Width = S(104), Height = S(30), LightTheme = P.IsLight, Items = new[] { "DE", "EN", "FR" }, Font = F("Segoe UI", 8.5f), ForeColor = P.Text, Fill = P.BgIn, Line = P.Line, Accent = P.Accent, Muted = P.Dim };
        langSeg.Selected = Lang.Code == "fr" ? 2 : Lang.Code == "en" ? 1 : 0;
        langSeg.Changed += (s, e) => { var code = langSeg.Selected == 2 ? "fr" : langSeg.Selected == 1 ? "en" : "de"; if (!IsDisposed && IsHandleCreated) BeginInvoke(new Action(() => SwitchLang(code))); else SwitchLang(code); };
        hdr.Controls.Add(langSeg);

        bTheme = Btn(hdr, "", FW - 122, 13, 32, 30, false, P.IsLight ? "moon" : "sun", 9.5f);
        tips.SetToolTip(bTheme, T(P.IsLight ? "theme_to_dark" : "theme_to_light"));
        bTheme.Click += (s, e) => { if (!IsDisposed && IsHandleCreated) BeginInvoke(new Action(() => { if (!IsDisposed) ToggleAppTheme(); })); else ToggleAppTheme(); };

        bPin = Btn(hdr, "", FW - 84, 13, 32, 30, false, "pin", 9.5f);
        bPin.Click += (s, e) => ApplyTopMost(!cfg.TopMost, true);

        bCompact = Btn(hdr, "", FW - 46, 13, 32, 30, false, "compact", 9.5f);
        tips.SetToolTip(bCompact, T("compact_on"));
        bCompact.Click += (s, e) => ApplyCompact(true, true);

        HLine(full, 0, HDRH, FW);

        // ---- Linke Sidebar (216 px)
        var sb = new Panel { Left = 0, Top = S(HDRH + 1), Width = S(SBW), Height = S(FH - HDRH - 1), BackColor = P.Panel };
        full.Controls.Add(sb);
        var vdiv = new Panel { Left = S(SBW), Top = S(HDRH + 1), Width = 1, Height = S(FH - HDRH - 1), BackColor = P.Line };
        full.Controls.Add(vdiv);

        int sy = 14;
        void AddSection(string secKey, (int idx, string key, string ico)[] items)
        {
            L(sb, T(secKey), 18, sy, P.Dim, 7.75f, true);
            sy += 20;
            foreach (var (idx, key, ico) in items)
            {
                var nb = new SideNavButton { Left = S(12), Top = S(sy), Width = S(SBW - 24), Height = S(36), Text = T(key), IconKind = ico, LightTheme = P.IsLight, Font = F("Segoe UI", 9.5f), BackColor = P.Panel };
                int captureIdx = idx;
                nb.Click += (s, e) => ShowPage(captureIdx);
                sb.Controls.Add(nb);
                navBtns[idx] = nb;
                sy += 40;
            }
            sy += 12;
        }
        AddSection("sec_start", new[] { (0, "nav_overview", "overview") });
        AddSection("sec_modules", new[] { (1, "nav_overlay", "overlay"), (2, "nav_telemetry", "telemetry"), (3, "nav_deck", "deck") });
        AddSection("sec_system", new[] { (4, "nav_scanner", "scanner"), (5, "nav_help_sys", "help") });

        int footY = FH - HDRH - 104;
        HLine(sb, 14, footY, SBW - 28);
        sidePairDot = Dot(sb, 18, footY + 18, 8, () => pairStale ? P.Bad : CodeRe.IsMatch(cfg.Code) ? P.Good : P.Warn);
        lSidePair = L(sb, PairStatusLabel(), 32, footY + 13, P.Text, 8.75f, true, SBW - 44, 18);
        lSidePair.Cursor = Cursors.Hand;
        lSidePair.Click += (s, e) => ShowPage(4);
        lSideEng = L(sb, "OCR: " + T("engine_load"), 18, footY + 36, P.Dim, 8f, false, SBW - 30, 16);
        var bSideSite = Btn(sb, T("open_site"), 14, footY + 60, SBW - 28, 30, false, "arrow_r", 8.5f, true);
        bSideSite.Click += (s, e) => OpenSite();

        // ---- Rechter Hauptbereich (Update Banner + News + 6 Seiten)
        int mainX = SBW + 24, mainW = FW - mainX - 30;
        updBanner = Card(full, mainX, HDRH + 14, mainW, 56);
        updBanner.LineColor = P.Line2;
        lUpdTitle = L(updBanner, "", 16, 8, P.Warn, 9.5f, true, mainW - 160, 20);
        lUpdSub = L(updBanner, "", 16, 29, P.Muted, 8.25f, false, mainW - 160, 18);
        bUpdBanner = Btn(updBanner, T("upd_btn"), mainW - 134, 12, 120, 32, true, null, 8.75f);
        bUpdBanner.Click += (s, e) => _ = StartUpdateAsync();
        updBanner.Visible = false;

        newsCard = BuildNewsCard(mainX, mainW);
        full.Controls.Add(newsCard);

        for (int i = 0; i < 6; i++)
        {
            var pg = new Panel { Left = S(mainX), Top = S(HDRH + 18), Width = S(mainW + 24), Height = S(FH - HDRH - 28), BackColor = P.Bg, AutoScroll = true, Visible = false };
            ApplyScrollbarTheme(pg);
            full.Controls.Add(pg);
            pages[i] = pg;
        }

        BuildOverview(mainW);
        BuildOverlayPage(mainW);
        BuildTelemetryPage(mainW);
        BuildDeckPage(mainW);
        BuildScannerPage(mainW);
        BuildHelpPage(mainW);
        BuildMini();

        SyncPinControls();
        SyncTelBadge();
        SyncModuleTiles();
        RenderUpdateUi();
        ShowEngine();
        ShowPage(page);
        ShowQueue();
        ResumeLayout();
    }

    string PairStatusLabel() => pairStale ? T("pair_stale") : CodeRe.IsMatch(cfg.Code) ? T("pair_ok") : T("pair_missing");

    List<string> CurrentNotes()
    {
        if (cfg.PendingNotes != null && cfg.PendingNotes.Count > 0)
        {
            if (cfg.PendingNotes.TryGetValue(Lang.Code, out var l1) && l1 != null && l1.Count > 0) return l1.Take(4).ToList();
            if (cfg.PendingNotes.TryGetValue("en", out var l2) && l2 != null && l2.Count > 0) return l2.Take(4).ToList();
            if (cfg.PendingNotes.TryGetValue("de", out var l3) && l3 != null && l3.Count > 0) return l3.Take(4).ToList();
        }
        return Updater.DefaultWhatsNew(Lang.Code);
    }

    CardPanel BuildNewsCard(int mainX, int mainW)
    {
        var nc = new CardPanel { Left = S(mainX), Top = S(HDRH + 14), Width = S(mainW), Height = S(100), Fill = P.Panel, LineColor = P.Line2, BackColor = P.Panel, Radius = 12, Visible = false };
        L(nc, T("news_title", Ver), 16, 10, P.Good, 9.5f, true, mainW - 140, 20);
        var bOk = Btn(nc, T("news_ok"), mainW - 110, 8, 94, 26, false, null, 8.5f);
        bOk.Click += (s, e) => DismissNews();
        int ny = 36;
        foreach (var pt in CurrentNotes())
        {
            var bl = new Panel { Left = S(17), Top = S(ny + 5), Width = S(5), Height = S(5), BackColor = P.Panel };
            bl.Paint += (s, e) => { e.Graphics.SmoothingMode = SmoothingMode.AntiAlias; using var b = new SolidBrush(P.Accent); e.Graphics.FillEllipse(b, 0, 0, bl.Width - 1, bl.Height - 1); };
            nc.Controls.Add(bl);
            ny = Wrap(nc, pt, 30, ny, mainW - 46, P.Text, 8.5f) + 3;
        }
        nc.Height = S(ny + 8);
        return nc;
    }

    void LayoutTopBanner()
    {
        if (IsDisposed || pages[0] == null || pages[0].IsDisposed) return;
        int topPx = S(HDRH + 14);
        if (updBanner != null && updBanner.Visible) { updBanner.Top = topPx; topPx = updBanner.Bottom + S(10); }
        if (newsCard != null && newsCard.Visible) { newsCard.Top = topPx; topPx = newsCard.Bottom + S(10); }
        if (topPx == S(HDRH + 14)) topPx = S(HDRH + 18);
        int hPx = Math.Max(S(260), S(FH - 14) - topPx);
        foreach (var pg in pages) if (pg != null && !pg.IsDisposed) { pg.Top = topPx; pg.Height = hPx; }
    }

    // ---- Seite 0: Übersicht (Hero Scanner + Modul-Kacheln + Verlauf)
    void BuildOverview(int mw)
    {
        var p = pages[0];
        int y0 = PageHeader(p, "nav_overview", "pg_ov_sub");
        int lw = 398, rx = lw + 14, rw = mw - rx;

        // Linke Spalte: Hero Status + Start/Scan + Automatik + Letzter Scan
        bool needCode = !CodeRe.IsMatch(cfg.Code);
        var hero = Card(p, 0, y0, lw, needCode ? 236 : 196);
        dot = Dot(hero, 16, 20, 9, StateColor);
        lState = L(hero, stateTitle, 32, 13, P.Text, 12.5f, true, lw - 140, 24);
        stBadge = Badge(hero, T("badge_idle"), lw - 104, 14, 88, 22, P.Muted);
        ApplyStatusBadge();
        lStateSub = L(hero, stateSub, 16, 44, P.Muted, 8.75f, false, lw - 32, 36);
        var lKey = L(hero, T("key_scan"), 16, 84, P.Dim, 8.5f);
        int kbdX = Math.Max(98, 16 + (int)Math.Ceiling(lKey.PreferredWidth / k) + 10);
        string kbdTxt = $"{T("ctrl")} {KeyNames.Name(cfg.ScanVk)}";
        int kbdW = Math.Clamp((int)Math.Ceiling(TextRenderer.MeasureText(kbdTxt, F("Consolas", 8.75f, FontStyle.Bold)).Width / k) + 18, 86, lw - kbdX - 16);
        kbdBadge = Badge(hero, kbdTxt, kbdX, 80, kbdW, 24, P.Accent, true, 8.75f);

        int btnY = 114;
        if (needCode)
        {
            L(hero, T("hero_need_code"), 16, 108, P.Warn, 8.25f, false, lw - 148, 28);
            bHeroCode = Btn(hero, T("hero_enter_code"), lw - 128, 106, 112, 26, false, null, 8.25f);
            bHeroCode.Click += (s, e) => ShowPage(4);
            btnY = 144;
        }
        int halfW = (lw - 42) / 2;
        bStart = Btn(hero, running ? T("stop") : T("start"), 16, btnY, halfW, 40, !running, running ? "stop" : "play", 9.75f);
        bNow = Btn(hero, T("scan_now"), 16 + halfW + 10, btnY, lw - 32 - halfW - 10, 40, false, "scan", 9.5f);
        bStart.Click += (s, e) => { if (running) StopScanner(); else StartScanner(); };
        bNow.Click += async (s, e) =>
        {
            if (!running) StartScanner();
            if (!running) return;
            if (!cfg.Compact && !cfg.TopMost && !excludeCaptureOk) WindowState = FormWindowState.Minimized;
            await Task.Delay(excludeCaptureOk ? 120 : 700);
            if (IsDisposed || !running) return;
            await Scan(false);
        };

        int ly = y0 + (int)Math.Ceiling(hero.Height / k) + 12;
        var am = Card(p, 0, ly, lw, 50);
        cAutoMode = Tg(am, T("auto"), 14, 12);
        var lSec = L(am, T("seconds"), 0, 15, P.Muted, 9f);
        int secW = (int)Math.Ceiling(lSec.PreferredWidth / k);
        lSec.Left = S(lw - 14 - secW);
        int nIntX = lw - 14 - secW - 8 - 54;
        nInt = new NumBox { Left = S(nIntX), Top = S(11), Width = S(54), Height = S(28), Minimum = 3, Maximum = 60, Value = 5, Fill = P.BgIn, Line = P.Line2, Accent = P.Accent, Muted = P.Muted, ForeColor = P.Text, Font = F("Segoe UI", 9.25f) };
        am.Controls.Add(nInt);
        var lEv = L(am, T("every"), 0, 15, P.Muted, 9f);
        lEv.Left = S(Math.Max(148, nIntX - 8 - (int)Math.Ceiling(lEv.PreferredWidth / k)));
        foreach (Control ac in am.Controls) ac.Top = (am.Height - ac.Height) / 2 + (ac is Label ? S(2) : 0);
        cAutoMode.CheckedChanged += (s, e) => { if (loading) return; ReadForm(); if (running) ShowRunning(); SyncAuto(); };
        nInt.ValueChanged += (s, e) => { if (loading) return; ReadForm(); if (running) ShowRunning(); };
        ly += 62;

        var ls = Card(p, 0, ly, lw, 102, T("last_title"));
        lLast = L(ls, lastTitle, 16, 36, P.Text, 10f, true, lw - 32, 22);
        lLastSub = L(ls, lastSub, 16, 60, P.Muted, 8.5f, false, lw - 32, 34);
        bQueueOpen = Btn(ls, T("q_open"), lw - 146, 8, 130, 26, false, "arrow_r", 8.5f, true);
        bQueueOpen.Click += (s, e) => OpenSite();
        ly += 114;

        // Verlauf links unten
        logCard = Card(p, 0, ly, lw, Math.Max(176, 560 - (ly - y0)), T("log_title"));
        engBadge = Badge(logCard, T("engine_load"), lw - 110, 9, 94, 22, P.Muted);
        HLine(logCard, 14, 38, lw - 28);
        log = new ListBox { Left = S(14), Top = S(44), Width = S(lw - 28), Height = Math.Max(S(80), logCard.Height - S(52)), BackColor = P.Panel, ForeColor = P.Muted, BorderStyle = BorderStyle.None, IntegralHeight = false, Font = F("Consolas", 8.25f), SelectionMode = SelectionMode.None };
        foreach (var ln in logLines) log.Items.Add(ln);
        ApplyScrollbarTheme(log);
        logCard.Controls.Add(log);

        // Rechte Spalte: 3 kompakte Modul-Karten (Overlay, Telemetrie, Handy & Tablet)
        int ry = y0;
        var mOvl = Card(p, rx, ry, rw, 108);
        L(mOvl, T("tile_ovl"), 16, 14, P.Text, 10f, true, rw - 76, 20);
        cOvOvl = Tg(mOvl, "", rw - 56, 12);
        cOvOvl.CheckedChanged += (s, e) => { if (loading) return; cfg.Overlay = cOvOvl.Checked; cfg.Save(); if (cOvl != null) { loading = true; cOvl.Checked = cfg.Overlay; loading = false; } ApplyOvl(); SyncModuleTiles(); UpdateOvlPreview(); };
        lModOvlSub = L(mOvl, "", 16, 40, P.Muted, 8.5f, false, rw - 32, 22);
        var bModOvl = Btn(mOvl, T("mod_configure"), 16, 68, 118, 28, false, null, 8.5f);
        bModOvl.Click += (s, e) => ShowPage(1);
        ry += 120;

        var mTel = Card(p, rx, ry, rw, 114);
        L(mTel, T("tile_tel"), 16, 14, P.Text, 10f, true, rw - 178, 20);
        ovTelBadge = Badge(mTel, T("tel_st_off"), rw - 154, 13, 92, 22, P.Muted);
        cOvTel = Tg(mTel, "", rw - 56, 12);
        cOvTel.CheckedChanged += (s, e) => { if (loading) return; cfg.TelOn = cOvTel.Checked; cfg.Save(); if (cTelOn != null) { loading = true; cTelOn.Checked = cfg.TelOn; loading = false; } ApplyTelemetryConf(); SyncModuleTiles(); };
        lModTelSub = L(mTel, T("mod_tel_idle"), 16, 42, P.Muted, 8.5f, false, rw - 32, 24);
        var bModTel = Btn(mTel, T("mod_setup"), 16, 74, 118, 28, false, null, 8.5f);
        bModTel.Click += (s, e) => ShowPage(2);
        ry += 126;

        var mDk = Card(p, rx, ry, rw, 108);
        L(mDk, T("tile_deck"), 16, 14, P.Text, 10f, true, rw - 76, 20);
        cOvDeck = Tg(mDk, "", rw - 56, 12);
        cOvDeck.CheckedChanged += (s, e) => { if (loading) return; cfg.DeckOn = cOvDeck.Checked; cfg.Save(); if (cDeckOn != null) { loading = true; cDeckOn.Checked = cfg.DeckOn; loading = false; } SyncDeckServer(); SyncModuleTiles(); };
        lModDeckSub = L(mDk, T("mod_dk_idle"), 16, 40, P.Muted, 8.5f, false, rw - 32, 22);
        var bModDk = Btn(mDk, T("mod_open_qr"), 16, 68, 118, 28, false, null, 8.5f);
        bModDk.Click += (s, e) => ShowPage(3);
        ry += 120;

        // EAC Safe Kurzbox rechts unten
        var mEac = Card(p, rx, ry, rw, 142, T("eac_card"));
        int ey = 36;
        foreach (var ek in new[] { "eac_p1", "eac_p2", "eac_p3", "eac_p4" })
            ey = Wrap(mEac, "·  " + T(ek), 16, ey, rw - 32, P.Muted, 8.25f) + 5;
        mEac.Height = S(ey + 8);
        L(p, " ", 0, Math.Max(ly + 190, ry + (int)Math.Ceiling(mEac.Height / k) + 14), P.Bg, 6f);
    }

    // ---- Seite 1: Ingame Overlay (Position, 16:9 Live Preview, 1:1 Test, Stil, Schutz, Hotkeys)
    void BuildOverlayPage(int mw)
    {
        var p = pages[1];
        int y0 = PageHeader(p, "nav_overlay", "pg_ovl_sub");
        int lw = 392, rx = lw + 14, rw = mw - rx;

        // Linke Spalte: Darstellung & Position
        var cBase = Card(p, 0, y0, lw, 266, T("ovl_base_card"));
        cOvl = Tg(cBase, T("ov_show"), 16, 38, lw - 32);
        cOvlLock = Tg(cBase, T("ovl_lock"), 16, 70, lw - 32);
        L(cBase, T("ov_zone"), 16, 108, P.Text, 9f);
        cbOvlZone = new ComboBox { Left = S(lw - 196), Top = S(104), Width = S(180), DropDownStyle = ComboBoxStyle.DropDownList, BackColor = P.BgIn, ForeColor = P.Text, FlatStyle = FlatStyle.Flat, Font = F("Segoe UI", 8.5f) };
        ApplyComboTheme(cbOvlZone);
        cbOvlZone.Items.AddRange(new object[] { T("zone_mid_right"), T("zone_top_left"), T("zone_mid_left"), T("zone_bot_right"), T("zone_uw_left"), T("zone_uw_right"), T("zone_custom") });
        cbOvlZone.SelectedIndex = ZoneKeyToIdx(cfg.OvlZone);
        cbOvlZone.SelectedIndexChanged += (s, e) => { if (loading) return; cfg.OvlZone = ZoneIdxToKey(cbOvlZone.SelectedIndex); if (cfg.OvlZone != "custom") { cfg.OvlX = int.MinValue; cfg.OvlY = int.MinValue; } cfg.Save(); PositionOverlay(); UpdateOvlPreview(); };
        cBase.Controls.Add(cbOvlZone);

        L(cBase, T("ov_mon"), 16, 140, P.Text, 9f);
        cbOvlMon = new ComboBox { Left = S(lw - 196), Top = S(136), Width = S(180), DropDownStyle = ComboBoxStyle.DropDownList, BackColor = P.BgIn, ForeColor = P.Text, FlatStyle = FlatStyle.Flat, Font = F("Segoe UI", 8.5f) };
        ApplyComboTheme(cbOvlMon);
        PopulateMonitors();
        cbOvlMon.SelectedIndexChanged += (s, e) =>
        {
            if (loading) return;
            cfg.OvlMonitor = cbOvlMon.SelectedIndex <= 0 || cbOvlMon.SelectedIndex - 1 >= monDeviceNames.Length ? "auto" : monDeviceNames[cbOvlMon.SelectedIndex - 1];
            cfg.Save(); PositionOverlay();
        };
        cBase.Controls.Add(cbOvlMon);

        L(cBase, T("ovl_theme"), 16, 178, P.Text, 9f);
        segOvlTheme = new Seg { Left = S(lw - 196), Top = S(172), Width = S(180), Height = S(30), LightTheme = P.IsLight, Items = new[] { T("ovl_dark"), T("ovl_light") }, Font = F("Segoe UI", 8.5f), ForeColor = P.Text, Fill = P.BgIn, Line = P.Line, Accent = P.Accent, Muted = P.Dim };
        segOvlTheme.Selected = cfg.OvlTheme == "light" ? 1 : 0;
        segOvlTheme.Changed += (s, e) => { if (loading) return; cfg.OvlTheme = segOvlTheme.Selected == 1 ? "light" : "dark"; cfg.Save(); ovl?.ApplySettings(); UpdateOvlPreview(); };
        cBase.Controls.Add(segOvlTheme);

        lOvlOpLbl = L(cBase, FormatOpacityLabel(cfg.OvlOpacity), 16, 218, P.Text, 8.75f, false, lw - 96, 22);
        nOvlOp = new NumBox { Left = S(lw - 76), Top = S(213), Width = S(60), Height = S(28), Minimum = 30, Maximum = 98, Value = Math.Clamp(cfg.OvlOpacity, 30, 98), Fill = P.BgIn, Line = P.Line2, Accent = P.Accent, Muted = P.Muted, ForeColor = P.Text, Font = F("Segoe UI", 9.25f) };
        nOvlOp.ValueChanged += (s, e) => { if (loading) return; cfg.OvlOpacity = Math.Clamp(nOvlOp.Value, 30, 98); cfg.Save(); lOvlOpLbl.Text = FormatOpacityLabel(cfg.OvlOpacity); ovl?.ApplySettings(); UpdateOvlPreview(); };
        cBase.Controls.Add(nOvlOp);

        int ly = y0 + 278;
        var cProt = Card(p, 0, ly, lw, 266, T("ovl_prot_card"));
        cOvlShipBar = Tg(cProt, T("r_ovl_ship_t"), 16, 38, lw - 32);
        cOvlGhost = Tg(cProt, T("ovl_ghost_5"), 16, 70, lw - 32);
        cOvlAutoHide = Tg(cProt, T("ovl_autohide_all"), 16, 102, lw - 32);
        cOvlZen = Tg(cProt, T("ov_zen"), 16, 134, lw - 32);
        cOvlOled = Tg(cProt, T("ov_oled"), 16, 166, lw - 32);
        cOvlExclCap = Tg(cProt, T("ov_excl_cap"), 16, 198, lw - 32);
        cAudioCo = Tg(cProt, T("audio_copilot"), 16, 230, lw - 32);

        // Rechte Spalte: 16:9 Live-Vorschau + 1:1 Echt-Test + Tastenkürzel
        var cPrev = Card(p, rx, y0, rw, 292, T("ovl_prev_card"));
        ovlPreview = new OverlayPreviewBox { Left = S(16), Top = S(38), Width = S(rw - 32), Height = S(148), LightTheme = P.IsLight };
        cPrev.Controls.Add(ovlPreview);
        segTestMode = new Seg { Left = S(16), Top = S(196), Width = S(rw - 32), Height = S(28), LightTheme = P.IsLight, Items = new[] { T("ovl_m_orbit"), T("ovl_m_qt"), T("ovl_m_grid") }, Font = F("Segoe UI", 8.25f), ForeColor = P.Text, Fill = P.BgIn, Line = P.Line, Accent = P.Accent, Muted = P.Dim };
        segTestMode.Selected = ovlTestMode;
        segTestMode.Changed += (s, e) => { ovlTestMode = segTestMode.Selected; if (ovlTestOn) PushTestOverlayData(); };
        cPrev.Controls.Add(segTestMode);
        bOvlTest = Btn(cPrev, T(ovlTestOn ? "ovl_test_off" : "ovl_test_on"), 16, 232, rw - 32, 32, !ovlTestOn, null, 8.75f);
        bOvlTest.Click += (s, e) => ToggleOverlayTest();
        int thY = Wrap(cPrev, T("ovl_test_hint"), 16, 270, rw - 32, P.Dim, 8f);
        cPrev.Height = S(thY + 12);

        int ry = y0 + (int)Math.Ceiling(cPrev.Height / k) + 12;
        var cKeys = Card(p, rx, ry, rw, 194, T("ovl_keys_card"));
        int khY = Wrap(cKeys, T("keys_hint"), 16, 34, rw - 32, P.Dim, 8.25f) + 10;
        L(cKeys, T("key_ovl"), 16, khY + 6, P.Text, 9f, false, 148, 22);
        L(cKeys, T("ctrl_alt"), rw - 170, khY + 6, P.Muted, 8.5f);
        kOvlKey = KB(cKeys, rw - 102, khY, 86);
        kOvlKey.Changed += (s, e) => OnOverlayKeyChanged(kOvlKey, cfg.OvlKeyVk, vk => cfg.OvlKeyVk = vk);

        L(cKeys, T("key_lock"), 16, khY + 44, P.Text, 9f, false, 148, 22);
        L(cKeys, T("ctrl_alt"), rw - 170, khY + 44, P.Muted, 8.5f);
        kLockKey = KB(cKeys, rw - 102, khY + 38, 86);
        kLockKey.Changed += (s, e) => OnOverlayKeyChanged(kLockKey, cfg.LockKeyVk, vk => cfg.LockKeyVk = vk);

        L(cKeys, T("key_peek"), 16, khY + 82, P.Text, 9f, false, 168, 22);
        kPeekKey = KB(cKeys, rw - 102, khY + 76, 86);
        kPeekKey.Changed += (s, e) => OnOverlayKeyChanged(kPeekKey, cfg.OvlPeekVk, vk => cfg.OvlPeekVk = vk);
        cKeys.Height = S(khY + 118);

        cOvl.CheckedChanged += (s, e) => { if (loading) return; cfg.Overlay = cOvl.Checked; cfg.Save(); if (cOvOvl != null) { loading = true; cOvOvl.Checked = cfg.Overlay; loading = false; } ApplyOvl(); SyncModuleTiles(); UpdateOvlPreview(); };
        cOvlLock.CheckedChanged += (s, e) => { if (loading) return; SetOvlLocked(cOvlLock.Checked); UpdateOvlPreview(); };
        cOvlShipBar.CheckedChanged += (s, e) => { if (loading) return; cfg.OvlShipBar = cOvlShipBar.Checked; cfg.Save(); ovl?.ApplySettings(); };
        cOvlGhost.CheckedChanged += (s, e) => { if (loading) return; cfg.OvlGhost = cOvlGhost.Checked; cfg.Save(); ovl?.ApplySettings(); };
        cOvlAutoHide.CheckedChanged += (s, e) => { if (loading) return; cfg.OvlAutoHide = cOvlAutoHide.Checked; cfg.Save(); ovl?.ApplySettings(); };
        cOvlZen.CheckedChanged += (s, e) => { if (loading) return; cfg.OvlZen = cOvlZen.Checked; cfg.Save(); ovl?.ApplySettings(); UpdateOvlPreview(); };
        cOvlOled.CheckedChanged += (s, e) => { if (loading) return; cfg.OvlOled = cOvlOled.Checked; cfg.Save(); ovl?.ApplySettings(); };
        cOvlExclCap.CheckedChanged += (s, e) => { if (loading) return; cfg.OvlExcludeCapture = cOvlExclCap.Checked; cfg.Save(); ovl?.ApplySettings(); };
        cAudioCo.CheckedChanged += (s, e) => { if (loading) return; cfg.AudioCopilot = cAudioCo.Checked; cfg.Save(); };

        UpdateOvlPreview();
        L(p, " ", 0, Math.Max(ly + 278, ry + (int)Math.Ceiling(cKeys.Height / k) + 14), P.Bg, 6f);
    }

    // ---- Seite 2: Telemetrie & Sync + Game.log
    void BuildTelemetryPage(int mw)
    {
        var p = pages[2];
        int y0 = PageHeader(p, "nav_telemetry", "pg_tel_sub");
        int lw = 380, rx = lw + 14, rw = mw - rx;

        var pTel = Card(p, 0, y0, lw, 300, T("tel_card"));
        telBadge = Badge(pTel, T("tel_st_off"), lw - 108, 9, 92, 22, P.Muted);
        cTelOn = Tg(pTel, T("tel_on"), 16, 38, lw - 32);
        L(pTel, T("tel_pass"), 16, 74, P.Muted, 8.75f);
        tTelPass = Tb(pTel, 16, 94, lw - 114); tTelPass.UseSystemPasswordChar = !telPassShown; tTelPass.MaxLength = 128;
        bTelEye = Btn(pTel, T(telPassShown ? "ovl_hide_pw" : "ovl_show_pw"), lw - 92, 92, 76, 28, false, null, 8.5f);
        bTelEye.Click += (s, e) => { telPassShown = !telPassShown; tTelPass.UseSystemPasswordChar = !telPassShown; bTelEye.Text = T(telPassShown ? "ovl_hide_pw" : "ovl_show_pw"); bTelEye.Invalidate(); };

        L(pTel, T("tel_unit"), 16, 134, P.Text, 9.25f);
        segUnit = new Seg { Left = S(lw - 144), Top = S(128), Width = S(128), Height = S(30), LightTheme = P.IsLight, Items = new[] { "km/h", "m/s" }, Font = F("Segoe UI", 8.5f), ForeColor = P.Text, Fill = P.BgIn, Line = P.Line, Accent = P.Accent, Muted = P.Dim };
        segUnit.Selected = cfg.TelSpeedUnit == "ms" ? 1 : 0;
        segUnit.Changed += (s, e) => { if (loading) return; cfg.TelSpeedUnit = segUnit.Selected == 1 ? "ms" : "kmh"; cfg.Save(); ovl?.ApplySettings(); };
        pTel.Controls.Add(segUnit);

        int tyP = Wrap(pTel, T("tel_privacy_hint"), 16, 168, lw - 32, P.Dim, 8.25f);
        int tyD = Wrap(pTel, T("doc_disp_hint"), 16, tyP + 6, lw - 32, P.Dim, 8.25f);
        var bDoc = Btn(pTel, T("doc_btn"), 16, tyD + 8, lw - 32, 30, false, null, 8.5f);
        lDocOut = L(pTel, "", 16, tyD + 44, P.Muted, 8.25f, false, lw - 32, 58);
        lDocOut.Visible = false;
        pTel.Height = S(tyD + 48);

        int glY = y0 + (int)Math.Ceiling(pTel.Height / k) + 12;
        var pGlog = Card(p, 0, glY, lw, 164, T("gl_title"));
        cGlog = Tg(pGlog, T("gl_on"), 16, 38, lw - 32);
        lGlog = L(pGlog, "", 16, 72, P.Muted, 8.5f, false, lw - 150, 28);
        lGlog.AutoEllipsis = true;
        var bPick = Btn(pGlog, T("gl_pick"), lw - 128, 66, 112, 28, false, null, 8.5f);
        int gy = Wrap(pGlog, T("gl_hint"), 16, 102, lw - 32, P.Dim, 8.25f);
        pGlog.Height = S(gy + 14);
        ShowGlog();

        bDoc.Click += async (s, e) =>
        {
            ReadForm();
            bDoc.Enabled = false;
            try
            {
                var steps = await TelemetryClient.DiagnoseAsync(cfg.TelAddr, cfg.TelPass);
                if (IsDisposed || lDocOut.IsDisposed) return;
                lDocOut.Text = string.Join("\n", steps.Select(x => $"{(x.kind == "ok" ? "✓" : x.kind == "warn" ? "!" : "×")}  {x.text}"));
                int docH = TextRenderer.MeasureText(lDocOut.Text, lDocOut.Font, new Size(lDocOut.Width, int.MaxValue), TextFormatFlags.WordBreak).Height + S(8);
                lDocOut.Height = Math.Max(S(44), docH);
                lDocOut.Visible = true;
                int newH = lDocOut.Bottom + S(14);
                if (newH != pTel.Height)
                {
                    int delta = newH - pTel.Height;
                    pTel.Height = newH;
                    pGlog.Top += delta;
                }
                Log("Telemetrie Doktor: " + string.Join(" | ", steps.Select(x => x.text)));
            }
            finally { if (!bDoc.IsDisposed) bDoc.Enabled = true; }
        };

        // Rechte Spalte: Website & OBS Co-Pilot Sync
        var pSync = Card(p, rx, y0, rw, 276, T("sync_card"));
        cSyncShip = Tg(pSync, T("sync_ship"), 16, 38, rw - 32);
        cSyncLoc = Tg(pSync, T("sync_loc"), 16, 70, rw - 32);
        cSyncStep = Tg(pSync, T("sync_autostep"), 16, 102, rw - 32);
        cSyncContract = Tg(pSync, T("sync_contract"), 16, 134, rw - 32);
        cSyncSess = Tg(pSync, T("sync_session"), 16, 166, rw - 32);
        cSyncBudget = Tg(pSync, T("sync_budget"), 16, 198, rw - 32);
        int syB = Wrap(pSync, T("sync_budget_hint"), 16, 232, rw - 32, P.Dim, 8.25f);
        pSync.Height = S(syB + 14);

        cTelOn.CheckedChanged += (s, e) => { if (loading) return; ReadForm(); if (cOvTel != null) { loading = true; cOvTel.Checked = cfg.TelOn; loading = false; } ApplyTelemetryConf(); SyncModuleTiles(); };
        tTelPass.Leave += (s, e) => { if (loading) return; ReadForm(); ApplyTelemetryConf(); };
        tTelPass.KeyDown += (s, e) => { if (e.KeyCode == Keys.Enter) { e.SuppressKeyPress = true; ReadForm(); ApplyTelemetryConf(); } };
        foreach (var tg in new[] { cSyncShip, cSyncLoc, cSyncStep, cSyncContract, cSyncSess, cSyncBudget })
            tg.CheckedChanged += (s, e) => { if (!loading) ReadForm(); };
        cGlog.CheckedChanged += (s, e) => { if (loading) return; cfg.GameLog = cGlog.Checked; cfg.Save(); glogSearchGen++; glogSearching = false; glog = null; ShowGlog(); };
        bPick.Click += (s, e) =>
        {
            using var d = new OpenFileDialog { Filter = "Game.log|Game.log|Log|*.log", FileName = "Game.log" };
            try { var f = glog?.Path ?? GameLogWatcher.Find(cfg.GameLogPath); if (f != null) d.InitialDirectory = Path.GetDirectoryName(f); } catch { }
            if (d.ShowDialog(this) == DialogResult.OK) { cfg.GameLogPath = d.FileName; cfg.Save(); glogSearchGen++; glogSearching = false; glog = null; ShowGlog(); }
        };
        L(p, " ", 0, glY + (int)Math.Ceiling(pGlog.Height / k) + 80, P.Bg, 6f);
    }

    // ---- Seite 3: Handy, iPad & Zweitmonitor Flight Deck
    void BuildDeckPage(int mw)
    {
        var p = pages[3];
        int y0 = PageHeader(p, "nav_deck", "pg_dk_sub");
        int lw = 392, rx = lw + 14, rw = mw - rx;

        var cSrv = Card(p, 0, y0, lw, 166, T("deck_srv_card"));
        cDeckOn = Tg(cSrv, T("deck_on"), 16, 38, lw - 32);
        cDeckLan = Tg(cSrv, T("deck_lan"), 16, 72, lw - 32);
        int dh = Wrap(cSrv, T("deck_hint"), 16, 108, lw - 32, P.Dim, 8.25f);
        cSrv.Height = S(dh + 14);

        int ly = y0 + (int)Math.Ceiling(cSrv.Height / k) + 12;
        var cLink = Card(p, 0, ly, lw, 132, T("deck_link_card"));
        tDeckUrl = Tb(cLink, 16, 40, lw - 32, true); tDeckUrl.ReadOnly = true;
        int bw = (lw - 42) / 2;
        var bDkOpen = Btn(cLink, T("deck_open"), 16, 82, bw, 34, true, "arrow_r", 9f, true);
        bDeckCopy = Btn(cLink, T("deck_copy"), 16 + bw + 10, 82, lw - 32 - bw - 10, 34, false, null, 9f);
        bDkOpen.Click += (s, e) => { if (!string.IsNullOrEmpty(deckSrv?.Url)) try { Process.Start(new ProcessStartInfo(deckSrv.Url) { UseShellExecute = true }); } catch { } };
        bDeckCopy.Click += (s, e) =>
        {
            if (string.IsNullOrEmpty(deckSrv?.Url)) return;
            try { Clipboard.SetText(deckSrv.Url); bDeckCopy.Text = T("copied"); bDeckCopy.Invalidate(); Log(T("copied")); } catch { }
        };

        int cQrH = Math.Max(320, ly + 132 - y0);
        var cQr = Card(p, rx, y0, rw, cQrH, T("deck_qr_card"));
        int qSz = Math.Min(208, rw - 64);
        qrBox = new QrBox { Left = S((rw - qSz) / 2), Top = S(42), Width = S(qSz), Height = S(qSz), Font = F("Segoe UI", 12f, FontStyle.Bold) };
        qrBox.SetTheme(P.IsLight);
        cQr.Controls.Add(qrBox);
        lDeckQrCap = L(cQr, T("deck_qr_idle"), 16, 42 + qSz + 14, P.Muted, 8.5f, false, rw - 32, 46);
        lDeckQrCap.TextAlign = ContentAlignment.TopCenter;

        cDeckOn.CheckedChanged += (s, e) => { if (loading) return; cfg.DeckOn = cDeckOn.Checked; cfg.Save(); if (cOvDeck != null) { loading = true; cOvDeck.Checked = cfg.DeckOn; loading = false; } SyncDeckServer(); SyncModuleTiles(); };
        cDeckLan.CheckedChanged += (s, e) => { if (loading) return; cfg.DeckLan = cDeckLan.Checked; cfg.Save(); SyncDeckServer(); SyncModuleTiles(); };
        SyncDeckUi();
    }

    // ---- Seite 4: Verbindung & App (Code, Tasten, App Optionen, OCR Engine)
    void BuildScannerPage(int mw)
    {
        var p = pages[4];
        int y0 = PageHeader(p, "nav_scanner", "pg_sc_sub");
        int lw = 392, rx = lw + 14, rw = mw - rx;

        var pv = Card(p, 0, y0, lw, 198, T("conn_title"));
        L(pv, T("url"), 16, 36, P.Muted, 8.75f);
        tUrl = Tb(pv, 16, 56, lw - 32);
        L(pv, T("code"), 16, 98, P.Muted, 8.75f);
        tCode = Tb(pv, 16, 118, lw - 32, true); tCode.CharacterCasing = CharacterCasing.Upper; tCode.MaxLength = 12;
        int hy = Wrap(pv, T("code_hint"), 16, 152, lw - 32, P.Dim, 8.25f);
        lQueue = L(pv, "", 16, hy + 6, P.Warn, 8.5f, true, lw - 32, 20);
        pv.Height = S(Math.Max(198, hy + 30));

        int ky = y0 + (int)Math.Ceiling(pv.Height / k) + 12;
        var pk = Card(p, 0, ky, lw, 196, T("keys_title"));
        L(pk, T("keys_hint"), 16, 34, P.Dim, 8.5f);
        L(pk, T("key_scan"), 16, 65, P.Text, 9.5f, false, 180, 22);
        L(pk, T("ctrl"), lw - 166, 65, P.Muted, 9.25f);
        kScan = KB(pk, lw - 112, 59);
        kScan.Changed += (s, e) => OnScanKeyChanged(kScan);
        L(pk, T("key_auto"), 16, 103, P.Text, 9.5f, false, 200, 22);
        L(pk, T("ctrl"), lw - 166, 103, P.Muted, 9.25f);
        kAuto = KB(pk, lw - 112, 97);
        kAuto.Changed += (s, e) => OnScanKeyChanged(kAuto);
        bSave = Btn(pk, T("save_restart"), 16, 144, lw - 32, 38, false, "save", 9.5f);
        bSave.Click += (s, e) => SaveAndRestart();

        var po = Card(p, rx, y0, rw, 180, T("opt_title"));
        cSound = Tg(po, T("opt_sound"), 16, 38, rw - 32);
        cNotify = Tg(po, T("opt_notify"), 16, 72, rw - 32);
        cAutostart = Tg(po, T("opt_autostart"), 16, 106, rw - 32);
        cTop = Tg(po, T("opt_top"), 16, 140, rw - 32);

        var pe = Card(p, rx, y0 + 192, rw, 94, T("engine_title"));
        lEngine = L(pe, T("engine_load"), 16, 38, P.Muted, 8.75f, false, rw - 32, 42);

        cSound.CheckedChanged += (s, e) => { if (loading) return; ReadForm(); if (cfg.Sounds) Sound.Play(Sound.On); };
        cNotify.CheckedChanged += (s, e) => { if (!loading) ReadForm(); };
        cAutostart.CheckedChanged += (s, e) => { if (!loading) ReadForm(); };
        cTop.CheckedChanged += (s, e) => { if (loading) return; ApplyTopMost(cTop.Checked, true); };
        tUrl.Leave += (s, e) => { if (!loading) ReadForm(); };
        tCode.TextChanged += (s, e) =>
        {
            var clean = Regex.Replace(tCode.Text.ToUpperInvariant(), "[^A-Z2-9]", "");
            if (clean != tCode.Text) { tCode.Text = clean; tCode.SelectionStart = clean.Length; }
        };
        tCode.Leave += (s, e) => { if (!loading) { pairStale = false; ReadForm(); SyncSideStatus(); } };
    }

    // ---- Seite 5: Hilfe & Updates (4 Schritte, Version & Updates, Hinweise)
    void BuildHelpPage(int mw)
    {
        var p = pages[5];
        int y0 = PageHeader(p, "nav_help_sys", "pg_hlp_sub");
        int lw = 426, rx = lw + 14, rw = mw - rx;

        // 3-Spalten-Kurzübersicht
        var st = Card(p, 0, y0, lw, 56);
        int colW = lw / 3;
        var stats = new[] { ("stat1_v", "stat1_l"), ("stat2_v", "stat2_l"), ("stat3_v", "stat3_l") };
        for (int i = 0; i < 3; i++)
        {
            int cx = i * colW;
            if (i > 0) st.Controls.Add(new Panel { Left = S(cx), Top = S(12), Width = 1, Height = S(32), BackColor = P.Line });
            L(st, T(stats[i].Item1), cx + 12, 10, P.Text, 9.25f, true, colW - 18, 18);
            L(st, T(stats[i].Item2), cx + 12, 30, P.Dim, 8f, false, colW - 18, 16);
        }

        // 4 Schritte Schnellstart
        var sc = Card(p, 0, y0 + 68, lw, 10);
        var steps = new[] { ("h1_t", T("h1")), ("h2_t", T("h2")), ("h3_t", T("h3", KeyNames.Name(cfg.ScanVk))), ("h4_t", T("h4")) };
        int sy = 14, headH;
        using (var mg = CreateGraphics()) headH = TextRenderer.MeasureText(mg, "Ag", F("Segoe UI", 9.5f, FontStyle.Bold)).Height;
        for (int i = 0; i < steps.Length; i++)
        {
            if (i > 0) { HLine(sc, 16, sy - 6, lw - 32); sy += 6; }
            var num = new StepBadge { Text = (i + 1).ToString(), Left = S(16), Top = S(sy) + (headH - S(24)) / 2, Width = S(24), Height = S(24), ForeColor = P.Accent, Fill = P.Panel, Border = P.Line2, Font = F("Segoe UI", 9.25f, FontStyle.Bold) };
            sc.Controls.Add(num);
            int ty0 = Wrap(sc, T(steps[i].Item1), 50, sy, lw - 66, P.Text, 9.5f, true);
            sy = Wrap(sc, steps[i].Item2, 50, ty0 + 3, lw - 66, P.Muted, 8.5f) + 12;
        }
        sc.Height = S(sy + 4);
        int boY = y0 + 68 + (int)Math.Ceiling(sc.Height / k) + 12;
        var bo = Btn(p, T("open_site"), 0, boY, lw, 40, true, "arrow_r", 9.75f, true);
        bo.Click += (s, e) => OpenSite();

        // Rechte Spalte: Version & Updates + Hinweise
        var pu = Card(p, rx, y0, rw, 112, T("upd_title"));
        updBadge = Badge(pu, T("upd_current"), rw - 110, 9, 94, 22, P.Good);
        lUpdVer = L(pu, Packaged.IsPackaged ? T("upd_store") : $"SC CargoDeck Capture · v{Ver}", 16, 36, P.Text, 8.75f, false, rw - 32, 22);
        bUpdSet = Btn(pu, T("upd_check"), 16, 66, rw - 144, 32, false, null, 8.5f);
        bUpdSet.Visible = !Packaged.IsPackaged;
        bUpdSet.Click += (s, e) => { if (updInfo != null && Updater.VerGt(updInfo.Ver, Ver)) _ = StartUpdateAsync(); else _ = CheckUpdatesAsync(true); };
        var bNews = Btn(pu, T("news_btn"), Packaged.IsPackaged ? 16 : rw - 120, 66, Packaged.IsPackaged ? rw - 32 : 104, 32, false, null, 8.5f);
        bNews.Click += (s, e) => { showNews = true; RenderUpdateUi(); };

        var tc = Card(p, rx, y0 + 124, rw, 10, T("tips_title"));
        int ty = 36;
        foreach (var tk in new[] { "tip1", "tip2", "tip3", "tip4" })
        {
            var bl = new Panel { Left = S(16), Top = S(ty + 6), Width = S(5), Height = S(5), BackColor = P.Panel };
            bl.Paint += (s, e) => { e.Graphics.SmoothingMode = SmoothingMode.AntiAlias; using var b = new SolidBrush(P.Accent); e.Graphics.FillEllipse(b, 0, 0, bl.Width - 1, bl.Height - 1); };
            tc.Controls.Add(bl);
            ty = Wrap(tc, T(tk), 28, ty, rw - 44, P.Muted, 8.5f) + 8;
        }
        tc.Height = S(ty + 6);
        L(p, " ", 0, Math.Max(boY + 52, y0 + 124 + (int)Math.Ceiling(tc.Height / k) + 16), P.Bg, 6f);
    }

    // Optionaler Kompakt-Modus (kleine schwebende Karte immer im Vordergrund)
    void BuildMini()
    {
        var p = mini;
        int cw = MW - 20, ch = MH - 20;
        var miniCard = Card(p, 10, 10, cw, ch);
        miniDot = Dot(miniCard, 14, 17, 9, StateColor);
        lMiniState = L(miniCard, stateTitle, 29, 11, P.Text, 10.5f, true, 198, 22);
        bMiniPin = Btn(miniCard, "", cw - 78, 9, 30, 28, false, "pin", 9f);
        bMiniPin.Click += (s, e) => ApplyTopMost(!cfg.TopMost, true);
        bUnpin = Btn(miniCard, "", cw - 42, 9, 30, 28, false, "expand", 9f);
        tips.SetToolTip(bUnpin, T("unpin"));
        bUnpin.Click += (s, e) => ApplyCompact(false, true);
        lMiniSub = L(miniCard, stateSub, 14, 38, P.Muted, 8.25f, false, cw - 28, 28);
        bMiniScan = Btn(miniCard, T("scan_short"), 14, 72, 134, 38, true, "scan", 9.5f);
        bMiniAuto = Btn(miniCard, T("auto_short"), 154, 72, 86, 38, false, "auto", 9f);
        bMiniStart = Btn(miniCard, "", 246, 72, 56, 38, false, running ? "stop" : "play", 9.5f);
        tips.SetToolTip(bMiniStart, running ? T("stop") : T("start"));
        lMiniLast = L(miniCard, lastTitle, 14, 122, P.Dim, 8.25f, false, cw - 28, 22);
        bMiniScan.Click += async (s, e) => { if (!running) StartScanner(); if (running) await Scan(false); };
        bMiniAuto.Click += (s, e) => { if (!running) StartScanner(); if (!running) return; cAutoMode.Checked = !cAutoMode.Checked; };
        bMiniStart.Click += (s, e) => { if (running) StopScanner(); else StartScanner(); };
    }

    string FormatOpacityLabel(int op) => T("ovl_op_lbl", Math.Clamp(100 - op, 2, 70), Math.Clamp(op, 30, 98));

    void PopulateMonitors()
    {
        if (cbOvlMon == null || cbOvlMon.IsDisposed) return;
        cbOvlMon.Items.Clear();
        cbOvlMon.Items.Add(T("ov_mon_auto"));
        var all = Screen.AllScreens;
        monDeviceNames = all.Select(s => s.DeviceName).ToArray();
        int selIdx = 0;
        for (int i = 0; i < all.Length; i++)
        {
            cbOvlMon.Items.Add($"Monitor {i + 1} ({all[i].Bounds.Width}×{all[i].Bounds.Height})");
            if (string.Equals(cfg.OvlMonitor, all[i].DeviceName, StringComparison.OrdinalIgnoreCase)
                || (int.TryParse(cfg.OvlMonitor, out int legacyIdx) && legacyIdx == i))
                selIdx = i + 1;
        }
        cbOvlMon.SelectedIndex = selIdx;
    }

    void UpdateOvlPreview()
    {
        if (ovlPreview == null || ovlPreview.IsDisposed) return;
        ovlPreview.SetState(cfg.OvlZone, cfg.OvlTheme, cfg.OvlOpacity, cfg.OvlZen, cfg.OvlLocked, cfg.Overlay || ovlTestOn);
    }

    void SyncOvlZoneCombo()
    {
        if (cbOvlZone == null || cbOvlZone.IsDisposed) return;
        loading = true;
        cbOvlZone.SelectedIndex = ZoneKeyToIdx(cfg.OvlZone);
        loading = false;
    }

    void ToggleOverlayTest()
    {
        if (ovl == null || ovl.IsDisposed) return;
        ovlTestOn = !ovlTestOn;
        if (bOvlTest != null && !bOvlTest.IsDisposed)
        {
            bOvlTest.Text = T(ovlTestOn ? "ovl_test_off" : "ovl_test_on");
            bOvlTest.Primary = !ovlTestOn;
            bOvlTest.Invalidate();
        }
        if (ovlTestOn) PushTestOverlayData();
        else
        {
            ovl?.SetTestMode(false, false);
            ovl?.SetTelemetry(cfg.TelOn ? latestTel : null);
            ovl?.SetData(ovlData);
            ApplyOvl();
        }
        UpdateOvlPreview();
    }

    void PushTestOverlayData()
    {
        if (ovl == null || ovl.IsDisposed) return;
        var sampleData = JsonNode.Parse(@"{
          ""active"": {
            ""id"": ""demo-1"", ""ship"": ""Drake Ironclad"", ""step"": 0, ""profit"": 2960000,
            ""stops"": [
              { ""name"": ""Baijini Point"", ""place"": ""ArcCorp"", ""sys"": ""Stanton"", ""autoLoad"": true,
                ""buy"": [
                  { ""item"": ""Scrap"", ""qty"": 2017, ""price"": 3109, ""bx"": ""126x16 + 1x1"" },
                  { ""item"": ""Titanium"", ""qty"": 176, ""price"": 7681, ""bx"": ""5x24 + 7x8"" },
                  { ""item"": ""Hephaestanite"", ""qty"": 7, ""price"": 4453, ""bx"": ""1x4 + 1x2 + 1x1"" }
                ]
              },
              { ""name"": ""Endgame"", ""place"": ""Terminus"", ""sys"": ""Pyro"", ""autoLoad"": true,
                ""sell"": [
                  { ""item"": ""Scrap"", ""qty"": 2017, ""price"": 4400 },
                  { ""item"": ""Titanium"", ""qty"": 176, ""price"": 9200 }
                ]
              }
            ]
          },
          ""cargoMap"": {
            ""id"": ""demo-grid"", ""ship"": ""C2 Hercules"", ""kind"": ""deck"", ""used"": 256, ""cap"": 696, ""maxH"": 4,
            ""bays"": [ { ""w"": 6, ""l"": 14, ""h"": 4, ""lbl"": ""Main"" } ],
            ""blocks"": [
              [0, 0, 0, 0, 2, 2, 4, 32, 1, 1], [0, 2, 0, 0, 2, 2, 4, 32, 1, 1], [0, 4, 0, 0, 2, 2, 4, 32, 1, 1],
              [0, 0, 0, 5, 2, 2, 4, 32, 2, 2], [0, 2, 0, 5, 2, 2, 4, 32, 2, 2], [0, 4, 0, 5, 2, 1, 4, 16, 2, 2]
            ],
            ""seq"": [
              { ""s"": 1, ""item"": ""Beryl"", ""scu"": 96, ""bx"": ""3x32"", ""pos"": ""BUG"", ""dest"": ""Area18"" },
              { ""s"": 2, ""item"": ""Gold"", ""scu"": 80, ""bx"": ""2x32 + 1x16"", ""pos"": ""MITTE"", ""dest"": ""Area18"" }
            ]
          }
        }");
        var demoTel = new TelemetryState
        {
            InGame = true, InShip = true, IsPilot = true,
            Phase = ovlTestMode == 1 ? "qt" : ovlTestMode == 2 ? "ground" : "orbit",
            Ship = ovlTestMode == 2 ? "C2 Hercules" : "Drake Ironclad",
            System = "Stanton", Loc = ovlTestMode == 2 ? "HDMS Bezdek" : "Pyro Gateway",
            LocPath = new List<string> { "Stanton System", ovlTestMode == 2 ? "HDMS Bezdek" : "Pyro Gateway" },
            Landed = ovlTestMode == 2, DoorsOpen = ovlTestMode == 2,
            MasterMode = "NAV", ShieldsOn = true, WeaponsOn = false, ShieldPct = 100, QtPct = 82, H2Pct = 94,
            SpeedMs = ovlTestMode == 1 ? 148_000_000f : ovlTestMode == 2 ? 0f : 225f,
            QtState = ovlTestMode == 1 ? "traveling" : "idle",
            QtDest = ovlTestMode == 1 ? "Endgame" : "Baijini Point",
            QtEta = ovlTestMode == 1 ? 42f : null,
            QtDistM = ovlTestMode == 1 ? 18_400_000 : 124_000,
            ServerFps = 29.8f, ServerHealth = "green", HasDebug = true,
            SessionProfit = 1_420_000,
        };
        ovl.SetData(sampleData);
        ovl.SetTelemetry(demoTel);
        PositionOverlay();
        ovl.SetTestMode(true, ovlTestMode == 2);
    }

    public void DebugPage(int i)
    {
        if (i == 9) ApplyCompact(true, false);
        else if (i == 8) { ShowPage(0); SetState(T("no_term"), RunningText().Item2, "warn"); }
        else ShowPage(Math.Clamp(i, 0, 5));
    }

    void ShowPage(int i)
    {
        page = Math.Clamp(i, 0, 5);
        for (int j = 0; j < 6; j++)
        {
            if (pages[j] != null && !pages[j].IsDisposed) pages[j].Visible = j == page;
            if (navBtns[j] != null && !navBtns[j].IsDisposed) navBtns[j].Active = j == page;
        }
    }

    void ToggleAppTheme()
    {
        ReadForm();
        cfg.AppTheme = cfg.AppTheme == "light" ? "dark" : "light";
        cfg.Save();
        Build(); LoadForm(); SetupTray();
        ApplyCompact(cfg.Compact, false);
        ApplyTopMost(cfg.TopMost, false);
    }

    void SyncSideStatus()
    {
        if (lSidePair != null && !lSidePair.IsDisposed) lSidePair.Text = PairStatusLabel();
        if (sidePairDot != null && !sidePairDot.IsDisposed) sidePairDot.Invalidate();
    }

    void SyncModuleTiles()
    {
        if (IsDisposed) return;
        if (cOvOvl != null && !cOvOvl.IsDisposed && cOvOvl.Checked != cfg.Overlay) { loading = true; cOvOvl.Checked = cfg.Overlay; loading = false; }
        if (cOvl != null && !cOvl.IsDisposed && cOvl.Checked != cfg.Overlay) { loading = true; cOvl.Checked = cfg.Overlay; loading = false; }
        if (cOvTel != null && !cOvTel.IsDisposed && cOvTel.Checked != cfg.TelOn) { loading = true; cOvTel.Checked = cfg.TelOn; loading = false; }
        if (cOvDeck != null && !cOvDeck.IsDisposed && cOvDeck.Checked != cfg.DeckOn) { loading = true; cOvDeck.Checked = cfg.DeckOn; loading = false; }
        if (miOvl != null && !miOvl.IsDisposed) miOvl.Checked = cfg.Overlay;
        if (miOvlLock != null && !miOvlLock.IsDisposed) miOvlLock.Checked = cfg.OvlLocked;
        if (lModOvlSub != null && !lModOvlSub.IsDisposed)
            lModOvlSub.Text = !cfg.Overlay ? T("mod_ovl_off") : T(cfg.OvlLocked ? "tile_ovl_locked" : "tile_ovl_free");
        if (lModDeckSub != null && !lModDeckSub.IsDisposed)
            lModDeckSub.Text = !cfg.DeckOn ? T("tile_deck_off") : T(cfg.DeckLan ? "tile_deck_lan" : "tile_deck_local");
        SyncSideStatus();
    }

    void ApplyStatusBadge()
    {
        if (stBadge == null || stBadge.IsDisposed) return;
        if (stateKind == "live") SetBadge(stBadge, T("badge_live"), "good");
        else if (stateKind == "warn") SetBadge(stBadge, T(stateTitle == T("reading") ? "badge_busy" : queue.Count > 0 ? "badge_wait" : "badge_err"), "warn");
        else if (stateKind == "bad") SetBadge(stBadge, T("badge_err"), "bad");
        else SetBadge(stBadge, T("badge_idle"), "muted");
    }

    void ShowEngine()
    {
        if (IsDisposed) return;
        bool ok = PaddleOcr.IsAvailable;
        if (lEngine != null && !lEngine.IsDisposed)
        {
            lEngine.Text = ok ? T("engine_paddle") : PaddleOcr.LoadError != null ? T("engine_win", PaddleOcr.LoadError) : T("engine_load");
            lEngine.ForeColor = ok ? P.Good : P.Muted;
        }
        if (engBadge != null && !engBadge.IsDisposed)
        {
            if (ok) SetBadge(engBadge, T("engine_paddle_short"), "good");
            else if (PaddleOcr.LoadError != null) SetBadge(engBadge, T("engine_win_short"), "warn");
            else SetBadge(engBadge, T("engine_load"), "muted");
        }
        if (lSideEng != null && !lSideEng.IsDisposed)
            lSideEng.Text = "OCR: " + (ok ? T("engine_paddle_short") : PaddleOcr.LoadError != null ? T("engine_win_short") : T("engine_load"));
    }

    void SyncAuto()
    {
        if (miAuto != null) miAuto.Checked = cAutoMode.Checked;
        if (bMiniAuto != null && !bMiniAuto.IsDisposed) { bMiniAuto.Active = cAutoMode.Checked; bMiniAuto.Invalidate(); }
    }

    void SyncPinControls()
    {
        string tip = T(cfg.TopMost ? "pin_off" : "pin");
        if (bPin != null && !bPin.IsDisposed) { bPin.Active = cfg.TopMost; tips?.SetToolTip(bPin, tip); }
        if (bMiniPin != null && !bMiniPin.IsDisposed) { bMiniPin.Active = cfg.TopMost; tips?.SetToolTip(bMiniPin, tip); }
        if (cTop != null && !cTop.IsDisposed && cTop.Checked != cfg.TopMost) { loading = true; cTop.Checked = cfg.TopMost; loading = false; }
        if (miPin != null) miPin.Checked = cfg.TopMost;
        if (miCompact != null) miCompact.Checked = cfg.Compact;
    }

    void SwitchLang(string code)
    {
        if (IsDisposed || Lang.Code == code) return;
        ReadForm();
        Lang.Code = code; cfg.Lang = code; cfg.Save();
        if (running)
        {
            if (queue.Count > 0) { stateTitle = queue.Count == 1 ? T("q_title1") : T("q_title", queue.Count); stateSub = T("q_sub"); stateKind = "warn"; }
            else { var (t, s) = RunningText(); stateTitle = t; stateSub = s; stateKind = "live"; }
        }
        else { stateTitle = T("stopped"); stateSub = T("stopped_sub"); stateKind = "idle"; }
        if (Lang.IsLastNone(lastTitle)) lastTitle = T("last_none");
        Build(); LoadForm(); SetupTray();
        ApplyCompact(cfg.Compact, false);
        ApplyTopMost(cfg.TopMost, false);
        ovl?.RefreshLang();
    }

    void ApplyTopMost(bool on, bool fromUser = false)
    {
        cfg.TopMost = on; cfg.Pinned = on;
        bool wantTop = cfg.TopMost || cfg.Compact;
        if (TopMost != wantTop) TopMost = wantTop;
        SyncPinControls();
        if (fromUser) cfg.Save();
    }

    void ApplyCompact(bool compact, bool fromUser = false)
    {
        cfg.Compact = compact;
        if (cfg.Compact)
        {
            full.Visible = false; mini.Visible = true;
            ClientSize = new Size(S(MW), S(MH));
            TopMost = true;
            var wa = Screen.FromControl(this).WorkingArea;
            if (Config.HasPos(cfg.PinX, cfg.PinY) && Screen.AllScreens.Any(sc => sc.WorkingArea.Contains(cfg.PinX + 20, cfg.PinY + 20)))
            {
                StartPosition = FormStartPosition.Manual;
                Location = new Point(cfg.PinX, cfg.PinY);
            }
            else if (fromUser) Location = new Point(wa.Right - Width - S(16), wa.Bottom - Height - S(16));
        }
        else
        {
            mini.Visible = false; full.Visible = true;
            ClientSize = new Size(S(FW), S(FH));
            TopMost = cfg.TopMost;
            if (fromUser)
            {
                var wa = Screen.FromControl(this).WorkingArea;
                Location = new Point(Math.Max(wa.Left, Math.Min(Left, wa.Right - Width)), Math.Max(wa.Top, Math.Min(Top, wa.Bottom - Height)));
            }
        }
        SyncPinControls();
        if (fromUser) cfg.Save();
    }

    protected override void OnMove(EventArgs e)
    {
        base.OnMove(e);
        if (cfg != null && cfg.Compact && WindowState == FormWindowState.Normal && Visible) { cfg.PinX = Left; cfg.PinY = Top; }
    }

    protected override void OnResizeEnd(EventArgs e)
    {
        base.OnResizeEnd(e);
        if (cfg != null && cfg.Compact && WindowState == FormWindowState.Normal && Visible) { cfg.PinX = Left; cfg.PinY = Top; cfg.Save(); }
    }

    void LoadForm()
    {
        loading = true;
        tUrl.Text = cfg.Url; tCode.Text = cfg.Code;
        cAutoMode.Checked = cfg.Mode == "auto";
        nInt.Value = cfg.Interval;
        kScan.Vk = cfg.ScanVk; kAuto.Vk = cfg.AutoVk;
        if (kOvlKey != null) kOvlKey.Vk = cfg.OvlKeyVk;
        if (kLockKey != null) kLockKey.Vk = cfg.LockKeyVk;
        if (kPeekKey != null) kPeekKey.Vk = cfg.OvlPeekVk;
        cSound.Checked = cfg.Sounds; cNotify.Checked = cfg.Notify; cAutostart.Checked = cfg.Autostart; cTop.Checked = cfg.TopMost;
        if (cOvl != null) cOvl.Checked = cfg.Overlay;
        if (cOvlLock != null) cOvlLock.Checked = cfg.OvlLocked;
        if (cOvlShipBar != null) cOvlShipBar.Checked = cfg.OvlShipBar;
        if (cOvlZen != null) cOvlZen.Checked = cfg.OvlZen;
        if (cOvlGhost != null) cOvlGhost.Checked = cfg.OvlGhost;
        if (cOvlAutoHide != null) cOvlAutoHide.Checked = cfg.OvlAutoHide;
        if (cOvlOled != null) cOvlOled.Checked = cfg.OvlOled;
        if (cOvlExclCap != null) cOvlExclCap.Checked = cfg.OvlExcludeCapture;
        if (cAudioCo != null) cAudioCo.Checked = cfg.AudioCopilot;
        if (cDeckOn != null) cDeckOn.Checked = cfg.DeckOn;
        if (cDeckLan != null) cDeckLan.Checked = cfg.DeckLan;
        if (cbOvlZone != null) cbOvlZone.SelectedIndex = ZoneKeyToIdx(cfg.OvlZone);
        if (cTelOn != null) cTelOn.Checked = cfg.TelOn;
        if (tTelPass != null) tTelPass.Text = cfg.TelPass ?? "";
        if (segUnit != null) segUnit.Selected = cfg.TelSpeedUnit == "ms" ? 1 : 0;
        if (segOvlTheme != null) segOvlTheme.Selected = cfg.OvlTheme == "light" ? 1 : 0;
        if (nOvlOp != null) nOvlOp.Value = Math.Clamp(cfg.OvlOpacity, 30, 98);
        if (cSyncShip != null) cSyncShip.Checked = cfg.TelSyncShip;
        if (cSyncLoc != null) cSyncLoc.Checked = cfg.TelSyncLoc;
        if (cSyncStep != null) cSyncStep.Checked = cfg.TelAutoStep;
        if (cSyncContract != null) cSyncContract.Checked = cfg.TelSyncContract;
        if (cSyncSess != null) cSyncSess.Checked = cfg.TelSyncSession;
        if (cSyncBudget != null) cSyncBudget.Checked = cfg.TelSyncBudget;
        if (cGlog != null) cGlog.Checked = cfg.GameLog;
        if (running) foreach (var t in new[] { tUrl, tCode }) { t.ReadOnly = true; t.ForeColor = P.Muted; t.BackColor = P.Panel; }
        loading = false;
        SyncAuto();
        SyncPinControls();
        SyncModuleTiles();
        UpdateOvlPreview();
    }

    void ReadForm()
    {
        if (tUrl == null || tUrl.IsDisposed) return;
        cfg.Url = tUrl.Text.Trim().TrimEnd('/');
        cfg.Code = tCode.Text.Trim().ToUpperInvariant();
        cfg.Mode = cAutoMode.Checked ? "auto" : "hotkey";
        nInt?.Commit();
        cfg.Interval = nInt.Value;
        if (kScan.Vk > 0) { cfg.ScanVk = kScan.Vk; cfg.ScanKey = KeyNames.Name(kScan.Vk); if (kbdBadge != null && !kbdBadge.IsDisposed) kbdBadge.Text = $"{T("ctrl")} {cfg.ScanKey}"; }
        if (kAuto.Vk > 0) { cfg.AutoVk = kAuto.Vk; cfg.AutoKey = KeyNames.Name(kAuto.Vk); }
        if (kOvlKey != null && kOvlKey.Vk > 0) cfg.OvlKeyVk = kOvlKey.Vk;
        if (kLockKey != null && kLockKey.Vk > 0) cfg.LockKeyVk = kLockKey.Vk;
        if (kPeekKey != null && kPeekKey.Vk > 0) cfg.OvlPeekVk = kPeekKey.Vk;
        cfg.Sounds = cSound.Checked; cfg.Notify = cNotify.Checked; cfg.Autostart = cAutostart.Checked; cfg.TopMost = cTop.Checked; cfg.Pinned = cfg.TopMost;
        if (cTelOn != null) cfg.TelOn = cTelOn.Checked;
        if (tTelPass != null) cfg.TelPass = tTelPass.Text.Trim();
        if (cOvlLock != null) cfg.OvlLocked = cOvlLock.Checked;
        if (cOvlShipBar != null) cfg.OvlShipBar = cOvlShipBar.Checked;
        if (cOvlZen != null) cfg.OvlZen = cOvlZen.Checked;
        if (cOvlGhost != null) cfg.OvlGhost = cOvlGhost.Checked;
        if (cOvlAutoHide != null) cfg.OvlAutoHide = cOvlAutoHide.Checked;
        if (cOvlOled != null) cfg.OvlOled = cOvlOled.Checked;
        if (cOvlExclCap != null) cfg.OvlExcludeCapture = cOvlExclCap.Checked;
        if (cAudioCo != null) cfg.AudioCopilot = cAudioCo.Checked;
        if (cDeckOn != null) cfg.DeckOn = cDeckOn.Checked;
        if (cDeckLan != null) cfg.DeckLan = cDeckLan.Checked;
        if (nOvlOp != null) { nOvlOp.Commit(); cfg.OvlOpacity = Math.Clamp(nOvlOp.Value, 30, 98); }
        if (cSyncShip != null) cfg.TelSyncShip = cSyncShip.Checked;
        if (cSyncLoc != null) cfg.TelSyncLoc = cSyncLoc.Checked;
        if (cSyncStep != null) cfg.TelAutoStep = cSyncStep.Checked;
        if (cSyncContract != null) cfg.TelSyncContract = cSyncContract.Checked;
        if (cSyncSess != null) cfg.TelSyncSession = cSyncSess.Checked;
        if (cSyncBudget != null) cfg.TelSyncBudget = cSyncBudget.Checked;
        cfg.Save();
    }

    // ---------------- Tray ----------------
    void SetupTray()
    {
        var menu = new ContextMenuStrip { Renderer = new DarkMenuRenderer(), ShowImageMargin = true };
        menu.Items.Add(T("tray_open"), null, (s, e) => ShowWindow());
        menu.Items.Add(T("scan_now"), null, async (s, e) => { if (!running) StartScanner(); if (running) await Scan(false); });
        miAuto = new ToolStripMenuItem(T("auto"), null, (s, e) => { cAutoMode.Checked = !cAutoMode.Checked; }) { Checked = cAutoMode.Checked };
        menu.Items.Add(miAuto);
        miPin = new ToolStripMenuItem(T("tray_pin"), null, (s, e) => ApplyTopMost(!cfg.TopMost, true)) { Checked = cfg.TopMost };
        menu.Items.Add(miPin);
        miCompact = new ToolStripMenuItem(T("tray_compact"), null, (s, e) => { ShowWindow(); ApplyCompact(!cfg.Compact, true); }) { Checked = cfg.Compact };
        menu.Items.Add(miCompact);
        miOvl = new ToolStripMenuItem(T("ov_tray"), null, (s, e) => { cfg.Overlay = !cfg.Overlay; cfg.Save(); ApplyOvl(); SyncModuleTiles(); UpdateOvlPreview(); }) { Checked = cfg.Overlay };
        menu.Items.Add(miOvl);
        miOvlLock = new ToolStripMenuItem(T("ov_tray_lock"), null, (s, e) => SetOvlLocked(!cfg.OvlLocked)) { Checked = cfg.OvlLocked };
        menu.Items.Add(miOvlLock);
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add(T("tray_quit"), null, (s, e) => Close());
        if (tray == null) { tray = new NotifyIcon { Icon = Icon, Text = "SC CargoDeck Capture", Visible = true }; tray.DoubleClick += (s, e) => ShowWindow(); }
        var old = tray.ContextMenuStrip; tray.ContextMenuStrip = menu; old?.Dispose();
    }

    void ShowWindow()
    {
        if (IsDisposed) return;
        Show();
        if (WindowState == FormWindowState.Minimized) WindowState = FormWindowState.Normal;
        SyncTelBadge();
        Activate();
    }

    protected override void OnDeactivate(EventArgs e)
    {
        base.OnDeactivate(e);
        if (!loading && tTelPass != null && !tTelPass.IsDisposed && tTelPass.Focused) { ReadForm(); ApplyTelemetryConf(); }
    }

    protected override void OnResize(EventArgs e)
    {
        base.OnResize(e);
        if (WindowState == FormWindowState.Minimized && running) Hide();
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        if (uiShot) return;
        Task.Run(() => { PaddleOcr.Get(); try { if (!IsDisposed && IsHandleCreated) BeginInvoke(new Action(ShowEngine)); } catch { } });
        Log(T("ready"));
        telStatus = telClient?.Status ?? "off";
        SyncTelBadge();
        if ((startInTray || startRun || cfg.Autostart) && CodeRe.IsMatch(cfg.Code) && cfg.Url.StartsWith("http"))
        {
            StartScanner();
            if (startInTray && !cfg.Compact && !cfg.TopMost) WindowState = FormWindowState.Minimized;
        }
        _ = InitMaintenanceAsync();
    }

    async Task InitMaintenanceAsync()
    {
        try
        {
            int removed = await Task.Run(() => Updater.CleanupOldVersions(Ver));
            if (removed > 0 && !IsDisposed) Log(removed == 1 ? T("upd_cleaned1") : T("upd_cleaned", removed));
        }
        catch { }
        if (Packaged.IsPackaged) return;
        await Task.Delay(1500);
        if (!IsDisposed) await CheckUpdatesAsync(false);
    }

    void DismissNews()
    {
        showNews = false;
        cfg.LastSeenVersion = Ver;
        cfg.PendingNotes = new();
        cfg.Save();
        RenderUpdateUi();
    }

    void RenderUpdateUi()
    {
        if (IsDisposed) return;
        bool has = !Packaged.IsPackaged && updInfo != null && Updater.VerGt(updInfo.Ver, Ver);
        if (updBanner != null && !updBanner.IsDisposed)
        {
            updBanner.Visible = has;
            if (has)
            {
                lUpdTitle.Text = T("upd_avail", updInfo.Ver);
                if (!string.IsNullOrEmpty(updMsg)) lUpdSub.Text = updMsg;
                else
                {
                    var pts = Updater.ParseReleaseNotes(updInfo.Body, Lang.Code);
                    lUpdSub.Text = pts.Count > 0 ? pts[0] : $"GitHub Release {updInfo.Tag}";
                }
                bUpdBanner.Enabled = !updBusy;
                bUpdBanner.Text = updBusy ? T("upd_checking") : T("upd_btn");
                bUpdBanner.Invalidate();
            }
        }
        if (newsCard != null && !newsCard.IsDisposed) newsCard.Visible = showNews;

        if (updBadge != null && !updBadge.IsDisposed)
        {
            if (has)
            {
                SetBadge(updBadge, T("upd_badge_new", updInfo.Ver), "warn");
                bUpdSet.Text = updBusy ? T("upd_checking") : T("upd_btn"); bUpdSet.Primary = true;
            }
            else
            {
                SetBadge(updBadge, updChecking ? T("upd_checking") : T("upd_current"), updChecking ? "muted" : "good");
                bUpdSet.Text = updChecking ? T("upd_checking") : T("upd_check"); bUpdSet.Primary = false;
            }
            bUpdSet.Enabled = !updBusy && !updChecking;
            bUpdSet.Invalidate();
            if (lUpdVer != null && !lUpdVer.IsDisposed)
                lUpdVer.Text = !string.IsNullOrEmpty(updMsg) ? updMsg : Packaged.IsPackaged ? T("upd_store") : $"SC CargoDeck Capture · v{Ver}";
        }
        LayoutTopBanner();
    }

    async Task CheckUpdatesAsync(bool manual)
    {
        if (Packaged.IsPackaged || updBusy || updChecking) return;
        updChecking = true;
        if (manual) RenderUpdateUi();
        try
        {
            var rel = await Updater.FetchLatestAsync(cfg.Url);
            if (rel != null && Updater.VerGt(rel.Ver, Ver)) { updInfo = rel; updMsg = ""; }
            else if (manual && !IsDisposed) Log(T("upd_none", Ver));
        }
        catch { if (manual && !IsDisposed) Log(T("upd_err")); }
        finally { updChecking = false; if (!IsDisposed) RenderUpdateUi(); }
    }

    async Task StartUpdateAsync()
    {
        if (updBusy || updInfo == null || Packaged.IsPackaged) return;
        var rel = updInfo;
        updBusy = true;
        updMsg = T("upd_dl", rel.Ver, 0);
        RenderUpdateUi(); Log(updMsg);
        try
        {
            ReadForm();
            await Updater.DownloadAndLaunchUpdateAsync(rel, Ver, cfg, running, (stage, pct) =>
            {
                if (IsDisposed || !IsHandleCreated) return;
                try { BeginInvoke(new Action(() => { if (IsDisposed) return; updMsg = stage == "dl" ? T("upd_dl", rel.Ver, pct) : T("upd_inst"); RenderUpdateUi(); })); } catch { }
            });
            Log(T("upd_done", rel.Ver));
            if (tray != null) tray.Visible = false;
            Application.Exit();
        }
        catch (Exception ex) { updBusy = false; updMsg = ""; Log(T("upd_fail", ex.Message)); if (!IsDisposed) RenderUpdateUi(); }
    }

    void CleanupResources()
    {
        if (timer != null) { timer.Stop(); timer.Dispose(); timer = null; }
        try { telClient?.Dispose(); telClient = null; } catch { }
        try { deckSrv?.Dispose(); deckSrv = null; } catch { }
        while (backlog.Count > 0) { try { backlog.Dequeue().Dispose(); } catch { } }
        if (ovl != null && !ovl.IsDisposed) { try { ovl.Close(); ovl.Dispose(); } catch { } ovl = null; }
        if (tray != null) { tray.Visible = false; tray.Dispose(); tray = null; }
        tips?.Dispose(); tips = null;
    }

    protected override void OnFormClosing(FormClosingEventArgs e)
    {
        ReadForm();
        CleanupResources();
        base.OnFormClosing(e);
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing) CleanupResources();
        base.Dispose(disposing);
        if (disposing)
        {
            if (appIcon != null) { try { appIcon.Dispose(); } catch { } appIcon = null; }
            foreach (var f in fontCache.Values) { try { f.Dispose(); } catch { } }
            fontCache.Clear();
        }
    }

    void SaveAndRestart()
    {
        try
        {
            ReadForm(); cfg.Save();
            Log(T("saved_restart"));
            var args = running ? "--restart --run" : "--restart";
            if (Packaged.IsPackaged) Process.Start(new ProcessStartInfo(Packaged.Alias, args) { UseShellExecute = true });
            else Process.Start(new ProcessStartInfo(Environment.ProcessPath, args) { UseShellExecute = false });
            if (tray != null) tray.Visible = false;
            Application.Exit();
        }
        catch (Exception ex) { Log(T("save_fail", ex.Message)); }
    }

    // ---------------- Zustand ----------------
    void SetState(string title, string sub, string kind)
    {
        if (IsDisposed) return;
        stateTitle = title; stateSub = sub ?? ""; stateKind = kind;
        foreach (var l in new[] { lState, lMiniState }) if (l != null && !l.IsDisposed) l.Text = title;
        foreach (var l in new[] { lStateSub, lMiniSub }) if (l != null && !l.IsDisposed) l.Text = stateSub;
        ApplyStatusBadge();
        if (dot != null && !dot.IsDisposed) dot.Invalidate();
        if (miniDot != null && !miniDot.IsDisposed) miniDot.Invalidate();
    }

    void SetLast(string title, string sub)
    {
        if (IsDisposed) return;
        lastTitle = title; lastSub = sub ?? "";
        if (lLast != null && !lLast.IsDisposed) lLast.Text = title;
        if (lLastSub != null && !lLastSub.IsDisposed) lLastSub.Text = lastSub;
        if (lMiniLast != null && !lMiniLast.IsDisposed) lMiniLast.Text = title;
    }

    void Log(string text)
    {
        var line = DateTime.Now.ToString("HH:mm:ss") + "   " + text;
        logLines.Insert(0, line); while (logLines.Count > 60) logLines.RemoveAt(logLines.Count - 1);
        if (IsDisposed || log == null || log.IsDisposed) return;
        log.Items.Insert(0, line);
        while (log.Items.Count > 60) log.Items.RemoveAt(log.Items.Count - 1);
    }

    void Notify(string text)
    {
        if (!cfg.Notify || IsDisposed || tray == null) return;
        try { tray.ShowBalloonTip(2500, "Cargo Deck", text, ToolTipIcon.None); } catch { }
    }

    void Beep(Sound.Kind kind) { if (cfg.Sounds) Sound.Play(kind); }
    (string, string) RunningText() => cfg.Mode == "auto" ? (T("run_auto"), T("run_auto_sub", cfg.Interval)) : (T("run_hot"), T("run_hot_sub", cfg.ScanKey));
    void ShowRunning() { if (queue.Count > 0) { ShowQueue(); return; } var (t, s) = RunningText(); SetState(t, s, "live"); }

    void StartScanner()
    {
        ReadForm();
        if (!Regex.IsMatch(cfg.Url, "^https?://[^/]+")) { ShowPage(4); MessageBox.Show(this, T("bad_url"), "SC CargoDeck Capture"); return; }
        if (!CodeRe.IsMatch(cfg.Code)) { ShowPage(4); MessageBox.Show(this, T("bad_code"), "SC CargoDeck Capture"); tCode.Focus(); return; }
        running = true; lastPrint = ""; nextAuto = DateTime.Now; lastPing = DateTime.MinValue;
        if (bStart != null && !bStart.IsDisposed) { bStart.Text = T("stop"); bStart.IconKind = "stop"; bStart.Primary = false; bStart.Invalidate(); }
        if (bMiniStart != null && !bMiniStart.IsDisposed) { bMiniStart.IconKind = "stop"; bMiniStart.Invalidate(); tips?.SetToolTip(bMiniStart, T("stop")); }
        foreach (var t in new[] { tUrl, tCode }) if (t != null && !t.IsDisposed) { t.ReadOnly = true; t.ForeColor = P.Muted; t.BackColor = P.Panel; }
        ShowRunning(); Log(T("started", cfg.ScanKey)); Beep(Sound.On);
    }

    void StopScanner()
    {
        running = false;
        if (bStart != null && !bStart.IsDisposed) { bStart.Text = T("start"); bStart.IconKind = "play"; bStart.Primary = true; bStart.Invalidate(); }
        if (bMiniStart != null && !bMiniStart.IsDisposed) { bMiniStart.IconKind = "play"; bMiniStart.Invalidate(); tips?.SetToolTip(bMiniStart, T("start")); }
        foreach (var t in new[] { tUrl, tCode }) if (t != null && !t.IsDisposed) { t.ReadOnly = false; t.ForeColor = P.Text; t.BackColor = P.BgIn; }
        SetState(T("stopped"), T("stopped_sub"), "idle"); Log(T("stopped_log")); Beep(Sound.Off);
    }

    // ---------------- Tasten und Takt ----------------
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int vKey);
    static bool Down(int vk) => vk > 0 && (GetAsyncKeyState(vk) & 0x8000) != 0;

    void Tick(object sender, EventArgs e)
    {
        if (IsDisposed) return;
        int wantMs = (running || ovlAllowed || cfg.Overlay || cfg.TelOn || cfg.GameLog) ? 50 : 120;
        if (timer != null && timer.Interval != wantMs) timer.Interval = wantMs;
        if (!busy && PaddleOcr.NeedsUnload && Interlocked.CompareExchange(ref paddleUnloading, 1, 0) == 0)
            _ = Task.Run(() => { try { PaddleOcr.MaybeUnload(); } finally { Interlocked.Exchange(ref paddleUnloading, 0); } });
        try { OverlayTick(); } catch (Exception ex) { Log(T("err", ex.Message)); }
        if (queue.Count > 0 && !flushing && DateTime.Now >= nextWebCheck) _ = Flush();
        if (!running) return;
        if (KeyBox.IsCapturing) { wasScan = wasAuto = true; return; }
        try
        {
            bool ctrl = Down(0xA2) && !Down(0xA4) && !Down(0xA5); // Linke Strg ohne Alt/AltGr
            bool scan = ctrl && Down(cfg.ScanVk), auto = ctrl && Down(cfg.AutoVk);
            bool scanEdge = scan && !wasScan, autoEdge = auto && !wasAuto;
            wasScan = scan; wasAuto = auto;
            if (autoEdge)
            {
                if (cAutoMode.Checked) { cAutoMode.Checked = false; Log(T("auto_off")); Beep(Sound.Off); Notify(T("auto_off")); }
                else { cAutoMode.Checked = true; Log(T("auto_on", cfg.Interval)); Beep(Sound.On); Notify(T("auto_on", cfg.Interval)); }
            }
            if (queue.Count == 0 && DateTime.Now >= nextWebCheck && DateTime.Now - lastPing > TimeSpan.FromSeconds(30)) { lastPing = DateTime.Now; _ = Ping(); }
            if (scanEdge) _ = Scan(false);
            else if (cAutoMode.Checked && !busy && DateTime.Now >= nextAuto) { nextAuto = DateTime.Now.AddSeconds(cfg.Interval); _ = Scan(true); }
        }
        catch (Exception ex) { Log(T("err", ex.Message)); busy = false; }
    }

    // ---------------- Overlay & Game.log ----------------
    bool Edge(string id, int vk, bool combo)
    {
        bool d = combo && Down(vk), was = keyWas.TryGetValue(id, out var w) && w;
        keyWas[id] = d; return d && !was;
    }

    void OverlayTick()
    {
        if (ovl != null && !ovl.IsDisposed)
        {
            // Alt-Tab Auto-Hide Fokus-Check alle 250 ms
            if (DateTime.Now >= nextFocusChk)
            {
                nextFocusChk = DateTime.Now.AddMilliseconds(250);
                if (cfg.Overlay && !ovlTestOn)
                {
                    var fg = GetForegroundWindow();
                    bool okFg = IsStarCitizenForeground() || (ovl.IsHandleCreated && fg == ovl.Handle);
                    ovl.SetScFocused(okFg);
                }
                else ovl.SetScFocused(true);
            }
            if (KeyBox.IsCapturing)
            {
                ovl.SetPeeking(false);
                peekWaitRelease = true;
            }
            else
            {
                bool peekDown = cfg.OvlPeekVk > 0 && Down(cfg.OvlPeekVk) && !Down(0xA2) && !Down(0xA3) && !Down(0xA4) && !Down(0xA5);
                if (!peekDown) peekWaitRelease = false;
                bool peeking = peekDown && !peekWaitRelease;
                if (peeking && !ovl.Visible) { PositionOverlay(); ovl.SetData(ovlData); }
                ovl.SetPeeking(peeking);
                bool combo = Down(0xA2) && Down(0xA4) && !Down(0xA5); // Linke Strg + Linkes Alt (nie AltGr)
                bool kO = Edge("ovl", cfg.OvlKeyVk > 0 ? cfg.OvlKeyVk : 0x4F, combo);
                bool kLck = Edge("lock", cfg.LockKeyVk > 0 ? cfg.LockKeyVk : 0x4C, combo);
                bool kR = Edge("r", 0x52, combo), kL = Edge("l", 0x25, combo), kRt = Edge("rt", 0x27, combo), kU = Edge("u", 0x26, combo), kD = Edge("d", 0x28, combo), kE = Edge("e", 0x0D, combo), kN = Edge("n", 0x4E, combo);
                if (kO) { cfg.Overlay = !cfg.Overlay; cfg.Save(); ApplyOvl(); SyncModuleTiles(); UpdateOvlPreview(); Log(T(cfg.Overlay ? "ov_on" : "ov_off")); }
                if (kLck) { SetOvlLocked(!cfg.OvlLocked); Log(T(cfg.OvlLocked ? "ov_lock_on" : "ov_lock_off")); }
                if (ovl.Visible)
                {
                    if (kR) ovl.TogglePicker();
                    if (ovl.PickerOpen) { if (kU) ovl.MoveSel(-1); if (kD) ovl.MoveSel(1); if (kE) { var id = ovl.SelectedId(); if (id != null) _ = OvlCmd("pick", id); } if (kL) ovl.ClosePicker(); }
                    else { if (kRt) _ = OvlCmd("next", null); if (kL) _ = OvlCmd("prev", null); if (kN) _ = OvlCmd("replan", null); }
                }
            }
        }
        // Game.log jede Sekunde prüfen + alle 10s dynamischer Kanalwechsel
        if (cfg.GameLog && DateTime.Now >= nextGlog)
        {
            nextGlog = DateTime.Now.AddSeconds(1);
            if (glog != null && string.IsNullOrWhiteSpace(cfg.GameLogPath) && DateTime.Now >= nextGlogSwitch && !glogSearching)
            {
                nextGlogSwitch = DateTime.Now.AddSeconds(10);
                glogSearching = true;
                int gen = ++glogSearchGen;
                var curPath = glog.Path;
                Task.Run(() => GameLogWatcher.Find("")).ContinueWith(t =>
                {
                    if (IsDisposed || !IsHandleCreated) return;
                    try
                    {
                        BeginInvoke(new Action(() =>
                        {
                            if (gen == glogSearchGen) glogSearching = false;
                            if (IsDisposed || gen != glogSearchGen || !cfg.GameLog || !string.IsNullOrWhiteSpace(cfg.GameLogPath)) return;
                            var latest = t.IsCompletedSuccessfully ? t.Result : null;
                            if (latest != null && !string.Equals(latest, curPath, StringComparison.OrdinalIgnoreCase)) { glog = new GameLogWatcher(latest); ShowGlog(); }
                        }));
                    }
                    catch { }
                });
            }
            if (glog == null)
            {
                if (!glogSearching)
                {
                    glogSearching = true;
                    int gen = ++glogSearchGen;
                    var customPath = cfg.GameLogPath;
                    Task.Run(() => GameLogWatcher.Find(customPath)).ContinueWith(t =>
                    {
                        if (IsDisposed || !IsHandleCreated) return;
                        try
                        {
                            BeginInvoke(new Action(() =>
                            {
                                if (gen == glogSearchGen) glogSearching = false;
                                if (IsDisposed || gen != glogSearchGen) return;
                                var f = t.IsCompletedSuccessfully ? t.Result : null;
                                if (cfg.GameLog && glog == null && cfg.GameLogPath == customPath)
                                {
                                    if (f != null) glog = new GameLogWatcher(f);
                                    else nextGlog = DateTime.Now.AddSeconds(30);
                                }
                                ShowGlog();
                            }));
                        }
                        catch { }
                    });
                }
            }
            else if (!glogPolling)
            {
                glogPolling = true;
                var watcher = glog;
                bool canTake = !glogBusy;
                Task.Run(() =>
                {
                    List<JsonObject> taken = null;
                    lock (glogLock)
                    {
                        watcher.Poll();
                        if (canTake) taken = watcher.Take();
                    }
                    return taken;
                }).ContinueWith(t =>
                {
                    if (IsDisposed || !IsHandleCreated) { glogPolling = false; return; }
                    try
                    {
                        BeginInvoke(new Action(() =>
                        {
                            glogPolling = false;
                            if (IsDisposed || watcher != glog || !cfg.GameLog) return;
                            var list = t.IsCompletedSuccessfully ? t.Result : null;
                            if (list != null && list.Count > 0)
                            {
                                if (glogBusy) { lock (glogLock) watcher.Requeue(list); }
                                else _ = SendTrades(list);
                            }
                        }));
                    }
                    catch { glogPolling = false; }
                });
            }
        }
        if (DateTime.Now >= nextOvl && !ovlBusy && ovl != null && !ovl.IsDisposed && !ovlTestOn)
        {
            nextOvl = DateTime.Now.AddSeconds(ovl.Visible ? 3 : ovlAllowed ? 20 : 60);
            _ = OvlFetch();
        }
    }

    static bool JBool(JsonNode n)
    {
        if (n == null) return false;
        try
        {
            var kind = n.GetValueKind();
            if (kind == JsonValueKind.True) return true;
            if (kind == JsonValueKind.Number) return n.GetValue<double>() != 0;
            if (kind == JsonValueKind.String)
            {
                var s = (n.GetValue<string>() ?? "").Trim();
                return s.Equals("true", StringComparison.OrdinalIgnoreCase) || s == "1";
            }
        }
        catch { }
        return false;
    }

    void NoteWebAlive(bool web)
    {
        if (!web || IsDisposed) return;
        lastWebTrueUtc = DateTime.UtcNow;
        if (queue.Count > 0 && !flushing && DateTime.Now >= rateLimitUntil) _ = Flush();
    }

    string OvlUrl => cfg.Url.TrimEnd('/') + "/api/pair/" + cfg.Code + "/overlay";

    async Task OvlFetch()
    {
        if (ovlBusy || IsDisposed || !CodeRe.IsMatch(cfg.Code) || !cfg.Url.StartsWith("http")) return;
        ovlBusy = true;
        try
        {
            using var req = new HttpRequestMessage(HttpMethod.Get, OvlUrl);
            req.Headers.TryAddWithoutValidation("X-CD-Ver", Ver);
            using var r = await Http.SendAsync(req);
            if (IsDisposed || ovl == null || ovl.IsDisposed || ovlTestOn) return;
            if ((int)r.StatusCode == 404 || (int)r.StatusCode == 403)
            {
                pairStale = (int)r.StatusCode == 404;
                SetOvlAllowed(false);
                SyncSideStatus();
                if (pairStale && ovl.Visible) ovl.SetData(ovlData, T("pair_stale_ovl"));
            }
            else if (r.IsSuccessStatusCode)
            {
                pairStale = false;
                var body = await r.Content.ReadAsStringAsync();
                if (IsDisposed || ovl == null || ovl.IsDisposed || ovlTestOn) return;
                var parsed = JsonNode.Parse(body);
                string prevAid = "";
                int prevStep = -1;
                lock (deckLock)
                {
                    if (ovlData?["active"] is JsonObject prevAct)
                    {
                        prevAid = FlightNav.JStr(prevAct["id"]);
                        prevStep = FlightNav.JInt(prevAct["step"]);
                    }
                    ovlData = parsed;
                }
                string newAid = "";
                int newStep = -1;
                if (parsed?["active"] is JsonObject newAct)
                {
                    newAid = FlightNav.JStr(newAct["id"]);
                    newStep = FlightNav.JInt(newAct["step"]);
                }
                if (newAid != prevAid)
                {
                    autostepRoute = newAid;
                    autostepDone.Clear();
                    autostepBusy.Clear();
                    autostepRetryMs.Clear();
                    visitTracker.Reset(newAid);
                }
                else if (!string.IsNullOrEmpty(newAid) && newStep >= 0 && prevStep >= 0 && newStep < prevStep)
                {
                    visitTracker.RewindTo(newAid, newStep);
                    autostepDone.RemoveWhere(dk => dk.Item1 == newAid && dk.Item2 >= newStep);
                }
                NoteWebAlive(JBool(parsed?["web"]));
                SetOvlAllowed(true);
                SyncSideStatus();
                long rev = 0; try { rev = parsed?["rev"]?.GetValue<long>() ?? 0; } catch { }
                ovl.SetData(parsed, ovlNote != null && rev == ovlNoteRev && DateTime.Now < ovlNoteUntil ? ovlNote : null);
            }
        }
        catch { if (!IsDisposed && ovl != null && !ovl.IsDisposed && ovl.Visible && !ovlTestOn) ovl.SetData(ovlData, T("ov_offline")); }
        finally { ovlBusy = false; }
    }

    async Task<bool> OvlCmd(string cmd, string id)
    {
        if (IsDisposed || !CodeRe.IsMatch(cfg.Code) || ovlTestOn) return false;
        if (cmd == "pick" && ovl != null && !ovl.IsDisposed) ovl.ClosePicker();
        bool ok = false;
        try
        {
            using var req = new HttpRequestMessage(HttpMethod.Post, OvlUrl);
            req.Headers.TryAddWithoutValidation("X-CD-Ver", Ver);
            req.Content = new StringContent(JsonSerializer.Serialize(new { cmd, id }), Encoding.UTF8, "application/json");
            using var r = await Http.SendAsync(req);
            var txt = await r.Content.ReadAsStringAsync();
            if (IsDisposed || ovl == null || ovl.IsDisposed || ovlTestOn) return r.IsSuccessStatusCode;
            int sc = (int)r.StatusCode;
            if (r.IsSuccessStatusCode)
            {
                if (pairStale) { pairStale = false; SyncSideStatus(); }
                var parsed = JsonNode.Parse(txt);
                lock (deckLock) ovlData = parsed;
                if (cmd is "prev" or "replan" && parsed?["active"] is JsonObject actC)
                {
                    string aidC = FlightNav.JStr(actC["id"]);
                    int stepC = FlightNav.JInt(actC["step"]);
                    visitTracker.RewindTo(aidC, stepC);
                    autostepDone.RemoveWhere(dk => dk.Item1 == aidC && dk.Item2 >= stepC);
                }
                bool web = JBool(parsed?["web"]);
                NoteWebAlive(web);
                Beep(Sound.On);
                if (cmd == "replan")
                {
                    ovlNote = web ? T("ov_replan_wait") : T("ov_replan_web");
                    long rev = 0; try { rev = parsed?["rev"]?.GetValue<long>() ?? 0; } catch { }
                    ovlNoteRev = rev; ovlNoteUntil = DateTime.Now.AddSeconds(web ? 20 : 8);
                }
                ovl.SetData(parsed, cmd == "replan" ? ovlNote : null);
                ok = true;
            }
            else
            {
                if (sc == 404) { pairStale = true; SyncSideStatus(); }
                string errMsg = null;
                try { errMsg = FlightNav.JStr(JsonNode.Parse(txt)?["error"], null); } catch { }
                Log(T("ov_cmd_fail", !string.IsNullOrEmpty(errMsg) ? errMsg : sc.ToString()));
            }
        }
        catch (Exception ex) { if (!IsDisposed) Log(T("ov_cmd_fail", ex.Message)); }
        nextOvl = DateTime.Now.AddSeconds(3);
        return ok;
    }

    void ShowGlog()
    {
        if (IsDisposed || lGlog == null || lGlog.IsDisposed) return;
        var f = glog?.Path;
        if (f == null && cfg.GameLog && !string.IsNullOrWhiteSpace(cfg.GameLogPath) && File.Exists(cfg.GameLogPath)) f = cfg.GameLogPath;
        lGlog.Text = f != null ? T("gl_found", f.Length > 34 ? "…" + f[^33..] : f) : cfg.GameLog ? T("gl_none") : "";
        lGlog.ForeColor = f != null ? P.Muted : P.Warn;
    }

    void MarkCurrentStopTraded(string shopOrLoc = "")
    {
        JsonObject act;
        lock (deckLock) act = ovlData?["active"] as JsonObject;
        if (act?["stops"] is JsonArray stops && stops.Count > 0)
            visitTracker.MarkTrade(FlightNav.JStr(act["id"]), stops, FlightNav.JInt(act["step"]), shopOrLoc);
    }

    async Task SendTrades(List<JsonObject> list)
    {
        if (list == null || list.Count == 0 || IsDisposed) return;
        string localLoc = list.Select(t => FlightNav.JStr(t?["loc"])).LastOrDefault(s => !string.IsNullOrEmpty(s)) ?? "";
        MarkCurrentStopTraded(localLoc);
        if (!CodeRe.IsMatch(cfg.Code) || !cfg.Url.StartsWith("http")) return;
        glogBusy = true;
        try
        {
            foreach (var t in list)
            {
                if (t == null) continue;
                Log(T("gl_out",
                    T(FlightNav.JStr(t["kind"]) == "buy" ? "gl_buy" : "gl_sell"),
                    FlightNav.JDbl(t["qty"]),
                    Math.Round(FlightNav.JDbl(t["price"])),
                    FlightNav.JStr(t["loc"])));
            }
            var arr = new JsonArray(); foreach (var t in list) if (t != null) arr.Add(t.DeepClone());
            var body = new JsonObject { ["pair"] = cfg.Code, ["ver"] = Ver, ["trades"] = arr };

            int sc;
            bool ok;
            string txt;
            try
            {
                using var c = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json");
                using var r = await Http.PostAsync(cfg.Url.TrimEnd('/') + "/api/pair/trade", c);
                sc = (int)r.StatusCode;
                ok = r.IsSuccessStatusCode;
                txt = await r.Content.ReadAsStringAsync();
            }
            catch (Exception ex)
            {
                lock (glogLock) glog?.Requeue(list);
                if (!IsDisposed) Log(T("gl_fail", ex.Message));
                return;
            }

            if (IsDisposed) return;

            JsonNode j = null; try { j = JsonNode.Parse(txt); } catch { }
            if (sc == 404) { pairStale = true; SyncSideStatus(); Log(T("gl_fail", FlightNav.JStr(j?["error"], "404"))); return; }
            if (sc == 429)
            {
                nextWebCheck = DateTime.Now.AddSeconds(60);
                rateLimitUntil = nextWebCheck;
                lock (glogLock) glog?.Requeue(list);
                Log(T("gl_fail", "429"));
                return;
            }
            if (sc >= 500) { lock (glogLock) glog?.Requeue(list); Log(T("gl_fail", sc.ToString())); return; }
            if (!ok) { Log(T("gl_fail", FlightNav.JStr(j?["error"], sc.ToString()))); return; }

            if (pairStale) { pairStale = false; SyncSideStatus(); }
            try
            {
                string lastSt = "";
                if (j?["results"] is JsonArray resArr)
                {
                    foreach (var x in resArr)
                    {
                        var st = FlightNav.JStr(x?["station"]).Split(" > ").LastOrDefault() ?? "";
                        if (!string.IsNullOrEmpty(st)) lastSt = st;
                        Log(T("gl_ok",
                            FlightNav.JStr(x?["item"]),
                            FlightNav.JStr(x?["action"]) == "SELLS" ? T("gl_buy") : T("gl_sell"),
                            Math.Round(FlightNav.JDbl(x?["price"])),
                            st));
                    }
                }
                if (!string.IsNullOrEmpty(lastSt)) MarkCurrentStopTraded(lastSt);
                Beep(Sound.Success); Notify(T("gl_notify"));
                bool web = JBool(j?["web"]);
                NoteWebAlive(web);
                if (!web) Log(T("gl_web"));
            }
            catch (Exception ex) { Log(T("err", ex.Message)); }
        }
        finally { glogBusy = false; }
    }

    void SetOvlAllowed(bool a)
    {
        if (ovlAllowed == a || IsDisposed) return;
        ovlAllowed = a;
        ApplyOvl();
    }

    void SetOvlLocked(bool on)
    {
        cfg.OvlLocked = on;
        cfg.Save();
        if (cOvlLock != null && !cOvlLock.IsDisposed && cOvlLock.Checked != on) { loading = true; cOvlLock.Checked = on; loading = false; }
        if (miOvlLock != null && !miOvlLock.IsDisposed) miOvlLock.Checked = on;
        ovl?.SetLocked(on);
        SyncModuleTiles();
        UpdateOvlPreview();
    }

    void ResetOverlayPosition()
    {
        cfg.OvlZone = "mid_right";
        cfg.OvlX = int.MinValue; cfg.OvlY = int.MinValue;
        cfg.Save();
        SyncOvlZoneCombo();
        PositionOverlay();
        UpdateOvlPreview();
    }

    static int ZoneKeyToIdx(string z) => z switch { "top_left" => 1, "mid_left" => 2, "bot_right" => 3, "uw_left" => 4, "uw_right" => 5, "custom" => 6, _ => 0 };
    static string ZoneIdxToKey(int i) => i switch { 1 => "top_left", 2 => "mid_left", 3 => "bot_right", 4 => "uw_left", 5 => "uw_right", 6 => "custom", _ => "mid_right" };

    static bool IsStarCitizenProcess(IntPtr h)
    {
        if (h == IntPtr.Zero) return false;
        try
        {
            GetWindowThreadProcessId(h, out uint pid);
            if (pid == 0) return false;
            using var p = Process.GetProcessById((int)pid);
            return string.Equals(p.ProcessName, "StarCitizen", StringComparison.OrdinalIgnoreCase);
        }
        catch { return false; }
    }

    static IntPtr FindStarCitizenWindow()
    {
        var h = FindWindow("CryENGINE", null);
        if (h != IntPtr.Zero && IsWindowVisible(h) && !IsIconic(h) && IsStarCitizenProcess(h)
            && GetWindowRect(h, out var r) && (r.Right - r.Left) >= 320 && (r.Bottom - r.Top) >= 200)
            return h;
        try
        {
            foreach (var p in Process.GetProcessesByName("StarCitizen"))
            {
                try
                {
                    var mh = p.MainWindowHandle;
                    if (mh != IntPtr.Zero && IsWindowVisible(mh) && !IsIconic(mh)
                        && GetWindowRect(mh, out var r2) && (r2.Right - r2.Left) >= 320 && (r2.Bottom - r2.Top) >= 200)
                        return mh;
                }
                finally { p.Dispose(); }
            }
        }
        catch { }
        return IntPtr.Zero;
    }

    Screen ResolveOverlayScreen()
    {
        var all = Screen.AllScreens;
        if (!string.IsNullOrEmpty(cfg.OvlMonitor) && !cfg.OvlMonitor.Equals("auto", StringComparison.OrdinalIgnoreCase))
        {
            var byName = all.FirstOrDefault(s => s.DeviceName.Equals(cfg.OvlMonitor, StringComparison.OrdinalIgnoreCase));
            if (byName != null) return byName;
            if (int.TryParse(cfg.OvlMonitor, out int idx) && idx >= 0 && idx < all.Length) return all[idx];
        }
        var scHwnd = FindStarCitizenWindow();
        if (scHwnd != IntPtr.Zero) return Screen.FromHandle(scHwnd);
        return Screen.PrimaryScreen;
    }

    void PositionOverlay()
    {
        if (IsDisposed || ovl == null || ovl.IsDisposed) return;
        var g = ResolveOverlayScreen().WorkingArea;
        int ww = ovl.Width, wh = ovl.Height;
        if (cfg.OvlZone == "custom" && Config.HasPos(cfg.OvlX, cfg.OvlY))
        {
            var host = Screen.AllScreens.FirstOrDefault(s => s.Bounds.Contains(cfg.OvlX + 20, cfg.OvlY + 20))?.WorkingArea ?? g;
            int cx = Math.Clamp(cfg.OvlX, host.Left, Math.Max(host.Left, host.Right - ww));
            int cy = Math.Clamp(cfg.OvlY, host.Top, Math.Max(host.Top, host.Bottom - wh));
            ovl.Location = new Point(cx, cy);
            return;
        }
        // Helm-safe margins scaled by overlay DPI (68 horizontal clears helmet pitch ladder, 52 vertical, Mid-Right >= 40% clears SC 5.0 mission tracker)
        float ok = (ovl.IsHandleCreated ? ovl.DeviceDpi : DeviceDpi) / 96f;
        int OS(float v) => (int)Math.Round(v * ok);
        int mx = OS(68), my = OS(52);
        int midY = g.Top + Math.Max(OS(390), (int)Math.Round(g.Height * 0.40));
        if (midY + wh + my > g.Bottom) midY = Math.Max(g.Top + my, g.Bottom - wh - my);
        int midLeftY = g.Top + Math.Max(OS(240), (int)Math.Round(g.Height * 0.34));
        if (midLeftY + wh + my > g.Bottom) midLeftY = Math.Max(g.Top + my, g.Bottom - wh - my);
        int botY = Math.Max(g.Top + my, g.Bottom - wh - Math.Max(OS(56), (int)Math.Round(g.Height * 0.05)));
        Point pt = cfg.OvlZone switch
        {
            "top_left" => new Point(g.Left + mx, g.Top + my),
            "mid_left" => new Point(g.Left + mx, midLeftY),
            "bot_right" => new Point(g.Right - ww - mx, botY),
            "uw_left" => new Point(g.Left + OS(76), g.Top + Math.Max(my, (g.Height - wh) / 2)),
            "uw_right" => new Point(g.Right - ww - OS(76), g.Top + Math.Max(my, (g.Height - wh) / 2)),
            _ => new Point(g.Right - ww - mx, midY),
        };
        ovl.Location = pt;
    }

    void SyncDeckUi()
    {
        if (qrBox == null || qrBox.IsDisposed) return;
        bool on = deckSrv?.Running == true && !string.IsNullOrEmpty(deckSrv.Url);
        qrBox.SetTheme(P.IsLight);
        qrBox.SetText(on ? deckSrv.Url : null);
        if (tDeckUrl != null && !tDeckUrl.IsDisposed) tDeckUrl.Text = on ? deckSrv.Url : "";
        if (lDeckQrCap != null && !lDeckQrCap.IsDisposed)
            lDeckQrCap.Text = !on ? T("deck_qr_idle") : cfg.DeckLan ? T("deck_qr_lan_cap") : T("deck_qr_loc_cap");
    }

    void SyncDeckServer()
    {
        if (uiShot || deckSrv == null) return;
        if (cfg.DeckOn) deckSrv.Start(cfg.DeckLan, cfg.DeckPort);
        else deckSrv.Stop();
        SyncDeckUi();
    }

    string BuildDeckStateJson()
    {
        TelemetryState st;
        JsonObject ovlCopy;
        List<ShipLocEntry> locsCopy;
        List<(string kind, string label, long delta, string loc, string time)> evCopy;
        bool cw; string cs, cl; int runs, losses; string tst;
        lock (deckLock)
        {
            st = latestTel;
            tst = telStatus;
            ovlCopy = ovlData?.DeepClone() as JsonObject ?? new JsonObject();
            locsCopy = (cfg.ShipLocs ?? new()).Take(8).ToList();
            evCopy = ledgerEvents.Take(8).ToList();
            cw = crashWarn; cs = crashShip; cl = crashLoc;
            runs = ledgerRuns; losses = ledgerLosses;
        }
        // Datenschutz: NIEMALS Kontostand (uec) an LAN Flight Deck senden!
        var telObj = new JsonObject
        {
            ["connected"] = tst == "live",
            ["inShip"] = st?.InShip == true,
            ["ship"] = st?.Ship ?? "",
            ["loc"] = st?.Loc ?? "",
            ["system"] = st?.System ?? "",
            ["speed"] = st?.SpeedMs ?? 0f,
            ["speedUnit"] = cfg.TelSpeedUnit == "ms" ? "ms" : "kmh",
            ["alt"] = st?.AltM ?? 0f,
            ["radarAlt"] = st?.RadarAltM ?? 0f,
            ["h2"] = st?.H2Pct ?? 0,
            ["qtFuel"] = st?.QtPct ?? 0,
            ["qt"] = st?.QtState is "aligning" or "traveling",
            ["qtState"] = st?.QtState ?? "off",
            ["qtSpool"] = st?.QtSpool ?? 0f,
            ["qtDest"] = st?.QtDest ?? "",
            ["qtDistM"] = st?.QtDistM ?? 0d,
            ["qtEta"] = st?.QtEta ?? 0f,
            ["landed"] = st?.Landed == true,
            ["doorsOpen"] = st?.DoorsOpen == true,
            ["doorsLocked"] = st?.DoorsLocked,
            ["enginesOn"] = st?.EnginesOn,
            ["shieldsOn"] = st?.ShieldsOn,
            ["weaponsOn"] = st?.WeaponsOn,
            ["cruise"] = st?.Cruise,
            ["vtol"] = st?.Vtol,
            ["proxWarn"] = st?.ProxWarn == true,
            ["armistice"] = st?.Armistice,
            ["masterMode"] = st?.MasterMode ?? "",
            ["hit"] = st?.Hit == true,
            ["misl"] = st?.Misl == true,
            ["shieldPct"] = st?.ShieldPct,
            ["boostPct"] = st?.BoostPct,
            ["decoy"] = st?.Decoy,
            ["noise"] = st?.Noise,
            ["o2"] = st?.O2Pct,
            ["extTemp"] = st?.ExtTemp,
            ["grav"] = st?.Grav,
            ["breathable"] = st?.Breathable,
            ["rad"] = st?.RadRate ?? 0f,
            ["serverFps"] = st?.ServerFps ?? 0f,
            ["serverHealth"] = st?.ServerHealth ?? "",
        };
        var sfArr = new JsonArray();
        if (st?.ShieldFaces != null) foreach (var f in st.ShieldFaces) sfArr.Add(f);
        telObj["shieldFaces"] = sfArr;
        if (st?.Contract != null && !string.IsNullOrEmpty(st.Contract.Title))
        {
            var objsArr = new JsonArray();
            foreach (var o in st.Contract.Objs ?? new()) objsArr.Add(o);
            var co = new JsonObject
            {
                ["title"] = st.Contract.Title, ["giver"] = st.Contract.Giver ?? "",
                ["obj"] = st.Contract.Obj ?? "", ["objs"] = objsArr,
                ["done"] = (long)st.Contract.Done, ["total"] = (long)st.Contract.Total,
            };
            if (st.Contract.EndsMs.HasValue) co["endsMs"] = st.Contract.EndsMs.Value;
            telObj["contract"] = co;
        }

        string phD = st?.Phase ?? "standby";
        var actD = ovlCopy["active"] as JsonObject;
        var stopsD = actD?["stops"] as JsonArray;
        if (stopsD != null)
        {
            foreach (var sn in stopsD)
                if (sn is JsonObject so) so["autoLoad"] = FlightNav.StopAutoLoad(so);
        }
        int stepD = stopsD != null && stopsD.Count > 0 ? Math.Clamp(FlightNav.JInt(actD["step"]), 0, stopsD.Count - 1) : 0;
        int tIdx = stopsD != null && stopsD.Count > 0 ? FlightNav.PickNavStopIdx(stopsD, stepD, st, phD, visitTracker, FlightNav.JStr(actD["id"])) : 0;
        var navStop = stopsD != null && stopsD.Count > 0 ? stopsD[tIdx] : null;
        var afterStopD = stopsD != null && tIdx + 1 < stopsD.Count ? stopsD[tIdx + 1] : null;
        var (cd, cl2, ca) = FlightNav.ParseContractNav(st?.Contract);
        NavPlan navOut = (st != null || navStop != null) ? FlightNav.BuildNavPlan(st, navStop, cd, cl2, ca, afterStopD) : null;
        if (navOut != null)
        {
            navOut.TargetIdx = tIdx;
            lock (deckLock) navOut.Progress = FlightNav.UpdateLegProgress(deckLegTrack, navOut, st);
        }

        var locsArr = new JsonArray();
        foreach (var x in locsCopy)
            locsArr.Add(new JsonObject { ["ship"] = x.Ship, ["loc"] = x.Loc, ["sys"] = x.Sys, ["scu"] = x.Scu, ["time"] = x.Time });
        var evArr = new JsonArray();
        foreach (var e in evCopy)
            evArr.Add(new JsonObject { ["kind"] = e.kind, ["label"] = e.label, ["delta"] = e.delta, ["loc"] = e.loc, ["time"] = e.time });
        double hrs = Math.Max(0.05, (DateTime.UtcNow - sessionStartUtc).TotalHours);
        long netUec = st?.SessionProfit ?? 0L;
        var root = new JsonObject
        {
            ["lang"] = Lang.Code,
            ["theme"] = cfg.AppTheme == "light" ? "light" : "dark",
            ["phase"] = phD,
            ["tel"] = telObj,
            ["nav"] = FlightNav.ToJson(navOut),
            ["ovl"] = ovlCopy,
            ["shipLocs"] = locsArr,
            ["crashWarn"] = cw,
            ["crashShip"] = cs,
            ["crashLoc"] = cl,
            ["ledger"] = new JsonObject
            {
                ["netUec"] = netUec,
                ["perHour"] = netUec != 0 ? (long)Math.Round(netUec / hrs) : 0L,
                ["runs"] = runs,
                ["losses"] = losses,
                ["events"] = evArr,
            }
        };
        return root.ToJsonString();
    }

    string HandleDeckCmd(string cmd, JsonObject obj)
    {
        if (cmd == "scan")
        {
            if (IsDisposed || !IsHandleCreated) return "{\"ok\":false}";
            try { BeginInvoke(new Action(() => { if (IsDisposed) return; if (!running) StartScanner(); if (running) _ = Scan(false); })); }
            catch { return "{\"ok\":false}"; }
            return "{\"ok\":true,\"msg\":\"Scan\"}";
        }
        if (cmd is "prev" or "next" or "recalc")
        {
            if (IsDisposed || !IsHandleCreated) return "{\"ok\":false}";
            string oc = cmd == "recalc" ? "replan" : cmd;
            try { BeginInvoke(new Action(() => { if (!IsDisposed) _ = OvlCmd(oc, null); })); }
            catch { return "{\"ok\":false}"; }
            return "{\"ok\":true}";
        }
        if (cmd == "loss")
        {
            string reason = (obj?["reason"] is JsonValue rv && rv.TryGetValue<string>(out var rs)) ? rs : "bug";
            reason = reason is "bug" or "crash" or "pirate" ? reason : "bug";
            lock (deckLock)
            {
                ledgerLosses++;
                ledgerEvents.Insert(0, ("loss", $"Verlust ({reason})", 0L, latestTel?.Loc ?? "", DateTime.Now.ToString("HH:mm")));
                if (ledgerEvents.Count > 20) ledgerEvents.RemoveRange(20, ledgerEvents.Count - 20);
            }
            return "{\"ok\":true}";
        }
        if (cmd == "crash_ack") { lock (deckLock) crashWarn = false; return "{\"ok\":true}"; }
        return "{\"ok\":false}";
    }

    void ApplyOvl()
    {
        if (IsDisposed || ovl == null || ovl.IsDisposed) return;
        bool show = cfg.Overlay;
        if (cOvl != null && !cOvl.IsDisposed && cOvl.Checked != cfg.Overlay) { loading = true; cOvl.Checked = cfg.Overlay; loading = false; }
        if (miOvl != null && !miOvl.IsDisposed) miOvl.Checked = cfg.Overlay;
        if (miOvlLock != null && !miOvlLock.IsDisposed) miOvlLock.Checked = cfg.OvlLocked;
        if (show && !ovlTestOn)
        {
            PositionOverlay();
            ovl.SetData(ovlData);
            nextOvl = DateTime.Now;
        }
        ovl.SetLocked(cfg.OvlLocked);
        ovl.SetUserVisible(show);
    }

    void ApplyTelemetryConf()
    {
        telClient?.Configure(cfg.TelOn, cfg.TelPass, cfg.TelAddr);
        SyncTelBadge();
    }

    void SyncTelBadge()
    {
        if (IsDisposed) return;
        var (txt, kind) = telStatus switch
        {
            "live" => (T("tel_st_live"), "good"),
            "auth_err" => (T("tel_st_auth"), "bad"),
            "need_pass" => (T("tel_st_need"), "warn"),
            "waiting" or "connected" => (T("tel_st_wait"), "muted"),
            _ => (T("tel_st_off"), "muted"),
        };
        SetBadge(telBadge, txt, kind);
        SetBadge(ovTelBadge, txt, kind);
        if (lModTelSub != null && !lModTelSub.IsDisposed)
        {
            string subTxt = telStatus == "live" && latestTel != null
                ? string.Join(" · ", new[] { latestTel.Ship, latestTel.Loc }.Where(x => !string.IsNullOrEmpty(x))) is { Length: > 0 } s ? s : T("tel_st_live")
                : T("mod_tel_idle");
            if (lModTelSub.Text != subTxt) lModTelSub.Text = subTxt;
        }
    }

    void CheckAudioCopilot(TelemetryState st)
    {
        if (!cfg.AudioCopilot || !cfg.Sounds || st == null || !st.InGame || st.InCombat) return;
        long now = Environment.TickCount64;
        void Chime(string key, Sound.Kind snd, long cdMs)
        {
            if (!audioLastMs.TryGetValue(key, out long prev) || now - prev >= cdMs) { audioLastMs[key] = now; Sound.Play(snd); }
        }
        if (st.IsPilot && st.InShip && st.DoorsOpen == true && st.Landed == false && (st.SpeedMs ?? 0f) > 15f) Chime("ramp", Sound.Ramp, 25000);
        if (st.IsPilot && st.Phase == "qt" && st.QtEta.HasValue && st.QtEta.Value >= 1f && st.QtEta.Value <= 10f) Chime("qt10", Sound.Qt10, 30000);
        if (st.ServerHealth == "red" && prevSrvHealth != "red") Chime("srv_bad", Sound.SrvBad, 90000);
        prevSrvHealth = st.ServerHealth ?? "";
        if (st.IsPilot && st.InShip && ((st.H2Pct.HasValue && st.H2Pct.Value < 15) || (st.QtPct.HasValue && st.QtPct.Value < 15))) Chime("fuel", Sound.Fuel, 120000);
    }

    void RecordShipBreadcrumb(TelemetryState st)
    {
        if (st == null || !st.IsPilot || st.Landed != true || string.IsNullOrWhiteSpace(st.Ship) || string.IsNullOrWhiteSpace(st.Loc)) return;
        if (lastLocSaved.ship == st.Ship && lastLocSaved.loc == st.Loc) return;
        lastLocSaved = (st.Ship, st.Loc);
        lock (deckLock)
        {
            int scu = 0;
            if (ovlData?["cargoMap"] is JsonObject cm && string.Equals(FlightNav.JStr(cm["ship"]), st.Ship, StringComparison.OrdinalIgnoreCase))
                scu = FlightNav.JInt(cm["used"]);
            var nextList = (cfg.ShipLocs ?? new())
                .Where(x => !string.Equals(x.Ship, st.Ship, StringComparison.OrdinalIgnoreCase))
                .ToList();
            nextList.Insert(0, new ShipLocEntry { Ship = st.Ship, Loc = st.Loc, Sys = st.System ?? "", Scu = scu, Time = DateTime.Now.ToString("HH:mm") });
            if (nextList.Count > 8) nextList.RemoveRange(8, nextList.Count - 8);
            cfg.ShipLocs = nextList;
        }
        cfg.Save();
    }

    void UpdateLedger(TelemetryState st)
    {
        if (st == null) return;
        lock (deckLock)
        {
            if (st.Uec.HasValue)
            {
                if (lastUec.HasValue)
                {
                    long delta = st.Uec.Value - lastUec.Value;
                    if (Math.Abs(delta) >= 500)
                    {
                        if (delta > 0) ledgerRuns++;
                        ledgerEvents.Insert(0, (delta > 0 ? "trade" : "cost", string.IsNullOrEmpty(st.Loc) ? "Transaction" : st.Loc, delta, st.System ?? "", DateTime.Now.ToString("HH:mm")));
                        if (ledgerEvents.Count > 20) ledgerEvents.RemoveRange(20, ledgerEvents.Count - 20);
                    }
                }
                lastUec = st.Uec.Value;
            }
            bool hasCargo = st.InGame && (ovlData?["active"] != null || (ovlData?["cargoMap"] is JsonObject cm && FlightNav.JInt(cm["used"]) > 0));
            hadCargoAboard = hasCargo;
            if (hasCargo)
            {
                if (!string.IsNullOrEmpty(st.Ship)) crashShip = st.Ship;
                if (!string.IsNullOrEmpty(st.Loc)) crashLoc = st.Loc;
            }
        }
    }

    void OnTelState(TelemetryState st)
    {
        if (IsDisposed) return;
        if (!cfg.TelOn) st = null;
        lock (deckLock) latestTel = st;
        if (!ovlTestOn && ovl != null && !ovl.IsDisposed) ovl.SetTelemetry(st);
        if (Visible && WindowState != FormWindowState.Minimized) SyncTelBadge();
        if (st == null || !st.InGame)
        {
            lock (deckLock) hadCargoAboard = false;
            return;
        }
        CheckAudioCopilot(st);
        RecordShipBreadcrumb(st);
        UpdateLedger(st);

        // Auto-Stop über StopVisitTracker + System-Prüfung (nie im Orbit-Vorbeiflug!)
        if (ovlData?["active"] is JsonObject act && act["stops"] is JsonArray stops && stops.Count > 0)
        {
            string aid = FlightNav.JStr(act["id"]);
            int step = Math.Clamp(FlightNav.JInt(act["step"]), 0, stops.Count - 1);
            if (aid != autostepRoute) { autostepRoute = aid; autostepDone.Clear(); autostepBusy.Clear(); autostepRetryMs.Clear(); visitTracker.Reset(aid); }
            visitTracker.Update(aid, stops, step, st);

            if (cfg.TelAutoStep && !string.IsNullOrEmpty(aid) && step < stops.Count - 1)
            {
                string nxtName = FlightNav.JStr(stops[step + 1]?["name"]);
                var curSys = FlightNav.ResolveAstro(st.System, st.Loc, string.Join(" ", st.LocPath ?? new())).sys;
                var nxtSys = FlightNav.ResolveAstro(FlightNav.JStr(stops[step + 1]?["sys"]), nxtName, FlightNav.JStr(stops[step + 1]?["place"]), FlightNav.JStr(stops[step + 1]?["key"])).sys;
                bool sysOk = string.IsNullOrEmpty(curSys) || string.IsNullOrEmpty(nxtSys) || curSys == nxtSys;
                bool landedAtNext = (!st.InShip || st.Landed == true) && !string.IsNullOrEmpty(nxtName) && !string.IsNullOrEmpty(st.Loc) && sysOk && TelemetryClient.NormLocMatch(st.Loc, nxtName);
                bool departedCur = visitTracker.IsDeparted(aid, step);
                var key = (aid, step);
                long nowMs = Environment.TickCount64;
                bool retryCooling = autostepRetryMs.TryGetValue(key, out long retryAfter) && nowMs < retryAfter;
                if ((landedAtNext || departedCur) && !retryCooling && !autostepDone.Contains(key) && autostepBusy.Add(key))
                    _ = AdvanceStopAsync(key, nxtName);
            }
        }
        _ = MaybeRelayTelemetryAsync(st);
    }

    async Task AdvanceStopAsync((string aid, int step) key, string nxtName)
    {
        try
        {
            if (await OvlCmd("next", null))
            {
                autostepRetryMs.Remove(key);
                autostepDone.Add(key);
                Log(T("tel_autostep_log", nxtName));
            }
            else
            {
                autostepRetryMs[key] = Environment.TickCount64 + 8000;
            }
        }
        catch
        {
            autostepRetryMs[key] = Environment.TickCount64 + 8000;
        }
        finally { autostepBusy.Remove(key); }
    }

    async Task MaybeRelayTelemetryAsync(TelemetryState st)
    {
        if (IsDisposed || !cfg.TelOn || telPosting || !CodeRe.IsMatch(cfg.Code) || !cfg.Url.StartsWith("http")) return;
        string sig = $"{st.Phase}|{st.Ship}|{st.Loc}|{st.QtState}|{st.QtDest}|{st.Contract?.Id}|{st.Contract?.Done}";
        var now = DateTime.UtcNow;
        if (sig == lastTelSig && (now - lastTelPost).TotalMilliseconds < 1500) return;
        var payload = TelemetryClient.BuildSyncPayload(st, cfg);
        if (payload == null) return;
        payload["ver"] = Ver;
        telPosting = true;
        lastTelSig = sig;
        lastTelPost = now;
        try
        {
            using var content = new StringContent(payload.ToJsonString(), Encoding.UTF8, "application/json");
            using var resp = await Http.PostAsync($"{cfg.Url.TrimEnd('/')}/api/pair/{cfg.Code}/telemetry", content);
            if (IsDisposed) return;
            if ((int)resp.StatusCode == 404) { pairStale = true; SyncSideStatus(); }
            else if (resp.IsSuccessStatusCode)
            {
                if (pairStale) { pairStale = false; SyncSideStatus(); }
                var txt = await resp.Content.ReadAsStringAsync();
                if (!IsDisposed)
                {
                    JsonNode j = null; try { j = JsonNode.Parse(txt); } catch { }
                    NoteWebAlive(JBool(j?["web"]));
                }
            }
        }
        catch { }
        finally { telPosting = false; }
    }

    // ---------------- Persistente Offline-Scan-Warteschlange (pending.json) ----------------
    static string PendingFile => Path.Combine(Config.DataDir, "pending.json");

    void LoadPendingQueue()
    {
        try
        {
            if (!File.Exists(PendingFile)) return;
            var arr = JsonNode.Parse(File.ReadAllText(PendingFile)) as JsonArray;
            if (arr == null) return;
            foreach (var n in arr) if (n is JsonObject o) queue.Add(o);
            while (queue.Count > 40) queue.RemoveAt(0);
        }
        catch
        {
            try { if (File.Exists(PendingFile)) File.Copy(PendingFile, PendingFile + ".bak", true); } catch { }
        }
    }

    void SavePendingQueue()
    {
        try
        {
            Directory.CreateDirectory(Config.DataDir);
            if (queue.Count == 0) { if (File.Exists(PendingFile)) File.Delete(PendingFile); return; }
            var arr = new JsonArray();
            foreach (var q in queue) arr.Add(q.DeepClone());
            var tmp = PendingFile + ".tmp";
            File.WriteAllText(tmp, arr.ToJsonString());
            File.Move(tmp, PendingFile, true);
        }
        catch { }
    }

    async Task<bool> Ping()
    {
        if (pingBusy || IsDisposed || !CodeRe.IsMatch(cfg.Code) || !cfg.Url.StartsWith("http")) return false;
        pingBusy = true;
        nextWebCheck = DateTime.Now.AddSeconds(10);
        try
        {
            using var c = new StringContent(JsonSerializer.Serialize(new { pair = cfg.Code, ver = Ver }), Encoding.UTF8, "application/json");
            using var r = await Http.PostAsync(cfg.Url.TrimEnd('/') + "/api/pair/ping", c);
            int sc = (int)r.StatusCode;
            if (sc == 429)
            {
                nextWebCheck = DateTime.Now.AddSeconds(60);
                rateLimitUntil = nextWebCheck;
                if (!rateWaitLogged) { rateWaitLogged = true; if (!IsDisposed) Log(T("rate_wait")); }
                return false;
            }
            if (sc == 404)
            {
                if (!IsDisposed) { pairStale = true; SyncSideStatus(); }
                return false;
            }
            var txt = await r.Content.ReadAsStringAsync();
            JsonNode j = null; try { j = JsonNode.Parse(txt); } catch { }
            if (r.IsSuccessStatusCode)
            {
                rateWaitLogged = false;
                if (!IsDisposed && pairStale) { pairStale = false; SyncSideStatus(); }
                bool web = JBool(j?["web"]);
                if (web)
                {
                    lastWebTrueUtc = DateTime.UtcNow;
                    if (!IsDisposed && queue.Count > 0 && !flushing && DateTime.Now >= rateLimitUntil) _ = Flush();
                }
                return web;
            }
            return false;
        }
        catch { return false; }
        finally { pingBusy = false; }
    }

    void OpenSite()
    {
        try { Process.Start(new ProcessStartInfo(string.IsNullOrWhiteSpace(cfg.Url) ? "https://sccargodeck.com" : cfg.Url) { UseShellExecute = true }); } catch { }
    }

    void Enqueue(JsonObject body)
    {
        body["auto"] = false;
        queue.Add(body); while (queue.Count > 40) queue.RemoveAt(0);
        SavePendingQueue();
        Log(T("q_log", queue.Count));
        Beep(Sound.Queued); Notify(T("q_notify"));
        ShowQueue(); PopUp();
    }

    void ShowQueue()
    {
        if (IsDisposed) return;
        int n = queue.Count;
        if (lQueue != null && !lQueue.IsDisposed) lQueue.Text = n > 0 ? T("q_code", n) : "";
        if (bQueueOpen != null && !bQueueOpen.IsDisposed) { bQueueOpen.Primary = n > 0; bQueueOpen.Invalidate(); }
        if (n > 0)
        {
            SetState(n == 1 ? T("q_title1") : T("q_title", n), T("q_sub"), "warn");
            SetLast(n == 1 ? T("q_title1") : T("q_title", n), T("q_sub"));
        }
    }

    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    bool noActivate;
    protected override bool ShowWithoutActivation => noActivate || base.ShowWithoutActivation;
    void PopUp()
    {
        if (IsDisposed) return;
        try
        {
            noActivate = true;
            if (!Visible) Show();
            if (WindowState == FormWindowState.Minimized) ShowWindow(Handle, 4);
            if (!cfg.Compact) ShowPage(0);
            SetWindowPos(Handle, new IntPtr(-1), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
            popped = true;
        }
        catch { }
        finally { noActivate = false; }
    }

    async Task Flush()
    {
        if (flushing || queue.Count == 0 || IsDisposed) return;
        if (!CodeRe.IsMatch(cfg.Code) || !cfg.Url.StartsWith("http")) return;
        flushing = true;
        nextWebCheck = DateTime.Now.AddSeconds(10);
        try
        {
            if ((DateTime.UtcNow - lastWebTrueUtc).TotalSeconds >= 12 && !await Ping()) return;
            int sent = 0;
            while (queue.Count > 0 && !IsDisposed)
            {
                var body = queue[0];
                string qPair = FlightNav.JStr(body["pair"]);
                if (!string.Equals(qPair, cfg.Code, StringComparison.OrdinalIgnoreCase))
                {
                    body["pair"] = cfg.Code;
                    SavePendingQueue();
                }
                bool ok = false;
                int code = 0;
                try
                {
                    using var content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json");
                    using var resp = await Http.PostAsync(cfg.Url.TrimEnd('/') + "/api/pair/scan", content);
                    code = (int)resp.StatusCode;
                    if (code == 404 || code == 401 || code == 403)
                    {
                        if (code == 404) { pairStale = true; SyncSideStatus(); }
                        break;
                    }
                    if (code == 429)
                    {
                        nextWebCheck = DateTime.Now.AddSeconds(60);
                        rateLimitUntil = nextWebCheck;
                        if (!rateWaitLogged) { rateWaitLogged = true; Log(T("rate_wait")); }
                        break;
                    }
                    if (code >= 500) break;
                    ok = resp.IsSuccessStatusCode;
                    if (ok)
                    {
                        rateWaitLogged = false;
                        if (pairStale) { pairStale = false; SyncSideStatus(); }
                    }
                }
                catch { break; }
                queue.Remove(body);
                SavePendingQueue();
                if (ok) sent++;
                else if (code > 0) Log(T("http_err", code));
            }
            if (IsDisposed) return;
            if (sent > 0)
            {
                Log(T("q_sent", sent)); Beep(Sound.Success); Notify(T("q_sent", sent));
                SetLast(T("q_sent", sent), T("last_look"));
            }
            ShowQueue();
            if (queue.Count == 0)
            {
                if (running) ShowRunning();
                else SetState(T("stopped"), T("stopped_sub"), "idle");
                if (popped)
                {
                    popped = false;
                    bool wantTop = cfg.Compact || cfg.TopMost;
                    if (!wantTop) SetWindowPos(Handle, new IntPtr(-2), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
                    TopMost = wantTop;
                }
            }
        }
        finally { flushing = false; }
    }

    // ---------------- Scannen ----------------
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder lpClassName, int nMaxCount);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int Left, Top, Right, Bottom; }

    static bool IsStarCitizenForeground()
    {
        try
        {
            var h = GetForegroundWindow();
            if (h == IntPtr.Zero || !IsWindowVisible(h) || IsIconic(h)) return false;
            return IsStarCitizenProcess(h);
        }
        catch { return false; }
    }

    Bitmap TakeShot()
    {
        var fg = GetForegroundWindow();
        if (fg == Handle || fg == IntPtr.Zero || (ovl != null && !ovl.IsDisposed && ovl.IsHandleCreated && fg == ovl.Handle))
            fg = FindStarCitizenWindow();
        RECT r = default;
        int w = 0, h = 0;
        if (fg != IntPtr.Zero && !IsIconic(fg))
        {
            bool got = false;
            try { got = DwmGetWindowAttribute(fg, 9, out r, Marshal.SizeOf<RECT>()) == 0; } catch { }
            if (!got) got = GetWindowRect(fg, out r);
            if (got) { w = r.Right - r.Left; h = r.Bottom - r.Top; }
        }
        if (w < 400 || h < 300)
        {
            var b = Screen.FromPoint(Cursor.Position).Bounds;
            r.Left = b.X; r.Top = b.Y; w = b.Width; h = b.Height;
        }
        var bmp = new Bitmap(w, h, PixelFormat.Format32bppArgb);
        try
        {
            using var g = Graphics.FromImage(bmp);
            g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, h));
            return bmp;
        }
        catch { bmp.Dispose(); throw; }
    }

    static string Print(Bitmap bmp)
    {
        using var small = new Bitmap(40, 24);
        using (var g = Graphics.FromImage(small)) g.DrawImage(bmp, 0, 0, 40, 24);
        var sb = new StringBuilder(960);
        for (int y = 0; y < 24; y++) for (int x = 0; x < 40; x++) { var p = small.GetPixel(x, y); sb.Append((char)(65 + (p.R + p.G + p.B) / 48)); }
        return sb.ToString();
    }

    static string Jpeg64(Bitmap bmp)
    {
        double scale = Math.Min(1.0, 1920.0 / bmp.Width);
        int w = Math.Max(1, (int)(bmp.Width * scale)), h = Math.Max(1, (int)(bmp.Height * scale));
        using var outB = new Bitmap(w, h);
        using (var g = Graphics.FromImage(outB)) { g.InterpolationMode = InterpolationMode.HighQualityBicubic; g.DrawImage(bmp, 0, 0, w, h); }
        var enc = ImageCodecInfo.GetImageEncoders().First(c => c.MimeType == "image/jpeg");
        using var ep = new EncoderParameters(1);
        using var qp = new EncoderParameter(System.Drawing.Imaging.Encoder.Quality, 78L);
        ep.Param[0] = qp;
        using var ms = new MemoryStream();
        outB.Save(ms, enc, ep);
        return Convert.ToBase64String(ms.ToArray());
    }

    readonly Queue<Bitmap> backlog = new();

    static (Bitmap bmp, string status) PrepareOcrBitmap(Bitmap src)
    {
        var lumas = new List<int>(96 * 54);
        using (var small = new Bitmap(96, 54))
        using (var g = Graphics.FromImage(small))
        {
            g.DrawImage(src, 0, 0, 96, 54);
            for (int y = 0; y < 54; y++)
                for (int x = 0; x < 96; x++)
                {
                    var p = small.GetPixel(x, y);
                    lumas.Add((p.R * 299 + p.G * 587 + p.B * 114) / 1000);
                }
        }
        double mean = lumas.Average();
        double varSum = 0; foreach (var l in lumas) varSum += (l - mean) * (l - mean);
        if (mean < 4.0 && varSum / lumas.Count < 9.0) return (null, "black");
        lumas.Sort();
        int p5 = lumas[(int)(lumas.Count * 0.05)], p95 = lumas[(int)(lumas.Count * 0.95)];
        if (p95 < 168 && p5 > 22 && p95 > p5 + 10)
        {
            float scale = 250f / (p95 - p5);
            float offset = -p5 * scale / 255f;
            var cm = new ColorMatrix(new float[][]
            {
                new[] { scale, 0, 0, 0, 0 }, new[] { 0, scale, 0, 0, 0 }, new[] { 0, 0, scale, 0, 0 },
                new[] { 0, 0, 0, 1f, 0 }, new[] { offset, offset, offset, 0, 1f }
            });
            var dst = new Bitmap(src.Width, src.Height, PixelFormat.Format32bppArgb);
            try
            {
                using var g = Graphics.FromImage(dst);
                using var ia = new ImageAttributes();
                ia.SetColorMatrix(cm);
                g.DrawImage(src, new Rectangle(0, 0, dst.Width, dst.Height), 0, 0, src.Width, src.Height, GraphicsUnit.Pixel, ia);
                return (dst, "hdr");
            }
            catch { dst.Dispose(); throw; }
        }
        return (src, "ok");
    }

    async Task Scan(bool auto, Bitmap pre = null)
    {
        if (IsDisposed) { pre?.Dispose(); return; }
        if (auto && pre == null && !IsStarCitizenForeground()) return;
        if (busy && pre == null)
        {
            if (auto || backlog.Count >= 6) return;
            try { backlog.Enqueue(TakeShot()); } catch (Exception ex) { Log(ex.Message); return; }
            Beep(Sound.Shot); Log(T("held", backlog.Count));
            return;
        }
        busy = true;
        Bitmap hdrBmp = null;
        try
        {
            using var bmp = pre ?? TakeShot();
            if (!auto && pre == null) Beep(Sound.Shot);
            var (ocrBmp, hdrStatus) = await Task.Run(() => PrepareOcrBitmap(bmp));
            if (hdrStatus == "black")
            {
                if (!auto) { Log(T("hdr_black")); SetState(T("hdr_black"), stateSub, "bad"); Beep(Sound.HdrWarn); }
                return;
            }
            if (hdrStatus == "hdr" && ocrBmp != null && !ReferenceEquals(ocrBmp, bmp))
            {
                hdrBmp = ocrBmp;
                if (!auto) Log(T("hdr_norm"));
            }
            var mainBmp = hdrBmp ?? bmp;
            if (auto)
            {
                var pr = await Task.Run(() => Print(mainBmp));
                if (pr == lastPrint) return;
                lastPrint = pr;
            }
            if (!auto) SetState(T("reading"), stateSub, "warn");
            var shots = new List<Bitmap> { mainBmp };
            var fg = GetForegroundWindow();
            for (int i = 0; i < (pre == null && PaddleOcr.LoadError != null ? (auto ? 1 : 2) : 0); i++)
            {
                await Task.Delay(350);
                if (IsDisposed || GetForegroundWindow() != fg) break;
                Bitmap extra = null;
                try
                {
                    extra = TakeShot();
                    if (hdrStatus == "hdr")
                    {
                        var (normExtra, stExtra) = await Task.Run(() => PrepareOcrBitmap(extra));
                        if (normExtra != null && !ReferenceEquals(normExtra, extra)) { extra.Dispose(); extra = null; shots.Add(normExtra); }
                        else if (stExtra != "black") { shots.Add(extra); extra = null; }
                        else { extra.Dispose(); extra = null; }
                    }
                    else { shots.Add(extra); extra = null; }
                }
                catch { extra?.Dispose(); break; }
            }
            JsonObject ocr;
            try
            {
                ocr = await Task.Run(async () =>
                {
                    var oldP = Thread.CurrentThread.Priority;
                    try
                    {
                        Thread.CurrentThread.Priority = ThreadPriority.BelowNormal;
                        var task = Ocr.Run(shots);
                        Thread.CurrentThread.Priority = oldP;
                        return await task;
                    }
                    finally { try { Thread.CurrentThread.Priority = oldP; } catch { } }
                });
            }
            catch (Exception ex) { Log(T("ocr_err", ex.Message)); if (!auto) SetState(T("ocr_fail"), ex.Message, "bad"); return; }
            finally { foreach (var s in shots.Skip(1)) s.Dispose(); }

            if (IsDisposed) return;

            if (auto)
            {
                var passes = ocr?["passes"] as JsonArray;
                var txt = passes == null ? "" : string.Join(" ", passes
                    .SelectMany(p => (p?["lines"] as JsonArray ?? new JsonArray()).Select(l => FlightNav.JStr(l?["t"]))));
                if (!TerminalWords.IsMatch(txt)) return;
            }

            var img = await Task.Run(() => Jpeg64(bmp));
            if (IsDisposed) return;
            var body = new JsonObject { ["pair"] = cfg.Code, ["ver"] = Ver, ["lang"] = Lang.Code, ["auto"] = auto, ["ocr"] = ocr, ["image"] = img, ["time"] = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() };
            if (queue.Count > 0 || !await Ping())
            {
                if (!auto) Enqueue(body);
                if (queue.Count > 0 && !flushing && DateTime.Now >= nextWebCheck) _ = Flush();
                return;
            }
            if (IsDisposed) return;
            bool respOk = false;
            int respCode = 0;
            string raw;
            try
            {
                using var content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json");
                using var resp = await Http.PostAsync(cfg.Url.TrimEnd('/') + "/api/pair/scan", content);
                respOk = resp.IsSuccessStatusCode;
                respCode = (int)resp.StatusCode;
                raw = await resp.Content.ReadAsStringAsync();
            }
            catch (Exception ex)
            {
                Log(T("send_fail", ex.Message));
                if (!auto) Enqueue(body);
                else SetState(T("unreach"), cfg.Url, "bad");
                return;
            }

            if (IsDisposed) return;
            if (respCode == 404) { pairStale = true; SyncSideStatus(); }
            else if (respOk && pairStale) { pairStale = false; SyncSideStatus(); }
            if (respCode == 429)
            {
                nextWebCheck = DateTime.Now.AddSeconds(60);
                rateLimitUntil = nextWebCheck;
                if (!rateWaitLogged) { rateWaitLogged = true; Log(T("rate_wait")); }
                if (!auto) Enqueue(body);
                return;
            }
            if (respCode >= 500 && !auto) { Enqueue(body); return; }

            JsonNode r = null; try { r = JsonNode.Parse(raw); } catch { }
            int rows = 0; try { rows = (int?)r?["rows"] ?? 0; } catch { }
            if (rows > 0)
            {
                string st = ""; try { st = ((string)r["station"] ?? "").Split(" > ").Last(); } catch { }
                MarkCurrentStopTraded(st);
                Log(T("rows_ok", rows, st).Trim());
                ShowRunning();
                SetLast(T("last_ok", rows, DateTime.Now.ToString("HH:mm")) + (st.Length > 0 ? ", " + st : ""), T("last_look"));
                Beep(Sound.Success); Notify(T("rows_notify", rows, st).Replace("  ", " "));
            }
            else if (!auto)
            {
                string n = T("no_term");
                try { n = (string)r?["error"] ?? (string)r?["note"] ?? n; } catch { }
                if (!respOk && r?["error"] == null) n = T("http_err", respCode);
                Log(n); SetState(n, RunningText().Item2, "warn"); Beep(Sound.Error);
            }
        }
        catch (Exception ex) { Log(T("err", ex.Message)); }
        finally
        {
            hdrBmp?.Dispose();
            busy = false;
            if (IsDisposed)
            {
                while (backlog.Count > 0) { try { backlog.Dequeue().Dispose(); } catch { } }
            }
            else
            {
                if (running && !auto && stateTitle == T("reading")) ShowRunning();
                if (backlog.Count > 0) { var nx = backlog.Dequeue(); _ = Scan(false, nx); }
            }
        }
    }
}

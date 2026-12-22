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
    // LOCKED Flight Deck Obsidian & Gold Palette (identisch zu sccargodeck.com & Linux Qt 6 — NIE ÄNDERN)
    static readonly Color cBg = Color.FromArgb(0x07, 0x07, 0x08), cBgIn = Color.FromArgb(0x0c, 0x0c, 0x0d),
        cPanel = Color.FromArgb(0x10, 0x10, 0x12), cPanel2 = Color.FromArgb(0x16, 0x16, 0x19),
        cPanel3 = Color.FromArgb(0x1e, 0x1e, 0x22), cLine = Color.FromArgb(0x20, 0x20, 0x24), cLine2 = Color.FromArgb(0x2e, 0x2e, 0x34),
        cText = Color.FromArgb(0xf3, 0xf3, 0xf4), cMuted = Color.FromArgb(0xb2, 0xb2, 0xba), cDim = Color.FromArgb(0x86, 0x86, 0x8f),
        cAccent = Color.FromArgb(0xe2, 0xa8, 0x4b), cGood = Color.FromArgb(0x38, 0xc9, 0x7a), cBad = Color.FromArgb(0xe0, 0x5a, 0x5a),
        cWarn = Color.FromArgb(0xfb, 0xbf, 0x24);

    static readonly Color cGoodBg = Color.FromArgb(0x10, 0x24, 0x18), cGoodBd = Color.FromArgb(0x22, 0x54, 0x38),
        cWarnBg = Color.FromArgb(0x26, 0x1d, 0x0f), cWarnBd = Color.FromArgb(0x5c, 0x45, 0x20),
        cBadBg = Color.FromArgb(0x26, 0x12, 0x15), cBadBd = Color.FromArgb(0x5c, 0x22, 0x29);

    static readonly Regex TerminalWords = new("COMMODIT|SHOP INVENTOR|LOCAL MARKET|IN DEMAND|YOUR INVENTOR|SHOP QUANTIT", RegexOptions.IgnoreCase);
    static readonly Regex CodeRe = new("^[A-Z2-9]{12}$");
    static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(30) };

    // Größe in logischen Pixeln (identisch zur Linux-Qt6-Version)
    const int FW = 468, FH = 760, CW = 428, MW = 336, MH = 176;
    static readonly string Ver = typeof(MainForm).Assembly.GetName().Version is Version v ? $"{v.Major}.{v.Minor}.{v.Build}" : "1.12.2";

    readonly Config cfg = Config.Load();
    readonly bool startInTray, startRun, uiShot;
    readonly Dictionary<(string fam, float size, FontStyle style), Font> fontCache = new();
    Image logoImg;
    bool excludeCaptureOk;

    bool running, busy, wasScan, wasAuto;
    string lastPrint = "";
    DateTime nextAuto = DateTime.MinValue, lastPing = DateTime.MinValue;
    // Scans, die gewartet haben, weil die Website nicht offen war oder kurz nicht erreichbar war.
    readonly List<JsonObject> queue = new();
    bool flushing, popped;
    DateTime lastWebCheck = DateTime.MinValue;
    readonly List<string> logLines = new();
    string lastTitle, lastSub, stateTitle, stateSub;
    Color stateCol = cDim;
    int page;

    // Bedienelemente, werden beim Sprach- oder DPI-Wechsel neu gebaut
    Panel full, mini, pgScan, pgSet, pgHelp;
    Seg nav, langSeg;
    RButton bPin, bCompact, bMiniPin, bUnpin, bStart, bNow, bSave, bMiniScan, bMiniAuto, bMiniStart;
    TextBox tUrl, tCode;
    KeyBox kScan, kAuto;
    NumBox nInt;
    Toggle cAutoMode, cSound, cNotify, cAutostart, cTop;
    Label lState, lStateSub, lLast, lLastSub, lEngine, lMiniState, lMiniSub, lMiniLast, lQueue, setSpacer;
    RButton bQueueOpen;
    CardPanel heroCard, miniCard, updBanner, newsCard, logCard;
    PillBadge stBadge, kbdBadge, engBadge, updBadge;
    Label lUpdTitle, lUpdSub, lUpdVer;
    RButton bUpdBanner, bUpdSet;
    ReleaseInfo updInfo;
    bool updBusy, updChecking, showNews;
    string updMsg = "";
    Panel dot, miniDot;
    ListBox log;
    NotifyIcon tray;
    ToolStripMenuItem miAuto, miPin, miCompact;
    ToolTip tips;
    System.Windows.Forms.Timer timer;
    bool loading;
    int setBottomNoOvl, setBottomWithOvl;

    // Overlay über dem Spiel (Beta). Erscheint nur, wenn der Server es für dieses Konto erlaubt.
    OverlayForm ovl;
    bool ovlAllowed, ovlBusy;
    DateTime nextOvl = DateTime.MinValue;
    JsonNode ovlData;
    readonly Dictionary<int, bool> keyWas = new();
    CardPanel pOvl, pGlog;
    Toggle cOvl, cGlog;
    Label lGlog;
    GameLogWatcher glog;
    bool glogSearching;
    DateTime nextGlog = DateTime.MinValue;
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
        AutoScaleMode = AutoScaleMode.None;
        k = DeviceDpi / 96f;
        Text = "SC CargoDeck Capture";
        BackColor = cBg; ForeColor = cText;
        Font = F("Segoe UI", 9.75f);
        FormBorderStyle = FormBorderStyle.FixedSingle; MaximizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        using (var s = typeof(MainForm).Assembly.GetManifestResourceStream("CargoDeckScanner.app.ico"))
            if (s != null) Icon = new Icon(s);
        stateTitle = T("stopped"); stateSub = T("stopped_sub");
        lastTitle = T("last_none"); lastSub = "";
        Build();
        LoadForm();
        SetupTray();
        ApplyCompact(cfg.Compact, false);
        ApplyTopMost(cfg.TopMost, false);
        ovl = new OverlayForm();
        ovl.Command += (c, id) => _ = OvlCmd(c, id);
        ovl.Moved2 += () => { cfg.OvlX = ovl.Left; cfg.OvlY = ovl.Top; cfg.Save(); };
        if (!uiShot)
        {
            timer = new System.Windows.Forms.Timer { Interval = 50 };
            timer.Tick += Tick;
            timer.Start();
        }
    }

    [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr h, int attr, ref int val, int size);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out RECT val, int size);
    [DllImport("user32.dll")] static extern bool SetWindowDisplayAffinity(IntPtr hWnd, uint dwAffinity);

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        int on = 1; try { DwmSetWindowAttribute(Handle, 20, ref on, 4); } catch { }       // dunkle Titelleiste
        try { int c = 0x00080707; DwmSetWindowAttribute(Handle, 35, ref c, 4); } catch { } // Titelleiste #070708 (BGR)
        try { int r = 2; DwmSetWindowAttribute(Handle, 33, ref r, 4); } catch { }          // runde Ecken (Windows 11)
        try { excludeCaptureOk = SetWindowDisplayAffinity(Handle, 0x00000011); } catch { excludeCaptureOk = false; } // WDA_EXCLUDEFROMCAPTURE
    }

    protected override void WndProc(ref Message m)
    {
        if (Program.WM_SHOWME != 0 && m.Msg == Program.WM_SHOWME)
        {
            ShowWindow();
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
    }

    // Dunkle Scrollleisten wie im Windows Explorer im Dunkelmodus
    [DllImport("uxtheme.dll", CharSet = CharSet.Unicode)] static extern int SetWindowTheme(IntPtr h, string app, string id);
    static void Dark(Control c) { c.HandleCreated += (s, e) => { try { SetWindowTheme(c.Handle, "DarkMode_Explorer", null); } catch { } }; }

    // ---------------- Bausteine ----------------
    static Color FillOf(Control p) => p is CardPanel cp ? cp.Fill : p.BackColor;
    Label L(Control parent, string text, int x, int y, Color? col = null, float size = 9.75f, bool bold = false, int w = 0, int h = 0)
    {
        var l = new Label { Text = text, Left = S(x), Top = S(y), AutoSize = w == 0, ForeColor = col ?? cText, BackColor = FillOf(parent), Font = F("Segoe UI", size, bold ? FontStyle.Bold : FontStyle.Regular), UseMnemonic = false };
        if (w > 0) { l.Width = S(w); l.Height = S(h > 0 ? h : 22); }
        parent.Controls.Add(l); return l;
    }
    int Wrap(Control parent, string text, int x, int y, int w, Color col, float size = 9f, bool bold = false)
    {
        var f = F("Segoe UI", size, bold ? FontStyle.Bold : FontStyle.Regular);
        var sz = TextRenderer.MeasureText(text, f, new Size(S(w), int.MaxValue), TextFormatFlags.WordBreak);
        var l = new Label { Text = text, Left = S(x), Top = S(y), Width = S(w), Height = sz.Height + S(2), ForeColor = col, BackColor = FillOf(parent), Font = f, UseMnemonic = false };
        parent.Controls.Add(l);
        return y + (int)Math.Ceiling(l.Height / k);
    }
    TextBox Tb(Control parent, int x, int y, int w, bool mono = false)
    {
        var t = new TextBox { Left = S(x), Top = S(y), Width = S(w), BackColor = cBgIn, ForeColor = cText, BorderStyle = BorderStyle.FixedSingle, Font = mono ? F("Consolas", 13f, FontStyle.Bold) : F("Segoe UI", 10.5f) };
        parent.Controls.Add(t); return t;
    }
    RButton Btn(Control parent, string text, int x, int y, int w, int h, bool primary, string iconKind = null, float size = 10f, bool iconRight = false)
    {
        var b = new RButton { Text = text, Left = S(x), Top = S(y), Width = S(w), Height = S(h), Primary = primary, IconKind = iconKind, IconRight = iconRight, ForeColor = cText, Font = F("Segoe UI", size, FontStyle.Bold), Accent = cAccent, Fill = cPanel2, Line = cLine2 };
        parent.Controls.Add(b); return b;
    }
    Toggle Tg(Control parent, string text, int x, int y)
    {
        var t = new Toggle { Text = text, Left = S(x), Top = S(y), BackColor = FillOf(parent), ForeColor = cText, OnColor = cAccent, OffColor = cLine2, Font = F("Segoe UI", 9.75f) };
        t.Size = t.Measure(k);
        parent.Controls.Add(t); return t;
    }
    KeyBox KB(Control parent, int x, int y)
    {
        var kb = new KeyBox { Left = S(x), Top = S(y), Width = S(96), Height = S(30), FlatStyle = FlatStyle.Flat, Font = F("Segoe UI", 10f, FontStyle.Bold), Cursor = Cursors.Hand, UseVisualStyleBackColor = false, BackColor = cPanel2, ForeColor = cAccent, TabStop = true };
        kb.FlatAppearance.BorderColor = cLine2; kb.FlatAppearance.MouseOverBackColor = cPanel3;
        kb.Changed += (s, e) => OnKeyChanged(kb);
        parent.Controls.Add(kb); return kb;
    }
    CardPanel Card(Control parent, int y, int h, string title, int x = 0, int w = CW)
    {
        var p = new CardPanel { Left = S(x), Top = S(y), Width = S(w), Height = S(h), Fill = cPanel, LineColor = cLine, BackColor = cPanel };
        parent.Controls.Add(p);
        if (title != null) L(p, title, 16, 12, cMuted, 9f, true);
        return p;
    }
    PillBadge Badge(Control parent, string text, int x, int y, int w, int h, Color fill, Color border, Color fg, bool mono = false, float size = 8.5f, int radius = 6)
    {
        var b = new PillBadge { Text = text, Left = S(x), Top = S(y), Width = S(w), Height = S(h), Fill = fill, Border = border, ForeColor = fg, Radius = radius, Font = F(mono ? "Consolas" : "Segoe UI", size, FontStyle.Bold) };
        parent.Controls.Add(b); return b;
    }
    Panel Dot(Control parent, int x, int y, int size)
    {
        var d = new Panel { Left = S(x), Top = S(y), Width = S(size), Height = S(size), BackColor = FillOf(parent) };
        d.Paint += (s, e) =>
        {
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            using var b = new SolidBrush(stateCol);
            e.Graphics.FillEllipse(b, 0.5f, 0.5f, d.Width - 1.5f, d.Height - 1.5f);
        };
        parent.Controls.Add(d); return d;
    }
    Panel HLine(Control parent, int x, int y, int w)
    {
        var ln = new Panel { Left = S(x), Top = S(y), Width = S(w), Height = 1, BackColor = cLine };
        parent.Controls.Add(ln); return ln;
    }

    void OnKeyChanged(KeyBox kb)
    {
        if (kb == kScan && kAuto != null && kb.Vk == kAuto.Vk)
        {
            kb.Vk = cfg.ScanVk;
            Log(T("same_key"));
            Beep(Sound.Error);
            return;
        }
        if (kb == kAuto && kScan != null && kb.Vk == kScan.Vk)
        {
            kb.Vk = cfg.AutoVk;
            Log(T("same_key"));
            Beep(Sound.Error);
            return;
        }
        ReadForm();
        if (running) ShowRunning();
        if (bSave != null) { bSave.Primary = true; bSave.Invalidate(); }
        Log(T("new_key", KeyNames.Name(kb.Vk)));
    }

    // ---------------- Aufbau ----------------
    void Build()
    {
        SuspendLayout();
        while (Controls.Count > 0) { var c0 = Controls[0]; Controls.RemoveAt(0); c0.Dispose(); }
        logoImg?.Dispose(); logoImg = null;
        tips?.Dispose(); tips = new ToolTip();
        full = new Panel { Left = 0, Top = 0, Width = S(FW), Height = S(FH), BackColor = cBg };
        mini = new Panel { Left = 0, Top = 0, Width = S(MW), Height = S(MH), BackColor = cBg, Visible = false };
        Controls.Add(full); Controls.Add(mini);

        // Kopf: LOCKED Cargo Deck Wortmarke + Capture · Version | DE EN FR + Pin (Vollgröße) + Kompakt (optional)
        var logo = new PictureBox { Left = S(20), Top = S(17), Width = S(34), Height = S(34), SizeMode = PictureBoxSizeMode.Zoom, BackColor = cBg };
        if (Icon != null) { using var tmpIco = new Icon(Icon, 64, 64); logoImg = tmpIco.ToBitmap(); logo.Image = logoImg; }
        full.Controls.Add(logo);
        var brand = new Wordmark { Left = S(65), Top = S(13), BackColor = cBg, ForeColor = cText, Accent = cAccent, Font = F("Segoe UI", 13.5f, FontStyle.Bold) };
        using (var mg = CreateGraphics()) brand.Size = brand.Measure(mg, k);
        full.Controls.Add(brand);
        L(full, $"{T("subtitle")} · v{Ver}", 63, 36, cDim, 8.25f);

        langSeg = new Seg { Left = S(274), Top = S(19), Width = S(96), Height = S(30), Items = new[] { "DE", "EN", "FR" }, Font = F("Segoe UI", 8.5f), ForeColor = cText, Fill = cBgIn, Line = cLine, Accent = cAccent, Muted = cDim };
        langSeg.Selected = Lang.Code == "fr" ? 2 : Lang.Code == "en" ? 1 : 0;
        langSeg.Changed += (s, e) => { var code = langSeg.Selected == 2 ? "fr" : langSeg.Selected == 1 ? "en" : "de"; if (!IsDisposed && IsHandleCreated) BeginInvoke(new Action(() => SwitchLang(code))); else SwitchLang(code); };
        full.Controls.Add(langSeg);

        bPin = Btn(full, "", 378, 19, 32, 30, false, "pin", 9.5f);
        bPin.Click += (s, e) => ApplyTopMost(!cfg.TopMost, true);

        bCompact = Btn(full, "", 416, 19, 32, 30, false, "compact", 9.5f);
        tips.SetToolTip(bCompact, T("compact_on"));
        bCompact.Click += (s, e) => ApplyCompact(true, true);

        // Reiter (ruhiger neutraler Umschalter)
        nav = new Seg { Left = S(20), Top = S(64), Width = S(CW), Height = S(38), Items = new[] { T("nav_scan"), T("nav_set"), T("nav_help") }, Font = F("Segoe UI", 9.5f), ForeColor = cText, Fill = cBgIn, Line = cLine, Accent = cAccent, Muted = cDim };
        full.Controls.Add(nav);

        // Kompaktes 1-Klick-Update-Banner (nur für Standalone-Builds, nicht Store)
        updBanner = Card(full, 112, 58, null, 20, CW);
        updBanner.LineColor = cWarnBd;
        lUpdTitle = L(updBanner, "", 16, 9, cText, 9.5f, true, 266, 20);
        lUpdSub = L(updBanner, "", 16, 30, cMuted, 8.25f, false, 266, 20);
        bUpdBanner = Btn(updBanner, T("upd_btn"), CW - 134, 13, 120, 32, true, null, 8.75f);
        bUpdBanner.Click += (s, e) => _ = StartUpdateAsync();
        updBanner.Visible = false;

        // Übersichtliche "Was ist neu"-Karte (direkt nach einem Update)
        newsCard = BuildNewsCard();
        full.Controls.Add(newsCard);

        pgScan = new Panel { Left = S(20), Top = S(114), Width = S(CW), Height = S(FH - 114 - 16), BackColor = cBg };
        pgSet = new Panel { Left = S(20), Top = S(114), Width = S(CW + 14), Height = S(FH - 114 - 16), BackColor = cBg, AutoScroll = true, Visible = false };
        pgHelp = new Panel { Left = S(20), Top = S(114), Width = S(CW + 14), Height = S(FH - 114 - 16), BackColor = cBg, AutoScroll = true, Visible = false };
        full.Controls.Add(pgScan); full.Controls.Add(pgSet); full.Controls.Add(pgHelp);
        Dark(pgSet); Dark(pgHelp); Dark(pgScan);
        nav.Changed += (s, e) => ShowPage(nav.Selected);

        BuildScan(); BuildSettings(); BuildHelp(); BuildMini();
        SyncPinControls();
        RenderUpdateUi();
        ShowPage(page);
        ShowQueue();
        ResumeLayout();
    }

    List<string> CurrentNotes()
    {
        if (cfg.PendingNotes != null && cfg.PendingNotes.Count > 0)
        {
            if (cfg.PendingNotes.TryGetValue(Lang.Code, out var l1) && l1 != null && l1.Count > 0) return l1.Take(5).ToList();
            if (cfg.PendingNotes.TryGetValue("en", out var l2) && l2 != null && l2.Count > 0) return l2.Take(5).ToList();
            if (cfg.PendingNotes.TryGetValue("de", out var l3) && l3 != null && l3.Count > 0) return l3.Take(5).ToList();
        }
        return Updater.DefaultWhatsNew(Lang.Code);
    }

    CardPanel BuildNewsCard()
    {
        var nc = new CardPanel { Left = S(20), Top = S(112), Width = S(CW), Height = S(100), Fill = cPanel, LineColor = cGoodBd, BackColor = cPanel, Visible = false };
        L(nc, T("news_title", Ver), 16, 11, cGood, 9.5f, true, 286, 20);
        var bOk = Btn(nc, T("news_ok"), CW - 108, 8, 94, 26, false, null, 8.5f);
        bOk.Click += (s, e) => DismissNews();
        int ny = 38;
        foreach (var pt in CurrentNotes())
        {
            var bl = new Panel { Left = S(17), Top = S(ny + 5), Width = S(5), Height = S(5), BackColor = cPanel };
            bl.Paint += (s, e) => { e.Graphics.SmoothingMode = SmoothingMode.AntiAlias; using var b = new SolidBrush(cAccent); e.Graphics.FillEllipse(b, 0, 0, bl.Width - 1, bl.Height - 1); };
            nc.Controls.Add(bl);
            ny = Wrap(nc, pt, 30, ny, CW - 46, cText, 8.75f) + 4;
        }
        nc.Height = S(ny + 8);
        return nc;
    }

    void LayoutTopBanner()
    {
        if (IsDisposed || pgScan == null || pgScan.IsDisposed) return;
        int topPx = S(114);
        if (updBanner != null && updBanner.Visible) topPx = updBanner.Bottom + S(10);
        else if (newsCard != null && newsCard.Visible) topPx = newsCard.Bottom + S(10);
        int hPx = Math.Max(S(260), S(FH - 16) - topPx);
        pgScan.Top = topPx; pgScan.Height = hPx;
        pgSet.Top = topPx; pgSet.Height = hPx;
        pgHelp.Top = topPx; pgHelp.Height = hPx;
        if (logCard != null && !logCard.IsDisposed)
        {
            int rem = hPx - S(382);
            if (rem < S(124))
            {
                pgScan.AutoScroll = true;
                pgScan.Width = S(CW + 14);
                logCard.Height = S(148);
            }
            else
            {
                pgScan.AutoScroll = false;
                pgScan.Width = S(CW);
                logCard.Height = rem;
            }
            if (log != null && !log.IsDisposed)
                log.Height = Math.Max(S(56), logCard.Height - S(52));
        }
    }

    void ApplyStatusBadge(Color col)
    {
        if (stBadge == null || stBadge.IsDisposed) return;
        if (col == cGood) { stBadge.Text = T("badge_live"); stBadge.Fill = cGoodBg; stBadge.Border = cGoodBd; stBadge.ForeColor = cGood; }
        else if (col == cWarn) { stBadge.Text = T(stateTitle == T("reading") ? "badge_busy" : queue.Count > 0 ? "badge_wait" : "badge_err"); stBadge.Fill = cWarnBg; stBadge.Border = cWarnBd; stBadge.ForeColor = cWarn; }
        else if (col == cBad) { stBadge.Text = T("badge_err"); stBadge.Fill = cBadBg; stBadge.Border = cBadBd; stBadge.ForeColor = cBad; }
        else { stBadge.Text = T("badge_idle"); stBadge.Fill = cPanel2; stBadge.Border = cLine2; stBadge.ForeColor = cMuted; }
        stBadge.Invalidate();
    }

    void BuildScan()
    {
        var p = pgScan;
        heroCard = Card(p, 0, 112, null, 0, CW);
        dot = Dot(heroCard, 16, 20, 9);
        lState = L(heroCard, stateTitle, 32, 13, cText, 12.5f, true, 284, 24);
        stBadge = Badge(heroCard, T("badge_idle"), CW - 104, 14, 88, 22, cPanel2, cLine2, cMuted);
        ApplyStatusBadge(stateCol);
        lStateSub = L(heroCard, stateSub, 16, 44, cMuted, 9f, false, CW - 32, 30);
        var lKey = L(heroCard, T("key_scan"), 16, 81, cDim, 8.5f);
        int kbdX = Math.Max(98, 16 + (int)Math.Ceiling(lKey.PreferredWidth / k) + 10);
        kbdBadge = Badge(heroCard, $"{T("ctrl")} {KeyNames.Name(cfg.ScanVk)}", kbdX, 77, 108, 24, cPanel2, cLine2, cAccent, true, 8.75f, 6);

        bStart = Btn(p, running ? T("stop") : T("start"), 0, 122, CW, 44, !running, running ? "stop" : "play", 10.5f);
        bNow = Btn(p, T("scan_now"), 0, 174, CW, 40, false, "scan", 9.75f);

        var am = Card(p, 224, 50, null, 0, CW);
        cAutoMode = Tg(am, T("auto"), 14, 12);
        var lSec = L(am, T("seconds"), 0, 15, cMuted, 9f);
        int secW = (int)Math.Ceiling(lSec.PreferredWidth / k);
        int secX = CW - 14 - secW;
        lSec.Left = S(secX);
        int nIntX = secX - 8 - 54;
        nInt = new NumBox { Left = S(nIntX), Top = S(11), Width = S(54), Height = S(28), Minimum = 3, Maximum = 60, Value = 5, Fill = cBgIn, Line = cLine2, Accent = cAccent, Muted = cMuted, ForeColor = cText, Font = F("Segoe UI", 9.25f), AccessibleName = $"{T("auto")}, {T("seconds")}" };
        am.Controls.Add(nInt);
        var lEv = L(am, T("every"), 0, 15, cMuted, 9f);
        int evW = (int)Math.Ceiling(lEv.PreferredWidth / k);
        lEv.Left = S(Math.Max(160, nIntX - 8 - evW));
        // Alles mittig, die kleineren Wörter stehen auf derselben Linie wie Automatik
        foreach (Control ac in am.Controls) ac.Top = (am.Height - ac.Height) / 2 + (ac is Label ? S(2) : 0);

        var ls = Card(p, 284, 88, T("last_title"), 0, CW);
        lLast = L(ls, lastTitle, 16, 36, cText, 10.5f, true, CW - 32, 22);
        lLastSub = L(ls, lastSub, 16, 60, cMuted, 8.5f, false, CW - 32, 20);
        bQueueOpen = Btn(ls, T("q_open"), CW - 146, 8, 132, 26, false, "arrow_r", 8.5f, true);
        bQueueOpen.Click += (s, e) => OpenSite();

        int lgTop = 382;
        logCard = Card(p, lgTop, Math.Max(148, FH - 114 - 16 - lgTop), T("log_title"), 0, CW);
        engBadge = Badge(logCard, T("engine_load"), CW - 112, 9, 96, 22, cPanel2, cLine2, cMuted);
        HLine(logCard, 14, 38, CW - 28);
        log = new ListBox { Left = S(14), Top = S(44), Width = S(CW - 28), Height = Math.Max(S(56), logCard.Height - S(52)), BackColor = cPanel, ForeColor = cMuted, BorderStyle = BorderStyle.None, IntegralHeight = false, Font = F("Consolas", 8.5f), SelectionMode = SelectionMode.None };
        foreach (var l in logLines) log.Items.Add(l);
        Dark(log);
        logCard.Controls.Add(log);
        ShowEngine();

        bStart.Click += (s, e) => { if (running) StopScanner(); else StartScanner(); };
        bNow.Click += async (s, e) =>
        {
            if (!running) StartScanner();
            if (!running) return;
            if (!cfg.Compact && !cfg.TopMost && !excludeCaptureOk) WindowState = FormWindowState.Minimized;
            await Task.Delay(excludeCaptureOk ? 120 : 700);
            await Scan(false);
        };
        cAutoMode.CheckedChanged += (s, e) => { if (loading) return; ReadForm(); if (running) ShowRunning(); SyncAuto(); };
        nInt.ValueChanged += (s, e) => { if (loading) return; ReadForm(); if (running) ShowRunning(); };
    }

    void BuildSettings()
    {
        var p = pgSet;
        int sw = CW - 12, sy = 0;
        var pv = Card(p, sy, 194, T("conn_title"), 0, sw);
        L(pv, T("url"), 16, 36, cMuted, 8.75f);
        tUrl = Tb(pv, 16, 56, sw - 32);
        L(pv, T("code"), 16, 98, cMuted, 8.75f);
        tCode = Tb(pv, 16, 118, sw - 32, true); tCode.CharacterCasing = CharacterCasing.Upper; tCode.MaxLength = 12;
        int hy = Wrap(pv, T("code_hint"), 16, 150, sw - 32, cDim, 8.25f);
        lQueue = L(pv, "", 16, hy + 6, cWarn, 8.5f, true, sw - 32, 20);
        int pvH = Math.Max(194, hy + 30);
        pv.Height = S(pvH);
        sy += pvH + 12;

        var pk = Card(p, sy, 194, T("keys_title"), 0, sw);
        L(pk, T("keys_hint"), 16, 34, cDim, 8.5f);
        L(pk, T("key_scan"), 16, 65, cText, 9.5f, false, 180, 22);
        L(pk, T("ctrl"), sw - 166, 65, cMuted, 9.25f);
        kScan = KB(pk, sw - 112, 59);
        L(pk, T("key_auto"), 16, 103, cText, 9.5f, false, 200, 22);
        L(pk, T("ctrl"), sw - 166, 103, cMuted, 9.25f);
        kAuto = KB(pk, sw - 112, 97);
        bSave = Btn(pk, T("save_restart"), 16, 142, sw - 32, 38, false, "save", 9.5f);
        bSave.Click += (s, e) => SaveAndRestart();
        sy += 194 + 12;

        var po = Card(p, sy, 180, T("opt_title"), 0, sw);
        cSound = Tg(po, T("opt_sound"), 16, 38);
        cNotify = Tg(po, T("opt_notify"), 16, 72);
        cAutostart = Tg(po, T("opt_autostart"), 16, 106);
        cTop = Tg(po, T("opt_top"), 16, 140);
        sy += 180 + 12;

        var pe = Card(p, sy, 78, T("engine_title"), 0, sw);
        lEngine = L(pe, T("engine_load"), 16, 36, cMuted, 8.75f, false, sw - 32, 34);
        ShowEngine();
        sy += 78 + 12;

        var pu = Card(p, sy, 110, T("upd_title"), 0, sw);
        updBadge = Badge(pu, T("upd_current"), sw - 112, 9, 96, 22, cGoodBg, cGoodBd, cGood);
        lUpdVer = L(pu, Packaged.IsPackaged ? T("upd_store") : $"SC CargoDeck Capture · v{Ver}", 16, 36, cText, 9f, false, sw - 32, 22);
        bUpdSet = Btn(pu, T("upd_check"), 16, 64, sw - 146, 34, false, null, 8.75f);
        bUpdSet.Visible = !Packaged.IsPackaged;
        bUpdSet.Click += (s, e) => { if (updInfo != null && Updater.VerGt(updInfo.Ver, Ver)) _ = StartUpdateAsync(); else _ = CheckUpdatesAsync(true); };
        var bNews = Btn(pu, T("news_btn"), Packaged.IsPackaged ? 16 : sw - 122, 64, Packaged.IsPackaged ? sw - 32 : 106, 34, false, null, 8.75f);
        bNews.Click += (s, e) => { showNews = true; RenderUpdateUi(); };
        sy += 110 + 12;

        setBottomNoOvl = sy;
        pOvl = Card(p, sy, 10, T("ov_title"), 0, sw);
        cOvl = Tg(pOvl, T("ov_show"), 16, 38);
        int oy = Wrap(pOvl, T("ov_hint"), 16, 72, sw - 32, cMuted, 8.5f);
        pOvl.Height = S(oy + 14);
        pOvl.Visible = ovlAllowed;
        int gy0 = sy + oy + 26;
        pGlog = Card(p, gy0, 10, T("gl_title"), 0, sw);
        cGlog = Tg(pGlog, T("gl_on"), 16, 38);
        lGlog = L(pGlog, "", 16, 72, cMuted, 8.5f, false, sw - 152, 20);
        var bPick = Btn(pGlog, T("gl_pick"), sw - 128, 66, 112, 28, false, null, 8.5f);
        int gy = Wrap(pGlog, T("gl_hint"), 16, 102, sw - 32, cMuted, 8.5f);
        pGlog.Height = S(gy + 14);
        pGlog.Visible = ovlAllowed;
        setBottomWithOvl = gy0 + gy + 22;
        setSpacer = L(p, " ", 0, ovlAllowed ? setBottomWithOvl : setBottomNoOvl, cBg, 6f);
        ShowGlog();

        cGlog.CheckedChanged += (s, e) => { if (loading) return; cfg.GameLog = cGlog.Checked; cfg.Save(); glog = null; ShowGlog(); };
        bPick.Click += (s, e) =>
        {
            using var d = new OpenFileDialog { Filter = "Game.log|Game.log|Log|*.log", FileName = "Game.log" };
            try { var f = glog?.Path ?? GameLogWatcher.Find(cfg.GameLogPath); if (f != null) d.InitialDirectory = System.IO.Path.GetDirectoryName(f); } catch { }
            if (d.ShowDialog(this) == DialogResult.OK) { cfg.GameLogPath = d.FileName; cfg.Save(); glog = null; ShowGlog(); }
        };
        cOvl.CheckedChanged += (s, e) => { if (loading) return; cfg.Overlay = cOvl.Checked; cfg.Save(); ApplyOvl(); };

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
        tCode.Leave += (s, e) => { if (!loading) ReadForm(); };
    }

    // Überarbeitete 4-Schritte-Anleitung im redaktionellen CargoDeck-Guide-Stil (identisch zur Linux-App)
    void BuildHelp()
    {
        var p = pgHelp;
        int y = 0, x = 0, w = CW - 12;
        L(p, T("help_title"), x, y, cText, 12.5f, true); y += 26;
        y = Wrap(p, T("help_lead"), x, y, w, cMuted, 8.75f) + 12;

        // 3-Spalten-Kurzübersicht (flach, ohne Box-in-Box)
        var st = Card(p, y, 56, null, x, w);
        int colW = w / 3;
        var stats = new[] { ("stat1_v", "stat1_l"), ("stat2_v", "stat2_l"), ("stat3_v", "stat3_l") };
        for (int i = 0; i < 3; i++)
        {
            int cx = i * colW;
            if (i > 0)
            {
                var vl = new Panel { Left = S(cx), Top = S(12), Width = 1, Height = S(32), BackColor = cLine };
                st.Controls.Add(vl);
            }
            L(st, T(stats[i].Item1), cx + 12, 10, cText, 9.25f, true, colW - 18, 18);
            L(st, T(stats[i].Item2), cx + 12, 30, cDim, 8f, false, colW - 18, 16);
        }
        y += 68;

        // Eine ruhige Schritt-Karte mit 1px-Trennlinien und LOCKED 24x24 Schritt-Kreisen
        var sc = Card(p, y, 10, null, x, w);
        var steps = new[] { ("h1_t", T("h1")), ("h2_t", T("h2")), ("h3_t", T("h3", KeyNames.Name(cfg.ScanVk))), ("h4_t", T("h4")) };
        int sy = 14, headH;
        using (var mg = CreateGraphics()) headH = TextRenderer.MeasureText(mg, "Ag", F("Segoe UI", 9.5f, FontStyle.Bold)).Height;
        for (int i = 0; i < steps.Length; i++)
        {
            if (i > 0) { HLine(sc, 16, sy - 6, w - 32); sy += 6; }
            var num = new StepBadge { Text = (i + 1).ToString(), Left = S(16), Top = S(sy) + (headH - S(24)) / 2, Width = S(24), Height = S(24), ForeColor = cAccent, Fill = cPanel, Border = cLine2, Font = F("Segoe UI", 9.25f, FontStyle.Bold) };
            sc.Controls.Add(num);
            int ty0 = Wrap(sc, T(steps[i].Item1), 50, sy, w - 66, cText, 9.5f, true);
            sy = Wrap(sc, steps[i].Item2, 50, ty0 + 3, w - 66, cMuted, 8.75f) + 14;
        }
        sc.Height = S(sy + 2);
        y += (int)Math.Ceiling(sc.Height / k) + 12;

        // Wichtige Hinweise
        var tc = Card(p, y, 10, T("tips_title"), x, w);
        int ty = 36;
        foreach (var tk in new[] { "tip1", "tip2", "tip3", "tip4" })
        {
            var bl = new Panel { Left = S(17), Top = S(ty + 6), Width = S(5), Height = S(5), BackColor = cPanel };
            bl.Paint += (s, e) => { e.Graphics.SmoothingMode = SmoothingMode.AntiAlias; using var b = new SolidBrush(cAccent); e.Graphics.FillEllipse(b, 0, 0, bl.Width - 1, bl.Height - 1); };
            tc.Controls.Add(bl);
            ty = Wrap(tc, T(tk), 30, ty, w - 46, cMuted, 8.75f) + 8;
        }
        tc.Height = S(ty + 6);
        y += (int)Math.Ceiling(tc.Height / k) + 12;

        var bo = Btn(p, T("open_site"), x, y, w, 42, true, "arrow_r", 10f, true);
        bo.Click += (s, e) => OpenSite();
        L(p, " ", x, y + 52, cBg, 6f);
    }

    // Optionaler Kompakt-Modus (kleine schwebende Karte immer im Vordergrund, separat neben der Nadel)
    void BuildMini()
    {
        var p = mini;
        int cw = MW - 20, ch = MH - 20;
        miniCard = Card(p, 10, ch, null, 10, cw);
        miniDot = Dot(miniCard, 14, 17, 9);
        lMiniState = L(miniCard, stateTitle, 29, 11, cText, 10.5f, true, 198, 22);
        bMiniPin = Btn(miniCard, "", cw - 78, 9, 30, 28, false, "pin", 9f);
        bMiniPin.Click += (s, e) => ApplyTopMost(!cfg.TopMost, true);
        bUnpin = Btn(miniCard, "", cw - 42, 9, 30, 28, false, "expand", 9f);
        tips.SetToolTip(bUnpin, T("unpin"));
        bUnpin.Click += (s, e) => ApplyCompact(false, true);
        lMiniSub = L(miniCard, stateSub, 14, 38, cMuted, 8.25f, false, cw - 28, 28);
        bMiniScan = Btn(miniCard, T("scan_short"), 14, 72, 134, 38, true, "scan", 9.5f);
        bMiniAuto = Btn(miniCard, T("auto_short"), 154, 72, 86, 38, false, "auto", 9f);
        bMiniStart = Btn(miniCard, "", 246, 72, 56, 38, false, running ? "stop" : "play", 9.5f);
        tips.SetToolTip(bMiniStart, running ? T("stop") : T("start"));
        lMiniLast = L(miniCard, lastTitle, 14, 122, cDim, 8.25f, false, cw - 28, 22);
        bMiniScan.Click += async (s, e) => { if (!running) StartScanner(); if (running) await Scan(false); };
        bMiniAuto.Click += (s, e) => { if (!running) StartScanner(); if (!running) return; cAutoMode.Checked = !cAutoMode.Checked; };
        bMiniStart.Click += (s, e) => { if (running) StopScanner(); else StartScanner(); };
    }

    public void DebugPage(int i) { if (i == 9) ApplyCompact(true, false); else if (i == 8) { ShowPage(0); SetState(T("no_term"), RunningText().Item2, cWarn); } else ShowPage(i); }
    void ShowPage(int i)
    {
        page = i;
        if (nav != null && nav.Selected != i) nav.Selected = i;
        pgScan.Visible = i == 0; pgSet.Visible = i == 1; pgHelp.Visible = i == 2;
    }

    void ShowEngine()
    {
        if (IsDisposed) return;
        bool ok = PaddleOcr.IsAvailable;
        if (lEngine != null && !lEngine.IsDisposed)
        {
            lEngine.Text = ok ? T("engine_paddle") : PaddleOcr.LoadError != null ? T("engine_win", PaddleOcr.LoadError) : T("engine_load");
            lEngine.ForeColor = ok ? cGood : cMuted;
        }
        if (engBadge != null && !engBadge.IsDisposed)
        {
            if (ok) { engBadge.Text = T("engine_paddle_short"); engBadge.Fill = cGoodBg; engBadge.Border = cGoodBd; engBadge.ForeColor = cGood; }
            else if (PaddleOcr.LoadError != null) { engBadge.Text = T("engine_win_short"); engBadge.Fill = cWarnBg; engBadge.Border = cWarnBd; engBadge.ForeColor = cWarn; }
            else { engBadge.Text = T("engine_load"); engBadge.Fill = cPanel2; engBadge.Border = cLine2; engBadge.ForeColor = cMuted; }
            engBadge.Invalidate();
        }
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

    // Sprache umschalten (DE / EN / FR): alles neu aufbauen, Einstellungen und Verlauf bleiben
    void SwitchLang(string code)
    {
        if (IsDisposed || Lang.Code == code) return;
        ReadForm();
        Lang.Code = code; cfg.Lang = code; cfg.Save();
        if (running)
        {
            if (queue.Count > 0) { stateTitle = queue.Count == 1 ? T("q_title1") : T("q_title", queue.Count); stateSub = T("q_sub"); stateCol = cWarn; }
            else { var (t, s) = RunningText(); stateTitle = t; stateSub = s; stateCol = cGood; }
        }
        else { stateTitle = T("stopped"); stateSub = T("stopped_sub"); stateCol = cDim; }
        if (Lang.IsLastNone(lastTitle)) lastTitle = T("last_none");
        Build(); LoadForm(); SetupTray();
        ApplyCompact(cfg.Compact, false);
        ApplyTopMost(cfg.TopMost, false);
        ovl?.RefreshLang();
    }

    // Nadel: Fenster immer im Vordergrund fixieren OHNE es zu verkleinern (synchron mit Einstellungen & Tray)
    void ApplyTopMost(bool on, bool fromUser = false)
    {
        cfg.TopMost = on;
        cfg.Pinned = on;
        bool wantTop = cfg.TopMost || cfg.Compact;
        if (TopMost != wantTop) TopMost = wantTop;
        SyncPinControls();
        if (fromUser) cfg.Save();
    }

    // Optionaler Kompakt-Modus: umschaltbar direkt neben der Nadel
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
            else if (fromUser)
            {
                Location = new Point(wa.Right - Width - S(16), wa.Bottom - Height - S(16));
            }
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
        if (cfg != null && cfg.Compact && WindowState == FormWindowState.Normal && Visible)
        {
            cfg.PinX = Left; cfg.PinY = Top;
            cfg.Save();
        }
    }

    void LoadForm()
    {
        loading = true;
        tUrl.Text = cfg.Url; tCode.Text = cfg.Code;
        cAutoMode.Checked = cfg.Mode == "auto";
        nInt.Value = cfg.Interval;
        kScan.Vk = cfg.ScanVk; kAuto.Vk = cfg.AutoVk;
        cSound.Checked = cfg.Sounds; cNotify.Checked = cfg.Notify; cAutostart.Checked = cfg.Autostart; cTop.Checked = cfg.TopMost;
        if (cOvl != null) cOvl.Checked = cfg.Overlay;
        if (cGlog != null) cGlog.Checked = cfg.GameLog;
        if (running) foreach (var t in new[] { tUrl, tCode }) { t.ReadOnly = true; t.ForeColor = cMuted; t.BackColor = cPanel; }
        loading = false;
        SyncAuto();
        SyncPinControls();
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
        cfg.Sounds = cSound.Checked; cfg.Notify = cNotify.Checked; cfg.Autostart = cAutostart.Checked; cfg.TopMost = cTop.Checked; cfg.Pinned = cfg.TopMost;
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
        if (ovlAllowed) menu.Items.Add(new ToolStripMenuItem(T("ov_tray"), null, (s, e) => { cfg.Overlay = !cfg.Overlay; cfg.Save(); ApplyOvl(); }) { Checked = cfg.Overlay });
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
        Activate();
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
        // Texterkennung erst nach Handle-Erstellung im Hintergrund vorladen
        Task.Run(() => { PaddleOcr.Get(); try { if (!IsDisposed && IsHandleCreated) BeginInvoke(new Action(ShowEngine)); } catch { } });
        Log(T("ready"));
        if ((startInTray || startRun || cfg.Autostart) && CodeRe.IsMatch(cfg.Code) && cfg.Url.StartsWith("http"))
        {
            StartScanner();
            if (startInTray && !cfg.Compact && !cfg.TopMost) WindowState = FormWindowState.Minimized;
        }
        else if (!CodeRe.IsMatch(cfg.Code)) ShowPage(2);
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
        if (newsCard != null && !newsCard.IsDisposed)
            newsCard.Visible = showNews && !has;

        if (updBadge != null && !updBadge.IsDisposed)
        {
            if (has)
            {
                updBadge.Text = T("upd_badge_new", updInfo.Ver);
                updBadge.Fill = cWarnBg; updBadge.Border = cWarnBd; updBadge.ForeColor = cWarn;
                bUpdSet.Text = updBusy ? T("upd_checking") : T("upd_btn"); bUpdSet.Primary = true;
            }
            else
            {
                updBadge.Text = updChecking ? T("upd_checking") : T("upd_current");
                updBadge.Fill = updChecking ? cPanel2 : cGoodBg;
                updBadge.Border = updChecking ? cLine2 : cGoodBd;
                updBadge.ForeColor = updChecking ? cMuted : cGood;
                bUpdSet.Text = updChecking ? T("upd_checking") : T("upd_check"); bUpdSet.Primary = false;
            }
            bUpdSet.Enabled = !updBusy && !updChecking;
            updBadge.Invalidate(); bUpdSet.Invalidate();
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
            if (rel != null && Updater.VerGt(rel.Ver, Ver))
            {
                updInfo = rel; updMsg = "";
            }
            else if (manual && !IsDisposed)
            {
                Log(T("upd_none", Ver));
            }
        }
        catch
        {
            if (manual && !IsDisposed) Log(T("upd_err"));
        }
        finally
        {
            updChecking = false;
            if (!IsDisposed) RenderUpdateUi();
        }
    }

    async Task StartUpdateAsync()
    {
        if (updBusy || updInfo == null || Packaged.IsPackaged) return;
        var rel = updInfo;
        updBusy = true;
        updMsg = T("upd_dl", rel.Ver, 0);
        RenderUpdateUi();
        Log(updMsg);
        try
        {
            ReadForm();
            await Updater.DownloadAndLaunchUpdateAsync(rel, Ver, cfg, running, (stage, pct) =>
            {
                if (IsDisposed || !IsHandleCreated) return;
                try
                {
                    BeginInvoke(new Action(() =>
                    {
                        if (IsDisposed) return;
                        updMsg = stage == "dl" ? T("upd_dl", rel.Ver, pct) : T("upd_inst");
                        RenderUpdateUi();
                    }));
                }
                catch { }
            });
            Log(T("upd_done", rel.Ver));
            if (tray != null) tray.Visible = false;
            Application.Exit();
        }
        catch (Exception ex)
        {
            updBusy = false; updMsg = "";
            Log(T("upd_fail", ex.Message));
            if (!IsDisposed) RenderUpdateUi();
        }
    }

    protected override void OnFormClosing(FormClosingEventArgs e)
    {
        ReadForm();
        if (timer != null) { timer.Stop(); timer.Dispose(); timer = null; }
        while (backlog.Count > 0) { try { backlog.Dequeue().Dispose(); } catch { } }
        if (ovl != null && !ovl.IsDisposed) { try { ovl.Close(); ovl.Dispose(); } catch { } ovl = null; }
        if (tray != null) { tray.Visible = false; tray.Dispose(); tray = null; }
        tips?.Dispose(); tips = null;
        base.OnFormClosing(e);
    }

    protected override void Dispose(bool disposing)
    {
        base.Dispose(disposing);
        if (disposing)
        {
            logoImg?.Dispose(); logoImg = null;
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
            if (Packaged.IsPackaged) System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(Packaged.Alias, args) { UseShellExecute = true });
            else System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(Environment.ProcessPath, args) { UseShellExecute = false });
            if (tray != null) tray.Visible = false;
            Application.Exit();
        }
        catch (Exception ex) { Log(T("save_fail", ex.Message)); }
    }

    // ---------------- Zustand ----------------
    void SetState(string title, string sub, Color col)
    {
        if (IsDisposed) return;
        stateTitle = title; stateSub = sub ?? ""; stateCol = col;
        foreach (var l in new[] { lState, lMiniState }) if (l != null && !l.IsDisposed) l.Text = title;
        foreach (var l in new[] { lStateSub, lMiniSub }) if (l != null && !l.IsDisposed) l.Text = stateSub;
        ApplyStatusBadge(col);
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
    void Beep(Sound.Kind kind)
    {
        if (cfg.Sounds) Sound.Play(kind);
    }
    (string, string) RunningText() => cfg.Mode == "auto" ? (T("run_auto"), T("run_auto_sub", cfg.Interval)) : (T("run_hot"), T("run_hot_sub", cfg.ScanKey));
    void ShowRunning() { if (queue.Count > 0) { ShowQueue(); return; } var (t, s) = RunningText(); SetState(t, s, cGood); }

    void StartScanner()
    {
        ReadForm();
        if (!Regex.IsMatch(cfg.Url, "^https?://[^/]+")) { ShowPage(1); MessageBox.Show(this, T("bad_url"), "SC CargoDeck Capture"); return; }
        if (!CodeRe.IsMatch(cfg.Code)) { ShowPage(1); MessageBox.Show(this, T("bad_code"), "SC CargoDeck Capture"); tCode.Focus(); return; }
        running = true; lastPrint = ""; nextAuto = DateTime.Now; lastPing = DateTime.MinValue;
        if (bStart != null && !bStart.IsDisposed) { bStart.Text = T("stop"); bStart.IconKind = "stop"; bStart.Primary = false; bStart.Invalidate(); }
        if (bMiniStart != null && !bMiniStart.IsDisposed) { bMiniStart.IconKind = "stop"; bMiniStart.Invalidate(); tips?.SetToolTip(bMiniStart, T("stop")); }
        foreach (var t in new[] { tUrl, tCode }) if (t != null && !t.IsDisposed) { t.ReadOnly = true; t.ForeColor = cMuted; t.BackColor = cPanel; }
        ShowRunning(); Log(T("started", cfg.ScanKey)); Beep(Sound.On);
    }

    void StopScanner()
    {
        running = false;
        if (bStart != null && !bStart.IsDisposed) { bStart.Text = T("start"); bStart.IconKind = "play"; bStart.Primary = true; bStart.Invalidate(); }
        if (bMiniStart != null && !bMiniStart.IsDisposed) { bMiniStart.IconKind = "play"; bMiniStart.Invalidate(); tips?.SetToolTip(bMiniStart, T("start")); }
        foreach (var t in new[] { tUrl, tCode }) if (t != null && !t.IsDisposed) { t.ReadOnly = false; t.ForeColor = cText; t.BackColor = cBgIn; }
        SetState(T("stopped"), T("stopped_sub"), cDim); Log(T("stopped_log")); Beep(Sound.Off);
    }

    // ---------------- Tasten und Takt ----------------
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int vKey);
    static bool Down(int vk) => vk > 0 && (GetAsyncKeyState(vk) & 0x8000) != 0;

    void Tick(object sender, EventArgs e)
    {
        if (IsDisposed) return;
        int wantMs = (running || ovlAllowed) ? 50 : 500;
        if (timer != null && timer.Interval != wantMs) timer.Interval = wantMs;
        if (!busy && PaddleOcr.NeedsUnload) _ = Task.Run(PaddleOcr.MaybeUnload);
        try { OverlayTick(); } catch (Exception ex) { Log(T("err", ex.Message)); }
        if (!running) return;
        if (KeyBox.IsCapturing) { wasScan = wasAuto = false; return; }
        try
        {
            // Linke Strg ohne rechtes Alt (verhindert Fehltrigger bei AltGr wie @, €, {, [)
            bool ctrl = Down(0xA2) && !Down(0xA5);
            bool scan = ctrl && Down(cfg.ScanVk), auto = ctrl && Down(cfg.AutoVk);
            bool scanEdge = scan && !wasScan, autoEdge = auto && !wasAuto;
            wasScan = scan; wasAuto = auto;
            if (autoEdge)
            {
                if (cAutoMode.Checked) { cAutoMode.Checked = false; Log(T("auto_off")); Beep(Sound.Off); Notify(T("auto_off")); }
                else { cAutoMode.Checked = true; Log(T("auto_on", cfg.Interval)); Beep(Sound.On); Notify(T("auto_on", cfg.Interval)); }
            }
            if (DateTime.Now - lastPing > TimeSpan.FromSeconds(30)) { lastPing = DateTime.Now; _ = Ping(); }
            if (queue.Count > 0 && !flushing && DateTime.Now - lastWebCheck > TimeSpan.FromSeconds(4)) _ = Flush();
            if (scanEdge) _ = Scan(false);
            else if (cAutoMode.Checked && !busy && DateTime.Now >= nextAuto) { nextAuto = DateTime.Now.AddSeconds(cfg.Interval); _ = Scan(true); }
        }
        catch (Exception ex) { Log(T("err", ex.Message)); busy = false; }
    }

    // ---------------- Overlay ----------------
    bool Edge(int vk, bool combo)
    {
        bool d = combo && Down(vk), was = keyWas.TryGetValue(vk, out var w) && w;
        keyWas[vk] = d; return d && !was;
    }
    void OverlayTick()
    {
        if (ovlAllowed && !KeyBox.IsCapturing && ovl != null && !ovl.IsDisposed)
        {
            bool combo = Down(0xA2) && Down(0xA4) && !Down(0xA5);   // Linke Strg + Linkes Alt (nie AltGr)
            bool kO = Edge(0x4F, combo), kR = Edge(0x52, combo), kL = Edge(0x25, combo), kRt = Edge(0x27, combo), kU = Edge(0x26, combo), kD = Edge(0x28, combo), kE = Edge(0x0D, combo), kN = Edge(0x4E, combo);
            if (kO) { cfg.Overlay = !cfg.Overlay; cfg.Save(); ApplyOvl(); Log(T(cfg.Overlay ? "ov_on" : "ov_off")); }
            if (ovl.Visible)
            {
                if (kR) ovl.TogglePicker();
                if (ovl.PickerOpen) { if (kU) ovl.MoveSel(-1); if (kD) ovl.MoveSel(1); if (kRt) ovl.ToggleOpenSel(); if (kE) { var id = ovl.SelectedId(); if (id != null) _ = OvlCmd("pick", id); } if (kL) ovl.ClosePicker(); }
                else { if (kRt) _ = OvlCmd("next", null); if (kL) _ = OvlCmd("prev", null); if (kN) _ = OvlCmd("replan", null); }
            }
        }
        // Game.log jede Sekunde auf neue Käufe prüfen (Suche über Laufwerke asynchron, nie UI blockieren)
        if (ovlAllowed && cfg.GameLog && DateTime.Now >= nextGlog)
        {
            nextGlog = DateTime.Now.AddSeconds(1);
            if (glog == null)
            {
                if (!glogSearching)
                {
                    glogSearching = true;
                    var customPath = cfg.GameLogPath;
                    Task.Run(() => GameLogWatcher.Find(customPath)).ContinueWith(t =>
                    {
                        if (IsDisposed || !IsHandleCreated) { glogSearching = false; return; }
                        try
                        {
                            BeginInvoke(new Action(() =>
                            {
                                glogSearching = false;
                                if (IsDisposed) return;
                                var f = t.IsCompletedSuccessfully ? t.Result : null;
                                if (cfg.GameLog && glog == null && cfg.GameLogPath == customPath)
                                {
                                    if (f != null) glog = new GameLogWatcher(f);
                                    else nextGlog = DateTime.Now.AddSeconds(30);
                                }
                                ShowGlog();
                            }));
                        }
                        catch { glogSearching = false; }
                    });
                }
            }
            else
            {
                glog.Poll();
                if (!glogBusy) { var list = glog.Take(); if (list != null) _ = SendTrades(list); }
            }
        }
        if (DateTime.Now >= nextOvl && !ovlBusy && ovl != null && !ovl.IsDisposed)
        {
            nextOvl = DateTime.Now.AddSeconds(ovl.Visible ? 3 : ovlAllowed ? 20 : 60);
            _ = OvlFetch();
        }
    }
    string OvlUrl => cfg.Url.TrimEnd('/') + "/api/pair/" + cfg.Code + "/overlay";
    async Task OvlFetch()
    {
        if (ovlBusy || IsDisposed || !CodeRe.IsMatch(cfg.Code) || !cfg.Url.StartsWith("http")) return;
        ovlBusy = true;
        try
        {
            using var r = await Http.GetAsync(OvlUrl);
            if (IsDisposed || ovl == null || ovl.IsDisposed) return;
            if ((int)r.StatusCode == 404 || (int)r.StatusCode == 403) SetOvlAllowed(false);
            else if (r.IsSuccessStatusCode)
            {
                var body = await r.Content.ReadAsStringAsync();
                if (IsDisposed || ovl == null || ovl.IsDisposed) return;
                ovlData = JsonNode.Parse(body);
                SetOvlAllowed(true);
                long rev = 0; try { rev = ovlData?["rev"]?.GetValue<long>() ?? 0; } catch { }
                ovl.SetData(ovlData, ovlNote != null && rev == ovlNoteRev && DateTime.Now < ovlNoteUntil ? ovlNote : null);
            }
        }
        catch { if (!IsDisposed && ovl != null && !ovl.IsDisposed && ovl.Visible) ovl.SetData(ovlData, T("ov_offline")); }
        finally { ovlBusy = false; }
    }
    async Task OvlCmd(string cmd, string id)
    {
        if (IsDisposed || !CodeRe.IsMatch(cfg.Code)) return;
        if (cmd == "pick" && ovl != null && !ovl.IsDisposed) ovl.ClosePicker();
        try
        {
            using var c = new StringContent(JsonSerializer.Serialize(new { cmd, id }), Encoding.UTF8, "application/json");
            using var r = await Http.PostAsync(OvlUrl, c);
            var txt = await r.Content.ReadAsStringAsync();
            if (IsDisposed || ovl == null || ovl.IsDisposed) return;
            if (r.IsSuccessStatusCode)
            {
                ovlData = JsonNode.Parse(txt); Beep(Sound.On);
                if (cmd == "replan")
                {
                    bool web = (bool?)ovlData?["web"] ?? false;
                    ovlNote = web ? T("ov_replan_wait") : T("ov_replan_web");
                    long rev = 0; try { rev = ovlData?["rev"]?.GetValue<long>() ?? 0; } catch { }
                    ovlNoteRev = rev; ovlNoteUntil = DateTime.Now.AddSeconds(web ? 20 : 8);
                }
                ovl.SetData(ovlData, cmd == "replan" ? ovlNote : null);
            }
            else
            {
                string errMsg = null;
                try { errMsg = (string)JsonNode.Parse(txt)?["error"]; } catch { }
                Log(T("ov_cmd_fail", errMsg ?? ((int)r.StatusCode).ToString()));
            }
        }
        catch (Exception ex) { Log(T("ov_cmd_fail", ex.Message)); }
        nextOvl = DateTime.Now.AddSeconds(3);
    }
    void ShowGlog()
    {
        if (IsDisposed || lGlog == null || lGlog.IsDisposed) return;
        var f = glog?.Path;
        if (f == null && cfg.GameLog && !string.IsNullOrWhiteSpace(cfg.GameLogPath) && File.Exists(cfg.GameLogPath))
            f = cfg.GameLogPath;
        lGlog.Text = f != null ? T("gl_found", f.Length > 34 ? "…" + f[^33..] : f) : cfg.GameLog ? T("gl_none") : "";
        lGlog.ForeColor = f != null ? cMuted : cWarn;
    }
    async Task SendTrades(List<JsonObject> list)
    {
        glogBusy = true;
        try
        {
            foreach (var t in list) Log(T("gl_out", T((string)t["kind"] == "buy" ? "gl_buy" : "gl_sell"), (double)t["qty"], Math.Round((double)t["price"]), (string)t["loc"]));
            var arr = new JsonArray(); foreach (var t in list) arr.Add(t.DeepClone());
            var body = new JsonObject { ["pair"] = cfg.Code, ["trades"] = arr };
            using var c = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json");
            using var r = await Http.PostAsync(cfg.Url.TrimEnd('/') + "/api/pair/trade", c);
            var txt = await r.Content.ReadAsStringAsync();
            JsonNode j = null; try { j = JsonNode.Parse(txt); } catch { }
            if (!r.IsSuccessStatusCode) { Log(T("gl_fail", (string)j?["error"] ?? ((int)r.StatusCode).ToString())); return; }
            foreach (var x in j?["results"] as JsonArray ?? new JsonArray())
            {
                var st = ((string)x?["station"] ?? "").Split(" > ").LastOrDefault() ?? "";
                Log(T("gl_ok", (string)x?["item"], (string)x?["action"] == "SELLS" ? T("gl_buy") : T("gl_sell"), Math.Round((double?)x?["price"] ?? 0), st));
            }
            Beep(Sound.Success); Notify(T("gl_notify"));
            if (!((bool?)j?["web"] ?? false)) Log(T("gl_web"));
        }
        catch (Exception ex) { Log(T("gl_fail", ex.Message)); }
        finally { glogBusy = false; }
    }
    void SetOvlAllowed(bool a)
    {
        if (ovlAllowed == a || IsDisposed) return;
        ovlAllowed = a;
        if (pOvl != null && !pOvl.IsDisposed) pOvl.Visible = a;
        if (pGlog != null && !pGlog.IsDisposed) pGlog.Visible = a;
        if (setSpacer != null && !setSpacer.IsDisposed) setSpacer.Top = S(a ? setBottomWithOvl : setBottomNoOvl);
        ApplyOvl(); SetupTray();
    }
    void ApplyOvl()
    {
        if (IsDisposed || ovl == null || ovl.IsDisposed) return;
        bool show = ovlAllowed && cfg.Overlay;
        if (cOvl != null && !cOvl.IsDisposed && cOvl.Checked != cfg.Overlay) { loading = true; cOvl.Checked = cfg.Overlay; loading = false; }
        if (show && !ovl.Visible)
        {
            var sc = Screen.PrimaryScreen.Bounds;
            bool ok = Config.HasPos(cfg.OvlX, cfg.OvlY) && Screen.AllScreens.Any(s => s.Bounds.Contains(cfg.OvlX + 20, cfg.OvlY + 20));
            ovl.Location = ok ? new Point(cfg.OvlX, cfg.OvlY) : new Point(sc.Right - ovl.Width - S(24), sc.Top + S(24));
            ovl.Show();
            ovl.SetData(ovlData);
            nextOvl = DateTime.Now;
        }
        else if (!show && ovl.Visible) ovl.Hide();
        SetupTray();
    }

    // Fragt nebenbei, ob die Website mit diesem Code gerade offen ist
    async Task<bool> Ping()
    {
        lastWebCheck = DateTime.Now;
        try
        {
            using var c = new StringContent(JsonSerializer.Serialize(new { pair = cfg.Code, ver = Ver }), Encoding.UTF8, "application/json");
            using var r = await Http.PostAsync(cfg.Url.TrimEnd('/') + "/api/pair/ping", c);
            var j = JsonNode.Parse(await r.Content.ReadAsStringAsync());
            return r.IsSuccessStatusCode && ((bool?)j?["web"] ?? false);
        }
        catch { return false; }
    }

    void OpenSite()
    {
        try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(string.IsNullOrWhiteSpace(cfg.Url) ? "https://sccargodeck.com" : cfg.Url) { UseShellExecute = true }); } catch { }
    }

    // Website nicht offen oder kurz nicht erreichbar: Scan merken, leiser Ton, Fenster zeigt sich ohne dem Spiel Fokus zu nehmen
    void Enqueue(JsonObject body)
    {
        body["auto"] = false;
        queue.Add(body); while (queue.Count > 40) queue.RemoveAt(0);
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
            SetState(n == 1 ? T("q_title1") : T("q_title", n), T("q_sub"), cWarn);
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
            if (WindowState == FormWindowState.Minimized) ShowWindow(Handle, 4);   // wiederherstellen ohne Fokus
            if (!cfg.Compact) ShowPage(0);
            SetWindowPos(Handle, new IntPtr(-1), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);   // kurz nach vorne, ohne Fokus
            popped = true;
        }
        catch { }
        finally { noActivate = false; }
    }

    // Sobald die Website offen ist, alles Gespeicherte der Reihe nach senden
    async Task Flush()
    {
        if (flushing || queue.Count == 0 || IsDisposed) return;
        flushing = true;
        try
        {
            if (!await Ping()) return;
            int sent = 0;
            while (queue.Count > 0 && !IsDisposed)
            {
                var body = queue[0];
                bool ok = false;
                try
                {
                    using var content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json");
                    using var resp = await Http.PostAsync(cfg.Url.TrimEnd('/') + "/api/pair/scan", content);
                    int code = (int)resp.StatusCode;
                    if (code == 429 || code >= 500) break;
                    ok = resp.IsSuccessStatusCode;
                }
                catch { break; }
                queue.Remove(body);
                if (ok) sent++;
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
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder lpString, int nMaxCount);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder lpClassName, int nMaxCount);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int Left, Top, Right, Bottom; }

    // Schneller 0-CPU-Check für Auto-Modus: prüft Fensterklasse "CryENGINE"
    static bool IsStarCitizenForeground()
    {
        try
        {
            var h = GetForegroundWindow();
            if (h == IntPtr.Zero) return false;
            var cls = new StringBuilder(64);
            if (GetClassName(h, cls, cls.Capacity) > 0 && cls.ToString().Equals("CryENGINE", StringComparison.OrdinalIgnoreCase))
                return true;
            var sb = new StringBuilder(128);
            int len = GetWindowText(h, sb, sb.Capacity);
            if (len <= 0) return false;
            return sb.ToString().StartsWith("Star Citizen", StringComparison.OrdinalIgnoreCase);
        }
        catch { return false; }
    }

    Bitmap TakeShot()
    {
        var fg = GetForegroundWindow();
        if (fg == Handle || fg == IntPtr.Zero || (ovl != null && !ovl.IsDisposed && ovl.IsHandleCreated && fg == ovl.Handle))
        {
            var sc = FindWindow("CryENGINE", null);
            fg = sc != IntPtr.Zero ? sc : IntPtr.Zero;
        }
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
        catch
        {
            bmp.Dispose();
            throw;
        }
    }

    // Kleiner Fingerabdruck, damit ein unverändertes Bild im Automatik-Modus nicht erneut gelesen wird
    static string Print(Bitmap bmp)
    {
        using var small = new Bitmap(40, 24);
        using (var g = Graphics.FromImage(small)) g.DrawImage(bmp, 0, 0, 40, 24);
        var sb = new StringBuilder(960);
        for (int y = 0; y < 24; y++) for (int x = 0; x < 40; x++) { var p = small.GetPixel(x, y); sb.Append((char)(65 + (p.R + p.G + p.B) / 48)); }
        return sb.ToString();
    }

    // Verkleinertes JPG als Kontrollbild für den Scan-Check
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

    // Bilder, die gemacht wurden, während das letzte noch gelesen wird. Werden danach der Reihe nach gelesen
    readonly Queue<Bitmap> backlog = new();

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
        try
        {
            using var bmp = pre ?? TakeShot();
            if (!auto && pre == null) Beep(Sound.Shot);
            if (auto)
            {
                var pr = await Task.Run(() => Print(bmp));
                if (pr == lastPrint) return;
                lastPrint = pr;
            }
            if (!auto) SetState(T("reading"), stateSub, cWarn);
            var shots = new List<Bitmap> { bmp };
            var fg = GetForegroundWindow();
            for (int i = 0; i < (pre == null && PaddleOcr.LoadError != null ? (auto ? 1 : 2) : 0); i++)
            {
                await Task.Delay(350);
                if (GetForegroundWindow() != fg) break;
                try { shots.Add(TakeShot()); } catch { break; }
            }
            JsonObject ocr;
            try { ocr = await Task.Run(() => { var oldP = System.Threading.Thread.CurrentThread.Priority; try { System.Threading.Thread.CurrentThread.Priority = System.Threading.ThreadPriority.BelowNormal; return Ocr.Run(shots); } finally { System.Threading.Thread.CurrentThread.Priority = oldP; } }); }
            catch (Exception ex) { Log(T("ocr_err", ex.Message)); if (!auto) SetState(T("ocr_fail"), ex.Message, cBad); return; }
            finally { foreach (var s in shots.Skip(1)) s.Dispose(); }

            if (auto)
            {
                var txt = string.Join(" ", ocr["passes"].AsArray().SelectMany(p => p["lines"].AsArray().Select(l => (string)l["t"])));
                if (!TerminalWords.IsMatch(txt)) return;
            }

            // JPEG-Verkleinerung erst nach erfolgreichem Terminal-Match und im Hintergrund
            var img = await Task.Run(() => Jpeg64(bmp));

            var body = new JsonObject { ["pair"] = cfg.Code, ["ver"] = Ver, ["auto"] = auto, ["ocr"] = ocr, ["image"] = img, ["time"] = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() };
            if (queue.Count > 0 || !await Ping())
            {
                Enqueue(body);
                return;
            }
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
                else SetState(T("unreach"), cfg.Url, cBad);
                return;
            }

            if ((respCode == 429 || respCode >= 500) && !auto)
            {
                Enqueue(body);
                return;
            }

            JsonNode r = null; try { r = JsonNode.Parse(raw); } catch { }
            int rows = 0; try { rows = (int?)r?["rows"] ?? 0; } catch { }
            if (rows > 0)
            {
                string st = ""; try { st = ((string)r["station"] ?? "").Split(" > ").Last(); } catch { }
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
                Log(n); SetState(n, RunningText().Item2, cWarn); Beep(Sound.Error);
            }
        }
        catch (Exception ex)
        {
            Log(T("err", ex.Message));
        }
        finally
        {
            busy = false;
            if (!IsDisposed)
            {
                if (running && !auto && stateTitle == T("reading")) ShowRunning();
                if (backlog.Count > 0) { var nx = backlog.Dequeue(); _ = Scan(false, nx); }
            }
        }
    }
}

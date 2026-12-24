using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text.Json.Nodes;
using static CargoDeckScanner.Lang;

namespace CargoDeckScanner;

// Adaptive Flight-Deck In-Game Overlay (v1.14.1, 1:1 parity with Linux).
// Uses pure .NET 8 WS_EX_LAYERED + UpdateLayeredWindow + cached 32-bit premultiplied DIB section
// for decoupled fill alpha vs crisp 252-alpha text, 12 px rounded corners, 5% zero-redraw Ghost fade,
// 2-step Live Progress Timeline, In-Ship Status Bar, SCU Crate Chips with commodity colors,
// Auto Load 3D suppression, full isometric CAD 3D Cargo Grid (Deck/Multi/Cat/Hull) with offscreen cache,
// Zen HUD, Hold-to-Peek, Server Health, Pre-Flight Safety, ESC-Menu Drag & OLED Anti-Burn-In.
class OverlayForm : Form
{
    readonly struct Pal
    {
        public readonly bool IsLight;
        public readonly Color Bg, Card, Card2, Line, Line2, Text, Muted, Dim;
        public readonly Color Accent, AccentBg, AccentBd, Good, GoodBg, GoodBd, Bad, BadBg, BadBd, Info, InfoBg, InfoBd, Track, BarFill;
        public Pal(bool light)
        {
            IsLight = light;
            if (light)
            {
                Bg = C("#f2f5f9"); Card = C("#ffffff"); Card2 = C("#e4eaf2");
                Line = C("#d4dce7"); Line2 = C("#b8c4d4");
                Text = C("#0d1117"); Muted = C("#475569"); Dim = C("#556479");
                // Neutral CargoDeck pill surfaces (DESIGN_SYSTEM §1 rule 9: zero muddy tinted fills)
                Accent = C("#9a5a06"); AccentBg = C("#e4eaf2"); AccentBd = C("#b8c4d4");
                Good = C("#0c7540"); GoodBg = C("#e4eaf2"); GoodBd = C("#b8c4d4");
                Bad = C("#c23030"); BadBg = C("#e4eaf2"); BadBd = C("#b8c4d4");
                Info = C("#255d78"); InfoBg = C("#e4eaf2"); InfoBd = C("#b8c4d4");
                Track = C("#d8e0ec"); BarFill = C("#556479");
            }
            else
            {
                Bg = C("#0a0b0d"); Card = C("#111215"); Card2 = C("#161619");
                Line = C("#202024"); Line2 = C("#2e2e34");
                Text = C("#f3f3f4"); Muted = C("#b2b2ba"); Dim = C("#86868f");
                Accent = C("#e2a84b"); AccentBg = C("#161619"); AccentBd = C("#2e2e34");
                Good = C("#38c97a"); GoodBg = C("#161619"); GoodBd = C("#2e2e34");
                Bad = C("#e05a5a"); BadBg = C("#161619"); BadBd = C("#2e2e34");
                Info = C("#84b6cc"); InfoBg = C("#161619"); InfoBd = C("#2e2e34");
                Track = C("#1e1e22"); BarFill = C("#8f96a3");
            }
        }
        static Color C(string h) => ColorTranslator.FromHtml(h);
    }

    static readonly Pal DarkPal = new(false);
    static readonly Pal LightPal = new(true);
    static readonly Color[] StopCols =
    {
        ColorTranslator.FromHtml("#38c97a"), ColorTranslator.FromHtml("#e2a84b"),
        ColorTranslator.FromHtml("#5ba4cf"), ColorTranslator.FromHtml("#96bd68"),
        ColorTranslator.FromHtml("#e07a5f"), ColorTranslator.FromHtml("#d97736"),
        ColorTranslator.FromHtml("#84b6cc"), ColorTranslator.FromHtml("#d98290"),
    };

    const int WCard = 388;
    const int WCompact = 328;
    const int WZen = 468;
    const int GWL_EXSTYLE = -20;
    const int WS_EX_TRANSPARENT = 0x00000020;
    const int WS_EX_LAYERED = 0x00080000;
    const int ULW_ALPHA = 0x00000002;
    const byte AC_SRC_OVER = 0x00;
    const byte AC_SRC_ALPHA = 0x01;

    readonly Config cfg;
    readonly StopVisitTracker visitTracker;
    readonly LegProgressTracker legTrack = new();
    readonly System.Windows.Forms.Timer ghostTimer;
    readonly System.Windows.Forms.Timer oledTimer;
    float k = 1f;
    int S(float v) => (int)Math.Round(v * k);

    JsonNode data;
    string note;
    TelemetryState tel;
    string activeId = "";
    int cmRev;
    bool picker;
    int sel;
    bool locked;
    bool escDrag;
    bool wasLockedBeforePicker;
    bool userVisible;
    bool testMode;
    bool? scFocused;
    bool peeking;
    bool hoverGhost;
    bool gridManual;
    int gridStage;
    bool gridStageManual;
    int gridCam;
    long gridHoldUntilMs;
    double ghostMul = 1.0;
    bool oledDim;
    int oledShiftX, oledShiftY, oledTick;
    long lastChangeMs = Environment.TickCount64;
    readonly List<(Rectangle r, string cmd, string id)> hits = new();

    // Cached offscreen 3D cargo grid bitmap (zero re-render cost on telemetry ticks)
    Bitmap gridCacheBmp;
    string gridCacheKey;

    // Cached pixel-sized GDI+ fonts (recreated only on DPI change)
    Font f10, f11, f11b, f12, f12b, f13b, f14b;
    float fontK = -1f;
    static readonly StringFormat SfLeft = new(StringFormat.GenericTypographic) { FormatFlags = StringFormatFlags.NoWrap, Alignment = StringAlignment.Near, LineAlignment = StringAlignment.Center, Trimming = StringTrimming.EllipsisCharacter };
    static readonly StringFormat SfRight = new(StringFormat.GenericTypographic) { FormatFlags = StringFormatFlags.NoWrap, Alignment = StringAlignment.Far, LineAlignment = StringAlignment.Center, Trimming = StringTrimming.EllipsisCharacter };
    static readonly StringFormat SfCenter = new(StringFormat.GenericTypographic) { FormatFlags = StringFormatFlags.NoWrap, Alignment = StringAlignment.Center, LineAlignment = StringAlignment.Center, Trimming = StringTrimming.EllipsisCharacter };
    static readonly StringFormat SfWrap = new(StringFormat.GenericTypographic) { Alignment = StringAlignment.Near, LineAlignment = StringAlignment.Near, Trimming = StringTrimming.EllipsisWord };

    // Cached 32-bit premultiplied DIB section for zero-alloc UpdateLayeredWindow paints
    IntPtr memDc, hBmp, oldBmp, dibBits;
    Bitmap dibBmp;
    int dibW, dibH;
    string lastLayoutKey, lastVisKey, lastIdleKey, lastDataJson, lastNote;

    public event Action<string, string> Command;
    public event Action Moved2;
    public event Action Resized2;

    public OverlayForm(Config config, StopVisitTracker tracker)
    {
        cfg = config;
        visitTracker = tracker ?? new StopVisitTracker();
        locked = cfg.OvlLocked;
        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false; TopMost = true; StartPosition = FormStartPosition.Manual;
        AutoScaleMode = AutoScaleMode.None;
        k = DeviceDpi / 96f;
        Size = new Size(S(WCard), S(140));
        Text = "Cargo Deck Overlay";

        ghostTimer = new System.Windows.Forms.Timer { Interval = 55 };
        ghostTimer.Tick += (s, e) => TickGhost();
        oledTimer = new System.Windows.Forms.Timer { Interval = 15000 };
        oledTimer.Tick += (s, e) => TickOled();
    }

    protected override CreateParams CreateParams
    {
        get
        {
            var cp = base.CreateParams;
            cp.ExStyle |= 0x08000000 | 0x00000080 | 0x00000008 | WS_EX_LAYERED;
            if (EffLocked()) cp.ExStyle |= WS_EX_TRANSPARENT;
            return cp;
        }
    }
    protected override bool ShowWithoutActivation => true;
    const int WM_MOUSEACTIVATE = 0x21, MA_NOACTIVATE = 3;
    protected override void WndProc(ref Message m)
    {
        if (m.Msg == WM_MOUSEACTIVATE) { m.Result = (IntPtr)MA_NOACTIVATE; return; }
        base.WndProc(ref m);
    }

    [DllImport("user32.dll")] static extern bool SetWindowDisplayAffinity(IntPtr hWnd, uint dwAffinity);
    [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr hWnd, int nIndex);
    [DllImport("user32.dll")] static extern int SetWindowLong(IntPtr hWnd, int nIndex, int dwNewLong);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] static extern bool GetCursorPos(out POINT lpPoint);
    [DllImport("user32.dll")] static extern bool ReleaseCapture();
    [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr h, int msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr hWnd);
    [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);
    [DllImport("user32.dll", SetLastError = true)] static extern bool UpdateLayeredWindow(IntPtr hwnd, IntPtr hdcDst, IntPtr pptDst, ref SIZE psize, IntPtr hdcSrc, ref POINT pptSrc, int crKey, ref BLENDFUNCTION pblend, int dwFlags);
    [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleDC(IntPtr hDC);
    [DllImport("gdi32.dll")] static extern bool DeleteDC(IntPtr hdc);
    [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr hDC, IntPtr hObject);
    [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr hObject);
    [DllImport("gdi32.dll")] static extern IntPtr CreateDIBSection(IntPtr hdc, ref BITMAPINFO pbmi, uint iUsage, out IntPtr ppvBits, IntPtr hSection, uint dwOffset);

    [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct SIZE { public int cx, cy; }
    [StructLayout(LayoutKind.Sequential, Pack = 1)] struct BLENDFUNCTION { public byte BlendOp, BlendFlags, SourceConstantAlpha, AlphaFormat; }
    [StructLayout(LayoutKind.Sequential)]
    struct BITMAPINFOHEADER
    {
        public uint biSize; public int biWidth, biHeight; public ushort biPlanes, biBitCount;
        public uint biCompression, biSizeImage; public int biXPelsPerMeter, biYPelsPerMeter; public uint biClrUsed, biClrImportant;
    }
    [StructLayout(LayoutKind.Sequential)] struct BITMAPINFO { public BITMAPINFOHEADER bmiHeader; public uint bmiColors; }

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        k = DeviceDpi / 96f;
        EnsureFonts();
        ApplyClickThrough();
        ApplyCaptureAffinity();
    }

    protected override void OnDpiChanged(DpiChangedEventArgs e)
    {
        base.OnDpiChanged(e);
        k = e.DeviceDpiNew / 96f;
        EnsureFonts();
        InvalidateGridCache();
        lastLayoutKey = null;
        Relayout();
    }

    void EnsureFonts()
    {
        if (f12 != null && Math.Abs(fontK - k) < 0.01f) return;
        DisposeFonts();
        fontK = k;
        f10 = F(10);
        f11 = F(11); f11b = F(11, true);
        f12 = F(12); f12b = F(12, true);
        f13b = F(13, true);
        f14b = F(14, true);
    }

    Font F(float px, bool bold = false) => new("Segoe UI", Math.Max(8.5f, px * k), bold ? FontStyle.Bold : FontStyle.Regular, GraphicsUnit.Pixel);

    void DisposeFonts()
    {
        f10?.Dispose(); f10 = null;
        f11?.Dispose(); f11 = null; f11b?.Dispose(); f11b = null;
        f12?.Dispose(); f12 = null; f12b?.Dispose(); f12b = null;
        f13b?.Dispose(); f13b = null; f14b?.Dispose(); f14b = null;
    }

    void InvalidateGridCache()
    {
        gridCacheBmp?.Dispose(); gridCacheBmp = null; gridCacheKey = null;
    }

    void EnsureDib(int w, int h)
    {
        w = Math.Max(2, w); h = Math.Max(2, h);
        if (dibBmp != null && dibW == w && dibH == h) return;
        DisposeDib(true);
        var sdc = GetDC(IntPtr.Zero);
        try
        {
            memDc = CreateCompatibleDC(sdc);
            var bmi = new BITMAPINFO
            {
                bmiHeader = new BITMAPINFOHEADER
                {
                    biSize = (uint)Marshal.SizeOf<BITMAPINFOHEADER>(),
                    biWidth = w, biHeight = -h,
                    biPlanes = 1, biBitCount = 32, biCompression = 0,
                }
            };
            hBmp = CreateDIBSection(memDc, ref bmi, 0, out dibBits, IntPtr.Zero, 0);
            if (hBmp != IntPtr.Zero && dibBits != IntPtr.Zero)
            {
                oldBmp = SelectObject(memDc, hBmp);
                dibBmp = new Bitmap(w, h, w * 4, PixelFormat.Format32bppPArgb, dibBits);
                dibBmp.SetResolution(96f, 96f);
                dibW = w; dibH = h;
            }
            else
            {
                if (hBmp != IntPtr.Zero) { DeleteObject(hBmp); hBmp = IntPtr.Zero; }
                if (memDc != IntPtr.Zero) { DeleteDC(memDc); memDc = IntPtr.Zero; }
                dibBits = IntPtr.Zero;
            }
        }
        finally { if (sdc != IntPtr.Zero) ReleaseDC(IntPtr.Zero, sdc); }
    }

    void DisposeDib(bool disposing)
    {
        if (memDc != IntPtr.Zero && oldBmp != IntPtr.Zero) { SelectObject(memDc, oldBmp); oldBmp = IntPtr.Zero; }
        if (disposing) dibBmp?.Dispose();
        dibBmp = null;
        if (hBmp != IntPtr.Zero) { DeleteObject(hBmp); hBmp = IntPtr.Zero; }
        if (memDc != IntPtr.Zero) { DeleteDC(memDc); memDc = IntPtr.Zero; }
        dibBits = IntPtr.Zero; dibW = 0; dibH = 0;
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            ghostTimer?.Stop(); ghostTimer?.Dispose();
            oledTimer?.Stop(); oledTimer?.Dispose();
            DisposeFonts();
            InvalidateGridCache();
        }
        DisposeDib(disposing);
        base.Dispose(disposing);
    }

    bool EffLocked() => locked && !escDrag;

    void ApplyClickThrough()
    {
        if (!IsHandleCreated || IsDisposed) return;
        try
        {
            int ex = GetWindowLong(Handle, GWL_EXSTYLE);
            int next = ex | WS_EX_LAYERED;
            next = EffLocked() ? (next | WS_EX_TRANSPARENT) : (next & ~WS_EX_TRANSPARENT);
            if (next != ex)
            {
                SetWindowLong(Handle, GWL_EXSTYLE, next);
                SetWindowPos(Handle, IntPtr.Zero, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020);
            }
        }
        catch { }
    }

    void ApplyCaptureAffinity()
    {
        if (!IsHandleCreated || IsDisposed) return;
        try { SetWindowDisplayAffinity(Handle, (cfg.OvlExcludeCapture && !testMode) ? 0x00000011u : 0x00000000u); } catch { }
    }

    string Phase() => tel?.Phase ?? "ground";

    double TargetBgAlpha()
    {
        double b = Math.Clamp(cfg.OvlOpacity / 100.0, 0.30, 0.98);
        if (cfg.OvlTheme == "light") return Math.Max(b, 0.86);
        var ph = Phase();
        if (ph is "mining" or "salvage") return Math.Min(b, 0.78);
        if (EffLocked() && ph == "atmo") return Math.Min(b, 0.86);
        return b;
    }

    byte EffectiveSca() => (byte)Math.Clamp((int)Math.Round(255.0 * ghostMul * (oledDim ? 0.55 : 1.0)), 10, 255);

    int PickNavIdx(JsonArray stops, int step, TelemetryState t, string ph)
    {
        string aid = FlightNav.JStr(data?["active"]?["id"]);
        return FlightNav.PickNavStopIdx(stops, step, t, ph, visitTracker, aid);
    }

    bool IsAutoLoadHere()
    {
        var act = data?["active"] as JsonObject;
        var stops = act?["stops"] as JsonArray;
        string locCur = (tel?.Loc ?? "").Trim();
        if (stops != null && stops.Count > 0)
        {
            int step = Math.Clamp(IntVal(act?["step"], 0), 0, stops.Count - 1);
            int idx = PickNavIdx(stops, step, tel, Phase());
            if (!string.IsNullOrEmpty(locCur) && TelemetryClient.NormLocMatch(locCur, Str(stops[idx]?["name"])))
                return FlightNav.StopAutoLoad(stops[idx]);
            if (!string.IsNullOrEmpty(locCur) && TelemetryClient.NormLocMatch(locCur, Str(stops[step]?["name"])))
                return FlightNav.StopAutoLoad(stops[step]);
        }
        if (!string.IsNullOrEmpty(locCur))
            return FlightNav.StopAutoLoadByName(locCur, "", "", tel?.System ?? "");
        return false;
    }

    bool WantCargoGrid()
    {
        var cm = data?["cargoMap"] as JsonObject;
        if (cm?["bays"] is not JsonArray bays || bays.Count == 0) return false;
        if (gridManual) return true;
        // An Auto-Load-Stationen NIEMALS automatisch den 3D Frachtraum öffnen!
        if (IsAutoLoadHere()) { gridHoldUntilMs = 0; return false; }
        long now = Environment.TickCount64;
        if (tel?.Landed == true && tel?.DoorsOpen == true) { gridHoldUntilMs = now + 4000; return true; }
        if (tel?.Landed == true && !string.IsNullOrEmpty(tel.Loc))
        {
            var act = data?["active"] as JsonObject;
            var stops = act?["stops"] as JsonArray;
            if (stops != null && stops.Count > 0)
            {
                int st = Math.Clamp(IntVal(act?["step"], 0), 0, stops.Count - 1);
                if (TelemetryClient.NormLocMatch(tel.Loc, Str(stops[st]?["name"])) && !FlightNav.StopAutoLoad(stops[st]))
                    return true;
            }
        }
        if (gridHoldUntilMs > now && tel?.Landed == true) return true;
        return false;
    }

    bool IsZen() => cfg.OvlZen && EffLocked() && !peeking && !picker && !WantCargoGrid();
    // Nur bei echtem Beschuss oder Raketenwarnung (nie bei friedlichem SCM-Flug!)
    bool InEscapeMode() => tel?.InShip == true && (tel.Hit || tel.Misl);

    bool ShouldAutoHide()
    {
        if (peeking || testMode) return false;
        if (!cfg.OvlAutoHide) return false;
        if (!locked) return false;
        if (scFocused == false) return true;
        if (tel == null) return false;
        if (!tel.InGame || tel.InMenu) return true;
        if (tel.InCombat && !InEscapeMode()) return true;
        return false;
    }

    void PushLayeredOnly(bool allowHidden = false)
    {
        if (!IsHandleCreated || IsDisposed || (!Visible && !allowHidden) || memDc == IntPtr.Zero || dibW < 2 || dibH < 2) return;
        var sdc = GetDC(IntPtr.Zero);
        try
        {
            var sz = new SIZE { cx = dibW, cy = dibH };
            var srcPt = new POINT { X = 0, Y = 0 };
            var blend = new BLENDFUNCTION { BlendOp = AC_SRC_OVER, BlendFlags = 0, SourceConstantAlpha = EffectiveSca(), AlphaFormat = AC_SRC_ALPHA };
            UpdateLayeredWindow(Handle, sdc, IntPtr.Zero, ref sz, memDc, ref srcPt, 0, ref blend, ULW_ALPHA);
        }
        finally { ReleaseDC(IntPtr.Zero, sdc); }
    }

    void RenderLayered(bool allowHidden = false)
    {
        if (!IsHandleCreated || IsDisposed || (!Visible && !allowHidden) || Width < 2 || Height < 2) return;
        EnsureDib(Width, Height);
        if (dibBmp == null) return;
        using (var g = Graphics.FromImage(dibBmp))
        {
            g.Clear(Color.FromArgb(0, 0, 0, 0));
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            if (oledShiftX != 0 || oledShiftY != 0) g.TranslateTransform(oledShiftX, oledShiftY);
            Draw(g, true);
        }
        PushLayeredOnly(allowHidden);
    }

    void SyncHoverTimer()
    {
        if (IsDisposed) return;
        bool want = Visible && EffLocked() && cfg.OvlGhost && !peeking;
        if (want && !ghostTimer.Enabled) ghostTimer.Start();
        else if (!want && ghostTimer.Enabled)
        {
            ghostTimer.Stop();
            if (hoverGhost || ghostMul < 0.99) { hoverGhost = false; ghostMul = 1.0; PushLayeredOnly(); }
        }
    }

    void SyncOledTimer()
    {
        if (IsDisposed) return;
        bool want = Visible && cfg.OvlOled;
        if (want && !oledTimer.Enabled) oledTimer.Start();
        else if (!want)
        {
            if (oledTimer.Enabled) oledTimer.Stop();
            if (oledDim || oledShiftX != 0 || oledShiftY != 0)
            {
                oledDim = false; oledShiftX = 0; oledShiftY = 0;
                if (Visible) RenderLayered();
            }
        }
    }

    void SyncVisibility()
    {
        if (IsDisposed) return;
        bool want = (userVisible || peeking || testMode) && !ShouldAutoHide();
        if (want && !Visible)
        {
            hoverGhost = false; ghostMul = 1.0;
            if (!IsHandleCreated) CreateHandle();
            ApplyClickThrough();
            ApplyCaptureAffinity();
            lastLayoutKey = null;
            Relayout(allowHidden: true);
            Show();
            PushLayeredOnly();
            SyncHoverTimer();
            SyncOledTimer();
        }
        else if (!want && Visible)
        {
            ghostTimer.Stop();
            hoverGhost = false; ghostMul = 1.0;
            Hide();
            SyncOledTimer();
        }
        else { SyncHoverTimer(); SyncOledTimer(); }
    }

    void TickGhost()
    {
        if (IsDisposed || !Visible) { ghostTimer.Stop(); return; }
        bool ghost = false;
        if (EffLocked() && cfg.OvlGhost && !peeking && GetCursorPos(out var pt))
        {
            int pad = S(14);
            ghost = Rectangle.Inflate(Bounds, pad, pad).Contains(pt.X, pt.Y);
        }
        hoverGhost = ghost;
        double target = ghost ? 0.05 : 1.0;
        if (Math.Abs(ghostMul - target) > 0.008)
        {
            ghostMul += (target - ghostMul) * 0.42;
            if (Math.Abs(ghostMul - target) <= 0.012) ghostMul = target;
            PushLayeredOnly();
        }
    }

    void TickOled()
    {
        if (IsDisposed || !Visible || !cfg.OvlOled) { SyncOledTimer(); return; }
        bool wantDim = (Environment.TickCount64 - lastChangeMs >= 180_000) && !peeking;
        oledTick = (oledTick + 1) % 16;
        bool shifted = false;
        if (oledTick % 4 == 0)
        {
            int idx = (oledTick / 4) % 4;
            int nx = idx == 1 ? 2 : idx == 3 ? -2 : 0;
            int ny = idx == 1 ? 1 : idx == 2 ? -1 : 0;
            if (nx != oledShiftX || ny != oledShiftY) { oledShiftX = nx; oledShiftY = ny; shifted = true; }
        }
        if (shifted) { oledDim = wantDim; RenderLayered(); }
        else if (wantDim != oledDim) { oledDim = wantDim; PushLayeredOnly(); }
    }

    public bool PickerOpen => picker;
    public bool IsLocked => locked;
    public bool TestMode => testMode;
    public void RefreshLang() { InvalidateGridCache(); lastLayoutKey = null; lastVisKey = null; Relayout(); }

    public void SetScFocused(bool? focused)
    {
        if (scFocused == focused) return;
        scFocused = focused;
        SyncVisibility();
    }

    public void SetTestMode(bool on, bool forceGrid = false)
    {
        testMode = on;
        gridManual = on && forceGrid;
        if (on) { gridStage = 1; gridStageManual = forceGrid; }
        else { gridStageManual = false; }
        ApplyCaptureAffinity();
        lastLayoutKey = null; lastVisKey = null;
        SyncVisibility();
        if (Visible) Relayout();
    }

    bool CalcEscDrag(TelemetryState t) => t != null && t.InGame && t.InMenu && !cfg.OvlAutoHide;

    public void ApplySettings()
    {
        SetLocked(cfg.OvlLocked);
        bool escNow = CalcEscDrag(tel);
        if (escNow != escDrag) { escDrag = escNow; ApplyClickThrough(); }
        ApplyCaptureAffinity();
        SyncVisibility();
        SyncHoverTimer();
        SyncOledTimer();
        InvalidateGridCache();
        lastLayoutKey = null; lastVisKey = null;
        if (Visible) Relayout();
    }

    public void SetLocked(bool on)
    {
        if (locked == on) return;
        locked = on;
        if (on) { picker = false; wasLockedBeforePicker = false; }
        else { hoverGhost = false; ghostMul = 1.0; }
        lastLayoutKey = null;
        ApplyClickThrough();
        SyncVisibility();
        SyncHoverTimer();
        if (Visible) Relayout();
    }

    public void SetPeeking(bool on)
    {
        if (peeking == on) return;
        peeking = on;
        lastChangeMs = Environment.TickCount64;
        oledDim = false;
        lastLayoutKey = null;
        SyncVisibility();
        if (Visible) Relayout();
    }

    public void SetUserVisible(bool on) { userVisible = on; SyncVisibility(); }

    string TelVisKey(TelemetryState t)
    {
        if (t == null) return "null";
        int spK = t.SpeedMs == null ? -1 : (t.SpeedMs.Value >= 3_000_000f ? (int)Math.Round(t.SpeedMs.Value / 2_997_924.58) : (int)Math.Round(t.SpeedMs.Value));
        float? alt = t.AltM ?? t.RadarAltM;
        int altK = alt == null ? int.MinValue : (Math.Abs(alt.Value) >= 1000f ? (int)Math.Round(alt.Value / 100f) : (int)Math.Round(alt.Value));
        int radK = t.RadarAltM == null ? -1 : (int)Math.Round(t.RadarAltM.Value / 50f);
        int etaK = t.QtEta == null ? -1 : (int)Math.Round(t.QtEta.Value);
        long distK = t.QtDistM == null ? -1 : (t.QtDistM.Value >= 1e6 ? (long)Math.Round(t.QtDistM.Value / 1e5) : t.QtDistM.Value >= 1e4 ? (long)Math.Round(t.QtDistM.Value / 1e3) : (long)Math.Round(t.QtDistM.Value / 100.0));
        int spoolK = (int)Math.Round(t.QtSpool * 100f), calibK = (int)Math.Round(t.QtCalib * 100f);
        var c = t.Contract;
        string sf = t.ShieldFaces != null ? string.Join(",", t.ShieldFaces) : "";
        string objs = c?.Objs != null ? string.Join("|", c.Objs) : "";
        var act = data?["active"] as JsonObject;
        int stI = IntVal(act?["step"], 0);
        bool dep = visitTracker.IsDeparted(Str(act?["id"]), stI);
        return $"{t.InGame}|{t.InMenu}|{t.InCombat}|{t.InShip}|{t.Armistice}|{t.Gear}|{dep}|{WantCargoGrid()}|{t.Phase}|{t.InAtmo}|{t.Ship}|{t.Loc}|{t.System}|{t.Landed}|{t.DoorsOpen}|{t.DoorsLocked}|{t.EnginesOn}|{t.ShieldsOn}|{t.WeaponsOn}|{t.Cruise}|{t.Vtol}|{t.ProxWarn}|{t.Hit}|{t.Misl}|{t.MasterMode}|{t.ServerHealth}|{(int)Math.Round(t.ServerFps ?? 0)}|{t.O2Pct}|{t.ExtTemp}|{t.Grav:0.00}|{t.Breathable}|{t.RadRate:0.0}|{t.ShieldPct}|{sf}|{t.BoostPct}|{t.Decoy}/{t.Noise}|{spK}|{altK}|{radK}|{t.H2Pct}|{t.QtPct}|{t.QtState}|{spoolK}|{calibK}|{t.QtDest}|{etaK}|{distK}|{t.SessionProfit}|{c?.Title}|{c?.Giver}|{c?.Obj}|{objs}|{c?.Done}/{c?.Total}|{(c?.EndsMs ?? 0) / 10000}|{cfg.OvlTheme}|{cfg.TelSpeedUnit}|{cfg.OvlZen}|{cfg.OvlShipBar}";
    }

    static string TelIdleKey(TelemetryState t)
    {
        if (t == null) return "null";
        return $"{t.InGame}|{t.InMenu}|{t.InCombat}|{t.Phase}|{t.Ship}|{t.Loc}|{t.Landed}|{t.DoorsOpen}|{t.QtState}|{t.QtDest}|{t.ServerHealth}|{t.Contract?.Id}|{t.Contract?.Done}";
    }

    string CalcLayoutKey()
    {
        var act = data?["active"] as JsonObject;
        var stops = act?["stops"] as JsonArray;
        int sc = stops?.Count ?? 0;
        int stp = sc > 0 ? Math.Clamp(IntVal(act?["step"], 0), 0, sc - 1) : 0;
        bool hasC = tel?.Contract != null && !string.IsNullOrEmpty(tel.Contract.Title);
        bool hasExtraObj = tel?.Contract?.Objs != null && tel.Contract.Objs.Any(o => !string.IsNullOrEmpty(o) && o != tel.Contract.Obj);
        int ores = (data?["pinnedOres"] as JsonArray)?.Count ?? 0;
        bool nearQt = tel?.QtDistM != null && tel.QtDistM.Value <= 20000;
        bool hasShipBar = cfg.OvlShipBar && tel?.InShip == true && (tel.ShieldPct.HasValue || tel.ShieldsOn.HasValue || tel.WeaponsOn.HasValue || !string.IsNullOrEmpty(tel.MasterMode) || tel.Decoy.HasValue || tel.Noise.HasValue || tel.QtPct.HasValue || tel.H2Pct.HasValue);
        bool hasChips = tel != null && ((tel.InShip && (tel.DoorsLocked == false || tel.EnginesOn == true || tel.Cruise == true || tel.Vtol == true || tel.ProxWarn)) || (!tel.InShip && (tel.O2Pct < 85 || tel.ExtTemp < -50 || tel.ExtTemp > 65 || tel.Breathable == false || (tel.Grav.HasValue && (tel.Grav.Value < 0.7f || tel.Grav.Value > 1.3f)) || tel.RadRate > 0.5f)));
        bool hasProf = (tel?.SessionProfit ?? 0) != 0;
        return $"{Phase()}|{picker}|{locked}|{escDrag}|{cfg.OvlZone == "custom"}|{IsZen()}|{WantCargoGrid()}|{gridStage}|{gridStageManual}|{gridCam}|{InEscapeMode()}|{hasShipBar}|{hasChips}|{hasProf}|{nearQt}|{cmRev}|{sc}|{stp}|{visitTracker.IsDeparted(Str(act?["id"]), stp)}|{!string.IsNullOrEmpty(note)}|{hasC}|{hasExtraObj}|{tel?.Contract?.Obj}|{tel?.System}|{tel?.Loc}|{tel?.QtState}|{tel?.QtDest}|{tel?.Landed}|{tel?.DoorsOpen}|{tel?.InAtmo}|{tel?.InShip}|{tel?.H2Pct != null}|{!string.IsNullOrEmpty(tel?.ServerHealth)}|{ores}|{tel != null}";
    }

    public void SetTelemetry(TelemetryState t)
    {
        bool prevEsc = escDrag;
        bool prevHide = ShouldAutoHide();
        tel = t;
        if (t != null && data?["active"] is JsonObject act && act["stops"] is JsonArray stops && stops.Count > 0)
            visitTracker.Update(Str(act["id"]), stops, Math.Clamp(IntVal(act["step"], 0), 0, stops.Count - 1), t);
        bool escNow = CalcEscDrag(t);
        if (escNow != prevEsc)
        {
            escDrag = escNow;
            lastLayoutKey = null;
            ApplyClickThrough();
            SyncHoverTimer();
        }
        string vk = TelVisKey(t);
        string ik = TelIdleKey(t);
        bool nextHide = ShouldAutoHide();
        bool idleChanged = ik != lastIdleKey || prevHide != nextHide || escNow != prevEsc;
        if (vk == lastVisKey && !idleChanged) return;
        lastVisKey = vk;
        if (idleChanged)
        {
            lastIdleKey = ik;
            lastChangeMs = Environment.TickCount64;
            oledDim = false;
        }
        SyncVisibility();
        if (!Visible) return;
        string lk = CalcLayoutKey();
        if (lk == lastLayoutKey && dibBmp != null)
        {
            using var mg = Graphics.FromImage(dibBmp);
            mg.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
            int maxH = Math.Max(S(140), Screen.FromControl(this).WorkingArea.Height - S(48));
            int wantH = Math.Clamp(Draw(mg, false), S(36), maxH);
            if (wantH == Height) { RenderLayered(); return; }
        }
        Relayout();
    }

    public void SetData(JsonNode d, string msg = null)
    {
        string newJson = d?.ToJsonString() ?? "";
        if (newJson == lastDataJson && msg == lastNote) return;
        lastDataJson = newJson;
        lastNote = msg;
        string prevCm = data?["cargoMap"]?.ToJsonString();
        string newCm = d?["cargoMap"]?.ToJsonString();
        if (prevCm != newCm) { cmRev++; InvalidateGridCache(); }
        int prevStep = IntVal(data?["active"]?["step"], 0);
        data = d; note = msg;
        lastChangeMs = Environment.TickCount64;
        oledDim = false;
        var pins = d?["pins"] as JsonArray;
        int maxPins = Math.Min(6, pins?.Count ?? 0);
        if (maxPins > 0 && sel >= maxPins) sel = maxPins - 1;
        else if (maxPins == 0) sel = 0;

        string aid = Str(d?["active"]?["id"]);
        int newStep = IntVal(d?["active"]?["step"], 0);
        if (aid != activeId)
        {
            activeId = aid;
            visitTracker.Reset(aid);
            gridStage = 0; gridStageManual = false;
            InvalidateGridCache();
        }
        else if (newStep < prevStep)
        {
            visitTracker.RewindTo(aid, newStep);
        }
        lastLayoutKey = null;
        if (Visible) Relayout();
    }

    public void TogglePicker()
    {
        if (!picker) { wasLockedBeforePicker = locked; if (locked) SetLocked(false); picker = true; sel = 0; Relayout(); }
        else ClosePicker();
    }
    public void ClosePicker()
    {
        if (!picker) return;
        picker = false;
        bool relock = wasLockedBeforePicker; wasLockedBeforePicker = false;
        if (relock) SetLocked(true); else Relayout();
    }
    public void MoveSel(int d)
    {
        var n = Math.Min(6, (data?["pins"] as JsonArray)?.Count ?? 0); if (n == 0) return;
        sel = (sel + d + n) % n; Relayout();
    }
    public string SelectedId() => Str((data?["pins"] as JsonArray)?.ElementAtOrDefault(sel)?["id"], null);

    void Relayout(bool allowHidden = false)
    {
        if (IsDisposed || (!Visible && !allowHidden)) return;
        var ph = Phase();
        int wantW = S(IsZen() ? WZen : ((ph is "mining" or "salvage") && !picker && !WantCargoGrid()) ? WCompact : WCard);
        bool szChg = false;
        if (Width != wantW) { Width = wantW; szChg = true; }
        EnsureDib(wantW, Math.Max(Height, S(64)));
        if (dibBmp != null)
        {
            using var g = Graphics.FromImage(dibBmp);
            g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
            int h = Draw(g, false);
            int maxH = Math.Max(S(140), Screen.FromControl(this).WorkingArea.Height - S(48));
            h = Math.Clamp(h, S(34), maxH);
            if (Height != h) { Height = h; szChg = true; }
        }
        lastLayoutKey = CalcLayoutKey();
        if (szChg) Resized2?.Invoke();
        RenderLayered(allowHidden);
    }

    static readonly NumberFormatInfo Nf = new() { NumberGroupSeparator = "'", NumberDecimalSeparator = "." };
    static string Num(double v) => Math.Round(v).ToString("#,0", Nf);
    static string Big(double v)
    {
        double av = Math.Abs(v);
        string sgn = v < 0 ? "-" : "";
        if (av >= 1e6) return sgn + (av / 1e6).ToString("0.00", Nf) + " M";
        if (av >= 1e4) return sgn + Math.Round(av / 1e3).ToString("0", Nf) + " k";
        return sgn + Num(av);
    }
    static string FmtEta(float sec) { int s = Math.Max(0, (int)Math.Round(sec)); int m = s / 60, r = s % 60; return m > 0 ? $"{m}:{r:00}" : $"{r}s"; }
    static string FmtDist(double m)
    {
        double v = Math.Max(0, m);
        if (v >= 1e9) return (v / 1e9).ToString("0.0", CultureInfo.InvariantCulture) + " Gm";
        if (v >= 1e6) return (v / 1e6).ToString("0.0", CultureInfo.InvariantCulture) + " Mm";
        if (v >= 1e5) return Math.Round(v / 1e3).ToString("0", CultureInfo.InvariantCulture) + " km";
        if (v >= 1e3) return (v / 1e3).ToString("0.0", CultureInfo.InvariantCulture) + " km";
        return Math.Round(v).ToString("0", CultureInfo.InvariantCulture) + " m";
    }
    static string FmtAlt(float m) => Math.Abs(m) >= 1000f ? (m / 1000f).ToString("0.0", CultureInfo.InvariantCulture) + " km" : Math.Round(m).ToString("0", CultureInfo.InvariantCulture) + " m";
    static string FmtSpeed(float ms, string unit)
    {
        float v = Math.Max(0f, ms);
        if (v >= 3_000_000f) return (v / 299_792_458.0).ToString("0.00", CultureInfo.InvariantCulture) + " c";
        return unit == "ms" ? Math.Round(v).ToString("0", CultureInfo.InvariantCulture) + " m/s" : Num(v * 3.6f) + " km/h";
    }
    static string FmtCd(long? endsMs)
    {
        if (!endsMs.HasValue || endsMs.Value <= 0) return "";
        long rem = (endsMs.Value - DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()) / 1000;
        if (rem < -300) return "";
        if (rem <= 0) return "0:00";
        long h = rem / 3600, m = (rem % 3600) / 60, s = rem % 60;
        return h > 0 ? $"{h}h {m:00}m" : $"{m}:{s:00}";
    }

    static string Str(JsonNode n, string fb = "") { try { return n?.GetValue<string>() ?? fb; } catch { return fb; } }
    static int IntVal(JsonNode n, int fb = 0) { try { return n == null ? fb : n.GetValue<int>(); } catch { return fb; } }
    static double Dbl(JsonNode n) { try { return n == null ? 0 : n.GetValue<double>(); } catch { return 0; } }
    static Color ParseHex(string hex, Color fb) { try { return !string.IsNullOrEmpty(hex) ? ColorTranslator.FromHtml(hex) : fb; } catch { return fb; } }

    static List<(bool sell, string item, int qty, double price, string bx)> Moves(JsonNode s)
    {
        var l = new List<(bool, string, int, double, string)>();
        foreach (var m in s?["sell"] as JsonArray ?? new JsonArray()) l.Add((true, Str(m?["item"], "?"), IntVal(m?["qty"]), Dbl(m?["price"]), Str(m?["bx"])));
        foreach (var m in s?["buy"] as JsonArray ?? new JsonArray()) l.Add((false, Str(m?["item"], "?"), IntVal(m?["qty"]), Dbl(m?["price"]), Str(m?["bx"])));
        return l;
    }

    int Draw(Graphics g, bool draw)
    {
        EnsureFonts();
        var pal = cfg.OvlTheme == "light" ? LightPal : DarkPal;
        if (draw) hits.Clear();
        int pad = S(14), x = pad, w = Math.Max(S(160), Width - 2 * pad), y = S(12);
        int bgA = Math.Clamp((int)Math.Round(TargetBgAlpha() * 255.0), 76, 250);

        Color Fill(Color c, int? a = null) => Color.FromArgb(a ?? bgA, c.R, c.G, c.B);
        Color Crisp(Color c) => Color.FromArgb(252, c.R, c.G, c.B);

        void Txt(string s, Font f, Color c, int tx, int ty, int tw, int th = 20, StringFormat sf = null)
        {
            if (!draw || tw <= 0) return;
            using var b = new SolidBrush(Crisp(c));
            g.DrawString(s ?? "", f, b, new RectangleF(tx, ty, tw, S(th)), sf ?? SfLeft);
        }
        int TW(string s, Font f) => (int)Math.Ceiling(g.MeasureString(s ?? "", f, 2000, StringFormat.GenericTypographic).Width);
        void Box(Rectangle r, Color fill, Color line, float rad)
        {
            if (!draw || r.Width < 2 || r.Height < 2) return;
            using var path = Ui.Round(new RectangleF(r.X + 0.5f, r.Y + 0.5f, r.Width - 1, r.Height - 1), rad);
            using (var b = new SolidBrush(Fill(fill))) g.FillPath(b, path);
            using var p = new Pen(Crisp(line), 1f); g.DrawPath(p, path);
        }
        int Pill(int tx, int ty, string label, Color bg, Color bd, Color fg, int h = 20)
        {
            int pw = TW(label, f11b) + S(14);
            var r = new Rectangle(tx, ty, pw, S(h));
            Box(r, bg, bd, S(6));
            Txt(label, f11b, fg, r.X, r.Y, r.Width, h, SfCenter);
            return pw;
        }
        void Bar(int tx, int ty, int bw, float frac, Color fillCol)
        {
            if (!draw || bw <= S(4)) return;
            frac = Math.Clamp(frac, 0f, 1f);
            using var tr = Ui.Round(new RectangleF(tx, ty, bw, S(4)), S(2));
            using (var tb = new SolidBrush(Fill(pal.Track, Math.Min(255, bgA + 20)))) g.FillPath(tb, tr);
            int fw = (int)Math.Round(bw * frac);
            if (fw >= S(2))
            {
                using var fp = Ui.Round(new RectangleF(tx, ty, fw, S(4)), S(2));
                using var fb = new SolidBrush(Crisp(fillCol)); g.FillPath(fb, fp);
            }
        }
        void Btn(Rectangle r, string label, bool active, string cmd, string cid = null)
        {
            Box(r, active ? pal.AccentBg : pal.Card2, active ? pal.AccentBd : pal.Line2, S(8));
            Txt(label ?? "", f12b, active ? pal.Accent : pal.Text, r.X, r.Y, r.Width, (int)Math.Round(r.Height / k), SfCenter);
            if (draw) hits.Add((r, cmd, cid));
        }
        int LockPill(int ty)
        {
            string lbl = T("ov_lock_btn");
            int pw = TW(lbl, f11b) + S(14);
            var r = new Rectangle(x + w - pw, ty, pw, S(20));
            Box(r, pal.Card2, pal.Line2, S(6));
            Txt(lbl, f11b, pal.Text, r.X, r.Y, r.Width, 20, SfCenter);
            if (draw) hits.Add((r, "lock", null));
            return pw;
        }

        // True 12 px rounded layered shell (2.5 px inset when OLED pixel-shift is active)
        if (draw)
        {
            float ins = cfg.OvlOled ? 2.5f : 0.5f;
            using var shell = Ui.Round(new RectangleF(ins, ins, Width - ins * 2f, Height - ins * 2f), S(12));
            using (var sb = new SolidBrush(Fill(pal.Bg))) g.FillPath(sb, shell);
            using var sp = new Pen(Crisp(pal.Line2), 1f); g.DrawPath(sp, shell);
        }

        string ph = Phase();
        string unit = cfg.TelSpeedUnit == "ms" ? "ms" : "kmh";
        var act = data?["active"] as JsonObject;
        var stops = act?["stops"] as JsonArray;
        int step = stops != null && stops.Count > 0 ? Math.Clamp(IntVal(act?["step"], 0), 0, stops.Count - 1) : 0;

        // ---- 1-Line Zen HUD (~36 px)
        if (IsZen())
        {
            var (czD, czL, czA) = FlightNav.ParseContractNav(tel?.Contract);
            int zIdx = stops != null && stops.Count > 0 ? PickNavIdx(stops, step, tel, ph) : 0;
            var zStop = stops != null && stops.Count > 0 ? stops[zIdx] : null;
            var zNav = tel != null ? FlightNav.BuildNavPlan(tel, zStop, czD, czL, czA) : null;
            var segs = new List<string>();
            string destSeen = "";
            if (ph == "qt" && tel != null)
            {
                segs.Add(tel.QtEta != null ? $"QT {FmtEta(tel.QtEta.Value)}" : "QT");
                if (tel.QtDistM > 0) segs.Add(FmtDist(tel.QtDistM.Value));
                if (!string.IsNullOrEmpty(tel.QtDest)) { segs.Add(tel.QtDest); destSeen = tel.QtDest.Trim().ToLowerInvariant(); }
            }
            else if (zNav != null && zNav.CrossSys)
            {
                segs.Add($"→ {zNav.NextWp}");
                if (zNav.ShowDist > 0) segs.Add(FmtDist(zNav.ShowDist.Value));
                destSeen = zNav.NextWp.ToLowerInvariant();
            }
            else if (tel?.SpeedMs != null)
            {
                segs.Add(FmtSpeed(tel.SpeedMs.Value, unit));
                if (zNav?.ShowDist > 0) segs.Add(FmtDist(zNav.ShowDist.Value));
            }
            if (stops != null && stops.Count > 0)
            {
                string stNm = Str(stops[zIdx]?["name"]).Trim();
                if (!string.IsNullOrEmpty(stNm) && !stNm.Equals(destSeen, StringComparison.OrdinalIgnoreCase))
                    segs.Add(stNm);
            }
            double pr = Dbl(act?["profit"]);
            if (pr > 0) segs.Add($"+{Big(pr)}");
            if (tel?.ServerHealth == "red") segs.Add(T("ov_srv_bad", Math.Round(tel.ServerFps ?? 0)));
            Txt(segs.Count > 0 ? string.Join("  ·  ", segs.Where(s => !string.IsNullOrEmpty(s))) : T("ov_active"), f12b, pal.Text, S(12), S(7), Width - S(24), 22);
            return S(36);
        }

        // ---- Pyro/Nyx Escape Strip (ONLY on actual hit or missile alert!)
        if (InEscapeMode() && !picker)
        {
            int pw = Pill(x, y, T("ov_esc_head"), pal.BadBg, pal.BadBd, pal.Bad);
            string tag = tel.Misl ? "MISSILE!" : tel.Hit ? "HIT!" : (string.IsNullOrEmpty(tel.MasterMode) ? "SCM" : tel.MasterMode);
            Txt(tag, f12b, pal.Bad, x + pw + S(8), y, Math.Max(0, w - pw - S(8)), 20, SfRight);
            y += S(28);
            int spFb = tel.ShieldPct ?? 100;
            var flbls = new[] { "F", "R", "B", "L" };
            int cw = (w - S(18)) / 4;
            for (int i = 0; i < 4; i++)
            {
                int fv = (tel.ShieldFaces != null && i < tel.ShieldFaces.Length) ? tel.ShieldFaces[i] : (tel.ShieldPct.HasValue ? tel.ShieldPct.Value : spFb);
                var fc = fv < 25 ? pal.Bad : fv < 60 ? pal.Accent : pal.Good;
                var fr = new Rectangle(x + i * (cw + S(6)), y, cw, S(34));
                Box(fr, pal.Card, fv < 25 ? pal.BadBd : pal.Line, S(8));
                Txt($"{flbls[i]} {fv}%", f12b, fc, fr.X, fr.Y, fr.Width, 34, SfCenter);
            }
            y += S(42);
            var meta = new List<string>();
            if (tel.BoostPct != null) meta.Add($"Boost {tel.BoostPct}%");
            if (tel.Decoy != null || tel.Noise != null) meta.Add($"Decoy {tel.Decoy?.ToString() ?? "-"} · Noise {tel.Noise?.ToString() ?? "-"}");
            if (tel.SpeedMs != null) meta.Add(FmtSpeed(tel.SpeedMs.Value, unit));
            Txt(meta.Count > 0 ? string.Join("  ·  ", meta) : "SCM", f12, pal.Muted, x, y, w, 18);
            return y + S(26);
        }

        // ---- Mining / Salvage compact strip + Pinned SC 5.0 Blueprint Ores
        if ((ph is "mining" or "salvage") && !picker && !WantCargoGrid())
        {
            int pw = Pill(x, y, T(ph == "mining" ? "ov_mining" : "ov_salvage"), pal.Card2, pal.Line2, pal.Text);
            string locS = !string.IsNullOrEmpty(tel?.Loc) ? tel.Loc : (tel?.System ?? "");
            bool effLckM = EffLocked();
            int rw = effLckM ? (TW(T("ov_locked_short"), f11) + S(12)) : LockPill(y) + S(8);
            if (!string.IsNullOrEmpty(locS)) Txt(locS, f12b, pal.Text, x + pw + S(8), y, Math.Max(S(20), w - pw - rw - S(8)));
            if (effLckM) Txt(T("ov_locked_short"), f11, pal.Dim, x, y, w, 20, SfRight);
            y += S(28);
            var parts = new List<string>();
            if (tel?.SpeedMs != null) parts.Add(FmtSpeed(tel.SpeedMs.Value, unit));
            if (tel?.H2Pct != null) parts.Add($"H2 {tel.H2Pct}%");
            if (tel?.SessionProfit != null && tel.SessionProfit != 0) parts.Add((tel.SessionProfit > 0 ? "+" : "") + Big(tel.SessionProfit.Value) + " aUEC");
            Txt(parts.Count > 0 ? string.Join("  ·  ", parts) : T("ov_mining_hint"), f12, pal.Muted, x, y, w, 18);
            y += S(22);
            if (data?["pinnedOres"] is JsonArray ores && ores.Count > 0)
            {
                var oreTxt = string.Join(" · ", ores.Take(4).Select(o => { var n = Str(o?["n"]); var s = Dbl(o?["s"]); return s > 0 ? $"{n} {s:0.#}" : n; }));
                Txt("★ " + oreTxt, f11b, pal.Info, x, y, w, 18);
                y += S(20);
            }
            return y + S(8);
        }

        // ---- Shared Header for Ground, Atmo, Orbit, Quantum, Picker (NEVER hides routes in normal flight!)
        var cLive = tel?.Contract;
        var (cDest, cLeaf, cAct) = FlightNav.ParseContractNav(cLive);
        int nxtStopIdx = stops != null && stops.Count > 0 ? PickNavIdx(stops, step, tel, ph) : 0;
        var navStop = stops != null && stops.Count > 0 ? stops[nxtStopIdx] : null;
        var afterStop = stops != null && nxtStopIdx + 1 < stops.Count ? stops[nxtStopIdx + 1] : null;
        var nav = tel != null ? FlightNav.BuildNavPlan(tel, navStop, cDest, cLeaf, cAct, afterStop) : null;
        if (nav != null)
        {
            nav.TargetIdx = nxtStopIdx;
            nav.Progress = draw ? FlightNav.UpdateLegProgress(legTrack, nav, tel) : legTrack.MaxProg;
        }

        bool hasStops = stops != null && stops.Count > 0;
        string head = picker ? T("ov_pins")
            : ph == "qt" ? T("ov_qt_head")
            : ph is "orbit" or "atmo" ? (nav != null && (nav.CrossSys || !string.IsNullOrEmpty(nav.DstName) || !string.IsNullOrEmpty(nav.NextWp)) ? T("ov_nav_head") : T("ov_orbit_live"))
            : (hasStops ? T("ov_active") : (cLive != null && !string.IsNullOrEmpty(cLive.Title) ? T("ov_contract_head") : T("ov_active")));

        bool effLocked = EffLocked();
        if (effLocked)
        {
            int srvW = 0;
            string sh = tel?.ServerHealth ?? "";
            bool srvWarn = sh is "red" or "amber" && tel?.ServerFps != null;
            if (srvWarn || (!string.IsNullOrEmpty(sh) && tel?.ServerFps != null && !(nav?.CrossSys == true)))
            {
                string slbl = T(sh == "red" ? "ov_srv_bad" : sh == "amber" ? "ov_srv_warn" : "ov_srv_ok", Math.Round(tel.ServerFps.Value));
                var sfg = sh == "red" ? pal.Bad : sh == "amber" ? pal.Accent : pal.Good;
                int spw = TW(slbl, f11b) + S(14);
                Pill(x + w - spw, y, slbl, pal.Card2, pal.Line2, sfg);
                srvW = spw + S(8);
            }
            else if (nav != null && !string.IsNullOrEmpty(nav.CurSys))
            {
                string sysLbl = nav.CrossSys ? $"{nav.CurSys} → {nav.DstSys}" : nav.CurSys;
                int spw = TW(sysLbl, f11b) + S(14);
                Pill(x + w - spw, y, sysLbl, pal.Card2, pal.Line2, nav.CrossSys ? pal.Accent : pal.Muted);
                srvW = spw + S(8);
            }
            Txt(head, f13b, pal.Text, x, y, Math.Max(S(60), w - srvW));
        }
        else if (escDrag && locked)
        {
            string dlbl = T("ov_esc_drag");
            int dpw = TW(dlbl, f11b) + S(14);
            Pill(x + w - dpw, y, dlbl, pal.Card2, pal.Line2, pal.Accent);
            int rwEsc = dpw + S(8);
            if (cfg.OvlZone == "custom")
            {
                string rlbl = T("ov_pos_reset");
                int rpw = TW(rlbl, f11b) + S(14);
                var rr = new Rectangle(x + w - dpw - rpw - S(6), y, rpw, S(20));
                Box(rr, pal.Card2, pal.Line2, S(6));
                Txt(rlbl, f11b, pal.Text, rr.X, rr.Y, rr.Width, 20, SfCenter);
                if (draw) hits.Add((rr, "reset_pos", null));
                rwEsc += rpw + S(6);
            }
            Txt(head, f13b, pal.Text, x, y, Math.Max(S(40), w - rwEsc));
        }
        else
        {
            int lpw = LockPill(y);
            int rightUsed = lpw;
            bool hasCm = data?["cargoMap"] is JsonObject cmObj && cmObj["bays"] is JsonArray cmBays && cmBays.Count > 0;
            if (hasCm && !picker)
            {
                string glbl = T("ov_grid_btn3");
                int bw = TW(glbl, f11b) + S(14);
                rightUsed += bw + S(6);
                var gr = new Rectangle(x + w - rightUsed, y, bw, S(20));
                Box(gr, pal.Card2, pal.Line2, S(6));
                Txt(glbl, f11b, gridManual ? pal.Accent : pal.Text, gr.X, gr.Y, gr.Width, 20, SfCenter);
                if (draw) hits.Add((gr, "grid_toggle", null));
            }
            if (cfg.OvlZone == "custom")
            {
                string rlbl = T("ov_pos_reset");
                int rpw = TW(rlbl, f11b) + S(14);
                rightUsed += rpw + S(6);
                var rr = new Rectangle(x + w - rightUsed, y, rpw, S(20));
                Box(rr, pal.Card2, pal.Line2, S(6));
                Txt(rlbl, f11b, pal.Text, rr.X, rr.Y, rr.Width, 20, SfCenter);
                if (draw) hits.Add((rr, "reset_pos", null));
            }
            Txt(head, f13b, pal.Text, x, y, Math.Max(S(40), w - rightUsed - S(10)));
        }
        y += S(28);

        if (!string.IsNullOrEmpty(note)) { Txt(note, f12, pal.Muted, x, y, w, 18); y += S(22); }

        // ---- Pre-Flight / Piracy Safety Chips & Moon Environment on Foot
        if (tel != null && !picker)
        {
            var chips = new List<(string lbl, Color fg)>();
            if (tel.InShip)
            {
                if (tel.DoorsLocked == false && !tel.Armistice) chips.Add((T("ov_unlocked"), pal.Bad));
                if (tel.Landed == true && tel.EnginesOn == true) chips.Add((T("ov_eng_on"), pal.Accent));
                if (tel.Cruise == true && (tel.RadarAltM ?? 9999f) < 1500f) chips.Add((T("ov_cruise"), pal.Accent));
                if (tel.Vtol == true) chips.Add((T("ov_vtol"), pal.Info));
                if (tel.ProxWarn) chips.Add((T("ov_prox"), pal.Bad));
            }
            else
            {
                if (tel.O2Pct.HasValue && tel.O2Pct < 85) chips.Add(($"O2 {tel.O2Pct}%", tel.O2Pct < 35 ? pal.Bad : pal.Text));
                if (tel.ExtTemp.HasValue && tel.ExtTemp > -265 && Math.Abs(tel.ExtTemp.Value) > 55) chips.Add(($"{tel.ExtTemp} °C", pal.Accent));
                if (tel.Grav.HasValue && tel.Grav.Value > 0.05f && (tel.Grav.Value < 0.75f || tel.Grav.Value > 1.25f)) chips.Add(($"{tel.Grav.Value:0.00}G", pal.Muted));
                if (tel.Breathable == false) chips.Add(("NO O2", pal.Accent));
                if ((tel.RadRate ?? 0f) > 0.5f) chips.Add(($"RAD {tel.RadRate.Value:0.0}", pal.Bad));
            }
            if (chips.Count > 0)
            {
                int cx = x;
                foreach (var (lbl, cfgC) in chips.Take(4))
                {
                    int cwP = TW(lbl, f11b) + S(14);
                    if (cx + cwP > x + w) break;
                    Pill(cx, y, lbl, pal.Card2, pal.Line2, cfgC);
                    cx += cwP + S(5);
                }
                y += S(26);
            }
        }

        // ---- Auto 3D SCU Cargo Grid Load Plan (only at non-Auto-Load manual outposts or manual toggle!)
        if (WantCargoGrid() && !picker)
        {
            y = DrawCargoGridBlock(g, draw, pal, data["cargoMap"] as JsonObject, x, y, w, Box, Txt, TW);
            return y + S(10);
        }

        // ---- In-Ship Status Bar ABOVE route (SHD · WPN/MOD · QT · H2)
        bool shipBarShown = false;
        if (tel?.InShip == true && cfg.OvlShipBar && !picker)
        {
            var sbCells = new List<(string lbl, string val, Color col, float? pct)>();
            if (tel.ShieldPct.HasValue || tel.ShieldsOn.HasValue)
            {
                string shdS = tel.ShieldsOn == false ? T("ov_off_s") : (tel.ShieldPct.HasValue ? $"{tel.ShieldPct}%" : T("ov_on_s"));
                Color shdC = tel.ShieldsOn == false ? pal.Dim : (tel.ShieldPct < 30 ? pal.Bad : tel.ShieldPct < 65 ? pal.Accent : pal.Good);
                sbCells.Add(("SHD", shdS, shdC, tel.ShieldPct.HasValue ? tel.ShieldPct.Value / 100f : null));
            }
            if (tel.WeaponsOn.HasValue)
            {
                bool wOn = tel.WeaponsOn.Value;
                sbCells.Add(("WPN", wOn ? (!string.IsNullOrEmpty(tel.MasterMode) ? tel.MasterMode : T("ov_on_s")) : T("ov_off_s"), wOn ? pal.Accent : pal.Dim, null));
            }
            else if (!string.IsNullOrEmpty(tel.MasterMode))
                sbCells.Add(("MOD", tel.MasterMode, tel.MasterMode == "SCM" ? pal.Accent : pal.Text, null));
            else if (tel.Decoy.HasValue || tel.Noise.HasValue)
                sbCells.Add(("CM", $"{tel.Decoy ?? 0}/{tel.Noise ?? 0}", pal.Text, null));

            if (tel.QtPct.HasValue)
                sbCells.Add(("QT", $"{tel.QtPct}%", tel.QtPct < 18 ? pal.Bad : pal.Accent, tel.QtPct.Value / 100f));
            if (tel.H2Pct.HasValue)
                sbCells.Add(("H2", $"{tel.H2Pct}%", tel.H2Pct < 20 ? pal.Bad : pal.Info, tel.H2Pct.Value / 100f));

            if (sbCells.Count > 0)
            {
                int sbH = S(32), gapC = S(6);
                float cwS = (w - gapC * (sbCells.Count - 1)) / (float)sbCells.Count;
                for (int ci = 0; ci < sbCells.Count; ci++)
                {
                    var (clbl, cval, ccol, cpct) = sbCells[ci];
                    int cxS = (int)Math.Round(x + ci * (cwS + gapC));
                    var crS = new Rectangle(cxS, y, (int)Math.Round(cwS), sbH);
                    Box(crS, pal.Card, pal.Line, S(8));
                    Txt(clbl, f11, pal.Dim, crS.X + S(8), crS.Y + S(4), S(32), 16);
                    Txt(cval, f11b, ccol, crS.X + S(36), crS.Y + S(4), Math.Max(S(16), crS.Width - S(44)), 16, SfRight);
                    if (cpct.HasValue && draw)
                    {
                        int bxT = crS.X + S(8), byT = crS.Y + S(24), bwT = crS.Width - S(16);
                        using var tr = Ui.Round(new RectangleF(bxT, byT, bwT, S(3)), S(1.5f));
                        using (var tb = new SolidBrush(Fill(pal.Track, Math.Min(255, bgA + 20)))) g.FillPath(tb, tr);
                        int fw = Math.Max(S(3), (int)Math.Round(bwT * Math.Clamp(cpct.Value, 0f, 1f)));
                        using var fp = Ui.Round(new RectangleF(bxT, byT, fw, S(3)), S(1.5f));
                        using var fb = new SolidBrush(Crisp(ccol)); g.FillPath(fb, fp);
                    }
                }
                y += sbH + S(8);
                shipBarShown = true;
            }
        }

        // ---- Picker (only when unlocked)
        if (picker)
        {
            var pins = data?["pins"] as JsonArray;
            if (pins == null || pins.Count == 0) { Txt(T("ov_nopins"), f12, pal.Muted, x, y, w, 20); y += S(28); }
            else
            {
                for (int i = 0; i < Math.Min(6, pins.Count); i++)
                {
                    var pn = pins[i];
                    string pid = Str(pn?["id"]);
                    string pt = Str(pn?["title"], "?").Replace("➜", "›").Replace("→", "›");
                    double pr = Dbl(pn?["profit"]);
                    string sh = Str(pn?["ship"]);
                    int sc = (pn?["stops"] as JsonArray)?.Count ?? 0;
                    var r = new Rectangle(x, y, w, S(50));
                    Box(r, pal.Card, i == sel ? pal.Accent : pal.Line, S(10));
                    Txt(pt, f12b, pal.Text, x + S(12), y + S(6), w - S(24), 18);
                    Txt($"{sh} · {T("ov_nstops", sc)}" + (pr > 0 ? $" · +{Big(pr)} aUEC" : ""), f11, pal.Muted, x + S(12), y + S(26), w - S(24), 18);
                    if (draw) hits.Add((r, "pick", pid));
                    y += S(58);
                }
            }
            Btn(new Rectangle(x, y, w, S(32)), T("ov_back"), false, "picker");
            return y + S(44);
        }

        // ---- 2-Step Live Progress Timeline (Standort Node 0 + moving green live dot -> Step 1 -> Step 2)
        string locCur = (tel?.Loc ?? "").Trim();
        string routeDest = stops != null && stops.Count > 0 ? Str(stops[nxtStopIdx]?["name"]).Trim() : "";
        string qtDest = (tel?.QtDest ?? "").Trim();
        string navLeaf = !string.IsNullOrEmpty(nav?.DstName) ? nav.DstName : !string.IsNullOrEmpty(qtDest) ? qtDest : !string.IsNullOrEmpty(routeDest) ? routeDest : cLeaf;
        double? distM = nav != null ? nav.ShowDist : tel?.QtDistM;
        bool atDest = nav?.AtFinal ?? (!string.IsNullOrEmpty(navLeaf) && TelemetryClient.NormLocMatch(locCur, navLeaf));
        bool nearDest = nav?.NearFinal ?? atDest;

        if (tel != null && nav != null && (ph is "atmo" or "orbit" or "qt" || (ph == "ground" && (nav.CrossSys || !string.IsNullOrEmpty(nav.Step1) || !string.IsNullOrEmpty(nav.Step2)))))
        {
            bool isQt = ph == "qt";
            bool isFlying = ph is "atmo" or "orbit" or "qt";
            bool hasCmAvail = data?["cargoMap"] is JsonObject cmA && cmA["bays"] is JsonArray bA && bA.Count > 0;
            string curNodeS = (!string.IsNullOrEmpty(nav.CurNode) ? nav.CurNode : !string.IsNullOrEmpty(locCur) ? locCur : !string.IsNullOrEmpty(nav.CurSys) ? nav.CurSys : !string.IsNullOrEmpty(tel.Ship) ? tel.Ship : "Star Citizen").Trim();
            string step1S = (nav.Step1 ?? "").Trim();
            string step2S = (nav.Step2 ?? "").Trim();
            if (isFlying && nearDest && hasCmAvail && string.IsNullOrEmpty(step2S)) step2S = T("ov_act_grid_hint");
            string tipLine = isFlying ? nav.Tip : "";
            double prog = (!string.IsNullOrEmpty(step1S) && !atDest) ? nav.Progress : 0.0;
            bool inTransit = !string.IsNullOrEmpty(step1S) && !atDest && prog > 0.06;

            string curMetaS = (!atDest && !string.IsNullOrEmpty(nav.CurSys) && !curNodeS.Contains(nav.CurSys, StringComparison.OrdinalIgnoreCase)) ? nav.CurSys : "";
            var transitParts = new List<string>();
            if (inTransit || isQt || isFlying)
            {
                if (isQt)
                {
                    if (tel.QtState == "aligning") transitParts.Add($"Spooling {Math.Round(tel.QtSpool * 100)}%");
                    if (distM > 0) transitParts.Add(FmtDist(distM.Value));
                }
                else if (isFlying)
                {
                    if (tel.SpeedMs > 1f) transitParts.Add(FmtSpeed(tel.SpeedMs.Value, unit));
                    if (!distM.HasValue && (tel.AltM.HasValue || tel.RadarAltM.HasValue))
                    {
                        float av = (tel.RadarAltM.HasValue && tel.RadarAltM.Value < 2500f) ? tel.RadarAltM.Value : (tel.AltM ?? tel.RadarAltM.Value);
                        if (av < 35000f) transitParts.Add(T("ov_alt_short", FmtAlt(av)));
                    }
                }
                if (isFlying && !shipBarShown && tel.QtPct.HasValue) transitParts.Add($"QT {tel.QtPct}%");
            }
            string transitS = string.Join(" · ", transitParts);

            int gap01 = !string.IsNullOrEmpty(step1S) ? S(26) : 0;
            int y0 = y + S(9);
            int y1 = y0 + S(20) + gap01;
            int y2 = y1 + S(30);
            int curBottom = y0 + S(20);
            if (!string.IsNullOrEmpty(step1S)) curBottom = y1 + S(20);
            if (!string.IsNullOrEmpty(step2S)) curBottom = y2 + S(20);
            int rowTipH = !string.IsNullOrEmpty(tipLine) ? S(20) : 0;
            int rowBarH = isQt ? S(12) : 0;
            int cardH = (curBottom - y) + rowTipH + rowBarH + S(10);
            Box(new Rectangle(x, y, w, cardH), pal.Card, pal.Line2, S(10));

            float txDot = x + S(16);
            int sX = x + S(30);
            float y0c = y0 + S(10), y1c = y1 + S(10), y2c = y2 + S(10);

            if (draw)
            {
                using var dashDim = new Pen(Color.FromArgb(155, pal.Dim), 1.6f * k) { DashPattern = new[] { 3.5f, 3.0f }, StartCap = LineCap.Flat, EndCap = LineCap.Flat };
                using var dashOk = new Pen(Crisp(pal.Good), 1.7f * k) { DashPattern = new[] { 3.5f, 2.5f }, StartCap = LineCap.Flat, EndCap = LineCap.Flat };
                using var bCard = new SolidBrush(Fill(pal.Card));
                using var bGoodHalo = new SolidBrush(Color.FromArgb(52, pal.Good));
                using var bGood = new SolidBrush(Crisp(pal.Good));

                if (!string.IsNullOrEmpty(step1S))
                {
                    if (inTransit)
                    {
                        float normP = (float)Math.Clamp((prog - 0.06) / 0.88, 0.0, 1.0);
                        float yDot = y0c + S(12) + (y1c - y0c - S(24)) * normP;
                        if (yDot - S(6) > y0c + S(5)) g.DrawLine(dashOk, txDot, y0c + S(5), txDot, yDot - S(6));
                        if (y1c - S(6) > yDot + S(6)) g.DrawLine(dashDim, txDot, yDot + S(6), txDot, y1c - S(6));
                        using var pAnc = new Pen(Color.FromArgb(140, pal.Good), 1.4f * k);
                        float rA = 3f * k;
                        g.FillEllipse(bCard, txDot - rA, y0c - rA, rA * 2, rA * 2);
                        g.DrawEllipse(pAnc, txDot - rA, y0c - rA, rA * 2, rA * 2);
                        float rH = 6.6f * k, rD = 4.1f * k;
                        g.FillEllipse(bGoodHalo, txDot - rH, yDot - rH, rH * 2, rH * 2);
                        g.FillEllipse(bGood, txDot - rD, yDot - rD, rD * 2, rD * 2);
                    }
                    else
                    {
                        g.DrawLine(dashDim, txDot, y0c + S(6.5f), txDot, y1c - S(6));
                        float rH = 6.6f * k, rD = 4.1f * k;
                        g.FillEllipse(bGoodHalo, txDot - rH, y0c - rH, rH * 2, rH * 2);
                        g.FillEllipse(bGood, txDot - rD, y0c - rD, rD * 2, rD * 2);
                    }
                    if (!string.IsNullOrEmpty(step2S)) g.DrawLine(dashDim, txDot, y1c + S(6), txDot, y2c - S(5));

                    // Node 1 hollow diamond (Amber/Green, NEVER white dot)
                    float dr = 4.3f * k;
                    var dia = new PointF[] { new(txDot, y1c - dr), new(txDot + dr, y1c), new(txDot, y1c + dr), new(txDot - dr, y1c) };
                    using var pM1 = new Pen(Crisp(nearDest ? pal.Good : pal.Accent), 1.6f * k);
                    g.FillPolygon(bCard, dia);
                    g.DrawPolygon(pM1, dia);
                }
                else
                {
                    float rH = 6.6f * k, rD = 4.1f * k;
                    g.FillEllipse(bGoodHalo, txDot - rH, y0c - rH, rH * 2, rH * 2);
                    g.FillEllipse(bGood, txDot - rD, y0c - rD, rD * 2, rD * 2);
                }

                if (!string.IsNullOrEmpty(step2S))
                {
                    float r2 = 3.1f * k;
                    using var pM2 = new Pen(Crisp(pal.Dim), 1.4f * k);
                    g.FillEllipse(bCard, txDot - r2, y2c - r2, r2 * 2, r2 * 2);
                    g.DrawEllipse(pM2, txDot - r2, y2c - r2, r2 * 2, r2 * 2);
                }
            }

            // Row 0: Current location
            int r0W = 0;
            if (atDest)
            {
                string htS = T("ov_nav_here_tag");
                int hw = TW(htS, f11b) + S(14);
                Pill(x + w - S(10) - hw, y0, htS, pal.Card2, pal.Line2, pal.Good);
                r0W = hw + S(8);
            }
            else if (!string.IsNullOrEmpty(curMetaS))
            {
                r0W = TW(curMetaS, f11) + S(10);
                Txt(curMetaS, f11, pal.Dim, x + S(10), y0, w - S(20), 20, SfRight);
            }
            Txt(curNodeS, inTransit ? f12b : f13b, inTransit ? pal.Muted : pal.Text, sX, y0, Math.Max(S(40), w - (sX - x) - r0W - S(10)));

            // Transit subline next to dashed segment
            if (!string.IsNullOrEmpty(step1S) && !string.IsNullOrEmpty(transitS))
                Txt(transitS, f11, inTransit ? pal.Good : pal.Dim, sX, y0 + S(23), w - (sX - x) - S(10), 18);

            // Row 1: Next waypoint (NO "jetzt"!)
            if (!string.IsNullOrEmpty(step1S))
            {
                string bm = nav.BadgeMode;
                int leadW = 0;
                if (bm == "qt") leadW = Pill(sX, y1, "QT", pal.Card2, pal.Line2, pal.Accent) + S(7);
                else if (bm == "near") leadW = Pill(sX, y1, T("ov_near_dest"), pal.Card2, pal.Line2, pal.Good) + S(7);
                else if (bm == "jump") leadW = Pill(sX, y1, T("ov_nav_jump"), pal.Card2, pal.Line2, pal.Accent) + S(7);

                string rightS; Color rightC = pal.Accent;
                if (isQt) rightS = tel.QtEta != null ? FmtEta(tel.QtEta.Value) : $"{Math.Round(tel.QtCalib * 100)}%";
                else if (distM > 0) { rightS = FmtDist(distM.Value); rightC = nearDest ? pal.Good : pal.Accent; }
                else if (bm == "atmo") rightS = T("ov_nav_climb");
                else if (atDest) { rightS = T("ov_nav_then"); rightC = pal.Dim; }
                else rightS = T("ov_nav_go");

                int r1X = x + w - S(10);
                if (!string.IsNullOrEmpty(rightS))
                {
                    int rwT = TW(rightS, f12b);
                    Txt(rightS, f12b, rightC, x + S(10), y1, w - S(20), 20, SfRight);
                    r1X -= rwT + S(6);
                }
                Txt(step1S, f13b, pal.Text, sX + leadW, y1, Math.Max(S(40), r1X - (sX + leadW)));
            }

            // Row 2: After next waypoint (clean navigation, no duplicate Auto Load)
            int cyN = curBottom + S(4);
            if (!string.IsNullOrEmpty(step2S))
            {
                string endLbl = T(nav.Step2IsFinal ? "ov_nav_goal" : "ov_nav_then");
                int twEnd = TW(endLbl, f11) + S(10);
                Txt(step2S, f12, pal.Muted, sX, y2, Math.Max(S(40), w - (sX - x) - twEnd - S(10)));
                Txt(endLbl, f11, pal.Dim, x + S(10), y2, w - S(20), 20, SfRight);
            }
            if (!string.IsNullOrEmpty(tipLine))
            {
                Txt("· " + tipLine, f11, pal.Dim, sX, cyN, w - (sX - x) - S(10), 17);
                cyN += rowTipH;
            }
            if (isQt)
            {
                int barY = y + cardH - S(10);
                float qbarP = tel.QtState == "aligning" ? tel.QtSpool : (float)prog;
                Bar(x + S(12), barY, w - S(24), qbarP, tel.QtState == "aligning" ? pal.Accent : pal.Good);
            }
            y += cardH + S(8);
        }

        // ---- Live Tracked SC Contract Card (always visible in ALL phases!)
        if (cLive != null && !string.IsNullOrEmpty(cLive.Title))
        {
            string objS = (!string.IsNullOrEmpty(cLive.Obj) ? cLive.Obj : cLive.Giver ?? "").Trim();
            string extraObj = (cLive.Objs ?? new()).FirstOrDefault(o => !string.IsNullOrWhiteSpace(o) && o != objS) ?? "";
            int objH = 0;
            if (!string.IsNullOrEmpty(objS))
            {
                var szObj = g.MeasureString(objS, f11, Math.Max(S(80), w - S(20)), SfWrap);
                objH = Math.Clamp((int)Math.Ceiling(szObj.Height) + S(2), S(18), S(38));
            }
            int extraH = !string.IsNullOrEmpty(extraObj) ? S(18) : 0;
            bool cAt = !string.IsNullOrEmpty(cLeaf) && (TelemetryClient.NormLocMatch(locCur, cLeaf) || (distM <= 2000 && TelemetryClient.NormLocMatch(navLeaf, cLeaf)));
            bool cNear = cAt || (nearDest && !string.IsNullOrEmpty(cLeaf) && TelemetryClient.NormLocMatch(navLeaf, cLeaf));
            string cHint = (cAt || cNear || (ph == "ground" && tel?.DoorsOpen == true)) && !string.IsNullOrEmpty(cAct)
                ? T(cAct == "deliver" ? "ov_act_deliver" : "ov_act_load") : "";
            int hintH = !string.IsNullOrEmpty(cHint) ? S(20) : 0;
            int crH = S(34) + objH + extraH + hintH + S(6);
            Box(new Rectangle(x, y, w, crH), pal.Card, cAt ? pal.Good : pal.Line, S(10));
            string progS = cLive.Total > 0 ? $"{cLive.Done}/{cLive.Total}" : "SC";
            int pw = Pill(x + S(10), y + S(7), progS, pal.GoodBg, pal.GoodBd, pal.Good);
            string cdS = FmtCd(cLive.EndsMs);
            int cdW = !string.IsNullOrEmpty(cdS) ? TW(cdS, f11b) + S(10) : 0;
            Txt(cLive.Title, f12b, pal.Text, x + S(10) + pw + S(8), y + S(7), Math.Max(S(40), w - pw - cdW - S(28)));
            if (!string.IsNullOrEmpty(cdS)) Txt(cdS, f11b, pal.Accent, x + S(10), y + S(7), w - S(20), 20, SfRight);
            int cyC = y + S(31);
            if (!string.IsNullOrEmpty(objS) && draw)
            {
                using var bm = new SolidBrush(Crisp(pal.Muted));
                g.DrawString(objS, f11, bm, new RectangleF(x + S(10), cyC, w - S(20), objH), SfWrap);
            }
            cyC += objH;
            if (!string.IsNullOrEmpty(extraObj)) { Txt("· " + extraObj, f11, pal.Dim, x + S(10), cyC, w - S(20), 16); cyC += extraH; }
            if (!string.IsNullOrEmpty(cHint)) Txt("› " + cHint, f11b, pal.Good, x + S(10), cyC + S(1), w - S(20), 18);
            y += crH + S(8);
        }

        // ---- Active Route Stop Card (with commodity colors + wrapped SCU crate chips on Buy AND Sell!)
        if (stops == null || stops.Count == 0)
        {
            if ((cLive == null || string.IsNullOrEmpty(cLive.Title)) && !(ph is "atmo" or "orbit" or "qt" && locked))
            {
                Box(new Rectangle(x, y, w, S(56)), pal.Card, pal.Line, S(10));
                Txt(T("ov_none"), f13b, pal.Text, x + S(12), y + S(9), w - S(24), 20);
                Txt(T("ov_none_sub"), f11, pal.Muted, x + S(12), y + S(30), w - S(24), 18);
                y += S(64);
            }
            if (!locked) { Btn(new Rectangle(x, y, w, S(32)), T("ov_pins"), true, "picker"); y += S(40); }
        }
        else
        {
            int idx = (ph is "atmo" or "orbit" or "qt") ? nxtStopIdx : step;
            var s = stops[idx];
            var cmObj = data?["cargoMap"] as JsonObject;
            var cmSeq = cmObj?["seq"] as JsonArray;
            string shipForBox = Str(act?["ship"], Str(cmObj?["ship"], tel?.Ship ?? ""));
            int maxBoxShip = FlightNav.InferMaxBox(shipForBox, IntVal(cmObj?["cap"]));

            string BxForMove(string itName, int qtyVal)
            {
                string kIt = FlightNav.CleanItemName(itName).ToLowerInvariant();
                if (string.IsNullOrEmpty(kIt) || cmSeq == null) return "";
                string fbBx = "";
                foreach (var qn in cmSeq)
                {
                    if (qn is not JsonObject qo) continue;
                    string qbx = Str(qo["bx"]);
                    if (string.IsNullOrEmpty(qbx)) continue;
                    if (FlightNav.CleanItemName(Str(qo["item"])).ToLowerInvariant() == kIt)
                    {
                        if (Math.Abs(IntVal(qo["scu"]) - qtyVal) <= 2) return qbx;
                        if (string.IsNullOrEmpty(fbBx)) fbBx = qbx;
                    }
                }
                return fbBx;
            }

            string stopNm = Str(s?["name"], "?");
            bool here = (idx == step && ph == "ground" && (tel == null || TelemetryClient.NormLocMatch(locCur, stopNm)))
                || (atDest && TelemetryClient.NormLocMatch(stopNm, navLeaf));
            bool isNxt = !here && idx == nxtStopIdx;
            var moves = Moves(s);

            var moveRows = new List<(bool sell, string item, int qty, List<string> chips)>();
            int extraH = 0;
            foreach (var (sell, rawItem, qty, _, bxRaw) in moves)
            {
                string cleanIt = FlightNav.CleanItemName(rawItem);
                if (string.IsNullOrEmpty(cleanIt)) cleanIt = rawItem;
                string bxEff = !string.IsNullOrEmpty(bxRaw) ? bxRaw : FlightNav.ExtractInlineCrates(rawItem);
                if (string.IsNullOrEmpty(bxEff)) bxEff = BxForMove(cleanIt, qty);
                var chipsM = !string.IsNullOrEmpty(bxEff)
                    ? FlightNav.ParseCrateChips(bxEff, qty)
                    : (qty > 0 ? FlightNav.FallbackCrateChips(qty, maxBoxShip) : new List<string>());
                int cRows = 0;
                if (chipsM.Count > 0)
                {
                    cRows = 1;
                    int cxM = 0;
                    foreach (var chS in chipsM)
                    {
                        int cwM = TW(chS, f11b) + S(12);
                        if (cxM > 0 && cxM + cwM > w - S(78)) { cRows++; cxM = cwM + S(4); }
                        else cxM += cwM + S(4);
                    }
                }
                extraH += cRows * S(20) + (cRows > 0 ? S(3) : 0);
                moveRows.Add((sell, cleanIt, qty, chipsM));
            }

            int ch = S(36) + moveRows.Count * S(21) + extraH + (moveRows.Count > 0 ? S(6) : 0);
            Box(new Rectangle(x, y, w, ch), pal.Card, (here || isNxt) ? pal.Line2 : pal.Line, S(10));
            if (draw)
            {
                using var db = new SolidBrush(Crisp(StopCols[idx % StopCols.Length]));
                g.FillEllipse(db, x + S(12), y + S(14), S(7), S(7));
            }
            string tag = here ? T("ov_nav_here_tag") : (nearDest && isNxt) ? T("ov_near_dest") : isNxt ? T("ov_next") : "";
            bool sAuto = FlightNav.StopAutoLoad(s);
            int rxSt = x + w - S(12);
            if (!string.IsNullOrEmpty(tag))
            {
                var tagC = (here || (nearDest && isNxt)) ? pal.Good : isNxt ? pal.Accent : pal.Muted;
                int twT = TW(tag, f11b);
                Txt(tag, f11b, tagC, x + S(12), y + S(8), w - S(24), 20, SfRight);
                rxSt -= twT + S(6);
            }
            if (sAuto)
            {
                string alS = T("ov_autoload");
                int awS = TW(alS, f11b) + S(14);
                if (rxSt - awS > x + S(90))
                {
                    rxSt -= awS;
                    Pill(rxSt, y + S(8), alS, pal.Card2, pal.Line2, pal.Good);
                    rxSt -= S(6);
                }
            }
            Txt(stopNm, f13b, pal.Text, x + S(26), y + S(8), Math.Max(S(40), rxSt - (x + S(26))));

            int my = y + S(33);
            foreach (var (sell, item, qty, chipsM) in moveRows)
            {
                string qtyS = Num(qty) + " SCU";
                int qw = TW(qtyS, f12b) + S(8);
                Txt(T(sell ? "ov_sell" : "ov_buy"), f12b, sell ? pal.Good : pal.Muted, x + S(12), my, S(52), 18);
                if (draw)
                {
                    using var swB = new SolidBrush(Crisp(FlightNav.CommodityColor(item)));
                    using var swP = Ui.Round(new RectangleF(x + S(66), my + S(5.5f), S(7), S(7)), S(2));
                    g.FillPath(swB, swP);
                }
                Txt(item, f12, pal.Text, x + S(78), my, Math.Max(S(30), w - S(90) - qw), 18);
                Txt(qtyS, f12b, pal.Text, x + S(12), my, w - S(24), 18, SfRight);
                my += S(21);
                if (chipsM.Count > 0)
                {
                    int cxC = x + S(66);
                    foreach (var chS in chipsM)
                    {
                        int cwC = TW(chS, f11b) + S(12);
                        if (cxC > x + S(66) && cxC + cwC > x + w - S(12)) { cxC = x + S(66); my += S(20); }
                        var crC = new Rectangle(cxC, my, cwC, S(17));
                        Box(crC, pal.Card2, pal.Line2, S(5));
                        Txt(chS, f11b, pal.Muted, crC.X, crC.Y, crC.Width, 17, SfCenter);
                        cxC += cwC + S(4);
                    }
                    my += S(23);
                }
            }
            y += ch + S(8);

            if (ph == "ground" && step + 1 < stops.Count)
            {
                Txt($"{T("ov_after")} › {Str(stops[step + 1]?["name"], "?")}", f11, pal.Muted, x + S(2), y - S(2), w - S(4), 18);
                y += S(20);
            }

            if (!locked)
            {
                int b1 = (int)((w - S(16)) * 0.27), b2 = (int)((w - S(16)) * 0.33), b3 = Math.Max(S(60), w - S(16) - b1 - b2);
                Btn(new Rectangle(x, y, b1, S(32)), T("ov_prev"), false, "prev");
                Btn(new Rectangle(x + b1 + S(8), y, b2, S(32)), T("ov_replan"), false, "replan");
                bool isLast = step >= stops.Count - 1;
                Btn(new Rectangle(x + b1 + b2 + S(16), y, b3, S(32)), T(isLast ? "ov_finish" : "ov_nextbtn"), true, isLast ? "stop" : "next");
                y += S(40);
            }
        }

        // ---- Clean Footer
        var foot = new List<string>();
        double profit = Dbl(act?["profit"]);
        if (profit > 0) foot.Add($"+{Big(profit)} aUEC");
        if (tel?.SessionProfit != null && tel.SessionProfit != 0 && ph == "ground")
            foot.Add($"{T("ov_sess")} {(tel.SessionProfit > 0 ? "+" : "")}{Big(tel.SessionProfit.Value)}");
        if (foot.Count > 0 || !locked)
        {
            string hintR = locked ? "" : T("ov_routes") + " ›";
            int hintW = !string.IsNullOrEmpty(hintR) ? TW(hintR, f11) + S(8) : 0;
            if (foot.Count > 0) Txt(string.Join("  ·  ", foot), f11, pal.Good, x, y, Math.Max(0, w - hintW), 18);
            if (!string.IsNullOrEmpty(hintR))
            {
                Txt(hintR, f11, pal.Accent, x, y, w, 18, SfRight);
                if (draw) hits.Add((new Rectangle(x + Math.Max(0, w - hintW), y - S(2), hintW, S(22)), "picker", null));
            }
            y += S(22);
        }
        return y + S(8);
    }

    // ---- Isometric 3D Cargo Grid CAD Renderer (1:1 parity with Linux FlightOverlay._draw_cargo_grid_block)
    sealed class IsoItem
    {
        public float X0, Y0, Z0, X1, Y1, Z1;
        public Action<Func<float, float, float, PointF>> Draw;
    }

    int DrawCargoGridBlock(Graphics g, bool draw, Pal pal, JsonObject cm, int x, int y, int w,
        Action<Rectangle, Color, Color, float> box, Action<string, Font, Color, int, int, int, int, StringFormat> txt, Func<string, Font, int> tw)
    {
        var bays = cm?["bays"] as JsonArray ?? new JsonArray();
        string kind = Str(cm?["kind"], "deck");
        int maxH = Math.Clamp(IntVal(cm?["maxH"], 1), 1, 16);
        var seqAll = (cm?["seq"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
        int maxStage = seqAll.Count;
        int effStage;
        if (!gridStageManual)
        {
            var act = data?["active"] as JsonObject;
            var stopsG = act?["stops"] as JsonArray;
            int stepG = stopsG != null && stopsG.Count > 0 ? Math.Clamp(IntVal(act?["step"], 0), 0, stopsG.Count - 1) : 0;
            int tIdxG = stopsG != null && stopsG.Count > 0 ? PickNavIdx(stopsG, stepG, tel, Phase()) : 0;
            string curLocG = (tel?.Loc ?? "").Trim();
            bool physAtStart = tel != null && (!tel.InShip || tel.Landed == true);
            bool atStartG = stopsG != null && stopsG.Count > 0 && physAtStart && !string.IsNullOrEmpty(curLocG) && TelemetryClient.NormLocMatch(curLocG, Str(stopsG[0]?["name"]));
            bool hasCargo = tel == null || tIdxG > 0 || atStartG;
            effStage = hasCargo ? maxStage : 0;
            if (draw) gridStage = effStage;
        }
        else
        {
            effStage = Math.Clamp(gridStage, 0, maxStage);
            if (draw) gridStage = effStage;
        }

        int StepIdxOf(int stepVal)
        {
            for (int i = 0; i < seqAll.Count; i++)
                if (IntVal(seqAll[i]["s"], i + 1) == stepVal) return i + 1;
            return Math.Max(1, stepVal);
        }

        string shipN = Str(cm?["ship"]).Trim();
        string headLbl = !string.IsNullOrEmpty(shipN) ? $"{shipN} · {T("ov_grid_head3")}" : T("ov_grid_head3");
        int loadedScu = seqAll.Count > 0 ? seqAll.Take(effStage).Sum(q => IntVal(q["scu"])) : IntVal(cm?["used"]);
        int capScu = Math.Max(1, IntVal(cm?["cap"], 1));
        string metaS = $"{Num(loadedScu)} / {Num(capScu)} SCU";
        int mpw = tw(metaS, f11b) + S(14);
        bool alHere = IsAutoLoadHere();
        int alw = alHere ? tw(T("ov_autoload"), f10) + S(12) : 0;
        int rightUsed = mpw + (alw > 0 ? alw + S(5) : 0);
        txt(headLbl, f12b, pal.Text, x, y, Math.Max(S(40), w - rightUsed - S(8)), 22, SfLeft);
        if (alw > 0)
        {
            var ar = new Rectangle(x + w - mpw - alw - S(5), y + S(1), alw, S(20));
            box(ar, pal.Card2, pal.Line2, S(6));
            txt(T("ov_autoload"), f10, pal.Good, ar.X, ar.Y, ar.Width, 20, SfCenter);
        }
        var mr = new Rectangle(x + w - mpw, y + S(1), mpw, S(20));
        box(mr, pal.Card2, pal.Line2, S(6));
        txt(metaS, f11b, pal.Text, mr.X, mr.Y, mr.Width, 20, SfCenter);
        y += S(24);

        if (draw)
        {
            float pct = Math.Clamp(loadedScu / (float)capScu, 0f, 1f);
            using var tr = Ui.Round(new RectangleF(x, y, w, S(3)), S(1.5f));
            using (var tb = new SolidBrush(Color.FromArgb(220, pal.Track))) g.FillPath(tb, tr);
            if (pct > 0.01f)
            {
                using var fp = Ui.Round(new RectangleF(x, y, Math.Max(S(4), w * pct), S(3)), S(1.5f));
                using var fb = new SolidBrush(Color.FromArgb(252, pal.Accent)); g.FillPath(fb, fp);
            }
        }
        y += S(8);

        // Step-by-step loading stage selector (Leer -> 1. Ware -> 2. Ware, NO L1/L2/L3!)
        if (seqAll.Count > 0)
        {
            int sx = x;
            if (!EffLocked())
            {
                foreach (var (dlt, slbl) in new[] { (-1, "‹"), (1, "›") })
                {
                    var srB = new Rectangle(sx, y, S(22), S(22));
                    bool enB = effStage + dlt >= 0 && effStage + dlt <= maxStage;
                    box(srB, enB ? pal.Card2 : pal.Bg, enB ? pal.Line2 : pal.Line, S(6));
                    txt(slbl, f12b, enB ? pal.Text : pal.Dim, srB.X, srB.Y, srB.Width, 22, SfCenter);
                    if (draw && enB) hits.Add((srB, "grid_stage", (effStage + dlt).ToString()));
                    sx += S(25);
                }
            }
            var stageItems = new List<(int idx, string lbl, Color? col)> { (0, T("ov_empty"), null) };
            for (int si = 0; si < Math.Min(4, seqAll.Count); si++)
            {
                var q = seqAll[si];
                string itN = FlightNav.CleanItemName(Str(q["item"], $"#{si + 1}"));
                if (itN.Length > 11) itN = itN[..11];
                var colQ = !string.IsNullOrEmpty(Str(q["item"])) ? FlightNav.CommodityColor(Str(q["item"])) : ParseHex(Str(q["col"]), StopCols[si % StopCols.Length]);
                stageItems.Add((si + 1, $"{si + 1}. {itN}", colQ));
            }
            foreach (var (stgI, stgLbl, stgCol) in stageItems)
            {
                int swP = tw(stgLbl, f11b) + S(stgCol.HasValue ? 22 : 14);
                if (sx + swP > x + w) break;
                var prS = new Rectangle(sx, y, swP, S(22));
                bool isOn = effStage == stgI;
                box(prS, isOn ? pal.Card2 : pal.Bg, isOn ? pal.Line2 : pal.Line, S(6));
                if (stgCol.HasValue && draw)
                {
                    using var sb = new SolidBrush(Color.FromArgb(252, stgCol.Value));
                    using var sp = Ui.Round(new RectangleF(sx + S(6), y + S(7.5f), S(7), S(7)), S(2));
                    g.FillPath(sb, sp);
                }
                int txOff = stgCol.HasValue ? S(17) : 0;
                var fgS = isOn ? pal.Text : stgI < effStage ? pal.Muted : pal.Dim;
                txt(stgLbl, f11b, fgS, prS.X + txOff, prS.Y, prS.Width - txOff - (stgCol.HasValue ? S(4) : 0), 22, stgCol.HasValue ? SfLeft : SfCenter);
                if (draw && !EffLocked()) hits.Add((prS, "grid_stage", stgI.ToString()));
                sx += swP + S(4);
            }
            y += S(28);
        }

        int gh = S(204);
        int camM = ((gridCam % 3) + 3) % 3;
        if (draw)
        {
            string key = $"{cmRev}|{Str(cm?["id"])}|{IntVal(cm?["used"])}|{(cm?["blocks"] as JsonArray)?.Count ?? 0}|{effStage}|{camM}|{pal.IsLight}|{w}|{gh}|{k:0.00}|{T("ov_bow")}|{T("ov_ramp")}";
            if (gridCacheBmp == null || gridCacheKey != key)
            {
                InvalidateGridCache();
                gridCacheBmp = RenderIsoStage(cm, bays, seqAll, kind, maxH, effStage, StepIdxOf, camM, pal, w, gh);
                gridCacheKey = key;
            }
            if (gridCacheBmp != null) g.DrawImageUnscaled(gridCacheBmp, x, y);

            if (!EffLocked())
            {
                string camLbl = camM == 0 ? "3D ↻" : camM == 1 ? "3D ↺" : "Top";
                int cwB = tw(camLbl, f10) + S(12);
                var crB = new Rectangle(x + w - cwB - S(7), y + gh - S(23), cwB, S(17));
                box(crB, pal.Card2, pal.Line2, S(5));
                txt(camLbl, f10, pal.Muted, crB.X, crB.Y, crB.Width, 17, SfCenter);
                hits.Add((crB, "grid_cam", ""));
            }
        }
        y += gh + S(8);

        // Readable step card with wrapped SCU crate chips
        if (seqAll.Count > 0)
        {
            int curIdxQ = effStage > 0 ? Math.Min(effStage - 1, seqAll.Count - 1) : 0;
            var curQ = seqAll[curIdxQ];
            var nxtQ = (effStage > 0 && curIdxQ + 1 < seqAll.Count) ? seqAll[curIdxQ + 1] : null;
            var chipsQ = FlightNav.ParseCrateChips(Str(curQ["bx"]), IntVal(curQ["scu"]));
            int chipRows = chipsQ.Count > 0 ? 1 : 0;
            if (chipsQ.Count > 0)
            {
                int cxT = 0;
                foreach (var chS in chipsQ)
                {
                    int cwT = tw(chS, f11b) + S(12);
                    if (cxT > 0 && cxT + cwT > w - S(34)) { chipRows++; cxT = cwT + S(5); }
                    else cxT += cwT + S(5);
                }
            }
            int chipsH = chipRows * S(21);
            int nxtH = nxtQ != null ? S(20) : 0;
            int scH = S(26) + chipsH + nxtH + S(6);
            box(new Rectangle(x, y, w, scH), pal.Card, pal.Line, S(8));

            string curIt = Str(curQ["item"]);
            var curCol = !string.IsNullOrEmpty(curIt) ? FlightNav.CommodityColor(curIt) : ParseHex(Str(curQ["col"]), StopCols[0]);
            if (draw)
            {
                using var bq = new SolidBrush(Color.FromArgb(252, curCol));
                using var pq = Ui.Round(new RectangleF(x + S(10), y + S(9), S(8), S(8)), S(2));
                g.FillPath(bq, pq);
            }
            string posLbl = Str(curQ["pos"]).Trim();
            int pwPos = !string.IsNullOrEmpty(posLbl) ? tw(posLbl, f11b) + S(12) : 0;
            if (!string.IsNullOrEmpty(posLbl))
            {
                var pr = new Rectangle(x + w - pwPos - S(8), y + S(4), pwPos, S(18));
                box(pr, pal.Card2, pal.Line2, S(5));
                txt(posLbl, f11b, pal.Text, pr.X, pr.Y, pr.Width, 18, SfCenter);
            }
            string destS = !string.IsNullOrEmpty(Str(curQ["dest"])) ? $" → {Str(curQ["dest"])}" : "";
            int qScu = IntVal(curQ["scu"]);
            string scuS = qScu > 0 ? $" · {Num(qScu)} SCU" : "";
            string stgPre = effStage == 0 ? $"{T("ov_empty")} › 1/{seqAll.Count}" : $"{curIdxQ + 1}/{seqAll.Count}";
            txt($"{stgPre} · {curIt}{scuS}{destS}", f12b, pal.Text, x + S(24), y + S(3), Math.Max(S(40), w - S(34) - pwPos), 20, SfLeft);

            int cyC = y + S(25);
            if (chipsQ.Count > 0)
            {
                int cxC = x + S(24);
                foreach (var chS in chipsQ)
                {
                    int cwC = tw(chS, f11b) + S(12);
                    if (cxC > x + S(24) && cxC + cwC > x + w - S(10)) { cxC = x + S(24); cyC += S(21); }
                    var crC = new Rectangle(cxC, cyC, cwC, S(17));
                    box(crC, pal.Card2, pal.Line2, S(5));
                    txt(chS, f11b, pal.Text, crC.X, crC.Y, crC.Width, 17, SfCenter);
                    cxC += cwC + S(5);
                }
                cyC += S(21);
            }
            if (nxtQ != null)
            {
                string nIt = Str(nxtQ["item"]);
                var nCol = !string.IsNullOrEmpty(nIt) ? FlightNav.CommodityColor(nIt) : ParseHex(Str(nxtQ["col"]), StopCols[1]);
                if (draw)
                {
                    using var nb = new SolidBrush(Color.FromArgb(165, nCol));
                    using var np = Ui.Round(new RectangleF(x + S(11), cyC + S(5), S(6), S(6)), S(1.5f));
                    g.FillPath(nb, np);
                }
                string nbx = string.Join(" · ", FlightNav.ParseCrateChips(Str(nxtQ["bx"]), IntVal(nxtQ["scu"])));
                string nbxS = !string.IsNullOrEmpty(nbx) ? $" ({nbx})" : "";
                txt($"{T("ov_after")} › {nIt}{nbxS}", f11, pal.Muted, x + S(24), cyC, w - S(32), 18, SfLeft);
            }
            y += scH + S(6);
        }
        return y + S(2);
    }

    Bitmap RenderIsoStage(JsonObject cm, JsonArray bays, List<JsonObject> seqAll, string kind, int maxH, int effStage,
        Func<int, int> stepIdxOf, int camM, Pal pal, int w, int gh)
    {
        var bmp = new Bitmap(Math.Max(2, w), Math.Max(2, gh), PixelFormat.Format32bppPArgb);
        try
        {
        bmp.SetResolution(96f, 96f);
        using var g = Graphics.FromImage(bmp);
        g.Clear(Color.Transparent);
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
        g.PixelOffsetMode = PixelOffsetMode.HighQuality;

        bool isLight = pal.IsLight;
        Color stageBg = isLight ? ColorTranslator.FromHtml("#eef2f7") : ColorTranslator.FromHtml("#09090a");
        Color stageDot = isLight ? Color.FromArgb(22, 13, 17, 23) : Color.FromArgb(15, 243, 243, 244);
        Color dkTop = isLight ? ColorTranslator.FromHtml("#e2e8f0") : ColorTranslator.FromHtml("#141416");
        Color dkRimL = isLight ? ColorTranslator.FromHtml("#c2cedd") : ColorTranslator.FromHtml("#222226");
        Color dkRimR = isLight ? ColorTranslator.FromHtml("#a7b6c9") : ColorTranslator.FromHtml("#18181b");
        Color dkEdge = isLight ? Color.FromArgb(58, 13, 17, 23) : Color.FromArgb(42, 243, 243, 244);
        Color dkIn = isLight ? Color.FromArgb(26, 13, 17, 23) : Color.FromArgb(20, 243, 243, 244);
        Color dkBulk = isLight ? Color.FromArgb(108, 154, 90, 6) : Color.FromArgb(88, 226, 168, 75);
        Color dkRamp = isLight ? Color.FromArgb(178, 12, 117, 64) : Color.FromArgb(175, 56, 201, 122);
        Color bflTop = isLight ? ColorTranslator.FromHtml("#edf2f8") : ColorTranslator.FromHtml("#18191d");
        Color bflEdge = isLight ? ColorTranslator.FromHtml("#cbd5e1") : ColorTranslator.FromHtml("#101114");
        Color bflGrid = isLight ? Color.FromArgb(28, 13, 17, 23) : Color.FromArgb(24, 243, 243, 244);
        Color bflBrk = isLight ? Color.FromArgb(170, 154, 90, 6) : Color.FromArgb(158, 226, 168, 75);
        Color spGold = isLight ? Color.FromArgb(230, 154, 90, 6) : Color.FromArgb(224, 226, 168, 75);
        Color slotFill = isLight ? Color.FromArgb(14, 154, 90, 6) : Color.FromArgb(10, 226, 168, 75);
        Color slotEdge = isLight ? Color.FromArgb(118, 154, 90, 6) : Color.FromArgb(96, 226, 168, 75);
        Color slotBrk = isLight ? Color.FromArgb(225, 154, 90, 6) : Color.FromArgb(210, 226, 168, 75);
        Color bxHi = isLight ? Color.FromArgb(165, 255, 255, 255) : Color.FromArgb(98, 255, 252, 245);
        Color bxRib = isLight ? Color.FromArgb(52, 13, 17, 23) : Color.FromArgb(78, 7, 7, 8);
        Color bxLbl = isLight ? Color.FromArgb(215, 10, 12, 16) : Color.FromArgb(212, 10, 12, 16);
        Color bxLblInv = isLight ? Color.FromArgb(235, 255, 255, 255) : Color.FromArgb(225, 248, 248, 250);

        Color MixRgb(Color c, int pct, int tr, int tg, int tb)
        {
            float w1 = pct / 100f, w0 = 1f - w1;
            return Color.FromArgb(255,
                Math.Clamp((int)Math.Round(c.R * w1 + tr * w0), 0, 255),
                Math.Clamp((int)Math.Round(c.G * w1 + tg * w0), 0, 255),
                Math.Clamp((int)Math.Round(c.B * w1 + tb * w0), 0, 255));
        }
        bool IsDarkCol(Color c) => (0.299 * c.R + 0.587 * c.G + 0.114 * c.B) / 255.0 < 0.48;

        var stopCol = new Dictionary<int, Color>();
        foreach (var st in cm?["stops"] as JsonArray ?? new JsonArray())
            stopCol[IntVal(st?["n"])] = ParseHex(Str(st?["col"]), StopCols[0]);
        var seqByStep = new Dictionary<int, JsonObject>();
        for (int si = 0; si < seqAll.Count; si++) seqByStep[IntVal(seqAll[si]["s"], si + 1)] = seqAll[si];
        Color BlockCol(int stn, int stepn)
        {
            if (seqByStep.TryGetValue(stepn, out var sq))
            {
                string it = Str(sq["item"]);
                if (!string.IsNullOrEmpty(it)) return FlightNav.CommodityColor(it);
                string hx = Str(sq["col"]);
                if (!string.IsNullOrEmpty(hx)) return ParseHex(hx, StopCols[0]);
            }
            return stopCol.TryGetValue(stn, out var c) ? c : StopCols[Math.Max(0, stn - 1) % StopCols.Length];
        }

        var byBay = new Dictionary<int, List<int[]>>();
        foreach (var blNode in cm?["blocks"] as JsonArray ?? new JsonArray())
        {
            if (blNode is not JsonArray arr || arr.Count < 10) continue;
            var a = new int[10];
            for (int i = 0; i < 10; i++) a[i] = IntVal(arr[i]);
            if (!byBay.TryGetValue(a[0], out var list)) byBay[a[0]] = list = new();
            list.Add(a);
        }

        using var stagePath = Ui.Round(new RectangleF(0.5f, 0.5f, w - 1f, gh - 1f), S(10));
        using (var sb = new SolidBrush(stageBg)) g.FillPath(sb, stagePath);
        var savedClip = g.Save();
        g.SetClip(stagePath);

        // Subtle CAD 18 px dot grid
        using (var db = new SolidBrush(stageDot))
        {
            int stepDot = Math.Max(10, S(18));
            float rDot = Math.Max(0.75f, 0.75f * k);
            for (int dy = S(12); dy < gh - S(6); dy += stepDot)
                for (int dx = S(12); dx < w - S(6); dx += stepDot)
                    g.FillEllipse(db, dx - rDot, dy - rDot, rDot * 2, rDot * 2);
        }

        double yawDeg = camM == 2 ? 0.0 : camM == 1 ? (kind is "cat" or "hull" ? 40.0 : 34.0) : (kind == "cat" ? -46.0 : kind == "hull" ? -42.0 : -34.0);
        double pitchDeg = camM == 2 ? 82.0 : camM == 1 ? (kind is "cat" or "hull" ? 26.0 : 29.0) : (kind == "cat" ? 26.0 : kind == "hull" ? 25.0 : 29.0);
        float ry = (float)(yawDeg * Math.PI / 180.0), rp = (float)(pitchDeg * Math.PI / 180.0);
        float sy = MathF.Sin(ry), cyw = MathF.Cos(ry), sp = MathF.Sin(rp), cp = MathF.Cos(rp);
        float vx = sy * cp, vy = sp, vz = cyw * cp;
        bool f0 = vx >= 0f, f1 = vy >= 0f, f2 = vz >= 0f;

        (float px, float py) Raw3D(float wx, float wy, float wz) => (wx * cyw - wz * sy, wx * sy * sp - wy * cp + wz * cyw * sp);
        (int sh, int shl) SideShade(float nx, float nz)
        {
            float nR = nx * cyw - nz * sy, nV = nx * sy + nz * cyw;
            int sh = Math.Clamp((int)Math.Round(71f - nR * 11f + nV * 3f), 60, 84);
            return (sh, Math.Min(92, sh + 8));
        }

        void DrawFaceLabel(PointF p0, PointF p1, PointF p2, PointF p3, string text, Color color, bool isSide = false, float scaleCap = 1.15f)
        {
            if (string.IsNullOrEmpty(text)) return;
            float u0x = p1.X - p0.X, u0y = p1.Y - p0.Y, v0x = p3.X - p0.X, v0y = p3.Y - p0.Y;
            float l0 = MathF.Sqrt(u0x * u0x + u0y * u0y), l1 = MathF.Sqrt(v0x * v0x + v0y * v0y);
            float ux, uy, vxl, vyl, lu, lv;
            if (isSide || l0 >= l1) { ux = u0x; uy = u0y; vxl = v0x; vyl = v0y; lu = l0; lv = l1; }
            else { ux = v0x; uy = v0y; vxl = u0x; vyl = u0y; lu = l1; lv = l0; }
            if (lu < S(13) || lv < S(7.5f)) return;
            ux /= lu; uy /= lu; vxl /= lv; vyl /= lv;
            float sinT = MathF.Abs(ux * vyl - uy * vxl);
            float effV = lv * sinT;
            if (sinT < 0.28f || effV < S(7.5f)) return;
            if (isSide) { if (vyl < 0) { vxl = -vxl; vyl = -vyl; } if (ux * vyl - uy * vxl < 0) { ux = -ux; uy = -uy; } }
            else { if (ux < -0.001f || (MathF.Abs(ux) <= 0.001f && uy < 0)) { ux = -ux; uy = -uy; } if (ux * vyl - uy * vxl < 0) { vxl = -vxl; vyl = -vyl; } }
            float cx = (p0.X + p2.X) * 0.5f, cy = (p0.Y + p2.Y) * 0.5f;
            float refW = MathF.Max(text.Length * 8.4f * k, 15f * k), refH = 13f * k;
            float sc = MathF.Min(MathF.Min((lu * 0.72f) / refW, (effV * 0.72f) / refH), scaleCap);
            if (sc < 0.34f) return;
            var stG = g.Save();
            using var mat = new Matrix(sc * ux, sc * uy, sc * vxl, sc * vyl, cx, cy);
            g.MultiplyTransform(mat);
            using var b = new SolidBrush(color);
            g.DrawString(text, f14b, b, new RectangleF(-refW, -10f * k, refW * 2f, 20f * k), SfCenter);
            g.Restore(stG);
        }

        List<IsoItem> TopoSort(List<IsoItem> items)
        {
            int n = items.Count;
            if (n <= 1) return items;
            var adj = new List<int>[n];
            var indeg = new int[n];
            var depths = new float[n];
            for (int i = 0; i < n; i++)
            {
                adj[i] = new List<int>();
                var it = items[i];
                depths[i] = (it.X0 + it.X1) * 0.5f * vx + (it.Y0 + it.Y1) * 0.5f * vy + (it.Z0 + it.Z1) * 0.5f * vz;
            }
            const float eps = 1e-3f;
            for (int i = 0; i < n; i++)
            {
                var a = items[i];
                for (int j = i + 1; j < n; j++)
                {
                    var b = items[j];
                    bool iBeh = false, jBeh = false;
                    void Chk(float vk, float a1, float a2, float b1, float b2)
                    {
                        if (vk > 1e-4f) { if (a2 <= b1 + eps) iBeh = true; else if (b2 <= a1 + eps) jBeh = true; }
                        else if (vk < -1e-4f) { if (a1 >= b2 - eps) iBeh = true; else if (b1 >= a2 - eps) jBeh = true; }
                    }
                    Chk(vx, a.X0, a.X1, b.X0, b.X1);
                    Chk(vy, a.Y0, a.Y1, b.Y0, b.Y1);
                    Chk(vz, a.Z0, a.Z1, b.Z0, b.Z1);
                    if (iBeh && !jBeh) { adj[i].Add(j); indeg[j]++; }
                    else if (jBeh && !iBeh) { adj[j].Add(i); indeg[i]++; }
                }
            }
            var pq = new PriorityQueue<int, float>();
            for (int i = 0; i < n; i++) if (indeg[i] == 0) pq.Enqueue(i, depths[i]);
            var res = new List<IsoItem>(n);
            var visited = new bool[n];
            while (pq.Count > 0)
            {
                int u = pq.Dequeue();
                visited[u] = true;
                res.Add(items[u]);
                foreach (int nxt in adj[u]) if (--indeg[nxt] == 0) pq.Enqueue(nxt, depths[nxt]);
            }
            if (res.Count < n)
                foreach (int i in Enumerable.Range(0, n).Where(i => !visited[i]).OrderBy(i => depths[i])) res.Add(items[i]);
            return res;
        }

        void DrawCrate3D(Func<float, float, float, PointF> proj, float x0, float y0, float z0, float x1, float y1, float z1, Color baseCol, int scuVal, bool ghost, bool stampSide)
        {
            float fx = f0 ? x1 : x0, fy = f1 ? y1 : y0, fz = f2 ? z1 : z0;
            if (ghost)
            {
                using var gp = new Pen(Color.FromArgb(68, baseCol), 0.75f * k) { DashStyle = DashStyle.Dash };
                using var gf = new SolidBrush(Color.FromArgb(16, baseCol));
                var qtG = new[] { proj(x0, fy, z0), proj(x1, fy, z0), proj(x1, fy, z1), proj(x0, fy, z1) };
                g.FillPolygon(gf, qtG); g.DrawPolygon(gp, qtG);
                g.DrawPolygon(gp, new[] { proj(fx, y0, z0), proj(fx, y0, z1), proj(fx, y1, z1), proj(fx, y1, z0) });
                g.DrawPolygon(gp, new[] { proj(x0, y0, fz), proj(x1, y0, fz), proj(x1, y1, fz), proj(x0, y1, fz) });
                return;
            }
            var (sh0, sh0l) = SideShade(f0 ? 1f : -1f, 0f);
            var (sh2, sh2l) = SideShade(0f, f2 ? 1f : -1f);
            var topCol = MixRgb(baseCol, isLight ? 82 : 86, 255, isLight ? 255 : 248, isLight ? 255 : 235);
            var colX = MixRgb(baseCol, isLight ? sh0l : sh0, isLight ? 23 : 12, isLight ? 27 : 15, isLight ? 36 : 20);
            var colZ = MixRgb(baseCol, isLight ? sh2l : sh2, isLight ? 23 : 12, isLight ? 27 : 15, isLight ? 36 : 20);
            var strCol = MixRgb(baseCol, isLight ? 36 : 26, isLight ? 21 : 9, isLight ? 23 : 10, isLight ? 28 : 12);

            var qx = new[] { proj(fx, y0, z0), proj(fx, y0, z1), proj(fx, y1, z1), proj(fx, y1, z0) };
            var qz = new[] { proj(x0, y0, fz), proj(x1, y0, fz), proj(x1, y1, fz), proj(x0, y1, fz) };
            var qt = new[] { proj(x0, fy, z0), proj(x1, fy, z0), proj(x1, fy, z1), proj(x0, fy, z1) };

            using var penS = new Pen(strCol, 0.85f * k) { LineJoin = LineJoin.Round };
            foreach (var (_, qpts, fcol) in new[] { (sh0, qx, colX), (sh2, qz, colZ), (100, qt, topCol) }.OrderBy(ff => ff.Item1))
            {
                using var fb = new SolidBrush(fcol);
                g.FillPolygon(fb, qpts);
                g.DrawPolygon(penS, qpts);
            }
            using (var ph = new Pen(bxHi, 0.95f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round })
            {
                var pMid = proj(fx, fy, fz);
                g.DrawLine(ph, proj(f0 ? x0 : x1, fy, fz), pMid);
                g.DrawLine(ph, pMid, proj(fx, fy, f2 ? z0 : z1));
            }
            float dxU = x1 - x0, dyU = y1 - y0, dzU = z1 - z0;
            if (scuVal >= 8 && MathF.Max(dxU, dzU) >= 1.6f)
            {
                using var pr = new Pen(bxRib, 0.7f * k);
                if (dzU >= dxU)
                {
                    foreach (float fr in new[] { 0.14f, 0.86f }) { float zz = z0 + dzU * fr; g.DrawLine(pr, proj(x0, fy, zz), proj(x1, fy, zz)); }
                    int nRib = dzU >= 3.2f ? 3 : 1;
                    for (int ri = 1; ri <= nRib; ri++) { float zz = z0 + dzU * ri / (nRib + 1); g.DrawLine(pr, proj(fx, y0 + dyU * 0.14f, zz), proj(fx, y1 - dyU * 0.14f, zz)); }
                }
                else
                {
                    foreach (float fr in new[] { 0.14f, 0.86f }) { float xx = x0 + dxU * fr; g.DrawLine(pr, proj(xx, fy, z0), proj(xx, fy, z1)); }
                    int nRib = dxU >= 3.2f ? 3 : 1;
                    for (int ri = 1; ri <= nRib; ri++) { float xx = x0 + dxU * ri / (nRib + 1); g.DrawLine(pr, proj(xx, y0 + dyU * 0.14f, fz), proj(xx, y1 - dyU * 0.14f, fz)); }
                }
            }
            if (scuVal > 0)
            {
                string lblT = scuVal.ToString();
                DrawFaceLabel(qt[0], qt[1], qt[2], qt[3], lblT, IsDarkCol(topCol) ? bxLblInv : bxLbl, false);
                if (stampSide)
                {
                    if (dzU >= dxU) DrawFaceLabel(qx[3], qx[2], qx[1], qx[0], lblT, IsDarkCol(colX) ? bxLblInv : bxLbl, true, 0.86f);
                    else DrawFaceLabel(qz[3], qz[2], qz[1], qz[0], lblT, IsDarkCol(colZ) ? bxLblInv : bxLbl, true, 0.86f);
                }
            }
        }

        void DrawSlot3D(Func<float, float, float, PointF> proj, float x1, float y1, float z1, float x2, float y2, float z2, int scuWm, int armPlate = -1)
        {
            PointF C(int ix, int iy, int iz) => proj(ix == 1 ? x2 : x1, iy == 1 ? y2 : y1, iz == 1 ? z2 : z1);
            int i0 = f0 ? 1 : 0, i1 = f1 ? 1 : 0, i2 = f2 ? 1 : 0;
            using (var fb = new SolidBrush(slotFill))
            {
                g.FillPolygon(fb, new[] { C(i0, 0, 0), C(i0, 1, 0), C(i0, 1, 1), C(i0, 0, 1) });
                g.FillPolygon(fb, new[] { C(0, i1, 0), C(1, i1, 0), C(1, i1, 1), C(0, i1, 1) });
                g.FillPolygon(fb, new[] { C(0, 0, i2), C(1, 0, i2), C(1, 1, i2), C(0, 1, i2) });
            }
            if (armPlate >= 0)
            {
                using var pbPl = new SolidBrush(Color.FromArgb(isLight ? 44 : 34, spGold));
                using var ppPl = new Pen(slotEdge, 0.9f * k);
                PointF[] plateQ = armPlate switch
                {
                    0 => new[] { C(0, 0, 0), C(1, 0, 0), C(1, 0, 1), C(0, 0, 1) },
                    2 => new[] { C(0, 1, 0), C(1, 1, 0), C(1, 1, 1), C(0, 1, 1) },
                    1 => new[] { C(0, 0, 0), C(0, 1, 0), C(0, 1, 1), C(0, 0, 1) },
                    _ => new[] { C(1, 0, 0), C(1, 1, 0), C(1, 1, 1), C(1, 0, 1) },
                };
                g.FillPolygon(pbPl, plateQ);
                g.DrawPolygon(ppPl, plateQ);
            }
            using (var pe = new Pen(slotEdge, 0.85f * k) { DashStyle = DashStyle.Dash })
            {
                (int, int, int)[] a = { (0,0,0),(0,1,0),(0,0,1),(0,1,1), (0,0,0),(1,0,0),(0,0,1),(1,0,1), (0,0,0),(1,0,0),(0,1,0),(1,1,0) };
                (int, int, int)[] b = { (1,0,0),(1,1,0),(1,0,1),(1,1,1), (0,1,0),(1,1,0),(0,1,1),(1,1,1), (0,0,1),(1,0,1),(0,1,1),(1,1,1) };
                for (int e = 0; e < a.Length; e++)
                {
                    if ((a[e].Item1 == 1 - i0 && a[e].Item2 == 1 - i1 && a[e].Item3 == 1 - i2) || (b[e].Item1 == 1 - i0 && b[e].Item2 == 1 - i1 && b[e].Item3 == 1 - i2)) continue;
                    g.DrawLine(pe, C(a[e].Item1, a[e].Item2, a[e].Item3), C(b[e].Item1, b[e].Item2, b[e].Item3));
                }
            }
            float bl = MathF.Min(0.58f, 0.26f * MathF.Min(MathF.Max(0.2f, x2 - x1), MathF.Min(MathF.Max(0.2f, y2 - y1), MathF.Max(0.2f, z2 - z1))));
            using (var pb = new Pen(slotBrk, 1.3f * k))
            {
                for (int ix = 0; ix <= 1; ix++) for (int iy = 0; iy <= 1; iy++) for (int iz = 0; iz <= 1; iz++)
                {
                    if (ix == 1 - i0 && iy == 1 - i1 && iz == 1 - i2) continue;
                    float cx = ix == 1 ? x2 : x1, cy = iy == 1 ? y2 : y1, cz = iz == 1 ? z2 : z1;
                    var op = proj(cx, cy, cz);
                    g.DrawLine(pb, proj(cx + (ix == 1 ? -bl : bl), cy, cz), op);
                    g.DrawLine(pb, op, proj(cx, cy + (iy == 1 ? -bl : bl), cz));
                    g.DrawLine(pb, op, proj(cx, cy, cz + (iz == 1 ? -bl : bl)));
                }
            }
            if (armPlate < 0 && scuWm >= 16) DrawFaceLabel(C(0, i1, 0), C(1, i1, 0), C(1, i1, 1), C(0, i1, 1), $"+{scuWm}", slotBrk, false, 0.72f);
        }

        float ax = S(8), ay = S(8), aw = w - S(16), ah = gh - S(16);

        if (kind == "hull")
        {
            var rings = new SortedDictionary<int, List<(int bi, JsonNode b, List<int[]> blks)>>();
            for (int bi = 0; bi < bays.Count; bi++)
            {
                int rk = IntVal(bays[bi]?["ring"]);
                if (!rings.TryGetValue(rk, out var rl)) rings[rk] = rl = new();
                rl.Add((bi, bays[bi], byBay.TryGetValue(bi, out var bls) ? bls : new List<int[]>()));
            }
            var rList = rings.Take(3).ToList();
            if (rList.Count == 0) rList.Add(new KeyValuePair<int, List<(int, JsonNode, List<int[]>)>>(0, new()));

            float spR = 1.02f, colR = 1.32f, armR0 = 1.62f, armDepth = 2.40f, armW = 2.40f, armLen = 3.80f, ringGap = 2.15f, noseL = 2.40f, sternL = 2.10f;
            float totalZ = noseL + rList.Count * armLen + Math.Max(0, rList.Count - 1) * ringGap + sternL;
            float zCur = -totalZ * 0.5f;
            var worldPts = new List<(float x, float y, float z)>();
            var items = new List<IsoItem>();
            var ringCenters = new List<(string lbl, float zm)>();

            Color spTop = isLight ? ColorTranslator.FromHtml("#d6dfe9") : ColorTranslator.FromHtml("#3c3c42");
            Color spSide = isLight ? ColorTranslator.FromHtml("#9aa9bd") : ColorTranslator.FromHtml("#232327");
            Color spCol = isLight ? ColorTranslator.FromHtml("#728298") : ColorTranslator.FromHtml("#313136");

            void AddSpindle(float r1, float r2, float z1, float z2, bool isCol, bool capF = false, bool capB = false, bool isNose = false)
            {
                float rm = MathF.Max(r1, r2);
                float slope = (r2 - r1) / MathF.Max(0.1f, z2 - z1);
                float nlen = MathF.Sqrt(1f + slope * slope);
                float nz = -slope / nlen;
                foreach (float sx in new[] { -rm, rm }) foreach (float syP in new[] { -rm, rm }) { worldPts.Add((sx, syP, z1)); worldPts.Add((sx, syP, z2)); }
                items.Add(new IsoItem
                {
                    X0 = -rm, Y0 = -rm, Z0 = z1, X1 = rm, Y1 = rm, Z1 = z2,
                    Draw = proj =>
                    {
                        float s1 = r1 * 0.70f, s2 = r2 * 0.70f;
                        (float x, float y)[] v1 = { (-s1, r1), (s1, r1), (r1, s1), (r1, -s1), (s1, -r1), (-s1, -r1), (-r1, -s1), (-r1, s1) };
                        (float x, float y)[] v2 = { (-s2, r2), (s2, r2), (r2, s2), (r2, -s2), (s2, -r2), (-s2, -r2), (-r2, -s2), (-r2, s2) };
                        (float nx, float ny)[] ns = { (0, 1), (0.7f, 0.7f), (1, 0), (0.7f, -0.7f), (0, -1), (-0.7f, -0.7f), (-1, 0), (-0.7f, 0.7f) };
                        using var pe = new Pen(isCol ? spGold : dkEdge, 0.75f * k);
                        if (capF && -vz > 0.001f)
                        {
                            using var cb = new SolidBrush(spSide);
                            var cpF = v1.Select(q => proj(q.x, q.y, z1)).ToArray();
                            g.FillPolygon(cb, cpF); g.DrawPolygon(pe, cpF);
                        }
                        if (capB && vz > 0.001f)
                        {
                            using var cb = new SolidBrush(spSide);
                            var cpB = v2.Select(q => proj(q.x, q.y, z2)).ToArray();
                            g.FillPolygon(cb, cpB); g.DrawPolygon(pe, cpB);
                        }
                        for (int i = 0; i < 8; i++)
                        {
                            int j = (i + 1) % 8;
                            if ((ns[i].nx / nlen) * vx + (ns[i].ny / nlen) * vy + nz * vz <= 0.001f) continue;
                            var poly = new[] { proj(v1[i].x, v1[i].y, z1), proj(v1[j].x, v1[j].y, z1), proj(v2[j].x, v2[j].y, z2), proj(v2[i].x, v2[i].y, z2) };
                            using var fb = new SolidBrush(isCol ? spCol : ns[i].ny > 0.3f ? spTop : spSide);
                            g.FillPolygon(fb, poly); g.DrawPolygon(pe, poly);
                        }
                        if (isCol)
                        {
                            float zm = (z1 + z2) * 0.5f;
                            using var pg = new Pen(spGold, 1.0f * k);
                            for (int i = 0; i < 8; i++)
                            {
                                int j = (i + 1) % 8;
                                if (ns[i].nx * vx + ns[i].ny * vy > 0.001f)
                                    g.DrawLine(pg, proj(v1[i].x, v1[i].y, zm), proj(v1[j].x, v1[j].y, zm));
                            }
                        }
                        if (isNose && vy > 0.01f)
                        {
                            float zCh = z1 + (z2 - z1) * 0.45f;
                            float rCh = r1 + (r2 - r1) * 0.45f + 0.04f;
                            using var pg = new Pen(spGold, 1.4f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round };
                            g.DrawLines(pg, new[] { proj(-0.46f, rCh, zCh + 0.46f), proj(0f, rCh, zCh), proj(0.46f, rCh, zCh + 0.46f) });
                        }
                    }
                });
            }

            void AddClamp(int armIdx, float zm)
            {
                float c1 = spR - 0.05f, c2 = armR0 + 0.06f, hw = 0.24f, hl = 0.28f;
                float x1, y1, x2, y2;
                if (armIdx == 0) { x1 = -hw; y1 = c1; x2 = hw; y2 = c2; }
                else if (armIdx == 1) { x1 = c1; y1 = -hw; x2 = c2; y2 = hw; }
                else if (armIdx == 2) { x1 = -hw; y1 = -c2; x2 = hw; y2 = -c1; }
                else { x1 = -c2; y1 = -hw; x2 = -c1; y2 = hw; }
                items.Add(new IsoItem
                {
                    X0 = x1, Y0 = y1, Z0 = zm - hl, X1 = x2, Y1 = y2, Z1 = zm + hl,
                    Draw = proj => DrawCrate3D(proj, x1, y1, zm - hl, x2, y2, zm + hl, spCol, 0, false, false)
                });
            }

            AddSpindle(0.76f, spR, zCur, zCur + noseL, false, capF: true, isNose: true);
            zCur += noseL;
            float maxArmOuter = armR0 + armDepth;
            const float colGap = 0.22f;
            for (int ri = 0; ri < rList.Count; ri++)
            {
                float rz0 = zCur, rz1 = zCur + armLen, rzMid = (rz0 + rz1) * 0.5f;
                ringCenters.Add(($"R{rList[ri].Key + 1}", rzMid));
                AddSpindle(colR, colR, rz0, rz0 + 0.56f, true, capF: true, capB: true);
                AddSpindle(spR, spR, rz0 + 0.56f, rz1 - 0.56f, false);
                AddSpindle(colR, colR, rz1 - 0.56f, rz1, true, capF: true, capB: true);
                for (int ci = 0; ci < 4; ci++) AddClamp(ci, rzMid);

                var armMap = new Dictionary<(int aIdx, int col), (JsonNode bay, List<int[]> blks)>();
                var arms = rList[ri].Value;
                for (int ai = 0; ai < arms.Count; ai++)
                {
                    var bayNode = arms[ai].b;
                    int rawA = IntVal(bayNode?["arm"], -1);
                    int aIdx = rawA >= 0 ? rawA % 4 : ai % 4;
                    bool hasCol = bayNode?["col"] != null;
                    int col = Math.Max(0, FlightNav.JInt(bayNode?["col"], 0));
                    if (!hasCol)
                    {
                        while (armMap.ContainsKey((aIdx, col))) col++;
                    }
                    if (armMap.TryGetValue((aIdx, col), out var existing))
                        existing.blks.AddRange(arms[ai].blks);
                    else
                        armMap[(aIdx, col)] = (bayNode, new List<int[]>(arms[ai].blks));
                }
                for (int aIdx = 0; aIdx < 4; aIdx++)
                {
                    var cols = armMap.Keys.Where(k2 => k2.aIdx == aIdx).Select(k2 => k2.col).OrderBy(c2 => c2).ToList();
                    if (cols.Count == 0) cols.Add(0);
                    foreach (int col in cols)
                    {
                        float r0 = armR0 + col * (armDepth + colGap);
                        float r1 = r0 + armDepth;
                        maxArmOuter = MathF.Max(maxArmOuter, r1);
                        float bx1, by1, bz1 = rz0 + 0.14f, bx2, by2, bz2 = rz1 - 0.14f;
                        if (aIdx == 0) { bx1 = -armW * 0.5f; by1 = r0; bx2 = armW * 0.5f; by2 = r1; }
                        else if (aIdx == 1) { bx1 = r0; by1 = -armW * 0.5f; bx2 = r1; by2 = armW * 0.5f; }
                        else if (aIdx == 2) { bx1 = -armW * 0.5f; by1 = -r1; bx2 = armW * 0.5f; by2 = -r0; }
                        else { bx1 = -r1; by1 = -armW * 0.5f; bx2 = -r0; by2 = armW * 0.5f; }

                        foreach (float wxP in new[] { bx1, bx2 }) foreach (float wyP in new[] { by1, by2 }) { worldPts.Add((wxP, wyP, bz1)); worldPts.Add((wxP, wyP, bz2)); }
                        if (!armMap.TryGetValue((aIdx, col), out var entry) || entry.blks.Count == 0)
                        {
                            float s1 = bx1, s2 = by1, s3 = bz1, e1 = bx2, e2 = by2, e3 = bz2;
                            int ap = aIdx;
                            items.Add(new IsoItem { X0 = s1, Y0 = s2, Z0 = s3, X1 = e1, Y1 = e2, Z1 = e3, Draw = proj => DrawSlot3D(proj, s1, s2, s3, e1, e2, e3, 0, ap) });
                            continue;
                        }
                        var ablks = entry.blks;
                        void AddArmCrate(float lLo, float lHi, float rLo, float rHi, float zLo, float zHi, Color bCol, int scuVal, bool inStage)
                        {
                            float cx0, cx1, cy0, cy1;
                            if (aIdx == 0) { cx0 = bx1 + (bx2 - bx1) * lLo; cx1 = bx1 + (bx2 - bx1) * lHi; cy0 = by1 + (by2 - by1) * rLo; cy1 = by1 + (by2 - by1) * rHi; }
                            else if (aIdx == 2) { cx0 = bx1 + (bx2 - bx1) * lLo; cx1 = bx1 + (bx2 - bx1) * lHi; cy1 = by2 - (by2 - by1) * rLo; cy0 = by2 - (by2 - by1) * rHi; }
                            else if (aIdx == 1) { cx0 = bx1 + (bx2 - bx1) * rLo; cx1 = bx1 + (bx2 - bx1) * rHi; cy0 = by1 + (by2 - by1) * lLo; cy1 = by1 + (by2 - by1) * lHi; }
                            else { cx1 = bx2 - (bx2 - bx1) * rLo; cx0 = bx2 - (bx2 - bx1) * rHi; cy0 = by1 + (by2 - by1) * lLo; cy1 = by1 + (by2 - by1) * lHi; }
                            float cz0 = bz1 + (bz2 - bz1) * zLo, cz1 = bz1 + (bz2 - bz1) * zHi;
                            float gx = MathF.Min(0.08f, (cx1 - cx0) * 0.16f);
                            float gy = MathF.Min(0.08f, (cy1 - cy0) * 0.16f);
                            float gz = MathF.Min(0.08f, (cz1 - cz0) * 0.16f);
                            float a = cx0 + gx, b_ = cy0 + gy, c_ = cz0 + gz, d = cx1 - gx, e = cy1 - gy, f = cz1 - gz;
                            if (d <= a || e <= b_ || f <= c_) return;
                            items.Add(new IsoItem { X0 = a, Y0 = b_, Z0 = c_, X1 = d, Y1 = e, Z1 = f, Draw = proj => DrawCrate3D(proj, a, b_, c_, d, e, f, bCol, scuVal, !inStage, true) });
                        }
                        if (ablks.Count == 1)
                        {
                            var bl = ablks[0];
                            int stn = bl[8], stepn = bl.Length > 9 ? bl[9] : 0;
                            var bCol = BlockCol(stn, stepn);
                            int ssum = bl[7];
                            int nRad = ssum >= 64 ? 2 : 1, nLat = ssum >= 32 ? 2 : 1;
                            int perScu = Math.Max(1, (int)Math.Round(ssum / (double)(nRad * nLat)));
                            bool inStage = seqAll.Count == 0 || stepIdxOf(stepn) <= effStage;
                            for (int ir = 0; ir < nRad; ir++)
                                for (int il = 0; il < nLat; il++)
                                    AddArmCrate(il / (float)nLat, (il + 1) / (float)nLat, ir / (float)nRad, (ir + 1) / (float)nRad, 0f, 1f, bCol, perScu, inStage);
                        }
                        else
                        {
                            bool hasDistinctGrid = ablks.Select(b2 => (b2[1], b2[2], b2[3])).Distinct().Count() == ablks.Count
                                && ablks.All(b2 => b2[4] > 0 && b2[5] > 0 && b2[6] > 0);
                            if (hasDistinctGrid)
                            {
                                float bayW = MathF.Max(1f, MathF.Max((float)Dbl(entry.bay?["w"]), ablks.Max(b2 => b2[1] + b2[4])));
                                float bayH = MathF.Max(1f, MathF.Max((float)Dbl(entry.bay?["h"]), ablks.Max(b2 => b2[2] + b2[5])));
                                float bayL = MathF.Max(1f, MathF.Max((float)Dbl(entry.bay?["l"]), ablks.Max(b2 => b2[3] + b2[6])));
                                foreach (var bl in ablks)
                                {
                                    int stn = bl[8], stepn = bl.Length > 9 ? bl[9] : 0;
                                    var bCol = BlockCol(stn, stepn);
                                    bool inStage = seqAll.Count == 0 || stepIdxOf(stepn) <= effStage;
                                    AddArmCrate(bl[1] / bayW, (bl[1] + bl[4]) / bayW, bl[2] / bayH, (bl[2] + bl[5]) / bayH, bl[3] / bayL, (bl[3] + bl[6]) / bayL, bCol, bl[7], inStage);
                                }
                            }
                            else
                            {
                                int nLat = ablks.Count >= 2 ? 2 : 1;
                                int nRad = (ablks.Count + nLat - 1) / nLat;
                                for (int bi2 = 0; bi2 < ablks.Count; bi2++)
                                {
                                    var bl = ablks[bi2];
                                    int ir = bi2 / nLat, il = bi2 % nLat;
                                    int stn = bl[8], stepn = bl.Length > 9 ? bl[9] : 0;
                                    var bCol = BlockCol(stn, stepn);
                                    bool inStage = seqAll.Count == 0 || stepIdxOf(stepn) <= effStage;
                                    AddArmCrate(il / (float)nLat, (il + 1) / (float)nLat, ir / (float)nRad, (ir + 1) / (float)nRad, 0f, 1f, bCol, bl[7], inStage);
                                }
                            }
                        }
                    }
                }
                zCur = rz1;
                if (ri + 1 < rList.Count) { AddSpindle(spR, spR, zCur, zCur + ringGap, false); zCur += ringGap; }
            }
            AddSpindle(spR, 0.78f, zCur, zCur + sternL, false, capB: true);
            foreach (var (_, rzm) in ringCenters) worldPts.Add((0f, maxArmOuter + 1.65f, rzm));

            var ptsR = worldPts.Select(wp => Raw3D(wp.x, wp.y, wp.z)).ToList();
            float minX = ptsR.Min(q => q.px), maxX = ptsR.Max(q => q.px), minY = ptsR.Min(q => q.py), maxY = ptsR.Max(q => q.py);
            float spanX = MathF.Max(1f, maxX - minX), spanY = MathF.Max(1f, maxY - minY);
            float scale = MathF.Min((aw - S(16)) / spanX, (ah - S(18)) / spanY);
            float ox = ax + (aw - spanX * scale) * 0.5f - minX * scale, oy = ay + (ah - spanY * scale) * 0.5f - minY * scale;
            PointF ProjH(float wx, float wy, float wz) { var (px, py) = Raw3D(wx, wy, wz); return new PointF(ox + px * scale, oy + py * scale); }

            foreach (var it in TopoSort(items)) it.Draw(ProjH);
            using var bm = new SolidBrush(Color.FromArgb(240, pal.Muted));
            foreach (var (rlbl, rzm) in ringCenters)
            {
                var pt = ProjH(0f, maxArmOuter + 1.45f, rzm);
                g.DrawString(rlbl, f10, bm, new RectangleF(Math.Clamp(pt.X - S(14), ax + 2f, Math.Max(ax + 2f, ax + aw - S(28))), Math.Max(ay + 1f, pt.Y - S(7)), S(28), S(14)), SfCenter);
            }
        }
        else
        {
            // Deck / Multi-Bay / Caterpillar unified 3D ship deck
            var normBays = new List<(int bi, float x, float y, float z, float w, float l, float h, string lbl)>();
            if (kind == "cat")
            {
                bool useRealCat = bays.Select(b => Math.Round(Dbl(b?["z"]), 1)).Distinct().Count() >= 2;
                float zAcc = 0f;
                for (int bi = 0; bi < Math.Min(14, bays.Count); bi++)
                {
                    var b = bays[bi];
                    float bwb = MathF.Max(1f, (float)Dbl(b?["w"]) is > 0 ? (float)Dbl(b?["w"]) : 4f);
                    float blb = MathF.Max(1f, (float)Dbl(b?["l"]) is > 0 ? (float)Dbl(b?["l"]) : 6f);
                    float bhb = MathF.Max(1f, (float)Dbl(b?["h"]) is > 0 ? (float)Dbl(b?["h"]) : Math.Max(2, maxH));
                    float bxb = useRealCat ? (float)Dbl(b?["x"]) : -bwb * 0.5f;
                    float bzb = useRealCat ? (float)Dbl(b?["z"]) : zAcc;
                    if (!useRealCat) zAcc += blb + 1.15f;
                    string mlbl = Str(b?["lbl"], $"M{bi + 1}").Trim();
                    if (!useRealCat && bays.Count == 5) mlbl = bi == 0 ? "NOSE" : $"M{5 - bi}";
                    normBays.Add((bi, bxb, 0f, bzb, bwb, blb, bhb, mlbl));
                }
            }
            else
            {
                bool samePos = bays.Count > 1 && bays.Select(b => (Math.Round(Dbl(b?["x"]), 1), Math.Round(Dbl(b?["z"]), 1), IntVal(b?["lvl"]))).Distinct().Count() <= 1;
                float xAcc = 0f;
                for (int bi = 0; bi < Math.Min(24, bays.Count); bi++)
                {
                    var b = bays[bi];
                    float bwb = MathF.Max(1f, (float)Dbl(b?["w"]) is > 0 ? (float)Dbl(b?["w"]) : 4f);
                    float blb = MathF.Max(1f, (float)Dbl(b?["l"]) is > 0 ? (float)Dbl(b?["l"]) : 6f);
                    float bhb = MathF.Max(1f, (float)Dbl(b?["h"]) is > 0 ? (float)Dbl(b?["h"]) : Math.Max(2, maxH));
                    float bxb = samePos ? xAcc : (float)Dbl(b?["x"]);
                    float bzb = samePos ? 0f : (float)Dbl(b?["z"]);
                    float byb = IntVal(b?["lvl"]) * 3.0f;
                    if (samePos) xAcc += bwb + 1.2f;
                    normBays.Add((bi, bxb, byb, bzb, bwb, blb, bhb, Str(b?["lbl"], $"B{bi + 1}")));
                }
            }
            if (normBays.Count == 0) normBays.Add((0, 0f, 0f, 0f, 4f, 6f, 2f, "Main"));

            float bxMin = normBays.Min(b => b.x), bxMax = normBays.Max(b => b.x + b.w);
            float bzMin = normBays.Min(b => b.z), bzMax = normBays.Max(b => b.z + b.l);
            float cxW = (bxMin + bxMax) * 0.5f, czW = (bzMin + bzMax) * 0.5f;
            for (int i = 0; i < normBays.Count; i++)
            {
                var b = normBays[i];
                normBays[i] = (b.bi, b.x - cxW, b.y, b.z - czW, b.w, b.l, b.h, b.lbl);
            }
            float spanW = MathF.Max(2f, bxMax - bxMin), spanL = MathF.Max(2f, bzMax - bzMin);
            float padX = MathF.Max(kind == "cat" ? 1.35f : 1.0f, MathF.Min(1.7f, spanW * 0.22f));
            float padF = MathF.Max(2.05f, MathF.Min(2.75f, spanL * 0.19f));
            float padB = MathF.Max(1.35f, MathF.Min(2.0f, spanL * 0.14f));
            float dx1 = -spanW * 0.5f - padX, dx2 = spanW * 0.5f + padX;
            float dz1 = -spanL * 0.5f - padF, dz2 = spanL * 0.5f + padB;
            float dyTop = -0.26f, dyBot = -0.62f;

            float chF = MathF.Min(MathF.Min(1.35f, MathF.Min((dx2 - dx1) * 0.14f, (dz2 - dz1) * 0.11f)) * 1.35f, (dx2 - dx1) * 0.22f);
            float chB = MathF.Min(1.35f, MathF.Min((dx2 - dx1) * 0.14f, (dz2 - dz1) * 0.11f)) * 0.72f;
            (float x, float z)[] hullV = {
                (dx1 + chF, dz1), (dx2 - chF, dz1), (dx2, dz1 + chF), (dx2, dz2 - chB),
                (dx2 - chB, dz2), (dx1 + chB, dz2), (dx1, dz2 - chB), (dx1, dz1 + chF),
            };
            var fitPts = new List<(float px, float py)>();
            foreach (var (vx0, vz0) in hullV) { fitPts.Add(Raw3D(vx0, dyTop, vz0)); fitPts.Add(Raw3D(vx0, dyBot, vz0)); }
            foreach (var b in normBays)
                foreach (float cx0 in new[] { b.x, b.x + b.w })
                    foreach (float cz0 in new[] { b.z, b.z + b.l })
                        fitPts.Add(Raw3D(cx0, b.y + b.h, cz0));
            float minX = fitPts.Min(q => q.px), maxX = fitPts.Max(q => q.px), minY = fitPts.Min(q => q.py), maxY = fitPts.Max(q => q.py);
            float spanX = MathF.Max(1f, maxX - minX), spanY = MathF.Max(1f, maxY - minY);
            float scale = MathF.Min((aw - S(14)) / spanX, (ah - S(14)) / spanY);
            float ox = ax + (aw - spanX * scale) * 0.5f - minX * scale, oy = ay + (ah - spanY * scale) * 0.5f - minY * scale;
            PointF ProjD(float wx, float wy, float wz) { var (px, py) = Raw3D(wx, wy, wz); return new PointF(ox + px * scale, oy + py * scale); }

            // Extruded hull deck
            var topP = hullV.Select(v => ProjD(v.x, dyTop, v.z)).ToArray();
            var botP = hullV.Select(v => ProjD(v.x, dyBot, v.z)).ToArray();
            using (var pe = new Pen(dkEdge, 0.8f * k))
            {
                for (int i = 0; i < hullV.Length; i++)
                {
                    int ni = (i + 1) % hullV.Length;
                    float ex = hullV[ni].x - hullV[i].x, ez = hullV[ni].z - hullV[i].z;
                    float elen = MathF.Sqrt(ex * ex + ez * ez); if (elen < 1e-4f) elen = 1f;
                    float nxe = ez / elen, nze = -ex / elen;
                    if (nxe * sy + nze * cyw > 0.001f)
                    {
                        using var rb = new SolidBrush((-nxe * 0.65f + nze * 0.75f) >= 0f ? dkRimL : dkRimR);
                        g.FillPolygon(rb, new[] { topP[i], topP[ni], botP[ni], botP[i] });
                        g.DrawPolygon(pe, new[] { topP[i], topP[ni], botP[ni], botP[i] });
                    }
                }
                using var dtb = new SolidBrush(dkTop);
                g.FillPolygon(dtb, topP);
                g.DrawPolygon(pe, topP);
            }
            // Inner technical frame + Caterpillar cross-bulkheads
            using (var pIn = new Pen(dkIn, 0.75f * k))
            {
                float ix1 = dx1 + 0.42f, ix2 = dx2 - 0.42f, iz1 = dz1 + 0.42f, iz2 = dz2 - 0.42f;
                g.DrawPolygon(pIn, new[] { ProjD(ix1, dyTop + 0.01f, iz1), ProjD(ix2, dyTop + 0.01f, iz1), ProjD(ix2, dyTop + 0.01f, iz2), ProjD(ix1, dyTop + 0.01f, iz2) });
            }
            if (kind == "cat" && normBays.Count > 1)
            {
                using var pBk = new Pen(dkBulk, 1.15f * k);
                var sortedZ = normBays.OrderBy(b => b.z).ToList();
                for (int i = 0; i + 1 < sortedZ.Count; i++)
                {
                    float bzMid = (sortedZ[i].z + sortedZ[i].l + sortedZ[i + 1].z) * 0.5f;
                    g.DrawLine(pBk, ProjD(dx1 + 0.35f, dyTop + 0.02f, bzMid), ProjD(dx2 - 0.35f, dyTop + 0.02f, bzMid));
                }
            }

            // Gold bow chevrons (-Z) + emerald ramp stripes (+Z)
            float bwC = MathF.Min(1.25f, MathF.Max(0.55f, (dx2 - dx1) * 0.13f));
            float bhC = MathF.Min(0.58f, MathF.Max(0.30f, bwC * 0.52f));
            using (var pg = new Pen(spGold, 1.5f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round })
            {
                g.DrawLines(pg, new[] { ProjD(-bwC, dyTop + 0.02f, dz1 + 0.42f + bhC), ProjD(0f, dyTop + 0.02f, dz1 + 0.42f), ProjD(bwC, dyTop + 0.02f, dz1 + 0.42f + bhC) });
                g.DrawLines(pg, new[] { ProjD(-bwC * 0.68f, dyTop + 0.02f, dz1 + 0.78f + bhC * 0.68f), ProjD(0f, dyTop + 0.02f, dz1 + 0.78f), ProjD(bwC * 0.68f, dyTop + 0.02f, dz1 + 0.78f + bhC * 0.68f) });
            }
            float rwR = MathF.Min((dx2 - dx1) * 0.32f, 3.8f);
            using (var prm = new Pen(dkRamp, 1.4f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round })
            {
                g.DrawLine(prm, ProjD(-rwR, dyTop + 0.02f, dz2 - 0.38f), ProjD(rwR, dyTop + 0.02f, dz2 - 0.38f));
                g.DrawLine(prm, ProjD(-rwR * 0.74f, dyTop + 0.02f, dz2 - 0.66f), ProjD(rwR * 0.74f, dyTop + 0.02f, dz2 - 0.66f));
            }

            // Bay floors, 1-SCU floor grids, brackets & 3D crates
            var crateItems = new List<IsoItem>();
            using var bFl = new SolidBrush(bflTop);
            using var pFlEdge = new Pen(bflEdge, 0.8f * k);
            using var pFlGrid = new Pen(bflGrid, 0.65f * k);
            using var pFlBrk = new Pen(bflBrk, 1.2f * k);
            foreach (var b in normBays)
            {
                var flQ = new[] { ProjD(b.x, b.y, b.z), ProjD(b.x + b.w, b.y, b.z), ProjD(b.x + b.w, b.y, b.z + b.l), ProjD(b.x, b.y, b.z + b.l) };
                g.FillPolygon(bFl, flQ); g.DrawPolygon(pFlEdge, flQ);
                for (int gi = 1; gi < (int)b.w; gi++) g.DrawLine(pFlGrid, ProjD(b.x + gi, b.y + 0.01f, b.z), ProjD(b.x + gi, b.y + 0.01f, b.z + b.l));
                for (int gj = 1; gj < (int)b.l; gj++) g.DrawLine(pFlGrid, ProjD(b.x, b.y + 0.01f, b.z + gj), ProjD(b.x + b.w, b.y + 0.01f, b.z + gj));
                float blF = MathF.Min(0.45f, MathF.Min(b.w * 0.25f, b.l * 0.25f));
                foreach (var (cxE, sxD) in new[] { (b.x, blF), (b.x + b.w, -blF) })
                    foreach (var (czE, szD) in new[] { (b.z, blF), (b.z + b.l, -blF) })
                        g.DrawLines(pFlBrk, new[] { ProjD(cxE + sxD, b.y + 0.02f, czE), ProjD(cxE, b.y + 0.02f, czE), ProjD(cxE, b.y + 0.02f, czE + szD) });

                if (!byBay.TryGetValue(b.bi, out var bblks) || bblks.Count == 0)
                {
                    float a = b.x, b_ = b.y, c_ = b.z, d = b.x + b.w, e = b.y + b.h, f = b.z + b.l;
                    int scuE = (int)Math.Round(b.w * b.h * b.l);
                    crateItems.Add(new IsoItem { X0 = a, Y0 = b_, Z0 = c_, X1 = d, Y1 = e, Z1 = f, Draw = proj => DrawSlot3D(proj, a, b_, c_, d, e, f, scuE) });
                }
                else
                {
                    const float gapU = 0.06f;
                    foreach (var bl in bblks)
                    {
                        float kx0 = b.x + bl[1] + gapU, ky0 = b.y + bl[2] + 0.02f, kz0 = b.z + bl[3] + gapU;
                        float kx1 = b.x + bl[1] + bl[4] - gapU, ky1 = b.y + bl[2] + bl[5] - 0.05f, kz1 = b.z + bl[3] + bl[6] - gapU;
                        if (kx1 <= kx0 || ky1 <= ky0 || kz1 <= kz0) continue;
                        int stepK = bl.Length > 9 ? bl[9] : 1;
                        bool inL = seqAll.Count == 0 || stepIdxOf(stepK) <= effStage;
                        var colB = BlockCol(bl[8], stepK);
                        int sv = bl[7];
                        float a = kx0, b_ = ky0, c_ = kz0, d = kx1, e = ky1, f = kz1;
                        crateItems.Add(new IsoItem { X0 = a, Y0 = b_, Z0 = c_, X1 = d, Y1 = e, Z1 = f, Draw = proj => DrawCrate3D(proj, a, b_, c_, d, e, f, colB, sv, !inL, false) });
                    }
                }
            }
            foreach (var it in TopoSort(crateItems)) it.Draw(ProjD);
            if (kind == "cat")
            {
                using var bml = new SolidBrush(Color.FromArgb(225, pal.Dim));
                foreach (var b in normBays)
                {
                    var pt = ProjD(dx1 + 0.12f, dyTop + 0.05f, b.z + b.l * 0.5f);
                    g.DrawString(b.lbl, f10, bml, new RectangleF(Math.Clamp(pt.X - S(16), ax + 2f, Math.Max(ax + 2f, ax + aw - S(32))), Math.Clamp(pt.Y - S(7), ay + 2f, Math.Max(ay + 2f, ay + ah - S(16))), S(32), S(14)), SfCenter);
                }
            }
        }

        // Bottom-left mini orientation legend (BOW / RAMP)
        int legY = gh - S(16);
        using (var pg = new Pen(spGold, 1.4f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round })
            g.DrawLines(pg, new[] { new PointF(S(10), legY + S(7)), new PointF(S(14), legY + S(3)), new PointF(S(18), legY + S(7)) });
        string bowT = T("ov_bow").Replace("▲", "").Trim();
        using (var bd = new SolidBrush(Color.FromArgb(240, pal.Dim)))
        {
            g.DrawString(bowT, f10, bd, new RectangleF(S(21), legY - S(1), S(42), S(14)), SfLeft);
            if (kind != "hull")
            {
                int rmpX = S(22) + (int)Math.Ceiling(g.MeasureString(bowT, f10, 400, StringFormat.GenericTypographic).Width) + S(8);
                using var pr = new Pen(dkRamp, 2.0f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round };
                g.DrawLine(pr, rmpX, legY + S(5), rmpX + S(9), legY + S(5));
                string rmpT = T("ov_ramp").Replace("▼", "").Trim();
                g.DrawString(rmpT, f10, bd, new RectangleF(rmpX + S(13), legY - S(1), S(56), S(14)), SfLeft);
            }
        }

        g.Restore(savedClip);
        using (var pOut = new Pen(Color.FromArgb(252, pal.Line2), 1f)) g.DrawPath(pOut, stagePath);
        return bmp;
        }
        catch { bmp.Dispose(); throw; }
    }

    protected override void OnMouseDown(MouseEventArgs e)
    {
        base.OnMouseDown(e);
        if (EffLocked() || e.Button != MouseButtons.Left) return;
        var pt = new Point(e.X - oledShiftX, e.Y - oledShiftY);
        foreach (var (r, cmd, id) in hits)
        {
            if (r.Contains(pt))
            {
                if (cmd == "picker") TogglePicker();
                else if (cmd == "grid_toggle") { gridManual = !gridManual; lastLayoutKey = null; Relayout(); }
                else if (cmd == "grid_stage") { gridStage = int.TryParse(id, out var si) ? si : 0; gridStageManual = true; InvalidateGridCache(); lastLayoutKey = null; Relayout(); }
                else if (cmd == "grid_cam") { gridCam = (gridCam + 1) % 3; InvalidateGridCache(); RenderLayered(); }
                else Command?.Invoke(cmd, id);
                return;
            }
        }
        var before = Location;
        ReleaseCapture();
        SendMessage(Handle, 0xA1, (IntPtr)2, IntPtr.Zero);
        if (IsDisposed || Disposing || !IsHandleCreated) return;
        if (Math.Abs(Left - before.X) >= 3 || Math.Abs(Top - before.Y) >= 3) Moved2?.Invoke();
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        if (EffLocked()) return;
        var pt = new Point(e.X - oledShiftX, e.Y - oledShiftY);
        Cursor = hits.Any(h => h.r.Contains(pt)) ? Cursors.Hand : Cursors.SizeAll;
    }
}

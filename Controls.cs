using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;

namespace CargoDeckScanner;

readonly struct AppPal
{
    public readonly bool IsLight;
    public readonly Color Bg, BgIn, Panel, Panel2, Panel3, Line, Line2, Text, Muted, Dim, Accent, AccFg, Good, Bad, Warn, Info, KnobOff;
    public AppPal(bool light)
    {
        IsLight = light;
        if (light)
        {
            Bg = H("#f2f5f9"); BgIn = H("#e9eef5"); Panel = H("#ffffff"); Panel2 = H("#e4eaf2"); Panel3 = H("#d8e0ec");
            Line = H("#d4dce7"); Line2 = H("#b8c4d4"); Text = H("#0d1117"); Muted = H("#475569"); Dim = H("#556479");
            Accent = H("#9a5a06"); AccFg = H("#ffffff"); Good = H("#0c7540"); Bad = H("#c23030"); Warn = H("#9a4a08");
            Info = H("#255d78"); KnobOff = H("#ffffff");
        }
        else
        {
            Bg = H("#070708"); BgIn = H("#0c0c0d"); Panel = H("#101012"); Panel2 = H("#161619"); Panel3 = H("#1e1e22");
            Line = H("#202024"); Line2 = H("#2e2e34"); Text = H("#f3f3f4"); Muted = H("#b2b2ba"); Dim = H("#86868f");
            Accent = H("#e2a84b"); AccFg = H("#070708"); Good = H("#38c97a"); Bad = H("#e05a5a"); Warn = H("#fbbf24");
            Info = H("#84b6cc"); KnobOff = H("#f3f3f4");
        }
    }
    static Color H(string s) => ColorTranslator.FromHtml(s);
    public static readonly AppPal Dark = new(false);
    public static readonly AppPal Light = new(true);
    public static AppPal Of(bool light) => light ? Light : Dark;
}

// Schalter im Flight Deck Stil, gut sichtbar an und aus (Dark & ROG White)
class Toggle : Control
{
    bool _checked, _hover;
    public bool LightTheme { get; set; }
    public Color OnColor { get; set; } = Color.FromArgb(0xe2, 0xa8, 0x4b);
    public Color OffColor { get; set; } = Color.FromArgb(0x2e, 0x2e, 0x34);
    public event EventHandler CheckedChanged;

    public Toggle()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw | ControlStyles.Selectable, true);
        Cursor = Cursors.Hand; TabStop = true;
    }

    public bool Checked
    {
        get => _checked;
        set { if (_checked == value) return; _checked = value; Invalidate(); CheckedChanged?.Invoke(this, EventArgs.Empty); }
    }

    float K => DeviceDpi / 96f;

    public Size Measure() => Measure(K);
    public Size Measure(float scale)
    {
        float k = scale > 0.1f ? scale : K;
        if (string.IsNullOrEmpty(Text))
            return new Size((int)Math.Ceiling(44 * k), (int)Math.Ceiling(24 * k));
        var ts = TextRenderer.MeasureText(Text ?? "", Font);
        return new Size((int)Math.Ceiling(50 * k) + ts.Width + 6, Math.Max((int)Math.Ceiling(26 * k), ts.Height + 6));
    }

    protected override void OnTextChanged(EventArgs e) { base.OnTextChanged(e); Invalidate(); }
    protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = false; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnClick(EventArgs e) { Focus(); Checked = !Checked; base.OnClick(e); }
    protected override void OnKeyDown(KeyEventArgs e) { if (e.KeyCode == Keys.Space) { Checked = !Checked; e.Handled = true; e.SuppressKeyPress = true; } base.OnKeyDown(e); }
    protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
    protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
    protected override void OnChangeUICues(UICuesEventArgs e) { Invalidate(); base.OnChangeUICues(e); }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));
        var pal = AppPal.Of(LightTheme);
        float k = K, ox = 1.5f * k, w = 38 * k, h = 20 * k, y = (Height - h) / 2f;
        using (var path = Pill(new RectangleF(ox, y, w, h)))
        {
            var offBg = _hover ? (LightTheme ? Color.FromArgb(0xc2, 0xcf, 0xe0) : Color.FromArgb(0x3a, 0x3a, 0x42)) : OffColor;
            using var b = new SolidBrush(_checked ? OnColor : offBg);
            g.FillPath(b, path);
            using var bd = new Pen(_checked ? OnColor : pal.Line2, 1f);
            g.DrawPath(bd, path);
            if (Focused && ShowFocusCues) { using var p = new Pen(Color.FromArgb(140, OnColor), 1.5f * k); g.DrawPath(p, path); }
        }
        float d = Math.Max(4f, h - 6 * k), x = _checked ? ox + w - d - 3 * k : ox + 3 * k;
        using (var kb = new SolidBrush(_checked ? pal.AccFg : pal.KnobOff))
            g.FillEllipse(kb, x, y + 3 * k, d, d);
        if (!string.IsNullOrEmpty(Text))
        {
            int tx = (int)(ox + w + 10 * k);
            if (Width > tx)
                TextRenderer.DrawText(g, Text, Font, new Rectangle(tx, 0, Width - tx, Height), ForeColor, TextFormatFlags.VerticalCenter | TextFormatFlags.Left | TextFormatFlags.EndEllipsis);
        }
    }

    static GraphicsPath Pill(RectangleF r)
    {
        var p = new GraphicsPath();
        float d = Math.Min(r.Height, r.Width);
        if (d < 1) { p.AddRectangle(r); return p; }
        p.AddArc(r.X, r.Y, d, d, 90, 180);
        p.AddArc(r.Right - d, r.Y, d, d, 270, 180);
        p.CloseFigure();
        return p;
    }
}

// Flache Karte mit ruhigem 1px-Rahmen im LOCKED Flight-Deck-Stil (12 px Radius, ohne Glow)
class CardPanel : Panel
{
    public Color LineColor { get; set; } = Color.FromArgb(0x20, 0x20, 0x24);
    public Color Fill { get; set; } = Color.FromArgb(0x10, 0x10, 0x12);
    public int Radius { get; set; } = 12;
    public CardPanel() { SetStyle(ControlStyles.OptimizedDoubleBuffer | ControlStyles.AllPaintingInWmPaint | ControlStyles.ResizeRedraw | ControlStyles.UserPaint, true); }
    float K => DeviceDpi / 96f;
    protected override void OnPaintBackground(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent?.BackColor ?? BackColor);
        using var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), Radius * K);
        using (var b = new SolidBrush(Fill)) g.FillPath(b, path);
        using (var p = new Pen(LineColor)) g.DrawPath(p, path);
    }
}

// Wortmarke Cargo Deck in einem Stück, die Lücke ist wie auf der Website fest 4 px.
class Wordmark : Control
{
    const TextFormatFlags Flags = TextFormatFlags.NoPadding | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix;
    public Color Accent { get; set; } = Color.FromArgb(0xe2, 0xa8, 0x4b);

    public Wordmark()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
        SetStyle(ControlStyles.Selectable, false);
        TabStop = false; AccessibleRole = AccessibleRole.StaticText; AccessibleName = "Cargo Deck";
    }

    static Size Measure(IDeviceContext dc, string s, Font f) => TextRenderer.MeasureText(dc, s, f, Size.Empty, Flags);
    public static int Gap(float k) => (int)Math.Round(4 * k);
    public Size Measure(IDeviceContext dc, float k)
    {
        var a = Measure(dc, "Cargo", Font); var b = Measure(dc, "Deck", Font);
        return new Size(a.Width + Gap(k) + b.Width + 2, Math.Max(a.Height, b.Height));
    }

    float K => DeviceDpi / 96f;
    protected override void OnPaint(PaintEventArgs e)
    {
        e.Graphics.Clear(BackColor);
        int wCargo = Measure(e.Graphics, "Cargo", Font).Width;
        TextRenderer.DrawText(e.Graphics, "Cargo", Font, new Point(0, 0), ForeColor, Flags);
        TextRenderer.DrawText(e.Graphics, "Deck", Font, new Point(wCargo + Gap(K), 0), Accent, Flags);
    }
}

// 2x2 CargoDeck Grid-Logo (scharf bei jedem DPI, identisch zu Website & Linux)
class LogoMark : Control
{
    public bool LightTheme { get; set; }
    public LogoMark()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
        SetStyle(ControlStyles.Selectable, false);
        TabStop = false; AccessibleRole = AccessibleRole.StaticText; AccessibleName = "Cargo Deck";
    }
    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent?.BackColor ?? BackColor);
        var pal = AppPal.Of(LightTheme);
        float w = Width, h = Height, rad = w * 0.22f;
        using (var bg = Ui.Round(new RectangleF(0.5f, 0.5f, w - 1f, h - 1f), rad))
        {
            using var b = new SolidBrush(pal.Panel); g.FillPath(b, bg);
            using var p = new Pen(pal.Line2, 1f); g.DrawPath(p, bg);
        }
        float pad = w * 0.20f, gap = w * 0.08f, cell = (w - pad * 2f - gap) / 2f, r = Math.Max(1.5f, cell * 0.22f);
        using var bText = new SolidBrush(pal.Text);
        using var bAcc = new SolidBrush(pal.Accent);
        using var pOut = new Pen(Color.FromArgb(110, pal.Text), Math.Max(1f, w * 0.045f));
        void Cell(float cx, float cy, Brush br, Pen pn)
        {
            float ins = pn != null ? pn.Width / 2f : 0f;
            using var cp = Ui.Round(new RectangleF(cx + ins, cy + ins, Math.Max(1f, cell - ins * 2f), Math.Max(1f, cell - ins * 2f)), r);
            if (br != null) g.FillPath(br, cp);
            if (pn != null) g.DrawPath(pn, cp);
        }
        Cell(pad, pad, bText, null);
        Cell(pad + cell + gap, pad, bAcc, null);
        Cell(pad, pad + cell + gap, bText, null);
        Cell(pad + cell + gap, pad + cell + gap, null, pOut);
    }
}

// Zahlenfeld mit eigenen Pfeilen (8 px Radius, Dark & ROG White)
class NumBox : Control
{
    int _val, _hover = -1;
    string _typed;
    public int Minimum { get; set; }
    public int Maximum { get; set; } = 100;
    public Color Fill { get; set; } = Color.FromArgb(0x0c, 0x0c, 0x0d);
    public Color Line { get; set; } = Color.FromArgb(0x2e, 0x2e, 0x34);
    public Color Accent { get; set; } = Color.FromArgb(0xe2, 0xa8, 0x4b);
    public Color Muted { get; set; } = Color.FromArgb(0x86, 0x86, 0x8f);
    public event EventHandler ValueChanged;

    public NumBox()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw | ControlStyles.Selectable, true);
        SetStyle(ControlStyles.StandardDoubleClick, false);
        TabStop = true; AccessibleRole = AccessibleRole.SpinButton;
    }

    public int Value
    {
        get => _val;
        set
        {
            _typed = null;
            value = Math.Clamp(value, Minimum, Math.Max(Minimum, Maximum));
            if (_val == value) { Invalidate(); return; }
            _val = value; AccessibleDescription = value.ToString(); Invalidate(); ValueChanged?.Invoke(this, EventArgs.Empty);
        }
    }

    public void Commit() => CommitTyped();

    float K => DeviceDpi / 96f;
    int ArrowX => Width - (int)(18 * K);
    int Zone(Point p) => p.X < ArrowX ? 0 : p.Y < Height / 2 ? 1 : 2;
    void Step(int d) { CommitTyped(); Value = _val + d; }

    void CommitTyped()
    {
        if (_typed == null) return;
        string t = _typed;
        _typed = null;
        if (int.TryParse(t, out var v)) Value = v;
        else Invalidate();
    }

    protected override void OnMouseMove(MouseEventArgs e) { var h = Zone(e.Location); if (h != _hover) { _hover = h; Cursor = h == 0 ? Cursors.IBeam : Cursors.Hand; Invalidate(); } base.OnMouseMove(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = -1; Cursor = Cursors.Default; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnMouseDown(MouseEventArgs e) { Focus(); if (e.Button == MouseButtons.Left) { int z = Zone(e.Location); if (z > 0) Step(z == 1 ? 1 : -1); } base.OnMouseDown(e); }
    protected override void OnMouseWheel(MouseEventArgs e) { Step(Math.Sign(e.Delta)); if (e is HandledMouseEventArgs h) h.Handled = true; base.OnMouseWheel(e); }
    protected override void OnGotFocus(EventArgs e) { _typed = null; Invalidate(); base.OnGotFocus(e); }
    protected override void OnLostFocus(EventArgs e) { CommitTyped(); Invalidate(); base.OnLostFocus(e); }
    protected override bool IsInputKey(Keys keyData) => keyData is Keys.Up or Keys.Down or Keys.Delete || base.IsInputKey(keyData);
    protected override void OnKeyDown(KeyEventArgs e)
    {
        if (e.KeyCode == Keys.Up) { Step(1); e.Handled = true; }
        else if (e.KeyCode == Keys.Down) { Step(-1); e.Handled = true; }
        else if (e.KeyCode == Keys.Delete) { _typed = ""; Invalidate(); e.Handled = true; }
        else if (e.KeyCode == Keys.Enter) { CommitTyped(); e.Handled = true; e.SuppressKeyPress = true; }
        else if (e.KeyCode == Keys.Escape) { _typed = null; Invalidate(); e.Handled = true; }
        base.OnKeyDown(e);
    }
    protected override void OnKeyPress(KeyPressEventArgs e)
    {
        if (e.KeyChar is >= '0' and <= '9')
        {
            var t = (_typed ?? "") + e.KeyChar;
            if (t.Length > Maximum.ToString().Length) t = t[^1..];
            _typed = t;
            Invalidate();
            e.Handled = true;
        }
        else if (e.KeyChar == '\b')
        {
            var cur = _typed ?? _val.ToString();
            _typed = cur.Length > 0 ? cur[..^1] : "";
            Invalidate();
            e.Handled = true;
        }
        base.OnKeyPress(e);
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));
        float k = K;
        using (var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), 8 * k))
        {
            using var b = new SolidBrush(Fill); g.FillPath(b, path);
            using var p = new Pen(Focused ? Accent : Line); g.DrawPath(p, path);
        }
        string disp = _typed ?? _val.ToString();
        TextRenderer.DrawText(g, disp, Font, new Rectangle((int)(4 * k), 0, ArrowX - (int)(4 * k), Height), ForeColor,
            TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
        float cx = ArrowX + 8 * k, cy = (Height - 1) / 2f, w = 3 * k;
        for (int i = 1; i <= 2; i++)
        {
            using var p = new Pen(_hover == i ? Accent : Muted, 1.4f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round };
            float s = i == 1 ? -1 : 1, y = cy + s * 3f * k;
            g.DrawLines(p, new[] { new PointF(cx - w, y), new PointF(cx, y + s * w), new PointF(cx + w, y) });
        }
    }
}

// Kompakte neutrale Status- oder Tasten-Kapsel (6px Radius, immer neutrale Fläche nach DESIGN_SYSTEM §1)
class PillBadge : Control
{
    public Color Fill { get; set; } = Color.FromArgb(0x16, 0x16, 0x19);
    public Color Border { get; set; } = Color.FromArgb(0x2e, 0x2e, 0x34);
    public int Radius { get; set; } = 6;
    public PillBadge()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw, true);
        SetStyle(ControlStyles.Selectable, false);
        TabStop = false; AccessibleRole = AccessibleRole.StaticText;
    }
    float K => DeviceDpi / 96f;
    protected override void OnTextChanged(EventArgs e) { base.OnTextChanged(e); Invalidate(); }
    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));
        using var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), Radius * K);
        using (var b = new SolidBrush(Fill)) g.FillPath(b, path);
        using (var p = new Pen(Border)) g.DrawPath(p, path);
        TextRenderer.DrawText(g, Text, Font, new Rectangle(0, 0, Width, Height), ForeColor, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
    }
}

// LOCKED Schritt-Kreis (24x24px, neutrale Füllung, 1px Rahmen, goldene Ziffer, exakt mittig)
class StepBadge : Control
{
    public Color Fill { get; set; } = Color.FromArgb(0x10, 0x10, 0x12);
    public Color Border { get; set; } = Color.FromArgb(0x2e, 0x2e, 0x34);
    public StepBadge()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw, true);
        SetStyle(ControlStyles.Selectable, false);
        TabStop = false; AccessibleRole = AccessibleRole.StaticText;
    }
    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));
        float d = Math.Min(Width, Height) - 1.5f;
        float ox = (Width - d) / 2f, oy = (Height - d) / 2f;
        using (var b = new SolidBrush(Fill)) g.FillEllipse(b, ox, oy, d, d);
        using (var p = new Pen(Border, 1f)) g.DrawEllipse(p, ox, oy, d, d);
        TextRenderer.DrawText(g, Text, Font, new Rectangle(0, 0, Width, Height), ForeColor, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
    }
}

static class Ui
{
    public static GraphicsPath Round(RectangleF r, float rad)
    {
        var p = new GraphicsPath();
        if (r.Width <= 0 || r.Height <= 0) { p.AddRectangle(r); return p; }
        float d = Math.Min(rad * 2, Math.Min(r.Width, r.Height));
        if (d < 1) { p.AddRectangle(r); return p; }
        p.AddArc(r.X, r.Y, d, d, 180, 90);
        p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
        p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
        p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
        p.CloseFigure();
        return p;
    }

    // Saubere Vektor-Icons (immer mathematisch mittig, scharf bei jedem DPI)
    public static void DrawIcon(Graphics g, string kind, float cx, float cy, float k, Color col, bool filled = false)
    {
        if (string.IsNullOrEmpty(kind)) return;
        using var pen = new Pen(col, 1.55f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round };
        using var brush = new SolidBrush(col);
        switch (kind)
        {
            case "pin":
            {
                var head = new PointF[]
                {
                    new(cx - 3.6f * k, cy - 5.2f * k), new(cx + 3.6f * k, cy - 5.2f * k),
                    new(cx + 2.4f * k, cy - 0.8f * k), new(cx + 4.8f * k, cy + 1.5f * k),
                    new(cx - 4.8f * k, cy + 1.5f * k), new(cx - 2.4f * k, cy - 0.8f * k),
                };
                if (filled) { using var fb = new SolidBrush(Color.FromArgb(64, col)); g.FillPolygon(fb, head); }
                g.DrawPolygon(pen, head);
                g.DrawLine(pen, cx, cy + 1.6f * k, cx, cy + 5.8f * k);
                break;
            }
            case "compact":
            {
                using var outer = Round(new RectangleF(cx - 5.5f * k, cy - 5.2f * k, 11f * k, 10.4f * k), 2f * k);
                g.DrawPath(pen, outer);
                using var inner = Round(new RectangleF(cx + 0.3f * k, cy + 0.1f * k, 4.0f * k, 3.8f * k), 1f * k);
                g.FillPath(brush, inner);
                g.DrawLine(pen, cx - 3.2f * k, cy - 2.8f * k, cx - 0.8f * k, cy - 0.4f * k);
                break;
            }
            case "expand":
            {
                using var outer = Round(new RectangleF(cx - 5.5f * k, cy - 5.2f * k, 11f * k, 10.4f * k), 2f * k);
                g.DrawPath(pen, outer);
                g.DrawLine(pen, cx - 2.6f * k, cy + 2.4f * k, cx + 2.8f * k, cy - 2.8f * k);
                g.DrawLines(pen, new PointF[] { new(cx + 0.1f * k, cy - 2.8f * k), new(cx + 2.8f * k, cy - 2.8f * k), new(cx + 2.8f * k, cy - 0.1f * k) });
                break;
            }
            case "sun":
            {
                float r = 2.8f * k;
                g.DrawEllipse(pen, cx - r, cy - r, r * 2, r * 2);
                for (int i = 0; i < 8; i++)
                {
                    double a = i * Math.PI / 4.0;
                    g.DrawLine(pen, cx + (float)Math.Cos(a) * 4.6f * k, cy + (float)Math.Sin(a) * 4.6f * k,
                        cx + (float)Math.Cos(a) * 6.2f * k, cy + (float)Math.Sin(a) * 6.2f * k);
                }
                break;
            }
            case "moon":
            {
                using var path = new GraphicsPath();
                path.AddArc(cx - 5.2f * k, cy - 5.2f * k, 10.4f * k, 10.4f * k, 35, 250);
                path.AddArc(cx - 2.2f * k, cy - 6.0f * k, 8.8f * k, 8.8f * k, 240, -165);
                path.CloseFigure();
                g.DrawPath(pen, path);
                break;
            }
            case "overview":
            {
                float s = 4.4f * k, g2 = 1.6f * k;
                using var r1 = Round(new RectangleF(cx - s - g2 * 0.5f, cy - s - g2 * 0.5f, s, s), 1.2f * k);
                using var r2 = Round(new RectangleF(cx + g2 * 0.5f, cy - s - g2 * 0.5f, s, s), 1.2f * k);
                using var r3 = Round(new RectangleF(cx - s - g2 * 0.5f, cy + g2 * 0.5f, s, s), 1.2f * k);
                using var r4 = Round(new RectangleF(cx + g2 * 0.5f, cy + g2 * 0.5f, s, s), 1.2f * k);
                g.DrawPath(pen, r1); g.DrawPath(pen, r2); g.DrawPath(pen, r3); g.DrawPath(pen, r4);
                break;
            }
            case "overlay":
            {
                using var r1 = Round(new RectangleF(cx - 6f * k, cy - 4.8f * k, 12f * k, 9.6f * k), 2f * k);
                g.DrawPath(pen, r1);
                using var r2 = Round(new RectangleF(cx + 0.8f * k, cy - 2.6f * k, 3.6f * k, 4.6f * k), 1f * k);
                g.FillPath(brush, r2);
                break;
            }
            case "telemetry":
            {
                g.DrawLines(pen, new PointF[]
                {
                    new(cx - 6f * k, cy + 0.5f * k), new(cx - 2.8f * k, cy + 0.5f * k),
                    new(cx - 1.2f * k, cy - 4.4f * k), new(cx + 1.4f * k, cy + 4.4f * k),
                    new(cx + 3.0f * k, cy + 0.5f * k), new(cx + 6f * k, cy + 0.5f * k),
                });
                break;
            }
            case "deck":
            {
                using var r1 = Round(new RectangleF(cx - 4.2f * k, cy - 6f * k, 8.4f * k, 12f * k), 1.8f * k);
                g.DrawPath(pen, r1);
                g.FillEllipse(brush, cx - 1f * k, cy + 3.2f * k, 2f * k, 2f * k);
                break;
            }
            case "scanner":
            {
                float r = 5.2f * k, l = 2.6f * k;
                g.DrawLines(pen, new PointF[] { new(cx - r, cy - r + l), new(cx - r, cy - r), new(cx - r + l, cy - r) });
                g.DrawLines(pen, new PointF[] { new(cx + r - l, cy - r), new(cx + r, cy - r), new(cx + r, cy - r + l) });
                g.DrawLines(pen, new PointF[] { new(cx + r, cy + r - l), new(cx + r, cy + r), new(cx + r - l, cy + r) });
                g.DrawLines(pen, new PointF[] { new(cx - r + l, cy + r), new(cx - r, cy + r), new(cx - r, cy + r - l) });
                g.DrawLine(pen, cx - 3.2f * k, cy, cx + 3.2f * k, cy);
                break;
            }
            case "help":
            {
                g.DrawEllipse(pen, cx - 5.5f * k, cy - 5.5f * k, 11f * k, 11f * k);
                g.DrawLine(pen, cx, cy - 0.8f * k, cx, cy + 3.0f * k);
                g.FillEllipse(brush, cx - 0.9f * k, cy - 3.5f * k, 1.8f * k, 1.8f * k);
                break;
            }
            case "play":
            {
                var tri = new PointF[] { new(cx - 3.4f * k, cy - 4.8f * k), new(cx + 4.8f * k, cy), new(cx - 3.4f * k, cy + 4.8f * k) };
                g.FillPolygon(brush, tri);
                break;
            }
            case "stop":
            {
                using var sq = Round(new RectangleF(cx - 4.0f * k, cy - 4.0f * k, 8.0f * k, 8.0f * k), 1.5f * k);
                g.FillPath(brush, sq);
                break;
            }
            case "scan":
            {
                float r = 5.2f * k, l = 2.6f * k;
                g.DrawLines(pen, new PointF[] { new(cx - r, cy - r + l), new(cx - r, cy - r), new(cx - r + l, cy - r) });
                g.DrawLines(pen, new PointF[] { new(cx + r - l, cy - r), new(cx + r, cy - r), new(cx + r, cy - r + l) });
                g.DrawLines(pen, new PointF[] { new(cx + r, cy + r - l), new(cx + r, cy + r), new(cx + r - l, cy + r) });
                g.DrawLines(pen, new PointF[] { new(cx - r + l, cy + r), new(cx - r, cy + r), new(cx - r, cy + r - l) });
                g.FillEllipse(brush, cx - 1.6f * k, cy - 1.6f * k, 3.2f * k, 3.2f * k);
                break;
            }
            case "auto":
            {
                float r = 4.6f * k;
                g.DrawArc(pen, cx - r, cy - r, r * 2, r * 2, -40, 275);
                g.DrawLines(pen, new PointF[] { new(cx + 2.2f * k, cy - 4.8f * k), new(cx + 4.6f * k, cy - 2.6f * k), new(cx + 1.8f * k, cy - 1.4f * k) });
                break;
            }
            case "save":
            {
                g.DrawLines(pen, new PointF[] { new(cx - 4.4f * k, cy + 0.3f * k), new(cx - 1.2f * k, cy + 3.6f * k), new(cx + 4.8f * k, cy - 3.4f * k) });
                break;
            }
            case "arrow_r":
            {
                g.DrawLine(pen, cx - 4.8f * k, cy, cx + 4.4f * k, cy);
                g.DrawLines(pen, new PointF[] { new(cx + 1.1f * k, cy - 3.4f * k), new(cx + 4.6f * k, cy), new(cx + 1.1f * k, cy + 3.4f * k) });
                break;
            }
        }
    }
}

// Knopf im LOCKED Flight-Deck-Stil (8px Radius, Primary = Gold, Active = neutrale Fläche + Accent Icon/Text — NIE matschig braun!)
class RButton : Control
{
    bool _hover, _down, _active;
    public bool LightTheme { get; set; }
    public bool Primary { get; set; }
    public bool Active { get => _active; set { if (_active == value) return; _active = value; Invalidate(); } }
    public Color Accent { get; set; } = Color.FromArgb(0xe2, 0xa8, 0x4b);
    public Color Fill { get; set; } = Color.FromArgb(0x16, 0x16, 0x19);
    public Color Line { get; set; } = Color.FromArgb(0x2e, 0x2e, 0x34);
    public string IconKind { get; set; }
    public bool IconRight { get; set; }
    public int Radius { get; set; } = 8;

    public RButton()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw | ControlStyles.Selectable | ControlStyles.SupportsTransparentBackColor, true);
        Cursor = Cursors.Hand; TabStop = true;
    }
    float K => DeviceDpi / 96f;
    protected override void OnTextChanged(EventArgs e) { base.OnTextChanged(e); Invalidate(); }
    protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = _down = false; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnMouseDown(MouseEventArgs e) { Focus(); _down = true; Invalidate(); base.OnMouseDown(e); }
    protected override void OnMouseUp(MouseEventArgs e) { _down = false; Invalidate(); base.OnMouseUp(e); }
    protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
    protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
    protected override void OnChangeUICues(UICuesEventArgs e) { Invalidate(); base.OnChangeUICues(e); }
    protected override void OnKeyDown(KeyEventArgs e) { if (e.KeyCode is Keys.Enter or Keys.Space) { OnClick(EventArgs.Empty); e.Handled = true; e.SuppressKeyPress = true; } base.OnKeyDown(e); }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));

        var pal = AppPal.Of(LightTheme);
        Color bg, fg, bd;
        if (Primary)
        {
            if (LightTheme)
                bg = _down ? Color.FromArgb(0x73, 0x42, 0x04) : _hover ? Color.FromArgb(0x7c, 0x47, 0x04) : Accent;
            else
                bg = _down ? Color.FromArgb(0xab, 0x75, 0x22) : _hover ? Color.FromArgb(0xc5, 0x89, 0x2b) : Accent;
            fg = pal.AccFg;
            bd = bg;
        }
        else if (_active)
        {
            // Neutrale CargoDeck Fläche + goldene/amber Farbe (DESIGN_SYSTEM §1 Regel 9)
            bg = _down ? pal.Panel3 : _hover ? pal.Panel3 : pal.Panel2;
            fg = Accent;
            bd = pal.Line2;
        }
        else
        {
            bg = _down ? pal.Panel3 : _hover ? pal.Panel3 : Fill;
            fg = _hover ? pal.Text : ForeColor;
            bd = _hover ? (LightTheme ? Color.FromArgb(0x8f, 0x9f, 0xb5) : Color.FromArgb(0x3e, 0x3e, 0x46)) : Line;
        }
        if (!Enabled)
        {
            if (Primary) { bg = pal.Panel2; bd = pal.Line; }
            fg = pal.Dim;
        }

        float k = K;
        bool focusRing = Focused && ShowFocusCues;
        using var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), Radius * k);
        using (var b = new SolidBrush(bg)) g.FillPath(b, path);
        using (var p = new Pen(focusRing ? (Primary ? pal.Text : Accent) : bd, focusRing ? 1.5f * k : 1f)) g.DrawPath(p, path);

        var r = new Rectangle(0, 0, Width, Height);
        if (!string.IsNullOrEmpty(IconKind))
        {
            if (string.IsNullOrEmpty(Text))
            {
                Ui.DrawIcon(g, IconKind, Width / 2f, Height / 2f, k, fg, _active);
                return;
            }
            var tw = TextRenderer.MeasureText(g, Text, Font, Size.Empty, TextFormatFlags.NoPadding).Width;
            int iw = (int)Math.Round(14 * k), gap = (int)Math.Round(7 * k), padX = (int)Math.Round(8 * k);
            int maxTw = Math.Max(0, Width - padX * 2 - gap - iw);
            int drawTw = Math.Min(tw, maxTw);
            int total = drawTw + gap + iw;
            int x0 = Math.Max(padX, (Width - total) / 2);
            if (IconRight)
            {
                TextRenderer.DrawText(g, Text, Font, new Rectangle(x0, 0, drawTw + 2, Height), fg, TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding | TextFormatFlags.EndEllipsis);
                Ui.DrawIcon(g, IconKind, x0 + drawTw + gap + iw / 2f, Height / 2f, k, fg, _active);
            }
            else
            {
                Ui.DrawIcon(g, IconKind, x0 + iw / 2f, Height / 2f, k, fg, _active);
                TextRenderer.DrawText(g, Text, Font, new Rectangle(x0 + iw + gap, 0, Math.Max(0, Width - (x0 + iw + gap) - (int)(6 * k)), Height), fg, TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding | TextFormatFlags.EndEllipsis);
            }
            return;
        }
        TextRenderer.DrawText(g, Text, Font, r, fg, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.WordBreak);
    }
}

// Sidebar-Navigationsknopf im Flight-Deck-Stil (8px Radius, neutral aktiv + goldenes Icon)
class SideNavButton : Control
{
    bool _hover, _active;
    public bool LightTheme { get; set; }
    public string IconKind { get; set; }
    public bool Active { get => _active; set { if (_active == value) return; _active = value; Invalidate(); } }

    public SideNavButton()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw | ControlStyles.Selectable, true);
        Cursor = Cursors.Hand; TabStop = true;
    }
    float K => DeviceDpi / 96f;
    protected override void OnTextChanged(EventArgs e) { base.OnTextChanged(e); Invalidate(); }
    protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = false; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnMouseDown(MouseEventArgs e) { Focus(); base.OnMouseDown(e); }
    protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
    protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
    protected override void OnChangeUICues(UICuesEventArgs e) { Invalidate(); base.OnChangeUICues(e); }
    protected override void OnKeyDown(KeyEventArgs e) { if (e.KeyCode is Keys.Enter or Keys.Space) { OnClick(EventArgs.Empty); e.Handled = true; e.SuppressKeyPress = true; } base.OnKeyDown(e); }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;
        var pal = AppPal.Of(LightTheme);
        g.Clear(Parent?.BackColor ?? pal.Panel);
        float k = K;
        bool focusRing = Focused && ShowFocusCues;
        if (_active || _hover || focusRing)
        {
            using var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), 8 * k);
            if (_active || _hover)
            {
                using var b = new SolidBrush(_active ? pal.Panel2 : (LightTheme ? Color.FromArgb(0xeb, 0xf0, 0xf6) : Color.FromArgb(0x14, 0x14, 0x17)));
                g.FillPath(b, path);
            }
            if (_active || focusRing)
            {
                using var p = new Pen(focusRing ? pal.Accent : pal.Line2, focusRing ? 1.5f * k : 1f);
                g.DrawPath(p, path);
            }
        }
        var icoCol = _active ? pal.Accent : (_hover ? pal.Text : pal.Dim);
        var txtCol = _active ? pal.Text : (_hover ? pal.Text : pal.Muted);
        Ui.DrawIcon(g, IconKind, 18 * k, Height / 2f, k, icoCol, _active);
        using var f = new Font(Font, _active ? FontStyle.Bold : FontStyle.Regular);
        TextRenderer.DrawText(g, Text, f, new Rectangle((int)(34 * k), 0, Math.Max(10, Width - (int)(40 * k)), Height),
            txtCol, TextFormatFlags.Left | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
    }
}

// 16:9 Live-Vorschau der Overlay Position, Deckkraft, Zen-Form & SC 5.0 Safe Zones (identisch zu Linux OverlayPreviewWidget)
class OverlayPreviewBox : Control
{
    string _zone = "mid_right";
    string _theme = "dark";
    int _opacity = 60;
    bool _zen;
    bool _locked = true;
    bool _on;
    public bool LightTheme { get; set; }

    public OverlayPreviewBox()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw, true);
        SetStyle(ControlStyles.Selectable, false);
        TabStop = false; AccessibleRole = AccessibleRole.StaticText;
    }

    public void SetState(string zone, string theme, int opacity, bool zen, bool locked, bool on)
    {
        _zone = string.IsNullOrEmpty(zone) ? "mid_right" : zone;
        _theme = theme == "light" ? "light" : "dark";
        _opacity = Math.Clamp(opacity, 30, 98);
        _zen = zen;
        _locked = locked;
        _on = on;
        Invalidate();
    }

    float K => DeviceDpi / 96f;
    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 40 || Height < 40) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
        var uiPal = AppPal.Of(LightTheme);
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? uiPal.Panel));
        float k = K, w = Width, h = Height;

        using (var outer = Ui.Round(new RectangleF(0.5f, 0.5f, w - 1f, h - 1f), 8 * k))
        {
            using var bg = new SolidBrush(Color.FromArgb(0x0a, 0x0c, 0x10)); g.FillPath(bg, outer);
            using var bd = new Pen(uiPal.Line2, 1f); g.DrawPath(bd, outer);
        }

        // Cockpit Horizont & Fadenkreuz
        using (var pHor = new Pen(Color.FromArgb(18, 255, 255, 255), 1f))
        {
            g.DrawLine(pHor, 16 * k, h * 0.52f, w - 16 * k, h * 0.52f);
            g.DrawEllipse(pHor, w * 0.5f - 16 * k, h * 0.52f - 16 * k, 32 * k, 32 * k);
        }

        // SC 5.0 HUD Zonen (FPS MAP, MISSIONS, KEYS, CHAT)
        using (var pDash = new Pen(Color.FromArgb(30, 255, 255, 255), 1f) { DashStyle = DashStyle.Dash })
        using (var fTiny = new Font("Segoe UI", Math.Max(7f, 7.5f * k), FontStyle.Bold, GraphicsUnit.Pixel))
        using (var bHud = new SolidBrush(Color.FromArgb(85, 180, 190, 205)))
        using (var sf = new StringFormat { Alignment = StringAlignment.Center, LineAlignment = StringAlignment.Center })
        {
            void HudZone(RectangleF r, string lbl)
            {
                using var path = Ui.Round(r, 4 * k);
                g.DrawPath(pDash, path);
                if (!string.IsNullOrEmpty(lbl)) g.DrawString(lbl, fTiny, bHud, r, sf);
            }
            HudZone(new RectangleF(12 * k, 8 * k, 56 * k, 36 * k), "FPS MAP");
            HudZone(new RectangleF(w - 92 * k, 8 * k, 80 * k, 36 * k), "MISSIONS");
            HudZone(new RectangleF(w - 76 * k, h - 28 * k, 64 * k, 20 * k), "KEYS");
            HudZone(new RectangleF(12 * k, h - 32 * k, 78 * k, 22 * k), "CHAT");
            HudZone(new RectangleF(w * 0.35f, h - 18 * k, w * 0.30f, 9 * k), "");
        }

        // Mini-Overlay-Karte in gewählter Snap-Zone
        var op = AppPal.Of(_theme == "light");
        float cw = (_zen ? 136f : 112f) * k, ch = (_zen ? 22f : 56f) * k, pad = 12f * k;
        float ox, oy;
        switch (_zone)
        {
            case "top_left": ox = pad; oy = pad; break;
            case "mid_left": ox = pad; oy = h * 0.36f; break;
            case "bot_right": ox = w - cw - pad; oy = h - ch - pad; break;
            case "uw_left": ox = pad; oy = (h - ch) / 2f; break;
            case "uw_right": ox = w - cw - pad; oy = (h - ch) / 2f; break;
            case "custom": ox = (w - cw) / 2f; oy = 26f * k; break;
            default: ox = w - cw - pad; oy = _zen ? (h - ch) / 2f : Math.Min(h - ch - pad, 52f * k); break;
        }
        int aFill = Math.Clamp((int)Math.Round(255.0 * (_opacity / 100.0) * (_on ? 1.0 : 0.42)), 40, 250);
        int aTxt = _on ? 250 : 120;
        var cardR = new RectangleF(ox, oy, cw, ch);
        using (var cp2 = Ui.Round(cardR, 6 * k))
        {
            using var cb = new SolidBrush(Color.FromArgb(aFill, op.Panel)); g.FillPath(cb, cp2);
            using var cd = new Pen(Color.FromArgb(aTxt, op.Line2), 1.2f); g.DrawPath(cd, cp2);
        }
        using var fH = new Font("Segoe UI", Math.Max(8f, 9f * k), FontStyle.Bold, GraphicsUnit.Pixel);
        using var fS = new Font("Segoe UI", Math.Max(7.5f, 8f * k), FontStyle.Regular, GraphicsUnit.Pixel);
        using var sfC = new StringFormat { Alignment = StringAlignment.Center, LineAlignment = StringAlignment.Center };
        using var sfL = new StringFormat { Alignment = StringAlignment.Near, LineAlignment = StringAlignment.Center, Trimming = StringTrimming.EllipsisCharacter };
        if (_zen)
        {
            using var bt = new SolidBrush(Color.FromArgb(aTxt, op.Text));
            g.DrawString(Lang.T("ov_zen_prev"), fH, bt, cardR, sfC);
        }
        else
        {
            using var bt = new SolidBrush(Color.FromArgb(aTxt, op.Text));
            using var bm = new SolidBrush(Color.FromArgb(aTxt, op.Muted));
            using var bd2 = new SolidBrush(Color.FromArgb(aTxt, op.Dim));
            using var ln = new Pen(Color.FromArgb(aTxt, op.Line), 1f);
            g.DrawString("Cargo Deck", fH, bt, new RectangleF(ox + 8 * k, oy + 6 * k, cw - 16 * k, 14 * k), sfL);
            g.DrawLine(ln, ox + 8 * k, oy + 22 * k, ox + cw - 8 * k, oy + 22 * k);
            g.DrawString("388 px · Live HUD", fS, bm, new RectangleF(ox + 8 * k, oy + 25 * k, cw - 16 * k, 13 * k), sfL);
            g.DrawString(_locked ? "Smart Lock" : Lang.T("ov_free_prev"), fS, bd2, new RectangleF(ox + 8 * k, oy + 40 * k, cw - 16 * k, 13 * k), sfL);
        }

        if (!_on)
        {
            var pill = new RectangleF((w - 176 * k) / 2f, (h - 24 * k) / 2f, 176 * k, 24 * k);
            using var pp = Ui.Round(pill, 6 * k);
            using var pb = new SolidBrush(Color.FromArgb(228, 16, 16, 18)); g.FillPath(pb, pp);
            using var pd = new Pen(Color.FromArgb(0x2e, 0x2e, 0x34), 1f); g.DrawPath(pd, pp);
            using var fP = new Font("Segoe UI", Math.Max(9f, 10.5f * k), FontStyle.Bold, GraphicsUnit.Pixel);
            using var pt = new SolidBrush(Color.FromArgb(0xb2, 0xb2, 0xba));
            g.DrawString(Lang.T("ovl_prev_off"), fP, pt, pill, sfC);
        }
    }
}

// Ruhiger Segment-Umschalter (neutral aktiv, Dark & ROG White, Tastatur-navigierbar)
class Seg : Control
{
    string[] _items = Array.Empty<string>();
    int _sel, _hover = -1;
    public bool LightTheme { get; set; }
    public Color Accent { get; set; } = Color.FromArgb(0xe2, 0xa8, 0x4b);
    public Color Fill { get; set; } = Color.FromArgb(0x0c, 0x0c, 0x0d);
    public Color Line { get; set; } = Color.FromArgb(0x20, 0x20, 0x24);
    public Color Muted { get; set; } = Color.FromArgb(0x86, 0x86, 0x8f);
    public event EventHandler Changed;

    public Seg()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw | ControlStyles.Selectable, true);
        Cursor = Cursors.Hand; TabStop = true;
    }
    public string[] Items { get => _items; set { _items = value ?? Array.Empty<string>(); Invalidate(); } }
    public int Selected { get => _sel; set { if (_sel == value) return; _sel = value; Invalidate(); Changed?.Invoke(this, EventArgs.Empty); } }
    float K => DeviceDpi / 96f;
    int At(int x) => _items.Length == 0 ? -1 : Math.Clamp(x * _items.Length / Math.Max(1, Width), 0, _items.Length - 1);
    protected override void OnMouseMove(MouseEventArgs e) { var h = At(e.X); if (h != _hover) { _hover = h; Invalidate(); } base.OnMouseMove(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = -1; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnMouseClick(MouseEventArgs e) { Focus(); var i = At(e.X); if (i >= 0) Selected = i; base.OnMouseClick(e); }
    protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
    protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
    protected override void OnChangeUICues(UICuesEventArgs e) { Invalidate(); base.OnChangeUICues(e); }
    protected override bool IsInputKey(Keys keyData) => keyData is Keys.Left or Keys.Right || base.IsInputKey(keyData);
    protected override void OnKeyDown(KeyEventArgs e)
    {
        if (_items.Length > 0 && e.KeyCode == Keys.Left) { Selected = (_sel - 1 + _items.Length) % _items.Length; e.Handled = true; }
        else if (_items.Length > 0 && e.KeyCode == Keys.Right) { Selected = (_sel + 1) % _items.Length; e.Handled = true; }
        base.OnKeyDown(e);
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));
        var pal = AppPal.Of(LightTheme);
        float k = K;
        using (var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), 8 * k))
        {
            using var b = new SolidBrush(Fill); g.FillPath(b, path);
            using var p = new Pen(Focused && ShowFocusCues ? Accent : Line); g.DrawPath(p, path);
        }
        float pad = 2.5f * k;
        float w = (Width - pad * 2) / Math.Max(1, _items.Length);
        for (int i = 0; i < _items.Length; i++)
        {
            var r = new RectangleF(pad + i * w, pad, w, Height - pad * 2);
            if (i == _sel)
            {
                using var path = Ui.Round(r, 6 * k);
                using var b = new SolidBrush(LightTheme ? pal.Panel : pal.Panel2); g.FillPath(b, path);
                using var p = new Pen(pal.Line2); g.DrawPath(p, path);
            }
            var col = i == _sel ? pal.Text : i == _hover ? pal.Muted : Muted;
            using var f = new Font(Font, i == _sel ? FontStyle.Bold : FontStyle.Regular);
            TextRenderer.DrawText(g, _items[i], f, Rectangle.Round(r), col, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
        }
    }
}

// Dunkles Theme für das Tray-Kontextmenü (Obsidian, neutrale Aktivfläche)
class DarkMenuTable : ProfessionalColorTable
{
    static readonly Color Bg = Color.FromArgb(0x10, 0x10, 0x12);
    static readonly Color Hov = Color.FromArgb(0x1e, 0x1e, 0x22);
    static readonly Color Bd = Color.FromArgb(0x20, 0x20, 0x24);
    public override Color ToolStripDropDownBackground => Bg;
    public override Color ImageMarginGradientBegin => Bg;
    public override Color ImageMarginGradientMiddle => Bg;
    public override Color ImageMarginGradientEnd => Bg;
    public override Color MenuBorder => Bd;
    public override Color MenuItemBorder => Color.FromArgb(0x2e, 0x2e, 0x34);
    public override Color MenuItemSelected => Hov;
    public override Color MenuItemSelectedGradientBegin => Hov;
    public override Color MenuItemSelectedGradientEnd => Hov;
    public override Color SeparatorDark => Bd;
    public override Color SeparatorLight => Bd;
    public override Color CheckBackground => Color.FromArgb(0x16, 0x16, 0x19);
    public override Color CheckSelectedBackground => Color.FromArgb(0x1e, 0x1e, 0x22);
}

class DarkMenuRenderer : ToolStripProfessionalRenderer
{
    public DarkMenuRenderer() : base(new DarkMenuTable()) { RoundedEdges = false; }
    protected override void OnRenderItemText(ToolStripItemTextRenderEventArgs e)
    {
        e.TextColor = e.Item.Enabled ? Color.FromArgb(0xf3, 0xf3, 0xf4) : Color.FromArgb(0x86, 0x86, 0x8f);
        base.OnRenderItemText(e);
    }
    protected override void OnRenderItemCheck(ToolStripItemImageRenderEventArgs e)
    {
        var r = e.ImageRectangle;
        float k = Math.Max(1f, e.Graphics.DpiX / 96f);
        e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
        using var p = new Pen(Color.FromArgb(0xe2, 0xa8, 0x4b), 1.8f * k) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round };
        e.Graphics.DrawLines(p, new PointF[]
        {
            new(r.Left + 3f * k, r.Top + r.Height * 0.52f),
            new(r.Left + r.Width * 0.42f, r.Bottom - 4f * k),
            new(r.Right - 3f * k, r.Top + 4f * k),
        });
    }
}

// Namen und Codes für Tasten
static class KeyNames
{
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern short VkKeyScan(char ch);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern uint MapVirtualKey(uint code, uint type);
    public static int FromChar(string s) { if (string.IsNullOrEmpty(s)) return 0; var v = VkKeyScan(s[0]); return v == -1 ? 0 : v & 0xFF; }
    public static string Name(int vk)
    {
        if (vk <= 0) return "?";
        try
        {
            var k = (Keys)vk;
            if ((k >= Keys.A && k <= Keys.Z) || (k >= Keys.D0 && k <= Keys.D9) || k >= Keys.Oem1)
            {
                var ch = (char)(MapVirtualKey((uint)vk, 2) & 0x7FFF);
                if (ch > ' ') return char.ToUpper(ch).ToString();
            }
            if (k >= Keys.NumPad0 && k <= Keys.NumPad9) return "Num " + (vk - (int)Keys.NumPad0);
            if (Lang.Code == "en") return k switch { Keys.Next => "Page Down", Keys.PageUp => "Page Up", Keys.Space => "Space", _ => k.ToString() };
            if (Lang.Code == "fr") return k switch { Keys.Next => "Page bas", Keys.PageUp => "Page haut", Keys.Insert => "Inser", Keys.Delete => "Suppr", Keys.Home => "Début", Keys.End => "Fin", Keys.Space => "Espace", _ => k.ToString() };
            return k switch { Keys.Next => "Bild ab", Keys.PageUp => "Bild auf", Keys.Insert => "Einfg", Keys.Delete => "Entf", Keys.Home => "Pos1", Keys.End => "Ende", Keys.Space => "Leertaste", _ => k.ToString() };
        }
        catch { return (Lang.Code == "fr" ? "Touche " : Lang.Code == "en" ? "Key " : "Taste ") + vk; }
    }
}

// Knopf, der die nächste gedrückte Taste aufnimmt (pausiert währenddessen globale Hotkeys via IsCapturing)
class KeyBox : Button
{
    static KeyBox _active;
    public static bool IsCapturing => _active != null && !_active.IsDisposed && _active.Visible && _active.Enabled;
    int _vk; bool _capture, _hover;
    public bool LightTheme { get; set; }
    public event EventHandler Changed;
    public int Vk { get => _vk; set { _vk = value; if (!_capture) { Text = KeyNames.Name(value); Invalidate(); } } }
    float K => DeviceDpi / 96f;

    public KeyBox()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw | ControlStyles.Selectable, true);
        Click += (s, e) =>
        {
            if (_active != null && _active != this) _active.StopCapture();
            _capture = true;
            _active = this;
            Text = Lang.Code == "fr" ? "Touche…" : Lang.Code == "en" ? "Key…" : "Taste…";
            Focus();
            Invalidate();
        };
        LostFocus += (s, e) => StopCapture();
    }

    void StopCapture()
    {
        if (!_capture) return;
        _capture = false;
        if (_active == this) _active = null;
        Text = KeyNames.Name(_vk);
        Invalidate();
    }

    protected override void OnVisibleChanged(EventArgs e) { if (!Visible) StopCapture(); base.OnVisibleChanged(e); }
    protected override void OnEnabledChanged(EventArgs e) { if (!Enabled) StopCapture(); base.OnEnabledChanged(e); }
    protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = false; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
    protected override void OnChangeUICues(UICuesEventArgs e) { Invalidate(); base.OnChangeUICues(e); }

    protected override void Dispose(bool disposing)
    {
        if (_capture) { _capture = false; if (_active == this) _active = null; }
        base.Dispose(disposing);
    }

    protected override bool IsInputKey(Keys keyData) => _capture || base.IsInputKey(keyData);
    protected override bool ProcessDialogKey(Keys keyData) => _capture ? true : base.ProcessDialogKey(keyData);

    protected override void OnKeyDown(KeyEventArgs e)
    {
        if (!_capture) { base.OnKeyDown(e); return; }
        e.Handled = true; e.SuppressKeyPress = true;
        var k = e.KeyCode;
        if (k is Keys.ControlKey or Keys.ShiftKey or Keys.Menu or Keys.LControlKey or Keys.RControlKey
            or Keys.LShiftKey or Keys.RShiftKey or Keys.LMenu or Keys.RMenu or Keys.LWin or Keys.RWin
            or Keys.Enter or Keys.Tab or Keys.Apps or Keys.Capital or Keys.NumLock or Keys.Scroll
            or Keys.LButton or Keys.RButton or Keys.MButton or Keys.XButton1 or Keys.XButton2)
            return;
        _capture = false;
        if (_active == this) _active = null;
        if (k != Keys.Escape) { _vk = (int)k; Changed?.Invoke(this, EventArgs.Empty); }
        Text = KeyNames.Name(_vk);
        Invalidate();
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));
        var pal = AppPal.Of(LightTheme);
        float k = K;
        bool focusRing = Focused && ShowFocusCues;
        Color bg = _capture || _hover ? pal.Panel3 : pal.Panel2;
        Color bd = _capture || focusRing ? pal.Accent : pal.Line2;
        Color fg = _capture ? pal.Text : pal.Accent;
        using var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), 8 * k);
        using (var b = new SolidBrush(bg)) g.FillPath(b, path);
        using (var p = new Pen(bd, _capture || focusRing ? 1.5f * k : 1f)) g.DrawPath(p, path);
        TextRenderer.DrawText(g, Text, Font, new Rectangle(0, 0, Width, Height), fg, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
    }
}

using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;

namespace CargoDeckScanner;

// Schalter im Flight Deck Stil, gut sichtbar an und aus
class Toggle : Control
{
    bool _checked, _hover;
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
        var ts = TextRenderer.MeasureText(Text ?? "", Font);
        return new Size((int)Math.Ceiling(48 * k) + ts.Width + 6, Math.Max((int)Math.Ceiling(26 * k), ts.Height + 6));
    }

    protected override void OnTextChanged(EventArgs e) { base.OnTextChanged(e); Invalidate(); }
    protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = false; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnClick(EventArgs e) { Focus(); Checked = !Checked; base.OnClick(e); }
    protected override void OnKeyDown(KeyEventArgs e) { if (e.KeyCode == Keys.Space) Checked = !Checked; base.OnKeyDown(e); }
    protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
    protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
    protected override void OnChangeUICues(UICuesEventArgs e) { Invalidate(); base.OnChangeUICues(e); }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics; g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Parent is CardPanel cp ? cp.Fill : BackColor);
        float k = K, w = 38 * k, h = 20 * k, y = (Height - h) / 2f;
        using (var path = Pill(new RectangleF(1, y, w, h)))
        {
            var offBg = _hover ? Color.FromArgb(0x3a, 0x3a, 0x42) : OffColor;
            using var b = new SolidBrush(_checked ? OnColor : offBg);
            g.FillPath(b, path);
            if (Focused && ShowFocusCues) { using var p = new Pen(Color.FromArgb(140, OnColor), 1.5f * k); g.DrawPath(p, path); }
        }
        float d = Math.Max(4f, h - 6 * k), x = _checked ? 1 + w - d - 3 * k : 1 + 3 * k;
        using (var kb = new SolidBrush(_checked ? Color.FromArgb(0x07, 0x07, 0x08) : Color.FromArgb(0xf3, 0xf3, 0xf4)))
            g.FillEllipse(kb, x, y + 3 * k, d, d);
        int tx = (int)(w + 10 * k);
        if (Width > tx)
            TextRenderer.DrawText(g, Text, Font, new Rectangle(tx, 0, Width - tx, Height), ForeColor, TextFormatFlags.VerticalCenter | TextFormatFlags.Left | TextFormatFlags.EndEllipsis);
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

// Flache Karte mit ruhigem 1px-Rahmen im LOCKED Flight-Deck-Stil (ohne linken Farbbalken, ohne Glow)
class CardPanel : Panel
{
    public Color LineColor { get; set; } = Color.FromArgb(0x20, 0x20, 0x24);
    public Color Fill { get; set; } = Color.FromArgb(0x10, 0x10, 0x12);
    public int Radius { get; set; } = 10;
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
// Zwei Labels nebeneinander gehen nicht, Windows rechnet bei Labels unsichtbaren Rand dazu.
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

// Dunkles Zahlenfeld mit eigenen Pfeilen, das Feld von Windows zeigt immer weissen Rand und weisse Pfeile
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
        using (var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), 6 * k))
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

// Kompakte Status- oder Tasten-Kapsel (6px Radius wie auf sccargodeck.com und in der Linux-App)
class PillBadge : Control
{
    public Color Fill { get; set; } = Color.FromArgb(0x16, 0x16, 0x19);
    public Color Border { get; set; } = Color.FromArgb(0x2e, 0x2e, 0x34);
    public int Radius { get; set; } = 6;
    public PillBadge()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw, true);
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

// LOCKED Schritt-Kreis (24x24px, dunkle Füllung, 1px Rahmen, goldene Ziffer, exakt mittig)
class StepBadge : Control
{
    public Color Fill { get; set; } = Color.FromArgb(0x10, 0x10, 0x12);
    public Color Border { get; set; } = Color.FromArgb(0x2e, 0x2e, 0x34);
    public StepBadge()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.ResizeRedraw, true);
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

    // Saubere Vektor-Icons statt Segoe-MDL2-Font-Hacks (immer mathematisch mittig, perfekt scharf bei jedem DPI)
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
                    new(cx - 3.6f * k, cy - 5.2f * k),
                    new(cx + 3.6f * k, cy - 5.2f * k),
                    new(cx + 2.4f * k, cy - 0.8f * k),
                    new(cx + 4.8f * k, cy + 1.5f * k),
                    new(cx - 4.8f * k, cy + 1.5f * k),
                    new(cx - 2.4f * k, cy - 0.8f * k),
                };
                if (filled)
                {
                    using var fb = new SolidBrush(Color.FromArgb(72, col));
                    g.FillPolygon(fb, head);
                }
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
                g.DrawLines(pen, new PointF[]
                {
                    new(cx + 0.1f * k, cy - 2.8f * k),
                    new(cx + 2.8f * k, cy - 2.8f * k),
                    new(cx + 2.8f * k, cy - 0.1f * k),
                });
                break;
            }
            case "play":
            {
                var tri = new PointF[]
                {
                    new(cx - 3.4f * k, cy - 4.8f * k),
                    new(cx + 4.8f * k, cy),
                    new(cx - 3.4f * k, cy + 4.8f * k),
                };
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
                g.DrawLines(pen, new PointF[]
                {
                    new(cx + 2.2f * k, cy - 4.8f * k),
                    new(cx + 4.6f * k, cy - 2.6f * k),
                    new(cx + 1.8f * k, cy - 1.4f * k),
                });
                break;
            }
            case "save":
            {
                g.DrawLines(pen, new PointF[]
                {
                    new(cx - 4.4f * k, cy + 0.3f * k),
                    new(cx - 1.2f * k, cy + 3.6f * k),
                    new(cx + 4.8f * k, cy - 3.4f * k),
                });
                break;
            }
            case "arrow_r":
            {
                g.DrawLine(pen, cx - 4.8f * k, cy, cx + 4.4f * k, cy);
                g.DrawLines(pen, new PointF[]
                {
                    new(cx + 1.1f * k, cy - 3.4f * k),
                    new(cx + 4.6f * k, cy),
                    new(cx + 1.1f * k, cy + 3.4f * k),
                });
                break;
            }
        }
    }
}

// Knopf im LOCKED Flight-Deck-Stil (8px Radius, Primary = Gold, sonst ruhiges Graphit, optional Active für Pin)
class RButton : Control
{
    bool _hover, _down, _active;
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
    protected override void OnMouseDown(MouseEventArgs e) { _down = true; Invalidate(); base.OnMouseDown(e); }
    protected override void OnMouseUp(MouseEventArgs e) { _down = false; Invalidate(); base.OnMouseUp(e); }
    protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
    protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
    protected override void OnChangeUICues(UICuesEventArgs e) { Invalidate(); base.OnChangeUICues(e); }
    protected override void OnKeyDown(KeyEventArgs e) { if (e.KeyCode is Keys.Enter or Keys.Space) OnClick(EventArgs.Empty); base.OnKeyDown(e); }

    protected override void OnPaint(PaintEventArgs e)
    {
        if (Width < 2 || Height < 2) return;
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;
        g.Clear(Parent is CardPanel cp ? cp.Fill : (Parent?.BackColor ?? BackColor));

        Color bg, fg, bd;
        if (Primary)
        {
            bg = _down ? Color.FromArgb(0xab, 0x75, 0x22) : _hover ? Color.FromArgb(0xc5, 0x89, 0x2b) : Accent;
            fg = Color.FromArgb(0x07, 0x07, 0x08);
            bd = bg;
        }
        else if (_active)
        {
            bg = _down ? Color.FromArgb(0x2c, 0x22, 0x12) : _hover ? Color.FromArgb(0x28, 0x20, 0x13) : Color.FromArgb(0x21, 0x1a, 0x0f);
            fg = Accent;
            bd = Color.FromArgb(0x88, 0x67, 0x33);
        }
        else
        {
            bg = _down ? Color.FromArgb(0x24, 0x24, 0x29) : _hover ? Color.FromArgb(0x1e, 0x1e, 0x22) : Fill;
            fg = _hover ? Color.FromArgb(0xf3, 0xf3, 0xf4) : ForeColor;
            bd = _hover ? Color.FromArgb(0x3e, 0x3e, 0x46) : Line;
        }
        if (!Enabled) fg = Color.FromArgb(0x86, 0x86, 0x8f);

        float k = K;
        bool focusRing = Focused && ShowFocusCues;
        using var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), Radius * k);
        using (var b = new SolidBrush(bg)) g.FillPath(b, path);
        using (var p = new Pen(focusRing ? Accent : bd, focusRing ? 1.5f : 1f)) g.DrawPath(p, path);

        var r = new Rectangle(0, 0, Width, Height);
        if (!string.IsNullOrEmpty(IconKind))
        {
            if (string.IsNullOrEmpty(Text))
            {
                Ui.DrawIcon(g, IconKind, Width / 2f, Height / 2f, k, fg, _active);
                return;
            }
            var tw = TextRenderer.MeasureText(g, Text, Font, Size.Empty, TextFormatFlags.NoPadding).Width;
            int iw = (int)Math.Round(14 * k), gap = (int)Math.Round(7 * k);
            int total = tw + gap + iw;
            int x0 = Math.Max((int)(8 * k), (Width - total) / 2);
            if (IconRight)
            {
                TextRenderer.DrawText(g, Text, Font, new Rectangle(x0, 0, tw + 2, Height), fg, TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
                Ui.DrawIcon(g, IconKind, x0 + tw + gap + iw / 2f, Height / 2f, k, fg, _active);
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

// Ruhiger Segment-Umschalter (neutral aktiv #161619 + #2e2e34 + #f3f3f4, Tastatur-navigierbar)
class Seg : Control
{
    string[] _items = Array.Empty<string>();
    int _sel, _hover = -1;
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
        float k = K;
        using (var path = Ui.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), 8 * k))
        {
            using var b = new SolidBrush(Fill); g.FillPath(b, path);
            // Goldener Rahmen nur bei Bedienung mit der Tastatur, sonst steht er schon beim Start da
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
                using var b = new SolidBrush(Color.FromArgb(0x16, 0x16, 0x19)); g.FillPath(b, path);
                using var p = new Pen(Color.FromArgb(0x2e, 0x2e, 0x34)); g.DrawPath(p, path);
            }
            var col = i == _sel ? Color.FromArgb(0xf3, 0xf3, 0xf4) : i == _hover ? Color.FromArgb(0xb2, 0xb2, 0xba) : Muted;
            using var f = new Font(Font, i == _sel ? FontStyle.Bold : FontStyle.Regular);
            TextRenderer.DrawText(g, _items[i], f, Rectangle.Round(r), col, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
        }
    }
}

// Dunkles Theme für das Tray-Kontextmenü (Obsidian statt Windows-Weiß)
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
    public override Color CheckBackground => Color.FromArgb(0x21, 0x1a, 0x0f);
    public override Color CheckSelectedBackground => Color.FromArgb(0x28, 0x20, 0x13);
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
        e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
        using var p = new Pen(Color.FromArgb(0xe2, 0xa8, 0x4b), 1.8f) { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round };
        e.Graphics.DrawLines(p, new PointF[]
        {
            new(r.Left + 3f, r.Top + r.Height * 0.52f),
            new(r.Left + r.Width * 0.42f, r.Bottom - 4f),
            new(r.Right - 3f, r.Top + 4f),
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
    public static bool IsCapturing { get; private set; }
    int _vk; bool _capture;
    public event EventHandler Changed;
    public int Vk { get => _vk; set { _vk = value; if (!_capture) Text = KeyNames.Name(value); } }

    public KeyBox()
    {
        Click += (s, e) =>
        {
            _capture = true;
            IsCapturing = true;
            Text = Lang.Code == "fr" ? "Touche…" : Lang.Code == "en" ? "Key…" : "Taste…";
            Focus();
        };
        LostFocus += (s, e) => StopCapture();
    }

    void StopCapture()
    {
        if (!_capture) return;
        _capture = false;
        IsCapturing = false;
        Text = KeyNames.Name(_vk);
    }

    protected override void Dispose(bool disposing)
    {
        if (_capture) { _capture = false; IsCapturing = false; }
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
        IsCapturing = false;
        if (k != Keys.Escape) { _vk = (int)k; Changed?.Invoke(this, EventArgs.Empty); }
        Text = KeyNames.Name(_vk);
    }
}

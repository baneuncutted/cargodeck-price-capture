/* Cargo Deck Texterkennung lokal unter Windows
   PaddleOCR Modelle (PP-OCRv6 Tiny Textzeilen, PP-OCRv6 Small zugeschnitten auf 112 Latein/Ziffern/¤-Klassen) über ONNX Runtime.
   ArrayPool<float> (0 LOH-GC-Pausen neben Star Citizen), kein lab-Array, Forward-Scatter, INTER_AREA-Downscaler, Diff-Rec, Scroll-ROI-Cache. */
using System;
using System.Buffers;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.ML.OnnxRuntime;
using Microsoft.ML.OnnxRuntime.Tensors;

namespace CargoDeckScanner;

sealed class PaddleImage
{
    public readonly int W, H;
    public readonly byte[] Bgr;
    public PaddleImage(int w, int h, byte[] bgr) { W = w; H = h; Bgr = bgr; }
}

sealed class PaddleOcr : IDisposable
{
    const int DetMax = 2000, DetMin = 736, RecH = 48, MaxDim = 2400;
    const float DetTh = 0.22f, BoxTh = 0.38f, Unclip = 1.6f;

    record struct Box(double Cx, double Cy, double W, double H, double A, double Score);
    record struct Line(string T, int X, int Y, int W, int H, double C, int I, double A);
    record struct Roi(double X, double Y, double W, double H);
    record struct CachedRoi(double X, double Y, double W, double H, int ImgW, int ImgH, long Ticks);

    static PaddleOcr _inst;
    static long _lastUsedTicks;
    static int _activeReads;
    static readonly object Lock = new();
    static bool? _hasModels;
    public static volatile string LoadError;

    readonly object _runLock = new();
    volatile bool _disposed;
    CachedRoi? _lastRoi;

    public static bool IsAvailable
    {
        get
        {
            if (LoadError != null) return false;
            if (_inst != null) return true;
            if (!_hasModels.HasValue)
            {
                var names = Assembly.GetExecutingAssembly().GetManifestResourceNames();
                _hasModels = names.Any(n => n.EndsWith("det.onnx", StringComparison.OrdinalIgnoreCase))
                    && names.Any(n => n.EndsWith("rec.onnx", StringComparison.OrdinalIgnoreCase))
                    && names.Any(n => n.EndsWith("dict.txt", StringComparison.OrdinalIgnoreCase));
            }
            return _hasModels.Value;
        }
    }

    public static bool NeedsUnload
    {
        get
        {
            lock (Lock) return _inst != null && _activeReads == 0 && Environment.TickCount64 - _lastUsedTicks > 180_000;
        }
    }

    readonly InferenceSession _det, _rec;
    readonly string[] _chars;
    readonly int[] _allowIdx;

    static PaddleOcr GetLocked()
    {
        if (_inst != null) { _lastUsedTicks = Environment.TickCount64; return _inst; }
        if (LoadError != null) return null;
        try { _inst = new PaddleOcr(Res("det.onnx"), Res("rec.onnx"), System.Text.Encoding.UTF8.GetString(Res("dict.txt"))); _lastUsedTicks = Environment.TickCount64; }
        catch (Exception e) { LoadError = e.Message; }
        return _inst;
    }

    public static void WarmUp()
    {
        lock (Lock) { GetLocked(); }
    }

    public static PaddleOcr Get()
    {
        lock (Lock) { return GetLocked(); }
    }

    // Nach 180s ohne Scan Modelle wieder entladen (nur wenn gerade kein Read() aktiv ist!)
    public static void MaybeUnload()
    {
        PaddleOcr old = null;
        lock (Lock)
        {
            if (_inst != null && _activeReads == 0 && Environment.TickCount64 - _lastUsedTicks > 180_000)
            {
                old = _inst;
                _inst = null;
            }
        }
        if (old != null) { old.Dispose(); GC.Collect(); }
    }

    public static JsonObject TryRead(PaddleImage img)
    {
        PaddleOcr p;
        lock (Lock)
        {
            p = GetLocked();
            if (p == null) return null;
            _activeReads++;
            _lastUsedTicks = Environment.TickCount64;
        }
        try
        {
            lock (p._runLock)
            {
                if (p._disposed) return null;
                return p.ReadCore(img);
            }
        }
        finally
        {
            lock (Lock) { _activeReads--; _lastUsedTicks = Environment.TickCount64; }
        }
    }

    public void Dispose()
    {
        lock (_runLock)
        {
            if (_disposed) return;
            _disposed = true;
            try { _det?.Dispose(); } catch { }
            try { _rec?.Dispose(); } catch { }
        }
    }

    static byte[] Res(string name)
    {
        var asm = Assembly.GetExecutingAssembly();
        var full = asm.GetManifestResourceNames().FirstOrDefault(n => n.EndsWith(name, StringComparison.OrdinalIgnoreCase))
            ?? throw new Exception("Modell fehlt: " + name);
        using var s = asm.GetManifestResourceStream(full);
        using var ms = new MemoryStream(s.CanSeek ? (int)s.Length : 0);
        s.CopyTo(ms); return ms.ToArray();
    }

    public PaddleOcr(byte[] det, byte[] rec, string dict)
    {
        using var opt = new SessionOptions
        {
            GraphOptimizationLevel = GraphOptimizationLevel.ORT_ENABLE_ALL,
            ExecutionMode = ExecutionMode.ORT_SEQUENTIAL,
            IntraOpNumThreads = Math.Max(1, Math.Min(4, Environment.ProcessorCount - 1)),
            InterOpNumThreads = 1,
            EnableCpuMemArena = false,
            EnableMemoryPattern = false
        };
        opt.AddSessionConfigEntry("session.intra_op.allow_spinning", "0");
        opt.AddSessionConfigEntry("session.inter_op.allow_spinning", "0");
        _det = new InferenceSession(det, opt);
        try { _rec = new InferenceSession(rec, opt); }
        catch { _det.Dispose(); throw; }
        var lines = dict.Replace("\r", "").Split('\n').ToList();
        if (lines.Count > 0 && lines[^1] == "") lines.RemoveAt(lines.Count - 1);
        _chars = new[] { "" }.Concat(lines).Append(" ").ToArray();
        if (_chars.Length > 300)
        {
            const string extra = "¤€£°äöüÄÖÜßéèêàç";
            var allow = new List<int> { 0 };
            for (int i = 1; i < _chars.Length; i++)
            {
                var s = _chars[i];
                if (s.Length == 1 && ((s[0] >= 32 && s[0] <= 126) || extra.IndexOf(s[0]) >= 0)) allow.Add(i);
            }
            _allowIdx = allow.ToArray();
        }
    }

    /* ---- Textzeilen finden (DB Modell) mit ArrayPool<float> (0 LOH) & Forward-Scatter ohne lab-Array ---- */
    List<Box> Detect(PaddleImage img, Roi? roi = null, int detMax = DetMax)
    {
        double rx = roi.HasValue ? Math.Max(0, roi.Value.X) : 0;
        double ry = roi.HasValue ? Math.Max(0, roi.Value.Y) : 0;
        double rw = roi.HasValue ? Math.Min(img.W - rx, roi.Value.W) : img.W;
        double rh = roi.HasValue ? Math.Min(img.H - ry, roi.Value.H) : img.H;
        if (rw < 8 || rh < 8) return new List<Box>();

        double r = 1;
        if (Math.Max(rw, rh) > detMax) r = detMax / Math.Max(rw, rh);
        if (Math.Min(rw, rh) * r < DetMin) r = DetMin / Math.Min(rw, rh);
        r = Math.Min(r, 2400.0 / Math.Max(rw, rh));
        int W = Math.Max(32, (int)Math.Round(rw * r / 32) * 32), H = Math.Max(32, (int)Math.Round(rh * r / 32) * 32);
        double sx = rw / W, sy = rh / H;
        int plane = W * H, tLen = 3 * plane;

        var tArr = ArrayPool<float>.Shared.Rent(tLen);
        var bm = ArrayPool<bool>.Shared.Rent(plane);
        int[] stack = null;
        var boxes = new List<Box>();
        try
        {
            var t = new DenseTensor<float>(new Memory<float>(tArr, 0, tLen), new[] { 1, 3, H, W });
            var buf = tArr.AsSpan(0, tLen);
            byte[] bgr = img.Bgr;
            int iw = img.W, ih = img.H, rowStride = iw * 3;
            double maxX = iw - 1.001, maxY = ih - 1.001;
            var x0s = new int[W]; var fxs = new float[W];
            for (int x = 0; x < W; x++)
            {
                double fx = rx + (x + 0.5) * sx - 0.5;
                if (fx < 0) fx = 0; else if (fx > maxX) fx = maxX;
                int xi = (int)fx; x0s[x] = xi * 3; fxs[x] = (float)(fx - xi);
            }
            const float inv127 = 1f / 127.5f;
            for (int y = 0; y < H; y++)
            {
                double fy = ry + (y + 0.5) * sy - 0.5;
                if (fy < 0) fy = 0; else if (fy > maxY) fy = maxY;
                int yi = (int)fy, r0 = yi * rowStride, r1 = r0 + rowStride, oRow = y * W;
                float dy = (float)(fy - yi);
                for (int x = 0; x < W; x++)
                {
                    float dx = fxs[x]; int ox = x0s[x], i00 = r0 + ox, i10 = i00 + 3, i01 = r1 + ox, i11 = i01 + 3;
                    int o = oRow + x;
                    float b0 = bgr[i00] + (bgr[i10] - bgr[i00]) * dx, b1 = bgr[i01] + (bgr[i11] - bgr[i01]) * dx;
                    float g0 = bgr[i00 + 1] + (bgr[i10 + 1] - bgr[i00 + 1]) * dx, g1 = bgr[i01 + 1] + (bgr[i11 + 1] - bgr[i01 + 1]) * dx;
                    float rr0 = bgr[i00 + 2] + (bgr[i10 + 2] - bgr[i00 + 2]) * dx, rr1 = bgr[i01 + 2] + (bgr[i11 + 2] - bgr[i01 + 2]) * dx;
                    buf[o] = (b0 + (b1 - b0) * dy) * inv127 - 1f;
                    buf[plane + o] = (g0 + (g1 - g0) * dy) * inv127 - 1f;
                    buf[2 * plane + o] = (rr0 + (rr1 - rr0) * dy) * inv127 - 1f;
                }
            }

            using var res = _det.Run(new[] { NamedOnnxValue.CreateFromTensor(_det.InputMetadata.Keys.First(), t) });
            var predTensor = (DenseTensor<float>)res.First().AsTensor<float>();
            ReadOnlySpan<float> pred = predTensor.Buffer.Span;

            // Forward-Scatter 2x2 Dilatation (spart 75% pred-Reads & zählt fg für kleinen Stack)
            Array.Clear(bm, 0, plane);
            int fg = 0;
            for (int y = 0; y < H; y++)
            {
                int oRow = y * W; bool hasY1 = y + 1 < H;
                for (int x = 0; x < W; x++)
                {
                    int o = oRow + x;
                    if (pred[o] > DetTh)
                    {
                        if (!bm[o]) { bm[o] = true; fg++; }
                        bool hasX1 = x + 1 < W;
                        if (hasX1 && !bm[o + 1]) { bm[o + 1] = true; fg++; }
                        if (hasY1)
                        {
                            if (!bm[o + W]) { bm[o + W] = true; fg++; }
                            if (hasX1 && !bm[o + W + 1]) { bm[o + W + 1] = true; fg++; }
                        }
                    }
                }
            }
            if (fg == 0) return boxes;
            stack = ArrayPool<int>.Shared.Rent(fg);
            var rowMin = new int[H]; var rowMax = new int[H]; var touchedY = new int[H];
            Array.Fill(rowMin, int.MaxValue); Array.Fill(rowMax, -1);

            for (int p = 0; p < plane; p++)
            {
                if (!bm[p]) continue;
                int sp = 0; bm[p] = false; stack[sp++] = p;
                int cnt = 0, core = 0, tCnt = 0;
                double sum = 0, sxm = 0, sym = 0, sxx = 0, syy = 0, sxy = 0;
                while (sp > 0)
                {
                    int q = stack[--sp];
                    int qx = q % W, qy = q / W;
                    cnt++;
                    if (pred[q] > DetTh) { sum += pred[q]; core++; }
                    sxm += qx; sym += qy; sxx += (double)qx * qx; syy += (double)qy * qy; sxy += (double)qx * qy;
                    if (rowMax[qy] < 0) touchedY[tCnt++] = qy;
                    if (qx < rowMin[qy]) rowMin[qy] = qx;
                    if (qx > rowMax[qy]) rowMax[qy] = qx;
                    for (int dy = -1; dy <= 1; dy++)
                    {
                        int ny = qy + dy; if (ny < 0 || ny >= H) continue;
                        int nRow = ny * W;
                        for (int dx = -1; dx <= 1; dx++)
                        {
                            if (dx == 0 && dy == 0) continue;
                            int nx = qx + dx; if (nx < 0 || nx >= W) continue;
                            int n = nRow + nx;
                            if (bm[n]) { bm[n] = false; stack[sp++] = n; }
                        }
                    }
                }
                double score = core > 0 ? sum / core : 0;
                if (cnt >= 6 && score >= BoxTh)
                {
                    double mx = sxm / cnt, my = sym / cnt;
                    double cxx = sxx - cnt * mx * mx, cyy = syy - cnt * my * my, cxy = sxy - cnt * mx * my;
                    double a = 0.5 * Math.Atan2(2 * cxy, cxx - cyy);
                    if (a > Math.PI / 4) a -= Math.PI / 2; else if (a < -Math.PI / 4) a += Math.PI / 2;
                    double ca = Math.Cos(a), sa = Math.Sin(a);
                    (double u0, double u1, double v0, double v1) Ext(double c, double s)
                    {
                        double U0 = 1e18, U1 = -1e18, V0 = 1e18, V1 = -1e18;
                        for (int k = 0; k < tCnt; k++)
                        {
                            int qy = touchedY[k]; double dy = qy - my;
                            double dx0 = rowMin[qy] - mx, dx1 = rowMax[qy] - mx;
                            double uA = dx0 * c + dy * s, vA = -dx0 * s + dy * c;
                            double uB = dx1 * c + dy * s, vB = -dx1 * s + dy * c;
                            if (uA < U0) U0 = uA; if (uA > U1) U1 = uA; if (vA < V0) V0 = vA; if (vA > V1) V1 = vA;
                            if (uB < U0) U0 = uB; if (uB > U1) U1 = uB; if (vB < V0) V0 = vB; if (vB > V1) V1 = vB;
                        }
                        return (U0, U1 + 1, V0, V1 + 1);
                    }
                    var (e0, e1, f0, f1) = Ext(ca, sa);
                    if (e1 - e0 < (f1 - f0) * 1.6) { a = 0; ca = 1; sa = 0; (e0, e1, f0, f1) = Ext(ca, sa); }
                    double bw = e1 - e0, bh = f1 - f0;
                    if (Math.Min(bw, bh) >= 3)
                    {
                        double d = bw * bh * Unclip / (2 * (bw + bh));
                        double cu = (e0 + e1) / 2, cv = (f0 + f1) / 2;
                        bw += 2 * d; bh += 2 * d;
                        if (Math.Min(bw, bh) >= 5 && bh <= bw * 2.2 && bh <= H * 0.22)
                        {
                            double cx = mx + cu * ca - cv * sa, cy = my + cu * sa + cv * ca;
                            boxes.Add(new Box(rx + cx * sx, ry + cy * sy, bw * Math.Sqrt(ca * sx * ca * sx + sa * sy * sa * sy), bh * Math.Sqrt(sa * sx * sa * sx + ca * sy * ca * sy), Math.Atan2(sa * sy, ca * sx), score));
                        }
                    }
                }
                for (int k = 0; k < tCnt; k++) { int qy = touchedY[k]; rowMin[qy] = int.MaxValue; rowMax[qy] = -1; }
            }
        }
        finally
        {
            ArrayPool<float>.Shared.Return(tArr);
            ArrayPool<bool>.Shared.Return(bm);
            if (stack != null) ArrayPool<int>.Shared.Return(stack);
        }
        return boxes.OrderBy(b => b.Cy - b.H / 2).ThenBy(b => b.Cx).ToList();
    }

    /* ---- Zeilen lesen (CTC) mit Width-Bounded Batching (MAX_BATCH=14, MAX_COLS=2560) & ArrayPool<float> ---- */
    (string t, double c)[] Recognize(PaddleImage img, List<Box> boxes)
    {
        var outp = new (string, double)[boxes.Count];
        if (boxes.Count == 0) return outp;
        var order = Enumerable.Range(0, boxes.Count).OrderBy(i => boxes[i].W / boxes[i].H).ToList();
        const int MaxBatch = 14, MaxCols = 2560, MinW = 192;
        var widths = order.Select(i => Math.Min(3200, Math.Max(MinW, (int)Math.Ceiling(RecH * boxes[i].W / boxes[i].H / 8.0) * 8))).ToList();
        byte[] bgr = img.Bgr;
        int iw = img.W, ih = img.H, rowStride = iw * 3;
        double maxX = iw - 1.001, maxY = ih - 1.001;
        const float inv127 = 1f / 127.5f;

        for (int k = 0; k < order.Count; )
        {
            int w0 = widths[k], IW = w0;
            var ids = new List<int> { order[k] };
            k++;
            while (k < order.Count && ids.Count < MaxBatch)
            {
                int wn = widths[k];
                if (wn > w0 * 1.35 || (ids.Count + 1) * wn > MaxCols) break;
                IW = wn; ids.Add(order[k]); k++;
            }
            int plane = IW * RecH, tLen = ids.Count * 3 * plane;
            var tArr = ArrayPool<float>.Shared.Rent(tLen);
            try
            {
                var t = new DenseTensor<float>(new Memory<float>(tArr, 0, tLen), new[] { ids.Count, 3, RecH, IW });
                var buf = tArr.AsSpan(0, tLen);
                for (int n = 0; n < ids.Count; n++)
                {
                    var b = boxes[ids[n]];
                    int ww = Math.Max(1, Math.Min(IW, (int)Math.Ceiling(RecH * b.W / b.H)));
                    double ca = Math.Cos(b.A), sa = Math.Sin(b.A); int bas = n * 3 * plane;
                    double stepU = b.W / ww, stepV = b.H / RecH;
                    double dux = stepU * ca, duy = stepU * sa, dvx = -stepV * sa, dvy = stepV * ca;
                    double u0 = -0.5 * b.W + 0.5 * stepU, v0 = -0.5 * b.H + 0.5 * stepV;
                    double rowX = b.Cx + u0 * ca - v0 * sa - 0.5, rowY = b.Cy + u0 * sa + v0 * ca - 0.5;
                    for (int y = 0; y < RecH; y++)
                    {
                        double sx = rowX, sy = rowY; int oRow = bas + y * IW;
                        for (int x = 0; x < ww; x++)
                        {
                            double cx = sx < 0 ? 0 : sx > maxX ? maxX : sx;
                            double cy = sy < 0 ? 0 : sy > maxY ? maxY : sy;
                            int xi = (int)cx, yi = (int)cy;
                            float fx = (float)(cx - xi), fy = (float)(cy - yi);
                            int i00 = yi * rowStride + xi * 3, i10 = i00 + 3, i01 = i00 + rowStride, i11 = i01 + 3;
                            int o = oRow + x;
                            float b0 = bgr[i00] + (bgr[i10] - bgr[i00]) * fx, b1 = bgr[i01] + (bgr[i11] - bgr[i01]) * fx;
                            float g0 = bgr[i00 + 1] + (bgr[i10 + 1] - bgr[i00 + 1]) * fx, g1 = bgr[i01 + 1] + (bgr[i11 + 1] - bgr[i01 + 1]) * fx;
                            float rr0 = bgr[i00 + 2] + (bgr[i10 + 2] - bgr[i00 + 2]) * fx, rr1 = bgr[i01 + 2] + (bgr[i11 + 2] - bgr[i01 + 2]) * fx;
                            buf[o] = (b0 + (b1 - b0) * fy) * inv127 - 1f;
                            buf[plane + o] = (g0 + (g1 - g0) * fy) * inv127 - 1f;
                            buf[2 * plane + o] = (rr0 + (rr1 - rr0) * fy) * inv127 - 1f;
                            sx += dux; sy += duy;
                        }
                        if (ww < IW)
                        {
                            int pad = IW - ww;
                            buf.Slice(oRow + ww, pad).Clear();
                            buf.Slice(plane + oRow + ww, pad).Clear();
                            buf.Slice(2 * plane + oRow + ww, pad).Clear();
                        }
                        rowX += dvx; rowY += dvy;
                    }
                }
                using var res = _rec.Run(new[] { NamedOnnxValue.CreateFromTensor(_rec.InputMetadata.Keys.First(), t) });
                var ot = (DenseTensor<float>)res.First().AsTensor<float>();
                int T = ot.Dimensions[1], C = ot.Dimensions[2];
                ReadOnlySpan<float> p = ot.Buffer.Span;
                for (int n = 0; n < ids.Count; n++)
                {
                    var sb = new System.Text.StringBuilder(); double conf = 0; int cnt = 0, last = 0;
                    for (int s2 = 0; s2 < T; s2++)
                    {
                        int best = 0; float bv = -1e9f; int off = (n * T + s2) * C;
                        if (_allowIdx != null)
                        {
                            for (int j = 0; j < _allowIdx.Length; j++) { int c = _allowIdx[j]; if (c < C && p[off + c] > bv) { bv = p[off + c]; best = c; } }
                        }
                        else
                        {
                            for (int c = 0; c < C; c++) if (p[off + c] > bv) { bv = p[off + c]; best = c; }
                        }
                        if (best > 0 && best != last) { sb.Append(best < _chars.Length ? _chars[best] : ""); conf += bv; cnt++; }
                        last = best;
                    }
                    outp[ids[n]] = (sb.ToString(), cnt > 0 ? conf / cnt : 0);
                }
            }
            finally
            {
                ArrayPool<float>.Shared.Return(tArr);
            }
        }
        return outp;
    }

    static readonly Regex Cjk = new("[\u3000-\u9fff\uff00-\uffef]");
    static readonly Regex PriceRe = new(@"^([^0-9]{0,2}?)([0-9][0-9.,' ]*[kKmM]?)(\s*/\s*(?:[S5$][CcGgOo0][UuVv0l1]?|[Uu][NnMmRr][Ii1l][Tt]).*)$", RegexOptions.IgnoreCase);
    static readonly Regex SuffixRe = new(@"^(\s*/\s*)[S5$][CcGgOo0][A-Za-z0-9]{0,2}", RegexOptions.IgnoreCase);
    static readonly Regex UnitSuffixRe = new(@"^(\s*/\s*)[Uu][NnMmRr][Ii1l][Tt]", RegexOptions.IgnoreCase);
    static readonly Regex ScuQtyRe = new(@"^[0-9Oo][\d.,' ]*\s*[S5$][CcGgOo0][UuVv]$", RegexOptions.IgnoreCase);
    static readonly Regex CleanPriceRe = new(@"^[¤$€£]?(?:\d{1,3}(?:[.,']\d{3})*(?:[.,]\d{1,2})?|\d{1,7}(?:[.,]\d{1,9})?)[kKmM]?\s*/\s*(?:SCU|UNIT)$", RegexOptions.IgnoreCase);
    static readonly Regex ZeroDecRe = new(@"^0[.,]\d{1,4}$");
    static readonly Regex ThouDecRe = new(@"^\d{1,3}(?:[.,' ]\d{3})+[.,]\d{1,2}$");
    static readonly Regex ThouRe = new(@"^\d{1,3}(?:[.,' ]\d{3})+$");
    static readonly Regex DecRe = new(@"^\d+[.,]\d{1,2}$");
    static readonly Regex PriceSlashRe = new(@"/\s*(?:SCU|UNIT)", RegexOptions.IgnoreCase);
    static readonly Regex StatusLeadRe = new(@"^(?:LOW|MED|HIGH|MAX|OUT|NO|CRIT|IN\s+DEMAND)", RegexOptions.IgnoreCase);
    static readonly Regex StatusWordRe = new(@"(?:INVENT|STOCK|DEMAND)", RegexOptions.IgnoreCase);

    public static string Tidy(string t)
    {
        t = Cjk.Replace(t, "").Trim();
        var m = PriceRe.Match(t);
        if (m.Success)
        {
            bool hadCur = m.Groups[1].Value.IndexOfAny(new[] { '¤', '$', '€', '£' }) >= 0;
            var rawN = m.Groups[2].Value.Trim();
            string n;
            if (Regex.IsMatch(rawN, "[kKmM]$", RegexOptions.IgnoreCase))
                n = Regex.Replace(Regex.Replace(rawN.Replace(',', '.'), "[^0-9.kKmM]", ""), @"^0+(?=\d)", "");
            else if (ZeroDecRe.IsMatch(rawN))
                n = rawN.Replace(',', '.');
            else if (ThouDecRe.IsMatch(rawN))
            {
                int sep = Math.Max(rawN.LastIndexOf('.'), rawN.LastIndexOf(','));
                var intPart = Regex.Replace(Regex.Replace(rawN[..sep], "[.,' ]", ""), @"^0+(?=\d)", "");
                if (intPart.Length == 0) intPart = "0";
                n = intPart + "." + rawN[(sep + 1)..];
            }
            else if (ThouRe.IsMatch(rawN))
                n = Regex.Replace(rawN, "[.,' ]", "").TrimStart('0');
            else if (DecRe.IsMatch(rawN))
                n = Regex.Replace(rawN.Replace(',', '.'), @"^0+(?=[1-9]|0\.)", "");
            else
                n = Regex.Replace(rawN, "[^0-9]", "").TrimStart('0');
            if (n.Length > 0)
            {
                var suf = SuffixRe.Replace(m.Groups[3].Value, "$1SCU");
                suf = UnitSuffixRe.Replace(suf, "$1UNIT");
                t = (hadCur ? "¤" : "") + n + suf;
            }
        }
        return t;
    }

    static List<Line> ToLines(List<Box> boxes, (string t, double c)[] texts)
    {
        var lines = new List<Line>();
        for (int i = 0; i < boxes.Count; i++)
        {
            var (tx, c) = texts[i];
            if (string.IsNullOrEmpty(tx) || c < 0.35) continue;
            var t = Tidy(tx); if (t.Length == 0) continue;
            var b = boxes[i];
            lines.Add(new Line(t, (int)Math.Round(b.Cx - b.W / 2), (int)Math.Round(b.Cy - b.H / 2), (int)Math.Round(b.W), (int)Math.Round(b.H), Math.Round(c, 2), i, Math.Round(b.A, 4)));
        }
        return lines;
    }

    static readonly Regex TermRe = new(@"SHOP|INVENT|QUANTIT|CARGO|DEMAND|COMMODIT|BALANCE|MARKET|STOCK|SCU|UNIT", RegexOptions.IgnoreCase);
    static readonly Regex QtyRe = new(@"/\s*(?:[S5$]|UNIT)|[S5$]C[UO0V]", RegexOptions.IgnoreCase);
    static readonly Regex WordRe = new(@"[A-Za-z]{5,}");

    static double NearAngle(List<Box> bs, Box b, double fallback)
    {
        if (b.W >= b.H * 3.5) return b.A;
        double bestD = 1e9, bestA = fallback;
        foreach (var o in bs)
        {
            if (o.W < o.H * 3.0) continue;
            double d = Math.Abs(o.Cy - b.Cy) + Math.Abs(o.Cx - b.Cx) * 0.25;
            if (d < bestD) { bestD = d; bestA = o.A; }
        }
        return bestA;
    }

    static List<Line> FindMissingGeo(List<Box> bs, List<Line> ls, double medAng)
    {
        var outL = new List<Line>();
        foreach (var l in ls)
        {
            if (!ScuQtyRe.IsMatch(l.T.Trim())) continue;
            var b = bs[l.I]; double a = NearAngle(bs, b, medAng), ca = Math.Cos(a), sa = Math.Sin(a);
            double dy = b.H * 0.88, pw = Math.Max(b.W * 1.45, b.H * 5.2), su = (b.W - pw) / 2.0;
            double gx = b.Cx + su * ca - dy * sa, gy = b.Cy + su * sa + dy * ca;
            bool ok = ls.Any(o => o.I != l.I && o.C >= 0.90 && CleanPriceRe.IsMatch(o.T.Trim())
                && Math.Abs((o.X + o.W / 2.0) - gx) < pw * 0.75 && Math.Abs((o.Y + o.H / 2.0) - gy) < b.H * 1.0);
            if (!ok) outL.Add(l);
        }
        return outL;
    }

    // Exaktes separables INTER_AREA Row-Streaming auf max. 2400px (nur 28 KB L1-Puffer, 2-3x schneller & schärfere Ziffern)
    static PaddleImage DownscaleIfNeeded(PaddleImage src)
    {
        int m = Math.Max(src.W, src.H);
        if (m <= MaxDim) return src;
        double k = (double)MaxDim / m;
        int w = Math.Max(1, (int)Math.Round(src.W * k)), h = Math.Max(1, (int)Math.Round(src.H * k));
        var dst = new byte[w * h * 3];
        double sx = (double)src.W / w, sy = (double)src.H / h;
        float invArea = (float)(1.0 / (sx * sy));
        byte[] bgr = src.Bgr; int sw = src.W, sh = src.H;
        var x0s = new int[w]; var x1s = new int[w];
        var xwL = new float[w]; var xwR = new float[w];
        for (int x = 0; x < w; x++)
        {
            double fx0 = x * sx, fx1 = Math.Min(sw, (x + 1) * sx);
            int ix0 = (int)fx0, ix1 = Math.Min(sw - 1, (int)Math.Ceiling(fx1) - 1);
            x0s[x] = ix0; x1s[x] = ix1;
            if (ix0 == ix1) { xwL[x] = (float)(fx1 - fx0); xwR[x] = 0f; }
            else { xwL[x] = (float)((ix0 + 1) - fx0); xwR[x] = (float)(fx1 - ix1); }
        }
        var rowAcc = new float[w * 3];
        for (int y = 0; y < h; y++)
        {
            Array.Clear(rowAcc, 0, rowAcc.Length);
            double fy0 = y * sy, fy1 = Math.Min(sh, (y + 1) * sy);
            int iy0 = (int)fy0, iy1 = Math.Min(sh - 1, (int)Math.Ceiling(fy1) - 1);
            for (int yy = iy0; yy <= iy1; yy++)
            {
                float wy = (iy0 == iy1) ? (float)(fy1 - fy0) : (yy == iy0 ? (float)((iy0 + 1) - fy0) : yy == iy1 ? (float)(fy1 - iy1) : 1f);
                int rowOff = yy * sw * 3;
                for (int x = 0; x < w; x++)
                {
                    int ix0 = x0s[x], ix1 = x1s[x], p = rowOff + ix0 * 3;
                    float wl = xwL[x];
                    float b = bgr[p] * wl, g = bgr[p + 1] * wl, r = bgr[p + 2] * wl;
                    for (int xx = ix0 + 1; xx < ix1; xx++)
                    {
                        p += 3; b += bgr[p]; g += bgr[p + 1]; r += bgr[p + 2];
                    }
                    if (ix1 > ix0)
                    {
                        p += 3; float wr = xwR[x];
                        b += bgr[p] * wr; g += bgr[p + 1] * wr; r += bgr[p + 2] * wr;
                    }
                    int ai = x * 3;
                    rowAcc[ai] += b * wy; rowAcc[ai + 1] += g * wy; rowAcc[ai + 2] += r * wy;
                }
            }
            int dstOff = y * w * 3;
            for (int x = 0; x < w; x++)
            {
                int ai = x * 3, di = dstOff + x * 3;
                int vb = (int)(rowAcc[ai] * invArea + 0.5f), vg = (int)(rowAcc[ai + 1] * invArea + 0.5f), vr = (int)(rowAcc[ai + 2] * invArea + 0.5f);
                dst[di] = (byte)(vb < 0 ? 0 : vb > 255 ? 255 : vb);
                dst[di + 1] = (byte)(vg < 0 ? 0 : vg > 255 ? 255 : vg);
                dst[di + 2] = (byte)(vr < 0 ? 0 : vr > 255 ? 255 : vr);
            }
        }
        return new PaddleImage(w, h, dst);
    }

    public JsonObject Read(PaddleImage img)
    {
        if (_disposed) return null;
        lock (Lock) { _activeReads++; _lastUsedTicks = Environment.TickCount64; }
        try
        {
            lock (_runLock)
            {
                if (_disposed) return null;
                return ReadCore(img);
            }
        }
        finally
        {
            lock (Lock) { _activeReads--; _lastUsedTicks = Environment.TickCount64; }
        }
    }

    JsonObject ReadCore(PaddleImage img)
    {
        img = DownscaleIfNeeded(img);
        var passes = new List<(string name, List<Line> lines)>();
        bool usedCachedRoi = false;
        List<Box> b1 = null;
        List<Line> l1 = null;

        // Scroll-ROI-Cache (25s, gleiche Auflösung): Rand-Check auf rohen bTry-Boxen VOR Recognize!
        if (_lastRoi is CachedRoi cr && cr.ImgW == img.W && cr.ImgH == img.H && Environment.TickCount64 - cr.Ticks < 25_000)
        {
            var bTry = Detect(img, new Roi(cr.X, cr.Y, cr.W, cr.H), 1600);
            bool clipped = bTry.Any(b =>
                (cr.X > 8 && b.Cx - b.W * 0.5 < cr.X + 6) || (cr.Y > 8 && b.Cy - b.H * 0.5 < cr.Y + 6)
                || (cr.X + cr.W < img.W - 8 && b.Cx + b.W * 0.5 > cr.X + cr.W - 6)
                || (cr.Y + cr.H < img.H - 8 && b.Cy + b.H * 0.5 > cr.Y + cr.H - 6));
            if (!clipped && bTry.Count >= 6)
            {
                var lTry = ToLines(bTry, Recognize(img, bTry));
                if (lTry.Count(l => TermRe.IsMatch(l.T)) >= 3 && lTry.Count(l => CleanPriceRe.IsMatch(l.T.Trim())) >= 2)
                {
                    b1 = bTry; l1 = lTry; usedCachedRoi = true;
                    _lastRoi = cr with { Ticks = Environment.TickCount64 };
                }
                else _lastRoi = null;
            }
            else _lastRoi = null;
        }
        if (b1 == null)
        {
            b1 = Detect(img);
            l1 = ToLines(b1, Recognize(img, b1));
        }

        var angs = b1.Where(b => b.W > b.H * 2.5).Select(b => b.A).OrderBy(a => a).ToList();
        double medAng = angs.Count >= 5 ? Math.Round(angs[angs.Count / 2], 4) : 0.0;
        double angSpread = angs.Count >= 2 ? angs[^1] - angs[0] : 0.0;
        passes.Add(("paddle", l1));

        var baseB = b1;
        var baseL = l1;
        var cleanPrices1 = l1.Where(l => CleanPriceRe.IsMatch(l.T.Trim()) && l.C >= 0.88).ToList();
        int badPrices1 = l1.Count(l => PriceSlashRe.IsMatch(l.T) && !CleanPriceRe.IsMatch(l.T.Trim()));
        int statusLines1 = l1.Count(l => StatusLeadRe.IsMatch(l.T.Trim()) && StatusWordRe.IsMatch(l.T));
        var missingGeo1 = FindMissingGeo(b1, l1, medAng);
        var pi1 = l1.Where(l => QtyRe.IsMatch(l.T) && !WordRe.IsMatch(l.T) && (l.C < 0.95 || !CleanPriceRe.IsMatch(l.T.Trim()))).ToList();

        var hits = l1.Where(l => TermRe.IsMatch(l.T)).ToList();
        if (!usedCachedRoi && hits.Count >= 3)
        {
            double x1 = hits.Min(l => l.X), y1 = hits.Min(l => l.Y), x2 = hits.Max(l => l.X + l.W), y2 = hits.Max(l => l.Y + l.H);
            double spanW = x2 - x1, spanH = y2 - y1;
            double pxL = Math.Max(img.W * .08, spanW * .16), pxR = Math.Max(img.W * .08, spanW * .12);
            double py = Math.Max(img.H * .08, spanH * .10);
            double X = Math.Max(0, x1 - pxL), Y = Math.Max(0, y1 - py);
            double W = Math.Min(img.W, x2 + pxR) - X, H = Math.Min(img.H, y2 + py) - Y;
            if (W > 100 && H > 100 && W * H < img.W * (double)img.H * .85)
            {
                if (spanW >= img.W * 0.35 && W * H < img.W * (double)img.H * .78)
                    _lastRoi = new CachedRoi(X, Y, W, H, img.W, img.H, Environment.TickCount64);
                double r1 = Math.Min(1.0, DetMax / (double)Math.Max(img.W, img.H));
                bool skipRoi = Math.Max(W, H) * r1 >= 1350 && Math.Abs(medAng) < 0.04 && angSpread < 0.08 && cleanPrices1.Count >= Math.Max(4, statusLines1) && missingGeo1.Count == 0 && badPrices1 == 0 && pi1.Count == 0;
                if (!skipRoi)
                {
                    var b2 = Detect(img, new Roi(X, Y, W, H), 1600);
                    // Diff-Rec: nur reine Textzeilen (>=3 Zeichen, keine Ziffern, kein SCU/UNIT) übernehmen; Preise/Zahlen immer neu lesen!
                    var usedL1 = new bool[l1.Count];
                    var reused = new Line?[b2.Count];
                    var todoB = new List<Box>();
                    for (int bi = 0; bi < b2.Count; bi++)
                    {
                        var b = b2[bi];
                        int bestJ = -1; double bestD = 1e9;
                        for (int j = 0; j < l1.Count; j++)
                        {
                            if (usedL1[j]) continue;
                            var l = l1[j]; var lt = l.T.Trim();
                            if (lt.Length < 3 || l.C < 0.95 || lt.Any(char.IsDigit) || QtyRe.IsMatch(lt)) continue;
                            double mh = Math.Max(b.H, l.H);
                            double dx = Math.Abs((l.X + l.W * 0.5) - b.Cx), dy = Math.Abs((l.Y + l.H * 0.5) - b.Cy);
                            if (dx < mh * 0.55 && dy < mh * 0.42 && l.W >= b.W * 0.85 && l.W <= b.W * 1.18 && l.H >= b.H * 0.80 && l.H <= b.H * 1.25)
                            {
                                double d = dx + dy;
                                if (d < bestD) { bestD = d; bestJ = j; }
                            }
                        }
                        if (bestJ >= 0) { usedL1[bestJ] = true; reused[bi] = l1[bestJ] with { I = bi }; }
                        else todoB.Add(b);
                    }
                    var todoTexts = todoB.Count > 0 ? Recognize(img, todoB) : Array.Empty<(string, double)>();
                    var l2 = new List<Line>(b2.Count);
                    int tk = 0;
                    for (int bi = 0; bi < b2.Count; bi++)
                    {
                        if (reused[bi].HasValue) { l2.Add(reused[bi].Value); continue; }
                        var (tx, c) = todoTexts[tk++];
                        if (string.IsNullOrEmpty(tx) || c < 0.35) continue;
                        var t = Tidy(tx); if (t.Length == 0) continue;
                        var b = b2[bi];
                        l2.Add(new Line(t, (int)Math.Round(b.Cx - b.W / 2), (int)Math.Round(b.Cy - b.H / 2), (int)Math.Round(b.W), (int)Math.Round(b.H), Math.Round(c, 2), bi, Math.Round(b.A, 4)));
                    }
                    if (l2.Count >= 4)
                    {
                        passes.Add(("paddle-t", l2));
                        baseB = b2; baseL = l2;
                    }
                }
            }
        }

        // Selektive Nachlese auf dem BESTEN Pass (paddle-t falls gelaufen, sonst paddle)
        var pi = baseL.Where(l => QtyRe.IsMatch(l.T) && !WordRe.IsMatch(l.T) && (l.C < 0.95 || !CleanPriceRe.IsMatch(l.T.Trim()))).ToList();
        var pb = pi.Select(l => { var b = baseB[l.I]; return b with { W = b.W + b.H * 0.6, H = b.H * 0.9 }; }).ToList();
        var missingGeo = FindMissingGeo(baseB, baseL, medAng);
        var geo = new List<Box>();
        foreach (var l in missingGeo)
        {
            var b = baseB[l.I];
            double a = NearAngle(baseB, b, medAng), ca = Math.Cos(a), sa = Math.Sin(a);
            double dy = b.H * 0.88, pw = Math.Max(b.W * 1.45, b.H * 5.2), su = (b.W - pw) / 2.0;
            geo.Add(new Box(b.Cx + su * ca - dy * sa, b.Cy + su * sa + dy * ca, pw, b.H * 0.85, a, 0.9));
        }
        if (pb.Count > 0 || geo.Count > 0)
        {
            var allBoxes = new List<Box>(pb.Count + geo.Count);
            allBoxes.AddRange(pb); allBoxes.AddRange(geo);
            var allTexts = Recognize(img, allBoxes);
            if (pb.Count > 0)
            {
                var l3 = ToLines(pb, allTexts.Take(pb.Count).ToArray());
                var repl = new Dictionary<int, Line>();
                foreach (var n in l3) repl[pi[n.I].I] = n;
                passes.Add(("paddle-p", baseL.Select(l => repl.TryGetValue(l.I, out var n) ? n : l).ToList()));
            }
            if (geo.Count > 0)
            {
                var l4 = ToLines(geo, allTexts.Skip(pb.Count).ToArray());
                if (l4.Count > 0)
                {
                    var kept = baseL.Where(o => !l4.Any(g => Math.Abs((o.Y + o.H / 2.0) - (g.Y + g.H / 2.0)) < Math.Max(o.H, g.H) * 0.65 && Math.Abs((o.X + o.W / 2.0) - (g.X + g.W / 2.0)) < Math.Max(o.W, g.W) * 0.75)).ToList();
                    kept.AddRange(l4);
                    passes.Add(("paddle-geo", kept));
                }
            }
        }
        var arr = new JsonArray();
        foreach (var (name, lines) in passes)
        {
            var la = new JsonArray();
            foreach (var l in lines) la.Add(new JsonObject { ["t"] = l.T, ["x"] = l.X, ["y"] = l.Y, ["w"] = l.W, ["h"] = l.H, ["c"] = l.C, ["a"] = l.A });
            arr.Add(new JsonObject { ["name"] = name, ["w"] = img.W, ["h"] = img.H, ["angle"] = medAng, ["lines"] = la });
        }
        return new JsonObject { ["ok"] = true, ["engine"] = "paddle", ["passes"] = arr };
    }
}

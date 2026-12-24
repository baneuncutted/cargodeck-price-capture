using System.Drawing;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using System.Threading;

namespace CargoDeckScanner;

// Pure-C# ISO-18004 Byte-Mode ECC-L QR encoder (Versions 1..5, up to 106 UTF-8 bytes, 0 external deps).
static class QrCode
{
    static byte GfMul(byte a, byte b)
    {
        byte r = 0;
        for (int i = 0; i < 8; i++)
        {
            if ((b & 1) != 0) r ^= a;
            bool hi = (a & 0x80) != 0;
            a <<= 1;
            if (hi) a ^= 0x1D;
            b >>= 1;
        }
        return r;
    }

    static byte[] RsEc(byte[] data, int ecLen)
    {
        var gen = new byte[] { 1 };
        for (int i = 0; i < ecLen; i++)
        {
            byte p = 1;
            for (int k = 0; k < i; k++) p = GfMul(p, 2);
            var nxt = new byte[gen.Length + 1];
            for (int j = 0; j < gen.Length; j++)
            {
                nxt[j] ^= gen[j];
                nxt[j + 1] ^= GfMul(gen[j], p);
            }
            gen = nxt;
        }
        var rem = new byte[data.Length + ecLen];
        Array.Copy(data, rem, data.Length);
        for (int i = 0; i < data.Length; i++)
        {
            byte f = rem[i];
            if (f != 0)
                for (int j = 1; j < gen.Length; j++) rem[i + j] ^= GfMul(gen[j], f);
        }
        var ec = new byte[ecLen];
        Array.Copy(rem, data.Length, ec, 0, ecLen);
        return ec;
    }

    static readonly (int sz, int dataCw, int ecCw, int[] align)[] Specs =
    {
        (21, 19, 7, Array.Empty<int>()),
        (25, 34, 10, new[] { 6, 18 }),
        (29, 55, 15, new[] { 6, 22 }),
        (33, 80, 20, new[] { 6, 26 }),
        (37, 108, 26, new[] { 6, 30 }),
    };

    public static bool[,] EncodeMatrix(string text)
    {
        if (string.IsNullOrEmpty(text)) return null;
        var raw = Encoding.UTF8.GetBytes(text);
        int si = -1;
        for (int i = 0; i < Specs.Length; i++) if (raw.Length <= Specs[i].dataCw - 2) { si = i; break; }
        if (si < 0) return null;
        var (sz, dataCw, ecCw, align) = Specs[si];

        var bits = new List<int>(dataCw * 8);
        void Put(int v, int n) { for (int i = n - 1; i >= 0; i--) bits.Add((v >> i) & 1); }
        Put(0b0100, 4); Put(raw.Length, 8);
        foreach (var b in raw) Put(b, 8);
        Put(0, Math.Min(4, dataCw * 8 - bits.Count));
        while (bits.Count % 8 != 0) bits.Add(0);

        var cw = new byte[dataCw];
        int bi = 0;
        for (int i = 0; i < bits.Count; i += 8)
        {
            int v = 0;
            for (int k = 0; k < 8; k++) v = (v << 1) | bits[i + k];
            cw[bi++] = (byte)v;
        }
        for (int i = bi; i < dataCw; i++) cw[i] = ((i - bi) % 2 == 0) ? (byte)0xEC : (byte)0x11;
        var ec = RsEc(cw, ecCw);
        var full = new byte[dataCw + ecCw];
        Array.Copy(cw, full, dataCw);
        Array.Copy(ec, 0, full, dataCw, ecCw);

        var mat = new bool[sz, sz];
        var fn = new bool[sz, sz];
        void SetFn(int r, int c, bool v) { if (r >= 0 && r < sz && c >= 0 && c < sz) { mat[r, c] = v; fn[r, c] = true; } }
        void Finder(int r0, int c0)
        {
            for (int dr = -1; dr <= 7; dr++)
                for (int dc = -1; dc <= 7; dc++)
                {
                    bool on = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6 && (dr == 0 || dr == 6 || dc == 0 || dc == 6 || (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4));
                    SetFn(r0 + dr, c0 + dc, on);
                }
        }
        Finder(0, 0); Finder(0, sz - 7); Finder(sz - 7, 0);
        for (int i = 8; i < sz - 8; i++) { SetFn(6, i, i % 2 == 0); SetFn(i, 6, i % 2 == 0); }
        foreach (var ar in align)
            foreach (var ac in align)
            {
                if (fn[ar, ac]) continue;
                for (int dr = -2; dr <= 2; dr++)
                    for (int dc = -2; dc <= 2; dc++)
                        SetFn(ar + dr, ac + dc, Math.Max(Math.Abs(dr), Math.Abs(dc)) != 1);
            }
        SetFn(sz - 8, 8, true);
        for (int i = 0; i < 9; i++) if (i != 6) { fn[8, i] = true; fn[i, 8] = true; }
        for (int i = sz - 8; i < sz; i++) fn[8, i] = true;
        for (int i = sz - 7; i < sz; i++) fn[i, 8] = true;

        int bitIdx = 0, totalBits = full.Length * 8;
        bool up = true;
        for (int col = sz - 1; col > 0; col -= 2)
        {
            if (col == 6) col--;
            for (int step = 0; step < sz; step++)
            {
                int r = up ? (sz - 1 - step) : step;
                for (int dc = 0; dc >= -1; dc--)
                {
                    int c = col + dc;
                    if (!fn[r, c])
                    {
                        bool b = bitIdx < totalBits && ((full[bitIdx >> 3] >> (7 - (bitIdx & 7))) & 1) != 0;
                        mat[r, c] = b;
                        bitIdx++;
                    }
                }
            }
            up = !up;
        }

        static int FmtBits(int mask)
        {
            int d = (0b01 << 3) | mask;
            int rem = d << 10;
            for (int i = 4; i >= 0; i--) if ((rem & (1 << (i + 10))) != 0) rem ^= 0x537 << i;
            return ((d << 10) | rem) ^ 0x5412;
        }

        bool[,] best = null;
        int bestPen = int.MaxValue;
        for (int mi = 0; mi < 8; mi++)
        {
            var cand = (bool[,])mat.Clone();
            for (int r = 0; r < sz; r++)
                for (int c = 0; c < sz; c++)
                    if (!fn[r, c] && MaskHit(mi, r, c)) cand[r, c] = !cand[r, c];

            int fb = FmtBits(mi);
            for (int i = 0; i < 15; i++)
            {
                bool bit = ((fb >> i) & 1) != 0;
                int r1 = i < 6 ? i : (i < 8 ? i + 1 : 8);
                int c1 = i < 8 ? 8 : (i > 8 ? 14 - i : 7);
                cand[r1, c1] = bit;
                if (i < 8) cand[8, sz - 1 - i] = bit;
                else cand[sz - 15 + i, 8] = bit;
            }
            int pen = Penalty(cand, sz);
            if (pen < bestPen) { bestPen = pen; best = cand; }
        }
        return best;
    }

    static bool MaskHit(int m, int r, int c) => m switch
    {
        0 => (r + c) % 2 == 0,
        1 => r % 2 == 0,
        2 => c % 3 == 0,
        3 => (r + c) % 3 == 0,
        4 => (r / 2 + c / 3) % 2 == 0,
        5 => (r * c) % 2 + (r * c) % 3 == 0,
        6 => ((r * c) % 2 + (r * c) % 3) % 2 == 0,
        _ => ((r + c) % 2 + (r * c) % 3) % 2 == 0,
    };

    static int Penalty(bool[,] m, int sz)
    {
        int pen = 0, dark = 0;
        for (int r = 0; r < sz; r++)
        {
            int run = 1;
            if (m[r, 0]) dark++;
            for (int c = 1; c < sz; c++)
            {
                if (m[r, c]) dark++;
                if (m[r, c] == m[r, c - 1]) run++;
                else { if (run >= 5) pen += 3 + run - 5; run = 1; }
            }
            if (run >= 5) pen += 3 + run - 5;
        }
        for (int c = 0; c < sz; c++)
        {
            int run = 1;
            for (int r = 1; r < sz; r++)
            {
                if (m[r, c] == m[r - 1, c]) run++;
                else { if (run >= 5) pen += 3 + run - 5; run = 1; }
            }
            if (run >= 5) pen += 3 + run - 5;
        }
        for (int r = 0; r < sz - 1; r++)
            for (int c = 0; c < sz - 1; c++)
                if (m[r, c] == m[r, c + 1] && m[r, c] == m[r + 1, c] && m[r, c] == m[r + 1, c + 1]) pen += 3;
        pen += Math.Abs(dark * 100 / (sz * sz) - 50) / 5 * 10;
        return pen;
    }
}

class QrBox : Control
{
    bool[,] mat;
    Color idleBg = Color.FromArgb(16, 16, 18);
    Color idleFg = Color.FromArgb(134, 134, 143);
    public QrBox()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint, true);
        BackColor = Color.White;
    }
    public void SetTheme(bool light)
    {
        idleBg = light ? Color.FromArgb(0xe4, 0xea, 0xf2) : Color.FromArgb(16, 16, 18);
        idleFg = light ? Color.FromArgb(0x55, 0x64, 0x79) : Color.FromArgb(134, 134, 143);
        Invalidate();
    }
    public void SetText(string text)
    {
        mat = QrCode.EncodeMatrix(text);
        Invalidate();
    }
    protected override void OnPaint(PaintEventArgs e)
    {
        e.Graphics.Clear(mat != null ? Color.White : idleBg);
        if (mat == null)
        {
            TextRenderer.DrawText(e.Graphics, "QR", Font, new Rectangle(0, 0, Width, Height), idleFg, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
            return;
        }
        int n = mat.GetLength(0), quiet = 4, tot = n + quiet * 2;
        int mod = Math.Max(1, Math.Min(Width, Height) / tot);
        int ox = (Width - mod * tot) / 2, oy = (Height - mod * tot) / 2;
        using var b = new SolidBrush(Color.FromArgb(10, 11, 13));
        for (int r = 0; r < n; r++)
            for (int c = 0; c < n; c++)
                if (mat[r, c]) e.Graphics.FillRectangle(b, ox + (c + quiet) * mod, oy + (r + quiet) * mod, mod, mod);
    }
}

// Opt-in local HTTP/1.1 Flight-Deck server using TcpListener (works without Admin/netsh URLACL even in LAN mode!).
class DeckServer : IDisposable
{
    static readonly HashSet<string> AllowedFonts = new(StringComparer.Ordinal)
    {
        "inter-400.woff2", "inter-500.woff2", "inter-600.woff2", "inter-700.woff2",
        "jbmono-400.woff2", "jbmono-600.woff2",
    };
    static readonly byte[] ManifestBytes = Encoding.UTF8.GetBytes(
        "{\"name\":\"Cargo Deck Flight Deck\",\"short_name\":\"CargoDeck\",\"start_url\":\"/\",\"scope\":\"/\",\"display\":\"fullscreen\",\"display_override\":[\"fullscreen\",\"standalone\"],\"orientation\":\"any\",\"background_color\":\"#070708\",\"theme_color\":\"#070708\",\"icons\":[{\"src\":\"/icon.svg\",\"sizes\":\"any\",\"type\":\"image/svg+xml\",\"purpose\":\"any maskable\"}]}");
    static readonly byte[] IconSvgBytes = Encoding.UTF8.GetBytes(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\" fill=\"none\">" +
        "<rect width=\"64\" height=\"64\" rx=\"14\" fill=\"#101012\"/>" +
        "<rect x=\"10\" y=\"10\" width=\"19\" height=\"19\" rx=\"4\" fill=\"#f3f3f4\"/>" +
        "<rect x=\"35\" y=\"10\" width=\"19\" height=\"19\" rx=\"4\" fill=\"#e2a84b\"/>" +
        "<rect x=\"10\" y=\"35\" width=\"19\" height=\"19\" rx=\"4\" fill=\"#f3f3f4\"/>" +
        "<rect x=\"36.5\" y=\"36.5\" width=\"16\" height=\"16\" rx=\"3.5\" stroke=\"#f3f3f4\" stroke-opacity=\".38\" stroke-width=\"3\"/>" +
        "</svg>");

    const int MaxConnPerIp = 6;
    readonly Func<string> getStateJson;
    readonly Func<string, JsonObject, string> handleCmd;
    readonly byte[] deckHtml;
    readonly Dictionary<string, byte[]> fontCache = new(StringComparer.Ordinal);
    readonly SemaphoreSlim connSem = new(16, 16);
    readonly object ipLock = new();
    readonly Dictionary<string, int> connPerIp = new(StringComparer.Ordinal);
    TcpListener listener;
    CancellationTokenSource cts;
    bool running;
    bool curLan;
    int curPort;
    byte[] tokenBytes = Array.Empty<byte>();

    public string Url { get; private set; } = "";
    public string Token { get; private set; } = "";
    public bool Running => running;

    public DeckServer(Func<string> getState, Func<string, JsonObject, string> onCmd)
    {
        getStateJson = getState;
        handleCmd = onCmd;
        deckHtml = LoadHtml();
        var asm = Assembly.GetExecutingAssembly();
        foreach (var fn in AllowedFonts)
        {
            try
            {
                using var s = asm.GetManifestResourceStream("fonts." + fn);
                if (s != null) { using var ms = new MemoryStream(); s.CopyTo(ms); fontCache[fn] = ms.ToArray(); }
            }
            catch { }
        }
    }

    static byte[] LoadHtml()
    {
        try
        {
            using var s = Assembly.GetExecutingAssembly().GetManifestResourceStream("deck.html");
            if (s != null) { using var ms = new MemoryStream(); s.CopyTo(ms); return ms.ToArray(); }
        }
        catch { }
        return Encoding.UTF8.GetBytes("<!doctype html><title>CargoDeck</title><body style='background:#0c0e13;color:#eef1f6;font-family:sans-serif;padding:24px'>CargoDeck Flight-Deck UI unavailable.</body>");
    }

    static readonly string[] ExcludedNicKeywords =
    {
        "vpn", "wireguard", "tailscale", "zerotier", "openvpn", "wintun", "tunnel", "utun",
        "tap-", "hamachi", "radmin", "nordlynx", "mullvad", "virtual", "vethernet",
        "hyper-v", "wsl", "vmware", "vbox", "virtualbox", "docker", "loopback",
    };

    static bool IsPrivateRfc1918(byte[] b) =>
        b.Length == 4 && (b[0] == 10 || (b[0] == 172 && b[1] >= 16 && b[1] <= 31) || (b[0] == 192 && b[1] == 168));

    static bool IsUsableIpv4(byte[] b) =>
        b.Length == 4 && b[0] != 0 && b[0] != 127 && !(b[0] == 169 && b[1] == 254);

    static IPAddress ProbeUdpLocalIp()
    {
        try
        {
            using var s = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
            s.Connect("192.0.2.1", 80);
            if (s.LocalEndPoint is IPEndPoint ep && ep.Address.AddressFamily == AddressFamily.InterNetwork)
                return ep.Address;
        }
        catch { }
        return null;
    }

    static string LocalLanIp()
    {
        var udpIp = ProbeUdpLocalIp();
        IPAddress bestAddr = null;
        int bestScore = int.MinValue;
        try
        {
            foreach (var ni in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (ni.OperationalStatus != OperationalStatus.Up) continue;
                if (ni.NetworkInterfaceType is NetworkInterfaceType.Loopback
                    or NetworkInterfaceType.Tunnel
                    or NetworkInterfaceType.Ppp) continue;

                var meta = ((ni.Name ?? "") + " " + (ni.Description ?? "")).ToLowerInvariant();
                bool skip = false;
                for (int i = 0; i < ExcludedNicKeywords.Length; i++)
                    if (meta.Contains(ExcludedNicKeywords[i], StringComparison.Ordinal)) { skip = true; break; }
                if (skip) continue;

                IPInterfaceProperties props;
                try { props = ni.GetIPProperties(); }
                catch { continue; }

                bool hasGw = false;
                try
                {
                    foreach (var g in props.GatewayAddresses)
                        if (g?.Address != null && g.Address.AddressFamily == AddressFamily.InterNetwork && !IPAddress.Any.Equals(g.Address))
                        { hasGw = true; break; }
                }
                catch { }

                bool isEth = ni.NetworkInterfaceType is NetworkInterfaceType.Ethernet
                    or NetworkInterfaceType.GigabitEthernet
                    or NetworkInterfaceType.FastEthernetT
                    or NetworkInterfaceType.FastEthernetFx;
                bool isWifi = ni.NetworkInterfaceType == NetworkInterfaceType.Wireless80211;
                bool isPhys = isEth || isWifi;

                foreach (var ua in props.UnicastAddresses)
                {
                    var addr = ua?.Address;
                    if (addr == null || addr.AddressFamily != AddressFamily.InterNetwork) continue;
                    var b = addr.GetAddressBytes();
                    if (!IsUsableIpv4(b)) continue;

                    int score = 0;
                    if (IsPrivateRfc1918(b)) score += 100;
                    if (isPhys) score += 50;
                    if (hasGw) score += 20;
                    if (udpIp != null && addr.Equals(udpIp)) score += 10;
                    if (isEth) score += 2;
                    else if (isWifi) score += 1;

                    if (score > bestScore)
                    {
                        bestScore = score;
                        bestAddr = addr;
                    }
                }
            }
        }
        catch { }

        if (bestAddr != null) return bestAddr.ToString();
        if (udpIp != null && IsUsableIpv4(udpIp.GetAddressBytes())) return udpIp.ToString();
        return "127.0.0.1";
    }

    public string Start(bool lan, int port = 29430)
    {
        port = Math.Clamp(port <= 0 ? 29430 : port, 1024, 65535);
        if (running && curLan == lan && curPort == port) return Url;
        Stop();
        var ip = lan ? IPAddress.Any : IPAddress.Loopback;
        try
        {
            listener = new TcpListener(ip, port);
            listener.Start();
        }
        catch
        {
            listener = new TcpListener(ip, 0);
            listener.Start();
            port = ((IPEndPoint)listener.LocalEndpoint).Port;
        }
        var rand = RandomNumberGenerator.GetBytes(16);
        Token = Convert.ToHexString(rand).ToLowerInvariant();
        CryptographicOperations.ZeroMemory(rand);
        Interlocked.Exchange(ref tokenBytes, Encoding.UTF8.GetBytes(Token));
        curLan = lan; curPort = port;
        Url = $"http://{(lan ? LocalLanIp() : "127.0.0.1")}:{port}/#t={Token}";
        running = true;
        cts = new CancellationTokenSource();
        var tok = cts.Token;
        _ = Task.Run(() => AcceptLoopAsync(listener, tok));
        return Url;
    }

    public void Stop()
    {
        running = false;
        try { cts?.Cancel(); } catch { }
        try { listener?.Stop(); } catch { }
        try { cts?.Dispose(); } catch { }
        cts = null; listener = null;
        Url = ""; Token = "";
        // Swap reference atomically; never zero shared array in place while concurrent AuthOk() readers may hold it.
        Interlocked.Exchange(ref tokenBytes, Array.Empty<byte>());
    }

    async Task AcceptLoopAsync(TcpListener l, CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try
            {
                var client = await l.AcceptTcpClientAsync(ct);
                _ = Task.Run(() => HandleClientAsync(client, ct));
            }
            catch (OperationCanceledException) { break; }
            catch (ObjectDisposedException) { break; }
            catch
            {
                if (ct.IsCancellationRequested) break;
                try { await Task.Delay(250, ct); }
                catch { break; }
            }
        }
    }

    bool AuthOk(string got)
    {
        var tb = Volatile.Read(ref tokenBytes);
        if (string.IsNullOrEmpty(got) || tb.Length == 0) return false;
        var b = Encoding.UTF8.GetBytes(got);
        return b.Length == tb.Length && CryptographicOperations.FixedTimeEquals(b, tb);
    }

    async Task HandleClientAsync(TcpClient client, CancellationToken ct)
    {
        if (ct.IsCancellationRequested) { try { client.Dispose(); } catch { } return; }
        string remoteIp = "unknown";
        try { if (client.Client?.RemoteEndPoint is IPEndPoint rep) remoteIp = rep.Address.ToString(); } catch { }
        if (!await connSem.WaitAsync(0)) { try { client.Dispose(); } catch { } return; }
        bool ipAcquired = false;
        lock (ipLock)
        {
            connPerIp.TryGetValue(remoteIp, out int cur);
            if (cur < MaxConnPerIp)
            {
                connPerIp[remoteIp] = cur + 1;
                ipAcquired = true;
            }
        }
        if (!ipAcquired)
        {
            connSem.Release();
            try { client.Dispose(); } catch { }
            return;
        }
        try
        {
            using (client)
            {
                if (ct.IsCancellationRequested) return;
                CancellationTokenSource reqCts;
                try { reqCts = CancellationTokenSource.CreateLinkedTokenSource(ct); }
                catch (ObjectDisposedException) { return; }
                catch (OperationCanceledException) { return; }
                using (reqCts)
                {
                    reqCts.CancelAfter(10000);
                    var rct = reqCts.Token;
                    try
                    {
                        using var ns = client.GetStream();
                        var buf = new byte[16384];
                        int got = 0, hdrEnd = -1;
                        using (var hdrCts = CancellationTokenSource.CreateLinkedTokenSource(rct))
                        {
                            hdrCts.CancelAfter(3000);
                            var hct = hdrCts.Token;
                            while (got < buf.Length)
                            {
                                int n = await ns.ReadAsync(buf.AsMemory(got, buf.Length - got), hct);
                                if (n <= 0) return;
                                got += n;
                                hdrEnd = FindHeaderEnd(buf, got);
                                if (hdrEnd >= 0) break;
                            }
                        }
                        if (hdrEnd < 0)
                        {
                            await WriteRespAsync(ns, 431, "Request Header Fields Too Large", "text/plain", "headers too large"u8.ToArray(), rct);
                            return;
                        }
                        var hdrText = Encoding.ASCII.GetString(buf, 0, hdrEnd);
                        var lines = hdrText.Split("\r\n");
                        if (lines.Length == 0) return;
                        var reqLine = lines[0].Split(' ');
                        if (reqLine.Length < 2) return;
                        string method = reqLine[0], rawPath = reqLine[1];
                        int qIdx = rawPath.IndexOf('?');
                        string path = qIdx >= 0 ? rawPath[..qIdx] : rawPath;

                        string deckTok = "";
                        string rawContentLen = null;
                        bool dupContentLen = false, hasTransferEnc = false;
                        for (int i = 1; i < lines.Length; i++)
                        {
                            int c = lines[i].IndexOf(':');
                            if (c <= 0) continue;
                            var k = lines[i][..c].Trim();
                            var v = lines[i][(c + 1)..].Trim();
                            if (k.Equals("X-Deck-Token", StringComparison.OrdinalIgnoreCase)) deckTok = v;
                            else if (k.Equals("Content-Length", StringComparison.OrdinalIgnoreCase))
                            {
                                if (rawContentLen != null) dupContentLen = true;
                                rawContentLen = v;
                            }
                            else if (k.Equals("Transfer-Encoding", StringComparison.OrdinalIgnoreCase)) hasTransferEnc = true;
                        }

                        if (method == "GET" && (path == "/" || path == "/index.html"))
                        {
                            await WriteRespAsync(ns, 200, "OK", "text/html; charset=utf-8", deckHtml, rct);
                            return;
                        }
                        if (method == "GET" && path == "/manifest.webmanifest")
                        {
                            await WriteRespAsync(ns, 200, "OK", "application/manifest+json; charset=utf-8", ManifestBytes, rct, "public, max-age=3600");
                            return;
                        }
                        if (method == "GET" && path == "/icon.svg")
                        {
                            await WriteRespAsync(ns, 200, "OK", "image/svg+xml", IconSvgBytes, rct, "public, max-age=86400");
                            return;
                        }
                        if (method == "GET" && path.StartsWith("/fonts/", StringComparison.Ordinal))
                        {
                            var fn = path[7..];
                            if (AllowedFonts.Contains(fn) && fontCache.TryGetValue(fn, out var fb))
                            {
                                await WriteRespAsync(ns, 200, "OK", "font/woff2", fb, rct, "public, max-age=86400");
                                return;
                            }
                            await WriteRespAsync(ns, 404, "Not Found", "text/plain", "not found"u8.ToArray(), rct);
                            return;
                        }
                        if (method == "GET" && path == "/api/deck/state")
                        {
                            if (!AuthOk(deckTok)) { await WriteRespAsync(ns, 401, "Unauthorized", "application/json", "{\"error\":\"unauthorized\"}"u8.ToArray(), rct); return; }
                            var body = Encoding.UTF8.GetBytes(getStateJson() ?? "{}");
                            await WriteRespAsync(ns, 200, "OK", "application/json; charset=utf-8", body, rct);
                            return;
                        }
                        if (method == "POST" && path == "/api/deck/cmd")
                        {
                            if (!AuthOk(deckTok)) { await WriteRespAsync(ns, 401, "Unauthorized", "application/json", "{\"error\":\"unauthorized\"}"u8.ToArray(), rct); return; }
                            if (dupContentLen || hasTransferEnc)
                            {
                                await WriteRespAsync(ns, 400, "Bad Request", "application/json", "{\"error\":\"bad framing\"}"u8.ToArray(), rct);
                                return;
                            }
                            int contentLen = 0;
                            if (rawContentLen != null)
                            {
                                if (!int.TryParse(rawContentLen, System.Globalization.NumberStyles.None, System.Globalization.CultureInfo.InvariantCulture, out contentLen) || contentLen < 0)
                                {
                                    await WriteRespAsync(ns, 400, "Bad Request", "application/json", "{\"error\":\"bad length\"}"u8.ToArray(), rct);
                                    return;
                                }
                                if (contentLen > 8192)
                                {
                                    await WriteRespAsync(ns, 413, "Payload Too Large", "application/json", "{\"error\":\"payload too large\"}"u8.ToArray(), rct);
                                    return;
                                }
                            }
                            int bodyStart = hdrEnd + 4;
                            var bodyBuf = new byte[contentLen];
                            int have = Math.Min(contentLen, Math.Max(0, got - bodyStart));
                            if (have > 0) Array.Copy(buf, bodyStart, bodyBuf, 0, have);
                            while (have < contentLen)
                            {
                                int n = await ns.ReadAsync(bodyBuf.AsMemory(have, contentLen - have), rct);
                                if (n <= 0) break;
                                have += n;
                            }
                            if (have < contentLen)
                            {
                                await WriteRespAsync(ns, 400, "Bad Request", "application/json", "{\"error\":\"truncated body\"}"u8.ToArray(), rct);
                                return;
                            }
                            string rawJson = contentLen > 0 ? Encoding.UTF8.GetString(bodyBuf, 0, have) : "{}";
                            JsonNode parsed;
                            try { parsed = JsonNode.Parse(rawJson); }
                            catch
                            {
                                await WriteRespAsync(ns, 400, "Bad Request", "application/json", "{\"error\":\"invalid json\"}"u8.ToArray(), rct);
                                return;
                            }
                            if (parsed is not JsonObject obj)
                            {
                                await WriteRespAsync(ns, 400, "Bad Request", "application/json", "{\"error\":\"expected object\"}"u8.ToArray(), rct);
                                return;
                            }
                            string cmd = "";
                            if (obj["cmd"] != null)
                            {
                                if (obj["cmd"] is JsonValue cv && cv.TryGetValue<string>(out var cs)) cmd = cs ?? "";
                                else
                                {
                                    await WriteRespAsync(ns, 400, "Bad Request", "application/json", "{\"error\":\"bad cmd\"}"u8.ToArray(), rct);
                                    return;
                                }
                            }
                            var res = handleCmd(cmd, obj) ?? "{\"ok\":true}";
                            await WriteRespAsync(ns, 200, "OK", "application/json; charset=utf-8", Encoding.UTF8.GetBytes(res), rct);
                            return;
                        }
                        await WriteRespAsync(ns, 404, "Not Found", "text/plain", "not found"u8.ToArray(), rct);
                    }
                    catch { }
                }
            }
        }
        finally
        {
            lock (ipLock)
            {
                if (connPerIp.TryGetValue(remoteIp, out int cur))
                {
                    if (cur <= 1) connPerIp.Remove(remoteIp);
                    else connPerIp[remoteIp] = cur - 1;
                }
            }
            connSem.Release();
        }
    }

    static int FindHeaderEnd(byte[] b, int len)
    {
        for (int i = 0; i <= len - 4; i++)
            if (b[i] == 13 && b[i + 1] == 10 && b[i + 2] == 13 && b[i + 3] == 10) return i;
        return -1;
    }

    static async Task WriteRespAsync(NetworkStream ns, int code, string reason, string ctype, byte[] body, CancellationToken ct, string cache = "no-store")
    {
        var hdr = Encoding.ASCII.GetBytes($"HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {body.Length}\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n");
        await ns.WriteAsync(hdr, ct);
        if (body.Length > 0) await ns.WriteAsync(body, ct);
        await ns.FlushAsync(ct);
    }

    public void Dispose() => Stop();
}

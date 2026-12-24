using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;

namespace CargoDeckScanner;

static class Program
{
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int RegisterWindowMessage(string lpString);
    [DllImport("user32.dll")]
    static extern bool PostMessage(IntPtr hWnd, int msg, IntPtr wParam, IntPtr lParam);

    public static readonly int WM_SHOWME = RegisterWindowMessage("CargoDeckScanner_ShowMe");
    public static readonly int WM_SCAN = RegisterWindowMessage("CargoDeckScanner_ScanNow");
    static readonly IntPtr HWND_BROADCAST = new(0xFFFF);

    static bool NotifyRunningInstance(int msg)
    {
        if (msg == 0) return false;
        bool sawHandle = false;
        try
        {
            using var me = Process.GetCurrentProcess();
            foreach (var p in Process.GetProcessesByName(me.ProcessName))
            {
                try
                {
                    if (p.Id == me.Id) continue;
                    var h = p.MainWindowHandle;
                    if (h != IntPtr.Zero)
                    {
                        sawHandle = true;
                        if (PostMessage(h, msg, IntPtr.Zero, IntPtr.Zero))
                            return true;
                    }
                }
                catch { }
                finally { p.Dispose(); }
            }
        }
        catch { }
        if (sawHandle) return false;
        try { return PostMessage(HWND_BROADCAST, msg, IntPtr.Zero, IntPtr.Zero); }
        catch { return false; }
    }

    [STAThread]
    static int Main(string[] args)
    {
        // Zahlen und Texte immer invariant wie bisher, egal welche Sprache Windows hat
        var inv = System.Globalization.CultureInfo.InvariantCulture;
        System.Globalization.CultureInfo.DefaultThreadCurrentCulture = inv;
        System.Globalization.CultureInfo.DefaultThreadCurrentUICulture = inv;
        System.Globalization.CultureInfo.CurrentCulture = inv;
        System.Globalization.CultureInfo.CurrentUICulture = inv;
        // Prüfmodus, liest ein Bild und schreibt das Ergebnis der Texterkennung in eine Datei
        if (args.Length >= 3 && args[0] == "--ocr-test")
        {
            try
            {
                using var bmp = new Bitmap(args[1]);
                var res = Ocr.Run(bmp).GetAwaiter().GetResult();
                File.WriteAllText(args[2], res.ToJsonString());
                return 0;
            }
            catch (Exception ex) { File.WriteAllText(args[2], "{\"ok\":false,\"error\":" + System.Text.Json.JsonSerializer.Serialize(ex.ToString()) + "}"); return 1; }
        }

        // Fehler abfangen und in eine Datei schreiben statt abzustürzen
        Application.SetUnhandledExceptionMode(UnhandledExceptionMode.CatchException);
        Application.ThreadException += (s, e) => Crash(e.Exception, true);
        AppDomain.CurrentDomain.UnhandledException += (s, e) => Crash(e.ExceptionObject as Exception, false);
        TaskScheduler.UnobservedTaskException += (s, e) => { Crash(e.Exception, false); e.SetObserved(); };

        // CLI-Auslöser --scan für Stream Deck / Windows-Tastenkürzel (analog Linux --scan)
        if (args.Contains("--scan"))
        {
            NotifyRunningInstance(WM_SCAN);
            return 0;
        }
        Lang.Code = Config.Load().Lang;
        var curVer = typeof(Program).Assembly.GetName().Version is Version pv ? $"{pv.Major}.{pv.Minor}.{pv.Build}" : "1.14.1";
        using var mutex = new Mutex(true, "CargoDeckScanner_single", out bool first);
        if (!first && !args.Contains("--ui-shot"))
        {
            // Beim Neustart oder wenn eine neuere heruntergeladene Version startet: alte Instanz beenden und warten
            if (args.Contains("--restart") || Updater.StopOlderRunningInstances(curVer))
            {
                try { first = mutex.WaitOne(10000); } catch (AbandonedMutexException) { first = true; }
            }
        }
        if (!first && !args.Contains("--ui-shot"))
        {
            // Laufende Instanz (auch aus dem Infobereich) direkt in den Vordergrund holen statt starrer Meldung
            bool sent = NotifyRunningInstance(WM_SHOWME);
            if (!sent) MessageBox.Show(Lang.T("already"), "SC CargoDeck Capture");
            return 0;
        }
        ApplicationConfiguration.Initialize();
        int ui = Array.IndexOf(args, "--ui-shot");
        bool isShot = ui >= 0 && ui + 1 < args.Length;
        var form = new MainForm(args.Contains("--tray") || Packaged.StartedByWindows(), args.Contains("--run"), args.Contains("--updated"), isShot);
        // Prüfmodus für Bilder der Oberfläche: bestimmten Reiter zeigen
        int pg = Array.IndexOf(args, "--page");
        if (pg >= 0 && pg + 1 < args.Length && int.TryParse(args[pg + 1], out var pgi)) form.Shown += (s, e) => form.DebugPage(pgi);
        // Prüfmodus, speichert ein Bild vom Fenster und beendet sich
        if (isShot)
        {
            var path = args[ui + 1];
            form.Shown += async (s, e) =>
            {
                await Task.Delay(800);
                using var b = new Bitmap(form.Width, form.Height);
                form.DrawToBitmap(b, new Rectangle(0, 0, form.Width, form.Height));
                b.Save(path);
                form.Close();
            };
        }
        Application.Run(form);
        return 0;
    }

    static void Crash(Exception ex, bool show)
    {
        try
        {
            var dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "CargoDeck");
            Directory.CreateDirectory(dir);
            File.AppendAllText(Path.Combine(dir, "scanner-fehler.log"), $"{DateTime.Now:yyyy-MM-dd HH:mm:ss}  {ex}\r\n\r\n");
        }
        catch { }
        if (show) try { MessageBox.Show(Lang.T("crash") + "\n\n" + ex?.Message + "\n\n" + Lang.T("crash_log"), "SC CargoDeck Capture"); } catch { }
    }
}

using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Forms = System.Windows.Forms;

namespace ShayFind;

// Keep the watcher and the notification icon alive while the WPF process is
// closed. Only anonymous pipes cross the process boundary. The host keeps no
// query or search result history.
internal sealed class TrayHost : Forms.NativeWindow, IDisposable
{
    internal const int Retired = 21;
    private readonly Process server;
    private readonly object inputLock = new();
    private Process? palette;
    private string? shortcut;
    private bool quitting;

    private TrayHost()
    {
        server = SearchClient.StartWorker();
        _ = RouteReplies();
    }

    private async Task RouteReplies()
    {
        try
        {
            while (await server.StandardOutput.ReadLineAsync().ConfigureAwait(false) is { } json)
                Send(json);
        }
        catch (Exception ex) when (ex is IOException or InvalidOperationException) { }
        finally { lock (inputLock) palette?.StandardInput.Close(); }
    }

    private bool Send(string line)
    {
        lock (inputLock)
        {
            if (palette == null) return false;
            try { palette.StandardInput.WriteLine(line); return true; }
            catch (Exception ex) when (ex is IOException or InvalidOperationException) { return false; }
        }
    }

    private async Task<int> RunPalette(bool test)
    {
        var utf8 = new UTF8Encoding(false);
#if NETFRAMEWORK
        using var window = Process.Start(new ProcessStartInfo(Forms.Application.ExecutablePath)
#else
        using var window = Process.Start(new ProcessStartInfo(Environment.ProcessPath!)
#endif
        {
#if NETFRAMEWORK
            Arguments = test ? "--measure-window" : "--palette",
            EnvironmentVariables = { ["SHAYFIND_SHORTCUT"] = shortcut ?? "" },
#else
            ArgumentList = { test ? "--measure-window" : "--palette" },
            Environment = { ["SHAYFIND_SHORTCUT"] = shortcut },
#endif
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
#if !NETFRAMEWORK
            StandardInputEncoding = utf8,
#endif
            StandardOutputEncoding = utf8,
        }) ?? throw new IOException("Could not start the search window.");
        lock (inputLock) palette = window;
        try
        {
            while (await window.StandardOutput.ReadLineAsync().ConfigureAwait(false) is { } line)
            {
                if (test && line.StartsWith("#", StringComparison.Ordinal))
                {
                    Console.WriteLine(line.Substring(1));
                    if (line.Contains("\"stage\":\"idle\"") || line.Contains("\"stage\":\"hidden\""))
                    {
                        if (Console.ReadLine() != "next") throw new IOException("Performance observer disconnected.");
                        Send("#next");
                    }
                }
                else await server.StandardInput.WriteLineAsync(line).ConfigureAwait(false);
            }
            await window.WaitForExitAsync().ConfigureAwait(false);
            return window.ExitCode;
        }
        finally { lock (inputLock) palette = null; }
    }

    private async void Show(bool toggle)
    {
        if (quitting || Send(toggle ? "#toggle" : "#show")) return;
        try
        {
            var code = await RunPalette(false);
            if (code == Retired || quitting) return;
            if (code != 0) throw new IOException("The search window closed unexpectedly.");
        }
        catch (Exception ex) when (ex is IOException or System.ComponentModel.Win32Exception)
        {
            if (!quitting) Forms.MessageBox.Show(ex.Message, "ShayFind");
        }
        Forms.Application.ExitThread();
    }

    protected override void WndProc(ref Forms.Message m)
    {
        if (m.Msg == 0x312 && m.WParam == new IntPtr(1)) Show(true);
        else base.WndProc(ref m);
    }

    internal static int Run(bool test = false)
    {
        if (test && Environment.GetEnvironmentVariable("SHAYFIND_TEST_HOME") == null) return 2;
#if SHAYFIND_NATIVE
        var showEvent = Program.TextOnly ? @"Local\ShayFind.TextPreview.Show" : @"Local\ShayFind.NativeV3.Show";
#else
        const string showEvent = @"Local\ShayFind.Show";
#endif
        using var show = new EventWaitHandle(false, EventResetMode.AutoReset,
            test ? null : showEvent, out var created);
        if (!created) { show.Set(); return 0; }
        using var control = new Forms.Control();
        control.CreateControl();
        using var host = new TrayHost();
        host.CreateHandle(new Forms.CreateParams { Parent = new IntPtr(-3) });
        if (!test) host.shortcut = Program.RegisterShortcut(host.Handle);
#if NETFRAMEWORK
        using var icon = System.Drawing.Icon.ExtractAssociatedIcon(Forms.Application.ExecutablePath);
#else
        using var icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!);
#endif
        using var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Show " + Program.AppName, null, (_, _) => host.Show(false));
        menu.Items.Add("Exit", null, (_, _) => Forms.Application.ExitThread());
        using var tray = new Forms.NotifyIcon
        {
            Icon = icon, ContextMenuStrip = menu, Visible = !test,
            Text = host.shortcut == null ? Program.AppName : $"{Program.AppName}   •   {host.shortcut}"
        };
        tray.MouseClick += (_, e) => { if (e.Button == Forms.MouseButtons.Left) host.Show(false); };
        var wake = ThreadPool.RegisterWaitForSingleObject(show,
            (_, _) => control.BeginInvoke(() => host.Show(false)), null, Timeout.Infinite, false);
        int exit = 0;
        if (test)
            control.BeginInvoke(async () =>
            {
                try
                {
                    exit = await host.RunPalette(true);
                    if (exit != 0) return;
                    Console.WriteLine("{\"stage\":\"tray\"}");
                    if (Console.ReadLine() != "next") exit = 1;
                }
                finally { Forms.Application.ExitThread(); }
            });
        else control.BeginInvoke(() => host.Show(false));
        Forms.Application.Run();
        wake.Unregister(null);
        return exit;
    }

    public void Dispose()
    {
        quitting = true;
        if (shortcut != null) Program.UnregisterShortcut(Handle);
        if (Handle != IntPtr.Zero) DestroyHandle();
        Send("#close");
        try { server.StandardInput.Close(); }
        catch (IOException) { }
        server.WaitForExit(1500);
        server.Dispose();
    }
}

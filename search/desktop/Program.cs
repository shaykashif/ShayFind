using System;
using System.Drawing;
using System.IO;
using System.Threading;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Forms = System.Windows.Forms;
using System.Runtime.InteropServices;

namespace ShayFind;

internal static class Program
{
#if SHAYFIND_NATIVE
    internal static bool TextOnly { get; } = File.Exists(Path.Combine(AppContext.BaseDirectory, "TEXT-ONLY.txt"));
#else
    internal static bool TextOnly => false;
#endif
    internal static string AppName => TextOnly ? "ShayFind · Text preview" : "ShayFind";

    [DllImport("user32.dll")]
    private static extern bool RegisterHotKey(nint window, int id, int modifiers, int key);
    [DllImport("user32.dll")]
    private static extern bool UnregisterHotKey(nint window, int id);

    internal static string? RegisterShortcut(nint window)
    {
        if (RegisterHotKey(window, 1, 0x4003, 0x20)) return "Ctrl + Alt + Space";
        if (RegisterHotKey(window, 1, 0x4003, 0x46)) return "Ctrl + Alt + F";
        return null;
    }
    internal static bool UnregisterShortcut(nint window) => UnregisterHotKey(window, 1);

    // The native service uses the app folder. Python uses its own executable folder.
    // NumPy's privately named runtime cannot satisfy the other native wheels.
    internal static string? MissingRuntime(string folder, string system, Func<string, bool> exists)
    {
        foreach (var file in new[] { "msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll" })
            if (!exists(Path.Combine(folder, file)) && !exists(Path.Combine(system, file))) return file;
        return null;
    }

    private static bool RuntimeReady()
    {
#if SHAYFIND_NATIVE
        var folder = AppContext.BaseDirectory;
#else
        var folder = Path.Combine(AppContext.BaseDirectory, "python");
#endif
        if (!Directory.Exists(folder)) return true; // Developer build uses the project environment.
        var missing = MissingRuntime(folder, Environment.SystemDirectory, File.Exists);
        if (missing == null) return true;
        const string instructions = "https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist";
        var choice = Forms.MessageBox.Show(
            $"ShayFind needs the Microsoft Visual C++ x64 runtime. Windows couldn't find {missing}.\n\n" +
            "Extract the complete ZIP again. If the problem continues, install the latest Microsoft Visual C++ " +
            "Redistributable for x64 and reopen ShayFind.\n\nOpen Microsoft's instructions in your browser?",
            "ShayFind needs a runtime", Forms.MessageBoxButtons.YesNo, Forms.MessageBoxIcon.Warning,
            Forms.MessageBoxDefaultButton.Button2);
        if (choice == Forms.DialogResult.Yes)
        {
            try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(instructions) { UseShellExecute = true }); }
            catch (Exception ex) when (ex is System.ComponentModel.Win32Exception or InvalidOperationException)
            {
                Forms.MessageBox.Show("Open this Microsoft page in your browser.\n\n" + instructions, "ShayFind");
            }
        }
        return false;
    }

    [STAThread]
    public static int Main(string[] args)
    {
#if SHAYFIND_NATIVE
        // The migration preview must never convert the user's beta catalog.
        if (args.Length == 0)
            Environment.SetEnvironmentVariable("SHAYFIND_TEST_HOME",
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    TextOnly ? "ShayFind-TextPreview" : "ShayFind-NativeV3"));
#endif
        if (args.Length == 1 && args[0] == "--test-service") return MainWindow.TestService().GetAwaiter().GetResult();
        if (args.Length == 1 && args[0] is "--self-test" or "--measure-window" or "--palette") return OpenPalette(args[0]);
        if (args.Length == 1 && args[0] == "--test-performance") return TrayHost.Run(true);
        if (args.Length != 0) return 2;
        if (!RuntimeReady()) return 1;
        try { return RuntimeTerms.Ready() ? TrayHost.Run() : 0; }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.ComponentModel.Win32Exception)
        {
            Forms.MessageBox.Show(ex.Message, "ShayFind", Forms.MessageBoxButtons.OK, Forms.MessageBoxIcon.Error);
            return 1;
        }
    }

    private static int OpenPalette(string mode)
    {
        var app = new Application();
        if (mode == "--self-test") return new MainWindow(null).SelfTest();
        if (!Console.IsInputRedirected || !Console.IsOutputRedirected) return 2;
        using var client = new SearchClient(hosted: true);
        if (mode == "--measure-window") return MainWindow.TestPerformance(client);
        var window = new MainWindow(client);
        client.Command = command => app.Dispatcher.InvokeAsync(() =>
        {
            switch (command)
            {
                case "#toggle": window.Toggle(); break;
                case "#show": window.Present(); break;
                case "#close": window.Close(); break;
            }
        });
        window.ShowShortcut(Environment.GetEnvironmentVariable("SHAYFIND_SHORTCUT"));
        return app.Run(window);
    }

    private static byte[] IconFrame(ImageSource source, int size)
    {
        var visual = new DrawingVisual();
        RenderOptions.SetBitmapScalingMode(visual, BitmapScalingMode.NearestNeighbor);
        using (var context = visual.RenderOpen())
            context.DrawImage(source, new Rect(0, 0, size, size));
        var bitmap = new RenderTargetBitmap(size, size, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(visual);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var png = new MemoryStream();
        encoder.Save(png);
        return png.ToArray();
    }

    // The notification area needs one size. The self-test also exports a multi-size
    // executable icon from the same pixel portrait for Explorer and the taskbar.
    internal static Icon MakeIcon(ImageSource source, Stream? export = null)
    {
        int[] sizes = export == null ? [32] : [16, 24, 32, 48, 64, 128, 256];
        var frames = Array.ConvertAll(sizes, size => IconFrame(source, size));
        using var ico = new MemoryStream();
        using var writer = new BinaryWriter(ico);
        writer.Write(new byte[] { 0, 0, 1, 0, (byte)sizes.Length, 0 });
        int offset = 6 + sizes.Length * 16;
        for (int i = 0; i < sizes.Length; i++)
        {
            byte dim = (byte)(sizes[i] % 256);
            writer.Write(new byte[] { dim, dim, 0, 0, 1, 0, 32, 0 });
            writer.Write(frames[i].Length);
            writer.Write(offset);
            offset += frames[i].Length;
        }
        foreach (var frame in frames) writer.Write(frame);
        if (export != null) ico.WriteTo(export);
        ico.Position = 0;
        using var original = new Icon(ico, 32, 32);
        return (Icon)original.Clone();
    }
}

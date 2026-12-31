using System;
using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;

namespace ShayFind;

// The normal system acrylic may be solid even when Windows accepts the request.
// Use a window-sized magnifier on a worker thread to exclude our own surface.
// Only a coarse, smoothed color grid ever leaves the native drawing callback.
internal sealed class DesktopFrost : IDisposable
{
    private readonly BlockingCollection<(int Session, Area Bounds)> requests = new(1);
    private readonly nint window;
    private readonly Dispatcher ui;
    private readonly Action<int, BitmapSource> paint;
    private readonly ColorCallback callback;
    private BitmapSource? colors;
    private int[]? previousCells;
    private int requestWidth, requestHeight;

    public DesktopFrost(nint window, Dispatcher ui, Action<int, BitmapSource> paint)
    {
        this.window = window;
        this.ui = ui;
        this.paint = paint;
        callback = Reduce;
        var thread = new Thread(Run) { IsBackground = true, Name = "ShayFind glass" };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
    }

    public void Request(int session, Point start, Point end)
    {
        var area = new Area((int)Math.Round(start.X), (int)Math.Round(start.Y),
                            (int)Math.Round(end.X), (int)Math.Round(end.Y));
        if (area.Width < 32 || area.Height < 32 || (long)area.Width * area.Height > 9_000_000) return;
        if (!requests.IsAddingCompleted) requests.TryAdd((session, area));
    }

    public void Clear()
    {
        if (requests.IsAddingCompleted) return;
        requests.TryTake(out _);
        requests.TryAdd(default);
    }

    public void Dispose() => requests.CompleteAdding();

    private bool CanSample(Area area)
    {
        if (!IsWindowVisible(window) || IsIconic(window) || !GetWindowRect(window, out Area bounds)
            || area.Left < bounds.Left || area.Top < bounds.Top ||
               area.Right > bounds.Right || area.Bottom > bounds.Bottom) return false;
        if (GetForegroundWindow() == window) return true;
        // A palette shown from the tray can be active in WPF before Windows
        // transfers keyboard focus. Check that the palette is actually on top.
        bool Ours(int x, int y) => WindowFromPoint(new System.Drawing.Point(x, y)) == window;
        int x = area.Width / 5, y = area.Height / 5;
        return Ours(area.Left + x, area.Top + y) && Ours(area.Right - x, area.Top + y)
            && Ours(area.Left + x, area.Bottom - y) && Ours(area.Right - x, area.Bottom - y)
            && Ours(area.Left + area.Width / 2, area.Top + area.Height / 2);
    }

    private void Run()
    {
        nint host = 0;
        bool initialized = false;
        try
        {
            if (!(initialized = MagInitialize())) return;
            // Hidden, non-activating control. No preview window or global magnification.
            nint lens = 0;
            foreach (var (session, area) in requests.GetConsumingEnumerable())
            {
                if (requests.IsAddingCompleted) break;
                if (area == default)
                {
                    if (host != 0) DestroyWindow(host);
                    host = lens = 0;
                    colors = null;
                    previousCells = null;
                    continue;
                }
                if (!CanSample(area)) continue;
                if (host == 0 || requestWidth != area.Width || requestHeight != area.Height)
                {
                    // Keep the control and its host at the same size from creation.
                    // Resizing a live magnifier can leave its native buffer stale.
                    if (host != 0) DestroyWindow(host);
                    previousCells = null;
                    requestWidth = area.Width;
                    requestHeight = area.Height;
                    host = CreateWindowEx(0x08080080, "Static", null, 0x80000000, 0, 0,
                        requestWidth, requestHeight, 0, 0, 0, 0);
                    if (host == 0) return;
                    lens = CreateWindowEx(0, "Magnifier", null, 0x50000000, 0, 0,
                        requestWidth, requestHeight, host, 0, 0, 0);
                    var exclude = window;
                    if (lens == 0 || !MagSetWindowFilterList(lens, 0, 1, ref exclude)
                        || !MagSetImageScalingCallback(lens, callback)) return;
                }
                colors = null;
                if (!MagSetWindowSource(lens, area)) continue;
                UpdateWindow(lens);
                if (colors is not { } frame) continue;
                colors = null;
                if (!ui.HasShutdownStarted)
                    ui.InvokeAsync(() => paint(session, frame), DispatcherPriority.Background);
            }
        }
        catch (Exception e) when (e is DllNotFoundException or EntryPointNotFoundException or ExternalException)
        {
            // Plain tinted transparency still works without the native effect.
        }
        finally
        {
            if (host != 0) DestroyWindow(host);
            if (initialized) MagUninitialize();
            GC.KeepAlive(callback);
        }
    }

    private bool Reduce(nint lens, nint data, Header h, nint output, Header destination,
                        Area original, Area clipped, nint dirty)
    {
        if (data == 0 || h.Width != requestWidth || h.Height != requestHeight ||
            h.Stride < h.Width * 4 || h.Offset + (long)h.Height * h.Stride > (long)h.Bytes) return false;
        // Average sixteen samples per tile directly in the OS buffer. No full-size
        // desktop bitmap is copied. A separable diffusion pass softens tile edges.
        int w = NumberRange.Clamp(requestWidth / 16, 1, 120), height = NumberRange.Clamp(requestHeight / 16, 1, 80);
        var cells = new int[w * height];
        for (int y = 0; y < height; y++)
        for (int x = 0; x < w; x++)
        {
            int red = 0, green = 0, blue = 0;
            for (int j = 1; j < 8; j += 2)
            {
                int row = (int)h.Offset + ((8 * y + j) * requestHeight / (8 * height)) * (int)h.Stride;
                for (int i = 1; i < 8; i += 2)
                {
                    int offset = row + 4 * ((8 * x + i) * requestWidth / (8 * w));
                    int pixel = Marshal.ReadInt32(data, offset);
                    red += (pixel >> 16) & 255;
                    green += (pixel >> 8) & 255;
                    blue += pixel & 255;
                }
            }
            // Keep white documents behind the search field from washing out
            // its text. Preserve the hue and leave darker colors unchanged.
            int brightness = (54 * red + 183 * green + 19 * blue) >> 12;
            int divisor = 16 + Math.Max(0, brightness - 120) / 13;
            cells[y * w + x] = ((red / divisor) << 16) | ((green / divisor) << 8) | (blue / divisor);
        }
        var scratch = new int[cells.Length];
        Smooth(cells, scratch, w, height, 1, w);
        Smooth(scratch, cells, height, w, w, 1);
        // Stationary windows should never restart the blend every timer tick.
        if (previousCells != null && cells.AsSpan().SequenceEqual(previousCells)) return true;
        previousCells = cells;
        var frame = BitmapSource.Create(w, height, 96, 96, PixelFormats.Bgr32, null, cells, 4 * w);
        frame.Freeze();
        colors = frame;
        return true;
    }

    private static void Smooth(int[] data, int[] output, int width, int height, int dx, int dy)
    {
        ReadOnlySpan<int> kernel = [1, 6, 15, 20, 15, 6, 1];
        for (int y = 0; y < height; y++)
        for (int x = 0; x < width; x++)
        {
            int rb = 0, green = 0;
            for (int k = 0; k < kernel.Length; k++)
            {
                int p = data[y * dy + NumberRange.Clamp(x + k - 3, 0, width - 1) * dx];
                rb += (p & 0xff00ff) * kernel[k];
                green += (p & 0xff00) * kernel[k];
            }
            output[y * dy + x * dx] = ((rb >> 6) & 0xff00ff) | ((green >> 6) & 0xff00);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct Area(int Left, int Top, int Right, int Bottom)
    {
        public int Width => Right - Left;
        public int Height => Bottom - Top;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Header
    {
        public uint Width, Height;
        public Guid Format;
        public uint Stride, Offset;
        public nuint Bytes;
    }

    private delegate bool ColorCallback(nint lens, nint pixels, Header header, nint output,
        Header destination, Area original, Area clipped, nint dirty);

    [DllImport("Magnification.dll")] private static extern bool MagInitialize();
    [DllImport("Magnification.dll")] private static extern bool MagUninitialize();
    [DllImport("Magnification.dll")] private static extern bool MagSetWindowSource(nint lens, Area area);
    [DllImport("Magnification.dll")] private static extern bool MagSetWindowFilterList(nint lens, int mode, int count, ref nint exclude);
    [DllImport("Magnification.dll")] private static extern bool MagSetImageScalingCallback(nint lens, ColorCallback callback);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern nint CreateWindowEx(int extended, string name, string? title, uint style,
        int x, int y, int width, int height, nint parent, nint menu, nint instance, nint param);
    [DllImport("user32.dll")] private static extern bool DestroyWindow(nint hwnd);
    [DllImport("user32.dll")] private static extern bool UpdateWindow(nint hwnd);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(nint hwnd);
    [DllImport("user32.dll")] private static extern bool IsIconic(nint hwnd);
    [DllImport("user32.dll")] private static extern bool GetWindowRect(nint hwnd, out Area bounds);
    [DllImport("user32.dll")] private static extern nint WindowFromPoint(System.Drawing.Point point);
    [DllImport("user32.dll")] private static extern nint GetForegroundWindow();
}

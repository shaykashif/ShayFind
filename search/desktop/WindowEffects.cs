using System;
using System.IO;
using Microsoft.Win32;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;

namespace ShayFind;

public partial class MainWindow
{
    private enum GlassMode { Frosted, Transparent, Solid }
    private GlassMode glassMode;
    private DesktopFrost? frost;
    private readonly DispatcherTimer glassTimer = new(DispatcherPriority.Background)
    {
        Interval = TimeSpan.FromMilliseconds(100)
    };
    private int glassSession;
    private bool dragging, waitingToSettle;
    private const double Radius = 26;
    private const int EnterSizeMove = 0x0231, ExitSizeMove = 0x0232;

    private static string AppearanceFile => Path.Combine(
        Environment.GetEnvironmentVariable("SHAYFIND_TEST_HOME") ??
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ShayFind"),
        "appearance.txt");

    private void ApplyBackdrop(object? sender, EventArgs e)
    {
        RefreshCorners();
        if (SystemParameters.HighContrast || Registry.GetValue(
            @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "EnableTransparency", 1) is 0)
        {
            GlassButton.Visibility = Visibility.Collapsed;
            return;
        }

        if (client != null)
        {
            try
            {
                if (File.Exists(AppearanceFile) &&
                    Enum.TryParse<GlassMode>(File.ReadAllText(AppearanceFile), out var saved) && Enum.IsDefined(typeof(GlassMode), saved))
                    glassMode = saved;
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        }

        HwndSource.FromHwnd(new WindowInteropHelper(this).Handle)?.AddHook(GlassWindowMessage);
        glassTimer.Tick += (_, _) =>
        {
            waitingToSettle = false;
            SampleGlass();
        };
        Activated += (_, _) => UpdateGlass();
        Deactivated += (_, _) => UpdateGlass();
        IsVisibleChanged += (_, _) => UpdateGlass();
        StateChanged += (_, _) => UpdateGlass();
        LocationChanged += (_, _) => GlassBoundsChanged();
        DpiChanged += (_, _) => GlassBoundsChanged();
        Closed += (_, _) =>
        {
            StopGlass();
            frost?.Dispose();
        };
        SetGlass(glassMode);
    }

    private void GlassMenu(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu { PlacementTarget = GlassButton, Placement = PlacementMode.Bottom, VerticalOffset = 5 };
        if (TryFindResource("FilterPopup") is Style style) menu.Style = style;
        foreach (GlassMode mode in Enum.GetValues(typeof(GlassMode)))
        {
            var item = new MenuItem
            {
                Header = (mode == glassMode ? "✓   " : "      ") + mode,
                IsChecked = mode == glassMode,
                ToolTip = mode switch
                {
                    GlassMode.Frosted => "Blur the desktop behind this window while active",
                    GlassMode.Transparent => "Show the desktop directly without sampling or blurring it",
                    _ => "Use a solid background"
                }
            };
            item.Click += (_, _) =>
            {
                SetGlass(mode);
                if (client == null) return;
                try
                {
                    Directory.CreateDirectory(Path.GetDirectoryName(AppearanceFile)!);
                    File.WriteAllText(AppearanceFile, mode.ToString());
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    Warn("The appearance change applies only to this session.");
                }
            };
            menu.Items.Add(item);
        }
        menu.IsOpen = true;
    }

    private void SetGlass(GlassMode mode)
    {
        glassMode = mode;
        GlassButton.ToolTip = $"Window appearance · {mode}";
        // The tint is always behind the two blur frames, so a transparent
        // desktop is immediately available without a sampled image.
        Surface.Background = new SolidColorBrush(Color.FromArgb(
            mode == GlassMode.Solid ? (byte)255 : (byte)85, 20, 32, 48));
        UpdateGlass();
    }

    private nint GlassWindowMessage(nint hwnd, int message, nint wParam, nint lParam, ref bool handled)
    {
        if (message == EnterSizeMove) dragging = true;
        if (message == ExitSizeMove)
        {
            dragging = false;
            if (waitingToSettle) UpdateGlass();
        }
        return 0;
    }

    private void GlassBoundsChanged()
    {
        if (!glassTimer.IsEnabled && !waitingToSettle) return;
        // A sampled desktop is anchored to its old screen coordinates. Let
        // Windows composite the live desktop directly until movement stops.
        if (!waitingToSettle)
        {
            StopGlass();
            waitingToSettle = true;
        }
        glassTimer.Stop();
        if (!dragging) glassTimer.Start();
    }

    private void StopGlass()
    {
        if (glassTimer.IsEnabled && !waitingToSettle) frost?.Clear();
        glassTimer.Stop();
        glassSession++;
        waitingToSettle = false;
        FrostLayer.BeginAnimation(OpacityProperty, null);
        PreviousFrost.Source = FrostLayer.Source = null;
    }

    private void UpdateGlass()
    {
        StopGlass();
        if (glassMode != GlassMode.Frosted || !IsVisible || !IsActive || closed ||
            WindowState == WindowState.Minimized) return;

        frost ??= new DesktopFrost(new WindowInteropHelper(this).Handle, Dispatcher, (session, bitmap) =>
        {
            if (closed || session != glassSession || !glassTimer.IsEnabled || waitingToSettle) return;
            // WPF blends on the render thread, without reading the desktop at
            // the display frame rate. Keep only two reduced color maps.
            PreviousFrost.Source = Motion ? FrostLayer.Source : null;
            FrostLayer.Source = bitmap;
            if (Motion)
                FrostLayer.BeginAnimation(OpacityProperty,
                    new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(95)) { FillBehavior = FillBehavior.Stop });
        });
        glassTimer.Start();
        SampleGlass();
    }

    private void SampleGlass()
    {
        if (!glassTimer.IsEnabled || !IsVisible || !IsActive || closed || dragging ||
            WindowState == WindowState.Minimized) return;
        frost?.Request(glassSession, Surface.PointToScreen(new Point()),
            Surface.PointToScreen(new Point(Surface.ActualWidth, Surface.ActualHeight)));
    }

    private void SurfaceSizeChanged(object sender, SizeChangedEventArgs args)
    {
        RefreshCorners();
        GlassBoundsChanged();
    }

    private void RefreshCorners()
    {
        double radius = WindowState == WindowState.Maximized ? 0 : Radius;
        GlassEdge.CornerRadius = new CornerRadius(radius);
        Surface.Clip = new RectangleGeometry(new Rect(Surface.RenderSize), radius, radius);
    }

    private static bool Motion => SystemParameters.ClientAreaAnimation && !SystemParameters.HighContrast;

    private static DoubleAnimation Ease(double from, double to, int ms) =>
        new(from, to, TimeSpan.FromMilliseconds(ms))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut },
            FillBehavior = FillBehavior.Stop
        };

    private void EnterPanel(FrameworkElement panel)
    {
        if (!Motion || !IsVisible) return;
        var motion = new TranslateTransform();
        panel.RenderTransform = motion;
        motion.BeginAnimation(TranslateTransform.YProperty, Ease(7, 0, 145));
        panel.BeginAnimation(OpacityProperty, Ease(0.3, 1, 130));
    }

    private async Task LeaveWindow()
    {
        if (!Motion || !IsVisible) return;
        var motion = new TranslateTransform();
        ContentLayer.RenderTransform = motion;
        motion.BeginAnimation(TranslateTransform.YProperty, Ease(0, 4, 110));
        ContentLayer.BeginAnimation(OpacityProperty, Ease(1, 0.15, 115));
        await Task.Delay(110);
    }
}

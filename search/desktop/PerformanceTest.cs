using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Threading;

namespace ShayFind;

public partial class MainWindow
{
    // Enabled only by --test-performance. The regular input and result handlers
    // perform the search. The probe observes their actual list binding and layout.
    private Action<string, Reply>? layoutProbe;
    private sealed record Plan(string[] Prefixes, string[] Queries);
    private sealed record Measurement(double? Names, double Full, double? NamesEngine, double FullEngine,
        double? NamesReceived, double FullReceived, double EditMs,
        int NameCount, int Count);
    private Action<string>? responseProbe;

    private static void Report(object value)
    {
        Console.WriteLine("#" + JsonSerializer.Serialize(value, new JsonSerializerOptions(JsonSerializerDefaults.Web)));
        Console.Out.Flush();
    }

    internal static int TestPerformance(SearchClient service)
    {
        try
        {
            var home = Environment.GetEnvironmentVariable("SHAYFIND_TEST_ROOT");
            if (home == null) throw new InvalidOperationException("Run via search/eval/desktop.py");
            var dir = new DirectoryInfo(home);
            if (!dir.Name.StartsWith("ShayFind-Desktop-", StringComparison.Ordinal) ||
                !string.Equals(dir.Parent?.FullName.TrimEnd('\\'), Path.GetTempPath().TrimEnd('\\'),
                    StringComparison.OrdinalIgnoreCase))
                throw new InvalidOperationException("Expected a disposable benchmark directory.");
            var plan = JsonSerializer.Deserialize<Plan>(File.ReadAllText(Path.Combine(dir.FullName, "plan.json")),
                new JsonSerializerOptions(JsonSerializerDefaults.Web))!;
            var window = new MainWindow(service);
            var handle = new WindowInteropHelper(window).EnsureHandle();
            using var icon = Program.MakeIcon(window.Icon);
            var available = Program.RegisterShortcut(handle);
            bool released = available != null && Program.UnregisterShortcut(handle);
            window.ShowShortcut(available);
            var frame = new DispatcherFrame();
            var run = window.Dispatcher.InvokeAsync(async () =>
            {
                try { await window.MeasureDesktop(plan, dir.FullName, available, released); }
                finally { frame.Continue = false; }
            });
            Dispatcher.PushFrame(frame);
            run.Task.Unwrap().GetAwaiter().GetResult();
            return 0;
        }
        catch (Exception ex)
        {
            Report(new { stage = "failed", error = ex.ToString() });
            return 1;
        }
    }

    private async Task Checkpoint(string stage)
    {
        // The observer snapshots this process and all descendants before continuing.
        Report(new { stage });
        await ((SearchClient)client!).Next.WaitAsync(TimeSpan.FromSeconds(30));
    }

    private async Task MeasureDesktop(Plan plan, string root, string? available, bool released)
    {
        var state = await client!.Send("status").WaitAsync(TimeSpan.FromSeconds(45));
        Status(state);
        MeasureSurface();
        Report(new { stage = "ready", hotkey = available, unregistered = released });
        if (Environment.GetEnvironmentVariable("SHAYFIND_STATIC_FIXTURE") != "1")
        {
            Check(state.Folders?.Length == 0);
            state = await client.Send("add", path: Path.Combine(root, "files"));
        }
        while (state.Busy)
        {
            await Task.Delay(200);
            state = await client.Send("status").WaitAsync(TimeSpan.FromSeconds(30));
        }
        Check(state.Files > 0 && state.Passages > 0);
        Status(state);
        MeasureSurface();
        Start(this, new RoutedEventArgs());
        Report(new { stage = "indexed", state.Files, state.Passages, state.Model, state.Warning });
        await Checkpoint("idle");
        var cold = await MeasureQuery("search for project notes");
        Report(new { stage = "cold", cold });
        var edits = new Dictionary<string, Measurement>();
        async Task<Measurement> Once(string query)
        {
            if (!edits.TryGetValue(query, out var edit))
                edits[query] = edit = await MeasureQuery(query);
            return edit;
        }
        var prefixes = new List<Measurement>();
        foreach (var prefix in plan.Prefixes)
            prefixes.Add(await Once(prefix));
        var queries = new List<Measurement>();
        foreach (var query in plan.Queries)
            queries.Add(await Once(query));
        Report(new { stage = "results", prefixes, queries });
        await ReleaseSearch();
        await Checkpoint("hidden");
        await Task.Delay(IdleLifetime);
        closed = true;
    }

    private void MeasureSurface()
    {
        Surface.Measure(new Size(Width, Height));
        Surface.Arrange(new Rect(0, 0, Width, Height));
        Surface.UpdateLayout();
    }

    private async Task<Measurement> MeasureQuery(string query)
    {
        if (string.IsNullOrWhiteSpace(query) || Query.Text == query)
            throw new ArgumentException("Each query must produce a distinct edit.");
        var tcs = new TaskCompletionSource<Measurement>(TaskCreationOptions.RunContinuationsAsynchronously);
        double? names = null, namesEngine = null, namesReceived = null;
        double fullReceived = 0;
        double editMs = 0;
        int nameCount = 0;
        long start = 0;
        responseProbe = op =>
        {
            if (op == "names") namesReceived = (Stopwatch.GetTimestamp() - start) * 1000d / Stopwatch.Frequency;
            if (op == "search") fullReceived = (Stopwatch.GetTimestamp() - start) * 1000d / Stopwatch.Frequency;
        };
        layoutProbe = (op, reply) =>
        {
            try
            {
                MeasureSurface();
                var ms = (Stopwatch.GetTimestamp() - start) * 1000d / Stopwatch.Frequency;
                if (ActiveList.Items.Count != 0 && ActiveList.ItemContainerGenerator.ContainerFromIndex(0) == null)
                    throw new InvalidOperationException("First result was not laid out.");
                if (op == "names")
                {
                    names = ms;
                    namesEngine = reply.Ms;
                    nameCount = Math.Min(ActiveList.Items.Count, reply.Results?.Length ?? 0);
                }
                if (op == "search")
                    tcs.TrySetResult(new(names, ms, namesEngine, reply.Ms, namesReceived, fullReceived, editMs, nameCount, Rows.Items.Count));
            }
            catch (Exception ex) { tcs.TrySetException(ex); }
        };
        try
        {
            start = Stopwatch.GetTimestamp();
            Query.Text = query;
            editMs = (Stopwatch.GetTimestamp() - start) * 1000d / Stopwatch.Frequency;
            return await tcs.Task.WaitAsync(TimeSpan.FromSeconds(45));
        }
        finally { layoutProbe = null; responseProbe = null; }
    }
}

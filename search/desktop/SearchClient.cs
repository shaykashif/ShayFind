using System;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;

namespace ShayFind;

internal sealed record Reply(
    int Id, bool Ok, string? Error, string[]? Folders, long Files, long Passages,
    bool Busy, string? Activity, long Revision, string? Warning,
    Result[]? Results, double Ms, string? Suggestion, bool Fallback = false, string? Model = null,
    bool Assistant = false, bool Photos = false, bool Recordings = false, bool Languages = false);

internal interface ISearchClient
{
    Task<Reply> Send(string op, string? query = null, string? path = null,
        long? file = null, double? start = null);
}

// One process owns the index. The UI exchanges messages using anonymous pipes only.
internal sealed class SearchClient : ISearchClient, IDisposable
{
    private readonly Process? worker;
    private readonly StreamReader reader;
    private readonly TextWriter writer;
    internal Action<string>? Command;
    internal readonly SemaphoreSlim Next = new(0);
    private readonly ConcurrentDictionary<int, TaskCompletionSource<Reply>> pending = new();
    private readonly SemaphoreSlim writeLock = new(1);
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    private volatile bool stopped;
    private int nextId;

    internal static Process StartWorker(string? packAction = null)
    {
#if SHAYFIND_NATIVE
        if (packAction != null && Program.TextOnly)
            throw new IOException("The text preview does not support optional model downloads.");
        if (packAction is not (null or "list" or "photos" or "recordings" or "languages" or "assistant"))
            throw new IOException("Unknown model request.");
        var app = AppContext.BaseDirectory;
        return Launch(new ProcessStartInfo(Path.Combine(app, "ShayFindService.exe"))
        {
            WorkingDirectory = app,
            Arguments = packAction == null ? "" : "--install-packs " + packAction
        });
#else
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root != null && !File.Exists(Path.Combine(root.FullName, "search", "server.py")))
            root = root.Parent;
        if (root == null)
            throw new IOException("Keep ShayFind in the build directory inside ShayTools.");
        var python = Path.Combine(root.FullName, "python", "pythonw.exe");
        if (!File.Exists(python))
            python = Path.Combine(root.FullName, ".search-env", "Scripts", "pythonw.exe");
        if (!File.Exists(python))
            throw new IOException("Set up the ShayFind Python environment before starting the app.");
        var start = new ProcessStartInfo(python)
        {
#if NETFRAMEWORK
            Arguments = "-I -B -u \"" + Path.Combine(root.FullName, "search",
                packAction == null ? "server.py" : "install_packs.py") + "\"",
#else
            ArgumentList = { "-I", "-B", "-u", Path.Combine(root.FullName, "search",
                packAction == null ? "server.py" : "install_packs.py") },
#endif
            WorkingDirectory = root.FullName,
        };
#if NETFRAMEWORK
        if (packAction != null) start.Arguments += " " + packAction;
#else
        if (packAction != null) start.ArgumentList.Add(packAction);
#endif
        return Launch(start);
#endif
    }

    private static Process Launch(ProcessStartInfo start)
    {
        var utf8 = new UTF8Encoding(false);
        start.UseShellExecute = false;
        start.CreateNoWindow = true;
        start.RedirectStandardInput = true;
        start.RedirectStandardOutput = true;
        start.RedirectStandardError = true;
#if !NETFRAMEWORK
        start.StandardInputEncoding = utf8;
#endif
        start.StandardOutputEncoding = utf8;
        start.StandardErrorEncoding = utf8;
        var worker = Process.Start(start) ?? throw new IOException("Could not start the search service.");
        // Diagnostics can contain paths. Drain the pipe without retaining them.
        worker.BeginErrorReadLine();
        return worker;
    }

    public SearchClient(bool hosted = false)
    {
        if (hosted)
        {
            reader = new StreamReader(Console.OpenStandardInput(), Encoding.UTF8);
            writer = Console.Out;
#if NETFRAMEWORK
            nextId = new Random().Next(1, int.MaxValue / 2);
#else
            nextId = Random.Shared.Next(1, int.MaxValue / 2);
#endif
        }
        else
        {
            worker = StartWorker();
            reader = worker.StandardOutput;
            writer = worker.StandardInput;
        }
        _ = ReadAsync();
    }

    private static IOException Disconnected() => new(
        "The search service stopped. Check the local installation and reopen ShayFind.");

    private async Task ReadAsync()
    {
        try
        {
            while (await reader.ReadLineAsync().ConfigureAwait(false) is { } line)
            {
                if (line == "#next") { Next.Release(); continue; }
                if (line.StartsWith("#", StringComparison.Ordinal)) { Command?.Invoke(line); continue; }
                var reply = JsonSerializer.Deserialize<Reply>(line, Json);
                if (reply != null && pending.TryRemove(reply.Id, out var tcs))
                    tcs.TrySetResult(reply);
            }
        }
        catch (Exception ex) when (ex is IOException or InvalidOperationException or JsonException) { }
        finally
        {
            stopped = true;
            if (worker == null) Command?.Invoke("#close");
            foreach (var id in pending.Keys)
                if (pending.TryRemove(id, out var tcs)) tcs.TrySetException(Disconnected());
        }
    }

    public async Task<Reply> Send(string op, string? query = null, string? path = null,
        long? file = null, double? start = null)
    {
        var id = Interlocked.Increment(ref nextId);
        var tcs = new TaskCompletionSource<Reply>(TaskCreationOptions.RunContinuationsAsynchronously);
        pending[id] = tcs;
        try
        {
            await writeLock.WaitAsync();
            try
            {
                if (stopped) throw Disconnected();
                var message = JsonSerializer.Serialize(new { id, op, query, path, file, start });
                await writer.WriteLineAsync(message);
            }
            catch (InvalidOperationException) { throw Disconnected(); }
            finally { writeLock.Release(); }
            var reply = await tcs.Task;
            if (!reply.Ok) throw new IOException(reply.Error ?? "Could not complete this request.");
            return reply;
        }
        finally { pending.TryRemove(id, out _); }
    }

    public void Dispose()
    {
        stopped = true;
        if (worker == null) return;
        try { worker.StandardInput.Close(); }
        catch (IOException) { }
        // Closing stdin lets the worker flush and exit cleanly, including long jobs.
        worker.WaitForExit(1500);
        worker.Dispose();
    }
}

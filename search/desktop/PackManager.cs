using System;
using System.ComponentModel;
using System.IO;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;

namespace ShayFind;

internal sealed record PackInfo(string Id, long Bytes, bool Installed);
internal sealed record PackProgress(long Received, long Total, string Stage);

// Network access is confined to a separate setup process. It has no search
// connection and accepts only one of the fixed pack identifiers.
internal static class PackManager
{
    private sealed record Update(PackInfo[]? Packs, PackProgress? Progress, string? Error, bool Complete);
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    internal static Task<PackInfo[]> ListAsync() => Run("list", null, CancellationToken.None);

    internal static async Task InstallAsync(string id, IProgress<PackProgress> progress, CancellationToken cancellation)
    {
        if (id is not ("photos" or "recordings" or "languages" or "assistant"))
            throw new IOException("Unknown model pack.");
        await Run(id, progress, cancellation).ConfigureAwait(false);
    }

    private static async Task<PackInfo[]> Run(string action, IProgress<PackProgress>? progress, CancellationToken cancellation)
    {
        cancellation.ThrowIfCancellationRequested();
        try
        {
            using var process = SearchClient.StartWorker(action);
            // Closing the pipe also tells setup to discard partial files if ShayFind exits.
            using var registration = cancellation.Register(() =>
            {
                try { process.StandardInput.Close(); }
                catch (Exception ex) when (ex is IOException or InvalidOperationException) { }
            });
            Update? last = null;
            while (await process.StandardOutput.ReadLineAsync().ConfigureAwait(false) is { } line)
            {
                last = JsonSerializer.Deserialize<Update>(line, Json);
                if (last?.Progress != null) progress?.Report(last.Progress);
            }
            await process.WaitForExitAsync().ConfigureAwait(false);
            if (process.ExitCode == 0 && last?.Complete == true) return last.Packs ?? [];
            cancellation.ThrowIfCancellationRequested();
            throw new IOException(last?.Error ?? "Model setup stopped unexpectedly. Try again.");
        }
        catch (Exception error) when (error is JsonException or Win32Exception or InvalidOperationException)
        {
            throw new IOException("Could not run model setup. Check the installation.", error);
        }
    }
}

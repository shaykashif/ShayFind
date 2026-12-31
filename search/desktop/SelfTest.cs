using System.Linq;
using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Shell;
using System.Windows.Threading;

namespace ShayFind;

public partial class MainWindow
{
    // End-to-end transport test with a fresh disposable catalog and synthetic files.
    internal static async Task<int> TestService()
    {
        var temp = Directory.CreateDirectory(Path.Combine(Path.GetTempPath(), "ShayFind-" + Guid.NewGuid().ToString("N")));
        var home = Path.Combine(temp.FullName, "state");
        Environment.SetEnvironmentVariable("SHAYFIND_TEST_HOME", home);
        try
        {
            using var client = new SearchClient();
            async Task<Reply> Request(string op, string? query = null, string? path = null, long? file = null) =>
                await client.Send(op, query, path, file).WaitAsync(TimeSpan.FromSeconds(40));
            var status = await Request("status");
            Check(status.Folders?.Length == 0 && Directory.Exists(home));
            if (!Program.TextOnly)
            {
                var available = await PackManager.ListAsync().WaitAsync(TimeSpan.FromSeconds(35));
                Check(available.Length == 4 && available.All(p => p.Bytes > 0));
                Check(available.Single(p => p.Id == "photos").Installed == status.Photos);
                Check(available.Single(p => p.Id == "recordings").Installed == status.Recordings);
                Check(available.Single(p => p.Id == "languages").Installed == status.Languages);
                Check(available.Single(p => p.Id == "assistant").Installed == status.Assistant);
                Check((await Request("reload_packs")).Folders?.Length == 0);
            }
            var root = Directory.CreateDirectory(Path.Combine(temp.FullName, "Notes")).FullName;
            var note = Path.Combine(root, "Résumé 春.txt");
            File.WriteAllText(note, "The redwood picnic starts at sunrise.");
            var added = await Request("add", path: root);
            Check(added.Folders?.Length == 1);
            for (int i = 0; i < 120; i++)
            {
                status = await Request("status");
                if (!status.Busy && status.Passages > 0) break;
                await Task.Delay(250);
            }
            Check(status.Files == 1 && status.Passages > 0);
            var matches = await Task.WhenAll(Request("names", "Résumé"), Request("search", "redwood picnic"));
            Check(matches[0].Results is { Length: 1 } && matches[1].Results is { Length: 1 });
            var hit = matches[1].Results![0];
            Check(string.Equals(hit.Path, note, StringComparison.OrdinalIgnoreCase));
            var answer = await Request("answer", "When is the redwood picnic?");
            Check(answer.Results is { Length: 1 } && answer.Results[0].Snippet.Contains("sunrise"));
            var similar = await Request("related", file: hit.File);
            if (Program.TextOnly)
            {
                Check(hit.Snippet.Contains("sunrise") && !string.IsNullOrWhiteSpace(similar.Suggestion));
                var code = Path.Combine(root, "measure.py");
                File.WriteAllText(code, "# Read the lighthouse beacon schedule.\ndef start(): return 7");
                File.WriteAllText(Path.Combine(root, "Lagoon.blueprint"), "Synthetic fixture");
                await Request("rescan");
                for (int i = 0; i < 120; i++)
                {
                    status = await Request("status");
                    if (!status.Busy && status.Files == 3 && status.Passages >= 2) break;
                    await Task.Delay(250);
                }
                Check(!status.Busy && status.Files == 3 && status.Passages == 2);
                var full = await Request("search", "lighthouse beacon");
                Check(full.Results is { Length: > 0 } && full.Results[0].Snippet.Contains("lighthouse")
                    && string.Equals(full.Results[0].Path, code, StringComparison.OrdinalIgnoreCase));
                Check((await Request("names", "Lagoon")).Results is { Length: 1 });
            }
            await Request("clear_learning");
            var removed = await Request("remove", path: added.Folders![0]);
            Check(removed.Files == 0 && removed.Passages == 0 && File.Exists(note));
            Check((await Request("search", "redwood picnic")).Results?.Length == 0);
            return 0;
        }
        catch (Exception ex)
        {
            File.WriteAllText(Path.Combine(AppContext.BaseDirectory, "service-test-error.txt"), ex.ToString());
            return 1;
        }
        finally { temp.Delete(true); }
    }

    // Run without showing a window, opening real files or writing to the user's index.
    internal int SelfTest()
    {
        try
        {
            using var export = File.Create(Path.Combine(AppContext.BaseDirectory, "preview-logo.ico"));
            using var icon = Program.MakeIcon(Icon, export);
            Check(icon.Width == 32);
            var acceptance = Path.Combine(AppContext.BaseDirectory, "terms-test-" + Guid.NewGuid().ToString("N"));
            Check(!RuntimeTerms.Confirm(acceptance, "synthetic", _ => false) && !Directory.Exists(acceptance));
            try
            {
                Check(RuntimeTerms.Confirm(acceptance, "synthetic", _ => true));
                Check(RuntimeTerms.Confirm(acceptance, "synthetic", _ => throw new InvalidOperationException()));
                Check(!RuntimeTerms.Confirm(acceptance, "changed", _ => false));
                var terms = new RuntimeTerms("Layout test") { ShowInTaskbar = false, ShowActivated = false, Opacity = 0 };
                terms.Loaded += (_, _) => terms.Dispatcher.BeginInvoke(new Action(terms.Close));
                Check(terms.ShowDialog() != true);
            }
            finally
            {
                File.Delete(Path.Combine(acceptance, "runtime-terms.txt"));
                if (Directory.Exists(acceptance)) Directory.Delete(acceptance);
            }
            Check(Program.MissingRuntime("app", "system", _ => false) == "msvcp140.dll");
            Check(Program.MissingRuntime("app", "system", path => Path.GetFileName(path) != "msvcp140_1.dll")
                == "msvcp140_1.dll");
            Check(Program.MissingRuntime("app", "system", path => Path.GetDirectoryName(path) == "app") == null);
            Check(Program.MissingRuntime("app", "system", path => Path.GetDirectoryName(path) == "system") == null);
            var status = new Reply(1, true, null, [], 0, 0, false, "", 1, "", [], 0, "");
            if (Program.TextOnly)
            {
                ExerciseTextPreview(status);
                return 0;
            }
            var models = new MainWindow(null);
            models.Status(status);
            models.ShowModelPreview([
                new("photos", 98186468, false), new("recordings", 232592566, false),
                new("languages", 135391039, true), new("assistant", 1145141588, false)
            ]);
            models.Capture("models", 640, 463);
            models.Capture("models-wide");
            var languages = models.modelRows.Single(row => row.Id == "languages");
            Check(languages.Supported && languages.Installed);
            using (var download = new System.Threading.CancellationTokenSource())
            {
                models.installation = download;
                models.CheckHome();
                Check(!download.IsCancellationRequested && models.installation == download);
                Check(models.FirstFolder.Visibility == Visibility.Visible && !models.SearchBar.IsEnabled);
                models.installation = null;
            }
            models.Close();
            Status(status);
            Capture("welcome");
            Check(FirstFolder.Visibility == Visibility.Visible && !SearchBar.IsEnabled);
            status = status with { Folders = [@"D:\Projects", @"D:\Reference"], Files = 384, Passages = 1489 };
            Status(status);
            Capture("ready");
            Check(SearchBar.IsEnabled);
            Answers.IsChecked = true;
            Capture("questions", 640, 463);
            Check(Questions.Visibility == Visibility.Visible && Examples.Visibility == Visibility.Collapsed);
            TryExample(Questions.Children[0], new());
            Check(CurrentQuery == "When is the project due?" && Answers.IsChecked == true);
            Files.IsChecked = true;
            Query.Text = "spring launch";
            var reply = JsonSerializer.Deserialize<Reply>("""
                {"id":7,"ok":true,"ms":42.4,"results":[
                  {"file":1,"path":"D:\\Projects\\Team documents\\Spring product launch.pdf","kind":"document","snippet":"We plan to announce the spring collection on April 12.","page":3},
                  {"file":2,"path":"D:\\Projects\\Design\\展覧会\\Studio tour.mp4","kind":"video","snippet":"Let's go over the last details for the launch.","start":127.4},
                  {"file":3,"path":"D:\\Reference\\Launch checklist.xlsx","kind":"document","snippet":"Campaign dates and responsibilities"},
                  {"file":4,"path":"D:\\Projects\\Design\\Stationery\\spring-layout.png","kind":"photo","snippet":"Spring showcase"}
                ]}
                """, new JsonSerializerOptions(JsonSerializerDefaults.Web))!;
            var video = reply.Results![1];
            var photo = reply.Results[3];
            reply.Results[1] = video with { Thumbnail = TinyJpeg(Brushes.LightSkyBlue) };
            reply.Results[3] = photo with { Thumbnail = TinyJpeg(Brushes.LightSalmon) };
            Check(reply.Results[1].Preview is { IsFrozen: true, PixelWidth: 64 });
            Check(reply.Results[3].Preview is { IsFrozen: true, PixelHeight: 48 });
            Check((photo with { Thumbnail = "not an image" }).Preview == null);
            Check((video with { Thumbnail = "/9j/AAAA" }).Preview == null);
            Check((video with { Thumbnail = new string('A', 131073) }).Preview == null);
            Render(reply, "names");
            Capture("names");
            Check(Selection?.File == 1 && ActiveList == previewList);
            Render(reply, "search");
            Capture("matches");
            Check(Selection?.Name == "Spring product launch.pdf" && reply.Results![1].Location == "02:07");
            Related(this, new());
            Render(reply with { Results = [], Suggestion = "Spring campaign announcement.pdf" }, "related");
            Capture("related");
            Check(Suggestion.Visibility == Visibility.Visible && Selection == null);
            Back(this, new());
            Answers.IsChecked = true;
            Query.Text = "When is the spring launch?";
            Render(reply with { Results = reply.Results.Take(3).ToArray() }, "answer");
            Check(QuoteButton.Visibility == Visibility.Collapsed && Rows.Items.Count == 3);
            Check(RefineButton.Visibility == Visibility.Collapsed);
            Status(status with { Assistant = true });
            Render(reply with { Results = reply.Results.Take(3).ToArray() }, "answer");
            Capture("answer");
            Check(QuoteButton.Visibility == Visibility.Visible && RefineButton.Visibility == Visibility.Visible);
            ToggleFolders(this, new());
            Capture("folders", 640, 463);
            Check(ShowingFolders && Rows.Items.Count == 0);
            CheckHome();
            Check(SearchBar.IsEnabled && SearchBar.Visibility == Visibility.Visible);
            var indexing = status with { Busy = true, Activity = "Indexing…", Photos = true };
            Status(indexing);
            ShowExample(@"D:\Projects\Synthetic photo.png");
            Check(example != null);
            CheckHome();
            Check(snapshot == indexing && Activity.Text == indexing.Activity && !RefreshButton.IsEnabled);
            Query.Text = "launch";
            Render(reply, "names");
            CheckHome();
            Query.Text = "planning";
            Render(reply, "search");
            Related(this, new());
            Check(related != null);
            CheckHome();
            ExerciseOrdering(status with { Assistant = true }, reply);
            Status(status with { Folders = [], Files = 0, Passages = 0 });
            ToggleFolders(this, new());
            CheckHome();
            Check(CurrentQuery == "" && !SearchBar.IsEnabled);
            Check(new WindowInteropHelper(this).EnsureHandle() != IntPtr.Zero);
            return 0;
        }
        catch (Exception ex)
        {
            File.WriteAllText(Path.Combine(AppContext.BaseDirectory, "self-test-error.txt"), ex.ToString());
            return 1;
        }
    }

    private void ExerciseTextPreview(Reply status)
    {
        Status(status);
        Capture("welcome", 640, 463);
        Check(FirstFolder.Visibility == Visibility.Visible && TextOnlyBadge.Visibility == Visibility.Visible);
        Check(ModelsButton.Visibility == Visibility.Collapsed && TextLicenses.Visibility == Visibility.Visible);
        // Unexpected optional flags must not expose downloads in the standalone package.
        Status(status with { Folders = [@"D:\Notes"], Files = 3, Passages = 2, Assistant = true, Photos = true });
        Capture("ready");
        Check(!AllowDrop && !Query.AllowDrop && PhotoButton.Visibility == Visibility.Collapsed &&
            PhotoAction.Visibility == Visibility.Collapsed && PhotoExample.Visibility == Visibility.Collapsed);
        PickMedia(this, new());
        ToggleModels(this, new());
        Check(ShowingSearch && IntroBody.Text == TextScope);
        Query.Text = "lighthouse";
        var hit = new Result(1, @"D:\Notes\measure.py", "Read the lighthouse beacon schedule.", "code", null, null);
        var results = status with { Results = [hit] };
        Render(results, "search");
        Check(Selection == hit);
        Related(this, new());
        Render(status with { Suggestion = "Beacon schedule.py" }, "related");
        Check(Suggestion.Visibility == Visibility.Visible && RefineButton.Visibility == Visibility.Collapsed);
        CheckHome();
        Answers.IsChecked = true;
        Query.Text = "What schedule is in the code?";
        Render(results, "answer");
        Capture("answer", 640, 463);
        Check(Selection == hit && QuoteButton.Visibility == Visibility.Collapsed);
        ToggleFolders(this, new());
        Capture("folders", 640, 463);
        Check(LanguageChoice.Visibility == Visibility.Collapsed && LanguageHint.Text == TextScope);
        CheckHome();
        Check(new WindowInteropHelper(this).EnsureHandle() != IntPtr.Zero);
    }

    private void CheckHome()
    {
        Check(WindowChrome.GetIsHitTestVisibleInChrome(HomeButton) && HomeButton.Focusable
            && HomeButton.IsTabStop && AutomationProperties.GetName(HomeButton) == "Home");
        HomeButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Check(ShowingSearch && Intro.Visibility == Visibility.Visible && Matches.Visibility == Visibility.Collapsed);
        Check(Files.IsChecked == true && Answers.IsChecked == false && CurrentQuery.Length == 0);
        Check(example == null && related == null && !helperView && Selection == null);
        Check(Rows.Items.Count == 0 && Suggestion.Visibility == Visibility.Collapsed);
    }

    private static string TinyJpeg(Brush sky)
    {
        var scene = new DrawingVisual();
        using (var dc = scene.RenderOpen())
        {
            dc.DrawRectangle(sky, null, new Rect(0, 0, 64, 48));
            dc.DrawEllipse(Brushes.LemonChiffon, null, new Point(46, 15), 7, 7);
            dc.DrawGeometry(Brushes.DarkSlateGray, null, Geometry.Parse("M0,34 L22,10 58,48 0,48Z"));
            dc.DrawGeometry(Brushes.SeaGreen, null, Geometry.Parse("M12,48 L43,24 64,33 64,48Z"));
        }
        var pixels = new RenderTargetBitmap(64, 48, 96, 96, PixelFormats.Pbgra32);
        pixels.Render(scene);
        var encoder = new JpegBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(pixels));
        using var stream = new MemoryStream();
        encoder.Save(stream);
        return Convert.ToBase64String(stream.ToArray());
    }

    private sealed class Stub : ISearchClient
    {
        private readonly Dictionary<(string, string), TaskCompletionSource<Reply>> pending = new();
        internal int HelperCalls, LanguageCalls;

        public Task<Reply> Send(string op, string? query = null, string? path = null,
            long? file = null, double? start = null)
        {
            if (op is "quote" or "suggest") HelperCalls++;
            if (op == "language") LanguageCalls++;
            return Get(op, query ?? file!.Value.ToString()).Task;
        }

        internal TaskCompletionSource<Reply> Get(string op, string query)
        {
            if (!pending.TryGetValue((op, query), out var source))
                pending[(op, query)] = source = new();
            return source;
        }

        internal async Task WaitForSearch(string query, string op = "search")
        {
            for (int i = 0; i < 200 && !pending.ContainsKey((op, query)); i++) await Task.Delay(15);
            Check(pending.ContainsKey((op, query)));
        }
    }

    private void ExerciseOrdering(Reply status, Reply reply)
    {
        var stub = new Stub();
        var window = new MainWindow(stub);
        window.Status(status);
        var frame = new DispatcherFrame();
        var exercise = Dispatcher.InvokeAsync(async () =>
        {
            try
            {
                window.Query.Text = "one";
                await stub.WaitForSearch("one");
                window.Query.Text = "two";
                await stub.WaitForSearch("two");
                stub.Get("search", "two").SetResult(reply);
                var late = reply with { Results = [reply.Results![2]] };
                stub.Get("search", "one").SetResult(late);
                stub.Get("names", "one").SetResult(late);
                stub.Get("names", "two").SetResult(late);
                await Dispatcher.Yield(DispatcherPriority.Background);
                Check(window.Selection?.File == reply.Results![0].File && window.Summary.Text == "4 results");

                window.Answers.IsChecked = true;
                await stub.WaitForSearch("two", "answer");
                stub.Get("answer", "two").SetResult(reply);
                await Dispatcher.Yield(DispatcherPriority.Background);
                Check(window.QuoteButton.Visibility == Visibility.Visible && stub.HelperCalls == 0);
                window.AskHelper(window.QuoteButton, new());
                window.RefreshResults(true);
                Check(!window.QuoteButton.IsEnabled && stub.HelperCalls == 1);
                window.Related(this, new());
                stub.Get("related", "two").SetResult(reply with { Suggestion = "Original.pdf", Results = [] });
                await Dispatcher.Yield(DispatcherPriority.Background);
                Check(window.ProposedName.Text == "Original.pdf" && stub.HelperCalls == 1);
                window.AskHelper(window.RefineButton, new());
                stub.Get("suggest", "1").SetResult(reply with { Suggestion = "Refined.pdf" });
                stub.Get("quote", "two").SetResult(late);
                await Dispatcher.Yield(DispatcherPriority.Background);
                window.RefreshResults(true);
                Check(window.ProposedName.Text == "Refined.pdf" && stub.HelperCalls == 2);
                window.Render(late with { Fallback = true }, "quote");
                Check(window.Summary.Text.Contains("Source passages"));
                window.Render(reply with { Results = [] }, "quote");
                Check(window.Selection == null && window.Empty.Text.Contains("No matching quote"));
                window.CheckHome();
                window.Query.Text = "late search";
                await stub.WaitForSearch("late search");
                window.CheckHome();
                stub.Get("search", "late search").SetResult(reply);
                stub.Get("names", "late search").SetResult(reply);
                await Dispatcher.Yield(DispatcherPriority.Background);
                Check(window.Selection == null && window.Matches.Visibility == Visibility.Collapsed);
                window.ToggleFolders(this, new());
                var empty = status with { Folders = [], Files = 0, Passages = 0, Model = "multi" };
                window.Status(empty);
                Check(window.LanguageChoice.IsEnabled && window.Multilingual.IsChecked == true && stub.LanguageCalls == 0);
                window.ChooseLanguage(window.English, new());
                stub.Get("language", "mini").SetResult(empty with { Model = "mini" });
                await Dispatcher.Yield(DispatcherPriority.Background);
                Check(window.English.IsChecked == true && stub.LanguageCalls == 1);
            }
            finally { frame.Continue = false; }
        });
        Dispatcher.PushFrame(frame);
        exercise.Task.Unwrap().GetAwaiter().GetResult();
    }

    private static void Check(bool ok)
    {
        if (!ok) throw new InvalidOperationException("Unexpected window state");
    }

    private void Capture(string name, int width = 808, int height = 562)
    {
        Surface.Measure(new Size(width, height));
        Surface.Arrange(new Rect(0, 0, width, height));
        Surface.UpdateLayout();
        var target = new RenderTargetBitmap(width, height, 96, 96, PixelFormats.Pbgra32);
        target.Render(Surface);
        var pixel = new byte[4];
        foreach (int x in new[] { 0, width - 1 })
        foreach (int y in new[] { 0, height - 1 })
        {
            target.CopyPixels(new Int32Rect(x, y, 1, 1), pixel, 4, 0);
            Check(pixel[3] == 0);
        }
        target.CopyPixels(new Int32Rect(width / 2, height / 2, 1, 1), pixel, 4, 0);
        Check(pixel[3] > 0);
        var png = new PngBitmapEncoder();
        png.Frames.Add(BitmapFrame.Create(target));
        using var image = File.Create(Path.Combine(AppContext.BaseDirectory, $"preview-{name}.png"));
        png.Save(image);
    }
}

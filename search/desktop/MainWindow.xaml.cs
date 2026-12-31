using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Microsoft.Win32;
using FilePath = System.IO.Path;

namespace ShayFind;

internal sealed record Result(long File, string Path, string Snippet, string Kind, double? Start, int? Page,
    string? Thumbnail = null)
{
    // Only decode small, inline JPEGs. No file lookup, URI source or disk cache.
    public BitmapImage? Preview
    {
        get
        {
            if (Kind is not ("image" or "photo" or "video") || Thumbnail is not { Length: > 0 and <= 131072 })
                return null;
            try
            {
                var bytes = Convert.FromBase64String(Thumbnail);
                if (bytes.Length < 3 || bytes[0] != 0xff || bytes[1] != 0xd8 || bytes[2] != 0xff) return null;
                using var header = new MemoryStream(bytes, writable: false);
                var frame = new JpegBitmapDecoder(header, BitmapCreateOptions.IgnoreColorProfile, BitmapCacheOption.None).Frames[0];
                if (frame.PixelWidth is < 1 or > 512 || frame.PixelHeight is < 1 or > 512) return null;
                using var stream = new MemoryStream(bytes, writable: false);
                var image = new BitmapImage();
                image.BeginInit();
                image.StreamSource = stream;
                image.CreateOptions = BitmapCreateOptions.IgnoreColorProfile;
                image.CacheOption = BitmapCacheOption.OnLoad;
                image.DecodePixelWidth = Math.Min(frame.PixelWidth, 128);
                image.EndInit();
                image.Freeze();
                return image;
            }
            catch (Exception ex) when (ex is FormatException or ArgumentException or IOException
                or InvalidOperationException or NotSupportedException or System.Runtime.InteropServices.COMException)
            { return null; }
        }
    }

    public string Name => FilePath.GetFileName(Path);
    public string? Folder => FilePath.GetDirectoryName(Path);
    public string Label => FilePath.GetExtension(Path).TrimStart('.').ToUpperInvariant() switch
    {
        "" => "FILE", { Length: > 5 } ext => ext.Substring(0, 5), var ext => ext
    };
    private (string Fill, string Text) Colors => Label switch
    {
        "PDF" or "PPT" or "PPTX" => ("#FBE3DB", "#923A23"),
        "DOC" or "DOCX" or "RTF" or "TXT" or "MD" => ("#E3EEFC", "#285D95"),
        "MP4" or "MOV" or "MKV" or "MP3" or "WAV" or "FLAC" => ("#EEE6FD", "#634292"),
        "PNG" or "JPG" or "HEIC" or "JPEG" or "WEBP" => ("#FFE7B8", "#774504"),
        _ => ("#DEE8FA", "#355486")
    };
    public string Tint => Colors.Fill;
    public string Ink => Colors.Text;
    public string Location => Start is double s && s is >= 0 and < 1e9
        ? $"{(int)s / 60:00}:{(int)s % 60:00}" : Page is > 0 ? $"Page {Page}" : "";
    public Visibility HasLocation => Location.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    public string Extract => (Snippet ?? "").ReplaceLineEndings(" ").Trim();
    public Visibility HasExtract => Extract.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
    public int ExtractHeight { get; set; } = 36;
}

public partial class MainWindow : Window
{
    private readonly ISearchClient? client;
    private Reply? snapshot;
    private int generation, statusGeneration, previewGeneration, inFlight;
    private long searchedRevision = -1;
    private bool closed, editing, changingFolders, helperView, userSelected;
    private string? example, lastWarning;
    private Result? related;
    private bool waitingForResults;
    private Result? Selection => waitingForResults ? null : ActiveList == previewList
        ? (previewList.SelectedItem as PreviewRow)?.Tag as Result
        : (Rows.SelectedItem as ListBoxItem)?.Content as Result;
    private readonly List<ListBoxItem> rowCache = new();

    private void ReplaceRows(Result[] items)
    {
        ClearPreviews(items.Length == 0);
        while (rowCache.Count < items.Length) rowCache.Add(new ListBoxItem { ContentTemplate = Rows.ItemTemplate });
        for (int i = 0; i < items.Length; i++)
        {
            var row = rowCache[i];
            row.Content = items[i];
            if (i >= Rows.Items.Count) Rows.Items.Add(row);
        }
        while (Rows.Items.Count > items.Length)
        {
            int i = Rows.Items.Count - 1;
            Rows.Items.RemoveAt(i);
            rowCache[i].Content = null;
        }
        waitingForResults = false;
        if (Rows.Opacity != 1) Rows.Opacity = 1;
    }
    private string CurrentQuery => Query.Text.Trim();
    private bool HasFolders => snapshot?.Folders?.Length > 0;
    private bool ShowingFolders => Manager.Visibility == Visibility.Visible;
    private bool ShowingModels => ModelPanel.Visibility == Visibility.Visible;
    private bool ShowingSearch => !ShowingFolders && !ShowingModels;
    private static bool SupportsMultilingual => !Program.TextOnly;
    private const string EnglishOnly = "The native preview supports English text search only.";
    private const string TextScope = "Search inside English text and code. Find other file types by name only.";
    private static Visibility ShowIf(bool value) => value ? Visibility.Visible : Visibility.Collapsed;

    internal MainWindow(ISearchClient? client)
    {
        InitializeComponent();
        if (!SupportsMultilingual)
        {
            LanguageHint.Text = EnglishOnly;
            English.IsChecked = true;
            Multilingual.IsEnabled = false;
            Multilingual.Opacity = 0.55;
            Multilingual.Cursor = Cursors.Arrow;
            Multilingual.ToolTip = EnglishOnly;
            ToolTipService.SetShowOnDisabled(Multilingual, true);
        }
        if (Program.TextOnly)
        {
            Title = Program.AppName;
            TextOnlyBadge.Visibility = TextLicenses.Visibility = CodeExample.Visibility = Visibility.Visible;
            ModelsButton.Visibility = LanguageChoice.Visibility = PhotoButton.Visibility =
                PhotoExample.Visibility = PhotoAction.Visibility = Visibility.Collapsed;
            AllowDrop = Query.AllowDrop = false;
            FileExample.Content = "meeting notes from March";
            LanguageHint.Text = TextScope;
        }
        PreparePreviews();
        this.client = client;
        Rows.PreviewMouseLeftButtonDown += (_, _) => userSelected = true;
        Icon = (ImageSource)FindResource("Logo");
        SourceInitialized += ApplyBackdrop;
        ContentRendered += (_, _) => EnterPanel(ContentLayer);
        Closed += (_, _) => { closed = true; generation++; installation?.Cancel(); };
        StateChanged += (_, _) =>
        {
            var full = WindowState == WindowState.Maximized;
            Surface.Margin = new Thickness(full ? 8 : 0);
            RefreshCorners();
            MaxButton.Content = full ? "\uE923" : "\uE922";
        };
        if (client != null) Loaded += Start;
    }

    internal void Present()
    {
        if (closed) return;
        if (!IsVisible)
        {
            hideGeneration++;
            Show();
            EnterPanel(ContentLayer);
            if (ShowingSearch && Matches.IsVisible && snapshot?.Revision != searchedRevision && inFlight != generation)
                RefreshResults(true);
        }
        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        Activate();
        if (ShowingModels) { ModelsButton.Focus(); return; }
        if (ShowingFolders) { FoldersButton.Focus(); return; }
        Query.Focus();
        Query.SelectAll();
    }

    internal void Toggle()
    {
        if (IsVisible && IsActive && WindowState != WindowState.Minimized) _ = HideSearch();
        else Present();
    }

    private static readonly TimeSpan IdleLifetime = TimeSpan.FromSeconds(20);
    private int hideGeneration;

    private async Task HideSearch()
    {
        var token = ++hideGeneration;
        await LeaveWindow();
        if (closed || token != hideGeneration) return;
        await ReleaseSearch();
        // Hiding the palette shouldn't abandon a download the user started.
        do { await Task.Delay(IdleLifetime); }
        while (installation != null && !closed && !IsVisible && token == hideGeneration);
        if (!closed && !IsVisible && token == hideGeneration) Application.Current.Shutdown(TrayHost.Retired);
    }

    private async Task ReleaseSearch()
    {
        Hide();
        if (client == null) return;
        try { await client.Send("idle"); }
        catch (IOException ex) { if (!closed) Warn(ex.Message); }
    }

    internal void ShowShortcut(string? shortcut) => Shortcut.Text = shortcut ?? "Shortcut busy · use tray icon";
    private async void Exit(object sender, RoutedEventArgs e)
    {
        if (installation != null)
        {
            if (MessageBox.Show(this, "A model is downloading. Cancel the download and exit ShayFind?",
                "Exit ShayFind", MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No)
                != MessageBoxResult.Yes) return;
            installation?.Cancel();
            await installTask;
        }
        await LeaveWindow();
        if (!closed) Close();
    }
    private void Minimize(object sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;
    private void Maximize(object sender, RoutedEventArgs e) =>
        WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;

    private void WindowKey(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape) _ = HideSearch();
        else if (e.SystemKey == Key.Home && Keyboard.Modifiers == ModifierKeys.Alt)
        {
            if (!e.IsRepeat) GoHome(this, e);
        }
        else if (e.Key == Key.F && Keyboard.Modifiers == ModifierKeys.Control)
        {
            if (!ShowingSearch) Navigate(null);
            Query.Focus();
            Query.SelectAll();
        }
        else if (!ShowingSearch) return;
        else if (e.Key == Key.Back && related != null && !Query.IsKeyboardFocused) Back(this, e);
        else if (!Query.IsKeyboardFocused && !ActiveList.IsKeyboardFocusWithin) return;
        else if (e.Key == Key.Enter && Selection != null && !e.IsRepeat)
            OpenResult(Keyboard.Modifiers.HasFlag(ModifierKeys.Control));
        else if (e.Key is Key.Down or Key.Up && Selection != null)
        {
            userSelected = true;
            var list = ActiveList;
            var count = list == previewList ? list.Items.Cast<PreviewRow>().Count(x => x.Tag != null) : list.Items.Count;
            list.SelectedIndex = NumberRange.Clamp(list.SelectedIndex + (e.Key == Key.Down ? 1 : -1), 0, count - 1);
            list.ScrollIntoView(list.SelectedItem);
        }
        else return;
        e.Handled = true;
    }

    private void Warn(string message)
    {
        NoticeText.Text = message;
        Notice.Visibility = Visibility.Visible;
    }

    private void Dismiss(object sender, RoutedEventArgs e) => Notice.Visibility = Visibility.Collapsed;

    private async void Start(object sender, RoutedEventArgs e)
    {
        Loaded -= Start;
        while (!closed)
        {
            var id = statusGeneration;
            try
            {
                var reply = await client!.Send("status");
                if (closed) break;
                if (id == statusGeneration && !changingFolders) Status(reply);
            }
            catch (IOException ex)
            {
                if (closed) break;
                Warn(ex.Message);
                Activity.Text = "Service unavailable";
                Dot.Fill = Brushes.Firebrick;
                if (snapshot == null) IntroTitle.Text = "Search unavailable";
            }
            await Task.Delay(2000);
        }
    }

    private void Status(Reply reply)
    {
        if (Program.TextOnly && (reply.Photos || reply.Recordings || reply.Languages || reply.Assistant))
            reply = reply with { Photos = false, Recordings = false, Languages = false, Assistant = false };
        var previous = snapshot;
        snapshot = reply;
        RefineButton.Visibility = ShowIf(reply.Assistant);
        if (previous?.Photos != reply.Photos || previous.Languages != reply.Languages)
            UpdatePackControls(reply);
        DisplayLanguage();
        Dot.Fill = reply.Busy ? Brushes.Gold : Brushes.Aquamarine;
        Activity.Text = !string.IsNullOrWhiteSpace(reply.Activity) ? reply.Activity
            : reply.Busy ? "Indexing…" : "Local search";
        Counts.Text = HasFolders ? $"{reply.Files:N0} files   ·   {reply.Passages:N0} passages" : "No folders added";
        if (!string.IsNullOrWhiteSpace(reply.Warning) && reply.Warning != lastWarning) Warn(reply.Warning!);
        lastWarning = reply.Warning;
        SearchBar.IsEnabled = HasFolders;
        SearchBar.Visibility = ShowIf(HasFolders && ShowingSearch);
        RefreshButton.IsEnabled = HasFolders && !reply.Busy;
        var foldersChanged = previous == null || !(reply.Folders ?? []).SequenceEqual(previous.Folders ?? []);
        if (foldersChanged)
        {
            FolderList.ItemsSource = reply.Folders;
            NoFolders.Visibility = ShowIf(!HasFolders);
            example = null;
            related = null;
            if (!HasFolders) SetText("");
            RefreshResults();
            if (ShowingSearch)
            {
                if (HasFolders) Query.Focus();
                else FirstFolder.Focus();
            }
        }
        // A long model load must not be repeatedly superseded by background indexing.
        else if (searchedRevision != reply.Revision && ShowingSearch && Matches.IsVisible && inFlight != generation)
            RefreshResults(true);
    }

    private void ToggleFolders(object sender, RoutedEventArgs e) => Navigate(ShowingFolders ? null : Manager);

    private void GoHome(object sender, RoutedEventArgs e)
    {
        // Switch modes without submitting the previous text as another query.
        editing = true;
        Files.IsChecked = true;
        SetText("");
        example = null;
        related = null;
        Navigate(null);
        Intro.ScrollToTop();
    }

    private void Navigate(FrameworkElement? panel)
    {
        generation++;
        Manager.Visibility = ShowIf(panel == Manager);
        ModelPanel.Visibility = ShowIf(panel == ModelPanel);
        SearchBar.Visibility = ShowIf(ShowingSearch && HasFolders);
        FolderLabel.Text = ShowingFolders ? "Back" : "Folders";
        FolderGlyph.Text = ShowingFolders ? "\uE72B" : "\uE8B7";
        UpdateModelsButton();
        if (panel != null)
        {
            Intro.Visibility = Matches.Visibility = Visibility.Collapsed;
            ReplaceRows([]);
            EnterPanel(panel);
            (ShowingModels ? ModelsButton : FoldersButton).Focus();
        }
        else if (snapshot == null)
        {
            // Keep the startup or service failure message until the first status.
            Intro.Visibility = Visibility.Visible;
            HomeButton.Focus();
        }
        else
        {
            RefreshResults();
            EnterPanel(Intro.Visibility == Visibility.Visible ? Intro : Matches);
            if (HasFolders) Query.Focus();
            else if (FirstFolder.IsEnabled) FirstFolder.Focus();
            else HomeButton.Focus();
        }
    }

    private void AddFolder(object sender, RoutedEventArgs e)
    {
        var picker = new OpenFolderDialog { Title = "Choose a local folder to search", AddToRecent = false, DereferenceLinks = false };
        if (picker.ShowDialog(this) == true) Manage("add", picker.FolderName);
    }

    private void RemoveFolder(object sender, RoutedEventArgs e)
    {
        var path = (string)((Button)sender).DataContext;
        if (MessageBox.Show(this, $"Remove this folder from search?\n\n{path}\n\nYour files will stay in place.",
            "Remove folder", MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No) == MessageBoxResult.Yes)
            Manage("remove", path);
    }

    private void ClearLearning(object sender, RoutedEventArgs e)
    {
        if (MessageBox.Show(this, "Clear ranking preferences learned from opened files?",
            "Clear learning", MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No) == MessageBoxResult.Yes)
            Manage("clear_learning");
    }

    private void Refresh(object sender, RoutedEventArgs e) => Manage("rescan");

    private void DisplayLanguage()
    {
        if (!SupportsMultilingual) return;
        LanguageChoice.IsEnabled = snapshot != null;
        (snapshot?.Model == "multi" ? Multilingual : English).IsChecked = true;
    }

    // Click is user-initiated. Initial status and background updates only set IsChecked.
    private void ChooseLanguage(object sender, RoutedEventArgs e)
    {
        if (!SupportsMultilingual) return;
        if (sender == Multilingual && snapshot?.Languages != true)
        {
            DisplayLanguage();
            OpenModels("languages");
            return;
        }
        var model = sender == Multilingual ? "multi" : "mini";
        if (model != (snapshot?.Model ?? "mini")) Manage("language", query: model);
    }

    private async void Manage(string op, string? path = null, string? query = null)
    {
        if (changingFolders || client == null) return;
        changingFolders = true;
        Manager.IsEnabled = FirstFolder.IsEnabled = RefreshButton.IsEnabled = FoldersButton.IsEnabled = false;
        Activity.Text = "Updating…";
        try
        {
            var reply = await client.Send(op, query, path);
            if (!closed)
            {
                Status(reply);
                if (op == "clear_learning") Activity.Text = "Learning cleared";
            }
        }
        catch (IOException ex) { Warn(ex.Message); }
        finally
        {
            statusGeneration++;
            changingFolders = false;
            Manager.IsEnabled = FirstFolder.IsEnabled = FoldersButton.IsEnabled = true;
            if (op == "language") DisplayLanguage();
            RefreshButton.IsEnabled = HasFolders && snapshot?.Busy == false;
        }
    }

    private void SetText(string text)
    {
        editing = true;
        Query.Text = text;
        Query.CaretIndex = text.Length;
        editing = false;
    }

    private void ClearQuery(object sender, RoutedEventArgs e)
    {
        SetText("");
        TextEdited(sender, e);
        Query.Focus();
    }

    private void ModeChanged(object sender, RoutedEventArgs e)
    {
        if (!IsInitialized || editing) return;
        TextEdited(sender, e);
        Query.Focus();
    }

    private void TextEdited(object sender, RoutedEventArgs e)
    {
        if (editing || !IsInitialized) return;
        example = null;
        related = null;
        RefreshResults();
    }

    private void TryExample(object sender, RoutedEventArgs e)
    {
        Query.Text = (string)((Button)sender).Content;
        Query.CaretIndex = Query.Text.Length;
        Query.Focus();
    }

    private void Filter(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu { PlacementTarget = (Button)sender };
        if (TryFindResource("FilterPopup") is Style style) menu.Style = style;
        string[] types = Program.TextOnly ? ["type:txt", "type:md", "type:py"] : ["type:image", "type:pdf", "type:video"];
        foreach (var filter in types.Concat(new[] { "last March",
                 $"after:{DateTime.Today.AddMonths(-1):yyyy-MM-dd}", $"before:{DateTime.Today:yyyy-MM-dd}" }))
        {
            var item = new MenuItem { Header = filter };
            item.Click += (_, _) =>
            {
                Query.Text = (CurrentQuery + " " + filter).TrimStart() + " ";
                Query.Focus();
                Query.CaretIndex = Query.Text.Length;
            };
            menu.Items.Add(item);
        }
        menu.IsOpen = true;
    }

    private void PickMedia(object sender, RoutedEventArgs e)
    {
        if (Program.TextOnly) return;
        if (snapshot?.Photos != true) { OpenModels("photos"); return; }
        var picker = new OpenFileDialog
        {
            Title = "Choose a photo or clip to find similar files", AddToRecent = false, DereferenceLinks = false,
            Filter = "Images and videos|*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.tif;*.tiff;*.dng;*.arw;*.nef;*.cr2;*.mp4;*.mov;*.mkv;*.avi;*.webm|All files|*.*"
        };
        if (picker.ShowDialog(this) == true) ShowExample(picker.FileName);
    }

    private void DragFiles(object sender, DragEventArgs e)
    {
        e.Effects = HasFolders && ShowingSearch && snapshot?.Photos == true && e.Data.GetDataPresent(DataFormats.FileDrop)
            ? DragDropEffects.Copy : DragDropEffects.None;
        e.Handled = true;
    }

    private void DropFile(object sender, DragEventArgs e)
    {
        e.Handled = true;
        if (HasFolders && ShowingSearch && snapshot?.Photos == true
            && e.Data.GetData(DataFormats.FileDrop) is string[] paths && paths.Length == 1)
            ShowExample(paths[0]);
    }

    private void ShowExample(string path)
    {
        editing = true;
        Files.IsChecked = true;
        SetText("");
        related = null;
        example = path;
        RefreshResults();
        Query.Focus();
    }

    private void Back(object sender, RoutedEventArgs e)
    {
        if (related == null) example = null;
        related = null;
        RefreshResults();
        Query.Focus();
    }

    private async Task ShowNames(int version, string query)
    {
        try
        {
            var preview = await client!.Send("names", query);
            if (generation == version && previewGeneration == version && preview.Results?.Length > 0)
                Render(preview, "names");
        }
        catch (IOException) { /* Full search can still provide results. */ }
    }

    private async void RefreshResults(bool background = false)
    {
        // Polling must not replace or re-run an explicitly requested model result.
        if (background && helperView) return;
        var version = ++generation;
        if (!ShowingSearch) return;
        var query = CurrentQuery;
        bool answer = Answers.IsChecked == true;
        var idle = !HasFolders || (query.Length == 0 && example == null && related == null);
        Intro.Visibility = ShowIf(idle);
        Matches.Visibility = ShowIf(!idle);
        ClearButton.Visibility = ShowIf(!idle);
        Hint.Visibility = ShowIf(Query.Text.Length == 0);
        Hint.Text = example != null ? "Similar to " + FilePath.GetFileName(example)
            : answer ? "Ask a question about your files" : "Search by name or description";
        BackButton.Visibility = ShowIf(related != null || example != null);
        if (!background)
        {
            ClearPreviews();
            userSelected = false;
            helperView = false;
            ResetHelperButtons();
            QuoteButton.Visibility = Visibility.Collapsed;
            if (idle) ReplaceRows([]);
            else waitingForResults = true;
            Suggestion.Visibility = Visibility.Collapsed;
            if (Rows.Items.Count == 0 || answer || related != null || example != null)
            {
                Actions.Visibility = Visibility.Collapsed;
                Empty.Text = Timing.Text = "";
                Summary.Text = "Searching…";
                Rows.Opacity = 0;
            }
            else Rows.Opacity = 0.6;
        }
        if (idle)
        {
            FirstFolder.Visibility = ShowIf(!HasFolders);
            Examples.Visibility = ShowIf(HasFolders && !answer);
            Questions.Visibility = ShowIf(HasFolders && answer);
            IntroTitle.Text = !HasFolders ? "Start with a folder" : answer ? "Ask about your files" : "What are you looking for?";
            IntroBody.Text = Program.TextOnly ? (HasFolders && answer
                ? "Find answers in English text and code. Open a passage to see its source." : TextScope)
                : !HasFolders ? "Choose which folders to search. Your files stay on this PC."
                : answer && snapshot?.Assistant == true ? "See matching passages and their sources. Use “Pick best quote” to narrow them down."
                : answer ? "Find passages in your files. Select a result and press Enter to open its source."
                : snapshot?.Photos == true ? "Describe a file or picture, or drop in an image to find similar ones."
                : "Search by name or describe what you remember about a file.";
            return;
        }
        if (client == null) return;
        var op = related != null ? "related" : example != null ? "example" : answer ? "answer" : "search";
        searchedRevision = snapshot?.Revision ?? -1;
        inFlight = version;
        try
        {
            if (op == "search" && !background)
            {
                // Do not let a slow filename lookup delay or replace full results.
                previewGeneration = version;
                _ = ShowNames(version, query);
            }
            // Coalesce already-queued input on the dispatcher. A new edit supersedes this
            // request immediately. The worker also drops pending obsolete searches.
            if (op is "answer" or "search" && !background)
                await Dispatcher.Yield(DispatcherPriority.Input);
            if (generation != version) return;
            var reply = await client.Send(op, query, example, related?.File);
            if (generation == version)
            {
                previewGeneration = 0;
                Render(reply, op);
            }
        }
        catch (IOException ex)
        {
            if (generation != version) return;
            previewGeneration = 0;
            if (waitingForResults) ReplaceRows([]);
            Summary.Text = Rows.Items.Count == 0 ? "Search unavailable" : "Filename matches";
            Warn(ex.Message);
        }
        finally
        {
            if (inFlight == version) inFlight = 0;
        }
    }

    private void Render(Reply reply, string op)
    {
        responseProbe?.Invoke(op);
        var items = reply.Results ?? [];
        if (op is "answer" or "quote")
            foreach (var item in items) item.ExtractHeight = 180;
        QuoteButton.Visibility = ShowIf(snapshot?.Assistant == true && op == "answer" && items.Length > 0);
        // Automatic selection of a filename preview must not replace the best full match.
        var before = userSelected ? Selection : null;
        if (op == "names") ShowPreviews(items);
        else ReplaceRows(items);
        if (op != "names" && items.Length > 0)
        {
            var previous = Array.FindIndex(items, r => r.File == before?.File && r.Start == before.Start && r.Page == before.Page);
            Rows.SelectedIndex = Math.Max(0, previous);
            if (previous > 0 || Rows.ItemContainerGenerator.ContainerFromIndex(0) == null)
                Rows.ScrollIntoView(Rows.SelectedItem);
        }
        Actions.Visibility = ShowIf(items.Length > 0);
        Empty.Text = items.Length > 0 ? "" : op switch
        {
            "answer" => "No matching passages found in your files.",
            "quote" => "No matching quote found. Go back to see the source passages.",
            "related" => "No related files found.",
            _ => "No matches. Try a different description or filter."
        };
        Summary.Text = op switch
        {
            "names" => "Filename matches   ·   Searching contents…",
            "answer" => "Source passages",
            "quote" when items.Length == 0 => "No matching quote",
            "quote" when reply.Fallback || items.Length > 1 => "Source passages   ·   No single quote selected",
            "quote" => "Selected quote",
            "related" => "Related to " + related?.Name,
            "example" => "Similar photos and clips",
            _ => items.Length == 1 ? "1 result" : $"{items.Length} results"
        };
        Timing.Text = reply.Ms >= 1000 ? $"{reply.Ms / 1000:0.#} s" : $"{reply.Ms:0.#} ms";
        Suggestion.Visibility = ShowIf(op == "related" && !string.IsNullOrWhiteSpace(reply.Suggestion));
        ProposedName.Text = reply.Suggestion ?? "";
        CopyButton.Content = "Copy";
        layoutProbe?.Invoke(op, reply);
    }

    private void ResetHelperButtons()
    {
        QuoteButton.Content = "Pick best quote";
        RefineButton.Content = "Refine name";
        QuoteButton.IsEnabled = RefineButton.IsEnabled = true;
    }

    private async void AskHelper(object sender, RoutedEventArgs e)
    {
        if (Program.TextOnly || client == null || sender is not Button button || !button.IsEnabled) return;
        var quote = button == QuoteButton;
        if (quote ? Answers.IsChecked != true || related != null || Rows.Items.Count == 0 : related == null)
            return;
        var version = ++generation;
        helperView = true;
        button.IsEnabled = false;
        button.Content = quote ? "Picking quote…" : "Refining…";
        try
        {
            var reply = quote
                ? await client.Send("quote", CurrentQuery)
                : await client.Send("suggest", file: related!.File);
            if (version != generation) return;
            if (quote)
            {
                BackButton.Visibility = Visibility.Visible;
                Render(reply, "quote");
            }
            else if (!string.IsNullOrWhiteSpace(reply.Suggestion))
            {
                ProposedName.Text = reply.Suggestion;
                CopyButton.Content = "Copy";
            }
            else Warn("No new name was suggested.");
        }
        catch (IOException ex)
        {
            if (version != generation) return;
            helperView = false;
            Warn(ex.Message);
        }
        finally
        {
            if (version == generation) ResetHelperButtons();
        }
    }

    private void Related(object sender, RoutedEventArgs e)
    {
        if (Selection == null) return;
        related = Selection;
        RefreshResults();
        EnterPanel(Matches);
    }

    private void CopyName(object sender, RoutedEventArgs e)
    {
        try { Clipboard.SetText(ProposedName.Text); CopyButton.Content = "Copied"; }
        catch (System.Runtime.InteropServices.COMException) { Warn("Clipboard is busy. Try again."); }
    }

    private async void OpenResult(bool reveal)
    {
        if (Selection is not { } row || client == null) return;
        try
        {
            var query = related != null || example != null ? "" : CurrentQuery;
            await client.Send(reveal ? "reveal" : "open", query, file: row.File, start: row.Start);
        }
        catch (IOException ex) { Warn(ex.Message); }
    }

    private void DoubleClick(object sender, MouseButtonEventArgs e)
    {
        if (e.OriginalSource is DependencyObject source &&
            ItemsControl.ContainerFromElement(ActiveList, source) is ListBoxItem) OpenResult(false);
    }
    private void Open(object sender, RoutedEventArgs e) => OpenResult(false);
    private void Reveal(object sender, RoutedEventArgs e) => OpenResult(true);
}

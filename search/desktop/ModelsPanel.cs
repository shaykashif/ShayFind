using System;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;

namespace ShayFind;

public partial class MainWindow
{
    private sealed class ModelRow(PackInfo pack) : INotifyPropertyChanged
    {
        private readonly (string Name, string Glyph, string Purpose) description = pack.Id switch
        {
            "photos" => ("Photos", "\uE91B", "Find pictures by description or example."),
            "recordings" => ("Recordings", "\uE720", "Search speech. Add Photos to find video scenes."),
            "languages" => ("Languages", "\uE774", "Search across languages. Enable it in Folders."),
            "assistant" => ("Assistant", "\uE8BD", "Pick a quote or refine a suggested file name."),
            _ => throw new IOException("This version of ShayFind cannot read the list of models.")
        };

        internal string Id => pack.Id;
        internal bool Supported => Id != "languages" || SupportsMultilingual;
        internal bool Installed => Supported && pack.Installed;
        public string Name => description.Name;
        public string Glyph => description.Glyph;
        public string Purpose => Supported ? description.Purpose : EnglishOnly;
        public string Size => Supported ? FormatBytes(pack.Bytes) : "";
        public Visibility InstalledVisible => ShowIf(Installed);
        public Visibility ActionVisible => ShowIf(!Installed);
        public bool Highlight { get; set; }
        private bool enabled = true;
        public bool Enabled { get => Supported && enabled; set => enabled = value; }
        private string action = "Download";
        public string ActionLabel { get => Supported ? action : "Unavailable"; set => action = value; }
        public string AccessibleAction => $"{ActionLabel} {Name}";
        public double Percent { get; set; }
        public Visibility ProgressVisible { get; set; } = Visibility.Collapsed;
        public string Detail => Message ?? Purpose;
        public string DetailColor => Failed ? "#FFCCBA" : Message != null ? "#A2E3FF" : "#C3D5E7";
        internal string? Message;
        internal bool Failed, Downloaded;
        public event PropertyChangedEventHandler? PropertyChanged;
        internal void Update() => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(null));
    }

    private ModelRow[] modelRows = [];
    private CancellationTokenSource? installation;
    private Task installTask = Task.CompletedTask;
    private bool listingPacks, returnToFolders;
    private string? requestedModel;

    private static string FormatBytes(long bytes) => bytes >= 1_000_000_000
        ? $"{bytes / 1e9:0.##} GB" : $"{bytes / 1e6:0.#} MB";

    private void FitShortcut(object sender, SizeChangedEventArgs e) =>
        ShortcutBadge.Visibility = ShowIf(e.NewSize.Width >= 145);

    private void FitModelRows(object sender, SizeChangedEventArgs e) =>
        ModelList.Resources["ModelRowHeight"] = NumberRange.Clamp(Math.Floor(e.NewSize.Height / 4) - 6, 58, 84);

    private void UpdatePackControls(Reply reply)
    {
        if (Program.TextOnly) return;
        PhotoExample.Visibility = ShowIf(reply.Photos);
        PhotoAction.Content = reply.Photos ? "Find similar images" : "Get photo search";
        PhotoButton.ToolTip = reply.Photos ? "Find similar photos or clips" : "Get photo search in Models";
        AutomationProperties.SetName(PhotoButton, (string)PhotoButton.ToolTip);
        if (!SupportsMultilingual) return;
        Multilingual.Content = reply.Languages ? "Multilingual" : "Multilingual  ↓";
        Multilingual.ToolTip = reply.Languages ? "Search across languages" : "Get the Languages model in Models";
    }

    private void UpdateModelsButton()
    {
        var active = installation == null ? null : modelRows.FirstOrDefault(r => r.ProgressVisible == Visibility.Visible);
        ModelsGlyph.Text = ShowingModels ? "\uE72B" : "\uE896";
        ModelsLabel.Text = ShowingModels ? "Back" : active != null ? $"Models {active.Percent:0}%" : "Models";
        ModelsButton.ToolTip = ShowingModels ? returnToFolders ? "Back to folders" : "Back to search"
            : installation != null ? "View download progress" : "Manage optional model downloads";
    }

    private void ToggleModels(object sender, RoutedEventArgs e)
    {
        if (ShowingModels) Navigate(returnToFolders ? Manager : null);
        else OpenModels(null);
    }

    private void OpenNotice(object sender, RoutedEventArgs e)
    {
        var name = sender == TermsLink && !Program.TextOnly ? "OPTIONAL-MODELS.txt" : "THIRD-PARTY-NOTICES.txt";
        var path = Path.Combine(AppContext.BaseDirectory, name);
        try
        {
            if (!File.Exists(path)) { Warn($"Find {name} in the full ShayFind ZIP."); return; }
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(path) { UseShellExecute = true });
        }
        catch (Exception ex) when (ex is IOException or System.ComponentModel.Win32Exception or InvalidOperationException)
        {
            Warn($"Open {name} beside ShayFind.exe to read the notice.");
        }
    }

    private async void OpenModels(string? target)
    {
        if (Program.TextOnly) return;
        requestedModel = target;
        returnToFolders = ShowingFolders;
        Navigate(ModelPanel);
        if (modelRows.Length == 0) await ListPacks();
        else HighlightModel();
    }

    // The hidden layout check supplies synthetic rows and never runs model setup.
    private void ShowModelPreview(PackInfo[] packs)
    {
        Navigate(ModelPanel);
        SetPacks(packs);
    }

    private void HighlightModel()
    {
        foreach (var row in modelRows)
        {
            row.Highlight = row.Id == requestedModel;
            row.Update();
        }
        if (requestedModel == null) return;
        ModelList.UpdateLayout();
        var selected = modelRows.FirstOrDefault(r => r.Highlight);
        if (selected != null && ModelList.ItemContainerGenerator.ContainerFromItem(selected) is FrameworkElement rowElement)
            rowElement.BringIntoView();
    }

    private void SetPacks(PackInfo[] packs)
    {
        if (packs.Length != 4 || packs.Select(p => p.Id).Distinct().Count() != 4)
            throw new IOException("Could not read the complete list of models.");
        modelRows = packs.Select(p => new ModelRow(p)).ToArray();
        ModelList.ItemsSource = modelRows;
        ModelCount.Text = $"{modelRows.Count(row => row.Installed)} of {modelRows.Count(row => row.Supported)} installed";
        ModelNotice.Visibility = Visibility.Collapsed;
        HighlightModel();
    }

    private async void RetryModels(object sender, RoutedEventArgs e) => await ListPacks();

    private async Task ListPacks()
    {
        if (listingPacks || installation != null) return;
        listingPacks = true;
        ModelCount.Text = "Checking installed models…";
        ModelNotice.Visibility = Visibility.Collapsed;
        try
        {
            var packs = await PackManager.ListAsync();
            if (!closed) SetPacks(packs);
        }
        catch (IOException ex)
        {
            ModelCount.Text = "";
            ModelMessage.Text = ex.Message;
            ModelNotice.Visibility = Visibility.Visible;
        }
        finally { listingPacks = false; }
    }

    private void PackAction(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { DataContext: ModelRow row, IsEnabled: true }
            || !row.Enabled || row.Installed || !modelRows.Contains(row) || listingPacks || closed) return;
        if (installation != null)
        {
            if (row.ActionLabel != "Cancel") return;
            row.Enabled = false;
            row.Message = "Cancelling…";
            row.Update();
            installation.Cancel();
            return;
        }
        installTask = InstallPack(row);
    }

    private async Task InstallPack(ModelRow row)
    {
        using var cancel = new CancellationTokenSource();
        installation = cancel;
        requestedModel = row.Id;
        row.Failed = false;
        row.Message = "Preparing download…";
        row.Percent = 0;
        row.ProgressVisible = Visibility.Visible;
        row.ActionLabel = "Cancel";
        foreach (var other in modelRows) other.Enabled = other == row;
        HighlightModel();
        UpdateModelsButton();
        var progress = new Progress<PackProgress>(p =>
        {
            // Progress may already be queued when the user cancels or setup completes.
            if (closed || installation != cancel || cancel.IsCancellationRequested || row.Downloaded) return;
            row.Percent = p.Total > 0 ? NumberRange.Clamp(100d * p.Received / p.Total, 0, 100) : 0;
            row.Message = $"{p.Stage}  ·  {FormatBytes(p.Received)}  ·  {row.Percent:0}%";
            row.Update();
            if (!ShowingModels) UpdateModelsButton();
        });
        try
        {
            // A service refresh can fail after a successful download. Retry only the refresh.
            if (!row.Downloaded)
            {
                await PackManager.InstallAsync(row.Id, progress, cancel.Token);
                row.Downloaded = true;
            }
            if (closed) return;
            row.Enabled = false;
            row.ActionLabel = "Finishing…";
            row.Message = "Updating search…";
            row.Percent = 100;
            row.Update();
            if (client != null)
            {
                var reply = await client.Send("reload_packs");
                if (closed) return;
                statusGeneration++;
                Status(reply);
                if (ShowingSearch && Intro.Visibility == Visibility.Visible) RefreshResults();
            }
            var packs = await PackManager.ListAsync();
            if (!closed) SetPacks(packs);
        }
        catch (OperationCanceledException)
        {
            row.Message = "Download cancelled";
            row.ActionLabel = "Download";
        }
        catch (IOException ex)
        {
            row.Failed = true;
            row.Message = ex.Message;
            row.ActionLabel = "Retry";
        }
        finally
        {
            installation = null;
            row.ProgressVisible = Visibility.Collapsed;
            foreach (var item in modelRows)
            {
                item.Enabled = true;
                item.Update();
            }
            UpdateModelsButton();
        }
    }
}

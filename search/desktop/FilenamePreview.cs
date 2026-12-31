using System;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;

namespace ShayFind;

public partial class MainWindow
{
    // A small fixed pool keeps the full result templates, image bindings and
    // scrollbar intact between edits. Only visible preview text changes.
    private readonly ListBox previewList = new() { Visibility = Visibility.Hidden };
    private ListBox ActiveList => previewList.Visibility == Visibility.Visible ? previewList : Rows;

    private sealed class PreviewRow : ListBoxItem
    {
        private readonly TextBlock title = new()
        {
            FontSize = 15, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.NoWrap,
            ClipToBounds = true, Margin = new Thickness(7, 8, 7, 8)
        };

        public PreviewRow()
        {
            Visibility = Visibility.Collapsed;
            Content = title;
        }

        public void Update(Result? item)
        {
            if (item == null && Tag == null) return;
            Tag = item;
            title.Text = item?.Name ?? "";
            ToolTip = item?.Path;
            AutomationProperties.SetName(this, item?.Path ?? "");
            Visibility = ShowIf(item != null);
        }
    }

    private void PreparePreviews()
    {
        previewList.Margin = Rows.Margin;
        VirtualizingPanel.SetIsVirtualizing(previewList, false);
        previewList.MouseDoubleClick += DoubleClick;
        previewList.PreviewMouseLeftButtonDown += (_, _) => userSelected = true;
        AutomationProperties.SetName(previewList, "Filename matches");
        Grid.SetRow(previewList, Grid.GetRow(Rows));
        ((Grid)Rows.Parent).Children.Add(previewList);
        var style = (Style)FindResource(typeof(ListBoxItem));
        for (int i = 0; i < 5; i++) previewList.Items.Add(new PreviewRow { Style = style });
    }

    private void ShowPreviews(Result[] items)
    {
        for (int i = 0; i < previewList.Items.Count; i++)
            ((PreviewRow)previewList.Items[i]).Update(i < items.Length ? items[i] : null);
        previewList.SelectedIndex = 0;
        previewList.Visibility = Visibility.Visible;
        Rows.Opacity = 0;
        waitingForResults = false;
    }

    private void ClearPreviews(bool forget = false)
    {
        previewList.Visibility = Visibility.Hidden;
        if (forget)
            foreach (PreviewRow row in previewList.Items) row.Update(null);
    }
}

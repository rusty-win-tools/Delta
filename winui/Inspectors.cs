using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Foundation;
using Windows.Storage.Streams;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly StackPanel lineView = new() { Visibility = Visibility.Collapsed };
    private readonly TextBlock textInfo = Detail("");
    private readonly TextBlock lineRange = Detail("");
    private readonly ListView lines = new() { Height = 336 };
    private readonly TextBlock[] fullText = [Detail(""), Detail("")];
    private readonly TextBlock[] fullTitle = [Label(""), Label("")];
    private readonly ScrollViewer completeLines = new() { MaxHeight = 216, Visibility = Visibility.Collapsed };
    private readonly Border changeTools = new();
    private readonly Border pageTools = new();
    private readonly Button previousLines = new() { Content = "Previous lines" };
    private readonly Button nextLines = new() { Content = "Next lines" };
    private readonly Slider column = new() { Minimum = 1, Maximum = 2, Value = 1, StepFrequency = 1 };
    private readonly TextBlock columnLabel = Detail("Column 1");
    private readonly Border columnControl = new();
    private readonly DispatcherTimer columnDelay = new() { Interval = TimeSpan.FromMilliseconds(140) };
    private readonly StackPanel imageView = new() { Visibility = Visibility.Collapsed };
    private readonly TextBlock imageInfo = Detail("");
    private readonly Image leftImage = new(), rightImage = new(), overlayImage = new(), leftMask = new(), rightMask = new();
    private readonly ComboBox display = new() { Items = { "Side by side", "Overlay", "Changes only" }, SelectedIndex = 0 };
    private readonly CheckBox tint = new() { Content = "Highlight", IsChecked = true };
    private readonly Slider opacity = new() { Minimum = 0, Maximum = 100, Value = 50, Width = 140 };
    private readonly TextBlock opacityLabel = Detail("");
    private readonly Border opacityControl = new();
    private readonly Border regionTools = new();
    private readonly TextBlock zoomLabel = Detail("");
    private readonly Grid canvas = new() { Height = 344, ColumnSpacing = 6, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
    private readonly Canvas[] panes = [new(), new()];
    private readonly Border[] outlines = [new(), new()];
    private readonly TextBlock regionLabel = Detail("");
    private (Rect Bounds, int Pixels)[] regions = [];
    private int region;
    private double canvasWidth, canvasHeight, centerX, centerY, scale;
    private double? fixedScale;
    private Point? drag;
    private int[] changes = [];
    private int lineOffset, lineCount, changeIndex;

    private void ClearContent()
    {
        imageView.Visibility = lineView.Visibility = Visibility.Collapsed;
        columnDelay.Stop();
        regions = [];
        changes = [];
        canvasWidth = canvasHeight = 0;
        lines.Items.Clear();
        leftImage.Source = rightImage.Source = overlayImage.Source = leftMask.Source = rightMask.Source = null;
        completeLines.Visibility = Visibility.Collapsed;
        foreach (var text in fullText) text.Text = "";
        previewHint.Visibility = Visibility.Visible;
        previewHint.Text = "Choose View pair to inspect the selected versions.";
    }

    private FrameworkElement BuildLineViewer()
    {
        AutomationProperties.SetName(lines, "Aligned lines with underlined changes");
        AutomationProperties.SetName(column, "First visible column");
        var back = ActionButton("Previous change", () => JumpChange(-1));
        var forward = ActionButton("Next change", () => JumpChange(1));
        ToolTipService.SetToolTip(back, "Previous change (Shift+F7)");
        ToolTipService.SetToolTip(forward, "Next change (F7)");
        changeTools.Child = RustyUi.Toolbar(back, forward);
        previousLines.Click += async (_, _) => await GuardAsync(() => PageLines(-80));
        nextLines.Click += async (_, _) => await GuardAsync(() => PageLines(80));
        pageTools.Child = RustyUi.Toolbar(previousLines, nextLines, ActionButton("Read selected lines", ReadLines));
        columnControl.Child = PairGrid(column, columnLabel);
        Border FullLine(int i)
        {
            fullText[i].FontFamily = new FontFamily("Consolas");
            return RustyUi.Inset(new StackPanel { Spacing = 6, Children = { fullTitle[i], fullText[i] } });
        }
        completeLines.Content = RustyUi.Pair(FullLine(0), FullLine(1), 640);
        lines.SelectionChanged += (_, _) => completeLines.Visibility = Visibility.Collapsed;
        column.ValueChanged += (_, _) =>
        {
            columnLabel.Text = $"Column {column.Value:N0}";
            if (lineView.Visibility != Visibility.Visible) return;
            columnDelay.Stop();
            columnDelay.Start();
        };
        columnDelay.Tick += async (_, _) =>
        {
            if (deltaBusy) return;
            columnDelay.Stop();
            if (lineView.Visibility == Visibility.Visible && hostIndex == 1)
                await GuardAsync(() => DeltaTask("Moving both columns…", () => ReadPage(lineOffset, true)));
        };
        lineView.Children.Add(Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                PairGrid(textInfo, changeTools), columnControl, lines,
                RustyUi.Pair(lineRange, pageTools, 710, .75), completeLines
            }
        }));
        return lineView;
    }

    private async Task DisplayLines(JsonElement data)
    {
        lineCount = data.GetProperty("count").GetInt32();
        changes = data.GetProperty("changes").EnumerateArray().Select(n => n.GetInt32()).ToArray();
        changeIndex = changes.Length == 0 ? -1 : 0;
        textInfo.Text = $"{data.GetProperty("label").GetString()}  ·  {changes.Length:N0} changed blocks";
        if (data.GetProperty("warning").GetString() is string warning) textInfo.Text += "\n" + warning;
        column.Value = 1;
        column.Maximum = Math.Max(2, data.GetProperty("columns").GetInt32());
        columnControl.Visibility = ShowIf(column.Maximum > 20);
        changeTools.Visibility = ShowIf(changes.Length > 0);
        pageTools.Visibility = lines.Visibility = ShowIf(lineCount > 0);
        lineView.Visibility = Visibility.Visible;
        await ReadPage(changes.Length == 0 ? 0 : Math.Max(0, changes[0] - 3));
    }

    private Task PageLines(int step)
    {
        int offset = Math.Max(0, lineOffset + step);
        if (offset == lineOffset || offset >= lineCount) return Task.CompletedTask;
        changeIndex = Array.FindLastIndex(changes, n => n <= offset);
        return DeltaTask("Reading aligned lines…", () => ReadPage(offset));
    }

    private Task JumpChange(int step)
    {
        if (changes.Length == 0) { Notify("No visible changes in this preview."); return Task.CompletedTask; }
        changeIndex = changeIndex < 0 ? 0 : (changeIndex + step + changes.Length) % changes.Length;
        return DeltaTask("Finding the change…", () => ReadPage(Math.Max(0, changes[changeIndex] - 3)));
    }

    private Task JumpDifference(int step)
    {
        if (hostIndex != 1) return Task.CompletedTask;
        if (imageView.Visibility == Visibility.Visible) return JumpRegion(step);
        return lineView.Visibility == Visibility.Visible ? JumpChange(step) : Task.CompletedTask;
    }

    private static string CellText(JsonElement cell) => cell.ValueKind == JsonValueKind.Null ? "" : cell.GetProperty("text").GetString() ?? "";

    private static Border LineCell(JsonElement cell, bool changed, int side)
    {
        var missing = cell.ValueKind == JsonValueKind.Null;
        var value = CellText(cell);
        var number = missing ? "" : cell.GetProperty("number").GetInt32().ToString();
        var gutter = RustyUi.Cell((changed && !missing ? side == 0 ? "− " : "+ " : "") + number, numeric: true, muted: true);
        gutter.Width = 52;
        var line = new TextBlock { FontFamily = new FontFamily("Consolas"), TextTrimming = TextTrimming.CharacterEllipsis };
        if (changed && !missing)
        {
            int prefix = cell.GetProperty("before").GetInt32(), end = prefix + cell.GetProperty("span").GetInt32();
            line.Inlines.Add(new Run { Text = value[..prefix] });
            line.Inlines.Add(new Underline
            {
                Inlines = { new Run { Text = value[prefix..end], FontWeight = Microsoft.UI.Text.FontWeights.Bold } }
            });
            line.Inlines.Add(new Run { Text = value[end..] });
        }
        else line.Text = value;
        var body = new Grid { ColumnSpacing = 10 };
        body.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        body.ColumnDefinitions.Add(new ColumnDefinition());
        Grid.SetColumn(line, 1);
        body.Children.Add(gutter);
        body.Children.Add(line);
        return new Border
        {
            Padding = new Thickness(4, 3, 4, 3), Child = body,
            Background = changed && !missing ? new SolidColorBrush(side == 0 ? Microsoft.UI.Colors.OrangeRed : Microsoft.UI.Colors.SeaGreen) { Opacity = 0.15 } : null
        };
    }

    private async Task ReadPage(int offset, bool keepSelection = false)
    {
        var data = await CallAsync(new { op = "lines", offset, column = (int)column.Value - 1 });
        int selection = keepSelection ? lines.SelectedIndex : -1;
        lines.Items.Clear();
        lineOffset = offset;
        var selectedPair = Pairs[pair.SelectedIndex];
        foreach (var row in data.EnumerateArray())
        {
            var cells = row.GetProperty("cells");
            var changed = row.GetProperty("changed").GetBoolean();
            var content = RustyUi.Cells((LineCell(cells[0], changed, 0), 1), (LineCell(cells[1], changed, 1), 1));
            var item = new ListViewItem
            {
                Content = content, Style = StyleFor("ResultItem"), Padding = new(0), Margin = new(0), MinHeight = 26
            };
            AutomationProperties.SetName(item, $"{(changed ? "Changed" : "Same")}: {CellText(cells[0])} to {CellText(cells[1])}");
            var index = offset + lines.Items.Count;
            var menu = new MenuFlyout();
            if (cells[0].ValueKind != JsonValueKind.Null)
                menu.Items.Add(DeltaMenu($"Copy {Sides[selectedPair.A]} line", () => CopyLine(index, 0)));
            if (cells[1].ValueKind != JsonValueKind.Null)
                menu.Items.Add(DeltaMenu($"Copy {Sides[selectedPair.B]} line", () => CopyLine(index, 1)));
            item.ContextFlyout = menu;
            item.DoubleTapped += async (_, _) =>
            {
                lines.SelectedItem = item;
                await GuardAsync(ReadLines);
            };
            lines.Items.Add(item);
        }
        lineRange.Text = lineCount == 0 ? "Both previews are empty."
            : $"Rows {offset + 1:N0}–{offset + lines.Items.Count:N0} of {lineCount:N0}";
        previousLines.IsEnabled = offset > 0;
        nextLines.IsEnabled = offset + lines.Items.Count < lineCount;
        previousLines.Visibility = nextLines.Visibility = ShowIf(offset > 0 || offset + lines.Items.Count < lineCount);
        if (changeIndex >= 0 && changes[changeIndex] >= offset && changes[changeIndex] < offset + lines.Items.Count)
        {
            lineRange.Text += $"  ·  Change {changeIndex + 1:N0} of {changes.Length:N0}";
            if (selection < 0) selection = changes[changeIndex] - offset;
        }
        if (selection >= 0 && selection < lines.Items.Count) lines.SelectedIndex = selection;
        if (lines.Items.Count > 0) lines.ScrollIntoView(lines.Items[Math.Max(0, lines.SelectedIndex - 3)]);
    }

    private async Task CopyLine(int index, int side)
    {
        var row = await CallAsync(new { op = "fullLine", index });
        await CopyDeltaText(CellText(row.GetProperty("cells")[side]));
    }

    private Task ReadLines() => DeltaTask("Reading complete lines…", async () =>
    {
        if (lines.SelectedIndex < 0) { Notify("Select an aligned row first."); return; }
        var row = await CallAsync(new { op = "fullLine", index = lineOffset + lines.SelectedIndex });
        var cells = row.GetProperty("cells");
        var (a, b) = Pairs[pair.SelectedIndex];
        for (var i = 0; i < 2; i++)
        {
            var side = Sides[i == 0 ? a : b];
            fullTitle[i].Text = cells[i].ValueKind == JsonValueKind.Null ? $"{side} · No line"
                : $"{side} · Line {cells[i].GetProperty("number").GetInt32():N0}";
            fullText[i].Text = CellText(cells[i]);
        }
        completeLines.Visibility = Visibility.Visible;
        completeLines.ChangeView(null, 0, null);
        completeLines.StartBringIntoView();
    });

    private FrameworkElement BuildImageViewer()
    {
        AutomationProperties.SetName(display, "Image comparison mode");
        AutomationProperties.SetName(opacity, "Right image opacity");
        AutomationProperties.SetName(leftImage, "First version");
        AutomationProperties.SetName(rightImage, "Second version");
        AutomationProperties.SetName(leftMask, "Changed pixels");
        AutomationProperties.SetName(rightMask, "Changed pixels in the second version");
        AutomationProperties.SetName(overlayImage, "Second version overlay");
        canvas.ColumnDefinitions.Add(new ColumnDefinition());
        canvas.ColumnDefinitions.Add(new ColumnDefinition());
        panes[0].Children.Add(leftImage);
        panes[0].Children.Add(overlayImage);
        panes[0].Children.Add(leftMask);
        panes[1].Children.Add(rightImage);
        panes[1].Children.Add(rightMask);
        for (var i = 0; i < panes.Length; i++)
        {
            outlines[i].BorderThickness = new Thickness(2);
            outlines[i].BorderBrush = new SolidColorBrush(Microsoft.UI.Colors.Gold);
            panes[i].Children.Add(outlines[i]);
            Grid.SetColumn(panes[i], i);
            canvas.Children.Add(panes[i]);
        }
        ToolTipService.SetToolTip(canvas, "Drag to pan both versions. Double-click to fit.");
        canvas.PointerPressed += (_, args) =>
        {
            var pointer = args.GetCurrentPoint(canvas);
            if (!pointer.Properties.IsLeftButtonPressed) return;
            if (canvas.CapturePointer(args.Pointer)) drag = pointer.Position;
        };
        canvas.PointerMoved += (_, args) =>
        {
            if (drag is not Point previous || scale <= 0) return;
            var point = args.GetCurrentPoint(canvas).Position;
            centerX -= (point.X - previous.X) / scale;
            centerY -= (point.Y - previous.Y) / scale;
            drag = point;
            RedrawImages();
            args.Handled = true;
        };
        canvas.PointerReleased += (_, args) => { drag = null; canvas.ReleasePointerCapture(args.Pointer); };
        canvas.PointerCaptureLost += (_, _) => drag = null;
        canvas.DoubleTapped += (_, args) => { args.Handled = true; FitImages(); };
        canvas.SizeChanged += (_, _) => RedrawImages();
        display.SelectionChanged += (_, _) => RedrawImages();
        tint.Checked += (_, _) => RedrawImages();
        tint.Unchecked += (_, _) => RedrawImages();
        opacity.ValueChanged += (_, _) => RedrawImages();
        Button Zoom(string name, double factor) => ActionButton(name, () =>
        {
            if (factor == 0) FitImages();
            else
            {
                fixedScale = factor == 1 ? 1 : Math.Clamp(scale * factor, 0.001, 128);
                RedrawImages();
            }
            return Task.CompletedTask;
        });
        opacityControl.Child = RustyUi.Toolbar(opacity, opacityLabel);
        regionTools.Child = RustyUi.Toolbar(ActionButton("Previous region", () => JumpRegion(-1)),
            ActionButton("Next region", () => JumpRegion(1)));
        imageView.Children.Add(Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                imageInfo, RustyUi.Toolbar(display, tint, opacityControl), canvas,
                RustyUi.Toolbar(Zoom("Fit", 0), Zoom("1:1", 1), Zoom("Zoom out", 0.5), Zoom("Zoom in", 2), zoomLabel),
                PairGrid(regionLabel, regionTools)
            }
        }));
        return imageView;
    }

    private void FitImages()
    {
        fixedScale = null;
        centerX = canvasWidth / 2;
        centerY = canvasHeight / 2;
        RedrawImages();
    }

    private Task JumpRegion(int step)
    {
        if (regions.Length == 0) { Notify("No changed pixels."); return Task.CompletedTask; }
        region = (region + regions.Length + step) % regions.Length;
        Rect bounds = regions[region].Bounds;
        centerX = bounds.X + bounds.Width / 2;
        centerY = bounds.Y + bounds.Height / 2;
        RedrawImages();
        return Task.CompletedTask;
    }

    private void RedrawImages()
    {
        bool split = display.SelectedIndex == 0, mask = display.SelectedIndex == 2;
        canvas.ColumnDefinitions[1].Width = split ? new GridLength(1, GridUnitType.Star) : new GridLength(0);
        panes[1].Visibility = ShowIf(split);
        leftImage.Visibility = ShowIf(!mask);
        overlayImage.Visibility = ShowIf(!split && !mask);
        overlayImage.Opacity = opacity.Value / 100;
        leftMask.Visibility = rightMask.Visibility = ShowIf(mask || tint.IsChecked == true);
        leftMask.Opacity = mask ? 1 : 0.62;
        rightMask.Opacity = 0.62;
        tint.Visibility = ShowIf(!mask);
        opacityControl.Visibility = ShowIf(!split && !mask);
        opacityLabel.Text = $"Opacity {opacity.Value:N0}%";
        if (canvasWidth <= 0 || canvasHeight <= 0 || canvas.ActualWidth <= 32) return;
        double width = (canvas.ActualWidth - canvas.ColumnSpacing) / (split ? 2 : 1);
        double height = canvas.Height;
        scale = fixedScale ?? Math.Clamp(Math.Min((width - 16) / canvasWidth, (height - 16) / canvasHeight), 0.001, 32);
        zoomLabel.Text = $"Zoom {scale:P0}";
        double halfW = Math.Min(canvasWidth / 2, width / (2 * scale));
        double halfH = Math.Min(canvasHeight / 2, height / (2 * scale));
        centerX = Math.Clamp(centerX, halfW, canvasWidth - halfW);
        centerY = Math.Clamp(centerY, halfH, canvasHeight - halfH);
        double x = width / 2 - centerX * scale, y = height / 2 - centerY * scale;
        foreach (var pane in panes)
        {
            pane.Clip = new RectangleGeometry { Rect = new Rect(0, 0, width, height) };
            foreach (var image in pane.Children.OfType<Image>())
            {
                image.Stretch = Stretch.Fill;
                image.Width = canvasWidth * scale;
                image.Height = canvasHeight * scale;
                Canvas.SetLeft(image, x);
                Canvas.SetTop(image, y);
            }
        }
        foreach (var outline in outlines) outline.Visibility = ShowIf(regions.Length > 0 && (mask || tint.IsChecked == true));
        regionTools.Visibility = ShowIf(regions.Length > 0);
        if (regions.Length == 0) { regionLabel.Text = "No visible pixel differences."; return; }
        var (bounds, pixels) = regions[region];
        regionLabel.Text = $"Region {region + 1:N0} of {regions.Length:N0}   ·   {pixels:N0} pixels   ·   X {bounds.X:N0}, Y {bounds.Y:N0}";
        foreach (var outline in outlines)
        {
            Canvas.SetLeft(outline, x + bounds.X * scale - 3);
            Canvas.SetTop(outline, y + bounds.Y * scale - 3);
            outline.Width = bounds.Width * scale + 6;
            outline.Height = bounds.Height * scale + 6;
        }
    }

    private static async Task<BitmapImage> Bitmap(JsonElement data)
    {
        using var stream = new InMemoryRandomAccessStream();
        using (var writer = new DataWriter(stream))
        {
            writer.WriteBytes(data.GetBytesFromBase64());
            await writer.StoreAsync();
            writer.DetachStream();
        }
        stream.Seek(0);
        var bitmap = new BitmapImage();
        await bitmap.SetSourceAsync(stream);
        return bitmap;
    }

    private async Task DisplayImages(JsonElement data)
    {
        var sizes = data.GetProperty("sizes");
        string Dimensions(int i) => $"{sizes[i][0].GetInt32()} × {sizes[i][1].GetInt32()}";
        var changed = data.GetProperty("changed").GetInt32();
        var total = data.GetProperty("compared").GetInt32();
        imageInfo.Text = $"{changed:N0} changed pixels  ·  {(double)changed / total:P3}  ·  {Dimensions(0)} → {Dimensions(1)}";
        if (data.GetProperty("scale").GetInt32() > 1) imageInfo.Text += "\nReduced display. Counts use the full canvas.";
        leftImage.Source = await Bitmap(data.GetProperty("left"));
        rightImage.Source = overlayImage.Source = await Bitmap(data.GetProperty("right"));
        leftMask.Source = rightMask.Source = await Bitmap(data.GetProperty("mask"));
        canvasWidth = data.GetProperty("width").GetInt32();
        canvasHeight = data.GetProperty("height").GetInt32();
        regions = data.GetProperty("regions").EnumerateArray().Select(item =>
        {
            int x = item.GetProperty("x").GetInt32(), y = item.GetProperty("y").GetInt32();
            return (new Rect(x, y, item.GetProperty("right").GetInt32() - x, item.GetProperty("bottom").GetInt32() - y),
                item.GetProperty("pixels").GetInt32());
        }).ToArray();
        region = 0;
        imageView.Visibility = Visibility.Visible;
        FitImages();
    }
}

using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private static readonly string[] Sides = ["Left", "Right", "Third"];
    private static readonly (int A, int B)[] Pairs = [(0, 1), (0, 2), (1, 2)];
    private static readonly string[] Filters =
    [
        "All paths", "To review", "Differences", "Conflicts", "Missing copies", "Unknown", "Same",
        "Left only", "Right only", "Third only", "Left ≠ Right", "Left ≠ Third", "Right ≠ Third"
    ];
    private readonly List<(ScrollViewer Body, StackPanel Status, TextBlock Message, ProgressBar Bar, Button Cancel)> deltaPages = [];
    private readonly TextBox[] locations = Sides.Select(side => new TextBox { PlaceholderText = $"{side} file or folder" }).ToArray();
    private readonly CheckBox third = new() { Content = "Third location" };
    private readonly StackPanel results = new() { Spacing = 10, Visibility = Visibility.Collapsed };
    private readonly TextBlock totals = Detail("");
    private readonly TextBlock pageRange = Detail("");
    private readonly TextBox search = new() { PlaceholderText = "Search relative paths" };
    private readonly DispatcherTimer searchDelay = new() { Interval = TimeSpan.FromMilliseconds(200) };
    private readonly ComboBox filter = new();
    private readonly ListView paths = new() { Height = 256 };
    private readonly TextBlock selectedName = Detail("");
    private readonly StackPanel inspect = new() { Spacing = 12, Visibility = Visibility.Collapsed };
    private readonly TextBlock inspectEmpty = Detail("Compare locations and select a result to inspect.");
    private readonly TextBlock inspectTitle = Detail("");
    private readonly TextBlock metadata = Detail("");
    private readonly TextBlock[] sideHeaders = [Label(""), Label("")];
    private readonly ComboBox pair = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBlock previewHint = Detail("");
    private readonly TextBlock warnings = Detail("");
    private readonly StackPanel versionActions = new() { Spacing = 6 };
    private readonly StackPanel fileNavigation = Toolbar();
    private JsonElement[] visiblePaths = [];
    private JsonElement current;
    private ulong comparison;
    private string noMatches = "";
    private int firstPath, matches, activeFilter, lastLocation, reviewedCount, pathRequest;
    private string activeQuery = "";
    private bool deltaBusy;

    private static TextBlock Detail(string value) => new()
    {
        Text = value, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true, VerticalAlignment = VerticalAlignment.Center
    };

    private static StackPanel Toolbar(params FrameworkElement[] tools)
    {
        var bar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var item in tools) bar.Children.Add(item);
        return bar;
    }

    private static Grid PairGrid(FrameworkElement left, FrameworkElement right, bool equal = false)
    {
        var grid = new Grid { ColumnSpacing = 10 };
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = equal ? new GridLength(1, GridUnitType.Star) : GridLength.Auto });
        Grid.SetColumn(right, 1);
        grid.Children.Add(left);
        grid.Children.Add(right);
        return grid;
    }

    private Grid DeltaPage(params FrameworkElement[] content)
    {
        var body = new StackPanel { Spacing = 12 };
        foreach (var item in content) body.Children.Add(item);
        var scroll = new ScrollViewer { Content = body, HorizontalScrollMode = ScrollMode.Disabled };
        var message = Caption("");
        message.VerticalAlignment = VerticalAlignment.Center;
        var progress = new ProgressBar();
        var cancel = ActionButton("Cancel", CancelComparison);
        var status = new StackPanel
        {
            Spacing = 6, Visibility = Visibility.Collapsed, Children = { PairGrid(message, cancel), progress }
        };
        deltaPages.Add((scroll, status, message, progress, cancel));
        var page = new Grid { RowSpacing = 10 };
        page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        page.RowDefinitions.Add(new RowDefinition());
        Grid.SetRow(scroll, 1);
        page.Children.Add(status);
        page.Children.Add(scroll);
        return page;
    }

    private async Task DeltaTask(string title, Func<Task> work)
    {
        if (deltaBusy) return;
        pathRequest++;
        searchDelay.Stop();
        deltaBusy = true;
        try
        {
            foreach (var page in deltaPages)
            {
                page.Body.IsEnabled = false;
                page.Status.Visibility = Visibility.Visible;
                page.Bar.IsIndeterminate = true;
                page.Message.Text = title;
                page.Cancel.Visibility = Visibility.Collapsed;
            }
            await work();
        }
        finally
        {
            deltaBusy = false;
            foreach (var page in deltaPages)
            {
                page.Body.IsEnabled = true;
                page.Status.Visibility = Visibility.Collapsed;
                page.Bar.IsIndeterminate = false;
            }
        }
    }

    private async Task<JsonElement> DeltaJob(object command)
    {
        await CallAsync(command);
        foreach (var page in deltaPages) page.Cancel.Visibility = Visibility.Visible;
        try
        {
            while (true)
            {
                var reply = await CallAsync(new { op = "status" });
                if (!reply.GetProperty("running").GetBoolean()) return reply;
                string? label = reply.GetProperty("label").GetString();
                if (!string.IsNullOrEmpty(label))
                    foreach (var page in deltaPages) page.Message.Text = label;
                await Task.Delay(150);
            }
        }
        finally
        {
            foreach (var page in deltaPages) page.Cancel.Visibility = Visibility.Collapsed;
        }
    }

    private void ClearResults()
    {
        pathRequest++;
        searchDelay.Stop();
        comparison = 0;
        reviewedCount = 0;
        paths.Items.Clear();
        visiblePaths = [];
        current = default;
        results.Visibility = inspect.Visibility = Visibility.Collapsed;
        inspectEmpty.Visibility = Visibility.Visible;
        ClearContent();
    }

    private Grid Location(int index)
    {
        var box = locations[index];
        var side = Sides[index];
        AutomationProperties.SetName(box, $"{side} path");
        box.TextChanged += (_, _) => ClearResults();
        box.GotFocus += (_, _) => lastLocation = index;
        var file = ActionButton("File", () => PickLocation(index, false));
        var folder = ActionButton("Folder", () => PickLocation(index, true));
        AutomationProperties.SetName(file, $"Choose {side} file");
        AutomationProperties.SetName(folder, $"Choose {side} folder");
        var label = Label(side);
        label.Width = 52;
        return Row(label, box, Toolbar(file, folder));
    }

    private void BuildPages()
    {
        ReceivePathsAsync = inputs => deltaBusy
            ? throw new InvalidOperationException("Wait for the current task to finish before replacing locations.") : ReviewLocations(inputs);
        CanClosePreviewAsync = async () =>
        {
            if (deltaBusy) { Notify("Cancel the comparison or wait for it to finish before closing."); return false; }
            return reviewedCount == 0 || await ConfirmAsync("Close comparison?", "Review marks are kept only for this comparison.", "Close");
        };
        DeltaCommands();
        foreach (var option in Filters) filter.Items.Add(new ComboBoxItem { Content = option });
        filter.SelectedIndex = 0;
        AutomationProperties.SetName(filter, "Result filter");
        AutomationProperties.SetName(paths, "Compared paths");
        AutomationProperties.SetName(search, "Search within filter");
        AutomationProperties.SetName(pair, "Versions to inspect");
        var optional = Location(2);
        optional.Visibility = Visibility.Collapsed;
        third.Checked += (_, _) => { optional.Visibility = Visibility.Visible; ClearResults(); };
        third.Unchecked += (_, _) => { optional.Visibility = Visibility.Collapsed; ClearResults(); };
        var choices = Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                Heading("Locations"), Location(0), Location(1), optional,
                PairGrid(third, Toolbar(ActionButton("Swap", SwapLocations), ActionButton("Clear paths", ClearLocations), ActionButton("Compare", Compare, true))),
                Detail("Drop up to three local files or folders, or enter a trusted share. Compare (F5) reads hidden files too. Nothing is synchronized or written.")
            }
        });
        search.KeyDown += async (_, e) =>
        {
            if (e.Key == Windows.System.VirtualKey.Enter) { e.Handled = true; await GuardAsync(Search); }
        };
        search.TextChanged += (_, _) =>
        {
            if (deltaBusy || comparison == 0) return;
            pathRequest++;
            searchDelay.Stop();
            searchDelay.Start();
        };
        searchDelay.Tick += async (_, _) =>
        {
            searchDelay.Stop();
            if (!deltaBusy && hostIndex == 0 && comparison != 0)
                await GuardAsync(() => LoadPaths(0, filter.SelectedIndex, search.Text, true));
        };
        paths.SelectionChanged += (_, _) => SelectPath();
        paths.IsItemClickEnabled = true;
        paths.ItemClick += async (_, args) =>
        {
            if (deltaBusy) return;
            paths.SelectedItem = args.ClickedItem;
            await GuardAsync(InspectCurrent);
        };
        filter.SelectionChanged += async (_, _) =>
        {
            if (!deltaBusy && comparison != 0 && filter.SelectedIndex >= 0) await GuardAsync(Search);
        };
        var find = Row(filter, search, ActionButton("Filter", Search));
        var shortcuts = Toolbar(ActionButton("To review", () => QuickFilter(1)),
            ActionButton("Conflicts", () => QuickFilter(3)), ActionButton("Unknown", () => QuickFilter(5)));
        var pages = Toolbar(ActionButton("Previous", () => TurnPage(-100)), ActionButton("Next", () => TurnPage(100)));
        var actions = Toolbar(ActionButton("Inspect", InspectCurrent, true), ActionButton("Show children", ChildrenOfSelection),
            ActionButton("Toggle reviewed", MarkReviewed), ActionButton("Clear filter", ResetFilter));
        results.Children.Add(Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                PairGrid(totals, shortcuts), warnings, find, PairGrid(pageRange, pages), paths, selectedName, actions
            }
        }));
        AddPage("Compare", "\uE8B7", DeltaPage(choices, results));

        pair.SelectionChanged += async (_, _) =>
        {
            ClearContent();
            if (!deltaBusy && hostIndex == 1 && pair.SelectedIndex >= 0) await GuardAsync(InspectCurrent);
        };
        fileNavigation.Children.Add(ActionButton("Previous changed file", () => AdjacentFile(true)));
        fileNavigation.Children.Add(ActionButton("Next changed file", () => AdjacentFile(false)));
        fileNavigation.Children.Add(ActionButton("Show children", ChildrenOfSelection));
        inspect.Children.Add(Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                inspectTitle, Row(ActionButton("Results", () => { GoTo(0); return Task.CompletedTask; }), pair,
                    ActionButton("View pair", InspectCurrent, true)), fileNavigation, previewHint,
                PairGrid(sideHeaders[0], sideHeaders[1], true)
            }
        }));
        inspect.Children.Add(BuildLineViewer());
        inspect.Children.Add(BuildImageViewer());
        inspect.Children.Add(Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                PairGrid(Heading("File details"), ActionButton("Toggle reviewed", MarkReviewed)),
                metadata, versionActions, Detail("Status compares complete file bytes. Encoding and metadata can differ even when previews look identical.")
            }
        }));
        AddPage("Inspect", "\uE8A1", DeltaPage(inspectEmpty, inspect));
        AddPage("Guide", "\uE82D", ComparisonGuide());
    }

    partial void OnPreviewClosed()
    {
        columnDelay.Stop();
        searchDelay.Stop();
    }

    private Grid ComparisonGuide()
    {
        static Border Section(string title, string description) =>
            Card(new StackPanel { Spacing = 6, Children = { Heading(title), Detail(description) } });
        return DeltaPage(
            Section("Compare without changing files", "Use two or three files, or two or three folders. Ctrl+O and Ctrl+Shift+O pick left and right files. Ctrl+Enter or F5 compares the chosen locations. Compare reads each file in full; it never synchronizes or chooses a winner."),
            Section("Review differences", "Conflicts mean readable copies disagree in bytes or type, even if two agree. Unknown means a copy could not be checked, not that it is absent. Inspect every pair and use To review to find unmarked paths. Editing the paths or rescanning clears your marks."),
            Section("Folders and shares", "Names match exactly, including case. Folder rows report whether each folder exists, not whether all its children match. Choose Show children to filter to that subtree. Windows may authenticate to network shares; only compare trusted locations. Make online-only files available locally first."),
            Section("Inspect text and documents", "The panes scroll together. Shading marks changed lines; underlining identifies the edited text. Use the column slider on long lines. Right-click a line, result or pane title for copy actions. DOCX, DOCM and ODT show body text only, not formatting or embedded objects. Binary and oversized inputs show up to 64 KiB in hex."),
            Section("Inspect images", "Highlight tints changed pixels. Overlay mixes the right version over the left; Changes only isolates the mask. Drag to pan and double-click to fit. The outline follows the current change region. Counts use full resolution even when the display image is reduced."),
            Section("Navigation", "Ctrl+F  Filter paths     F7 / Shift+F7  Next or previous block or region\nAlt+Right / Alt+Left  Next or previous changed file in this filter\nEsc  Back to results     Ctrl+B  Toggle the sidebar     Ctrl+Alt+J  Worksets"));
    }

    private Task Compare() => DeltaTask("Comparing file contents…", async () =>
    {
        var roots = locations.Take(third.IsChecked == true ? 3 : 2).Select(box => box.Text).ToArray();
        bool shares = roots.Any(IsShare);
        if (!await DiscardMarks()) return;
        if (shares && !await ConfirmAsync("Read trusted shares?", "Windows may authenticate to these locations. Compare only shares you trust.\n\n"
            + string.Join("\n", roots), "Compare")) return;
        var report = await DeltaJob(new { op = "compare", paths = roots, shares });
        ClearResults();
        comparison = report.GetProperty("id").GetUInt64();
        GoTo(0);
        fileNavigation.Visibility = ShowIf(report.GetProperty("folder").GetBoolean());
        foreach (var index in new[] { 9, 11, 12 }) ((ComboBoxItem)filter.Items[index]).IsEnabled = roots.Length == 3;
        totals.Text = $"{report.GetProperty("count").GetInt32():N0} paths  ·  {report.GetProperty("differences").GetInt32():N0} differences  ·  "
            + $"{report.GetProperty("conflicts").GetInt32():N0} conflicts  ·  {report.GetProperty("unknown").GetInt32():N0} unknown";
        warnings.Text = string.Join("\n", report.GetProperty("issues").EnumerateArray().Select(s => s.GetString()));
        warnings.Visibility = ShowIf(warnings.Text.Length > 0);
        noMatches = report.GetProperty("count").GetInt32() > 0 ? "No matching paths. Try All paths or clear the search."
            : warnings.Text.Length > 0 ? "No readable entries. Check the locations and press F5."
            : "The compared folders are empty. Press F5 after adding files.";
        filter.SelectedIndex = report.GetProperty("differences").GetInt32() > 0 && report.GetProperty("unknown").GetInt32() == 0 ? 2 : 0;
        search.Text = "";
        await LoadPaths(0, filter.SelectedIndex, "");
        results.Visibility = Visibility.Visible;
        if (!report.GetProperty("folder").GetBoolean() && roots.Length == 2) await ShowPair();
    });

    private Task Search() => DeltaTask("Filtering paths…", () => LoadPaths(0, filter.SelectedIndex, search.Text));

    private Task TurnPage(int step)
    {
        int offset = firstPath + step;
        return offset < 0 || offset >= matches ? Task.CompletedTask
            : DeltaTask("Loading paths…", () => LoadPaths(offset, activeFilter, activeQuery));
    }

    private async Task LoadPaths(int offset, int mode, string query, bool typing = false)
    {
        int request = ++pathRequest;
        var reply = await CallAsync(new { op = "rows", id = comparison, filter = mode, query, offset });
        if (request != pathRequest || hostClosing || (typing && hostIndex != 0)) return;
        matches = reply.GetProperty("total").GetInt32();
        if (offset > 0 && offset >= matches) { await LoadPaths(offset - 100, mode, query); return; }
        firstPath = offset;
        activeFilter = mode;
        activeQuery = query;
        paths.Items.Clear();
        visiblePaths = reply.GetProperty("rows").EnumerateArray().ToArray();
        reviewedCount = reply.GetProperty("reviewed").GetInt32();
        foreach (var row in visiblePaths)
        {
            var name = row.GetProperty("name").GetString() ?? "";
            var state = row.GetProperty("status").GetString() ?? "";
            if (row.GetProperty("reviewed").GetBoolean()) state += "  ✓";
            var label = new TextBlock { Text = name, TextTrimming = TextTrimming.CharacterEllipsis };
            var details = row.GetProperty("details").EnumerateArray().Select((detail, index) =>
                $"{Sides[index]}: {detail.GetString()}").ToArray();
            var shortDetails = Caption(string.Join("  ·  ", details.Select(detail => detail.Length > 35 ? detail[..35] + "…" : detail)));
            shortDetails.TextTrimming = TextTrimming.CharacterEllipsis;
            shortDetails.TextWrapping = TextWrapping.NoWrap;
            var icon = new FontIcon { Glyph = row.GetProperty("folder").GetBoolean() ? "\uE8B7" : "\uE8A5", FontSize = 16 };
            var item = new ListViewItem
            {
                HorizontalContentAlignment = HorizontalAlignment.Stretch, Content = Row(icon, new StackPanel { Children = { label, shortDetails } }, Caption(state))
            };
            var menu = new MenuFlyout();
            menu.Items.Add(DeltaMenu("Inspect versions", () => { paths.SelectedItem = item; return InspectCurrent(); }));
            menu.Items.Add(DeltaMenu(row.GetProperty("reviewed").GetBoolean() ? "Remove review mark" : "Mark reviewed",
                () => { paths.SelectedItem = item; return MarkReviewed(); }));
            if (row.GetProperty("folder").GetBoolean())
                menu.Items.Add(DeltaMenu("Show children", () => { paths.SelectedItem = item; return ChildrenOfSelection(); }));
            for (var side = 0; side < details.Length; side++) CopyOptions(menu, row, side);
            item.ContextFlyout = menu;
            ToolTipService.SetToolTip(item, name + "\n" + string.Join("\n", details));
            AutomationProperties.SetName(item, $"{name}, {state}");
            paths.Items.Add(item);
        }
        pageRange.Text = matches == 0 ? noMatches
            : $"{offset + 1:N0}–{offset + visiblePaths.Length:N0} of {matches:N0}  ·  {reviewedCount:N0} reviewed";
        if (visiblePaths.Length > 0) paths.SelectedIndex = 0;
        else SelectPath();
    }

    private void SelectPath()
    {
        ClearContent();
        if (paths.SelectedIndex < 0)
        {
            current = default;
            selectedName.Text = "";
            inspect.Visibility = Visibility.Collapsed;
            inspectEmpty.Visibility = Visibility.Visible;
            return;
        }
        current = visiblePaths[paths.SelectedIndex];
        var name = current.GetProperty("name").GetString();
        var status = current.GetProperty("status").GetString();
        var versions = current.GetProperty("details").EnumerateArray().Select(s => s.GetString() ?? "").ToArray();
        selectedName.Text = string.Join("   ·   ", versions.Select((detail, i) =>
            $"{Sides[i]}: {(detail.Length > 44 ? detail[..44] + "…" : detail)}"));
        inspectTitle.Text = $"{name}  ·  {status}" + (current.GetProperty("reviewed").GetBoolean() ? "  ·  Reviewed" : "");
        metadata.Text = string.Join("\n\n", versions.Select((detail, i) =>
            $"{Sides[i]}  ·  {current.GetProperty("paths")[i].GetString()}\n{detail}"));
        versionActions.Children.Clear();
        for (int side = 0; side < versions.Length; side++)
        {
            var menu = new MenuFlyout();
            CopyOptions(menu, current, side);
            var button = new DropDownButton { Content = $"{Sides[side]} · Copy", Flyout = menu };
            var context = new MenuFlyout();
            CopyOptions(context, current, side);
            button.ContextFlyout = context;
            versionActions.Children.Add(button);
        }
        pair.ItemsSource = current.GetProperty("pairs").EnumerateArray().Select((s, i) =>
            $"{Sides[Pairs[i].A]} ↔ {Sides[Pairs[i].B]}  ·  {s.GetString()}").ToArray();
        pair.SelectedIndex = current.GetProperty("best").GetInt32();
        RefreshSideHeaders();
        inspectEmpty.Visibility = Visibility.Collapsed;
        inspect.Visibility = Visibility.Visible;
    }

    private bool HasRow()
    {
        if (current.ValueKind == JsonValueKind.Object) return true;
        Notify("Select a path first.");
        return false;
    }

    private Task ChildrenOfSelection()
    {
        if (!HasRow()) return Task.CompletedTask;
        if (!current.GetProperty("folder").GetBoolean()) { Notify("Choose a folder to show its children."); return Task.CompletedTask; }
        return ResetFilter(current.GetProperty("name").GetString() + "\\");
    }

    private Task MarkReviewed() => DeltaTask("Updating review marks…", async () =>
    {
        if (!HasRow()) return;
        var selected = paths.SelectedIndex;
        bool marked = (await CallAsync(new { op = "mark", id = comparison, index = current.GetProperty("index").GetInt32() })).GetBoolean();
        await LoadPaths(firstPath, activeFilter, activeQuery);
        paths.SelectedIndex = Math.Min(selected, paths.Items.Count - 1);
        GoTo(0);
        Notify(marked ? "Marked reviewed until the next comparison." : "Review mark removed.");
    });

    private Task InspectCurrent() => DeltaTask("Reading the selected versions…", ShowPair);

    private void RefreshSideHeaders()
    {
        if (pair.SelectedIndex < 0 || current.ValueKind != JsonValueKind.Object) return;
        var (a, b) = Pairs[pair.SelectedIndex];
        for (int i = 0; i < sideHeaders.Length; i++)
        {
            int side = i == 0 ? a : b;
            var header = sideHeaders[i];
            string path = current.GetProperty("paths")[side].GetString() ?? "";
            header.Text = $"{Sides[side]}  ·  {Path.GetFileName(path)}";
            ToolTipService.SetToolTip(header, $"{path}\n{current.GetProperty("details")[side].GetString()}");
            var menu = new MenuFlyout();
            CopyOptions(menu, current, side);
            header.ContextFlyout = menu;
        }
    }

    private async Task ShowPair()
    {
        if (!HasRow() || pair.SelectedIndex < 0) return;
        ClearContent();
        RefreshSideHeaders();
        GoTo(1);
        deltaPages[1].Body.ChangeView(null, 0, null);
        var version = pair.SelectedIndex;
        var status = current.GetProperty("pairs")[version].GetString();
        if (status is "Unknown" or "Type conflict")
        {
            previewHint.Text = "This pair cannot be compared as files. Check the location details below or choose a different pair.";
            return;
        }
        var (a, b) = Pairs[version];
        if (new[] { a, b }.All(i => current.GetProperty("details")[i].GetString() is "Folder" or "Absent"))
        {
            previewHint.Text = "No file contents in this pair. For folders, use Show children on Compare to inspect individual entries.";
            return;
        }
        var data = await DeltaJob(new { op = "inspect", id = comparison, index = current.GetProperty("index").GetInt32(), pair = version });
        previewHint.Text = $"{Sides[a]} → {Sides[b]}";
        if (data.GetProperty("kind").GetString() == "image") await DisplayImages(data);
        else await DisplayLines(data);
    }
}

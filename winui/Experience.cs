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
    private readonly TextBox[] locations = Sides.Select(side => new TextBox { Header = side, PlaceholderText = "File or folder path" }).ToArray();
    private readonly CheckBox third = new() { Content = "Third location" };
    private readonly StackPanel results = new() { Spacing = 10, Visibility = Visibility.Collapsed };
    private readonly Border comparePrompt = new();
    private readonly Border totals = new();
    private readonly Border pathHeader = new();
    private readonly Border emptyResults = new();
    private readonly StackPanel resultTools = new() { Spacing = 8 };
    private readonly Button previousPaths = new() { Content = "Previous" };
    private readonly Button nextPaths = new() { Content = "Next" };
    private readonly TextBlock pageRange = Detail("");
    private readonly TextBox search = new() { PlaceholderText = "Search relative paths" };
    private readonly DispatcherTimer searchDelay = new() { Interval = TimeSpan.FromMilliseconds(200) };
    private readonly ComboBox filter = new();
    private readonly ListView paths = new() { MaxHeight = 320 };
    private readonly TextBlock selectedName = Detail("");
    private readonly StackPanel inspect = new() { Spacing = 12, Visibility = Visibility.Collapsed };
    private readonly StackPanel inspectEmpty = new() { Spacing = 10 };
    private readonly TextBlock inspectTitle = Detail("");
    private readonly TextBlock[] sideHeaders = [Label(""), Label("")];
    private readonly ComboBox pair = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBlock previewHint = Detail("");
    private readonly TextBlock warnings = Detail("");
    private readonly Border versionActions = new();
    private readonly Panel fileNavigation = RustyUi.Toolbar();
    private Button? showChildren, inspectChildren, markPath, markPair;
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

    private static TextBlock Note(string text)
    {
        var note = Caption(text);
        note.TextWrapping = TextWrapping.Wrap;
        note.TextTrimming = TextTrimming.None;
        return note;
    }

    private static Grid PairGrid(FrameworkElement left, FrameworkElement right)
    {
        var grid = new Grid { ColumnSpacing = 10 };
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        Grid.SetColumn(right, 1);
        grid.Children.Add(left);
        grid.Children.Add(right);
        return grid;
    }

    private Grid DeltaPage(params FrameworkElement[] content)
    {
        var body = new StackPanel { Spacing = 12, Padding = new(0, 0, 6, 4) };
        foreach (var item in content) body.Children.Add(item);
        var scroll = new ScrollViewer { Content = body, HorizontalScrollMode = ScrollMode.Disabled };
        int index = deltaPages.Count;
        scroll.SizeChanged += (_, args) =>
        {
            var height = args.NewSize.Height;
            if (index == 0) paths.MaxHeight = Math.Clamp(height - 395, 200, 800);
            if (index == 1)
            {
                lines.Height = Math.Clamp(height - 340, 208, 850);
                canvas.Height = Math.Clamp(height - 325, 220, 870);
            }
        };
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
        comparePrompt.Visibility = Visibility.Visible;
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
        var tools = RustyUi.Toolbar(file, folder);
        tools.VerticalAlignment = VerticalAlignment.Bottom;
        return PairGrid(box, tools);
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
        var compare = ActionButton("Compare", Compare, true);
        ToolTipService.SetToolTip(compare, "Compare (F5 or Ctrl+Enter)");
        comparePrompt.Child = RustyUi.Empty("\uE8B7", "Compare files or folder trees",
            "Drop two or three local files or folders, or enter a trusted share. Hidden files are read too. Nothing is written or synchronized.");
        var choices = Card(new StackPanel
        {
            Spacing = 10,
            Children =
            {
                RustyUi.Pair(Location(0), Location(1), 675), optional,
                RustyUi.Toolbar(compare, ActionButton("Swap", SwapLocations), ActionButton("Clear paths", ClearLocations), third)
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
        ToolTipService.SetToolTip(search, "Search relative paths (Ctrl+F)");
        var find = Row(filter, search, RustyUi.Toolbar(ActionButton("Filter", Search), ActionButton("Clear filter", ResetFilter)));
        previousPaths.Click += async (_, _) => await GuardAsync(() => TurnPage(-100));
        nextPaths.Click += async (_, _) => await GuardAsync(() => TurnPage(100));
        pathHeader.Style = StyleFor("Inset");
        pathHeader.Padding = new(10, 6, 10, 6);
        showChildren = ActionButton("Show children", ChildrenOfSelection);
        markPath = ActionButton("Mark reviewed", MarkReviewed);
        resultTools.Children.Add(selectedName);
        resultTools.Children.Add(RustyUi.Toolbar(ActionButton("Inspect", InspectCurrent, true), showChildren, markPath));
        results.Children.Add(Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                totals, warnings, find, PairGrid(pageRange, RustyUi.Toolbar(previousPaths, nextPaths)),
                pathHeader, paths, emptyResults, resultTools
            }
        }));
        AddPage("Compare", "\uE8B7", DeltaPage(choices, comparePrompt, results));

        pair.SelectionChanged += async (_, _) =>
        {
            ClearContent();
            if (!deltaBusy && hostIndex == 1 && pair.SelectedIndex >= 0) await GuardAsync(InspectCurrent);
        };
        fileNavigation.Children.Add(ActionButton("Previous changed file", () => AdjacentFile(true)));
        fileNavigation.Children.Add(ActionButton("Next changed file", () => AdjacentFile(false)));
        inspectChildren = ActionButton("Show children", ChildrenOfSelection);
        fileNavigation.Children.Add(inspectChildren);
        markPair = ActionButton("Mark reviewed", MarkReviewed);
        inspectEmpty.Children.Add(RustyUi.Empty("\uE8A1", "Select a result to inspect", "Compare locations, then choose a path to view its versions."));
        inspectEmpty.Children.Add(ActionButton("Compare locations", () => { GoTo(0); return Task.CompletedTask; }, true));
        inspectTitle.Style = StyleFor("SectionTitle");
        inspectTitle.TextTrimming = TextTrimming.None;
        inspect.Children.Add(Card(new StackPanel
        {
            Spacing = 8,
            Children =
            {
                PairGrid(inspectTitle, markPair),
                Row(ActionButton("Results", () => { GoTo(0); return Task.CompletedTask; }), pair, ActionButton("View pair", InspectCurrent, true)),
                fileNavigation, previewHint, RustyUi.Cells((sideHeaders[0], 1), (sideHeaders[1], 1))
            }
        }));
        inspect.Children.Add(BuildLineViewer());
        inspect.Children.Add(BuildImageViewer());
        inspect.Children.Add(versionActions);
        inspect.Children.Add(Note("Status compares complete file bytes. Encoding and metadata can differ even when previews look identical."));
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
        var topics = RustyUi.Tiles(new[]
        {
            Section("Compare without changing files", "Use two or three files, or two or three folders. Ctrl+O and Ctrl+Shift+O pick left and right files. Ctrl+Enter or F5 compares the chosen locations. Compare reads each file in full; it never synchronizes or chooses a winner."),
            Section("Review differences", "Conflicts mean readable copies disagree in bytes or type, even if two agree. Unknown means a copy could not be checked, not that it is absent. Inspect every pair and use To review to find unmarked paths. Editing the paths or rescanning clears your marks."),
            Section("Folders and shares", "Names match exactly, including case. Folder rows report whether each folder exists, not whether all its children match. Choose Show children to filter to that subtree. Windows may authenticate to network shares; only compare trusted locations. Make online-only files available locally first."),
            Section("Inspect text and documents", "The panes scroll together. Shading marks changed lines; underlining identifies the edited text. Use the column slider on long lines. Right-click a line, result or pane title for copy actions. DOCX, DOCM and ODT show body text only, not formatting or embedded objects. Binary and oversized inputs show up to 64 KiB in hex."),
            Section("Inspect images", "Highlight tints changed pixels. Overlay mixes the right version over the left; Changes only isolates the mask. Drag to pan and double-click to fit. The outline follows the current change region. Counts use full resolution even when the display image is reduced."),
            Card(new StackPanel
            {
                Spacing = 6, Children =
                {
                    Heading("Navigation"),
                    PairGrid(Note("Filter paths"), RustyUi.Badge("Ctrl+F")),
                    PairGrid(Note("Next / previous change"), RustyUi.Badge("F7 / Shift+F7")),
                    PairGrid(Note("Next / previous changed file"), RustyUi.Badge("Alt+Right / Alt+Left")),
                    PairGrid(Note("Back to results"), RustyUi.Badge("Esc")),
                    PairGrid(Note("Toggle sidebar"), RustyUi.Badge("Ctrl+B")),
                    PairGrid(Note("Worksets"), RustyUi.Badge("Ctrl+Alt+J"))
                }
            })
        }, 345, 2);
        return DeltaPage(topics);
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
        totals.Child = RustyUi.Toolbar(
            ActionButton($"All paths · {report.GetProperty("count").GetInt32():N0}", ResetFilter),
            ActionButton($"Differences · {report.GetProperty("differences").GetInt32():N0}", () => QuickFilter(2)),
            ActionButton($"Conflicts · {report.GetProperty("conflicts").GetInt32():N0}", () => QuickFilter(3)),
            ActionButton($"Unknown · {report.GetProperty("unknown").GetInt32():N0}", () => QuickFilter(5)),
            ActionButton("To review", () => QuickFilter(1)));
        pathHeader.Child = PathColumns(RustyUi.Cell("Relative path", muted: true), "Status",
            Sides.Take(roots.Length).Select(side => $"{side} bytes").ToArray(), true);
        warnings.Text = string.Join("\n", report.GetProperty("issues").EnumerateArray().Select(s => s.GetString()));
        warnings.Visibility = ShowIf(warnings.Text.Length > 0);
        noMatches = report.GetProperty("count").GetInt32() > 0 ? "No matching paths. Try All paths or clear the search."
            : warnings.Text.Length > 0 ? "No readable entries. Check the locations and press F5."
            : "The compared folders are empty. Press F5 after adding files.";
        filter.SelectedIndex = report.GetProperty("differences").GetInt32() > 0 && report.GetProperty("unknown").GetInt32() == 0 ? 2 : 0;
        search.Text = "";
        await LoadPaths(0, filter.SelectedIndex, "");
        comparePrompt.Visibility = Visibility.Collapsed;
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

    private static string EntrySize(string detail)
    {
        var unit = detail.IndexOf(" bytes", StringComparison.Ordinal);
        if (unit > 0 && ulong.TryParse(detail.AsSpan(0, unit), out var bytes)) return $"{bytes:N0}";
        return detail.StartsWith("Unknown:", StringComparison.Ordinal) ? "Unknown" : detail;
    }

    private static Grid PathColumns(FrameworkElement path, string state, string[] versions, bool header = false)
    {
        var columns = new List<(FrameworkElement, double)>
        {
            (path, 2.8), (RustyUi.Cell(state, muted: header), 1.45)
        };
        foreach (var version in versions)
            columns.Add((RustyUi.Cell(version, numeric: true, muted: header), 1.25));
        return RustyUi.Cells(columns.ToArray());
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
            var details = row.GetProperty("details").EnumerateArray().Select(detail => detail.GetString() ?? "").ToArray();
            var icon = new FontIcon { Glyph = row.GetProperty("folder").GetBoolean() ? "\uE8B7" : "\uE8A5", FontSize = 16 };
            var item = new ListViewItem
            {
                Style = StyleFor("ResultItem"), Padding = new(10, 4, 10, 4),
                Content = PathColumns(Row(icon, RustyUi.Cell(name), new Grid()), state, details.Select(EntrySize).ToArray())
            };
            var menu = new MenuFlyout();
            menu.Items.Add(DeltaMenu("Inspect versions", () => { paths.SelectedItem = item; return InspectCurrent(); }));
            menu.Items.Add(DeltaMenu(row.GetProperty("reviewed").GetBoolean() ? "Remove review mark" : "Mark reviewed",
                () => { paths.SelectedItem = item; return MarkReviewed(); }));
            if (row.GetProperty("folder").GetBoolean())
                menu.Items.Add(DeltaMenu("Show children", () => { paths.SelectedItem = item; return ChildrenOfSelection(); }));
            for (var side = 0; side < details.Length; side++) CopyOptions(menu, row, side);
            item.ContextFlyout = menu;
            ToolTipService.SetToolTip(item, name + "\n" + string.Join("\n", details.Select((detail, index) => $"{Sides[index]}: {detail}")));
            AutomationProperties.SetName(item, $"{name}, {state}, " +
                string.Join(", ", details.Select((detail, index) => $"{Sides[index]}: {detail.Split('·')[0]}")));
            paths.Items.Add(item);
        }
        previousPaths.Visibility = nextPaths.Visibility = ShowIf(matches > 100);
        previousPaths.IsEnabled = firstPath > 0;
        nextPaths.IsEnabled = firstPath + visiblePaths.Length < matches;
        pathHeader.Visibility = paths.Visibility = ShowIf(matches > 0);
        pageRange.Visibility = ShowIf(matches > 0 || reviewedCount > 0);
        emptyResults.Visibility = ShowIf(matches == 0);
        if (matches == 0) emptyResults.Child = RustyUi.Empty("\uE721", "No results", noMatches);
        pageRange.Text = (matches == 0 ? "" : $"{offset + 1:N0}–{offset + visiblePaths.Length:N0} of {matches:N0}  ·  ")
            + $"{reviewedCount:N0} reviewed";
        if (visiblePaths.Length > 0) paths.SelectedIndex = 0;
        else SelectPath();
    }

    private void SelectPath()
    {
        ClearContent();
        resultTools.Visibility = ShowIf(paths.SelectedIndex >= 0);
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
        bool reviewed = current.GetProperty("reviewed").GetBoolean();
        selectedName.Text = inspectTitle.Text = $"{name}  ·  {status}" + (reviewed ? "  ·  Reviewed" : "");
        if (markPath != null && markPair != null)
            markPath.Content = markPair.Content = reviewed ? "Remove review mark" : "Mark reviewed";
        if (showChildren != null && inspectChildren != null)
            showChildren.Visibility = inspectChildren.Visibility = ShowIf(current.GetProperty("folder").GetBoolean());
        var cards = new List<FrameworkElement>();
        for (int side = 0; side < versions.Length; side++)
        {
            var menu = new MenuFlyout();
            CopyOptions(menu, current, side);
            var button = new DropDownButton { Content = "Copy", Flyout = menu };
            AutomationProperties.SetName(button, $"Copy {Sides[side]} details");
            var context = new MenuFlyout();
            CopyOptions(context, current, side);
            button.ContextFlyout = context;
            cards.Add(Card(new StackPanel
            {
                Spacing = 8, Children =
                {
                    PairGrid(Heading(Sides[side]), button),
                    Detail(current.GetProperty("paths")[side].GetString() ?? ""),
                    RustyUi.Inset(Detail(versions[side]))
                }
            }));
        }
        versionActions.Child = RustyUi.Tiles(cards, 235, versions.Length);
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
        if (data.GetProperty("kind").GetString() == "image") await DisplayImages(data);
        else await DisplayLines(data);
        previewHint.Visibility = Visibility.Collapsed;
    }
}

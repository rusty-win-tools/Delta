using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private static bool IsShare(string path) =>
        path.StartsWith(@"\\", StringComparison.Ordinal) || path.StartsWith("//", StringComparison.Ordinal) ||
        (path.Length >= 3 && char.IsAsciiLetter(path[0]) && path[1] == ':' && path[2] is '\\' or '/' &&
            new DriveInfo(path[..3]).DriveType == DriveType.Network);

    private async Task<bool> DiscardMarks() => reviewedCount == 0 || await ConfirmAsync("Clear review marks?",
        $"Replacing this comparison clears {reviewedCount:N0} session-only review marks.", "Continue");

    private Task ReviewLocations(string[] inputs, int? dropTarget = null) => DeltaTask("Checking the selected locations…", async () =>
    {
        var type = await CallAsync(new { op = "inputs", paths = inputs });
        var next = locations.Select(box => box.Text).ToArray();
        var count = third.IsChecked == true ? 3 : 2;
        var replaces = false;
        if (inputs.Length == 1)
        {
            var slot = dropTarget ?? Array.FindIndex(next, 0, count, string.IsNullOrWhiteSpace);
            if (slot < 0 || slot >= count) slot = Math.Min(lastLocation, count - 1);
            replaces = !string.IsNullOrWhiteSpace(next[slot]);
            next[slot] = inputs[0];
            var local = next.Take(count).Where(path => !string.IsNullOrWhiteSpace(path) && !IsShare(path)).ToArray();
            if (local.Length > 1) await CallAsync(new { op = "inputs", paths = local });
        }
        else
        {
            replaces = next.Any(path => path.Length > 0);
            count = inputs.Length;
            next = [inputs[0], inputs[1], count == 3 ? inputs[2] : ""];
        }
        if (replaces && !await ConfirmAsync("Replace comparison paths?",
            "Current review marks will be cleared. The new locations will not be compared yet.\n\n" +
            string.Join("\n", next.Take(count).Select((path, i) => $"{Sides[i]}: {path}")), "Use paths")) return;
        if (!replaces && !await DiscardMarks()) return;
        third.IsChecked = count == 3;
        for (int side = 0; side < locations.Length; side++) locations[side].Text = next[side];
        GoTo(0);
        Notify(type.GetProperty("folders").GetBoolean()
            ? "Folder paths ready. Choose Compare to read the folder trees."
            : "File paths ready. Choose Compare to read their contents.");
    });

    private async Task PickLocation(int index, bool folder)
    {
        var path = folder ? await OpenFolderAsync() : await OpenFileAsync();
        if (string.IsNullOrEmpty(path) || deltaBusy) return;
        await DeltaTask("Checking location…", async () =>
        {
            if (!IsShare(path)) await CallAsync(new { op = "inputs", paths = new[] { path } });
            if (!await DiscardMarks()) return;
            locations[index].Text = path;
            lastLocation = index;
            GoTo(0);
        });
    }

    private async Task SwapLocations()
    {
        if (!await DiscardMarks()) return;
        (locations[0].Text, locations[1].Text) = (locations[1].Text, locations[0].Text);
    }

    private async Task ClearLocations()
    {
        if (!await DiscardMarks()) return;
        foreach (var box in locations) box.Text = "";
        third.IsChecked = false;
        lastLocation = 0;
    }

    private async Task CancelComparison()
    {
        await CallAsync(new { op = "cancel" });
        Notify("Cancelling after Windows completes the current read.");
    }

    private Task ResetFilter() => ResetFilter("");

    private Task QuickFilter(int mode) => ResetFilter("", mode);

    private Task ResetFilter(string prefix, int mode = 0) => DeltaTask("Preparing path list…", async () =>
    {
        filter.SelectedIndex = mode;
        search.Text = prefix;
        await LoadPaths(0, mode, prefix);
        GoTo(0);
    });

    private Task AdjacentFile(bool previous) => DeltaTask("Finding the next changed file…", async () =>
    {
        if (!HasRow()) return;
        var position = (await CallAsync(new
        {
            op = "adjacent", id = comparison, index = current.GetProperty("index").GetInt32(),
            previous, filter = activeFilter, query = activeQuery
        })).GetInt32();
        int first = position / 100 * 100;
        if (first != firstPath) await LoadPaths(first, activeFilter, activeQuery);
        paths.SelectedIndex = position - first;
        paths.ScrollIntoView(paths.SelectedItem);
        await ShowPair();
    });

    private Task CopyDeltaText(string text)
    {
        var data = new DataPackage();
        data.SetText(text);
        bool copied = Clipboard.SetContentWithOptions(data, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false });
        Notify(copied ? "Copied." : "Clipboard unavailable.");
        return Task.CompletedTask;
    }

    private MenuFlyoutItem DeltaMenu(string label, Func<Task> action)
    {
        var item = new MenuFlyoutItem { Text = label };
        item.Click += async (_, _) => { if (!deltaBusy) await GuardAsync(action); };
        return item;
    }

    private void CopyOptions(MenuFlyout menu, JsonElement row, int side)
    {
        var path = row.GetProperty("paths")[side].GetString() ?? "";
        menu.Items.Add(DeltaMenu($"Copy {Sides[side]} path", () => CopyDeltaText(path)));
        if (row.GetProperty("digests")[side].GetString() is string hash)
            menu.Items.Add(DeltaMenu($"Copy {Sides[side]} BLAKE3", () => CopyDeltaText(hash)));
    }

    private void DeltaCommands()
    {
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            args.Handled = true;
            args.AcceptedOperation = !deltaBusy && !hostDialog && args.DataView.Contains(StandardDataFormats.StorageItems)
                ? DataPackageOperation.Copy : DataPackageOperation.None;
            args.DragUIOverride.Caption = "Use up to three local files or folders as locations";
        };
        Root.Drop += async (_, args) =>
        {
            args.Handled = true;
            if (deltaBusy || hostDialog || !args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            var deferral = args.GetDeferral();
            try
            {
                await GuardAsync(async () =>
                {
                    int? target = null;
                    for (int i = 0; hostIndex == 0 && i < (third.IsChecked == true ? 3 : 2); i++)
                    {
                        var box = locations[i];
                        var point = args.GetPosition(box);
                        if (point.X >= 0 && point.Y >= 0 && point.X < box.ActualWidth && point.Y < box.ActualHeight)
                            target = i;
                    }
                    var items = await args.DataView.GetStorageItemsAsync();
                    await ReviewLocations(items.Select(item => item.Path).ToArray(), target);
                });
            }
            finally { deferral.Complete(); }
        };
        void Shortcut(VirtualKey key, Func<Task> action, VirtualKeyModifiers modifiers = VirtualKeyModifiers.Control) =>
            AddAccelerator(key, modifiers, async () => { if (!deltaBusy) await GuardAsync(action); });
        Shortcut(VirtualKey.O, () => PickLocation(0, false));
        Shortcut(VirtualKey.O, () => PickLocation(1, false), VirtualKeyModifiers.Control | VirtualKeyModifiers.Shift);
        Shortcut(VirtualKey.Enter, Compare);
        Shortcut(VirtualKey.F5, Compare, VirtualKeyModifiers.None);
        Shortcut(VirtualKey.F7, () => JumpDifference(1), VirtualKeyModifiers.None);
        Shortcut(VirtualKey.F7, () => JumpDifference(-1), VirtualKeyModifiers.Shift);
        Shortcut(VirtualKey.Left, () => AdjacentFile(true), VirtualKeyModifiers.Menu);
        Shortcut(VirtualKey.Right, () => AdjacentFile(false), VirtualKeyModifiers.Menu);
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (deltaBusy || comparison == 0) return;
            GoTo(0);
            search.Focus(FocusState.Programmatic);
            search.SelectAll();
        });
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
        {
            if (deltaBusy) await GuardAsync(CancelComparison);
            else if (hostIndex != 0) GoTo(0);
        });
    }
}

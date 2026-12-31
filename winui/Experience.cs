using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Text.Json;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.Storage.Pickers;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed class Conversion(string path)
    {
        public string Source { get; } = path;
        public TextBlock Summary { get; } = Caption("Reading media…");
        public TextBlock State { get; } = new() { TextWrapping = TextWrapping.Wrap };
        public string? Output { get; set; }
        public string? Frame { get; set; }
        public string? Description { get; set; }
    }

    private bool converterClosed;
    partial void OnPreviewClosed() => converterClosed = true;

    private static string MediaSize(JsonElement info) =>
        $"{info.GetProperty("bytes").GetInt64() / 1_048_576d:N2} MB";

    private static ComboBox Selector(string title, string[] options, int index = 0) =>
        new() { Header = title, ItemsSource = options, SelectedIndex = index, HorizontalAlignment = HorizontalAlignment.Stretch };

    private void BuildPages()
    {
        var queue = new List<Conversion>();
        var rows = new ListView { MaxHeight = 276, SelectionMode = ListViewSelectionMode.Single };
        var saved = new ListView { SelectionMode = ListViewSelectionMode.None };
        AutomationProperties.SetName(rows, "Video queue");
        AutomationProperties.SetName(saved, "Saved copies, newest first");
        var empty = Caption("Drop local videos or choose Add videos to inspect them. Originals are never replaced.");
        empty.TextWrapping = TextWrapping.Wrap;
        var savedEmpty = Caption("Verified copies will appear here during this session.");
        var count = Heading("Source videos");
        var still = new Image { Height = 112, MaxWidth = 200, HorizontalAlignment = HorizontalAlignment.Left };
        AutomationProperties.SetName(still, "Selected video thumbnail");
        var source = new TextBlock { IsTextSelectionEnabled = true, TextWrapping = TextWrapping.Wrap };
        var metadata = Caption("");
        metadata.TextWrapping = TextWrapping.Wrap;
        var selectedCopy = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        var detail = new StackPanel { Spacing = 8, Visibility = Visibility.Collapsed, Children = { still, source, metadata, selectedCopy } };
        var profile = Selector("Output format", ["MP4 · H.264", "WMV · Windows Media", "M4A · AAC audio", "MP3 · Audio only"]);
        var size = Selector("Maximum frame", ["Compact · 640 × 360", "HD · 1280 × 720", "Full HD · 1920 × 1080"], 2);
        var bitrate = new NumberBox
        {
            Header = "Video bitrate (kb/s)", Value = 6000, Minimum = 250, Maximum = 20000,
            SmallChange = 250, SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact
        };
        var audio = Selector("Audio bitrate", ["96 kb/s", "128 kb/s", "192 kb/s"], 1);
        var sound = new CheckBox { Content = "Keep sound when available", IsChecked = true };
        var hint = Caption("");
        hint.TextWrapping = TextWrapping.Wrap;
        var destination = new TextBlock { Text = "Beside each original", TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
        var progress = new ProgressBar { Maximum = 100, Visibility = Visibility.Collapsed };
        AutomationProperties.SetName(progress, "Batch progress");
        var status = Caption("Only new copies are saved, with a numbered suffix if needed.");
        status.TextWrapping = TextWrapping.Wrap;
        bool busy = false, stopping = false;
        string? folder = null;
        CanClosePreviewAsync = async () =>
        {
            if (!busy) return true;
            await StopAsync();
            Notify("Stopping… Completed copies will be kept. Close again after processing stops.", InfoBarSeverity.Warning);
            return false;
        };
        async Task StopAsync()
        {
            if (!busy || stopping) return;
            stopping = true;
            status.Text = "Stopping… Completed copies will be kept.";
            await CallAsync(new { op = "cancel" });
        }
        var cancel = ActionButton("Cancel", StopAsync);
        cancel.Visibility = Visibility.Collapsed;
        Button? convert = null;

        void RefreshQueue()
        {
            count.Text = $"Source videos · {queue.Count} / 128";
            empty.Visibility = queue.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
            rows.Visibility = queue.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
            if (convert != null)
                convert.Content = queue.Count > 0 && queue.All(item => item.Output != null) ? "Convert again" : "Convert";
        }

        void RefreshProfile()
        {
            bool video = profile.SelectedIndex < 2;
            sound.Visibility = size.Visibility = bitrate.Visibility = video ? Visibility.Visible : Visibility.Collapsed;
            audio.Visibility = !video || profile.SelectedIndex == 0 && sound.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
            hint.Text = video
                ? "Fits without upscaling. Portrait orientation and aspect ratio are respected. Up to 30 fps."
                : "Extracts the first soundtrack. A video without sound will be skipped with an error.";
        }
        size.SelectionChanged += (_, _) => bitrate.Value = size.SelectedIndex switch { 0 => 1200, 1 => 3000, _ => 6000 };
        profile.SelectionChanged += (_, _) => RefreshProfile();
        sound.Click += (_, _) => RefreshProfile();
        RefreshProfile();

        void SavedActions(StackPanel bar, string output)
        {
            bar.Children.Add(ActionButton("Show file", async () =>
            {
                var clip = await StorageFile.GetFileFromPathAsync(output);
                var parent = await clip.GetParentAsync() ?? throw new IOException("The output folder is unavailable.");
                var options = new FolderLauncherOptions();
                options.ItemsToSelect.Add(clip);
                if (!await Launcher.LaunchFolderAsync(parent, options)) Notify("Couldn't open the folder.", InfoBarSeverity.Warning);
            }));
            bar.Children.Add(ActionButton("Copy path", () =>
            {
                var package = new DataPackage();
                package.SetText(output);
                Clipboard.SetContent(package);
                Notify("Copied the saved file path.");
                return Task.CompletedTask;
            }));
        }
        async Task ShowSelectedAsync()
        {
            still.Source = null;
            selectedCopy.Children.Clear();
            still.Visibility = detail.Visibility = Visibility.Collapsed;
            if (rows.SelectedIndex < 0 || rows.SelectedIndex >= queue.Count) return;
            var item = queue[rows.SelectedIndex];
            detail.Visibility = Visibility.Visible;
            source.Text = item.Source;
            metadata.Text = item.Description ?? item.State.Text;
            if (item.Output != null) SavedActions(selectedCopy, item.Output);
            if (item.Frame == null) return;
            try
            {
                using var thumbnail = new MemoryStream(Convert.FromBase64String(item.Frame)).AsRandomAccessStream();
                var image = new BitmapImage();
                await image.SetSourceAsync(thumbnail);
                if (source.Text == item.Source && !converterClosed)
                {
                    still.Source = image;
                    still.Visibility = Visibility.Visible;
                }
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException)
            {
                if (source.Text == item.Source) source.Text += "\nNo thumbnail available.";
            }
        }
        rows.SelectionChanged += async (_, _) => await GuardAsync(ShowSelectedAsync);

        string[] videoTypes = [".mp4", ".m4v", ".mov", ".wmv", ".avi", ".mkv", ".webm", ".3gp", ".m2ts"];
        async Task AddAsync()
        {
            if (busy) return;
            if (queue.Count == 128) throw new InvalidOperationException("Remove some items first. The queue holds 128 videos.");
            var picker = new FileOpenPicker { SuggestedStartLocation = PickerLocationId.VideosLibrary };
            WinRT.Interop.InitializeWithWindow.Initialize(picker, Hwnd);
            foreach (var ext in videoTypes) picker.FileTypeFilter.Add(ext);
            var files = await picker.PickMultipleFilesAsync();
            if (files.Count > 0) await InspectAsync(files.Select(file => file.Path).ToArray());
        }
        async Task InspectAsync(string[] paths)
        {
            if (busy) throw new InvalidOperationException("Finish or cancel the current batch before adding more videos.");
            busy = true;
            stopping = false;
            progress.IsIndeterminate = true;
            cancel.Visibility = progress.Visibility = Visibility.Visible;
            try
            {
                var reviewed = await CallAsync(new { op = "intake", paths, queued = queue.Select(item => item.Source).ToArray() });
                var files = reviewed.Deserialize<string[]>() ?? [];
                GoTo(0);
                var staged = new List<Conversion>();
                foreach (var path in files)
                {
                    if (converterClosed || stopping) break;
                    var item = new Conversion(path);
                    status.Text = $"Checking {staged.Count + 1} of {files.Length} · {Path.GetFileName(path)}…";
                    try
                    {
                        var info = await CallAsync(new { op = "inspect", path = item.Source });
                        while (!info.GetProperty("done").GetBoolean())
                        {
                            await Task.Delay(90);
                            if (converterClosed) return;
                            info = await CallAsync(new { op = "progress" });
                        }
                        if (info.GetProperty("cancelled").GetBoolean())
                        {
                            stopping = true;
                            break;
                        }
                        var duration = TimeSpan.FromTicks(info.GetProperty("ticks").GetInt64());
                        var video = info.GetProperty("video").GetString();
                        var codec = info.GetProperty("audio").GetString() ?? "No audio";
                        item.Summary.Text = $"{(int)duration.TotalHours:00}:{duration:mm\\:ss} · {info.GetProperty("width")} × {info.GetProperty("height")} · {MediaSize(info)}";
                        item.State.Text = $"{video} · {codec} · {info.GetProperty("fps").GetDouble():0.##} fps";
                        item.Frame = info.GetProperty("frame").GetString();
                        item.Description = $"{item.Summary.Text}\n{item.State.Text}" +
                            (item.Frame == null ? "\nNo sample frame available." : "\nSample at 25%.");
                    }
                    catch (PreviewException ex)
                    {
                        throw new InvalidOperationException($"Cannot inspect {Path.GetFileName(path)}. {ex.Message}", ex);
                    }
                    staged.Add(item);
                }
                if (stopping || converterClosed) { status.Text = "Inspection cancelled. The previous queue was kept."; return; }
                int first = queue.Count;
                foreach (var item in staged)
                {
                    queue.Add(item);
                    var name = new TextBlock { Text = Path.GetFileName(item.Source), TextTrimming = TextTrimming.CharacterEllipsis };
                    rows.Items.Add(new StackPanel
                    {
                        Margin = new Thickness(0, 6, 0, 6), Spacing = 3,
                        Children = { name, item.Summary, item.State }
                    });
                }
                RefreshQueue();
                if (staged.Count > 0) rows.SelectedIndex = first;
                status.Text = $"{staged.Count} added · {paths.Length - staged.Count} duplicates. Choose Convert when ready.";
            }
            catch { status.Text = "Selection not added. The previous queue was kept."; throw; }
            finally
            {
                cancel.Visibility = progress.Visibility = Visibility.Collapsed;
                progress.IsIndeterminate = busy = false;
            }
        }
        ReceivePathsAsync = InspectAsync;
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (!busy && args.DataView.Contains(StandardDataFormats.StorageItems))
                args.AcceptedOperation = DataPackageOperation.Copy;
        };
        Root.Drop += async (_, args) =>
        {
            if (busy || !args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            await GuardAsync(async () =>
            {
                IReadOnlyList<IStorageItem> items;
                var deferral = args.GetDeferral();
                try { items = await args.DataView.GetStorageItemsAsync(); }
                finally { deferral.Complete(); }
                await InspectAsync(items.Select(item => item.Path).ToArray());
            });
        };

        var add = ActionButton("Add videos", AddAsync, true);
        void RemoveSelected()
        {
            if (!busy && rows.SelectedIndex is int i && i >= 0 && i < queue.Count)
            {
                queue.RemoveAt(i);
                rows.Items.RemoveAt(i);
                if (queue.Count > 0) rows.SelectedIndex = Math.Min(i, queue.Count - 1);
                RefreshQueue();
            }
        }
        rows.KeyDown += (_, args) =>
        {
            if (args.Key != VirtualKey.Delete) return;
            args.Handled = true;
            RemoveSelected();
        };
        var remove = ActionButton("Remove", () =>
        {
            RemoveSelected();
            return Task.CompletedTask;
        });
        var clear = ActionButton("Clear queue", () =>
        {
            if (!busy)
            {
                queue.Clear();
                rows.Items.Clear();
                RefreshQueue();
            }
            return Task.CompletedTask;
        });
        async Task ChooseAsync()
        {
            if (!busy && await OpenFolderAsync() is string selected)
            {
                await CallAsync(new { op = "folder", path = selected });
                destination.Text = folder = selected;
            }
        }
        var choose = ActionButton("Choose folder", ChooseAsync);
        var reset = ActionButton("Reset", () =>
        {
            if (!busy)
            {
                folder = null;
                destination.Text = "Beside each original";
            }
            return Task.CompletedTask;
        });
        async Task ConvertAsync()
        {
            if (busy) return;
            if (queue.Count == 0) throw new InvalidOperationException("Add at least one source video.");
            var pending = queue.Where(row => row.Output is null).ToList();
            if (pending.Count == 0)
            {
                if (!await ConfirmAsync("Convert again?", "All videos have been saved. Make another set of copies?", "Make copies")) return;
                pending = [.. queue];
            }
            if (double.IsNaN(bitrate.Value)) throw new InvalidOperationException("Enter a video bitrate.");
            string format = new[] { "mp4", "wmv", "m4a", "mp3" }[profile.SelectedIndex];
            var controls = new Control[] { add, clear, remove, profile, size, bitrate, audio, sound, choose, reset };
            foreach (var control in controls) control.IsEnabled = false;
            foreach (var row in pending) { row.Output = null; row.State.Text = "Queued"; }
            selectedCopy.Children.Clear();
            busy = true;
            stopping = false;
            cancel.Visibility = progress.Visibility = Visibility.Visible;
            progress.Value = 0;
            int done = 0, failed = 0;
            try
            {
                foreach (var row in pending)
                {
                    if (stopping || converterClosed) { row.State.Text = "Cancelled"; continue; }
                    rows.SelectedIndex = queue.IndexOf(row);
                    rows.ScrollIntoView(rows.SelectedItem);
                    var file = Path.GetFileName(row.Source);
                    status.Text = $"{done + failed + 1} of {pending.Count} · {file}";
                    row.State.Text = "Preparing…";
                    try
                    {
                        var result = await CallAsync(new
                        {
                            op = "convert", path = row.Source, folder, format,
                            size = new[] { 360, 720, 1080 }[size.SelectedIndex],
                            video_kbps = (int)bitrate.Value, audio_kbps = new[] { 96, 128, 192 }[audio.SelectedIndex],
                            sound = sound.IsChecked == true
                        });
                        while (!result.GetProperty("done").GetBoolean() && !converterClosed)
                        {
                            var pct = result.GetProperty("percent").GetInt32();
                            progress.Value = (100d * (done + failed) + pct) / pending.Count;
                            row.State.Text = stopping ? "Stopping…" : pct == 99 ? "Checking output…" : $"Encoding · {pct}%";
                            await Task.Delay(200);
                            if (converterClosed) return;
                            result = await CallAsync(new { op = "progress" });
                        }
                        if (converterClosed) return;
                        if (result.GetProperty("cancelled").GetBoolean()) { row.State.Text = "Cancelled"; continue; }
                        var output = result.GetProperty("path").GetString() ?? throw new InvalidDataException("Missing output path.");
                        row.Output = output;
                        row.State.Text = $"Saved · {Path.GetFileName(row.Output)}";
                        done++;
                        savedEmpty.Visibility = Visibility.Collapsed;
                        var copy = new TextBlock { Text = output, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
                        var properties = Caption($"{result.GetProperty("details")} · {MediaSize(result)}");
                        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
                        SavedActions(actions, output);
                        if (rows.SelectedIndex == queue.IndexOf(row))
                        {
                            selectedCopy.Children.Clear();
                            SavedActions(selectedCopy, output);
                        }
                        saved.Items.Insert(0, new StackPanel { Spacing = 5, Margin = new Thickness(0, 8, 0, 8), Children =
                        {
                            copy, properties, actions
                        } });
                        if (saved.Items.Count > 512) saved.Items.RemoveAt(512);
                    }
                    catch (Exception ex)
                    {
                        failed++;
                        row.State.Text = ex.Message;
                    }
                }
                status.Text = $"{done} saved · {failed} failed · {pending.Count - done - failed} cancelled";
                Notify(status.Text, failed == 0 ? InfoBarSeverity.Informational : InfoBarSeverity.Warning);
            }
            finally
            {
                busy = false;
                RefreshQueue();
                cancel.Visibility = progress.Visibility = Visibility.Collapsed;
                foreach (var control in controls) control.IsEnabled = true;
            }
        }
        convert = ActionButton("Convert", ConvertAsync, true);
        void SelectRow(int offset)
        {
            if (queue.Count == 0) return;
            GoTo(0);
            rows.SelectedIndex = Math.Clamp(rows.SelectedIndex + offset, 0, queue.Count - 1);
            rows.ScrollIntoView(rows.SelectedItem);
            rows.Focus(FocusState.Keyboard);
        }
        AddAccelerator(VirtualKey.Up, VirtualKeyModifiers.Control, () => SelectRow(-1));
        AddAccelerator(VirtualKey.Down, VirtualKeyModifiers.Control, () => SelectRow(1));
        AddAccelerator(VirtualKey.I, VirtualKeyModifiers.Control, () =>
        {
            SelectRow(0);
            if (queue.Count > 0)
            {
                detail.Visibility = Visibility.Visible;
                detail.StartBringIntoView();
            }
        });
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control, async () => { GoTo(0); await GuardAsync(AddAsync); });
        AddAccelerator(VirtualKey.D, VirtualKeyModifiers.Control, async () => { GoTo(0); await GuardAsync(ChooseAsync); });
        AddAccelerator(VirtualKey.Enter, VirtualKeyModifiers.Control, async () => { GoTo(0); await GuardAsync(ConvertAsync); });
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
        {
            if (busy) await GuardAsync(StopAsync);
            else rows.SelectedIndex = -1;
        });
        var batch = Card(new StackPanel
        {
            Spacing = 10, Children =
            {
                count, empty, rows,
                new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { remove, clear } },
                detail
            }
        });
        var options = Card(new StackPanel
        {
            Spacing = 10, Children =
            {
                Heading("Encoding"), profile, size, bitrate, sound, audio, hint, Heading("Save to"), destination,
                new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { choose, reset } }
            }
        });
        var panels = new Grid { ColumnSpacing = 14, RowSpacing = 14 };
        panels.ColumnDefinitions.Add(new ColumnDefinition());
        panels.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        panels.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        panels.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        panels.Children.Add(batch);
        panels.Children.Add(options);
        panels.SizeChanged += (_, e) =>
        {
            bool wide = e.NewSize.Width >= 700;
            Grid.SetColumn(options, wide ? 1 : 0);
            Grid.SetRow(options, wide ? 0 : 1);
            options.Width = wide ? 296 : double.NaN;
        };
        var footer = Card(new StackPanel
        {
            Spacing = 8, Children =
            {
                new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { convert, cancel } },
                progress, status
            }
        });
        var layout = new Grid { RowSpacing = 12 };
        layout.RowDefinitions.Add(new RowDefinition());
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        Grid.SetRow(footer, 1);
        layout.Children.Add(new ScrollViewer { Content = panels, HorizontalScrollMode = ScrollMode.Disabled });
        layout.Children.Add(footer);
        RefreshQueue();
        AddPage("Convert videos", "\uE714", layout, commands: add);
        var history = new Grid();
        history.Children.Add(savedEmpty);
        history.Children.Add(saved);
        AddPage("Saved files", "\uE8B7", Card(history), commands: ActionButton("Clear list", () =>
        {
            saved.Items.Clear();
            savedEmpty.Visibility = Visibility.Visible;
            return Task.CompletedTask;
        }));
    }
}

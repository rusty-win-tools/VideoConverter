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
        public string Duration { get; set; } = "";
        public string Size { get; set; } = "";
        public TextBlock State { get; } = Note("Reading media…");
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

    private static TextBlock Note(string text)
    {
        var note = Caption(text);
        note.TextWrapping = TextWrapping.Wrap;
        note.TextTrimming = TextTrimming.None;
        return note;
    }

    private static Grid SourceLine(string name, string duration, string size, bool heading = false) =>
        RustyUi.Cells((RustyUi.Cell(name, muted: heading), 2.2),
            (RustyUi.Cell(duration, numeric: true, muted: heading), 1.1),
            (RustyUi.Cell(size, numeric: true, muted: heading), 1.25));

    private static Grid CopyLine(string name, string size, bool heading = false) =>
        RustyUi.Cells((RustyUi.Cell(name, muted: heading), 3.5),
            (RustyUi.Cell(size, numeric: true, muted: heading), 1));

    private static ListView FileList(string name, Grid headings, ListViewSelectionMode mode)
    {
        var header = RustyUi.Inset(headings);
        header.Padding = new Thickness(12, 5, 14, 5);
        var list = new ListView
        {
            SelectionMode = mode, ItemContainerStyle = StyleFor("ResultItem"), Header = header,
            Visibility = Visibility.Collapsed
        };
        AutomationProperties.SetName(list, name);
        return list;
    }

    private void BuildPages()
    {
        var queue = new List<Conversion>();
        var rows = FileList("Video queue", SourceLine("File", "Duration", "Size", true), ListViewSelectionMode.Single);
        rows.MaxHeight = 320;
        var saved = FileList("Saved copies, newest first", CopyLine("Newest first", "Size", true), ListViewSelectionMode.None);
        var empty = RustyUi.Empty("\uE714", "Drop videos here",
            "Or choose Add videos (Ctrl+O) to check the files and see a sample frame. Originals stay unchanged.");
        empty.Style = StyleFor("Inset");
        var savedEmpty = RustyUi.Empty("\uE8B7", "No saved copies yet",
            "Convert a video or extract audio. Verified copies from this session will appear here.");
        var savedPanel = Card(saved);
        savedPanel.Visibility = Visibility.Collapsed;
        var count = Heading("Source videos");
        var still = new Image { Height = 126, MaxWidth = 224 };
        AutomationProperties.SetName(still, "Selected video thumbnail");
        var source = new TextBlock { IsTextSelectionEnabled = true, TextWrapping = TextWrapping.Wrap };
        var metadata = Note("");
        var selectedCopy = RustyUi.Toolbar();
        var sourceInfo = new StackPanel { Spacing = 6, Children = { source, metadata, selectedCopy } };
        var noFrame = Note("No sample frame available.");
        noFrame.VerticalAlignment = VerticalAlignment.Center;
        var sample = new Grid { Children = { still, noFrame } };
        var detail = Card(RustyUi.Pair(sample, sourceInfo, 398, .75));
        detail.Visibility = Visibility.Collapsed;
        var profile = Selector("Output format", ["MP4 · H.264", "WMV · Windows Media", "M4A · AAC audio", "MP3 · Audio only"]);
        var size = Selector("Maximum frame", ["Compact · 640 × 360", "HD · 1280 × 720", "Full HD · 1920 × 1080"], 2);
        var bitrate = new NumberBox
        {
            Header = "Video bitrate (kb/s)", Value = 6000, Minimum = 250, Maximum = 20000,
            SmallChange = 250, SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact
        };
        var audio = Selector("Audio bitrate", ["96 kb/s", "128 kb/s", "192 kb/s"], 1);
        var videoOptions = RustyUi.Pair(size, bitrate, 412, 1.35);
        var sound = new CheckBox { Content = "Keep sound when available", IsChecked = true };
        var hint = Note("");
        var destination = new TextBlock { Text = "Beside each original", TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
        var progress = new ProgressBar { Maximum = 100, Visibility = Visibility.Collapsed };
        AutomationProperties.SetName(progress, "Batch progress");
        var status = Note("New copies are numbered if the name is already taken.");
        AutomationProperties.SetLiveSetting(status, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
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
        ToolTipService.SetToolTip(cancel, "Stop the batch (Esc)");
        cancel.Visibility = Visibility.Collapsed;
        Button? convert = null;
        var queueTools = RustyUi.Toolbar();

        void RefreshQueue()
        {
            count.Text = $"Source videos · {queue.Count} / 128";
            empty.Visibility = ShowIf(queue.Count == 0);
            rows.Visibility = queueTools.Visibility = ShowIf(queue.Count > 0);
            if (convert != null)
            {
                convert.IsEnabled = queue.Count > 0 && !busy;
                convert.Content = queue.Count > 0 && queue.All(item => item.Output != null) ? "Convert again" : "Convert";
            }
            if (queue.Count == 0) detail.Visibility = Visibility.Collapsed;
        }

        void RefreshProfile()
        {
            bool video = profile.SelectedIndex < 2;
            sound.Visibility = videoOptions.Visibility = ShowIf(video);
            audio.Visibility = !video || profile.SelectedIndex == 0 && sound.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
            hint.Text = video
                ? "Fits without upscaling. Portrait orientation and aspect ratio are respected. Up to 30 fps."
                : "Extracts the first soundtrack. A video without sound will be skipped with an error.";
        }
        size.SelectionChanged += (_, _) => bitrate.Value = size.SelectedIndex switch { 0 => 1200, 1 => 3000, _ => 6000 };
        profile.SelectionChanged += (_, _) => RefreshProfile();
        sound.Click += (_, _) => RefreshProfile();
        RefreshProfile();

        void SavedActions(Panel bar, string output)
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
            noFrame.Visibility = ShowIf(item.Frame == null);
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
                if (source.Text == item.Source) noFrame.Visibility = Visibility.Visible;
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
            RefreshQueue();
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
                        item.Duration = $"{(int)duration.TotalHours:00}:{duration:mm\\:ss}";
                        item.Size = MediaSize(info);
                        item.State.Text = $"{info.GetProperty("width")} × {info.GetProperty("height")} · {video} · {codec} · {info.GetProperty("fps").GetDouble():0.##} fps";
                        item.Frame = info.GetProperty("frame").GetString();
                        item.Description = $"{item.Duration} · {item.Size}\n{item.State.Text}" +
                            (item.Frame == null ? "" : "\nSample at 25%.");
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
                    var entry = new StackPanel
                    {
                        Margin = new Thickness(0, 5, 0, 5), Spacing = 3,
                        Children = { SourceLine(Path.GetFileName(item.Source), item.Duration, item.Size), item.State }
                    };
                    ToolTipService.SetToolTip(entry, item.Source);
                    rows.Items.Add(entry);
                }
                if (staged.Count > 0) rows.SelectedIndex = first;
                status.Text = $"{staged.Count} added · {paths.Length - staged.Count} duplicates. Choose Convert when ready.";
            }
            catch { status.Text = "Selection not added. The previous queue was kept."; throw; }
            finally
            {
                cancel.Visibility = progress.Visibility = Visibility.Collapsed;
                progress.IsIndeterminate = busy = false;
                RefreshQueue();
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
        ToolTipService.SetToolTip(add, "Add local videos (Ctrl+O)");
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
                status.Text = "Queue cleared. Source videos and saved files are unchanged.";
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
        ToolTipService.SetToolTip(choose, "Choose a destination (Ctrl+D)");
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
            RefreshQueue();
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
                        savedPanel.Visibility = saved.Visibility = Visibility.Visible;
                        var copy = Note(output);
                        copy.IsTextSelectionEnabled = true;
                        var properties = Note(result.GetProperty("details").ToString());
                        var actions = RustyUi.Toolbar();
                        SavedActions(actions, output);
                        if (rows.SelectedIndex == queue.IndexOf(row))
                        {
                            selectedCopy.Children.Clear();
                            SavedActions(selectedCopy, output);
                        }
                        saved.Items.Insert(0, new StackPanel { Spacing = 5, Margin = new Thickness(0, 8, 0, 8), Children =
                        {
                            CopyLine(Path.GetFileName(output), MediaSize(result)), properties,
                            RustyUi.Pair(copy, actions, 620, 1.6)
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
        ToolTipService.SetToolTip(convert, "Convert unsaved videos (Ctrl+Enter)");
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
        ToolTipService.SetToolTip(remove, "Remove the selected video from the queue (Delete)");
        ToolTipService.SetToolTip(clear, "Clear this queue without deleting files");
        queueTools.Children.Add(remove);
        queueTools.Children.Add(clear);
        var batch = Card(new StackPanel
        {
            Spacing = 10, Children =
            {
                RustyUi.Toolbar(count, queueTools), empty, rows
            }
        });
        var inputs = new StackPanel { Spacing = 12, Children = { batch, detail } };
        var encoding = Card(new StackPanel
        {
            Spacing = 10, Children =
            {
                Heading("Encoding"), profile, videoOptions,
                sound, audio, hint
            }
        });
        var outputFolder = Card(new StackPanel
        {
            Spacing = 8, Children = { Heading("Save to"), destination, RustyUi.Toolbar(choose, reset) }
        });
        var options = new StackPanel { Spacing = 12, Children = { encoding, outputFolder } };
        var panels = RustyUi.Pair(inputs, options, 790, 1.36);
        panels.Padding = new Thickness(0, 0, 6, 2);
        var feedback = new StackPanel
        {
            Spacing = 6, VerticalAlignment = VerticalAlignment.Center, Children = { status, progress }
        };
        var footer = Card(Row(new Grid(), feedback, RustyUi.Toolbar(cancel, convert)));
        footer.Padding = new Thickness(8, 10, 14, 10);
        var layout = new Grid { RowSpacing = 12 };
        layout.RowDefinitions.Add(new RowDefinition());
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        Grid.SetRow(footer, 1);
        layout.Children.Add(new ScrollViewer { Content = panels, HorizontalScrollMode = ScrollMode.Disabled });
        layout.Children.Add(footer);
        layout.SizeChanged += (_, args) => rows.MaxHeight = Math.Clamp(args.NewSize.Height - 336, 206, 850);
        RefreshQueue();
        AddPage("Convert videos", "\uE714", layout, commands: add);
        var history = new Grid();
        history.Children.Add(savedEmpty);
        history.Children.Add(savedPanel);
        AddPage("Saved files", "\uE8B7", history, commands: ActionButton("Clear list", () =>
        {
            saved.Items.Clear();
            savedPanel.Visibility = Visibility.Collapsed;
            savedEmpty.Visibility = Visibility.Visible;
            return Task.CompletedTask;
        }));
    }
}

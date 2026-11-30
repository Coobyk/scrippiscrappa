using System.Collections.ObjectModel;
using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Scrippiscrappa.Engine;
using Scrippiscrappa.WinUI.Models;
using Scrippiscrappa.WinUI.Services;
using Windows.Graphics;
using Windows.Storage.Pickers;

namespace Scrippiscrappa.WinUI;

public sealed partial class MainWindow : Window
{
    private const int MaxLogRows = 5000;

    private readonly ObservableCollection<CrawlLogRow> _logRows = new();
    private readonly ObservableCollection<TransferRow> _transfers = new();
    private readonly Dictionary<string, TransferRow> _transferLookup = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<string> _archiveLines = new();

    private EngineProcess? _engine;
    private Task? _consumerTask;
    private FinishedEvent? _lastFinished;
    private string? _currentDomain;
    private bool _cancelRequested;
    private bool _isClosing;
    private bool _loadingSettings = true;
    private bool _terminalStatusSet;

    public MainWindow()
    {
        InitializeComponent();

        LogList.ItemsSource = _logRows;
        TransfersList.ItemsSource = _transfers;
        Closed += MainWindow_Closed;

        AppWindow.Resize(new SizeInt32(1360, 980));
        TrySetIcon();
        LoadSettings();
        UpdateEngineNotice();
    }

    private static string DefaultOutputFolder()
    {
        return Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            "Downloads",
            "scrippiscrappa");
    }

    private void TrySetIcon()
    {
        try
        {
            var iconPath = Path.Combine(AppContext.BaseDirectory, "Assets", "AppIcon.ico");
            if (File.Exists(iconPath))
            {
                AppWindow.SetIcon(iconPath);
            }
        }
        catch (Exception)
        {
        }
    }

    private void LoadSettings()
    {
        _loadingSettings = true;
        var settings = SettingsService.Load();

        UrlTextBox.Text = settings.Url;
        OutputTextBox.Text = string.IsNullOrWhiteSpace(settings.OutputFolder)
            ? DefaultOutputFolder()
            : settings.OutputFolder;
        ConnectionsNumberBox.Value = Math.Clamp(settings.Connections, 1, 64);
        DepthNumberBox.Value = Math.Clamp(settings.Depth, 0, 999);
        RetriesNumberBox.Value = Math.Clamp(settings.Retries, 1, 100);
        SubdomainsTextBox.Text = settings.Subdomains;
        CommonToggle.IsOn = settings.CommonFiles;
        EthicalToggle.IsOn = settings.Ethical;
        ScrapemapToggle.IsOn = settings.Scrapemap;
        NoLimitsToggle.IsOn = settings.NoLimits;
        RateLimit404Toggle.IsOn = settings.RateLimit404;
        ZipToggle.IsOn = settings.ZipArchive;
        SevenZipToggle.IsOn = settings.SevenZipArchive;
        ThemeToggle.IsOn = settings.DarkTheme;
        ApplyTheme();

        _loadingSettings = false;
    }

    private AppSettings CollectSettings()
    {
        return new AppSettings
        {
            Url = UrlTextBox.Text.Trim(),
            OutputFolder = OutputTextBox.Text.Trim(),
            Connections = ConnectionsNumberBox.Value,
            Depth = DepthNumberBox.Value,
            Retries = RetriesNumberBox.Value,
            Subdomains = SubdomainsTextBox.Text.Trim(),
            CommonFiles = CommonToggle.IsOn,
            Ethical = EthicalToggle.IsOn,
            Scrapemap = ScrapemapToggle.IsOn,
            NoLimits = NoLimitsToggle.IsOn,
            RateLimit404 = RateLimit404Toggle.IsOn,
            ZipArchive = ZipToggle.IsOn,
            SevenZipArchive = SevenZipToggle.IsOn,
            DarkTheme = ThemeToggle.IsOn,
        };
    }

    private void SaveSettings()
    {
        SettingsService.Save(CollectSettings());
    }

    private void UpdateEngineNotice()
    {
        EngineInfoBar.IsOpen = EngineLocator.FindEngine() is null;
    }

    private void ApplyTheme()
    {
        var dark = ThemeToggle.IsOn;
        RootGrid.RequestedTheme = dark ? ElementTheme.Dark : ElementTheme.Light;
        ApplyTitleBarTheme(dark);
    }

    private void ApplyTitleBarTheme(bool dark)
    {
        var titleBar = AppWindow.TitleBar;
        if (!dark)
        {
            titleBar.BackgroundColor = null;
            titleBar.ForegroundColor = null;
            titleBar.InactiveBackgroundColor = null;
            titleBar.InactiveForegroundColor = null;
            titleBar.ButtonBackgroundColor = null;
            titleBar.ButtonForegroundColor = null;
            titleBar.ButtonHoverBackgroundColor = null;
            titleBar.ButtonHoverForegroundColor = null;
            titleBar.ButtonPressedBackgroundColor = null;
            titleBar.ButtonPressedForegroundColor = null;
            return;
        }

        var background = Microsoft.UI.ColorHelper.FromArgb(255, 32, 32, 32);
        var hover = Microsoft.UI.ColorHelper.FromArgb(255, 58, 58, 58);
        var pressed = Microsoft.UI.ColorHelper.FromArgb(255, 69, 69, 69);
        var foreground = Microsoft.UI.ColorHelper.FromArgb(255, 255, 255, 255);
        var inactiveForeground = Microsoft.UI.ColorHelper.FromArgb(255, 160, 160, 160);

        titleBar.BackgroundColor = background;
        titleBar.ForegroundColor = foreground;
        titleBar.InactiveBackgroundColor = background;
        titleBar.InactiveForegroundColor = inactiveForeground;
        titleBar.ButtonBackgroundColor = background;
        titleBar.ButtonForegroundColor = foreground;
        titleBar.ButtonHoverBackgroundColor = hover;
        titleBar.ButtonHoverForegroundColor = foreground;
        titleBar.ButtonPressedBackgroundColor = pressed;
        titleBar.ButtonPressedForegroundColor = foreground;
    }

    private void ThemeToggle_Toggled(object sender, RoutedEventArgs e)
    {
        ApplyTheme();
        if (!_loadingSettings)
        {
            SaveSettings();
        }
    }

    private async void BrowseButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var picker = new FolderPicker
            {
                SuggestedStartLocation = PickerLocationId.Downloads,
            };
            picker.FileTypeFilter.Add("*");

            var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(this);
            WinRT.Interop.InitializeWithWindow.Initialize(picker, hwnd);

            var folder = await picker.PickSingleFolderAsync();
            if (folder is not null)
            {
                OutputTextBox.Text = folder.Path;
                SaveSettings();
            }
        }
        catch (Exception ex)
        {
            ShowMessage(InfoBarSeverity.Error, "Folder picker failed", ex.Message);
        }
    }

    private void StartButton_Click(object sender, RoutedEventArgs e)
    {
        if (_engine is not null)
        {
            return;
        }

        if (!TryBuildOptions(out var options, out var validationError))
        {
            ShowMessage(InfoBarSeverity.Warning, "Check the crawl settings", validationError);
            return;
        }

        var enginePath = EngineLocator.FindEngine();
        if (enginePath is null)
        {
            UpdateEngineNotice();
            ShowMessage(
                InfoBarSeverity.Error,
                "scrippiscrappa.exe was not found",
                "Run cargo build --release in the repository root, then try again.");
            return;
        }

        try
        {
            MessageInfoBar.IsOpen = false;
            ResetCrawlView();
            SaveSettings();

            var process = EngineProcess.Start(options, enginePath);
            _engine = process;
            _cancelRequested = false;
            _terminalStatusSet = false;
            _consumerTask = Task.Run(() => ConsumeEngineAsync(process));

            SetConfigurationEnabled(false);
            StartButton.IsEnabled = false;
            StopButton.IsEnabled = true;
            StatusText.Text = "starting engine";
            StatusDetailText.Text = options.Url;
        }
        catch (Exception ex)
        {
            ShowMessage(InfoBarSeverity.Error, "The engine could not be started", ex.Message);
            StatusText.Text = "error";
            StatusDetailText.Text = ex.Message;
        }
    }

    private bool TryBuildOptions(out CrawlOptions options, out string validationError)
    {
        options = new CrawlOptions
        {
            Url = string.Empty,
            OutputFolder = string.Empty,
        };
        validationError = string.Empty;

        var url = UrlTextBox.Text.Trim();
        if (url.Length == 0)
        {
            validationError = "Enter a target URL or bare domain.";
            return false;
        }

        var output = OutputTextBox.Text.Trim();
        if (output.Length == 0)
        {
            validationError = "Enter or choose an output folder.";
            return false;
        }

        if (!TryReadInteger(ConnectionsNumberBox.Value, 1, 64, "Connections", out var connections, out validationError)
            || !TryReadInteger(DepthNumberBox.Value, 0, 999, "Depth", out var depth, out validationError)
            || !TryReadInteger(RetriesNumberBox.Value, 1, 100, "Retries", out var retries, out validationError))
        {
            return false;
        }

        try
        {
            output = Path.GetFullPath(output);
        }
        catch (Exception ex) when (ex is ArgumentException or NotSupportedException or PathTooLongException)
        {
            validationError = "The output folder path is invalid.";
            return false;
        }

        var subdomains = SubdomainsTextBox.Text.Trim();
        options = new CrawlOptions
        {
            Url = url,
            OutputFolder = output,
            Connections = connections,
            Depth = depth,
            Retries = retries,
            Subdomains = subdomains.Length == 0 ? null : subdomains,
            CommonFiles = CommonToggle.IsOn,
            Ethical = EthicalToggle.IsOn,
            Scrapemap = ScrapemapToggle.IsOn,
            NoLimits = NoLimitsToggle.IsOn,
            RateLimit404 = RateLimit404Toggle.IsOn,
            ZipArchive = ZipToggle.IsOn,
            SevenZipArchive = SevenZipToggle.IsOn,
        };
        return true;
    }

    private static bool TryReadInteger(
        double value,
        int minimum,
        int maximum,
        string label,
        out int result,
        out string error)
    {
        result = 0;
        error = string.Empty;
        if (!double.IsFinite(value) || value % 1 != 0 || value < minimum || value > maximum)
        {
            error = $"{label} must be a whole number between {minimum} and {maximum}.";
            return false;
        }

        result = (int)value;
        return true;
    }

    private async void StopButton_Click(object sender, RoutedEventArgs e)
    {
        var engine = _engine;
        if (engine is null)
        {
            return;
        }

        _cancelRequested = true;
        StopButton.IsEnabled = false;
        StatusText.Text = "cancelling";
        StatusDetailText.Text = "waiting for the engine to finish in-flight work";
        await engine.RequestCancelAsync();
    }

    private async Task ConsumeEngineAsync(EngineProcess process)
    {
        var batch = new List<EngineEvent>();
        var lastFlush = Stopwatch.GetTimestamp();

        try
        {
            await foreach (var engineEvent in process.ReadEventsAsync())
            {
                batch.Add(engineEvent);
                var flushDue = Stopwatch.GetElapsedTime(lastFlush).TotalMilliseconds >= 120;
                var important = engineEvent is PhaseEvent or StartedEvent or FinishedEvent or FatalEngineEvent;
                if (batch.Count >= 80 || flushDue || important)
                {
                    FlushBatch(batch);
                    lastFlush = Stopwatch.GetTimestamp();
                    await Task.Yield();
                }
            }
        }
        catch (Exception ex) when (ex is IOException or InvalidOperationException or ObjectDisposedException)
        {
            if (!_isClosing)
            {
                DispatcherQueue.TryEnqueue(() => ProcessFatal(
                    new FatalEngineEvent
                    {
                        Type = "fatal",
                        Message = ex.Message,
                        ExitCode = process.SafeExitCode(),
                    }));
            }
        }
        finally
        {
            FlushBatch(batch);
            DispatcherQueue.TryEnqueue(() => EngineConsumptionCompleted(process));
        }
    }

    private void FlushBatch(List<EngineEvent> batch)
    {
        if (batch.Count == 0)
        {
            return;
        }

        var copy = batch.ToArray();
        batch.Clear();
        DispatcherQueue.TryEnqueue(() => ProcessEventBatch(copy));
    }

    private void ProcessEventBatch(IReadOnlyList<EngineEvent> events)
    {
        if (_isClosing)
        {
            return;
        }

        foreach (var engineEvent in events)
        {
            switch (engineEvent)
            {
                case PhaseEvent phase:
                    ProcessPhase(phase);
                    break;
                case StartedEvent started:
                    ProcessStarted(started);
                    break;
                case ItemEvent item:
                    ProcessItem(item);
                    break;
                case ProgressEvent progress:
                    ProcessProgress(progress);
                    break;
                case TransferEvent transfer:
                    ProcessTransfer(transfer);
                    break;
                case MapWrittenEvent mapWritten:
                    ProcessMapWritten(mapWritten);
                    break;
                case ArchiveEvent archive:
                    ProcessArchive(archive);
                    break;
                case FinishedEvent finished:
                    ProcessFinished(finished);
                    break;
                case FatalEngineEvent fatal:
                    ProcessFatal(fatal);
                    break;
            }
        }
    }

    private void ProcessPhase(PhaseEvent phaseEvent)
    {
        switch (phaseEvent.Phase)
        {
            case "canonicalizing":
                StatusText.Text = "canonicalizing";
                StatusDetailText.Text = "resolving the canonical start URL";
                PhaseInfoBar.IsOpen = false;
                break;
            case "crawling":
                StatusText.Text = _cancelRequested
                    ? "cancelling"
                    : string.IsNullOrEmpty(_currentDomain) ? "crawling" : $"crawling {_currentDomain}";
                PhaseInfoBar.IsOpen = false;
                break;
            case "retrying":
                PhaseInfoBar.Severity = InfoBarSeverity.Warning;
                PhaseInfoBar.Title = "Retrying failed requests";
                PhaseInfoBar.Message = phaseEvent.RetryCount is null
                    ? "The engine is retrying transient failures."
                    : $"Retry pass {phaseEvent.RetryCount} is in progress.";
                PhaseInfoBar.IsOpen = true;
                StatusText.Text = "retrying";
                break;
            case "writing_map":
                PhaseInfoBar.Severity = InfoBarSeverity.Informational;
                PhaseInfoBar.Title = "Writing scrapemap";
                PhaseInfoBar.Message = "The manifest and hash tree are being written.";
                PhaseInfoBar.IsOpen = true;
                StatusText.Text = "writing scrapemap";
                break;
            case "archiving":
                PhaseInfoBar.Severity = InfoBarSeverity.Informational;
                PhaseInfoBar.Title = "Archiving output";
                PhaseInfoBar.Message = "Archive creation is in progress.";
                PhaseInfoBar.IsOpen = true;
                StatusText.Text = "archiving";
                break;
        }
    }

    private void ProcessStarted(StartedEvent started)
    {
        _currentDomain = started.Domain;
        StatusText.Text = _cancelRequested ? "cancelling" : $"crawling {started.Domain}";
        StatusDetailText.Text = $"{started.StartUrl} · subdomains {started.SubdomainsLabel}";
    }

    private void ProcessItem(ItemEvent item)
    {
        RemoveTransfer(item.Url);

        var glyph = item.Outcome switch
        {
            "downloaded" => "↓",
            "skipped" => "↷",
            _ => "✕",
        };
        var detail = item.Outcome == "downloaded"
            ? Formatting.FormatSize(item.Size)
            : string.IsNullOrWhiteSpace(item.Reason) ? item.Outcome : item.Reason!;
        if (item.IsRetryRecovery)
        {
            detail += " · recovered";
        }

        var displayUrl = item.Url;
        if (!string.IsNullOrWhiteSpace(item.FinalUrl)
            && !string.Equals(item.Url, item.FinalUrl, StringComparison.OrdinalIgnoreCase))
        {
            displayUrl = $"{item.Url} → {item.FinalUrl}";
        }

        AddLogRow(new CrawlLogRow
        {
            Glyph = glyph,
            Status = item.Status,
            StatusText = item.Status?.ToString() ?? "—",
            UrlType = item.UrlType,
            UrlDisplay = CrawlLogRow.MiddleTruncate(displayUrl, 86),
            Detail = detail,
            Outcome = item.Outcome,
        });
    }

    private void ProcessProgress(ProgressEvent progress)
    {
        SavedValue.Text = Formatting.FormatCount(progress.Downloaded);
        QueuedValue.Text = Formatting.FormatCount(progress.Queued);
        ActiveValue.Text = Formatting.FormatCount(progress.Active);
        ErrorsValue.Text = Formatting.FormatCount(progress.Failed);
        SkippedValue.Text = Formatting.FormatCount(progress.Skipped);
        BytesValue.Text = Formatting.FormatSize(progress.Bytes);
        RateValue.Text = Formatting.FormatRate(progress.BytesPerSec);
        FilesRateValue.Text = progress.FilesPerSec.ToString("0.0");
        ElapsedValue.Text = Formatting.FormatElapsed(progress.ElapsedSecs);

        var denominator = progress.Downloaded + progress.Queued;
        if (denominator <= 1)
        {
            OverallProgress.IsIndeterminate = true;
            OverallPercentText.Text = "…";
        }
        else
        {
            var percent = Math.Clamp(progress.Downloaded * 100.0 / denominator, 0, 100);
            OverallProgress.IsIndeterminate = false;
            OverallProgress.Value = percent;
            OverallPercentText.Text = $"{percent:0}%";
        }
    }

    private void ProcessTransfer(TransferEvent transfer)
    {
        if (transfer.Finished)
        {
            RemoveTransfer(transfer.Url);
            return;
        }

        if (!_transferLookup.TryGetValue(transfer.Url, out var row))
        {
            row = new TransferRow(transfer.Url);
            _transferLookup[transfer.Url] = row;
            _transfers.Add(row);
        }

        row.Update(transfer.Received, transfer.Total);
        UpdateTransferCount();
    }

    private void ProcessMapWritten(MapWrittenEvent mapWritten)
    {
        PhaseInfoBar.Severity = InfoBarSeverity.Success;
        PhaseInfoBar.Title = "Scrapemap written";
        PhaseInfoBar.Message = $"{mapWritten.Path} · {Formatting.FormatSize(mapWritten.Size)}";
        PhaseInfoBar.IsOpen = true;
        AddLogRow(CrawlLogRow.System(
            "map",
            mapWritten.Path,
            $"{Formatting.FormatSize(mapWritten.Size)} · manifest {ShortHash(mapWritten.ManifestHash)}"));
    }

    private void ProcessArchive(ArchiveEvent archive)
    {
        var line = archive.Ok
            ? $"{archive.Kind}: {archive.ArchiveName} ({Formatting.FormatSize(archive.Size ?? 0)})"
            : $"{archive.Kind}: {archive.ArchiveName} failed — {archive.Error}";
        _archiveLines.Add(line);
        AddLogRow(CrawlLogRow.System("arch", archive.ArchiveName, archive.Ok ? "archive written" : archive.Error ?? "archive failed"));
    }

    private void ProcessFinished(FinishedEvent finished)
    {
        _lastFinished = finished;
        _terminalStatusSet = true;
        ClearTransfers();
        TransferSection.Visibility = Visibility.Collapsed;
        PhaseInfoBar.IsOpen = false;

        OverallProgress.IsIndeterminate = false;
        OverallProgress.Value = finished.Cancelled ? OverallProgress.Value : 100;
        OverallPercentText.Text = finished.Cancelled ? OverallPercentText.Text : "100%";

        StatusText.Text = finished.Cancelled ? "cancelled" : "done";
        StatusDetailText.Text = finished.Cancelled
            ? "the crawl was stopped gracefully"
            : $"finished {finished.Domain} in {Formatting.FormatElapsed(finished.ElapsedSecs)}";

        ShowCompletion(finished);
    }

    private void ProcessFatal(FatalEngineEvent fatal)
    {
        _terminalStatusSet = true;
        StatusText.Text = "error";
        StatusDetailText.Text = FirstLine(fatal.Message);
        PhaseInfoBar.IsOpen = false;
        ShowMessage(InfoBarSeverity.Error, "The engine exited unexpectedly", fatal.Message);
    }

    private void ShowCompletion(FinishedEvent finished)
    {
        CompletionTitle.Text = finished.Cancelled ? "Crawl cancelled" : "Crawl complete";
        var statusCounts = finished.StatusCounts.Count == 0
            ? "no status counts"
            : string.Join(" · ", finished.StatusCounts.OrderBy(pair => pair.Key).Select(pair => $"{pair.Key} ×{pair.Value}"));
        CompletionStats.Text =
            $"{Formatting.FormatCount(finished.Downloaded)} downloaded · " +
            $"{Formatting.FormatCount(finished.Failed)} failed · " +
            $"{Formatting.FormatCount(finished.Skipped)} skipped · " +
            $"{Formatting.FormatSize(finished.Bytes)} · " +
            $"{Formatting.FormatElapsed(finished.ElapsedSecs)} · {statusCounts}";
        var outputText = $"output: {NormalizeDisplayPath(finished.OutputDir)}";
        CompletionOutput.Text = outputText;
        ToolTipService.SetToolTip(CompletionOutput, outputText);

        if (!string.IsNullOrWhiteSpace(finished.ScrapemapPath))
        {
            CompletionMap.Text =
                $"scrapemap: {NormalizeDisplayPath(finished.ScrapemapPath)} · manifest {ShortHash(finished.ManifestHash)}" +
                (string.IsNullOrWhiteSpace(finished.TreeHash) ? string.Empty : $" · tree {ShortHash(finished.TreeHash)}");
            ToolTipService.SetToolTip(CompletionMap, CompletionMap.Text);
            CompletionMap.Visibility = Visibility.Visible;
        }
        else
        {
            CompletionMap.Visibility = Visibility.Collapsed;
        }

        if (_archiveLines.Count > 0)
        {
            CompletionArchives.Text = "archives: " + string.Join(" · ", _archiveLines);
            CompletionArchives.Visibility = Visibility.Visible;
        }
        else
        {
            CompletionArchives.Visibility = Visibility.Collapsed;
        }

        var hasFailures = finished.FailedUrls.Count > 0;
        CompletionFailedHeader.Visibility = hasFailures ? Visibility.Visible : Visibility.Collapsed;
        FailedUrlsList.Visibility = hasFailures ? Visibility.Visible : Visibility.Collapsed;
        FailedUrlsList.ItemsSource = hasFailures ? finished.FailedUrls : null;
        CompletionPanel.Visibility = Visibility.Visible;
    }

    private void EngineConsumptionCompleted(EngineProcess process)
    {
        process.Dispose();
        if (ReferenceEquals(_engine, process))
        {
            _engine = null;
        }

        if (_isClosing)
        {
            return;
        }

        if (!_terminalStatusSet)
        {
            StatusText.Text = "error";
            StatusDetailText.Text = "the engine output ended before a final event was received";
        }

        SetConfigurationEnabled(true);
        StartButton.IsEnabled = true;
        StopButton.IsEnabled = false;
        _cancelRequested = false;
        _consumerTask = null;
    }

    private void ResetCrawlView()
    {
        _logRows.Clear();
        ClearTransfers();
        _archiveLines.Clear();
        _lastFinished = null;
        _currentDomain = null;
        CompletionPanel.Visibility = Visibility.Collapsed;
        TransferSection.Visibility = Visibility.Visible;
        FailedUrlsList.ItemsSource = null;

        SavedValue.Text = "0";
        QueuedValue.Text = "0";
        ActiveValue.Text = "0";
        ErrorsValue.Text = "0";
        SkippedValue.Text = "0";
        BytesValue.Text = "0 B";
        RateValue.Text = "0 B/s";
        FilesRateValue.Text = "0";
        ElapsedValue.Text = "00:00";
        OverallProgress.IsIndeterminate = true;
        OverallProgress.Value = 0;
        OverallPercentText.Text = "…";
    }

    private void SetConfigurationEnabled(bool enabled)
    {
        UrlTextBox.IsEnabled = enabled;
        OutputTextBox.IsEnabled = enabled;
        BrowseButton.IsEnabled = enabled;
        ConnectionsNumberBox.IsEnabled = enabled;
        DepthNumberBox.IsEnabled = enabled;
        RetriesNumberBox.IsEnabled = enabled;
        SubdomainsTextBox.IsEnabled = enabled;
        CommonToggle.IsEnabled = enabled;
        EthicalToggle.IsEnabled = enabled;
        ScrapemapToggle.IsEnabled = enabled;
        NoLimitsToggle.IsEnabled = enabled;
        RateLimit404Toggle.IsEnabled = enabled;
        ZipToggle.IsEnabled = enabled;
        SevenZipToggle.IsEnabled = enabled;
    }

    private void AddLogRow(CrawlLogRow row)
    {
        while (_logRows.Count >= MaxLogRows)
        {
            _logRows.RemoveAt(0);
        }

        _logRows.Add(row);
    }

    private void RemoveTransfer(string url)
    {
        if (_transferLookup.Remove(url, out var row))
        {
            _transfers.Remove(row);
            UpdateTransferCount();
        }
    }

    private void ClearTransfers()
    {
        _transferLookup.Clear();
        _transfers.Clear();
        UpdateTransferCount();
    }

    private void UpdateTransferCount()
    {
        TransferCountText.Text = _transfers.Count == 0 ? "none" : _transfers.Count.ToString();
    }

    private void ShowMessage(InfoBarSeverity severity, string title, string message)
    {
        MessageInfoBar.Severity = severity;
        MessageInfoBar.Title = title;
        MessageInfoBar.Message = message;
        MessageInfoBar.IsOpen = true;
    }

    private void OpenOutputButton_Click(object sender, RoutedEventArgs e)
    {
        var outputDir = NormalizeDisplayPath(_lastFinished?.OutputDir);
        if (string.IsNullOrWhiteSpace(outputDir))
        {
            return;
        }

        if (!Directory.Exists(outputDir))
        {
            ShowMessage(InfoBarSeverity.Warning, "Output folder not found", outputDir);
            return;
        }

        Process.Start(new ProcessStartInfo
        {
            FileName = "explorer.exe",
            Arguments = $"\"{outputDir}\"",
            UseShellExecute = true,
        });
    }

    private static string NormalizeDisplayPath(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            return string.Empty;
        }

        return path.StartsWith(@"\\?\", StringComparison.Ordinal) ? path[4..] : path;
    }

    private static string ShortHash(string? hash)
    {
        return string.IsNullOrWhiteSpace(hash)
            ? "—"
            : hash.Length <= 12 ? hash : hash[..12];
    }

    private static string FirstLine(string value)
    {
        var normalized = value.Replace('\r', '\n');
        var firstLine = normalized.Split('\n', StringSplitOptions.RemoveEmptyEntries).FirstOrDefault();
        return string.IsNullOrWhiteSpace(firstLine) ? value : firstLine;
    }

    private void MainWindow_Closed(object sender, WindowEventArgs args)
    {
        _isClosing = true;
        SaveSettings();

        var engine = _engine;
        if (engine is null)
        {
            return;
        }

        try
        {
            engine.RequestCancelAsync().GetAwaiter().GetResult();
            if (!engine.WaitForExitAsync(TimeSpan.FromSeconds(5)).GetAwaiter().GetResult())
            {
                engine.KillIfRunning();
            }
        }
        catch (Exception)
        {
            engine.KillIfRunning();
        }
        finally
        {
            engine.Dispose();
            _engine = null;
        }
    }
}

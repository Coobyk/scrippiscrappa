using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Text;

namespace Scrippiscrappa.Engine;

public sealed class EngineProcess : IDisposable
{
    private readonly Process _process;
    private readonly Task<string> _stderrTask;
    private bool _cancelRequested;
    private bool _disposed;

    private EngineProcess(Process process, Task<string> stderrTask)
    {
        _process = process;
        _stderrTask = stderrTask;
    }

    public bool SawFinishedEvent { get; private set; }

    public static EngineProcess Start(CrawlOptions options, string enginePath)
    {
        var startInfo = new ProcessStartInfo
        {
            FileName = enginePath,
            UseShellExecute = false,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            CreateNoWindow = true,
            StandardOutputEncoding = Encoding.UTF8,
            StandardErrorEncoding = Encoding.UTF8,
        };

        startInfo.ArgumentList.Add(options.Url);
        startInfo.ArgumentList.Add("--json");
        startInfo.ArgumentList.Add("-c");
        startInfo.ArgumentList.Add(options.Connections.ToString());
        startInfo.ArgumentList.Add("-d");
        startInfo.ArgumentList.Add(options.Depth.ToString());
        startInfo.ArgumentList.Add("-r");
        startInfo.ArgumentList.Add(options.Retries.ToString());
        startInfo.ArgumentList.Add("-o");
        startInfo.ArgumentList.Add(options.OutputFolder);

        if (!string.IsNullOrWhiteSpace(options.Subdomains))
        {
            startInfo.ArgumentList.Add($"--subdomains={options.Subdomains.Trim()}");
        }

        if (options.NoLimits)
        {
            startInfo.ArgumentList.Add("--no-limits");
        }

        if (options.ZipArchive)
        {
            startInfo.ArgumentList.Add("--zip");
        }

        if (options.SevenZipArchive)
        {
            startInfo.ArgumentList.Add("-z");
        }

        if (options.CommonFiles)
        {
            startInfo.ArgumentList.Add("--common");
        }

        if (options.Ethical)
        {
            startInfo.ArgumentList.Add("--ethical");
        }

        if (options.Scrapemap)
        {
            startInfo.ArgumentList.Add("--scrapemap");
        }

        if (options.RateLimit404)
        {
            startInfo.ArgumentList.Add("--rate-limit-404");
        }

        var process = new Process
        {
            StartInfo = startInfo,
            EnableRaisingEvents = true,
        };

        if (!process.Start())
        {
            process.Dispose();
            throw new InvalidOperationException("The scrippiscrappa engine process could not be started.");
        }

        var stderrTask = process.StandardError.ReadToEndAsync();
        return new EngineProcess(process, stderrTask);
    }

    public async IAsyncEnumerable<EngineEvent> ReadEventsAsync(
        [EnumeratorCancellation] CancellationToken cancellationToken = default)
    {
        while (true)
        {
            string? line;
            try
            {
                line = await _process.StandardOutput.ReadLineAsync(cancellationToken).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                yield break;
            }

            if (line is null)
            {
                break;
            }

            var engineEvent = EngineEventParser.Parse(line);
            if (engineEvent is null)
            {
                continue;
            }

            if (engineEvent is FinishedEvent)
            {
                SawFinishedEvent = true;
            }

            yield return engineEvent;
        }

        try
        {
            await _process.WaitForExitAsync(CancellationToken.None).ConfigureAwait(false);
        }
        catch (InvalidOperationException)
        {
        }

        var stderr = await ReadStandardErrorAsync().ConfigureAwait(false);
        var exitCode = SafeExitCode();
        if (!SawFinishedEvent)
        {
            var message = string.IsNullOrWhiteSpace(stderr)
                ? $"The engine exited without emitting a finished event (exit code {exitCode?.ToString() ?? "unknown"})."
                : stderr.Trim();
            yield return new FatalEngineEvent
            {
                Type = "fatal",
                Message = message,
                ExitCode = exitCode,
            };
        }
    }

    public async Task RequestCancelAsync()
    {
        if (_cancelRequested || _process.HasExited)
        {
            return;
        }

        _cancelRequested = true;
        try
        {
            await _process.StandardInput.WriteLineAsync("cancel").ConfigureAwait(false);
            await _process.StandardInput.FlushAsync().ConfigureAwait(false);
        }
        catch (IOException)
        {
        }
        catch (InvalidOperationException)
        {
        }
    }

    public async Task<bool> WaitForExitAsync(TimeSpan timeout)
    {
        using var timeoutSource = new CancellationTokenSource(timeout);
        try
        {
            await _process.WaitForExitAsync(timeoutSource.Token).ConfigureAwait(false);
            return true;
        }
        catch (OperationCanceledException)
        {
            return false;
        }
        catch (InvalidOperationException)
        {
            return true;
        }
    }

    public async Task<string> ReadStandardErrorAsync()
    {
        try
        {
            return await _stderrTask.ConfigureAwait(false);
        }
        catch (Exception ex) when (ex is IOException or InvalidOperationException or ObjectDisposedException)
        {
            return string.Empty;
        }
    }

    public int? SafeExitCode()
    {
        try
        {
            return _process.HasExited ? _process.ExitCode : null;
        }
        catch (InvalidOperationException)
        {
            return null;
        }
    }

    public void KillIfRunning()
    {
        try
        {
            if (!_process.HasExited)
            {
                _process.Kill(entireProcessTree: true);
            }
        }
        catch (InvalidOperationException)
        {
        }
        catch (System.ComponentModel.Win32Exception)
        {
        }
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _process.Dispose();
    }
}

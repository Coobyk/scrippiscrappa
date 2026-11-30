using System.Text.Json;

namespace Scrippiscrappa.Engine;

public abstract record EngineEvent
{
    public required string Type { get; init; }
}

public sealed record PhaseEvent : EngineEvent
{
    public required string Phase { get; init; }
    public long? RetryCount { get; init; }
}

public sealed record StartedEvent : EngineEvent
{
    public required string StartUrl { get; init; }
    public required string Domain { get; init; }
    public required string SubdomainsLabel { get; init; }
    public required string OutDir { get; init; }
}

public sealed record ItemEvent : EngineEvent
{
    public required string Url { get; init; }
    public string? FinalUrl { get; init; }
    public long? Status { get; init; }
    public long Size { get; init; }
    public required string UrlType { get; init; }
    public required string Outcome { get; init; }
    public string? Reason { get; init; }
    public bool IsRetryRecovery { get; init; }
}

public sealed record ProgressEvent : EngineEvent
{
    public long Downloaded { get; init; }
    public long Queued { get; init; }
    public long Active { get; init; }
    public long Failed { get; init; }
    public long Skipped { get; init; }
    public long Bytes { get; init; }
    public double ElapsedSecs { get; init; }
    public double FilesPerSec { get; init; }
    public double BytesPerSec { get; init; }
}

public sealed record TransferEvent : EngineEvent
{
    public required string Url { get; init; }
    public long Received { get; init; }
    public long? Total { get; init; }
    public bool Finished { get; init; }
}

public sealed record MapWrittenEvent : EngineEvent
{
    public required string Path { get; init; }
    public long Size { get; init; }
    public string? ManifestHash { get; init; }
    public string? TreeHash { get; init; }
}

public sealed record ArchiveEvent : EngineEvent
{
    public required string Kind { get; init; }
    public required string ArchiveName { get; init; }
    public bool Ok { get; init; }
    public long? Size { get; init; }
    public string? Error { get; init; }
}

public sealed record FinishedEvent : EngineEvent
{
    public required string StartUrl { get; init; }
    public required string Domain { get; init; }
    public required string OutputDir { get; init; }
    public double ElapsedSecs { get; init; }
    public long Downloaded { get; init; }
    public long Failed { get; init; }
    public long Skipped { get; init; }
    public long Bytes { get; init; }
    public bool Cancelled { get; init; }
    public IReadOnlyDictionary<string, long> StatusCounts { get; init; } =
        new Dictionary<string, long>();
    public IReadOnlyList<string> FailedUrls { get; init; } = Array.Empty<string>();
    public string? ScrapemapPath { get; init; }
    public string? ManifestHash { get; init; }
    public string? TreeHash { get; init; }
}

public sealed record FatalEngineEvent : EngineEvent
{
    public required string Message { get; init; }
    public int? ExitCode { get; init; }
}

public static class EngineEventParser
{
    public static EngineEvent? Parse(string line)
    {
        if (string.IsNullOrWhiteSpace(line))
        {
            return null;
        }

        try
        {
            using var document = JsonDocument.Parse(line);
            var root = document.RootElement;
            var type = GetString(root, "type");
            return type switch
            {
                "phase" => new PhaseEvent
                {
                    Type = type,
                    Phase = GetString(root, "phase") ?? string.Empty,
                    RetryCount = GetInt64OrNull(root, "retry_count"),
                },
                "started" => new StartedEvent
                {
                    Type = type,
                    StartUrl = GetString(root, "start_url") ?? string.Empty,
                    Domain = GetString(root, "domain") ?? string.Empty,
                    SubdomainsLabel = GetString(root, "subdomains_label") ?? string.Empty,
                    OutDir = GetString(root, "out_dir") ?? string.Empty,
                },
                "item" => new ItemEvent
                {
                    Type = type,
                    Url = GetString(root, "url") ?? string.Empty,
                    FinalUrl = GetString(root, "final_url"),
                    Status = GetInt64OrNull(root, "status"),
                    Size = GetInt64(root, "size"),
                    UrlType = GetString(root, "url_type") ?? "other",
                    Outcome = GetString(root, "outcome") ?? "failed",
                    Reason = GetString(root, "reason"),
                    IsRetryRecovery = GetBool(root, "is_retry_recovery"),
                },
                "progress" => new ProgressEvent
                {
                    Type = type,
                    Downloaded = GetInt64(root, "downloaded"),
                    Queued = GetInt64(root, "queued"),
                    Active = GetInt64(root, "active"),
                    Failed = GetInt64(root, "failed"),
                    Skipped = GetInt64(root, "skipped"),
                    Bytes = GetInt64(root, "bytes"),
                    ElapsedSecs = GetDouble(root, "elapsed_secs"),
                    FilesPerSec = GetDouble(root, "files_per_sec"),
                    BytesPerSec = GetDouble(root, "bytes_per_sec"),
                },
                "transfer" => new TransferEvent
                {
                    Type = type,
                    Url = GetString(root, "url") ?? string.Empty,
                    Received = GetInt64(root, "received"),
                    Total = GetInt64OrNull(root, "total"),
                    Finished = GetBool(root, "finished"),
                },
                "map_written" => new MapWrittenEvent
                {
                    Type = type,
                    Path = GetString(root, "path") ?? string.Empty,
                    Size = GetInt64(root, "size"),
                    ManifestHash = GetString(root, "manifest_hash"),
                    TreeHash = GetString(root, "tree_hash"),
                },
                "archive" => new ArchiveEvent
                {
                    Type = type,
                    Kind = GetString(root, "kind") ?? string.Empty,
                    ArchiveName = GetString(root, "archive_name") ?? string.Empty,
                    Ok = GetBool(root, "ok"),
                    Size = GetInt64OrNull(root, "size"),
                    Error = GetString(root, "error"),
                },
                "finished" => ParseFinished(root, type),
                _ => null,
            };
        }
        catch (JsonException)
        {
            return null;
        }
    }

    private static FinishedEvent ParseFinished(JsonElement root, string type)
    {
        var statusCounts = new Dictionary<string, long>(StringComparer.Ordinal);
        if (root.TryGetProperty("status_counts", out var counts) && counts.ValueKind == JsonValueKind.Object)
        {
            foreach (var property in counts.EnumerateObject())
            {
                if (property.Value.TryGetInt64(out var count))
                {
                    statusCounts[property.Name] = count;
                }
            }
        }

        var failedUrls = new List<string>();
        if (root.TryGetProperty("failed_urls", out var failures) && failures.ValueKind == JsonValueKind.Array)
        {
            foreach (var item in failures.EnumerateArray())
            {
                if (item.ValueKind == JsonValueKind.String)
                {
                    failedUrls.Add(item.GetString() ?? string.Empty);
                }
            }
        }

        return new FinishedEvent
        {
            Type = type,
            StartUrl = GetString(root, "start_url") ?? string.Empty,
            Domain = GetString(root, "domain") ?? string.Empty,
            OutputDir = GetString(root, "output_dir") ?? string.Empty,
            ElapsedSecs = GetDouble(root, "elapsed_secs"),
            Downloaded = GetInt64(root, "downloaded"),
            Failed = GetInt64(root, "failed"),
            Skipped = GetInt64(root, "skipped"),
            Bytes = GetInt64(root, "bytes"),
            Cancelled = GetBool(root, "cancelled"),
            StatusCounts = statusCounts,
            FailedUrls = failedUrls,
            ScrapemapPath = GetString(root, "scrapemap_path"),
            ManifestHash = GetString(root, "manifest_hash"),
            TreeHash = GetString(root, "tree_hash"),
        };
    }

    private static string? GetString(JsonElement root, string propertyName)
    {
        return root.TryGetProperty(propertyName, out var value) && value.ValueKind == JsonValueKind.String
            ? value.GetString()
            : null;
    }

    private static long GetInt64(JsonElement root, string propertyName)
    {
        return GetInt64OrNull(root, propertyName) ?? 0;
    }

    private static long? GetInt64OrNull(JsonElement root, string propertyName)
    {
        if (!root.TryGetProperty(propertyName, out var value))
        {
            return null;
        }

        if (value.ValueKind == JsonValueKind.Number && value.TryGetInt64(out var number))
        {
            return number;
        }

        return null;
    }

    private static double GetDouble(JsonElement root, string propertyName)
    {
        return root.TryGetProperty(propertyName, out var value)
            && value.ValueKind == JsonValueKind.Number
            && value.TryGetDouble(out var number)
                ? number
                : 0;
    }

    private static bool GetBool(JsonElement root, string propertyName)
    {
        return root.TryGetProperty(propertyName, out var value) && value.ValueKind == JsonValueKind.True;
    }
}

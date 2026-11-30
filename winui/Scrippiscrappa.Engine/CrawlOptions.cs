namespace Scrippiscrappa.Engine;

public sealed class CrawlOptions
{
    public required string Url { get; init; }
    public required string OutputFolder { get; init; }
    public int Connections { get; init; } = 8;
    public int Depth { get; init; }
    public int Retries { get; init; } = 10;
    public string? Subdomains { get; init; }
    public bool CommonFiles { get; init; }
    public bool Ethical { get; init; }
    public bool Scrapemap { get; init; } = true;
    public bool NoLimits { get; init; }
    public bool RateLimit404 { get; init; }
    public bool ZipArchive { get; init; }
    public bool SevenZipArchive { get; init; }
}

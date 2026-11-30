namespace Scrippiscrappa.WinUI.Models;

public sealed class CrawlLogRow
{
    public required string Glyph { get; init; }
    public long? Status { get; init; }
    public required string StatusText { get; init; }
    public required string UrlType { get; init; }
    public required string UrlDisplay { get; init; }
    public required string Detail { get; init; }
    public required string Outcome { get; init; }

    public static CrawlLogRow System(string kind, string subject, string detail)
    {
        return new CrawlLogRow
        {
            Glyph = "•",
            Status = null,
            StatusText = "—",
            UrlType = kind,
            UrlDisplay = MiddleTruncate(subject, 86),
            Detail = detail,
            Outcome = "system",
        };
    }

    public static string MiddleTruncate(string value, int maximumLength)
    {
        if (value.Length <= maximumLength)
        {
            return value;
        }

        const string ellipsis = "…";
        var remaining = maximumLength - ellipsis.Length;
        var head = remaining / 2;
        var tail = remaining - head;
        return string.Concat(value.AsSpan(0, head), ellipsis, value.AsSpan(value.Length - tail));
    }
}

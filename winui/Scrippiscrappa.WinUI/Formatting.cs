using System.Globalization;

namespace Scrippiscrappa.WinUI;

public static class Formatting
{
    private static readonly string[] SizeUnits = ["B", "KB", "MB", "GB", "TB"];

    public static string FormatSize(long bytes)
    {
        var value = (double)bytes;
        var unit = 0;
        while (value >= 1024 && unit < SizeUnits.Length - 1)
        {
            value /= 1024;
            unit++;
        }

        return unit == 0
            ? $"{bytes} B"
            : string.Create(CultureInfo.InvariantCulture, $"{value:0.0} {SizeUnits[unit]}");
    }

    public static string FormatRate(double bytesPerSecond)
    {
        return $"{FormatSize((long)Math.Max(0, bytesPerSecond))}/s";
    }

    public static string FormatElapsed(double seconds)
    {
        var elapsed = TimeSpan.FromSeconds(Math.Max(0, seconds));
        return elapsed.TotalHours >= 1
            ? string.Create(CultureInfo.InvariantCulture, $"{(int)elapsed.TotalHours}:{elapsed.Minutes:00}:{elapsed.Seconds:00}")
            : string.Create(CultureInfo.InvariantCulture, $"{elapsed.Minutes:00}:{elapsed.Seconds:00}");
    }

    public static string FormatCount(long value)
    {
        return value.ToString("N0", CultureInfo.InvariantCulture);
    }
}

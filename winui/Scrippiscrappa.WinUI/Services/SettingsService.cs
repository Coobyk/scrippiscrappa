using System.Text.Json;

namespace Scrippiscrappa.WinUI.Services;

public sealed class AppSettings
{
    public string Url { get; set; } = string.Empty;
    public string OutputFolder { get; set; } = string.Empty;
    public double Connections { get; set; } = 8;
    public double Depth { get; set; }
    public double Retries { get; set; } = 10;
    public string Subdomains { get; set; } = string.Empty;
    public bool CommonFiles { get; set; }
    public bool Ethical { get; set; }
    public bool Scrapemap { get; set; } = true;
    public bool NoLimits { get; set; }
    public bool RateLimit404 { get; set; }
    public bool ZipArchive { get; set; }
    public bool SevenZipArchive { get; set; }
    public bool DarkTheme { get; set; } = true;
}

public static class SettingsService
{
    private static readonly JsonSerializerOptions SerializerOptions = new() { WriteIndented = true };

    public static string SettingsDirectory { get; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "scrippiscrappa-winui");

    public static string SettingsPath { get; } = Path.Combine(SettingsDirectory, "settings.json");

    public static AppSettings Load()
    {
        try
        {
            if (!File.Exists(SettingsPath))
            {
                return new AppSettings();
            }

            var json = File.ReadAllText(SettingsPath);
            return JsonSerializer.Deserialize<AppSettings>(json) ?? new AppSettings();
        }
        catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException)
        {
            return new AppSettings();
        }
    }

    public static void Save(AppSettings settings)
    {
        try
        {
            Directory.CreateDirectory(SettingsDirectory);
            var json = JsonSerializer.Serialize(settings, SerializerOptions);
            File.WriteAllText(SettingsPath, json);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
        }
    }
}

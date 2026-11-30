namespace Scrippiscrappa.Engine;

public static class EngineLocator
{
    private const string DevRepositoryFallback = @"C:\Users\Coobyk\Projects\scrippiscrappa";

    public static string? FindEngine(string? applicationBaseDirectory = null)
    {
        var baseDirectory = applicationBaseDirectory ?? AppContext.BaseDirectory;
        var besideApplication = Path.Combine(baseDirectory, "scrippiscrappa.exe");
        if (File.Exists(besideApplication))
        {
            return besideApplication;
        }

        foreach (var repositoryRoot in FindRepositoryRoots(baseDirectory))
        {
            foreach (var candidate in EngineCandidates(repositoryRoot))
            {
                if (File.Exists(candidate))
                {
                    return candidate;
                }
            }
        }

        foreach (var candidate in EngineCandidates(DevRepositoryFallback))
        {
            if (File.Exists(candidate))
            {
                return candidate;
            }
        }

        return null;
    }

    private static IEnumerable<string> EngineCandidates(string repositoryRoot)
    {
        yield return Path.Combine(repositoryRoot, "target", "release", "scrippiscrappa.exe");
        yield return Path.Combine(repositoryRoot, "target", "debug", "scrippiscrappa.exe");
    }

    private static IEnumerable<string> FindRepositoryRoots(string startDirectory)
    {
        var directory = new DirectoryInfo(Path.GetFullPath(startDirectory));
        while (directory is not null)
        {
            if (File.Exists(Path.Combine(directory.FullName, "Cargo.toml")))
            {
                yield return directory.FullName;
            }

            directory = directory.Parent;
        }
    }
}

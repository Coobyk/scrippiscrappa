using Scrippiscrappa.Engine;

var url = args.Length > 0 ? args[0] : "http://127.0.0.1:18733/";
var output = args.Length > 1
    ? args[1]
    : Path.Combine(Path.GetTempPath(), "scrippiscrappa-winui-smoke", DateTimeOffset.UtcNow.ToUnixTimeSeconds().ToString());

var enginePath = EngineLocator.FindEngine();
if (enginePath is null)
{
    Console.Error.WriteLine("ERROR: scrippiscrappa.exe was not found. Run cargo build --release first.");
    return 2;
}

Console.WriteLine($"engine={enginePath}");
Console.WriteLine($"url={url}");
Console.WriteLine($"output={output}");

using var engine = EngineProcess.Start(new CrawlOptions
{
    Url = url,
    OutputFolder = output,
    Connections = 4,
    Depth = 0,
    Retries = 2,
    Scrapemap = true,
}, enginePath);

var counts = new Dictionary<string, int>(StringComparer.Ordinal);
FinishedEvent? finished = null;
FatalEngineEvent? fatal = null;

await foreach (var engineEvent in engine.ReadEventsAsync())
{
    counts[engineEvent.Type] = counts.TryGetValue(engineEvent.Type, out var count) ? count + 1 : 1;
    if (engineEvent is FinishedEvent finishedEvent)
    {
        finished = finishedEvent;
    }
    else if (engineEvent is FatalEngineEvent fatalEvent)
    {
        fatal = fatalEvent;
    }
}

foreach (var pair in counts.OrderBy(pair => pair.Key, StringComparer.Ordinal))
{
    Console.WriteLine($"{pair.Key}={pair.Value}");
}

if (fatal is not null)
{
    Console.Error.WriteLine($"ERROR: {fatal.Message}");
    return 3;
}

if (finished is null)
{
    Console.Error.WriteLine("ERROR: no finished event received.");
    return 4;
}

Console.WriteLine($"finished downloaded={finished.Downloaded} failed={finished.Failed} skipped={finished.Skipped} bytes={finished.Bytes} cancelled={finished.Cancelled}");
Console.WriteLine($"output_dir={finished.OutputDir}");
return finished.Downloaded > 0 ? 0 : 5;

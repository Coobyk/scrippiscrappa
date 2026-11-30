# scrippiscrappa WinUI frontend

A native Windows App SDK / WinUI 3 frontend for the Rust `scrippiscrappa` scraping engine. It uses standard Fluent controls, a Mica backdrop, and a light/dark toggle; it does not use the terminal aesthetic of the Rune desktop app.

## Prerequisites

1. Windows 11 (or Windows 10 1809+), with the Windows App SDK 1.8 runtime installed.
2. .NET SDK 10.
3. The Rust engine built from the repository root:

   ```powershell
   cargo build --release --locked
   ```

The app looks for `scrippiscrappa.exe` beside the app executable first, then in `target\release` and `target\debug` under the enclosing Cargo repository. The project also copies an existing release engine executable beside the app after each build.

## Build and run

From the repository root:

```powershell
dotnet build winui\Scrippiscrappa.WinUI\Scrippiscrappa.WinUI.csproj
dotnet run --project winui\Scrippiscrappa.WinUI\Scrippiscrappa.WinUI.csproj
```

Or run the built executable directly, for example:

```powershell
winui\Scrippiscrappa.WinUI\bin\Debug\net10.0-windows10.0.19041.0\win-x64\Scrippiscrappa.WinUI.exe
```

A solution file is also available at `winui\Scrippiscrappa.WinUI.slnx` for tools that support the XML solution format.

## Headless smoke test

Start the local test server from the repository root:

```powershell
node target\desktop-shots\live-server.js
```

Then, in another terminal, run:

```powershell
dotnet run --project winui\Scrippiscrappa.SmokeTest\Scrippiscrappa.SmokeTest.csproj
```

The smoke test exercises the same process-spawning, cancellation-safe stdin, stdout streaming, and NDJSON parsing layer used by the GUI. Optional arguments are URL and output directory.

## Settings

The last-used configuration is stored in:

```text
%LOCALAPPDATA%\scrippiscrappa-winui\settings.json
```

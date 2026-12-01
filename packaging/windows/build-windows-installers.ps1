[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version
)

$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$distDir = Join-Path $repoRoot 'dist'
$packagingRoot = Join-Path $distDir 'windows-packaging'
$installerBin = Join-Path $repoRoot 'packaging\windows\installer\target\release'
$packerExe = Join-Path $installerBin 'scrippiscrappa-packer.exe'
$setupStubExe = Join-Path $installerBin 'scrippiscrappa-setup.exe'
$portableStubExe = Join-Path $installerBin 'scrippiscrappa-portable.exe'
$iconPath = Join-Path $repoRoot 'packaging\windows\scrippiscrappa.ico'

function Resolve-FirstExistingPath {
    param(
        [Parameter(Mandatory = $true)]
        [string[]]$Candidates,

        [Parameter(Mandatory = $true)]
        [string]$Description
    )

    foreach ($candidate in $Candidates) {
        if (Test-Path -LiteralPath $candidate) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    throw "$Description not found; checked: $($Candidates -join ', ')"
}

function Get-ProductVersion {
    param([Parameter(Mandatory = $true)][string]$ArtifactVersion)

    if ($ArtifactVersion -match '^(\d+\.\d+\.\d+)') {
        return $Matches[1]
    }

    $cargoToml = Join-Path $repoRoot 'Cargo.toml'
    $line = Select-String -LiteralPath $cargoToml -Pattern '^version = "([0-9]+\.[0-9]+\.[0-9]+)"' | Select-Object -First 1
    if ($null -eq $line) {
        throw "Artifact version '$ArtifactVersion' is not numeric and no numeric package version was found in Cargo.toml"
    }
    return $line.Matches[0].Groups[1].Value
}

function Escape-Xml([string]$s) {
    return [System.Security.SecurityElement]::Escape($s)
}

function Invoke-Packer {
    param(
        [Parameter(Mandatory = $true)][string]$Stub,
        [Parameter(Mandatory = $true)][string]$PayloadDir,
        [Parameter(Mandatory = $true)][string]$OutputPath,
        [Parameter(Mandatory = $true)][string]$ManifestPath
    )

    & $packerExe --stub $Stub --source $PayloadDir --out $OutputPath --manifest $ManifestPath
    if ($LASTEXITCODE -ne 0) {
        throw "scrippiscrappa-packer failed with exit code $LASTEXITCODE for $OutputPath"
    }
}

function Write-BundleManifest {
    param(
        [Parameter(Mandatory = $true)][hashtable]$Manifest,
        [Parameter(Mandatory = $true)][string]$Path
    )

    [System.IO.File]::WriteAllText($Path, ($Manifest | ConvertTo-Json -Depth 4))
}

function New-MsiInstaller {
    param(
        [Parameter(Mandatory = $true)][string]$PayloadDir,
        [Parameter(Mandatory = $true)][string]$BaseDir,
        [Parameter(Mandatory = $true)][string]$OutputPath,
        [Parameter(Mandatory = $true)][string]$WxsPath,
        [Parameter(Mandatory = $true)][string]$AppName,
        [Parameter(Mandatory = $true)][string]$ProductVersion,
        [Parameter(Mandatory = $true)][string]$InstallDirName,
        [Parameter(Mandatory = $true)][string]$EntryExe,
        [Parameter(Mandatory = $true)][string]$ShortcutName,
        [Parameter(Mandatory = $true)][string]$Description,
        [Parameter(Mandatory = $true)][string]$RegistryKey,
        [Parameter(Mandatory = $true)][string]$UpgradeCode,
        [Parameter(Mandatory = $true)][string]$IdPrefix
    )

    $wix = Join-Path $env:USERPROFILE '.dotnet\tools\wix.exe'
    if (-not (Test-Path -LiteralPath $wix)) {
        $wixCommand = Get-Command wix.exe -ErrorAction SilentlyContinue
        if ($null -eq $wixCommand) {
            throw 'wix.exe not found; install it with: dotnet tool install --global wix --version 4.0.6'
        }
        $wix = $wixCommand.Source
    }

    $payloadRelToBase = $PayloadDir.Substring($BaseDir.Length).TrimStart('\')
    $sbDirs = New-Object System.Text.StringBuilder
    $sbComps = New-Object System.Text.StringBuilder
    $sbRefs = New-Object System.Text.StringBuilder
    $dirIndex = 0
    $fileIndex = 0
    $dirIds = @{ '' = 'INSTALLFOLDER' }

    $allDirs = @(Get-ChildItem -LiteralPath $PayloadDir -Directory -Recurse | Sort-Object FullName)
    foreach ($d in $allDirs) {
        $rel = $d.FullName.Substring($PayloadDir.Length).TrimStart('\')
        $dirIndex++
        $dirIds[$rel] = "Dir_$dirIndex"
    }

    function Emit-SubDirs([string]$parentRel, [int]$indent) {
        $pad = ' ' * $indent
        $children = $allDirs | Where-Object {
            $r = $_.FullName.Substring($PayloadDir.Length).TrimStart('\')
            $p = Split-Path -Path $r -Parent
            if ($null -eq $p) { $p = '' }
            $p -eq $parentRel
        }
        foreach ($c in $children) {
            $rel = $c.FullName.Substring($PayloadDir.Length).TrimStart('\')
            $id = $dirIds[$rel]
            $name = Escape-Xml $c.Name
            [void]$sbDirs.AppendLine("$pad<Directory Id=""$id"" Name=""$name"">")
            Emit-SubDirs $rel ($indent + 2)
            [void]$sbDirs.AppendLine("$pad</Directory>")
        }
    }
    Emit-SubDirs '' 8

    $entryFileId = "${IdPrefix}MainExe"
    $entryComponentId = "${IdPrefix}MainComp"
    $foundEntryExe = $false
    $allFiles = @(Get-ChildItem -LiteralPath $PayloadDir -File -Recurse | Sort-Object FullName)
    foreach ($f in $allFiles) {
        $rel = $f.FullName.Substring($PayloadDir.Length).TrimStart('\')
        $parentRel = Split-Path -Path $rel -Parent
        if ($null -eq $parentRel) { $parentRel = '' }
        $dirId = $dirIds[$parentRel]
        $fileIndex++
        $isEntryExe = $rel -ieq $EntryExe
        if ($isEntryExe) { $foundEntryExe = $true }
        $fileId = if ($isEntryExe) { $entryFileId } else { "${IdPrefix}File_$fileIndex" }
        $compId = if ($isEntryExe) { $entryComponentId } else { "${IdPrefix}Comp_$fileIndex" }
        $srcRel = Escape-Xml ($payloadRelToBase + '\' + $rel)
        [void]$sbComps.AppendLine("    <DirectoryRef Id=""$dirId"">")
        [void]$sbComps.AppendLine("      <Component Id=""$compId"">")
        [void]$sbComps.AppendLine("        <File Id=""$fileId"" KeyPath=""yes"" Checksum=""yes"" Source=""$srcRel"" />")
        [void]$sbComps.AppendLine("      </Component>")
        [void]$sbComps.AppendLine("    </DirectoryRef>")
        [void]$sbRefs.AppendLine("      <ComponentRef Id=""$compId"" />")
    }

    if (-not $foundEntryExe) {
        throw "Entry executable '$EntryExe' was not found in payload $PayloadDir"
    }

    $xmlAppName = Escape-Xml $AppName
    $xmlShortcutName = Escape-Xml $ShortcutName
    $xmlDescription = Escape-Xml $Description
    $xmlInstallDirName = Escape-Xml $InstallDirName
    $xmlRegistryKey = Escape-Xml "Software\Coobyk\$RegistryKey"
    $iconId = "${IdPrefix}ProductIcon"
    $shortcutComponentId = "${IdPrefix}Shortcuts"

    $wxsContent = @"
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">
  <Package Name="$xmlAppName"
           Language="1033"
           Version="$ProductVersion"
           Manufacturer="Coobyk"
           UpgradeCode="$UpgradeCode"
           Scope="perMachine">
    <MajorUpgrade DowngradeErrorMessage="A newer version of [ProductName] is already installed." Schedule="afterInstallInitialize" />
    <MediaTemplate CompressionLevel="high" EmbedCab="yes" />
    <Icon Id="$iconId" SourceFile="scrippiscrappa.ico" />
    <Property Id="ARPPRODUCTICON" Value="$iconId" />

    <Component Id="$shortcutComponentId" Directory="INSTALLFOLDER">
      <Shortcut Id="StartMenuShortcut"
                Name="$xmlShortcutName"
                Description="$xmlDescription"
                Target="[#$entryFileId]"
                Icon="$iconId"
                IconIndex="0"
                Directory="ApplicationProgramsFolder"
                WorkingDirectory="INSTALLFOLDER" />
      <RemoveFolder Id="CleanupStartMenuShortcut"
                    Directory="ApplicationProgramsFolder"
                    On="uninstall" />
      <RegistryValue Root="HKCU"
                     Key="$xmlRegistryKey"
                     Name="Installed"
                     Type="integer"
                     Value="1"
                     KeyPath="yes" />
    </Component>

$($sbComps.ToString())
    <Feature Id="ProductFeature" Title="$xmlAppName" Level="1" ConfigurableDirectory="INSTALLFOLDER">
$($sbRefs.ToString())      <ComponentRef Id="$shortcutComponentId" />
    </Feature>

    <StandardDirectory Id="ProgramFiles6432Folder">
      <Directory Id="INSTALLFOLDER" Name="$xmlInstallDirName">
$($sbDirs.ToString())      </Directory>
    </StandardDirectory>
    <StandardDirectory Id="ProgramMenuFolder">
      <Directory Id="ApplicationProgramsFolder" Name="$xmlInstallDirName" />
    </StandardDirectory>
  </Package>
</Wix>
"@

    [System.IO.File]::WriteAllText($WxsPath, $wxsContent)

    $env:DOTNET_ROLL_FORWARD = 'Major'
    & $wix build -arch x64 -pdbtype none -b $BaseDir -o $OutputPath $WxsPath
    if ($LASTEXITCODE -ne 0) {
        throw "wix build failed with exit code $LASTEXITCODE for $OutputPath"
    }
}

function Test-Artifact {
    param([Parameter(Mandatory = $true)][string]$Path)

    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Expected artifact was not created: $Path"
    }
    $item = Get-Item -LiteralPath $Path
    Write-Output ("created {0} ({1:N1} MiB)" -f $item.FullName, ($item.Length / 1MB))
}

foreach ($tool in @($packerExe, $setupStubExe, $portableStubExe)) {
    if (-not (Test-Path -LiteralPath $tool)) {
        throw "Installer tool not found: $tool (run cargo build --release --locked --manifest-path packaging/windows/installer/Cargo.toml)"
    }
}
if (-not (Test-Path -LiteralPath $iconPath)) {
    throw "Installer icon not found: $iconPath (run packaging/windows/make-icon.ps1)"
}

$cliExe = Resolve-FirstExistingPath -Description 'Built scrippiscrappa CLI executable' -Candidates @(
    (Join-Path $repoRoot 'target\release\scrippiscrappa.exe'),
    (Join-Path $repoRoot 'target\x86_64-pc-windows-msvc\release\scrippiscrappa.exe')
)
$desktopExe = Resolve-FirstExistingPath -Description 'Built scrippiscrappa desktop executable' -Candidates @(
    (Join-Path $repoRoot 'target\release\scrippiscrappa-desktop.exe'),
    (Join-Path $repoRoot 'target\x86_64-pc-windows-msvc\release\scrippiscrappa-desktop.exe')
)

$productVersion = Get-ProductVersion -ArtifactVersion $Version

if (Test-Path -LiteralPath $packagingRoot) {
    Remove-Item -LiteralPath $packagingRoot -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $packagingRoot | Out-Null
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
Copy-Item -LiteralPath $iconPath -Destination (Join-Path $packagingRoot 'scrippiscrappa.ico') -Force

# Publish the WinUI payload before copying it so the raw winui-publish tree remains intact
# while the installer payload can have non-en-US satellite locales pruned.
$winuiPublishDir = Join-Path $packagingRoot 'winui-publish'
$csproj = Join-Path $repoRoot 'winui\Scrippiscrappa.WinUI\Scrippiscrappa.WinUI.csproj'
& dotnet publish $csproj `
    --configuration Release `
    --runtime win-x64 `
    --self-contained true `
    -p:WindowsAppSDKSelfContained=true `
    "-p:Version=$productVersion" `
    --output $winuiPublishDir
if ($LASTEXITCODE -ne 0) {
    throw "dotnet publish failed with exit code $LASTEXITCODE"
}
Copy-Item -LiteralPath $cliExe -Destination (Join-Path $winuiPublishDir 'scrippiscrappa.exe') -Force

$winuiPayload = Join-Path $packagingRoot 'payload-winui'
Copy-Item -LiteralPath $winuiPublishDir -Destination $winuiPayload -Recurse -Force

# Prune non-English Windows App SDK satellite locale folders (saves space and avoids
# Windows Installer ICE03 invalid-LCID errors on gd-gb / mi-NZ / ug-CN .mui files).
Get-ChildItem -LiteralPath $winuiPayload -Directory | Where-Object {
    $_.Name -match '^[a-z]{2,3}(-[A-Za-z]{2,4})+$' -and $_.Name -ine 'en-US'
} | Remove-Item -Recurse -Force

$desktopPayload = Join-Path $packagingRoot 'payload-desktop'
New-Item -ItemType Directory -Force -Path $desktopPayload | Out-Null
Copy-Item -LiteralPath $desktopExe -Destination (Join-Path $desktopPayload 'scrippiscrappa-desktop.exe') -Force

$winuiManifestPath = Join-Path $packagingRoot 'winui-manifest.json'
Write-BundleManifest -Path $winuiManifestPath -Manifest @{
    app_name         = 'scrippiscrappa (WinUI 3)'
    version          = $productVersion
    install_dir_name = 'scrippiscrappa WinUI'
    entry_exe        = 'Scrippiscrappa.WinUI.exe'
    shortcut_name    = 'scrippiscrappa (WinUI 3)'
    uninstall_key    = 'ScrippiscrappaWinUI'
}

$desktopManifestPath = Join-Path $packagingRoot 'desktop-manifest.json'
Write-BundleManifest -Path $desktopManifestPath -Manifest @{
    app_name         = 'scrippiscrappa'
    version          = $productVersion
    install_dir_name = 'scrippiscrappa'
    entry_exe        = 'scrippiscrappa-desktop.exe'
    shortcut_name    = 'scrippiscrappa'
    uninstall_key    = 'ScrippiscrappaDesktop'
}

$winuiPortablePath = Join-Path $distDir "scrippiscrappa-winui-portable-$Version.exe"
Invoke-Packer -Stub $portableStubExe -PayloadDir $winuiPayload -OutputPath $winuiPortablePath -ManifestPath $winuiManifestPath

$winuiSetupPath = Join-Path $distDir "scrippiscrappa-winui-setup-$Version.exe"
Invoke-Packer -Stub $setupStubExe -PayloadDir $winuiPayload -OutputPath $winuiSetupPath -ManifestPath $winuiManifestPath

$desktopPortablePath = Join-Path $distDir "scrippiscrappa-desktop-portable-$Version.exe"
Invoke-Packer -Stub $portableStubExe -PayloadDir $desktopPayload -OutputPath $desktopPortablePath -ManifestPath $desktopManifestPath

$desktopSetupPath = Join-Path $distDir "scrippiscrappa-desktop-setup-$Version.exe"
Invoke-Packer -Stub $setupStubExe -PayloadDir $desktopPayload -OutputPath $desktopSetupPath -ManifestPath $desktopManifestPath

$winuiMsiPath = Join-Path $distDir "scrippiscrappa-winui-$Version.msi"
New-MsiInstaller `
    -PayloadDir $winuiPayload `
    -BaseDir $packagingRoot `
    -OutputPath $winuiMsiPath `
    -WxsPath (Join-Path $packagingRoot 'scrippiscrappa-winui.wxs') `
    -AppName 'scrippiscrappa (WinUI 3)' `
    -ProductVersion $productVersion `
    -InstallDirName 'scrippiscrappa WinUI' `
    -EntryExe 'Scrippiscrappa.WinUI.exe' `
    -ShortcutName 'scrippiscrappa (WinUI 3)' `
    -Description 'Fast, concurrent website scraper' `
    -RegistryKey 'ScrippiscrappaWinUI' `
    -UpgradeCode 'EC820BAA-6606-4B72-A7D0-1F6D89352894' `
    -IdPrefix 'WinUi'

$desktopMsiPath = Join-Path $distDir "scrippiscrappa-desktop-$Version.msi"
New-MsiInstaller `
    -PayloadDir $desktopPayload `
    -BaseDir $packagingRoot `
    -OutputPath $desktopMsiPath `
    -WxsPath (Join-Path $packagingRoot 'scrippiscrappa-desktop.wxs') `
    -AppName 'scrippiscrappa' `
    -ProductVersion $productVersion `
    -InstallDirName 'scrippiscrappa' `
    -EntryExe 'scrippiscrappa-desktop.exe' `
    -ShortcutName 'scrippiscrappa' `
    -Description 'Fast, concurrent website scraper' `
    -RegistryKey 'ScrippiscrappaDesktop' `
    -UpgradeCode '6EFB101E-6CEE-4157-B2F5-C5ED661AC135' `
    -IdPrefix 'Desktop'

foreach ($artifact in @(
        $winuiSetupPath,
        $winuiPortablePath,
        $winuiMsiPath,
        $desktopSetupPath,
        $desktopPortablePath,
        $desktopMsiPath
    )) {
    Test-Artifact -Path $artifact
}

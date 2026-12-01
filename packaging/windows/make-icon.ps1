[CmdletBinding()]
param(
    [string]$SourcePng,
    [string]$OutputIco
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrEmpty($SourcePng)) {
    $SourcePng = Join-Path $PSScriptRoot '..\..\desktop\assets\icon.png'
}
if ([string]::IsNullOrEmpty($OutputIco)) {
    $OutputIco = Join-Path $PSScriptRoot 'scrippiscrappa.ico'
}

Add-Type -AssemblyName System.Drawing

$sourcePng = (Resolve-Path -LiteralPath $SourcePng).Path
$sizes = @(16, 32, 48, 128, 256)
$images = New-Object System.Collections.Generic.List[byte[]]

$source = [System.Drawing.Bitmap]::FromFile($sourcePng)
try {
    foreach ($size in $sizes) {
        $bitmap = New-Object System.Drawing.Bitmap($size, $size)
        try {
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
                $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
                $graphics.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
                $graphics.Clear([System.Drawing.Color]::Transparent)
                $graphics.DrawImage($source, 0, 0, $size, $size)
            } finally {
                $graphics.Dispose()
            }

            $stream = New-Object System.IO.MemoryStream
            try {
                $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
                $images.Add($stream.ToArray())
            } finally {
                $stream.Dispose()
            }
        } finally {
            $bitmap.Dispose()
        }
    }
} finally {
    $source.Dispose()
}

$outDir = Split-Path -Parent $OutputIco
if ($outDir) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
}

$file = [System.IO.File]::Create($OutputIco)
try {
    $writer = New-Object System.IO.BinaryWriter($file)
    try {
        $writer.Write([uint16]0)
        $writer.Write([uint16]1)
        $writer.Write([uint16]$sizes.Count)

        $offset = 6 + (16 * $sizes.Count)
        for ($i = 0; $i -lt $sizes.Count; $i++) {
            $size = $sizes[$i]
            $encodedSize = if ($size -ge 256) { 0 } else { $size }
            $writer.Write([byte]$encodedSize)
            $writer.Write([byte]$encodedSize)
            $writer.Write([byte]0)
            $writer.Write([byte]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]32)
            $writer.Write([uint32]$images[$i].Length)
            $writer.Write([uint32]$offset)
            $offset += $images[$i].Length
        }

        foreach ($image in $images) {
            $writer.Write($image)
        }
    } finally {
        $writer.Dispose()
    }
} finally {
    $file.Dispose()
}

Write-Output "created $OutputIco"

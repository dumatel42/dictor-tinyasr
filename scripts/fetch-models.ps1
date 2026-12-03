[CmdletBinding()]
param(
    [switch]$Force
)

$ErrorActionPreference = 'Stop'

$TinyAsrCommit = '074a32767c4e9a1088355399156372b38ee09354'
$BaseUrl = "https://raw.githubusercontent.com/dkaraush/tinyasr/$TinyAsrCommit"
$RepoRoot = Split-Path -Parent $PSScriptRoot

$ModelsDir = Join-Path $RepoRoot 'assets\models'
$VendorDir = Join-Path $RepoRoot 'vendor\tinyasr'
$VendorSrcDir = Join-Path $VendorDir 'src'

New-Item -ItemType Directory -Force -Path $ModelsDir | Out-Null
New-Item -ItemType Directory -Force -Path $VendorSrcDir | Out-Null

function Get-Asset {
    param(
        [string]$RelativeUrl,
        [string]$Destination,
        [long]$ExpectedMinBytes = 100
    )

    if ((-not $Force) -and (Test-Path -LiteralPath $Destination -PathType Leaf)) {
        $len = (Get-Item -LiteralPath $Destination).Length
        if ($len -ge $ExpectedMinBytes) {
            Write-Host "[skip] $Destination ($len bytes)"
            return
        }
    }

    $url = "$BaseUrl/$RelativeUrl"
    Write-Host "[fetch] $url -> $Destination"
    $tmp = "$Destination.tmp"
    $ProgressPreference = 'SilentlyContinue'
    if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
        & curl.exe -fsSL --retry 3 -o $tmp $url
        if ($LASTEXITCODE -ne 0) {
            Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
            throw "curl failed ($LASTEXITCODE) for $url"
        }
    } else {
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $tmp
    }
    $len = (Get-Item -LiteralPath $tmp).Length
    if ($len -lt $ExpectedMinBytes) {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        throw "Downloaded file too small ($len bytes): $url"
    }
    Move-Item -LiteralPath $tmp -Destination $Destination -Force
}

# 1. Модели (только en-ru-uk и silero_vad)
Get-Asset -RelativeUrl 'models/en-ru-uk.tzf.gz' -Destination (Join-Path $ModelsDir 'en-ru-uk.tzf.gz') -ExpectedMinBytes 30000000
Get-Asset -RelativeUrl 'models/silero_vad.onnx.gz' -Destination (Join-Path $ModelsDir 'silero_vad.onnx.gz') -ExpectedMinBytes 1000000

# 2. Исходный код библиотеки tinyasr (zero dependencies, GPL-3.0-or-later)
Get-Asset -RelativeUrl 'Cargo.toml' -Destination (Join-Path $VendorDir 'Cargo.toml')
Get-Asset -RelativeUrl 'LICENSE' -Destination (Join-Path $VendorDir 'LICENSE')

$srcFiles = @(
    'compat.rs',
    'fbank.rs',
    'ffi.rs',
    'file.rs',
    'kernels.rs',
    'lib.rs',
    'model.rs',
    'no_std_runtime.rs',
    'onnx.rs',
    'par.rs',
    'pool.rs',
    'session.rs',
    'text.rs',
    'vad.rs'
)

foreach ($file in $srcFiles) {
    Get-Asset -RelativeUrl "src/$file" -Destination (Join-Path $VendorSrcDir $file)
}

Write-Host "Done: tinyasr ($TinyAsrCommit) and en-ru-uk models are ready."

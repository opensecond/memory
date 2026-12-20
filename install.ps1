<#
.SYNOPSIS
Installs opensecond-memory on Windows (x86_64) from GitHub Releases.

.EXAMPLE
irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex

.NOTES
Environment variables:
  OPENSECOND_MEMORY_VERSION      Release version/tag to install (default: latest release)
  OPENSECOND_MEMORY_INSTALL_DIR  Destination directory (default: $env:LOCALAPPDATA\opensecond-memory\bin)
  OPENSECOND_MEMORY_BASE_URL     Override release download base URL (optional)
#>
[CmdletBinding()]
param(
    [string]$Version = $env:OPENSECOND_MEMORY_VERSION,
    [string]$InstallDir = $env:OPENSECOND_MEMORY_INSTALL_DIR
)

$ErrorActionPreference = "Stop"

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {
    # Ignore on modern runtimes where TLS 1.2+ is already negotiated.
}

$Repo = "opensecond/memory"
$BinName = "opensecond-memory.exe"
$Target = "x86_64-pc-windows-msvc"
$BaseUrl = if ([string]::IsNullOrWhiteSpace($env:OPENSECOND_MEMORY_BASE_URL)) {
    "https://github.com/$Repo/releases/download"
} else {
    $env:OPENSECOND_MEMORY_BASE_URL.TrimEnd("/")
}

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        throw "LOCALAPPDATA is not set; specify -InstallDir or OPENSECOND_MEMORY_INSTALL_DIR."
    }
    $InstallDir = Join-Path $env:LOCALAPPDATA "opensecond-memory\bin"
}

if (-not [Environment]::Is64BitOperatingSystem) {
    throw "Only 64-bit Windows (x86_64) is currently supported."
}

function Normalize-Tag {
    param([string]$Raw)
    $trimmed = $Raw.Trim()
    if ($trimmed.StartsWith("v")) {
        $trimmed = $trimmed.Substring(1)
    }
    if ([string]::IsNullOrWhiteSpace($trimmed) -or ($trimmed -notmatch '^[0-9A-Za-z.+-]+$')) {
        throw "Invalid version format: '$Raw'"
    }
    return "v$trimmed"
}

function Resolve-LatestTag {
    $apiUrl = "https://api.github.com/repos/$Repo/releases/latest"
    $headers = @{ "User-Agent" = "opensecond-memory-installer" }
    $release = Invoke-RestMethod -Uri $apiUrl -Headers $headers -UseBasicParsing
    if ([string]::IsNullOrWhiteSpace($release.tag_name)) {
        throw "Could not determine latest release tag; set OPENSECOND_MEMORY_VERSION."
    }
    return [string]$release.tag_name
}

$Tag = if ([string]::IsNullOrWhiteSpace($Version)) {
    Normalize-Tag (Resolve-LatestTag)
} else {
    Normalize-Tag $Version
}

$Stem = "opensecond-memory-$Tag-$Target"
$Archive = "$Stem.zip"
$ReleaseUrl = "$BaseUrl/$Tag"

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("opensecond-memory-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

try {
    $SumsPath = Join-Path $TempDir "SHA256SUMS.txt"
    $ZipPath = Join-Path $TempDir $Archive
    $ExtractDir = Join-Path $TempDir "extract"

    Write-Host "Downloading opensecond-memory $Tag ($Target)..."
    Invoke-WebRequest -Uri "$ReleaseUrl/SHA256SUMS.txt" -OutFile $SumsPath -UseBasicParsing

    $ExpectedSha = $null
    foreach ($line in Get-Content -Path $SumsPath) {
        if ($line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
            $hash = $Matches[1].ToLowerInvariant()
            $file = $Matches[2]
            if ($file -eq $Archive) {
                $ExpectedSha = $hash
                break
            }
        }
    }

    if (-not $ExpectedSha) {
        throw "Checksum for $Archive not found in SHA256SUMS.txt."
    }

    Invoke-WebRequest -Uri "$ReleaseUrl/$Archive" -OutFile $ZipPath -UseBasicParsing

    $ActualSha = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($ActualSha -ne $ExpectedSha) {
        throw "SHA-256 mismatch for $Archive`: expected $ExpectedSha, got $ActualSha."
    }

    Expand-Archive -Path $ZipPath -DestinationPath $ExtractDir -Force

    $NestedBin = Join-Path (Join-Path $ExtractDir $Stem) $BinName
    $TopBin = Join-Path $ExtractDir $BinName
    $SourceBin = if (Test-Path -Path $NestedBin -PathType Leaf) {
        $NestedBin
    } elseif (Test-Path -Path $TopBin -PathType Leaf) {
        $TopBin
    } else {
        throw "Archive $Archive did not contain $BinName."
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $DestBin = Join-Path $InstallDir $BinName
    Copy-Item -Path $SourceBin -Destination $DestBin -Force

    $NormalizedInstall = [System.IO.Path]::GetFullPath($InstallDir).TrimEnd("\")
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $UserEntries = @()
    if (-not [string]::IsNullOrWhiteSpace($UserPath)) {
        $UserEntries = $UserPath -split ";" | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    }

    $HasUserEntry = $false
    foreach ($entry in $UserEntries) {
        try {
            $normalized = [System.IO.Path]::GetFullPath($entry.Trim()).TrimEnd("\")
        } catch {
            $normalized = $entry.Trim().TrimEnd("\")
        }
        if ($normalized.Equals($NormalizedInstall, [System.StringComparison]::OrdinalIgnoreCase)) {
            $HasUserEntry = $true
            break
        }
    }

    if (-not $HasUserEntry) {
        $NewUserPath = if ($UserEntries.Count -gt 0) {
            ($UserEntries + $InstallDir) -join ";"
        } else {
            $InstallDir
        }
        [Environment]::SetEnvironmentVariable("Path", $NewUserPath, "User")
        Write-Host "Added $InstallDir to your user PATH. Open a new terminal if your current shell does not see it."
    }

    $SessionEntries = @()
    if (-not [string]::IsNullOrWhiteSpace($env:Path)) {
        $SessionEntries = $env:Path -split ";" | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    }
    $HasSessionEntry = $false
    foreach ($entry in $SessionEntries) {
        try {
            $normalized = [System.IO.Path]::GetFullPath($entry.Trim()).TrimEnd("\")
        } catch {
            $normalized = $entry.Trim().TrimEnd("\")
        }
        if ($normalized.Equals($NormalizedInstall, [System.StringComparison]::OrdinalIgnoreCase)) {
            $HasSessionEntry = $true
            break
        }
    }
    if (-not $HasSessionEntry) {
        $env:Path = if ([string]::IsNullOrWhiteSpace($env:Path)) {
            $InstallDir
        } else {
            "$InstallDir;$env:Path"
        }
    }

    Write-Host "Installed opensecond-memory $Tag to $DestBin"
} finally {
    if (Test-Path -Path $TempDir) {
        Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

<#
.SYNOPSIS
Installs or updates opensecond-memory (binary + verified local AI models) on Windows (x86_64).

.EXAMPLE
irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex

.EXAMPLE
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1))) -Models all

.EXAMPLE
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1))) -CheckUpdate

.EXAMPLE
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1))) -Update -Models all

.NOTES
Environment variables:
  OPENSECOND_MEMORY_VERSION      Release version/tag to install (default: latest release)
  OPENSECOND_MEMORY_INSTALL_DIR  Destination directory (default: $env:LOCALAPPDATA\opensecond-memory\bin)
  OPENSECOND_MEMORY_MODELS_DIR   Local GGUF models directory (default: $HOME\.opensecond-memory\models)
  OPENSECOND_MEMORY_MODELS       Comma-separated models: all, embeddings, reranker, memory-4b
  OPENSECOND_MEMORY_UPDATE       Set to 1 to run in update mode
  OPENSECOND_MEMORY_CHECK_UPDATE Set to 1 to check for available updates without changing files
  OPENSECOND_MEMORY_FORCE        Set to 1 to force re-download even when up to date
  OPENSECOND_MEMORY_BASE_URL     Override release download base URL (optional)
  HF_TOKEN                       Optional Hugging Face token for higher rate limits
#>
[CmdletBinding()]
param(
    [string]$Version = $env:OPENSECOND_MEMORY_VERSION,
    [string]$InstallDir = $env:OPENSECOND_MEMORY_INSTALL_DIR,
    [string]$ModelsDir = $env:OPENSECOND_MEMORY_MODELS_DIR,
    [string]$Models = $env:OPENSECOND_MEMORY_MODELS,
    [switch]$Update,
    [switch]$CheckUpdate,
    [switch]$ModelsOnly,
    [switch]$Force
)

$ErrorActionPreference = "Stop"

if ($env:OPENSECOND_MEMORY_UPDATE -eq "1") { $Update = $true }
if ($env:OPENSECOND_MEMORY_CHECK_UPDATE -eq "1") { $CheckUpdate = $true }
if ($env:OPENSECOND_MEMORY_FORCE -eq "1") { $Force = $true }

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

if ([string]::IsNullOrWhiteSpace($ModelsDir)) {
    $HomeBase = if (-not [string]::IsNullOrWhiteSpace($env:USERPROFILE)) { $env:USERPROFILE } else { $HOME }
    $ModelsDir = Join-Path (Join-Path $HomeBase ".opensecond-memory") "models"
}

if (-not [Environment]::Is64BitOperatingSystem) {
    throw "Only 64-bit Windows (x86_64) is currently supported."
}

$ModelCatalog = [ordered]@{
    "embeddings" = @{
        Label  = "Embeddings (embeddinggemma-300M)"
        File   = "embeddinggemma-300M-Q8_0.gguf"
        Url    = "https://huggingface.co/ggml-org/embeddinggemma-300M-GGUF/resolve/main/embeddinggemma-300M-Q8_0.gguf"
        Sha256 = "b5ce9d77a3fc4b3b39ccb5643c36777911cc4eb46a66962eadfa3f5f60490d63"
        Size   = "318 MiB"
    }
    "reranker" = @{
        Label  = "Cross-Encoder Reranker (bge-reranker-v2-m3)"
        File   = "bge-reranker-v2-m3-Q8_0.gguf"
        Url    = "https://huggingface.co/gpustack/bge-reranker-v2-m3-GGUF/resolve/main/bge-reranker-v2-m3-Q8_0.gguf"
        Sha256 = "a43c7c9b11a4c1517e5bf95151960e1621d1b72f7a493364b01e386cf1aaa1d3"
        Size   = "606 MiB"
    }
    "memory-4b" = @{
        Label  = "Cognitive Memory 4B (opensecond-memory-4b-v1)"
        File   = "opensecond-memory-4b-v1-Q4_K_M.gguf"
        Url    = "https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF/resolve/main/opensecond-memory-4b-v1-Q4_K_M.gguf"
        Sha256 = "dbf44a313f4277df1b1e70f7b0d167a6c8e2e966cfa763226ef56a8d5e808171"
        Size   = "2.33 GiB"
    }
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

function Get-InstalledBinary {
    $candidate = Join-Path $InstallDir $BinName
    if (Test-Path -Path $candidate -PathType Leaf) {
        return $candidate
    }
    $cmd = Get-Command $BinName -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    return $null
}

function Get-InstalledVersion {
    param([string]$BinPath)
    if ([string]::IsNullOrWhiteSpace($BinPath) -or -not (Test-Path -Path $BinPath -PathType Leaf)) {
        return $null
    }
    try {
        $line = (& $BinPath --version 2>$null | Select-Object -First 1)
        if ([string]::IsNullOrWhiteSpace($line)) { return $null }
        $parts = $line.Trim().Split(" ")
        return Normalize-Tag $parts[$parts.Length - 1]
    } catch {
        return $null
    }
}

function Expand-ModelsList {
    param([string]$Spec)
    if ([string]::IsNullOrWhiteSpace($Spec)) { return @() }
    $picked = [System.Collections.Generic.HashSet[string]]::new()
    foreach ($raw in ($Spec -split ",")) {
        $item = $raw.Trim().ToLowerInvariant()
        if ([string]::IsNullOrWhiteSpace($item)) { continue }
        switch ($item) {
            "all" {
                [void]$picked.Add("embeddings")
                [void]$picked.Add("reranker")
                [void]$picked.Add("memory-4b")
            }
            { $_ -in @("embed", "embeddings", "embedding") } { [void]$picked.Add("embeddings") }
            { $_ -in @("rerank", "reranker") } { [void]$picked.Add("reranker") }
            { $_ -in @("memory-4b", "memory_model", "memory-model", "4b", "model-4b") } { [void]$picked.Add("memory-4b") }
            default { throw "Unknown model name '$raw' (expected: all, embeddings, reranker, memory-4b)." }
        }
    }
    $ordered = @()
    foreach ($id in @("embeddings", "reranker", "memory-4b")) {
        if ($picked.Contains($id)) { $ordered += $id }
    }
    return $ordered
}

function Show-ModelsStatus {
    Write-Host "Local models ($ModelsDir):"
    foreach ($id in @("embeddings", "reranker", "memory-4b")) {
        $m = $ModelCatalog[$id]
        $dest = Join-Path $ModelsDir $m.File
        if (-not (Test-Path -Path $dest -PathType Leaf)) {
            Write-Host "  [missing]  $($m.Label) ($($m.Size))"
        } else {
            $actual = (Get-FileHash -Path $dest -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($actual -eq $m.Sha256) {
                Write-Host "  [ok]       $($m.Label) - verified"
            } else {
                Write-Host "  [outdated] $($m.Label) - checksum mismatch (re-download recommended)"
            }
        }
    }
}

function Sync-Model {
    param([string]$ModelId)
    $m = $ModelCatalog[$ModelId]
    New-Item -ItemType Directory -Force -Path $ModelsDir | Out-Null
    $dest = Join-Path $ModelsDir $m.File
    $part = "$dest.part"

    if ((Test-Path -Path $dest -PathType Leaf) -and (-not $Force)) {
        $actual = (Get-FileHash -Path $dest -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -eq $m.Sha256) {
            Write-Host "Model $($m.Label): already up to date ($dest)"
            return
        }
        Write-Host "Model $($m.Label): checksum mismatch - fetching clean copy..."
    }

    Write-Host "Downloading $($m.Label) ($($m.Size))..."
    $headers = @{ "User-Agent" = "opensecond-memory-installer" }
    if (-not [string]::IsNullOrWhiteSpace($env:HF_TOKEN)) {
        $headers["Authorization"] = "Bearer $($env:HF_TOKEN)"
    }
    Invoke-WebRequest -Uri $m.Url -Headers $headers -OutFile $part -UseBasicParsing

    Write-Host "Verifying SHA-256 for $($m.File)..."
    $actualSha = (Get-FileHash -Path $part -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualSha -ne $m.Sha256) {
        Remove-Item -Path $part -Force -ErrorAction SilentlyContinue
        throw "SHA-256 mismatch for $($m.File): expected $($m.Sha256), got $actualSha."
    }

    Move-Item -Path $part -Destination $dest -Force
    Write-Host "Installed $($m.Label) -> $dest"
}

function Install-OrUpdateBinary {
    $Tag = if ([string]::IsNullOrWhiteSpace($Version)) {
        Normalize-Tag (Resolve-LatestTag)
    } else {
        Normalize-Tag $Version
    }

    $InstalledBin = Get-InstalledBinary
    $InstalledVer = Get-InstalledVersion $InstalledBin

    if ((-not [string]::IsNullOrWhiteSpace($InstalledVer)) -and ($InstalledVer -eq $Tag) -and (-not $Force)) {
        Write-Host "opensecond-memory is already up to date ($InstalledVer at $InstalledBin)."
        return
    }

    if (-not [string]::IsNullOrWhiteSpace($InstalledVer)) {
        Write-Host "Updating opensecond-memory: $InstalledVer -> $Tag ($Target)..."
    } else {
        Write-Host "Downloading opensecond-memory $Tag ($Target)..."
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

        if (-not [string]::IsNullOrWhiteSpace($InstalledVer)) {
            Write-Host "Updated opensecond-memory $InstalledVer -> $Tag at $DestBin (data preserved)."
        } else {
            Write-Host "Installed opensecond-memory $Tag to $DestBin"
        }
    } finally {
        if (Test-Path -Path $TempDir) {
            Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

if ($CheckUpdate) {
    if (-not $ModelsOnly) {
        $LatestTag = if ([string]::IsNullOrWhiteSpace($Version)) {
            Normalize-Tag (Resolve-LatestTag)
        } else {
            Normalize-Tag $Version
        }
        $InstalledBin = Get-InstalledBinary
        $InstalledVer = Get-InstalledVersion $InstalledBin
        if ([string]::IsNullOrWhiteSpace($InstalledVer)) {
            Write-Host "Binary: not installed (latest release: $LatestTag)"
        } elseif ($InstalledVer -eq $LatestTag) {
            Write-Host "Binary: up to date ($InstalledVer at $InstalledBin)"
        } else {
            Write-Host "Binary: update available ($InstalledVer -> $LatestTag)"
        }
    }
    Show-ModelsStatus
    Write-Host ""
    Write-Host "To apply updates:"
    Write-Host "  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/$Repo/main/install.ps1))) -Update -Models all"
    return
}

$WasUpdate = $false
if (-not $ModelsOnly) {
    $VersionBefore = Get-InstalledVersion (Get-InstalledBinary)
    Install-OrUpdateBinary
    $VersionNow = Get-InstalledVersion (Get-InstalledBinary)
    $WasUpdate = (-not [string]::IsNullOrWhiteSpace($VersionBefore)) -and ($VersionBefore -ne $VersionNow)
}

$SelectedModels = Expand-ModelsList $Models
if ($Update -and $SelectedModels.Count -eq 0) {
    foreach ($id in @("embeddings", "reranker", "memory-4b")) {
        $dest = Join-Path $ModelsDir $ModelCatalog[$id].File
        if (Test-Path -Path $dest -PathType Leaf) {
            $SelectedModels += $id
        }
    }
}

if ($SelectedModels.Count -gt 0) {
    Write-Host ""
    foreach ($id in $SelectedModels) {
        Sync-Model $id
    }
}

Write-Host ""
if ($SelectedModels.Count -eq 0) {
    if ($WasUpdate) {
        Write-Host "Restart the AI apps that are open, so that they use the new version."
    } else {
        Write-Host "Next:"
        Write-Host "  1. Connect the apps you use:"
        Write-Host "     claude mcp add --scope user opensecond-memory -- opensecond-memory mcp --space personal"
        Write-Host "     codex mcp add opensecond-memory -- opensecond-memory mcp --space personal"
        Write-Host "     For Cursor, Zed and others: opensecond-memory setup cursor --space personal"
        Write-Host "  2. Open a new chat there and tell it something."
        Write-Host "  3. See what it remembers:"
        Write-Host "     opensecond-memory ui"
        Write-Host ""
        Write-Host "Everything works as it is. Small AI models that also find things said in other words are"
        Write-Host "optional (3.2 GiB, they run on this computer):"
        Write-Host "     & ([scriptblock]::Create((irm https://raw.githubusercontent.com/$Repo/main/install.ps1))) -Models all"
    }
} else {
    Write-Host "Models saved under $ModelsDir."
    Write-Host "Start llama-server for each model, then launch OpenSecond Memory Studio to inspect live health."
}

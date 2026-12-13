param(
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

$cargoToml = Get-Content -Path (Join-Path $RepoRoot "Cargo.toml") -Raw -Encoding UTF8
if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
} else {
    throw "Could not parse package version from Cargo.toml"
}

$ExePath = Join-Path $RepoRoot "target\release\WavesAnimationImporter.exe"
if (-not (Test-Path $ExePath -PathType Leaf)) {
    throw "Release binary not found: $ExePath (run 'cargo build --release' first)"
}

$ExeSize = (Get-Item $ExePath).Length
if ($ExeSize -ge 5242880) {
    throw "Release binary exceeds 5 MB limit: $ExeSize bytes"
}

$ReadmeText = @"
鳴潮動畫匯入器 (WavesAnimationImporter) v$Version
==============================================

1. 本工具為原生單一執行檔（Rust + Windows WebView2），無須安裝 Python 或 Blender，可直接雙擊「WavesAnimationImporter.exe」啟動。
2. 首次執行請點擊右下「首次設定精靈…」完成 XXMI / WWMI 與《鳴潮》遊戲資料夾綁定（支援直讀遊戲 Pak 萃取未擁有角色、匯入外部 WWMI Mod 與 GLB）。
3. 動作來源（VMD / FBX）可放入 `motions\` 資料夾，角色與動作庫設定保存在 `userdata\`。
4. 遊戲內快速鍵：
   - Alt + 小鍵盤 0（或 Ctrl + Alt + 0）：開關遊戲懸浮調位面板
   - F10：重新載入調整後的站位與動畫
   - Alt + Insert：顯示／收起生成角色
   - Ctrl + Alt + Insert：第一人稱隱藏／顯示主控
   - Alt + 小鍵盤 1~9：切換槽位動畫與同步 BGM
   - F5 / F7：BGM 從頭播放／暫停繼續
"@

$StagingRoot = Join-Path $RepoRoot "target\package_staging"
$StagingApp = Join-Path $StagingRoot "WavesAnimationImporter"
if (Test-Path $StagingRoot) {
    Remove-Item -Path $StagingRoot -Recurse -Force
}
New-Item -ItemType Directory -Path $StagingApp -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $StagingApp "motions") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $StagingApp "userdata") -Force | Out-Null

Copy-Item -Path $ExePath -Destination (Join-Path $StagingApp "WavesAnimationImporter.exe") -Force
Set-Content -Path (Join-Path $StagingApp "使用說明.txt") -Value $ReadmeText -Encoding UTF8

$DistRoot = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $RepoRoot $OutDir }
New-Item -ItemType Directory -Path $DistRoot -Force | Out-Null

# Remove older release ZIPs (e.g. 0.9.5) without touching dist\WavesAnimationImporter\motions junction
Get-ChildItem -Path $DistRoot -Filter "WavesAnimationImporter-*.zip" -File | Remove-Item -Force

$ZipPath = Join-Path $DistRoot "WavesAnimationImporter-$Version.zip"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
if (Test-Path $ZipPath) {
    Remove-Item -Path $ZipPath -Force
}

$zip = [System.IO.Compression.ZipFile]::Open($ZipPath, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    [void]$zip.CreateEntry("WavesAnimationImporter/")
    [void]$zip.CreateEntry("WavesAnimationImporter/motions/")
    [void]$zip.CreateEntry("WavesAnimationImporter/userdata/")
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
        $zip,
        (Join-Path $StagingApp "WavesAnimationImporter.exe"),
        "WavesAnimationImporter/WavesAnimationImporter.exe",
        [System.IO.Compression.CompressionLevel]::Optimal
    ) | Out-Null
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
        $zip,
        (Join-Path $StagingApp "使用說明.txt"),
        "WavesAnimationImporter/使用說明.txt",
        [System.IO.Compression.CompressionLevel]::Optimal
    ) | Out-Null
} finally {
    $zip.Dispose()
}

if (Test-Path $StagingRoot) {
    Remove-Item -Path $StagingRoot -Recurse -Force
}

# In-place update of dist\WavesAnimationImporter (preserve userdata and motions NTFS Junction)
$DistApp = Join-Path $DistRoot "WavesAnimationImporter"
if (Test-Path $DistApp) {
    Copy-Item -Path $ExePath -Destination (Join-Path $DistApp "WavesAnimationImporter.exe") -Force
    Set-Content -Path (Join-Path $DistApp "使用說明.txt") -Value $ReadmeText -Encoding UTF8
    $OldInternal = Join-Path $DistApp "_internal"
    if (Test-Path $OldInternal) {
        Remove-Item -Path $OldInternal -Recurse -Force
    }
}

$ZipSize = (Get-Item $ZipPath).Length
Write-Host ("Packaged v{0}: EXE={1:N0} B ({2:N2} MB), ZIP={3:N0} B ({4:N2} MB) -> {5}" -f `
    $Version, $ExeSize, ($ExeSize / 1MB), $ZipSize, ($ZipSize / 1MB), $ZipPath)

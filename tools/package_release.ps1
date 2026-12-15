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
2. 首次執行可點擊左側欄「首次設定精靈…」完成 XXMI / WWMI 與《鳴潮》遊戲資料夾綁定（支援直讀遊戲 Pak 萃取未擁有角色、匯入外部 WWMI Mod、新增場上宿主與 GLB）。
3. 動作來源（VMD / FBX / GLB / glTF，含多段動作）可放入 `motions\` 資料夾，角色設定、音效包（`userdata\sounds\`）、動作庫與錯誤紀錄保存在 `userdata\`（支援啟動檢查更新與一鍵覆蓋升版，完整保留既有資料）。
4. 遊戲改版若遇到直讀 Pak 金鑰不足，可在「物理與系統設定 → Pak 解密金鑰」線上同步、匯入 `wuwa_keys.json` / FModel `AppSettings.json`，或手動貼上 `0x...` / `GUID=0xKEY`（寫入 `userdata\wuwa_keys.json`）。
5. 遇到問題需要回報時，請點擊「匯出診斷 Log…」匯出已自動遮罩個人帳號名稱的診斷報告（整合環境資訊、遊戲端 `d3dx_log.txt` 摘要與 `userdata\logs\wai.log`）。
6. 遊戲內快速鍵：
   - Alt + 小鍵盤 0（或 Ctrl + Alt + 0）：開關遊戲懸浮調位／表情／高潮面板
   - Ctrl + Alt + M：循環切換 6 組 GPU 即時表情預設（亦支援三階段高潮自動推進）
   - Ctrl + Alt + L：手動觸發 DX11 3D 液體效果（男主）測試
   - F10：重新載入調整後的站位、表情、互動吸附與動畫
   - Alt + Insert：顯示／收起生成角色
   - Ctrl + Alt + Insert：主控 4 段顯示切換（全部顯示／僅隱藏頭部第一人稱／僅下半身／全部隱藏）
   - Alt + 小鍵盤 1~9（無小鍵盤模式改用 Ctrl + Alt + 主鍵盤 1~9）：切換槽位動畫與同步 BGM
   - Alt + ↑ / ↓：調整動畫播放速度（0.5~2 倍，高潮累計同步加減速）
   - F5 / F7：BGM 與互動音效從頭播放／暫停繼續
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

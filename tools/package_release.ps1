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
    throw "Release binary not found: $ExePath (run tools/build_release.ps1 first)"
}

$ExeSize = (Get-Item $ExePath).Length
if ($ExeSize -ge 5242880) {
    throw "Release binary exceeds 5 MB limit: $ExeSize bytes"
}

# The Windows user name must not get into a public download, in either text encoding.
function Find-UserName([byte[]]$Bytes) {
    $latin = [System.Text.Encoding]::GetEncoding(28591).GetString($Bytes)
    foreach ($word in @($env:USERNAME, (Split-Path $env:USERPROFILE -Leaf)) | Select-Object -Unique) {
        if (-not $word) { continue }
        foreach ($enc in [System.Text.Encoding]::UTF8, [System.Text.Encoding]::Unicode) {
            $needle = [System.Text.Encoding]::GetEncoding(28591).GetString($enc.GetBytes($word))
            if ($latin.IndexOf($needle, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) { return $true }
        }
    }
    return $false
}
if (Find-UserName ([System.IO.File]::ReadAllBytes($ExePath))) {
    throw "The program contains the Windows user name. Build it with tools/build_release.ps1 instead of 'cargo build --release'."
}

$ReadmeText = @'
鳴潮動畫匯入器 (WavesAnimationImporter) v__VERSION__ 完整使用手冊
==================================================================

本專案目前仍在早期開發階段，功能還在持續調整。
使用時如果遇到不穩定或顯示異常，多半是我們正在改進的地方，還請多多包涵。
歡迎附上診斷 Log 回報，修正可能需要一些時間，感謝您的耐心與支持。
圖文教學：https://github.com/HZEchord/WavesAnimationImporter/blob/main/docs/新手教學.md
PDF 版教學（中文、English、日本語）：https://github.com/HZEchord/WavesAnimationImporter/releases/latest

【一、安全架構與基本需求】
1. 純原生單一執行檔（Rust + Windows WebView2），免安裝 Python、PySide6 或 Blender，雙擊「WavesAnimationImporter.exe」即可啟動。
2. 本工具只產生 WWMI (3DMigoto) 模組檔案並寫入 `WWMI\Mods\WuWaBodyAnim\`，不讀寫遊戲行程記憶體、不注入遊戲 DLL、不修改遊戲本體檔案，也不送出模擬按鍵。
3. 需搭配 XXMI Launcher 與其 WWMI 套件，且《鳴潮》須以 DirectX 11 模式啟動。
4. 請把本程式解壓到一般資料夾（例如 `D:\WAI`）。不要放在 `C:\Program Files`，也不要直接在 ZIP 裡執行。
5. 版本時間軸見倉庫內 `docs\updateInfo.md`。目前版本：v__VERSION__。

【二、目前版本 (v__VERSION__) 功能一覽】
- 介面六頁：播放、校準、高潮、表情、外觀、系統。語言：繁中 / 简中 / EN / 日本語。
- 雙人／多人舞台：最多 6 位夥伴（面前生成／固定同框／輪流替換）。
- 任意已匯入角色可擔任場上主控。內建宿主：秧秧、漂泊者（男）、漂泊者（男・外觀 2）。系統會記住每對「主控 → 互動角色」的站位與吸附。
- 主控 4 段顯示：全部顯示 / 僅隱藏頭部 / 僅顯示陰莖 / 全部隱藏。主介面與懸浮面板可即時切換，回遊戲按 F10。
- 原生讀取 `.vmd`、`.fbx`、`.glb` / `.gltf`。已匯入動作可以 `[通用]` 跨角色沿用。
- 遊戲 `.pak` 直讀：唯讀擷取未擁有角色、骨架、碰撞體、貼圖與 16 通道臉部變形。不需 FModel。
- WWMI 外觀匯入：可直接選 `.zip`、`.rar`、`.7z` 或資料夾。匯入時可選服裝部件開關。匯入後可按「調整服裝開關…」重新烘焙，不必再選一次壓縮檔。舞台與多人模式目前不支援遊戲內按鍵即時換裝。外觀貼圖若使用遊戲原本的著色 alpha（大約 102），不會被當成四成透明。
- 也可「從 WWMI Mod 新增宿主…」，把社群外觀註冊為場上主控（寫入 `userdata\skeletons\hosts.json`）。
- 成對動作會自動對好距離與朝向。播放頁與校準頁可「一鍵體位自動對齊」。
- 吸附模式：關閉、自動判定、骨盆、口部、胸部、胸口共存、足部、腋部、左手、右手。改吸附後要重新套用舞台。
- 表情頁預設讓生成角色看向主控臉部，可關閉。眼神跟隨改完要重新套用。6 組表情預設可即時更新。
- 3D 預覽與單根骨架微調。高潮頁可開三階段表情、男主液體效果與互動音效。
- 播放頁可勾選「靠近時不透明」。無右側數字鍵盤時勾選「無小鍵盤模式」。
- 二次物理：胸部重力、頭髮衣襬膠囊碰撞、雙骨 Leg IK。

【三、使用規則】
1. 套用舞台，或只改了可即時更新的項目後，都要回遊戲按 F10。
2. 更新程式、或更新紀錄寫明「需要重新匯入」時，重新匯入該角色或外觀，再套用舞台。
3. 不要把本程式放在 `C:\Program Files`。
4. 使用第三方模組可能違反遊戲服務條款，請自行評估。
5. 遊戲模型、貼圖與角色屬於其權利人。請勿散布由遊戲匯出的檔案。
6. 匯入外觀後，不要把同一個外觀 Mod 再放進 `WWMI\Mods`。原本的外觀壓縮檔或資料夾請留著，供之後調整服裝開關。

【四、檔案結構與錯誤日誌 (Log) 位置】
- `WavesAnimationImporter.exe`  主程式執行檔
- `使用說明.txt`                本手冊
- `AI排錯與架構指南.md`         遇到問題可隨附給 AI 助手閱讀的架構與排錯說明書
- `motions\`                    放入欲匯入的 `.vmd` / `.fbx` / `.glb` / `.gltf` 動作檔
- `userdata\`                   自動保存所有設定與資料（升級覆蓋主程式時完整保留）：
  - `userdata\settings.json`             工具設定與舞台參數
  - `userdata\library.json`              動作庫索引
  - `userdata\pairs.json`                已儲存的雙人／多人配對舞台
  - `userdata\wuwa_keys.json`            Pak 解密金鑰覆寫檔
  - `userdata\skeletons\hosts.json`      自訂新增的場上宿主清單
  - `userdata\sounds\`                   自訂互動音效目錄（impact / oral / climax / voice_light / voice_deep）
  - `userdata\logs\wai.log`              【錯誤與診斷日誌】每次啟動、嚴重錯誤、缺失金鑰 GUID、前端異常與崩潰紀錄皆自動寫入此檔（上限 512 KB 自動滾動）

【五、快速上手流程】
1. 首次使用：第一次開啟會自動顯示設定精靈，依畫面安裝或指定 XXMI Launcher 與 WWMI。之後要再開啟，按頂部「其他工具」裡的「首次設定精靈…」。上方顯示「載入器就緒」就完成了。
2. 準備角色：按「從遊戲直讀角色」匯入官方角色，或按「匯入外觀 Mod…」匯入下載的外觀。匯入外觀時可選服裝開關。
3. 場上主控：選遊戲裡要上場的角色和動作。下方會寫明遊戲裡要讓誰上場。
4. 生成角色：選要出現在面前的角色和動作。要再加一位，按「＋ 生成角色 #2」，最多六位。
5. 站位與朝向：在圖上拖曳或用滑桿調整。兩個動作檔是一對時，會自動對好距離和朝向。需要時可按「一鍵體位自動對齊」。
6. 按「套用舞台到遊戲」，完成後回遊戲按 `F10`。沒看到生成角色時按 `Alt + Insert`。
7. 只改了站位、朝向、表情預設或主控顯示：會自動更新，直接到遊戲按 `F10`。換過角色或動作，或改了吸附、眼神跟隨，一定要按「套用舞台到遊戲」。
8. 不要某一位生成角色：按「移除此欄位角色」，再到遊戲按 `F10`，不用重新套用。
9. 音樂、動作槽位和舞台存檔都在「播放」頁；吸附在「校準」頁；表情在「表情」頁；骨架微調按「播放」頁右下方的「更多」。
10. 更新程式後，請重新套用一次舞台。更新紀錄若寫需要重新匯入，先重新匯入該角色或外觀。

【六、完整快捷鍵對照表】

[A] 遊戲內通用快捷鍵（WWMI 啟用且於 DX11 遊戲視窗內使用）
- `F10`                           重新載入 WWMI 模組與最新 `SpawnConfig.ini` 調整
- `F6`                            開關全部 WWMI 模組
- `F7`                            開關動作播放／還原遊戲原動作（若勾選同步 BGM 會連帶暫停／繼續音樂）
- `F5`                            動畫從頭播放（可同步從頭播放 BGM）
- `Alt + 數字鍵盤 1 ~ 9`          切換播放槽位 1~9 動畫；再按一次停止（可同步切換 BGM）
- `Ctrl + Alt + 主鍵盤 1 ~ 9`     【無小鍵盤模式】切換槽位 1~9（請於介面勾選「無小鍵盤模式」後使用）
- `Alt + PgDn` / `Alt + PgUp`     切換下一槽位 / 上一槽位
- `Alt + ↑` / `Alt + ↓`           調整動畫播放速度（每次 0.1，範圍 0.5x ~ 2.0x，高潮累積同步加減速）
- `Ctrl + Alt + M`                循環切換 6 組 GPU 即時表情預設
- `Ctrl + Alt + L`                手動測試男主 DX11 3D 高潮液體特效（需開啟男主液體效果並已套用烘焙）
- `Alt + →` / `Alt + ←`           輪流切換替換角色或生成角色

[B] 雙人舞台／生成角色與懸浮面板快捷鍵
- `Alt + 數字鍵盤 0` 或 `Ctrl + Alt + 0`   呼出／隱藏遊戲頂層半透明懸浮控制面板
- `Ctrl + Alt + Insert`                    場上主控 4 段顯示循環切換：全部顯示 -> 僅隱藏頭部(第一人稱) -> 僅顯示陰莖 -> 全部隱藏
- `Ctrl + Alt + T`                         開關「靠近時不透明」（需先在播放頁勾選）
- `Alt + Insert`                           顯示／收起所有生成角色
- `Alt + Home` / `Alt + End`               預設全部同時登場，按一下改成只顯示其中一位
- `Ctrl + Alt + ↑ / ↓ / ← / →`             生成角色往前／往後／往左／往右微調 10 公分
- `Ctrl + Alt + PgUp / PgDn`               生成角色左轉／右轉 15 度
- `Ctrl + Alt + Home / End`                生成角色升高／降低 2 公分
- `Alt + Delete`                           清除遊戲內臨時鍵盤微調偏移（F10 重載後亦會依 SpawnConfig.ini 重置）

[C] 啟動器介面鼠標操作（2D 雷達圖 ＋ 3D 骨架工作室）
- 2D 雷達圖：左鍵拖曳移動目前生成角色 XZ 站位；滾輪旋轉面對朝向角度（每次 15 度）。
- 3D 舞台預覽：左鍵拖曳旋轉視角；右鍵拖曳平移；滾輪縮放。
- 3D 骨架微調：滑鼠懸停骨架關節顯示名稱；左鍵單擊關節跳轉選骨並調整 X/Y/Z 旋轉偏移（±0.1 度）。

【七、遇到錯誤與回報問題：如何找到 Log 與請 AI 幫忙】
1. 本工具已內建自動錯誤紀錄機制，所有啟動狀態、遺失加密金鑰 GUID、執行錯誤與崩潰紀錄皆保存在：
   `userdata\logs\wai.log`
2. 請直接在啟動器點「診斷 Log」（頂部與「系統」頁皆有按鈕），儲存診斷報告：
   - 系統會自動把您的電腦帳號與使用者目錄遮罩為 `<USER>` / `<USERPROFILE>` 保護隱私。
   - 報告內已整合系統與 WAI 環境設定、其他 Mod 清單、遊戲端 `WWMI\d3d11_log.txt` 關鍵錯誤摘要與 `userdata\logs\wai.log`。
3. 您可以將匯出的 `.log` 檔案，連同本資料夾隨附的 **「AI排錯與架構指南.md」** 一起貼給任何 AI 助手，或傳給作者以快速排查問題。
'@.Replace('__VERSION__', $Version)

$StagingRoot = Join-Path $RepoRoot "target\package_staging"
$StagingApp = Join-Path $StagingRoot "WavesAnimationImporter"
if (Test-Path $StagingRoot) {
    Remove-Item -Path $StagingRoot -Recurse -Force
}
New-Item -ItemType Directory -Path $StagingApp -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $StagingApp "motions") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $StagingApp "userdata") -Force | Out-Null

$AiGuideSrc = Join-Path $RepoRoot "docs\AI排錯與架構指南.md"
Copy-Item -Path $ExePath -Destination (Join-Path $StagingApp "WavesAnimationImporter.exe") -Force
Set-Content -Path (Join-Path $StagingApp "使用說明.txt") -Value $ReadmeText -Encoding UTF8
Copy-Item -Path $AiGuideSrc -Destination (Join-Path $StagingApp "AI排錯與架構指南.md") -Force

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
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
        $zip,
        (Join-Path $StagingApp "AI排錯與架構指南.md"),
        "WavesAnimationImporter/AI排錯與架構指南.md",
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
    Copy-Item -Path $AiGuideSrc -Destination (Join-Path $DistApp "AI排錯與架構指南.md") -Force
    $OldInternal = Join-Path $DistApp "_internal"
    if (Test-Path $OldInternal) {
        Remove-Item -Path $OldInternal -Recurse -Force
    }
}

$ZipSize = (Get-Item $ZipPath).Length
Write-Host ("Packaged v{0}: EXE={1:N0} B ({2:N2} MB), ZIP={3:N0} B ({4:N2} MB) -> {5}" -f `
    $Version, $ExeSize, ($ExeSize / 1MB), $ZipSize, ($ZipSize / 1MB), $ZipPath)

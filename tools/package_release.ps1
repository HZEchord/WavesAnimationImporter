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
1. 純原生單一執行檔（Rust + Windows WebView2），免安裝 Python、PySide6 或 Blender 4.2，雙擊「WavesAnimationImporter.exe」即可啟動。
2. 純 WWMI 著色器架構（零風險）：本工具只產生 WWMI (3DMigoto) 模組檔案並寫入 `WWMI\Mods\WuWaBodyAnim\`，不讀寫遊戲行程記憶體、不注入遊戲 DLL、不修改遊戲本體檔案，也不送出模擬按鍵。
3. 需搭配 XXMI Launcher 與其 WWMI 套件，且《鳴潮》須以 DirectX 11 模式啟動。

【二、目前版本 (v__VERSION__) 完整功能一覽】
- 多語系切換：左側欄上方提供「繁中 / 简中 / EN / 日本語」一鍵切換。
- 雙人／多人互動舞台：支援同台生成最多 6 位夥伴（面前生成／固定同框／輪流替換），並附 9 組程序化雙臂 IK 互動姿勢（正面摟腰、背後環抱、雙手摸頭、並肩攬腰、並肩十指牽手、面對面雙手牽手、單手捧臉、雙人舞扶腰牽手、單手壁咚凝視）。
- 任意角色擔任場上主控 ＋ `(主控 → 互動角色)` 專屬校正記憶：不限男性漂泊者／秧秧，支援任意已匯入角色擔任主控，並自動記住每對「主控 → 互動角色」專屬站位、接觸偏移與吸附偏移。
- 場上主控 4 段顯示模式 (`$host_vis = 0~3`)：支援「全部顯示 / 僅隱藏頭部（第一人稱視角保留軀幹雙手）/ 僅下半身 / 全部隱藏」0.01 秒免重烘切換。
- 原生多格式動作支援：內建原生解析 `.vmd`（含 16 通道嘴型／眨眼／眼球視線＋自動保留高跟鞋腳趾角度）、`.fbx`（多段 AnimStack）與 `.glb` / `.gltf`（多段骨骼動畫）；已匯入動作可在各角色間以 `[通用]` 直接跨角色重對應沿用。
- 免 FModel 遊戲 `.pak` 直讀與三層貼圖自動回退：唯讀解析本地封包擷取未擁有角色、骨骼、膠囊碰撞體、貼圖（自動依 `.uptnl` -> `.ubulk` -> `.uexp` 回退）與 16 通道臉部表情變形；支援線上同步／匯入／貼上 AES 金鑰至 `userdata\wuwa_keys.json`。
- 外部 WWMI 外觀 Mod 雙向支援：可「匯入外觀 Mod…」成為獨立夥伴（可直接選 `.zip`、`.rar`、`.7z` 或資料夾，不用先解壓縮），也可「從 WWMI Mod 新增宿主…」將社群外觀註冊為場上主控宿主（寫入 `userdata\skeletons\hosts.json`）。
- 3D 舞台預覽與單根骨架微調工作室：預覽視窗可檢視雙方骨架、輪廓點雲與綠色吸附基準點，滑鼠懸停顯示關節名稱、點擊關節跳轉選骨，提供 X/Y/Z ±0.1 度旋轉微調與三軸 RGB Gizmo。
- 16 通道表情工作室 ＋ 幾何吸附 ＋ 三階段高潮 ＋ DX11 液體 ＋ 音效引擎：
  - 6 組即時表情預設 + 6 軸獨立滑桿 + 8 組通用情緒按鈕 + 角色原生 `MorphDeltas.buf` 表情通道掃描。
  - `off / auto / mouth / pelvis` 幾何吸附分析，正面進入口部區域自動平滑張嘴。
  - 3 組三階段高潮預設（羞憤忍耐 / 嬌羞愉悅 / 迷離沉淪）、門檻倍率 (0.5x~2.0x)、免插入自動累積、底端即時高潮進度條。
  - 男主主控可啟用 Compute Shader 驅動 3D 光澤液體特效（體外射出 / 骨盆溢出 / 嘴角滴落）。
  - BGM 音樂同步播放器 + 多軌互動音效引擎（撞擊／水聲／高潮／少女與御姐聲線，優先讀取 `userdata\sounds\` 自訂音檔）。
- 二次物理與最佳化：胸部重力下垂物理（含側躺傾角反應）、頭髮衣襬防穿模膠囊碰撞、雙骨 Leg IK 防浮空滑步、>30 秒長動畫 15fps 四元數壓縮。

【三、檔案結構與錯誤日誌 (Log) 位置】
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

【四、快速上手流程】
1. 首次使用：第一次開啟會自動顯示設定精靈，依畫面安裝或指定 XXMI Launcher 與 WWMI。之後要再開啟，按左側「其他工具」裡的「首次設定精靈…」。上方顯示「載入器就緒」就完成了。
2. 準備角色：按「從遊戲直讀角色」匯入官方角色，或按「匯入外觀 Mod…」匯入下載的外觀。
3. 場上主控：選遊戲裡要上場的角色和動作。下方會寫明遊戲裡要讓誰上場。
4. 生成角色：選要出現在面前的角色和動作。要再加一位，按「＋ 生成角色 #2」，最多六位。
5. 站位與朝向：在圖上拖曳或用滑桿調整。兩個動作檔是一對時，會自動對好距離和朝向。
6. 按「套用舞台到遊戲」，完成後回遊戲按 `F10`。沒看到生成角色時按 `Alt + Insert`。
7. 只改了站位、朝向、表情或主控顯示：會自動更新，直接到遊戲按 `F10`。換過角色或動作，一定要按「套用舞台到遊戲」。
8. 不要某一位生成角色：按「移除此欄位角色」，再到遊戲按 `F10`，不用重新套用。
9. 音樂、動作槽位和舞台存檔都在「播放」頁；表情在「表情」頁；骨架微調按「播放」頁右下方的「更多」。
10. 更新程式後，請重新套用一次舞台。

【五、完整快捷鍵對照表】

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
- `Ctrl + Alt + Insert`                    場上主控 4 段顯示循環切換：全部顯示 -> 僅隱藏頭部(第一人稱) -> 僅下半身 -> 全部隱藏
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

【六、遇到錯誤與回報問題：如何找到 Log 與請 AI 幫忙】
1. 本工具已內建自動錯誤紀錄機制，所有啟動狀態、遺失加密金鑰 GUID、執行錯誤與崩潰紀錄皆保存在：
   `userdata\logs\wai.log`
2. 強烈建議不要手動複製零碎文字，請直接在啟動器點「📋 匯出診斷 Log…」（左側欄與設定頁皆有按鈕），儲存 `WAI-Diagnostic-Report.log`：
   - 系統會自動把您的電腦帳號與使用者目錄遮罩為 `<USER>` / `<USERPROFILE>` 保護隱私。
   - 報告內已整合：[1] 系統與 WAI 環境設定、[2] 遊戲端 `WWMI\d3dx_log.txt` 關鍵錯誤摘要、[3] `userdata\logs\wai.log`。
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

# 鳴潮動畫匯入器：交接文件

更新日期：2026-12-13（v1.0.0 原生 Rust + WebView2 單一執行檔版）。這份文件寫給接手的 AI 或開發者，讀完應能直接繼續工作。

## 1. 目標與架構演進

把外部動作檔（FBX、VMD）套到《鳴潮》的角色模型上，只在使用者自己的畫面看得到。靈感來自 [EndfieldAnimationImporter](https://github.com/kevindaze/EndfieldAnimationImporter)，架構上**只產生 WWMI（3DMigoto DX11）模組檔案**，由 compute shader 在繪圖層改寫骨骼矩陣，不注入遊戲行程。

`v1.0.0` 已完成自 Python / PySide6 / Blender 全面遷移至 **Rust + Windows WebView2（`tao` + `wry`）單一執行檔**：
- 產出單一靜態 CRT `WavesAnimationImporter.exe`（< 5 MB，3.48 MB；發布壓縮包 1.75 MB），無外部 `.dll`、Python 或 Blender 相依。
- `#![cfg_attr(not(test), windows_subsystem = "windows")]`：雙擊直接啟動原生 WebView2 UI；帶 CLI 參數（如 `info`、`gui-smoke`、`preview-json`、`library-cmd`、`import-motion` 等）時於終端或管道正常輸出。
- `ui/index.html` 透過自訂 `wai` 非同步協定提供單頁應用程式（主視窗 `1260x820` ＋ `Alt+Num0` / `Ctrl+Alt+0` 切換之 `440x515` 無邊框半透明懸浮面板）。

## 2. 開發與建置環境

| 項目 | 說明 |
|---|---|
| 專案根目錄 | `D:\Dev\WavesAnimationImporter` |
| Rust 工具鏈 | `stable-x86_64-pc-windows-msvc`（`.cargo/config.toml` 設定 `+crt-static`） |
| 內嵌資源 | `build.rs` 於編譯期 gzip 壓縮 `ui/index.html`、`BodyPoseOverride.hlsl`、`FaceMorphOverride.hlsl`、`hosts.json`、`wuwa_keys.json` 及預設 `rover_male` / `yangyang` 骨架 |
| 獨立 exe 使用者資料 | 解壓版若無外層 `skeletons/`，會自動讀取並初始化 `userdata/skeletons/`（含內嵌基底骨架與宿主設定） |
| 保留使用者資料 | `userdata/`、`motions/`、`skeletons/`（使用者自訂對照表與網格）、`dist/WavesAnimationImporter/userdata`、`dist/WavesAnimationImporter/motions`（NTFS Junction） |

## 3. 主要模組導覽（`src/`）

- `src/main.rs`：程式進入點、GUI 啟動與完整 CLI 子命令路由（`gui`, `info`, `bake`, `import-motion`, `host-interaction`, `bake-stage`, `write-spawn-config`, `bc7prep-decode`, `pak-discover`, `pak-import`, `import-wwmi-mod`, `import-glb`, `library-cmd`, `preview-json`, `gui-smoke`）。
- `src/gui.rs` + `ui/index.html`：`tao` / `wry` 雙 WebView2 視窗、Win32 原生開檔／選資料夾／ShellExecute、`RegisterHotKey` 全域熱鍵與 `/api/*` 非同步狀態機。
- `src/bgm.rs`：`winmm.dll`（`mciSendStringW`）音樂播放與 `GetAsyncKeyState` `F5` / `F7` / `Alt+Num1~9` 同步輪詢。
- `src/preview.rs`：3D 雙人／多人舞台關節軌跡與網格輪廓取樣（Base64 `f32` LE payload）。
- `src/bake.rs` / `src/physics.rs` / `src/group_bake.rs` / `src/paired.rs`：多核心平行烘焙、彈簧與膠囊碰撞模擬、6 夥伴與 9 組程序化雙臂 IK 互動姿勢。
- `src/vmd.rs` / `src/fbx.rs` / `src/retarget.rs` / `src/face_morph.rs`：原生 VMD + `ufbx` FBX 解析、雙骨 Leg IK、1:1 身高鎖定與 16 通道臉部表情視線。
- `src/pak_reader.rs` / `src/fmodel_char.rs` / `src/wwmi_mod_import.rs`：UE4 `.pak` VFS、原生 `BC7Prep` 解碼、`.glb` / WWMI 外觀 Mod 轉換匯入。
- `src/library.rs` / `src/wwmi_loader.rs` / `src/deps.rs`：角色與動畫庫管理（支援獨立發佈資料夾 `userdata/skeletons` 與內嵌骨架初始化）、配對舞台 ZIP 匯出入與 XXMI / WWMI 管理。

## 4. 核心技術規格

- **遊戲座標與蒙皮矩陣**：`vs-cb4` / `vs-cb3` 每根骨頭為列主序 `3x4` `float4`（平移在 `w`），`矩陣 = 元件空間世界矩陣 × 逆綁定矩陣`。元件空間 `Z` 朝上、單位公分、角色面朝 `+Y`、左側 `+X`。
- **80-byte GPU 姿態緩衝結構**：`<4f4f4fIfII4f>`（`row0, row1, row2, bone_index, weight, mode, anchor, pivot`）：`mode 1` 直接取代、`mode 5` 跟隨錨點（頭髮／衣襬物理骨）、`mode 6/7` 獨立掛件（葫蘆）；GPU 著色器端進行旋轉線性混合正交化與軸心平移反推，配合 `IniParams[2]` 支援 0.01 秒免重烘即時站位調整。
- **物理模擬與烘焙**：`SIM_VERSION` 控制快取版本，包含手腕／上臂／大腿扭轉分攤、分群彈簧模擬與膠囊碰撞避讓；1800 幀多執行緒烘焙約 `0.35s`。

## 5. 常用建置與測試指令

```powershell
# 單元測試與 Release 編譯
cargo test
pwsh tools/build_release.ps1

# 打包成單一執行檔 ZIP 並原地更新 dist\WavesAnimationImporter
powershell -ExecutionPolicy Bypass -File tools\package_release.ps1

# 以編譯完成的 EXE 執行驗證套件
py -3.13 -B -m unittest tests/test_v1_release.py -v
```

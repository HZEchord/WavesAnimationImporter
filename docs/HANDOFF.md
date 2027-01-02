# 鳴潮動畫匯入器：交接文件

更新日期：2026-12-31。目前工作樹版本：**1.3.2**。版本時間軸見 [updateInfo.md](updateInfo.md)。這份文件寫給接手的 AI 或開發者，讀完應能直接繼續工作。

使用者操作見 [README.md](../README.md) 與 [新手教學.md](新手教學.md)。排錯見 [AI排錯與架構指南.md](AI排錯與架構指南.md)。

## 1. 目標與安全邊界

把外部動作檔（FBX、VMD、GLB／glTF）套到《鳴潮》的角色模型上，只在使用者自己的畫面看得到。靈感來自 [EndfieldAnimationImporter](https://github.com/kevindaze/EndfieldAnimationImporter)。

架構上**只產生 WWMI（3DMigoto DX11）模組檔案**：

- 不注入遊戲行程
- 不讀寫遊戲記憶體
- 不修改遊戲本體檔案
- 不模擬送出鍵盤按鍵
- 遊戲必須以 DirectX 11 啟動

`v1.0.0` 已完成自 Python / PySide6 / Blender 全面遷移至 **Rust + Windows WebView2（`tao` + `wry`）單一執行檔**。目前仍維持這個架構。

## 2. 目前功能（以工作樹程式與介面為準）

- 六分頁介面：播放、校準、高潮、表情、外觀、系統。語言：繁中、简中、English、日本語。
- 遊戲封包直讀官方角色；WWMI 外觀匯入（`.zip` / `.rar` / `.7z` / 資料夾）；從 WWMI Mod 新增場上宿主。
- 匯入 WWMI 外觀時可選服裝部件開關。匯入後可按「調整服裝開關…」，依保存的來源重新烘焙。套用舞台後，原 Mod 熱鍵可在遊戲內切換部件、染色與滑桿，不必重烘。
- 最多 6 位生成夥伴。成對動作自動對位。一鍵體位自動對齊。吸附模式：`off` / `auto` / `pelvis` / `mouth` / `chest` / `chest_mouth` / `foot` / `armpit` / `left_hand` / `right_hand`。
- 眼神預設跟隨主控臉部，可關閉。這項寫進烘焙結果，改完要重新套用舞台。
- 表情預設、主控顯示、站位、無小鍵盤模式寫入 `SpawnConfig.ini`，回遊戲按 F10。
- 主控顯示 4 段：全部顯示、僅隱藏頭部、僅顯示陰莖、全部隱藏。
- 遊戲內懸浮面板：`Alt+Num0` 或 `Ctrl+Alt+0`。
- 「靠近時不透明」寫入獨立模組 `WAI_NoCameraDither`。
- 內建宿主：秧秧、漂泊者（男）、漂泊者（男・外觀 2）。
- WWMI 匯入把官方角色著色用的原生 alpha（約 102）當成不透明著色，不當成 40% 半透明。真正的半透明只來自 CustomShader 的 blend、覆蓋用 alpha，或作者寫明的混合值。已匯入、且誤存約 102/255 的區段，載入骨架時會依漫反射貼圖再判斷一次；作者寫的 `blend_factor` 會保留。

## 3. 開發與建置環境

| 項目 | 說明 |
|---|---|
| 專案根目錄 | `D:\Dev\WavesAnimationImporter` |
| Rust 工具鏈 | `stable-x86_64-pc-windows-msvc`（`.cargo/config.toml` 設定 `+crt-static`） |
| 版本號 | `Cargo.toml`、`module.json`、`ui/index.html` 目前都是 `1.3.2` |
| 內嵌資源 | `build.rs` 於編譯期 gzip 壓縮 UI、HLSL、宿主與金鑰等 |
| 使用者資料 | `userdata/`、`motions/`。發布包升級時保留 |

建置與打包見 [BUILDING.md](../BUILDING.md)。發布包內的 `使用說明.txt` 由 `tools/package_release.ps1` 寫入。

## 4. 主要模組導覽（`src/`）

- `src/main.rs`：進入點、GUI 與 CLI。
- `src/gui.rs` + `ui/index.html`：WebView2 主視窗與懸浮面板、`/api/*`。
- `src/library.rs`：角色、動作庫、舞台套用、`SpawnConfig.ini` 即時更新、WWMI 服裝開關重套用。
- `src/bake.rs` / `src/physics.rs` / `src/group_bake.rs` / `src/paired.rs`：烘焙、物理、多人舞台、程序化互動姿勢。
- `src/interaction.rs` / `src/face_morph.rs`：吸附、高潮、眼神跟隨、表情。
- `src/pair_align.rs`：成對動作自動對位。
- `src/vmd.rs` / `src/fbx.rs` / `src/gltf_anim.rs` / `src/retarget.rs`：動作解析與重定向。
- `src/pak_reader.rs` / `src/fmodel_char.rs` / `src/wwmi_mod_import.rs` / `src/wwmi_base.rs`：Pak 直讀、角色打包、WWMI 外觀匯入與服裝開關。
- `src/archive.rs`：`.zip` / `.rar` / `.7z`。
- `src/no_dither.rs`：靠近時不透明。
- `src/bgm.rs`：BGM 與按鍵同步。
- `src/preview.rs` / `src/skeleton.rs`：3D 預覽與骨架微調。
- `src/diag.rs` / `src/mod_scan.rs`：診斷報告與衝突 Mod 掃描。
- `src/deps.rs` / `src/wwmi_loader.rs`：XXMI / WWMI / 遊戲路徑與更新。
- `src/live_bridge.rs`：清理舊的 live buffer 檔。正式路徑不靠注入或改過的 `d3d11.dll`。

## 5. 即時更新與必須重烘

寫入 `SpawnConfig.ini`、回遊戲按 F10 即可的項目：站位、朝向、表情預設與 6 軸、主控顯示、生成開關、無小鍵盤模式、部分高潮與液體開關。

必須按「套用舞台到遊戲」的項目：換角色、換動作、改吸附、改眼神跟隨、改物理。調整服裝開關會重新轉換外觀；若該角色已在目前舞台上，程式會再套用一次舞台。

## 6. 核心技術規格

- 遊戲座標與蒙皮矩陣：`vs-cb4` / `vs-cb3` 每根骨頭為列主序 `3x4`。元件空間 `Z` 朝上、單位公分、角色面朝 `+Y`、左側 `+X`。
- 姿態緩衝由 GPU 著色器套用。站位可由 `SpawnConfig.ini` 即時調整。
- 物理模擬與烘焙快取受 `SIM_VERSION` 控制。改模擬演算法時要遞增。

## 7. 常用建置與測試指令

```powershell
cargo test
pwsh tools/build_release.ps1
powershell -ExecutionPolicy Bypass -File tools\package_release.ps1
py -3.13 -B -m unittest tests/test_v1_release.py -v
```

## 8. 文件維護

1. 改版本號時同步 `Cargo.toml`、`module.json`、介面版本標籤，並在 `docs/updateInfo.md` 最上方新增一節。
2. 使用者操作有變時更新 `README.md`、三語新手教學，以及 `tools/package_release.ps1` 裡的 `使用說明.txt` 內容。
3. 不要把未落地的功能寫進手冊。

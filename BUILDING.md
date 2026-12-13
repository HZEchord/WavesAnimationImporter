# 建置與發布

倉庫結構：

- `src/`　原生 Rust 應用程式碼（`main.rs`、`gui.rs`、`bake.rs`、`physics.rs`、`retarget.rs`、`fbx.rs`、`vmd.rs`、`pak_reader.rs`、`wwmi_mod_import.rs`、`fmodel_char.rs`、`library.rs`、`bgm.rs`、`preview.rs`、`embedded.rs` 等）
- `ui/`　內嵌 WebView2 單頁介面（`index.html`，經 `build.rs` 以 gzip 壓縮嵌入執行檔）
- `mod/WuWaBodyAnim/Shaders/`　改寫骨骼與臉部表情的 compute shader（經 `build.rs` 壓縮嵌入）
- `skeletons/`　宿主角色預設骨架對照表、碰撞體、掛件設定與宿主清單
- `tools/package_release.ps1`　`v1.0.0` 單一執行檔打包與 `dist\` 原地更新腳本
- `tests/`　Rust CLI 與發布套件獨立驗證（`tests/test_v1_release.py` 與 `tests/data/` 合成測試動作）
- `docs/`　更新紀錄與開發交接筆記

以下不進版本控制，只留在本機：`userdata/`（動畫庫、設定、快取）、`motions/`（動作檔）、`skeletons/meshes/` 與使用者匯入的額外角色對照表、`mod/WuWaBodyAnim/Buffers/`、`target/`、`dist/`。

## 建置（Rust Windows MSVC）

需安裝 Rust 工具鏈（`stable-x86_64-pc-windows-msvc`，`.cargo/config.toml` 已啟用 `+crt-static`）：

```powershell
cargo test
cargo build --release
```

建置產出為單一靜態 CRT 執行檔 `target\release\WavesAnimationImporter.exe`（< 5 MB，無額外 `.dll` 相依，雙擊開啟原生 WebView2 視窗，帶子命令時作為 CLI 執行）。

## 測試

```powershell
cargo test
py -3.13 -m unittest tests/test_v1_release.py -v
```

## 打包

```powershell
powershell -ExecutionPolicy Bypass -File tools\package_release.ps1
```

輸出 `dist\WavesAnimationImporter-1.0.0.zip` 並原地更新 `dist\WavesAnimationImporter\`（保留既有 `userdata\` 與 `motions\` 聯結）。套件只含單一 `WavesAnimationImporter.exe` 與 `使用說明.txt`。

## 發布新版本

1. 同步修改 `Cargo.toml` 的 `version` 與 `module.json` 的 `version`。
2. 在 `docs/updateInfo.md` 最上方新增一節，記錄變更項目與實測驗證結果。
3. 使用者操作有變時更新 `README.md`。
4. 改了模擬演算法時將 `src/bake.rs` 的 `SIM_VERSION` 遞增，讓舊的烘焙快取失效。

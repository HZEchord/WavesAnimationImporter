# 建置與發布

倉庫結構：

- `launcher/`　啟動器與烘焙程式（進入點 `body_launcher.py`）
- `mod/WuWaBodyAnim/Shaders/`　改寫骨骼的 compute shader
- `skeletons/`　宿主角色的骨架對照表、碰撞體、掛件設定與宿主清單
- `tools/`　加入角色、量測碰撞體、打包等腳本
- `tests/`　單元測試與測試用的合成動作
- `docs/`　更新紀錄與開發交接筆記

以下不進版本控制，只留在本機：`userdata/`（動畫庫、設定、快取）、`motions/`（動作檔）、`skeletons/meshes/` 與由 FModel 匯入的角色骨架對照表、`mod/WuWaBodyAnim/Buffers/`、`build/`、`dist/`。

## 從原始碼執行

```powershell
py -3.13 -m pip install PySide6 numpy Pillow
```

```powershell
py -3.13 launcher/body_launcher.py
```

## 測試

```powershell
py -3.13 -m unittest discover -s tests -p "test_*.py"
```

用到 FModel 匯入角色的測試，在本機沒有對應模型時會自動略過。

## 打包

```powershell
py -3.13 -m pip install pyinstaller
```

```powershell
py -3.13 tools/build_package.py
```

輸出 `dist/WavesAnimationImporter/` 與 `dist/WavesAnimationImporter-<版本>.zip`。套件只含執行檔、著色器與宿主角色的骨架資料，不含遊戲模型、貼圖、動作檔與使用者資料。

## 發布新版本

1. 同步修改 `module.json` 的 `version` 與 `launcher/body_launcher.py` 的 `VERSION`；兩者不一致時打包會中止。
2. 在 `docs/updateInfo.md` 最上方新增一節，寫明改了什麼、驗證了什麼、哪些還沒在遊戲內確認。
3. 使用者操作有變時才更新 `README.md`。
4. 改了模擬算法時把 `launcher/body_anim.py` 的 `SIM_VERSION` 加一，讓舊的烘焙快取失效。

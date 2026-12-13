# 鳴潮動畫匯入器：交接文件

更新日期：2026-12-13（v1.0.0 原生 Rust + WebView2 單一執行檔版）。這份文件寫給接手的 AI 或開發者，讀完應能直接繼續工作。

## 1. 目標與架構演進

把外部動作檔（FBX、VMD）套到《鳴潮》的角色模型上，只在使用者自己的畫面看得到。靈感來自 [EndfieldAnimationImporter](https://github.com/kevindaze/EndfieldAnimationImporter)，架構上**只產生 WWMI（3DMigoto DX11）模組檔案**，由 compute shader 在繪圖層改寫骨骼矩陣，不注入遊戲行程。

`v1.0.0` 已完成自 Python / PySide6 / Blender 全面遷移至 **Rust + Windows WebView2（`tao` + `wry`）單一執行檔**：
- 產出單一靜態 CRT `WavesAnimationImporter.exe`（< 5 MB，3.48 MB；發布壓縮包 1.75 MB），不附帶 `_internal/` 或任何第三方 `.dll`（無需 `Python`、無需 `PySide6`、無需 `Blender`）。
- `#![cfg_attr(not(test), windows_subsystem = "windows")]`：雙擊直接啟動原生 WebView2 UI（無黑窗閃爍）；帶 CLI 參數（如 `info`、`gui-smoke`、`preview-json`、`library-cmd`、`import-motion` 等）時於終端或管道正常輸出。
- 使用 `ui/index.html` 透過自訂 `wai` 非同步協定提供單頁應用程式（主視窗 `1260x820` ＋ `Alt+Num0`/`Ctrl+Alt+0` 切換之 `440x515` 無邊框半透明懸浮面板）。

## 2. 開發與建置環境

| 項目 | 說明 |
|---|---|
| 專案根目錄 | `D:\Dev\WavesAnimationImporter` |
| Rust 工具鏈 | `stable-x86_64-pc-windows-msvc`（`.cargo/config.toml` 設定 `+crt-static`） |
| 內嵌資源 | `build.rs` 於編譯期 gzip 壓縮 `ui/index.html`、`BodyPoseOverride.hlsl`、`FaceMorphOverride.hlsl`、`hosts.json`、`wuwa_keys.json` 及預設 `rover_male`/`yangyang` 骨架 |
| XXMI / WWMI | 執行時自動偵測或透過首次設定精靈從官方發布頁下載可攜版 |
| 保留使用者資料 | `userdata/`、`motions/`、`skeletons/meshes/`、`dist/WavesAnimationImporter/userdata`、`dist/WavesAnimationImporter/motions`（NTFS Junction）皆不可誤刪 |

## 3. 主要模組導覽（`src/`）

- `src/main.rs`：程式進入點、GUI 啟動與完整 CLI 子命令路由（`gui`, `info`, `bake`, `import-motion`, `host-interaction`, `bake-stage`, `write-spawn-config`, `bc7prep-decode`, `pak-discover`, `pak-import`, `import-wwmi-mod`, `import-glb`, `library-cmd`, `preview-json`, `gui-smoke`）。
- `src/gui.rs` + `ui/index.html`：`tao`/`wry` 雙 WebView2 視窗、Win32 原生開檔／選資料夾／ShellExecute、`RegisterHotKey` 全域熱鍵與 `/api/*` 非同步狀態機。
- `src/bgm.rs`：`winmm.dll`（`mciSendStringW`）音樂播放與 `GetAsyncKeyState` `F5`/`F7`/`Alt+Num1~9` 同步輪詢。
- `src/preview.rs`：3D 雙人／多人舞台關節軌跡與網格輪廓取樣（Base64 `f32` LE payload）。
- `src/bake.rs` / `src/physics.rs` / `src/group_bake.rs` / `src/paired.rs`：多核心平行烘焙、彈簧與膠囊碰撞模擬、6 夥伴與 9 組程序化雙臂 IK 互動姿勢。
- `src/vmd.rs` / `src/fbx.rs` / `src/retarget.rs` / `src/face_morph.rs`：原生 VMD + `ufbx` FBX 解析、雙骨 Leg IK、1:1 身高鎖定與 16 通道臉部表情視線。
- `src/pak_reader.rs` / `src/fmodel_char.rs` / `src/wwmi_mod_import.rs`：UE4 `.pak` VFS、原生 `BC7Prep` 解碼、`.glb`/WWMI 外觀 Mod 轉換匯入。
- `src/library.rs` / `src/wwmi_loader.rs` / `src/deps.rs`：角色與動畫庫管理、配對舞台 ZIP 匯出入與 XXMI/WWMI 管理。
- `tools/package_release.ps1` & `tests/test_v1_release.py`：打包成 `< 5 MB` 單一執行檔發布包與獨立測試套件。

## 5. 技術原理

- 遊戲的蒙皮矩陣放在 `vs-cb4` / `vs-cb3`，每根骨頭 3 個 float4（列主序 3x4，平移在 w），矩陣 = 元件空間世界矩陣 × 逆綁定矩陣。元件空間 Z 朝上、單位公分；角色面向 +Y，左邊是 +X。遊戲座標 = glb 的 (x, z, y) × 100。
- 模組用 `TextureOverride`（比對 `vb0` hash 加 `match_first_index`）攔截角色各部位的繪製，執行 compute shader 把骨骼資料複製到 `RWBuffer`、依烘焙好的逐幀緩衝區改寫，畫完再還原。
- 每個部位（區段）送進顯示卡的骨頭順序與骨架檔不同，必須從**畫面傾印**比對得出（`local_to_skeleton`）。這份順序無法從 FModel 匯出檔取得，也猜不出來（已驗證三種排序規則都對不上）。所以**每個角色都需要一次傾印**。
- 緩衝區每筆 80 bytes：`<4f4f4fIfII4f>` = row0、row1、row2、bone_index、weight、mode、anchor、pivot。
  - mode 1：直接取代（anchor 欄 < 16 時把原矩陣存進 SavedAnchors 槽位）
  - mode 5：跟隨錨點，用於非 `Bip001` 開頭的物理骨（頭髮、衣襬）
  - mode 6 / 7：獨立掛件（葫蘆）與其常數項
- 幀間內插在 shader 內做：旋轉線性混合後正交化，平移以關節位置（pivot）為軸心反推。這修掉了「手指被拉長」的問題。

### 動畫片段格式

`wuwa-body-animation` v1 JSON：`fps`、`loop`、`frame_count`、`tracks {骨名: {rotation [[x,y,z,w]…]（相對父骨）, translation [[x,y,z]…]}}`。沒列出的骨頭用綁定姿勢。

### 重定向

骨名別名對應（Mixamo / UE / VRM / Bip / MMD 日文名，52 根）→ 以解剖方向建立身體基底 → 相對靜止姿勢的世界旋轉差套到目標綁定姿勢 → 肢段方向校正 → 骨盆位移依腿長比例縮放。VMD 走內建解析器（含貝茲內插與腳部 IK），FBX 透過 Blender 擷取。

### 烘焙時的後處理（`launcher/body_anim.py`）

1. **扭轉骨分攤**（`apply_twist_bones`、`TWIST_RULES`）：手腕扭轉分到前臂扭轉骨，上臂、大腿的扭轉在根部反轉。
2. **頭髮衣襬擺動**（`simulate_springs`）：離線質點模擬，含重力、阻尼、髮尾漸軟、每幀 4 個子步。`SPRING_PARAMS` 以骨名前綴分組（`Bone_` 頭髮、`Piao_` 衣襬）。整束短於 20 公分的頭髮（瀏海等）不模擬。
3. **身體碰撞**：膠囊碰撞體由 `tools/make_colliders.py` 從模型量出，存在 `<對照表>.colliders.json`。靜止時本來就貼著身體的部位不會被推開。

## 6. 檔案導覽

```
launcher/
  body_anim.py        核心：Skeleton、clip 載入、扭轉骨、擺動模擬、碰撞、封裝緩衝區、mod.ini 樣板、部署
  retarget.py         重定向
  vmd_motion.py       VMD 解析與取樣
  library.py          動畫庫後端（多角色、匯入、改名、刪除、套用、移除）
  body_launcher.py    PySide6 視窗（版本 0.2.0）
  wuwa_pose_launcher.py、pose_anim.py、pose_math_ue4.py   舊的舉手模組啟動器（tkinter），已不使用
mod/WuWaBodyAnim/Shaders/BodyPoseOverride.hlsl             compute shader
skeletons/
  characters.json                       角色登記表 [{id, name, bone_map, mod_name}]
  rover_male_bone_map.json              男漂泊者骨頭對照表（171 根、7 個區段，vb0 3b64306a）
  rover_male_bone_map.props.json        掛件：葫蘆（vb0 ba75f7d1，掛在 HuluProp01）
  rover_male_bone_map.colliders.json    16 個碰撞體
  R2T1PlayerMaleMd10011.glb             男漂泊者模型（164 MB）
tools/
  retarget_vmd.py / retarget_fbx.py     動作檔 → clip JSON（可加 --bake --deploy）
  bake_body_animation.py                clip → 模組（--deploy、--no-spring）
  add_character.py                      新增角色：glb + 傾印 → 對照表 + 碰撞體 + 登記
  map_bones_from_dump.py                比對 glb 與傾印求骨頭順序（add_character 會呼叫）
  make_colliders.py                     從模型量碰撞體
  build_package.py                      PyInstaller 打包
  blender_extract_motion.py             在 Blender 內執行，擷取 FBX 動作
animations/   clip JSON（wavefile.json 是實測用的 MMD 舞蹈）
motions/wavefile/   來源 VMD 與授權說明（作者 hino，可改作與再散布，不可未告知商用）
tests/        test_body_anim(12)、test_library(3)、test_retarget(7)、test_vmd(7)、test_pose_anim(8)、test_pose_pipeline(5)
userdata/     開發用的動畫庫與設定
dist/         打包輸出（0.1.0、0.2.0）
```

## 7. 常用指令

```powershell
# 全部測試（每個檔案單獨跑）
py -3.13 tests/test_body_anim.py

# VMD 一路做到部署
py -3.13 tools/retarget_vmd.py motions/wavefile/wavefile_v2.vmd animations/wavefile.json --deploy

# 只重新烘焙並部署
py -3.13 tools/bake_body_animation.py animations/wavefile.json --deploy

# 開啟啟動器
py -3.13 launcher/body_launcher.py

# 新增角色（傾印資料夾省略時用 WWMI 底下最新的一份）
py -3.13 tools/add_character.py <id> <顯示名稱> <model.glb> [FrameAnalysis 資料夾]
```

部署後一律請使用者在遊戲內按 F10。部署會把舊的 `WuWaLoungeArmRaise` 改名為 `DISABLED_WuWaLoungeArmRaise`（已發生過，不會重複）。

Windows 主控台是 cp950，印日文或特殊符號會出錯；CLI 工具開頭都有 `sys.stdout.reconfigure(encoding="utf-8", errors="replace")`，臨時腳本請設 `PYTHONIOENCODING=utf-8`。

## 8. 目前狀態

### 已在遊戲內確認（男漂泊者）

- 全身動畫播放，所有部位跟隨，影子也跟著動畫。
- 葫蘆跟隨。
- 真實 MMD 舞蹈（WAVEFILE，2810 幀）播放正常。
- 手指拉伸已修。
- 辮子擺動：使用者評價「比較自然了」。
- 身體碰撞：使用者評價「有改善了」。

### 已做但使用者尚未回報結果

- 瀏海改為不模擬（上一版太軟）。碰撞那次部署已包含此修改，使用者沒有再抱怨瀏海。

### 只經離線測試，未在遊戲內驗證

- 扭轉骨分攤（截圖看前臂無明顯擰縮，但沒看過動態）。
- FBX 流程只用合成的 FBX 測過，沒用過真實來源的檔案。
- 多角色機制（每角色獨立模組、啟動器角色選單）：只有男漂泊者一個角色，並存情況未測。
- 啟動器視窗：有畫面渲染檢查與無視窗自我測試，但沒有實際用滑鼠點過每個按鈕；打包版沒跑過 FBX 匯入。

### 女角色

已用 FModel 匯出 5 副骨架（都在 `C:\Tools\FModel\Output\Exports\Client\Content\Aki\Character\Role\` 底下）：

| 角色 | 資料夾 | 骨頭數 |
|---|---|---|
| 卡提希亞 | `FemaleMS/Katixiya/R2T1KatixiyaMd10011` | 257 |
| 莉莉 | `FemaleMS/Lili/R2T1LiliMd10011` | 367 |
| 椿 | `FemaleM/Chun/R2T1ChunMd10011` | 195 |
| 守岸人 | `FemaleM/Shouanren/R2T1ShouanrenMd10011` | 243 |
| 長離 | `FemaleXL/ChangLi/R2T1ChangLiMd10011` | 254 |

- `Bip001*` 主要骨頭命名與男漂泊者相同，重定向與擺動模擬在 5 副骨架上離線跑過，結果正常。
- **卡在傾印**：帳號沒有這些角色，無法傾印，所以還沒有對照表，也沒登記進 `characters.json`。
- 解法：使用者推主線拿到免費角色（秧秧、熾霞、白芷）後，先匯出該角色骨架再傾印；或在角色試用關卡傾印（未驗證模型代號是否與正式角色一致）。

傾印步驟（給使用者）：切到該角色、預設外觀、空曠處、全身入鏡 → 小鍵盤 0 開獵取模式 → F8（畫面凍結數秒）→ 換角色重複 → 小鍵盤 0 關閉。每份約 1 GB。

FModel 匯出步驟：Packages → Search，輸入 `Model/R2T1<名稱>Md10011.uasset` → 對結果按右鍵 → Export → Model → 點右下角「Queued Items」→ Export。

## 9. 已知問題與限制

- **葫蘆只支援男漂泊者**：葫蘆是所有角色共用的同一個模型，多個角色模組同時覆寫會衝突，需要改成單一共用處理。
- **多個角色模組會重複定義同一個 cb hash 的 TextureOverride**（`f02baf77`），WWMI 可能出現重複警告，功能上應不受影響，未實測。
- **莉莉有 258 根物理骨**，可能超過 shader 單一區段 `MAX_ENTRIES 256` 的上限，要看到傾印才知道。
- **擺動參數是照男漂泊者的辮子調的**，套在裙子上可能不合適。
- **碰撞是近似**：軀幹膠囊沒有完整涵蓋左右寬度，頭的半徑偏小（5.5 公分），只擋節點不擋節點之間，手沒有碰撞體。外套下襬根部骨頭固定在身體上，手臂揮過時擋不了。
- **循環接點**：舞蹈跳回開頭時辮子尾端約有 3.5 公分跳動。
- **手臂穿進身體**尚未處理（體型差異造成，需偵測手腕進入軀幹時外推並反算手肘）。
- **遊戲原本的衣物物理**是照真實待機姿勢算的，繪圖層改不了。
- **武器等其他掛件**未處理。
- **只改畫面**：碰撞、鏡頭、腳部 IK、其他玩家看到的樣子都不變。
- 啟動器表格的「長度」「來源」欄寬會被截斷（小問題）。
- 烘焙 94 秒的舞約需 1.5～2 分鐘，緩衝區約 37 MB。
- FModel 目前開著兩個視窗（其中一個是多開的），可關掉一個。

## 10. 打包

- `py -3.13 tools/build_package.py` → `dist/WuWaAnimationImporter-<版本>.zip`（約 53 MB，免安裝資料夾）。
- 版本號在 `launcher/body_launcher.py` 的 `VERSION`。
- 現有 0.1.0 與 0.2.0 只算可行性階段的快照。
- **使用者明確要求先不要急著打包**，之後還有大修改。建議的下一個打包時機：女角色能正常播放、手臂穿模處理完之後。

## 11. 建議的下一步

依優先順序：

1. **快捷鍵槽位**：小鍵盤 1～9 各放一支動畫，遊戲內切換，加 ↑↓ 調速（0.5～2 倍）。目前每換一支都要重新烘焙再按 F10，是日常使用最卡的地方；這會改動模組結構（多支動畫烘進同一個模組），越早定越好。
2. **手臂穿進身體**：沿用現有碰撞體。
3. **女角色**：等帳號有角色後傾印，跑 `add_character.py`，再調裙子與長髮的擺動參數、處理葫蘆共用問題。
4. **啟動器的預覽與裁剪**：骨架預覽、時間滑條、標記起訖另存片段。
5. **武器掛件**、**用真實 FBX 實測**。

使用者最後被問到「先做快捷鍵槽位，還是先去推主線拿角色」，尚未回答。

## 12. 補充（2026-12-10 05:45）

- 帳號已取得秧秧（FModel 路徑推測為 `FemaleM/Yangyang/R2T1YangyangMd10011`，尚未匯出）。
- 使用者新做了兩份傾印：`FrameAnalysis-2026-12-10-053606`（畫面上是男漂泊者，vb0 3b64306a）與 `FrameAnalysis-2026-12-10-054330`（畫面上是秧秧，候選模型 vb0 4684b2e8、30032 個頂點，尚未與 glb 比對確認）。
- 下一步：在 FModel 匯出秧秧模型 → `py -3.13 tools/add_character.py yangyang 秧秧 <glb> D:\git\XXMI-Launcher\WWMI\FrameAnalysis-2026-12-10-054330` → 用啟動器或 `retarget_vmd.py` 替她做動畫並部署 → 請使用者按 F10。
- 注意：用電腦操作工具「開啟 Fmodel」每次都會多開一個新的 FModel 行程，且遊戲在前景時視窗不會跳到前面；需要使用者自己切到 FModel 視窗。

## 13. 補充（2026-12-10 05:55）：秧秧已加入

- 秧秧已匯出（`C:\Tools\FModel\Output\Exports\...\FemaleM\Yangyang\R2T1YangyangMd10011\Model\R2T1YangyangMd10011.glb`）、比對 `FrameAnalysis-2026-12-10-054330` 成功：vb0 `4684b2e8`，177 根骨頭、8 個區段，對照表檢查全部通過。已登記進 `skeletons/characters.json`（id `yangyang`，模組 `WuWaBodyAnim_yangyang`），碰撞體也已產生。
- 秧秧的物理骨命名和男漂泊者不同（`HairLong_Bone`、`HairF_Bone`、`Fadai_Bone`、`R_Skirt_Bone`、`Bone_Piao`、`L_ChestBone`）。因此 `body_anim.py` 改用 `spring_kind(name)` 以關鍵字分類（含 "Hair" → 頭髮，其餘 → 布料；含 Prop/Root/Chest/Facial/Face/Eye 的不模擬），`SPRING_PARAMS` 的鍵改為 `"hair"`、`"cloth"`。
- WAVEFILE 舞蹈已替秧秧匯入並部署到 `Mods\WuWaBodyAnim_yangyang`（與男漂泊者的 `WuWaBodyAnim` 並存）。**尚未在遊戲內確認**：使用者需按 F10。要觀察的重點：模型是否正常、兩個模組並存是否衝突（同一個 cb hash 的 TextureOverride 重複定義）、裙子與長髮的擺動幅度、葫蘆（秧秧的葫蘆不會跟隨）。
- `FrameAnalysis-2026-12-10-053606` 是男漂泊者的重複傾印，可刪。`054330` 與 `023444` 請保留。
- 有兩個 FModel 行程在執行，可關掉一個。

## 14. 補充（2026-12-10 06:20）

- **秧秧已在遊戲內確認**：舞蹈正常播放，與男漂泊者的模組並存無衝突（使用者確認切回男漂泊者也正常）。
- **葫蘆每個角色的模型不同**：男漂泊者是 vb0 `ba75f7d1`（4 根骨頭），秧秧是 `4570b426`（6 根骨頭、4054 個頂點，在傾印 `054330` 的 draw 000235）。所以不會跨模組衝突，各角色各自一份 `<id>_bone_map.props.json` 即可。新增角色時要在傾印裡找「該角色獨有、約 19×12×12 公分、cb 為 f02baf77 且前幾根骨頭是單位矩陣」的小模型，並從它的 vb4 數出用到幾根骨頭。秧秧的葫蘆設定已部署，**尚未得到使用者確認**。
- **碰撞補強**（針對使用者回報「手臂和頭髮互穿」）：新增手掌碰撞體（含手指頂點）、頭髮粗細 4 公分與布料 0.8 公分（`SPRING_PARAMS` 的 `thickness`）、骨頭中段也檢查碰撞、求解改成最多迭代 4 次。秧秧長髮中心線落在手臂/手掌內的比例由 0.40% 降到 0%（前 30 秒）。兩個角色都已重新部署，**尚未得到使用者確認**。
- 使用者回報：彎腰時只有角色後跳會出現短暫、不嚴重的穿模，可接受。
- 秧秧傾印裡另有一個 1666 個頂點、約 31×95×30 公分的模型 `d0b6a2ca`，推測是背上的武器，尚未處理。

## 15. 補充（2026-12-10 06:35）

- 使用者已在遊戲內確認：秧秧的葫蘆會跟著動；手臂與頭髮的碰撞（手掌碰撞體、頭髮粗細 4 公分、中段檢查）「剛剛好」，參數不要再動。
- 目前已驗證的角色：男漂泊者、秧秧。下一步由使用者決定（候選見第 11 節）。

## 16. 補充（2026-12-10 08:30）：換模型與多宿主（v0.3.0）

由另一個 AI 在 06:36–08:10 之間完成，本節為事後檢查的整理。

- **換模型（custom_mesh）**：`skeletons/characters.json` 裡帶 `"custom_mesh": true, "host": "<宿主 id>"` 的角色（守岸人 shouanren、長離 changli、椿 chun、卡提希亞 katixiya、莉莉 lili），會把自己的網格與貼圖畫在宿主（使用者擁有的角色）身上。網格在 `skeletons/meshes/<id>/`（Index/Position/Vector/Texcoord/Color/Blend8/Blend16.buf 與 Textures/*.dds）。
- **宿主定義**：`skeletons/hosts.json`，目前有 `yangyang`（vb0 4684b2e8，blend_stride 8）與 `rover_male`（vb0 3b64306a，blend_stride 16）。內含各區段的 first_index/index_count、貼圖槽的 format+dhash（用來做 `ps-t[Filter...]` 替換）、要隱藏的葫蘆與武器 vb0。新增宿主仍需要畫面傾印。
- **實作位置**：`launcher/fmodel_char.py`（讀 FModel 的 glb、轉 dds、把 primitive 分配到宿主區段 `route_primitives_to_host`、`import_fmodel_glb`、`switch_character_host`）；`body_anim.py` 的 `MOD_INI_CUSTOM_MESH` 與 `_bake_custom_mesh_to_mod`（宿主區段 `handling = skip` 後以 `drawindexed` 畫自訂網格）。換模型的骨頭一律 `MODE_REPLACE`（因為遊戲的骨骼緩衝區是宿主的，不能拿來當錨點）。
- **多人**：每個宿主一個模組，可同時存在；`deploy()` 會自動把同一宿主的其他本工具模組改名為 `DISABLED_*`，`Library.apply()` 也會清掉同宿主的 applied 紀錄。
- **其他改動**：`MAX_ENTRIES` 256 → 341（著色器同步）；「從頭播放」F6 → F5；啟動器 `VERSION = "0.3.0"`，新增「匯入 FModel 角色」對話框與宿主選單；新增 `start_importer.bat`、`tools/add_fmodel_character.py`、`tests/test_fmodel_char.py`。
- **驗證狀態**：全部測試通過（44 項）。五個角色的網格都檢查過索引、骨頭編號、區段分配，無越界；單一 primitive 最多骨頭 100–116。**使用者已在遊戲內確認守岸人（宿主秧秧）正常**。長離、椿、卡提希亞、莉莉只匯入了 WAVEFILE，尚未套用過；以男漂泊者為宿主也沒試過。
- **已知限制**：換模型的角色沒有葫蘆與武器（宿主的被隱藏，替換角色的沒畫）；長離與椿的星星徽章（MI_5XingStar）未分配；守岸人與椿會隱藏宿主的 Body 區段。
- **目前部署**：`WuWaBodyAnim`（男漂泊者）、`WuWaBodyAnim_shouanren`（守岸人→秧秧）；`DISABLED_WuWaBodyAnim_yangyang` 為秧秧本人的模組。
- `motions/lamb/lamb.vmd`、`motions/gokuraku/gokuraku.vmd` 是新放進來的動作，尚未匯入動畫庫。
- XXMI 啟動等待時間已改為 90 秒（`XXMI Launcher Config.json` 的 `start_timeout` 與 WWMI 的 `process_timeout`；備份為 `.bak`）。原因是記憶體吃緊時遊戲啟動超過 30 秒會被誤報失敗。

## 17. 補充（2026-12-10 08:40）：另一個 AI 對話中未及總結的決定

來源：使用者貼上的對話紀錄（未經我驗證的部分已標明）。

- **按鍵**：F7 = 開關動畫／角色替換；F5 = 從頭播放（F6 是 WWMI 內建的模組總開關，故改掉）；F10 = 重新載入；F8 = 畫面傾印（平常別按）。已在程式碼確認 F5/F7。
- **模組預設為開啟**，所以登入畫面的角色也會跳舞。使用者問過如何關閉；對方提議可改成預設關閉，使用者尚未決定。
- **使用者要的下一步**（對方已承諾、尚未動工）：
  1. 動作槽位：一個角色一次帶最多 9 支動作，遊戲內用 `Alt+1–9` 切換、`Alt+↑/↓` 調速（0.5x–2.0x）。單按數字鍵會撞到鳴潮切隊友與 3DMigoto 偵錯鍵，所以用 Alt 組合。槽位 1 預設放 WAVEFILE。
  2. 多角色同框：單一宿主的一次繪製中，在渲染層多畫出第 2–4 位角色（各自的模型、動作、相對位置與朝向）。對方聲稱可行，**尚未實作也未驗證**（光影、描邊、陰影是否正常都未知）。
  3. 多人動作的 1:1 座標鎖定（不各自依身高縮放位移）與公分級位置微調。
  4. 胸部物理、表情（ShapeKeys）— 遠期。

## 18. 補充（2026-12-10）：動作槽位、調速、同框夥伴（v0.5.0）

- **動作槽位**：`settings["slots"][角色] = {"1": clip_id, …}`（`Library.slots_of / slot_of / set_slot`）。`Library.apply(clip_id)` 會把沒有槽位的片段放到槽位 1，然後呼叫 `apply_character(角色)` 把該角色全部槽位烘成一個模組（`body_anim.bake_slots_to_mod`）。編號最小的槽位緩衝區叫 `Pose_<名稱>.buf`，其餘是 `Pose_<名稱>_S<槽位>.buf`；mod.ini 以 `$anim_slot` 選擇。遊戲內 `Alt+1–9` 切換（`[KeySlotN]`），切換時從頭播放。所有本工具的模組都綁同樣的鍵，所以多個角色會同步切換。
- **調速**：`Alt+↑/↓`，每次 0.25，範圍 0.5–2.0。幀位置 = `$anim_base + (time - $anim_start) * $anim_fps * $anim_speed`，變速時先把已播放幀數存進 `$anim_base`，畫面不跳。
- **同框夥伴**（`launcher/group_bake.py`、`launcher/partner_dialog.py`、`tests/test_group.py`）：`settings["partners"][主角色] = [{"character","right","forward","up","yaw"}]`，最多 3 位，夥伴必須是 FModel 匯入的角色。主角色的 mod.ini 各區段留有標記 `; @PARTNERS_FULL n`（區段照常畫或被隱藏）與 `; @PARTNERS_INNER n`（主角色已換自訂網格）；`group_bake.add_partners` 把標記換成夥伴的繪製指令（換網格 → 換貼圖 → `$pose_actor = n` → ApplyBodyPose → drawindexed）。夥伴的蒙皮矩陣在烘焙時乘上 `placement_matrix`（+X 是角色左邊，所以「往右」取負）。`; @ACTOR_PARAMS` 換成各夥伴各槽位的幀數／fps／循環。夥伴播自己同號槽位的動畫，沒有同號就播他編號最小的。夥伴不會另外產生模組。
- **驗證狀態**：測試全過（含新的槽位測試與 3 項同框測試：資源與指令清單都有宣告、if/endif 成對、位移正確）。**遊戲內尚未驗證**：Alt 組合鍵是否被遊戲吃掉、同框夥伴的光影／描邊／影子、以男漂泊者為宿主的自訂網格（Blend16）。
- **已知限制**：每個槽位都要完整烘焙一次（長動畫每支一到三分鐘，沒有快取）；夥伴沒有 1:1 座標鎖定（各自依身高縮放位移）；宿主被視錐裁切時夥伴一起消失。
- `motions/lamb/lamb.vmd`、`motions/gokuraku/gokuraku.vmd`（來源不明，由先前的 AI 放入）已匯入男漂泊者與守岸人的槽位 2、3（原地播放）。

## 19. 補充（2026-12-10 09:45）

- **再按一次停止**：正在播的槽位再按 Alt+同一數字 → `$body_anim_enabled = 0`（回到遊戲原樣／宿主外觀）。**調速級距改為 0.1**。
- **裁切**：`entry["trim"] = [開始秒, 結束秒]`（`Library.trim_of / set_trim / clip_for_bake`），原始片段不動，烘焙時才裁；最短 0.2 秒。啟動器有「只播放 X 到 Y 秒」。
- **烘焙快取**：`userdata/cache/<clip_id>_<key>.npy`（float32 蒙皮矩陣）。key 由片段檔時間、裁切、循環、頭髮開關、`body_anim.SIM_VERSION`、`SPRING_PARAMS`、不模擬的種類、骨架檔時間組成。**改模擬算法時要把 `SIM_VERSION` 加一**。
- **胸部擺動**：`spring_kind` 回傳 `"chest"`（名稱含 Chest），參數偏硬、最大 9 度。設定 `chest_physics`（預設開）。`Library.chest_physics_for` 規定孩童體型（來源路徑含 FemaleS / MaleS）一律不模擬。FemaleMS（卡提希亞、莉莉）是嬌小的成年體型，2026-12-10 10:20 起照常模擬（原本誤把它和 FemaleS 歸在一起）。
- **耗時實測**：男漂泊者三支舞（2810＋7192＋6543 幀）約 10 分鐘；守岸人三支約 27 分鐘，加長離夥伴一支再 5 分鐘。有快取後重套不用重算。
- **目前部署**（09:42，**不含胸部擺動**，因為在那之前開始烘）：`WuWaBodyAnim`（男漂泊者，槽位 1 WAVEFILE／2 Lamb／3 極樂淨土，213 MB）；`WuWaBodyAnim_shouanren`（守岸人→秧秧，同三個槽位，同框夥伴長離在右邊 90 公分、三個槽位都跳 WAVEFILE，833 MB）。全部待使用者遊戲內驗證。
- **架構上做不到**：遊戲內面板、逐格預覽、自由相機、VR。**可做未做**：配對動畫存檔與 ZIP 匯出入、循環區段、支撐模式、主角色整體位移、基本表情。

## 20. 補充（2026-12-10 10:50）：替換角色輪流顯示、平行烘焙

- **替換角色**（使用者要的是「可切換角色」而非多人同框）：夥伴設定多了 `"alternate": true`。替換角色站在主角色的位置（忽略位移），mod.ini 用 `$char_sel` 決定畫誰：主角色的繪製包在 `; @PRIMARY_BEGIN/END` → `if $char_sel == 0`，第 n 位替換角色包在 `if $char_sel == n`。遊戲內 `Alt+→` / `Alt+←` 輪流（`[KeyCycleCharacter]`，type = cycle）。主角色必須是 FModel 匯入的角色；宿主本人當主角色時會丟 ValueError。夥伴視窗每列可選「替換」或「同框」。
- **平行烘焙**：`launcher/bake_worker.py`，每支未快取的動畫各用一個行程算蒙皮矩陣並寫快取；`Library.prewarm` 在 `apply_character` 開頭自動呼叫（兩支以上未快取且合計 ≥1500 幀時）。也可單獨執行 `py -3.13 launcher/bake_worker.py 角色id …`。實測六支長舞同時算約 14 分鐘（循序約 50 分鐘）。CUDA 評估過不划算（每格資料量小且格與格相依）；更有效的是把模擬改成同層骨頭批次計算，尚未做。
- **目前部署（10:48，含胸部擺動）**：`WuWaBodyAnim`（男漂泊者，三個槽位，213 MB）；`WuWaBodyAnim_shouanren`（秧秧位置：守岸人／長離／卡提希亞輪流，各三個槽位 WAVEFILE／Lamb／極樂淨土，1.7 GB，緩衝區 1094 MB）。已離線檢查：檔案齊全、資源都有宣告、無殘留標記。**遊戲內全部尚未驗證**（Alt 組合鍵、切換角色、1.7 GB 的載入時間與記憶體）。
- `userdata/cache` 目前 935 MB，可整個刪除（會重算）。

## 21. 補充（2026-12-10 18:00）：EAI 式未擁有角色動態生成、XXMI/WWMI 載入器整合與 BC3 大幅瘦身（v0.6.0）

對齊朋友的 `EndfieldAnimationImporter (EAI)` 模型生成體驗與載入器整合（維持正式服安全路線，不繞過騰訊 ACE 反作弊、不改 `.pak/.sig`）：

- **EAI 式「未擁有角色生成器 & 白名單」（GPU 即時站位，免重烘 `.buf`）**：
  - `mod/WuWaBodyAnim/Shaders/BodyPoseOverride.hlsl`：新增 `IniParams[2]`（`x2 = PlaceOffsetX = -right_cm`、`y2 = PlaceOffsetY = forward_cm`、`z2 = PlaceOffsetZ = up_cm`、`w2 = PlaceYawDeg`）的 Component-Space `ApplyPlacement(...)`，支援 `MODE_REPLACE (1)`、`MODE_FOLLOW_ANCHOR (5)`、`MODE_GOURD (6)`。
  - `launcher/group_bake.py`：`MAX_PARTNERS` 擴充至 `6`，所有夥伴姿態緩衝區一律在角色自身原點 `(0,0,0)` 烘焙（**不再把 `placement_matrix` 烘死進幾百 MB 的 `.buf`**），原地旋轉時以自身雙腳為軸心自轉而非繞宿主公轉；同時去重共用貼圖資源 `ResourceGTex*`。
  - 支援三種夥伴模式：`"spawn"`（生成白名單，預設站宿主正前方 120 cm 面對玩家 `yaw=180°`）、`"companion"`（固定同框伴舞）、`"alternate"`（原位替換自訂網格主角）。
  - 獨立輸出 `SpawnConfig.ini`（`post $spawn_enabled`、`post $spawn_sel`、`post $p{n}_right/forward/up/yaw`），啟動器內按 **「⚡ 僅更新站位（0.01 秒免重烘）」**（`Library.update_spawn_config_live()`）即可直接改寫已部署模組的 `SpawnConfig.ini`。
  - `; @PARTNERS_FULL` 移出 `if $body_anim_enabled == 1` 外：按 **`F7`** 只暫停玩家宿主自己的動作，**生成的未擁有角色會繼續跳舞**，讓玩家可自由走動 360° 環繞觀賞或拉近鏡頭！
  - **遊戲內 0 秒即時熱鍵（免按 `F10`）**：
    - `Alt + G`：一鍵生成／隱藏未擁有角色（`$spawn_enabled`）
    - `Alt + ]` / `Alt + [`（無 `alternate` 時 `Alt + →` / `Alt + ←` 亦同）：輪流切換白名單角色（`1 → 2 → … → 0`，切到 `0` 時**白名單全員同時同框齊舞**）
    - `Alt + I / K / J / L`：前後左右即時微調 `±10 cm`
    - `Alt + U / O`：左右原地旋轉 `±15°`
    - `Alt + PgUp / PgDn`：上下高度微調 `±2 cm`
    - `Alt + 0`：重設即時位移微調並恢復 `1.0x` 速度
- **鳴潮模組載入器（XXMI / WWMI）直連整合 + `EAILIVE2` 熱更新橋接**：
  - `launcher/wwmi_loader.py`：自動偵測 `D:\git\XXMI-Launcher`，解析 `XXMI Launcher Config.json`（`XXMI 1.4.5`、`WWMI 1.2.2`、逾時秒數、已啟用模組），並在 `body_launcher.py`（`VERSION = "0.6.0"`）頂部提供 **「▶ 啟動鳴潮（自動掛載 WWMI）」**（呼叫官方無介面指令 `"XXMI Launcher.exe" --nogui --xxmi WWMI` 自動配置 DX11 與注入 `d3d11.dll`）。
  - `launcher/live_bridge.py` + `tools/build_wwmi_xxmi.py`：移植 EAI 的 `EAILIVE2` 檔案映射熱更新協定（`8B magic + 8B FILETIME + payload`）與 `SpectrumQT/XXMI-Libs-Package` 自動修補編譯腳本（待本機安裝 VS C++ Build Tools 並於 XXMI 開啟 `unsafe_mode` 後即可免 `F10` 串流 `.buf`；預設維持官方簽章 `d3d11.dll` 確保 100% 穩定掛載）。
- **模組體積與載入速度大幅瘦身（縮小 63.5%）**：
  - `launcher/fmodel_char.py`：實作向量化 NumPy **BC3 (DXT5)** DDS 壓縮（上限 `1024px`；法線貼圖 `_N` 與 `_Skin` ramp 保持無損 `R8G8B8A8` 避免光影色塊），並分離 `id_mask (*_ID)` 與 `type_mask (*_FTM)` 讓 `yangyang` 與 `rover_male` 雙宿主皆不串色。同時支援「掃描 FModel 庫」一鍵匯入 `C:\Tools\FModel\Output\Exports` 角色。
  - 既有 5 位角色重壓縮並新增 `yangyang_fmodel`、`rover_male_fmodel` 後，`skeletons/meshes/` **7 位角色總計僅 `213.4 MB`**（原本 5 位就要 `1,181.5 MB`，每位從 ~236 MB 降至 `18.1–34.8 MB`），且保留 `bone_map` 時間戳使 `userdata/cache` 935 MB 快取 100% 命中免重算。
  - `launcher/body_anim.py` 新增 `compact_skin_and_clip()`（預設開啟）：超過 900 幀（>30 秒）的長舞自動以 `15 fps` 封裝 `.buf`（物理仍在 30 fps 模擬、GPU 端雙格插值），緩衝區再減半。
- **驗證與目前部署狀態**：
  - 53 項單元測試全數通過（`tests/test_*.py`），啟動器 v0.6.0 `--smoke-test` 介面驗證通過。
  - 已部署至 `D:\git\XXMI-Launcher\WWMI\Mods`：
    1. `WuWaBodyAnim`（**男漂泊者 + EAI 生成白名單：守岸人、長離、卡提希亞**，全員皆帶槽位 `1=WAVEFILE / 2=Lamb / 3=極樂淨土`，共 `734.0 MB`）。
    2. `WuWaBodyAnim_shouanren`（秧秧位置：守岸人＋長離／卡提希亞輪流切換，三支舞齊備，從原本 `1,726.8 MB` 降至 **`629.9 MB`**，部署僅需 5.8 秒）。

## 22. 補充（2026-12-11）：v0.7.0 ～ v0.9.5 與重灌後環境遷移

- **架構演進（v0.7.0 → v0.9.5）**：
  - **免 FModel 封包直讀與外觀 Mod 匯入**：`launcher/pak_reader.py`（配合 `skeletons/wuwa_keys.json`）直接掃描並解析《鳴潮》`.pak`／`HD/*.pak` 與純 NumPy `BC7Prep` 解碼；`launcher/wwmi_mod_import.py` 支援匯入社群 WWMI 外觀 Mod。
  - **雙人互動舞台與遊戲內懸浮面板**：`launcher/stage_panel.py` 為主控與生成角色提供 2D 站位拖曳與免重烘更新；`launcher/overlay_panel.py` 提供 `Alt+Num0` 無邊框置頂半透明控制面板與 `Ctrl+Alt+Insert` 第一人稱隱藏主控；`launcher/paired_interaction.py` 實作 9 組雙臂解析解 IK 互動姿勢與夥伴自動視線。
  - **臉部表情、防浮空 Leg IK、3D 舞台預覽與 BGM 同步**：`launcher/face_morph.py` + `mod/WuWaBodyAnim/Shaders/FaceMorphOverride.hlsl` 驅動 16 通道 `UMorphTarget` 表情／口型／自動眨眼／眼神；`launcher/retarget.py` 加入 `foot_ik` 防浮空與防滑步；`launcher/preview_dialog.py` 支援雙人 3D 舞台輪廓預覽；`launcher/bgm_player.py` 以 `winmm.dll`＋唯讀 `GetAsyncKeyState` 偵測 `F5` / `F7` / `Alt+Num1~9` 同步播放 BGM。
  - **彈簧物理向量化**：`launcher/body_anim.py` 的 `simulate_springs` 改用拓撲分層批次計算與 `_orthonormalize_batch`，維持 `SIM_VERSION = 3` 快取相容性。
- **系統重灌與路徑遷移（2026-12-11）**：
  - 專案與 XXMI 路徑從 `D:\git\*` 遷至 `D:\Dev\*`；遊戲路徑遷至 `D:\Games\SteamLibrary\steamapps\common\Wuthering Waves\Wuthering Waves Game`。
  - `tests/test_body_anim.py`、`tests/test_fmodel_char.py`、`tools/build_wwmi_xxmi.py` 已改為相對兄弟目錄查找，不再寫死 `D:\git`。


# WavesAnimationImporter (WAI v1.3.2) AI 輔助排錯與架構指南

版本時間軸見 [updateInfo.md](updateInfo.md)。目前工作樹版本是 1.3.2。

> **給使用者的話**：遇到問題時，請在 WAI 啟動器點擊頂部「診斷 Log」、底部狀態列或「系統」頁裡的匯出診斷 Log（會產生已自動遮罩個人帳號名稱的 `.log` 診斷報告），然後**連同本檔案（`AI排錯與架構指南.md`）與匯出的診斷報告**一起丟給任何你慣用的 AI 助手（ChatGPT / Claude / Gemini 等），即可快速精準定位原因。

---

## 一、給使用者的一鍵複製提問範本

```text
我使用《鳴潮》動作工具 WavesAnimationImporter (v1.3.2) 時遇到問題。
隨附檔案為官方隨附的「AI排錯與架構指南.md」以及從啟動器匯出的診斷報告「.log」。
請先閱讀指南中的安全邊界、設定與三大日誌區塊判讀方式，再結合報告幫我判斷原因與解決步驟：

1. 我剛才執行的操作是：（例如：按「從遊戲直讀角色」／按「套用舞台到遊戲」／進遊戲按 F10）
2. 實際看到的畫面或錯誤訊息：（例如：跳出錯誤視窗／角色沒出現／貼圖破圖）
```

---

## 二、給 AI 助手的系統背景與安全邊界（必讀）

如果你正在協助使用者排查本工具問題，請務必遵守以下架構事實，**不要給出錯誤方向或危險建議**：

1. **本質與運作原理**：
   - `WavesAnimationImporter.exe` 是一個使用 **Rust + Windows WebView2** 編寫的單一可執行檔（< 5 MB，無須 Python 或 Blender），搭配 **XXMI Launcher / WWMI（3DMigoto DirectX 11）** 運作。
   - **本工具絕不讀寫遊戲行程記憶體、絕不注入 DLL 到遊戲行程、絕不修改《鳴潮》遊戲本體檔案，也不會模擬送出鍵盤按鍵**。
   - 所有動作、物理（胸部重力、頭髮衣襬膠囊碰撞）、雙人 IK 姿勢、臉部表情覆蓋與液體效果，都是在工具端離線計算／烘焙為 3DMigoto 靜態或動態緩衝區（`.buf`）、紋理（`.dds`）、Compute Shader（`.hlsl`）與組態（`mod.ini` / `SpawnConfig.ini`），寫入 `WWMI\Mods\WuWaBodyAnim\`（以及單角色替換模組資料夾），由遊戲啟動 DX11 時透過 WWMI / 3DMigoto 在 GPU 繪圖階段套用。
   - 目前介面是播放、校準、高潮、表情、外觀、系統六頁。最多生成 6 位夥伴。支援遊戲封包直讀、WWMI 外觀匯入、匯入後調整服裝開關、成對對位、一鍵體位對齊、眼神跟隨、表情預設、主控 4 段顯示、懸浮面板、無小鍵盤模式。
   - 使用規則：套用後回遊戲按 F10；更新紀錄寫明需要重新匯入時要重匯；不要把程式放在 `Program Files`；第三方模組有服務條款風險；不要散布遊戲匯出資產。
2. **禁止給出的錯誤排錯建議**：
   - **禁止**建議使用者關閉防毒對遊戲本體注入外部 DLL、使用 Cheat Engine / 記憶體修改器，或下載不明第三方破解檔。
   - **禁止**建議以「遊戲切換成 DirectX 12」解決問題：WWMI / 3DMigoto **僅支援 DirectX 11**。
   - 遇到 Pak 金鑰不足或 Oodle 問題，只應透過官方正當管道（遊戲安裝目錄自帶的 `oo2core_*_win64.dll`、本工具內建同步／匯入 `wuwa_keys.json` 或 FModel `AppSettings.json`）。

---

## 三、檔案與資料夾結構總覽

### 1. 啟動器所在目錄（`app_root` / `data_dir`）
| 路徑 | 用途說明 |
|---|---|
| `WavesAnimationImporter.exe` | 主程式（啟動器主視窗＋`Alt+Num0` 遊戲懸浮面板＋CLI 工具＋多執行緒烘焙引擎）。 |
| `使用說明.txt` | 隨附給玩家的完整操作手冊與快捷鍵表。 |
| `AI排錯與架構指南.md` | 本文件（供使用者搭配診斷 Log 提供給 AI 閱讀）。 |
| `motions\` | 使用者放置動作檔的資料夾（支援 `.vmd`、`.fbx`、`.glb`、`.gltf`，可帶子資料夾）。 |
| `userdata\settings.json` | 全域設定：`wwmi_mods_dir`、`xxmi_root`、`game_dir`、`fmodel_exports_dir`、當前主控角色 `character`、槽位 `slots`、舞台夥伴 `partners`、`pair_calibrations`（`host->partner` 記憶）、`bone_rot_offsets`（單根骨架旋轉微調）、`host_vis_mode`、`attach_mode`、`climax_*`、`liquid_enabled`、`audio_link_enabled`、`no_numpad_mode`、`language` 等。 |
| `userdata\library.json` | 已匯入的動作片段索引（ID、來源檔名、幀數、FPS、循環、裁切區間與所屬角色）。 |
| `userdata\pairs.json` | 已儲存的雙人／多人配對舞台清單。 |
| `userdata\clips\*.json` | 轉檔並重對應後的各動作骨盆與骨骼資料檔。 |
| `userdata\skeletons\characters.json` | 角色清單（含 `custom_mesh`、`host`、`source_kind` 等欄位）。 |
| `userdata\skeletons\hosts.json` | 擴充的場上宿主表（透過「從 WWMI Mod 新增場上宿主…」新增的宿主定義會寫入此檔，啟動時與內建 `rover_male`、`yangyang` 合併）。 |
| `userdata\skeletons\meshes\<char_id>\` | 自訂角色網格與骨架資料（`Position.buf`、`Blend.buf`、`MorphIndices.buf`、`MorphDeltas.buf`、`Textures\*.dds` 等）。 |
| 角色資料目錄裡的 `<char_id>.wwmi_import.json` | WWMI 外觀上次匯入的來源路徑與服裝開關。供「調整服裝開關…」重新烘焙。來源檔被移走時會要求放回或重新匯入。 |
| `userdata\sounds\` | 互動與高潮自訂音效資料夾，含 `impact\`、`oral\`、`climax\`、`voice_light\`、`voice_deep\` 五個子目錄（放入 `.wav` 或 `.mp3` 即可覆寫預設合成音效）。 |
| `userdata\wuwa_keys.json` | 玩家透過「線上同步」、「匯入金鑰檔」或「手動貼上金鑰」儲存的 Pak AES 金鑰設定（優先於內嵌金鑰）。 |
| `userdata\logs\wai.log` | **程式執行與錯誤日誌**（每次啟動、嚴重錯誤、API 例外、WebView2 前端錯誤與 Rust panic 都會自動寫入，上限 `512 KB`，超過自動保留最新 `256 KB`）。 |

### 2. 部署到 WWMI 的模組目錄（`<WWMI\Mods>\WuWaBodyAnim\`）
| 檔案／資料夾 | 用途說明 |
|---|---|
| `mod.ini` | WWMI / 3DMigoto 主設定檔：定義按鍵綁定（`F5/F7/F10`、`Ctrl+Alt+M/L/Insert`、`Alt+Num1~9`）、Hash 替換、Shader 呼叫與 `[CustomShaderLiquid]`。 |
| `SpawnConfig.ini` | **免重烘熱切換設定**：保存 `$spawn_enabled`、`$host_vis`（`0` 全部顯示 / `1` 僅隱藏頭部第一人稱 / `2` 僅顯示陰莖 / `3` 全部隱藏）、`$hide_host`、`$spawn_sel`、`$no_numpad`、表情預設與 6 軸數值、高潮連動 `$climax_*`、液體開關 `$liquid_*`，以及 `$p1..6_{right,forward,up,yaw}`。修改後遊戲按 `F10` 生效。眼神跟隨與吸附模式會寫進烘焙結果，改完要重新套用舞台。 |
| `Shaders\BodyPoseOverride.hlsl` | 骨骼皮膚變換 Compute Shader。 |
| `Shaders\FaceMorphOverride.hlsl` | 16 通道臉部表情覆蓋 Compute Shader（優先級：`嘴部吸附 > 高潮自動階段／表情預設 > 原動畫表情`）。 |
| `Shaders\LiquidOverride.hlsl` | 男主高潮／體外／口交／骨盆 3D 光澤液體粒子與水滴網格 Compute Shader。 |
| `Buffers\Pose_*.buf` / `Morph_*.buf` | 烘焙完成的每幀骨骼矩陣與表情權重緩衝區。 |
| `Meshes\P*` / `Meshes\Liquid_*.buf` | 生成角色與液體效果之 GPU 網格緩衝區。 |
| `Textures\*.dds` | 生成角色貼圖與 `_liquid_gloss.dds` 高光貼圖。 |

---

## 四、`WAI-Diagnostic-Report.log` 各區塊判讀方式

使用者從軟體內點擊 **「📋 匯出診斷 Log…」** 後，產生的 `.log` 檔案固定包含以下區塊（其中 `%USERPROFILE%` 與 `\Users\<帳號>\` 路徑**已在匯出前自動遮罩為 `<USERPROFILE>` / `<USER>`**）：

### `[0] 玩家描述的問題`
- 玩家匯出前勾選的症狀與補充說明，先看這裡再往下查。

### `[1] WAI 診斷報告與系統環境摘要`
- **檢查重點**：
  - `WAI Version` / `OS` / `Executable`：確認是否為最新版本，以及執行檔所在路徑是否位於受權限保護目錄（如 `C:\Program Files`）。
  - `WWMI Ready`：必須為 `true`。若為 `false`，看括號內的 `mods_dir` 與 `summary` 判斷是找不到 XXMI、未在 XXMI 安裝 WWMI，還是 `Mods` 資料夾路徑填錯。
  - `Oodle DLL`：直讀遊戲 `.pak` 必須找到 `oo2core_*_win64.dll`；若顯示 `(尚未下載)`，表示未從遊戲目錄或 `userdata\bin\` 找到 Oodle DLL。
  - `Pak AES Keys`：顯示目前主金鑰狀態與動態金鑰數量，以及是否有載入 `userdata/wuwa_keys.json`。
  - `Active Host` 與 `Partners`：確認目前選擇的場上主控角色 ID 與面前 `#1..#6` 生成角色、座標距離與顯示模式（`spawn` / `companion` / `alternate`）。注意：**被當作 `#1..#6` 夥伴生成的角色必須是具備 `custom_mesh: true` 的角色（Pak 直讀／WWMI 外觀 Mod／GLB 匯入），不能選擇無網格的內建純宿主。**
  - `Settings JSON`：完整檢視目前的 `host_vis_mode`、`attach_mode`、`climax_*`、`liquid_enabled`、`no_numpad_mode`、`foot_ik` 等設定值。

### `[2] WWMI\Mods 裡的其他 Mod`
- 列出每個 Mod 是否啟用、屬於哪位角色。標有 `★` 的 Mod 和舞台使用同一位場上主控，兩邊會搶著繪製，是貼圖錯亂與生成角色不出現的常見原因。
- 比對依據是模型各部位的 `match_first_index` / `match_index_count`。幾乎所有角色的 VB0 雜湊都相同，不能用來辨識角色。
- 同一位角色的不同服裝是不同模型，只會標示模型相同的 Mod。

### `[3] 遊戲端 WWMI / 3DMigoto (d3d11_log.txt) 摘要`
- WWMI 預設關閉記錄（`d3dx.ini` 的 `[Logging] calls = 0`），沒有日誌屬於正常情況。
- WAI 會自動定位 `WWMI\d3d11_log.txt`，篩選出最近最多 40 行符合 `error | warning | fail | WuWaBodyAnim | FaceMorph | BodyPose` 的關鍵行，並附上結尾 40 行。
- **檢查重點**：
  - 出現 Shader compile error / HLSL 錯誤：通常是 `WWMI\Mods\WuWaBodyAnim\Shaders\` 不完整或遊戲並未以 DirectX 11 執行。
  - 若 `WuWaBodyAnim` 相關 Section 完全未觸發：代表該角色的 Hash 在遊戲大改版後變動，或是同時啟用了另一支同樣替換該宿主的衝突外觀 Mod。

### `[4] WAI 執行與錯誤日誌 (userdata/logs/wai.log)`
- **層級標記**：`[INFO]`、`[WARN]`、`[ERROR]`、`[FATAL]`、`[PANIC] [RUST]`。
- **記錄內容**：
  - 每次啟動紀錄：`WAI v... Session [...] mode=... os=...`
  - WebView2 前端 JS 未攔截錯誤（透過 `/api/client-log` 自動寫入）。
  - 烘焙與匯入過程的錯誤原因鏈。
  - 直讀遊戲 `.pak` 遇到新版本未收錄金鑰時，會清楚印出缺失檔案對應的 **32 碼 EncryptionKeyGuid**，可直接用於對照新金鑰。

---

## 五、常見問題症狀與排除步驟速查

| 常見症狀 / 錯誤訊息 | 可能原因 | 建議排除步驟 |
|---|---|---|
| **`[WinError 740]` / `os error 740`（要求的作業需要提升的權限）** 或 **`Access is denied (os error 5)`** | XXMI Launcher、遊戲執行檔或 `Mods` 目錄位於 `Program Files` 受保護路徑，或 XXMI 設定了「以系統管理員身分執行」，導致一般權限的 WAI 無法對該目錄寫入或啟動子行程。 | 1. 建議將 XXMI 與 WAI 都放在非系統槽保護路徑（例如 `D:\Games\` 或 `D:\Dev\`）。<br>2. 檢查並取消 XXMI 或遊戲捷徑不必要的管理員權限相容性勾選；或對啟動器右鍵「以系統管理員身分執行」使兩端權限一致。<br>3. 若只是無法從 WAI 點「啟動鳴潮」，也可先自行啟動 XXMI 與鳴潮，WAI 只需要寫入 `WWMI\Mods` 即可生效。 |
| **進遊戲按 `F10` 完全沒有動作或模型不變** | 1. 遊戲以 DX12 啟動（WWMI 僅支援 DX11）。<br>2. `設定` 中的 `WWMI\Mods` 資料夾路徑不是 XXMI 實際讀取的路徑。<br>3. 忘了按 `F7` 開啟模組動作覆蓋。 | 1. 在 XXMI Launcher 確認已勾選 DX11 啟動鳴潮。<br>2. 在 WAI 左側欄點「📂 開啟 Mods 資料夾」，確認裡面真的有 `WuWaBodyAnim\mod.ini`。<br>3. 進遊戲按 `F10` 重載後，再按 `Alt + 小鍵盤 1`（無小鍵盤開模式後按 `Ctrl+Alt+1`）或按 `F7`。 |
| **按 `Alt + 小鍵盤 1~9` 或 `Alt + Num0` 沒反應** | 筆電或 80% 短鍵盤沒有右側物理數字鍵盤；或該動作槽位尚未填入任何動作。 | 1. 在主畫面或「設定」勾選 **「無小鍵盤模式」**，改用 **`Ctrl + Alt + 主鍵盤 1~9`** 與 **`Ctrl + Alt + 0`**（懸浮面板），或使用 `Alt + PgDn / PgUp`。<br>2. 到「動作庫與角色模型」確認目標槽位確實有綁定動作，並回遊戲按 `F10`。 |
| **「從遊戲直讀角色」找不到遊戲或解密失敗／提示缺少金鑰** | 鳴潮版本更新後新增或更換 Pak AES 金鑰；或遊戲路徑未自動偵測到。 | 1. 到「系統」頁確認「鳴潮遊戲目錄」指向正確的 `Wuthering Waves Game`。<br>2. 按「線上同步最新金鑰」；若遠端尚未同步新版，可匯入金鑰檔或手動貼上金鑰（可看 `wai.log` 紀錄的缺失 GUID）。 |
| **「來源骨架對不上這些必要的骨頭…」** | 匯入的 `.fbx` / `.vmd` / `.glb` 骨骼命名非標準（例如混用日文、Mixamo 或自訂前綴），或選到了沒有骨架動畫的靜態網格 `.glb`。 | 1. 確認該 `.glb`/`.fbx` 確實含有人形骨架與動畫軌（靜態模型外觀應從「匯入 .glb…」匯入角色，而非當作動作匯入）。<br>2. 在跳出的骨頭對照視窗中，將缺少的目標關節手動對應至來源骨頭，系統會記住此對應表。 |
| **角色網格破圖、整隻黑掉或模型飛散** | 1. 遊戲大更新後官方角色 Mesh / Position Hash 變動。<br>2. `WWMI\Mods\` 內同時啟用了多個替換同一位宿主角色的外觀 Mod（發生 Hash 搶佔衝突）。<br>3. 舊版匯入的外觀或官方角色尚未依更新紀錄重新匯入。 | 1. 在 `WWMI\Mods\` 暫時停用其他同一宿主的重疊外觀 Mod。<br>2. 更新紀錄若寫「需要重新匯入」，重新匯入該角色或外觀，再套用舞台並按 F10。<br>3. 貼圖讀取已支援 `.uptnl` → `.ubulk` → `.uexp` 三層回退。 |
| **改了外觀服裝開關，遊戲裡造型沒變** | 啟動器改開關後要重新套用舞台。套用後可用原 Mod 熱鍵在遊戲內切換。或原本的外觀來源檔已移動。 | 按「調整服裝開關…」套用後回遊戲按 F10。之後可用原 Mod 熱鍵換裝。若提示找不到來源，把原本的壓縮檔或資料夾放回原處，或重新匯入。 |
| **身體或鞋子被畫成四成透明** | 舊匯入把官方著色 alpha（約 102）當成透明度。名稱含 transparent 但貼圖仍是原生著色時也會這樣。 | 用目前版本重新套用舞台。若該部位本來就是作者設定的 blend，會保持半透明。仍不對再重新匯入該外觀。 |
| **把程式放在 `C:\Program Files` 後無法寫入** | 受保護目錄導致 WAI 無法寫入 `userdata` 或啟動子行程。 | 把 WAI 解壓到一般資料夾，例如 `D:\WAI`。不要放在 `Program Files`。 |
| **生成的夥伴在某些鏡頭角度或轉身時突然整隻消失** | 3DMigoto 是附著在「場上主控角色」的 Draw Call 上同步繪製生成夥伴；當主控走出鏡頭視錐被遊戲引擎剔除時，夥伴會一併停止繪製。 | 不要讓主控遠離畫面；若想拍第一人稱或獨照，請把主控顯示切換成 **「1 = 僅隱藏頭部（第一人稱）」** 或 **「3 = 全部隱藏」**（遊戲內按 `Ctrl + Alt + Insert` 循環切換），主控仍留在鏡頭內但模型隱藏，夥伴就不會被視錐裁切。 |
| **男主 3D 高潮液體特效（`Ctrl+Alt+L`）沒有出現** | 該特效僅在「場上主控為男性漂泊者（`rover_male*`）」且勾選「3D 高潮液體 (男主)」並重新套用舞台烘焙後啟用；同時需確認遊戲內有生成夥伴 `P1`。 | 確認主控選 `漂泊者（男）`、勾選該開關後按「🚀 套用舞台到遊戲」，進遊戲按 `F10` 再按 `Ctrl + Alt + L` 測試。 |
| **幾何吸附自動張嘴、高潮自動表情沒有變化** | 該生成角色缺少 16 通道臉部變形資料（`MorphIndices.buf` / `MorphDeltas.buf`），或吸附模式為關閉。 | 優先使用「從遊戲直讀角色」匯入角色以保留完整 16 通道表情資料。到「校準 → 骨架與吸附」確認吸附模式不是關閉，再按「套用舞台到遊戲」。目前吸附模式包含自動判定、骨盆、口部、胸部、胸口共存、足部、腋部、左手、右手。 |
| **BGM 或互動／人聲音效沒有聲音** | 未開啟「互動音效連動」總開關、音量設為 0，或系統混音器靜音。 | 在「互動吸附・三段高潮・液體與音效連動」展開面板，確認已勾選「互動音效連動」且各滑桿 > 0；可點「💦 測試液體／高潮」確認本機播放正常，並檢查「📂 音效包目錄」中的自訂音檔是否為正常 `.wav` / `.mp3`。 |

---

## 六、免開視窗的安全唯讀診斷指令（進階排查用）

進階使用者可在命令列（於程式所在目錄）執行以下唯讀指令檢查打包與環境狀態：

```powershell
# 1. 檢查版本、內嵌骨架數、動態金鑰數與內嵌 HLSL/UI 大小
.\WavesAnimationImporter.exe info

# 2. 無視窗快速初始化測試（驗證 userdata、characters 與 hosts 是否可正常載入）
.\WavesAnimationImporter.exe gui-smoke

# 3. 檢查 WWMI 與 Mods 資料夾狀態（輸出 JSON）
.\WavesAnimationImporter.exe library-cmd --op wwmi-status

# 4. 檢查 Pak AES 金鑰狀態（輸出 JSON）
.\WavesAnimationImporter.exe library-cmd --op keys-status

# 5. 直接從命令列匯出完整隱私遮罩診斷報告
.\WavesAnimationImporter.exe library-cmd --op export-diag --args '{"path":"diag_report.log"}'
```

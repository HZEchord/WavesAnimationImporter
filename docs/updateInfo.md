# 版本更新紀錄

這份檔案是 WavesAnimationImporter 的版本時間軸。目前工作樹版本是 **1.3.3**。操作說明見 [README.md](../README.md)、[新手教學.md](新手教學.md)、[guide.en.md](guide.en.md)、[guide.ja.md](guide.ja.md)；開發交接見 [HANDOFF.md](HANDOFF.md)。

## 1.3.3（2027-01-02）

- **直讀角色改用官方名稱**（`src/fmodel_char.rs`、`src/pak_reader.rs`、`src/library.rs`、`src/wwmi_mod_import.rs`、`ui/index.html`、`ui/i18n.js`）：遊戲模型檔名常常不是角色本名。先前 `Taidaonv` 被標成丹瑾，丹瑾自己的模型 `Micai`、莫特斐的模型 `Baer` 則只顯示拼音，所以在「從遊戲直讀角色」搜尋緋雪會找不到。卡提希婭先前寫成卡提希亞；心、鎖暝沒有對到官方名稱。現在依遊戲用戶端 4.0 文本與造型表，把模型代號對到官方繁中名稱；已匯入、仍用舊標籤的官方角色，重新開啟後也會改過來。搜尋同時接受繁體、簡體、英文與日文名稱。需要重新開啟啟動器；已經匯入的模型不用重讀。
- **實測**：以單元測試核對模型代號與官方名稱。這台環境沒有《鳴潮》遊戲檔，沒有重跑直讀清單。

## 1.3.2（2026-12-31）

- **精簡未使用程式碼**（`src/library.rs`、`src/live_bridge.rs`、`src/fmodel_char.rs`、`src/deps.rs` 等）：移除正式路徑沒有呼叫的舊包裝函式與即時緩衝寫入鏈，保留 CLI、`library-cmd`、設定欄位與 live buffer 清理。啟動器操作與遊戲內行為不變。
- **介面版本標籤同步**（`ui/index.html`）：標題與版本徽章改為目前版本號。
- **匯入後可再調服裝開關**（`src/wwmi_mod_import.rs`、`src/library.rs`、`ui/index.html`）：匯入時保存來源與開關。之後按「調整服裝開關…」即可重烘，不必再選一次壓縮檔。若該角色已在目前舞台上，會一併重新套用。舞台與多人模式仍不支援遊戲內按鍵即時換裝。原本的壓縮檔或資料夾需留在原處。
- **原生著色 alpha 不再當成半透明**（`src/wwmi_mod_import.rs`、`src/fmodel_char.rs`、`src/skeleton.rs`）：官方角色漫反射裡約 102 的 alpha 是著色，不是 40% 透明度。名稱含 transparent／透明、但貼圖仍是原生著色的部位，匯入後保持不透明。真正的薄紗仍依覆蓋 alpha 或作者的 blend 值處理。已經匯入、誤存約 102/255 的角色，套用舞台時會再判斷一次，不必為了這項修正重選模型。
- **實測**：本機 `cargo test` 71 項通過；`node tests/i18n_coverage.mjs` 通過。先前 1.3.2 精簡包曾以實際 `userdata` 開啟啟動器、3D 預覽、套用舞台，並透過 XXMI 進入《鳴潮》確認生成角色出現。這次服裝開關與材質修正以單元測試核對，沒有再做遊戲內畫面比對。

## 1.3.1（2026-12-31）

- **靠近時不透明**（`src/no_dither.rs`、`ui/index.html`）：播放頁可勾選「靠近時不透明」，寫入獨立的 `WAI_NoCameraDither` 模組。鏡頭拉近時角色較不容易變成網點或淡出。切換後回遊戲按 F10；沒有變化就重開遊戲。遊戲內可用 `Ctrl+Alt+T` 開關（需先在播放頁勾選）。
- **吸附與骨架對齊**：一鍵體位自動對齊改為 3D 同軸對齊；匯入外觀時自動修正大腿摺痕與小腿骨權重。
- **局部形變**：骨盆接觸時的局部展開改為左右對稱。

## 1.3.0（2026-12-31）

- **六分頁介面**（`ui/index.html`）：播放、校準、高潮、表情、外觀、系統。站位、表情預設、主控顯示改為自動寫入 `SpawnConfig.ini`，回遊戲按 F10 即可。
- **主控第 3 段顯示改為「僅顯示陰莖」**（`src/bake.rs`、`src/group_bake.rs`）：`Ctrl+Alt+Insert` 循環為全部顯示 → 僅隱藏頭部 → 僅顯示陰莖 → 全部隱藏。舊說明裡的「僅下半身」已不適用。
- **吸附模式擴充**：關閉、自動判定、骨盆、口部、胸部、胸口共存、足部、腋部、左手、右手。校準頁可選對齊目標後按「一鍵體位自動對齊」。
- **眼神跟隨主控臉部**（`src/interaction.rs`）：表情頁可選跟隨或關閉。這項會寫進烘焙結果，改完要重新套用舞台。
- **外觀匯入造型選項**：匯入 WWMI 外觀時可選服裝部件開關，並提供「一鍵設為全裸」。造型在匯入時定裝烘焙；舞台與多人模式目前不支援遊戲內按鍵即時換裝。
- **內建宿主新增漂泊者（男・外觀 2）**（`skeletons/hosts.json`）。
- **聲線套組 ZIP 匯入／匯出**（高潮頁 → 聲音管理）。

## 1.2.11（2026-12-28）

- **同步最新《鳴潮》封包解密金鑰**（`skeletons/wuwa_keys.json`）：內建動態金鑰由 524 組更新至 556 組，修正遊戲版本更新後直讀新封包缺金鑰的問題。
- **修正啟動器自動更新重啟衝突與舊版宿主相容性**（`src/main.rs`、`src/gui.rs`、`src/deps.rs`、`src/bake.rs`）：一鍵更新重啟時會等待舊行程完全釋放 WebView2 資料鎖定再開啟視窗並清理 `.exe.old`；舊版升級時內建宿主定義自動採用新版設定並保留玩家自訂宿主。
- **修正自訂網格 Mod 分區遮罩（`region_id`）分類**（`src/wwmi_mod_import.rs`）：辨識小型線性純色遮罩與 `region` 命名貼圖，避免誤套原版服裝分區圖導致裸露部位出現金屬質感色塊。
- **改善骨盆虛擬通道防穿模與局部連動形變**（`src/interaction.rs`、`src/face_morph.rs`）：校正骨盆垂直軸前傾偏差與雙關節半徑安全邊界避免穿出小腹，並將局部形變調整為上下兩端鎖定、僅中段展開的自然紡錘形。

## 1.2.10（2026-12-18）

- **造型選項只列出真的有作用的**（`src/wwmi_mod_import.rs`、`ui/index.html`）：程式會先把每個選項試過一次，沒有效果的不再列出。用遊戲內選單切換的 Mod，以前只列出選單用的按鍵，現在會列出真正的服裝選項，並顯示作者寫的名稱。需要搭配其他選項才有效的，會註明條件。
- **拼音命名的選項會顯示中文名稱**（`ui/index.html`）。
- **修復半透明部位過亮**（`src/fmodel_char.rs`、`src/pak_reader.rs`）：外觀 Mod 和官方角色的薄紗、羽毛等部位，以前會像在發光。需要重新匯入那位角色。
- **修復臉部發黑或出現色塊**（`src/wwmi_base.rs`、`src/wwmi_mod_import.rs`）：今汐、椿、愛彌斯、達尼亞等外觀 Mod 的臉部陰影貼圖會拿錯。需要重新匯入那個外觀。
- **修復毛領變成白色方塊**（`src/bake.rs`、`src/fmodel_char.rs`）：達尼亞和贊妮（外觀 2）的毛邊不再畫成一塊一塊的白色。
- **匯入的外觀 Mod 也有表情**（`src/pak_reader.rs`、`src/wwmi_mod_import.rs`）：臉部沒有被 Mod 改動時，會使用遊戲原本的表情資料。
- **改善外觀 Mod 的貼圖辨識**（`src/wwmi_base.rs`、`src/wwmi_mod_import.rs`）：減少特效圖、描邊圖和遮罩圖拿錯位置。
- **直讀角色視窗的「宿主」改成「當主控時替換」**（`ui/index.html`）：並註明只當生成角色時不用更改。
- **移除程式檔裡殘留的建置路徑**（`tools/build_release.ps1`、`tools/package_release.ps1`）：打包時會檢查，發現個人路徑就停止。
- **誤把 WAI 做好的舞台當成外觀匯入時，會說明該怎麼做**。

## 1.2.9（2026-12-17）

- **主畫面簡化**（`ui/index.html`）：只留下選角色、選動作、站位、預覽和套用，其他功能收進「進階設定」與「其他工具」。主控下方會直接寫明遊戲裡要讓誰上場。
- **成對動作自動對位**（`src/pair_align.rs`）：主控和生成角色選了一對動作檔時，自動套用檔案裡的距離和朝向，不會再背對背。取代原本只影響預覽的「雙人 1:1 鎖定」。
- **修復同名動作檔拿錯動作**（`src/library.rs`）：不同資料夾裡檔名相同的動作，以前會被當成同一個。
- **修復漂泊者當場上角色時，外觀 Mod 的身體或腿消失**（`src/bake.rs`）：Mod 作者另外加上的模型可能帶有無效的貼圖座標（NaN），漂泊者會因此整塊不顯示。套用舞台時會自動修正，並補上正常的頂點顏色，已經匯入的外觀不用重新匯入。
- **修復外觀 Mod 的小腿末端從鞋口戳出來**（`src/bake.rs`）：Mod 作者另外加上的腿常只跟著小腿動，腳踝彎曲時會和鞋子分開。套用舞台時會讓末端跟著腳掌動。
- **修復套用後「主控動作」跳回「保持遊戲原動作」**（`src/library.rs`、`ui/index.html`）：選了動作檔並套用後，選單會顯示錯誤的選項，3D 預覽也因此和遊戲不同，再套用一次還會蓋掉原本的動作。
- **匯入的外觀當主角並選「保持遊戲原動作」時，生成的角色會直接出現**（`src/bake.rs`、`src/group_bake.rs`）：以前整個舞台預設關閉，要按 F7 才看得到。現在主角先維持遊戲原本的樣子，可以自由走動；按 F7 切換成匯入的外觀，並改用自然站姿，不再僵硬。
- **生成多位角色更容易找到**（`ui/index.html`）：選好一位後會出現「＋ 生成角色 #2」，最多六位，不用打開進階設定。新加入的角色會自動站到旁邊，不會疊在一起。
- **多位角色在遊戲裡直接全部出現**（`src/group_bake.rs`）：以前套用後只看得到第一位，要按 Alt+Home 才會換人。
- **移除角色不用重新套用**（`src/library.rs`、`src/group_bake.rs`）：按「移除此欄位角色」後，到遊戲按 F10 就會消失，其他角色的站位不變。以前移除前面的角色後只更新站位，後面角色的位置會錯開。需要先用這個版本套用過一次舞台。
- **左側工具與進階設定固定位置**（`ui/index.html`）：工具按鈕移到上方，展開「其他工具」時按鈕不會跑掉，再按一次就能收合。「進階設定」改成右下方的按鈕，「僅更新站位」也放在旁邊；如果換過角色或動作，會提醒要按「套用舞台到遊戲」。
- **更多外觀 Mod 可以正確匯入**（`src/wwmi_mod_import.rs`、`src/wwmi_base.rs`）：用十個下載的外觀實測後修正。下列情況需要重新匯入該外觀。
  - 遊戲更新後模型排列改變，舊 Mod 認不出角色。Mod 沒有的部位（例如後來獨立出來的頭髮）會用遊戲原本的補上。
  - Mod 的設定分散在好幾個資料夾，只匯入了頭髮。
  - Mod 的多種造型同時出現、疊在一起。
  - 臉或眼睛拿到特效貼圖。
- **外觀 Mod 可以直接匯入 `.rar` 和 `.7z`**（`src/archive.rs`）：使用 Windows 內建的解壓元件，不用另外安裝軟體，也支援中文檔名。有密碼的壓縮檔仍要先自己解開。
- **更新後提醒重新套用舞台**（`src/library.rs`、`ui/index.html`）：啟動時如果遊戲裡的舞台是舊版產生的，會跳出提醒，按一下就能重新套用。

## 1.2.8（2026-12-17）

- **修復和其他外觀 Mod 一起使用時身體變形**（`src/bake.rs`）：WAI 標記遊戲骨架的數值和其他 WWMI Mod 不同，而載入器只會採用其中一個。結果不是生成的角色黏在主角身上、手腳拉長，就是其他 Mod 的模型變形，即使是不同角色的 Mod 也會發生。現在改用相同的標記，並讓 WAI 先執行。**更新後請重新套用一次舞台，再到遊戲按 F10。**
- **修復診斷報告沒有完整遮蔽 Windows 使用者名稱**（`src/diag.rs`）：設定內容裡的路徑會露出名稱。1.2.7 和更早版本匯出的報告請不要公開張貼。
- **套用舞台時提醒衝突的外觀 Mod**（`src/mod_scan.rs`）：`WWMI\Mods` 裡有其他啟用中的 Mod 改變同一位場上角色時，會列出名稱並說明怎麼停用。程式只提醒，不會更動那些 Mod。
- **診斷報告更完整**：匯出前可以勾選症狀並補充說明；報告會列出其他 Mod、是否啟用、屬於哪位角色，以及有沒有和舞台衝突。
- **修復報告抓不到遊戲端日誌**：改讀正確的 `d3d11_log.txt`，並註明 WWMI 有沒有開啟記錄功能。

## 1.2.7（2026-12-16）

- **修復外觀 Mod 貼圖錯亂**（`src/wwmi_base.rs`、`src/wwmi_mod_import.rs`）：以前靠圖片外觀猜每張貼圖的用途，容易把特效圖或其他部位的圖貼上去。現在讀取遊戲原本的材質，逐張比對後才放到正確位置；認不出來時使用遊戲原圖，不再亂貼。
- **自動辨識外觀屬於哪位角色**：比對遊戲模型的部位與骨骼數量，不再依賴檔名；缺少該角色時自動從遊戲讀入。以前認不出來會默默改用漂泊者的骨架，造成模型拉扯。
- **修復共用光照圖被當成皮膚色階**，以及原本帶混合模式的部位變得半透明。
- **修復服裝部件開關改掉 Mod 預設值**：沒有動過的開關維持作者的設定。
- **修復設定檔含中文時閃退**，以及音樂放在網路磁碟時失效。
- 用舊版匯入過的外觀請重新匯入一次，再套用舞台。
- 匯入外觀 Mod 的視窗加上提醒：官方以外的社群模型仍有貼圖錯誤的風險。
- 新增圖文教學：[中文](新手教學.md)、[English](guide.en.md)、[日本語](guide.ja.md)。

## 1.2.6（2026-12-16）

- **徹底修復現代 WWMI 外觀 Mod 破圖、錯骨與貼圖錯配**（`src/wwmi_mod_import.rs`、`src/fmodel_char.rs`、`ui/index.html`）：
  - **修復 `SkeletonMerger` 跳過與骨架錯亂**：condition 與賦值解析器現在支援 `vs-cb4` / `vs-cb3` 暫存器運算與 `$var = $other_var` 變數傳遞，修復如 `monsoon-deniamodtoggle.zip`、`depraved_nun_lily_no_rfx` 等 v1.7+ WWMI Mod 無法套用 `vg_merges`、導致模型長出尖刺拉扯與角色懸浮／接地錯位的問題。
  - **修復無 RabbitFX 貼圖綁定（`CommandListBindTextures*`）、變體圖覆蓋與 sRGB 法線／遮罩誤判**：支援 `[TextureOverrideFormatBC7*]` `filter_index` 與 `ps-t0..ps-t3` 動態綁定（如 `depraved_nun_lily_no_rfx`），並結合 3DMigoto CRC32C 雜湊偵測、實際解碼像素統計與原角 dHash／長寬比排序，避免將偽裝成 sRGB 的法線圖、零透明遮罩、`512×512` LUT 或未啟用變體（`B.dds`）誤塞入主貼圖槽位（如 `mroverhalfnude.zip`、`monsoon-deniamodtoggle.zip`）。
  - **服裝部件開關過濾與多段切換下拉選單**：自動過濾 `[Constants]` 中的 `menu` / `slots_saved` 等內部變數，並解析 `[Key*]` 多段切換清單（如 `heels = 0 / 1 / 2`）於匯入視窗提供下拉選擇。
- **自動停用同帳號／不同角色名殘留的舊 `WuWaBodyAnim*` 舞台模組**（`src/library.rs`）：
  - 每次套用舞台時自動將 `WWMI\Mods` 下其餘啟用中的 `WuWaBodyAnim` / `WuWaBodyAnim_*` 資料夾更名為 `DISABLED_*`，避免兩套舞台模組同時掛勾 `f02baf77` 造成模型疊影或快捷鍵衝突。

## 1.2.5（2026-12-16）

- **大幅相容現代 GameBanana WWMI Mod（v1.3 / v1.7+ 多層切換與 SkeletonMerger 格式）**（`src/wwmi_mod_import.rs`）：
  - 支援 `global $mod_enabled = 0`、`$state_id == 0`、`===` / `!== null` 資源判斷、`$\WWMIv1\` 命名空間變數與 `ResourceBlendBufferOverride` 骨架重映射。
  - 支援內含多份 `mod.ini` 的整合包（自動優先挑選主整合 INI）、`SkeletonMerger` 多組網格合併、外觀變體（`Md20011`）Pak 骨權比對，以及多部位共用線性／sRGB DDS 貼圖辨識與依分段索引排序，修復匯入時出現 `找不到任何有效的 drawindexed 繪製區段` 的問題。
  - 匯入外部 WWMI 外觀 Mod 視窗新增 `.zip` 與已解壓資料夾雙重選擇（支援 `.rar` / `.7z` 解壓後匯入），並自動解析 `[Constants]` 中的服裝部件開關勾選匯入。
- **支援分別配置主控角色與生成角色外觀 Mod**（`ui/index.html`、`src/gui.rs`、`src/library.rs`）：
  - 場上主控列新增「主控外觀…」按鈕，匯入時自動對齊目前主控骨架與替換宿主、套用為主控外觀並保留現有生成搭檔與主控動作；切換場上主控時亦保留未儲存的主控動作。
- **修復舞蹈音樂 (BGM) 綁定狀態顯示與尋找**（`src/library.rs`、`src/gui.rs`、`ui/index.html`）：
  - 修復自動轉檔後以 `clip_id` 綁定音樂導致播放器與套用時找不到對應來源檔名、`\\?\` 長路徑前綴及 `motions/` 子目錄同名音訊未被掃描的問題，且未按播放時也能正確顯示已綁定的「就緒」曲目名稱。
- **修復 2D 站位雷達圖角色朝向箭頭左右鏡像**（`ui/index.html`）：
  - 修正 `drawRadar()` 水平方向分量符號，使「面對朝向」角度與實際 3D 預覽／遊戲內朝向一致。

## 1.2.4（2026-12-16）

- **修復少數角色從遊戲直讀時部分部位缺少貼圖或誤報白模**（`src/pak_reader.rs`、`src/library.rs`、`src/main.rs`、`src/fmodel_char.rs`）：
  - **跨目錄共用材質與貼圖**：直讀匯入時將封包掛載範圍擴充至整個 `Client/Content/Aki/Character/`，修復引用 `Character/NPC/` 或 `Character/MaterialInstance/` 共用資源的部位（例如「秧秧（無帽）」的頭髮 `MI_NHT1YangyangWumaoHair`）。
  - **支援 UE4 `MaterialInstance` 父材質鏈貼圖與混合模式繼承**：子材質未覆寫貼圖時自動沿 `Parent` 鏈向上查找（最多 8 層並防循環），修復由父材質繼承貼圖的部位（例如「Daniya」毛領 `MI_R2T1DaniyaMd10011Fur`、「莫寧（外觀 2）」眼睛 `MI_R2T1MoneMd20011Eye`）。
  - **自動略過空描邊材質（`M_Empty` / 無貼圖 `*_OL`）**：將母材質為 `M_Empty` 或無貼圖的 `*_OL` 描邊分段（例如「嘉貝莉娜」的 `MI_Eye_OL`）自動標記為 `hidden`，不再產生多餘白模渲染或跳出缺貼圖警告。
- **已經在舊版匯入過上述 4 位角色的玩家**：更新後請按「從遊戲直讀角色」重新匯入這幾位角色，再按「套用舞台到遊戲」並回遊戲按 `F10` 即可。

## 1.2.3（2026-12-16）

- **修復從遊戲匯入的角色全白**（`src/pak_reader.rs`）：遊戲只下載 UHD 畫質資源時，貼圖放在 `Client\Content\UHD`，舊版只找 `HD` 資料夾，因此讀不到貼圖。現在兩種畫質都支援。
- **修復少數部位隨機拿到錯誤貼圖**：特效、星星等部位每次匯入可能得到不同貼圖，現在固定選用與材質同名的貼圖。
- **修復腳踝扭曲**（`src/retarget.rs`、`src/paired.rs`）：內建待機動作、FBX／glTF 動作與沿用其他角色的動作，會把高跟鞋的腳硬壓成平底，腳踝因此多折 9～32 度。現在保留角色原本的腳掌角度。內建待機更新後重新套用即可；先前匯入的 FBX／glTF 動作請刪除後重新匯入。
- **修復骨架微調沒有作用**（`src/preview.rs`、`src/skeleton.rs`、`ui/index.html`）：關節選單原本只顯示編號，調整也不會生效。現在顯示部位名稱，可直接點選關節；俯仰、偏擺、滾轉改以角色身體方向為準，每根骨頭一致。
- **修復介面遮擋**（`ui/index.html`、`src/gui.rs`）：視窗不夠高時，底部操作列會蓋住音樂與站位設定。現在中間區域獨立捲動，操作列固定在下方；站位圖與 3D 預覽不再模糊變形；小螢幕或高縮放的筆電會自動縮小視窗。
- **讀不到貼圖時會說明**：完全沒有貼圖時不再產生白色角色，會提示先在遊戲內下載資源；部分缺少時會列出是哪些部位並寫入 `wai.log`。匯入外觀 Mod 與 `.glb` 也適用。
- **已經匯入成全白的角色**：請按「從遊戲直讀角色」重新匯入一次，再套用舞台。忘了重新匯入時，套用會提示。

## 1.2.2（2026-12-16）

- **修復「從遊戲直讀角色」無法匯入**（`src/gui.rs`）：自 v1.0.0 起，介面送出的角色資料格式與後端不符，按「匯入勾選角色」一定失敗，且畫面沒有任何訊息。現在可正常匯入，匯入後會自動放進目前的空欄位。
- **修復載入器顯示就緒、套用卻說沒指定 Mods 資料夾**（`src/library.rs`）：未手動設定時直接採用自動偵測到的 Mods 資料夾；資料夾尚未建立時自動建立。已設定的路徑不會被更改。
- **修復匯入外觀 Mod / GLB 後選不到該角色**：匯入的角色不再被改成場上主控，可直接作為生成角色。
- **修復未套用的編輯被清掉**（`ui/index.html`）：調整站位後動作不再跳回舊的；切換主控、重新整理後，尚未套用的生成角色會保留；手動挑選的動作檔不再消失。
- **選錯遊戲資料夾層級會自動修正**（`src/deps.rs`）：選到外層 `Wuthering Waves` 或裡面的 `Client` 都能找到正確位置，以前會得到空的角色清單。
- **讀不到角色時說明原因**（`src/pak_reader.rs`）：區分找不到封包、缺少金鑰、封包讀取失敗，並提示下一步。
- **修復封包損毀時程式閃退**（`src/pak_reader.rs`）：索引解析加上範圍檢查，損毀的封包會略過並記錄。
- **掃描與匯入角色時顯示進度視窗**，並且不再鎖住其他操作。
- **`wai.log` 補齊追蹤**：記錄操作開始、遊戲路徑、封包總數與成功／失敗數量、失敗原因，以及跳出的提示視窗。
- **操作失敗一律顯示訊息**，並加入操作指引：沒有可生成角色、未選角色時會說明下一步；套用後提示遊戲內要做的事。
- **介面本地化補齊**（`ui/i18n.js`、`ui/i18n_messages.js`）：英文、日文涵蓋所有選單、對話框、訊息、角色名稱與檔案視窗，新增簡體中文；首次使用依系統語言選擇。`node tests/i18n_coverage.mjs` 可檢查遺漏。

## 1.2.1（2026-12-15）

- **修復 XXMI / WWMI 偵測誤報「尚未安裝 WWMI」問題**（`src/wwmi_loader.rs`、`src/gui.rs`、`ui/index.html`）：
  - 修正「已透過 XXMI 安裝好 WWMI 但尚未開過一次遊戲、因此 `WWMI\d3d11.dll` 尚未複製過去，或改過 XXMI `importer_folder`（如 `E:\XXMI\XXMI Launcher` 搭配 `E:\XXMI\WWMI`）／分槽安裝」時誤判未安裝 WWMI 的問題；改為同時偵測 `importer_folder`、相鄰／`%APPDATA%\XXMI Launcher`、`XXMI\d3d11.dll` 與 `3dmloader.dll`。
  - 擴充 `C:\` ～ `Z:\` 全磁碟自動掃描常見 XXMI 安裝路徑；「手動選 XXMI / WWMI 資料夾…」現在支援直接選取父層（如 `E:\XXMI`）、`XXMI Launcher`、子目錄（`Resources\Bin`）、獨立 `WWMI` 或 `WWMI\Mods` 並同步更新設定，且將檢測細節寫入 `wai.log`。
  - 修正找 Launcher 時會借用 `%LOCALAPPDATA%\Programs\XXMI Launcher` 的執行檔，導致不存在的候選路徑被當成 XXMI 根目錄、WWMI 因而在錯誤位置被判定未安裝的問題；現在只在候選根目錄本身找 Launcher。
- **啟動時發現新版會主動詢問是否更新**（`ui/index.html`）：GitHub 上有較新的發布時，啟動後跳出對話框，可選「一鍵下載並自動更新重啟」「開啟 GitHub 發布頁」「跳過此版本」或「稍後再說」。跳過的版本不再於啟動時詢問，仍可從「檢查更新」手動更新。
- **完整打包使用說明書與 AI 輔助排錯手冊**：發布包內附詳細化 `使用說明.txt`（含 `v1.2.1` 全功能、完整快捷鍵詳表與 `wai.log` 說明）與 [AI排錯與架構指南.md](docs/AI排錯與架構指南.md)。

## 1.2.0（2026-12-15）

維持零記憶體注入、純 WWMI 著色器安全架構，大幅補齊雙人互動表現、第一人稱視角、骨骼工作室、多語系與互動音效高潮系統：

- **場上主控 4 段顯示切換（`Ctrl+Alt+Insert` + `$host_vis` 0～3）**（`src/bake.rs`、`src/group_bake.rs`、`ui/index.html`）：
  - 支援「全部顯示 / 僅隱藏頭部（第一人稱保留軀幹與雙手）/ 僅下半身 / 全部隱藏」4 段切換，主視窗與 `Alt+Num0` 懸浮面板 0.01 秒免重烘切換。
- **任意角色皆可擔任場上主控 ＋ `(主控 → 互動角色)` 專屬校正記憶 ＋ WWMI Mod 新增宿主**（`src/library.rs`、`src/wwmi_mod_import.rs`、`ui/index.html`）：
  - 開放全部已註冊／匯入角色作為場上主控，並依 `host->partner` 鍵值獨立記憶站位、接觸與吸附偏移。
  - 新增「從 WWMI Mod 新增場上宿主…」流程，從社群下載的 WWMI 角色外觀自動寫入 `userdata/skeletons/hosts.json`。
- **3D 幾何吸附分析 ＋ 正面進入口部自動張嘴 ＋ 三段高潮表情狀態機與底端高潮進度條**（`src/interaction.rs`、`mod/WuWaBodyAnim/Shaders/FaceMorphOverride.hlsl`、`ui/index.html`）：
  - 支援 `關閉 / 自動判定 / 口部接觸 / 骨盆接觸` 模式與 X/Y/Z 0.1 cm 吸附偏移微調；3D 預覽同步顯示綠色吸附目標點；僅正面進入才平滑張開 `"A"` / `"O"` 嘴型（著色器優先級：`嘴部吸附 > 高潮/預設 > 原動畫表情`）。
  - 新增三組三階段高潮表情（羞憤忍耐、嬌羞愉悅、迷離沉淪）、高潮門檻滑桿（`0.5×–2.0×`）、免插入自動累積開關與 8 組通用情緒／原生 `MorphDeltas.buf` 表情通道掃描。
- **DX11 GPU 計算液體效果（`LiquidOverride.hlsl`）與多軌互動音效引擎**（`mod/WuWaBodyAnim/Shaders/LiquidOverride.hlsl`、`src/interaction.rs`）：
  - 男性漂泊者主控時可開啟 DX11 Compute Shader 驅動之 3D 半透明光澤液體效果（高潮射出／骨盆溢出／嘴角滴落，`Ctrl+Alt+L` 與面板按鈕可手動測試）。
  - 內建 `winmm.dll` 多軌音效引擎（撞擊聲、口部水聲、高潮音效、少女／御姐聲線，優先讀取 `userdata/sounds/` 自訂 `.wav/.mp3`，未放入時以輕量合成 PCM 播放）。
- **啟動器 3D 單根骨架微調工作室 ＋ 原生 `.glb`/`.gltf` 多段動作匯入 ＋ 繁中／EN／日本語三語系**（`src/skeleton.rs`、`src/preview.rs`、`src/gltf_anim.rs`、`ui/index.html`）：
  - 3D 預覽內建關節懸停名稱提示、左鍵點擊跳轉選骨、互動角色骨骼優先排序、X/Y/Z ±0.1° 微調滑桿與三軸 RGB Gizmo；並原生支援多段 `.glb`/`.gltf` 骨骼動畫匯入與左上角一鍵三語切換。

## 1.1.2（2026-12-15）

安全性修補版，功能不變。

- **修補介面注入漏洞**（`ui/index.html`）：動畫名稱、種類、匯入時間、角色名稱與代號、材質名稱、對話框標題、版本號與路徑在放進頁面前一律跳脫。先前匯入名稱含 HTML 的配對舞台 ZIP、GLB 或外觀 Mod 時，名稱會被當成網頁內容執行。
- **「開啟發布頁」只能開本工具的 GitHub 頁面**（`src/gui.rs`、`src/deps.rs`）：`open-release-page` 先前會把介面傳來的任意字串交給 Windows 開啟，現在只接受 `https://github.com/HZEchord/WavesAnimationImporter/` 開頭的網址。
- **配對舞台 ZIP 匯入清理**（`src/library.rs`）：動畫與配對的名稱、種類、時間欄位去掉控制字元與 HTML 特殊字元並限制長度；來源欄位只保留檔名（丟掉磁碟機、目錄與 `\\主機\共用` 前綴）；超過一半軌道對不上目標骨架的動畫不匯入。
- **介面與原生之間的限制**（`ui/index.html`、`src/gui.rs`）：加入 Content-Security-Policy（禁止連到內嵌頁面以外的位址）、視窗不得導覽到外部網站或開新視窗、`/api/*` 只接受 POST。
- 驗證：新增 4 個單元測試（網址限制、三個清理函式），`tests/test_v1_release.py` 新增惡意配對 ZIP 匯入案例。

## 1.1.1（2026-12-15）

- **自動錯誤診斷日誌（`userdata/logs/wai.log`）與一鍵匯出回報**（`src/diag.rs`、`src/gui.rs`、`src/main.rs`、`ui/index.html`）：
  - 每次啟動自動記錄版本、Windows 系統版本、進度流程、API 錯誤原因鏈與 `panic` 崩潰資訊；內建 `512 KB` 檔案上限自動滾動裁切（保留最近 `256 KB`），並自動將 `%USERPROFILE%` 與 `\Users\<帳號>\` 遮罩為 `<USER>` 保護隱私。
  - 新增左側欄與底部日誌列「匯出診斷 Log…」與「開啟 Log」按鈕，一鍵匯出整合環境設定、遊戲端 `d3dx_log.txt` 錯誤摘要與 `wai.log` 的 `.log` 診斷報告。
- **統一 Pak 解密金鑰管理（`userdata/wuwa_keys.json`）**（`src/pak_reader.rs`、`src/deps.rs`、`src/library.rs`、`ui/index.html`）：
  - 統一遠端自動同步、設定精靈同步與手動匯入金鑰路徑至 `userdata/wuwa_keys.json`。
  - 設定頁新增「Pak 解密金鑰與錯誤診斷日誌」區塊，顯示目前可用金鑰數並支援「線上同步最新金鑰」、「匯入金鑰檔（`.json`／`.txt`，相容 `wuwa_keys.json` 與 FModel `AppSettings.json`）」及「手動貼上 `0x...` 主金鑰／`GUID=0xKEY`」。
  - 遇到未知加密 Pak 時會在 `wai.log` 清楚記錄對應檔名與 32 碼 `GUID`，方便追查與補齊新版本金鑰。

## 1.1.0（2026-12-15）

- **表情預設與微調工作台（GPU 即時疊加・0.01 秒免重烘）**（`mod/WuWaBodyAnim/Shaders/FaceMorphOverride.hlsl`、`src/bake.rs`、`src/group_bake.rs`、`ui/index.html`）：
  - `FaceMorphOverride.hlsl` 支援透過 `IniParams[2..3]` 即時混入 6 組表情預設（原動畫表情、溫柔微笑、羞怯忍耐、嬌羞愉悅、迷離沉淪、傲嬌羞憤）與 6 軸獨立微調滑桿（覆蓋強度、微笑、閉眼／笑眼、張口度、眉型情緒、眼神左右）。
  - 主介面與 `Alt+Num0` 遊戲內懸浮面板皆可直接切換並 0.01 秒寫入 `SpawnConfig.ini`；遊戲內亦支援 `Ctrl+Alt+M` 循環切換表情預設。
- **無小鍵盤模式（`no_numpad_mode`）**（`src/bake.rs`、`src/bgm.rs`、`src/group_bake.rs`、`src/library.rs`）：
  - 筆電或 80% 鍵盤無右側數字鍵盤時可開啟此開關，`mod.ini` 與 BGM 熱鍵輪詢自動啟用 `Ctrl+Alt+主鍵盤 1～9` 切換動作槽位與同步音樂（免重烘即時開關）。
- **側躺／傾斜胸部重力下垂物理＋VMD 高跟鞋腳趾角度保留**（`src/physics.rs`、`src/retarget.rs`、`src/library.rs`）：
  - 調高胸部物理骨重力係數與傾角上限（`gravity: 680.0`、`max_angle: 20.0`），角色側躺或俯仰傾斜時自然隨上身傾向地面下垂，站直時保持零靜態偏移。
  - VMD 匯入自動啟用 `preserve_toe_bind`，保留鳴潮角色原生高跟鞋／腳趾角度，避免被 MMD 平底足骨壓平。
- **全角色通用動作一鍵跨角色沿用＋多段 FBX 堆疊匯入**（`src/fbx.rs`、`src/library.rs`、`src/preview.rs`、`ui/index.html`）：
  - 舞台下拉選單直接列出其他角色已匯入動作的 `[通用]` 項目，選擇時自動對齊至目標角色骨架並套用／預覽；同時 `load_fbx_motions` 支援單檔多段 `AnimStack` 不撞名完整匯入。
- **啟動器內建檢查與自動更新＋三種貼圖等級 Pak 相容**（`src/deps.rs`、`src/pak_reader.rs`、`src/gui.rs`、`src/main.rs`）：
  - 啟動器啟動時單次檢查 GitHub Releases 並提供左側欄「檢查版本更新…」與一鍵下載校驗 SHA-256 自動更新重啟（完整保留 `userdata/` 與 `motions/`）；Pak 貼圖萃取支援 `.uptnl` → `.ubulk` → `.uexp` inline 三層自動回退，並嵌入全新設計的多解析度 `.ico` 應用圖標。

## 1.0.0（2026-12-13）

- **全量重寫為原生 Rust 單一執行檔（`WavesAnimationImporter.exe`）＋ Windows 10/11 WebView2 原生視窗**（移除 Python 3.13 / PySide6 / PyInstaller / Blender 4.2 全部外部執行時期相依）：
  - **超緊湊打包與零非 OS DLL 相依**：透過靜態 CRT（`+crt-static`）、`opt-level = "z"`、`lto = "fat"`、`panic = "abort"` 與 `build.rs` gzip 內嵌 HLSL 著色器、基礎骨架設定及 `ui/index.html`，將原本 0.9.5 約 `154 MB`（ZIP `62.8 MB`）縮減為單一執行檔 **3.48 MB**（發布包 ZIP **1.75 MB**），`dumpbin /dependents` 驗證僅依賴 Windows OS 系統 DLL（無 `WebView2Loader.dll`、無 `vcruntime*.dll`）。
  - **免 Blender 原生 FBX 與 VMD 解析**（`src/fbx.rs` / `src/vmd.rs` / `src/retarget.rs`）：以內建 `ufbx` 直接解析 FBX 動作與骨架並支援雙骨 Leg IK、1:1 身高配對與 16 通道 VMD 臉部表情／眼球視線。
  - **多執行緒高速烘焙**（`src/bake.rs` / `src/physics.rs` / `src/group_bake.rs` / `src/paired.rs`）：實測 1800 幀烘焙由 Python 版 28.601s 縮短至 Rust 版 0.347s（約 82.4× 加速），9 組雙人程序化雙臂 IK 互動姿勢與物理模擬結果與原版一致。
  - **免 FModel 遊戲 Pak 直讀與 WWMI Mod 匯入**（`src/pak_reader.rs` / `src/wwmi_mod_import.rs` / `src/fmodel_char.rs`）：原生實作 UE4 Pak VFS、Oodle 解壓、16-bit 權重轉換與向量化 BC7Prep 解碼。
  - **原生 WebView2 雙視窗 GUI ＋ BGM 同步 ＋ Win32 對話框**（`src/gui.rs` / `ui/index.html` / `src/bgm.rs` / `src/preview.rs`）：完整保留 EAI 風格主啟動器（2D 拖曳站位雷達圖、3D Canvas 舞台預覽、Pak/WWMI Mod/首次設定精靈）與 `Alt+Num0` / `Ctrl+Alt+0` 無邊框置頂半透明遊戲懸浮面板。
- **清理舊 Python 原始碼**：移除 `launcher/`、`config/` 與舊 Python 測試及打包腳本，保留本機 `userdata/`、`motions/` 與 `dist\WavesAnimationImporter\motions` NTFS 聯結。

## 0.9.5（2026-12-11）

- **16 通道臉部表情、唱歌口型、自動自然眨眼與眼神視線系統**（`launcher/face_morph.py`、`mod/WuWaBodyAnim/Shaders/FaceMorphOverride.hlsl`、`launcher/vmd_motion.py`、`launcher/pak_reader.py`、`launcher/body_anim.py`、`launcher/group_bake.py`）：
  - 從角色 `USkeletalMesh` 擷取稀疏臉部 `UMorphTarget` 位移表（`MorphIndices.buf` / `MorphDeltas.buf`），僅保存有實際位移的臉部／眼球頂點。
  - 匯入 VMD 時自動解析 23-byte 表情軌（`あいうえお`、微笑、笑眼、眨眼、單眼眨、眉型情緒等）與眼球骨（`両目` / `左目` / `右目`）；若動作未含閉眼或笑眼軌，烘焙時自動合成柔和週期眨眼。
  - 既有自訂網格角色若尚未含 `MorphIndices.buf`，烘焙時可自動從本機遊戲 `.pak` 補齊表情表。
- **內建雙人互動姿勢擴充至 9 組與夥伴眼神自動凝視**（`launcher/paired_interaction.py`、`launcher/stage_panel.py`）：
  - 新增並肩十指牽手、面對面雙手牽手、單手溫柔捧臉、雙人舞扶腰牽手、單手壁咚凝視，並依生成角色相對站位自動微調夥伴瞳孔視線看向主控。
- **跨身高 1:1 防浮空與水平防滑步雙骨 Leg IK**（`launcher/retarget.py`、`launcher/body_launcher.py`、`launcher/library.py`）：
  - 重定向與設定頁新增 `foot_ik` 開關（預設開啟），在跨身高 1:1 配對或匯入新動作時自動貼合地面並維持腿段長度守恆。
- **啟動器內 3D 雙人／多人互動舞台預覽**（`launcher/preview_dialog.py`、`launcher/stage_panel.py`）：
  - 支援主控與生成角色同台 3D 預覽（含滑鼠旋轉／俯仰／平移／縮放、自訂角色輕量輪廓點雲與雙臂 IK 接觸檢視）。
- **舞蹈 BGM 音訊綁定與遊戲快捷鍵毫秒級同步**（`launcher/bgm_player.py`、`launcher/stage_panel.py`、`launcher/overlay_panel.py`）：
  - 透過 Windows 內建 `winmm.dll` 原生播放 `.mp3` / `.wav` / `.m4a` / `.flac`（支援自動配對同名音訊），並以 `GetAsyncKeyState` 唯讀偵測 `F5` / `F7` / `Alt+數字鍵盤 1～9` 同步重播、暫停或切歌；主舞台與 `Alt+Num0` 懸浮面板皆可控制。
- **物理彈簧模擬拓撲分層向量化加速**（`launcher/body_anim.py`）：
  - 同層物理骨改以 NumPy 批次向量化與 `_orthonormalize_batch` 解算，與既有烘焙快取（`SIM_VERSION = 3`）完全相容。
- **驗證狀態**：通過全部單元測試（新增 `tests/test_optimizations_1to5.py`，含 `d3dcompiler_47` 實測編譯 `FaceMorphOverride.hlsl`）。

## 0.9.0（2026-12-11）

- **全角色胸骨二次物理覆蓋**（`launcher/body_anim.py`、`launcher/library.py`）：支援全體型胸骨與 `ZSpring_Spine_*` 彈簧胸骨命名，開放所有角色套用胸骨輕微晃動物理。
- **EAI 風格雙人舞台介面與遊戲內懸浮面板**（`launcher/stage_panel.py`、`launcher/overlay_panel.py`、`launcher/body_launcher.py`）：
  - 預設首頁改為「雙人舞台・生成角色」，含 2D 俯視站位拖曳雷達圖、微調滑桿與 0.01 秒免重烘站位更新。
  - 新增 `Ctrl+Alt+Insert` 第一人稱零遮擋主控隱藏開關（`$hide_host`），以及 `Alt+Num0` / `Ctrl+Alt+0` 無邊框置頂半透明遊戲內控制面板。
- **雙人 1:1 比例鎖定、程序化雙臂 IK 互動姿勢與配對 ZIP**（`launcher/paired_interaction.py`、`launcher/retarget.py`、`launcher/library.py`）：
  - 支援成對雙人動作檔 1:1 世界腿長比例與第 0 幀距離鎖定。
  - 內建男主對面前生成角色的 4 種雙骨解析解 IK 互動姿勢（正面摟腰、背後環抱、雙手摸頭、並肩攬腰）與接觸微調，並支援雙人配對舞台儲存及 `.zip` 匯出入。
- **免 FModel 遊戲封包 `.pak` 角色直讀器**（`launcher/pak_reader.py`、`skeletons/wuwa_keys.json`）：唯讀掃描本機《鳴潮》`Paks` 與 `HD` 封包，內建純 NumPy 向量化 `BC7Prep` 解碼器直出骨架、膠囊碰撞體與原生 `BC7` `.dds` 貼圖。
- **外部 WWMI 角色外觀 Mod 直讀轉換器**（`launcher/wwmi_mod_import.py`）：支援匯入社群下載的 WWMI 角色外觀資料夾或 `.zip`，自動解析預設開關組件與 16-bit 頂點群組權重重映射並套用基底角色骨架。
- **程式碼與資產瘦身**：移除早期單手原型（`WuWaLoungeArmRaise`、`pose_anim` 等）與過期預烘焙 `.buf` 二進位檔，統一收斂角色打包管線。

## 0.8.0（2026-12-10）

- **首次設定精靈**（`launcher/setup_dialog.py`、`launcher/deps.py`）：第一次開啟且找不到載入器時自動跳出，之後可從頂部的「首次設定…」再開。
  - 一鍵從官方發布頁下載 XXMI Launcher 可攜版到 `tools\XXMI-Launcher`，核對官方公布的 SHA-256 後解壓，並自動填好路徑。
  - 檢查 WWMI 是否裝好。可攜版不含 WWMI，這一步必須由使用者在 XXMI 視窗裡按安裝，精靈提供「開啟 XXMI」與「重新檢查」。
  - 顯示偵測到的遊戲位置（Steam 收藏庫與常見安裝路徑）。
  - Blender 改為需要時才下載：第一次匯入 FBX 而找不到 Blender 時詢問，同意後從 Blender 官方下載 4.2 LTS 可攜版到 `tools`。
- 只連到固定的官方位址（GitHub 的 SpectrumQT 發布、download.blender.org）；解壓時拒絕會寫到目標資料夾外的壓縮檔。
- 不把第三方程式放進套件：WWMI 要跟著遊戲版本更新，內附舊版很快失效。
- 移除寫死個人路徑的 `tools/download_xxmi.py` 與 XXMI 偵測清單裡的個人路徑。
- 新增 `tests/test_deps.py`（不連網）。XXMI 下載與解壓實測成功；**「在全新的 XXMI 裡安裝 WWMI」與 Blender 的完整下載沒有實際跑過。**

## 0.7.0（2026-12-10）

- **熱鍵全部改到遊戲不會用到的鍵**（`launcher/body_anim.py`、`launcher/group_bake.py`）。原本的 Alt+數字、Alt+字母會同時觸發遊戲自己的按鍵（切換角色、開選單）。槽位改為 Alt+數字鍵盤 1～9，另加 Alt+PgDn / PgUp 依序切換；生成角色的開關、切換、位置微調改用 Insert、Home、End、Delete 與 Ctrl+Alt+方向鍵。3DMigoto 的狩獵模式佔用不帶修飾鍵的數字鍵盤，所以一律搭配 Alt。
- **一次匯入給多位角色**（`Library.import_motion_multi`、`launcher/import_dialog.py`）：動作檔只讀一次，再對每位角色各自重新對應，可同時放進同一個槽位。
- **骨頭對不上時的診斷與手動指定**（`retarget.diagnose`、`BoneMappingError`、`BoneMapDialog`）：列出缺的必要骨頭與來源裡沒用到的骨名，讓使用者挑選；選過的依來源骨架記住。
- **FModel 匯出檢查與說明**（`fmodel_char.inspect_export`、`FModelGuideDialog`）：匯入前檢查模型、貼圖、材質檔是否齊全並列出問題；角色列的「?」說明要匯出什麼。
- **部位分配可手動調整**（`Library.parts_of / set_part_kinds`、`PartsDialog`）：每一塊模型可改部位種類或隱藏。只影響繪製，不影響動作計算，烘焙快取繼續有效。
- **啟動器內預覽**（`launcher/preview_dialog.py`）：把骨架畫成線條人播放，可拖曳旋轉；套用過的動作會顯示頭髮、衣襬、胸部的擺動。
- 啟動器底部與夥伴視窗的說明文字更正：生成的角色會跟著宿主移動，無法走開環繞觀看。
- 通過全部單元測試（新增 `tests/test_import_flow.py`）。各視窗以離線方式開啟並截圖確認。**新的熱鍵尚未在遊戲內驗證。**

## 0.6.1（2026-12-10）

- 專案改名為 WavesAnimationImporter 並建立獨立倉庫；倉庫不含遊戲模型、貼圖、動作檔與使用者資料（`.gitignore`）。
- 胸部擺動調軟（`launcher/body_anim.py` 的 `SPRING_PARAMS["chest"]`）：回彈力 0.45 → 0.22、阻尼 0.75 → 0.55、最大角度 9 → 16 度。以守岸人的 WAVEFILE 實測，平均偏轉 2.8 → 5.5 度。
- 打包腳本改讀 `module.json` 的版本並核對與啟動器一致（`tools/build_package.py`）；附帶的使用說明更新為目前的按鍵。
- 沒有本機模型時，依賴 FModel 匯出資料的測試會自動略過。
- 通過全部單元測試。遊戲內確認：守岸人在秧秧位置的模型、貼圖、動作、頭髮裙擺擺動與影子正常。胸部擺動幅度由使用者確認可接受。

## 0.6.0（2026-12-10）

- 生成未擁有的角色：宿主維持自己的外觀，在前方另外畫出角色。站位改由著色器即時計算（`mod/WuWaBodyAnim/Shaders/BodyPoseOverride.hlsl` 的 `ApplyPlacement`），改位置不用重新烘焙；遊戲內可用 Alt 組合鍵開關、切換、微調位置。
- 夥伴上限由 3 位提高到 6 位，分為替換、同框、生成三種模式（`launcher/group_bake.py`、`launcher/partner_dialog.py`）。
- 啟動器可透過 XXMI Launcher 啟動遊戲並顯示 WWMI 狀態（`launcher/wwmi_loader.py`）。
- 模組體積縮小：貼圖以 BC3 壓縮並限制在 1024 像素，法線貼圖維持無損（`launcher/fmodel_char.py`）；超過 30 秒的動作以每秒 15 格儲存（`body_anim.compact_skin_and_clip`）。守岸人三支舞加兩位替換角色由 1.7 GB 降到 631 MB。
- 可一次掃描並匯入 FModel 匯出資料夾裡的角色。
- 附帶但預設不啟用：即時緩衝區更新的檔案協定與修補腳本（`launcher/live_bridge.py`、`tools/build_wwmi_xxmi.py`）。需要自行編譯修改過的 `d3d11.dll`，未經驗證，不建議使用。
- 已知：貼圖降到 1024 後近看較模糊；15 格補間在快速動作時可能較軟；這一版的生成功能尚未在遊戲內完整驗證。

## 0.5.0（2026-12-10）

- 動作槽位：每個角色最多 9 個槽位烘成同一個模組，遊戲內 Alt+1～9 切換，正在播的再按一次停止。
- 調速：Alt+↑ / Alt+↓，每次 0.1，範圍 0.5 到 2 倍，變速時畫面不跳。
- 替換角色：多位角色站在同一個位置，Alt+→ / Alt+← 輪流顯示。
- 同框夥伴：在主角色旁邊多畫出其他角色，可設定位置與朝向。
- 只播放一段：以秒數指定起點和終點，原始片段不變。
- 胸部擺動：保守的二次運動，孩童體型不套用。
- 烘焙快取與平行計算（`launcher/bake_worker.py`）：算過的動作不重算；多支動作各用一個 CPU 核心。六支長舞同時計算約 14 分鐘，循序約 50 分鐘。

## 0.4.0 以前

- 以 FModel 匯出的模型替換宿主外觀，支援多位宿主（漂泊者（男）、秧秧）。
- 頭髮與衣襬的彈簧模擬，含身體、手臂、手掌的膠囊碰撞。
- 掛件（葫蘆）跟隨角色骨架。
- FBX（經 Blender）與 VMD 匯入、重新對應骨架、每個角色獨立的動畫庫。

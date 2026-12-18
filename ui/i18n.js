// UI localisation.
//
// The app is written in Traditional Chinese; every other language is a lookup from the
// Chinese text. Translation happens where text reaches the screen (DOM nodes, tooltips,
// placeholders, alerts, the log box), so strings produced by the Rust side are covered too
// and new UI code needs no tagging: add a row to a table and it works everywhere.
//
// Row format:  Traditional Chinese ¦ English ¦ Japanese      ({0}, {1}… match any text)
// Simplified Chinese is derived from the first column by toSimplified().
// Backend messages and character names live in i18n_messages.js.

const I18N_TABLES = [];

I18N_TABLES.push(String.raw`
雙人舞台・生成角色¦Paired Stage & Spawn¦ペアステージ・キャラ召喚
動作庫與角色模型¦Motions & Characters¦モーション・モデル管理
物理與系統設定¦Physics & Settings¦物理・システム設定
快捷工具與目錄¦Quick Tools & Folders¦クイックツール
開啟 Mods 資料夾¦Open Mods Folder¦Mods フォルダを開く
開啟資料目錄¦Open Data Folder¦データフォルダを開く
從鳴潮直讀角色…¦Import from WuWa Pak…¦ゲーム Pak から読込…
匯入外部外觀 Mod…¦Import Appearance Mod…¦外見 Mod をインポート…
首次設定精靈…¦Setup Wizard…¦初期セットアップ…
檢查版本更新…¦Check for Updates…¦アップデート確認…
匯出診斷 Log…¦Export Diagnostic Log…¦診断ログを出力…
重新檢測¦Rescan¦再検出
XXMI 設定¦XXMI Settings¦XXMI の設定
遊戲懸浮面板 (Alt+Num0)¦In-Game Overlay (Alt+Num0)¦ゲーム内パネル (Alt+Num0)
啟動鳴潮（自動掛載 WWMI）¦Launch WuWa (WWMI)¦鳴潮を起動 (WWMI)
場上主控¦Host Actor¦操作キャラ
主控動作¦Host Motion¦操作モーション
挑動作…¦Pick…¦選択…
預覽¦Preview¦プレビュー
全部顯示¦Show Full¦すべて表示
僅隱藏頭部（第一人稱）¦Hide Head Only (1st Person)¦頭部のみ非表示 (一人称)
僅下半身¦Lower Body Only¦下半身のみ表示
全部隱藏¦Hide Host All¦すべて非表示
表情預設與微調（Ctrl+Alt+M・0.01 秒免重烘）¦Expressions & Morph Studio (Ctrl+Alt+M)¦表情プリセット・微調整 (Ctrl+Alt+M)
互動吸附・三段高潮・液體與音效連動¦Attachment, Climax, Liquid & Audio Link¦吸着・絶頂3段階・液体・音声連動
微調 ▼¦Tune ▼¦調整 ▼
掃描角色原生表情通道¦Scan Native Morph Channels¦標準表情チャンネルをスキャン
吸附：關閉¦Attach: Off¦吸着: オフ
吸附：自動判定¦Attach: Auto¦吸着: 自動判定
吸附：口部接觸¦Attach: Mouth¦吸着: 口部接触
吸附：骨盆接觸¦Attach: Pelvis¦吸着: 骨盤接触
吸附：左手掌¦Attach: Left Hand¦吸着: 左手
吸附：右手掌¦Attach: Right Hand¦吸着: 右手
高潮自動三階段表情¦3-Stage Climax Auto Expressions¦絶頂3段階表情を自動連動
免插入自動累積¦Build Climax Without Contact¦非接触でも絶頂ゲージ蓄積
顯示高潮條¦Show Climax Bar¦絶頂バーを表示
3D 高潮液體 (男主)¦3D Climax Liquid (Male Rover)¦3D 絶頂エフェクト (男漂泊者)
互動音效連動¦Enable Audio Link¦音声連動を有効化
3D 骨架微調¦3D Bone Studio¦3D ボーン調整
3D 雙人舞台預覽¦3D Stage Preview¦3D ステージプレビュー
遊戲裡的舞台沒辦法單獨移除這位角色，請按一次「套用舞台到遊戲」。¦The stage in the game cannot remove this character on its own. Click "Apply Stage to Game" once.¦ゲーム内のステージからこのキャラだけを外すことはできません。「ゲームへ適用」を一度押してください。
已移除「{0}」，到遊戲按 F10 就會消失。¦"{0}" removed. Press F10 in game and it disappears.¦「{0}」を外しました。ゲームで F10 を押すと消えます。
僅更新站位¦Update Position Only¦位置のみ更新
只更新站位和朝向，不用重新套用整個舞台。完成後到遊戲按 F10。¦Updates only position and facing, without applying the whole stage again. Press F10 in game afterwards.¦位置と向きだけを更新します。ステージ全体の再適用は不要です。終わったらゲームで F10 を押してください。
套用舞台到遊戲（自動轉動作＋烘焙部署）¦Apply Stage to Game (Bake & Deploy)¦ゲームへ適用（ベイク＆配置）
儲存設定¦Save Settings¦設定を保存
從 WWMI Mod 新增場上宿主…¦Register Host from WWMI Mod…¦WWMI Mod からホスト追加…
檢查並自動更新…¦Check & Auto Update…¦アップデート確認…
已儲存配對舞台：¦Saved pair stages:¦保存済みペアステージ：
載入配對¦Load¦読み込み
儲存目前配對…¦Save Current…¦現在のペアを保存…
刪除¦Delete¦削除
匯出 ZIP¦Export ZIP¦ZIP 出力
匯入 ZIP¦Import ZIP¦ZIP 取込
主控角色遊戲內可見模式 (Ctrl+Alt+Insert 循環)¦In-game visibility of the host character (Ctrl+Alt+Insert cycles)¦操作キャラのゲーム内表示モード (Ctrl+Alt+Insert で切替)
雙手接觸微調（公分）：¦Hand contact fine-tune (cm):¦両手接触の微調整（cm）：
右偏移¦Right¦右
前距離¦Forward¦前
高度¦Height¦高さ
面前生成角色欄位：¦Spawn slots in front of you:¦目の前に召喚する枠：
移除此欄位角色¦Clear This Slot¦この枠を空にする
選擇生成角色與動作¦Choose the character to spawn and its motion¦召喚キャラとモーションを選択
輸入名稱篩選角色（例如：守岸人、長離、千咲…）¦Filter characters by name (e.g. Shorekeeper, Changli, Chisa…)¦名前で絞り込み（例：ショアキーパー、長離、千咲…）
從遊戲直讀角色¦Import from Game¦ゲームから読込
匯入外觀 Mod…¦Import Appearance Mod…¦外見 Mod をインポート…
生成角色：¦Character:¦キャラ：
顯示模式：¦Mode:¦表示：
面前生成（預設，遊戲內可開關／切換）¦Spawn in front (default, toggle in game)¦目の前に召喚（既定・ゲーム内で切替可）
固定同框（並肩常駐顯示）¦Companion (always shown beside you)¦同伴（常に隣に表示）
替換主角色（Alt+←/→ 輪流替換）¦Replace host (cycle with Alt+←/→)¦操作キャラと入替（Alt+←/→ で切替）
槽位¦Slot¦スロット
播放動作：¦Motion:¦動作：
挑動作檔…¦Pick Motion File…¦モーションを選択…
原地播放¦In place¦その場で再生
雙人 1:1 鎖定¦Lock pair 1:1¦ペア 1:1 固定
預設顯示生成¦Show spawn by default¦既定で召喚を表示
無小鍵盤模式¦No-numpad mode¦テンキーなしモード
無右側小鍵盤的筆電／80% 鍵盤，改用 Ctrl+Alt+主鍵盤 1~9 切換動作槽位¦For laptops / 80% keyboards without a numpad: use Ctrl+Alt+1–9 to switch motion slots¦テンキーのないキーボード向け：Ctrl+Alt+1～9 でスロットを切替
覆蓋強度¦Blend¦適用の強さ
微笑幅度¦Smile¦笑顔
閉眼 / 笑眼¦Eyes¦閉じ目 / 笑い目
張口度¦Mouth open¦口の開き
眉型情緒¦Brows¦眉の表情
眼神左右¦Gaze L/R¦視線 左右
正面接觸時自動計算張嘴與高潮累積¦Computes mouth opening and climax build-up on frontal contact¦正面接触時に口の開きと絶頂ゲージを自動計算
吸附 X¦Attach X¦吸着 X
吸附 Y¦Attach Y¦吸着 Y
吸附 Z¦Attach Z¦吸着 Z
重設¦Reset¦リセット
高潮組¦Climax set¦絶頂セット
1. 羞憤忍耐¦1. Reluctant¦1. 恥じらい我慢
2. 嬌羞愉悅¦2. Bliss¦2. 嬌羞・歓喜
3. 迷離沉淪¦3. Dazed¦3. 恍惚・没入
測試液體／高潮¦Test Liquid / Climax¦液体／絶頂テスト
高潮門檻¦Threshold¦絶頂しきい値
人聲：關閉¦Voice: Off¦音声：オフ
人聲：少女¦Voice: Light¦音声：明るめ
人聲：御姐¦Voice: Deep¦音声：低め
音效包目錄¦Sound Pack Folder¦効果音フォルダ
撞擊音量¦Impact vol.¦衝撃音量
口交水聲¦Oral vol.¦口部音量
高潮音效¦Climax vol.¦絶頂音量
人聲音量¦Voice vol.¦音声音量
音樂：未綁定¦Music: none¦音楽：未設定
綁定音樂…¦Bind Music…¦音楽を設定…
清除¦Clear¦解除
音量¦Volume¦音量
跟隨遊戲 F5/F7/Alt+1~9¦Follow in-game F5/F7/Alt+1–9¦ゲームの F5/F7/Alt+1～9 に連動
決定站位與朝向（相對主控角色）¦Set position and facing (relative to the host)¦位置と向きを決定（操作キャラ基準）
往前距離¦Forward¦前方距離
往右偏移¦Right¦右方向
上下高度¦Height¦上下
面對朝向¦Facing¦向き
面對面 120cm¦Face to face 120cm¦対面 120cm
近距互動 48cm¦Close 48cm¦近距離 48cm
背後環抱 44cm¦Hug from behind 44cm¦背後から抱擁 44cm
右側並肩¦Right side¦右隣
左側並肩¦Left side¦左隣
高潮階段 {0}/3¦Climax stage {0}/3¦絶頂段階 {0}/3
{0}% · {1}x · {2} 次¦{0}% · {1}x · {2} times¦{0}% · {1}x · {2} 回
階段 {0}¦Stage {0}¦段階 {0}
舞台配置就緒¦Stage ready¦ステージ準備完了
角色模型與專屬動畫庫¦Character Models & Motion Library¦キャラモデルとモーションライブラリ
檢視角色¦Character¦キャラ
從遊戲直讀角色…¦Import from Game…¦ゲームから読込…
從 WWMI Mod 新增宿主…¦Add Host from WWMI Mod…¦WWMI Mod からホスト追加…
匯入 .glb…¦Import .glb…¦.glb を読込…
單獨替換宿主¦Replacement host¦置換ホスト
調整模型部位材質…¦Adjust Model Parts…¦モデル部位を調整…
批次匯入動作…¦Import Motions…¦モーションを読込…
循環¦Loop¦ループ
名稱¦Name¦名前
長度¦Length¦長さ
來源¦Source¦ソース
匯入時間¦Imported¦読込日時
選取的動畫片段管理¦Selected Clip¦選択中のクリップ
尚未選取動畫¦No clip selected¦クリップ未選択
請從左側動畫庫選擇片段¦Choose a clip from the library on the left¦左のライブラリからクリップを選択してください
循環播放¦Loop playback¦ループ再生
裁剪區間（秒）：¦Trim (seconds):¦トリム範囲（秒）：
到¦to¦～
套用裁切¦Apply Trim¦トリム適用
動作槽位：¦Motion slot:¦スロット：
套用此角色全部槽位到遊戲¦Apply All Slots of This Character to Game¦このキャラの全スロットをゲームへ適用
預覽動作…¦Preview…¦プレビュー…
重新命名¦Rename¦名前を変更
另存 JSON…¦Save as JSON…¦JSON で保存…
從遊戲移除此角色的模組¦Remove This Character's Mod from Game¦このキャラの Mod をゲームから削除
二次物理擺動與緩衝區最佳化¦Secondary Physics & Buffer Optimisation¦揺れもの物理とバッファ最適化
胸部跟著動作輕微晃動（自動套用至所有含胸骨與 ZSpring 胸骨之角色）¦Subtle chest motion (applies to every character with chest or ZSpring chest bones)¦胸の軽い揺れ（胸ボーン・ZSpring 胸ボーンを持つ全キャラに適用）
頭髮與衣襬跟著動作甩動（含膠囊防穿模碰撞）¦Hair and cloth sway (with capsule collision)¦髪と衣装の揺れ（カプセル衝突で貫通防止）
腳底防穿地與水平防滑步雙骨 Leg IK（跨身高 1:1 與匯入時貼地；VMD 自動保留高跟鞋型／腳趾）¦Two-bone leg IK against floor clipping and foot sliding (grounds feet on import across heights; keeps high-heel and toe poses from VMD)¦床の貫通と足滑りを防ぐ 2 ボーン脚 IK（身長差を補正し読込時に接地。VMD のヒール・つま先は維持）
長動畫（>30 秒）智慧 15fps 緩衝區瘦身（GPU 四元數內插，省 50% 記憶體）¦Store long clips (>30 s) at 15 fps (GPU quaternion interpolation, 50% less memory)¦長いクリップ（30 秒超）を 15fps で保存（GPU クォータニオン補間、メモリ 50% 削減）
無小鍵盤模式（無右側數字鍵盤時改用 Ctrl+Alt+主鍵盤 1～9 切換槽位）¦No-numpad mode (use Ctrl+Alt+1–9 on the main keyboard to switch slots)¦テンキーなしモード（メインキーの Ctrl+Alt+1～9 でスロット切替）
路徑與系統設定¦Paths & System¦パスとシステム設定
WWMI Mods 資料夾：¦WWMI Mods folder:¦WWMI Mods フォルダ：
例如 D:\Dev\XXMI-Launcher\WWMI\Mods¦e.g. D:\XXMI Launcher\WWMI\Mods¦例：D:\XXMI Launcher\WWMI\Mods
瀏覽…¦Browse…¦参照…
鳴潮遊戲目錄：¦Game folder:¦鳴潮のフォルダ：
自動偵測或選 Wuthering Waves Game¦Auto-detected, or choose Wuthering Waves Game¦自動検出、または Wuthering Waves Game を選択
FModel 匯出目錄：¦FModel exports:¦FModel 出力先：
選填（Pak 直讀無須 FModel）¦Optional (not needed when importing from the game)¦任意（Pak 直接読込では不要）
FBX / glTF / GLB / VMD 皆已內建原生讀取。¦FBX / glTF / GLB / VMD are all supported natively.¦FBX / glTF / GLB / VMD は標準で読み込めます。
Pak 解密金鑰與錯誤診斷日誌 (Log)¦Pak Decryption Keys & Diagnostic Log¦Pak 復号キーと診断ログ
金鑰狀態載入中…¦Loading key status…¦キーの状態を読込中…
線上同步最新金鑰¦Sync Latest Keys Online¦最新キーをオンライン同期
匯入金鑰檔 (.json/.txt)…¦Import Key File (.json/.txt)…¦キーファイルを読込 (.json/.txt)…
手動貼上金鑰…¦Paste Keys…¦キーを貼り付け…
匯出完整診斷報告 (.log)…¦Export Full Diagnostic Report (.log)…¦診断レポートを出力 (.log)…
開啟 wai.log¦Open wai.log¦wai.log を開く
清空舊日誌¦Clear Old Log¦古いログを消去
可用 AES 金鑰：{0} + {1} 組動態金鑰（已載入 userdata/wuwa_keys.json 覆蓋）¦AES keys: {0} + {1} dynamic keys (overridden by userdata/wuwa_keys.json)¦AES キー：{0} + 動的キー {1} 組（userdata/wuwa_keys.json で上書き）
可用 AES 金鑰：{0} + {1} 組動態金鑰（目前使用內嵌金鑰）¦AES keys: {0} + {1} dynamic keys (using built-in keys)¦AES キー：{0} + 動的キー {1} 組（内蔵キーを使用中）
有主金鑰¦main key present¦メインキーあり
無主金鑰¦no main key¦メインキーなし
快捷鍵：¦Hotkeys: ¦ショートカット：
（或¦ (or¦（または
）懸浮面板｜¦) overlay ｜¦）パネル｜
表情預設｜¦expression ｜¦表情｜
隱藏主控｜¦host visibility ｜¦操作キャラ表示｜
重載｜¦reload ｜¦再読込｜
顯示/收起生成｜¦show/hide spawn ｜¦召喚の表示切替｜
切換生成｜¦switch spawn ｜¦召喚切替｜
Alt+小鍵盤 1–9¦Alt+Numpad 1–9¦Alt+テンキー 1–9
（無小鍵盤開¦ (no numpad:¦（テンキーなし：
）槽位｜¦) slot ｜¦）スロット｜
變速｜¦speed ｜¦速度｜
開關主控¦host on/off¦操作キャラ ON/OFF
開啟 Log¦Open Log¦ログを開く
準備就緒。在「雙人舞台・生成角色」選好面前要生成的角色、動作與站位後，按「套用舞台到遊戲」即可！¦Ready. On the "Paired Stage & Spawn" tab, choose a character, a motion and a position, then press "Apply Stage to Game".¦準備完了。「ペアステージ・キャラ召喚」でキャラ、モーション、位置を選び、「ゲームへ適用」を押してください。
WAI 遊戲懸浮面板 (Alt+Num0 / Ctrl+Alt+0)¦WAI Overlay (Alt+Num0 / Ctrl+Alt+0)¦WAI ゲーム内パネル (Alt+Num0 / Ctrl+Alt+0)
透¦◐¦◐
切換半透明度¦Toggle translucency¦半透明の切替
摺疊／展開¦Collapse / expand¦折りたたみ／展開
隱藏面板¦Hide overlay¦パネルを隠す
主控：全部顯示¦Host: show full¦操作キャラ：すべて表示
主控：僅隱藏頭部（第一人稱）¦Host: hide head (first person)¦操作キャラ：頭部のみ非表示（一人称）
主控：僅下半身¦Host: lower body only¦操作キャラ：下半身のみ
主控：全部隱藏¦Host: hidden¦操作キャラ：非表示
顯示生成角色¦Show spawned¦召喚キャラを表示
主控姿勢¦Host pose¦操作ポーズ
生成欄位¦Slot¦召喚枠
角色動作¦Motion¦動作
表情預設¦Expression¦表情
面對面 120¦Face 120¦対面 120
貼近 48¦Close 48¦接近 48
環抱 44¦Hug 44¦抱擁 44
並肩 42¦Side 42¦並ぶ 42
寫入站位 (按 F10)¦Write Position (F10)¦位置を書込 (F10)
套用角色／動作變更¦Apply Character / Motion¦キャラ／動作を適用
提示：站位滑桿 0.01 秒自動寫入 SpawnConfig.ini。¦Tip: the position sliders write to SpawnConfig.ini automatically.¦ヒント：位置スライダーは SpawnConfig.ini に自動で書き込まれます。
欄位 #{0}¦Slot #{0}¦枠 #{0}
(停用)¦(none)¦(なし)
{0} ({1} · {2})¦{0} ({1} · {2})¦{0} ({1} · {2})
#{0} {1}¦#{0} {1}¦#{0} {1}
[{0}] {1}¦[{0}] {1}¦[{0}] {1}
已暫停：{0}¦Paused: {0}¦一時停止：{0}
播放中：{0}¦Playing: {0}¦再生中：{0}
就緒：{0}¦Ready: {0}¦準備完了：{0}
0. 原動畫表情¦0. Original¦0. 元の表情
1. 溫柔微笑¦1. Gentle smile¦1. 優しい微笑み
2. 羞怯忍耐¦2. Shy restraint¦2. 恥じらい我慢
3. 嬌羞愉悅¦3. Bliss¦3. 嬌羞・歓喜
4. 迷離沉淪¦4. Dazed¦4. 恍惚・没入
5. 傲嬌羞憤¦5. Tsundere¦5. ツンデレ
保持遊戲原動作（自由走動，不覆寫主控）¦Keep the game's own motion (walk freely, host not overridden)¦ゲーム本来の動き（自由に移動・上書きなし）
自然呼吸待機 [內建放鬆站姿]¦Breathing idle [built-in relaxed stance]¦自然呼吸の待機 [内蔵・リラックス立ち]
{0} [通用・來自 {1}]¦{0} [shared, from {1}]¦{0} [共用・{1} より]
{0} [待自動轉換]¦{0} [converted on apply]¦{0} [適用時に自動変換]
載入器就緒 (XXMI {0} / WWMI {1} | 啟用：{2})¦Loader ready (XXMI {0} / WWMI {1} | active: {2})¦ローダー準備完了 (XXMI {0} / WWMI {1} | 有効：{2})
載入器檢測中…¦Checking the loader…¦ローダーを確認中…
無¦none¦なし
尚未偵測到 WWMI¦WWMI not detected¦WWMI が見つかりません
(尚無已儲存配對舞台)¦(no saved pair stages)¦(保存済みペアなし)
場上原生宿主¦In-game hosts¦ゲーム内ホスト
任意已匯入外觀角色（通用主控）¦Imported characters (usable as host)¦読込済みキャラ（操作キャラにも使用可）
空¦empty¦空き
(不在此欄位生成)¦(nothing in this slot)¦(この枠では召喚しない)
槽位 {0}¦Slot {0}¦スロット {0}
槽位 {0} (Alt+小鍵盤 {1})¦Slot {0} (Alt+Numpad {1})¦スロット {0} (Alt+テンキー {1})
不放進槽位¦Not in a slot¦スロットに入れない
主控：{0} ｜ 生成：{1}¦Host: {0} ｜ Spawn: {1}¦操作キャラ：{0} ｜ 召喚：{1}
主控：{0}¦Host: {0}¦操作キャラ：{0}
(未選擇)¦(none selected)¦(未選択)
#{0} {1} (前{2}/右{3}/{4}°)¦#{0} {1} (fwd {2} / right {3} / {4}°)¦#{0} {1} (前{2}/右{3}/{4}°)
{0} [場上宿主]¦{0} [in-game host]¦{0} [ゲーム内ホスト]
{0} [外觀 Mod → {1}]¦{0} [appearance mod → {1}]¦{0} [外見 Mod → {1}]
{0} [遊戲直讀 → {1}]¦{0} [from game → {1}]¦{0} [ゲーム読込 → {1}]
{0} [自訂 → {1}]¦{0} [custom → {1}]¦{0} [カスタム → {1}]
{0} 幀 @ {1} fps ({2})¦{0} frames @ {1} fps ({2})¦{0} フレーム @ {1} fps ({2})
來源：{0} ({1})¦Source: {0} ({1})¦ソース：{0} ({1})
來源：{0} ({1})，原地播放¦Source: {0} ({1}), in place¦ソース：{0} ({1})、その場で再生
正在計算 3D 骨架與網格輪廓預覽…¦Computing the 3D preview…¦3D プレビューを計算中…
單根骨架微調工作室¦Bone Studio¦ボーン調整
骨盆¦Pelvis¦骨盤
陰莖根部¦Phallus base¦陰茎根元
陰莖中段¦Phallus shaft¦陰茎軸
陰莖末端¦Phallus tip¦陰茎先端
腰¦Waist¦腰
胸¦Chest¦胸
上胸¦Upper chest¦上胸部
脖子¦Neck¦首
頭¦Head¦頭
左鎖骨¦Left collarbone¦左鎖骨
左上臂¦Left upper arm¦左上腕
左前臂¦Left forearm¦左前腕
左手掌¦Left hand¦左手
左大腿¦Left thigh¦左太もも
左小腿¦Left calf¦左すね
左腳踝¦Left ankle¦左足首
左腳尖¦Left toes¦左つま先
左拇指¦Left thumb¦左親指
左食指¦Left index finger¦左人差し指
左中指¦Left middle finger¦左中指
左無名指¦Left ring finger¦左薬指
左小指¦Left little finger¦左小指
右鎖骨¦Right collarbone¦右鎖骨
右上臂¦Right upper arm¦右上腕
右前臂¦Right forearm¦右前腕
右手掌¦Right hand¦右手
右大腿¦Right thigh¦右太もも
右小腿¦Right calf¦右すね
右腳踝¦Right ankle¦右足首
右腳尖¦Right toes¦右つま先
右拇指¦Right thumb¦右親指
右食指¦Right index finger¦右人差し指
右中指¦Right middle finger¦右中指
右無名指¦Right ring finger¦右薬指
右小指¦Right little finger¦右小指
左鍵點關節跳轉¦Click a joint to select it¦関節をクリックで選択
未選取關節¦No joint selected¦関節未選択
X 俯仰¦X pitch¦X ピッチ
Y 偏擺¦Y yaw¦Y ヨー
Z 滾轉¦Z roll¦Z ロール
歸零此骨¦Reset Bone¦このボーンをリセット
重設全部骨架¦Reset All Bones¦全ボーンをリセット
提示：互動角色骨骼列於上方、主控骨骼列於下方；拖曳旋轉即時預覽三軸 Gizmo 與 FK 連動，烘焙套用舞台時自動納入。¦Tip: the partner's bones are listed first, then the host's. Drag to rotate with a live preview; the changes are included when you apply the stage.¦ヒント：上に相手キャラ、下に操作キャラのボーンを表示。ドラッグで回転をプレビューでき、ステージ適用時に反映されます。
綠點：正面吸附偵測基準點。¦Green dot: reference point for frontal attachment.¦緑の点：正面吸着の検出基準点。
暫停¦Pause¦一時停止
播放¦Play¦再生
速度¦Speed¦速度
跟隨角色¦Follow character¦キャラを追従
骨架面板¦Bone Panel¦ボーンパネル
關閉¦Close¦閉じる
互動角色：{0}¦Partner: {0}¦相手キャラ：{0}
主控角色：{0}¦Host: {0}¦操作キャラ：{0}
角色 {0} · 關節 {1}¦{0} · joint {1}¦{0} · 関節 {1}
骨架微調套用失敗：{0}¦Could not apply the bone adjustment: {0}¦ボーン調整の適用に失敗：{0}
{0} / {1} 幀¦{0} / {1} frames¦{0} / {1} フレーム
正在掃描《鳴潮》遊戲封包中的角色清單…¦Scanning the game files for characters…¦ゲームファイルからキャラを検索中…
[已匯入]¦[imported]¦[読込済み]
從《鳴潮》遊戲 Pak 直讀未擁有角色¦Import Characters from the Game Files¦ゲームファイルからキャラを読込
搜尋角色名稱或代號…¦Search by name or id…¦名前または ID で検索…
當主控時替換¦As host, replaces¦操作キャラ時の置換先
只當生成角色的話，不用更改。¦No need to change this for spawned characters.¦召喚キャラとして使うだけなら、変更は不要です。
找不到角色¦No characters found¦キャラが見つかりません
取消¦Cancel¦キャンセル
匯入勾選角色¦Import Selected¦選択したキャラを読込
掃描 Pak 失敗：{0}¦Scanning the game files failed: {0}¦Pak のスキャンに失敗：{0}
匯入外部 WWMI 外觀 Mod¦Import a WWMI Appearance Mod¦WWMI 外見 Mod をインポート
來源檔案：¦Source file:¦ソース：
基底骨架：¦Base skeleton:¦ベース骨格：
顯示名稱：¦Display name:¦表示名：
英文代號：¦Id:¦ID：
替換宿主：¦Replaces host:¦置換ホスト：
留空自動命名¦Leave empty for an automatic name¦空欄で自動命名
小寫英數字底線（留空自動產生）¦Lowercase letters, digits, underscore (empty = automatic)¦英小文字・数字・_（空欄で自動生成）
開始轉換¦Convert¦変換開始
從 WWMI 外觀 Mod 註冊場上宿主¦Register an In-Game Host from a WWMI Mod¦WWMI 外見 Mod からホストを登録
支援從已下載的 WWMI 角色外觀 Mod（.zip、.rar、.7z 或展開資料夾）自動解析 Position / Blend Hash，擴充場上主控宿主清單（寫入¦Reads the Position / Blend hashes from a downloaded WWMI appearance mod (.zip, .rar, .7z or extracted folder) and adds it to the host list (written to¦ダウンロード済みの WWMI 外見 Mod（.zip、.rar、.7z または展開フォルダ）から Position / Blend ハッシュを読み取り、ホスト一覧に追加します（保存先：
）。¦).¦）。
選擇 WWMI Mod 壓縮檔或資料夾…¦Choose a WWMI mod archive or folder…¦WWMI Mod の圧縮ファイルまたはフォルダを選択…
選壓縮檔…¦Choose Archive…¦圧縮ファイルを選択…
這個 Mod 另有 {0} 個開關匯入後沒有作用（例如體型、刺青、染髮或選單按鍵），沒有列出來。¦This mod has {0} more switches that do nothing after importing (body sliders, tattoos, dyes or menu keys, for example). They are not listed.¦この Mod には、読み込み後に効果のない項目がほかに {0} 個あります（体型、タトゥー、染色、メニュー用のキーなど）。一覧には表示していません。
會影響：{0}¦Changes: {0}¦変わる部分：{0}
要先把「{0}」設為 {1}¦needs "{0}" set to {1}¦先に「{0}」を {1} にしてください
正在讀取 Mod 的選項…¦Reading the mod's options…¦Mod の項目を読み込み中…
選資料夾…¦Choose Folder…¦フォルダを選択…
例如：守岸人（場上宿主）¦e.g. Shorekeeper (in-game host)¦例：ショアキーパー（ゲーム内ホスト）
宿主代號：¦Host id:¦ホスト ID：
註冊宿主¦Register Host¦ホストを登録
已從 WWMI Mod 註冊場上宿主：{0} ({1})¦Host registered from the WWMI mod: {0} ({1})¦WWMI Mod からホストを登録しました：{0} ({1})
註冊宿主失敗：{0}¦Could not register the host: {0}¦ホストの登録に失敗：{0}
選擇 WWMI 外觀 Mod 資料夾¦Choose the WWMI appearance mod folder¦WWMI 外見 Mod のフォルダを選択
掃描 {0} 中…¦Scanning {0}…¦{0} をスキャン中…
已找到 {0} 個有效表情通道¦{0} usable expression channels found¦有効な表情チャンネル：{0} 個
掃描失敗：{0}¦Scan failed: {0}¦スキャンに失敗：{0}
已就緒（WWMI {0}），Mods：{1}¦Ready (WWMI {0}), Mods: {1}¦準備完了（WWMI {0}）、Mods：{1}
尚未偵測到 WWMI（請按「開啟 XXMI」在裡面點鳴潮圖示安裝 WWMI 後回來按「重新檢查」，或直接選擇您的 WWMI / WWMI\Mods 資料夾）。¦WWMI not detected. Press "Open XXMI", click the Wuthering Waves icon there to install WWMI, then come back and press "Check Again" – or choose your WWMI / WWMI\Mods folder directly.¦WWMI が見つかりません。「XXMI を開く」から鳴潮のアイコンを押して WWMI をインストールし、戻って「再確認」を押すか、WWMI / WWMI\Mods フォルダを直接選択してください。
排查資訊：{0}¦Details: {0}¦詳細：{0}
首次設定精靈 (XXMI / WWMI)¦Setup Wizard (XXMI / WWMI)¦初期セットアップ (XXMI / WWMI)
已找到：{0}¦Found: {0}¦検出：{0}
尚未安裝，可按下方按鈕自動下載官方可攜版（約 60 MB）。¦Not installed. Use the button below to download the official portable version (about 60 MB).¦未インストール。下のボタンで公式ポータブル版（約 60 MB）をダウンロードできます。
2. WWMI 套件¦2. WWMI package¦2. WWMI パッケージ
3. 《鳴潮》遊戲位置¦3. Game location¦3. 鳴潮の場所
尚未自動偵測到，可在設定頁手動指定。¦Not detected. You can set it on the settings page.¦自動検出できませんでした。設定ページで指定できます。
4. FBX / 封包解析元件¦4. FBX / game file readers¦4. FBX / Pak 読込機能
已內建原生 ufbx 解析 FBX（免安裝 Blender 4.2）與原生 BC7Prep 解碼器。¦Built in. Blender and other tools are not needed.¦内蔵済み。Blender などの追加インストールは不要です。
自動下載 XXMI¦Download XXMI¦XXMI を自動ダウンロード
手動選 XXMI / WWMI 資料夾…¦Choose XXMI / WWMI Folder…¦XXMI / WWMI フォルダを選択…
選擇 XXMI Launcher、WWMI 或 Mods 資料夾¦Choose the XXMI Launcher, WWMI or Mods folder¦XXMI Launcher、WWMI または Mods フォルダを選択
開啟 XXMI¦Open XXMI¦XXMI を開く
重新檢查¦Check Again¦再確認
發現新版¦Update available¦新しいバージョン
發現新版 v{0}¦Update available: v{0}¦新バージョン v{0}
發現新版本：v{0}¦New version: v{0}¦新しいバージョン：v{0}
（目前為 v{0}）¦(current: v{0})¦（現在 v{0}）
更新會完整保留 userdata/ 與 motions/ 資料並自動重啟啟動器。¦Your userdata/ and motions/ folders are kept, and the app restarts by itself.¦userdata/ と motions/ は保持され、自動で再起動します。
目前已是最新版本（v{0}）¦You have the latest version (v{0})¦最新バージョンです（v{0}）
稍後再說¦Later¦後で
跳過此版本¦Skip This Version¦このバージョンをスキップ
已跳過 v{0}，之後可按「檢查更新」手動更新。¦Skipped v{0}. You can still update with "Check for Updates".¦v{0} をスキップしました。「アップデート確認」から手動で更新できます。
開啟 GitHub 發布頁¦Open GitHub Release Page¦GitHub のリリースページを開く
一鍵下載並自動更新重啟¦Download, Update and Restart¦ダウンロードして更新・再起動
正在下載並更新至 v{0}…¦Downloading and updating to v{0}…¦v{0} をダウンロードして更新中…
自動更新失敗：{0}¦Update failed: {0}¦更新に失敗：{0}
有新版本可以更新¦A New Version Is Available¦新しいバージョンがあります
檢查軟體更新¦Check for Updates¦アップデート確認
檢查更新失敗：{0}¦Could not check for updates: {0}¦アップデートの確認に失敗：{0}
其他工具¦More Tools¦その他のツール
① 場上主控¦① Host Actor¦① 操作キャラ
遊戲裡請讓「{0}」上場。¦In the game, put "{0}" on the field.¦ゲーム内では「{0}」を出場させてください。
角色：¦Character:¦キャラ：
匯入主控外觀…¦Import Host Appearance…¦操作キャラの外見を読込…
動作：¦Motion:¦モーション：
② 生成角色（站在面前的角色）¦② Spawned Character (stands in front of you)¦② 召喚キャラ（目の前に立つキャラ）
清單裡沒有？¦Not in the list?¦一覧にない場合：
③ 站位與朝向¦③ Position and Facing¦③ 位置と向き
這兩個動作是一對，已自動對好距離和朝向。¦These two motions are a pair. Distance and facing were set automatically.¦この 2 つはペアのモーションです。距離と向きを自動で合わせました。
重新對位¦Align Again¦もう一度合わせる
進階設定¦Advanced¦詳細設定
表情、音樂、配對存檔…¦Expressions, music, saved stages…¦表情、音楽、ペア保存…
＋ 生成角色 #{0}¦＋ Spawn Character #{0}¦＋ 召喚キャラ #{0}
顯示與播放¦Display and Playback¦表示と再生
主控顯示：¦Host view:¦操作表示：
生成方式：¦Spawn as:¦召喚方式：
篩選角色：¦Filter:¦絞り込み：
站位¦Position¦位置
只預覽主控¦Preview Host Only¦操作キャラのみプレビュー
配對存檔¦Saved Stages¦ペアの保存
3D 預覽¦3D Preview¦3D プレビュー
套用舞台到遊戲¦Apply Stage to Game¦ゲームへ適用
遊戲裡：¦In the game:¦ゲーム内：
重新載入｜¦reload |¦再読込｜
顯示/收起生成角色｜¦show/hide spawned character |¦召喚キャラの表示切替｜
切換主控動作或外觀¦switch the host's motion or appearance¦操作キャラの動き・外見の切替
全部快捷鍵¦All Hotkeys¦ショートカット一覧
重新載入¦Reload¦再読込
顯示/收起生成角色¦Show/hide the spawned character¦召喚キャラの表示切替
動作從頭播放¦Play the motion from the start¦モーションを最初から再生
切換動作槽位¦Switch motion slot¦モーションスロットの切替
切換動作槽位（無小鍵盤模式）¦Switch motion slot (no-numpad mode)¦モーションスロットの切替（テンキーなしモード）
動作加快或放慢¦Play the motion faster or slower¦モーションの速度変更
切換生成角色¦Switch spawned character¦召喚キャラの切替
切換主控的顯示方式¦Switch how the host is shown¦操作キャラの表示方法の切替
切換表情預設¦Switch expression preset¦表情プリセットの切替
遊戲懸浮面板¦In-game overlay¦ゲーム内パネル
匯入的外觀無法跟著遊戲原動作走。進遊戲後會先看到主角原本的樣子，按 F7 才會切換成這個外觀並站著不動。¦An imported appearance cannot follow the game's own motion. In the game you first see the original character; press F7 to switch to this appearance, which then stands still.¦読み込んだ外見は、ゲーム本来の動きには対応していません。ゲーム内では最初に元の姿で表示され、F7 を押すとこの外見に切り替わって、その場に立ったままになります。
請重新套用舞台¦Please Apply the Stage Again¦ステージを適用し直してください
遊戲裡的舞台是舊版程式產生的，新版的修正還沒有生效。¦The stage in the game was made by an older version, so the fixes in this version are not active yet.¦ゲーム内のステージは以前のバージョンで作られたもので、新しいバージョンの修正がまだ反映されていません。
按下面的「立即重新套用」，完成後回到遊戲按 F10。角色、動作和站位都會保留。¦Click "Apply Again Now" below, then press F10 in the game. Your characters, motions and placement are kept.¦下の「今すぐ適用し直す」を押し、終わったらゲーム内で F10 を押してください。キャラ、モーション、配置はそのまま残ります。
請選好角色後按「套用舞台到遊戲」，完成後回到遊戲按 F10。¦Choose your characters and click "Apply Stage to Game", then press F10 in the game.¦キャラを選んで「ゲームへ適用」を押し、終わったらゲーム内で F10 を押してください。
立即重新套用¦Apply Again Now¦今すぐ適用し直す
舞台已重新套用，請回到遊戲按 F10。¦The stage has been applied again. Press F10 in the game.¦ステージを適用し直しました。ゲーム内で F10 を押してください。
注意：有 {0} 個外觀 Mod 和舞台使用同一位場上角色，可能造成貼圖錯亂：{1}¦Note: {0} appearance mod(s) change the same on-field character as the stage and may break textures: {1}¦注意：ステージと同じ操作キャラを変更する外見 Mod が {0} 個あり、テクスチャが崩れる可能性があります：{1}
有外觀 Mod 和舞台衝突¦An Appearance Mod Conflicts with the Stage¦外見 Mod がステージと競合しています
舞台已經套用，但下面的 Mod 也會改變場上的同一位角色。兩邊同時開著時，可能出現貼圖錯亂，或是生成的角色不出現。¦The stage has been applied, but the mods below change the same on-field character. With both active, textures may break or the spawned character may not appear.¦ステージは適用されましたが、次の Mod も同じ操作キャラを変更します。両方が有効だと、テクスチャが崩れたり、召喚キャラが表示されなかったりすることがあります。
解決方法¦How to fix it¦解決方法
1. 按下面的「開啟 Mods 資料夾」。¦1. Click "Open Mods Folder" below.¦1. 下の「Mods フォルダを開く」を押します。
2. 在上面列出的名稱最前面加上 DISABLED_（有多層時，改最後一層的名稱）。¦2. Add DISABLED_ to the front of each name listed above (for nested folders, rename the last one).¦2. 上の名前の先頭に DISABLED_ を付けます（階層がある場合は一番最後の名前）。
3. 回到遊戲按 F10。¦3. Go back to the game and press F10.¦3. ゲームに戻って F10 を押します。
想恢復時，把 DISABLED_ 刪掉再按 F10 就可以了。想在舞台上使用這個外觀，請改用「匯入主控外觀…」。¦To turn the mod back on, remove DISABLED_ and press F10. To use this appearance on the stage, use "Import Host Appearance…" instead.¦元に戻すには DISABLED_ を消して F10 を押します。この外見をステージで使いたい場合は「操作キャラの外見を読込…」を使ってください。
我知道了¦Got It¦わかりました
匯出診斷報告¦Export Diagnostic Report¦診断レポートの出力
遇到什麼問題？（可以複選）¦What went wrong? (Choose all that apply)¦どのような問題ですか？（複数選択可）
生成的角色沒有出現¦The spawned character does not appear¦召喚キャラが表示されない
貼圖錯亂、全白或全黑¦Textures are broken, all white or all black¦テクスチャの崩れ・真っ白・真っ黒
角色沒有動作¦The character does not move¦キャラが動かない
身體扭曲、拉扯或位置不對¦The body is twisted, stretched or misplaced¦体のねじれ・伸び・位置ずれ
遊戲閃退或卡住¦The game crashes or freezes¦ゲームが落ちる・固まる
匯入器出錯或閃退¦This tool shows an error or crashes¦このツールのエラー・強制終了
沒有聲音或聲音不對¦No sound or wrong sound¦音が出ない・おかしい
補充說明（哪個角色、做了什麼之後發生）¦Details (which character, what you did before it happened)¦詳細（どのキャラで、何をした後に起きたか）
用你習慣的語言寫就可以¦Write in any language you like¦日本語で書いて大丈夫です
報告會列出 Mods 資料夾裡的 Mod 名稱與本工具的設定。Windows 使用者名稱會自動遮蔽。回報時請再附上遊戲截圖。¦The report lists the names of the mods in your Mods folder and this tool's settings. Your Windows user name is masked automatically. Please also attach a screenshot from the game.¦レポートには Mods フォルダ内の Mod 名と本ツールの設定が含まれます。Windows のユーザー名は自動で伏せられます。報告時はゲームのスクリーンショットも添えてください。
選擇儲存位置…¦Choose Where to Save…¦保存先を選択…
已匯出診斷報告（已自動遮罩個人帳號）：{0}¦Diagnostic report exported (your account name is masked): {0}¦診断レポートを出力しました（アカウント名は伏せ字）：{0}
匯出診斷報告失敗：{0}¦Could not export the diagnostic report: {0}¦診断レポートの出力に失敗：{0}
手動貼上《鳴潮》Pak AES 金鑰¦Paste Pak AES Keys¦Pak AES キーを貼り付け
支援貼上：完整¦Accepts: a complete¦貼り付け可能：
、單行 64 碼¦, a single 64-digit¦、1 行 64 桁の
主金鑰，或¦main key, or¦メインキー、または
32碼GUID=0x64碼金鑰¦32-digit GUID=0x 64-digit key¦32桁GUID=0x64桁キー
（可多行）。¦(several lines allowed).¦（複数行可）。
範例：\n0xAABBCC...\n或\n00112233445566778899AABBCCDDEEFF=0x012345...¦Example:\n0xAABBCC...\nor\n00112233445566778899AABBCCDDEEFF=0x012345...¦例：\n0xAABBCC...\nまたは\n00112233445566778899AABBCCDDEEFF=0x012345...
匯入並套用¦Import and Apply¦読み込んで適用
已匯入 {0} 筆金鑰（目前共 {1} 組動態金鑰）¦{0} keys imported ({1} dynamic keys in total)¦キーを {0} 件読み込みました（動的キー 計 {1} 組）
無小鍵盤模式已切換（按 F10 生效）：{0}¦No-numpad mode (press F10 in game to apply): {0}¦テンキーなしモード（F10 で反映）：{0}
開啟¦on¦オン
已即時寫入表情／互動設定（遊戲內按 F10 立即生效）¦Expression / interaction settings written (press F10 in game)¦表情／連動設定を書き込みました（ゲーム内で F10 を押すと反映）
已觸發高潮／音效測試（遊戲內液體效果測試：Ctrl+Alt+L）¦Climax / sound test triggered (in-game liquid test: Ctrl+Alt+L)¦絶頂／効果音テストを実行しました（ゲーム内の液体テスト：Ctrl+Alt+L）
已透過 XXMI 啟動鳴潮¦Game started through XXMI¦XXMI 経由で鳴潮を起動しました
已綁定舞蹈 BGM：{0}¦Music bound: {0}¦BGM を設定しました：{0}
請輸入配對舞台名稱：¦Name for this pair stage:¦ペアステージの名前：
站位已更新，到遊戲按 F10 就會生效。¦Position updated. Press F10 in game to see it.¦位置を更新しました。ゲームで F10 を押すと反映されます。
這次只更新了站位。你換過的角色或動作還沒進遊戲，請按「套用舞台到遊戲」。¦Only the position was updated. The character or motion you changed is not in the game yet. Click "Apply Stage to Game".¦更新したのは位置だけです。変更したキャラやモーションはまだゲームに入っていません。「ゲームへ適用」を押してください。
套用完成：{0} 幀 @ {1} fps → {2}¦Applied: {0} frames @ {1} fps → {2}¦適用完了：{0} フレーム @ {1} fps → {2}
英文代號（小寫）：¦Id (lowercase letters):¦ID（英小文字）：
調整部位分類與隱藏¦Adjust and Hide Model Parts¦モデル部位の分類と非表示
儲存¦Save¦保存
新的動作名稱：¦New motion name:¦新しいモーション名：
確定要刪除這支動作？¦Delete this motion?¦このモーションを削除しますか？
已從遊戲移除該角色模組¦The character's mod was removed from the game¦キャラの Mod をゲームから削除しました
選擇 WWMI\Mods 資料夾¦Choose the WWMI\Mods folder¦WWMI\Mods フォルダを選択
選擇 Wuthering Waves Game 資料夾¦Choose the Wuthering Waves Game folder¦Wuthering Waves Game フォルダを選択
選擇 FModel Exports 資料夾¦Choose the FModel Exports folder¦FModel Exports フォルダを選択
設定已儲存。¦Settings saved.¦設定を保存しました。
已從遠端同步 wuwa_keys.json（共 {0} 組動態金鑰）¦wuwa_keys.json synced ({0} dynamic keys)¦wuwa_keys.json を同期しました（動的キー {0} 組）
匯入金鑰失敗：{0}¦Could not import the keys: {0}¦キーの読込に失敗：{0}
已清空 wai.log 診斷紀錄¦wai.log cleared¦wai.log を消去しました
已自動寫入站位／表情，按 F10 立即生效¦Position / expression written, press F10 to apply¦位置／表情を書き込みました。F10 で反映
還沒有可以生成的角色。請先按下方「從遊戲直讀角色」，勾選角色後按「匯入勾選角色」，完成後就會出現在這個選單。¦There is no character to spawn yet. Press "Import from Game" below, tick the characters you want and press "Import Selected". They will then appear in this list.¦召喚できるキャラがまだいません。下の「ゲームから読込」を押し、キャラにチェックを入れて「選択したキャラを読込」を押すと、このリストに表示されます。
還沒有可以生成的角色。請先按「從遊戲直讀角色」匯入角色，再選擇並套用。¦There is no character to spawn yet. Import one with "Import from Game" first, then choose it and apply.¦召喚できるキャラがまだいません。先に「ゲームから読込」で読み込み、選択してから適用してください。
還沒選擇要生成的角色。請在「生成角色」選單選一位，再按套用。¦No character to spawn is chosen. Pick one in the "Character" list, then apply again.¦召喚するキャラが未選択です。「キャラ」のリストから選び、もう一度適用してください。
接下來在遊戲中：1. 讓「{0}」上場　2. 按 F10 重新載入¦Next, in the game: 1. Switch to {0}  2. Press F10 to reload¦次にゲーム内で：1.「{0}」を出場させる　2. F10 で再読込
接下來在遊戲中：1. 讓「{0}」上場　2. 按 F10 重新載入　3. 沒看到生成角色時按 Alt+Insert¦Next, in the game: 1. Switch to {0}  2. Press F10 to reload  3. If the spawned character does not show, press Alt+Insert¦次にゲーム内で：1.「{0}」を出場させる　2. F10 で再読込　3. 召喚キャラが見えない場合は Alt+Insert を押す
請先勾選要匯入的角色。¦Tick the characters you want to import first.¦読み込むキャラにチェックを入れてください。
正在匯入角色¦Importing Characters¦キャラを読込中
正在讀取遊戲檔案…¦Reading the game files…¦ゲームファイルを読込中…
關閉這個視窗不會中斷匯入。¦Closing this window does not stop the import.¦このウィンドウを閉じても読込は続きます。
正在讀取遊戲角色¦Reading Characters from the Game¦ゲームのキャラを検索中
已等待 {0} 秒¦{0} s elapsed¦{0} 秒経過
「{0}」有 {1} 個部位缺少貼圖，在遊戲裡可能會顯示成白色：{2}¦{0}: {1} parts have no texture and may look white in the game: {2}¦「{0}」の {1} 箇所にテクスチャがなく、ゲーム内で白く見える場合があります：{2}
請確認外觀 Mod 內含這些部位的貼圖。目前只支援 .dds 格式。¦Check that the appearance mod contains textures for these parts. Only .dds files are supported.¦外見 Mod にこれらの部位のテクスチャが含まれているか確認してください。対応形式は .dds のみです。
請確認 .glb 旁邊有從 FModel 一起匯出的 .png 貼圖與 .json 材質檔。¦Check that the .png textures and .json materials exported by FModel are next to the .glb file.¦FModel で一緒に書き出した .png テクスチャと .json マテリアルが .glb と同じ場所にあるか確認してください。
匯入角色失敗：{0}¦Importing the character failed: {0}¦キャラの読込に失敗：{0}
操作失敗：{0}¦That did not work: {0}¦処理に失敗しました：{0}
主控外觀…¦Host Appearance…¦操作キャラ外見…
服裝部件開關：¦Outfit / part toggles:¦衣装・パーツ切替：
請先選擇 WWMI Mod 壓縮檔或資料夾。¦Please choose a WWMI mod archive or folder first.¦先に WWMI Mod の圧縮ファイルまたはフォルダを選択してください。
正在轉換外部 WWMI Mod…¦Converting the WWMI mod…¦WWMI Mod を変換中…
WAI 遊戲懸浮面板¦WAI Overlay¦WAI ゲーム内パネル
鳴潮動畫匯入器 {0}¦Waves Animation Importer {0}¦鳴潮アニメーションインポーター {0}
`);

// Titles and filters of the native file dialogs (src/gui.rs, pick_file). They are sent along
// with the request, so the Rust side needs no tables of its own.
const DIALOG_TABLE = String.raw`
選擇動作檔案 (VMD / FBX / GLB / GLTF)¦Choose a Motion File (VMD / FBX / GLB / GLTF)¦モーションファイルを選択 (VMD / FBX / GLB / GLTF)
動作檔案 (*.vmd;*.fbx;*.glb;*.gltf)¦Motion files (*.vmd;*.fbx;*.glb;*.gltf)¦モーションファイル (*.vmd;*.fbx;*.glb;*.gltf)
VMD 動作 (*.vmd)¦VMD motion (*.vmd)¦VMD モーション (*.vmd)
FBX 動作 (*.fbx)¦FBX motion (*.fbx)¦FBX モーション (*.fbx)
glTF / GLB 動作 (*.glb;*.gltf)¦glTF / GLB motion (*.glb;*.gltf)¦glTF / GLB モーション (*.glb;*.gltf)
所有檔案 (*.*)¦All files (*.*)¦すべてのファイル (*.*)
選擇搭配的音樂檔案¦Choose a Music File¦音楽ファイルを選択
音訊檔案 (*.mp3;*.wav;*.m4a;*.flac;*.ogg)¦Audio files (*.mp3;*.wav;*.m4a;*.flac;*.ogg)¦音声ファイル (*.mp3;*.wav;*.m4a;*.flac;*.ogg)
選擇外部 WWMI Mod 壓縮包 (.zip / .rar / .7z)¦Choose a WWMI Mod Archive (.zip / .rar / .7z)¦WWMI Mod のアーカイブを選択 (.zip / .rar / .7z)
壓縮包 (*.zip;*.rar;*.7z)¦Archives (*.zip;*.rar;*.7z)¦アーカイブ (*.zip;*.rar;*.7z)
選擇 FModel 匯出的角色模型 (.glb / .gltf)¦Choose a Character Model Exported from FModel (.glb / .gltf)¦FModel で出力したキャラモデルを選択 (.glb / .gltf)
匯入雙人配對包 (.zip)¦Import Pair Stages (.zip)¦ペアステージを読込 (.zip)
配對壓縮包 (*.zip)¦Pair stage archive (*.zip)¦ペアステージのアーカイブ (*.zip)
匯出雙人配對包 (.zip)¦Export Pair Stages (.zip)¦ペアステージを出力 (.zip)
匯出角色動作 JSON¦Export Motion as JSON¦モーションを JSON で出力
JSON 動作 (*.json)¦JSON motion (*.json)¦JSON モーション (*.json)
選擇鳴潮 Pak 解密金鑰檔 (.json / .txt)¦Choose a Pak Key File (.json / .txt)¦Pak 復号キーファイルを選択 (.json / .txt)
金鑰檔案 (*.json;*.txt)¦Key files (*.json;*.txt)¦キーファイル (*.json;*.txt)
JSON 檔案 (*.json)¦JSON files (*.json)¦JSON ファイル (*.json)
文字檔案 (*.txt)¦Text files (*.txt)¦テキストファイル (*.txt)
匯出 WAI 錯誤診斷報告 (.log)¦Export Diagnostic Report (.log)¦診断レポートを出力 (.log)
診斷日誌 (*.log)¦Diagnostic log (*.log)¦診断ログ (*.log)
選擇檔案¦Choose a File¦ファイルを選択
`;
I18N_TABLES.push(DIALOG_TABLE);
const DIALOG_STRINGS = DIALOG_TABLE.split('\n').filter(Boolean).map(l => l.split('\u00a6')[0]);

// ---------- Simplified Chinese ----------
// Terms that differ beyond the characters themselves are replaced first, then characters.
const CN_TERMS = [
  ['表情預設', '表情预设'], ['配對預設', '配对预设'], ['資料夾', '文件夹'], ['檔案', '文件'], ['檔名', '文件名'], ['動作檔', '动作文件'], ['金鑰檔', '密钥文件'], ['設定檔', '配置文件'],
  ['壓縮檔', '压缩包'], ['檔頭', '文件头'], ['字元', '字符'], ['匯入', '导入'], ['匯出', '导出'], ['匯出', '导出'], ['金鑰', '密钥'],
  ['預設', '默认'], ['滑桿', '滑块'], ['小鍵盤', '小键盘'], ['快捷鍵', '快捷键'], ['記憶體', '内存'], ['緩衝區', '缓冲区'], ['緩衝', '缓冲'],
  ['程式', '程序'], ['設定', '设置'], ['執行檔', '可执行文件'], ['自訂', '自定义'], ['瀏海', '刘海'], ['目前', '当前'], ['透過', '通过'], ['軟體', '软件'], ['網路', '网络'], ['伺服器', '服务器'], ['連線', '连接'], ['螢幕', '屏幕'], ['介面', '界面'], ['視窗', '窗口'],
  ['儲存', '保存'], ['載入', '加载'], ['重新命名', '重命名'], ['另存', '另存为'], ['貼上', '粘贴'], ['瀏覽', '浏览'], ['搜尋', '搜索'],
  ['列表', '列表'], ['啟用', '启用'], ['套用', '应用'], ['偵測', '检测'], ['支援', '支持'], ['資訊', '信息'], ['紀錄', '记录'], ['最佳化', '优化'],
  ['系統管理員', '管理员'], ['圖示', '图标'], ['影格', '帧'], ['代號', '代号'], ['貼圖', '贴图'], ['骨架', '骨架'], ['內插', '插值'],
  ['音效', '音效'], ['筆電', '笔记本电脑'], ['登錄', '注册'], ['註冊', '注册'], ['通道', '通道'], ['資料', '数据'], ['發布', '发布'], ['回傳', '返回'],
  ['智慧', '智能'], ['相容', '兼容'], ['權限', '权限'], ['模組', '模组'], ['循環', '循环'], ['摺疊', '折叠'], ['位址', '地址'], ['裡', '里']
];
const CN_FROM = '並亞來係個側偵備傳僅儲內冊刪動勢匯區參員啟單嘗圍圖執報場塊壓夾奧嬌實寧寫專尋對屬帳幀庫張強彌徑從復悅愛態慍憤憶應懸戲捨掃掛換摟擁擇擊擴擷擺攜攬敗數斷時暫會桿條棄構樂標機檔檢檻欄權歸氣決沒淪淵測湊準溫滾瀏為無熾燈牽狀獨現環產畫當疊發盤確碼稱積筆節範篩紀約納紗組結絕給統綁經綠維網緒線緩縮繪羅義聲腳膠臉與舊華萊著蓋蘆蘭號螢衝裝裡製襬見視覽觀觸訂計訊記訝設許診註評試該誌認誤說調請諾證議讀變讓貝貼資質贊軌軟軸載輕輪輸轉這連進遊過遠選還邊鈕錄錯鍵鎖鏡鑒鑰長門閉開間關陽階隨隱雙雜離電靈頁頂順須預頭類顯駐驅驗驚體髮鬆鳴點';
const CN_TO = '并亚来系个侧侦备传仅储内册删动势汇区参员启单尝围图执报场块压夹奥娇实宁写专寻对属帐帧库张强弥径从复悦爱态愠愤忆应悬戏舍扫挂换搂拥择击扩撷摆携揽败数断时暂会杆条弃构乐标机档检槛栏权归气决没沦渊测凑准温滚浏为无炽灯牵状独现环产画当叠发盘确码称积笔节范筛纪约纳纱组结绝给统绑经绿维网绪线缓缩绘罗义声脚胶脸与旧华莱着盖芦兰号萤冲装里制摆见视览观触订计讯记讶设许诊注评试该志认误说调请诺证议读变让贝贴资质赞轨软轴载轻轮输转这连进游过远选还边钮录错键锁镜鉴钥长门闭开间关阳阶随隐双杂离电灵页顶顺须预头类显驻驱验惊体发松鸣点';
const CN_CHARS = Object.fromEntries([...CN_FROM].map((c, i) => [c, CN_TO[i]]));
function toSimplified(s) {
  let out = s;
  for (const [a, b] of CN_TERMS) if (out.includes(a)) out = out.split(a).join(b);
  return out.replace(/[\u3400-\u9fff]/g, ch => CN_CHARS[ch] || ch);
}

// ---------- Lookup ----------
const UI_LANGS = ['zh-TW', 'zh-CN', 'en', 'ja'];
const HAS_CJK = /[\u3400-\u9fff]/;
// Chinese UI text can also consist only of full-width punctuation, e.g. "）。"
const NEEDS_TR = /[\u3000-\u303f\u3400-\u9fff\uff00-\uffef]/;
let UI_LANG = 'zh-TW';
let TR_EXACT = new Map();
let TR_PATTERNS = [];
let TR_CACHE = new Map();

function loadLanguage(lang) {
  UI_LANG = UI_LANGS.includes(lang) ? lang : detectLanguage();
  TR_EXACT = new Map(); TR_PATTERNS = []; TR_CACHE = new Map();
  document.documentElement.lang = UI_LANG;
  if (UI_LANG === 'zh-TW') return;
  const unescape = (t) => t.replace(/\\n/g, '\n');
  for (const line of I18N_TABLES.join('\n').split('\n')) {
    const row = line.split('\u00a6');
    if (row.length !== 3) continue;
    const src = row[0];
    const dst = UI_LANG === 'en' ? row[1] : UI_LANG === 'ja' ? row[2] : toSimplified(src);
    if (/\{\d\}/.test(src)) {
      const order = [];
      const re = unescape(src).split(/(\{\d\})/).map(part => {
        const m = /^\{(\d)\}$/.exec(part);
        if (!m) return part.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        order.push(Number(m[1]));
        return '([^\\n]*?)';
      }).join('');
      TR_PATTERNS.push({ re: new RegExp('^' + re + '$'), order, dst: unescape(dst), weight: src.replace(/\{\d\}/g, '').length });
    } else {
      TR_EXACT.set(unescape(src), unescape(dst));
    }
  }
  // The most specific pattern wins.
  TR_PATTERNS.sort((a, b) => b.weight - a.weight);
}

function detectLanguage() {
  const nav = (navigator.language || '').toLowerCase();
  if (nav.startsWith('ja')) return 'ja';
  if (/^zh-(tw|hk|mo|hant)/.test(nav)) return 'zh-TW';
  if (nav.startsWith('zh')) return 'zh-CN';
  return 'en';
}

// Returns the translation, or null when nothing in the tables applies.
function lookup(core, depth) {
  const hit = TR_EXACT.get(core);
  if (hit !== undefined) return hit;
  // Leading icon / ordinal such as "🎭  …", "① …" or "＋ …".
  const deco = /^([^\p{L}\p{N}\p{P}]+|[\u2460-\u2473]\s*|[✔✕⚡＋]\s*)([\s\S]+)$/u.exec(core);
  if (deco) {
    const rest = translate(deco[2], depth + 1);
    if (rest !== deco[2]) return deco[1] + rest;
  }
  for (const p of TR_PATTERNS) {
    const m = p.re.exec(core);
    if (!m) continue;
    const args = [];
    p.order.forEach((n, i) => { args[n] = depth < 4 ? translate(m[i + 1], depth + 1) : m[i + 1]; });
    const out = p.dst.replace(/\{(\d)\}/g, (_, n) => args[n] ?? '');
    // "{0} ({1})" and the like fit almost anything; they only count if a part was translated.
    if (out !== core) return out;
  }
  return null;
}

function translate(text, depth) {
  if (!NEEDS_TR.test(text)) return text;
  const [, lead, core, tail] = /^(\s*)([\s\S]*?)(\s*)$/.exec(text);
  // "#1 A (…)、#2 B (…)": a list of slots, never one long name.
  const isSlotList = core.startsWith('#') && core.includes('、#');
  let out = isSlotList ? null : lookup(core, depth);
  if (out === null && depth < 4) {
    // Multi-line text, lists, and error chains ("context: cause") are translated piecewise.
    for (const [sep, join] of [['\n', '\n'], ['、', UI_LANG === 'en' ? ', ' : '、'], [': ', ': ']]) {
      if (!core.includes(sep)) continue;
      const parts = core.split(sep);
      const tr = parts.map(x => translate(x, depth + 1));
      if (tr.some((x, i) => x !== parts[i])) { out = tr.join(join); break; }
    }
  }
  return out === null ? text : lead + out + tail;
}

function tr(text) {
  const s = String(text ?? '');
  if (UI_LANG === 'zh-TW' || !NEEDS_TR.test(s)) return s;
  let out = TR_CACHE.get(s);
  if (out === undefined) {
    out = translate(s, 0);
    if (TR_CACHE.size > 4000) TR_CACHE.clear();
    TR_CACHE.set(s, out);
  }
  return out;
}

// ---------- Screen ----------
// Each translated node remembers its Chinese source, so languages can be switched freely.
const TR_NODES = new WeakMap();
const TR_ATTRS = ['title', 'placeholder', 'label'];

function trSlot(owner, key, current, write) {
  let slots = TR_NODES.get(owner);
  const prev = slots?.[key];
  const src = prev && prev.out === current ? prev.src : current;
  if (!prev && !NEEDS_TR.test(src)) return;
  const out = tr(src);
  if (!slots) { slots = {}; TR_NODES.set(owner, slots); }
  slots[key] = { src, out };
  if (out !== current) write(out);
}

function trNode(node) {
  if (node.nodeType === Node.TEXT_NODE) {
    const tag = node.parentNode?.nodeName;
    if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'TEXTAREA') return;
    trSlot(node, 'text', node.data, v => { node.data = v; });
    return;
  }
  // File and folder names have to stay exactly as they are on disk.
  if (node.nodeType !== Node.ELEMENT_NODE || node.getAttribute('translate') === 'no') return;
  for (const a of TR_ATTRS) {
    if (node.hasAttribute(a)) trSlot(node, a, node.getAttribute(a), v => node.setAttribute(a, v));
  }
  for (const child of node.childNodes) trNode(child);
}

let TR_OBSERVER = null;
function setUiLanguage(lang) {
  loadLanguage(lang);
  trNode(document.body);
  const title = document.querySelector('title')?.firstChild;
  if (title) trSlot(title, 'text', title.data, v => { title.data = v; });
  const log = document.getElementById('logText');
  // Only the greeting is re-translated; later lines stay as they were logged.
  if (log && (!log.dataset.lines)) trSlot(log, 'value', log.value, v => { log.value = v; });
  if (!TR_OBSERVER) {
    TR_OBSERVER = new MutationObserver(records => {
      for (const r of records) {
        if (r.type === 'childList') r.addedNodes.forEach(trNode);
        else if (r.type === 'characterData') trNode(r.target);
        else if (r.target.hasAttribute(r.attributeName)) {
          const a = r.attributeName;
          trSlot(r.target, a, r.target.getAttribute(a), v => r.target.setAttribute(a, v));
        }
      }
    });
    TR_OBSERVER.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: TR_ATTRS });
  }
}

for (const fn of ['alert', 'confirm', 'prompt']) {
  const native = window[fn].bind(window);
  window[fn] = (msg, ...rest) => {
    // A dialog can end up behind the game, so the log has to show that one was open.
    fetch('/api/client-log', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ level: 'info', message: `[${fn}] ${msg}` }) }).catch(() => {});
    return native(tr(msg), ...rest);
  };
}

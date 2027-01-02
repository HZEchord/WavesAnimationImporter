// Character names, model parts and messages produced by the Rust side.
// Same row format as i18n.js:  Traditional Chinese ¦ English ¦ Japanese

I18N_TABLES.push(String.raw`
漂泊者（男）¦Rover (Male)¦漂泊者（男）
漂泊者（男・外觀 2）¦Rover (Male, Outfit 2)¦漂泊者（男・衣装 2）
於匯入時定裝烘焙（標有 [按鍵] 者對應原版說明圖；目前舞台與多人模式暫不支援遊戲內按鍵即時換裝）。¦Baked at import time (items with [Key] match the mod's hotkey chart; live in-game outfit hotkeys are not yet supported in stage / multi-character mode).¦インポート時に衣装を確定してベイクします（[キー] 表示は元 Mod の案内図に対応。ステージ・複数人モードでのゲーム内リアルタイム着替えキーは現在非対応です）。
原版按鍵：{0}¦Mod hotkey: {0}¦元 Mod キー：{0}
一鍵設為全裸¦Apply Nude Preset¦ワンクリック全裸設定
還原預設開關¦Reset Toggles¦初期設定に戻す
調整服裝開關…¦Adjust Outfit Toggles…¦衣装切替を調整…
調整服裝開關¦Adjust Outfit Toggles¦衣装切替を調整
調整服裝開關：{0}¦Adjust outfit toggles: {0}¦衣装切替を調整：{0}
套用開關¦Apply Toggles¦切替を適用
讀取服裝開關¦Reading outfit toggles¦衣装切替を読み込み中
正在讀取這位外觀的服裝開關…¦Reading this appearance's outfit toggles…¦この外見の衣装切替を読み込んでいます…
套用服裝開關¦Applying outfit toggles¦衣装切替を適用中
正在重新轉換外觀…¦Reconverting the appearance…¦外見を再変換しています…
請先選擇一位已匯入的外觀角色。¦Select an imported appearance character first.¦先にインポート済みの外見キャラを選んでください。
會依原本匯入的外觀 Mod 重新烘焙這位角色。若她已在目前舞台上，套用後會一併更新舞台。¦This rebakes the character from the original appearance mod. If she is already on the stage, the stage is updated too.¦元の外見 Mod からこのキャラを再ベイクします。すでにステージにいる場合は、ステージも更新されます。
這個外觀沒有可調整的服裝開關。¦This appearance has no outfit toggles to adjust.¦この外見には調整できる衣装切替がありません。
已套用「{0}」的服裝開關¦Applied outfit toggles for "{0}"¦「{0}」の衣装切替を適用しました
匯入社群 WWMI 外觀 Mod 時會自動修復跳級腰椎／大腿扭轉與膝蓋摺疊權重，並提供「一鍵設為全裸」與記憶自動套用選項。匯入後可再按「調整服裝開關」更換部件，不必重新挑選壓縮檔。¦Importing a community WWMI appearance automatically repairs skipped lumbar / thigh twist and knee fold weights, and offers "Apply Nude Preset" plus a remembered auto-apply option. After import, use "Adjust Outfit Toggles" to change parts without picking the archive again.¦コミュニティの WWMI 外見 Mod をインポートすると、飛んだ腰椎／腿のねじれと膝の折れウェイトを自動修正し、「ワンクリック全裸設定」と記憶した自動適用も使えます。インポート後は「衣装切替を調整」でパーツを変えられ、圧縮ファイルを選び直す必要はありません。
匯入時依目前開關烘焙（標有 [按鍵] 者對應原版說明圖）。匯入後仍可再調整服裝開關；目前舞台與多人模式暫不支援遊戲內按鍵即時換裝。¦Baked with the current toggles at import (items marked [Key] match the original chart). Outfit toggles can still be changed after import; stage and multi-character mode do not support live in-game outfit hotkeys.¦インポート時に現在の切替でベイクします（[キー] 表示は元の案内図に対応）。インポート後も衣装切替を変更できます。ステージと複数人モードではゲーム内の着替えキーによるリアルタイム切替は未対応です。
這位角色不是從 WWMI 外觀 Mod 匯入的。¦This character was not imported from a WWMI appearance mod.¦このキャラは WWMI 外見 Mod からインポートされていません。
這位外觀角色沒有保存匯入來源，無法直接調整服裝開關。請重新匯入一次該 Mod。¦This appearance has no saved import source, so outfit toggles cannot be adjusted directly. Import the mod again.¦この外見にはインポート元が保存されていないため、衣装切替を直接調整できません。その Mod をもう一度インポートしてください。
找不到原本的外觀 Mod 檔案：{0}\n請把壓縮檔或資料夾放回原處，或重新匯入一次。¦The original appearance mod file was not found: {0}\nPut the archive or folder back, or import it again.¦元の外見 Mod ファイルが見つかりません：{0}\n圧縮ファイルかフォルダを元の場所へ戻すか、もう一度インポートしてください。
正在依新的服裝開關重新轉換「{0}」…¦Reconverting "{0}" with the new outfit toggles…¦新しい衣装切替で「{0}」を再変換しています…
正在套用服裝開關並重新轉換外觀…¦Applying outfit toggles and reconverting the appearance…¦衣装切替を適用し、外見を再変換しています…
服裝開關已套用：{0} ({1})¦Outfit toggles applied: {0} ({1})¦衣装切替を適用しました：{0} ({1})
來源：{0}¦Source: {0}¦ソース：{0}
匯入時自動套用全裸組合¦Auto-apply nude preset on import¦インポート時に自動で全裸組み合わせを適用
漂泊者（女）¦Rover (Female)¦漂泊者（女）
漂泊者（男・生成用）¦Rover (Male, spawnable)¦漂泊者（男・召喚用）
秧秧¦Yangyang¦秧秧
秧秧（生成用）¦Yangyang (spawnable)¦秧秧（召喚用）
秧秧（無帽）¦Yangyang (no hat)¦秧秧（帽子なし）
守岸人¦Shorekeeper¦ショアキーパー
長離¦Changli¦長離
椿¦Camellya¦ツバキ
卡提希婭¦Cartethyia¦カルテジア
芙露德莉斯¦Fleurdelys¦フルールドリス
莉莉¦Lily¦リリー
今汐¦Jinhsi¦今汐
愛彌斯¦Aemeath¦エイメス
愛彌斯（機兵）¦Aemeath (mech)¦エイメス（機兵）
弗洛洛¦Phrolova¦フローヴァ
鑒心¦Jianxin¦鑑心
琳奈¦Lynae¦リンネー
露帕¦Lupa¦ルパ
千咲¦Chisa¦千咲
夏空¦Ciaccona¦シャコンヌ
尤諾¦Iuno¦ユーノ
卜靈¦Buling¦卜霊
燈燈¦Lumi¦灯灯
菲比¦Phoebe¦フィービー
吟霖¦Yinlin¦吟霖
折枝¦Zhezhi¦折枝
安可¦Encore¦アンコ
維里奈¦Verina¦ヴェリーナ
白芷¦Baizhi¦白芷
熾霞¦Chixia¦熾霞
散華¦Sanhua¦散華
桃祈¦Taoqi¦桃祈
丹瑾¦Danjin¦丹瑾
緋雪¦Hiyuki¦緋雪
達妮婭¦Denia¦ダーニャ
蕾貝卡¦Rebecca¦レベッカ
露西¦Lucy¦ルーシー
安娜¦Anna¦アンナ
穗穗¦Suisui¦穂穂
洛瑟菈¦Lucilla¦ルシラー
清宵¦Qingxiao¦清宵
景燃¦Jingran¦景燃
陸·赫斯¦Luuk Herssen¦リューク・ヘルセン
露希爾¦Lucielle¦ルシェル
秧秧·玄翎¦Yangyang: Xuanling¦秧秧・玄翎
心¦Hsin¦心
鎖暝¦Suoming¦鎖暝
漂泊者·湮滅¦Rover: Havoc¦漂泊者・消滅
漂泊者·氣動¦Rover: Aero¦漂泊者・気動
漂泊者·導電¦Rover: Electro¦漂泊者・電導
珂萊塔¦Carlotta¦カルロッタ
布蘭特¦Brant¦ブラント
洛可可¦Roccia¦ロココ
贊妮¦Zani¦ザンニー
坎特蕾拉¦Cantarella¦カンタレラ
奧古斯塔¦Augusta¦オーガスタ
嘉貝莉娜¦Galbrena¦ガルブレーナ
莫寧¦Mornye¦モーニエ
西格莉卡¦Sigrika¦シグリカ
釉瑚¦Youhu¦釉瑚
忌炎¦Jiyan¦忌炎
相里要¦Xiangli Yao¦相里要
仇遠¦Qiuyuan¦仇遠
卡卡羅¦Calcharo¦カカロ
莫特斐¦Mortefi¦モルトフィー
秋水¦Aalto¦アールト
淵武¦Yuanwu¦淵武
凌陽¦Lingyang¦凌陽
葫蘆¦Gourd¦瓢箪
{0}（外觀 {1}）¦{0} (outfit {1})¦{0}（外見 {1}）
{0} [外觀: {1}]¦{0} [outfit: {1}]¦{0} [外見: {1}]
{0}（自訂場上宿主）¦{0} (custom in-game host)¦{0}（カスタムホスト）
瀏海¦Bangs¦前髪
頭髮¦Hair¦髪
臉¦Face¦顔
眼睛¦Eyes¦目
上身¦Upper body¦上半身
下身¦Lower body¦下半身
衣物／配件¦Clothes / accessories¦衣装／小物
半透明（薄紗、羽毛）¦Translucent (gauze, feathers)¦半透明（薄布・羽）
星徽（不畫）¦Emblem (not drawn)¦紋章（描画しない）
隱藏（不畫）¦Hidden (not drawn)¦非表示（描画しない）
{0} ({1})¦{0} ({1})¦{0} ({1})
口型 {0}¦Mouth {0}¦口の形 {0}
嘴角微笑¦Smile¦口角の笑み
開朗大笑¦Laugh¦大笑い
閉眼 / 待機眨眼¦Eyes closed / blink¦閉じ目 / まばたき
眯眼笑眼¦Smiling eyes¦笑い目
溫和喜悅眉¦Happy brows¦喜びの眉
柔弱哀怨眉¦Sad brows¦悲しみの眉
慍怒傲嬌眉¦Angry brows¦怒りの眉
眼神向左凝視¦Look left¦左を見る
眼神向右凝視¦Look right¦右を見る
微笑¦Smile¦笑顔
害羞¦Shy¦照れ
生氣¦Angry¦怒り
傲嬌¦Tsundere¦ツンデレ
驚訝¦Surprised¦驚き
羞憤忍耐¦Reluctant¦恥じらい我慢
嬌羞愉悅¦Bliss¦嬌羞・歓喜
迷離沉淪¦Dazed¦恍惚・没入
內建互動：正面雙手摟腰¦Built-in: arms around the waist (front)¦内蔵：正面から腰を抱く
內建互動：背面雙手摟腰¦Built-in: arms around the waist (behind)¦内蔵：背後から腰を抱く
內建互動：雙手摸頭¦Built-in: pat the head with both hands¦内蔵：両手で頭をなでる
內建互動：並肩單手攬腰¦Built-in: side by side, arm around the waist¦内蔵：並んで片手で腰を抱く
內建互動：並肩十指牽手¦Built-in: side by side, holding hands¦内蔵：並んで恋人つなぎ
內建互動：面對面雙手牽手¦Built-in: face to face, holding both hands¦内蔵：向かい合って両手をつなぐ
內建互動：單手溫柔捧臉¦Built-in: hand on the cheek¦内蔵：片手で頬に触れる
內建互動：雙人舞扶腰牽手¦Built-in: ballroom hold¦内蔵：ダンスのホールド
內建互動：單手壁咚凝視¦Built-in: wall lean¦内蔵：壁ドン
自然呼吸待機¦Breathing idle¦自然呼吸の待機
內建¦Built-in¦内蔵
內建放鬆呼吸站姿¦Built-in relaxed breathing stance¦内蔵のリラックス立ちポーズ
API 只接受 POST¦The API only accepts POST¦API は POST のみ受け付けます
無法開啟目標：{0}¦Could not open: {0}¦開けませんでした：{0}
自動轉換動作：{0} → {1}…¦Converting motion: {0} → {1}…¦モーションを変換中：{0} → {1}…
找不到或無法匯入動作：{0}¦Motion not found or could not be imported: {0}¦モーションが見つからないか読み込めません：{0}
尚未設定 WWMI\Mods 資料夾。¦The WWMI\Mods folder is not set.¦WWMI\Mods フォルダが未設定です。
準備安裝 XXMI 到 {0}…¦Installing XXMI to {0}…¦XXMI を {0} にインストール中…
XXMI 已就緒：{0}¦XXMI is ready: {0}¦XXMI の準備ができました：{0}
所選資料夾內找不到 XXMI Launcher.exe、WWMI (d3dx.ini) 或 Mods 資料夾。您也可以直接選擇「WWMI」或「WWMI\Mods」資料夾。¦The chosen folder has no XXMI Launcher.exe, WWMI (d3dx.ini) or Mods folder. You can also choose the "WWMI" or "WWMI\Mods" folder directly.¦選択したフォルダに XXMI Launcher.exe、WWMI (d3dx.ini)、Mods が見つかりません。「WWMI」または「WWMI\Mods」フォルダを直接選択することもできます。
正在同步遠端 AES wuwa_keys.json…¦Syncing wuwa_keys.json…¦wuwa_keys.json を同期中…
AES 金鑰同步完成（共 {0} 組動態金鑰）¦AES keys synced ({0} dynamic keys)¦AES キーを同期しました（動的キー {0} 組）
無法讀取金鑰檔：{0}¦Could not read the key file: {0}¦キーファイルを読めません：{0}
已匯入 {0} 筆 Pak AES 金鑰（目前共 {1} 組動態金鑰）¦{0} Pak AES keys imported ({1} dynamic keys in total)¦Pak AES キーを {0} 件読み込みました（動的キー 計 {1} 組）
已匯出診斷報告（已隱去個人帳號路徑）：{0}¦Diagnostic report exported (account path masked): {0}¦診断レポートを出力しました（アカウントのパスは伏せ字）：{0}
已清空舊的 wai.log 診斷紀錄¦Old wai.log entries cleared¦古い wai.log を消去しました
正在套用舞台配置並烘焙動態緩衝…¦Applying the stage and baking the motion buffers…¦ステージを適用し、モーションをベイク中…
已儲存配對舞台：{0}¦Pair stage saved: {0}¦ペアステージを保存しました：{0}
已載入配對舞台：{0}¦Pair stage loaded: {0}¦ペアステージを読み込みました：{0}
已匯出 {0} 組雙人配對至 {1}¦{0} pairs exported to {1}¦ペア {0} 組を {1} に出力しました
已匯入 {0} 組雙人配對（含 {1} 支動作）¦{0} pairs imported (with {1} motions)¦ペア {0} 組を読み込みました（モーション {1} 件）
正在匯入動作：{0}…¦Importing motion: {0}…¦モーションを読込中：{0}…
成功匯入 {0} 支角色動作¦{0} motions imported¦モーションを {0} 件読み込みました
掃描完成，找到 {0} 位遊戲 Pak 角色¦Scan finished: {0} characters found in the game files¦スキャン完了：{0} 人のキャラが見つかりました
正在從遊戲 Pak 萃取 {0} 位角色…¦Extracting {0} characters from the game files…¦ゲームファイルから {0} 人のキャラを抽出中…
Pak 角色匯入完成：共 {0} 位¦Character import finished: {0}¦キャラの読込完了：{0} 人
正在轉換外部 WWMI Mod：{0}…¦Converting the WWMI mod: {0}…¦WWMI Mod を変換中：{0}…
Mod 匯入完成：{0} ({1})¦Mod imported: {0} ({1})¦Mod の読込完了：{0} ({1})
正在轉換 GLB 角色模型：{0}…¦Converting the GLB model: {0}…¦GLB モデルを変換中：{0}…
GLB 角色匯入完成：{0} ({1})¦GLB character imported: {0} ({1})¦GLB キャラの読込完了：{0} ({1})
已部署 {0} 幀 @ {1} fps → {2}¦Deployed {0} frames @ {1} fps → {2}¦{0} フレーム @ {1} fps を配置 → {2}
正在註冊自訂場上宿主：{0}…¦Registering the custom host: {0}…¦カスタムホストを登録中：{0}…
已從 WWMI Mod 註冊新場上宿主！¦New in-game host registered from the WWMI mod.¦WWMI Mod から新しいホストを登録しました。
只能開啟本工具的 GitHub 發布頁，已拒絕：{0}¦Only this tool's GitHub release page can be opened. Refused: {0}¦このツールの GitHub リリースページ以外は開けません：{0}
正在檢查 GitHub 最新發布版本…¦Checking GitHub for the latest release…¦GitHub で最新リリースを確認中…
找不到《鳴潮》遊戲資料夾，請先在系統設定指定遊戲位置¦The game folder was not found. Set it on the settings page first.¦鳴潮のフォルダが見つかりません。先に設定ページで指定してください。
找不到《鳴潮》遊戲資料夾¦The game folder was not found¦鳴潮のフォルダが見つかりません
不支援的部位分類：{0}¦Unsupported part type: {0}¦未対応の部位分類：{0}
找不到角色：{0}¦Character not found: {0}¦キャラが見つかりません：{0}
快捷槽位必須在 0..={0} 之間¦The slot must be between 0 and {0}¦スロットは 0～{0} の範囲で指定してください
同框／生成角色最多 {0} 位¦At most {0} characters can be spawned¦召喚できるキャラは最大 {0} 人です
找不到動作：{0}¦Motion not found: {0}¦モーションが見つかりません：{0}
片段至少要 {0} 秒¦A clip must be at least {0} seconds long¦クリップは {0} 秒以上必要です
{0} 條軌道¦{0} tracks¦{0} トラック
不支援的動作檔格式：{0}¦Unsupported motion file format: {0}¦未対応のモーション形式：{0}
動作檔內沒有可用軌道¦The motion file has no usable tracks¦モーションファイルに使えるトラックがありません
有動作的骨頭 {0} 根，對應 {1} 根骨頭，尺寸換算 ×{2}¦{0} animated bones, {1} mapped, scale ×{2}¦動くボーン {0} 本、対応 {1} 本、スケール ×{2}
跨角色通用動作（源自 {0}），有動作的骨頭 {1} 根，尺寸換算 ×{2}¦Shared motion (from {0}), {1} animated bones, scale ×{2}¦共用モーション（{0} より）、動くボーン {1} 本、スケール ×{2}
名稱不能是空的¦The name cannot be empty¦名前を入力してください
配對不能沒有名稱¦The pair needs a name¦ペアに名前が必要です
找不到配對預設：{0}¦Pair stage not found: {0}¦ペアが見つかりません：{0}
目前沒有可匯出的雙人配對舞台設定¦There are no pair stages to export¦出力できるペアステージがありません
拒絕不安全的壓縮檔路徑：{0}¦Unsafe path in the archive, refused: {0}¦アーカイブ内の危険なパスを拒否しました：{0}
壓縮檔成員過大：{0}¦Archive entry too large: {0}¦アーカイブ内のファイルが大きすぎます：{0}
這不是有效的雙人配對舞台壓縮包（缺少 manifest.json）¦Not a valid pair stage archive (manifest.json is missing)¦有効なペアステージのアーカイブではありません（manifest.json がありません）
不認得的配對壓縮包格式¦Unknown pair archive format¦不明なペアアーカイブ形式です
還沒指定有效的水鳴／WWMI Mods 資料夾¦No valid WWMI Mods folder is set¦有効な WWMI Mods フォルダが未設定です
還沒指定有效的 WWMI Mods 資料夾¦No valid WWMI Mods folder is set¦有効な WWMI Mods フォルダが未設定です
這個角色還沒有任何動畫放進槽位。¦This character has no motion in any slot yet.¦このキャラのスロットにモーションがまだありません。
主控保持遊戲原動作¦Host keeps the game's own motion¦操作キャラはゲーム本来の動きのまま
尚未設定 WWMI Mods 資料夾¦The WWMI Mods folder is not set¦WWMI Mods フォルダが未設定です
這位主控還沒有套用過舞台。請先按「套用舞台到遊戲」。¦No stage has been applied for this on-field character yet. Click "Apply Stage to Game" first.¦この操作キャラのステージはまだ適用されていません。先に「ゲームへ適用」を押してください。
{0} 看起來不是本工具產生的模組，未刪除。¦{0} does not look like a mod made by this tool, so it was not deleted.¦{0} はこのツールが作成した Mod ではないようなので、削除しませんでした。
不在允許清單裡的位址：{0}¦Address not on the allow list: {0}¦許可リストにないアドレス：{0}
只支援 HTTPS 安全連線¦Only HTTPS is supported¦HTTPS 接続のみ対応しています
WinHttpOpen 失敗：{0}¦WinHttpOpen failed: {0}¦WinHttpOpen に失敗：{0}
連不上 {0}：{1}¦Could not connect to {0}: {1}¦{0} に接続できません：{1}
建立 HTTP 請求失敗：{0}¦Could not create the HTTP request: {0}¦HTTP リクエストの作成に失敗：{0}
傳送請求失敗 ({0})：{1}¦Sending the request failed ({0}): {1}¦リクエストの送信に失敗 ({0})：{1}
接收回應失敗 ({0})：{1}¦Receiving the response failed ({0}): {1}¦応答の受信に失敗 ({0})：{1}
伺服器回傳 HTTP {0}：{1}¦The server returned HTTP {0}: {1}¦サーバー応答 HTTP {0}：{1}
檢查網路資料失敗：{0}¦Checking network data failed: {0}¦通信データの確認に失敗：{0}
讀取網路資料失敗：{0}¦Reading network data failed: {0}¦通信データの読込に失敗：{0}
已取消下載¦Download cancelled¦ダウンロードを中止しました
下載的檔案與官方公布的 SHA-256 不符，已捨棄：{0}¦The download does not match the published SHA-256 and was discarded: {0}¦ダウンロードしたファイルが公表された SHA-256 と一致しないため破棄しました：{0}
無法開啟壓縮檔 {0}¦Could not open the archive {0}¦アーカイブを開けません：{0}
無效的 ZIP 壓縮檔¦Invalid ZIP archive¦無効な ZIP ファイルです
壓縮檔裡有不安全的路徑，已拒絕解壓：{0}¦The archive contains an unsafe path and was not extracted: {0}¦アーカイブに危険なパスがあるため展開を拒否しました：{0}
壓縮檔包含不安全路徑¦The archive contains an unsafe path¦アーカイブに危険なパスが含まれています
壓縮檔寫出路徑超出目標目錄¦An archive entry would be written outside the target folder¦アーカイブの出力先が対象フォルダの外です
GitHub release JSON 缺少 assets¦The GitHub release data has no assets¦GitHub のリリース情報に assets がありません
發布頁給的下載位址不是官方位置：{0}¦The download address is not an official location: {0}¦ダウンロード先が公式の場所ではありません：{0}
在 XXMI Launcher 最新的發布裡找不到可攜版 ZIP。請到發布頁手動下載。¦The latest XXMI Launcher release has no portable ZIP. Please download it from the release page.¦XXMI Launcher の最新リリースにポータブル版 ZIP がありません。リリースページから手動でダウンロードしてください。
{0} 不是空的，也不是 XXMI Launcher 的資料夾。請換一個位置。¦{0} is not empty and is not an XXMI Launcher folder. Please choose another location.¦{0} は空ではなく、XXMI Launcher のフォルダでもありません。別の場所を選んでください。
下載 {0}（{1} MB）…¦Downloading {0} ({1} MB)…¦{0} をダウンロード中（{1} MB）…
解壓縮…¦Extracting…¦展開中…
首次直讀遊戲 Pak：正在下載 Oodle 解壓元件（oodle-data-shared.dll，約 0.5 MB）…¦First import from the game: downloading the Oodle component (oodle-data-shared.dll, about 0.5 MB)…¦初回の Pak 読込：Oodle 展開コンポーネントをダウンロード中（oodle-data-shared.dll、約 0.5 MB）…
Oodle 壓縮包內找不到 oodle-data-shared.dll¦oodle-data-shared.dll is missing from the Oodle archive¦Oodle のアーカイブに oodle-data-shared.dll がありません
未輸入任何金鑰內容¦No key was entered¦キーが入力されていません
未解析到有效的 256-bit AES 金鑰（支援 wuwa_keys.json、FModel AppSettings.json、64 碼 0x... 主金鑰，或 GUID=0xKEY 格式）¦No valid 256-bit AES key found (accepted: wuwa_keys.json, FModel AppSettings.json, a 64-digit 0x... main key, or GUID=0xKEY)¦有効な 256-bit AES キーが見つかりません（対応形式：wuwa_keys.json、FModel AppSettings.json、64 桁の 0x... メインキー、GUID=0xKEY）
GitHub release JSON 缺少 tag_name¦The GitHub release data has no tag_name¦GitHub のリリース情報に tag_name がありません
目前已經是最新版本（v{0}）。¦You already have the latest version (v{0}).¦すでに最新バージョンです（v{0}）。
更新檔案位址不在官方發布頁內：{0}¦The update address is not on the official release page: {0}¦更新ファイルの場所が公式リリースページではありません：{0}
無法取得目前執行檔路徑¦Could not determine the program's path¦実行ファイルのパスを取得できません
無法取得執行檔所在目錄¦Could not determine the program's folder¦実行ファイルのフォルダを取得できません
下載新版 v{0}（{1} MB）…¦Downloading v{0} ({1} MB)…¦v{0} をダウンロード中（{1} MB）…
解壓縮並驗證更新檔案…¦Extracting and checking the update…¦更新ファイルを展開・検証中…
更新壓縮包內找不到 WavesAnimationImporter.exe¦WavesAnimationImporter.exe is missing from the update archive¦更新アーカイブに WavesAnimationImporter.exe がありません
無法備份舊版執行檔：{0}¦Could not back up the old program file: {0}¦旧バージョンの実行ファイルをバックアップできません：{0}
更新完成，準備重新啟動新版啟動器…¦Update finished, restarting…¦更新が完了しました。再起動します…
解壓後找不到 XXMI Launcher.exe，壓縮檔的結構可能改了。請到發布頁手動下載。¦XXMI Launcher.exe was not found after extracting; the archive layout may have changed. Please download it from the release page.¦展開後に XXMI Launcher.exe が見つかりません。構成が変わった可能性があります。リリースページから手動でダウンロードしてください。
還沒有 XXMI Launcher。按左邊的「首次設定精靈…」可以自動下載。¦XXMI Launcher is not installed. Use "Setup Wizard…" on the left to download it.¦XXMI Launcher がありません。左の「初期セットアップ…」から自動ダウンロードできます。
未能自動找到 XXMI Launcher，請按「手動選 XXMI / WWMI 資料夾…」指定位置。¦XXMI Launcher was not found. Use "Choose XXMI / WWMI Folder…" to set its location.¦XXMI Launcher が見つかりません。「XXMI / WWMI フォルダを選択…」で場所を指定してください。
已檢查 WWMI 候選路徑：{0}（d3dx.ini={1}，migoto_dll={2}，config_wwmi='{3}'）¦Checked these WWMI locations: {0} (d3dx.ini={1}, migoto_dll={2}, config_wwmi='{3}')¦確認した WWMI の場所：{0}（d3dx.ini={1}、migoto_dll={2}、config_wwmi='{3}'）
已找到 XXMI Launcher，但尚未偵測到 WWMI（請按「首次設定精靈…」檢查或手動選取 WWMI 資料夾）。¦XXMI Launcher was found, but WWMI was not (use "Setup Wizard…" to check, or choose the WWMI folder yourself).¦XXMI Launcher は見つかりましたが、WWMI が見つかりません（「初期セットアップ…」で確認するか、WWMI フォルダを選択してください）。
已取消系統管理員權限（UAC）確認，未啟動 XXMI Launcher。¦The administrator prompt (UAC) was cancelled, so XXMI Launcher was not started.¦管理者権限（UAC）の確認がキャンセルされたため、XXMI Launcher を起動しませんでした。
以系統管理員權限啟動 XXMI Launcher 失敗（錯誤碼：{0}）。¦Could not start XXMI Launcher as administrator (error {0}).¦XXMI Launcher を管理者権限で起動できませんでした（エラー {0}）。
已呼叫 XXMI 載入器啟動《鳴潮》（WWMI {0}，超時等待 {1} 秒）…¦Starting the game through XXMI (WWMI {0}, timeout {1} s)…¦XXMI 経由で鳴潮を起動中（WWMI {0}、タイムアウト {1} 秒）…
已開啟 XXMI Launcher 設定視窗（{0}）。¦XXMI Launcher opened ({0}).¦XXMI Launcher を開きました（{0}）。
這個資料夾裡沒有 Mod 設定檔（.ini），可能只是替換貼圖用的附加包。請選擇主要的外觀 Mod；附加包要先照作者的說明放進主要 Mod 裡。¦This folder has no mod settings file (.ini). It may be an add-on that only replaces textures. Choose the main appearance mod; add-ons must first be copied into it as their author describes.¦このフォルダーには Mod の設定ファイル（.ini）がありません。テクスチャを差し替えるだけの追加パックかもしれません。本体の外観 Mod を選んでください。追加パックは、作者の説明に従って先に本体へ入れてください。
在 {0} 找不到任何有效的 .ini 設定檔¦No valid .ini file found in {0}¦{0} に有効な .ini がありません
此 WWMI Mod 缺少必要的網格緩衝區：{0}¦This WWMI mod lacks a required mesh buffer: {0}¦この WWMI Mod に必要なメッシュバッファがありません：{0}
在此 WWMI Mod 的 .ini 內找不到任何有效的 drawindexed 繪製區段¦No valid drawindexed section in this WWMI mod's .ini¦この WWMI Mod の .ini に有効な drawindexed がありません
找不到 characters.json：{0}¦characters.json not found: {0}¦characters.json が見つかりません：{0}
找不到基底角色：{0}¦Base character not found: {0}¦ベースキャラが見つかりません：{0}
基底角色 bone_map 缺少 bones¦The base character's bone_map has no bones¦ベースキャラの bone_map に bones がありません
解壓縮外部 WWMI 外觀壓縮包：{0}…¦Extracting the WWMI appearance mod: {0}…¦WWMI 外見 Mod を展開中：{0}…
無法解開這個壓縮檔。請先用 7-Zip 之類的工具解壓縮，再選擇解開後的資料夾。有設密碼的壓縮檔也要這樣做。¦This archive could not be opened. Extract it with a tool such as 7-Zip first, then choose the extracted folder. Archives with a password need this too.¦この圧縮ファイルを展開できませんでした。先に 7-Zip などで展開してから、展開後のフォルダを選択してください。パスワード付きの場合も同様です。
解析 WWMI 外觀設定與網格緩衝區：{0}…¦Reading the WWMI mod's settings and meshes: {0}…¦WWMI 外見 Mod を解析中：{0}…
外部 WWMI Mod 的繪製區段索引超出緩衝區範圍，無法轉換¦A draw range in the WWMI mod exceeds its buffer, so it cannot be converted¦WWMI Mod の描画範囲がバッファを超えているため変換できません
找不到 WWMI 外觀資料夾或壓縮包：{0}¦WWMI appearance folder or archive not found: {0}¦WWMI 外見フォルダまたはアーカイブが見つかりません：{0}
該 WWMI Mod 找不到繪製區段（TextureOverrideComponent / drawindexed）¦No draw section in this WWMI mod (TextureOverrideComponent / drawindexed)¦この WWMI Mod に描画セクションがありません（TextureOverrideComponent / drawindexed）
WWMI Mod 的 mod.ini 內找不到角色網格雜湊（[TextureOverrideComponent*] hash = ...）¦No character mesh hash in the WWMI mod's mod.ini ([TextureOverrideComponent*] hash = ...)¦WWMI Mod の mod.ini にメッシュハッシュがありません（[TextureOverrideComponent*] hash = ...）
BCryptOpenAlgorithmProvider 失敗：{0}¦BCryptOpenAlgorithmProvider failed: {0}¦BCryptOpenAlgorithmProvider に失敗：{0}
BCryptSetProperty 失敗：{0}¦BCryptSetProperty failed: {0}¦BCryptSetProperty に失敗：{0}
BCryptGenerateSymmetricKey 失敗：{0}¦BCryptGenerateSymmetricKey failed: {0}¦BCryptGenerateSymmetricKey に失敗：{0}
BCryptDecrypt 失敗：{0}¦BCryptDecrypt failed: {0}¦BCryptDecrypt に失敗：{0}
載入 Oodle DLL 失敗（{0}）：{1}¦Could not load the Oodle DLL ({0}): {1}¦Oodle DLL の読込に失敗（{0}）：{1}
DLL 內找不到 OodleLZ_Decompress：{0}¦OodleLZ_Decompress not found in the DLL: {0}¦DLL に OodleLZ_Decompress がありません：{0}
Oodle 解壓失敗：預期 {0}，實得 {1}¦Oodle decompression failed: expected {0}, got {1}¦Oodle の展開に失敗：期待 {0}、実際 {1}
讀取遊戲封包索引 {0}/{1}…¦Reading the game file index {0}/{1}…¦ゲームファイルの索引を読込中 {0}/{1}…
遊戲有新的封包金鑰，正在連線同步…¦The game uses new file keys; syncing them online…¦新しい Pak キーが必要なため、オンラインで同期中…
找不到「{0}」的貼圖檔，所以沒有匯入。¦No texture files were found for {0}, so it was not imported.¦「{0}」のテクスチャが見つからないため、読み込みを中止しました。
請先在遊戲裡把角色與畫質資源下載完成，再重新匯入。¦Finish downloading the character and graphics resources in the game, then import again.¦ゲーム内でキャラと画質リソースのダウンロードを完了してから、もう一度読み込んでください。
「{0}」之前匯入時沒有讀到貼圖，在遊戲裡會全白。¦{0} was imported without textures and would look plain white in the game.¦「{0}」はテクスチャなしで読み込まれており、ゲーム内で真っ白になります。
請按「從遊戲直讀角色」重新匯入這位角色，再套用一次。¦Import this character again with "Import from Game", then apply once more.¦「ゲームから読込」でこのキャラを読み込み直してから、もう一度適用してください。
上一次的角色匯入還在進行，請等它完成後再試。¦The previous character import is still running. Please wait for it to finish.¦前回のキャラ読込がまだ実行中です。完了してからもう一度お試しください。
遊戲位置已自動修正為：{0}¦Game folder corrected to: {0}¦ゲームの場所を自動修正しました：{0}
注意：這個位置沒有《鳴潮》的遊戲檔案：{0}¦Note: this folder has no Wuthering Waves game files: {0}¦注意：このフォルダに鳴潮のゲームファイルがありません：{0}
找不到任何 .pak 檔案：{0}¦No .pak files found: {0}¦.pak ファイルがありません：{0}
讀取封包失敗：{0}：{1}¦Could not read pak {0}: {1}¦Pak を読み込めません：{0}：{1}
封包掃描結果：{0}¦Pak scan result: {0}¦Pak スキャン結果：{0}
在這個位置找不到遊戲封包（.pak）：{0}¦No game files (.pak) were found here: {0}¦この場所にゲームファイル（.pak）がありません：{0}
請到「物理與系統設定」把遊戲位置指定為「Wuthering Waves Game」資料夾，並確認遊戲已下載完成。¦Open "Physics & Settings", set the game folder to "Wuthering Waves Game", and make sure the game has finished downloading.¦「物理・システム設定」でゲームの場所に「Wuthering Waves Game」フォルダを指定し、ゲームのダウンロードが完了しているか確認してください。
遊戲封包裡沒有讀到任何角色（共 {0} 個 .pak：成功 {1}、缺少金鑰 {2}、讀取失敗 {3}）。¦No characters could be read from the game files ({0} .pak files: {1} read, {2} missing a key, {3} failed).¦ゲームファイルからキャラを読み込めませんでした（.pak {0} 個：成功 {1}、キーなし {2}、失敗 {3}）。
請先到「物理與系統設定」同步最新金鑰；仍然不行時，用遊戲啟動器修復遊戲檔案。¦First sync the latest keys in "Physics & Settings". If that does not help, repair the game files with the game launcher.¦まず「物理・システム設定」で最新のキーを同期してください。解決しない場合は、ゲームランチャーでファイルを修復してください。
掃描鳴潮遊戲封包索引（共 {0} 個 .pak）…¦Reading the game file index ({0} .pak files)…¦ゲームファイルの索引を読込中（.pak {0} 個）…
Pak 需要未知金鑰 GUID={0}，嘗試自動同步遠端金鑰到 {1}¦A pak needs an unknown key GUID={0}; trying to sync keys to {1}¦Pak に未知のキー GUID={0} が必要です。{1} へキーを同期します
自動同步遠端金鑰失敗：{0}¦Automatic key sync failed: {0}¦キーの自動同期に失敗：{0}
略過加密 Pak（缺少 AES 金鑰 GUID={0}）：{1}¦Encrypted pak skipped (no AES key for GUID={0}): {1}¦暗号化 Pak をスキップ（AES キーなし GUID={0}）：{1}
Pak 內找不到檔案：{0}¦File not found in the paks: {0}¦Pak 内にファイルがありません：{0}
不支援的 Pak 壓縮格式：{0}¦Unsupported pak compression: {0}¦未対応の Pak 圧縮形式：{0}
找不到檔案：{0}¦File not found: {0}¦ファイルが見つかりません：{0}
BC7Prep 資料長度不足：{0} < {1}¦BC7Prep data too short: {0} < {1}¦BC7Prep のデータが不足：{0} < {1}
BC7Prep 無效的區塊模式：{0}¦BC7Prep invalid block mode: {0}¦BC7Prep の無効なブロックモード：{0}
BC7Prep Mode {0} 區塊數不符：標頭 {1} != 索引 {2}¦BC7Prep mode {0} block count mismatch: header {1} != index {2}¦BC7Prep Mode {0} のブロック数が不一致：ヘッダ {1} != 索引 {2}
無效的 UAsset 標頭：{0}¦Invalid UAsset header: {0}¦無効な UAsset ヘッダ：{0}
此 UAsset 不含 SkeletalMesh 骨架模型¦This UAsset has no SkeletalMesh¦この UAsset に SkeletalMesh がありません
BC7 解碼失敗：{0}¦BC7 decoding failed: {0}¦BC7 のデコードに失敗：{0}
直讀角色骨架與網格：{0}…¦Reading skeleton and mesh: {0}…¦骨格とメッシュを読込中：{0}…
直讀貼圖：{0}（{1} 頂點，{2} 根驅動骨）…¦Reading textures: {0} ({1} vertices, {2} driving bones)…¦テクスチャを読込中：{0}（{1} 頂点、駆動ボーン {2} 本）…
已擷取臉部表情／口型 MorphTarget（{0} 臉部頂點，16 通道）¦Facial morph targets extracted ({0} face vertices, 16 channels)¦表情モーフを抽出しました（顔 {0} 頂点、16 チャンネル）
primary_slots 不可為空¦primary_slots cannot be empty¦primary_slots が空です
「{0}」不是由 FModel 匯入的角色，不能當同框夥伴¦"{0}" is not an imported character, so it cannot be spawned. Import it first with "Import from Game".¦「{0}」は読み込んだキャラではないため召喚できません。先に「ゲームから読込」で読み込んでください。
「{0}」沒有任何動畫放進槽位¦"{0}" has no motion in any slot¦「{0}」のスロットにモーションがありません
mod.ini 裡找不到同框夥伴的標記，請先重新烘焙主角色¦The partner marker is missing from mod.ini. Apply the stage again first.¦mod.ini に相手キャラの記述がありません。先にステージを適用し直してください。
替換角色只能用在由 FModel 匯入的主角色上；要看宿主本人請在遊戲內按 F7¦"Replace host" only works when the host is an imported character. Press F7 in game to see the host itself.¦「操作キャラと入替」は操作キャラが読み込んだキャラの場合のみ使えます。元の姿はゲーム内で F7 を押してください。
區段 {0} 有 {1} 根骨頭，超過上限 {2}¦Section {0} has {1} bones, over the limit of {2}¦セクション {0} のボーン {1} 本は上限 {2} を超えています
hosts.json 找不到宿主定義：{0}¦Host not defined in hosts.json: {0}¦hosts.json にホストの定義がありません：{0}
槽位必須是 1–{0}，且至少要有一個¦Slots must be 1–{0}, with at least one in use¦スロットは 1～{0} で、最低 1 つ必要です
找不到自訂角色網格目錄¦The custom character's mesh folder was not found¦カスタムキャラのメッシュフォルダがありません
不支援的內建互動姿勢：{0}¦Unsupported built-in pose: {0}¦未対応の内蔵ポーズ：{0}
找不到動作檔：{0}¦Motion file not found: {0}¦モーションファイルが見つかりません：{0}
動作預覽 — {0}：{1}¦Motion Preview — {0}: {1}¦モーションプレビュー — {0}：{1}
遊戲原動作（站姿參考）¦Game motion (standing reference)¦ゲーム本来の動き（立ち姿の参考）
3D 雙人／多人舞台預覽 — {0}¦3D Stage Preview — {0}¦3D ステージプレビュー — {0}
glTF / GLB 內沒有可用動畫¦The glTF / GLB has no usable animation¦glTF / GLB に使えるアニメーションがありません
host_clips 不可為空¦host_clips cannot be empty¦host_clips が空です
原動作¦Original motion¦元の動き
glTF / GLB 缺少 nodes 資料¦The glTF / GLB has no nodes¦glTF / GLB に nodes がありません
此 .glb / .gltf 檔案內沒有骨骼動畫（animations 為空）；匯入角色外觀請用「匯入 .glb…」按鈕¦This .glb / .gltf has no skeletal animation. To import a character model, use "Import .glb…".¦この .glb / .gltf にはボーンアニメーションがありません。キャラの外見は「.glb を読込…」から読み込んでください。
glTF / GLB 內找不到有效的位移或旋轉動畫軌道¦The glTF / GLB has no valid translation or rotation tracks¦glTF / GLB に有効な移動・回転トラックがありません
FBX 動畫時間範圍無效¦The FBX animation has an invalid time range¦FBX アニメーションの時間範囲が無効です
動畫過長：{0} 幀¦Animation too long: {0} frames¦アニメーションが長すぎます：{0} フレーム
評估 FBX 動畫失敗：{0}¦Evaluating the FBX animation failed: {0}¦FBX アニメーションの評価に失敗：{0}
讀取 FBX 失敗：{0}¦Could not read the FBX: {0}¦FBX の読込に失敗：{0}
FBX 內沒有骨架¦The FBX has no skeleton¦FBX に骨格がありません
FBX 內沒有動畫¦The FBX has no animation¦FBX にアニメーションがありません
不是 {0} v1 檔案¦Not a {0} v1 file¦{0} v1 のファイルではありません
fps 必須在 1 到 120 之間¦fps must be between 1 and 120¦fps は 1～120 の範囲で指定してください
frame_count 必須在 1 到 {0} 之間¦frame_count must be between 1 and {0}¦frame_count は 1～{0} の範囲で指定してください
{0}.rotation 幀數與 frame_count 不符¦{0}.rotation does not match frame_count¦{0}.rotation のフレーム数が frame_count と一致しません
{0}.rotation 含非有限數值¦{0}.rotation contains non-finite values¦{0}.rotation に無効な数値があります
{0}.rotation 含零長度四元數¦{0}.rotation contains a zero-length quaternion¦{0}.rotation に長さ 0 のクォータニオンがあります
{0}.translation 幀數與 frame_count 不符¦{0}.translation does not match frame_count¦{0}.translation のフレーム数が frame_count と一致しません
{0}.translation 含非有限數值¦{0}.translation contains non-finite values¦{0}.translation に無効な数値があります
骨架順序必須父骨在前¦Parent bones must come first in the skeleton¦骨格は親ボーンが先である必要があります
未知內建骨架：{0}¦Unknown built-in skeleton: {0}¦不明な内蔵骨格：{0}
BC3 尺寸必須為 4 的倍數：{0}x{1}¦BC3 dimensions must be multiples of 4: {0}x{1}¦BC3 のサイズは 4 の倍数が必要です：{0}x{1}
不支援的 PNG 色彩格式：{0}¦Unsupported PNG colour format: {0}¦未対応の PNG カラー形式：{0}
角色代號只能使用小寫英文、數字與底線：{0}¦A character id may only use lowercase letters, digits and underscores: {0}¦キャラ ID は英小文字・数字・_ のみ使えます：{0}
原生已持有角色不需要切換替換宿主¦In-game characters do not need a replacement host¦ゲーム内キャラに置換ホストは不要です
{0} 不是有效的 glTF 2.0 (.glb) 檔案¦{0} is not a valid glTF 2.0 (.glb) file¦{0} は有効な glTF 2.0 (.glb) ではありません
{0} 不是 glTF 2.0¦{0} is not glTF 2.0¦{0} は glTF 2.0 ではありません
此 .glb 不含骨架（skins）資料，請在 FModel 選擇角色主模型（R2T1...Md10011.glb）¦This .glb has no skeleton (skins). In FModel, choose the main character model (R2T1...Md10011.glb).¦この .glb には骨格（skins）がありません。FModel でキャラの本体モデル（R2T1...Md10011.glb）を選んでください。
骨架含有循環父子關係¦The skeleton has circular parent links¦骨格の親子関係が循環しています
讀取 FModel 模型：{0}…¦Reading the FModel model: {0}…¦FModel モデルを読込中：{0}…
轉換貼圖：{0}（{1} 頂點，{2} 根驅動骨）…¦Converting textures: {0} ({1} vertices, {2} driving bones)…¦テクスチャを変換中：{0}（{1} 頂点、駆動ボーン {2} 本）…
來源骨架對不上這些必要的骨頭：{0}。請手動指定對應的來源骨頭。¦The source skeleton has no match for these required bones: {0}. Its bone names are not supported.¦元の骨格に必要なボーンが見つかりません：{0}。このボーン名には対応していません。
不是 VMD 檔案¦Not a VMD file¦VMD ファイルではありません
VMD 檔頭不完整¦The VMD header is incomplete¦VMD のヘッダが不完全です
VMD 骨骼關鍵幀數量不合理¦The VMD has an implausible number of bone keyframes¦VMD のボーンキーフレーム数が異常です
{0} 的關鍵幀含無效數值¦The keyframes of {0} contain invalid values¦{0} のキーフレームに無効な数値があります
VMD 內沒有可用的身體骨骼動作（可能是鏡頭或表情檔）¦The VMD has no usable body motion (it may be a camera or facial file)¦VMD に使える体のモーションがありません（カメラや表情のファイルかもしれません）
動作過長：{0} 幀，上限 {1}¦Motion too long: {0} frames, limit {1}¦モーションが長すぎます：{0} フレーム（上限 {1}）
自動辨識（建議）¦Detect automatically (recommended)¦自動判別（推奨）
正在比對遊戲模型，辨認這個外觀屬於哪位角色…¦Comparing with the game's models to find the character this mod is for…¦ゲームのモデルと照合し、どのキャラの外見かを調べています…
辨認結果：這個外觀屬於「{0}」¦This mod was made for {0}¦この外見は「{0}」用です
先從遊戲讀入「{0}」作為基底…¦Reading {0} from the game as the base…¦ベースとして「{0}」をゲームから読み込んでいます…
正在分析外觀 Mod 的貼圖…¦Analysing the textures of the mod…¦外見 Mod のテクスチャを解析しています…
無法辨認這個外觀 Mod 屬於哪位角色。¦Could not tell which character this appearance mod is for.¦この外見 Mod がどのキャラ用か判別できませんでした。
請先用「從遊戲直讀角色」匯入那位角色，再於「基底骨架」選擇它。¦Import that character with "Import from Game" first, then choose it as the base skeleton.¦先に「ゲームから読込」でそのキャラを読み込み、「ベース骨格」で選択してください。
匯入官方以外的社群模型，目前仍有貼圖錯誤的風險。¦Community models, as opposed to official ones, may still show wrong textures.¦公式以外のコミュニティ製モデルは、現在もテクスチャが崩れる可能性があります。
想要穩定的效果，請用「從遊戲直讀角色」匯入官方角色。¦For reliable results, import official characters with "Import from Game".¦安定した結果を求める場合は「ゲームから読込」で公式キャラを読み込んでください。
殼層毛片（不畫）¦Fur shell cards (not drawn)¦ファーシェル（非描画）
這是已烘焙好的 WAI 舞台模組，請直接放到 WWMI 的 Mods 資料夾使用，無須再當成外觀 Mod 匯入。¦This is an already-baked WAI stage mod. Put it directly into WWMI's Mods folder instead of importing it as an appearance mod.¦これはベイク済みの WAI ステージモジュールです。外見 Mod として読み込まず、そのまま WWMI の Mods フォルダに置いて使用してください。
身體¦Body¦身体
腿¦Legs¦脚
腳¦Feet¦足
鞋子¦Shoes¦靴
裙子¦Skirt¦スカート
內褲¦Panties¦下着
絲襪¦Stockings¦ストッキング
襪子¦Socks¦靴下
前擺¦Front Flap¦前裾
後擺¦Back Flap¦後裾
奶蓋¦Bust Cover¦胸カバー
胸帶¦Chest Strap¦胸バンド
護肩¦Shoulder Guard¦肩当て
護脖¦Neck Guard¦首当て
紋身¦Tattoo¦タトゥー
淫紋¦Crest Mark¦淫紋
印記¦Mark¦刻印
項鏈¦Necklace¦ネックレス
手環¦Bracelet¦ブレスレット
腳環¦Anklet¦アンクレット
臂飾¦Armlet¦腕飾り
手飄帶¦Arm Ribbon¦腕リボン
飄帶¦Ribbon¦リボン
乳環¦Nipple Ring¦ニップルリング
乳貼¦Pasties¦ニップレス
創可貼¦Band-Aid¦絆創膏
刻度尺¦Scale Mark¦目盛り
緊綁¦Binding¦緊縛
衣服¦Clothes¦服
上衣¦Top¦トップス
褲子¦Pants¦ズボン
短褲¦Shorts¦ショートパンツ
長褲¦Trousers¦長ズボン
內衣¦Underwear¦インナー
胸罩¦Bra¦ブラジャー
毛衣¦Sweater¦セーター
外套¦Coat¦コート
風衣¦Trench Coat¦トレンチコート
連衣裙¦Dress¦ワンピース
短裙¦Miniskirt¦ミニスカート
長裙¦Long Skirt¦ロングスカート
旗袍¦Qipao¦チャイナドレス
髮型¦Hairstyle¦髪型
眉毛¦Eyebrows¦眉毛
嘴巴¦Mouth¦口
耳朵¦Ears¦耳
耳環¦Earrings¦イヤリング
肩膀¦Shoulders¦肩
手臂¦Arms¦腕
手指¦Fingers¦指
手套¦Gloves¦手袋
袖子¦Sleeves¦袖
領子¦Collar¦襟
帽子¦Hat¦帽子
頭飾¦Headwear¦頭飾り
髮飾¦Hair Ornament¦髪飾り
眼鏡¦Glasses¦眼鏡
腰帶¦Waistband¦ウエストバンド
皮帶¦Belt¦ベルト
口袋¦Pocket¦ポケット
鈕扣¦Buttons¦ボタン
圍巾¦Scarf¦マフラー
披肩¦Shawl¦ショール
斗篷¦Cloak¦マント
圍裙¦Apron¦エプロン
鞋¦Footwear¦シューズ
高跟¦Heels¦ヒール
高跟鞋¦High Heels¦ハイヒール
靴子¦Boots¦ブーツ
拖鞋¦Slippers¦スリッパ
鞋帶¦Shoelaces¦靴紐
襪圈¦Garter Ring¦ガーターリング
吊帶¦Suspenders¦サスペンダー
網襪¦Fishnets¦網タイツ
透明¦Sheer¦半透明
隱藏¦Hide¦非表示
顯示¦Show¦表示
全部¦All¦すべて
左¦Left¦左
右¦Right¦右
前¦Front¦前
後¦Back¦後
上¦Upper¦上
下¦Lower¦下
內側¦Inner¦内側
外側¦Outer¦外側
中¦Middle¦中央
大¦Large¦大
小¦Small¦小
長¦Long¦長
短¦Short¦短
黑¦Black¦黒
白¦White¦白
紅¦Red¦赤
藍¦Blue¦青
紫¦Purple¦紫
粉¦Pink¦ピンク
黃¦Yellow¦黄
綠¦Green¦緑
金¦Gold¦金
銀¦Silver¦銀
尾巴¦Tail¦尻尾
翅膀¦Wings¦翼
角¦Horns¦角
光環¦Halo¦ヘイロー
武器¦Weapon¦武器
劍¦Sword¦剣
盾¦Shield¦盾
弓¦Bow¦弓
槍¦Spear¦槍
寶石¦Gem¦宝石
珠子¦Beads¦ビーズ
鏈子¦Chain¦チェーン
環¦Ring¦リング
結¦Knot¦結び
蝴蝶結¦Bowknot¦蝶結び
絲帶¦Silk Ribbon¦シルクリボン
緞帶¦Satin Ribbon¦サテンリボン
花¦Flower¦花
月¦Moon¦月
星¦Star¦星
心¦Heart¦心
愛心¦Heart Mark¦ハート
貓¦Cat¦猫
兔¦Rabbit¦兎
狐¦Fox¦狐
已完成一鍵體位自動對齊（判定部位：{0}，吸附：{1}，前 {2} / 右 {3} / 高 {4}）¦Auto-aligned pose (detected: {0}, attach: {1}, fwd {2} / right {3} / up {4})¦ワンクリック体位自動位置合わせ完了（判定部位：{0}、吸着：{1}、前 {2} / 右 {3} / 高 {4}）
{0} ({1}):¦{0} ({1}):¦{0} ({1}):
{0} {1} ({2})¦{0} {1} ({2})¦{0} {1} ({2})
{0} {1} ({2}):¦{0} {1} ({2}):¦{0} {1} ({2}):
`);

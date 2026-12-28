// Checks that every Chinese string the user can see has a translation.
//   node tests/i18n_coverage.mjs
// It collects the Chinese text from ui/index.html and src/*.rs, runs it through the real
// lookup code in ui/i18n.js, and lists whatever still contains Chinese in English mode.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (p) => fs.readFileSync(path.join(root, p), 'utf8').replace(/\r\n/g, '\n');
const CJK = /[㐀-鿿]/;

const win = { alert() {}, confirm() {}, prompt() {} };
const ctx = vm.createContext({ window: win, navigator: { language: 'en-US' }, document: { documentElement: {} }, Node: {}, console });
vm.runInContext(read('ui/i18n.js') + '\n' + read('ui/i18n_messages.js') + '\nglobalThis.api = { loadLanguage, tr, toSimplified, tables: I18N_TABLES };', ctx);
const { api } = ctx;

// Not shown in the window: mod.ini comments, bone names, the Chinese manual and log report.
const SKIP_FILES = new Set(['vmd.rs:bones', 'diag.rs', 'live_bridge.rs', 'main.rs', 'build.rs']);
const SKIP_TEXT = [
  /^\s*;/, /^\n/, /\[Key|\[Resource|\[TextureOverride/, /^使用說明\.txt$/, /^AI排錯與架構指南\.md$/, /^WAI 自訂互動音效/, /^載入器就緒（/, /^｜/,
  /[ぁ-んァ-ン]/, /^\{(jp|side)\}/, /^（生成用）\|/, /ＩＫ|IK$/, /由 WuWaAnimat/,
];
const BONES = new Set('骨盆 腰 胸 上胸 脖子 頭 左 右 鎖骨 上臂 前臂 手 大腿 小腿 腳 腳尖 下半身 上半身 上半身2 上半身3 首 肩 腕 手首 足 足首 親指 人指 中指 薬指 小指 顎 両目 左目 右目 上 困る 真面目 左腕 右腕 左親指0 左親指０ 右親指0 右親指０ 微笑 怒り 笑顔 驚き'.split(' '));

// Pieces that the script joins before showing them; the joined forms are checked instead.
const FRAGMENTS = new Set(['X0 幀 @ X1 fps (X2)\n來源：X3 (X4)X5\nX6', '#X0 X1 (前X2/右X3/X4°)', '已暫停', '播放中', '就緒', '互動角色', '主控角色', '，原地播放', '[場上宿主]', '[外觀 Mod → X0]',
  '[遊戲直讀 → X0]', '[自訂 → X0]', '（已載入 userdata/wuwa_keys.json 覆蓋）', '（目前使用內嵌金鑰）', '已即時寫入站位（',
  '）— 遊戲內按 F10 立即生效！', '可用 AES 金鑰：X0 + X1 組動態金鑰', '繁中', '简中', '日本語', 'ｳｨﾝｸ右', '嬌羞・歓喜', '恍惚・没入']);
const JOINED = ['\u{1F3B5} 已暫停：a.mp3', '\u{1F3B5} 播放中：a.mp3', '\u{1F3B5} 就緒：a.mp3', '互動角色：守岸人', '主控角色：秧秧',
  '120 幀 @ 30 fps (0:04.0)\n來源：dance.vmd (VMD)，原地播放\n有動作的骨頭 50 根，對應 48 根骨頭，尺寸換算 ×1.02',
  '120 幀 @ 30 fps (0:04.0)\n來源：自然呼吸待機 (內建)\n內建放鬆呼吸站姿', '秧秧 [場上宿主]', '長離（外觀 2） [外觀 Mod → yangyang]',
  '守岸人 [遊戲直讀 → yangyang]', '守岸人 [自訂 → yangyang]', '站位已更新，到遊戲按 F10 就會生效。',
  '可用 AES 金鑰：有主金鑰 + 12 組動態金鑰（目前使用內嵌金鑰）', '可用 AES 金鑰：無主金鑰 + 12 組動態金鑰（已載入 userdata/wuwa_keys.json 覆蓋）',
  '主控：漂泊者（男） ｜ 生成：#1 守岸人 (前48/右0/180°)、#2 長離 (前120/右-5/90°)', '自然呼吸待機 (0:04.0 \u00b7 內建)',
  '\u{1F504} 自然呼吸待機 [通用・來自 長離]', '註冊宿主失敗：找不到 WWMI 外觀資料夾或壓縮包：C:\\x.zip',
  '載入器就緒 (XXMI 1.4.6 / WWMI 1.2.2 | 啟用：無)', '#1 空', '守岸人 (shouanren)', '鞋子 (xiezi):', '裙子 0 (qunzi0)', '絲襪 1 (siwa1):'];

const found = new Map();
const add = (text, where) => {
  text = text.replace(/(）。)X\d+$/, '$1');
  if (CJK.test(text) && !FRAGMENTS.has(text) && !found.has(text)) found.set(text, where);
};

// Rust string literals
for (const f of fs.readdirSync(path.join(root, 'src')).filter(f => f.endsWith('.rs') && !SKIP_FILES.has(f))) {
  let s = read('src/' + f);
  const cut = s.indexOf('#[cfg(test)]');
  if (cut >= 0) s = s.slice(0, cut);
  s = s.split('\n').filter(l => !/^\s*\/\//.test(l)).join('\n');
  for (const m of s.matchAll(/"((?:[^"\\\n]|\\.)*)"/g)) {
    const t = m[1].replace(/\\r/g, '').replace(/\\n/g, '\n').replace(/\\"/g, '"').replace(/\\\\/g, '\\');
    if (SKIP_TEXT.some(r => r.test(t)) || BONES.has(t) || t.length > 400) continue;
    let n = 0;
    add(t.replace(/\{[^{}]*\}/g, () => `X${n++}`), f);
  }
}

// index.html: static text and attributes, then the string literals of the script
const html = read('ui/index.html');
const cutAt = html.lastIndexOf('<script>');
const decode = (t) => t.replace(/&#x([0-9a-f]+);/gi, (_, h) => String.fromCodePoint(parseInt(h, 16)))
  .replace(/&middot;/g, '·').replace(/&gt;/g, '>').replace(/&lt;/g, '<').replace(/&amp;/g, '&');
const markup = (h, where) => {
  for (const m of h.matchAll(/\b(?:title|placeholder)="([^"]*)"/g)) add(decode(m[1]), where);
  for (const t of h.replace(/<[^>]*>/g, '\u0001').split('\u0001')) add(decode(t).trim(), where);
};
markup(html.slice(html.indexOf('<body>'), cutAt), 'html');
const js = html.slice(cutAt).split('\n').filter(l => !/^\s*\/\//.test(l)).join('\n')
  .replace(/\\u\{([0-9A-Fa-f]+)\}/g, (_, h) => String.fromCodePoint(parseInt(h, 16)))
  .replace(/\\u([0-9A-Fa-f]{4})/g, (_, h) => String.fromCharCode(parseInt(h, 16)));
for (const m of js.matchAll(/'((?:[^'\\\n]|\\.)*)'/g)) {
  const t = m[1].replace(/\\n/g, '\n').replace(/\\\\/g, '\\');
  if (!FRAGMENTS.has(t.trim())) markup(/失敗：$|：$/.test(t) && !/prompt\($/.test(js.slice(m.index - 7, m.index)) ? t + 'X0' : t, 'js');
}
for (const m of js.matchAll(/`((?:[^`\\]|\\.)*)`/g)) {
  let n = 0;
  markup(m[1].replace(/\$\{(?:[^{}]|\{[^{}]*\})*\}/g, () => `X${n++}`).replace(/\\n/g, '\n').replace(/\\\\/g, '\\'), 'js template');
}

JOINED.forEach(t => add(t, 'joined'));
const sameInJapanese = new Set(api.tables.join('\n').split('\n').map(l => l.split('\u00a6')).filter(r => r[0] === r[2]).map(r => r[0]));

let failed = 0;
for (const lang of ['en', 'ja']) {
  api.loadLanguage(lang);
  for (const [text, where] of found) {
    const out = api.tr(text);
    const bad = lang === 'en' ? CJK.test(out) : out === text && !sameInJapanese.has(text);
    if (bad) { failed++; console.log(`[${lang}] ${where}: ${JSON.stringify(text)} -> ${JSON.stringify(out)}`); }
  }
}

// Table sanity: three columns, same placeholders, no Chinese-only leftovers in English.
for (const line of api.tables.join('\n').split('\n')) {
  if (!line.trim()) continue;
  const row = line.split('¦');
  const slots = (t) => [...new Set(t.match(/\{\d\}/g) || [])].sort().join();
  if (row.length !== 3 || row.some(c => !c.trim()) || slots(row[0]) !== slots(row[1]) || slots(row[0]) !== slots(row[2]) || CJK.test(row[1])) {
    failed++; console.log('[table] ' + line);
  }
}
console.log(`${found.size} strings checked, ${failed} problems`);
process.exit(failed ? 1 : 0);

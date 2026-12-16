use crate::library::Library;
use crate::mod_scan;
use crate::wwmi_loader;
use anyhow::Result;
use regex::Regex;
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const MAX_LOG_BYTES: usize = 512 * 1024;
pub const KEEP_TAIL_BYTES: usize = 256 * 1024;

#[cfg(target_os = "windows")]
mod win {
    use super::*;

    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    struct OsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTime);
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, lp_text: *const u16, lp_caption: *const u16, u_type: u32)
            -> i32;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn local_timestamp() -> String {
        let mut st = SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            st.year, st.month, st.day, st.hour, st.minute, st.second, st.milliseconds
        )
    }

    pub fn os_version_string() -> String {
        let ntdll_w = to_wide_null("ntdll.dll");
        let hmod = unsafe { GetModuleHandleW(ntdll_w.as_ptr()) };
        if !hmod.is_null() {
            let proc_ptr = unsafe { GetProcAddress(hmod, b"RtlGetVersion\0".as_ptr()) };
            if !proc_ptr.is_null() {
                type RtlGetVersionFn = unsafe extern "system" fn(*mut OsVersionInfoW) -> i32;
                let func: RtlGetVersionFn = unsafe { std::mem::transmute(proc_ptr) };
                let mut info = OsVersionInfoW {
                    dw_os_version_info_size: std::mem::size_of::<OsVersionInfoW>() as u32,
                    dw_major_version: 0,
                    dw_minor_version: 0,
                    dw_build_number: 0,
                    dw_platform_id: 0,
                    sz_csd_version: [0u16; 128],
                };
                if unsafe { func(&mut info) } == 0 {
                    return format!(
                        "Windows {}.{}.{}",
                        info.dw_major_version, info.dw_minor_version, info.dw_build_number
                    );
                }
            }
        }
        "Windows x64".to_string()
    }

    pub fn message_box_error(title: &str, body: &str) {
        let tw = to_wide_null(title);
        let bw = to_wide_null(body);
        unsafe {
            MessageBoxW(0, bw.as_ptr(), tw.as_ptr(), 0x0000_0010);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win {
    pub fn local_timestamp() -> String {
        "0000-00-00 00:00:00.000".to_string()
    }
    pub fn os_version_string() -> String {
        std::env::consts::OS.to_string()
    }
    pub fn message_box_error(_title: &str, _body: &str) {}
}

/// Hides the Windows account name. Paths may use either slash, and inside JSON or Rust debug
/// text every backslash is doubled.
pub fn scrub_text_with(input: &str, userprofile: Option<&str>, username: Option<&str>) -> String {
    const SEP: &str = r"(?:\\+|/+)";
    let mut out = input.to_string();
    if let Some(up) = userprofile.map(str::trim).filter(|s| s.len() >= 3) {
        let pat = up
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(SEP);
        // Not when the name merely starts the same: C:\Users\Al is not C:\Users\Alice.
        if let Ok(re) = Regex::new(&format!(r#"(?im){pat}(?P<end>[\\/"';,|)\]]|$)"#)) {
            out = re.replace_all(&out, "<USERPROFILE>${end}").into_owned();
        }
    }
    static USERS_RE: OnceLock<Regex> = OnceLock::new();
    let users_re = USERS_RE.get_or_init(|| {
        Regex::new(r#"(?i)(?P<head>(?:\\+|/+)Users(?:\\+|/+))(?P<name>[^\\/\r\n<>"|:*?]+)(?P<end>[\\/])"#)
            .expect("valid users regex")
    });
    out = users_re
        .replace_all(&out, |caps: &regex::Captures| {
            let lower = caps["name"].to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "public" | "default" | "default user" | "all users"
            ) {
                caps[0].to_string()
            } else {
                format!("{}<USER>{}", &caps["head"], &caps["end"])
            }
        })
        .into_owned();
    // The name can also be a folder elsewhere (D:\Alice\...), or end the path.
    if let Some(un) = username.map(str::trim).filter(|s| !s.is_empty()) {
        let esc = regex::escape(un);
        if let Ok(re) = Regex::new(&format!(r#"(?im)(?P<head>[\\/]){esc}(?P<end>[\\/"'\s|,;)\]]|$)"#)) {
            // Twice, because neighbours such as \Alice\Alice\ share a slash.
            for _ in 0..2 {
                out = re.replace_all(&out, "${head}<USER>${end}").into_owned();
            }
        }
    }
    out
}

pub fn scrub_text(input: &str) -> String {
    let up = std::env::var("USERPROFILE").ok();
    let un = std::env::var("USERNAME").ok();
    scrub_text_with(input, up.as_deref(), un.as_deref())
}

pub fn trim_log_file_if_needed(path: &Path, max_bytes: usize, keep_tail: usize) -> Result<()> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(());
    };
    if meta.len() as usize <= max_bytes {
        return Ok(());
    }
    let raw = fs::read(path)?;
    if raw.len() <= max_bytes {
        return Ok(());
    }
    let keep = keep_tail.min(raw.len());
    let mut start = raw.len().saturating_sub(keep);
    if let Some(rel) = raw[start..].iter().position(|&b| b == b'\n') {
        start += rel + 1;
    }
    let notice = format!(
        "[... 已自動裁剪較早日誌，保留最近 {} KB ...]\r\n",
        keep_tail / 1024
    );
    let mut trimmed = Vec::with_capacity(notice.len() + raw.len().saturating_sub(start));
    trimmed.extend_from_slice(notice.as_bytes());
    trimmed.extend_from_slice(&raw[start..]);
    fs::write(path, trimmed)?;
    Ok(())
}

struct DiagLogger {
    path: PathBuf,
}

impl DiagLogger {
    fn new_default() -> Self {
        let root = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            path: root.join("userdata").join("logs").join("wai.log"),
        }
    }

    fn append_raw(&self, line: &str) {
        if let Some(par) = self.path.parent() {
            let _ = fs::create_dir_all(par);
        }
        let _ = trim_log_file_if_needed(&self.path, MAX_LOG_BYTES, KEEP_TAIL_BYTES);
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

static LOGGER: OnceLock<Mutex<DiagLogger>> = OnceLock::new();
static PANIC_HOOK_SET: OnceLock<()> = OnceLock::new();

fn logger_mutex() -> &'static Mutex<DiagLogger> {
    LOGGER.get_or_init(|| Mutex::new(DiagLogger::new_default()))
}

fn format_session_banner(mode: &str) -> String {
    format!(
        "========== WAI v{} Session [{}] mode={} os={} ==========\r\n",
        env!("CARGO_PKG_VERSION"),
        win::local_timestamp(),
        mode,
        win::os_version_string()
    )
}

pub fn init_startup(mode: &str) {
    PANIC_HOOK_SET.get_or_init(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            let loc = panic_info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".to_string());
            let th = std::thread::current();
            let th_name = th.name().unwrap_or("unnamed");
            write_line("PANIC", "RUST", &format!("thread='{th_name}' at {loc}: {payload}"));
            prev(panic_info);
        }));
    });

    let banner = scrub_text(&format_session_banner(mode));
    if let Ok(guard) = logger_mutex().lock() {
        guard.append_raw(&banner);
    }
}

pub fn set_data_dir(data_dir: &Path) {
    let target = data_dir.join("logs").join("wai.log");
    if let Ok(mut guard) = logger_mutex().lock() {
        let changed = guard.path != target;
        if changed && guard.path.is_file() {
            if let Some(par) = target.parent() {
                let _ = fs::create_dir_all(par);
            }
            if !target.exists() {
                let _ = fs::copy(&guard.path, &target);
            }
        }
        guard.path = target;
        if let Some(par) = guard.path.parent() {
            let _ = fs::create_dir_all(par);
        }
        let _ = trim_log_file_if_needed(&guard.path, MAX_LOG_BYTES, KEEP_TAIL_BYTES);
        if changed {
            let line = scrub_text(&format!(
                "[{}] [INFO] [DIAG] log path active: {}\r\n",
                win::local_timestamp(),
                guard.path.display()
            ));
            guard.append_raw(&line);
        }
    }
}

pub fn log_path() -> PathBuf {
    logger_mutex()
        .lock()
        .map(|g| g.path.clone())
        .unwrap_or_else(|_| PathBuf::from("userdata/logs/wai.log"))
}

pub fn clear_log() -> Result<()> {
    let path = log_path();
    if let Some(par) = path.parent() {
        fs::create_dir_all(par)?;
    }
    let banner = scrub_text(&format_session_banner("cleared"));
    fs::write(&path, banner.as_bytes())?;
    Ok(())
}

fn write_line(level: &str, tag: &str, msg: &str) {
    let clean = scrub_text(msg)
        .replace("\r\n", "\n")
        .replace('\n', " | ");
    let line = format!("[{}] [{level}] [{tag}] {clean}\r\n", win::local_timestamp());
    if let Ok(guard) = logger_mutex().lock() {
        guard.append_raw(&line);
    }
}

pub fn info(tag: &str, msg: &str) {
    write_line("INFO", tag, msg);
}

pub fn warn(tag: &str, msg: &str) {
    write_line("WARN", tag, msg);
}

pub fn error(tag: &str, msg: &str) {
    write_line("ERROR", tag, msg);
}

pub fn show_fatal_gui_error(msg: &str) {
    error("FATAL", msg);
    let body = format!(
        "{}\n\n詳細錯誤日誌已寫入：\n{}",
        scrub_text(msg),
        scrub_text(&log_path().display().to_string())
    );
    win::message_box_error("鳴潮動畫匯入器 - 啟動錯誤", &body);
}

/// The newest 3DMigoto log. It is only written when logging is switched on in d3dx.ini.
fn find_migoto_log(wwmi: &wwmi_loader::WwmiStatus) -> Option<PathBuf> {
    let mut dirs = vec![PathBuf::from(&wwmi.wwmi_dir), PathBuf::from(&wwmi.xxmi_root)];
    if let Some(p) = Path::new(&wwmi.mods_dir).parent() {
        dirs.push(p.to_path_buf());
    }
    if !wwmi.game_folder.is_empty() {
        let game = Path::new(&wwmi.game_folder);
        dirs.push(game.join("Client").join("Binaries").join("Win64"));
        dirs.push(game.join("Wuthering Waves Game").join("Client").join("Binaries").join("Win64"));
    }
    dirs.iter()
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.join("d3d11_log.txt"))
        .filter_map(|p| Some((fs::metadata(&p).ok().filter(|m| m.is_file())?.modified().ok()?, p)))
        .max()
        .map(|(_, p)| p)
}

/// Whether d3dx.ini asks 3DMigoto to write its log.
fn migoto_logging_enabled(d3dx_ini: &str) -> bool {
    let mut in_logging = false;
    for line in d3dx_ini.lines().map(str::trim) {
        if line.starts_with('[') {
            in_logging = line.eq_ignore_ascii_case("[logging]");
        } else if let Some((k, v)) = line.split_once('=').filter(|_| in_logging) {
            if k.trim().eq_ignore_ascii_case("calls") {
                return v.trim() == "1";
            }
        }
    }
    false
}

/// Reads only the end of the file: a 3DMigoto log can be several GB.
fn read_text_lossy_tail(path: &Path, max_bytes: usize) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = fs::File::open(path)?;
        let start = f.metadata()?.len().saturating_sub(max_bytes as u64);
        f.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::new();
        f.take(max_bytes as u64).read_to_end(&mut buf)?;
        if start > 0 {
            let cut = buf.iter().position(|&b| b == b'\n').map(|n| n + 1).unwrap_or(0);
            buf.drain(..cut);
        }
        Ok(buf)
    };
    match read() {
        Ok(buf) => String::from_utf8_lossy(&buf).into_owned(),
        Err(_) => "(無法讀取檔案)".to_string(),
    }
}

/// What the player says went wrong, entered before saving the report.
#[derive(Debug, Clone, Default)]
pub struct ReportNote {
    /// Codes of the ticked boxes, see `symptom_label`.
    pub symptoms: Vec<String>,
    pub text: String,
}

/// The report is read by the author, so ticked boxes appear in Chinese whatever the UI language.
fn symptom_label(code: &str) -> Option<&'static str> {
    Some(match code {
        "no_spawn" => "生成的角色沒有出現",
        "texture" => "貼圖錯亂、全白或全黑",
        "no_motion" => "角色沒有動作",
        "twisted" => "身體扭曲、拉扯或位置不對",
        "game_crash" => "遊戲閃退或卡住",
        "tool_error" => "匯入器出錯或閃退",
        "sound" => "沒有聲音或聲音不對",
        _ => return None,
    })
}

fn push_note(out: &mut String, note: &ReportNote) {
    out.push_str("[0] 玩家描述的問題\r\n");
    let labels: Vec<&str> = note.symptoms.iter().filter_map(|c| symptom_label(c)).collect();
    if !labels.is_empty() {
        out.push_str(&format!("症狀：{}\r\n", labels.join("、")));
    }
    let text: String = note.text.trim().chars().take(4000).collect();
    if !text.is_empty() {
        out.push_str("說明：\r\n");
        for l in text.lines() {
            out.push_str(&format!("  {l}\r\n"));
        }
    }
    if labels.is_empty() && text.is_empty() {
        out.push_str("(玩家沒有填寫)\r\n");
    }
    out.push_str("\r\n");
}

/// Names the character(s) each mod is made for, and marks the ones that clash with the stage.
fn push_installed_mods(out: &mut String, lib: &Library, mods_dir: &str) {
    out.push_str("[2] WWMI\\Mods 裡的其他 Mod\r\n");
    let mods = mod_scan::list_installed_mods(Path::new(mods_dir));
    if mods_dir.is_empty() || mods.is_empty() {
        out.push_str("(沒有其他 Mod)\r\n\r\n");
        return;
    }
    let host_id = lib.target_host_of(&lib.settings.character);
    let host = lib.host_part_ranges(&host_id);
    let models: Vec<(String, Vec<mod_scan::PartRange>)> = lib
        .characters
        .iter()
        .filter(|c| !c.custom_mesh || c.source_kind.as_deref() == Some("pak_direct"))
        .filter_map(|c| {
            let sk = lib.skeleton_of(&c.id).ok()?;
            let parts = sk.sections.iter().map(|s| (s.first_index, s.index_count)).collect();
            Some((c.name.clone(), parts))
        })
        .collect();
    let on = mods.iter().filter(|m| m.enabled).count();
    out.push_str(&format!(
        "共 {} 個，啟用 {on} 個。場上主控：{host_id}\r\n",
        mods.len()
    ));
    const MAX_LISTED: usize = 200;
    // Active ones first, so a long list never hides the ones that matter.
    for m in mods.iter().filter(|m| m.enabled).chain(mods.iter().filter(|m| !m.enabled)).take(MAX_LISTED) {
        let mut who: Vec<&str> = models
            .iter()
            .filter(|(_, parts)| m.touches(parts))
            .map(|(n, _)| n.as_str())
            .collect();
        who.dedup();
        let who = if !who.is_empty() {
            who.join("、")
        } else if m.parts.is_empty() {
            "沒有替換模型".to_string()
        } else {
            "未匯入或認不出的角色".to_string()
        };
        out.push_str(&format!(
            "{} {} → {who}{}\r\n",
            if m.enabled { "[啟用]" } else { "[停用]" },
            m.name,
            if m.enabled && m.touches(&host) { "  ★ 和舞台的場上主控衝突" } else { "" }
        ));
    }
    if mods.len() > MAX_LISTED {
        out.push_str(&format!("…另外 {} 個省略\r\n", mods.len() - MAX_LISTED));
    }
    out.push_str("\r\n");
}

pub fn build_diagnostic_report(lib: &Library, note: &ReportNote) -> String {
    let wwmi = wwmi_loader::inspect_wwmi_status(&lib.settings.wwmi_mods_dir, &lib.settings.xxmi_root);
    let keys = lib.keys_status();
    let exe_path = std::env::current_exe().ok();
    let exe_bytes = exe_path
        .as_ref()
        .and_then(|p| fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0);
    let oodle_found = crate::deps::find_oodle_dll(&[
        lib.app_root.join("tools"),
        lib.data_dir.clone(),
        lib.data_dir.join("bin"),
    ]);
    let custom_chars = lib.characters.iter().filter(|c| c.custom_mesh).count();
    let game_dir_str = lib
        .resolved_game_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(未偵測到)".to_string());
    let partners_cur = lib
        .settings
        .partners
        .get(&lib.settings.character)
        .map(|v| {
            v.iter()
                .map(|p| format!("{}[{} @ fwd={},right={},up={},yaw={}]", p.character, p.mode, p.forward, p.right, p.up, p.yaw))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_else(|| "(無)".to_string());
    let settings_json = serde_json::to_string_pretty(&lib.settings).unwrap_or_default();

    let mut out = String::new();
    push_note(&mut out, note);
    out.push_str("[1] WAI 診斷報告與系統環境摘要\r\n");
    out.push_str(&format!("Generated: {}\r\n", win::local_timestamp()));
    out.push_str(&format!("WAI Version: {}\r\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("OS: {}\r\n", win::os_version_string()));
    out.push_str(&format!(
        "Executable: {} ({} bytes)\r\n",
        exe_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(unknown)".to_string()),
        exe_bytes
    ));
    out.push_str(&format!("app_root: {}\r\n", lib.app_root.display()));
    out.push_str(&format!("data_dir: {}\r\n", lib.data_dir.display()));
    out.push_str(&format!("skeletons_write_dir: {}\r\n", lib.skeletons_write_dir.display()));
    out.push_str(&format!("game_dir (resolved): {game_dir_str}\r\n"));
    out.push_str(&format!(
        "WWMI Ready: {} (XXMI={}, WWMI={}, mods_dir={}, live_dll={}, summary={})\r\n",
        wwmi.ready, wwmi.xxmi_version, wwmi.wwmi_version, wwmi.mods_dir, wwmi.live_buffer_dll, wwmi.summary
    ));
    out.push_str(&format!(
        "Oodle DLL: {}\r\n",
        oodle_found
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(尚未下載)".to_string())
    ));
    out.push_str(&format!("Pak AES Keys: {}\r\n", keys));
    out.push_str(&format!(
        "Library Counts: characters={} (custom={}), clips={}, pairs={}\r\n",
        lib.characters.len(),
        custom_chars,
        lib.index.clips.len(),
        lib.pairs.pairs.len()
    ));
    out.push_str(&format!(
        "Active Host: {} | Partners: {}\r\n",
        lib.settings.character, partners_cur
    ));
    out.push_str("Settings JSON:\r\n");
    out.push_str(&settings_json.replace('\n', "\r\n"));
    out.push_str("\r\n\r\n");

    push_installed_mods(&mut out, lib, &wwmi.mods_dir);

    out.push_str("[3] 遊戲端 WWMI / 3DMigoto (d3d11_log.txt) 摘要\r\n");
    let logging = fs::read(Path::new(&wwmi.wwmi_dir).join("d3dx.ini"))
        .map(|b| migoto_logging_enabled(&String::from_utf8_lossy(&b)))
        .unwrap_or(false);
    out.push_str(&format!(
        "d3dx.ini 記錄功能：{}\r\n",
        if logging { "開啟" } else { "關閉（WWMI 預設值，不會產生新的日誌）" }
    ));
    if let Some(d3dx) = find_migoto_log(&wwmi) {
        let size = fs::metadata(&d3dx).map(|m| m.len()).unwrap_or(0);
        let age = fs::metadata(&d3dx)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| format!("，{} 分鐘前更新", d.as_secs() / 60))
            .unwrap_or_default();
        out.push_str(&format!("Path: {} ({size} bytes{age})\r\n", d3dx.display()));
        let text = read_text_lossy_tail(&d3dx, 256 * 1024);
        let kw_re = Regex::new(r"(?i)(error|warning|fail|WuWaBodyAnim|FaceMorph|BodyPose)")
            .expect("valid keyword regex");
        let matched: Vec<&str> = text.lines().filter(|l| kw_re.is_match(l)).collect();
        let m_skip = matched.len().saturating_sub(40);
        out.push_str(&format!(
            "-- 關鍵字匹配（最多最近 40 行，共 {} 行符合）：\r\n",
            matched.len()
        ));
        if matched.is_empty() {
            out.push_str("(無 error / warning / WuWaBodyAnim 相關關鍵字)\r\n");
        } else {
            for l in &matched[m_skip..] {
                out.push_str(l);
                out.push_str("\r\n");
            }
        }
        let all_lines: Vec<&str> = text.lines().collect();
        let t_skip = all_lines.len().saturating_sub(40);
        out.push_str("-- d3d11_log.txt 結尾 40 行：\r\n");
        for l in &all_lines[t_skip..] {
            out.push_str(l);
            out.push_str("\r\n");
        }
    } else {
        out.push_str("(沒有 d3d11_log.txt)\r\n");
    }
    out.push_str("\r\n");

    out.push_str("[4] WAI 執行與錯誤日誌 (userdata/logs/wai.log)\r\n");
    let lp = log_path();
    out.push_str(&format!("Path: {}\r\n", lp.display()));
    if lp.is_file() {
        let body = read_text_lossy_tail(&lp, KEEP_TAIL_BYTES);
        out.push_str(&body.replace("\r\n", "\n").replace('\n', "\r\n"));
        if !out.ends_with('\n') {
            out.push_str("\r\n");
        }
    } else {
        out.push_str("(尚無 wai.log 紀錄)\r\n");
    }

    scrub_text(&out)
}

pub fn export_diagnostic_report(
    lib: &Library,
    out_path: &Path,
    note: &ReportNote,
) -> Result<PathBuf> {
    if let Some(par) = out_path.parent() {
        fs::create_dir_all(par)?;
    }
    let report = build_diagnostic_report(lib, note);
    fs::write(out_path, report.as_bytes())?;
    Ok(out_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_scrub_masks_userprofile_and_users_paths() {
        let sample = concat!(
            r"Opening C:\Users\AliceSmith\Documents\mod.zip and ",
            r"D:/Users/AliceSmith/AppData/Local/test.txt; keep C:\Users\Public\Shared\a.txt"
        );
        let scrubbed = scrub_text_with(
            sample,
            Some(r"C:\Users\AliceSmith"),
            Some("AliceSmith"),
        );
        assert!(!scrubbed.contains("AliceSmith"), "username leaked: {scrubbed}");
        assert!(scrubbed.contains("<USERPROFILE>"));
        assert!(scrubbed.contains(r"Users/<USER>/AppData"));
        assert!(scrubbed.contains(r"C:\Users\Public\Shared\a.txt"));
    }

    #[test]
    fn privacy_scrub_masks_json_paths_and_other_folders() {
        let sample = concat!(
            r#"{"wwmi_mods_dir": "C:\\Users\\Alice Smith\\AppData\\Roaming\\Mods", "#,
            r#""bgm": "D:\\Alice Smith\\a.mp3", "shared": "C:\\Users\\Public\\x", "#,
            r#""old": "E:\\Users\\Bob\\x", "home": "C:\\Users\\Alice Smith"} "#,
            r"C:\Users\ALICES~1\Temp\x; X:/alice smith; C:\Users\Alice Smithson\y",
        );
        let out = scrub_text_with(sample, Some(r"C:\Users\Alice Smith"), Some("Alice Smith"));
        let low = out.to_lowercase();
        assert!(!low.contains("alice"), "name leaked: {out}");
        assert!(!out.contains("Bob"), "name leaked: {out}");
        assert!(out.contains(r"<USERPROFILE>\\AppData\\Roaming\\Mods"), "{out}");
        assert!(out.contains(r"C:\\Users\\Public\\x"), "{out}");
        assert!(out.contains(r"D:\\<USER>\\a.mp3"), "{out}");
        assert!(out.contains(r#""home": "<USERPROFILE>"}"#), "{out}");
        // Another computer's profile, and no account information at all.
        let other = scrub_text_with(r#""C:\\Users\\Carol\\Mods""#, None, None);
        assert_eq!(other, r#""C:\\Users\\<USER>\\Mods""#);
    }

    #[test]
    fn migoto_logging_flag_is_read_from_its_section() {
        assert!(migoto_logging_enabled("[Logging]\r\n; calls = 0\r\ncalls = 1\r\n"));
        assert!(!migoto_logging_enabled("[Logging]\r\ncalls = 0\r\n[Other]\r\ncalls = 1\r\n"));
        assert!(!migoto_logging_enabled(""));
    }

    #[test]
    fn tail_reader_starts_at_a_full_line() {
        let p = std::env::temp_dir().join(format!("wai_tail_{}.txt", std::process::id()));
        fs::write(&p, "first line\nsecond line\nthird\n").unwrap();
        assert_eq!(read_text_lossy_tail(&p, 10), "third\n");
        assert_eq!(read_text_lossy_tail(&p, 1000), "first line\nsecond line\nthird\n");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn log_rotation_caps_size_and_preserves_recent_tail() {
        let dir = std::env::temp_dir().join(format!("wai_diag_rot_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lp = dir.join("wai.log");

        let mut payload = String::new();
        for i in 0..8000 {
            payload.push_str(&format!("[2026-12-15 01:00:00.000] [INFO] [TEST] entry #{i:05} padding_text_for_rotation\r\n"));
        }
        fs::write(&lp, payload.as_bytes()).unwrap();
        assert!(fs::metadata(&lp).unwrap().len() as usize > MAX_LOG_BYTES);

        trim_log_file_if_needed(&lp, MAX_LOG_BYTES, KEEP_TAIL_BYTES).unwrap();
        let trimmed = fs::read_to_string(&lp).unwrap();
        assert!(trimmed.len() <= KEEP_TAIL_BYTES + 256);
        assert!(trimmed.contains("已自動裁剪較早日誌"));
        assert!(trimmed.contains("entry #07999"));
        assert!(!trimmed.contains("entry #00000"));

        let _ = fs::remove_dir_all(&dir);
    }
}

use crate::library::Library;
use crate::wwmi_loader;
use anyhow::Result;
use regex::Regex;
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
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

pub fn scrub_text_with(input: &str, userprofile: Option<&str>, username: Option<&str>) -> String {
    let mut out = input.to_string();
    if let Some(up) = userprofile.map(str::trim).filter(|s| !s.is_empty()) {
        for pat in [up.to_string(), up.replace('\\', "/"), up.replace('/', "\\")] {
            if pat.len() >= 3 {
                let re_pat = regex::escape(&pat);
                if let Ok(re) = Regex::new(&format!("(?i){re_pat}")) {
                    out = re.replace_all(&out, "<USERPROFILE>").into_owned();
                }
            }
        }
    }
    if let Some(un) = username.map(str::trim).filter(|s| !s.is_empty()) {
        let esc = regex::escape(un);
        if let Ok(re) = Regex::new(&format!(r"(?i)([\\/])Users([\\/]){esc}(?=[\\/\r\n]|$)")) {
            out = re.replace_all(&out, "${1}Users${2}<USER>").into_owned();
        }
    }
    static USERS_RE: OnceLock<Regex> = OnceLock::new();
    let users_re = USERS_RE.get_or_init(|| {
        Regex::new(r"(?i)([\\/])Users([\\/])([^\\/\r\n<>]+)([\\/])").expect("valid users regex")
    });
    out = users_re
        .replace_all(&out, |caps: &regex::Captures| {
            let name = &caps[3];
            let lower = name.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "public" | "default" | "default user" | "all users"
            ) {
                caps[0].to_string()
            } else {
                format!("{}Users{}<USER>{}", &caps[1], &caps[2], &caps[4])
            }
        })
        .into_owned();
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

fn find_d3dx_log_path(lib: &Library, mods_dir: &str, xxmi_root: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if !mods_dir.is_empty() {
        if let Some(p) = Path::new(mods_dir).parent() {
            candidates.push(p.join("d3dx_log.txt"));
        }
    }
    if !xxmi_root.is_empty() {
        candidates.push(Path::new(xxmi_root).join("WWMI").join("d3dx_log.txt"));
    }
    let _ = lib;
    candidates.into_iter().find(|p| p.is_file())
}

fn read_text_lossy_tail(path: &Path, max_bytes: usize) -> String {
    let Ok(bytes) = fs::read(path) else {
        return "(無法讀取檔案)".to_string();
    };
    let slice = if bytes.len() > max_bytes {
        let mut s = bytes.len() - max_bytes;
        if let Some(nl) = bytes[s..].iter().position(|&b| b == b'\n') {
            s += nl + 1;
        }
        &bytes[s..]
    } else {
        &bytes[..]
    };
    String::from_utf8_lossy(slice).into_owned()
}

pub fn build_diagnostic_report(lib: &Library) -> String {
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

    out.push_str("[2] 遊戲端 WWMI / 3DMigoto (d3dx_log.txt) 摘要\r\n");
    if let Some(d3dx) = find_d3dx_log_path(lib, &wwmi.mods_dir, &lib.settings.xxmi_root) {
        let size = fs::metadata(&d3dx).map(|m| m.len()).unwrap_or(0);
        out.push_str(&format!("Path: {} ({size} bytes)\r\n", d3dx.display()));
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
        out.push_str("-- d3dx_log.txt 結尾 40 行：\r\n");
        for l in &all_lines[t_skip..] {
            out.push_str(l);
            out.push_str("\r\n");
        }
    } else {
        out.push_str("(未偵測到 d3dx_log.txt)\r\n");
    }
    out.push_str("\r\n");

    out.push_str("[3] WAI 執行與錯誤日誌 (userdata/logs/wai.log)\r\n");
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

pub fn export_diagnostic_report(lib: &Library, out_path: &Path) -> Result<PathBuf> {
    if let Some(par) = out_path.parent() {
        fs::create_dir_all(par)?;
    }
    let report = build_diagnostic_report(lib);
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

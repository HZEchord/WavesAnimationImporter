use crate::deps::app_root_dir;
use anyhow::{bail, Result};
use serde::Serialize;
use std::collections::HashSet;
use std::ffi::c_void;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: *mut c_void,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn candidate_xxmi_roots(mods_dir: &str, configured_root: &str) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if !configured_root.is_empty() {
        roots.push(PathBuf::from(configured_root));
    }
    if !mods_dir.is_empty() {
        let mp = Path::new(mods_dir);
        if let Some(p2) = mp.parent().and_then(|p| p.parent()) {
            roots.push(p2.to_path_buf());
        }
        if let Some(p1) = mp.parent() {
            roots.push(p1.to_path_buf());
        }
    }
    roots.push(app_root_dir().join("tools").join("XXMI-Launcher"));
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.join("tools").join("XXMI-Launcher"));
    }
    roots.push(PathBuf::from(r"C:\XXMI Launcher"));
    roots.push(PathBuf::from(r"D:\XXMI Launcher"));
    roots.push(PathBuf::from(r"D:\Games\XXMI Launcher"));
    if let Ok(v) = std::env::var("APPDATA") {
        if !v.is_empty() {
            roots.push(PathBuf::from(v).join("XXMI Launcher"));
        }
    }
    if let Ok(v) = std::env::var("LOCALAPPDATA") {
        if !v.is_empty() {
            roots.push(PathBuf::from(v).join("XXMI Launcher"));
        }
    }

    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for r in roots {
        let key = r.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            unique.push(r);
        }
    }
    unique
}

pub fn find_xxmi_root(mods_dir: &str, configured_root: &str) -> Option<PathBuf> {
    for root in candidate_xxmi_roots(mods_dir, configured_root) {
        if root
            .join("Resources")
            .join("Bin")
            .join("XXMI Launcher.exe")
            .is_file()
            || root.join("WWMI").join("d3dx.ini").is_file()
        {
            return Some(root);
        }
    }
    None
}

pub fn has_live_buffer_extension(d3d11_dll: &Path) -> bool {
    if !d3d11_dll.is_file() {
        return false;
    }
    let Ok(blob) = fs::read(d3d11_dll) else {
        return false;
    };
    blob.windows(8).any(|w| w == b"EAILIVE2")
        || blob.windows(21).any(|w| w == b"EaiPreviewIniVariable")
}

#[derive(Debug, Clone, Serialize)]
pub struct WwmiStatus {
    pub ready: bool,
    pub xxmi_root: String,
    pub launcher_exe: String,
    pub mods_dir: String,
    pub game_folder: String,
    pub xxmi_version: String,
    pub wwmi_version: String,
    pub process_timeout: i64,
    pub unsafe_mode: bool,
    pub live_buffer_dll: bool,
    pub active_mods: Vec<String>,
    pub summary: String,
}

pub fn inspect_wwmi_status(mods_dir: &str, configured_root: &str) -> WwmiStatus {
    let Some(root) = find_xxmi_root(mods_dir, configured_root) else {
        return WwmiStatus {
            ready: false,
            xxmi_root: String::new(),
            launcher_exe: String::new(),
            mods_dir: mods_dir.to_string(),
            game_folder: String::new(),
            xxmi_version: String::new(),
            wwmi_version: String::new(),
            process_timeout: 0,
            unsafe_mode: false,
            live_buffer_dll: false,
            active_mods: Vec::new(),
            summary: "還沒有 XXMI Launcher。按右邊的「首次設定…」可以自動下載。".to_string(),
        };
    };

    let launcher_exe = root.join("Resources").join("Bin").join("XXMI Launcher.exe");
    let wwmi_dir = root.join("WWMI");
    let resolved_mods = if !mods_dir.is_empty() && Path::new(mods_dir).is_dir() {
        PathBuf::from(mods_dir)
    } else {
        wwmi_dir.join("Mods")
    };
    let d3d11_dll = wwmi_dir.join("d3d11.dll");
    let cfg_path = root.join("XXMI Launcher Config.json");

    let mut xxmi_ver = String::new();
    let mut wwmi_ver = String::new();
    let mut game_folder = String::new();
    let mut timeout: i64 = 30;
    let mut unsafe_mode = false;

    if cfg_path.is_file() {
        if let Ok(raw) = fs::read_to_string(&cfg_path) {
            if let Ok(cfg) = serde_json::from_str::<serde_json::Value>(&raw) {
                xxmi_ver = cfg
                    .pointer("/Packages/packages/XXMI/deployed_version")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                wwmi_ver = cfg
                    .pointer("/Packages/packages/WWMI/deployed_version")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                game_folder = cfg
                    .pointer("/Importers/WWMI/Importer/game_folder")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                timeout = cfg
                    .pointer("/Importers/WWMI/Importer/process_timeout")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(30);
                unsafe_mode = cfg
                    .pointer("/Importers/WWMI/Migoto/unsafe_mode")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            }
        }
    }

    let mut active_mods = Vec::new();
    if resolved_mods.is_dir() {
        if let Ok(rd) = fs::read_dir(&resolved_mods) {
            let mut dirs: Vec<String> = rd
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| p.is_dir())
                .filter_map(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string())
                })
                .filter(|name| name.starts_with("WuWaBodyAnim") && !name.starts_with("DISABLED_"))
                .collect();
            dirs.sort();
            active_mods = dirs;
        }
    }

    let live_dll = has_live_buffer_extension(&d3d11_dll);
    let ready = launcher_exe.is_file() && d3d11_dll.is_file() && wwmi_dir.join("d3dx.ini").is_file();
    let ver_tag = format!(
        "XXMI {} / WWMI {}",
        if xxmi_ver.is_empty() { "?" } else { &xxmi_ver },
        if wwmi_ver.is_empty() { "?" } else { &wwmi_ver }
    );
    let live_tag = if live_dll { "｜支援免 F10 熱更新" } else { "" };
    let mod_tag = if active_mods.is_empty() {
        "｜尚無啟用動畫模組".to_string()
    } else {
        format!("｜啟用模組：{}", active_mods.join(", "))
    };
    let summary = if ready {
        format!("載入器就緒（{ver_tag}{live_tag}{mod_tag}）")
    } else {
        "已找到 XXMI Launcher，但還沒安裝 WWMI。按「首次設定…」照步驟完成。".to_string()
    };

    WwmiStatus {
        ready,
        xxmi_root: root.to_string_lossy().into_owned(),
        launcher_exe: if launcher_exe.is_file() {
            launcher_exe.to_string_lossy().into_owned()
        } else {
            String::new()
        },
        mods_dir: resolved_mods.to_string_lossy().into_owned(),
        game_folder,
        xxmi_version: xxmi_ver,
        wwmi_version: wwmi_ver,
        process_timeout: timeout,
        unsafe_mode,
        live_buffer_dll: live_dll,
        active_mods,
        summary,
    }
}

pub fn spawn_detached(exe: &Path, args: &[&str]) -> Result<()> {
    let parent = exe.parent().unwrap_or_else(|| Path::new("."));
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(parent)
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    match cmd.spawn() {
        Ok(_) => Ok(()),
        Err(err) if err.raw_os_error() == Some(740) => {
            let op_w = to_wide("runas");
            let file_w = to_wide(&exe.to_string_lossy());
            let dir_w = to_wide(&parent.to_string_lossy());
            let arg_joined = args
                .iter()
                .map(|a| {
                    if a.contains(' ') {
                        format!("\"{a}\"")
                    } else {
                        (*a).to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            let arg_w = if args.is_empty() {
                None
            } else {
                Some(to_wide(&arg_joined))
            };
            let rc = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    op_w.as_ptr(),
                    file_w.as_ptr(),
                    arg_w
                        .as_ref()
                        .map(|v| v.as_ptr())
                        .unwrap_or(std::ptr::null()),
                    dir_w.as_ptr(),
                    1,
                )
            };
            if rc <= 32 {
                if rc == 5 {
                    bail!("已取消系統管理員權限（UAC）確認，未啟動 XXMI Launcher。");
                }
                bail!("以系統管理員權限啟動 XXMI Launcher 失敗（錯誤碼：{rc}）。");
            }
            Ok(())
        }
        Err(err) => Err(err.into()),
    }
}

pub fn launch_game_with_wwmi(mods_dir: &str, configured_root: &str) -> Result<String> {
    let st = inspect_wwmi_status(mods_dir, configured_root);
    if !st.ready || st.launcher_exe.is_empty() {
        bail!("{}", st.summary);
    }
    spawn_detached(Path::new(&st.launcher_exe), &["--nogui", "--xxmi", "WWMI"])?;
    Ok(format!(
        "已呼叫 XXMI 載入器啟動《鳴潮》（WWMI {}，超時等待 {} 秒）…",
        st.wwmi_version, st.process_timeout
    ))
}

pub fn open_xxmi_gui(mods_dir: &str, configured_root: &str) -> Result<String> {
    let st = inspect_wwmi_status(mods_dir, configured_root);
    if st.launcher_exe.is_empty() {
        bail!("{}", st.summary);
    }
    spawn_detached(Path::new(&st.launcher_exe), &[])?;
    Ok(format!("已開啟 XXMI Launcher 設定視窗（{}）。", st.launcher_exe))
}

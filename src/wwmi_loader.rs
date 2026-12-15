use crate::deps::app_root_dir;
use crate::diag;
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

fn push_unique_path(roots: &mut Vec<PathBuf>, seen: &mut HashSet<String>, p: PathBuf) {
    let key = p.to_string_lossy().to_ascii_lowercase();
    if !key.is_empty() && seen.insert(key) {
        roots.push(p);
    }
}

/// Launcher executable that belongs to `root`. Only looks inside `root`: a fallback to
/// some other install would make every candidate root "have" a launcher, so the first
/// (possibly nonexistent) candidate would be reported as the XXMI root and WWMI would
/// then be searched in the wrong place. Other install locations are covered by
/// `candidate_xxmi_roots`.
pub fn find_launcher_exe(root: &Path) -> Option<PathBuf> {
    [
        root.join("Resources").join("Bin").join("XXMI Launcher.exe"),
        root.join("XXMI Launcher.exe"),
        root.join("XXMI Launcher")
            .join("Resources")
            .join("Bin")
            .join("XXMI Launcher.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

fn is_wwmi_dir(dir: &Path) -> bool {
    dir.join("d3dx.ini").is_file() || (dir.join("Core").is_dir() && dir.join("Mods").is_dir())
}

/// Normalize a user-picked folder into `(xxmi_root_opt, explicit_mods_dir_opt)`.
/// Accepts XXMI Launcher root, child folders (`Resources` / `Bin`), wrapper folders
/// (e.g. `E:\XXMI`), standalone `WWMI` folders, or `WWMI\Mods` directly.
pub fn normalize_xxmi_selection(picked: &Path) -> Option<(Option<PathBuf>, Option<PathBuf>)> {
    // 1. Standard XXMI root (contains Resources\Bin\XXMI Launcher.exe)
    if picked
        .join("Resources")
        .join("Bin")
        .join("XXMI Launcher.exe")
        .is_file()
    {
        let mods = if is_wwmi_dir(&picked.join("WWMI")) {
            Some(picked.join("WWMI").join("Mods"))
        } else {
            picked
                .parent()
                .map(|p| p.join("WWMI"))
                .filter(|w| is_wwmi_dir(w))
                .map(|w| w.join("Mods"))
        };
        return Some((Some(picked.to_path_buf()), mods));
    }

    // 2. Child folder inside XXMI root (e.g. Resources or Resources\Bin)
    let mut cur = picked.parent();
    for _ in 0..3 {
        if let Some(anc) = cur {
            if anc
                .join("Resources")
                .join("Bin")
                .join("XXMI Launcher.exe")
                .is_file()
            {
                let mods = if is_wwmi_dir(&anc.join("WWMI")) {
                    Some(anc.join("WWMI").join("Mods"))
                } else {
                    None
                };
                return Some((Some(anc.to_path_buf()), mods));
            }
            cur = anc.parent();
        } else {
            break;
        }
    }

    // 2b. Flat portable folder directly containing XXMI Launcher.exe
    if picked.join("XXMI Launcher.exe").is_file() {
        let mods = if is_wwmi_dir(&picked.join("WWMI")) {
            Some(picked.join("WWMI").join("Mods"))
        } else {
            picked
                .parent()
                .map(|p| p.join("WWMI"))
                .filter(|w| is_wwmi_dir(w))
                .map(|w| w.join("Mods"))
        };
        return Some((Some(picked.to_path_buf()), mods));
    }

    // 3. Parent wrapper folder (e.g. E:\XXMI containing XXMI Launcher\ or WWMI\)
    let child_launcher = picked.join("XXMI Launcher");
    let has_child_launcher = child_launcher
        .join("Resources")
        .join("Bin")
        .join("XXMI Launcher.exe")
        .is_file()
        || child_launcher.join("XXMI Launcher.exe").is_file();
    if has_child_launcher || is_wwmi_dir(&picked.join("WWMI")) {
        let root_opt = if has_child_launcher {
            Some(child_launcher)
        } else {
            None
        };
        let mods_opt = if is_wwmi_dir(&picked.join("WWMI")) {
            Some(picked.join("WWMI").join("Mods"))
        } else {
            None
        };
        return Some((root_opt, mods_opt));
    }

    // 4. Direct WWMI folder (contains d3dx.ini or Core + Mods)
    if is_wwmi_dir(picked) {
        let root_opt = picked
            .parent()
            .and_then(|p| {
                if p.join("Resources")
                    .join("Bin")
                    .join("XXMI Launcher.exe")
                    .is_file()
                {
                    Some(p.to_path_buf())
                } else if p
                    .join("XXMI Launcher")
                    .join("Resources")
                    .join("Bin")
                    .join("XXMI Launcher.exe")
                    .is_file()
                {
                    Some(p.join("XXMI Launcher"))
                } else {
                    None
                }
            });
        return Some((root_opt, Some(picked.join("Mods"))));
    }

    // 5. Direct WWMI\Mods folder
    if picked
        .parent()
        .map(is_wwmi_dir)
        .unwrap_or(false)
    {
        let wwmi = picked.parent().unwrap();
        let root_opt = wwmi.parent().and_then(|p| {
            if p.join("Resources")
                .join("Bin")
                .join("XXMI Launcher.exe")
                .is_file()
            {
                Some(p.to_path_buf())
            } else if p
                .join("XXMI Launcher")
                .join("Resources")
                .join("Bin")
                .join("XXMI Launcher.exe")
                .is_file()
            {
                Some(p.join("XXMI Launcher"))
            } else {
                None
            }
        });
        return Some((root_opt, Some(picked.to_path_buf())));
    }

    None
}

pub fn candidate_xxmi_roots(mods_dir: &str, configured_root: &str) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();

    if !configured_root.is_empty() {
        push_unique_path(&mut roots, &mut seen, PathBuf::from(configured_root));
    }
    if !mods_dir.is_empty() {
        let mp = Path::new(mods_dir);
        if let Some(p2) = mp.parent().and_then(|p| p.parent()) {
            push_unique_path(&mut roots, &mut seen, p2.to_path_buf());
        }
        if let Some(p1) = mp.parent() {
            push_unique_path(&mut roots, &mut seen, p1.to_path_buf());
        }
    }
    push_unique_path(
        &mut roots,
        &mut seen,
        app_root_dir().join("tools").join("XXMI-Launcher"),
    );
    if let Ok(cwd) = std::env::current_dir() {
        push_unique_path(&mut roots, &mut seen, cwd.join("tools").join("XXMI-Launcher"));
    }
    if let Ok(v) = std::env::var("APPDATA") {
        if !v.is_empty() {
            push_unique_path(&mut roots, &mut seen, PathBuf::from(v).join("XXMI Launcher"));
        }
    }
    if let Ok(v) = std::env::var("LOCALAPPDATA") {
        if !v.is_empty() {
            let vp = PathBuf::from(&v);
            push_unique_path(&mut roots, &mut seen, vp.join("XXMI Launcher"));
            push_unique_path(
                &mut roots,
                &mut seen,
                vp.join("Programs").join("XXMI Launcher"),
            );
        }
    }

    for drive in 'C'..='Z' {
        let root_drv = format!("{drive}:\\");
        if Path::new(&root_drv).is_dir() {
            let dp = PathBuf::from(&root_drv);
            push_unique_path(&mut roots, &mut seen, dp.join("XXMI Launcher"));
            push_unique_path(&mut roots, &mut seen, dp.join("XXMI").join("XXMI Launcher"));
            push_unique_path(&mut roots, &mut seen, dp.join("XXMI"));
            push_unique_path(&mut roots, &mut seen, dp.join("Games").join("XXMI Launcher"));
            push_unique_path(&mut roots, &mut seen, dp.join("Tools").join("XXMI Launcher"));
        }
    }

    roots
}

pub fn find_xxmi_root(mods_dir: &str, configured_root: &str) -> Option<PathBuf> {
    for root in candidate_xxmi_roots(mods_dir, configured_root) {
        if find_launcher_exe(&root).is_some()
            || is_wwmi_dir(&root.join("WWMI"))
            || root.join("d3dx.ini").is_file()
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
    pub wwmi_dir: String,
    pub mods_dir: String,
    pub game_folder: String,
    pub xxmi_version: String,
    pub wwmi_version: String,
    pub process_timeout: i64,
    pub unsafe_mode: bool,
    pub live_buffer_dll: bool,
    pub active_mods: Vec<String>,
    pub summary: String,
    pub diagnostic_hint: String,
}

fn find_config_path(root: &Path) -> Option<PathBuf> {
    let mut cands = vec![root.join("XXMI Launcher Config.json")];
    if let Some(p) = root.parent() {
        cands.push(p.join("XXMI Launcher Config.json"));
    }
    if let Ok(app) = std::env::var("APPDATA") {
        if !app.is_empty() {
            cands.push(PathBuf::from(app).join("XXMI Launcher").join("XXMI Launcher Config.json"));
        }
    }
    cands.into_iter().find(|p| p.is_file())
}

pub fn inspect_wwmi_status(mods_dir: &str, configured_root: &str) -> WwmiStatus {
    let Some(root) = find_xxmi_root(mods_dir, configured_root) else {
        return WwmiStatus {
            ready: false,
            xxmi_root: String::new(),
            launcher_exe: String::new(),
            wwmi_dir: String::new(),
            mods_dir: mods_dir.to_string(),
            game_folder: String::new(),
            xxmi_version: String::new(),
            wwmi_version: String::new(),
            process_timeout: 0,
            unsafe_mode: false,
            live_buffer_dll: false,
            active_mods: Vec::new(),
            summary: "還沒有 XXMI Launcher。按左邊的「首次設定精靈…」可以自動下載。".to_string(),
            diagnostic_hint: "未能自動找到 XXMI Launcher，請按「手動選 XXMI / WWMI 資料夾…」指定位置。".to_string(),
        };
    };

    let launcher_exe = find_launcher_exe(&root);
    let cfg_path_opt = find_config_path(&root);
    let cfg_dir = cfg_path_opt
        .as_ref()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf());

    let mut xxmi_ver = String::new();
    let mut wwmi_ver = String::new();
    let mut game_folder = String::new();
    let mut importer_folder = String::new();
    let mut timeout: i64 = 30;
    let mut unsafe_mode = false;

    if let Some(cfg_path) = &cfg_path_opt {
        if let Ok(raw) = fs::read_to_string(cfg_path) {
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
                importer_folder = cfg
                    .pointer("/Importers/WWMI/Importer/importer_folder")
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

    // Build ordered WWMI package directory candidates
    let mut wwmi_cands: Vec<PathBuf> = Vec::new();
    let mut wwmi_seen = HashSet::new();
    if !mods_dir.is_empty() {
        let mp = Path::new(mods_dir);
        if is_wwmi_dir(mp) {
            push_unique_path(&mut wwmi_cands, &mut wwmi_seen, mp.to_path_buf());
        }
        if let Some(par) = mp.parent() {
            if is_wwmi_dir(par) || par.join("Core").is_dir() {
                push_unique_path(&mut wwmi_cands, &mut wwmi_seen, par.to_path_buf());
            }
        }
    }
    let trimmed_imp = importer_folder.trim().trim_end_matches(['/', '\\']);
    if !trimmed_imp.is_empty() {
        let imp_p = Path::new(trimmed_imp);
        if imp_p.is_absolute() {
            push_unique_path(&mut wwmi_cands, &mut wwmi_seen, imp_p.to_path_buf());
        } else {
            if let Some(cd) = &cfg_dir {
                push_unique_path(&mut wwmi_cands, &mut wwmi_seen, cd.join(imp_p));
            }
            push_unique_path(&mut wwmi_cands, &mut wwmi_seen, root.join(imp_p));
        }
    }
    push_unique_path(&mut wwmi_cands, &mut wwmi_seen, root.join("WWMI"));
    if root.join("d3dx.ini").is_file() {
        push_unique_path(&mut wwmi_cands, &mut wwmi_seen, root.clone());
    }
    if let Some(par) = root.parent() {
        push_unique_path(&mut wwmi_cands, &mut wwmi_seen, par.join("WWMI"));
    }
    if let Ok(app) = std::env::var("APPDATA") {
        if !app.is_empty() {
            push_unique_path(
                &mut wwmi_cands,
                &mut wwmi_seen,
                PathBuf::from(app).join("XXMI Launcher").join("WWMI"),
            );
        }
    }

    let wwmi_dir = wwmi_cands
        .iter()
        .find(|d| d.join("d3dx.ini").is_file() || d.join("Core").is_dir())
        .cloned()
        .unwrap_or_else(|| wwmi_cands.first().cloned().unwrap_or_else(|| root.join("WWMI")));

    let resolved_mods = if !mods_dir.is_empty()
        && Path::new(mods_dir).is_dir()
        && (wwmi_dir.join("Mods") == Path::new(mods_dir)
            || Path::new(mods_dir)
                .parent()
                .map(|p| p.join("d3dx.ini").is_file())
                .unwrap_or(false)
            || !wwmi_dir.join("d3dx.ini").is_file())
    {
        PathBuf::from(mods_dir)
    } else {
        wwmi_dir.join("Mods")
    };

    // Locate 3DMigoto / XXMI loader DLL across WWMI dir, XXMI package dir, config dir & AppData
    let mut dll_cands = vec![
        wwmi_dir.join("d3d11.dll"),
        root.join("XXMI").join("d3d11.dll"),
        root.join("XXMI").join("3dmloader.dll"),
    ];
    if let Some(cd) = &cfg_dir {
        dll_cands.push(cd.join("XXMI").join("d3d11.dll"));
    }
    if let Some(wp) = wwmi_dir.parent() {
        dll_cands.push(wp.join("XXMI").join("d3d11.dll"));
    }
    if let Ok(app) = std::env::var("APPDATA") {
        if !app.is_empty() {
            dll_cands.push(
                PathBuf::from(app)
                    .join("XXMI Launcher")
                    .join("XXMI")
                    .join("d3d11.dll"),
            );
        }
    }
    let found_dll = dll_cands.into_iter().find(|p| p.is_file());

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

    let live_dll = found_dll
        .as_deref()
        .map(has_live_buffer_extension)
        .unwrap_or(false);
    let has_wwmi_pkg = wwmi_dir.join("d3dx.ini").is_file()
        || (wwmi_dir.join("Core").is_dir() && !wwmi_ver.is_empty());
    let has_migoto = found_dll.is_some() || !xxmi_ver.is_empty() || !wwmi_ver.is_empty();
    let ready = has_wwmi_pkg && has_migoto;

    let diagnostic_hint = if ready {
        String::new()
    } else {
        let checked_list = wwmi_cands
            .iter()
            .take(4)
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(" | ");
        let hint = format!(
            "已檢查 WWMI 候選路徑：{}（d3dx.ini={}，migoto_dll={}，config_wwmi='{}'）",
            checked_list,
            wwmi_dir.join("d3dx.ini").is_file(),
            found_dll.is_some(),
            wwmi_ver
        );
        diag::info("WWMI", &hint);
        hint
    };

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
        "已找到 XXMI Launcher，但尚未偵測到 WWMI（請按「首次設定精靈…」檢查或手動選取 WWMI 資料夾）。"
            .to_string()
    };

    WwmiStatus {
        ready,
        xxmi_root: root.to_string_lossy().into_owned(),
        launcher_exe: launcher_exe
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        wwmi_dir: wwmi_dir.to_string_lossy().into_owned(),
        mods_dir: resolved_mods.to_string_lossy().into_owned(),
        game_folder,
        xxmi_version: xxmi_ver,
        wwmi_version: wwmi_ver,
        process_timeout: timeout,
        unsafe_mode,
        live_buffer_dll: live_dll,
        active_mods,
        summary,
        diagnostic_hint,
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
    if !st.ready {
        bail!("{}", st.summary);
    }
    if st.launcher_exe.is_empty() {
        // WWMI alone (e.g. only the WWMI folder was picked) is "ready" but cannot launch.
        bail!("未能自動找到 XXMI Launcher，請按「手動選 XXMI / WWMI 資料夾…」指定位置。");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wai_wwmi_test_{}_{}_{:?}",
            tag,
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn launcher_exe_is_only_found_inside_the_given_root() {
        let base = mk_temp_dir("launcher_scope");
        let real = base.join("XXMI Launcher");
        let bin = real.join("Resources").join("Bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("XXMI Launcher.exe"), b"x").unwrap();

        let found = find_launcher_exe(&real).expect("launcher inside root");
        assert!(found.starts_with(&real));
        // The wrapper folder (e.g. E:\XXMI) resolves to its child launcher.
        assert!(find_launcher_exe(&base).unwrap().starts_with(&real));
        // A root with no launcher must not borrow one from another install.
        assert!(find_launcher_exe(&base.join("tools").join("XXMI-Launcher")).is_none());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn pre_first_launch_wwmi_with_xxmi_pkg_dll_is_ready() {
        let root = mk_temp_dir("pre_launch");
        fs::create_dir_all(root.join("Resources").join("Bin")).unwrap();
        fs::write(root.join("Resources").join("Bin").join("XXMI Launcher.exe"), b"MZ").unwrap();
        fs::create_dir_all(root.join("XXMI")).unwrap();
        fs::write(root.join("XXMI").join("d3d11.dll"), b"MZ").unwrap();
        fs::create_dir_all(root.join("WWMI").join("Mods")).unwrap();
        fs::write(root.join("WWMI").join("d3dx.ini"), b"[Loader]").unwrap();
        fs::write(
            root.join("XXMI Launcher Config.json"),
            r#"{"Packages":{"packages":{"XXMI":{"deployed_version":"1.4.6"},"WWMI":{"deployed_version":"1.2.2"}}},"Importers":{"WWMI":{"Importer":{"importer_folder":"WWMI/","game_folder":"E:/Game"}}}}"#,
        )
        .unwrap();

        let st = inspect_wwmi_status("", &root.to_string_lossy());
        assert!(st.ready, "WWMI installed before first launch should be ready: {st:?}");
        assert_eq!(st.wwmi_version, "1.2.2");
        assert_eq!(PathBuf::from(&st.mods_dir), root.join("WWMI").join("Mods"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn custom_importer_folder_and_sibling_wwmi_are_detected() {
        let base = mk_temp_dir("sibling");
        let launcher_root = base.join("XXMI Launcher");
        let custom_wwmi = base.join("CustomWWMI");
        fs::create_dir_all(launcher_root.join("Resources").join("Bin")).unwrap();
        fs::write(launcher_root.join("Resources").join("Bin").join("XXMI Launcher.exe"), b"MZ").unwrap();
        fs::create_dir_all(launcher_root.join("XXMI")).unwrap();
        fs::write(launcher_root.join("XXMI").join("3dmloader.dll"), b"MZ").unwrap();
        fs::create_dir_all(custom_wwmi.join("Mods")).unwrap();
        fs::write(custom_wwmi.join("d3dx.ini"), b"[Loader]").unwrap();
        let cfg = serde_json::json!({
            "Packages": {"packages": {"XXMI": {"deployed_version": "1.4.6"}, "WWMI": {"deployed_version": "1.2.2"}}},
            "Importers": {"WWMI": {"Importer": {"importer_folder": custom_wwmi.to_string_lossy(), "game_folder": "E:/WuWa"}}}
        });
        fs::write(
            launcher_root.join("XXMI Launcher Config.json"),
            serde_json::to_string(&cfg).unwrap(),
        )
        .unwrap();

        let st = inspect_wwmi_status("", &launcher_root.to_string_lossy());
        assert!(st.ready, "Custom importer_folder should be detected: {st:?}");
        assert_eq!(PathBuf::from(&st.wwmi_dir), custom_wwmi);
        assert_eq!(PathBuf::from(&st.mods_dir), custom_wwmi.join("Mods"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn normalize_xxmi_selection_accepts_parent_child_and_wwmi_mods() {
        let base = mk_temp_dir("norm");
        let launcher_root = base.join("XXMI Launcher");
        let bin_dir = launcher_root.join("Resources").join("Bin");
        let wwmi = base.join("XXMI Launcher").join("WWMI");
        let mods = wwmi.join("Mods");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::write(bin_dir.join("XXMI Launcher.exe"), b"MZ").unwrap();
        fs::create_dir_all(&mods).unwrap();
        fs::write(wwmi.join("d3dx.ini"), b"[Loader]").unwrap();

        // Wrapper parent
        let (r1, m1) = normalize_xxmi_selection(&base).unwrap();
        assert_eq!(r1.as_deref(), Some(launcher_root.as_path()));
        assert!(m1.is_none());

        // Child Bin dir
        let (r2, m2) = normalize_xxmi_selection(&bin_dir).unwrap();
        assert_eq!(r2.as_deref(), Some(launcher_root.as_path()));
        assert_eq!(m2.as_deref(), Some(mods.as_path()));

        // Direct WWMI dir
        let (r3, m3) = normalize_xxmi_selection(&wwmi).unwrap();
        assert_eq!(r3.as_deref(), Some(launcher_root.as_path()));
        assert_eq!(m3.as_deref(), Some(mods.as_path()));

        // Direct WWMI\Mods dir
        let (r4, m4) = normalize_xxmi_selection(&mods).unwrap();
        assert_eq!(r4.as_deref(), Some(launcher_root.as_path()));
        assert_eq!(m4.as_deref(), Some(mods.as_path()));

        let _ = fs::remove_dir_all(&base);
    }
}

use crate::bgm::{BgmController, BgmKeyEvent, BgmStatus, KeySyncPoller};
use crate::deps;
use crate::diag;
use crate::embedded;
use crate::face_morph::shared_emotion_presets;
use crate::fmodel_char::PART_KINDS;
use crate::interaction::{
    create_voice_pack, ensure_sounds_folders, export_voice_packs_zip, import_audio_file_to_slot,
    import_voice_pack_zip, list_audio_assets, ClimaxStatus, InteractionAudioEngine,
};
use crate::library::{Library, PairCalibration, PartnerConfigEntry};
use crate::no_dither;
use crate::voice_preset::{
    clamp_loop_sec, clip_duration_sec, default_search_dirs, install_default_clips, list_catalog,
    pick_clip_file, resolve_clip_path, VoiceLoopPlayer, VoiceLoopStatus,
};
use crate::paired::INTERACTION_PRESETS;
use crate::preview::{build_preview_payload, PreviewRequest};
use crate::wwmi_loader;
use crate::wwmi_mod_import::{guess_base_character, mod_options, open_mod};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::WindowBuilderExtWindows;
use tao::window::{Icon, WindowBuilder, WindowId};
use wry::http::{header, Method, Request, Response, StatusCode};
use wry::{RequestAsyncResponder, WebContext, WebView, WebViewBuilder};

const OVERLAY_WIDTH: f64 = 440.0;
const OVERLAY_HEIGHT: f64 = 625.0;
const OVERLAY_COLLAPSED_HEIGHT: f64 = 48.0;
const APP_ICON_PNG: &[u8] = include_bytes!("../ui/icon_64.png");

fn load_window_icon() -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(APP_ICON_PNG));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let buf_len = reader.output_buffer_size()?;
    let mut raw = vec![0u8; buf_len];
    let info = reader.next_frame(&mut raw).ok()?;
    let bytes = &raw[..info.buffer_size()];
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    Icon::from_rgba(bytes.to_vec(), info.width, info.height).ok()
}

#[derive(Debug, Clone)]
enum UserEvent {
    ToggleOverlay,
    HideOverlay,
    SetOverlayCollapsed(bool),
    DragOverlay,
    SetTitles(String, String),
    PushJs(String),
    BgmKey(BgmKeyEvent),
    ClimaxTick(ClimaxStatus),
    QuitApp,
}

struct AppState {
    lib: Library,
    bgm: BgmController,
    key_sync: KeySyncPoller,
    sfx: InteractionAudioEngine,
    voice_loop: VoiceLoopPlayer,
}

impl AppState {
    fn open(proxy: EventLoopProxy<UserEvent>) -> Result<Self> {
        let lib = Library::open(None, None)?;
        let bgm = BgmController::new(lib.settings.bgm_volume);
        let initial_sync = lib.settings.bgm_sync_keys;
        let initial_no_numpad = lib.settings.no_numpad_mode;
        let p_key = proxy.clone();
        let key_sync = KeySyncPoller::start(initial_sync, initial_no_numpad, move |ev| {
            let _ = p_key.send_event(UserEvent::BgmKey(ev));
        });
        let sfx_cfg = lib.interaction_audio_config(
            matches!(lib.settings.attach_mode.as_str(), "mouth" | "chest_mouth"),
            !lib.partners_of(&lib.settings.character).is_empty(),
        );
        let p_tick = proxy;
        let sfx = InteractionAudioEngine::start(sfx_cfg, move |st| {
            let _ = p_tick.send_event(UserEvent::ClimaxTick(st));
        });
        if let Ok(sounds) = ensure_sounds_folders(&lib.data_dir) {
            let _ = install_default_clips(&sounds, &default_search_dirs(&lib.app_root));
        }
        Ok(Self {
            lib,
            bgm,
            key_sync,
            sfx,
            voice_loop: VoiceLoopPlayer::new(),
        })
    }

    fn sync_sfx(&self) {
        let mouth_active = matches!(
            self.lib.settings.attach_mode.as_str(),
            "mouth" | "chest_mouth"
        );
        let has_contact = !self
            .lib
            .partners_of(&self.lib.settings.character)
            .is_empty();
        self.sfx
            .update_config(self.lib.interaction_audio_config(mouth_active, has_contact));
    }
}

fn sounds_dir_of(lib: &Library) -> Result<PathBuf> {
    let sounds = ensure_sounds_folders(&lib.data_dir)?;
    let _ = install_default_clips(&sounds, &default_search_dirs(&lib.app_root));
    Ok(sounds)
}

fn apply_voice_preset_request(st: &mut AppState, body: &serde_json::Value) -> Result<()> {
    if let Some(v) = body.get("preset").and_then(|v| v.as_str()) {
        if crate::voice_preset::preset_by_id(v).is_none() {
            bail!("未知的語音預設：{v}");
        }
        st.lib.settings.voice_preset = v.to_string();
    }
    if let Some(v) = body.get("clip").and_then(|v| v.as_str()) {
        st.lib.settings.voice_preset_clip = v.to_string();
    }
    if let Some(v) = body.get("loop_sec").and_then(|v| v.as_f64()) {
        st.lib.settings.voice_loop_sec = if v.is_finite() { v.max(0.0) } else { 0.0 };
    }
    Ok(())
}

fn resolved_voice_clip(st: &AppState) -> Result<(String, String, PathBuf, f64)> {
    let sounds = sounds_dir_of(&st.lib)?;
    let catalog = list_catalog(&sounds)?;
    let preset = if crate::voice_preset::preset_by_id(&st.lib.settings.voice_preset).is_some() {
        st.lib.settings.voice_preset.clone()
    } else {
        "oral".to_string()
    };
    let clip = pick_clip_file(&catalog, &preset, &st.lib.settings.voice_preset_clip)
        .ok_or_else(|| anyhow!("這個預設還沒有可播放的語音檔"))?;
    let path = resolve_clip_path(&sounds, &preset, &clip)?;
    let duration = clip_duration_sec(&path).unwrap_or(0.0);
    Ok((preset, clip, path, duration))
}

fn resolved_voice_loop_sec(st: &AppState) -> Result<f64> {
    let (_, _, _, duration) = resolved_voice_clip(st)?;
    Ok(clamp_loop_sec(st.lib.settings.voice_loop_sec, duration))
}

fn start_voice_preset_loop(st: &mut AppState) -> Result<()> {
    let (preset, clip, path, duration) = resolved_voice_clip(st)?;
    let loop_sec = clamp_loop_sec(st.lib.settings.voice_loop_sec, duration);
    st.lib.settings.voice_preset = preset.clone();
    st.lib.settings.voice_preset_clip = clip.clone();
    st.lib.settings.voice_loop_sec = loop_sec;
    st.voice_loop.play(
        &path,
        &preset,
        &clip,
        loop_sec,
        st.lib.settings.voice_vol.clamp(0, 100),
        duration,
    );
    Ok(())
}

fn voice_preset_payload(st: &AppState) -> Result<serde_json::Value> {
    let sounds = sounds_dir_of(&st.lib)?;
    let catalog = list_catalog(&sounds)?;
    let status = st.voice_loop.status();
    Ok(serde_json::json!({
        "catalog": catalog,
        "status": status,
        "preset": st.lib.settings.voice_preset,
        "clip": st.lib.settings.voice_preset_clip,
        "loop_sec": st.lib.settings.voice_loop_sec,
        "voice_vol": st.lib.settings.voice_vol,
    }))
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn push_event(proxy: &EventLoopProxy<UserEvent>, val: serde_json::Value) {
    if let Ok(json_s) = serde_json::to_string(&val) {
        let script = format!("window.__WAI_PUSH&&window.__WAI_PUSH({json_s});");
        let _ = proxy.send_event(UserEvent::PushJs(script));
    }
}

fn push_progress(proxy: &EventLoopProxy<UserEvent>, text: &str) {
    diag::info("PROGRESS", text);
    push_event(
        proxy,
        serde_json::json!({ "type": "progress", "text": text }),
    );
}

fn push_state(proxy: &EventLoopProxy<UserEvent>) {
    push_event(proxy, serde_json::json!({ "type": "state" }));
}

fn push_bgm(proxy: &EventLoopProxy<UserEvent>, bgm: &BgmStatus) {
    push_event(proxy, serde_json::json!({ "type": "bgm", "bgm": bgm }));
}

// ---------- Native Win32 Dialogs & Shell ----------

#[cfg(target_os = "windows")]
mod win32 {
    use super::*;

    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const BIF_RETURNONLYFSDIRS: u32 = 0x0000_0001;
    const BIF_NEWDIALOGSTYLE: u32 = 0x0000_0040;
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const VK_NUMPAD0: u32 = 0x60;
    const VK_KEY_0: u32 = 0x30;
    const WM_HOTKEY: u32 = 0x0312;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: isize,
        h_instance: isize,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: isize,
        lp_template_name: *const u16,
        pv_reserved: *mut core::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: isize,
        pidl_root: *const core::ffi::c_void,
        psz_display_name: *mut u16,
        lpsz_title: *const u16,
        ul_flags: u32,
        lpfn: isize,
        lparam: isize,
        i_image: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
        l_private: u32,
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
        fn GetSaveFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHBrowseForFolderW(lpbi: *mut BrowseInfoW) -> *mut core::ffi::c_void;
        fn SHGetPathFromIDListW(pidl: *const core::ffi::c_void, psz_path: *mut u16) -> i32;
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *const core::ffi::c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(pv: *mut core::ffi::c_void);
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(hwnd: isize, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: isize, id: i32) -> i32;
        fn GetMessageW(lp_msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
    }

    fn build_filter(pairs: &[(String, &str)]) -> Vec<u16> {
        let mut w = Vec::new();
        for (label, spec) in pairs {
            w.extend(OsStr::new(label).encode_wide());
            w.push(0);
            w.extend(OsStr::new(spec).encode_wide());
            w.push(0);
        }
        w.push(0);
        w
    }

    /// `labels` maps the Chinese dialog strings below to the UI language (see
    /// `DIALOG_STRINGS` in ui/i18n.js); missing entries stay Chinese.
    pub fn pick_file(kind: &str, labels: &serde_json::Value) -> Option<String> {
        let loc = |zh: &str| labels.get(zh).and_then(|v| v.as_str()).unwrap_or(zh).to_string();
        let (title, filters, save, def_ext): (&str, &[(&str, &str)], bool, &str) = match kind {
            "motion" => (
                "選擇動作檔案 (VMD / FBX / GLB / GLTF)",
                &[
                    ("動作檔案 (*.vmd;*.fbx;*.glb;*.gltf)", "*.vmd;*.fbx;*.glb;*.gltf"),
                    ("VMD 動作 (*.vmd)", "*.vmd"),
                    ("FBX 動作 (*.fbx)", "*.fbx"),
                    ("glTF / GLB 動作 (*.glb;*.gltf)", "*.glb;*.gltf"),
                    ("所有檔案 (*.*)", "*.*"),
                ],
                false,
                "",
            ),
            "bgm" => (
                "選擇搭配的音樂檔案",
                &[
                    (
                        "音訊檔案 (*.mp3;*.wav;*.m4a;*.flac;*.ogg)",
                        "*.mp3;*.wav;*.m4a;*.flac;*.ogg",
                    ),
                    ("所有檔案 (*.*)", "*.*"),
                ],
                false,
                "",
            ),
            "wwmi_mod_zip" => (
                "選擇外部 WWMI Mod 壓縮包 (.zip / .rar / .7z)",
                &[
                    ("壓縮包 (*.zip;*.rar;*.7z)", "*.zip;*.rar;*.7z"),
                    ("所有檔案 (*.*)", "*.*"),
                ],
                false,
                "",
            ),
            "glb" => (
                "選擇 FModel 匯出的角色模型 (.glb / .gltf)",
                &[
                    ("glTF / GLB (*.glb;*.gltf)", "*.glb;*.gltf"),
                    ("所有檔案 (*.*)", "*.*"),
                ],
                false,
                "",
            ),
            "pairs_zip" => (
                "匯入雙人配對包 (.zip)",
                &[("配對壓縮包 (*.zip)", "*.zip"), ("所有檔案 (*.*)", "*.*")],
                false,
                "",
            ),
            "save_pairs_zip" => (
                "匯出雙人配對包 (.zip)",
                &[("配對壓縮包 (*.zip)", "*.zip")],
                true,
                "zip",
            ),
            "voice_pack_zip" => (
                "導入聲音套組 (.zip)",
                &[("聲音套組壓縮包 (*.zip)", "*.zip"), ("所有檔案 (*.*)", "*.*")],
                false,
                "",
            ),
            "save_voice_pack_zip" => (
                "匯出聲音套組 (.zip)",
                &[("聲音套組壓縮包 (*.zip)", "*.zip")],
                true,
                "zip",
            ),
            "audio_clip" => (
                "選擇人聲或音效檔案",
                &[
                    (
                        "音訊檔案 (*.wav;*.mp3;*.ogg;*.m4a;*.flac)",
                        "*.wav;*.mp3;*.ogg;*.m4a;*.flac",
                    ),
                    ("所有檔案 (*.*)", "*.*"),
                ],
                false,
                "",
            ),
            "save_json" => (
                "匯出角色動作 JSON",
                &[("JSON 動作 (*.json)", "*.json")],
                true,
                "json",
            ),
            "keys_json" => (
                "選擇鳴潮 Pak 解密金鑰檔 (.json / .txt)",
                &[
                    ("金鑰檔案 (*.json;*.txt)", "*.json;*.txt"),
                    ("JSON 檔案 (*.json)", "*.json"),
                    ("文字檔案 (*.txt)", "*.txt"),
                    ("所有檔案 (*.*)", "*.*"),
                ],
                false,
                "",
            ),
            "save_diag" => (
                "匯出 WAI 錯誤診斷報告 (.log)",
                &[
                    ("診斷日誌 (*.log)", "*.log"),
                    ("文字檔案 (*.txt)", "*.txt"),
                ],
                true,
                "log",
            ),
            _ => ("選擇檔案", &[("所有檔案 (*.*)", "*.*")], false, ""),
        };

        let mut file_buf = vec![0u16; 4096];
        if kind == "save_diag" {
            let def_name: Vec<u16> = OsStr::new("WAI-Diagnostic-Report.log")
                .encode_wide()
                .collect();
            let n = def_name.len().min(file_buf.len() - 1);
            file_buf[..n].copy_from_slice(&def_name[..n]);
        }
        let filters: Vec<(String, &str)> = filters.iter().map(|(l, spec)| (loc(l), *spec)).collect();
        let filter_w = build_filter(&filters);
        let title_w = to_wide_null(&loc(title));
        let def_ext_w = if def_ext.is_empty() {
            Vec::new()
        } else {
            to_wide_null(def_ext)
        };

        let mut ofn = OpenFileNameW {
            l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            hwnd_owner: 0,
            h_instance: 0,
            lpstr_filter: filter_w.as_ptr(),
            lpstr_custom_filter: std::ptr::null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as u32,
            lpstr_file_title: std::ptr::null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: std::ptr::null(),
            lpstr_title: title_w.as_ptr(),
            flags: if save {
                OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR
            } else {
                OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR
            },
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: if def_ext_w.is_empty() {
                std::ptr::null()
            } else {
                def_ext_w.as_ptr()
            },
            l_cust_data: 0,
            lpfn_hook: 0,
            lp_template_name: std::ptr::null(),
            pv_reserved: std::ptr::null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe {
            let _ = CoInitializeEx(std::ptr::null(), 2);
            let res = if save {
                GetSaveFileNameW(&mut ofn)
            } else {
                GetOpenFileNameW(&mut ofn)
            };
            CoUninitialize();
            res
        };
        if ok == 0 {
            return None;
        }
        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let chosen = String::from_utf16_lossy(&file_buf[..end]);
        if chosen.is_empty() {
            None
        } else {
            Some(chosen)
        }
    }

    pub fn pick_folder(title: &str) -> Option<String> {
        let mut display = vec![0u16; 260];
        let mut out_buf = vec![0u16; 4096];
        let title_w = to_wide_null(if title.is_empty() {
            "WAI"
        } else {
            title
        });
        let mut bi = BrowseInfoW {
            hwnd_owner: 0,
            pidl_root: std::ptr::null(),
            psz_display_name: display.as_mut_ptr(),
            lpsz_title: title_w.as_ptr(),
            ul_flags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: 0,
            lparam: 0,
            i_image: 0,
        };
        unsafe {
            let _ = CoInitializeEx(std::ptr::null(), 2);
            let pidl = SHBrowseForFolderW(&mut bi);
            let chosen = if !pidl.is_null() {
                let ok = SHGetPathFromIDListW(pidl, out_buf.as_mut_ptr());
                CoTaskMemFree(pidl);
                if ok != 0 {
                    let end = out_buf.iter().position(|&c| c == 0).unwrap_or(out_buf.len());
                    let s = String::from_utf16_lossy(&out_buf[..end]);
                    if s.is_empty() { None } else { Some(s) }
                } else {
                    None
                }
            } else {
                None
            };
            CoUninitialize();
            chosen
        }
    }

    pub fn open_target(target: &str) -> Result<()> {
        let op = to_wide_null("open");
        let file = to_wide_null(target);
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if rc <= 32 {
            bail!("無法開啟目標：{target}");
        }
        Ok(())
    }

    pub fn open_folder(path: &Path) -> Result<()> {
        if !path.exists() {
            fs::create_dir_all(path)?;
        }
        open_target(&path.to_string_lossy())
    }

    pub fn spawn_global_hotkeys(proxy: EventLoopProxy<UserEvent>) {
        std::thread::spawn(move || unsafe {
            let _ = RegisterHotKey(0, 1, MOD_ALT, VK_NUMPAD0);
            let _ = RegisterHotKey(0, 2, MOD_CONTROL | MOD_ALT, VK_KEY_0);
            let mut msg = Msg {
                hwnd: 0,
                message: 0,
                wparam: 0,
                lparam: 0,
                time: 0,
                pt_x: 0,
                pt_y: 0,
                l_private: 0,
            };
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                if msg.message == WM_HOTKEY {
                    let _ = proxy.send_event(UserEvent::ToggleOverlay);
                }
            }
            let _ = UnregisterHotKey(0, 1);
            let _ = UnregisterHotKey(0, 2);
        });
    }
}

// ---------- State & Protocol Helpers ----------

#[derive(Deserialize)]
struct HostsFileRaw {
    hosts: BTreeMap<String, serde_json::Value>,
}

fn load_hosts_array(skel_write_dir: Option<&Path>) -> Vec<serde_json::Value> {
    let mut merged: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    if let Ok(raw) = embedded::hosts_json() {
        if let Ok(parsed) = serde_json::from_str::<HostsFileRaw>(&raw) {
            merged.extend(parsed.hosts);
        }
    }
    if let Some(dir) = skel_write_dir {
        let custom_path = dir.join("hosts.json");
        if custom_path.is_file() {
            if let Ok(raw) = fs::read_to_string(&custom_path) {
                if let Ok(parsed) = serde_json::from_str::<HostsFileRaw>(&raw) {
                    for (k, v) in parsed.hosts {
                        if !crate::bake::BUILTIN_HOST_IDS.contains(&k.as_str()) {
                            merged.insert(k, v);
                        }
                    }
                }
            }
        }
    }
    merged
        .into_iter()
        .map(|(id, info)| {
            let name = info
                .get("name")
                .and_then(|v| v.as_str())
                // Versions up to 1.2.9 saved a longer name with a recommendation ("\u5efa\u8b70") in the
                // user's folder.
                .map(|n| if id == "yangyang" && n.contains("\u{5efa}\u{8b70}") { "秧秧" } else { n })
                .unwrap_or(&id)
                .to_string();
            serde_json::json!({ "id": id, "name": name })
        })
        .collect()
}

pub fn build_state_json(
    lib: &Library,
    bgm: &BgmStatus,
    climax: &ClimaxStatus,
    voice_loop: &VoiceLoopStatus,
) -> serde_json::Value {
    let wwmi_status =
        wwmi_loader::inspect_wwmi_status(&lib.settings.wwmi_mods_dir, &lib.settings.xxmi_root);
    let motions: Vec<String> = lib
        .available_motions()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let presets: Vec<serde_json::Value> = INTERACTION_PRESETS
        .iter()
        .map(|p| {
            serde_json::json!({
                "key": p.key,
                "label": p.label,
                "placement": {
                    "right": p.placement.right,
                    "forward": p.placement.forward,
                    "up": p.placement.up,
                    "yaw": p.placement.yaw,
                }
            })
        })
        .collect();
    let part_kinds: Vec<(&str, &str)> = PART_KINDS.to_vec();

    serde_json::json!({
        "settings": lib.settings,
        "index": lib.index,
        "pairs": lib.pairs,
        "characters": lib.characters,
        "hosts": load_hosts_array(Some(&lib.skeletons_write_dir)),
        "part_kinds": part_kinds,
        "interaction_presets": presets,
        "shared_emotions": shared_emotion_presets(),
        "motions": motions,
        "bgm_status": bgm,
        "climax_status": climax,
        "voice_loop_status": voice_loop,
        "voice_presets": sounds_dir_of(lib).ok().and_then(|d| list_catalog(&d).ok()),
        "wwmi_status": wwmi_status,
        "no_dither": no_dither::is_installed(&lib.settings.wwmi_mods_dir),
        "game_dir": lib.resolved_game_dir().map(|p| p.to_string_lossy().into_owned()),
        "keys_status": lib.keys_status(),
        "log_path": diag::log_path().to_string_lossy(),
    })
}

fn json_response(status: StatusCode, val: serde_json::Value) -> Response<Vec<u8>> {
    let bytes = serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec());
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(bytes)
        .unwrap()
}

fn respond_result(responder: RequestAsyncResponder, res: Result<serde_json::Value>) {
    match res {
        Ok(val) => responder.respond(json_response(StatusCode::OK, val)),
        Err(err) => responder.respond(json_response(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": format!("{err:#}") }),
        )),
    }
}

fn resolve_motion_token_to_clip(
    lib: &mut Library,
    char_id: &str,
    token: &str,
    in_place: bool,
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<Option<String>> {
    if let Some(cid) = token.strip_prefix("clip:") {
        return Ok(Some(cid.to_string()));
    }
    if let Some(src_cid) = token.strip_prefix("reuse:") {
        let reused = lib.reuse_clip_for_character(src_cid, char_id, Some(in_place))?;
        return Ok(Some(reused.id));
    }
    if token == "builtin:idle" {
        let idle_id = lib.ensure_builtin_idle_entry(char_id)?;
        return Ok(Some(idle_id));
    }
    if let Some(file_path) = token.strip_prefix("file:") {
        let p = Path::new(file_path);
        let fn_label = p.file_name().and_then(|s| s.to_str()).unwrap_or(file_path);
        push_progress(proxy, &format!("自動轉換動作：{fn_label} → {char_id}…"));
        let added = lib.import_motion_multi(
            p,
            &[char_id.to_string()],
            None,
            true,
            in_place,
            None,
            None,
            false,
            None,
            0,
        )?;
        let first = added
            .into_iter()
            .next()
            .with_context(|| format!("找不到或無法匯入動作：{file_path}"))?;
        return Ok(Some(first.id));
    }
    Ok(None)
}

/// The normal window size, or less when the screen (a scaled laptop display) is smaller.
fn main_window_size(monitor: Option<tao::monitor::MonitorHandle>) -> LogicalSize<f64> {
    let full = LogicalSize::new(1260.0, 820.0);
    let Some(m) = monitor else { return full };
    let screen: LogicalSize<f64> = m.size().to_logical(m.scale_factor());
    LogicalSize::new(
        full.width.min(screen.width - 40.0).max(940.0),
        full.height.min(screen.height - 100.0).max(560.0),
    )
}

/// One entry of `pak-import`: the candidate object exactly as `pak-discover` returned it.
fn pak_import_target(item: &serde_json::Value) -> Result<(String, String, String)> {
    let field = |k: &str| {
        item.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .with_context(|| format!("pak-import target is missing '{k}'"))
    };
    Ok((field("vfs_path")?, field("char_id")?, field("name")?))
}

fn apply_stage_draft(
    lib: &mut Library,
    body: &serde_json::Value,
    resolve_files: bool,
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<String> {
    let host_id = body
        .get("host_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&lib.settings.character)
        .to_string();
    lib.settings.character = host_id.clone();

    if let Some(v) = body.get("host_vis_mode").and_then(|v| v.as_u64()) {
        let vm = (v as u8).min(3);
        lib.settings.host_vis_mode = vm;
        lib.settings.hide_host = vm == 3;
    } else if let Some(v) = body.get("hide_host").and_then(|v| v.as_bool()) {
        lib.settings.hide_host = v;
        lib.settings.host_vis_mode = if v { 3 } else if lib.settings.host_vis_mode == 3 { 0 } else { lib.settings.host_vis_mode };
    }
    if let Some(v) = body.get("spawn_enabled").and_then(|v| v.as_bool()) {
        lib.settings.spawn_enabled = v;
    }
    if let Some(v) = body.get("paired_1to1").and_then(|v| v.as_bool()) {
        lib.settings.paired_1to1 = v;
    }
    if let Some(v) = body.get("no_numpad_mode").and_then(|v| v.as_bool()) {
        lib.settings.no_numpad_mode = v;
    }
    if let Some(v) = body.get("language").and_then(|v| v.as_str()) {
        if matches!(v, "zh-TW" | "zh-CN" | "en" | "ja") {
            lib.settings.language = v.to_string();
        }
    }
    if let Some(v) = body.get("attach_mode").and_then(|v| v.as_str()) {
        if matches!(
            v,
            "off"
                | "auto"
                | "mouth"
                | "pelvis"
                | "chest"
                | "chest_mouth"
                | "foot"
                | "armpit"
                | "left_hand"
                | "right_hand"
        ) {
            lib.settings.attach_mode = v.to_string();
        }
    }
    if let Some(arr) = body.get("attach_offset").and_then(|v| v.as_array()) {
        if arr.len() == 3 {
            lib.settings.attach_offset = [
                arr[0].as_f64().unwrap_or(0.0),
                arr[1].as_f64().unwrap_or(0.0),
                arr[2].as_f64().unwrap_or(0.0),
            ];
        }
    }
    if let Some(v) = body.get("oral_girth_pct").and_then(|v| v.as_f64()) {
        lib.settings.oral_girth_pct = v.clamp(40.0, 120.0);
    }
    if let Some(v) = body.get("oral_lip_margin_cm").and_then(|v| v.as_f64()) {
        lib.settings.oral_lip_margin_cm = v.clamp(-3.0, 5.0);
    }
    if let Some(v) = body.get("breast_partner_hands").and_then(|v| v.as_bool()) {
        lib.settings.breast_partner_hands = v;
    }
    if let Some(v) = body.get("breast_host_hands").and_then(|v| v.as_bool()) {
        lib.settings.breast_host_hands = v;
    }
    if let Some(v) = body.get("palm_anchor_pct").and_then(|v| v.as_f64()) {
        lib.settings.palm_anchor_pct = v.clamp(0.0, 100.0);
    }
    if let Some(arr) = body.get("hand_breast_offset").and_then(|v| v.as_array()) {
        if arr.len() == 3 {
            lib.settings.hand_breast_offset = [
                arr[0].as_f64().unwrap_or(0.0),
                arr[1].as_f64().unwrap_or(0.0),
                arr[2].as_f64().unwrap_or(0.0),
            ];
        }
    }
    if let Some(v) = body.get("foot_mode").and_then(|v| v.as_str()) {
        if matches!(v, "auto" | "single_sole" | "double_foot") {
            lib.settings.foot_mode = v.to_string();
        }
    }
    if let Some(arr) = body.get("foot_sole_rot").and_then(|v| v.as_array()) {
        if arr.len() == 3 {
            lib.settings.foot_sole_rot = [
                arr[0].as_f64().unwrap_or(0.0),
                arr[1].as_f64().unwrap_or(0.0),
                arr[2].as_f64().unwrap_or(0.0),
            ];
        }
    }
    if let Some(v) = body.get("eye_follow_mode").and_then(|v| v.as_str()) {
        if matches!(v, "host_face" | "off") {
            lib.settings.eye_follow_mode = v.to_string();
        }
    }
    if let Some(v) = body.get("hair_physics_strength").and_then(|v| v.as_f64()) {
        lib.settings.hair_physics_strength = v.clamp(0.0, 200.0);
    }
    if let Some(v) = body.get("cloth_physics_strength").and_then(|v| v.as_f64()) {
        lib.settings.cloth_physics_strength = v.clamp(0.0, 200.0);
    }
    if let Some(v) = body.get("keep_back_hair_behind").and_then(|v| v.as_bool()) {
        lib.settings.keep_back_hair_behind = v;
    }
    if let Some(v) = body.get("climax_trigger_mode").and_then(|v| v.as_str()) {
        if matches!(v, "auto" | "no_contact" | "cues") {
            lib.settings.climax_trigger_mode = v.to_string();
            lib.settings.climax_without_contact = v == "no_contact";
        }
    }
    if let Some(v) = body.get("climax_auto_link").and_then(|v| v.as_bool()) {
        lib.settings.climax_auto_link = v;
    }
    if let Some(v) = body.get("climax_without_contact").and_then(|v| v.as_bool()) {
        lib.settings.climax_without_contact = v;
    }
    if let Some(v) = body.get("climax_expr_set").and_then(|v| v.as_u64()) {
        lib.settings.climax_expr_set = (v as usize).clamp(1, 3);
    }
    if let Some(v) = body.get("climax_threshold").and_then(|v| v.as_f64()) {
        lib.settings.climax_threshold = v.clamp(0.5, 2.0);
    }
    if let Some(v) = body.get("show_climax_bar").and_then(|v| v.as_bool()) {
        lib.settings.show_climax_bar = v;
    }
    if let Some(v) = body.get("liquid_enabled").and_then(|v| v.as_bool()) {
        lib.settings.liquid_enabled = v;
    }
    if let Some(v) = body.get("audio_link_enabled").and_then(|v| v.as_bool()) {
        lib.settings.audio_link_enabled = v;
    }
    if let Some(v) = body.get("sfx_impact_vol").and_then(|v| v.as_i64()) {
        lib.settings.sfx_impact_vol = (v as i32).clamp(0, 100);
    }
    if let Some(v) = body.get("sfx_oral_vol").and_then(|v| v.as_i64()) {
        lib.settings.sfx_oral_vol = (v as i32).clamp(0, 100);
    }
    if let Some(v) = body.get("sfx_climax_vol").and_then(|v| v.as_i64()) {
        lib.settings.sfx_climax_vol = (v as i32).clamp(0, 100);
    }
    if let Some(v) = body.get("voice_mode").and_then(|v| v.as_str()) {
        if matches!(v, "off" | "light" | "deep") || v.starts_with("pack:") {
            lib.settings.voice_mode = v.to_string();
        }
    }
    if let Some(v) = body.get("voice_vol").and_then(|v| v.as_i64()) {
        lib.settings.voice_vol = (v as i32).clamp(0, 100);
    }
    if let Some(v) = body.get("voice_preset").and_then(|v| v.as_str()) {
        if crate::voice_preset::preset_by_id(v).is_some() {
            lib.settings.voice_preset = v.to_string();
        }
    }
    if let Some(v) = body.get("voice_preset_clip").and_then(|v| v.as_str()) {
        lib.settings.voice_preset_clip = v.to_string();
    }
    if let Some(v) = body.get("voice_loop_sec").and_then(|v| v.as_f64()) {
        lib.settings.voice_loop_sec = if v.is_finite() { v.max(0.0) } else { 0.0 };
    }
    if let Some(v) = body.get("expr_preset").and_then(|v| v.as_u64()) {
        lib.settings.expr_preset = (v as usize).min(5);
    }
    if let Some(v) = body.get("expr_blend").and_then(|v| v.as_f64()) {
        lib.settings.expr_blend = v.clamp(0.0, 1.0);
    }
    if let Some(v) = body.get("expr_smile").and_then(|v| v.as_f64()) {
        lib.settings.expr_smile = v.clamp(0.0, 1.0);
    }
    if let Some(v) = body.get("expr_eye").and_then(|v| v.as_f64()) {
        lib.settings.expr_eye = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = body.get("expr_mouth").and_then(|v| v.as_f64()) {
        lib.settings.expr_mouth = v.clamp(0.0, 1.0);
    }
    if let Some(v) = body.get("expr_brow").and_then(|v| v.as_f64()) {
        lib.settings.expr_brow = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = body.get("expr_gaze").and_then(|v| v.as_f64()) {
        lib.settings.expr_gaze = v.clamp(-1.0, 1.0);
    }
    if let Some(arr) = body.get("contact_offset").and_then(|v| v.as_array()) {
        if arr.len() == 3 {
            lib.settings.contact_offset = [
                arr[0].as_f64().unwrap_or(0.0),
                arr[1].as_f64().unwrap_or(0.0),
                arr[2].as_f64().unwrap_or(0.0),
            ];
        }
    }
    if let Some(pv) = body.get("partners") {
        let entries: Vec<PartnerConfigEntry> = serde_json::from_value(pv.clone())?;
        lib.set_partners(&host_id, entries)?;
    }

    if let Some(hm) = body.get("host_motion").and_then(|v| v.as_str()) {
        if hm == "native" {
            lib.settings.host_native_pose.insert(host_id.clone(), true);
            lib.settings
                .host_pose_action
                .insert(host_id.clone(), String::new());
            lib.settings
                .applied
                .insert(host_id.clone(), String::new());
        } else if let Some(act) = hm.strip_prefix("pose:") {
            lib.settings.host_native_pose.insert(host_id.clone(), false);
            lib.settings
                .host_pose_action
                .insert(host_id.clone(), act.to_string());
            lib.settings
                .applied
                .insert(host_id.clone(), format!("pose:{act}"));
        } else {
            lib.settings.host_native_pose.insert(host_id.clone(), false);
            lib.settings
                .host_pose_action
                .insert(host_id.clone(), String::new());
            if resolve_files {
                if let Some(cid) = resolve_motion_token_to_clip(lib, &host_id, hm, false, proxy)? {
                    lib.set_slot(&host_id, 1, Some(&cid))?;
                    lib.settings
                        .applied
                        .insert(host_id.clone(), format!("clip:{cid}"));
                }
            } else if hm.starts_with("clip:") {
                if let Some(cid) = hm.strip_prefix("clip:") {
                    lib.set_slot(&host_id, 1, Some(cid))?;
                }
                lib.settings.applied.insert(host_id.clone(), hm.to_string());
            } else if hm == "builtin:idle" {
                lib.settings
                    .applied
                    .insert(host_id.clone(), "builtin:idle".to_string());
            }
        }
    }

    let p_char = body
        .get("active_partner_char")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let p_slot = body
        .get("active_partner_slot")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .clamp(1, 9) as usize;
    let in_place = body
        .get("in_place")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // Motions chosen for the other spawned characters since the last apply.
    if resolve_files {
        for m in body.get("partner_motions").and_then(|v| v.as_array()).into_iter().flatten() {
            let text = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("");
            let (who, motion) = (text("character"), text("motion"));
            let slot = m.get("slot").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 9) as usize;
            if who.is_empty() || (who == p_char && slot == p_slot) {
                continue;
            }
            if let Some(cid) = resolve_motion_token_to_clip(lib, who, motion, in_place, proxy)? {
                lib.set_slot(who, slot, Some(&cid))?;
            }
        }
    }
    if !p_char.is_empty() {
        if let Some(pm) = body.get("active_partner_motion").and_then(|v| v.as_str()) {
            if resolve_files {
                if let Some(cid) = resolve_motion_token_to_clip(lib, &p_char, pm, in_place, proxy)?
                {
                    lib.set_slot(&p_char, p_slot, Some(&cid))?;
                }
            } else if let Some(cid) = pm.strip_prefix("clip:") {
                lib.set_slot(&p_char, p_slot, Some(cid))?;
            }
        }
        if let Some(p_entry) = lib.partners_of(&host_id).into_iter().find(|p| p.character == p_char) {
            let cal_key = format!("{host_id}->{p_char}");
            lib.settings.pair_calibrations.insert(
                cal_key,
                PairCalibration {
                    right: p_entry.right,
                    forward: p_entry.forward,
                    up: p_entry.up,
                    yaw: p_entry.yaw,
                    contact_offset: lib.settings.contact_offset,
                    attach_offset: lib.settings.attach_offset,
                    attach_mode: lib.settings.attach_mode.clone(),
                    breast_partner_hands: lib.settings.breast_partner_hands,
                    breast_host_hands: lib.settings.breast_host_hands,
                    palm_anchor_pct: lib.settings.palm_anchor_pct,
                    hand_breast_offset: lib.settings.hand_breast_offset,
                    foot_mode: lib.settings.foot_mode.clone(),
                    foot_sole_rot: lib.settings.foot_sole_rot,
                },
            );
        }
    }

    lib.save()?;
    Ok(host_id)
}

fn handle_api(
    op: &str,
    body_bytes: &[u8],
    state: &Arc<Mutex<AppState>>,
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<serde_json::Value> {
    let body: serde_json::Value = if body_bytes.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_slice(body_bytes).context("invalid JSON request body")?
    };

    let str_req = |k: &str| -> Result<String> {
        body.get(k)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .with_context(|| format!("missing string parameter '{k}'"))
    };
    let str_opt = |k: &str| -> Option<String> {
        body.get(k).and_then(|v| v.as_str()).map(|s| s.to_string())
    };

    match op {
        "state" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            st.lib.reload_characters();
            let bgm = st.bgm.status();
            let climax = st.sfx.status();
            let voice_loop = st.voice_loop.status();
            Ok(build_state_json(&st.lib, &bgm, &climax, &voice_loop))
        }
        "open-mods" => {
            let mods_dir = {
                let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.ensure_mods_dir()?;
                st.lib.settings.wwmi_mods_dir.clone()
            };
            win32::open_folder(Path::new(&mods_dir))?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "open-data" => {
            let data_dir = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.data_dir.clone()
            };
            win32::open_folder(&data_dir)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "open-xxmi" => {
            let (mods_dir, xxmi_root) = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                (
                    st.lib.settings.wwmi_mods_dir.clone(),
                    st.lib.settings.xxmi_root.clone(),
                )
            };
            let msg = wwmi_loader::open_xxmi_gui(&mods_dir, &xxmi_root)?;
            Ok(serde_json::json!({ "message": msg }))
        }
        "launch-game" => {
            let (mods_dir, xxmi_root) = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                (
                    st.lib.settings.wwmi_mods_dir.clone(),
                    st.lib.settings.xxmi_root.clone(),
                )
            };
            no_dither::refresh(&mods_dir);
            let msg = wwmi_loader::launch_game_with_wwmi(&mods_dir, &xxmi_root)?;
            Ok(serde_json::json!({ "message": msg }))
        }
        "toggle-overlay" => {
            let _ = proxy.send_event(UserEvent::ToggleOverlay);
            Ok(serde_json::json!({ "ok": true }))
        }
        "overlay-hide" => {
            let _ = proxy.send_event(UserEvent::HideOverlay);
            Ok(serde_json::json!({ "ok": true }))
        }
        "overlay-collapse" => {
            let collapsed = body
                .get("collapsed")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let _ = proxy.send_event(UserEvent::SetOverlayCollapsed(collapsed));
            Ok(serde_json::json!({ "ok": true }))
        }
        "window-drag" => {
            let _ = proxy.send_event(UserEvent::DragOverlay);
            Ok(serde_json::json!({ "ok": true }))
        }
        "window-titles" => {
            let _ = proxy.send_event(UserEvent::SetTitles(str_req("main")?, str_req("overlay")?));
            Ok(serde_json::json!({ "ok": true }))
        }
        "wwmi-status" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            Ok(serde_json::json!(wwmi_loader::inspect_wwmi_status(
                &st.lib.settings.wwmi_mods_dir,
                &st.lib.settings.xxmi_root
            )))
        }
        "find-game" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let g = st
                .lib
                .resolved_game_dir()
                .map(|p| p.to_string_lossy().into_owned());
            Ok(serde_json::json!({ "game_dir": g }))
        }
        "setup-install-xxmi" => {
            let target = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                let cur = &st.lib.settings.xxmi_root;
                if !cur.is_empty() {
                    PathBuf::from(cur)
                } else if let Some(parent) = Path::new(&st.lib.settings.wwmi_mods_dir)
                    .parent()
                    .and_then(|p| p.parent())
                {
                    parent.to_path_buf()
                } else {
                    st.lib.app_root.join("XXMI Launcher")
                }
            };
            push_progress(proxy, &format!("準備安裝 XXMI 到 {}…", target.display()));
            let p_clone = proxy.clone();
            let installed = deps::install_xxmi(
                &target,
                &move |m| push_progress(&p_clone, m),
                None,
                &|| false,
            )?;
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            st.lib.settings.xxmi_root = installed.to_string_lossy().into_owned();
            let wwmi = wwmi_loader::inspect_wwmi_status(
                &st.lib.settings.wwmi_mods_dir,
                &st.lib.settings.xxmi_root,
            );
            if st.lib.settings.wwmi_mods_dir.is_empty() && !wwmi.mods_dir.is_empty() {
                st.lib.settings.wwmi_mods_dir = wwmi.mods_dir.clone();
            }
            if st.lib.settings.game_dir.is_empty() && !wwmi.game_folder.is_empty() {
                st.lib.settings.game_dir = wwmi.game_folder.clone();
            }
            st.lib.settings.setup_done = true;
            st.lib.save()?;
            push_progress(proxy, &format!("XXMI 已就緒：{}", installed.display()));
            Ok(serde_json::json!({ "xxmi_root": installed.to_string_lossy() }))
        }
        "setup-pick-xxmi" => {
            let path = str_req("path")?;
            let p = PathBuf::from(&path);
            let Some((root_opt, mods_opt)) = wwmi_loader::normalize_xxmi_selection(&p) else {
                bail!("所選資料夾內找不到 XXMI Launcher.exe、WWMI (d3dx.ini) 或 Mods 資料夾。您也可以直接選擇「WWMI」或「WWMI\\Mods」資料夾。");
            };
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            if let Some(root) = root_opt {
                st.lib.settings.xxmi_root = root.to_string_lossy().into_owned();
            }
            if let Some(mods) = mods_opt {
                if !mods.exists() {
                    let _ = fs::create_dir_all(&mods);
                }
                st.lib.settings.wwmi_mods_dir = mods.to_string_lossy().into_owned();
            }
            let wwmi = wwmi_loader::inspect_wwmi_status(
                &st.lib.settings.wwmi_mods_dir,
                &st.lib.settings.xxmi_root,
            );
            if !wwmi.mods_dir.is_empty() && st.lib.settings.wwmi_mods_dir.is_empty() {
                st.lib.settings.wwmi_mods_dir = wwmi.mods_dir.clone();
            }
            let cur_game_ok = !st.lib.settings.game_dir.is_empty()
                && Path::new(&st.lib.settings.game_dir).is_dir();
            if !cur_game_ok && !wwmi.game_folder.is_empty() && Path::new(&wwmi.game_folder).is_dir() {
                st.lib.settings.game_dir = wwmi.game_folder.clone();
            }
            st.lib.settings.setup_done = true;
            st.lib.save()?;
            diag::info(
                "WWMI",
                &format!(
                    "setup-pick-xxmi picked='{}' -> xxmi_root='{}' wwmi_dir='{}' mods_dir='{}' ready={}",
                    p.display(),
                    st.lib.settings.xxmi_root,
                    wwmi.wwmi_dir,
                    st.lib.settings.wwmi_mods_dir,
                    wwmi.ready
                ),
            );
            Ok(serde_json::json!({ "ok": true, "wwmi": wwmi }))
        }
        "setup-refresh-keys" => {
            let dest = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.user_keys_path()
            };
            push_progress(proxy, "正在同步遠端 AES wuwa_keys.json…");
            let out = deps::refresh_wuwa_keys(&dest)?;
            let count = out
                .get("dynamicKeys")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let ks = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.keys_status()
            };
            push_progress(proxy, &format!("AES 金鑰同步完成（共 {count} 組動態金鑰）"));
            Ok(serde_json::json!({ "dynamic_keys": count, "keys_status": ks }))
        }
        "import-keys" => {
            let dest = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.user_keys_path()
            };
            let raw = if let Some(p) = str_opt("path").filter(|s| !s.is_empty()) {
                fs::read_to_string(&p).with_context(|| format!("無法讀取金鑰檔：{p}"))?
            } else {
                str_req("text")?
            };
            let res = deps::import_custom_wuwa_keys(&dest, &raw)?;
            let ks = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.keys_status()
            };
            let imported = res.get("imported_entries").and_then(|v| v.as_u64()).unwrap_or(0);
            let dyn_cnt = res.get("dynamic_keys").and_then(|v| v.as_u64()).unwrap_or(0);
            push_progress(
                proxy,
                &format!("已匯入 {imported} 筆 Pak AES 金鑰（目前共 {dyn_cnt} 組動態金鑰）"),
            );
            push_state(proxy);
            Ok(serde_json::json!({
                "imported_entries": imported,
                "dynamic_keys": dyn_cnt,
                "keys_status": ks,
            }))
        }
        "export-diag" => {
            let out_path = PathBuf::from(str_req("path")?);
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let note = diag::ReportNote {
                symptoms: serde_json::from_value(
                    body.get("symptoms").cloned().unwrap_or_else(|| serde_json::json!([])),
                )?,
                text: str_opt("note").unwrap_or_default(),
            };
            let saved = diag::export_diagnostic_report(&st.lib, &out_path, &note)?;
            push_progress(
                proxy,
                &format!("已匯出診斷報告（已隱去個人帳號路徑）：{}", saved.display()),
            );
            Ok(serde_json::json!({ "path": saved.to_string_lossy() }))
        }
        "open-log" => {
            let lp = diag::log_path();
            if lp.is_file() {
                win32::open_target(&lp.to_string_lossy())?;
            } else {
                let dir = lp.parent().unwrap_or_else(|| Path::new("."));
                win32::open_folder(dir)?;
            }
            Ok(serde_json::json!({ "ok": true, "path": lp.to_string_lossy() }))
        }
        "clear-log" => {
            diag::clear_log()?;
            push_progress(proxy, "已清空舊的 wai.log 診斷紀錄");
            Ok(serde_json::json!({ "ok": true }))
        }
        "client-log" => {
            let level = str_opt("level").unwrap_or_else(|| "error".to_string());
            let msg = str_opt("message").unwrap_or_default();
            if level.eq_ignore_ascii_case("info") {
                diag::info("WEBVIEW", &msg);
            } else if level.eq_ignore_ascii_case("warn") {
                diag::warn("WEBVIEW", &msg);
            } else {
                diag::error("WEBVIEW", &msg);
            }
            Ok(serde_json::json!({ "ok": true }))
        }
        "pick-file" => {
            let kind = str_opt("kind").unwrap_or_default();
            let path = win32::pick_file(&kind, body.get("labels").unwrap_or(&serde_json::Value::Null));
            let picked = serde_json::json!({ "path": path });
            let chosen = picked["path"].as_str().is_some_and(|p| !p.is_empty());
            diag::info("API/pick-file", &format!("kind={kind} {}", if chosen { "chosen" } else { "cancelled" }));
            Ok(picked)
        }
        "pick-folder" => {
            let title = str_opt("title").unwrap_or_default();
            Ok(serde_json::json!({ "path": win32::pick_folder(&title) }))
        }
        "stage-save" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let host_id = apply_stage_draft(&mut st.lib, &body, false, proxy)?;
            st.key_sync.set_no_numpad(st.lib.settings.no_numpad_mode);
            st.sync_sfx();
            Ok(serde_json::json!({ "ok": true, "host_id": host_id }))
        }
        "live-spawn-config" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let host_id = apply_stage_draft(&mut st.lib, &body, false, proxy)?;
            st.key_sync.set_no_numpad(st.lib.settings.no_numpad_mode);
            st.sync_sfx();
            let (_, sync) = st.lib.update_spawn_config_live(Some(&host_id))?;
            Ok(serde_json::json!(sync))
        }
        "apply-stage" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            push_progress(proxy, "正在套用舞台配置並烘焙動態緩衝…");
            let host_id = apply_stage_draft(&mut st.lib, &body, true, proxy)?;
            st.key_sync.set_no_numpad(st.lib.settings.no_numpad_mode);
            let (sum, deployed) = st.lib.apply_character(Some(&host_id))?;
            no_dither::refresh(&st.lib.settings.wwmi_mods_dir);
            st.sync_sfx();
            st.sfx.set_playback(true, false, true);
            let res = serde_json::json!({
                "deployed": deployed.to_string_lossy(),
                "frames": sum.frames,
                "fps": sum.fps,
                "sections": sum.sections,
                "bytes": sum.bytes,
                "conflicts": sum.conflicts,
            });
            push_progress(
                proxy,
                &format!(
                    "套用完成：{} 幀 @ {:.0} fps → {}",
                    sum.frames,
                    sum.fps,
                    deployed.display()
                ),
            );
            push_state(proxy);
            Ok(res)
        }
        "preview" => {
            let req: PreviewRequest = serde_json::from_value(body)?;
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let payload = build_preview_payload(&mut st.lib, &req)?;
            Ok(serde_json::to_value(payload)?)
        }
        "save-pair" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_opt("char_id").unwrap_or_else(|| st.lib.settings.character.clone());
            let name = str_req("name")?;
            let saved = st.lib.save_stage_pair(&name, &cid)?;
            push_progress(proxy, &format!("已儲存配對舞台：{}", saved.name));
            Ok(serde_json::json!(saved))
        }
        "apply-pair" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let pid = str_req("pair_id")?;
            let p = st.lib.apply_saved_pair_to_settings(&pid)?;
            push_progress(proxy, &format!("已載入配對舞台：{}", p.name));
            Ok(serde_json::json!(p))
        }
        "delete-pair" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            st.lib.delete_stage_pair(&str_req("pair_id")?)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "export-pairs-zip" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let ids: Vec<String> = serde_json::from_value(
                body.get("pair_ids")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([])),
            )?;
            let zp = PathBuf::from(str_req("path")?);
            let n = st.lib.export_pairs_zip(&ids, &zp)?;
            push_progress(proxy, &format!("已匯出 {n} 組雙人配對至 {}", zp.display()));
            Ok(serde_json::json!({ "exported": n }))
        }
        "import-pairs-zip" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let zp = PathBuf::from(str_req("path")?);
            let (p_n, c_n) = st.lib.import_pairs_zip(&zp)?;
            push_progress(
                proxy,
                &format!("已匯入 {p_n} 組雙人配對（含 {c_n} 支動作）"),
            );
            Ok(serde_json::json!({ "imported_pairs": p_n, "imported_clips": c_n }))
        }
        "set-bgm" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let src = str_req("source")?;
            let path = str_opt("path").filter(|s| !s.is_empty());
            st.lib.set_bgm_for_source(&src, path.as_deref())?;
            push_state(proxy);
            Ok(serde_json::json!({ "ok": true, "bgm_map": st.lib.settings.bgm_map }))
        }
        "bgm-play-slot" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let slot = body.get("slot").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let toggle = body.get("toggle").and_then(|v| v.as_bool()).unwrap_or(true);
            let explicit_path = str_opt("path").filter(|s| !s.trim().is_empty());
            let cid = st.lib.settings.character.clone();
            let (slot_bgm, loop_anim) = st.lib.bgm_for_slot(&cid, slot);
            let bgm_opt = explicit_path.or(slot_bgm);
            let vol = st.lib.settings.bgm_volume;
            if let Some(p) = bgm_opt {
                let path = Path::new(&p);
                let cur = st.bgm.status();
                if toggle
                    && cur.playing
                    && cur.current_path.as_deref() == Some(p.as_str())
                {
                    st.bgm.toggle_pause();
                } else {
                    st.bgm.play(path, loop_anim, Some(vol));
                }
            } else if toggle && st.bgm.status().playing {
                st.bgm.toggle_pause();
            }
            let bgm = st.bgm.status();
            st.sfx.set_playback(bgm.playing && !bgm.paused, bgm.paused, false);
            push_bgm(proxy, &bgm);
            Ok(serde_json::json!(bgm))
        }
        "bgm-restart" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            st.bgm.restart();
            st.sfx.set_playback(true, false, true);
            let bgm = st.bgm.status();
            push_bgm(proxy, &bgm);
            Ok(serde_json::json!(bgm))
        }
        "bgm-stop" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            st.bgm.stop();
            st.sfx.set_playback(false, false, false);
            let bgm = st.bgm.status();
            push_bgm(proxy, &bgm);
            Ok(serde_json::json!(bgm))
        }
        "bgm-volume" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let vol = body.get("volume").and_then(|v| v.as_i64()).unwrap_or(70) as i32;
            st.bgm.set_volume(vol);
            st.lib.settings.bgm_volume = vol.clamp(0, 100);
            let _ = st.lib.save();
            let bgm = st.bgm.status();
            push_bgm(proxy, &bgm);
            Ok(serde_json::json!(bgm))
        }
        "import-motion" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let src = PathBuf::from(str_req("source")?);
            let targets: Vec<String> = serde_json::from_value(
                body.get("targets")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([st.lib.settings.character.clone()])),
            )?;
            let in_place = body
                .get("in_place")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let loop_anim = body.get("loop").and_then(|v| v.as_bool()).unwrap_or(true);
            let name = str_opt("name");
            let slot = body.get("slot").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            push_progress(proxy, &format!("正在匯入動作：{}…", src.display()));
            let added = st.lib.import_motion_multi(
                &src,
                &targets,
                name.as_deref(),
                loop_anim,
                in_place,
                None,
                None,
                false,
                None,
                slot,
            )?;
            push_progress(proxy, &format!("成功匯入 {} 支角色動作", added.len()));
            Ok(serde_json::json!(added))
        }
        "pak-discover" => {
            let job = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.pak_job()?
            };
            let p_clone = proxy.clone();
            let cands = job.discover(&move |m| push_progress(&p_clone, m))?;
            push_progress(
                proxy,
                &format!("掃描完成，找到 {} 位遊戲 Pak 角色", cands.len()),
            );
            Ok(serde_json::json!(cands))
        }
        "pak-import" => {
            let targets = body
                .get("targets")
                .and_then(|v| v.as_array())
                .context("targets array required")?
                .clone();
            let host_id = str_opt("host_id").unwrap_or_else(|| "yangyang".to_string());
            let mut items = Vec::new();
            for item in &targets {
                items.push(pak_import_target(item)?);
            }
            push_progress(proxy, &format!("正在從遊戲 Pak 萃取 {} 位角色…", items.len()));
            let p_clone = proxy.clone();
            let job = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.pak_job()?
            };
            let res = job.import(&items, &host_id, &move |m| push_progress(&p_clone, m));
            {
                let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.reload_characters();
            }
            let imported = res?;
            push_progress(proxy, &format!("Pak 角色匯入完成：共 {} 位", imported.len()));
            push_state(proxy);
            Ok(serde_json::json!(imported))
        }
        "guess-base-char" => {
            let mut src = PathBuf::from(str_req("source")?);
            let mut _unpacked = None;
            if crate::archive::is_archive(&src) {
                let (root, guard) = open_mod(&src)?;
                src = root;
                _unpacked = Some(guard);
            }
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let guess = guess_base_character(&src, &st.lib.characters);
            drop(st);
            let found = mod_options(&src).unwrap_or_else(|e| {
                diag::warn("WWMI_MOD", &format!("options not readable: {e:#}"));
                Default::default()
            });
            Ok(serde_json::json!({
                "base_character": guess,
                "toggles": found.options,
                "unusable": found.unusable,
                "nude_preset": found.nude_preset,
            }))
        }
        "import-wwmi-mod" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let src = PathBuf::from(str_req("source")?);
            let base = str_opt("base").filter(|s| !s.is_empty());
            let char_id = str_opt("char_id").filter(|s| !s.is_empty());
            let name = str_opt("name").filter(|s| !s.is_empty());
            let host = str_opt("host").filter(|s| !s.is_empty());
            let vars: Option<std::collections::HashMap<String, f64>> = body
                .get("vars")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .filter(|m: &std::collections::HashMap<String, f64>| !m.is_empty());
            push_progress(proxy, &format!("正在轉換外部 WWMI Mod：{}…", src.display()));
            let p_clone = proxy.clone();
            let entry = st.lib.import_wwmi_mod_character_with_vars(
                &src,
                base.as_deref(),
                char_id.as_deref(),
                name.as_deref(),
                host.as_deref(),
                vars.as_ref(),
                &move |m| push_progress(&p_clone, m),
            )?;
            let imported_id = entry.character.id.clone();
            let active_host = st.lib.settings.character.clone();
            let on_active_stage = active_host == imported_id
                || st
                    .lib
                    .partners_of(&active_host)
                    .iter()
                    .any(|p| p.character == imported_id);
            let active_mod_deployed = st
                .lib
                .character_by_id(&active_host)
                .map(|c| {
                    let mname = if c.mod_name.is_empty() {
                        crate::bake::MOD_NAME
                    } else {
                        c.mod_name.as_str()
                    };
                    PathBuf::from(&st.lib.settings.wwmi_mods_dir)
                        .join(mname)
                        .join("mod.ini")
                        .is_file()
                })
                .unwrap_or(false);
            if on_active_stage && active_mod_deployed {
                push_progress(proxy, "正在套用舞台配置並烘焙動態緩衝…");
                if let Err(e) = st.lib.apply_character(Some(&active_host)) {
                    diag::warn("GUI", &format!("auto re-apply after mod re-import skipped: {e:#}"));
                }
            }
            push_progress(
                proxy,
                &format!(
                    "Mod 匯入完成：{} ({})",
                    entry.character.name, entry.character.id
                ),
            );
            push_state(proxy);
            Ok(serde_json::json!(entry))
        }
        "wwmi-char-toggles" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_req("char_id")?;
            Ok(st.lib.list_wwmi_char_toggles(&cid)?)
        }
        "apply-wwmi-char-toggles" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_req("char_id")?;
            let vars: Option<std::collections::HashMap<String, f64>> = body
                .get("vars")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let vars = vars.filter(|m| !m.is_empty());
            push_progress(proxy, "正在套用服裝開關並重新轉換外觀…");
            let p_clone = proxy.clone();
            let entry = st.lib.apply_wwmi_char_toggles(
                &cid,
                vars.as_ref(),
                &move |m| push_progress(&p_clone, m),
            )?;
            let imported_id = entry.character.id.clone();
            let active_host = st.lib.settings.character.clone();
            let on_active_stage = active_host == imported_id
                || st
                    .lib
                    .partners_of(&active_host)
                    .iter()
                    .any(|p| p.character == imported_id);
            let active_mod_deployed = st
                .lib
                .character_by_id(&active_host)
                .map(|c| {
                    let mname = if c.mod_name.is_empty() {
                        crate::bake::MOD_NAME
                    } else {
                        c.mod_name.as_str()
                    };
                    PathBuf::from(&st.lib.settings.wwmi_mods_dir)
                        .join(mname)
                        .join("mod.ini")
                        .is_file()
                })
                .unwrap_or(false);
            if on_active_stage && active_mod_deployed {
                push_progress(proxy, "正在套用舞台配置並烘焙動態緩衝…");
                if let Err(e) = st.lib.apply_character(Some(&active_host)) {
                    diag::warn(
                        "GUI",
                        &format!("auto re-apply after WWMI toggle change skipped: {e:#}"),
                    );
                }
            }
            push_progress(
                proxy,
                &format!(
                    "服裝開關已套用：{} ({})",
                    entry.character.name, entry.character.id
                ),
            );
            push_state(proxy);
            Ok(serde_json::json!(entry))
        }
        "import-glb" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let glb = PathBuf::from(str_req("glb")?);
            let cid = str_req("char_id")?;
            let name = str_opt("name").unwrap_or_else(|| cid.clone());
            let host = str_opt("host").unwrap_or_else(|| "yangyang".to_string());
            push_progress(proxy, &format!("正在轉換 GLB 角色模型：{}…", glb.display()));
            let p_clone = proxy.clone();
            let entry = st
                .lib
                .import_fmodel_character(&glb, &cid, &name, &host, &move |m| {
                    push_progress(&p_clone, m)
                })?;
            push_progress(
                proxy,
                &format!(
                    "GLB 角色匯入完成：{} ({})",
                    entry.character.name, entry.character.id
                ),
            );
            push_state(proxy);
            Ok(serde_json::json!(entry))
        }
        "parts" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_opt("char_id").unwrap_or_else(|| st.lib.settings.character.clone());
            Ok(serde_json::json!(st.lib.parts_of(&cid)?))
        }
        "set-part-kinds" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_opt("char_id").unwrap_or_else(|| st.lib.settings.character.clone());
            let mut kinds: BTreeMap<usize, String> = BTreeMap::new();
            if let Some(obj) = body.get("kinds").and_then(|v| v.as_object()) {
                for (k, v) in obj {
                    if let (Ok(idx), Some(val)) = (k.parse::<usize>(), v.as_str()) {
                        kinds.insert(idx, val.to_string());
                    }
                }
            }
            let n = st.lib.set_part_kinds(&cid, &kinds)?;
            Ok(serde_json::json!({ "updated": n }))
        }
        "set-character-host" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_req("char_id")?;
            let hid = str_req("host_id")?;
            let entry = st.lib.set_character_host(&cid, &hid)?;
            Ok(serde_json::json!(entry))
        }
        "rename-clip" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let new_name = st.lib.rename_clip(&str_req("clip_id")?, &str_req("name")?)?;
            Ok(serde_json::json!({ "name": new_name }))
        }
        "set-loop" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let l = body.get("loop").and_then(|v| v.as_bool()).unwrap_or(true);
            st.lib.set_loop(&str_req("clip_id")?, l)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "set-trim" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let s = body.get("start").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let e = body.get("end").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let (rs, re) = st.lib.set_trim(&str_req("clip_id")?, s, e)?;
            Ok(serde_json::json!({ "start": rs, "end": re }))
        }
        "set-slot" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_opt("char_id").unwrap_or_else(|| st.lib.settings.character.clone());
            let slot = body.get("slot").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            st.lib.set_slot(&cid, slot, str_opt("clip_id").as_deref())?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "export-clip" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_req("clip_id")?;
            let p = PathBuf::from(str_req("path")?);
            st.lib.export_clip(&cid, &p)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "delete-clip" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            st.lib.delete_clip(&str_req("clip_id")?)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "apply" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let (sum, deployed) = if let Some(clip_id) = str_opt("clip_id") {
                st.lib.apply(&clip_id)?
            } else {
                st.lib.apply_character(str_opt("char_id").as_deref())?
            };
            push_progress(
                proxy,
                &format!(
                    "已部署 {} 幀 @ {:.0} fps → {}",
                    sum.frames,
                    sum.fps,
                    deployed.display()
                ),
            );
            Ok(serde_json::json!({
                "deployed": deployed.to_string_lossy(),
                "frames": sum.frames,
                "fps": sum.fps,
                "sections": sum.sections,
                "bytes": sum.bytes,
                "conflicts": sum.conflicts,
            }))
        }
        "remove-from-game" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let n = st.lib.remove_from_game(str_opt("char_id").as_deref())?;
            Ok(serde_json::json!({ "removed": n }))
        }
        "set-no-dither" => {
            let on = body.get("on").and_then(|v| v.as_bool()).context("on required")?;
            let mods_dir = {
                let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                st.lib.ensure_mods_dir()?;
                st.lib.settings.wwmi_mods_dir.clone()
            };
            no_dither::set_installed(Path::new(&mods_dir), on)?;
            // Keeps the switch in the other window the same.
            push_event(proxy, serde_json::json!({ "type": "no-dither", "on": on }));
            Ok(serde_json::json!({ "on": on }))
        }
        "set-settings" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let mut cur = serde_json::to_value(&st.lib.settings)?;
            if let (Some(dst), Some(src)) = (cur.as_object_mut(), body.as_object()) {
                for (k, v) in src {
                    dst.insert(k.clone(), v.clone());
                }
            }
            st.lib.settings = serde_json::from_value(cur)?;
            if body.get("game_dir").is_some() && !st.lib.settings.game_dir.is_empty() {
                let picked = PathBuf::from(&st.lib.settings.game_dir);
                match crate::deps::game_root_of(&picked) {
                    Some(root) if root != picked => {
                        st.lib.settings.game_dir = root.to_string_lossy().into_owned();
                        push_progress(proxy, &format!("遊戲位置已自動修正為：{}", root.display()));
                    }
                    Some(_) => {}
                    None => push_progress(
                        proxy,
                        &format!("注意：這個位置沒有《鳴潮》的遊戲檔案：{}", picked.display()),
                    ),
                }
            }
            if st.lib.settings.host_vis_mode == 3 {
                st.lib.settings.hide_host = true;
            }
            st.key_sync.set_enabled(st.lib.settings.bgm_sync_keys);
            st.key_sync.set_no_numpad(st.lib.settings.no_numpad_mode);
            st.lib.save()?;
            st.sync_sfx();
            if let Some(lang) = body.get("language") {
                // Keeps the overlay window in the same language as the main window.
                push_event(proxy, serde_json::json!({ "type": "language", "language": lang }));
            }
            Ok(serde_json::json!({ "ok": true }))
        }
        "set-bone-offset" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_opt("char_id").unwrap_or_else(|| st.lib.settings.character.clone());
            let bone = str_req("bone")?;
            let rx = body.get("rx").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let ry = body.get("ry").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let rz = body.get("rz").and_then(|v| v.as_f64()).unwrap_or(0.0);
            st.lib.set_bone_rot_offset(&cid, &bone, [rx, ry, rz])?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "reset-bone-offsets" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_opt("char_id").unwrap_or_default();
            st.lib.reset_bone_rot_offsets(&cid)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "scan-expressions" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cid = str_opt("char_id").unwrap_or_else(|| st.lib.settings.character.clone());
            st.lib.scan_character_expressions(&cid)
        }
        "test-liquid-sfx" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let cs = st.sfx.test_climax_now();
            Ok(serde_json::to_value(cs)?)
        }
        "open-sounds" => {
            let dir = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                ensure_sounds_folders(&st.lib.data_dir)?
            };
            win32::open_folder(&dir)?;
            Ok(serde_json::json!({ "path": dir.to_string_lossy() }))
        }
        "import-host-mod" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let src = PathBuf::from(str_req("source")?);
            let hid = str_opt("host_id");
            let nm = str_opt("name");
            push_progress(proxy, &format!("正在註冊自訂場上宿主：{}…", src.display()));
            let entry = st.lib.import_wwmi_host(&src, hid.as_deref(), nm.as_deref())?;
            push_progress(proxy, "已從 WWMI Mod 註冊新場上宿主！");
            push_state(proxy);
            Ok(entry)
        }
        "pair-align" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let in_place = body.get("in_place").and_then(|v| v.as_bool()).unwrap_or(false);
            let found = st.lib.pair_placement(
                &str_req("host_id")?,
                &str_req("host_motion")?,
                &str_req("partner_id")?,
                &str_req("partner_motion")?,
                in_place,
            )?;
            Ok(match found {
                Some(p) => serde_json::json!({ "pair": true, "right": p.right, "forward": p.forward }),
                None => serde_json::json!({ "pair": false }),
            })
        }
        "auto-align-pose" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let in_place = body.get("in_place").and_then(|v| v.as_bool()).unwrap_or(false);
            let cur_yaw = body.get("yaw").and_then(|v| v.as_f64()).unwrap_or(180.0);
            let target = str_opt("target").unwrap_or_else(|| "auto".to_string());
            let res = st.lib.auto_align_pose_target(
                &str_req("host_id")?,
                &str_req("host_motion")?,
                &str_req("partner_id")?,
                &str_req("partner_motion")?,
                &target,
                cur_yaw,
                in_place,
            )?;
            push_progress(proxy, "已完成一鍵體位自動對齊與身高適配");
            Ok(res)
        }
        "audio-assets" => {
            let sdir = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                ensure_sounds_folders(&st.lib.data_dir)?
            };
            list_audio_assets(&sdir)
        }
        "audio-create-pack" => {
            let sdir = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                ensure_sounds_folders(&st.lib.data_dir)?
            };
            let pid = create_voice_pack(&sdir, &str_req("name")?)?;
            let assets = list_audio_assets(&sdir)?;
            Ok(serde_json::json!({ "pack_id": pid, "assets": assets }))
        }
        "audio-import-clip" => {
            let sdir = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                ensure_sounds_folders(&st.lib.data_dir)?
            };
            let pack_id = str_opt("pack_id").filter(|s| !s.is_empty());
            let slot = str_req("slot")?;
            let src = PathBuf::from(str_req("source")?);
            let fname = import_audio_file_to_slot(&sdir, pack_id.as_deref(), &slot, &src)?;
            push_progress(proxy, &format!("已匯入音訊素材：{fname}"));
            let assets = list_audio_assets(&sdir)?;
            Ok(serde_json::json!({ "file": fname, "assets": assets }))
        }
        "audio-preview" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            let slot = str_opt("slot").unwrap_or_else(|| "light".to_string());
            st.sfx.preview_slot(&slot);
            Ok(serde_json::json!({ "ok": true }))
        }
        "export-voice-packs-zip" => {
            let sdir = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                ensure_sounds_folders(&st.lib.data_dir)?
            };
            let ids: Vec<String> = serde_json::from_value(
                body.get("pack_ids")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([])),
            )?;
            let zp = PathBuf::from(str_req("path")?);
            let n = export_voice_packs_zip(&sdir, &ids, &zp)?;
            push_progress(proxy, &format!("已匯出 {n} 組聲線套組至 {}", zp.display()));
            Ok(serde_json::json!({ "exported": n }))
        }
        "voice-preset-catalog" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            voice_preset_payload(&st)
        }
        "voice-preset-play" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            apply_voice_preset_request(&mut st, &body)?;
            start_voice_preset_loop(&mut st)?;
            st.lib.save()?;
            voice_preset_payload(&st)
        }
        "voice-preset-stop" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            st.voice_loop.stop();
            voice_preset_payload(&st)
        }
        "voice-preset-loop" => {
            let mut st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            apply_voice_preset_request(&mut st, &body)?;
            let loop_sec = resolved_voice_loop_sec(&st)?;
            st.lib.settings.voice_loop_sec = loop_sec;
            st.voice_loop.set_loop_sec(loop_sec);
            st.lib.save()?;
            voice_preset_payload(&st)
        }
        "import-voice-pack-zip" => {
            let sdir = {
                let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
                ensure_sounds_folders(&st.lib.data_dir)?
            };
            let zp = PathBuf::from(str_req("path")?);
            let (p_n, f_n) = import_voice_pack_zip(&sdir, &zp)?;
            push_progress(
                proxy,
                &format!("已導入 {p_n} 組聲線套組（共 {f_n} 支新音檔）"),
            );
            let assets = list_audio_assets(&sdir)?;
            Ok(serde_json::json!({ "imported_packs": p_n, "imported_files": f_n, "assets": assets }))
        }
        "outdated-stage" => {
            let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
            Ok(match st.lib.outdated_stage() {
                Some((folder, who)) => serde_json::json!({
                    "outdated": true,
                    "folder": folder,
                    "char_id": who.map(|c| c.id.as_str()).unwrap_or_default(),
                }),
                None => serde_json::json!({ "outdated": false }),
            })
        }
        "check-update" => {
            let info = deps::check_app_update()?;
            Ok(serde_json::to_value(info)?)
        }
        "open-release-page" => {
            let url = str_opt("url").unwrap_or_else(|| deps::WAI_RELEASES_PAGE.to_string());
            if !deps::is_release_page_url(&url) {
                bail!("只能開啟本工具的 GitHub 發布頁，已拒絕：{url}");
            }
            win32::open_target(&url)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "apply-update" => {
            push_progress(proxy, "正在檢查 GitHub 最新發布版本…");
            let info = deps::check_app_update()?;
            let p_clone = proxy.clone();
            let exe = deps::apply_self_update(&info, &move |m| push_progress(&p_clone, m))?;
            let pid_str = std::process::id().to_string();
            wwmi_loader::spawn_detached(&exe, &["gui", "--wait-pid", &pid_str])?;
            let p_quit = proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(180));
                let _ = p_quit.send_event(UserEvent::QuitApp);
            });
            Ok(serde_json::json!({ "ok": true, "restarting": true, "latest_version": info.latest_version }))
        }
        other => bail!("unknown API endpoint '/api/{other}'"),
    }
}

fn handle_protocol(
    request: Request<Vec<u8>>,
    responder: RequestAsyncResponder,
    state: Arc<Mutex<AppState>>,
    proxy: EventLoopProxy<UserEvent>,
) {
    let path = request.uri().path().to_string();
    if path == "/" || path == "/index.html" {
        match embedded::ui_index_html() {
            Ok(html) => {
                responder.respond(
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                        .body(html.into_bytes())
                        .unwrap(),
                );
            }
            Err(e) => {
                responder.respond(json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    serde_json::json!({ "error": format!("{e:#}") }),
                ));
            }
        }
        return;
    }

    if let Some(script) = embedded::ui_script(&path) {
        match script {
            Ok(js) => responder.respond(
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/javascript; charset=utf-8")
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(js.into_bytes())
                    .unwrap(),
            ),
            Err(e) => responder.respond(json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({ "error": format!("{e:#}") }),
            )),
        }
        return;
    }

    if path == "/icon.png" || path == "/favicon.ico" {
        responder.respond(
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "image/png")
                .header(header::CACHE_CONTROL, "public, max-age=86400")
                .body(APP_ICON_PNG.to_vec())
                .unwrap(),
        );
        return;
    }

    if let Some(op) = path.strip_prefix("/api/") {
        if request.method() != Method::POST {
            responder.respond(json_response(
                StatusCode::METHOD_NOT_ALLOWED,
                serde_json::json!({ "error": "API 只接受 POST" }),
            ));
            return;
        }
        let op = op.to_string();
        let body = request.into_body();
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            // Logged up front too, so a run that hangs or is closed half-way still shows up.
            if ["pak-", "import-", "apply", "setup-"].iter().any(|p| op.starts_with(p)) {
                diag::info(&format!("API/{op}"), "start");
            }
            let res = handle_api(&op, &body, &state, &proxy);
            let ms = t0.elapsed().as_millis();
            match &res {
                Err(err) => diag::error(&format!("API/{op}"), &format!("failed ({ms} ms): {err:#}")),
                Ok(_) if !matches!(op.as_str(), "state" | "wwmi-status" | "bgm-volume" | "client-log") => {
                    diag::info(&format!("API/{op}"), &format!("ok ({ms} ms)"));
                }
                Ok(_) => {}
            }
            respond_result(responder, res);
        });
        return;
    }

    responder.respond(
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap(),
    );
}

/// 視窗只允許停留在內嵌頁面，不得導覽到外部網站。
fn is_internal_url(url: String) -> bool {
    url == "http://wai.localhost" || url.starts_with("http://wai.localhost/")
}

fn eval_on_both(main_wv: &WebView, overlay_wv: &WebView, js: &str) {
    let _ = main_wv.evaluate_script(js);
    let _ = overlay_wv.evaluate_script(js);
}

pub fn run_gui(_args: &[String]) -> Result<()> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let state = Arc::new(Mutex::new(AppState::open(proxy.clone())?));
    let webview_data_dir = {
        let st = state.lock().map_err(|_| anyhow!("state lock poisoned"))?;
        st.lib.data_dir.join("webview2")
    };
    fs::create_dir_all(&webview_data_dir)?;
    let mut web_ctx = WebContext::new(Some(webview_data_dir));

    let win_icon = load_window_icon();
    let title = format!("鳴潮動畫匯入器 v{}", env!("CARGO_PKG_VERSION"));
    let main_win = WindowBuilder::new()
        .with_title(title)
        .with_inner_size(main_window_size(event_loop.primary_monitor()))
        .with_min_inner_size(LogicalSize::new(940.0, 560.0))
        .with_window_icon(win_icon.clone())
        .build(&event_loop)
        .context("failed to create main window")?;
    let main_win_id: WindowId = main_win.id();

    let overlay_win = WindowBuilder::new()
        .with_title("WAI 遊戲懸浮面板")
        .with_inner_size(LogicalSize::new(OVERLAY_WIDTH, OVERLAY_HEIGHT))
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top(true)
        .with_skip_taskbar(true)
        .with_window_icon(win_icon)
        .with_visible(false)
        .build(&event_loop)
        .context("failed to create overlay window")?;
    let overlay_win_id: WindowId = overlay_win.id();

    let s1 = Arc::clone(&state);
    let p1 = proxy.clone();
    let main_wv = WebViewBuilder::with_web_context(&mut web_ctx)
        .with_asynchronous_custom_protocol("wai".into(), move |_id, req, resp| {
            handle_protocol(req, resp, Arc::clone(&s1), p1.clone());
        })
        .with_navigation_handler(is_internal_url)
        .with_new_window_req_handler(|_| false)
        .with_url("http://wai.localhost/index.html")
        .build(&main_win)
        .context("failed to initialize WebView2 for main window (ensure Microsoft Edge WebView2 Runtime is installed)")?;

    let s2 = Arc::clone(&state);
    let p2 = proxy.clone();
    let overlay_wv = WebViewBuilder::with_web_context(&mut web_ctx)
        .with_transparent(true)
        .with_asynchronous_custom_protocol("wai".into(), move |_id, req, resp| {
            handle_protocol(req, resp, Arc::clone(&s2), p2.clone());
        })
        .with_navigation_handler(is_internal_url)
        .with_new_window_req_handler(|_| false)
        .with_url("http://wai.localhost/index.html?overlay=1")
        .build(&overlay_win)
        .context("failed to initialize WebView2 for overlay window")?;

    win32::spawn_global_hotkeys(proxy.clone());

    let mut overlay_visible = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if window_id == main_win_id {
                    *control_flow = ControlFlow::Exit;
                } else if window_id == overlay_win_id {
                    overlay_visible = false;
                    overlay_win.set_visible(false);
                }
            }
            Event::UserEvent(ue) => match ue {
                UserEvent::ToggleOverlay => {
                    overlay_visible = !overlay_visible;
                    overlay_win.set_visible(overlay_visible);
                    if overlay_visible {
                        overlay_win.set_focus();
                        let _ = overlay_wv.evaluate_script(
                            "window.__WAI_PUSH&&window.__WAI_PUSH({type:'state'});",
                        );
                    }
                }
                UserEvent::HideOverlay => {
                    overlay_visible = false;
                    overlay_win.set_visible(false);
                }
                UserEvent::SetOverlayCollapsed(collapsed) => {
                    let h = if collapsed {
                        OVERLAY_COLLAPSED_HEIGHT
                    } else {
                        OVERLAY_HEIGHT
                    };
                    overlay_win.set_inner_size(LogicalSize::new(OVERLAY_WIDTH, h));
                }
                UserEvent::DragOverlay => {
                    let _ = overlay_win.drag_window();
                }
                UserEvent::SetTitles(main_title, overlay_title) => {
                    main_win.set_title(&main_title);
                    overlay_win.set_title(&overlay_title);
                }
                UserEvent::PushJs(js) => {
                    eval_on_both(&main_wv, &overlay_wv, &js);
                }
                UserEvent::BgmKey(kev) => {
                    if let Ok(st) = state.lock() {
                        match kev {
                            BgmKeyEvent::RestartF5 => {
                                st.bgm.restart();
                                st.sfx.set_playback(true, false, true);
                            }
                            BgmKeyEvent::ToggleF7 => {
                                st.bgm.toggle_pause();
                                let b = st.bgm.status();
                                st.sfx.set_playback(b.playing && !b.paused, b.paused, false);
                            }
                            BgmKeyEvent::Slot(slot) => {
                                let cid = st.lib.settings.character.clone();
                                let (bgm_opt, lp) = st.lib.bgm_for_slot(&cid, slot);
                                if let Some(p) = bgm_opt {
                                    st.bgm.play(Path::new(&p), lp, Some(st.lib.settings.bgm_volume));
                                }
                                st.sfx.set_playback(true, false, true);
                            }
                        }
                        let bgm = st.bgm.status();
                        if let Ok(json_s) =
                            serde_json::to_string(&serde_json::json!({ "type": "bgm", "bgm": bgm }))
                        {
                            let js = format!("window.__WAI_PUSH&&window.__WAI_PUSH({json_s});");
                            eval_on_both(&main_wv, &overlay_wv, &js);
                        }
                    }
                }
                UserEvent::ClimaxTick(cs) => {
                    if let Ok(json_s) =
                        serde_json::to_string(&serde_json::json!({ "type": "climax", "climax": cs }))
                    {
                        let js = format!("window.__WAI_PUSH&&window.__WAI_PUSH({json_s});");
                        eval_on_both(&main_wv, &overlay_wv, &js);
                    }
                }
                UserEvent::QuitApp => {
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}

pub fn run_gui_smoke(with_window: bool) -> Result<serde_json::Value> {
    let html = embedded::ui_index_html()?;
    if !html.contains("window.__WAI_PUSH") || !html.contains("/api/") {
        bail!("embedded UI HTML missing expected protocol hooks");
    }
    let lib = Library::open(None, None)?;
    let state_json = build_state_json(
        &lib,
        &BgmStatus::default(),
        &ClimaxStatus::default(),
        &VoiceLoopStatus::default(),
    );
    let chars_n = lib.characters.len();
    let hosts_n = load_hosts_array(Some(&lib.skeletons_write_dir)).len();

    if with_window {
        let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
        let data_dir = lib.data_dir.join("webview2");
        fs::create_dir_all(&data_dir)?;
        let mut web_ctx = WebContext::new(Some(data_dir));
        let win = WindowBuilder::new()
            .with_title("WAI Smoke")
            .with_inner_size(LogicalSize::new(320.0, 200.0))
            .with_window_icon(load_window_icon())
            .with_visible(false)
            .build(&event_loop)?;
        let wv = WebViewBuilder::with_web_context(&mut web_ctx)
            .with_asynchronous_custom_protocol("wai".into(), move |_id, _req, resp| {
                resp.respond(
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                        .body(html.as_bytes().to_vec())
                        .unwrap(),
                );
            })
            .with_url("http://wai.localhost/index.html")
            .build(&win)?;
        use tao::platform::run_return::EventLoopExtRunReturn;
        let _ = event_loop.run_return(|_ev, _, flow| {
            *flow = ControlFlow::Exit;
        });
        drop(wv);
        drop(win);
    }

    Ok(serde_json::json!({
        "ok": true,
        "ui_html_bytes": embedded::ui_index_html()?.len(),
        "characters": chars_n,
        "hosts": hosts_n,
        "state_keys": state_json.as_object().map(|o| o.len()).unwrap_or(0),
        "window_smoke": with_window,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page sends back what `pak-discover` gave it, so both must agree on the shape.
    #[test]
    fn pak_import_accepts_discovered_candidates() {
        let cand = crate::pak_reader::PakCharacterCandidate {
            char_id: "chun".into(),
            name: "椿".into(),
            vfs_path: "Client/Chun".into(),
            model_stem: "R2T1ChunMd10011".into(),
            imported: false,
        };
        let target = pak_import_target(&serde_json::to_value(&cand).unwrap()).unwrap();
        assert_eq!(target, ("Client/Chun".into(), "chun".into(), "椿".into()));
        assert!(pak_import_target(&serde_json::json!({ "char_id": "chun" })).is_err());
    }
}

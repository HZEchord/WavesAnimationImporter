//! Launcher voice presets: pick a preset, loop the chosen clip, and let the
//! player set how long each loop is heard. Clip files live on disk so extra
//! presets or clips can be dropped in without changing playback code.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const AUDIO_EXTS: &[&str] = &["wav", "mp3", "ogg", "m4a", "flac"];
const PRESET_ROOT: &str = "voice_presets";
/// Used only when a clip is shorter than this floor; otherwise the slider
/// range follows the clip length.
const LOOP_FLOOR_SEC: f64 = 0.5;

#[derive(Debug, Clone, Copy)]
pub struct PresetDef {
    pub id: &'static str,
    pub label: &'static str,
    pub folder: &'static str,
    pub preferred_files: &'static [&'static str],
}

/// Built-in launcher presets. Folders are scanned, so a user can add more
/// files later; this list only names the default install set and sort order.
pub const PRESETS: &[PresetDef] = &[
    PresetDef {
        id: "oral",
        label: "口交",
        folder: "oral",
        preferred_files: &["フェラ音.wav"],
    },
    PresetDef {
        id: "insertion",
        label: "插入",
        folder: "insertion",
        preferred_files: &[
            "喘ぎ声(小).wav",
            "喘ぎ声(中).wav",
            "喘ぎ声(中)2.wav",
            "喘ぎ声(大).wav",
            "喘ぎ声(特大).wav",
        ],
    },
];

pub const DEFAULT_INSTALL: &[(&str, &str)] = &[
    ("oral", "フェラ音.wav"),
    ("insertion", "喘ぎ声(小).wav"),
    ("insertion", "喘ぎ声(中).wav"),
    ("insertion", "喘ぎ声(中)2.wav"),
    ("insertion", "喘ぎ声(大).wav"),
    ("insertion", "喘ぎ声(特大).wav"),
];

#[derive(Debug, Clone, Serialize)]
pub struct VoiceClipInfo {
    pub file: String,
    pub label: String,
    pub duration_sec: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VoicePresetInfo {
    pub id: String,
    pub label: String,
    pub clips: Vec<VoiceClipInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VoicePresetCatalog {
    pub presets: Vec<VoicePresetInfo>,
    pub root: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VoiceLoopStatus {
    pub playing: bool,
    pub preset: String,
    pub clip: String,
    pub loop_sec: f64,
    pub clip_duration_sec: f64,
}

impl Default for VoiceLoopStatus {
    fn default() -> Self {
        Self {
            playing: false,
            preset: String::new(),
            clip: String::new(),
            loop_sec: 0.0,
            clip_duration_sec: 0.0,
        }
    }
}

pub fn preset_by_id(id: &str) -> Option<&'static PresetDef> {
    PRESETS.iter().find(|p| p.id == id)
}

pub fn preset_root(sounds_dir: &Path) -> PathBuf {
    sounds_dir.join(PRESET_ROOT)
}

pub fn ensure_preset_folders(sounds_dir: &Path) -> Result<PathBuf> {
    let root = preset_root(sounds_dir);
    for preset in PRESETS {
        fs::create_dir_all(root.join(preset.folder))?;
    }
    Ok(root)
}

/// Copy missing default clips from local search folders. Existing files stay.
pub fn install_default_clips(sounds_dir: &Path, search_dirs: &[PathBuf]) -> Result<usize> {
    let root = ensure_preset_folders(sounds_dir)?;
    let mut copied = 0usize;
    for (folder, file) in DEFAULT_INSTALL {
        let dest = root.join(folder).join(file);
        if dest.is_file() {
            continue;
        }
        if let Some(src) = find_source_clip(search_dirs, folder, file) {
            fs::copy(&src, &dest).with_context(|| {
                format!("無法複製預設語音：{}", dest.display())
            })?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn find_source_clip(search_dirs: &[PathBuf], folder: &str, file: &str) -> Option<PathBuf> {
    for dir in search_dirs {
        let nested = dir.join(folder).join(file);
        if nested.is_file() {
            return Some(nested);
        }
        let flat = dir.join(file);
        if flat.is_file() {
            return Some(flat);
        }
    }
    None
}

pub fn default_search_dirs(app_root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![app_root.join(PRESET_ROOT)];
    if let Ok(cwd) = std::env::current_dir() {
        let cwd_presets = cwd.join(PRESET_ROOT);
        if !dirs.iter().any(|d| d == &cwd_presets) {
            dirs.push(cwd_presets);
        }
    }
    #[cfg(debug_assertions)]
    {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(PRESET_ROOT);
        if !dirs.iter().any(|d| d == &manifest) {
            dirs.push(manifest);
        }
    }
    dirs
}

fn is_audio_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
            .unwrap_or(false)
}

fn clip_label(file_name: &str) -> String {
    Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name)
        .to_string()
}

fn sort_clips(preset: &PresetDef, files: &mut [String]) {
    files.sort_by(|a, b| {
        let ia = preset
            .preferred_files
            .iter()
            .position(|n| n.eq_ignore_ascii_case(a));
        let ib = preset
            .preferred_files
            .iter()
            .position(|n| n.eq_ignore_ascii_case(b));
        match (ia, ib) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.to_lowercase().cmp(&b.to_lowercase()),
        }
    });
}

pub fn list_catalog(sounds_dir: &Path) -> Result<VoicePresetCatalog> {
    let root = ensure_preset_folders(sounds_dir)?;
    let mut presets = Vec::new();
    for def in PRESETS {
        let folder = root.join(def.folder);
        let mut files = Vec::new();
        if let Ok(rd) = fs::read_dir(&folder) {
            for ent in rd.flatten() {
                let p = ent.path();
                if is_audio_file(&p) {
                    if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                        files.push(name.to_string());
                    }
                }
            }
        }
        sort_clips(def, &mut files);
        let clips = files
            .into_iter()
            .map(|file| {
                let path = folder.join(&file);
                let duration_sec = clip_duration_sec(&path).unwrap_or(0.0);
                VoiceClipInfo {
                    label: clip_label(&file),
                    file,
                    duration_sec,
                }
            })
            .collect();
        presets.push(VoicePresetInfo {
            id: def.id.to_string(),
            label: def.label.to_string(),
            clips,
        });
    }
    Ok(VoicePresetCatalog {
        presets,
        root: root.to_string_lossy().into_owned(),
    })
}

pub fn resolve_clip_path(sounds_dir: &Path, preset_id: &str, clip_file: &str) -> Result<PathBuf> {
    let def = preset_by_id(preset_id).with_context(|| format!("未知的語音預設：{preset_id}"))?;
    let name = Path::new(clip_file)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if name.is_empty() || name != clip_file {
        bail!("無效的語音檔名：{clip_file}");
    }
    let path = preset_root(sounds_dir).join(def.folder).join(name);
    if !path.is_file() {
        bail!("找不到語音檔：{name}");
    }
    Ok(path)
}

pub fn pick_clip_file(catalog: &VoicePresetCatalog, preset_id: &str, wanted: &str) -> Option<String> {
    let preset = catalog.presets.iter().find(|p| p.id == preset_id)?;
    if !wanted.is_empty() {
        if let Some(c) = preset.clips.iter().find(|c| c.file == wanted) {
            return Some(c.file.clone());
        }
    }
    preset.clips.first().map(|c| c.file.clone())
}

/// Clamp the heard loop length to the chosen clip. `requested <= 0` means the
/// player has not picked a length yet, so the full clip is used.
pub fn clamp_loop_sec(requested: f64, clip_duration_sec: f64) -> f64 {
    let dur = if clip_duration_sec.is_finite() && clip_duration_sec > 0.0 {
        clip_duration_sec
    } else {
        LOOP_FLOOR_SEC
    };
    let min_len = LOOP_FLOOR_SEC.min(dur);
    if !requested.is_finite() || requested <= 0.0 {
        dur
    } else {
        requested.clamp(min_len, dur)
    }
}

pub fn clip_duration_sec(path: &Path) -> Result<f64> {
    let is_wav = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| e.eq_ignore_ascii_case("wav"))
        .unwrap_or(false);
    if is_wav {
        wav_duration_sec(path)
    } else {
        bail!("目前只讀 WAV 時長：{}", path.display())
    }
}

pub fn wav_duration_sec(path: &Path) -> Result<f64> {
    let bytes = fs::read(path).with_context(|| format!("無法讀取 {}", path.display()))?;
    wav_duration_from_bytes(&bytes)
}

pub fn wav_duration_from_bytes(bytes: &[u8]) -> Result<f64> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        bail!("不是有效的 WAV");
    }
    let mut off = 12usize;
    let mut sample_rate = 0u32;
    let mut channels = 0u16;
    let mut bits = 0u16;
    let mut data_bytes = 0u32;
    while off + 8 <= bytes.len() {
        let id = &bytes[off..off + 4];
        let size = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        let start = off + 8;
        let end = start.saturating_add(size).min(bytes.len());
        if id == b"fmt " && size >= 16 && start + 16 <= bytes.len() {
            channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap());
            sample_rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
            bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap());
        } else if id == b"data" {
            data_bytes = size as u32;
            break;
        }
        off = start + size + (size % 2);
        if off <= start {
            break;
        }
        let _ = end;
    }
    if sample_rate == 0 || channels == 0 || bits == 0 || data_bytes == 0 {
        bail!("WAV 缺少格式或資料區塊");
    }
    let bytes_per_sec = sample_rate as f64 * channels as f64 * (bits as f64 / 8.0);
    if bytes_per_sec <= 0.0 {
        bail!("WAV 取樣率無效");
    }
    Ok(data_bytes as f64 / bytes_per_sec)
}

#[cfg(target_os = "windows")]
mod mci {
    #[link(name = "winmm")]
    extern "system" {
        fn mciSendStringW(
            lpsz_command: *const u16,
            lpsz_return_string: *mut u16,
            cch_return: u32,
            hwnd_callback: usize,
        ) -> u32;
    }

    pub fn send(cmd: &str) -> (u32, String) {
        let wcmd: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let mut rbuf = [0u16; 256];
        let err = unsafe { mciSendStringW(wcmd.as_ptr(), rbuf.as_mut_ptr(), 255, 0) };
        let nul = rbuf.iter().position(|&c| c == 0).unwrap_or(rbuf.len());
        (err, String::from_utf16_lossy(&rbuf[..nul]))
    }
}

#[cfg(not(target_os = "windows"))]
mod mci {
    pub fn send(_cmd: &str) -> (u32, String) {
        (1, String::new())
    }
}

enum LoopCmd {
    Play {
        path: PathBuf,
        preset: String,
        clip: String,
        loop_sec: f64,
        volume: i32,
    },
    SetLoop(f64),
    Stop,
    Quit,
}

struct LoopWorker {
    alias: &'static str,
    status: Arc<Mutex<VoiceLoopStatus>>,
    mci_active: bool,
    path: Option<PathBuf>,
    volume: i32,
}

impl LoopWorker {
    fn set_status(&self, f: impl FnOnce(&mut VoiceLoopStatus)) {
        if let Ok(mut st) = self.status.lock() {
            f(&mut st);
        }
    }

    fn stop_internal(&mut self) {
        if self.mci_active {
            let _ = mci::send(&format!("stop {}", self.alias));
            let _ = mci::send(&format!("close {}", self.alias));
            self.mci_active = false;
        }
        self.path = None;
        self.set_status(|st| {
            st.playing = false;
        });
    }

    fn play_window(&mut self, path: &Path, loop_sec: f64, volume: i32) {
        self.stop_internal();
        if !path.is_file() {
            return;
        }
        let pstr = path.to_string_lossy();
        let is_wav = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("wav"))
            .unwrap_or(false);
        let ty = if is_wav { "waveaudio" } else { "mpegvideo" };
        let (mut err, _) = mci::send(&format!("open \"{pstr}\" type {ty} alias {}", self.alias));
        if err != 0 && is_wav {
            let (e2, _) = mci::send(&format!("open \"{pstr}\" type mpegvideo alias {}", self.alias));
            err = e2;
        }
        self.mci_active = err == 0;
        if !self.mci_active {
            return;
        }
        let _ = mci::send(&format!("set {} time format milliseconds", self.alias));
        let _ = mci::send(&format!(
            "setaudio {} volume to {}",
            self.alias,
            volume.clamp(0, 100) * 10
        ));
        let loop_ms = (loop_sec * 1000.0).round().max(1.0) as u32;
        let _ = mci::send(&format!("play {} from 0 to {loop_ms}", self.alias));
        self.path = Some(path.to_path_buf());
        self.volume = volume;
    }

    fn replay_if_stopped(&mut self) {
        if !self.mci_active {
            return;
        }
        let playing = self
            .status
            .lock()
            .map(|s| s.playing)
            .unwrap_or(false);
        if !playing {
            return;
        }
        let (err, mode) = mci::send(&format!("status {} mode", self.alias));
        if err == 0 && mode.trim().eq_ignore_ascii_case("stopped") {
            let loop_sec = self
                .status
                .lock()
                .map(|s| s.loop_sec)
                .unwrap_or(LOOP_FLOOR_SEC);
            let loop_ms = (loop_sec * 1000.0).round().max(1.0) as u32;
            let _ = mci::send(&format!("play {} from 0 to {loop_ms}", self.alias));
        }
    }
}

pub struct VoiceLoopPlayer {
    tx: mpsc::Sender<LoopCmd>,
    status: Arc<Mutex<VoiceLoopStatus>>,
    worker: Option<JoinHandle<()>>,
}

impl VoiceLoopPlayer {
    pub fn new() -> Self {
        let status = Arc::new(Mutex::new(VoiceLoopStatus::default()));
        let st_clone = Arc::clone(&status);
        let (tx, rx) = mpsc::channel::<LoopCmd>();
        let worker = thread::spawn(move || {
            let mut mci = LoopWorker {
                alias: "wwai_voice_loop",
                status: st_clone,
                mci_active: false,
                path: None,
                volume: 75,
            };
            loop {
                match rx.recv_timeout(Duration::from_millis(80)) {
                    Ok(LoopCmd::Play {
                        path,
                        preset,
                        clip,
                        loop_sec,
                        volume,
                    }) => {
                        mci.play_window(&path, loop_sec, volume);
                        mci.set_status(|st| {
                            st.playing = mci.mci_active;
                            st.preset = preset;
                            st.clip = clip;
                            st.loop_sec = loop_sec;
                        });
                    }
                    Ok(LoopCmd::SetLoop(loop_sec)) => {
                        let snap = mci.status.lock().ok().map(|s| s.clone());
                        if let Some(st) = snap {
                            if st.playing {
                                if let Some(path) = mci.path.clone() {
                                    mci.play_window(&path, loop_sec, mci.volume);
                                    mci.set_status(|s| {
                                        s.playing = mci.mci_active;
                                        s.loop_sec = loop_sec;
                                    });
                                }
                            } else {
                                mci.set_status(|s| s.loop_sec = loop_sec);
                            }
                        }
                    }
                    Ok(LoopCmd::Stop) => mci.stop_internal(),
                    Ok(LoopCmd::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        mci.stop_internal();
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => mci.replay_if_stopped(),
                }
            }
        });
        Self {
            tx,
            status,
            worker: Some(worker),
        }
    }

    pub fn status(&self) -> VoiceLoopStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn play(&self, path: &Path, preset: &str, clip: &str, loop_sec: f64, volume: i32, clip_duration_sec: f64) {
        if let Ok(mut st) = self.status.lock() {
            st.playing = true;
            st.preset = preset.to_string();
            st.clip = clip.to_string();
            st.loop_sec = loop_sec;
            st.clip_duration_sec = clip_duration_sec;
        }
        let _ = self.tx.send(LoopCmd::Play {
            path: path.to_path_buf(),
            preset: preset.to_string(),
            clip: clip.to_string(),
            loop_sec,
            volume,
        });
    }

    pub fn set_loop_sec(&self, loop_sec: f64) {
        let _ = self.tx.send(LoopCmd::SetLoop(loop_sec));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(LoopCmd::Stop);
    }
}

impl Drop for VoiceLoopPlayer {
    fn drop(&mut self) {
        let _ = self.tx.send(LoopCmd::Quit);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_silent_wav(path: &Path, duration_sec: f64, sample_rate: u32) -> Result<()> {
        let samples = ((duration_sec.max(0.01) * sample_rate as f64).round() as u32).max(1);
        let data_bytes = samples * 2;
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        out.resize(44 + data_bytes as usize, 0);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, out)?;
        Ok(())
    }

    #[test]
    fn wav_duration_matches_written_length() {
        let dir = std::env::temp_dir().join(format!("wai_voice_dur_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.wav");
        write_silent_wav(&path, 1.25, 8000).unwrap();
        let dur = wav_duration_sec(&path).unwrap();
        assert!((dur - 1.25).abs() < 0.01, "duration {dur}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loop_length_follows_clip_not_a_fixed_duration() {
        assert!((clamp_loop_sec(0.0, 12.0) - 12.0).abs() < 1e-9);
        assert!((clamp_loop_sec(3.0, 12.0) - 3.0).abs() < 1e-9);
        assert!((clamp_loop_sec(40.0, 12.0) - 12.0).abs() < 1e-9);
        assert!((clamp_loop_sec(0.1, 12.0) - 0.5).abs() < 1e-9);
        assert!((clamp_loop_sec(0.0, 0.2) - 0.2).abs() < 1e-9);
        // Two different clips keep two different maxima.
        assert_ne!(clamp_loop_sec(0.0, 8.0), clamp_loop_sec(0.0, 20.0));
    }

    #[test]
    fn catalog_lists_presets_and_ignores_path_escape() {
        let dir = std::env::temp_dir().join(format!("wai_voice_cat_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sounds = dir.join("sounds");
        ensure_preset_folders(&sounds).unwrap();
        write_silent_wav(&preset_root(&sounds).join("oral").join("a.wav"), 2.0, 8000).unwrap();
        write_silent_wav(
            &preset_root(&sounds).join("insertion").join("b.wav"),
            4.5,
            8000,
        )
        .unwrap();
        write_silent_wav(
            &preset_root(&sounds).join("insertion").join("c.wav"),
            3.0,
            8000,
        )
        .unwrap();
        let cat = list_catalog(&sounds).unwrap();
        assert_eq!(cat.presets.len(), 2);
        assert_eq!(cat.presets[0].id, "oral");
        assert_eq!(cat.presets[0].clips.len(), 1);
        assert!((cat.presets[0].clips[0].duration_sec - 2.0).abs() < 0.02);
        assert_eq!(cat.presets[1].id, "insertion");
        assert_eq!(cat.presets[1].clips.len(), 2);
        assert!(resolve_clip_path(&sounds, "oral", "../a.wav").is_err());
        assert!(resolve_clip_path(&sounds, "oral", "a.wav").unwrap().is_file());
        assert_eq!(
            pick_clip_file(&cat, "insertion", "c.wav").as_deref(),
            Some("c.wav")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_install_copies_only_listed_files() {
        let dir = std::env::temp_dir().join(format!("wai_voice_inst_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let sounds = dir.join("sounds");
        fs::create_dir_all(&src).unwrap();
        write_silent_wav(&src.join("フェラ音.wav"), 0.2, 8000).unwrap();
        write_silent_wav(&src.join("喘ぎ声(小).wav"), 0.2, 8000).unwrap();
        write_silent_wav(&src.join("吐息.wav"), 0.2, 8000).unwrap();
        let n = install_default_clips(&sounds, &[src]).unwrap();
        assert_eq!(n, 2);
        assert!(preset_root(&sounds).join("oral").join("フェラ音.wav").is_file());
        assert!(preset_root(&sounds)
            .join("insertion")
            .join("喘ぎ声(小).wav")
            .is_file());
        assert!(!preset_root(&sounds).join("oral").join("吐息.wav").is_file());
        let _ = fs::remove_dir_all(&dir);
    }
}

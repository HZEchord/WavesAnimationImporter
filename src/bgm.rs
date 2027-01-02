use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const VK_F5: i32 = 0x74;
pub const VK_F7: i32 = 0x76;
pub const VK_CONTROL: i32 = 0x11;
pub const VK_MENU: i32 = 0x12; // Alt
pub const VK_SHIFT: i32 = 0x10;
pub const VK_NUMPAD1: i32 = 0x61; // 0x61..0x69 = NumPad 1..9
pub const VK_KEY_1: i32 = 0x31; // 0x31..0x39 = Top-row '1'..'9' (no-numpad mode)

#[link(name = "winmm")]
extern "system" {
    fn mciSendStringW(
        lpsz_command: *const u16,
        lpsz_return_string: *mut u16,
        cch_return: u32,
        hwnd_callback: usize,
    ) -> u32;
}

#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(v_key: i32) -> i16;
}

fn mci_send(cmd: &str) -> (u32, String) {
    let wcmd: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let mut rbuf = [0u16; 256];
    let err = unsafe { mciSendStringW(wcmd.as_ptr(), rbuf.as_mut_ptr(), 255, 0) };
    let nul = rbuf.iter().position(|&c| c == 0).unwrap_or(rbuf.len());
    (err, String::from_utf16_lossy(&rbuf[..nul]))
}

fn is_vk_down(vk: i32) -> bool {
    (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
}

#[derive(Debug, Clone, Serialize)]
pub struct BgmStatus {
    pub current_path: Option<String>,
    pub file_name: String,
    pub playing: bool,
    pub paused: bool,
    pub loop_anim: bool,
    pub volume: i32,
}

impl Default for BgmStatus {
    fn default() -> Self {
        Self {
            current_path: None,
            file_name: String::new(),
            playing: false,
            paused: false,
            loop_anim: true,
            volume: 70,
        }
    }
}

enum BgmCmd {
    Play {
        path: PathBuf,
        loop_anim: bool,
        volume: i32,
    },
    PlaySpan {
        path: PathBuf,
        loop_sec: f64,
        volume: i32,
    },
    Restart,
    TogglePause,
    Stop,
    SetVolume(i32),
    Quit,
}

struct MciWorker {
    alias: &'static str,
    status: Arc<Mutex<BgmStatus>>,
    mci_active: bool,
    is_wav: bool,
    loop_span_ms: Option<u32>,
}

impl MciWorker {
    fn update_status(&self, f: impl FnOnce(&mut BgmStatus)) {
        if let Ok(mut st) = self.status.lock() {
            f(&mut st);
        }
    }

    fn stop_internal(&mut self) {
        if self.mci_active {
            let _ = mci_send(&format!("stop {}", self.alias));
            let _ = mci_send(&format!("close {}", self.alias));
            self.mci_active = false;
        }
        self.update_status(|st| {
            st.playing = false;
            st.paused = false;
        });
    }

    fn play_path(&mut self, path: &Path, loop_anim: bool, volume: i32) {
        self.loop_span_ms = None;
        self.play_path_inner(path, loop_anim, volume, None);
    }

    fn play_span(&mut self, path: &Path, loop_sec: f64, volume: i32) {
        let loop_ms = (loop_sec * 1000.0).round().max(1.0) as u32;
        self.loop_span_ms = Some(loop_ms);
        self.play_path_inner(path, true, volume, Some(loop_ms));
    }

    fn play_path_inner(&mut self, path: &Path, loop_anim: bool, volume: i32, span_ms: Option<u32>) {
        let vol = volume.clamp(0, 100);
        if !path.is_file() {
            return;
        }
        self.stop_internal();
        let mut is_wav = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("wav"))
            .unwrap_or(false);
        let pstr = path.to_string_lossy();
        let mci_type = if is_wav { "waveaudio" } else { "mpegvideo" };
        let (mut err, _) = mci_send(&format!("open \"{pstr}\" type {mci_type} alias {}", self.alias));
        if err != 0 && is_wav {
            let (e2, _) = mci_send(&format!("open \"{pstr}\" type mpegvideo alias {}", self.alias));
            err = e2;
            if err == 0 {
                is_wav = false;
            }
        }
        self.is_wav = is_wav;
        self.mci_active = err == 0;
        if self.mci_active {
            let _ = mci_send(&format!("set {} time format milliseconds", self.alias));
            let _ = mci_send(&format!("setaudio {} volume to {}", self.alias, vol * 10));
            if let Some(loop_ms) = span_ms {
                let _ = mci_send(&format!("play {} from 0 to {loop_ms}", self.alias));
            } else {
                let rep = if loop_anim && !is_wav { " repeat" } else { "" };
                let _ = mci_send(&format!("play {} from 0{rep}", self.alias));
            }
        }
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        self.update_status(|st| {
            st.current_path = Some(pstr.into_owned());
            st.file_name = fname;
            st.loop_anim = loop_anim;
            st.volume = vol;
            st.playing = true;
            st.paused = false;
        });
    }

    fn restart(&mut self) {
        let snap = self.status.lock().ok().map(|s| s.clone());
        let Some(st) = snap else { return };
        let Some(ref p_str) = st.current_path else { return };
        let path = PathBuf::from(p_str);
        if !path.is_file() {
            return;
        }
        if !self.mci_active {
            self.play_path(&path, st.loop_anim, st.volume);
            return;
        }
        let (err, _) = if let Some(loop_ms) = self.loop_span_ms {
            mci_send(&format!("play {} from 0 to {loop_ms}", self.alias))
        } else {
            let rep = if st.loop_anim && !self.is_wav {
                " repeat"
            } else {
                ""
            };
            mci_send(&format!("play {} from 0{rep}", self.alias))
        };
        if err != 0 {
            self.play_path(&path, st.loop_anim, st.volume);
            return;
        }
        self.update_status(|s| {
            s.playing = true;
            s.paused = false;
        });
    }

    fn toggle_pause(&mut self) {
        let snap = self.status.lock().ok().map(|s| s.clone());
        let Some(st) = snap else { return };
        if !st.playing {
            if let Some(ref p_str) = st.current_path {
                self.play_path(Path::new(p_str), st.loop_anim, st.volume);
            }
            return;
        }
        if st.paused {
            if self.mci_active {
                let rep = if st.loop_anim && !self.is_wav {
                    " repeat"
                } else {
                    ""
                };
                let _ = mci_send(&format!("play {}{rep}", self.alias));
            }
            self.update_status(|s| s.paused = false);
        } else {
            if self.mci_active {
                let _ = mci_send(&format!("pause {}", self.alias));
            }
            self.update_status(|s| s.paused = true);
        }
    }

    fn set_volume(&mut self, vol_0_to_100: i32) {
        let vol = vol_0_to_100.clamp(0, 100);
        if self.mci_active {
            let _ = mci_send(&format!("setaudio {} volume to {}", self.alias, vol * 10));
        }
        self.update_status(|s| s.volume = vol);
    }

    fn poll_wav_loop(&self) {
        if !self.mci_active || !self.is_wav {
            return;
        }
        let need_loop = self
            .status
            .lock()
            .map(|s| s.playing && !s.paused && s.loop_anim)
            .unwrap_or(false);
        if !need_loop {
            return;
        }
        let (err, mode) = mci_send(&format!("status {} mode", self.alias));
        if err == 0 && mode.trim().eq_ignore_ascii_case("stopped") {
            if let Some(loop_ms) = self.loop_span_ms {
                let _ = mci_send(&format!("play {} from 0 to {loop_ms}", self.alias));
            } else {
                let _ = mci_send(&format!("play {} from 0", self.alias));
            }
        }
    }
}

pub struct BgmController {
    tx: mpsc::Sender<BgmCmd>,
    status: Arc<Mutex<BgmStatus>>,
    worker: Option<JoinHandle<()>>,
}

impl BgmController {
    pub fn new(initial_volume: i32) -> Self {
        Self::with_alias("wwai_bgm", initial_volume, 350)
    }

    pub fn with_alias(alias: &'static str, initial_volume: i32, poll_ms: u64) -> Self {
        let status = Arc::new(Mutex::new(BgmStatus {
            volume: initial_volume.clamp(0, 100),
            ..Default::default()
        }));
        let st_clone = Arc::clone(&status);
        let (tx, rx) = mpsc::channel::<BgmCmd>();
        let worker = thread::spawn(move || {
            let mut mci = MciWorker {
                alias,
                status: st_clone,
                mci_active: false,
                is_wav: false,
                loop_span_ms: None,
            };
            loop {
                match rx.recv_timeout(Duration::from_millis(poll_ms)) {
                    Ok(BgmCmd::Play {
                        path,
                        loop_anim,
                        volume,
                    }) => mci.play_path(&path, loop_anim, volume),
                    Ok(BgmCmd::PlaySpan {
                        path,
                        loop_sec,
                        volume,
                    }) => mci.play_span(&path, loop_sec, volume),
                    Ok(BgmCmd::Restart) => mci.restart(),
                    Ok(BgmCmd::TogglePause) => mci.toggle_pause(),
                    Ok(BgmCmd::Stop) => mci.stop_internal(),
                    Ok(BgmCmd::SetVolume(v)) => mci.set_volume(v),
                    Ok(BgmCmd::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        mci.stop_internal();
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => mci.poll_wav_loop(),
                }
            }
        });
        Self {
            tx,
            status,
            worker: Some(worker),
        }
    }

    pub fn status(&self) -> BgmStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn play(&self, path: &Path, loop_anim: bool, volume: Option<i32>) {
        let v = volume.unwrap_or_else(|| self.status().volume);
        let _ = self.tx.send(BgmCmd::Play {
            path: path.to_path_buf(),
            loop_anim,
            volume: v,
        });
    }

    pub fn play_span(&self, path: &Path, loop_sec: f64, volume: i32) {
        let _ = self.tx.send(BgmCmd::PlaySpan {
            path: path.to_path_buf(),
            loop_sec,
            volume,
        });
    }

    pub fn restart(&self) {
        let _ = self.tx.send(BgmCmd::Restart);
    }

    pub fn toggle_pause(&self) {
        let _ = self.tx.send(BgmCmd::TogglePause);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(BgmCmd::Stop);
    }

    pub fn set_volume(&self, vol: i32) {
        let _ = self.tx.send(BgmCmd::SetVolume(vol));
    }
}

impl Drop for BgmController {
    fn drop(&mut self) {
        let _ = self.tx.send(BgmCmd::Quit);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmKeyEvent {
    RestartF5,
    ToggleF7,
    Slot(usize),
}

#[derive(Default)]
pub struct KeySyncState {
    prev_down: HashMap<i32, bool>,
}

impl KeySyncState {
    pub fn reset(&mut self) {
        self.prev_down.clear();
    }

    pub fn handle_key_snapshot(
        &mut self,
        down_vks: &HashSet<i32>,
        enabled: bool,
        no_numpad: bool,
    ) -> Vec<BgmKeyEvent> {
        let ctrl = down_vks.contains(&VK_CONTROL);
        let alt = down_vks.contains(&VK_MENU);
        let shift = down_vks.contains(&VK_SHIFT);

        let mut rising = |vk: i32| -> bool {
            let was = self.prev_down.get(&vk).copied().unwrap_or(false);
            let now = down_vks.contains(&vk);
            self.prev_down.insert(vk, now);
            now && !was
        };

        let f5_edge = rising(VK_F5);
        let f7_edge = rising(VK_F7);
        let mut slot_edges = Vec::new();
        let mut toprow_edges = Vec::new();
        for s in 1..=9 {
            if rising(VK_NUMPAD1 + (s as i32) - 1) {
                slot_edges.push(s);
            }
            if rising(VK_KEY_1 + (s as i32) - 1) {
                toprow_edges.push(s);
            }
        }

        let mut events = Vec::new();
        if !enabled {
            return events;
        }
        if f5_edge && !ctrl && !alt && !shift {
            events.push(BgmKeyEvent::RestartF5);
        }
        if f7_edge && !ctrl && !alt && !shift {
            events.push(BgmKeyEvent::ToggleF7);
        }
        if alt && !ctrl && !shift {
            for s in slot_edges {
                events.push(BgmKeyEvent::Slot(s));
            }
        }
        if no_numpad && ctrl && alt && !shift {
            for s in toprow_edges {
                events.push(BgmKeyEvent::Slot(s));
            }
        }
        events
    }
}

pub struct KeySyncPoller {
    enabled: Arc<AtomicBool>,
    no_numpad: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl KeySyncPoller {
    pub fn start<F>(initial_enabled: bool, initial_no_numpad: bool, on_event: F) -> Self
    where
        F: Fn(BgmKeyEvent) + Send + 'static,
    {
        let enabled = Arc::new(AtomicBool::new(initial_enabled));
        let no_numpad = Arc::new(AtomicBool::new(initial_no_numpad));
        let shutdown = Arc::new(AtomicBool::new(false));
        let en = Arc::clone(&enabled);
        let nn = Arc::clone(&no_numpad);
        let sd = Arc::clone(&shutdown);
        let worker = thread::spawn(move || {
            let mut state = KeySyncState::default();
            let watched = [
                VK_CONTROL,
                VK_MENU,
                VK_SHIFT,
                VK_F5,
                VK_F7,
                VK_NUMPAD1,
                VK_NUMPAD1 + 1,
                VK_NUMPAD1 + 2,
                VK_NUMPAD1 + 3,
                VK_NUMPAD1 + 4,
                VK_NUMPAD1 + 5,
                VK_NUMPAD1 + 6,
                VK_NUMPAD1 + 7,
                VK_NUMPAD1 + 8,
                VK_KEY_1,
                VK_KEY_1 + 1,
                VK_KEY_1 + 2,
                VK_KEY_1 + 3,
                VK_KEY_1 + 4,
                VK_KEY_1 + 5,
                VK_KEY_1 + 6,
                VK_KEY_1 + 7,
                VK_KEY_1 + 8,
            ];
            while !sd.load(Ordering::Relaxed) {
                let is_on = en.load(Ordering::Relaxed);
                let use_nn = nn.load(Ordering::Relaxed);
                let mut down = HashSet::new();
                if is_on {
                    for &vk in &watched {
                        if is_vk_down(vk) {
                            down.insert(vk);
                        }
                    }
                } else {
                    state.reset();
                }
                for ev in state.handle_key_snapshot(&down, is_on, use_nn) {
                    on_event(ev);
                }
                thread::sleep(Duration::from_millis(45));
            }
        });
        Self {
            enabled,
            no_numpad,
            shutdown,
            worker: Some(worker),
        }
    }

    pub fn set_enabled(&self, val: bool) {
        self.enabled.store(val, Ordering::Relaxed);
    }

    pub fn set_no_numpad(&self, val: bool) {
        self.no_numpad.store(val, Ordering::Relaxed);
    }
}

impl Drop for KeySyncPoller {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_sync_rising_edges_and_modifiers() {
        let mut st = KeySyncState::default();
        // F5 pressed without modifiers triggers once on rising edge
        let mut down = HashSet::from([VK_F5]);
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![BgmKeyEvent::RestartF5]);
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![]);

        // Ctrl+F5 does not trigger RestartF5
        down.clear();
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![]);
        down = HashSet::from([VK_CONTROL, VK_F5]);
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![]);

        // Alt+NumPad3 triggers Slot(3)
        down = HashSet::from([VK_MENU, VK_NUMPAD1 + 2]);
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![BgmKeyEvent::Slot(3)]);
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![]);

        // Bare NumPad1 without Alt does not trigger
        down = HashSet::from([VK_NUMPAD1]);
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![]);

        // Ctrl+Alt+2 triggers Slot(2) only when no_numpad is enabled
        down = HashSet::from([VK_CONTROL, VK_MENU, VK_KEY_1 + 1]);
        assert_eq!(st.handle_key_snapshot(&down, true, false), vec![]);
        down.clear();
        assert_eq!(st.handle_key_snapshot(&down, true, true), vec![]);
        down = HashSet::from([VK_CONTROL, VK_MENU, VK_KEY_1 + 1]);
        assert_eq!(st.handle_key_snapshot(&down, true, true), vec![BgmKeyEvent::Slot(2)]);

        // F7 toggles when alone
        down = HashSet::from([VK_F7]);
        assert_eq!(st.handle_key_snapshot(&down, true, true), vec![BgmKeyEvent::ToggleF7]);
        assert_eq!(st.handle_key_snapshot(&down, false, true), vec![]);
    }
}

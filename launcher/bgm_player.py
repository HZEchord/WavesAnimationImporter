"""舞蹈 BGM 音訊綁定與遊戲快捷鍵（F5 / F7 / Alt+NumPad 1~9）同步播放模組。

特點：
1. 零第三方肥大音訊套件依賴：直接呼叫 Windows 內建 `winmm.dll` (`mciSendStringW`)，原生支援 `.mp3` / `.wav` / `.m4a` / `.flac`。
2. 唯讀按鍵狀態同步（`GetAsyncKeyState` 邊緣偵測）：
   - 不攔截、不吞鍵、不掛鉤（Hook）、不觸碰遊戲行程，讓 WWMI 照常收到 `F5` / `F7` / `Alt+Num1~9`，
     同時啟動器在背景毫秒級同步重頭播歌、暫停或切換對應槽位的 BGM！
"""
from __future__ import annotations

import ctypes
from pathlib import Path
import re
import sys
from typing import Callable, Dict, Iterable, List, Optional

from PySide6.QtCore import QObject, QTimer

AUDIO_EXTENSIONS = (".mp3", ".wav", ".m4a", ".flac", ".ogg")
_STRIP_SUFFIX_RE = re.compile(r"(?:[_\-\s]*(?:motion|dance|anim|vmd|fbx|1p|2p|paired|loop))+$", re.IGNORECASE)

VK_F5 = 0x74
VK_F7 = 0x76
VK_CONTROL = 0x11
VK_MENU = 0x12      # Alt
VK_SHIFT = 0x10
VK_NUMPAD1 = 0x61   # 0x61..0x69 = NumPad 1..9


def normalize_bgm_key(motion_source: str) -> str:
    """將動作來源檔名（如 '極樂淨土.vmd'）正規化為 BGM 綁定鍵值。"""
    name = Path(str(motion_source).strip()).name.lower()
    return name


def find_matching_bgm(motion_path_or_name: str | Path, search_dirs: Iterable[Path] = ()) -> Optional[Path]:
    """在動作檔同目錄與動作資料夾中，自動尋找同名（或去除 _motion/_dance 後同名）的音訊檔。"""
    raw = str(motion_path_or_name or "").strip()
    if not raw:
        return None
    p = Path(raw)
    stem = p.stem.strip()
    if not stem:
        return None
    alt_stem = _STRIP_SUFFIX_RE.sub("", stem).strip()
    candidate_stems = [s.lower() for s in dict.fromkeys([stem, alt_stem]) if s]

    dirs: List[Path] = []
    try:
        if p.is_absolute() and p.parent.is_dir():
            dirs.append(p.parent)
    except OSError:
        pass
    for d in search_dirs:
        try:
            dp = Path(d)
            if dp.is_dir() and dp not in dirs:
                dirs.append(dp)
        except OSError:
            continue

    for folder in dirs:
        for st in candidate_stems:
            for ext in AUDIO_EXTENSIONS:
                direct = folder / f"{st}{ext}"
                try:
                    if direct.is_file():
                        return direct.resolve()
                except OSError:
                    pass
        try:
            for child in folder.iterdir():
                if child.suffix.lower() in AUDIO_EXTENSIONS and child.stem.lower() in candidate_stems and child.is_file():
                    return child.resolve()
        except OSError:
            continue
    return None


class BgmPlayer(QObject):
    """Windows MCI 輕量音樂播放器（無音效卡或測試環境下自動退化為狀態模擬，絕不崩潰）。"""

    ALIAS = "wwai_bgm"

    def __init__(self, parent: Optional[QObject] = None):
        super().__init__(parent)
        self._current_path: Optional[Path] = None
        self._loop: bool = True
        self._volume: int = 75
        self._playing: bool = False
        self._paused: bool = False
        self._mci_active: bool = False
        self._is_wav: bool = False

        self._loop_timer = QTimer(self)
        self._loop_timer.setInterval(400)
        self._loop_timer.timeout.connect(self._check_wav_loop)

    @property
    def current_path(self) -> Optional[Path]:
        return self._current_path

    @property
    def volume(self) -> int:
        return self._volume

    def is_playing(self) -> bool:
        return self._playing and not self._paused

    def is_paused(self) -> bool:
        return self._playing and self._paused

    def _mci(self, cmd: str) -> tuple[int, str]:
        if sys.platform != "win32":
            return -1, ""
        try:
            buf = ctypes.create_unicode_buffer(256)
            err = ctypes.windll.winmm.mciSendStringW(cmd, buf, 255, 0)
            return int(err), buf.value
        except Exception:
            return -1, ""

    def set_volume(self, vol_0_to_100: int) -> None:
        self._volume = max(0, min(100, int(vol_0_to_100)))
        if self._mci_active:
            self._mci(f"setaudio {self.ALIAS} volume to {self._volume * 10}")

    def play(self, path: Path, loop: bool = True, volume: Optional[int] = None) -> bool:
        path = Path(path)
        if not path.is_file():
            return False
        if volume is not None:
            self._volume = max(0, min(100, int(volume)))
        self.stop()
        self._current_path = path
        self._loop = bool(loop)
        self._is_wav = (path.suffix.lower() == ".wav")

        mci_type = "waveaudio" if self._is_wav else "mpegvideo"
        err, _ = self._mci(f'open "{path}" type {mci_type} alias {self.ALIAS}')
        if err != 0 and self._is_wav:
            # 若 waveaudio 打不開（例如壓縮格式 WAV），改試 mpegvideo
            err, _ = self._mci(f'open "{path}" type mpegvideo alias {self.ALIAS}')
            if err == 0:
                self._is_wav = False

        self._mci_active = (err == 0)
        if self._mci_active:
            self._mci(f"set {self.ALIAS} time format milliseconds")
            self._mci(f"setaudio {self.ALIAS} volume to {self._volume * 10}")
            repeat_flag = " repeat" if (self._loop and not self._is_wav) else ""
            self._mci(f"play {self.ALIAS} from 0{repeat_flag}")
            if self._loop and self._is_wav:
                self._loop_timer.start()

        self._playing = True
        self._paused = False
        return True

    def restart(self) -> bool:
        if self._current_path is None or not self._current_path.is_file():
            return False
        if not self._mci_active:
            return self.play(self._current_path, loop=self._loop, volume=self._volume)
        repeat_flag = " repeat" if (self._loop and not self._is_wav) else ""
        err, _ = self._mci(f"play {self.ALIAS} from 0{repeat_flag}")
        if err != 0:
            return self.play(self._current_path, loop=self._loop, volume=self._volume)
        self._playing = True
        self._paused = False
        return True

    def pause(self) -> None:
        if not self._playing or self._paused:
            return
        if self._mci_active:
            self._mci(f"pause {self.ALIAS}")
        self._paused = True

    def resume(self) -> None:
        if not self._playing or not self._paused:
            return
        if self._mci_active:
            repeat_flag = " repeat" if (self._loop and not self._is_wav) else ""
            self._mci(f"play {self.ALIAS}{repeat_flag}")
        self._paused = False

    def toggle_pause(self) -> bool:
        """切換暫停／繼續；回傳切換後是否處於播放中。"""
        if not self._playing:
            if self._current_path and self._current_path.is_file():
                self.play(self._current_path, loop=self._loop, volume=self._volume)
                return True
            return False
        if self._paused:
            self.resume()
            return True
        self.pause()
        return False

    def stop(self) -> None:
        self._loop_timer.stop()
        if self._mci_active:
            self._mci(f"stop {self.ALIAS}")
            self._mci(f"close {self.ALIAS}")
            self._mci_active = False
        self._playing = False
        self._paused = False

    def _check_wav_loop(self) -> None:
        if not (self._mci_active and self._is_wav and self._loop and self.is_playing()):
            return
        err, mode = self._mci(f"status {self.ALIAS} mode")
        if err == 0 and mode.strip().lower() == "stopped":
            self._mci(f"play {self.ALIAS} from 0")


class BgmKeySyncPoller(QObject):
    """唯讀輪詢 F5 / F7 / Alt+NumPad 1..9 按鍵上升沿，讓舞蹈動作與 BGM 零延遲同步。"""

    def __init__(
        self,
        on_restart_f5: Callable[[], None],
        on_toggle_f7: Callable[[], None],
        on_slot_key: Callable[[int], None],
        parent: Optional[QObject] = None,
    ):
        super().__init__(parent)
        self._on_restart_f5 = on_restart_f5
        self._on_toggle_f7 = on_toggle_f7
        self._on_slot_key = on_slot_key
        self._enabled = True
        self._prev_down: Dict[int, bool] = {}

        self._timer = QTimer(self)
        self._timer.setInterval(45)
        self._timer.timeout.connect(self._poll)

    def set_enabled(self, enabled: bool) -> None:
        self._enabled = bool(enabled)
        self._prev_down.clear()
        if self._enabled and sys.platform == "win32":
            self._timer.start()
        else:
            self._timer.stop()

    @staticmethod
    def _is_down(vk: int) -> bool:
        if sys.platform != "win32":
            return False
        try:
            return bool(ctypes.windll.user32.GetAsyncKeyState(vk) & 0x8000)
        except Exception:
            return False

    def handle_key_snapshot(self, down_vks: set[int]) -> None:
        """處理一幀按鍵快照（抽離成純函式方便單元測試驗證邊緣觸發邏輯）。"""
        ctrl = VK_CONTROL in down_vks
        alt = VK_MENU in down_vks
        shift = VK_SHIFT in down_vks

        def rising(vk: int) -> bool:
            was = self._prev_down.get(vk, False)
            now = vk in down_vks
            self._prev_down[vk] = now
            return now and not was

        f5_edge = rising(VK_F5)
        f7_edge = rising(VK_F7)
        slot_edges = [s for s in range(1, 10) if rising(VK_NUMPAD1 + s - 1)]

        if not self._enabled:
            return
        if f5_edge and not (ctrl or alt or shift):
            self._on_restart_f5()
        if f7_edge and not (ctrl or alt or shift):
            self._on_toggle_f7()
        if alt and not ctrl and not shift:
            for s in slot_edges:
                self._on_slot_key(s)

    def _poll(self) -> None:
        watched = (VK_CONTROL, VK_MENU, VK_SHIFT, VK_F5, VK_F7) + tuple(VK_NUMPAD1 + i for i in range(9))
        down = {vk for vk in watched if self._is_down(vk)}
        self.handle_key_snapshot(down)

"""
WuWaLoungePoseLauncher - 《鳴潮》正式服單人休息室舉手視覺模組啟動器 (MVP + Live Pivot Delta)
嚴格遵守反作弊紅線：
  1. 絕不讀寫或注入《鳴潮》遊戲進程記憶體 (無 OpenProcess / ReadProcessMemory / DLL Injection)。
  2. 絕不修改任何遊戲本體 .pak 檔案。
  3. 僅產生 WWMI (3DMigoto DX11) 外部緩衝區 `PoseOverride.buf` 與 `LiveParams.ini`，
     並可選透過標準鍵盤事件送出 F10 通知 3DMigoto 熱重載。
"""

from __future__ import annotations

import ctypes
import json
import os
import shutil
import subprocess
import sys
import tkinter as tk
from pathlib import Path
from tkinter import filedialog, messagebox, ttk
from typing import Dict, List, Optional

# 確保可匯入同目錄 pose_math_ue4 與 tools/auto_calibrate_from_dump
THIS_DIR = Path(__file__).resolve().parent
PROJECT_ROOT = THIS_DIR.parent
TOOLS_DIR = PROJECT_ROOT / "tools"
for _p in (str(THIS_DIR), str(TOOLS_DIR)):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from pose_math_ue4 import (  # noqa: E402
    ArmPoseParams,
    build_character_arm_records,
    write_pose_override_buffer,
)
from auto_calibrate_from_dump import (  # noqa: E402
    calibrate_from_frame_dump,
    find_latest_frame_analysis,
    update_characters_json_with_calibration,
)

VK_F10 = 0x79
KEYEVENTF_KEYUP = 0x0002


def auto_detect_paths() -> Dict[str, str]:
    """自動偵測本機 XXMI Launcher、WWMI Mods 資料夾與《鳴潮》安裝路徑。"""
    appdata = os.environ.get("APPDATA", "")
    localappdata = os.environ.get("LOCALAPPDATA", "")
    userprofile = os.environ.get("USERPROFILE", "")

    xxmi_candidates = [
        Path("D:/git/XXMI-Launcher/Resources/Bin/XXMI Launcher.exe"),
        Path(appdata) / "XXMI Launcher" / "Resources" / "Bin" / "XXMI Launcher.exe",
        Path(appdata) / "XXMI Launcher" / "XXMI Launcher.exe",
        Path(localappdata) / "XXMI Launcher" / "XXMI Launcher.exe",
        Path("C:/XXMI Launcher/XXMI Launcher.exe"),
        Path("D:/XXMI Launcher/XXMI Launcher.exe"),
        Path("D:/Games/XXMI Launcher/XXMI Launcher.exe"),
        Path(userprofile) / "Desktop" / "XXMI Launcher" / "XXMI Launcher.exe",
    ]
    wwmi_mods_candidates = [
        Path("D:/git/XXMI-Launcher/WWMI/Mods"),
        Path(appdata) / "XXMI Launcher" / "WWMI" / "Mods",
        Path(localappdata) / "XXMI Launcher" / "WWMI" / "Mods",
        Path("C:/XXMI Launcher/WWMI/Mods"),
        Path("D:/XXMI Launcher/WWMI/Mods"),
        Path("D:/Games/XXMI Launcher/WWMI/Mods"),
    ]
    game_candidates = [
        Path("D:/SteamLibrary/steamapps/common/Wuthering Waves/Wuthering Waves Game"),
        Path("D:/SteamLibrary/steamapps/common/Wuthering Waves"),
        Path("C:/Program Files (x86)/Steam/steamapps/common/Wuthering Waves/Wuthering Waves Game"),
        Path("D:/Wuthering Waves"),
        Path("C:/Wuthering Waves"),
    ]

    found_xxmi = next((str(p) for p in xxmi_candidates if p.is_file()), "")
    found_mods = next((str(p) for p in wwmi_mods_candidates if p.is_dir()), "")
    found_game = next((str(p) for p in game_candidates if p.is_dir()), "")

    if found_xxmi and not found_mods:
        # 從 XXMI Launcher.exe 向上推算 WWMI/Mods
        exe_path = Path(found_xxmi)
        for parent in [exe_path.parent, exe_path.parent.parent, exe_path.parent.parent.parent]:
            cand = parent / "WWMI" / "Mods"
            if cand.is_dir():
                found_mods = str(cand)
                break

    return {
        "xxmi_exe_path": found_xxmi,
        "wwmi_mods_dir": found_mods,
        "game_root": found_game,
    }


def send_f10_to_wuthering_waves() -> tuple[bool, str]:
    """
    尋找《鳴潮》遊戲視窗 (UnrealWindow) 並切換前景後送出 VK_F10 觸發 WWMI 熱重載。
    全程僅使用標準 user32 視窗焦點與鍵盤輸入 API，絕不開啟遊戲 Process Handle。
    """
    if os.name != "nt":
        return False, "非 Windows 環境無法送出 F10。"

    user32 = ctypes.windll.user32
    target_hwnd = 0

    WNDENUMPROC = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)

    def enum_cb(hwnd: int, _lparam: int) -> bool:
        nonlocal target_hwnd
        if not user32.IsWindowVisible(hwnd):
            return True
        length = user32.GetWindowTextLengthW(hwnd)
        if length <= 0:
            return True
        buf = ctypes.create_unicode_buffer(length + 1)
        user32.GetWindowTextW(hwnd, buf, length + 1)
        title = buf.value
        cls_buf = ctypes.create_unicode_buffer(64)
        user32.GetClassNameW(hwnd, cls_buf, 64)
        if cls_buf.value == "UnrealWindow" or any(
            kw in title for kw in ("Wuthering Waves", "鳴潮", "鸣潮")
        ):
            target_hwnd = hwnd
            return False
        return True

    user32.EnumWindows(WNDENUMPROC(enum_cb), 0)
    if not target_hwnd:
        return False, "未偵測到執行中的《鳴潮》視窗，已僅更新硬碟上的 Buffer 檔案。"

    user32.SetForegroundWindow(target_hwnd)
    ctypes.windll.kernel32.Sleep(80)
    scancode = user32.MapVirtualKeyW(VK_F10, 0)
    user32.keybd_event(VK_F10, scancode, 0, 0)
    ctypes.windll.kernel32.Sleep(35)
    user32.keybd_event(VK_F10, scancode, KEYEVENTF_KEYUP, 0)
    return True, "已將《鳴潮》切至前景並送出 F10 觸發 WWMI 熱重載。"


class WuWaPoseLauncherApp:
    def __init__(self, root: tk.Tk) -> None:
        self.root = root
        self.root.title("鳴潮休息室舉手模組啟動器 (WuWa Lounge Pose Launcher - WWMI DX11)")
        self.root.geometry("760x720")
        self.root.minsize(720, 680)

        self.config_dir = PROJECT_ROOT / "config"
        self.characters_path = self.config_dir / "characters.json"
        self.settings_path = self.config_dir / "launcher_settings.json"
        self.local_mod_dir = PROJECT_ROOT / "mod" / "WuWaLoungeArmRaise"

        self.characters_data = self._load_json(self.characters_path, default={"characters": {}})
        self.settings = self._load_json(self.settings_path, default={})
        self._merge_autodetected_paths()

        # Tkinter Variables
        self.var_game_root = tk.StringVar(value=self.settings.get("game_root", ""))
        self.var_xxmi_exe = tk.StringVar(value=self.settings.get("xxmi_exe_path", ""))
        self.var_wwmi_mods = tk.StringVar(value=self.settings.get("wwmi_mods_dir", ""))

        chars = self.characters_data.get("characters", {})
        default_char = self.settings.get(
            "selected_character",
            self.characters_data.get("default_character", next(iter(chars.keys()), "")),
        )
        self.var_char_id = tk.StringVar(value=default_char)
        self.var_auto_f10 = tk.BooleanVar(value=bool(self.settings.get("auto_send_f10", False)))

        last_pose = self.settings.get("last_pose", {})
        self.var_enabled = tk.BooleanVar(value=bool(last_pose.get("enabled", True)))
        self.var_clavicle = tk.DoubleVar(value=float(last_pose.get("clavicle_lift_deg", 8.0)))
        self.var_pitch = tk.DoubleVar(value=float(last_pose.get("shoulder_pitch_deg", 75.0)))
        self.var_roll = tk.DoubleVar(value=float(last_pose.get("shoulder_roll_deg", 15.0)))
        self.var_twist = tk.DoubleVar(value=float(last_pose.get("upper_arm_twist_deg", 0.0)))
        self.var_elbow = tk.DoubleVar(value=float(last_pose.get("elbow_bend_deg", 35.0)))
        self.var_wrist = tk.DoubleVar(value=float(last_pose.get("wrist_pitch_deg", 10.0)))
        self.var_blend = tk.DoubleVar(value=float(last_pose.get("blend_weight", 1.0)))

        self.var_status = tk.StringVar(value="就緒。請確認 WWMI Mods 路徑與角色 Hash 設定。")

        self._build_ui()
        # 啟動時先在專案內確保生成一份最新 PoseOverride.buf
        self.apply_buffer(deploy_to_wwmi=False, silent=True)

    @staticmethod
    def _load_json(path: Path, default: dict) -> dict:
        try:
            if path.is_file():
                return json.loads(path.read_text(encoding="utf-8"))
        except Exception:
            pass
        return default

    def _merge_autodetected_paths(self) -> None:
        detected = auto_detect_paths()
        for key, val in detected.items():
            if not self.settings.get(key) and val:
                self.settings[key] = val

    def _save_settings(self) -> None:
        self.settings.update(
            {
                "game_root": self.var_game_root.get().strip(),
                "xxmi_exe_path": self.var_xxmi_exe.get().strip(),
                "wwmi_mods_dir": self.var_wwmi_mods.get().strip(),
                "selected_character": self.var_char_id.get().strip(),
                "auto_send_f10": bool(self.var_auto_f10.get()),
                "last_pose": {
                    "enabled": bool(self.var_enabled.get()),
                    "clavicle_lift_deg": round(float(self.var_clavicle.get()), 2),
                    "shoulder_pitch_deg": round(float(self.var_pitch.get()), 2),
                    "shoulder_roll_deg": round(float(self.var_roll.get()), 2),
                    "upper_arm_twist_deg": round(float(self.var_twist.get()), 2),
                    "elbow_bend_deg": round(float(self.var_elbow.get()), 2),
                    "wrist_pitch_deg": round(float(self.var_wrist.get()), 2),
                    "blend_weight": round(float(self.var_blend.get()), 3),
                },
            }
        )
        self.config_dir.mkdir(parents=True, exist_ok=True)
        self.settings_path.write_text(
            json.dumps(self.settings, ensure_ascii=False, indent=2), encoding="utf-8"
        )

    def _build_ui(self) -> None:
        pad = {"padx": 12, "pady": 6}

        # Top Safety Banner
        banner = ttk.LabelFrame(self.root, text="安全邊界聲明 (反作弊合規模式)")
        banner.pack(fill="x", **pad)
        ttk.Label(
            banner,
            text=(
                "• 僅限《鳴潮》正式服【單人模式】休息室視覺使用，嚴禁用於多人連線。\n"
                "• 純 XXMI / WWMI (DX11 渲染層) Buffer 覆寫，零 .pak 修改、零 UE4 記憶體讀寫或進程注入。\n"
                "• 遊戲內快捷鍵：按【Numpad 1】一鍵切換舉手 / 恢復原待機動作；按【F10】重載滑桿角度。"
            ),
            foreground="#1a5fb4",
            justify="left",
        ).pack(anchor="w", padx=10, pady=6)

        # Paths Frame
        paths_frame = ttk.LabelFrame(self.root, text="1. 環境與部署路徑設定")
        paths_frame.pack(fill="x", **pad)
        paths_frame.columnconfigure(1, weight=1)

        self._add_path_row(paths_frame, 0, "XXMI Launcher.exe:", self.var_xxmi_exe, self._browse_xxmi)
        self._add_path_row(paths_frame, 1, "WWMI Mods 目錄:", self.var_wwmi_mods, self._browse_wwmi_mods)
        self._add_path_row(paths_frame, 2, "鳴潮遊戲目錄 (參考):", self.var_game_root, self._browse_game)

        # Character Selection Frame
        char_frame = ttk.LabelFrame(self.root, text="2. 休息室目標角色")
        char_frame.pack(fill="x", **pad)
        ttk.Label(char_frame, text="選擇角色設定檔:").pack(side="left", padx=8, pady=6)

        chars = self.characters_data.get("characters", {})
        char_ids = list(chars.keys())
        self.combo_char = ttk.Combobox(
            char_frame, textvariable=self.var_char_id, values=char_ids, state="readonly", width=26
        )
        self.combo_char.pack(side="left", padx=6, pady=6)
        ttk.Button(
            char_frame,
            text="⚡ 從最新 F8 Dump 自動校準角色",
            command=self._auto_calibrate_from_latest_dump,
        ).pack(side="left", padx=6, pady=6)
        self.lbl_char_info = ttk.Label(char_frame, text="")
        self.lbl_char_info.pack(side="left", padx=8)
        self.combo_char.bind("<<ComboboxSelected>>", lambda _e: self._update_char_label())
        self._update_char_label()

        # Pose Sliders Frame
        sliders_frame = ttk.LabelFrame(self.root, text="3. 右臂 FK / 呼吸同步樞紐角度控制 (UE4 Z-Up)")
        sliders_frame.pack(fill="both", expand=True, **pad)
        sliders_frame.columnconfigure(1, weight=1)

        chk_row = ttk.Frame(sliders_frame)
        chk_row.grid(row=0, column=0, columnspan=3, sticky="w", padx=8, pady=4)
        ttk.Checkbutton(
            chk_row, text="啟用右臂舉手覆寫 (Enable Arm Raise)", variable=self.var_enabled
        ).pack(side="left", padx=(0, 18))
        ttk.Checkbutton(
            chk_row,
            text="套用時自動對《鳴潮》視窗送出 F10 熱重載",
            variable=self.var_auto_f10,
        ).pack(side="left")

        slider_specs = [
            ("鎖骨微抬 (Clavicle Lift °)", self.var_clavicle, -15.0, 35.0),
            ("右肩抬舉 (Shoulder Pitch °)", self.var_pitch, -45.0, 165.0),
            ("右肩外展 (Shoulder Roll °)", self.var_roll, -60.0, 90.0),
            ("上臂旋扭 (Upper Arm Twist °)", self.var_twist, -90.0, 90.0),
            ("手肘彎曲 (Elbow Bend °)", self.var_elbow, 0.0, 145.0),
            ("手腕微調 (Wrist Pitch °)", self.var_wrist, -60.0, 60.0),
            ("混合權重 (Blend Weight)", self.var_blend, 0.0, 1.0),
        ]
        for idx, (label, var, low, high) in enumerate(slider_specs, start=1):
            self._add_slider_row(sliders_frame, idx, label, var, low, high)

        # Presets Row
        preset_frame = ttk.Frame(sliders_frame)
        preset_frame.grid(row=len(slider_specs) + 1, column=0, columnspan=3, sticky="ew", padx=8, pady=8)
        ttk.Label(preset_frame, text="快速姿勢預設:").pack(side="left", padx=(0, 8))
        ttk.Button(
            preset_frame,
            text="自然舉手打招呼",
            command=lambda: self._apply_preset(8.0, 75.0, 15.0, 0.0, 35.0, 10.0, 1.0),
        ).pack(side="left", padx=4)
        ttk.Button(
            preset_frame,
            text="高舉右手過肩",
            command=lambda: self._apply_preset(15.0, 135.0, 10.0, -10.0, 15.0, 5.0, 1.0),
        ).pack(side="left", padx=4)
        ttk.Button(
            preset_frame,
            text="45° 診斷微抬 (Phase 3 校準用)",
            command=lambda: self._apply_preset(0.0, 45.0, 0.0, 0.0, 0.0, 0.0, 1.0),
        ).pack(side="left", padx=4)
        ttk.Button(
            preset_frame,
            text="歸零重置",
            command=lambda: self._apply_preset(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0),
        ).pack(side="left", padx=4)

        # Action Buttons
        btn_frame = ttk.Frame(self.root)
        btn_frame.pack(fill="x", **pad)
        ttk.Button(
            btn_frame,
            text="寫入 Buffer 並部署至 WWMI Mods",
            command=lambda: self.apply_buffer(deploy_to_wwmi=True, silent=False),
        ).pack(side="left", padx=4, ipadx=8, ipady=4)
        ttk.Button(
            btn_frame,
            text="僅更新本機專案 Buffer",
            command=lambda: self.apply_buffer(deploy_to_wwmi=False, silent=False),
        ).pack(side="left", padx=4, ipadx=6, ipady=4)
        ttk.Button(
            btn_frame,
            text="開啟 XXMI Launcher (請確認啟用 DX11)",
            command=self._launch_xxmi,
        ).pack(side="right", padx=4, ipadx=8, ipady=4)

        # Status Bar
        status_bar = ttk.Label(
            self.root, textvariable=self.var_status, relief="sunken", anchor="w", padding=(8, 4)
        )
        status_bar.pack(fill="x", side="bottom")

    def _add_path_row(
        self, parent: ttk.Widget, row: int, label: str, var: tk.StringVar, cmd: object
    ) -> None:
        ttk.Label(parent, text=label).grid(row=row, column=0, sticky="w", padx=8, pady=3)
        ttk.Entry(parent, textvariable=var).grid(row=row, column=1, sticky="ew", padx=6, pady=3)
        ttk.Button(parent, text="瀏覽...", command=cmd).grid(row=row, column=2, padx=8, pady=3)  # type: ignore[arg-type]

    def _add_slider_row(
        self,
        parent: ttk.Widget,
        row: int,
        label: str,
        var: tk.DoubleVar,
        low: float,
        high: float,
    ) -> None:
        ttk.Label(parent, text=label, width=28).grid(row=row, column=0, sticky="w", padx=8, pady=3)
        val_lbl = ttk.Label(parent, text=f"{var.get():.2f}", width=8, anchor="e")
        val_lbl.grid(row=row, column=2, sticky="e", padx=8, pady=3)

        def on_slide(_val: str) -> None:
            val_lbl.configure(text=f"{var.get():.2f}")

        scale = ttk.Scale(
            parent, from_=low, to=high, orient="horizontal", variable=var, command=on_slide
        )
        scale.grid(row=row, column=1, sticky="ew", padx=6, pady=3)

    def _update_char_label(self) -> None:
        chars = self.characters_data.get("characters", {})
        cid = self.var_char_id.get()
        cfg = chars.get(cid, {})
        disp = cfg.get("display_name", cid)
        vb0_hash = cfg.get("vb0_hash", "00000000")
        ib_hash = cfg.get("ib_hash", "00000000")
        active_h = vb0_hash if vb0_hash != "00000000" else ib_hash
        status_tag = "⚠️ 待按一次 F8 自動校準" if active_h == "00000000" else f"VB0={active_h}"
        self.lbl_char_info.configure(text=f"{disp} [{status_tag}]")

    def _auto_calibrate_from_latest_dump(self) -> None:
        wwmi_mods = self.var_wwmi_mods.get().strip()
        wwmi_root = Path(wwmi_mods).parent if wwmi_mods else Path("D:/git/XXMI-Launcher/WWMI")
        dump_dir = find_latest_frame_analysis(wwmi_root)
        if dump_dir is None:
            chosen = filedialog.askdirectory(
                title="選擇 WWMI 匯出的 FrameAnalysis-* 資料夾（請先在遊戲休息室按 Numpad 0 -> F8）",
                initialdir=str(wwmi_root) if wwmi_root.is_dir() else None,
            )
            if not chosen:
                return
            dump_dir = Path(chosen)

        try:
            calib = calibrate_from_frame_dump(dump_dir)
            char_key = f"char_{calib.vb0_hash}"
            disp_name = f"休息室角色 ({calib.vb0_hash})"
            update_characters_json_with_calibration(
                self.characters_path, char_key, disp_name, calib
            )
            self.characters_data = self._load_json(self.characters_path, default={"characters": {}})
            char_ids = list(self.characters_data.get("characters", {}).keys())
            self.combo_char.configure(values=char_ids)
            self.var_char_id.set(char_key)
            self._update_char_label()
            self.apply_buffer(deploy_to_wwmi=True, silent=True)
            arm_comps = [c for c in calib.components if c.bones]
            messagebox.showinfo(
                "自動校準與部署成功",
                f"已從 {dump_dir.name} 自動辨識角色並部署至 WWMI！\n\n"
                f"• VB0 Hash: {calib.vb0_hash}\n"
                f"• CB4 Hash: {calib.cb4_hash}\n"
                f"• 右臂關聯子網格數: {len(arm_comps)} 個 Component\n\n"
                "現在請回到遊戲休息室按一下【F10】熱重載，即可用【F7】或【Numpad 1】切換舉手！",
            )
        except Exception as exc:
            messagebox.showerror("自動校準失敗", f"解析 Frame Dump 時發生錯誤：\n{exc}")

    def _apply_preset(
        self,
        clav: float,
        pitch: float,
        roll: float,
        twist: float,
        elbow: float,
        wrist: float,
        blend: float,
    ) -> None:
        self.var_clavicle.set(clav)
        self.var_pitch.set(pitch)
        self.var_roll.set(roll)
        self.var_twist.set(twist)
        self.var_elbow.set(elbow)
        self.var_wrist.set(wrist)
        self.var_blend.set(blend)
        # 觸發 UI 數值刷新並立即寫入本機 Buffer
        self.root.update_idletasks()
        self.apply_buffer(deploy_to_wwmi=bool(self.var_wwmi_mods.get().strip()), silent=True)
        self.var_status.set("已套用預設角度並更新 PoseOverride.buf。")

    def _browse_xxmi(self) -> None:
        path = filedialog.askopenfilename(
            title="選擇 XXMI Launcher.exe",
            filetypes=[("XXMI Launcher", "XXMI Launcher.exe"), ("Executable", "*.exe")],
        )
        if path:
            self.var_xxmi_exe.set(path)
            exe_p = Path(path)
            for parent in [exe_p.parent, exe_p.parent.parent, exe_p.parent.parent.parent]:
                cand = parent / "WWMI" / "Mods"
                if cand.is_dir() and not self.var_wwmi_mods.get():
                    self.var_wwmi_mods.set(str(cand))
                    break
            self._save_settings()

    def _browse_wwmi_mods(self) -> None:
        path = filedialog.askdirectory(title="選擇 WWMI\\Mods 資料夾")
        if path:
            self.var_wwmi_mods.set(path)
            self._save_settings()

    def _browse_game(self) -> None:
        path = filedialog.askdirectory(title="選擇《鳴潮》(Wuthering Waves) 遊戲根目錄")
        if path:
            self.var_game_root.set(path)
            self._save_settings()

    def _current_pose(self) -> ArmPoseParams:
        return ArmPoseParams(
            enabled=bool(self.var_enabled.get()),
            clavicle_lift_deg=float(self.var_clavicle.get()),
            shoulder_pitch_deg=float(self.var_pitch.get()),
            shoulder_roll_deg=float(self.var_roll.get()),
            upper_arm_twist_deg=float(self.var_twist.get()),
            elbow_bend_deg=float(self.var_elbow.get()),
            wrist_pitch_deg=float(self.var_wrist.get()),
            blend_weight=float(self.var_blend.get()),
        )

    def apply_buffer(self, deploy_to_wwmi: bool = True, silent: bool = False) -> None:
        self.characters_data = self._load_json(self.characters_path, default={"characters": {}})
        chars = self.characters_data.get("characters", {})
        cid = self.var_char_id.get()
        if cid not in chars:
            if not silent:
                messagebox.showerror("角色設定錯誤", f"找不到角色設定：{cid}")
            return

        char_cfg = chars[cid]
        pose = self._current_pose()
        records = build_character_arm_records(char_cfg, pose)

        buffers_dir = self.local_mod_dir / "Buffers"
        local_buf_path = buffers_dir / "PoseOverride.buf"
        nbytes = write_pose_override_buffer(records, local_buf_path)

        # 若角色具備多 Component 局部骨骼映射 (component_bone_map)，為每個子網格生成專屬 Buffer
        comp_specs: List[dict] = []
        raw_comp_map = char_cfg.get("component_bone_map", {})
        if isinstance(raw_comp_map, dict):
            for k, v in raw_comp_map.items():
                if k in ("comment", "default") or not isinstance(v, dict) or "bones" not in v:
                    continue
                sub_cfg = dict(char_cfg)
                sub_cfg["bones"] = v["bones"]
                sub_cfg["follower_bones"] = v.get("follower_bones", {})
                if "matrix_mode" in v:
                    sub_cfg["matrix_mode"] = v["matrix_mode"]
                if "bind_pivots_ue4_m" in v:
                    sub_cfg["bind_pivots_ue4_m"] = v["bind_pivots_ue4_m"]
                sub_records = build_character_arm_records(sub_cfg, pose)
                if not sub_records:
                    continue
                comp_id = int(v.get("component_id", len(comp_specs)))
                buf_name = f"PoseOverride_Comp{comp_id}.buf"
                nbytes += write_pose_override_buffer(sub_records, buffers_dir / buf_name)
                comp_specs.append(
                    {
                        "component_id": comp_id,
                        "first_index": int(v.get("first_index", 0)),
                        "index_count": int(v.get("index_count", 0)),
                        "override_count": len(sub_records),
                        "buf_filename": f"Buffers/{buf_name}",
                    }
                )

        # 同步更新 LiveParams.ini (使用 post 覆寫 d3dx_user.ini 舊持久化狀態，確保 F10 重載後立即與啟動器勾選狀態一致)
        live_ini_path = self.local_mod_dir / "LiveParams.ini"
        enabled_int = 1 if pose.enabled else 0
        live_ini_content = (
            "; Auto-generated by WuWaLoungePoseLauncher - External Live Parameters\n"
            "namespace = WuWaLoungeArmRaise\n\n"
            "[Constants]\n"
            f"post $arm_raise_enabled = {enabled_int}\n"
            f"post $blend_weight = {pose.blend_weight:.6f}\n"
            f"post $override_count = {len(records)}\n"
        )
        live_ini_path.write_text(live_ini_content, encoding="utf-8")

        vb0_hash = str(char_cfg.get("vb0_hash", "00000000")).strip()
        cb4_hash = str(char_cfg.get("cb4_hash", "00000000")).strip()
        stride_float4 = max(3, int(char_cfg.get("bone_matrix_stride_bytes", 48)) // 16)
        self._sync_mod_ini_target(vb0_hash, cb4_hash, stride_float4, comp_specs)

        self._save_settings()

        msg = f"已寫入 {len(records)} 根骨骼 ({nbytes} bytes) 至專案 Buffers/PoseOverride.buf。"

        if deploy_to_wwmi:
            wwmi_mods = self.var_wwmi_mods.get().strip()
            if not wwmi_mods:
                if not silent:
                    messagebox.showwarning(
                        "尚未設定 WWMI Mods 目錄",
                        f"{msg}\n\n請先在上方選擇 `WWMI\\Mods` 目錄後即可一鍵部署至遊戲！",
                    )
                self.var_status.set(msg + " (尚未設定 WWMI Mods 目錄)")
                return

            mods_root = Path(wwmi_mods)
            if not mods_root.is_dir():
                if not silent:
                    messagebox.showwarning(
                        "WWMI 尚未初始化",
                        f"{msg}\n\n尚未偵測到 `{mods_root}`。\n"
                        "請先點右下角「開啟 XXMI Launcher」，切換至【鳴潮 (WWMI)】並點擊一次【Install / Update】完成下載初始化後，再按部署！",
                    )
                self.var_status.set(msg + " (請先在 XXMI Launcher 安裝 WWMI 套件)")
                return

            target_dir = mods_root / "WuWaLoungeArmRaise"
            try:
                if target_dir.exists():
                    shutil.rmtree(target_dir)
                shutil.copytree(self.local_mod_dir, target_dir)
                msg = f"已部署模組至 {target_dir} ({nbytes} bytes)。"
            except Exception as exc:
                if not silent:
                    messagebox.showerror("部署失敗", f"無法複製檔案至 WWMI Mods：\n{exc}")
                self.var_status.set(f"部署失敗：{exc}")
                return

            if self.var_auto_f10.get():
                ok, f10_msg = send_f10_to_wuthering_waves()
                msg += f" {f10_msg}"

        self.var_status.set(msg)

    def _sync_mod_ini_target(
        self, vb0_hash: str, cb4_hash: str, stride_float4: int, comp_specs: List[dict]
    ) -> None:
        mod_ini_path = self.local_mod_dir / "mod.ini"
        if not mod_ini_path.is_file():
            return
        text = mod_ini_path.read_text(encoding="utf-8")

        # 1) 更新 cb4_hash 與 bone_stride_float4
        lines = text.splitlines()
        in_mark_cb = False
        updated_lines: List[str] = []
        for line in lines:
            stripped = line.strip()
            if stripped.startswith("[") and stripped.endswith("]"):
                in_mark_cb = stripped == "[TextureOverride_MarkBoneDataCB]"
            if stripped.startswith("global $bone_stride_float4 ="):
                line = f"global $bone_stride_float4 = {stride_float4}"
            elif in_mark_cb and stripped.startswith("hash ="):
                line = f"hash = {cb4_hash}"
            updated_lines.append(line)
        text = "\n".join(updated_lines) + "\n"

        # 2) 重建 AUTO_CHARACTER_SECTIONS 區塊（支援多 Component match_first_index 或單一 VB0）
        begin_tag = "; --- BEGIN AUTO_CHARACTER_SECTIONS ---"
        end_tag = "; --- END AUTO_CHARACTER_SECTIONS ---"
        if begin_tag in text and end_tag in text:
            block_lines: List[str] = [begin_tag]
            if comp_specs:
                for spec in comp_specs:
                    cid = spec["component_id"]
                    block_lines.extend(
                        [
                            f"[ResourcePoseOverrideBuf_Comp{cid}]",
                            "type = StructuredBuffer",
                            "stride = 64",
                            f"filename = {spec['buf_filename']}",
                            "",
                            f"[TextureOverride_TargetCharacter_Comp{cid}]",
                            f"hash = {vb0_hash}",
                            f"match_first_index = {spec['first_index']}",
                            f"match_index_count = {spec['index_count']}",
                            "if $arm_raise_enabled == 1",
                            f"    $override_count = {spec['override_count']}",
                            f"    ResourceActivePoseOverride = ref ResourcePoseOverrideBuf_Comp{cid}",
                            "    run = CommandList_ApplyArmRaise_WWMI",
                            "    post run = CommandList_RestoreOriginalCBs",
                            "endif",
                            "",
                        ]
                    )
            else:
                block_lines.extend(
                    [
                        "[TextureOverride_TargetCharacter_VB0]",
                        f"hash = {vb0_hash}",
                        "if $arm_raise_enabled == 1",
                        "    ResourceActivePoseOverride = ref ResourcePoseOverrideBuf",
                        "    run = CommandList_ApplyArmRaise_WWMI",
                        "    post run = CommandList_RestoreOriginalCBs",
                        "endif",
                    ]
                )
            block_lines.append(end_tag)
            pre = text.split(begin_tag)[0]
            post = text.split(end_tag)[1]
            text = pre + "\n".join(block_lines) + post

        mod_ini_path.write_text(text, encoding="utf-8")

    def _launch_xxmi(self) -> None:
        xxmi_exe = self.var_xxmi_exe.get().strip()
        if not xxmi_exe or not Path(xxmi_exe).is_file():
            messagebox.showwarning(
                "找不到 XXMI Launcher",
                "請先點擊「瀏覽...」指定本機的 `XXMI Launcher.exe`！\n\n"
                "提示：在 XXMI Launcher 的 WWMI 設定中，請務必勾選「Force DirectX 11」（強制 DX11 模式啟動）。",
            )
            return
        self._save_settings()
        try:
            if os.name == "nt":
                os.startfile(xxmi_exe)
            else:
                subprocess.Popen([xxmi_exe], cwd=str(Path(xxmi_exe).parent))
            self.var_status.set("已啟動 XXMI Launcher。請直接點右下角 Start 進入單人休息室。")
        except Exception as exc:
            messagebox.showerror("啟動失敗", f"無法啟動 XXMI Launcher：\n{exc}")


def main() -> None:
    if "--smoke-test" in sys.argv:
        print("SMOKE_TEST_OK")
        return
    root = tk.Tk()
    WuWaPoseLauncherApp(root)
    root.lift()
    root.attributes("-topmost", True)
    root.after(600, lambda: root.attributes("-topmost", False))
    root.focus_force()
    root.mainloop()


if __name__ == "__main__":
    main()

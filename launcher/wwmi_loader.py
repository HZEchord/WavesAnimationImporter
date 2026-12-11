"""鳴潮模組載入器（XXMI / WWMI）自動偵測、狀態檢查與一鍵啟動整合。

對應 EAI 專案中的 EAI.Launcher + EfmiLoader 角色，但完全遵循《鳴潮》官方正式服安全規範：
透過官方 XXMI Launcher 的 `--nogui --xxmi WWMI` 介面掛載 WWMI (d3d11.dll)，
不修改遊戲 .pak、不繞過 ACE 反作弊。
"""
from __future__ import annotations

import ctypes
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import List, Optional, Sequence


def candidate_xxmi_roots(mods_dir: str = "", configured_root: str = "") -> List[Path]:
    roots: List[Path] = []
    if configured_root:
        roots.append(Path(configured_root))
    if mods_dir:
        mp = Path(mods_dir)
        # .../XXMI-Launcher/WWMI/Mods -> .../XXMI-Launcher
        roots.extend([mp.parent.parent, mp.parent])
    env_appdata = os.environ.get("APPDATA", "")
    env_local = os.environ.get("LOCALAPPDATA", "")
    app_root = Path(sys.executable).resolve().parent if getattr(sys, "frozen", False) else Path(__file__).resolve().parent.parent
    roots.append(app_root / "tools" / "XXMI-Launcher")      # 首次設定精靈下載的位置
    for raw in (
        r"C:\XXMI Launcher",
        r"D:\XXMI Launcher",
        r"D:\Games\XXMI Launcher",
        os.path.join(env_appdata, "XXMI Launcher") if env_appdata else "",
        os.path.join(env_local, "XXMI Launcher") if env_local else "",
    ):
        if raw:
            roots.append(Path(raw))
    seen = set()
    unique: List[Path] = []
    for r in roots:
        key = str(r).lower()
        if key not in seen:
            seen.add(key)
            unique.append(r)
    return unique


def find_xxmi_root(mods_dir: str = "", configured_root: str = "") -> Optional[Path]:
    for root in candidate_xxmi_roots(mods_dir, configured_root):
        if (root / "Resources" / "Bin" / "XXMI Launcher.exe").is_file() or (root / "WWMI" / "d3dx.ini").is_file():
            return root
    return None


def has_live_buffer_extension(d3d11_dll: Path) -> bool:
    """檢查 WWMI/d3d11.dll 是否包含 EAI 式即時緩衝區熱更新擴充（EAILIVE2 / EaiPreviewIniVariable）。"""
    if not d3d11_dll.is_file():
        return False
    try:
        blob = d3d11_dll.read_bytes()
        return (b"EAILIVE2" in blob) or (b"EaiPreviewIniVariable" in blob)
    except OSError:
        return False


def inspect_wwmi_status(mods_dir: str = "", configured_root: str = "") -> dict:
    root = find_xxmi_root(mods_dir, configured_root)
    if root is None:
        return {
            "ready": False,
            "xxmi_root": "",
            "launcher_exe": "",
            "mods_dir": mods_dir,
            "game_folder": "",
            "xxmi_version": "",
            "wwmi_version": "",
            "process_timeout": 0,
            "unsafe_mode": False,
            "live_buffer_dll": False,
            "active_mods": [],
            "summary": "還沒有 XXMI Launcher。按右邊的「首次設定…」可以自動下載。",
        }

    launcher_exe = root / "Resources" / "Bin" / "XXMI Launcher.exe"
    wwmi_dir = root / "WWMI"
    resolved_mods = Path(mods_dir) if (mods_dir and Path(mods_dir).is_dir()) else (wwmi_dir / "Mods")
    d3d11_dll = wwmi_dir / "d3d11.dll"
    cfg_path = root / "XXMI Launcher Config.json"

    xxmi_ver, wwmi_ver, game_folder, timeout, unsafe_mode = "", "", "", 30, False
    if cfg_path.is_file():
        try:
            cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
            pkgs = cfg.get("Packages", {}).get("packages", {})
            xxmi_ver = pkgs.get("XXMI", {}).get("deployed_version", "")
            wwmi_ver = pkgs.get("WWMI", {}).get("deployed_version", "")
            imp = cfg.get("Importers", {}).get("WWMI", {})
            game_folder = imp.get("Importer", {}).get("game_folder", "")
            timeout = int(imp.get("Importer", {}).get("process_timeout", 30))
            unsafe_mode = bool(imp.get("Migoto", {}).get("unsafe_mode", False))
        except Exception:
            pass

    active_mods: List[str] = []
    if resolved_mods.is_dir():
        for sub in sorted(resolved_mods.iterdir()):
            if sub.is_dir() and sub.name.startswith("WuWaBodyAnim") and not sub.name.startswith("DISABLED_"):
                active_mods.append(sub.name)

    live_dll = has_live_buffer_extension(d3d11_dll)
    ready = launcher_exe.is_file() and d3d11_dll.is_file() and (wwmi_dir / "d3dx.ini").is_file()
    ver_tag = f"XXMI {xxmi_ver or '?'} / WWMI {wwmi_ver or '?'}"
    live_tag = "｜支援免 F10 熱更新" if live_dll else ""
    mod_tag = f"｜啟用模組：{', '.join(active_mods)}" if active_mods else "｜尚無啟用動畫模組"
    summary = f"載入器就緒（{ver_tag}{live_tag}{mod_tag}）" if ready else f"已找到 XXMI Launcher，但還沒安裝 WWMI。按「首次設定…」照步驟完成。"

    return {
        "ready": ready,
        "xxmi_root": str(root),
        "launcher_exe": str(launcher_exe) if launcher_exe.is_file() else "",
        "mods_dir": str(resolved_mods),
        "game_folder": game_folder,
        "xxmi_version": xxmi_ver,
        "wwmi_version": wwmi_ver,
        "process_timeout": timeout,
        "unsafe_mode": unsafe_mode,
        "live_buffer_dll": live_dll,
        "active_mods": active_mods,
        "summary": summary,
    }


def _spawn_detached(exe: Path, args: Sequence[str] = ()) -> None:
    cmd = [str(exe), *args]
    flags = subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP if sys.platform == "win32" else 0
    try:
        subprocess.Popen(cmd, cwd=str(exe.parent), creationflags=flags)
    except OSError as err:
        if sys.platform == "win32" and getattr(err, "winerror", None) == 740:
            arg_str = subprocess.list2cmdline(list(args)) if args else None
            shell32 = ctypes.WinDLL("shell32", use_last_error=True)
            shell32.ShellExecuteW.argtypes = [
                ctypes.c_void_p, ctypes.c_wchar_p, ctypes.c_wchar_p,
                ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_int,
            ]
            shell32.ShellExecuteW.restype = ctypes.c_void_p
            rc = int(shell32.ShellExecuteW(None, "runas", str(exe), arg_str, str(exe.parent), 1) or 0)
            if rc <= 32:
                if rc == 5:
                    raise RuntimeError("已取消系統管理員權限（UAC）確認，未啟動 XXMI Launcher。") from err
                raise RuntimeError(f"以系統管理員權限啟動 XXMI Launcher 失敗（錯誤碼：{rc}）。") from err
            return
        raise


def launch_game_with_wwmi(mods_dir: str = "", configured_root: str = "") -> str:
    """像 EAI.Launcher 一樣直接透過 XXMI 無視窗模式啟動《鳴潮》並掛載 WWMI。"""
    status = inspect_wwmi_status(mods_dir, configured_root)
    if not status["ready"] or not status["launcher_exe"]:
        raise RuntimeError(status["summary"])
    exe = Path(status["launcher_exe"])
    _spawn_detached(exe, ["--nogui", "--xxmi", "WWMI"])
    return f"已呼叫 XXMI 載入器啟動《鳴潮》（WWMI {status['wwmi_version']}，超時等待 {status['process_timeout']} 秒）…"


def open_xxmi_gui(mods_dir: str = "", configured_root: str = "") -> str:
    status = inspect_wwmi_status(mods_dir, configured_root)
    if not status["launcher_exe"]:
        raise RuntimeError(status["summary"])
    exe = Path(status["launcher_exe"])
    _spawn_detached(exe)
    return f"已開啟 XXMI Launcher 設定視窗（{exe}）。"

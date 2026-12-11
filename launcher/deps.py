"""找出或下載本工具需要的外部程式：XXMI Launcher（載入模組）、Blender（只有匯入 FBX 需要）、遊戲位置。

不把別人的程式塞進套件，而是在使用者同意後從官方發布頁下載最新版：
  - WWMI 要跟著遊戲版本更新，內附的舊版很快就會失效。
  - 下載後一律核對官方公布的 SHA-256，解壓時擋掉跳出目標資料夾的路徑。
只連到下面 ALLOWED_PREFIXES 列出的官方位址。
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import string
import sys
import urllib.request
import zipfile
from pathlib import Path
from typing import Callable, List, Optional

USER_AGENT = "WavesAnimationImporter-Setup"
XXMI_API = "https://api.github.com/repos/SpectrumQT/XXMI-Launcher/releases/latest"
XXMI_DOWNLOAD_PREFIX = "https://github.com/SpectrumQT/XXMI-Launcher/releases/download/"
XXMI_PAGE = "https://github.com/SpectrumQT/XXMI-Launcher/releases/latest"
BLENDER_INDEX = "https://download.blender.org/release/Blender4.2/"
BLENDER_PAGE = "https://www.blender.org/download/lts/4-2/"
FMODEL_PAGE = "https://fmodel.app/"
OODLE_DOWNLOAD_PREFIX = "https://github.com/WorkingRobot/OodleUE/releases/download/"
OODLE_WIN64_ZIP = f"{OODLE_DOWNLOAD_PREFIX}2026-06-04-1357/clang-cl-x64-release.zip"
WUWA_KEYS_URL = "https://yarik0chka.github.io/wuwa-keys/keys.json"
ALLOWED_PREFIXES = (
    "https://api.github.com/repos/SpectrumQT/",
    XXMI_DOWNLOAD_PREFIX,
    BLENDER_INDEX,
    OODLE_DOWNLOAD_PREFIX,
    WUWA_KEYS_URL,
)

Progress = Callable[[str], None]
Fraction = Callable[[float], None]


class DownloadError(RuntimeError):
    pass


def _open(url: str, timeout: int = 30):
    if not url.startswith(ALLOWED_PREFIXES):
        raise DownloadError(f"不在允許清單裡的位址：{url}")
    return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": USER_AGENT}), timeout=timeout)


def fetch_text(url: str) -> str:
    try:
        with _open(url) as response:
            return response.read().decode("utf-8", errors="replace")
    except DownloadError:
        raise
    except Exception as error:
        raise DownloadError(f"連不上 {url}：{error}") from error


def download(url: str, dest: Path, sha256: str = "", fraction: Optional[Fraction] = None, cancelled: Callable[[], bool] = lambda: False) -> Path:
    """下載到 dest（先寫暫存檔，核對雜湊通過才改名）。sha256 為空時不核對。"""
    dest = Path(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    temporary = dest.with_name(dest.name + ".part")
    digest = hashlib.sha256()
    try:
        with _open(url, timeout=60) as response, temporary.open("wb") as out:
            total = int(response.headers.get("Content-Length") or 0)
            done = 0
            while True:
                if cancelled():
                    raise DownloadError("已取消下載")
                block = response.read(1 << 20)
                if not block:
                    break
                out.write(block)
                digest.update(block)
                done += len(block)
                if fraction and total:
                    fraction(done / total)
        if sha256 and digest.hexdigest().lower() != sha256.lower():
            raise DownloadError(f"下載的檔案與官方公布的 SHA-256 不符，已捨棄：{dest.name}")
        temporary.replace(dest)
        return dest
    except DownloadError:
        temporary.unlink(missing_ok=True)
        raise
    except Exception as error:
        temporary.unlink(missing_ok=True)
        raise DownloadError(f"下載失敗：{error}") from error


def safe_extract(archive: Path, target: Path, fraction: Optional[Fraction] = None) -> None:
    """解壓 ZIP；任何會寫到 target 之外的項目都視為惡意，整包拒絕。"""
    target = Path(target).resolve()
    with zipfile.ZipFile(archive) as bundle:
        members = bundle.infolist()
        for member in members:
            resolved = (target / member.filename).resolve()
            if resolved != target and target not in resolved.parents:
                raise DownloadError(f"壓縮檔裡有不安全的路徑，已拒絕解壓：{member.filename}")
        target.mkdir(parents=True, exist_ok=True)
        for index, member in enumerate(members):
            bundle.extract(member, target)
            if fraction and index % 50 == 0:
                fraction(index / max(len(members), 1))


# ---- XXMI Launcher ------------------------------------------------------------------------------
def pick_xxmi_asset(release: dict) -> dict:
    """從 GitHub 的 release JSON 挑出可攜版 ZIP：{tag, name, url, size, sha256}。"""
    for asset in release.get("assets", []):
        name, url = str(asset.get("name", "")), str(asset.get("browser_download_url", ""))
        if "portable" in name.lower() and name.lower().endswith(".zip"):
            if not url.startswith(XXMI_DOWNLOAD_PREFIX):
                raise DownloadError(f"發布頁給的下載位址不是官方位置：{url}")
            digest = str(asset.get("digest") or "")
            return {"tag": release.get("tag_name", ""), "name": name, "url": url, "size": int(asset.get("size", 0)),
                    "sha256": digest.split(":", 1)[1] if digest.startswith("sha256:") else ""}
    raise DownloadError("在 XXMI Launcher 最新的發布裡找不到可攜版 ZIP。請到發布頁手動下載。")


def xxmi_latest() -> dict:
    return pick_xxmi_asset(json.loads(fetch_text(XXMI_API)))


def is_xxmi_root(root: Path) -> bool:
    return (Path(root) / "Resources" / "Bin" / "XXMI Launcher.exe").is_file()


def install_xxmi(target: Path, progress: Progress = print, fraction: Optional[Fraction] = None,
                 cancelled: Callable[[], bool] = lambda: False, asset: Optional[dict] = None) -> Path:
    """下載 XXMI Launcher 可攜版並解壓到 target，回傳 XXMI 的根目錄。target 已經有 XXMI 時不覆蓋。"""
    target = Path(target)
    if is_xxmi_root(target):
        return target
    if target.exists() and any(target.iterdir()):
        raise DownloadError(f"{target} 不是空的，也不是 XXMI Launcher 的資料夾。請換一個位置。")
    asset = asset or xxmi_latest()
    progress(f"下載 {asset['name']}（{asset['size'] / 1048576:.0f} MB）…")
    archive = download(asset["url"], target.parent / asset["name"], asset["sha256"], fraction, cancelled)
    try:
        progress("解壓縮…")
        safe_extract(archive, target, fraction)
    finally:
        archive.unlink(missing_ok=True)
    if not is_xxmi_root(target):                       # 有些版本的 ZIP 多包一層資料夾
        inner = [d for d in target.iterdir() if d.is_dir() and is_xxmi_root(d)]
        if len(inner) != 1:
            raise DownloadError("解壓後找不到 XXMI Launcher.exe，壓縮檔的結構可能改了。請到發布頁手動下載。")
        return inner[0]
    return target


# ---- Blender（只有匯入 FBX 需要）-----------------------------------------------------------------
def pick_blender(index_html: str) -> str:
    """從官方下載目錄的列表挑出最新的 4.2 LTS Windows ZIP 檔名。"""
    names = set(re.findall(r"blender-4\.2\.(\d+)-windows-x64\.zip", index_html))
    if not names:
        raise DownloadError("在 Blender 官方下載目錄找不到 4.2 LTS 的 Windows 版。請到官網手動下載。")
    return f"blender-4.2.{max(int(n) for n in names)}-windows-x64.zip"


def blender_latest() -> dict:
    name = pick_blender(fetch_text(BLENDER_INDEX))
    version = name.split("-")[1]
    sha256 = ""
    try:                                               # 官方在同一個目錄放了 blender-<版本>.sha256
        for line in fetch_text(f"{BLENDER_INDEX}blender-{version}.sha256").splitlines():
            parts = line.split()
            if len(parts) == 2 and parts[1].lstrip("*") == name:
                sha256 = parts[0]
    except DownloadError:
        pass
    return {"name": name, "version": version, "url": BLENDER_INDEX + name, "sha256": sha256}


def install_blender(tools_dir: Path, progress: Progress = print, fraction: Optional[Fraction] = None,
                    cancelled: Callable[[], bool] = lambda: False, asset: Optional[dict] = None) -> Path:
    """下載 Blender 可攜版到 tools_dir，回傳 blender.exe 的路徑。"""
    tools_dir = Path(tools_dir)
    existing = find_blender_in(tools_dir)
    if existing:
        return existing
    asset = asset or blender_latest()
    progress(f"下載 {asset['name']}（約 350 MB，需要幾分鐘）…")
    archive = download(asset["url"], tools_dir / asset["name"], asset["sha256"], fraction, cancelled)
    try:
        progress("解壓縮…")
        safe_extract(archive, tools_dir, fraction)
    finally:
        archive.unlink(missing_ok=True)
    found = find_blender_in(tools_dir)
    if not found:
        raise DownloadError("解壓後找不到 blender.exe。請到官網手動下載。")
    return found


def find_blender_in(folder: Path) -> Optional[Path]:
    folder = Path(folder)
    if not folder.is_dir():
        return None
    hits = sorted(folder.glob("blender*/blender.exe"), reverse=True)
    return hits[0] if hits else None


# ---- 遊戲位置（只用來顯示給使用者確認；XXMI Launcher 會自己偵測）-----------------------------------
GAME_EXE = Path("Client") / "Binaries" / "Win64" / "Client-Win64-Shipping.exe"


def steam_libraries(vdf_text: str) -> List[Path]:
    return [Path(m.replace("\\\\", "\\")) for m in re.findall(r'"path"\s+"([^"]+)"', vdf_text)]


def _safe_is_file(path: Path) -> bool:
    try:
        return path.is_file()
    except OSError:
        return False


def _safe_is_dir(path: Path) -> bool:
    try:
        return path.is_dir()
    except OSError:
        return False


def find_game(extra: Optional[List[Path]] = None, xxmi_hint: Optional[Path] = None) -> Optional[Path]:
    """回傳《鳴潮》的「Wuthering Waves Game」資料夾；找不到回傳 None。"""
    candidates: List[Path] = [Path(p) for p in (extra or []) if p]
    if xxmi_hint:
        probe = Path(xxmi_hint)
        for parent in [probe, *probe.parents]:
            cfg_file = parent / "XXMI Launcher Config.json"
            if _safe_is_file(cfg_file):
                try:
                    cfg = json.loads(cfg_file.read_text(encoding="utf-8", errors="replace"))
                    gf = cfg.get("Importers", {}).get("WWMI", {}).get("Importer", {}).get("game_folder", "")
                    if gf:
                        candidates.append(Path(gf))
                        candidates.append(Path(gf) / "Wuthering Waves Game")
                except Exception:
                    pass
                break
    program_files = [os.environ.get("ProgramFiles(x86)", ""), os.environ.get("ProgramFiles", "")]
    for base in program_files:
        vdf = Path(base) / "Steam" / "steamapps" / "libraryfolders.vdf" if base else None
        if vdf and _safe_is_file(vdf):
            try:
                for library in steam_libraries(vdf.read_text(encoding="utf-8", errors="replace")):
                    candidates.append(library / "steamapps" / "common" / "Wuthering Waves" / "Wuthering Waves Game")
            except OSError:
                pass
    drives = [Path(f"{letter}:\\") for letter in string.ascii_uppercase if _safe_is_dir(Path(f"{letter}:\\"))] if os.name == "nt" else []
    for drive in drives:
        candidates += [drive / "SteamLibrary" / "steamapps" / "common" / "Wuthering Waves" / "Wuthering Waves Game",
                       drive / "Wuthering Waves" / "Wuthering Waves Game",
                       drive / "Games" / "Wuthering Waves" / "Wuthering Waves Game",
                       drive / "Program Files" / "Wuthering Waves" / "Wuthering Waves Game",
                       drive / "Program Files" / "Epic Games" / "WutheringWavesj3oFh" / "Wuthering Waves Game"]
    for c in candidates:
        if _safe_is_file(c / GAME_EXE):
            return c
        if _safe_is_file(c / "Wuthering Waves Game" / GAME_EXE):
            return c / "Wuthering Waves Game"
    return None


def find_oodle_dll(extra_dirs: Optional[List[Path]] = None) -> Optional[Path]:
    """尋找本機可用的 Oodle 解壓 DLL（oodle-data-shared.dll 或 oo2core_*_win64.dll）。"""
    search_dirs: List[Path] = [Path(d) for d in (extra_dirs or []) if d]
    app_root = Path(sys.executable).resolve().parent if getattr(sys, "frozen", False) else Path(__file__).resolve().parent.parent
    search_dirs.extend([app_root / "userdata" / "bin", app_root / "tools"])
    appdata = os.environ.get("APPDATA", "")
    if appdata:
        search_dirs.append(Path(appdata) / "FModel")
    search_dirs.append(Path(r"C:\Tools\FModel\Output\.data"))
    for folder in search_dirs:
        if not folder.is_dir():
            continue
        direct = folder / "oodle-data-shared.dll"
        if direct.is_file():
            return direct
        hits = sorted(folder.glob("oo2core_*_win64.dll"), reverse=True)
        if hits:
            return hits[0]
    return None


def ensure_oodle_dll(target_dir: Path, extra_dirs: Optional[List[Path]] = None,
                     progress: Progress = print) -> Path:
    """回傳可用的 Oodle 解壓 DLL；本機若無則自動從 OodleUE 官方開源發布頁下載至 target_dir。"""
    target_dir = Path(target_dir)
    found = find_oodle_dll([target_dir, *(extra_dirs or [])])
    if found is not None:
        return found
    progress("首次直讀遊戲 Pak：正在下載 Oodle 解壓元件（oodle-data-shared.dll，約 0.5 MB）…")
    archive = download(OODLE_WIN64_ZIP, target_dir / "oodle-win64.zip")
    try:
        with zipfile.ZipFile(archive) as zf:
            member = next((m for m in zf.namelist() if m.endswith("oodle-data-shared.dll")), "")
            if not member:
                raise DownloadError("Oodle 壓縮包內找不到 oodle-data-shared.dll")
            dest = target_dir / "oodle-data-shared.dll"
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(zf.read(member))
            return dest
    finally:
        archive.unlink(missing_ok=True)


def refresh_wuwa_keys(dest_json: Path) -> dict:
    """從公開金鑰庫更新鳴潮 Pak 動態解密金鑰表並合併寫入 dest_json。"""
    dest_json = Path(dest_json)
    remote = json.loads(fetch_text(WUWA_KEYS_URL))
    merged = {}
    if dest_json.is_file():
        try:
            merged = json.loads(dest_json.read_text(encoding="utf-8"))
        except Exception:
            merged = {}
    main_key = remote.get("mainKey") or merged.get("mainKey") or ""
    by_guid = {}
    for src in (merged.get("dynamicKeys", []), remote.get("dynamicKeys", [])):
        for item in src:
            g = str(item.get("guid", "")).upper().replace("-", "")
            k = str(item.get("key", ""))
            if g and k:
                by_guid[g] = {"guid": g, "key": k}
    out = {"mainKey": main_key, "dynamicKeys": list(by_guid.values())}
    dest_json.parent.mkdir(parents=True, exist_ok=True)
    dest_json.write_text(json.dumps(out, indent=1), encoding="utf-8")
    return out


def free_space_mb(folder: Path) -> float:
    probe = Path(folder)
    while not probe.exists() and probe != probe.parent:
        probe = probe.parent
    return shutil.disk_usage(probe).free / 1048576

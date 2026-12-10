"""EAI 式即時緩衝區熱更新橋接器（EAILIVE2 檔案協定）。

當 WWMI 使用自訂編譯的 live-buffer 版 d3d11.dll（由 tools/build_wwmi_xxmi.py 編譯）時，
將新烘焙的動作或網格寫入 `<原檔名>.eai-live-buffer`（含 8-byte EAILIVE2 標頭與原檔 FILETIME），
d3d11.dll 會在 100ms 內自動呼叫 UpdateSubresource 更新顯示卡緩衝區，連 F10 都不用按！
若使用的是官方簽章版 XXMI d3d11.dll，站位與角色切換仍可透過遊戲內快捷鍵（0 秒）或 SpawnConfig.ini（0.01 秒 + F10）生效。
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes
import os
import struct
from pathlib import Path

LIVE_MAGIC = b"EAILIVE2"
LIVE_LIMIT_BYTES = 256 * 1024 * 1024


def live_path_of(source_buf: Path) -> Path:
    return Path(str(source_buf) + ".eai-live-buffer")


def is_live_file(path: Path) -> bool:
    path = Path(path)
    if not path.is_file():
        return False
    try:
        with path.open("rb") as f:
            return f.read(len(LIVE_MAGIC)) == LIVE_MAGIC
    except OSError:
        return False


def _win32_last_write_filetime(path: Path) -> bytes:
    """取得與 Win32 GetFileAttributesExW 完全一致的 8-byte FILETIME（100-ns ticks since 1601-01-01）。"""
    if os.name == "nt":
        class WIN32_FILE_ATTRIBUTE_DATA(ctypes.Structure):
            _fields_ = [
                ("dwFileAttributes", wintypes.DWORD),
                ("ftCreationTime", wintypes.FILETIME),
                ("ftLastAccessTime", wintypes.FILETIME),
                ("ftLastWriteTime", wintypes.FILETIME),
                ("nFileSizeHigh", wintypes.DWORD),
                ("nFileSizeLow", wintypes.DWORD),
            ]
        data = WIN32_FILE_ATTRIBUTE_DATA()
        ok = ctypes.windll.kernel32.GetFileAttributesExW(ctypes.c_wchar_p(str(path)), 0, ctypes.byref(data))
        if not ok:
            raise FileNotFoundError(f"無法讀取原始緩衝區時間戳：{path}")
        return struct.pack("<II", data.ftLastWriteTime.dwLowDateTime, data.ftLastWriteTime.dwHighDateTime)
    # 非 Windows 測試環境退回換算
    ns_1970 = path.stat().st_mtime_ns
    ticks = (ns_1970 // 100) + 116444736000000000
    return struct.pack("<Q", ticks)


def publish_live_buffer(source_buf: Path, payload: bytes) -> Path:
    """產生並以原子替換發布 `<source_buf>.eai-live-buffer`，大小須與原始 .buf 相同。"""
    source_buf = Path(source_buf)
    if not source_buf.is_file():
        raise FileNotFoundError(f"原始緩衝區不存在：{source_buf}")
    expected_len = source_buf.stat().st_size
    if len(payload) != expected_len:
        raise ValueError(f"即時緩衝區大小（{len(payload)}）必須與已載入的原始緩衝區（{expected_len}）一致")
    if len(payload) > LIVE_LIMIT_BYTES:
        raise ValueError("即時緩衝區超過安全上限 256 MB")
    target = live_path_of(source_buf)
    if target.exists() and not is_live_file(target):
        raise FileExistsError(f"目標即時緩衝區檔名已被非 EAILIVE2 檔案佔用：{target}")
    ft_bytes = _win32_last_write_filetime(source_buf)
    temp = Path(f"{target}.{os.getpid()}.tmp")
    temp.write_bytes(LIVE_MAGIC + ft_bytes + payload)
    os.replace(temp, target)
    return target


def clean_live_buffers(mod_dir: Path) -> int:
    """完整重新部署模組時清除舊的 .eai-live-buffer 覆寫檔。"""
    mod_dir = Path(mod_dir)
    if not mod_dir.is_dir():
        return 0
    removed = 0
    for p in mod_dir.rglob("*.eai-live-buffer"):
        if is_live_file(p):
            p.unlink(missing_ok=True)
            removed += 1
    return removed

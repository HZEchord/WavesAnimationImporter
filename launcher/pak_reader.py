"""《鳴潮》遊戲本體 .pak 角色模型直讀器（免 FModel、免手動匯出）。

安全邊界：
- 僅以唯讀模式（read-only）開啟本機已安裝之 `Wuthering Waves Game/Client/Content/{Paks,HD}/*.pak`。
- 絕不修改任何遊戲檔案、絕不接觸執行中遊戲記憶體或任何 DLL 注入。
- 解密使用 Windows 內建 `bcrypt.dll`（AES-256-ECB），解壓使用獨立 Oodle Data DLL，
  `BC7Prep` 貼圖串流採用純 NumPy 向量化位元還原直出原生 DX10 `BC7_UNORM(_SRGB)` `.dds`。
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes
from io import BytesIO
import json
import os
from pathlib import Path
import re
import struct
import sys
from typing import Callable, Dict, List, Optional, Protocol, Tuple
import zlib

import numpy as np
from PIL import Image

import body_anim
import deps
import fmodel_char

PAK_MAGIC = 0x5A6F12E1
UASSET_TAG = 0x9E2A83C1
MASK64 = np.uint64(0xFFFFFFFFFFFFFFFF)
BC7PREP_MODE_SIZES = (16, 16, 16, 16, 16, 16, 16, 16, 16, 4)
BC7PREP_SPLIT_POINTS = (8, 8, 12, 12, 6, 8, 8, 12, 0, 0)

ROLE_PREFIX = "Client/Content/Aki/Character/Role/"


class AssetStore(Protocol):
    def list_files(self) -> List[str]: ...
    def has_file(self, vfs_path: str) -> bool: ...
    def read_file(self, vfs_path: str) -> bytes: ...


# ==============================================================================
# 1. Windows 內建 bcrypt.dll AES-256-ECB 解密與 Oodle 載入
# ==============================================================================
class WinAesEcb:
    """零外部套件依賴的 AES-256-ECB 解密器（呼叫 Windows 內建 bcrypt.dll）。"""

    def __init__(self) -> None:
        self._b = ctypes.windll.bcrypt
        self._alg = wintypes.HANDLE()
        st = self._b.BCryptOpenAlgorithmProvider(ctypes.byref(self._alg), ctypes.c_wchar_p("AES"), None, 0)
        if st != 0:
            raise RuntimeError(f"BCryptOpenAlgorithmProvider 失敗：{st:#x}")
        mode = "ChainingModeECB\x00".encode("utf-16le")
        st = self._b.BCryptSetProperty(self._alg, ctypes.c_wchar_p("ChainingMode"), mode, len(mode), 0)
        if st != 0:
            raise RuntimeError(f"BCryptSetProperty 失敗：{st:#x}")
        self._keys: Dict[bytes, wintypes.HANDLE] = {}

    def decrypt(self, key32: bytes, data: bytes) -> bytes:
        if not data:
            return b""
        hkey = self._keys.get(key32)
        if hkey is None:
            hkey = wintypes.HANDLE()
            kbuf = ctypes.create_string_buffer(key32, len(key32))
            st = self._b.BCryptGenerateSymmetricKey(self._alg, ctypes.byref(hkey), None, 0, kbuf, len(key32), 0)
            if st != 0:
                raise RuntimeError(f"BCryptGenerateSymmetricKey 失敗：{st:#x}")
            self._keys[key32] = hkey
        n = len(data)
        aligned = n & ~15
        if aligned == 0:
            return data
        in_buf = ctypes.create_string_buffer(data[:aligned], aligned)
        out_buf = ctypes.create_string_buffer(aligned)
        res_len = wintypes.ULONG()
        st = self._b.BCryptDecrypt(hkey, in_buf, aligned, None, None, 0, out_buf, aligned, ctypes.byref(res_len), 0)
        if st != 0:
            raise RuntimeError(f"BCryptDecrypt 失敗：{st:#x}")
        return out_buf.raw[:res_len.value] + (data[aligned:] if aligned < n else b"")

    def close(self) -> None:
        for h in self._keys.values():
            if h:
                self._b.BCryptDestroyKey(h)
        self._keys.clear()
        if self._alg:
            self._b.BCryptCloseAlgorithmProvider(self._alg, 0)
            self._alg = wintypes.HANDLE()

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            pass


def _parse_hex_key(raw: str) -> bytes:
    s = str(raw).strip()
    if s.startswith(("0x", "0X")):
        s = s[2:]
    return bytes.fromhex(s) if len(s) == 64 else b""


def load_wuwa_aes_keys(skeleton_dir: Path, extra_json: Optional[Path] = None) -> Tuple[bytes, Dict[str, bytes]]:
    """合併內建 skeletons/wuwa_keys.json、使用者快取與（若有安裝）FModel 設定中的金鑰。"""
    main_key = b""
    dyn: Dict[str, bytes] = {}
    sources: List[Path] = [Path(skeleton_dir) / "wuwa_keys.json"]
    if extra_json:
        sources.append(Path(extra_json))

    for src in sources:
        if not src.is_file():
            continue
        try:
            obj = json.loads(src.read_text(encoding="utf-8"))
            mk = _parse_hex_key(obj.get("mainKey", ""))
            if mk:
                main_key = mk
            for item in obj.get("dynamicKeys", []):
                g = str(item.get("guid", "")).upper().replace("-", "")
                k = _parse_hex_key(item.get("key", ""))
                if len(g) == 32 and k:
                    dyn[g] = k
        except Exception:
            pass

    appdata = os.environ.get("APPDATA", "")
    fmodel_cfg = Path(appdata) / "FModel" / "AppSettings.json" if appdata else None
    if fmodel_cfg and fmodel_cfg.is_file():
        try:
            cfg = json.loads(fmodel_cfg.read_text(encoding="utf-8"))
            for entry in cfg.get("PerDirectory", {}).values():
                aes = entry.get("AesKeys", {})
                mk = _parse_hex_key(aes.get("mainKey", ""))
                if mk and not main_key:
                    main_key = mk
                for item in aes.get("dynamicKeys", []):
                    g = str(item.get("guid", "")).upper().replace("-", "")
                    k = _parse_hex_key(item.get("key", ""))
                    if len(g) == 32 and k:
                        dyn[g] = k
        except Exception:
            pass

    return main_key, dyn


def _load_oodle_handle(dll_path: Path) -> ctypes.WinDLL:
    lib = ctypes.WinDLL(str(dll_path))
    lib.OodleLZ_Decompress.argtypes = [
        ctypes.c_void_p, ctypes.c_ssize_t, ctypes.c_void_p, ctypes.c_ssize_t,
        ctypes.c_int, ctypes.c_int, ctypes.c_int,
        ctypes.c_void_p, ctypes.c_ssize_t, ctypes.c_void_p, ctypes.c_void_p,
        ctypes.c_void_p, ctypes.c_ssize_t, ctypes.c_int,
    ]
    lib.OodleLZ_Decompress.restype = ctypes.c_ssize_t
    return lib


# ==============================================================================
# 2. Kuro UE 4.26 Pak v12 索引與區塊解壓器
# ==============================================================================
def _read_fstring_buf(buf: bytes, pos: int) -> Tuple[str, int]:
    (length,) = struct.unpack_from("<i", buf, pos)
    pos += 4
    if length == 0:
        return "", pos
    if length < 0:
        n = -length
        s = buf[pos:pos + n * 2].decode("utf-16le", errors="replace").rstrip("\x00")
        return s, pos + n * 2
    s = buf[pos:pos + length].decode("utf-8", errors="replace").rstrip("\x00")
    return s, pos + length


def decode_kuro_v12_entry(buf: bytes, pos: int) -> dict:
    """解碼鳴潮 Kuro UE 4.26 Pak v12 壓縮項目描述（5-byte 標頭 + 部分區塊加密旗標）。"""
    (value,) = struct.unpack_from("<I", buf, pos)
    pos += 4
    extra_flag = buf[pos]
    pos += 1

    comp_block_count = value & 0xFFFF
    size_32 = (value >> 16) & 0x3F
    encrypted = bool(value & (1 << 22))
    comp_method_idx = (value >> 23) & 0x3F
    is_size_32 = bool(value & (1 << 29))
    is_uncomp_32 = bool(value & (1 << 30))
    is_offset_32 = bool(value & (1 << 31))

    if is_uncomp_32:
        (uncomp_size,) = struct.unpack_from("<I", buf, pos)
        pos += 4
    else:
        (uncomp_size,) = struct.unpack_from("<q", buf, pos)
        pos += 8

    if is_offset_32:
        (offset,) = struct.unpack_from("<I", buf, pos)
        pos += 4
    else:
        (offset,) = struct.unpack_from("<q", buf, pos)
        pos += 8

    if comp_method_idx != 0:
        if is_size_32:
            (comp_size,) = struct.unpack_from("<I", buf, pos)
            pos += 4
        else:
            (comp_size,) = struct.unpack_from("<q", buf, pos)
            pos += 8
    else:
        comp_size = uncomp_size

    header_size = 53 + (4 + comp_block_count * 16 if comp_method_idx != 0 else 0)
    blocks: List[Tuple[int, int]] = []
    if comp_block_count > 0:
        if uncomp_size < 65536 and size_32 != 0x3F:
            comp_block_size = uncomp_size if comp_block_count == 1 else (size_32 << 11)
        elif size_32 == 0x3F:
            (comp_block_size,) = struct.unpack_from("<I", buf, pos)
            pos += 4
        else:
            comp_block_size = size_32 << 11

        if comp_block_count == 1 and not encrypted:
            blocks.append((header_size, header_size + comp_size))
        else:
            cur = header_size
            for _ in range(comp_block_count):
                (bsize,) = struct.unpack_from("<I", buf, pos)
                pos += 4
                aligned = (bsize + 15) & ~15 if encrypted else bsize
                blocks.append((cur, cur + bsize))
                cur += aligned
    else:
        comp_block_size = 0

    return {
        "offset": offset,
        "comp_size": comp_size,
        "uncomp_size": uncomp_size,
        "comp_method_idx": comp_method_idx,
        "encrypted": encrypted,
        "comp_block_size": comp_block_size,
        "header_size": header_size,
        "extra_flag": extra_flag,
        "blocks": blocks,
    }


def _pak_priority_key(pak_path: Path) -> Tuple[int, str]:
    """確保熱更新與 _P 補丁 Pak 覆蓋基礎 Pak。"""
    s = str(pak_path).replace("\\", "/").lower()
    is_saved_patch = 1 if "/saved/" in s else 0
    is_p = 1 if pak_path.stem.lower().endswith("_p") else 0
    return (is_saved_patch * 2 + is_p, pak_path.name.lower())


class KuroPakStore:
    """唯讀掛載《鳴潮》目錄下之角色相關 .pak 虛擬檔案系統。"""

    def __init__(
        self,
        game_dir: Path,
        skeleton_dir: Path,
        tools_dir: Optional[Path] = None,
        user_keys_json: Optional[Path] = None,
        include_hd: bool = False,
        path_filter: str = ROLE_PREFIX,
        progress: Callable[[str], None] = lambda _: None,
    ) -> None:
        self.game_dir = Path(game_dir)
        self.skeleton_dir = Path(skeleton_dir)
        self.tools_dir = Path(tools_dir) if tools_dir else (self.skeleton_dir.parent / "userdata" / "bin")
        self.user_keys_json = user_keys_json
        self.path_filter = path_filter.lower()
        self._aes = WinAesEcb()
        self._oodle: Optional[ctypes.WinDLL] = None
        self._main_key, self._dyn_keys = load_wuwa_aes_keys(self.skeleton_dir, self.user_keys_json)
        # lower_vfs_path -> (canonical_vfs_path, pak_path, key_bytes, comps, encoded_entries, enc_offset)
        self._index: Dict[str, Tuple[str, Path, Optional[bytes], List[str], bytes, int]] = {}
        self._mounted_paks: set[Path] = set()
        self._refreshed_keys_once = False
        self.mount_paks(include_hd=include_hd, progress=progress)

    def _collect_pak_files(self, include_hd: bool) -> List[Path]:
        roots = [self.game_dir / "Client" / "Content" / "Paks"]
        if include_hd:
            roots.append(self.game_dir / "Client" / "Content" / "HD")
        saved_dir = self.game_dir / "Client" / "Saved"
        if saved_dir.is_dir():
            roots.append(saved_dir)

        paks: List[Path] = []
        for r in roots:
            if not r.is_dir():
                continue
            for p in r.rglob("*.pak"):
                low = str(p).lower()
                if "krsdk" in low or "video" in low:
                    continue
                if not include_hd and "-hd-" in p.name.lower():
                    continue
                paks.append(p)
        return sorted(set(paks), key=_pak_priority_key)

    def mount_paks(self, include_hd: bool = True, progress: Callable[[str], None] = lambda _: None) -> None:
        paks = [p for p in self._collect_pak_files(include_hd) if p not in self._mounted_paks]
        if not paks:
            return
        progress(f"掃描鳴潮遊戲封包索引（共 {len(paks)} 個 .pak）…")
        magic_bytes = struct.pack("<I", PAK_MAGIC)
        for pak_path in paks:
            self._mount_single_pak(pak_path, magic_bytes)
            self._mounted_paks.add(pak_path)

    def _mount_single_pak(self, pak_path: Path, magic_bytes: bytes) -> None:
        with pak_path.open("rb") as f:
            f.seek(0, 2)
            fsize = f.tell()
            if fsize < 256:
                return
            tail_len = min(fsize, 512)
            f.seek(fsize - tail_len)
            tail = f.read(tail_len)
            idx = tail.rfind(magic_bytes)
            if idx < 17:
                return
            guid_hex = "".join(f"{x:08X}" for x in struct.unpack_from("<4I", tail, idx - 17))
            enc_index = tail[idx - 1]
            ver, index_off, index_size = struct.unpack_from("<Iqq", tail, idx + 4)
            comp_pos = idx + 4 + 4 + 8 + 8 + 20 + (1 if ver == 9 else 0)
            comps = [
                tail[comp_pos + ci * 32: comp_pos + (ci + 1) * 32].split(b"\x00", 1)[0].decode("ascii", "ignore")
                for ci in range(5)
            ]
            comps = [c for c in comps if c]

            key = self._main_key if guid_hex == "0" * 32 else self._dyn_keys.get(guid_hex)
            if enc_index and not key and not self._refreshed_keys_once:
                self._refreshed_keys_once = True
                target_json = self.user_keys_json or (self.tools_dir.parent / "wuwa_keys.json")
                try:
                    deps.refresh_wuwa_keys(target_json)
                    self._main_key, self._dyn_keys = load_wuwa_aes_keys(self.skeleton_dir, target_json)
                    key = self._main_key if guid_hex == "0" * 32 else self._dyn_keys.get(guid_hex)
                except Exception:
                    pass
            if enc_index and not key:
                return

            f.seek(index_off)
            raw_idx = self._aes.decrypt(key, f.read(index_size)) if enc_index else f.read(index_size)
            mount, p = _read_fstring_buf(raw_idx, 0)
            _num_ent, _seed = struct.unpack_from("<iQ", raw_idx, p)
            p += 12
            has_ph = struct.unpack_from("<i", raw_idx, p)[0]
            p += 4 + (36 if has_ph else 0)
            has_fd = struct.unpack_from("<i", raw_idx, p)[0]
            p += 4
            if not has_fd:
                return
            fd_off, fd_size = struct.unpack_from("<qq", raw_idx, p)
            p += 36
            (enc_sz,) = struct.unpack_from("<i", raw_idx, p)
            p += 4
            encoded_entries = raw_idx[p:p + enc_sz]

            f.seek(fd_off)
            fd_raw = self._aes.decrypt(key, f.read(fd_size)) if enc_index else f.read(fd_size)
            (dcount,) = struct.unpack_from("<i", fd_raw, 0)
            dp = 4
            mclean = mount.replace("\\", "/").lstrip("./")
            for _ in range(dcount):
                dname, dp = _read_fstring_buf(fd_raw, dp)
                (fc,) = struct.unpack_from("<i", fd_raw, dp)
                dp += 4
                fdir = f"{mclean.rstrip('/')}/{dname.replace('\\', '/').lstrip('/')}".strip("/")
                if self.path_filter and not fdir.lower().startswith(self.path_filter.rstrip("/")):
                    for _ in range(fc):
                        (sl,) = struct.unpack_from("<i", fd_raw, dp)
                        dp += 4 + (sl if sl >= 0 else (-sl) * 2) + 4
                    continue
                for _ in range(fc):
                    fn, dp = _read_fstring_buf(fd_raw, dp)
                    (eoff,) = struct.unpack_from("<i", fd_raw, dp)
                    dp += 4
                    full_vfs = f"{fdir}/{fn}" if fdir else fn
                    self._index[full_vfs.lower()] = (full_vfs, pak_path, key, comps, encoded_entries, eoff)

    def _ensure_oodle(self, progress: Callable[[str], None] = print) -> ctypes.WinDLL:
        if self._oodle is None:
            dll_path = deps.ensure_oodle_dll(self.tools_dir, extra_dirs=[self.game_dir], progress=progress)
            self._oodle = _load_oodle_handle(dll_path)
        return self._oodle

    def list_files(self) -> List[str]:
        return [v[0] for v in self._index.values()]

    def has_file(self, vfs_path: str) -> bool:
        return vfs_path.replace("\\", "/").lstrip("/").lower() in self._index

    def read_file(self, vfs_path: str, byte_offset: int = 0, byte_length: int = -1,
                  progress: Callable[[str], None] = lambda _: None) -> bytes:
        """讀取（並可選擇只解壓特定位元組區間的 .ubulk Mip）虛擬路徑檔案。"""
        norm = vfs_path.replace("\\", "/").lstrip("/").lower()
        rec = self._index.get(norm)
        if rec is None:
            raise FileNotFoundError(f"Pak 內找不到檔案：{vfs_path}")
        _, pak_path, key, comps, enc_buf, eoff = rec
        ent = decode_kuro_v12_entry(enc_buf, eoff)
        cm_idx = ent["comp_method_idx"]
        if cm_idx > len(comps) and len(comps) == 1:
            cm_idx = 1
        uncomp_sz = ent["uncomp_size"]
        req_start = max(0, int(byte_offset))
        req_end = uncomp_sz if byte_length < 0 else min(uncomp_sz, req_start + int(byte_length))
        if req_start >= req_end:
            return b""

        encrypted = ent["encrypted"]
        with pak_path.open("rb") as f:
            if cm_idx == 0:
                if not encrypted:
                    f.seek(ent["offset"] + ent["header_size"] + req_start)
                    return f.read(req_end - req_start)
                blk_start = (req_start // 16) * 16
                blk_end = ((req_end + 15) // 16) * 16
                f.seek(ent["offset"] + ent["header_size"] + blk_start)
                dec = self._aes.decrypt(key, f.read(blk_end - blk_start))
                return dec[req_start - blk_start: req_end - blk_start]

            cm_name = (comps[cm_idx - 1] if 1 <= cm_idx <= len(comps) else "zlib").lower()
            oodle = self._ensure_oodle(progress) if "oodle" in cm_name else None
            cblock_sz = ent["comp_block_size"] or uncomp_sz
            out = bytearray()
            cur_uncomp = 0
            cur_disk_aligned = 0
            lim = ent.get("extra_flag", 0) * 1024
            for bi, (bs, be) in enumerate(ent["blocks"]):
                b_uncomp_len = min(cblock_sz, uncomp_sz - cur_uncomp)
                next_uncomp = cur_uncomp + b_uncomp_len
                b_len = be - bs
                read_len = (b_len + 15) & ~15 if encrypted else b_len
                if next_uncomp <= req_start:
                    cur_uncomp = next_uncomp
                    cur_disk_aligned += read_len
                    continue
                if cur_uncomp >= req_end:
                    break
                f.seek(ent["offset"] + bs)
                chunk = f.read(read_len)
                if encrypted:
                    if lim > 0:
                        dec_len = max(0, min(lim - cur_disk_aligned, len(chunk))) & ~15
                        chunk = ((self._aes.decrypt(key, chunk[:dec_len]) if dec_len > 0 else b"") + chunk[dec_len:])[:b_len]
                    else:
                        chunk = self._aes.decrypt(key, chunk)[:b_len]
                cur_disk_aligned += read_len
                if "zlib" in cm_name:
                    dec = zlib.decompress(chunk)
                elif oodle is not None:
                    out_buf = ctypes.create_string_buffer(b_uncomp_len)
                    in_buf = ctypes.create_string_buffer(chunk, len(chunk))
                    got = oodle.OodleLZ_Decompress(
                        in_buf, len(chunk), out_buf, b_uncomp_len,
                        0, 0, 0, None, 0, None, None, None, 0, 3,
                    )
                    if got != b_uncomp_len:
                        raise RuntimeError(f"Oodle 解壓失敗（{pak_path.name}）：預期 {b_uncomp_len}，實得 {got}")
                    dec = out_buf.raw
                else:
                    raise RuntimeError(f"不支援的 Pak 壓縮格式：{cm_name}")

                s0 = max(0, req_start - cur_uncomp)
                s1 = min(b_uncomp_len, req_end - cur_uncomp)
                out.extend(dec[s0:s1])
                cur_uncomp = next_uncomp
            return bytes(out)

    def close(self) -> None:
        self._aes.close()
        if self._oodle is not None:
            handle = getattr(self._oodle, "_handle", None)
            self._oodle = None
            if handle and sys.platform == "win32":
                k32 = ctypes.WinDLL("kernel32", use_last_error=True)
                k32.FreeLibrary.argtypes = [ctypes.c_void_p]
                k32.FreeLibrary.restype = ctypes.c_int
                k32.FreeLibrary(ctypes.c_void_p(handle))


class DirectoryAssetStore:
    """從本機已解開的資料夾讀取 .uasset/.uexp/.ubulk（供離線測試或自訂解包目錄使用）。"""

    def __init__(self, root: Path, vfs_prefix: str = "") -> None:
        self.root = Path(root)
        self.vfs_prefix = vfs_prefix.strip("/")
        self._map: Dict[str, Tuple[str, Path]] = {}
        for p in sorted(self.root.rglob("*")):
            if p.is_file():
                rel = p.relative_to(self.root).as_posix()
                vfs = f"{self.vfs_prefix}/{rel}".strip("/") if self.vfs_prefix else rel
                self._map[vfs.lower()] = (vfs, p)

    def list_files(self) -> List[str]:
        return [v[0] for v in self._map.values()]

    def has_file(self, vfs_path: str) -> bool:
        return vfs_path.replace("\\", "/").lstrip("/").lower() in self._map

    def read_file(self, vfs_path: str, byte_offset: int = 0, byte_length: int = -1,
                  progress: Callable[[str], None] = lambda _: None) -> bytes:
        norm = vfs_path.replace("\\", "/").lstrip("/").lower()
        if norm not in self._map:
            raise FileNotFoundError(vfs_path)
        with self._map[norm][1].open("rb") as f:
            if byte_offset > 0:
                f.seek(byte_offset)
            return f.read() if byte_length < 0 else f.read(byte_length)


# ==============================================================================
# 3. 向量化純 NumPy BC7Prep 解碼器（零外部閉源 Texture DLL）
# ==============================================================================
def _read_strided_u64(buf: bytes, offset: int, stride: int, count: int, nbytes: int = 8) -> np.ndarray:
    if count == 0:
        return np.empty(0, dtype=np.uint64)
    span = (count - 1) * stride + nbytes
    raw = np.frombuffer(buf, dtype=np.uint8, count=span, offset=offset)
    idx = np.arange(count, dtype=np.int64)[:, None] * stride + np.arange(nbytes, dtype=np.int64)[None, :]
    chunk = np.ascontiguousarray(raw[idx])
    if nbytes == 8:
        return chunk.view("<u8").ravel().astype(np.uint64)
    if nbytes == 4:
        return chunk.view("<u4").ravel().astype(np.uint64)
    if nbytes == 2:
        return chunk.view("<u2").ravel().astype(np.uint64)
    raise ValueError(f"不支援的整數寬度：{nbytes}")


def _bit_extract(x: np.ndarray, shift: int, width: int) -> np.ndarray:
    if width == 0:
        return np.zeros_like(x)
    return (x >> np.uint64(shift)) & np.uint64((1 << width) - 1)


def _packed_add(a: np.ndarray, b: np.ndarray, hi_mask: int, non_hi_mask: Optional[int] = None) -> np.ndarray:
    hm = np.uint64(hi_mask)
    nhm = np.uint64((~hi_mask) & 0xFFFFFFFFFFFFFFFF) if non_hi_mask is None else np.uint64(non_hi_mask)
    return ((a & nhm) + (b & nhm)) ^ ((a ^ b) & hm)


def _decorr_rgb_packed(r: np.ndarray, g: np.ndarray, b: np.ndarray, hi_mask: int,
                       non_hi_mask: Optional[int] = None) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
    return _packed_add(r, g, hi_mask, non_hi_mask), r, _packed_add(r, b, hi_mask, non_hi_mask)


def _compact_32_to_7_2x(x: np.ndarray) -> np.ndarray:
    return (x & np.uint64(0x7F)) | ((x >> np.uint64(25)) & np.uint64(0x3F80))


def _compact_24_to_7_3x(x: np.ndarray) -> np.ndarray:
    return (x & np.uint64(0x7F)) | ((x >> np.uint64(17)) & np.uint64(0x3F80)) | ((x >> np.uint64(34)) & np.uint64(0x1FC000))


def _compact_24_to_7_2x(x: np.ndarray) -> np.ndarray:
    return (x & np.uint64(0x7F)) | ((x >> np.uint64(17)) & np.uint64(0x3F80))


def _compact_16_to_1_4x(x: np.ndarray) -> np.ndarray:
    return (((x & np.uint64(0x0001000100010001)) * np.uint64(0x0001000200040008)) >> np.uint64(48)) & np.uint64(0xFFFFFFFF)


def _compact_16_to_1_2x(x: np.ndarray) -> np.ndarray:
    return (x & np.uint64(1)) | ((x >> np.uint64(15)) & np.uint64(2))


def _compact_16_to_5_4x(x: np.ndarray) -> np.ndarray:
    x = x & np.uint64(0x001F001F001F001F)
    x = (x | (x >> np.uint64(11))) & np.uint64(0x000003FF000003FF)
    return (x | (x >> np.uint64(22))) & np.uint64(0xFFFFF)


def _compact_16_to_5_2x(x: np.ndarray) -> np.ndarray:
    return (x & np.uint64(0x1F)) | ((x >> np.uint64(11)) & np.uint64(0x3E0))


def _compact_16_to_6_4x(x: np.ndarray) -> np.ndarray:
    x = (x | (x >> np.uint64(10))) & np.uint64(0x00000FFF00000FFF)
    return (x | (x >> np.uint64(20))) & np.uint64(0xFFFFFF)


def _compact_8_to_7_8x(x: np.ndarray) -> np.ndarray:
    x = ((x & np.uint64(0x7F007F007F007F00)) >> np.uint64(1)) | (x & np.uint64(0x007F007F007F007F))
    x = ((x & np.uint64(0xFFFFC000FFFFC000)) >> np.uint64(2)) | (x & np.uint64(0x00003FFF00003FFF))
    return ((x & np.uint64(0xFFFFFFFFF0000000)) >> np.uint64(4)) | (x & np.uint64(0x0FFFFFFF))


def _compact_8_to_7_6x(x: np.ndarray) -> np.ndarray:
    x = ((x & np.uint64(0x00007F007F007F00)) >> np.uint64(1)) | (x & np.uint64(0x0000007F007F007F))
    return (x & np.uint64(0xFFFF)) | ((x >> np.uint64(2)) & np.uint64(0xFFFC000)) | ((x >> np.uint64(4)) & np.uint64(0x000003FFF0000000))


def _compact_8_to_1_8x(x: np.ndarray) -> np.ndarray:
    return (((x & np.uint64(0x0101010101010101)) * np.uint64(0x0102040810204080)) >> np.uint64(56)) & np.uint64(0xFFFFFFFF)


def _expand_4_to_5_12x(x: np.ndarray) -> np.ndarray:
    x = ((x & np.uint64(0x0000FFFF00000000)) << np.uint64(8)) | ((x & np.uint64(0x00000000FFFF0000)) << np.uint64(4)) | (x & np.uint64(0xFFFF))
    x = ((x & np.uint64(0xFFFF00FFF00FFF00)) << np.uint64(2)) | (x & np.uint64(0x0000FF000FF000FF))
    return x + (x & np.uint64(0x03C0F03C0F03C0F0))


def _expand_4_to_5_4x(x: np.ndarray) -> np.ndarray:
    x = ((x & np.uint64(0xFF00)) << np.uint64(2)) | (x & np.uint64(0xFF))
    return x + (x & np.uint64(0x3C0F0))


def _expand_2_to_6_4x(x: np.ndarray) -> np.ndarray:
    x = ((x << np.uint64(8)) | x) & np.uint64(0xF00F)
    return ((x << np.uint64(4)) | x) & np.uint64(0xC30C3)


def _expand_1_to_5_12x(x: np.ndarray) -> np.ndarray:
    x = ((x & np.uint64(0xFFF)) * np.uint64(0x0000000100010001)) & np.uint64(0x00000F0000F0000F)
    return (x * np.uint64(0x1111)) & np.uint64(0x0084210842108421)


def _expand_1_to_5_4x(x: np.ndarray) -> np.ndarray:
    return ((x & np.uint64(0xF)) * np.uint64(0x1111)) & np.uint64(0x8421)


def bc7prep_decode(modes: List[int], oodle_flags: int, payload: bytes) -> bytes:
    """將 OodleTexture BC7Prep (0x07bc) 位元重排串流無損還原為標準 16-byte BC7 GPU 區塊。"""
    num_blocks = sum(modes)
    if num_blocks == 0:
        return b""
    mode_offsets = [0] * 11
    for i in range(10):
        mode_offsets[i + 1] = mode_offsets[i] + modes[i] * BC7PREP_MODE_SIZES[i]
    nibble_off = mode_offsets[10]
    req_sz = nibble_off + (num_blocks + 1) // 2
    if len(payload) < req_sz:
        raise ValueError(f"BC7Prep 資料長度不足：{len(payload)} < {req_sz}")

    nib_bytes = np.frombuffer(payload, dtype=np.uint8, count=(num_blocks + 1) // 2, offset=nibble_off)
    block_modes = np.empty(num_blocks, dtype=np.uint8)
    block_modes[0::2] = nib_bytes & 0x0F
    if num_blocks > 1:
        block_modes[1::2] = (nib_bytes[:num_blocks // 2] >> 4) & 0x0F

    out_blocks = np.zeros((num_blocks, 2), dtype="<u8")
    sw_cs = bool(oodle_flags & 0x10000)

    for m in range(10):
        cnt = modes[m]
        if cnt == 0:
            continue
        targets = np.flatnonzero(block_modes == m)
        if len(targets) != cnt:
            raise ValueError(f"BC7Prep Mode {m} 區塊數不符：標頭 {cnt} != 索引 {len(targets)}")

        sp = BC7PREP_SPLIT_POINTS[m]
        ms = BC7PREP_MODE_SIZES[m]
        off0 = mode_offsets[m]
        if oodle_flags & (1 << m):
            s0, s1, off1 = sp, ms - sp, off0 + sp * cnt
        else:
            s0, s1, off1 = ms, ms, off0 + sp

        if m == 0:
            a = _read_strided_u64(payload, off0, s0, cnt, 8)
            b = _read_strided_u64(payload, off1, s1, cnt, 8)
            r = _bit_extract(a, 0, 24)
            g = _bit_extract(a, 24, 24)
            bl = _bit_extract(a, 48, 16) | (_bit_extract(b, 0, 8) << np.uint64(16))
            part = _bit_extract(b, 8, 4)
            if sw_cs:
                r, g, bl = _decorr_rgb_packed(r, g, bl, 0x888888)
            lo = np.uint64(1) | (part << np.uint64(1)) | (r << np.uint64(5)) | (g << np.uint64(29)) | (bl << np.uint64(53))
            hi = (bl >> np.uint64(11)) | (b & np.uint64(0xFFFFFFFFFFFFE000))
        elif m == 1:
            a = _read_strided_u64(payload, off0, s0, cnt, 8)
            b = _read_strided_u64(payload, off1, s1, cnt, 8)
            r = _compact_16_to_6_4x(a & np.uint64(0x003F003F003F003F))
            g = _compact_16_to_6_4x((a >> np.uint64(5)) & np.uint64(0x003E003E003E003E))
            bl = _compact_16_to_6_4x((a >> np.uint64(10)) & np.uint64(0x003E003E003E003E))
            ex = _expand_2_to_6_4x(b & np.uint64(0xFF))
            g = g | (ex & np.uint64(0x41041))
            bl = bl | ((ex >> np.uint64(1)) & np.uint64(0x41041))
            if sw_cs:
                r, g, bl = _decorr_rgb_packed(r, g, bl, 0x820820)
            lo = np.uint64(2) | ((b >> np.uint64(6)) & np.uint64(0xFC)) | (r << np.uint64(8)) | (g << np.uint64(32)) | (bl << np.uint64(56))
            hi = (bl >> np.uint64(8)) | (b & np.uint64(0xFFFFFFFFFFFF0000))
        elif m == 2:
            a0 = _read_strided_u64(payload, off0, s0, cnt, 8)
            a1 = _read_strided_u64(payload, off0 + 8, s0, cnt, 4)
            b = _read_strided_u64(payload, off1, s1, cnt, 4)
            r = _compact_16_to_5_4x(a0 >> np.uint64(1)) | (_compact_16_to_5_2x(a1 >> np.uint64(1)) << np.uint64(20))
            g = _compact_16_to_5_4x(a0 >> np.uint64(6)) | (_compact_16_to_5_2x(a1 >> np.uint64(6)) << np.uint64(20))
            bl = _compact_16_to_5_4x(a0 >> np.uint64(11)) | (_compact_16_to_5_2x(a1 >> np.uint64(11)) << np.uint64(20))
            part = _compact_16_to_1_4x(a0) | (_compact_16_to_1_2x(a1) << np.uint64(4))
            if sw_cs:
                r, g, bl = _decorr_rgb_packed(r, g, bl, 0x21084210)
            lo = np.uint64(4) | (part << np.uint64(3)) | (r << np.uint64(9)) | (g << np.uint64(39))
            hi = (g >> np.uint64(25)) | (bl << np.uint64(5)) | ((b & np.uint64(0xFFFFFFF8)) << np.uint64(32))
        elif m == 3:
            a0 = _read_strided_u64(payload, off0, s0, cnt, 8)
            a1 = _read_strided_u64(payload, off0 + 8, s0, cnt, 4)
            b = _read_strided_u64(payload, off1, s1, cnt, 4)
            r = _compact_24_to_7_3x(a0) | ((a1 & np.uint64(0x7F00)) << np.uint64(13))
            g = _compact_24_to_7_3x(a0 >> np.uint64(8)) | ((a1 & np.uint64(0x7F0000)) << np.uint64(5))
            bl = _compact_24_to_7_2x(a0 >> np.uint64(16)) | (_compact_24_to_7_2x(a1) << np.uint64(14))
            pbits = _compact_8_to_1_8x(a0 >> np.uint64(7))
            if sw_cs:
                r, g, bl = _decorr_rgb_packed(r, g, bl, 0x8102040)
            lo = np.uint64(8) | ((pbits & np.uint64(0x3F)) << np.uint64(4)) | (r << np.uint64(10)) | (g << np.uint64(38))
            hi = (g >> np.uint64(26)) | (bl << np.uint64(2)) | ((pbits & np.uint64(0xC0)) << np.uint64(24)) | (b << np.uint64(32))
        elif m == 4:
            a = _read_strided_u64(payload, off0, s0, cnt, 4) | (_read_strided_u64(payload, off0 + 4, s0, cnt, 2) << np.uint64(32))
            b4 = _read_strided_u64(payload, off1, s1, cnt, 2)
            hi = _read_strided_u64(payload, off1 + 2, s1, cnt, 8)
            c5 = _bit_extract(a, 2, 40)
            if sw_cs:
                t = (c5 & np.uint64(0x3FF)) * np.uint64(0x100401)
                u = ((c5 >> np.uint64(10)) & np.uint64(0x3FF)) | (c5 & np.uint64(0x000000FFFFF00000))
                c5 = _packed_add(t, u, 0x0000008421084210)
            rot = _bit_extract(b4, 0, 2)
            sh = (((np.uint64(0) - rot) & np.uint64(3)) * np.uint64(10)) & np.uint64(63)
            swp = (c5 ^ (c5 << sh)) & np.uint64(0x000000FFC0000000)
            c5 = c5 ^ swp ^ (swp >> sh)
            c5 = c5 + (c5 & np.uint64(0x000000FFC0000000))
            c5 = c5 + (c5 & np.uint64(0x000001F000000000))
            c5 = c5 | ((((a & np.uint64(3)) * np.uint64(33)) & np.uint64(65)) << np.uint64(30))
            lo = (
                np.uint64(16)
                | (rot << np.uint64(5))
                | (_bit_extract(a, 42, 1) << np.uint64(7))
                | (c5 << np.uint64(8))
                | (_bit_extract(b4, 2, 14) << np.uint64(50))
            )
        elif m == 5:
            a = _read_strided_u64(payload, off0, s0, cnt, 8)
            b = _read_strided_u64(payload, off1, s1, cnt, 8)
            if sw_cs:
                r = a & np.uint64(0x000000FE000000FE)
                g = (a >> np.uint64(8)) & np.uint64(0x000000FE000000FE)
                bl = (a >> np.uint64(16)) & np.uint64(0x000000FE000000FE)
                r, g, bl = _decorr_rgb_packed(r, g, bl, 0x0000008000000080, 0x0000007E0000007E)
                a = r | (g << np.uint64(8)) | (bl << np.uint64(16)) | (a & np.uint64(0xFF010101FF010101))
                rot = b & np.uint64(3)
                sh = (((np.uint64(0) - rot) & np.uint64(3)) << np.uint64(3)) & np.uint64(63)
                swp = (a ^ (a << sh)) & np.uint64(0xFF000000FF000000)
                a = a ^ swp ^ (swp >> sh)
                lo = (
                    np.uint64(32)
                    | (rot << np.uint64(6))
                    | (_compact_32_to_7_2x(a >> np.uint64(1)) << np.uint64(8))
                    | (_compact_32_to_7_2x(a >> np.uint64(9)) << np.uint64(22))
                    | (_compact_32_to_7_2x(a >> np.uint64(17)) << np.uint64(36))
                    | (((a >> np.uint64(24)) & np.uint64(0xFF)) << np.uint64(50))
                    | (((a >> np.uint64(56)) & np.uint64(0x3F)) << np.uint64(58))
                )
            else:
                rot = b & np.uint64(3)
                sh = (((np.uint64(0) - rot) & np.uint64(3)) << np.uint64(4)) & np.uint64(63)
                swp = (a ^ (a << sh)) & np.uint64(0xFFFF000000000000)
                a = a ^ swp ^ (swp >> sh)
                lo = (
                    np.uint64(32)
                    | (rot << np.uint64(6))
                    | (_compact_8_to_7_6x(a >> np.uint64(1)) << np.uint64(8))
                    | (((a >> np.uint64(48)) & np.uint64(0xFF)) << np.uint64(50))
                    | (((a >> np.uint64(56)) & np.uint64(0x3F)) << np.uint64(58))
                )
            hi = ((a >> np.uint64(62)) & np.uint64(3)) | (b & np.uint64(0xFFFFFFFFFFFFFFFC))
        elif m == 6:
            a = _read_strided_u64(payload, off0, s0, cnt, 8)
            hi = _read_strided_u64(payload, off1, s1, cnt, 8)
            if sw_cs:
                r = _compact_32_to_7_2x(a)
                g = _compact_32_to_7_2x(a >> np.uint64(8))
                bl = _compact_32_to_7_2x(a >> np.uint64(16))
                al = _compact_32_to_7_2x(a >> np.uint64(24))
                r, g, bl = _decorr_rgb_packed(r, g, bl, 0x2040)
                lo = np.uint64(64) | (r << np.uint64(7)) | (g << np.uint64(21)) | (bl << np.uint64(35)) | (al << np.uint64(49))
            else:
                lo = np.uint64(64) | (_compact_8_to_7_8x(a) << np.uint64(7))
            lo = lo | (a & np.uint64(0x8000000000000000))
        elif m == 7:
            a = _read_strided_u64(payload, off0, s0, cnt, 8)
            b = _read_strided_u64(payload, off0 + 8, s0, cnt, 4) | (_read_strided_u64(payload, off1, s1, cnt, 4) << np.uint64(32))
            if sw_cs:
                r = _compact_16_to_5_4x(a >> np.uint64(1))
                g = _compact_16_to_5_4x(a >> np.uint64(6))
                bl = _compact_16_to_5_4x(a >> np.uint64(11))
                pbits = _compact_16_to_1_4x(a)
                al = _bit_extract(b, 8, 20)
                r, g, bl = _decorr_rgb_packed(r, g, bl, 0x84210)
                lo = np.uint64(128) | (_bit_extract(b, 28, 6) << np.uint64(8)) | (r << np.uint64(14)) | (g << np.uint64(34)) | (bl << np.uint64(54))
                hi = (bl >> np.uint64(10)) | (al << np.uint64(10)) | (pbits << np.uint64(30))
            else:
                pbits = _bit_extract(b, 8, 4)
                c12 = (_expand_4_to_5_12x(a) << np.uint64(1)) | _expand_1_to_5_12x(b >> np.uint64(12))
                c4 = (_expand_4_to_5_4x(a >> np.uint64(48)) << np.uint64(1)) | _expand_1_to_5_4x(b >> np.uint64(24))
                lo = np.uint64(128) | (_bit_extract(b, 28, 6) << np.uint64(8)) | (c12 << np.uint64(14))
                hi = (c12 >> np.uint64(50)) | (c4 << np.uint64(10)) | (pbits << np.uint64(30))
            hi = hi | (b & np.uint64(0xFFFFFFFC00000000))
        elif m == 8:
            out_blocks[targets] = np.frombuffer(payload, dtype="<u8", count=cnt * 2, offset=off0).reshape(cnt, 2)
            continue
        else:  # m == 9 (單色快速區塊 -> BC7 Mode 5)
            rgba = np.frombuffer(payload, dtype=np.uint8, count=cnt * 4, offset=off0).reshape(cnt, 4)
            r = rgba[:, 0].astype(np.uint64)
            g = rgba[:, 1].astype(np.uint64)
            bl = rgba[:, 2].astype(np.uint64)
            al = rgba[:, 3].astype(np.uint64)
            if sw_cs:
                r, g, bl = (r + g) & np.uint64(0xFF), r, (r + bl) & np.uint64(0xFF)
            c6 = (r << np.uint64(8)) | (g << np.uint64(22)) | (bl << np.uint64(36))
            c7 = c6 << np.uint64(6)
            c6 = (((c6 >> np.uint64(1)) & np.uint64(0x000007F01FC07F00)) - (c6 & np.uint64(0xFFFFF80FE03F80FF))) & MASK64
            c6 = (c6 + c7 + (c7 & np.uint64(0x0000040010004000))) & MASK64
            lo = c6 | (al << np.uint64(50)) | np.uint64(32)
            hi = np.full(cnt, np.uint64(0x00000000AAAAAAAC), dtype=np.uint64)

        out_blocks[targets, 0] = lo
        out_blocks[targets, 1] = hi

    return out_blocks.tobytes()


# ==============================================================================
# 4. UE 4.26 UAsset / UExp 解析器（USkeletalMesh、UMaterialInstanceConstant、UTexture2D）
# ==============================================================================
class _Reader:
    def __init__(self, data: bytes, pos: int = 0) -> None:
        self.data = data
        self.pos = pos

    def tell(self) -> int:
        return self.pos

    def seek(self, pos: int) -> None:
        self.pos = pos

    def skip(self, n: int) -> None:
        self.pos += n

    def read(self, n: int) -> bytes:
        out = self.data[self.pos:self.pos + n]
        self.pos += n
        return out

    def u8(self) -> int:
        v = self.data[self.pos]
        self.pos += 1
        return v

    def u16(self) -> int:
        (v,) = struct.unpack_from("<H", self.data, self.pos)
        self.pos += 2
        return v

    def i32(self) -> int:
        (v,) = struct.unpack_from("<i", self.data, self.pos)
        self.pos += 4
        return v

    def u32(self) -> int:
        (v,) = struct.unpack_from("<I", self.data, self.pos)
        self.pos += 4
        return v

    def i64(self) -> int:
        (v,) = struct.unpack_from("<q", self.data, self.pos)
        self.pos += 8
        return v

    def f32(self) -> float:
        (v,) = struct.unpack_from("<f", self.data, self.pos)
        self.pos += 4
        return v

    def fstring(self) -> str:
        s, self.pos = _read_fstring_buf(self.data, self.pos)
        return s


def parse_uasset_package(uasset_bytes: bytes, uexp_bytes: bytes) -> Tuple[List[str], List[dict], List[dict], bytes]:
    r = _Reader(uasset_bytes)
    tag = r.u32()
    if tag != UASSET_TAG:
        raise ValueError(f"無效的 UAsset 標頭：{tag:#x}")
    legacy_ver = r.i32()
    if legacy_ver != -4:
        r.i32()
    file_ver_ue4 = r.i32()
    _file_ver_lic = r.i32()
    if legacy_ver <= -2:
        r.skip(r.i32() * 20)
    _total_hdr = r.i32()
    _folder = r.fstring()
    pkg_flags = r.u32()
    name_count, name_offset = r.i32(), r.i32()
    if file_ver_ue4 >= 516 and not (pkg_flags & 0x80000000):
        r.fstring()
    _g_cnt, _g_off = r.i32(), r.i32()
    export_count, export_offset = r.i32(), r.i32()
    import_count, import_offset = r.i32(), r.i32()
    depends_offset = r.i32()

    r.seek(name_offset)
    names: List[str] = []
    for _ in range(name_count):
        s = r.fstring()
        r.skip(4)
        names.append(s)

    def fname(rd: _Reader) -> str:
        idx, num = rd.i32(), rd.i32()
        base = names[idx] if 0 <= idx < len(names) else f"?{idx}"
        return f"{base}_{num - 1}" if num > 0 else base

    r.seek(import_offset)
    imports: List[dict] = []
    for _ in range(import_count):
        cls_pkg = fname(r)
        cls_name = fname(r)
        outer = r.i32()
        obj_name = fname(r)
        imports.append({"class_pkg": cls_pkg, "class": cls_name, "outer": outer, "name": obj_name, "package": ""})

    # 還原外部資產完整套件路徑（如 /Game/Aki/Character/Role/.../T_xxx_D -> Client/Content/Aki/...）
    for imp in imports:
        cur = imp["outer"]
        seen = set()
        while cur < 0 and -cur - 1 < len(imports) and cur not in seen:
            seen.add(cur)
            parent = imports[-cur - 1]
            if parent["class"] == "Package" and parent["name"].startswith("/Game/"):
                imp["package"] = "Client/Content/" + parent["name"][len("/Game/"):]
                break
            cur = parent["outer"]

    entry_sz = (depends_offset - export_offset) // max(export_count, 1)
    exports: List[dict] = []
    for i in range(export_count):
        r.seek(export_offset + i * entry_sz)
        cls_idx = r.i32()
        r.skip(12)  # super, template, outer
        obj_name = fname(r)
        r.skip(4)   # flags
        serial_size = r.i64()
        serial_offset = r.i64()
        cls_name = imports[-cls_idx - 1]["name"] if cls_idx < 0 and -cls_idx - 1 < len(imports) else "Object"
        exports.append({
            "class_idx": cls_idx,
            "class": cls_name,
            "name": obj_name,
            "serial_size": serial_size,
            "serial_offset": serial_offset,
        })

    return names, imports, exports, uasset_bytes + uexp_bytes


def _read_tagged_properties(r: _Reader, names: List[str], imports: List[dict], exports: List[dict]) -> dict:
    def fname() -> str:
        idx, num = r.i32(), r.i32()
        base = names[idx] if 0 <= idx < len(names) else f"?{idx}"
        return f"{base}_{num - 1}" if num > 0 else base

    def resolve_obj(pkg_idx: int) -> dict:
        if pkg_idx < 0 and -pkg_idx - 1 < len(imports):
            im = imports[-pkg_idx - 1]
            return {"name": im["name"], "package": im["package"]}
        if pkg_idx > 0 and pkg_idx - 1 < len(exports):
            ex = exports[pkg_idx - 1]
            return {"name": ex["name"], "package": ""}
        return {"name": "", "package": ""}

    props: dict = {}
    while True:
        pname = fname()
        if pname == "None":
            break
        ptype = fname()
        size = r.i32()
        _aidx = r.i32()
        inner_type = ""
        struct_name = ""
        bool_val = False
        if ptype == "StructProperty":
            struct_name = fname()
            r.skip(17)
        elif ptype == "BoolProperty":
            bool_val = bool(r.u8())
            r.skip(1)
        elif ptype in ("ByteProperty", "EnumProperty"):
            fname()
            r.skip(1)
        elif ptype in ("ArrayProperty", "SetProperty"):
            inner_type = fname()
            r.skip(1)
        elif ptype == "MapProperty":
            fname()
            fname()
            r.skip(1)
        else:
            r.skip(1)

        pstart = r.tell()
        if ptype == "BoolProperty":
            props[pname] = bool_val
        elif ptype == "IntProperty" and size == 4:
            props[pname] = r.i32()
        elif ptype == "FloatProperty" and size == 4:
            props[pname] = r.f32()
        elif ptype in ("ObjectProperty", "SoftObjectProperty") and size == 4:
            props[pname] = resolve_obj(r.i32())
        elif ptype in ("NameProperty", "EnumProperty") and size == 8:
            props[pname] = fname()
        elif ptype == "ByteProperty":
            props[pname] = r.u8() if size == 1 else fname()
        elif ptype == "StructProperty" and (pname == "BasePropertyOverrides" or struct_name == "MaterialParameterInfo"):
            props[pname] = _read_tagged_properties(r, names, imports, exports)
        elif ptype == "ArrayProperty" and inner_type == "StructProperty" and pname in ("TextureParameterValues", "Materials"):
            cnt = r.i32()
            fname()
            fname()
            r.skip(8)
            fname()
            r.skip(17)
            props[pname] = [_read_tagged_properties(r, names, imports, exports) for _ in range(cnt)]
        r.seek(pstart + size)
    return props


def parse_material_instance(uasset_bytes: bytes, uexp_bytes: bytes) -> Tuple[int, Dict[str, dict]]:
    """解析 MI_*.uasset/.uexp，回傳 (blend_mode, {參數名: {'name': 貼圖名, 'package': VFS套件路徑}})。"""
    names, imports, exports, full = parse_uasset_package(uasset_bytes, uexp_bytes)
    mi_exp = next((e for e in exports if "MaterialInstance" in e["class"]), exports[0])
    r = _Reader(full, mi_exp["serial_offset"])
    props = _read_tagged_properties(r, names, imports, exports)
    bpo = props.get("BasePropertyOverrides", {})
    bm_str = str(bpo.get("BlendMode", props.get("BlendMode", ""))).upper()
    blend_mode = 1 if ("TRANSLUCENT" in bm_str or "MASKED" in bm_str or "ALPHA" in bm_str) else 0

    tex_map: Dict[str, dict] = {}
    for tp in props.get("TextureParameterValues", []):
        pinfo = tp.get("ParameterInfo", {})
        pval = tp.get("ParameterValue", {})
        pname = pinfo.get("Name", "") if isinstance(pinfo, dict) else ""
        if pname and isinstance(pval, dict) and pval.get("name"):
            tex_map[pname] = pval
    return blend_mode, tex_map


def _ue4_quat_to_mat3(qx: float, qy: float, qz: float, qw: float) -> np.ndarray:
    x2, y2, z2 = qx + qx, qy + qy, qz + qz
    xx, xy, xz = qx * x2, qx * y2, qx * z2
    yy, yz, zz = qy * y2, qy * z2, qz * z2
    wx, wy, wz = qw * x2, qw * y2, qw * z2
    return np.array([
        [1.0 - (yy + zz), xy - wz, xz + wy],
        [xy + wz, 1.0 - (xx + zz), yz - wx],
        [xz - wy, yz + wx, 1.0 - (xx + yy)],
    ], dtype=np.float64)


def parse_skeletal_mesh(uasset_bytes: bytes, uexp_bytes: bytes) -> dict:
    """直接從 UE 4.26 USkeletalMesh (.uasset+.uexp) 解出完整骨架與 LOD0 靜態網格資料。"""
    names, imports, exports, full = parse_uasset_package(uasset_bytes, uexp_bytes)

    def fname(rd: _Reader) -> str:
        idx, num = rd.i32(), rd.i32()
        base = names[idx] if 0 <= idx < len(names) else f"?{idx}"
        return f"{base}_{num - 1}" if num > 0 else base

    sk_exp = next((e for e in exports if e["class"] == "SkeletalMesh"), None)
    if sk_exp is None:
        raise ValueError("此 UAsset 不含 SkeletalMesh 骨架模型")
    r = _Reader(full, sk_exp["serial_offset"])
    _read_tagged_properties(r, names, imports, exports)
    if r.i32() == 1:
        r.skip(16)
    r.skip(2 + 28)  # FStripDataFlags + Bounds

    mat_cnt = r.i32()
    materials: List[dict] = []
    for _ in range(mat_cnt):
        m_obj = r.i32()
        im = imports[-m_obj - 1] if m_obj < 0 and -m_obj - 1 < len(imports) else {"name": f"Mat_{m_obj}", "package": ""}
        slot_name = fname(r)
        if r.i32():
            fname(r)
        r.skip(24)
        materials.append({"name": im["name"], "package": im["package"], "slot": slot_name})

    bone_cnt = r.i32()
    bone_infos = [(fname(r), r.i32()) for _ in range(bone_cnt)]
    pose_cnt = r.i32()
    poses = [([r.f32() for _ in range(4)], [r.f32() for _ in range(3)], [r.f32() for _ in range(3)]) for _ in range(pose_cnt)]
    r.skip(r.i32() * 12)  # FinalNameToIndexMap
    r.skip(r.i32() * 40)  # RetargetBasePose
    r.skip(12)            # bHasVertexColors/bCooked/LODCount header

    # 計算鳴潮元件空間 Z-up 公分綁定矩陣（已驗證與 FModel glTF 對照誤差 < 0.00001 cm）
    world_mats: List[np.ndarray] = []
    bones: List[dict] = []
    for i in range(bone_cnt):
        bname, bparent = bone_infos[i]
        (qx, qy, qz, qw), (tx, ty, tz), (sx, sy, sz) = poses[i]
        loc = np.eye(4, dtype=np.float64)
        loc[:3, :3] = _ue4_quat_to_mat3(qx, qy, qz, qw) @ np.diag([sx, sy, sz])
        loc[:3, 3] = [tx, ty, tz]
        wmat = loc if bparent < 0 else (world_mats[bparent] @ loc)
        world_mats.append(wmat)
        bones.append({
            "index": i,
            "name": bname,
            "parent": bparent,
            "bind_matrix_cm": [[round(float(v), 6) for v in row] for row in wmat[:3, :]],
        })

    # LODRenderData[0]
    r.skip(10)  # FStripDataFlags(2) + bIsLODCookedOut(4) + bInlined(4)
    r.skip(r.i32() * 2)  # ActiveBoneIndices
    sec_cnt = r.i32()
    sections: List[dict] = []
    for _ in range(sec_cnt):
        _, sf1 = r.u8(), r.u8()
        mat_idx = r.u16()
        base_idx = r.u32()
        num_tris = r.u32()
        r.skip(13)  # bRecomputeTangent(4) + RecomputeChannel(1) + bCastShadow(4) + bVisibleInRayTracing(4)
        base_v = r.u32()
        cloth_cnt = r.i32()
        if cloth_cnt > 0:
            r.skip(cloth_cnt * 48)
        bone_map = [r.u16() for _ in range(r.i32())]
        num_verts = r.u32()
        max_inf = r.u32()
        r.skip(22)  # CorrespondClothAssetIndex(2) + FClothingSectionData(20)
        if not (sf1 & 1):
            r.skip(r.i32() * 4)
            r.skip(r.i32() * 8)
        b_disabled = r.i32()
        sections.append({
            "mat_idx": mat_idx,
            "base_index": base_idx,
            "index_count": num_tris * 3,
            "base_vertex": base_v,
            "num_vertices": num_verts,
            "max_influences": max_inf,
            "bone_map": bone_map,
            "disabled": bool(b_disabled),
        })

    r.skip(r.i32() * 2 + 4)  # RequiredBones + BuffersSize

    # 1. IndexBuffer
    r.skip(3)  # StripFlags(2) + DataTypeSize(1)
    ib_esz, ib_cnt = r.i32(), r.i32()
    ib_raw = r.read(ib_esz * ib_cnt)
    indices = np.frombuffer(ib_raw, dtype="<u2" if ib_esz == 2 else "<u4").astype(np.uint32)

    # 2. PositionVertexBuffer
    _p_stride, _p_nv, pos_esz, pos_cnt = r.u32(), r.u32(), r.i32(), r.i32()
    positions = np.frombuffer(r.read(pos_esz * pos_cnt), dtype="<f4").reshape(-1, 3)
    total_verts = len(positions)

    # 3. StaticMeshVertexBuffer (Tangents + UVs)
    r.skip(2)
    num_uvs, sm_nv, full_prec_uv, _hi_tan = r.u32(), r.u32(), r.i32(), r.i32()
    tan_esz, tan_cnt = r.i32(), r.i32()
    tangents = np.frombuffer(r.read(tan_esz * tan_cnt), dtype=np.int8).reshape(sm_nv, 8)
    uv_esz, uv_cnt = r.i32(), r.i32()
    uv_raw = r.read(uv_esz * uv_cnt)
    if full_prec_uv:
        uv_src = np.frombuffer(uv_raw, dtype="<f4").reshape(sm_nv, num_uvs, 2).astype("<f2")
    else:
        uv_src = np.frombuffer(uv_raw, dtype="<f2").reshape(sm_nv, num_uvs, 2)
    uv4 = np.empty((sm_nv, 4, 2), dtype="<f2")
    for uvi in range(4):
        uv4[:, uvi, :] = uv_src[:, uvi, :] if uvi < num_uvs else uv_src[:, 0, :]
    texcoords = uv4.reshape(sm_nv, 8)

    # 4. SkinWeightVertexBuffer (+ LookupVertexBuffer)
    r.skip(2)
    _b_extra, max_inf, _num_sw_bones, sw_nv, b_16bit = r.i32(), r.u32(), r.u32(), r.u32(), r.i32()
    sw_esz, sw_cnt = r.i32(), r.i32()
    sw_bytes = r.read(sw_esz * sw_cnt)
    r.skip(2)
    lookup_nv = r.u32()
    l_esz, l_cnt = r.i32(), r.i32()
    lookup_bytes = r.read(l_esz * l_cnt) if l_cnt > 0 else b""

    idx_width = 2 if b_16bit else 1
    if lookup_nv > 0 and len(lookup_bytes) >= sw_nv * 4:
        lookup = np.frombuffer(lookup_bytes, dtype="<u4", count=sw_nv)
        raw_j = np.zeros((sw_nv, 8), dtype=np.int32)
        raw_w = np.zeros((sw_nv, 8), dtype=np.uint8)
        sw_u8 = np.frombuffer(sw_bytes, dtype=np.uint8)
        for vi in range(sw_nv):
            off = int(lookup[vi] >> 8)
            ninf = min(int(lookup[vi] & 0xFF), 8)
            if ninf <= 0:
                raw_w[vi, 0] = 255
                continue
            jb = sw_u8[off:off + ninf * idx_width]
            raw_j[vi, :ninf] = jb.view("<u2") if b_16bit else jb
            raw_w[vi, :ninf] = sw_u8[off + ninf * idx_width: off + ninf * (idx_width + 1)]
    else:
        v_stride = int(max_inf) * (idx_width + 1)
        sw_mat = np.frombuffer(sw_bytes, dtype=np.uint8).reshape(sw_nv, v_stride)
        j_part = sw_mat[:, :int(max_inf) * idx_width]
        raw_j = (np.ascontiguousarray(j_part).view("<u2") if b_16bit else j_part).astype(np.int32)
        raw_w = sw_mat[:, int(max_inf) * idx_width:]

    # 5. ColorVertexBuffer（若該網格無頂點色則填 255）
    colors = np.full((total_verts, 4), 255, dtype=np.uint8)
    if r.tell() + 10 <= sk_exp["serial_offset"] + sk_exp["serial_size"]:
        r.skip(2)
        c_stride, c_nv = r.u32(), r.u32()
        if c_stride == 4 and c_nv == total_verts:
            c_esz, c_cnt = r.i32(), r.i32()
            if c_esz * c_cnt == total_verts * 4:
                # 遊戲 GPU InputSlot 3 為 DXGI_FORMAT_B8G8R8A8_UNORM，UE4 FColorVertexBuffer 原始位元組即為 BGRA！
                colors = np.frombuffer(r.read(c_esz * c_cnt), dtype=np.uint8).reshape(total_verts, 4).copy()

    return {
        "bones": bones,
        "materials": materials,
        "sections": sections,
        "indices": indices,
        "positions": positions,
        "tangents": tangents,
        "texcoords": texcoords,
        "colors": colors,
        "raw_joints": raw_j,
        "raw_weights": raw_w,
    }


def export_texture_to_dds(
    store: AssetStore,
    vfs_no_ext: str,
    dds_path: Path,
    srgb: bool,
    force_opaque: bool = False,
    max_size: int = fmodel_char.MAX_TEXTURE_SIZE,
    progress: Callable[[str], None] = lambda _: None,
) -> bool:
    """從 store 讀取 T_*.uasset/.uexp（及必要的單一 .ubulk Mip 區段），直接輸出 DX10 .dds。"""
    if not store.has_file(f"{vfs_no_ext}.uasset") or not store.has_file(f"{vfs_no_ext}.uexp"):
        return False
    ua = store.read_file(f"{vfs_no_ext}.uasset", progress=progress)
    ue = store.read_file(f"{vfs_no_ext}.uexp", progress=progress)
    bulk_base = len(ua) + len(ue) - 4
    names, imports, exports, full = parse_uasset_package(ua, ue)

    # 情況 A：Kuro OodleTextureStorageProviderFactory（BC7Prep / BC7 串流貼圖）
    ood_exp = next((e for e in exports if e["class"] == "OodleTextureStorageProviderFactory"), None)
    if ood_exp is not None:
        r = _Reader(full, ood_exp["serial_offset"])
        _read_tagged_properties(r, names, imports, exports)
        if r.i32() == 1:
            r.skip(16)
        pf_idx, _ = r.i32(), r.i32()
        pf_name = names[pf_idx] if 0 <= pf_idx < len(names) else ""
        if pf_name == "None":
            return False
        _skip_rel = r.i64()
        mip_cnt = r.i32()
        mips = []
        for _ in range(mip_cnt):
            sx, sy, _sz = r.i32(), r.i32(), r.i32()
            is_prep = bool(r.i32())
            ver, ood_flags, modes = (r.u32(), r.u32(), [r.i32() for _ in range(10)]) if is_prep else (0, 0, [])
            bflags = r.u32()
            elem_cnt = r.i64() if (bflags & 0x2000) else r.i32()
            _disk_sz = r.i64() if (bflags & 0x2000) else r.i32()
            off_in_file = r.i64()
            inline_bytes = b"" if (bflags & 0x0100) else r.read(elem_cnt)
            mips.append((sx, sy, is_prep, ver, ood_flags, modes, bflags, elem_cnt, off_in_file, inline_bytes))

        chosen = next((m for m in mips if max(m[0], m[1]) <= max_size and m[0] >= 4 and m[1] >= 4), mips[-1])
        sx, sy, is_prep, _ver, ood_flags, modes, bflags, elem_cnt, off_in_file, inline_bytes = chosen
        if bflags & 0x0100:
            ubulk_vfs = f"{vfs_no_ext}.ubulk"
            if not store.has_file(ubulk_vfs):
                return False
            ub_off = int(off_in_file + bulk_base)
            mdata = store.read_file(ubulk_vfs, byte_offset=ub_off, byte_length=int(elem_cnt), progress=progress)
        else:
            mdata = inline_bytes

        raw_blocks = bc7prep_decode(modes, ood_flags, mdata) if is_prep else mdata
        if "BC7" in pf_name:
            if force_opaque:
                tmp_hdr = struct.pack(
                    "<4sIIIIIII44sII4sIIIIIII12sIIIII",
                    b"DDS ", 124, 0x81007, sy, sx, len(raw_blocks), 0, 1, b"\x00" * 44,
                    32, 0x4, b"DX10", 0, 0, 0, 0, 0, 0x1000, 0, b"\x00" * 12,
                    fmodel_char.DXGI_BC7_UNORM, 3, 0, 1, 0,
                )
                rgba = np.array(Image.open(BytesIO(tmp_hdr + raw_blocks)).convert("RGBA"), dtype=np.uint8)
                rgba[:, :, 3] = 255
                fmodel_char.write_dds_bc3(dds_path, rgba, srgb=srgb)
            else:
                dxgi = fmodel_char.DXGI_BC7_UNORM_SRGB if srgb else fmodel_char.DXGI_BC7_UNORM
                fmodel_char.write_dds_block(dds_path, sx, sy, dxgi, raw_blocks)
            return True

    # 情況 B：內嵌 FTexturePlatformData（如 T_*_Skin 的 PF_B8G8R8A8、小型遮罩或標準 BC 貼圖）
    tex_exp = next((e for e in exports if e["class"] == "Texture2D"), None)
    if tex_exp is None:
        return False
    r = _Reader(full, tex_exp["serial_offset"])
    _read_tagged_properties(r, names, imports, exports)
    if r.i32() == 1:
        r.skip(16)
    r.skip(4)  # 兩個 FStripDataFlags
    b_cooked = r.i32()
    kuro_inline_flag = r.i32()
    if not b_cooked or not kuro_inline_flag:
        return False
    pf_idx, _ = r.i32(), r.i32()
    pf_name = names[pf_idx] if 0 <= pf_idx < len(names) else ""
    if pf_name == "None":
        return False
    _skip_off = r.i64()
    _sx0, _sy0, _packed = r.i32(), r.i32(), r.u32()
    pixel_fmt = r.fstring()
    _first_mip, mip_cnt = r.i32(), r.i32()
    in_mips = []
    for _ in range(mip_cnt):
        _m_cooked = r.i32()
        bflags = r.u32()
        elem_cnt = r.i64() if (bflags & 0x2000) else r.i32()
        _disk_sz = r.i64() if (bflags & 0x2000) else r.i32()
        off_in_file = r.i64()
        mbytes = b"" if (bflags & 0x0100) else r.read(elem_cnt)
        mx, my, _mz = r.i32(), r.i32(), r.i32()
        in_mips.append((mx, my, bflags, elem_cnt, off_in_file, mbytes))
    if not in_mips:
        return False
    chosen_in = next((m for m in in_mips if max(m[0], m[1]) <= max_size), in_mips[-1])
    mx, my, bflags, elem_cnt, off_in_file, mbytes = chosen_in
    if bflags & 0x0100:
        ubulk_vfs = f"{vfs_no_ext}.ubulk"
        if not store.has_file(ubulk_vfs):
            return False
        mbytes = store.read_file(ubulk_vfs, byte_offset=int(off_in_file + bulk_base), byte_length=int(elem_cnt), progress=progress)

    if pixel_fmt == "PF_B8G8R8A8":
        bgra = np.frombuffer(mbytes, dtype=np.uint8).reshape(my, mx, 4)
        rgba = bgra[:, :, [2, 1, 0, 3]].copy()
        if force_opaque:
            rgba[:, :, 3] = 255
        fmodel_char.write_dds_rgba8(dds_path, rgba, srgb=srgb)
        return True
    if pixel_fmt == "PF_G8":
        g = np.frombuffer(mbytes, dtype=np.uint8).reshape(my, mx, 1)
        rgba = np.concatenate([g, g, g, np.full_like(g, 255)], axis=2)
        fmodel_char.write_dds_rgba8(dds_path, rgba, srgb=srgb)
        return True
    bc_map = {
        "PF_BC7": (fmodel_char.DXGI_BC7_UNORM_SRGB if srgb else fmodel_char.DXGI_BC7_UNORM),
        "PF_DXT5": (fmodel_char.DXGI_BC3_UNORM_SRGB if srgb else fmodel_char.DXGI_BC3_UNORM),
        "PF_DXT1": (fmodel_char.DXGI_BC1_UNORM_SRGB if srgb else fmodel_char.DXGI_BC1_UNORM),
        "PF_BC5": fmodel_char.DXGI_BC5_UNORM,
    }
    if pixel_fmt in bc_map:
        fmodel_char.write_dds_block(dds_path, mx, my, bc_map[pixel_fmt], mbytes)
        return True
    return False


# ==============================================================================
# 5. 角色探索與一鍵免 FModel 直讀匯入
# ==============================================================================
def discover_pak_characters(
    game_dir: Path,
    skeleton_dir: Path,
    existing_chars: Optional[List[dict]] = None,
    tools_dir: Optional[Path] = None,
) -> List[dict]:
    """快速掃描遊戲本體 .pak 內所有角色主模型（R2T1*Md*.uasset），回傳可直讀匯入清單。"""
    store = KuroPakStore(game_dir, skeleton_dir, tools_dir=tools_dir, include_hd=False)
    try:
        return discover_store_characters(store, existing_chars=existing_chars)
    finally:
        store.close()


def discover_store_characters(store: AssetStore, existing_chars: Optional[List[dict]] = None) -> List[dict]:
    existing_by_id = {c["id"]: c for c in (existing_chars or [])}
    results: List[dict] = []
    seen_ids: set[str] = set()
    for vfs in sorted(store.list_files()):
        low = vfs.lower()
        if not low.endswith(".uasset") or "/model/" not in low or "lod" in low:
            continue
        stem = Path(vfs).stem
        m = re.fullmatch(r"R2T1([A-Za-z0-9]+?)Md(\d+)", stem)
        if not m:
            continue
        char_id, display_name = fmodel_char.resolve_role_codename(m.group(1), m.group(2))
        if char_id in seen_ids:
            continue
        seen_ids.add(char_id)
        already = char_id in existing_by_id and bool(existing_by_id[char_id].get("custom_mesh"))
        results.append({
            "char_id": char_id,
            "name": display_name,
            "vfs_path": vfs[:-7],  # 不含 .uasset 副檔名
            "model_stem": stem,
            "imported": already,
        })
    return results


def _resolve_store_material_textures(
    store: AssetStore,
    model_dir_vfs: str,
    mat_info: dict,
    progress: Callable[[str], None] = lambda _: None,
) -> Tuple[int, Dict[str, str]]:
    """從 MI_*.uasset/.uexp 解析各貼圖槽位對應的 VFS 無副檔名路徑。"""
    mat_name = mat_info["name"]
    mi_vfs = mat_info.get("package") or f"{model_dir_vfs}/{mat_name}"
    if not store.has_file(f"{mi_vfs}.uasset") and store.has_file(f"{model_dir_vfs}/{mat_name}.uasset"):
        mi_vfs = f"{model_dir_vfs}/{mat_name}"

    blend_mode, tex_params = (0, {})
    if store.has_file(f"{mi_vfs}.uasset") and store.has_file(f"{mi_vfs}.uexp"):
        blend_mode, tex_params = parse_material_instance(
            store.read_file(f"{mi_vfs}.uasset", progress=progress),
            store.read_file(f"{mi_vfs}.uexp", progress=progress),
        )

    ol_vfs = f"{mi_vfs}_OL"
    ol_params: Dict[str, dict] = {}
    if store.has_file(f"{ol_vfs}.uasset") and store.has_file(f"{ol_vfs}.uexp"):
        _, ol_params = parse_material_instance(
            store.read_file(f"{ol_vfs}.uasset", progress=progress),
            store.read_file(f"{ol_vfs}.uexp", progress=progress),
        )

    def locate_tex(tentry: Optional[dict]) -> Optional[str]:
        if not tentry or not tentry.get("name"):
            return None
        tname = tentry["name"]
        pkg = tentry.get("package", "")
        for cand in ([pkg] if pkg else []) + [f"{model_dir_vfs}/{tname}"]:
            if cand and store.has_file(f"{cand}.uasset"):
                return cand
        return None

    def pick(*keys: str, suffix_fallbacks: Tuple[str, ...] = ()) -> Optional[str]:
        for k in keys:
            hit = locate_tex(tex_params.get(k))
            if hit:
                return hit
        for sfx in suffix_fallbacks:
            for tentry in tex_params.values():
                if str(tentry.get("name", "")).lower().endswith(sfx.lower()):
                    hit = locate_tex(tentry)
                    if hit:
                        return hit
        stem = mat_name[3:] if mat_name.startswith("MI_") else mat_name
        for sfx in suffix_fallbacks:
            cand = f"{model_dir_vfs}/T_{stem}{sfx}"
            if store.has_file(f"{cand}.uasset"):
                return cand
        return None

    found: Dict[str, str] = {}
    d_vfs = pick("MainTex", "PM_Diffuse", suffix_fallbacks=("_D",))
    if d_vfs:
        found["diffuse"] = d_vfs
    ol_hit = locate_tex(ol_params.get("MainTex") or ol_params.get("PM_Diffuse"))
    if ol_hit:
        found["outline_diffuse"] = ol_hit
    elif d_vfs:
        found["outline_diffuse"] = d_vfs

    n_vfs = pick("Normal_Roughness_Metallic", "PM_Normals", suffix_fallbacks=("_N",))
    if n_vfs:
        found["normal"] = n_vfs
    hm_vfs = pick("MaskTex", suffix_fallbacks=("_HM",))
    if hm_vfs:
        found["hair_mask"] = hm_vfs
    id_vfs = pick("TypeMask", suffix_fallbacks=("_ID",))
    if id_vfs and id_vfs.lower().endswith("_id"):
        found["id_mask"] = id_vfs
    ftm_vfs = pick("TypeMask", suffix_fallbacks=("_FTM",))
    if ftm_vfs and ftm_vfs.lower().endswith("_ftm"):
        found["type_mask"] = ftm_vfs
    rg_vfs = pick("RegionIDTex", suffix_fallbacks=("_RGID",))
    if rg_vfs:
        found["region_id"] = rg_vfs
    skin_vfs = pick("Ramp", suffix_fallbacks=("_Skin",))
    if skin_vfs:
        found["skin"] = skin_vfs
    else:
        prefix = f"{model_dir_vfs}/".lower()
        for f in store.list_files():
            fl = f.lower()
            if fl.startswith(prefix) and fl.endswith("_skin.uasset"):
                found["skin"] = f[:-7]
                break
    return blend_mode, found


def import_character_from_store(
    store: AssetStore,
    vfs_model_no_ext: str,
    char_id: str,
    display_name: str,
    skeleton_dir: Path,
    host_id: str = "yangyang",
    progress: Callable[[str], None] = print,
) -> dict:
    """從已掛載之 Pak 或解包目錄直接建立角色骨架、碰撞體、網格 .buf 與 BC7 .dds 貼圖。"""
    vfs_no_ext = vfs_model_no_ext.replace("\\", "/").lstrip("/")
    if vfs_no_ext.lower().endswith(".uasset"):
        vfs_no_ext = vfs_no_ext[:-7]
    model_dir_vfs = vfs_no_ext.rsplit("/", 1)[0] if "/" in vfs_no_ext else ""

    progress(f"直讀角色骨架與網格：{Path(vfs_no_ext).name}…")
    ua_bytes = store.read_file(f"{vfs_no_ext}.uasset", progress=progress)
    ue_bytes = store.read_file(f"{vfs_no_ext}.uexp", progress=progress)
    sk = parse_skeletal_mesh(ua_bytes, ue_bytes)
    bones = sk["bones"]
    parents = [b["parent"] for b in bones]
    tex_dir = Path(skeleton_dir) / "meshes" / char_id / "Textures"
    tex_dir.mkdir(parents=True, exist_ok=True)

    pos_parts, vec_parts, uv_parts, col_parts, b8_parts, b16_parts, idx_parts = [], [], [], [], [], [], []
    prim_clouds = []
    sections_meta = []
    converted_textures: Dict[Tuple[str, bool, bool], str] = {}
    shared_skin_dds = ""
    vertex_offset = 0
    index_offset = 0

    for sec in sk["sections"]:
        if sec["disabled"] or sec["num_vertices"] == 0 or sec["index_count"] == 0:
            continue
        mat_idx = sec["mat_idx"]
        mat_info = sk["materials"][mat_idx] if mat_idx < len(sk["materials"]) else {"name": f"Sec{len(sections_meta)}", "package": ""}
        mat_name = mat_info["name"]
        blend_mode, tex_vfs_map = _resolve_store_material_textures(store, model_dir_vfs, mat_info, progress=progress)
        kind = fmodel_char.classify_primitive(mat_name, blend_mode)

        bv, nv = int(sec["base_vertex"]), int(sec["num_vertices"])
        bi, ic = int(sec["base_index"]), int(sec["index_count"])
        pos_cm = sk["positions"][bv:bv + nv]
        pos_parts.append(pos_cm.astype("<f4"))
        vec_parts.append(sk["tangents"][bv:bv + nv].astype(np.int8))
        uv_parts.append(sk["texcoords"][bv:bv + nv].astype("<f2"))
        col_parts.append(sk["colors"][bv:bv + nv].astype(np.uint8))

        bmap_arr = np.asarray(sec["bone_map"], dtype=np.int32)
        sec_j = bmap_arr[np.clip(sk["raw_joints"][bv:bv + nv], 0, len(bmap_arr) - 1)]
        sec_w = sk["raw_weights"][bv:bv + nv].astype(np.float32)
        if sec_j.shape[1] > 4:
            top4 = np.argsort(-sec_w, axis=1)[:, :4]
            rows = np.arange(nv)[:, None]
            joints4, weights4 = sec_j[rows, top4], sec_w[rows, top4]
        else:
            joints4, weights4 = sec_j, sec_w

        loc_j, u8_w, local_to_skel = fmodel_char._compact_primitive_bones(joints4, weights4, parents)
        b8_parts.append(np.hstack([loc_j, u8_w]))
        z4 = np.zeros((nv, 4), dtype=np.uint8)
        b16_parts.append(np.hstack([loc_j, z4, u8_w, z4]))

        sec_idx = (sk["indices"][bi:bi + ic].astype(np.int64) - bv + vertex_offset).astype("<u4")
        idx_parts.append(sec_idx)
        prim_clouds.append((kind, pos_cm.astype(np.float64), joints4, weights4))

        progress(f"直讀貼圖：{mat_name}（{nv} 頂點，{len(local_to_skel)} 根驅動骨）…")
        role_dds: Dict[str, str] = {}
        for role, tvfs in tex_vfs_map.items():
            srgb = role in ("diffuse", "outline_diffuse", "skin")
            force_opaque = (blend_mode == 1 and role in ("diffuse", "outline_diffuse"))
            cache_key = (tvfs.lower(), srgb, force_opaque)
            if cache_key not in converted_textures:
                tstem = Path(tvfs).name
                dds_name = f"{tstem}{'_opaque' if force_opaque else ''}.dds"
                ok = export_texture_to_dds(
                    store, tvfs, tex_dir / dds_name, srgb=srgb, force_opaque=force_opaque, progress=progress
                )
                if not ok:
                    continue
                converted_textures[cache_key] = dds_name
            role_dds[role] = converted_textures[cache_key]
            if role == "skin" and not shared_skin_dds:
                shared_skin_dds = converted_textures[cache_key]

        sections_meta.append({
            "section": len(sections_meta),
            "kind": kind,
            "material": mat_name,
            "blend_mode": blend_mode,
            "first_index": index_offset,
            "index_count": ic,
            "vertex_count": nv,
            "ue4_base_index": bi,
            "ue4_bone_map": [int(x) for x in sec["bone_map"]],
            "local_to_skeleton": local_to_skel,
            "textures": role_dds,
        })
        vertex_offset += nv
        index_offset += ic

    bundle = fmodel_char.write_character_bundle(
        char_id=char_id,
        display_name=display_name,
        skeleton_dir=skeleton_dir,
        bones=bones,
        sections_meta=sections_meta,
        prim_clouds=prim_clouds,
        pos_parts=pos_parts,
        vec_parts=vec_parts,
        uv_parts=uv_parts,
        col_parts=col_parts,
        b8_parts=b8_parts,
        b16_parts=b16_parts,
        idx_parts=idx_parts,
        host_id=host_id,
        shared_skin_dds=shared_skin_dds,
        extra_bone_map={"source_pak_vfs": vfs_no_ext, "source_kind": "pak_direct"},
        extra_char_entry={"source_kind": "pak_direct"},
        texture_count=len(converted_textures),
        progress=progress,
    )
    try:
        import face_morph

        active_secs = [s for s in sk["sections"] if not s["disabled"] and s["num_vertices"] > 0 and s["index_count"] > 0]
        extracted_morphs = face_morph.extract_uasset_morph_buffers(ua_bytes, ue_bytes, active_secs, vertex_offset)
        if extracted_morphs is not None:
            idx_b, del_b, m_cnt = extracted_morphs
            mesh_out_dir = Path(skeleton_dir) / "meshes" / char_id
            body_anim.write_atomic(mesh_out_dir / "MorphIndices.buf", idx_b)
            body_anim.write_atomic(mesh_out_dir / "MorphDeltas.buf", del_b)
            bundle["morph_vertices"] = m_cnt
            progress(f"已擷取臉部表情／口型 MorphTarget（{m_cnt} 臉部頂點，16 通道）")
    except Exception:
        pass
    return bundle


def import_characters_batch_from_paks(
    game_dir: Path,
    targets: List[dict],
    skeleton_dir: Path,
    host_id: str = "yangyang",
    tools_dir: Optional[Path] = None,
    progress: Callable[[str], None] = print,
) -> List[dict]:
    """一次掛載遊戲 Paks + HD 封包，批次直讀多位角色（targets: [{vfs_path, char_id, name}]）。"""
    if not targets:
        return []
    store = KuroPakStore(game_dir, skeleton_dir, tools_dir=tools_dir, include_hd=True, path_filter="Client/Content/Aki/", progress=progress)
    try:
        results = []
        for i, item in enumerate(targets, 1):
            progress(f"[{i}/{len(targets)}] 正在從遊戲封包直讀：{item['name']}…")
            results.append(
                import_character_from_store(
                    store=store,
                    vfs_model_no_ext=item["vfs_path"],
                    char_id=item["char_id"],
                    display_name=item["name"],
                    skeleton_dir=skeleton_dir,
                    host_id=host_id,
                    progress=progress,
                )
            )
        return results
    finally:
        store.close()


def import_character_from_paks(
    game_dir: Path,
    vfs_model_no_ext: str,
    char_id: str,
    display_name: str,
    skeleton_dir: Path,
    host_id: str = "yangyang",
    tools_dir: Optional[Path] = None,
    progress: Callable[[str], None] = print,
) -> dict:
    """開啟鳴潮遊戲目錄（含 Paks 與 HD 高清貼圖封包），一鍵直讀指定角色並寫入 skeletons/。"""
    return import_characters_batch_from_paks(
        game_dir=game_dir,
        targets=[{"vfs_path": vfs_model_no_ext, "char_id": char_id, "name": display_name}],
        skeleton_dir=skeleton_dir,
        host_id=host_id,
        tools_dir=tools_dir,
        progress=progress,
    )[0]

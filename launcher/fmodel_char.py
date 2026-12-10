"""
FModel 未持有角色（.glb + .png + MI_*.json）離線轉換器與宿主替換設定。

不需在遊戲內擁有該角色、也不需抓任何 Frame Dump：
1. 從 FModel 匯出的 .glb 讀取骨架（轉為鳴潮元件空間 Z-up 公分：`[x, z, y] * 100`）。
2. 將每個 primitive 的頂點轉成 WWMI DX11 靜態緩衝區：
   - Index.buf    (R32_UINT, stride=12)
   - Position.buf (R32G32B32_FLOAT, stride=12)
   - Vector.buf   (R8G8B8A8_SNORM, stride=8: Tangent + Normal)
   - Texcoord.buf (R16G16_FLOAT, stride=16: UV0..UV3)
   - Color.buf    (R8G8B8A8_UNORM, stride=4)
   - Blend8.buf   (R8G8B8A8_UINT, stride=8, 供 4 權重宿主如秧秧)
   - Blend16.buf  (R8G8B8A8_UINT, stride=16, 供 8 權重宿主如男漂泊者)
3. 每個 primitive 只壓縮自己有權重的骨頭（0..K-1，K <= 255），即使全骨架超過 256 根骨頭（如莉莉 367 根）也能完整驅動。
4. 解析同資料夾的 MI_*.json 與 .png，寫出 DX10 標頭的 .dds（漫反射/皮膚梯度用 sRGB 29，法線/遮罩用線性 UNORM 28）。
5. 量出膠囊碰撞體（供頭髮與衣襬離線彈簧碰撞使用）。
"""
from __future__ import annotations

import json
import re
import struct
from pathlib import Path
from typing import Callable, Dict, List, Optional, Tuple

import numpy as np
from PIL import Image

import body_anim

# glTF (Y-up, 公尺, +Z 朝前, +X 朝左) <-> 鳴潮元件空間 (Z-up, 公分, +Y 朝前, +X 朝左)
PERM = np.array([[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]], dtype=np.float64)

CTYPE = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
NCOMP = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}

DXGI_R8G8B8A8_UNORM = 28
DXGI_R8G8B8A8_UNORM_SRGB = 29
DXGI_BC1_UNORM = 71
DXGI_BC1_UNORM_SRGB = 72
DXGI_BC3_UNORM = 77
DXGI_BC3_UNORM_SRGB = 78
DXGI_BC5_UNORM = 83
DXGI_BC7_UNORM = 98
DXGI_BC7_UNORM_SRGB = 99
MAX_TEXTURE_SIZE = 1024

# 鳴潮角色內部代號 → 預設 (char_id, 繁體中文名稱)（供 Pak 直讀器與 FModel 掃描器共用識別）
KNOWN_FMODEL_NAMES: Dict[str, Tuple[str, str]] = {
    "playermale": ("rover_male_fmodel", "漂泊者（男・生成用）"),
    "playerfemale": ("rover_female", "漂泊者（女）"),
    "yangyang": ("yangyang_fmodel", "秧秧（生成用）"),
    "yangyangwumao": ("yangyangwumao", "秧秧（無帽）"),
    "shouanren": ("shouanren", "守岸人"),
    "changli": ("changli", "長離"),
    "chun": ("chun", "椿"),
    "katixiya": ("katixiya", "卡提希亞"),
    "fuludelisi": ("fuludelisi", "芙露德莉斯"),
    "lili": ("lili", "莉莉"),
    "jinxi": ("jinxi", "今汐"),
    "jinhsi": ("jinxi", "今汐"),
    "aimisi": ("aimisi", "愛彌斯"),
    "aimisigd": ("aimisigd", "愛彌斯（機兵）"),
    "fuluoluo": ("fuluoluo", "弗洛洛"),
    "jianxin": ("jianxin", "鑒心"),
    "linnaea": ("linnai", "琳奈"),
    "linnai": ("linnai", "琳奈"),
    "lupa": ("lupa", "露帕"),
    "qianxia": ("qianxia", "千咲"),
    "xiakong": ("xiakong", "夏空"),
    "younuo": ("younuo", "尤諾"),
    "buling": ("buling", "卜靈"),
    "dengdeng": ("dengdeng", "燈燈"),
    "feibi": ("feibi", "菲比"),
    "yinlin": ("yinlin", "吟霖"),
    "zhezhi": ("zhezhi", "折枝"),
    "anke": ("anke", "安可"),
    "weina": ("weina", "維里奈"),
    "verina": ("weina", "維里奈"),
    "jueyuan": ("jueyuan", "維里奈"),
    "baizhi": ("baizhi", "白芷"),
    "bailian": ("bailian", "白芷"),
    "chixia": ("chixia", "熾霞"),
    "maxiaofang": ("maxiaofang", "熾霞"),
    "sanua": ("sanhua", "散華"),
    "sanhua": ("sanhua", "散華"),
    "taowu": ("taoqi", "桃祈"),
    "taoqi": ("taoqi", "桃祈"),
    "taohua": ("taohua", "桃祈"),
    "danjin": ("danjin", "丹瑾"),
    "taidaonv": ("taidaonv", "丹瑾"),
    "carlotta": ("kelaita", "珂萊塔"),
    "kelaita": ("kelaita", "珂萊塔"),
    "kamola": ("kamola", "珂萊塔"),
    "bulante": ("bulante", "布蘭特"),
    "luokeke": ("luokeke", "洛可可"),
    "zanni": ("zanni", "贊妮"),
    "kanterelei": ("kanterelei", "坎特蕾拉"),
    "cantarella": ("kanterelei", "坎特蕾拉"),
    "kanteleila": ("kanteleila", "坎特蕾拉"),
    "aogusita": ("aogusita", "奧古斯塔"),
    "calbrena": ("calbrena", "嘉貝莉娜"),
    "mone": ("mone", "莫寧"),
    "xigelika": ("xigelika", "西格莉卡"),
    "youhu": ("youhu", "釉瑚"),
    "jiyan": ("jiyan", "忌炎"),
    "xiangliyao": ("xiangliyao", "相里要"),
    "qiuyuan": ("qiuyuan", "仇遠"),
    "kakaluo": ("kakaluo", "卡卡羅"),
    "motefei": ("motefei", "莫特斐"),
    "qiushui": ("qiushui", "秋水"),
    "yuanwu": ("yuanwu", "淵武"),
    "lingyang": ("lingyang", "凌陽"),
    "xuebao": ("xuebao", "凌陽"),
}


def resolve_role_codename(raw_key: str, model_code: str = "10011") -> Tuple[str, str]:
    """將 R2T1<raw_key>Md<model_code> 解析為 (char_id, 繁體中文顯示名稱)。"""
    key = raw_key.lower()
    char_id, display_name = KNOWN_FMODEL_NAMES.get(
        key, (re.sub(r"[^a-z0-9_]+", "_", key), raw_key[:1].upper() + raw_key[1:])
    )
    if model_code and model_code != "10011":
        skin = model_code[0] if model_code[0] != "1" else model_code
        char_id = f"{char_id}_skin{skin}"
        display_name = f"{display_name}（外觀 {skin}）"
    return char_id, display_name

# 預設貼圖（4×4 RGBA）
FALLBACK_COLORS: Dict[str, Tuple[Tuple[int, int, int, int], bool]] = {
    "diffuse": ((255, 255, 255, 102), True),
    "outline_diffuse": ((255, 255, 255, 102), True),
    "skin": ((230, 195, 185, 255), True),
    "normal": ((128, 128, 255, 128), False),
    "hair_mask": ((0, 128, 128, 255), False),
    "id_mask": ((0, 102, 0, 255), False),
    "type_mask": ((255, 0, 102, 0), False),
    "region_id": ((0, 0, 0, 255), False),
}

# 量測身體膠囊碰撞體的骨頭群組（與 tools/make_colliders.py 一致）
COLLIDER_GROUPS: Dict[str, List[str]] = {
    "Bip001Head": [], "Bip001Neck": [], "Bip001Spine2": [], "Bip001Spine1": [], "Bip001Spine": [], "Bip001Pelvis": [],
}
for _s in "LR":
    COLLIDER_GROUPS[f"Bip001{_s}Clavicle"] = [f"Bip001_Shoulder_{_s}_M", f"Bip001_Shoulder_{_s}_F", f"Bip001_Shoulder_{_s}_B"]
    COLLIDER_GROUPS[f"Bip001{_s}UpperArm"] = [f"Bip001{_s}UpArmTwist", f"Bip001{_s}UpArmTwist1", f"Bip001{_s}UpArmTwist2"]
    COLLIDER_GROUPS[f"Bip001{_s}Forearm"] = [
        f"Bip001{_s}ForeTwist", f"Bip001{_s}ForeTwist1", f"Bip001{_s}ForeTwist2", f"Bip001_{_s}_Elbow_F", f"Bip001_{_s}_Elbow_B"
    ]
    COLLIDER_GROUPS[f"Bip001{_s}Hand"] = [f"Bip001{_s}Finger{i}{j}" for i in range(5) for j in ("", "1", "2", "3")]
    COLLIDER_GROUPS[f"Bip001{_s}Thigh"] = [
        f"Bip001{_s}ThighTwist", f"Bip001{_s}ThighTwist1", f"Bip001{_s}ThighTwist2",
        f"Bip001_Leg_{_s}_M", f"Bip001_Leg_{_s}_F", f"Bip001_Leg_{_s}_B",
    ]
    COLLIDER_GROUPS[f"Bip001{_s}Calf"] = [f"Bip001_{_s}_CalfTwist", f"Bip001_{_s}_Knee_F", f"Bip001_{_s}_Knee_B"]


class GlbReader:
    """輕量 glTF 2.0 二進位讀取器（不依賴外部套件，啟動器打包後也可直接匯入 .glb）。"""
    def __init__(self, path: Path):
        data = Path(path).read_bytes()
        magic, version, length = struct.unpack_from("<4sII", data, 0)
        if magic != b"glTF" or version != 2:
            raise ValueError(f"{path} 不是有效的 glTF 2.0 (.glb) 檔案")
        offset = 12
        self.json: dict = {}
        self.bin = b""
        while offset < length:
            size, kind = struct.unpack_from("<I4s", data, offset)
            chunk = data[offset + 8: offset + 8 + size]
            if kind == b"JSON":
                self.json = json.loads(chunk)
            elif kind[:3] == b"BIN":
                self.bin = chunk
            offset += 8 + size

    def accessor(self, index: int) -> np.ndarray:
        acc = self.json["accessors"][index]
        view = self.json["bufferViews"][acc["bufferView"]]
        dtype = np.dtype(CTYPE[acc["componentType"]])
        n = NCOMP[acc["type"]]
        start = view.get("byteOffset", 0) + acc.get("byteOffset", 0)
        stride = view.get("byteStride", 0) or dtype.itemsize * n
        if stride == dtype.itemsize * n:
            arr = np.frombuffer(self.bin, dtype=dtype, count=acc["count"] * n, offset=start).copy()
        else:
            raw = np.frombuffer(self.bin, dtype=np.uint8, count=stride * acc["count"], offset=start).reshape(acc["count"], stride)
            arr = raw[:, : dtype.itemsize * n].copy().view(dtype)
        arr = arr.reshape(acc["count"], n) if n > 1 else arr
        if acc.get("normalized"):
            if dtype == np.uint8:
                arr = arr.astype(np.float32) / 255.0
            elif dtype == np.uint16:
                arr = arr.astype(np.float32) / 65535.0
            elif dtype == np.int8:
                arr = np.maximum(arr.astype(np.float32) / 127.0, -1.0)
            elif dtype == np.int16:
                arr = np.maximum(arr.astype(np.float32) / 32767.0, -1.0)
        return arr

    def skeleton_game_cm(self, skin_index: int = 0) -> Tuple[List[dict], List[int]]:
        """回傳父骨在前排序後的骨頭列表（bind_matrix_cm 為 3×4 遊戲元件空間矩陣），以及 glTF joint -> 新索引對照。"""
        if not self.json.get("skins"):
            raise ValueError("此 .glb 不含骨架（skins）資料，請在 FModel 選擇角色主模型（R2T1...Md10011.glb）")
        nodes = self.json["nodes"]
        skin = self.json["skins"][skin_index]
        joints = skin["joints"]
        parent_of = {child: i for i, node in enumerate(nodes) for child in node.get("children", [])}
        ibm = self.accessor(skin["inverseBindMatrices"]).reshape(-1, 4, 4).transpose(0, 2, 1)
        slot = {node: i for i, node in enumerate(joints)}
        raw_bones = []
        for i, node in enumerate(joints):
            bind_gltf = np.linalg.inv(ibm[i].astype(np.float64))
            rot_game = PERM @ bind_gltf[:3, :3] @ PERM
            pos_game = (PERM @ bind_gltf[:3, 3]) * 100.0
            bind_cm = np.zeros((3, 4), dtype=np.float64)
            bind_cm[:, :3] = rot_game
            bind_cm[:, 3] = pos_game
            raw_bones.append({
                "old_index": i,
                "name": nodes[node].get("name", f"node{node}"),
                "old_parent": slot.get(parent_of.get(node, -1), -1),
                "bind_matrix_cm": bind_cm,
            })

        # 確保拓撲順序：父骨索引永遠小於子骨索引
        ordered: List[dict] = []
        old_to_new: Dict[int, int] = {}
        remaining = list(raw_bones)
        while remaining:
            progressed = False
            next_rem = []
            for b in remaining:
                p = b["old_parent"]
                if p < 0 or p in old_to_new:
                    new_idx = len(ordered)
                    old_to_new[b["old_index"]] = new_idx
                    ordered.append({
                        "index": new_idx,
                        "name": b["name"],
                        "parent": -1 if p < 0 else old_to_new[p],
                        "bind_matrix_cm": [[round(float(v), 6) for v in row] for row in b["bind_matrix_cm"]],
                    })
                    progressed = True
                else:
                    next_rem.append(b)
            if not progressed:
                raise ValueError("骨架含有循環父子關係")
            remaining = next_rem

        remap = [old_to_new[i] for i in range(len(raw_bones))]
        return ordered, remap


def write_dds_rgba8(path: Path, rgba: np.ndarray, srgb: bool) -> None:
    """將 H×W×4 uint8 RGBA 陣列寫成帶 DX10 148-byte 標頭的未壓縮 .dds。"""
    rgba = np.ascontiguousarray(rgba, dtype=np.uint8)
    h, w, c = rgba.shape
    assert c == 4
    flags = 0x1 | 0x2 | 0x4 | 0x1000 | 0x8  # CAPS | HEIGHT | WIDTH | PIXELFORMAT | PITCH
    pitch = w * 4
    ddspf = struct.pack("<II4sIIIII", 32, 0x4, b"DX10", 0, 0, 0, 0, 0)
    header = struct.pack(
        "<IIIIIII44s32sII12s",
        124, flags, h, w, pitch, 0, 1,
        b"\x00" * 44,
        ddspf,
        0x1000, 0, b"\x00" * 12,
    )
    dxgi_format = DXGI_R8G8B8A8_UNORM_SRGB if srgb else DXGI_R8G8B8A8_UNORM
    dx10 = struct.pack("<IIIII", dxgi_format, 3, 0, 1, 0)  # TEXTURE2D = 3, arraySize = 1
    body_anim.write_atomic(path, b"DDS " + header + dx10 + rgba.tobytes())


def write_dds_block(path: Path, width: int, height: int, dxgi_format: int, payload: bytes) -> None:
    """將已壓縮的 BC1/BC3/BC5/BC7 區塊資料加上 148-byte DX10 標頭寫出 .dds。"""
    flags = 0x1 | 0x2 | 0x4 | 0x1000 | 0x80000  # CAPS | HEIGHT | WIDTH | PIXELFORMAT | LINEARSIZE
    ddspf = struct.pack("<II4sIIIII", 32, 0x4, b"DX10", 0, 0, 0, 0, 0)
    header = struct.pack(
        "<IIIIIII44s32sII12s",
        124, flags, int(height), int(width), len(payload), 0, 1,
        b"\x00" * 44,
        ddspf,
        0x1000, 0, b"\x00" * 12,
    )
    dx10 = struct.pack("<IIIII", int(dxgi_format), 3, 0, 1, 0)
    body_anim.write_atomic(path, b"DDS " + header + dx10 + payload)


def write_dds_bc3(path: Path, rgba: np.ndarray, srgb: bool) -> None:
    """向量化 NumPy BC3 (DXT5) 壓縮寫出 DX10 .dds（較未壓縮 RGBA8 省 4 倍空間，搭配 1024 上限共省 16 倍）。"""
    rgba = np.ascontiguousarray(rgba, dtype=np.uint8)
    h, w, c = rgba.shape
    assert c == 4 and h >= 4 and w >= 4 and (h % 4 == 0) and (w % 4 == 0)
    bh, bw = h // 4, w // 4
    blocks = rgba.reshape(bh, 4, bw, 4, 4).transpose(0, 2, 1, 3, 4).reshape(-1, 16, 4)
    n_blocks = blocks.shape[0]

    # ---- 1. BC3 Alpha 區塊（每塊 8 bytes：a0, a1 + 16 個 3-bit 索引） ----
    alpha = blocks[:, :, 3].astype(np.int32)
    a0 = alpha.max(axis=1)
    a1 = alpha.min(axis=1)
    span_a = np.maximum(a0 - a1, 1)[:, None]
    rank_a = np.clip(((a0[:, None] - alpha) * 7 + (span_a // 2)) // span_a, 0, 7)
    lut_a = np.array([0, 2, 3, 4, 5, 6, 7, 1], dtype=np.uint64)
    codes_a = np.where((a0 > a1)[:, None], lut_a[rank_a], np.uint64(0))
    shifts_a = (np.arange(16, dtype=np.uint64) * np.uint64(3))[None, :]
    packed_a48 = np.bitwise_or.reduce(codes_a << shifts_a, axis=1)
    alpha_u64 = a0.astype(np.uint64) | (a1.astype(np.uint64) << np.uint64(8)) | (packed_a48 << np.uint64(16))

    # ---- 2. BC1 Color 區塊（每塊 8 bytes：c0_565, c1_565 + 16 個 2-bit 索引） ----
    rgb = blocks[:, :, :3].astype(np.float32)
    # 以區間微幅內縮（1/16）降低極端雜訊點對端點的拉扯
    lo = rgb.min(axis=1)
    hi = rgb.max(axis=1)
    inset = (hi - lo) * (1.0 / 16.0)
    lo_i = np.clip(np.round(lo + inset), 0, 255).astype(np.uint16)
    hi_i = np.clip(np.round(hi - inset), 0, 255).astype(np.uint16)

    def pack565(c3: np.ndarray) -> np.ndarray:
        return ((c3[:, 0] >> 3) << 11) | ((c3[:, 1] >> 2) << 5) | (c3[:, 2] >> 3)

    def unpack565(c16: np.ndarray) -> np.ndarray:
        r = ((c16 >> 11) & 0x1F).astype(np.float32) * (255.0 / 31.0)
        g = ((c16 >> 5) & 0x3F).astype(np.float32) * (255.0 / 63.0)
        b = (c16 & 0x1F).astype(np.float32) * (255.0 / 31.0)
        return np.stack([r, g, b], axis=-1)

    c0_16 = pack565(hi_i)
    c1_16 = pack565(lo_i)
    swap = c0_16 < c1_16
    c0_final = np.where(swap, c1_16, c0_16)
    c1_final = np.where(swap, c0_16, c1_16)

    p0 = unpack565(c0_final)[:, None, :]
    p1 = unpack565(c1_final)[:, None, :]
    axis = p0 - p1
    len_sq = np.sum(axis * axis, axis=2, keepdims=True)
    t = np.where(len_sq > 1e-6, np.sum((rgb - p1) * axis, axis=2, keepdims=True) / np.maximum(len_sq, 1e-6), 1.0)[..., 0]
    rank_c = np.clip(np.round((1.0 - np.clip(t, 0.0, 1.0)) * 3.0).astype(np.int32), 0, 3)
    lut_c = np.array([0, 2, 3, 1], dtype=np.uint32)
    codes_c = np.where((c0_final > c1_final)[:, None], lut_c[rank_c], np.uint32(0))
    shifts_c = (np.arange(16, dtype=np.uint32) * np.uint32(2))[None, :]
    idx_u32 = np.bitwise_or.reduce(codes_c << shifts_c, axis=1)
    color_u64 = (
        c0_final.astype(np.uint64)
        | (c1_final.astype(np.uint64) << np.uint64(16))
        | (idx_u32.astype(np.uint64) << np.uint64(32))
    )

    interleaved = np.empty((n_blocks, 2), dtype="<u8")
    interleaved[:, 0] = alpha_u64
    interleaved[:, 1] = color_u64

    dxgi_format = DXGI_BC3_UNORM_SRGB if srgb else DXGI_BC3_UNORM
    write_dds_block(path, w, h, dxgi_format, interleaved.tobytes())


def png_to_dds(png_path: Path, dds_path: Path, srgb: bool, force_opaque: bool = False,
               is_normal: bool = False, max_size: int = MAX_TEXTURE_SIZE) -> None:
    img = Image.open(png_path).convert("RGBA")
    w, h = img.size
    if max_size > 0 and max(w, h) > max_size:
        scale = max_size / float(max(w, h))
        nw = max(4, int(round(w * scale / 4.0)) * 4)
        nh = max(4, int(round(h * scale / 4.0)) * 4)
        img = img.resize((nw, nh), Image.Resampling.LANCZOS)
    rgba = np.array(img, dtype=np.uint8)
    if force_opaque:
        rgba[:, :, 3] = 255
    rh, rw = rgba.shape[:2]
    # 法線貼圖（含金屬度與粗糙度）與極小梯度圖（如 25×512 Skin Ramp）維持無損 RGBA8；其餘大型漫反射與遮罩一律用 BC3 壓縮
    if not is_normal and rh >= 64 and rw >= 64 and (rh % 4 == 0) and (rw % 4 == 0):
        write_dds_bc3(dds_path, rgba, srgb=srgb)
    else:
        write_dds_rgba8(dds_path, rgba, srgb=srgb)


def write_fallback_dds(dds_path: Path, role: str) -> None:
    color, srgb = FALLBACK_COLORS.get(role, ((255, 255, 255, 255), True))
    rgba = np.broadcast_to(np.array(color, dtype=np.uint8), (4, 4, 4)).copy()
    write_dds_rgba8(dds_path, rgba, srgb=srgb)


def classify_primitive(mat_name: str, blend_mode: int = 0) -> str:
    """將材質名稱歸類為 bangs / hair / face / eye / star / up / down / cloth / alpha。"""
    low = mat_name.lower()
    if "xingstar" in low or low.endswith("star"):
        return "star"
    if "eye" in low:
        return "eye"
    if "bang" in low:
        return "bangs"
    if "hair" in low:
        return "hair"
    if "face" in low:
        return "face"
    if "alpha" in low or blend_mode == 1:
        return "alpha"
    if "down" in low:
        return "down"
    if "cloth" in low or "skirt" in low or "cape" in low or "item" in low or "body" in low:
        return "cloth"
    if "up" in low:
        return "up"
    return "cloth"


def _parse_mi_json(mi_path: Path) -> Tuple[int, Dict[str, str]]:
    if not mi_path.is_file():
        return 0, {}
    mi = json.loads(mi_path.read_text(encoding="utf-8"))
    if isinstance(mi, list):
        mi = mi[0] if mi else {}
    blend_mode = int(mi.get("BlendMode", 0))
    textures: Dict[str, str] = {}
    if isinstance(mi.get("Textures"), dict):
        for k, v in mi["Textures"].items():
            if isinstance(v, dict):
                oname = v.get("ObjectName", "")
                textures[k] = oname.split("'")[1] if "'" in oname else oname
            elif isinstance(v, str):
                textures[k] = v.split("/")[-1].split(".")[0]
    for tp in mi.get("Properties", {}).get("TextureParameterValues", []):
        pname = tp.get("ParameterInfo", {}).get("Name", "")
        oname = tp.get("ParameterValue", {}).get("ObjectName", "")
        if pname and oname:
            textures[pname] = oname.split("'")[1] if "'" in oname else oname
    return blend_mode, textures


def resolve_material_textures(model_dir: Path, mat_name: str) -> Tuple[int, Dict[str, Path]]:
    """從 MI_<mat>.json（與 MI_<mat>_OL.json）找出實際存在的 .png 檔案。"""
    blend_mode, tex = _parse_mi_json(model_dir / f"{mat_name}.json")
    _, ol_tex = _parse_mi_json(model_dir / f"{mat_name}_OL.json")

    def pick(*keys: str, suffix_fallbacks: Tuple[str, ...] = ()) -> Optional[Path]:
        for k in keys:
            tname = tex.get(k)
            if tname and (model_dir / f"{tname}.png").is_file():
                return model_dir / f"{tname}.png"
        # 再從 MI 字典的值按後綴找（可抓出像 Ahpla_N 這種拼字錯誤但掛在 Normal_Roughness_Metallic 上的貼圖）
        for sfx in suffix_fallbacks:
            for tname in tex.values():
                if tname.lower().endswith(sfx.lower()) and (model_dir / f"{tname}.png").is_file():
                    return model_dir / f"{tname}.png"
        # 最後從資料夾檔名推測
        stem = mat_name[3:] if mat_name.startswith("MI_") else mat_name
        for sfx in suffix_fallbacks:
            cand = model_dir / f"T_{stem}{sfx}.png"
            if cand.is_file():
                return cand
        return None

    found: Dict[str, Path] = {}
    d_png = pick("MainTex", "PM_Diffuse", suffix_fallbacks=("_D",))
    if d_png:
        found["diffuse"] = d_png
    ol_name = ol_tex.get("MainTex") or ol_tex.get("PM_Diffuse")
    if ol_name and (model_dir / f"{ol_name}.png").is_file():
        found["outline_diffuse"] = model_dir / f"{ol_name}.png"
    elif d_png:
        found["outline_diffuse"] = d_png

    n_png = pick("Normal_Roughness_Metallic", "PM_Normals", suffix_fallbacks=("_N",))
    if n_png:
        found["normal"] = n_png
    hm_png = pick("MaskTex", suffix_fallbacks=("_HM",))
    if hm_png:
        found["hair_mask"] = hm_png
    id_png = pick("TypeMask", suffix_fallbacks=("_ID",))
    if id_png and id_png.stem.lower().endswith("_id"):
        found["id_mask"] = id_png
    ftm_png = pick("TypeMask", suffix_fallbacks=("_FTM",))
    if ftm_png and ftm_png.stem.lower().endswith("_ftm"):
        found["type_mask"] = ftm_png
    rg_png = pick("RegionIDTex", suffix_fallbacks=("_RGID",))
    if rg_png:
        found["region_id"] = rg_png
    skin_png = pick("Ramp", suffix_fallbacks=("_Skin",))
    if skin_png:
        found["skin"] = skin_png
    else:
        skins = sorted(model_dir.glob("T_*_Skin.png"))
        if skins:
            found["skin"] = skins[0]
    return blend_mode, found


def _quantize_weights_u8(weights: np.ndarray) -> np.ndarray:
    """將 N×4 浮點權重正規化為總和精確等於 255 的 uint8（最大權重吸收捨入誤差）。"""
    w = np.maximum(weights.astype(np.float64), 0.0)
    s = w.sum(axis=1, keepdims=True)
    zero_rows = (s[:, 0] <= 1e-8)
    s[zero_rows] = 1.0
    w[zero_rows, 0] = 1.0
    u = np.floor(w / s * 255.0 + 0.5).astype(np.int32)
    u = np.clip(u, 0, 255)
    diff = 255 - u.sum(axis=1)
    top = np.argmax(u, axis=1)
    u[np.arange(len(u)), top] = np.clip(u[np.arange(len(u)), top] + diff, 0, 255)
    return u.astype(np.uint8)


def _compact_primitive_bones(joints4: np.ndarray, weights4: np.ndarray, parents: List[int]) -> Tuple[np.ndarray, np.ndarray, Dict[str, int]]:
    """將該 primitive 實際使用到的全骨架骨頭壓縮成 0..K-1 (K <= 256) 的局部骨號。"""
    used = sorted({int(b) for b in joints4[weights4 > 0]})
    if not used:
        used = [0]
    while len(used) > 256:
        # 極端情況安全閥：把權重總和最小的末端骨併回父骨
        totals = {b: 0.0 for b in used}
        for b, w in zip(joints4.ravel(), weights4.ravel()):
            if w > 0 and int(b) in totals:
                totals[int(b)] += float(w)
        victim = min(used, key=lambda b: (totals[b], -b))
        parent = max(parents[victim], 0)
        joints4 = np.where(joints4 == victim, parent, joints4)
        used = sorted({int(b) for b in joints4[weights4 > 0]})

    skel_to_local = {b: idx for idx, b in enumerate(used)}
    local_joints = np.zeros_like(joints4, dtype=np.uint8)
    mask = weights4 > 0
    for skel_b, loc_b in skel_to_local.items():
        local_joints[(joints4 == skel_b) & mask] = loc_b
    u8_weights = _quantize_weights_u8(weights4)
    local_joints[u8_weights == 0] = 0
    local_to_skeleton = {str(loc): skel for skel, loc in skel_to_local.items()}
    return local_joints, u8_weights, local_to_skeleton


def measure_colliders_from_primitives(bones: List[dict], prim_clouds: List[Tuple[str, np.ndarray, np.ndarray, np.ndarray]]) -> List[dict]:
    """直接從已載入的元件空間頂點雲量出膠囊碰撞體（與 tools/make_colliders.py 演算法完全相同）。"""
    skel = body_anim.Skeleton({"vb0_hash": "00000000", "bones": bones, "sections": []})
    verts_list, dom_list = [], []
    for kind, pos_cm, skel_joints, weights in prim_clouds:
        if kind in ("bangs", "hair"):
            continue
        verts_list.append(pos_cm)
        dom_list.append(skel_joints[np.arange(len(pos_cm)), np.argmax(weights, axis=1)])
    if not verts_list:
        return []
    vertices = np.concatenate(verts_list, axis=0)
    dominant = np.concatenate(dom_list, axis=0)

    colliders = []
    for bone_name, extras in COLLIDER_GROUPS.items():
        if bone_name not in skel.index:
            continue
        members = [skel.index[n] for n in [bone_name] + extras if n in skel.index]
        cloud = vertices[np.isin(dominant, members)]
        if len(cloud) < 20:
            continue
        inverse = skel.inv_bind[skel.index[bone_name]]
        if bone_name == "Bip001Head":
            x_low, x_high = np.percentile(cloud[:, 0], [2, 98])
            z_low, z_high = np.percentile(cloud[:, 2], [2, 98])
            radius = float(max(x_high - x_low, z_high - z_low) / 2)
            middle = np.array([(x_low + x_high) / 2, np.percentile(cloud[:, 1], 98) - radius, (z_low + z_high) / 2])
            a = inverse[:3, :3] @ middle + inverse[:3, 3]
            colliders.append({
                "bone": bone_name,
                "a": [round(float(v), 3) for v in a],
                "b": [round(float(v), 3) for v in a],
                "radius": round(radius, 3),
            })
            continue
        center = cloud.mean(axis=0)
        _, _, vt = np.linalg.svd(cloud - center, full_matrices=False)
        axis = vt[0]
        along = (cloud - center) @ axis
        radial = np.linalg.norm((cloud - center) - np.outer(along, axis), axis=1)
        radius = float(np.percentile(radial, 85))
        low, high = np.percentile(along, [3, 97])
        half = max((high - low) / 2 - radius, 0.0)
        middle = center + axis * (low + high) / 2
        a = inverse[:3, :3] @ (middle - axis * half) + inverse[:3, 3]
        b = inverse[:3, :3] @ (middle + axis * half) + inverse[:3, 3]
        colliders.append({
            "bone": bone_name,
            "a": [round(float(v), 3) for v in a],
            "b": [round(float(v), 3) for v in b],
            "radius": round(radius, 3),
        })
    return colliders


def load_hosts(skeleton_dir: Path) -> dict:
    return json.loads((Path(skeleton_dir) / "hosts.json").read_text(encoding="utf-8"))


def route_primitives_to_host(primitives: List[dict], host: dict) -> Dict[int, List[dict]]:
    """將目標角色的各個 primitive 分配到宿主角色的材質區段（支援單一宿主區段連續繪製多個同類子網格）。"""
    by_kind: Dict[str, List[int]] = {}
    for sec in host["sections"]:
        by_kind.setdefault(sec["kind"], []).append(sec["section"])

    def find_slot(*candidates: str) -> Optional[int]:
        for k in candidates:
            if k in by_kind:
                return by_kind[k][0]
        return None

    routed: Dict[int, List[dict]] = {sec["section"]: [] for sec in host["sections"]}
    for prim in primitives:
        kind = prim["kind"]
        if kind == "hidden":                    # 使用者在「部位」視窗選了不畫
            continue
        if kind == "star":
            # 星痕特效貼圖因角色星數不同且幾何極小（<30 頂點），不繪製以免破圖
            continue
        if kind == "bangs":
            slot = find_slot("bangs", "hair")
        elif kind == "hair":
            slot = find_slot("hair", "bangs")
        elif kind == "face":
            slot = find_slot("face")
        elif kind == "eye":
            slot = find_slot("eye")
        elif kind == "down":
            slot = find_slot("down", "up")
        elif kind == "cloth":
            slot = find_slot("body", "up", "down")
        elif kind == "alpha":
            # Alpha（薄紗/呆毛/羽毛半透明層）放在 Up 或 Body 之後繪製，深度在主體之後最自然
            slot = find_slot("up", "body", "down")
        else:  # "up"
            slot = find_slot("up", "body", "down")
        if slot is not None:
            routed[slot].append(prim)
    return routed


def write_character_bundle(
    char_id: str,
    display_name: str,
    skeleton_dir: Path,
    bones: List[dict],
    sections_meta: List[dict],
    prim_clouds: List[Tuple[str, np.ndarray, np.ndarray, np.ndarray]],
    pos_parts: List[np.ndarray],
    vec_parts: List[np.ndarray],
    uv_parts: List[np.ndarray],
    col_parts: List[np.ndarray],
    b8_parts: List[np.ndarray],
    b16_parts: List[np.ndarray],
    idx_parts: List[np.ndarray],
    host_id: str = "yangyang",
    shared_skin_dds: str = "",
    extra_bone_map: Optional[dict] = None,
    extra_char_entry: Optional[dict] = None,
    texture_count: int = 0,
    progress: Callable[[str], None] = print,
) -> dict:
    """共用的自訂角色資產打包與註冊核心（供遊戲 Pak 直讀、外部 WWMI 外觀 Mod 與 .glb 匯入共用）。"""
    skeleton_dir = Path(skeleton_dir)
    if not re.fullmatch(r"[a-z0-9_]+", char_id):
        raise ValueError(f"角色代號只能使用小寫英文、數字與底線：{char_id}")
    hosts_cfg = load_hosts(skeleton_dir)
    if host_id not in hosts_cfg["hosts"]:
        raise ValueError(f"未知的宿主角色：{host_id}")
    host = hosts_cfg["hosts"][host_id]
    bone_names = {b["name"] for b in bones}

    mesh_dir = skeleton_dir / "meshes" / char_id
    tex_dir = mesh_dir / "Textures"
    mesh_dir.mkdir(parents=True, exist_ok=True)
    tex_dir.mkdir(parents=True, exist_ok=True)

    for role in FALLBACK_COLORS:
        fb_name = f"_fallback_{role}.dds"
        if not (tex_dir / fb_name).is_file():
            write_fallback_dds(tex_dir / fb_name, role)

    progress("寫出 WWMI 靜態網格緩衝區…")
    pos_all = np.concatenate(pos_parts, axis=0)
    idx_all = np.concatenate(idx_parts, axis=0)
    vertex_total = int(len(pos_all))
    index_total = int(len(idx_all))
    body_anim.write_atomic(mesh_dir / "Position.buf", pos_all.tobytes())
    body_anim.write_atomic(mesh_dir / "Vector.buf", np.concatenate(vec_parts, axis=0).tobytes())
    body_anim.write_atomic(mesh_dir / "Texcoord.buf", np.concatenate(uv_parts, axis=0).tobytes())
    body_anim.write_atomic(mesh_dir / "Color.buf", np.concatenate(col_parts, axis=0).tobytes())
    body_anim.write_atomic(mesh_dir / "Blend8.buf", np.concatenate(b8_parts, axis=0).tobytes())
    body_anim.write_atomic(mesh_dir / "Blend16.buf", np.concatenate(b16_parts, axis=0).tobytes())
    body_anim.write_atomic(mesh_dir / "Index.buf", idx_all.tobytes())

    progress("量測身體膠囊碰撞體…")
    colliders = measure_colliders_from_primitives(bones, prim_clouds)
    host_props = [p for p in host.get("props", []) if p["socket_bone"] in bone_names]
    bone_map_name = f"{char_id}_bone_map.json"
    bone_map = {
        "character_id": char_id,
        "display_name": display_name,
        "custom_mesh": True,
        "mesh_dir": f"meshes/{char_id}",
        "host": host_id,
        "vb0_hash": host["vb0_hash"],
        "cb_hash": host["cb_hash"],
        "vertex_count": vertex_total,
        "index_count": index_total,
        "shared_skin_dds": shared_skin_dds,
        **(extra_bone_map or {}),
        "bones": bones,
        "sections": sections_meta,
    }
    body_anim.write_atomic(
        skeleton_dir / bone_map_name,
        json.dumps(bone_map, ensure_ascii=False, indent=1).encode("utf-8"),
    )
    body_anim.write_atomic(
        skeleton_dir / f"{char_id}_bone_map.colliders.json",
        json.dumps({"colliders": colliders}, ensure_ascii=False, indent=1).encode("utf-8"),
    )
    body_anim.write_atomic(
        skeleton_dir / f"{char_id}_bone_map.props.json",
        json.dumps({"props": host_props}, ensure_ascii=False, indent=1).encode("utf-8"),
    )

    chars_file = skeleton_dir / "characters.json"
    chars_data = json.loads(chars_file.read_text(encoding="utf-8")) if chars_file.is_file() else {"characters": []}
    entry = {
        "id": char_id,
        "name": display_name,
        "bone_map": bone_map_name,
        "mod_name": f"WuWaBodyAnim_{char_id}",
        "custom_mesh": True,
        "host": host_id,
        **(extra_char_entry or {}),
    }
    existing = next((i for i, c in enumerate(chars_data["characters"]) if c["id"] == char_id), None)
    if existing is None:
        chars_data["characters"].append(entry)
    else:
        chars_data["characters"][existing] = entry
    body_anim.write_atomic(chars_file, json.dumps(chars_data, ensure_ascii=False, indent=1).encode("utf-8"))

    return {
        "character": entry,
        "bones": len(bones),
        "primitives": len(sections_meta),
        "vertices": vertex_total,
        "indices": index_total,
        "textures": texture_count,
        "colliders": len(colliders),
    }


def import_fmodel_glb(
    glb_path: Path,
    char_id: str,
    display_name: str,
    skeleton_dir: Path,
    host_id: str = "yangyang",
    progress: Callable[[str], None] = print,
) -> dict:
    """從 FModel .glb 建立骨架對照表、碰撞體、靜態網格 .buf 與貼圖 .dds，並回傳角色設定摘要。"""
    glb_path = Path(glb_path).resolve()
    skeleton_dir = Path(skeleton_dir)
    if not re.fullmatch(r"[a-z0-9_]+", char_id):
        raise ValueError(f"角色代號只能使用小寫英文、數字與底線：{char_id}")
    hosts_cfg = load_hosts(skeleton_dir)
    if host_id not in hosts_cfg["hosts"]:
        raise ValueError(f"未知的宿主角色：{host_id}")
    host = hosts_cfg["hosts"][host_id]

    progress(f"讀取 FModel 模型：{glb_path.name}…")
    glb = GlbReader(glb_path)
    bones, joint_remap = glb.skeleton_game_cm(0)
    parents = [b["parent"] for b in bones]
    bone_names = {b["name"] for b in bones}

    mesh_dir = skeleton_dir / "meshes" / char_id
    tex_dir = mesh_dir / "Textures"
    mesh_dir.mkdir(parents=True, exist_ok=True)
    tex_dir.mkdir(parents=True, exist_ok=True)

    j = glb.json
    mesh = j["meshes"][0]
    pos_parts, vec_parts, uv_parts, col_parts, b8_parts, b16_parts, idx_parts = [], [], [], [], [], [], []
    prim_clouds = []
    sections_meta = []
    converted_textures: Dict[Tuple[str, bool, bool], str] = {}
    shared_skin_dds = ""

    vertex_offset = 0
    index_offset = 0

    for pi, prim in enumerate(mesh["primitives"]):
        attrs = prim["attributes"]
        mat_name = j["materials"][prim["material"]]["name"] if "material" in prim else f"Prim{pi}"
        blend_mode, tex_paths = resolve_material_textures(glb_path.parent, mat_name)
        kind = classify_primitive(mat_name, blend_mode)

        raw_pos = glb.accessor(attrs["POSITION"]).astype(np.float32)
        vcount = len(raw_pos)
        pos_cm = raw_pos[:, [0, 2, 1]] * 100.0
        pos_parts.append(pos_cm.astype("<f4"))

        # Normal & Tangent -> Vector.buf (8 bytes: Tangent SNORM4 + Normal SNORM4)
        if "NORMAL" in attrs:
            nrm = glb.accessor(attrs["NORMAL"]).astype(np.float32)[:, [0, 2, 1]]
        else:
            nrm = np.tile(np.array([0.0, 0.0, 1.0], dtype=np.float32), (vcount, 1))
        if "TANGENT" in attrs:
            tan_raw = glb.accessor(attrs["TANGENT"]).astype(np.float32)
            # 交換 Y/Z 軸（行列式 = -1）時，副切線 B = (N × T) * w 需將手性符號 w 取反才會保持原本的副切線方向！
            tan_xyz = tan_raw[:, [0, 2, 1]]
            tan_w = -tan_raw[:, 3:4]
        else:
            tan_xyz = np.tile(np.array([1.0, 0.0, 0.0], dtype=np.float32), (vcount, 1))
            tan_w = np.ones((vcount, 1), dtype=np.float32)
        tan4 = np.round(np.clip(np.hstack([tan_xyz, tan_w]), -1.0, 1.0) * 127.0).astype(np.int8)
        nrm4 = np.round(np.clip(np.hstack([nrm, np.ones((vcount, 1), dtype=np.float32)]), -1.0, 1.0) * 127.0).astype(np.int8)
        vec_parts.append(np.hstack([tan4, nrm4]))

        # Texcoord.buf (stride 16: UV0..UV3 float16)
        uvs = []
        uv0 = glb.accessor(attrs["TEXCOORD_0"]).astype(np.float16) if "TEXCOORD_0" in attrs else np.zeros((vcount, 2), dtype=np.float16)
        for uvi in range(4):
            key = f"TEXCOORD_{uvi}"
            uvs.append(glb.accessor(attrs[key]).astype(np.float16) if key in attrs else uv0)
        uv_parts.append(np.hstack(uvs).astype("<f2"))

        # Color.buf (stride 4: uint8 RGBA)
        col_key = "_UE_COLOR_0" if "_UE_COLOR_0" in attrs else ("COLOR_0" if "COLOR_0" in attrs else "")
        if col_key:
            col = glb.accessor(attrs[col_key])
            if col.dtype != np.uint8:
                col = np.round(np.clip(col, 0.0, 1.0) * 255.0).astype(np.uint8)
            if col.shape[1] == 3:
                col = np.hstack([col, np.full((vcount, 1), 255, dtype=np.uint8)])
        else:
            col = np.full((vcount, 4), 255, dtype=np.uint8)
        col_parts.append(col.astype(np.uint8))

        # Joints & Weights -> 取前 4 大權重並壓縮至局部骨號 0..K-1
        j0 = np.asarray(joint_remap, dtype=np.int32)[glb.accessor(attrs["JOINTS_0"]).astype(np.int32)]
        w0 = glb.accessor(attrs["WEIGHTS_0"]).astype(np.float32)
        if "JOINTS_1" in attrs and "WEIGHTS_1" in attrs:
            j1 = np.asarray(joint_remap, dtype=np.int32)[glb.accessor(attrs["JOINTS_1"]).astype(np.int32)]
            w1 = glb.accessor(attrs["WEIGHTS_1"]).astype(np.float32)
            all_j = np.hstack([j0, j1])
            all_w = np.hstack([w0, w1])
            top4 = np.argsort(-all_w, axis=1)[:, :4]
            rows = np.arange(vcount)[:, None]
            joints4 = all_j[rows, top4]
            weights4 = all_w[rows, top4]
        else:
            joints4, weights4 = j0, w0

        loc_j, u8_w, local_to_skel = _compact_primitive_bones(joints4, weights4, parents)
        b8_parts.append(np.hstack([loc_j, u8_w]))
        z4 = np.zeros((vcount, 4), dtype=np.uint8)
        b16_parts.append(np.hstack([loc_j, z4, u8_w, z4]))

        raw_idx = glb.accessor(prim["indices"]).astype(np.uint32).ravel() + np.uint32(vertex_offset)
        icount = len(raw_idx)
        idx_parts.append(raw_idx.astype("<u4"))
        prim_clouds.append((kind, pos_cm.astype(np.float64), joints4, weights4))

        # 轉換該材質的 PNG 貼圖為 DDS（相同來源 PNG 共用同一份 DDS）
        progress(f"轉換貼圖：{mat_name}（{vcount} 頂點，{len(local_to_skel)} 根驅動骨）…")
        role_dds: Dict[str, str] = {}
        for role, png_path in tex_paths.items():
            srgb = role in ("diffuse", "outline_diffuse", "skin")
            is_normal = (role == "normal")
            # BlendMode == 1 (Alpha 薄紗材質) 在不透明宿主槽位繪製時，若 Alpha 被設為 < 0.33 可能被 clip 掉，保底強制不透明
            force_opaque = (blend_mode == 1 and role in ("diffuse", "outline_diffuse"))
            cache_key = (str(png_path), srgb, force_opaque, is_normal)
            if cache_key not in converted_textures:
                suffix_tag = "_opaque" if force_opaque else ""
                dds_name = f"{png_path.stem}{suffix_tag}.dds"
                png_to_dds(png_path, tex_dir / dds_name, srgb=srgb, force_opaque=force_opaque, is_normal=is_normal)
                converted_textures[cache_key] = dds_name
            role_dds[role] = converted_textures[cache_key]
            if role == "skin" and not shared_skin_dds:
                shared_skin_dds = converted_textures[cache_key]

        sections_meta.append({
            "section": pi,
            "kind": kind,
            "material": mat_name,
            "blend_mode": blend_mode,
            "first_index": index_offset,
            "index_count": icount,
            "vertex_count": vcount,
            "local_to_skeleton": local_to_skel,
            "textures": role_dds,
        })
        vertex_offset += vcount
        index_offset += icount

    return write_character_bundle(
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
        extra_bone_map={"source_glb": str(glb_path)},
        texture_count=len(converted_textures),
        progress=progress,
    )


def switch_character_host(char_id: str, new_host_id: str, skeleton_dir: Path) -> dict:
    """切換已匯入 FModel 角色的場上替換宿主（例如從秧秧改為男漂泊者），無須重新轉檔貼圖與網格。"""
    skeleton_dir = Path(skeleton_dir)
    hosts_cfg = load_hosts(skeleton_dir)
    if new_host_id not in hosts_cfg["hosts"]:
        raise ValueError(f"未知的宿主角色：{new_host_id}")
    host = hosts_cfg["hosts"][new_host_id]

    chars_file = skeleton_dir / "characters.json"
    chars_data = json.loads(chars_file.read_text(encoding="utf-8"))
    char_entry = next(c for c in chars_data["characters"] if c["id"] == char_id)
    if not char_entry.get("custom_mesh"):
        raise ValueError("原生已持有角色不需要切換替換宿主")

    map_path = skeleton_dir / char_entry["bone_map"]
    bone_map = json.loads(map_path.read_text(encoding="utf-8"))
    bone_names = {b["name"] for b in bone_map["bones"]}
    bone_map["host"] = new_host_id
    bone_map["vb0_hash"] = host["vb0_hash"]
    bone_map["cb_hash"] = host["cb_hash"]
    body_anim.write_atomic(map_path, json.dumps(bone_map, ensure_ascii=False, indent=1).encode("utf-8"))

    host_props = [p for p in host.get("props", []) if p["socket_bone"] in bone_names]
    body_anim.write_atomic(
        skeleton_dir / f"{char_id}_bone_map.props.json",
        json.dumps({"props": host_props}, ensure_ascii=False, indent=1).encode("utf-8"),
    )

    char_entry["host"] = new_host_id
    body_anim.write_atomic(chars_file, json.dumps(chars_data, ensure_ascii=False, indent=1).encode("utf-8"))
    return char_entry


def discover_fmodel_exports(exports_root: Path, existing_chars: Optional[List[dict]] = None) -> List[dict]:
    """掃描 FModel Exports 目錄下所有角色主模型（R2T1*Md10011.glb），回傳可供一鍵匯入生成的候選清單。"""
    exports_root = Path(exports_root)
    if not exports_root.is_dir():
        return []
    role_root = exports_root / "Client" / "Content" / "Aki" / "Character" / "Role"
    scan_dir = role_root if role_root.is_dir() else exports_root
    existing_by_id = {c["id"]: c for c in (existing_chars or [])}
    existing_glbs = set()
    for c in (existing_chars or []):
        sdir = Path(c.get("_skeleton_dir", "")) if c.get("_skeleton_dir") else None
        if sdir and (sdir / c["bone_map"]).is_file():
            try:
                src = json.loads((sdir / c["bone_map"]).read_text(encoding="utf-8")).get("source_glb", "")
                if src:
                    existing_glbs.add(str(Path(src).resolve()).lower())
            except Exception:
                pass

    results = []
    for glb in sorted(scan_dir.rglob("R2T1*Md*.glb")):
        if "lod" in glb.stem.lower() or "lod" in glb.parent.name.lower():
            continue
        # 只收完整的主模型 R2T1<名稱>Md<編號>；帶 _Body、_Up1、_Hair1、_SMM 之類後綴的是拆開的部件或特殊用途模型
        m = re.fullmatch(r"R2T1([A-Za-z0-9]+?)Md(\d+)", glb.stem)
        if not m:
            continue
        char_id, display_name = resolve_role_codename(m.group(1), m.group(2))
        resolved_lower = str(glb.resolve()).lower()
        already = (char_id in existing_by_id and existing_by_id[char_id].get("custom_mesh")) or (resolved_lower in existing_glbs)
        results.append({
            "char_id": char_id,
            "name": display_name,
            "glb_path": str(glb.resolve()),
            "imported": bool(already),
        })
    return results


def inspect_export(glb_path: Path) -> dict:
    """匯入前先檢查 FModel 匯出的資料夾是否齊全。
    回傳 {materials: [{name, kind, has_mi, textures: [角色], missing: [角色]}], problems: [給使用者看的句子], fatal: bool}。"""
    glb_path = Path(glb_path)
    report = {"materials": [], "problems": [], "fatal": False}
    try:
        glb = GlbReader(glb_path)
        j = glb.json
        mesh = j["meshes"][0]
    except Exception as error:
        report["problems"].append(f"讀不了這個 .glb：{error}。請確認 FModel 的模型匯出格式選的是 glTF 2.0（binary）。")
        report["fatal"] = True
        return report
    if not j.get("skins"):
        report["problems"].append("這個模型沒有骨架。請匯出角色的 SkeletalMesh（骨架模型），不是 StaticMesh。")
        report["fatal"] = True
    model_dir = glb_path.parent
    seen = set()
    for pi, prim in enumerate(mesh["primitives"]):
        name = j["materials"][prim["material"]]["name"] if "material" in prim else f"Prim{pi}"
        if name in seen:
            continue
        seen.add(name)
        has_mi = (model_dir / f"{name}.json").is_file()
        blend_mode, textures = resolve_material_textures(model_dir, name)
        kind = classify_primitive(name, blend_mode)
        missing = [role for role in ("diffuse", "normal") if role not in textures]
        report["materials"].append({"name": name, "kind": kind, "has_mi": has_mi, "textures": sorted(textures), "missing": missing})
    no_mi = [m["name"] for m in report["materials"] if not m["has_mi"]]
    no_diffuse = [m["name"] for m in report["materials"] if "diffuse" in m["missing"]]
    no_normal = [m["name"] for m in report["materials"] if "normal" in m["missing"] and "diffuse" not in m["missing"]
                 and m["kind"] not in ("bangs", "hair", "face", "eye")]          # 頭髮和臉本來就沒有法線貼圖
    if not any(model_dir.glob("*.png")):
        report["problems"].append("資料夾裡沒有任何 .png 貼圖。請在 FModel 設定把貼圖格式設為 PNG，並勾選匯出模型時一併匯出材質與貼圖。")
    elif no_diffuse:
        report["problems"].append(f"{len(no_diffuse)} 個材質找不到底色貼圖，匯入後這些部位會是單色：" + "、".join(no_diffuse[:6]))
    if no_mi:
        report["problems"].append(f"{len(no_mi)} 個材質沒有對應的 MI_*.json，只能用檔名猜貼圖，部位可能分配錯：" + "、".join(no_mi[:6]))
    if no_normal:
        report["problems"].append(f"{len(no_normal)} 個材質沒有法線貼圖，光影會比較平：" + "、".join(no_normal[:6]))
    return report


# 部位種類決定這塊模型畫在宿主的哪個區段（也就是套用哪一種著色）。使用者可在「部位」視窗改。
PART_KINDS = [("bangs", "瀏海"), ("hair", "頭髮"), ("face", "臉"), ("eye", "眼睛"), ("up", "上身"), ("down", "下身"),
              ("cloth", "衣物／配件"), ("alpha", "半透明（薄紗、羽毛）"), ("star", "星徽（不畫）"), ("hidden", "隱藏（不畫）")]

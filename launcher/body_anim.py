"""
全身動畫烘焙：骨架 FK → 各網格區段的蒙皮矩陣 → 多幀緩衝區與 mod.ini。

座標：遊戲元件空間，Z 向上，單位公分；矩陣為列主序，平移在第 4 欄（與遊戲骨骼緩衝區相同）。

Clip JSON（wuwa-body-animation v1）：
{
  "format": "wuwa-body-animation", "version": 1,
  "name": "...", "fps": 30, "loop": true, "frame_count": N,
  "tracks": {
    "<骨名>": {"rotation": [[x,y,z,w] × N], "translation": [[x,y,z] × N]}   // 兩者皆可省略
  }
}
rotation / translation 都是「相對父骨」的局部值；沒列出的骨頭沿用綁定姿勢的局部值。
"""
from __future__ import annotations

import json
import shutil
import struct
import sys
from pathlib import Path
from typing import Dict, List, Optional

import numpy as np

FORMAT_NAME = "wuwa-body-animation"
ENTRY = struct.Struct("<4f4f4fIfII4f")
ENTRY_DTYPE = np.dtype([("m", "<f4", (12,)), ("bone", "<u4"), ("weight", "<f4"), ("mode", "<u4"), ("anchor", "<u4"), ("pivot", "<f4", (4,))])
MODE_REPLACE = 1
MODE_FOLLOW_ANCHOR = 5
MODE_PROP = 6
MODE_CONST = 7
NO_SLOT = 0xFFFFFFFF
MAX_ENTRIES = 341
MAX_FRAMES = 18000
DRIVEN_PREFIX = "Bip001"   # 由動畫驅動的骨頭；其餘（頭髮、衣襬）視為物理骨，跟隨錨點
MOD_NAME = "WuWaBodyAnim"
ARM_MOD_NAME = "WuWaLoungeArmRaise"
_RES_ROOT = Path(getattr(sys, "_MEIPASS", Path(__file__).resolve().parent.parent))
FACE_SHADER_FILE = _RES_ROOT / "mod" / MOD_NAME / "Shaders" / "FaceMorphOverride.hlsl"


def quat_to_matrix(q: np.ndarray) -> np.ndarray:
    q = np.asarray(q, dtype=np.float64)
    q = q / np.linalg.norm(q, axis=-1, keepdims=True)
    x, y, z, w = q[..., 0], q[..., 1], q[..., 2], q[..., 3]
    m = np.empty(q.shape[:-1] + (3, 3))
    m[..., 0, 0] = 1 - 2 * (y * y + z * z); m[..., 0, 1] = 2 * (x * y - z * w); m[..., 0, 2] = 2 * (x * z + y * w)
    m[..., 1, 0] = 2 * (x * y + z * w); m[..., 1, 1] = 1 - 2 * (x * x + z * z); m[..., 1, 2] = 2 * (y * z - x * w)
    m[..., 2, 0] = 2 * (x * z - y * w); m[..., 2, 1] = 2 * (y * z + x * w); m[..., 2, 2] = 1 - 2 * (x * x + y * y)
    return m


def matrix_to_quat(m: np.ndarray) -> np.ndarray:
    m = np.asarray(m, dtype=np.float64)
    t = m[0, 0] + m[1, 1] + m[2, 2]
    if t > 0:
        s = np.sqrt(t + 1.0) * 2
        q = [(m[2, 1] - m[1, 2]) / s, (m[0, 2] - m[2, 0]) / s, (m[1, 0] - m[0, 1]) / s, 0.25 * s]
    elif m[0, 0] > m[1, 1] and m[0, 0] > m[2, 2]:
        s = np.sqrt(1.0 + m[0, 0] - m[1, 1] - m[2, 2]) * 2
        q = [0.25 * s, (m[0, 1] + m[1, 0]) / s, (m[0, 2] + m[2, 0]) / s, (m[2, 1] - m[1, 2]) / s]
    elif m[1, 1] > m[2, 2]:
        s = np.sqrt(1.0 + m[1, 1] - m[0, 0] - m[2, 2]) * 2
        q = [(m[0, 1] + m[1, 0]) / s, 0.25 * s, (m[1, 2] + m[2, 1]) / s, (m[0, 2] - m[2, 0]) / s]
    else:
        s = np.sqrt(1.0 + m[2, 2] - m[0, 0] - m[1, 1]) * 2
        q = [(m[0, 2] + m[2, 0]) / s, (m[1, 2] + m[2, 1]) / s, 0.25 * s, (m[1, 0] - m[0, 1]) / s]
    return np.array(q)


def axis_angle(axis, degrees: float) -> np.ndarray:
    a = np.asarray(axis, dtype=np.float64); a = a / np.linalg.norm(a)
    r = np.radians(degrees); c, s = np.cos(r), np.sin(r)
    k = np.array([[0, -a[2], a[1]], [a[2], 0, -a[0]], [-a[1], a[0], 0]])
    return np.eye(3) + s * k + (1 - c) * (k @ k)


class Skeleton:
    def __init__(self, bone_map: dict, map_path: Optional[Path] = None):
        bones = bone_map["bones"]
        self.names: List[str] = [b["name"] for b in bones]
        self.parents: List[int] = [b["parent"] for b in bones]
        self.index: Dict[str, int] = {n: i for i, n in enumerate(self.names)}
        n = len(bones)
        self.bind = np.tile(np.eye(4), (n, 1, 1))
        for i, b in enumerate(bones):
            if not b["parent"] < i:
                raise ValueError("骨架順序必須父骨在前")
            self.bind[i, :3, :] = np.array(b["bind_matrix_cm"], dtype=np.float64)
        self.inv_bind = np.linalg.inv(self.bind)
        self.local_bind = np.array([self.bind[i] if p < 0 else np.linalg.inv(self.bind[p]) @ self.bind[i]
                                    for i, p in enumerate(self.parents)])
        self.sections = bone_map["sections"]
        self.vb0_hash = bone_map["vb0_hash"]
        self.custom_mesh = bool(bone_map.get("custom_mesh", False))
        self.host_id: str = bone_map.get("host", "")
        self.shared_skin_dds: str = bone_map.get("shared_skin_dds", "")
        self.mesh_dir: Optional[Path] = None
        if self.custom_mesh and bone_map.get("mesh_dir") and map_path is not None:
            self.mesh_dir = (Path(map_path).parent / bone_map["mesh_dir"]).resolve()
        # 掛件（獨立模型）：[{name, vb0_hash, socket_bone, bone_count}]（自訂網格替換時隱藏宿主個人掛件）
        self.props: List[dict] = []
        if not self.custom_mesh:
            for prop in bone_map.get("props", []):
                socket = self.index[prop["socket_bone"]]
                anchor = socket if self.names[socket].startswith(DRIVEN_PREFIX) else self.anchor_of(socket)
                self.props.append({**prop, "socket": socket, "anchor": anchor})
        # 身體碰撞體（膠囊）：[{bone, a, b, radius}]，a、b 在該骨頭座標裡
        self.colliders: List[dict] = [c for c in bone_map.get("colliders", []) if c["bone"] in self.index]
        self.spring_exclude: set = set()          # 不模擬的物理骨種類，例如 {"chest"}
        self.source_glb: str = bone_map.get("source_glb", "")
        self.anchor_slots: Dict[int, int] = {}
        for prop in self.props:
            self.anchor_slots.setdefault(prop["anchor"], len(self.anchor_slots))

    @classmethod
    def load(cls, path: Path) -> "Skeleton":
        path = Path(path)
        bone_map = json.loads(path.read_text(encoding="utf-8"))
        props = path.with_name(path.stem + ".props.json")   # 手寫的掛件設定，不會被對照表工具覆寫
        if props.is_file():
            bone_map["props"] = json.loads(props.read_text(encoding="utf-8"))["props"]
        colliders = path.with_name(path.stem + ".colliders.json")   # tools/make_colliders.py 產生
        if colliders.is_file():
            bone_map["colliders"] = json.loads(colliders.read_text(encoding="utf-8"))["colliders"]
        return cls(bone_map, map_path=path)

    def anchor_of(self, bone: int) -> int:
        """最近的動畫驅動祖先；沒有則 -1。"""
        p = self.parents[bone]
        while p >= 0 and not self.names[p].startswith(DRIVEN_PREFIX):
            p = self.parents[p]
        return p

    def fk(self, local: np.ndarray) -> np.ndarray:
        """local: (F, N, 4, 4) → 元件空間矩陣 (F, N, 4, 4)。"""
        world = np.empty_like(local)
        for i, p in enumerate(self.parents):
            world[:, i] = local[:, i] if p < 0 else world[:, p] @ local[:, i]
        return world

    def locals_from_clip(self, clip: dict) -> np.ndarray:
        frames = clip["frame_count"]
        local = np.broadcast_to(self.local_bind, (frames,) + self.local_bind.shape).copy()
        for name, track in clip["tracks"].items():
            if name not in self.index:
                continue
            i = self.index[name]
            if track.get("rotation") is not None:
                local[:, i, :3, :3] = quat_to_matrix(np.array(track["rotation"], dtype=np.float64))
            if track.get("translation") is not None:
                local[:, i, :3, 3] = np.array(track["translation"], dtype=np.float64)
        apply_twist_bones(self, local, {n for n, t in clip["tracks"].items() if t.get("rotation") is not None})
        return local

    def skin_matrices(self, clip: dict, spring: bool = True) -> np.ndarray:
        """(F, N, 4, 4)：動畫元件空間矩陣 × 逆綁定矩陣。spring=True 時頭髮衣襬加上離線彈簧擺動。"""
        cache = clip.get("_skin_cache")             # Library 給的快取路徑：頭髮模擬很慢，同一支動畫不用每次重算
        if cache and Path(cache).is_file():
            cached = np.load(cache)
            if cached.shape == (clip["frame_count"], len(self.names), 4, 4):
                return cached.astype(np.float64)
        world = self.fk(self.locals_from_clip(clip))
        if spring and clip["frame_count"] > 1:
            world = simulate_springs(self, world, clip["fps"], clip["loop"])
        skin = world @ self.inv_bind
        if cache:
            Path(cache).parent.mkdir(parents=True, exist_ok=True)
            temporary = Path(str(cache) + ".tmp.npy")
            np.save(temporary, skin.astype(np.float32))
            temporary.replace(cache)
        return skin


# ---------------------------------------------------------------------------------------------
# 扭轉骨：把肢體繞自身長軸的扭轉分攤到沿途的扭轉骨上，避免前臂、上臂、大腿像糖果紙一樣擰在一點。
# 比例依各扭轉骨蒙皮權重在肢段上的位置決定（由模型量得）。
#   counter：驅動骨自己相對父骨的扭轉，靠近根部的扭轉骨要「反轉回去」
#   follow ：末端骨（手、腳）相對肢段的扭轉，沿途的扭轉骨「跟著轉一部分」
# ---------------------------------------------------------------------------------------------
TWIST_RULES = [
    ("counter", "Bip001{s}UpperArm", "Bip001{s}Forearm", [("Bip001{s}UpArmTwist", -0.85), ("Bip001{s}UpArmTwist1", -0.55), ("Bip001{s}UpArmTwist2", -0.30)]),
    ("counter", "Bip001{s}Thigh", "Bip001{s}Calf", [("Bip001{s}ThighTwist", -0.85), ("Bip001{s}ThighTwist1", -0.45)]),
    ("follow", "Bip001{s}Hand", "Bip001{s}Forearm", [("Bip001{s}ForeTwist", 0.50), ("Bip001{s}ForeTwist1", 0.85)]),
    ("follow", "Bip001{s}Foot", "Bip001{s}Calf", [("Bip001_{s}_CalfTwist", 0.50)]),
]


def twist_angle(rot: np.ndarray, axis: np.ndarray) -> np.ndarray:
    """rot: (F, 3, 3)。回傳繞 axis 的扭轉角（弧度，已沿時間展開避免 ±180 度跳變）。"""
    angles = np.empty(len(rot))
    for f in range(len(rot)):
        q = matrix_to_quat(rot[f])
        if q[3] < 0:
            q = -q
        angles[f] = 2.0 * np.arctan2(q[:3] @ axis, q[3])
    return np.unwrap(angles)


def rotations_about(axis: np.ndarray, angles: np.ndarray) -> np.ndarray:
    a = axis / np.linalg.norm(axis)
    k = np.array([[0, -a[2], a[1]], [a[2], 0, -a[0]], [-a[1], a[0], 0]])
    s, c = np.sin(angles)[:, None, None], np.cos(angles)[:, None, None]
    return np.eye(3) + s * k + (1 - c) * (k @ k)


def apply_twist_bones(skeleton: "Skeleton", local: np.ndarray, keyed: set) -> None:
    """就地修改 local (F, N, 4, 4)。clip 已明確給旋轉的扭轉骨不動。"""
    idx = skeleton.index
    bind_rot = skeleton.bind[:, :3, :3]
    for kind, driver_t, other_t, chain_t in TWIST_RULES:
        for s in "LR":
            driver, other = driver_t.format(s=s), other_t.format(s=s)
            chain = [(n.format(s=s), f) for n, f in chain_t if n.format(s=s) in idx and n.format(s=s) not in keyed]
            if driver not in idx or other not in idx or not chain:
                continue
            d, o = idx[driver], idx[other]
            l0 = skeleton.local_bind[d, :3, :3]
            if kind == "counter":                 # 軸：驅動骨指向下一節，在驅動骨自己的座標裡
                segment, axis_world = d, skeleton.bind[o, :3, 3] - skeleton.bind[d, :3, 3]
                axis = bind_rot[d].T @ axis_world
                phi = twist_angle(l0.T @ local[:, d, :3, :3], axis / np.linalg.norm(axis))
            else:                                 # 軸：肢段指向末端骨，在肢段的座標裡
                segment, axis_world = o, skeleton.bind[d, :3, 3] - skeleton.bind[o, :3, 3]
                axis = bind_rot[o].T @ axis_world
                phi = twist_angle(local[:, d, :3, :3] @ l0.T, axis / np.linalg.norm(axis))
            applied = {segment: np.zeros(len(phi))}
            for name, fraction in chain:
                j = idx[name]
                parent = skeleton.parents[j]
                if parent not in applied:
                    continue
                want = fraction * phi
                axis_in_parent = bind_rot[parent].T @ axis_world
                local[:, j, :3, :3] = rotations_about(axis_in_parent, want - applied[parent]) @ skeleton.local_bind[j, :3, :3]
                applied[j] = want


# ---------------------------------------------------------------------------------------------
# 頭髮、衣襬的離線擺動模擬。
# 每根物理骨的「尾端」是一個質點：有慣性和阻尼、長度固定，骨頭轉去對準尾端。受兩種力：
#   形狀力：把尾端拉回相對父骨的靜止位置，維持髮型。越靠髮尾越弱（每深一層乘上 decay）。
#   重力差：父骨傾斜時，把尾端拉向真正的下方。父骨直立時為零，所以靜止站姿不會讓髮型下垂變形。
# 每幀細分成多步，父骨姿勢在兩幀之間內插，快速動作時才不會一頓一頓。
# 動畫是事先知道的，所以烘焙時算好即可。
# 身體以膠囊碰撞體近似（tools/make_colliders.py 從模型量出），尾端落進去就推到表面。
# 參數以 1/30 秒為基準：stiffness、drag 是每 1/30 秒消去的比例；gravity 為公分/秒²。
# ---------------------------------------------------------------------------------------------
SPRING_PARAMS = {
    "hair": {"stiffness": 0.20, "decay": 0.80, "min_stiffness": 0.07, "drag": 0.80, "gravity": 1500.0, "max_angle": 75.0, "thickness": 4.0},   # 頭髮
    "cloth": {"stiffness": 0.25, "decay": 0.75, "min_stiffness": 0.10, "drag": 0.65, "gravity": 800.0, "max_angle": 50.0, "thickness": 0.8},    # 衣襬、掛飾
    # 胸部：遊戲本來就有這組物理骨，不模擬的話整個上身像硬殼。硬、阻尼大、角度小，只留一點延遲和回彈。
    # 2026-12-10：使用者反映太硬，調軟（守岸人 WAVEFILE 實測平均偏轉 2.8 → 5.5 度）。
    "chest": {"stiffness": 0.22, "decay": 1.0, "min_stiffness": 0.22, "drag": 0.55, "gravity": 250.0, "max_angle": 16.0, "thickness": 0.0},
}
SIM_VERSION = 3             # 模擬的算法或參數有改就加一，讓動畫庫的烘焙快取失效
# 短髮束（瀏海、鬢角、後腦短髮）：整束長度低於門檻就不模擬，維持跟著頭走。
# 這些骨頭只有 2～3 公分，頭一移動尾端的落後就相當於很大的角度，模擬出來髮型會塌；
# 不模擬時仍保有遊戲原本的輕微飄動。
SHORT_HAIR_LENGTH = 20.0
# 掛點、臉部與口腔、扭轉骨、肢體肌肉校正輔助骨不當成布料模擬
SPRING_SKIP_WORDS = (
    "Prop", "Root", "Facial", "Face", "Eye",
    "Twist", "Teeth", "Tongue", "Omuscle", "Bake",
    "Bone_Pelvis", "Bone_Clavicle", "Bone_Toe", "Bone_Foot", "Bone_Calf",
)
SPRING_SUBSTEPS = 4
COLLISION_MARGIN = 0.3      # 公分；有效半徑比綁定姿勢的距離再小一點，避免貼著表面抖動
GRAVITY_DIR = np.array([0.0, 0.0, -1.0])


def _blend_matrix(a: np.ndarray, b: np.ndarray, t: float) -> np.ndarray:
    """兩個剛體矩陣之間的近似內插（旋轉線性混合後正交化）。"""
    m = a * (1 - t) + b * t
    x = m[:3, 0] / np.linalg.norm(m[:3, 0])
    y = m[:3, 1] - x * (m[:3, 1] @ x)
    y /= np.linalg.norm(y)
    m[:3, 0], m[:3, 1], m[:3, 2] = x, y, np.cross(x, y)
    return m


def spring_kind(name: str) -> Optional[str]:
    """物理骨的種類：'hair'、'cloth'、'chest'，或 None（不模擬）。各角色命名不一，用關鍵字判斷。"""
    if name.startswith(DRIVEN_PREFIX) or any(word in name for word in SPRING_SKIP_WORDS):
        return None
    if name.startswith("ZSpring_"):
        return "chest" if name.startswith("ZSpring_Spine_") else None
    if "Chest" in name and "Piao" not in name:
        return "chest"
    return "hair" if ("Hair" in name or "Hiar" in name) else "cloth"


def _segment_distance(point: np.ndarray, a: np.ndarray, b: np.ndarray):
    """point 到多條線段 a→b (K, 3) 的距離 (K,) 與線段上的最近點 (K, 3)。"""
    ab = b - a
    t = np.clip(((point - a) * ab).sum(axis=1) / np.maximum((ab * ab).sum(axis=1), 1e-9), 0.0, 1.0)
    nearest = a + ab * t[:, None]
    return np.linalg.norm(point - nearest, axis=1), nearest


def _orthonormalize_batch(mats: np.ndarray) -> None:
    """原地正交化任意維度 (..., 4, 4) 剛體矩陣的前三欄旋轉基底（與 _blend_matrix 數學完全等價）。"""
    x = mats[..., :3, 0]
    x = x / np.maximum(np.linalg.norm(x, axis=-1, keepdims=True), 1e-12)
    y = mats[..., :3, 1]
    y = y - x * np.sum(y * x, axis=-1, keepdims=True)
    y = y / np.maximum(np.linalg.norm(y, axis=-1, keepdims=True), 1e-12)
    z = np.cross(x, y)
    mats[..., :3, 0] = x
    mats[..., :3, 1] = y
    mats[..., :3, 2] = z


def simulate_springs(skeleton: "Skeleton", world: np.ndarray, fps: float, loop: bool, collide: bool = True) -> np.ndarray:
    names, parents = skeleton.names, skeleton.parents
    bones = [i for i, n in enumerate(names)
             if spring_kind(n) and spring_kind(n) not in skeleton.spring_exclude and skeleton.anchor_of(i) >= 0]
    if not bones:
        return world
    rigid = world
    world = world.copy()
    physics = set(bones)
    children = {i: [c for c in bones if parents[c] == i] for i in bones}
    depth = {}
    for i in bones:
        depth[i] = depth[parents[i]] + 1 if parents[i] in physics else 0
    steps = max(1, int(round(SPRING_SUBSTEPS * 30.0 / fps)))
    per = 1.0 / (steps * fps / 30.0)                      # 一小步相當於幾個 1/30 秒
    dt = 1.0 / (fps * steps)

    def reach(i):                                         # 從這根骨頭往下最長還有多長
        return max((np.linalg.norm(skeleton.local_bind[c, :3, 3]) + reach(c) for c in children[i]), default=0.0)

    chain_length = {}
    for i in bones:                                       # bones 依骨架順序，父骨一定先出現
        chain_length[i] = chain_length[parents[i]] if parents[i] in physics else reach(i)
    setup = []
    for i in bones:
        kind = spring_kind(names[i])
        params = SPRING_PARAMS[kind]
        if kind == "hair" and chain_length[i] < SHORT_HAIR_LENGTH:
            continue
        translate_tip = names[i].startswith("ZSpring_Spine_") and not children[i]
        if translate_tip:
            # ZSpring_Spine_* 直接位於胸部表面、沒有中繼根骨：以胸腔內側虛擬支點為軸心擺動，同時帶動位移與角度
            b_pos = skeleton.bind[i, :3, 3]
            p_pos = skeleton.bind[parents[i], :3, 3]
            pivot_world = np.array([0.5 * b_pos[0], p_pos[1], b_pos[2]], dtype=np.float64)
            inv_p = skeleton.inv_bind[parents[i]]
            pivot_local = inv_p[:3, :3] @ pivot_world + inv_p[:3, 3]
            tail = skeleton.bind[i, :3, :3].T @ (b_pos - pivot_world)
        else:
            pivot_local = skeleton.local_bind[i, :3, 3]
            if children[i]:
                tail = np.mean([skeleton.local_bind[c, :3, 3] for c in children[i]], axis=0)
            else:                                         # 末端骨：沿父骨到自己的方向延伸
                tail = skeleton.bind[i, :3, :3].T @ (skeleton.bind[i, :3, 3] - skeleton.bind[parents[i], :3, 3])
        length = max(float(np.linalg.norm(tail)), 3.0)
        tail = tail / np.linalg.norm(tail) if np.linalg.norm(tail) > 1e-6 else np.array([1.0, 0, 0])
        stiffness = max(params["stiffness"] * params["decay"] ** depth[i], params["min_stiffness"])
        setup.append((i, parents[i], skeleton.local_bind[i], pivot_local, tail, length,
                      1 - (1 - stiffness) ** per, (1 - params["drag"]) ** per, params["gravity"] * dt * dt,
                      np.cos(np.radians(params["max_angle"])), np.sin(np.radians(params["max_angle"])),
                      skeleton.bind[parents[i], :3, :3].T @ GRAVITY_DIR, params.get("thickness", 0.0), translate_tip))
    if not setup:
        return world

    # 依拓撲深度分層（同層骨頭彼此獨立，可整層以 NumPy 批次向量化解算）
    setup_by_bone = {item[0]: item for item in setup}
    affected = set(setup_by_bone)
    layer_of: Dict[int, int] = {}
    for j in range(len(names)):
        if j in setup_by_bone or (parents[j] >= 0 and parents[j] in affected):
            affected.add(j)
            p = parents[j]
            layer_of[j] = (layer_of[p] + 1) if p in affected else 0
    all_affected_idx = np.array(sorted(affected), dtype=np.int32)
    driven_parents = np.array(sorted({p for _, p, *_ in setup if p not in affected}), dtype=np.int32)

    capsules = skeleton.colliders if collide else []
    has_caps = bool(capsules)
    pair_radius: Dict[int, np.ndarray] = {}
    mid_radius: Dict[int, np.ndarray] = {}
    if has_caps:
        cap_bone = [skeleton.index[c["bone"]] for c in capsules]
        cap_m = rigid[:, cap_bone]
        cap_a = np.einsum("fkij,kj->fki", cap_m[..., :3, :3], np.array([c["a"] for c in capsules])) + cap_m[..., :3, 3]
        cap_b = np.einsum("fkij,kj->fki", cap_m[..., :3, :3], np.array([c["b"] for c in capsules])) + cap_m[..., :3, 3]
        cap_r = np.array([c["radius"] for c in capsules])
        bind_m = skeleton.bind[cap_bone]
        bind_a = np.einsum("kij,kj->ki", bind_m[:, :3, :3], np.array([c["a"] for c in capsules])) + bind_m[:, :3, 3]
        bind_b = np.einsum("kij,kj->ki", bind_m[:, :3, :3], np.array([c["b"] for c in capsules])) + bind_m[:, :3, 3]
        for i, p, _lb, pivot_local, tail, length, *rest in setup:
            thick = cap_r + rest[-2]
            root = skeleton.bind[p, :3, :3] @ pivot_local + skeleton.bind[p, :3, 3]
            tip = skeleton.bind[i, :3, :3] @ tail * length + root
            pair_radius[i] = np.minimum(thick, np.maximum(_segment_distance(tip, bind_a, bind_b)[0] - COLLISION_MARGIN, 0.0))
            mid_radius[i] = np.minimum(thick, np.maximum(_segment_distance((root + tip) / 2, bind_a, bind_b)[0] - COLLISION_MARGIN, 0.0))

    max_layer = max(layer_of.values())
    layers = []
    for lv in range(max_layer + 1):
        pass_b = np.array([j for j, l in layer_of.items() if l == lv and j not in setup_by_bone], dtype=np.int32)
        pass_p = np.array([parents[j] for j in pass_b], dtype=np.int32) if len(pass_b) else np.empty(0, dtype=np.int32)
        pass_lb = skeleton.local_bind[pass_b] if len(pass_b) else np.empty((0, 4, 4), dtype=np.float64)

        items = [setup_by_bone[j] for j, l in layer_of.items() if l == lv and j in setup_by_bone]
        if items:
            b_idx = np.array([it[0] for it in items], dtype=np.int32)
            p_idx = np.array([it[1] for it in items], dtype=np.int32)
            pr = np.stack([pair_radius[it[0]] for it in items], axis=0) if has_caps else None
            mr = np.stack([mid_radius[it[0]] for it in items], axis=0) if has_caps else None
            cap_cols = np.flatnonzero(np.any((pr > 0.0) | (mr > 0.0), axis=0)) if (pr is not None and mr is not None) else np.empty(0, dtype=np.int32)
            pr_sub = np.ascontiguousarray(pr[:, cap_cols]) if (pr is not None and len(cap_cols)) else None
            mr_sub = np.ascontiguousarray(mr[:, cap_cols]) if (mr is not None and len(cap_cols)) else None
            sim_pack = {
                "b_idx": b_idx,
                "p_idx": p_idx,
                "rows": np.arange(len(items), dtype=np.int32),
                "eye3": np.eye(3, dtype=np.float64)[None, :, :],
                "k_buf": np.zeros((len(items), 3, 3), dtype=np.float64),
                "lb_rot": np.stack([it[2][:3, :3] for it in items], axis=0),
                "pivot_col": np.stack([it[3] for it in items], axis=0)[..., None],
                "tail_col": np.stack([it[4] for it in items], axis=0)[..., None],
                "length": np.array([it[5] for it in items], dtype=np.float64)[:, None],
                "stiff": np.array([it[6] for it in items], dtype=np.float64)[:, None],
                "keep": np.array([it[7] for it in items], dtype=np.float64)[:, None],
                "grav": np.array([it[8] for it in items], dtype=np.float64)[:, None],
                "cos_max": np.array([it[9] for it in items], dtype=np.float64),
                "sin_max": np.array([it[10] for it in items], dtype=np.float64),
                "p_bind_grav_col": np.stack([it[11] for it in items], axis=0)[..., None],
                "trans_tip": np.array([it[13] for it in items], dtype=bool)[:, None],
                "cap_cols": cap_cols,
                "pair_rad": pr_sub,
                "pair_rad_sq": (pr_sub * pr_sub) if pr_sub is not None else None,
                "mid_rad": mr_sub,
                "mid_rad_sq": (mr_sub * mr_sub) if mr_sub is not None else None,
                "cur": None,
                "prev": None,
            }
        else:
            sim_pack = None
        layers.append((pass_b, pass_p, pass_lb, sim_pack))

    frames = world.shape[0]
    if loop:
        # 彈簧阻尼在 ~4 秒（120 幀）內衰減超過 1e-12 已完全收斂，長舞蹈無須空跑整首第一圈
        warmup_n = min(frames, max(int(round(4.0 * fps)), 120))
        f_sched = np.concatenate([np.arange(frames - warmup_n, frames, dtype=np.int32), np.arange(frames, dtype=np.int32)])
        prev_sched = (f_sched - 1) % frames
        if warmup_n == frames:
            prev_sched[0] = f_sched[0]
        record_start = warmup_n
    else:
        f_sched = np.arange(frames, dtype=np.int32)
        prev_sched = np.maximum(f_sched - 1, 0)
        record_start = 0

    state = np.tile(np.eye(4, dtype=np.float64), (len(names), 1, 1))
    t_grid = (np.arange(1, steps + 1, dtype=np.float64) / steps)[None, :, None, None, None]
    t_cap = (np.arange(1, steps + 1, dtype=np.float64) / steps)[None, :, None, None]
    total_sched = len(f_sched)
    chunk_sz = 256

    for c_start in range(0, total_sched, chunk_sz):
        c_end = min(c_start + chunk_sz, total_sched)
        f_c = f_sched[c_start:c_end]
        g_c = prev_sched[c_start:c_end]

        if len(driven_parents):
            da = rigid[g_c][:, None, driven_parents]
            db = rigid[f_c][:, None, driven_parents]
            d_sub = da * (1.0 - t_grid) + db * t_grid
            if steps > 1:
                _orthonormalize_batch(d_sub[:, :-1])
            d_sub[:, -1] = rigid[f_c][:, driven_parents]
        else:
            d_sub = None

        if has_caps:
            sa_sub = cap_a[g_c][:, None] * (1.0 - t_cap) + cap_a[f_c][:, None] * t_cap
            sb_sub = cap_b[g_c][:, None] * (1.0 - t_cap) + cap_b[f_c][:, None] * t_cap

        for ci in range(c_end - c_start):
            for s_idx in range(steps):
                if d_sub is not None:
                    state[driven_parents] = d_sub[ci, s_idx]
                if has_caps:
                    seg_a = sa_sub[ci, s_idx]
                    seg_b = sb_sub[ci, s_idx]
                    ab = seg_b - seg_a
                    inv_ab2 = 1.0 / np.maximum(np.sum(ab * ab, axis=1), 1e-9)

                for pass_b, pass_p, pass_lb, sp in layers:
                    if len(pass_b):
                        state[pass_b] = state[pass_p] @ pass_lb
                    if sp is None:
                        continue
                    p_mat = state[sp["p_idx"]]
                    p_rot = p_mat[:, :3, :3]
                    head = (p_rot @ sp["pivot_col"])[:, :, 0] + p_mat[:, :3, 3]
                    rest_rot = p_rot @ sp["lb_rot"]
                    rest_dir = (rest_rot @ sp["tail_col"])[:, :, 0]
                    len_col = sp["length"]
                    rest_tail = head + rest_dir * len_col
                    if sp["cur"] is None:
                        sp["cur"] = rest_tail.copy()
                        sp["prev"] = rest_tail.copy()
                    cur = sp["cur"]
                    prev = sp["prev"]

                    tilt_g = (p_rot @ sp["p_bind_grav_col"])[:, :, 0]
                    pull = (GRAVITY_DIR[None, :] - tilt_g) * sp["grav"]
                    nxt = cur + (cur - prev) * sp["keep"] + (rest_tail - cur) * sp["stiff"] + pull

                    if has_caps and len(sp["cap_cols"]):
                        cc = sp["cap_cols"]
                        c_seg_a = seg_a[cc]
                        c_ab = ab[cc]
                        c_inv_ab2 = inv_ab2[cc]
                        pr = sp["pair_rad"]
                        pr_sq = sp["pair_rad_sq"]
                        mr = sp["mid_rad"]
                        mr_sq = sp["mid_rad_sq"]
                        rows = sp["rows"]
                        for _ in range(4):
                            moved = False
                            t_seg = np.clip(np.sum((nxt[:, None, :] - c_seg_a[None, :, :]) * c_ab[None, :, :], axis=2) * c_inv_ab2[None, :], 0.0, 1.0)
                            near = c_seg_a[None, :, :] + c_ab[None, :, :] * t_seg[:, :, None]
                            d_vec = nxt[:, None, :] - near
                            dist_sq = np.sum(d_vec * d_vec, axis=2)
                            if np.any(dist_sq < pr_sq):
                                dist = np.sqrt(dist_sq)
                                pen = pr - dist
                                kb = np.argmax(pen, axis=1)
                                b_pen = pen[rows, kb]
                                hit = b_pen > 0.0
                                if np.any(hit):
                                    h_near = near[rows[hit], kb[hit]]
                                    h_dist = dist[rows[hit], kb[hit]][:, None]
                                    h_away = np.where(h_dist > 1e-6, (nxt[hit] - h_near) / np.maximum(h_dist, 1e-6), rest_dir[hit])
                                    off = h_near + h_away * pr[rows[hit], kb[hit]][:, None] - head[hit]
                                    nxt[hit] = head[hit] + off / np.maximum(np.linalg.norm(off, axis=1, keepdims=True), 1e-6) * len_col[hit]
                                    moved = True

                            mid = 0.5 * (head + nxt)
                            t_seg_m = np.clip(np.sum((mid[:, None, :] - c_seg_a[None, :, :]) * c_ab[None, :, :], axis=2) * c_inv_ab2[None, :], 0.0, 1.0)
                            near_m = c_seg_a[None, :, :] + c_ab[None, :, :] * t_seg_m[:, :, None]
                            dm_vec = mid[:, None, :] - near_m
                            dist_m_sq = np.sum(dm_vec * dm_vec, axis=2)
                            if np.any(dist_m_sq < mr_sq):
                                dist_m = np.sqrt(dist_m_sq)
                                pen_m = mr - dist_m
                                kbm = np.argmax(pen_m, axis=1)
                                bm_pen = pen_m[rows, kbm]
                                hit_m = bm_pen > 0.0
                                if np.any(hit_m):
                                    hm_near = near_m[rows[hit_m], kbm[hit_m]]
                                    hm_dist = dist_m[rows[hit_m], kbm[hit_m]][:, None]
                                    hm_away = np.where(hm_dist > 1e-6, (mid[hit_m] - hm_near) / np.maximum(hm_dist, 1e-6), rest_dir[hit_m])
                                    off_m = nxt[hit_m] + hm_away * (2.0 * bm_pen[hit_m][:, None]) - head[hit_m]
                                    nxt[hit_m] = head[hit_m] + off_m / np.maximum(np.linalg.norm(off_m, axis=1, keepdims=True), 1e-6) * len_col[hit_m]
                                    moved = True

                            if not moved:
                                break

                    dir_raw = nxt - head
                    dir_norm = np.linalg.norm(dir_raw, axis=1, keepdims=True)
                    direction = np.where(dir_norm > 1e-6, dir_raw / np.maximum(dir_norm, 1e-6), rest_dir)
                    c = np.sum(direction * rest_dir, axis=1)
                    over = c < sp["cos_max"]
                    if np.any(over):
                        side = direction[over] - rest_dir[over] * c[over, None]
                        sn = np.linalg.norm(side, axis=1, keepdims=True)
                        c_lim = sp["cos_max"][over, None]
                        s_lim = sp["sin_max"][over, None]
                        direction[over] = np.where(sn > 1e-6, rest_dir[over] * c_lim + (side / np.maximum(sn, 1e-6)) * s_lim, rest_dir[over])
                        c[over] = sp["cos_max"][over]

                    prev[:] = cur
                    cur[:] = head + direction * len_col
                    v = np.cross(rest_dir, direction)
                    k_mat = sp["k_buf"]
                    k_mat[:, 0, 1], k_mat[:, 0, 2] = -v[:, 2], v[:, 1]
                    k_mat[:, 1, 0], k_mat[:, 1, 2] = v[:, 2], -v[:, 0]
                    k_mat[:, 2, 0], k_mat[:, 2, 1] = -v[:, 1], v[:, 0]
                    swing = sp["eye3"] + k_mat + (k_mat @ k_mat) / np.maximum(1.0 + c, 1e-6)[:, None, None]
                    b_idx = sp["b_idx"]
                    state[b_idx, :3, :3] = swing @ rest_rot
                    state[b_idx, :3, 3] = np.where(sp["trans_tip"], cur, head)

            sched_pos = c_start + ci
            if sched_pos >= record_start:
                world[f_c[ci], all_affected_idx] = state[all_affected_idx]

    return world


def load_clip(path: Path, skeleton: Optional[Skeleton] = None) -> dict:
    clip = json.loads(Path(path).read_text(encoding="utf-8"))
    return validate_clip(clip, skeleton, default_name=Path(path).stem)


def validate_clip(clip: dict, skeleton: Optional[Skeleton] = None, default_name: str = "clip") -> dict:
    if clip.get("format") != FORMAT_NAME or int(clip.get("version", 0)) != 1:
        raise ValueError(f"不是 {FORMAT_NAME} v1 檔案")
    fps = float(clip.get("fps", 30))
    if not 1 <= fps <= 120:
        raise ValueError("fps 必須在 1 到 120 之間")
    frames = int(clip["frame_count"])
    if not 1 <= frames <= MAX_FRAMES:
        raise ValueError(f"frame_count 必須在 1 到 {MAX_FRAMES} 之間")
    tracks = clip.get("tracks", {})
    for name, track in tracks.items():
        for key, width in (("rotation", 4), ("translation", 3)):
            values = track.get(key)
            if values is None:
                continue
            arr = np.array(values, dtype=np.float64)
            if arr.shape != (frames, width) or not np.isfinite(arr).all():
                raise ValueError(f"{name}.{key} 形狀應為 ({frames}, {width}) 且為有限數值")
            if key == "rotation" and (np.linalg.norm(arr, axis=1) < 1e-6).any():
                raise ValueError(f"{name}.rotation 含零長度四元數")
    unknown = [n for n in tracks if skeleton is not None and n not in skeleton.index]
    out = {"format": FORMAT_NAME, "version": 1, "name": str(clip.get("name", default_name)), "fps": fps,
           "loop": bool(clip.get("loop", True)), "frame_count": frames, "tracks": tracks, "unknown_bones": unknown}
    raw_morphs = clip.get("morphs")
    if isinstance(raw_morphs, dict) and raw_morphs:
        clean_morphs = {}
        for ch, vals in raw_morphs.items():
            arr = np.asarray(vals, dtype=np.float64).ravel()
            if len(arr) == frames and np.isfinite(arr).all():
                clean_morphs[str(ch)] = np.clip(arr, 0.0, 1.0).round(4).tolist()
        if clean_morphs:
            out["morphs"] = clean_morphs
    return out


def section_layout(skeleton: Skeleton, section: dict) -> List[dict]:
    """每個區段的 entry 配置：[{local, bone, mode, anchor_local, source_bone}]，依 local 編號排序。"""
    to_skel = {int(k): int(v) for k, v in section["local_to_skeleton"].items()}
    to_local = {v: k for k, v in to_skel.items()}
    layout = []
    for local, bone in sorted(to_skel.items()):
        entry = {"local": local, "bone": bone, "mode": MODE_REPLACE, "source_bone": bone,
                 "pivot": skeleton.bind[bone, :3, 3],
                 "anchor_local": skeleton.anchor_slots.get(bone, NO_SLOT)}   # 模式 1 的此欄 = 要存原矩陣的槽位
        # 自訂網格替換（FModel 未持有角色）時，cs-cb8 是宿主原本的骨骼而非目標角色骨骼，
        # 因此所有骨頭一律使用 MODE_REPLACE 直接輸出離線物理模擬後的完整蒙皮矩陣。
        if not skeleton.custom_mesh and not skeleton.names[bone].startswith(DRIVEN_PREFIX):
            anchor = skeleton.anchor_of(bone)
            if anchor in to_local:
                # 矩陣用物理骨自己的（離線擺動後的）蒙皮矩陣；靜止時它等於錨點的蒙皮矩陣
                entry.update(mode=MODE_FOLLOW_ANCHOR, anchor_local=to_local[anchor], anchor_bone=anchor)
        layout.append(entry)
    if len(layout) > MAX_ENTRIES:
        raise ValueError(f"區段 {section['section']} 有 {len(layout)} 根骨頭，超過上限 {MAX_ENTRIES}")
    return layout


def pack_section(skin: np.ndarray, layout: List[dict]) -> bytes:
    """skin: (F, N, 4, 4)。回傳逐幀連續排列的 entry 位元組。"""
    rows = skin[:, [e["source_bone"] for e in layout], :3, :].astype(np.float32)  # (F, E, 3, 4)
    frames, count = rows.shape[:2]
    out = np.zeros((frames, count), dtype=ENTRY_DTYPE)
    out["m"] = rows.reshape(frames, count, 12)
    out["pivot"][:, :, :3] = [e["pivot"] for e in layout]
    out["bone"] = [e["local"] for e in layout]
    out["weight"] = 1.0
    out["mode"] = [e["mode"] for e in layout]
    out["anchor"] = [e["anchor_local"] for e in layout]
    assert out.dtype.itemsize == ENTRY.size
    return out.tobytes()


def pack_prop(skeleton: Skeleton, skin: np.ndarray, prop: dict) -> bytes:
    """掛件緩衝區：每幀第 0 筆為 inverse(K)，其後每根掛件骨一筆（錨點目標 × K）。"""
    frames = skin.shape[0]
    count = 1 + int(prop["bone_count"])
    k = skeleton.bind[prop["socket"]]
    out = np.zeros((frames, count), dtype=ENTRY_DTYPE)
    out["m"][:, 0] = np.linalg.inv(k)[:3].reshape(12)
    out["pivot"][:, 1:, :3] = (np.linalg.inv(k) @ skeleton.bind[prop["anchor"], :, 3])[:3]
    out["m"][:, 1:] = (skin[:, prop["anchor"]] @ k)[:, None, :3, :].reshape(frames, 1, 12)
    out["bone"][:, 1:] = np.arange(count - 1)
    out["weight"] = 1.0
    out["mode"][:, 0] = MODE_CONST
    out["mode"][:, 1:] = MODE_PROP
    out["anchor"] = skeleton.anchor_slots[prop["anchor"]]
    return out.tobytes()


def apply_prop_entries(orig: np.ndarray, payload: bytes, count: int, saved_anchor: np.ndarray, frame: int = 0) -> np.ndarray:
    """以 CPU 重現著色器的掛件模式。saved_anchor: 錨點骨的原矩陣 (3, 4)。"""
    def to4(m):
        return np.vstack([m, [0, 0, 0, 1]])
    out = orig.astype(np.float64).copy()
    kinv = to4(np.array(ENTRY.unpack_from(payload, frame * count * ENTRY.size)[:12]).reshape(3, 4))
    for i in range(1, count):
        v = ENTRY.unpack_from(payload, (frame * count + i) * ENTRY.size)
        m = to4(np.array(v[:12]).reshape(3, 4))
        out[v[12]] = (kinv @ np.linalg.inv(to4(saved_anchor)) @ m @ to4(orig[v[12]]))[:3]
    return out


def apply_entries(orig: np.ndarray, payload: bytes, count: int, frame: int = 0) -> np.ndarray:
    """以 CPU 重現著色器對某一幀的處理（不含幀間內插），供測試用。orig: (M, 3, 4)。"""
    out = orig.astype(np.float64).copy()
    def to4(m):
        return np.vstack([m, [0, 0, 0, 1]])
    for i in range(count):
        v = ENTRY.unpack_from(payload, (frame * count + i) * ENTRY.size)
        m, bone, mode, anchor = np.array(v[:12]).reshape(3, 4), v[12], v[14], v[15]
        if mode == MODE_FOLLOW_ANCHOR:
            m = (to4(m) @ np.linalg.inv(to4(orig[anchor])) @ to4(orig[bone]))[:3]
        out[bone] = m
    return out


MOD_INI_HEAD = """; ==============================================================================
; {mod} - 鳴潮全身動畫播放模組（純 DX11 渲染層骨骼緩衝區覆寫）
; TARGET_VB0 = {target_vb0}
; 本檔由 WuWaAnimationImporter 產生，請勿手改；重新烘焙會整份覆寫。
; 動畫：{clip}　幀數：{frames}　fps：{fps}
; F7 = 開關動畫／角色替換　F5 = 從頭播放　Alt+數字鍵盤 1–9 = 動作槽位　Alt+PgDn/PgUp = 下一個／上一個槽位　Alt+↑/↓ = 加減速
; ==============================================================================

namespace = {mod}

[Constants]
global $body_anim_enabled = 1
global $hide_host = 0
global $blend_weight = 1.0
global $override_count = 0
global $anim_frames = {frames}
global $anim_fps = {fps}
global $anim_loop = {loop}
global $anim_start = 0
global $anim_base = 0
global $anim_speed = 1.0
global $anim_slot = 1
global $pose_actor = 0
global $place_right = 0.0
global $place_forward = 0.0
global $place_up = 0.0
global $place_yaw = 0.0
global $active_cb4_patched = 0
global $active_cb3_patched = 0

[KeyToggleBodyAnim_F7]
Key = no_modifiers VK_F7
type = cycle
$body_anim_enabled = 0, 1

; Ctrl+Alt+Insert = 第一人稱零遮擋（隱藏主控網格與武器掛件，生成的角色仍照常顯示）
[KeyToggleHideHost]
Key = CTRL ALT VK_INSERT
type = cycle
$hide_host = 0, 1

[KeyRestartBodyAnim_F5]
Key = no_modifiers VK_F5
run = CommandList_RestartBodyAnim

[CommandList_RestartBodyAnim]
$anim_base = 0
$anim_start = time

; 變速時先把已播放的幀數存進 $anim_base，畫面才不會跳
[KeySpeedUp]
Key = NO_CTRL ALT VK_UP
run = CommandList_SpeedUp

[KeySpeedDown]
Key = NO_CTRL ALT VK_DOWN
run = CommandList_SpeedDown

[CommandList_SpeedUp]
if $anim_speed < 1.95
    $anim_base = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    $anim_start = time
    $anim_speed = $anim_speed + 0.1
endif

[CommandList_SpeedDown]
if $anim_speed > 0.55
    $anim_base = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    $anim_start = time
    $anim_speed = $anim_speed - 0.1
endif

[ResourceActivePose]

[ResourcePatchedBoneRW]
type = RWBuffer
format = R32G32B32A32_FLOAT
array = 1024

[ResourceSavedAnchorsRW]
type = RWBuffer
format = R32G32B32A32_FLOAT
array = 48

[ResourcePatchedBoneCB4]
[ResourcePatchedBoneCB3]
[ResourceOrigCB4]
[ResourceOrigCB3]

[TextureOverride_MarkBoneDataCB]
hash = {cb_hash}
match_priority = 0
filter_index = 3382.7777

"""

MOD_INI_SECTION = """[ResourcePose_Section{sid}]
type = StructuredBuffer
stride = 80
filename = Buffers/Pose_Section{sid}.buf

; {material}
[TextureOverride_Body_Section{sid}]
hash = {vb0}
match_first_index = {first_index}
match_index_count = {index_count}
; @PARTNERS_FULL {sid}
if $hide_host == 1
    handling = skip
else
    if $body_anim_enabled == 1
        $override_count = {count}
        ResourceActivePose = ref ResourcePose_Section{sid}
        run = CommandList_ApplyBodyPose
        post run = CommandList_RestoreBodyCBs
    endif
endif

"""

MOD_INI_PROP = """[ResourcePose_Prop{pid}]
type = StructuredBuffer
stride = 80
filename = Buffers/Pose_Prop{pid}.buf

; 掛件：{name}（掛點 {socket}）
[TextureOverride_Body_Prop{pid}]
hash = {vb0}
if $hide_host == 1
    handling = skip
else
    if $body_anim_enabled == 1
        $override_count = {count}
        ResourceActivePose = ref ResourcePose_Prop{pid}
        run = CommandList_ApplyBodyPose
        post run = CommandList_RestoreBodyCBs
    endif
endif

"""

MOD_INI_TAIL = """[CommandList_ApplyBodyPose]
$active_cb4_patched = 0
$active_cb3_patched = 0
local $bak_x = x
local $bak_y = y
local $bak_y1 = y1
local $bak_z1 = z1
local $bak_w1 = w1
local $bak_x2 = x2
local $bak_y2 = y2
local $bak_z2 = z2
local $bak_w2 = w2
CheckTextureOverride = vs-cb3
CheckTextureOverride = vs-cb4

if vs-cb4 == 3382.7777
    ResourceOrigCB4 = ref vs-cb4
    cs-cb8 = ref vs-cb4
    cs-u0 = ref ResourcePatchedBoneRW
    cs-u1 = ref ResourceSavedAnchorsRW
    cs-t100 = ref ResourceActivePose
    x = $blend_weight
    y = $override_count
    y1 = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    z1 = $anim_frames
    w1 = $anim_loop
    x2 = 0 - $place_right
    y2 = $place_forward
    z2 = $place_up
    w2 = $place_yaw
; @ACTOR_PARAMS
    run = CustomShaderBodyPose
    ResourcePatchedBoneCB4 = copy ResourcePatchedBoneRW
    vs-cb4 = ref ResourcePatchedBoneCB4
    $active_cb4_patched = 1
endif

if vs-cb3 == 3382.7777
    ResourceOrigCB3 = ref vs-cb3
    cs-cb8 = ref vs-cb3
    cs-u0 = ref ResourcePatchedBoneRW
    cs-u1 = ref ResourceSavedAnchorsRW
    cs-t100 = ref ResourceActivePose
    x = $blend_weight
    y = $override_count
    y1 = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    z1 = $anim_frames
    w1 = $anim_loop
    x2 = 0 - $place_right
    y2 = $place_forward
    z2 = $place_up
    w2 = $place_yaw
; @ACTOR_PARAMS
    run = CustomShaderBodyPose
    ResourcePatchedBoneCB3 = copy ResourcePatchedBoneRW
    vs-cb3 = ref ResourcePatchedBoneCB3
    $active_cb3_patched = 1
endif

x = $bak_x
y = $bak_y
y1 = $bak_y1
z1 = $bak_z1
w1 = $bak_w1
x2 = $bak_x2
y2 = $bak_y2
z2 = $bak_z2
w2 = $bak_w2
cs-cb8 = null
cs-u0 = null
cs-u1 = null
cs-t100 = null

[CommandList_RestoreBodyCBs]
if $active_cb4_patched == 1
    vs-cb4 = ref ResourceOrigCB4
    $active_cb4_patched = 0
endif
if $active_cb3_patched == 1
    vs-cb3 = ref ResourceOrigCB3
    $active_cb3_patched = 0
endif

[CustomShaderBodyPose]
cs = Shaders/BodyPoseOverride.hlsl
vs = null
ps = null
hs = null
ds = null
gs = null
dispatch = 1, 1, 1
"""


MOD_INI_CUSTOM_MESH = """[ResourceBypassIB]
[ResourceBypassVB0]
[ResourceBypassVB1]
[ResourceBypassVB2]
[ResourceBypassVB3]
[ResourceBypassVB4]
[ResourceBypassVB6]

[ResourceCustomIndexBuffer]
type = Buffer
format = DXGI_FORMAT_R32_UINT
stride = 12
filename = Meshes/Index.buf

[ResourceCustomPositionBuffer]
type = Buffer
format = DXGI_FORMAT_R32G32B32_FLOAT
stride = 12
filename = Meshes/Position.buf

[ResourceCustomVectorBuffer]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_SNORM
stride = 8
filename = Meshes/Vector.buf

[ResourceCustomTexcoordBuffer]
type = Buffer
format = DXGI_FORMAT_R16G16_FLOAT
stride = 16
filename = Meshes/Texcoord.buf

[ResourceCustomColorBuffer]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_UNORM
stride = 4
filename = Meshes/Color.buf

[ResourceCustomBlendBuffer]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_UINT
stride = {blend_stride}
filename = Meshes/Blend.buf

[CommandList_OverrideCustomMesh]
ResourceBypassIB = ref ib
ResourceBypassVB0 = ref vb0
ResourceBypassVB1 = ref vb1
ResourceBypassVB2 = ref vb2
ResourceBypassVB3 = ref vb3
ResourceBypassVB4 = ref vb4
ResourceBypassVB6 = ref vb6
; @CUSTOM_FACE_MORPH
ib = ResourceCustomIndexBuffer
vb0 = ResourceCustomPositionBuffer
vb1 = ResourceCustomVectorBuffer
vb2 = ResourceCustomTexcoordBuffer
vb3 = ResourceCustomColorBuffer
vb4 = ResourceCustomBlendBuffer
vb6 = null

[CommandList_CleanupCustomMesh]
ib = ref ResourceBypassIB
vb0 = ref ResourceBypassVB0
vb1 = ref ResourceBypassVB1
vb2 = ref ResourceBypassVB2
vb3 = ref ResourceBypassVB3
vb4 = ref ResourceBypassVB4
vb6 = ref ResourceBypassVB6
ResourceBypassIB = null
ResourceBypassVB0 = null
ResourceBypassVB1 = null
ResourceBypassVB2 = null
ResourceBypassVB3 = null
ResourceBypassVB4 = null
ResourceBypassVB6 = null
run = RestoreInitialTextures

"""


def write_atomic(path: Path, payload: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_bytes(payload)
    temporary.replace(path)


def _load_host_profile(skeleton: Skeleton) -> dict:
    candidates = []
    if skeleton.mesh_dir is not None:
        candidates.append(skeleton.mesh_dir.parent.parent / "hosts.json")
    candidates.append(Path(__file__).resolve().parent.parent / "skeletons" / "hosts.json")
    hosts_file = next((p for p in candidates if p.is_file()), None)
    if hosts_file is None:
        raise FileNotFoundError("找不到 skeletons/hosts.json")
    hosts = json.loads(hosts_file.read_text(encoding="utf-8"))["hosts"]
    host_id = skeleton.host_id or "yangyang"
    if host_id not in hosts:
        raise ValueError(f"hosts.json 找不到宿主定義：{host_id}")
    return hosts[host_id]


def _bake_custom_mesh_to_mod(skeleton: Skeleton, skin: np.ndarray, clip: dict, mod_dir: Path, cb_hash: str, mod_name: str) -> dict:
    import face_morph
    import fmodel_char

    if skeleton.mesh_dir is None or not skeleton.mesh_dir.is_dir():
        raise FileNotFoundError(f"找不到自訂角色網格目錄：{skeleton.mesh_dir}")
    host = _load_host_profile(skeleton)
    host_vb0 = host["vb0_hash"]
    blend_stride = int(host["blend_stride"])

    # 清理舊的輸出目錄並複製靜態網格與貼圖
    for sub in ("Buffers", "Meshes", "Textures"):
        if (mod_dir / sub).is_dir():
            shutil.rmtree(mod_dir / sub)
        (mod_dir / sub).mkdir(parents=True, exist_ok=True)

    for buf_name in ("Index.buf", "Position.buf", "Vector.buf", "Texcoord.buf", "Color.buf"):
        shutil.copyfile(skeleton.mesh_dir / buf_name, mod_dir / "Meshes" / buf_name)
    blend_src = "Blend8.buf" if blend_stride == 8 else "Blend16.buf"
    shutil.copyfile(skeleton.mesh_dir / blend_src, mod_dir / "Meshes" / "Blend.buf")

    m_count = face_morph.morph_vertex_count(skeleton.mesh_dir)
    head_text = MOD_INI_HEAD.format(
        mod=mod_name,
        target_vb0=host_vb0,
        clip=clip["name"],
        frames=clip["frame_count"],
        fps=f"{clip['fps']:g}",
        loop=1 if clip["loop"] else 0,
        cb_hash=cb_hash,
    )
    custom_mesh_text = MOD_INI_CUSTOM_MESH.format(blend_stride=blend_stride)
    face_morph_tail = ""
    morph_bytes = 0
    if m_count > 0:
        shutil.copyfile(skeleton.mesh_dir / "MorphIndices.buf", mod_dir / "Meshes" / "MorphIndices.buf")
        shutil.copyfile(skeleton.mesh_dir / "MorphDeltas.buf", mod_dir / "Meshes" / "MorphDeltas.buf")
        if FACE_SHADER_FILE.is_file():
            (mod_dir / "Shaders").mkdir(parents=True, exist_ok=True)
            shutil.copyfile(FACE_SHADER_FILE, mod_dir / "Shaders" / FACE_SHADER_FILE.name)
        m_weights = face_morph.build_morph_weights(
            clip,
            clip["frame_count"],
            clip["fps"],
            auto_blink=True,
            gaze_yaw_deg=clip.get("_gaze_yaw"),
            gentle_smile=float(clip.get("_gentle_smile", 0.0)),
        )
        m_payload = m_weights.tobytes()
        write_atomic(mod_dir / "Buffers" / "Morph_Main.buf", m_payload)
        morph_bytes = len(m_payload)
        pos_floats = int((skeleton.mesh_dir / "Position.buf").stat().st_size // 4)
        dispatch_groups = max(64, (m_count + 63) // 64)
        head_text = head_text.replace("global $pose_actor = 0", "global $pose_actor = 0\nglobal $custom_pos_inited = 0")
        custom_mesh_text = custom_mesh_text.replace(
            "; @CUSTOM_FACE_MORPH",
            "if $custom_pos_inited == 0\n"
            "    ResourceCustomPosRW = copy ResourceCustomPositionBuffer\n"
            "    $custom_pos_inited = 1\n"
            "endif\n"
            "ResourceActiveMorph = ref ResourceMorph_Main\n"
            "run = CommandList_RunCustomFaceMorph",
        )
        face_morph_tail = (
            "\n[ResourceActiveMorph]\n\n"
            "[ResourceCustomBasePosFloat]\ntype = Buffer\nformat = DXGI_FORMAT_R32_FLOAT\nfilename = Meshes/Position.buf\n\n"
            "[ResourceCustomMorphIndices]\ntype = Buffer\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/MorphIndices.buf\n\n"
            "[ResourceCustomMorphDeltas]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Meshes/MorphDeltas.buf\n\n"
            f"[ResourceCustomPosRW]\ntype = RWBuffer\nformat = R32_FLOAT\narray = {pos_floats}\n\n"
            "[ResourceMorph_Main]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Buffers/Morph_Main.buf\n\n"
            "[CommandList_RunCustomFaceMorph]\n"
            "local $bak_mz = z\nlocal $bak_my1 = y1\nlocal $bak_mz1 = z1\nlocal $bak_mw1 = w1\n"
            f"z = {m_count}\n"
            "y1 = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed\n"
            "z1 = $anim_frames\nw1 = $anim_loop\n"
            "cs-u0 = ref ResourceCustomPosRW\n"
            "cs-t101 = ref ResourceCustomBasePosFloat\n"
            "cs-t102 = ref ResourceCustomMorphIndices\n"
            "cs-t103 = ref ResourceCustomMorphDeltas\n"
            "cs-t104 = ref ResourceActiveMorph\n"
            "run = CustomShaderFaceMorph\n"
            "cs-u0 = null\ncs-t101 = null\ncs-t102 = null\ncs-t103 = null\ncs-t104 = null\n"
            "z = $bak_mz\ny1 = $bak_my1\nz1 = $bak_mz1\nw1 = $bak_mw1\n"
            "ResourceCustomPositionBuffer = copy ResourceCustomPosRW\n\n"
            "[CustomShaderFaceMorph]\n"
            "cs = Shaders/FaceMorphOverride.hlsl\n"
            "vs = null\nps = null\nhs = null\nds = null\ngs = null\n"
            f"dispatch = {dispatch_groups}, 1, 1\n"
        )

    routed = fmodel_char.route_primitives_to_host(skeleton.sections, host)
    routed_prims = [p for plist in routed.values() for p in plist]

    ini_parts = [head_text, custom_mesh_text]

    # 貼圖資源去重註冊與複製
    tex_res_map: Dict[str, str] = {}

    def ensure_tex_resource(dds_name: str) -> str:
        if dds_name not in tex_res_map:
            res_name = f"ResourceCustomTex{len(tex_res_map)}"
            src_dds = skeleton.mesh_dir / "Textures" / dds_name
            shutil.copyfile(src_dds, mod_dir / "Textures" / dds_name)
            tex_res_map[dds_name] = res_name
            ini_parts.append(f"[{res_name}]\nfilename = Textures/{dds_name}\n\n")
        return tex_res_map[dds_name]

    shared_skin = host.get("shared_textures", {}).get("skin_ramp")
    shared_skin_res = ""
    if shared_skin:
        skin_dds = skeleton.shared_skin_dds or "_fallback_skin.dds"
        if not (skeleton.mesh_dir / "Textures" / skin_dds).is_file():
            skin_dds = "_fallback_skin.dds"
        shared_skin_res = ensure_tex_resource(skin_dds)
        ini_parts.append(
            f"[Filter_Shared_skin]\nmatch_format = {shared_skin['format']}\nmatch_dhash = {shared_skin['dhash']}\n\n"
        )

    for hsec in host["sections"]:
        hs = hsec["section"]
        for ti, ht in enumerate(hsec.get("textures", [])):
            ini_parts.append(
                f"[Filter_H{hs}_T{ti}_{ht['role']}]\nmatch_format = {ht['format']}\nmatch_dhash = {ht['dhash']}\n\n"
            )

    summary = {
        "clip": clip["name"], "frames": clip["frame_count"], "fps": clip["fps"], "loop": clip["loop"],
        "duration": clip["frame_count"] / clip["fps"], "sections": [], "props": [],
        "morph_vertices": m_count, "morph_bytes": morph_bytes,
    }

    prim_counts: Dict[int, int] = {}
    for prim in routed_prims:
        pid = prim["section"]
        layout = section_layout(skeleton, prim)
        payload = pack_section(skin, layout)
        write_atomic(mod_dir / "Buffers" / f"Pose_Section{pid}.buf", payload)
        prim_counts[pid] = len(layout)
        ini_parts.append(
            f"[ResourcePose_Section{pid}]\ntype = StructuredBuffer\nstride = 80\nfilename = Buffers/Pose_Section{pid}.buf\n\n"
        )
        summary["sections"].append({
            "section": pid, "material": prim["material"], "entries": len(layout), "follow": 0, "bytes": len(payload),
        })

    # 隱藏宿主原本的個人武器與腰間葫蘆
    skip_hashes = list(dict.fromkeys(
        list(host.get("skip_vb0_hashes", [])) + [p["vb0_hash"] for p in host.get("props", [])]
    ))
    for si, shash in enumerate(skip_hashes):
        ini_parts.append(
            f"[TextureOverride_SkipHostAttachment{si}]\nhash = {shash}\nif $body_anim_enabled == 1\n    handling = skip\nendif\n\n"
        )

    # 各宿主區段繪製或隱藏
    for hsec in host["sections"]:
        hs = hsec["section"]
        prims = routed.get(hs, [])
        if not prims:
            ini_parts.append(
                f"; Host Section {hs}: {hsec['material']} (hidden)\n"
                f"[TextureOverride_Body_HostSection{hs}]\n"
                f"hash = {host_vb0}\n"
                f"match_first_index = {hsec['first_index']}\n"
                f"match_index_count = {hsec['index_count']}\n"
                f"if $body_anim_enabled == 1\n"
                f"    handling = skip\n"
                f"; @PARTNERS_FULL {hs}\n"
                f"endif\n\n"
            )
            continue

        lines = [
            f"; Host Section {hs}: {hsec['material']} -> {', '.join(p['material'] for p in prims)}",
            f"[TextureOverride_Body_HostSection{hs}]",
            f"hash = {host_vb0}",
            f"match_first_index = {hsec['first_index']}",
            f"match_index_count = {hsec['index_count']}",
            "if $body_anim_enabled == 1",
            "    handling = skip",
            "    run = SnapshotInitialTextures",
            "    run = CommandList_OverrideCustomMesh",
        ]
        if shared_skin_res:
            lines.append(f"    ps-t[Filter_Shared_skin] = ref {shared_skin_res}")
        lines.append("; @PRIMARY_BEGIN")           # 有「替換角色」時，group_bake 會把這兩個標記換成 if / endif
        for prim in prims:
            pid = prim["section"]
            lines.append(f"    ; Draw {prim['material']}")
            ptex = prim.get("textures", {})
            for ti, ht in enumerate(hsec.get("textures", [])):
                role = ht["role"]
                dds_name = ptex.get(role, f"_fallback_{role}.dds")
                if not (skeleton.mesh_dir / "Textures" / dds_name).is_file():
                    dds_name = f"_fallback_{role}.dds"
                res_name = ensure_tex_resource(dds_name)
                lines.append(f"    ps-t[Filter_H{hs}_T{ti}_{role}] = ref {res_name}")
            lines.append(f"    $override_count = {prim_counts[pid]}")
            lines.append(f"    ResourceActivePose = ref ResourcePose_Section{pid}")
            lines.append("    run = CommandList_ApplyBodyPose")
            lines.append(f"    drawindexed = {prim['index_count']}, {prim['first_index']}, 0")
            lines.append("    run = CommandList_RestoreBodyCBs")
        lines.append("; @PRIMARY_END")
        lines.append(f"; @PARTNERS_INNER {hs}")
        lines.append("    run = CommandList_CleanupCustomMesh")
        lines.append("endif\n\n")
        ini_parts.append("\n".join(lines))

    ini_parts.append(MOD_INI_TAIL)
    if face_morph_tail:
        ini_parts.append(face_morph_tail)
    write_atomic(mod_dir / "mod.ini", "".join(ini_parts).encode("utf-8"))
    return summary


COMPACT_THRESHOLD_FRAMES = 900


def compact_skin_and_clip(skin: np.ndarray, clip: dict, compact: bool = False) -> tuple[np.ndarray, dict]:
    """長動畫（>900 幀，約 30 秒以上）開啟 compact 時以 2 倍步距抽樣至 ~15 fps，由 GPU 做逐幀樞軸正交內插，緩衝區省一半空間。"""
    if not compact or skin.shape[0] <= COMPACT_THRESHOLD_FRAMES or clip["fps"] < 24.0:
        return skin, clip
    stride = 2
    sub = skin[::stride]
    n_sub = int(sub.shape[0])
    slim_clip = {**clip, "frame_count": n_sub, "fps": float(clip["fps"]) / stride}
    if isinstance(clip.get("morphs"), dict):
        slim_clip["morphs"] = {ch: vals[::stride][:n_sub] for ch, vals in clip["morphs"].items()}
    if clip.get("_gaze_yaw") is not None:
        slim_clip["_gaze_yaw"] = np.asarray(clip["_gaze_yaw"])[::stride][:n_sub]
    return sub, slim_clip


def bake_to_mod(skeleton: Skeleton, clip: dict, mod_dir: Path, cb_hash: str, spring: bool = True,
                mod_name: str = MOD_NAME, compact: bool = False) -> dict:
    skin, bake_clip = compact_skin_and_clip(skeleton.skin_matrices(clip, spring=spring), clip, compact=compact)
    mod_dir = Path(mod_dir)
    if skeleton.custom_mesh:
        return _bake_custom_mesh_to_mod(skeleton, skin, bake_clip, mod_dir, cb_hash, mod_name)
    for sub in ("Buffers", "Meshes", "Textures"):
        if (mod_dir / sub).is_dir():
            shutil.rmtree(mod_dir / sub)
    ini = MOD_INI_HEAD.format(mod=mod_name, target_vb0=skeleton.vb0_hash, clip=bake_clip["name"], frames=bake_clip["frame_count"],
                              fps=f"{bake_clip['fps']:g}", loop=1 if bake_clip["loop"] else 0, cb_hash=cb_hash)
    summary = {"clip": bake_clip["name"], "frames": bake_clip["frame_count"], "fps": bake_clip["fps"], "loop": bake_clip["loop"],
               "duration": bake_clip["frame_count"] / bake_clip["fps"], "sections": []}
    for section in skeleton.sections:
        layout = section_layout(skeleton, section)
        payload = pack_section(skin, layout)
        sid = section["section"]
        write_atomic(mod_dir / "Buffers" / f"Pose_Section{sid}.buf", payload)
        ini += MOD_INI_SECTION.format(sid=sid, material=section["material"], vb0=skeleton.vb0_hash,
                                      first_index=section["first_index"], index_count=section["index_count"], count=len(layout))
        summary["sections"].append({"section": sid, "material": section["material"], "entries": len(layout),
                                    "follow": sum(e["mode"] == MODE_FOLLOW_ANCHOR for e in layout), "bytes": len(payload)})
    summary["props"] = []
    for pid, prop in enumerate(skeleton.props):
        payload = pack_prop(skeleton, skin, prop)
        write_atomic(mod_dir / "Buffers" / f"Pose_Prop{pid}.buf", payload)
        ini += MOD_INI_PROP.format(pid=pid, name=prop["name"], socket=prop["socket_bone"], vb0=prop["vb0_hash"],
                                   count=1 + int(prop["bone_count"]))
        summary["props"].append({"name": prop["name"], "anchor": skeleton.names[prop["anchor"]], "bytes": len(payload)})
    write_atomic(mod_dir / "mod.ini", (ini + MOD_INI_TAIL).encode("utf-8"))
    return summary


def _extract_target_vb0(mod_ini: Path) -> str:
    if not mod_ini.is_file():
        return ""
    text = mod_ini.read_text(encoding="utf-8", errors="ignore")
    for line in text.splitlines()[:25]:
        if line.startswith("; TARGET_VB0 ="):
            return line.split("=", 1)[1].strip()
    for line in text.splitlines():
        if line.strip().startswith("hash ="):
            val = line.split("=", 1)[1].strip()
            if val != "f02baf77":
                return val
    return ""


def deploy(mod_dir: Path, mods_root: Path, mod_name: str = MOD_NAME) -> List[str]:
    """複製模組到 WWMI Mods；自動停用攔截同一位場上宿主 vb0 的其他本工具模組以免搶繪製。"""
    notes = []
    mod_dir = Path(mod_dir)
    mods_root = Path(mods_root)
    mods_root.mkdir(parents=True, exist_ok=True)
    arm = mods_root / ARM_MOD_NAME
    if arm.is_dir():
        target = mods_root / ("DISABLED_" + ARM_MOD_NAME)
        if target.exists():
            raise FileExistsError(f"{target} 已存在，請先處理")
        arm.rename(target)
        notes.append(f"已停用舊模組：{arm.name} → {target.name}")

    my_vb0 = _extract_target_vb0(mod_dir / "mod.ini")
    if my_vb0:
        for other in sorted(mods_root.iterdir()):
            if not other.is_dir() or other.name == mod_name or other.name.startswith("DISABLED_"):
                continue
            if not other.name.startswith(MOD_NAME):
                continue
            if _extract_target_vb0(other / "mod.ini") == my_vb0:
                disabled = mods_root / f"DISABLED_{other.name}"
                if disabled.is_dir():
                    shutil.rmtree(disabled)
                other.rename(disabled)
                notes.append(f"已自動停用同宿主模組：{other.name} → {disabled.name}")

    stale_disabled = mods_root / f"DISABLED_{mod_name}"
    if stale_disabled.is_dir():
        shutil.rmtree(stale_disabled)

    dest = mods_root / mod_name
    if dest.is_dir():
        shutil.rmtree(dest)
    shutil.copytree(mod_dir, dest)
    notes.append(f"已部署到 {dest}")
    return notes


MAX_SLOTS = 9

SLOT_KEY_INI = """[KeySlot{slot}]
Key = ALT VK_NUMPAD{slot}
run = CommandList_Slot{slot}

; 槽位 {slot}：{clip}（正在播這個槽位時再按一次 = 停止，回到遊戲原本的樣子）
[CommandList_Slot{slot}]
if $anim_slot == {slot} && $body_anim_enabled == 1
    $body_anim_enabled = 0
else
    run = CommandList_PlaySlot{slot}
endif

[CommandList_PlaySlot{slot}]
$body_anim_enabled = 1
$anim_slot = {slot}
$anim_frames = {frames}
$anim_fps = {fps}
$anim_loop = {loop}
$anim_base = 0
$anim_start = time

"""

SLOT_KEY_PARTNER_ONLY_INI = """[KeySlot{slot}]
Key = ALT VK_NUMPAD{slot}
run = CommandList_Slot{slot}

; 槽位 {slot}：{clip}（主控維持遊戲原動作，僅切換生成／同框角色的動作槽位）
[CommandList_Slot{slot}]
run = CommandList_PlaySlot{slot}

[CommandList_PlaySlot{slot}]
$anim_slot = {slot}
$anim_frames = {frames}
$anim_fps = {fps}
$anim_loop = {loop}
$anim_base = 0
$anim_start = time

"""


def slot_cycle_ini(order):
    """Alt+PgDn / Alt+PgUp：依序切到下一個／上一個槽位（沒有數字鍵盤時用）。"""
    out = []
    for key, vk, step in (("Next", "VK_NEXT", 1), ("Prev", "VK_PRIOR", -1)):
        out += [f"[KeySlot{key}]", f"Key = NO_CTRL ALT {vk}", f"run = CommandList_Slot{key}", "", f"[CommandList_Slot{key}]",
                "local $cur = $anim_slot"]
        for i, slot in enumerate(order):
            out += [f"if $cur == {slot}", f"    run = CommandList_PlaySlot{order[(i + step) % len(order)]}", "endif"]
        out.append("")
    return "\n".join(out) + "\n"



def bake_slots_to_mod(skeleton: Skeleton, clips: Dict[int, dict], mod_dir: Path, cb_hash: str, spring: bool = True,
                      mod_name: str = MOD_NAME, progress=None, compact: bool = False,
                      host_anim_enabled: bool = True) -> dict:
    """一個模組帶多支動作。clips = {槽位 1–9: clip}；編號最小的槽位是載入後的預設動作。
    各槽位的緩衝區配置相同，只是資料不同，遊戲內用 Alt+數字鍵盤切換。"""
    import re
    if not clips or any(not 1 <= k <= MAX_SLOTS for k in clips):
        raise ValueError(f"槽位必須是 1–{MAX_SLOTS}，且至少要有一個")
    mod_dir = Path(mod_dir)
    order = sorted(clips)
    first = order[0]
    if progress:
        progress(f"槽位 {first}：{clips[first]['name']}")
    summary = bake_to_mod(skeleton, clips[first], mod_dir, cb_hash, spring=spring, mod_name=mod_name, compact=compact)
    baked_meta = {first: {"frames": summary["frames"], "fps": summary["fps"], "loop": summary["loop"], "name": clips[first]["name"]}}
    summary["slots"] = {first: clips[first]["name"]}
    ini_path = mod_dir / "mod.ini"
    ini = ini_path.read_text(encoding="utf-8")
    resources = re.findall(r"^\[ResourcePose_(\w+)\]$", ini, flags=re.M)
    has_main_morph = "[ResourceMorph_Main]" in ini
    extra_bytes = int(summary.get("morph_bytes", 0))
    for slot in order[1:]:
        if progress:
            progress(f"槽位 {slot}：{clips[slot]['name']}")
        temp = mod_dir / f"_slot{slot}"
        if temp.is_dir():
            shutil.rmtree(temp)
        sub_sum = bake_to_mod(skeleton, clips[slot], temp, cb_hash, spring=spring, mod_name=mod_name, compact=compact)
        baked_meta[slot] = {"frames": sub_sum["frames"], "fps": sub_sum["fps"], "loop": sub_sum["loop"], "name": clips[slot]["name"]}
        for name in resources:
            target = mod_dir / "Buffers" / f"Pose_{name}_S{slot}.buf"
            (temp / "Buffers" / f"Pose_{name}.buf").replace(target)
            extra_bytes += target.stat().st_size
        if has_main_morph and (temp / "Buffers" / "Morph_Main.buf").is_file():
            m_target = mod_dir / "Buffers" / f"Morph_Main_S{slot}.buf"
            (temp / "Buffers" / "Morph_Main.buf").replace(m_target)
            extra_bytes += m_target.stat().st_size
        shutil.rmtree(temp)
        summary["slots"][slot] = clips[slot]["name"]
    summary["extra_bytes"] = extra_bytes

    def select(match):
        indent, name = match.group(1), match.group(2)
        lines = [match.group(0)]
        for slot in order[1:]:
            lines += [f"{indent}if $anim_slot == {slot}", f"{indent}    ResourceActivePose = ref ResourcePose_{name}_S{slot}", f"{indent}endif"]
        return "\n".join(lines)
    ini = re.sub(r"^([ 	]*)ResourceActivePose = ref ResourcePose_(\w+)$", select, ini, flags=re.M)
    if has_main_morph and len(order) > 1:
        def select_morph(match):
            indent = match.group(1)
            lines = [match.group(0)]
            for slot in order[1:]:
                lines += [f"{indent}if $anim_slot == {slot}", f"{indent}    ResourceActiveMorph = ref ResourceMorph_Main_S{slot}", f"{indent}endif"]
            return "\n".join(lines)
        ini = re.sub(r"^([ 	]*)ResourceActiveMorph = ref ResourceMorph_Main$", select_morph, ini, flags=re.M)
    extra = []
    for slot in order[1:]:
        for name in resources:
            extra.append(f"[ResourcePose_{name}_S{slot}]\ntype = StructuredBuffer\nstride = 80\nfilename = Buffers/Pose_{name}_S{slot}.buf\n\n")
        if has_main_morph:
            extra.append(f"[ResourceMorph_Main_S{slot}]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Buffers/Morph_Main_S{slot}.buf\n\n")
    slot_tpl = SLOT_KEY_INI if host_anim_enabled else SLOT_KEY_PARTNER_ONLY_INI
    for slot in order:
        c = baked_meta[slot]
        extra.append(slot_tpl.format(slot=slot, clip=c["name"], frames=c["frames"], fps=f"{c['fps']:g}", loop=1 if c["loop"] else 0))
    extra.append(slot_cycle_ini(order))
    ini = ini.replace("global $anim_slot = 1", f"global $anim_slot = {first}")
    if not host_anim_enabled:
        ini = ini.replace("global $body_anim_enabled = 1", "global $body_anim_enabled = 0")
    write_atomic(ini_path, (ini + "\n" + "".join(extra)).encode("utf-8"))
    return summary

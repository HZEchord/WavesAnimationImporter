"""
把外部人形骨架的動作重定向到鳴潮骨架，輸出 wuwa-body-animation clip。

做法（與 EndfieldAnimationImporter 的 retarget_frame 相同的思路）：
  1. 骨名對應：只對主幹、四肢、手指。
  2. 以解剖位置算出兩邊的「右／上／前」基準，得到座標轉換 C（可含鏡射，左右手座標系都適用）。
  3. 每根骨頭取「相對靜止姿勢的世界旋轉差」，經 C 轉換後疊在目標綁定姿勢上。
  4. 肢段方向校正：把目標肢段的指向對齊來源肢段的指向，消除 A 字／T 字站姿的差異。
  5. 骨盆位移依腿長比例縮放。
"""
from __future__ import annotations

from typing import Dict, List, Optional

import numpy as np

from body_anim import FORMAT_NAME, Skeleton, matrix_to_quat


def normalize_name(name: str) -> str:
    name = name.split(":")[-1].lower().replace("mixamorig", "")
    return "".join(ch for ch in name if ch.isalnum())


def alias_table() -> Dict[str, List[str]]:
    table = {
        "Bip001Pelvis": ["Hips", "Pelvis", "Bip001 Pelvis"],
        "Bip001Spine": ["Spine", "spine_01", "Bip001 Spine"],
        "Bip001Spine1": ["Spine1", "spine_02", "Chest", "Bip001 Spine1"],
        "Bip001Spine2": ["Spine2", "spine_03", "UpperChest", "Bip001 Spine2"],
        "Bip001Neck": ["Neck", "neck_01", "Bip001 Neck"],
        "Bip001Head": ["Head", "Bip001 Head"],
    }
    limbs = [("Clavicle", ["{long}Shoulder", "Shoulder.{s}", "clavicle_{l}"]),
             ("UpperArm", ["{long}Arm", "UpperArm.{s}", "upperarm_{l}"]),
             ("Forearm", ["{long}ForeArm", "LowerArm.{s}", "lowerarm_{l}"]),
             ("Hand", ["{long}Hand", "Hand.{s}", "hand_{l}"]),
             ("Thigh", ["{long}UpLeg", "UpperLeg.{s}", "thigh_{l}"]),
             ("Calf", ["{long}Leg", "LowerLeg.{s}", "calf_{l}"]),
             ("Foot", ["{long}Foot", "Foot.{s}", "foot_{l}"]),
             ("Toe0", ["{long}ToeBase", "Toe.{s}", "Toes.{s}", "ball_{l}"])]
    fingers = [("Thumb", "thumb"), ("Index", "index"), ("Middle", "middle"), ("Ring", "ring"), ("Pinky", "pinky")]
    for s, long in (("L", "Left"), ("R", "Right")):
        fmt = dict(long=long, s=s, l=s.lower())
        for target, choices in limbs:
            table[f"Bip001{s}{target}"] = [c.format(**fmt) for c in choices] + [f"Bip001 {s} {target}"]
        for digit, (mixamo, ue) in enumerate(fingers):
            for joint in range(3):
                target = f"Bip001{s}Finger{digit}" + (str(joint) if joint else "")
                vrm = ("Little" if mixamo == "Pinky" else mixamo) + ["Proximal", "Intermediate", "Distal"][joint] + "." + s
                table[target] = [f"{long}Hand{mixamo}{joint + 1}", vrm, f"{ue}_0{joint + 1}_{s.lower()}", f"Bip001 {s} Finger{digit}" + (str(joint) if joint else "")]
    # MMD（VMD）骨名
    for target, jp in (("Bip001Pelvis", "下半身"), ("Bip001Spine", "上半身"), ("Bip001Spine1", "上半身2"),
                       ("Bip001Spine2", "上半身3"), ("Bip001Neck", "首"), ("Bip001Head", "頭")):
        table[target].append(jp)
    for s, side in (("L", "左"), ("R", "右")):
        for target, jp in (("Clavicle", "肩"), ("UpperArm", "腕"), ("Forearm", "ひじ"), ("Hand", "手首"),
                           ("Thigh", "足"), ("Calf", "ひざ"), ("Foot", "足首"), ("Toe0", "つま先")):
            table[f"Bip001{s}{target}"].append(side + jp)
        for digit, (jp, digits) in enumerate((("親指", "０１２"), ("人指", "１２３"), ("中指", "１２３"), ("薬指", "１２３"), ("小指", "１２３"))):
            for joint in range(3):
                table[f"Bip001{s}Finger{digit}" + (str(joint) if joint else "")].append(side + jp + digits[joint])
    return table


REQUIRED = ["Bip001Pelvis", "Bip001Head"] + [f"Bip001{s}{n}" for s in "LR" for n in ("UpperArm", "Forearm", "Hand", "Thigh", "Calf", "Foot")]
SEGMENT_CHILD = {f"Bip001{s}{a}": f"Bip001{s}{b}" for s in "LR" for a, b in
                 (("Clavicle", "UpperArm"), ("UpperArm", "Forearm"), ("Forearm", "Hand"), ("Hand", "Finger2"),
                  ("Thigh", "Calf"), ("Calf", "Foot"), ("Foot", "Toe0"))}


class BoneMappingError(ValueError):
    """來源骨架對不上必要的人形骨頭。帶著診斷資料，讓介面可以請使用者手動指定。"""

    def __init__(self, report: dict):
        self.report = report
        super().__init__("來源骨架對不上這些必要的骨頭：" + "、".join(TARGET_LABELS.get(n, n) for n in report["missing"])
                         + "。請手動指定對應的來源骨頭。")


TARGET_LABELS = {"Bip001Pelvis": "骨盆", "Bip001Spine": "腰", "Bip001Spine1": "胸", "Bip001Spine2": "上胸", "Bip001Neck": "脖子", "Bip001Head": "頭"}
for _s, _side in (("L", "左"), ("R", "右")):
    for _n, _label in (("Clavicle", "鎖骨"), ("UpperArm", "上臂"), ("Forearm", "前臂"), ("Hand", "手"), ("Thigh", "大腿"),
                       ("Calf", "小腿"), ("Foot", "腳"), ("Toe0", "腳尖")):
        TARGET_LABELS[f"Bip001{_s}{_n}"] = _side + _label


def diagnose(source_names: List[str], skeleton: Skeleton, overrides: Optional[Dict[str, str]] = None) -> dict:
    """回傳 {mapping: {目標: 來源索引}, mapped: {目標: 來源骨名}, missing: [必要但沒對到的目標], unused: [沒用到的來源骨名]}。"""
    normalized: Dict[str, int] = {}
    for i, name in enumerate(source_names):
        normalized.setdefault(normalize_name(name), i)
    mapping: Dict[str, int] = {}
    for target, choices in alias_table().items():
        if target not in skeleton.index:
            continue
        for choice in choices:
            if normalize_name(choice) in normalized:
                mapping[target] = normalized[normalize_name(choice)]
                break
    for target, source_name in (overrides or {}).items():                 # 使用者手動指定的優先
        if target in skeleton.index and source_name in source_names:
            mapping[target] = source_names.index(source_name)
    used = set(mapping.values())
    return {"mapping": mapping, "mapped": {t: source_names[i] for t, i in mapping.items()},
            "missing": [n for n in REQUIRED if n not in mapping],
            "unused": [n for i, n in enumerate(source_names) if i not in used]}


def map_bones(source_names: List[str], skeleton: Skeleton, overrides: Optional[Dict[str, str]] = None) -> Dict[str, int]:
    """回傳 {目標骨名: 來源骨索引}。對不上必要骨頭時丟出 BoneMappingError。"""
    report = diagnose(source_names, skeleton, overrides)
    if report["missing"]:
        raise BoneMappingError(report)
    return report["mapping"]


def rotation_of(m: np.ndarray) -> np.ndarray:
    """取出 3x3 旋轉（去掉縮放）。m: (..., 4, 4) 或 (..., 3, 3)。"""
    r = m[..., :3, :3]
    return r / np.linalg.norm(r, axis=-2, keepdims=True)


def body_basis(pos: Dict[str, np.ndarray]) -> np.ndarray:
    """欄向量為（右、上、前）的 3x3；前方以腳尖方向決定正負，因此不受座標系手性影響。"""
    right = pos["Bip001RThigh"] - pos["Bip001LThigh"]
    up = pos["Bip001Head"] - pos["Bip001Pelvis"]
    up = up / np.linalg.norm(up)
    right = right - up * (right @ up)
    right = right / np.linalg.norm(right)
    forward = np.cross(right, up)
    hint = None
    if "Bip001LToe0" in pos and "Bip001LFoot" in pos:
        hint = pos["Bip001LToe0"] - pos["Bip001LFoot"]
        hint = hint - up * (hint @ up)
    if hint is not None and np.linalg.norm(hint) > 1e-6 and hint @ forward < 0:
        forward = -forward
    return np.stack([right, up, forward], axis=1)


def shortest_arc(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    """把單位向量 a 轉到 b 的最小旋轉。a, b: (F, 3) → (F, 3, 3)。"""
    v = np.cross(a, b)
    c = np.sum(a * b, axis=-1)
    k = np.zeros(a.shape[:-1] + (3, 3))
    k[..., 0, 1], k[..., 0, 2] = -v[..., 2], v[..., 1]
    k[..., 1, 0], k[..., 1, 2] = v[..., 2], -v[..., 0]
    k[..., 2, 0], k[..., 2, 1] = -v[..., 1], v[..., 0]
    scale = 1.0 / np.maximum(1.0 + c, 1e-6)
    r = np.eye(3) + k + (k @ k) * scale[..., None, None]
    flip = c < -0.9999                      # 幾乎反向：改繞任一垂直軸轉 180 度
    if np.any(flip):
        for idx in np.argwhere(flip):
            axis = np.cross(a[tuple(idx)], [1.0, 0, 0])
            if np.linalg.norm(axis) < 1e-6:
                axis = np.cross(a[tuple(idx)], [0, 1.0, 0])
            axis /= np.linalg.norm(axis)
            r[tuple(idx)] = 2 * np.outer(axis, axis) - np.eye(3)
    return r


def canonical_world_basis(basis: np.ndarray) -> np.ndarray:
    """將角色的解剖（右、上、前）基準對齊至最近的遊戲世界正交座標軸（消除不同角色靜止站姿頭部微傾造成的地面斜率差）。"""
    def snap(v: np.ndarray) -> np.ndarray:
        out = np.zeros(3, dtype=np.float64)
        k = int(np.argmax(np.abs(v)))
        out[k] = 1.0 if v[k] >= 0.0 else -1.0
        return out
    c_up = snap(basis[:, 1])
    r_proj = basis[:, 0] - c_up * (basis[:, 0] @ c_up)
    c_right = snap(r_proj)
    c_fwd = np.cross(c_right, c_up)
    if c_fwd @ basis[:, 2] < 0.0:
        c_fwd = -c_fwd
    return np.stack([c_right, c_up, c_fwd], axis=1)


def leg_height_scale(source: dict, skeleton: Skeleton, overrides: Optional[Dict[str, str]] = None) -> float:
    """回傳目標骨架相對來源骨架的腿長比例（供雙人 1:1 鎖定時，兩人共用同一組世界空間縮放係數）。"""
    names = [str(n) for n in source["names"]]
    rest = np.asarray(source["rest"], dtype=np.float64)
    mapping = map_bones(names, skeleton, overrides)
    tidx = skeleton.index
    tbind_pos = skeleton.bind[:, :3, 3]
    source_basis = body_basis({t: rest[s, :3, 3] for t, s in mapping.items()})
    target_basis = body_basis({t: tbind_pos[tidx[t]] for t in mapping})
    sp, sl, sr = mapping["Bip001Pelvis"], mapping["Bip001LFoot"], mapping["Bip001RFoot"]
    s_up, t_up = source_basis[:, 1], target_basis[:, 1]
    source_leg = (rest[sp, :3, 3] - 0.5 * (rest[sl, :3, 3] + rest[sr, :3, 3])) @ s_up
    target_leg = (tbind_pos[tidx["Bip001Pelvis"]] - 0.5 * (tbind_pos[tidx["Bip001LFoot"]] + tbind_pos[tidx["Bip001RFoot"]])) @ t_up
    return float(target_leg / source_leg)


def retarget(source: dict, skeleton: Skeleton, name: str = "clip", loop: bool = True, in_place: bool = False,
             align_directions: bool = True, overrides: Optional[Dict[str, str]] = None,
             fixed_scale: Optional[float] = None, preserve_origin: bool = False) -> dict:
    """source: {names, parents, rest (N,4,4), frames (F,N,4,4), fps}。回傳 clip dict 與診斷資訊。"""
    names = [str(n) for n in source["names"]]
    rest, frames = np.asarray(source["rest"], dtype=np.float64), np.asarray(source["frames"], dtype=np.float64)
    mapping = map_bones(names, skeleton, overrides)
    F = frames.shape[0]
    tidx = skeleton.index
    tbind_rot = rotation_of(skeleton.bind)
    tbind_pos = skeleton.bind[:, :3, 3]

    source_basis = body_basis({t: rest[s, :3, 3] for t, s in mapping.items()})
    target_basis = body_basis({t: tbind_pos[tidx[t]] for t in mapping})
    conversion = target_basis @ source_basis.T

    # 3. 旋轉差
    world_rot: Dict[int, np.ndarray] = {}
    for target, s in mapping.items():
        delta = rotation_of(frames[:, s]) @ rotation_of(rest[s]).T
        world_rot[tidx[target]] = conversion @ delta @ conversion.T @ tbind_rot[tidx[target]]

    # 4. 肢段方向校正
    if align_directions:
        for target, child in SEGMENT_CHILD.items():
            if target not in mapping or child not in mapping:
                continue
            i, c = tidx[target], tidx[child]
            src = (frames[:, mapping[child], :3, 3] - frames[:, mapping[target], :3, 3]) @ conversion.T
            bind_dir = tbind_pos[c] - tbind_pos[i]
            if np.linalg.norm(bind_dir) < 1e-6 or np.linalg.norm(src, axis=1).min() < 1e-9:
                continue
            observed = (world_rot[i] @ tbind_rot[i].T) @ bind_dir
            src = src / np.linalg.norm(src, axis=1, keepdims=True)
            observed = observed / np.linalg.norm(observed, axis=1, keepdims=True)
            world_rot[i] = shortest_arc(observed, src) @ world_rot[i]

    # 5. 骨盆位移
    sp, sl, sr = mapping["Bip001Pelvis"], mapping["Bip001LFoot"], mapping["Bip001RFoot"]
    s_up, t_up = source_basis[:, 1], target_basis[:, 1]
    source_leg = (rest[sp, :3, 3] - 0.5 * (rest[sl, :3, 3] + rest[sr, :3, 3])) @ s_up
    target_leg = (tbind_pos[tidx["Bip001Pelvis"]] - 0.5 * (tbind_pos[tidx["Bip001LFoot"]] + tbind_pos[tidx["Bip001RFoot"]])) @ t_up
    height_scale = float(fixed_scale) if fixed_scale is not None else (target_leg / source_leg)
    pelvis = frames[:, sp, :3, 3]
    origin_ref = rest[sp, :3, 3] if (preserve_origin and not in_place) else pelvis[0]
    comps = (pelvis - origin_ref) @ source_basis                     # 水平：一般以第一幀為原點，1:1 配對時保留場景原點偏移
    comps[:, 1] = (pelvis - rest[sp, :3, 3]) @ s_up                  # 垂直：以來源靜止高度為基準
    if in_place:
        comps[:, [0, 2]] = 0.0
    disp_basis = canonical_world_basis(target_basis) if (fixed_scale is not None or preserve_origin) else target_basis
    displacement = comps @ disp_basis.T * height_scale

    # FK：依骨架順序求每根骨的世界矩陣，再轉回局部
    n = len(skeleton.names)
    world = np.empty((F, n, 4, 4))
    local = np.broadcast_to(skeleton.local_bind, (F, n, 4, 4)).copy()
    pelvis_index = tidx["Bip001Pelvis"]
    for i, p in enumerate(skeleton.parents):
        w = local[:, i] if p < 0 else world[:, p] @ local[:, i]
        if i in world_rot:
            w = w.copy()
            w[:, :3, :3] = world_rot[i]
            if i == pelvis_index:
                w[:, :3, 3] = tbind_pos[i] + displacement
            if p >= 0:
                local[:, i] = np.linalg.inv(world[:, p]) @ w
            else:
                local[:, i] = w
        world[:, i] = w

    tracks = {}
    for i in sorted(world_rot):
        quats = np.array([matrix_to_quat(local[f, i, :3, :3]) for f in range(F)])
        for f in range(1, F):                                         # 保持四元數符號連續
            if quats[f] @ quats[f - 1] < 0:
                quats[f] = -quats[f]
        track = {"rotation": quats.round(7).tolist()}
        if i == pelvis_index:
            track["translation"] = local[:, i, :3, 3].round(5).tolist()
        tracks[skeleton.names[i]] = track

    clip = {"format": FORMAT_NAME, "version": 1, "name": name, "fps": float(source["fps"]), "loop": bool(loop),
            "frame_count": F, "tracks": tracks}
    info = {"mapped": {t: names[s] for t, s in mapping.items()}, "height_scale": float(height_scale),
            "conversion_det": float(np.linalg.det(conversion)),
            "unmapped_source": [nm for i, nm in enumerate(names) if i not in set(mapping.values())]}
    return clip, info

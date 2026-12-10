"""
雙人互動程序化動作產生器（對標 EndfieldAnimationImporter manager_motion.inc）：
當主控選擇「內建互動姿勢」（正面雙手摟腰、背面雙手摟腰、雙手摸頭、並肩單手攬腰）時，
依據生成角色的目標骨架動作與相對站位矩陣，逐幀解算主控的視線微調與雙臂解析雙骨 IK（UpperArm → Forearm → Hand），
輸出標準 wuwa-body-animation 片段，無需外部雙人配對動作檔即可達成貼合互動。
"""
from __future__ import annotations

from typing import Dict, List, Optional, Tuple
import numpy as np

import body_anim
import group_bake
import retarget


# (顯示名稱, 建議的生成角色站位預設值)
INTERACTION_PRESETS: Dict[str, Tuple[str, Dict[str, float]]] = {
    "front_waist": (
        "🤝 內建互動：正面雙手摟腰",
        {"right": 0.0, "forward": 48.0, "up": 0.0, "yaw": 180.0},
    ),
    "back_waist": (
        "🫂 內建互動：背面雙手摟腰",
        {"right": 0.0, "forward": 44.0, "up": 0.0, "yaw": 0.0},
    ),
    "head_pat": (
        "🫳 內建互動：雙手摸頭",
        {"right": 0.0, "forward": 50.0, "up": 0.0, "yaw": 180.0},
    ),
    "waist_hold": (
        "🕺 內建互動：並肩單手攬腰",
        {"right": 42.0, "forward": 6.0, "up": 0.0, "yaw": 0.0},
    ),
}


def is_pose_token(token: str) -> bool:
    return bool(token and token.startswith("pose:") and token[5:] in INTERACTION_PRESETS)


def pose_action_of(token: str) -> str:
    return token[5:] if is_pose_token(token) else ""


def preset_choices() -> List[dict]:
    return [
        {
            "token": f"pose:{key}",
            "kind": "pose",
            "action": key,
            "label": label,
            "placement": dict(place),
        }
        for key, (label, place) in INTERACTION_PRESETS.items()
    ]


def _safe_norm(v: np.ndarray, eps: float = 1e-8) -> np.ndarray:
    n = np.linalg.norm(v, axis=-1, keepdims=True)
    return v / np.maximum(n, eps)


def _axis_angle_rot(axis: np.ndarray, angle_rad: np.ndarray) -> np.ndarray:
    """Rodrigues 旋轉公式：axis (..., 3) 單位向量, angle_rad (...) -> (..., 3, 3)。"""
    axis = _safe_norm(axis)
    c = np.cos(angle_rad)[..., None, None]
    s = np.sin(angle_rad)[..., None, None]
    kx, ky, kz = axis[..., 0], axis[..., 1], axis[..., 2]
    k = np.zeros(axis.shape[:-1] + (3, 3), dtype=np.float64)
    k[..., 0, 1], k[..., 0, 2] = -kz, ky
    k[..., 1, 0], k[..., 1, 2] = kz, -kx
    k[..., 2, 0], k[..., 2, 1] = -ky, kx
    eye = np.broadcast_to(np.eye(3, dtype=np.float64), k.shape)
    outer = axis[..., :, None] * axis[..., None, :]
    return eye * c + k * s + outer * (1.0 - c)


def _dynamic_actor_axes(world_pos: np.ndarray, sk: body_anim.Skeleton) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
    """從逐幀世界座標 (F, N, 3) 計算角色的動態 (right, up, forward)，各為 (F, 3) 單位向量。"""
    idx = sk.index
    up = _safe_norm(world_pos[:, idx["Bip001Head"]] - world_pos[:, idx["Bip001Pelvis"]])
    right_raw = world_pos[:, idx["Bip001RThigh"]] - world_pos[:, idx["Bip001LThigh"]]
    right = _safe_norm(right_raw - up * np.sum(right_raw * up, axis=-1, keepdims=True))
    fwd = _safe_norm(np.cross(right, up))
    if "Bip001LToe0" in idx and "Bip001LFoot" in idx:
        toe = world_pos[:, idx["Bip001LToe0"]] - world_pos[:, idx["Bip001LFoot"]]
        toe = toe - up * np.sum(toe * up, axis=-1, keepdims=True)
        # 用多數幀腳尖朝向校正前後正負
        if float(np.median(np.sum(toe * fwd, axis=-1))) < 0.0:
            fwd = -fwd
    return right, up, fwd


def _solve_two_bone_arm(
    world: np.ndarray,
    local: np.ndarray,
    host_sk: body_anim.Skeleton,
    side: str,
    wrist_target: np.ndarray,
    wrap_dir: Optional[np.ndarray],
    h_right: np.ndarray,
    h_up: np.ndarray,
    h_fwd: np.ndarray,
) -> List[int]:
    """對單側手臂（side='L' 或 'R'）逐幀解算鎖骨微調 + UpperArm/Forearm 雙骨解析 IK + 手掌朝向。
    直接更新 world 與 local，並回傳修改過的骨骼索引清單。"""
    idx = host_sk.index
    u_name, f_name, h_name = f"Bip001{side}UpperArm", f"Bip001{side}Forearm", f"Bip001{side}Hand"
    if u_name not in idx or f_name not in idx or h_name not in idx:
        return []
    u_i, f_i, h_i = idx[u_name], idx[f_name], idx[h_name]
    c_name = f"Bip001{side}Clavicle"
    modified: List[int] = []
    F = world.shape[0]
    side_sign = 1.0 if side == "R" else -1.0

    # 1. 鎖骨小幅跟隨（最多約 10 度），讓抬手摸頭或伸手摟腰更自然不聳肩僵硬
    if c_name in idx:
        c_i = idx[c_name]
        p_c = host_sk.parents[c_i]
        w_c0 = local[:, c_i] if p_c < 0 else world[:, p_c] @ local[:, c_i]
        w_u_pre = w_c0 @ host_sk.local_bind[u_i]
        c_pos = w_c0[:, :3, 3]
        orig_cu = _safe_norm(w_u_pre[:, :3, 3] - c_pos)
        to_tgt = _safe_norm(wrist_target - c_pos)
        # 僅混合 18% 方向變化，避免肩膀變形
        blended_cu = _safe_norm(orig_cu * 0.82 + to_tgt * 0.18)
        r_clav_delta = retarget.shortest_arc(orig_cu, blended_cu)
        w_c = w_c0.copy()
        w_c[:, :3, :3] = r_clav_delta @ w_c0[:, :3, :3]
        world[:, c_i] = w_c
        local[:, c_i] = np.linalg.inv(world[:, p_c]) @ w_c if p_c >= 0 else w_c
        modified.append(c_i)

    # 2. 取得目前肩膀基準下的手臂綁定延伸位置 S, E0, W0
    p_u = host_sk.parents[u_i]
    w_u0 = host_sk.local_bind[u_i][None].repeat(F, axis=0) if p_u < 0 else world[:, p_u] @ host_sk.local_bind[u_i]
    w_f0 = w_u0 @ host_sk.local_bind[f_i]
    w_h0 = w_f0 @ host_sk.local_bind[h_i]

    S = w_u0[:, :3, 3]
    E0 = w_f0[:, :3, 3]
    W0 = w_h0[:, :3, 3]
    v1_0 = E0 - S
    v2_0 = W0 - E0
    L1 = float(np.mean(np.linalg.norm(v1_0, axis=-1)))
    L2 = float(np.mean(np.linalg.norm(v2_0, axis=-1)))

    # 3. 限制肩腕距離於可達範圍 [|L1 - L2| + 1.2cm, L1 + L2 - 1.2cm]，絕不拉長肢段或完全打直奇異化
    diff = wrist_target - S
    d_raw = np.linalg.norm(diff, axis=-1, keepdims=True)
    min_d = abs(L1 - L2) + 1.2
    max_d = max(min_d + 0.5, L1 + L2 - 1.2)
    d = np.clip(d_raw, min_d, max_d)
    dir_st = diff / np.maximum(d_raw, 1e-6)
    W_tgt = S + dir_st * d

    # 餘弦定理求肩關節彎曲角 alpha
    cos_alpha = np.clip((L1 * L1 + d[:, 0] ** 2 - L2 * L2) / np.maximum(2.0 * L1 * d[:, 0], 1e-6), -1.0, 1.0)
    sin_alpha = np.sqrt(np.maximum(0.0, 1.0 - cos_alpha ** 2))

    # 手肘極向量（自然朝外微下微後，避免手肘反折）
    pole_hint = (side_sign * 0.38 * h_right - 0.52 * h_fwd - 0.76 * h_up)[None, :]
    pole_perp = pole_hint - dir_st * np.sum(pole_hint * dir_st, axis=-1, keepdims=True)
    degen = np.linalg.norm(pole_perp, axis=-1) < 1e-4
    if np.any(degen):
        alt = (-h_fwd)[None, :]
        pole_perp[degen] = (alt - dir_st * np.sum(alt * dir_st, axis=-1, keepdims=True))[degen]
    pole_perp = _safe_norm(pole_perp)

    E_tgt = S + dir_st * (L1 * cos_alpha)[:, None] + pole_perp * (L1 * sin_alpha)[:, None]

    # 4. 解算 UpperArm 世界旋轉並更新
    r_delta1 = retarget.shortest_arc(_safe_norm(v1_0), _safe_norm(E_tgt - S))
    w_u = w_u0.copy()
    w_u[:, :3, :3] = r_delta1 @ w_u0[:, :3, :3]
    world[:, u_i] = w_u
    local[:, u_i] = np.linalg.inv(world[:, p_u]) @ w_u if p_u >= 0 else w_u
    modified.append(u_i)

    # 5. 解算 Forearm 世界旋轉並更新
    w_f_pre = w_u @ host_sk.local_bind[f_i]
    w_h_pre = w_f_pre @ host_sk.local_bind[h_i]
    v2_pre = w_h_pre[:, :3, 3] - w_f_pre[:, :3, 3]
    r_delta2 = retarget.shortest_arc(_safe_norm(v2_pre), _safe_norm(W_tgt - w_f_pre[:, :3, 3]))
    w_f = w_f_pre.copy()
    w_f[:, :3, :3] = r_delta2 @ w_f_pre[:, :3, :3]
    world[:, f_i] = w_f
    local[:, f_i] = np.linalg.inv(w_u) @ w_f
    modified.append(f_i)

    # 6. 解算 Hand 朝向（以中指根部指向柔順對齊環抱／撫摸方向，保留手腕自然角度）
    w_h_after = w_f @ host_sk.local_bind[h_i]
    mid_name = f"Bip001{side}Finger2"
    if wrap_dir is not None and mid_name in idx:
        m_i = idx[mid_name]
        w_m_after = w_h_after @ host_sk.local_bind[m_i]
        cur_fdir = _safe_norm(w_m_after[:, :3, 3] - w_h_after[:, :3, 3])
        want_fdir = _safe_norm(cur_fdir * 0.45 + _safe_norm(wrap_dir) * 0.55)
        r_hand_delta = retarget.shortest_arc(cur_fdir, want_fdir)
        w_h = w_h_after.copy()
        w_h[:, :3, :3] = r_hand_delta @ w_h_after[:, :3, :3]
    else:
        w_h = w_h_after.copy()
    world[:, h_i] = w_h
    local[:, h_i] = np.linalg.inv(w_f) @ w_h
    modified.append(h_i)

    return modified


def generate_host_interaction_clip(
    host_sk: body_anim.Skeleton,
    partner_sk: body_anim.Skeleton,
    partner_clip: dict,
    action: str,
    placement: dict,
    contact_offset_cm: Tuple[float, float, float] = (0.0, 0.0, 0.0),
) -> dict:
    """根據夥伴的動畫片段與舞台站位，產生主控（男漂泊者等）的對應雙手互動動畫片段。
    contact_offset_cm = (左右往右+, 前後往前+, 上下往上+) 公分微調。"""
    if action not in INTERACTION_PRESETS:
        raise ValueError(f"不支援的內建互動姿勢：{action}")

    p_world_local = partner_sk.fk(partner_sk.locals_from_clip(partner_clip))
    F = int(p_world_local.shape[0])
    fps = float(partner_clip.get("fps", 30.0))
    loop = bool(partner_clip.get("loop", True))

    P = group_bake.placement_matrix(
        right_cm=float(placement.get("right", 0.0)),
        forward_cm=float(placement.get("forward", 48.0)),
        up_cm=float(placement.get("up", 0.0)),
        yaw_deg=float(placement.get("yaw", 180.0)),
    )
    pw = np.einsum("ij,fnjk->fnik", P, p_world_local)
    p_pos = pw[:, :, :3, 3]
    p_idx = partner_sk.index

    # 主控與夥伴各自的身體軸向
    h_bind_pos = {name: host_sk.bind[i, :3, 3] for name, i in host_sk.index.items()}
    h_basis = retarget.body_basis(h_bind_pos)
    h_right, h_up, h_fwd = h_basis[:, 0], h_basis[:, 1], h_basis[:, 2]

    p_right, p_up, p_fwd = _dynamic_actor_axes(p_pos, partner_sk)
    # 讓橫向軸 lat 始終與主控的「右方」同側，確保主控左手對左、右手對右絕不交叉打結
    same_side = (np.sum(p_right * h_right[None, :], axis=-1, keepdims=True) >= 0.0)
    lat = np.where(same_side, p_right, -p_right)

    off_r, off_f, off_u = (float(contact_offset_cm[0]), float(contact_offset_cm[1]), float(contact_offset_cm[2]))
    user_offset = off_r * h_right + off_f * h_fwd + off_u * h_up

    p_pelvis = p_pos[:, p_idx["Bip001Pelvis"]]
    p_spine_key = "Bip001Spine1" if "Bip001Spine1" in p_idx else "Bip001Spine"
    p_spine = p_pos[:, p_idx[p_spine_key]]
    p_head = p_pos[:, p_idx["Bip001Head"]]

    # 初始化主控骨架為綁定站姿，並加入極輕微的自然呼吸起伏避免全身死板
    n_bones = len(host_sk.names)
    local = np.broadcast_to(host_sk.local_bind, (F, n_bones, 4, 4)).copy()
    world = host_sk.fk(local)
    modified_set = set()

    h_idx = host_sk.index
    t_sec = np.arange(F, dtype=np.float64) / max(fps, 1.0)
    breath = np.sin(2.0 * np.pi * 0.35 * t_sec) * np.radians(1.1)

    # 上半身微傾與視線自然看向夥伴頭部
    for bone_name, look_weight, pitch_bias_deg in (
        ("Bip001Spine1", 0.12, 1.5),
        ("Bip001Neck", 0.22, 0.0),
        ("Bip001Head", 0.38, 0.0),
    ):
        if bone_name not in h_idx:
            continue
        bi = h_idx[bone_name]
        pb = host_sk.parents[bi]
        w0 = local[:, bi] if pb < 0 else world[:, pb] @ local[:, bi]
        look_vec = p_head - w0[:, :3, 3]
        look_dir = _safe_norm(look_vec)
        # 限制視線偏移在合理錐角內，避免夥伴繞到背後時脖子扭轉 180 度
        clamped_dir = _safe_norm(
            h_fwd[None, :] * 0.65
            + h_right[None, :] * np.clip(np.sum(look_dir * h_right[None, :], axis=-1, keepdims=True), -0.45, 0.45)
            + h_up[None, :] * np.clip(np.sum(look_dir * h_up[None, :], axis=-1, keepdims=True), -0.38, 0.38)
        )
        blend_dir = _safe_norm(h_fwd[None, :] * (1.0 - look_weight) + clamped_dir * look_weight)
        r_look = retarget.shortest_arc(np.broadcast_to(h_fwd, (F, 3)), blend_dir)
        if bone_name == "Bip001Spine1":
            r_breath = _axis_angle_rot(np.broadcast_to(h_right, (F, 3)), breath + np.radians(pitch_bias_deg))
            r_look = r_breath @ r_look
        w_new = w0.copy()
        w_new[:, :3, :3] = r_look @ w0[:, :3, :3]
        world[:, bi] = w_new
        local[:, bi] = np.linalg.inv(world[:, pb]) @ w_new if pb >= 0 else w_new
        modified_set.add(bi)
        # 同步重算此骨之後的子骨骼世界矩陣，供後續肩膀與雙臂 IK 使用精確座標
        for ci in range(bi + 1, n_bones):
            pci = host_sk.parents[ci]
            world[:, ci] = local[:, ci] if pci < 0 else world[:, pci] @ local[:, ci]

    waist_center = p_pelvis + 0.46 * (p_spine - p_pelvis)
    target_L: Optional[np.ndarray] = None
    target_R: Optional[np.ndarray] = None
    wrap_L: Optional[np.ndarray] = None
    wrap_R: Optional[np.ndarray] = None

    if action == "front_waist":
        target_L = waist_center - 13.0 * lat - 4.5 * h_fwd[None, :] + user_offset[None, :]
        target_R = waist_center + 13.0 * lat - 4.5 * h_fwd[None, :] + user_offset[None, :]
        wrap_L = _safe_norm(h_fwd[None, :] * 0.65 + lat * 0.75)
        wrap_R = _safe_norm(h_fwd[None, :] * 0.65 - lat * 0.75)
    elif action == "back_waist":
        target_L = waist_center - 11.5 * lat + 7.5 * p_fwd + user_offset[None, :]
        target_R = waist_center + 11.5 * lat + 7.5 * p_fwd + user_offset[None, :]
        wrap_L = _safe_norm(lat * 0.85 - p_fwd * 0.45)
        wrap_R = _safe_norm(-lat * 0.85 - p_fwd * 0.45)
    elif action == "head_pat":
        head_top = p_head + 13.5 * p_up
        pat_wave = (1.6 * np.sin(2.0 * np.pi * 1.35 * t_sec))[:, None] * h_up[None, :]
        target_L = head_top - 8.5 * lat - 3.0 * h_fwd[None, :] - 2.0 * p_up + user_offset[None, :]
        target_R = head_top + 6.0 * lat - 2.0 * h_fwd[None, :] + pat_wave + user_offset[None, :]
        wrap_L = _safe_norm(h_fwd[None, :] * 0.6 + lat * 0.5 - h_up[None, :] * 0.5)
        wrap_R = _safe_norm(h_fwd[None, :] * 0.75 - lat * 0.35 - h_up[None, :] * 0.4)
    elif action == "waist_hold":
        h_pelvis = host_sk.bind[h_idx["Bip001Pelvis"], :3, 3]
        partner_on_right = float(np.mean(p_pelvis - h_pelvis[None, :], axis=0) @ h_right) >= 0.0
        if partner_on_right:
            target_R = waist_center + 11.5 * lat - 3.0 * p_fwd + user_offset[None, :]
            wrap_R = _safe_norm(-lat * 0.75 + p_fwd * 0.65)
        else:
            target_L = waist_center - 11.5 * lat - 3.0 * p_fwd + user_offset[None, :]
            wrap_L = _safe_norm(lat * 0.75 + p_fwd * 0.65)

    if target_L is not None:
        modified_set.update(_solve_two_bone_arm(world, local, host_sk, "L", target_L, wrap_L, h_right, h_up, h_fwd))
    if target_R is not None:
        modified_set.update(_solve_two_bone_arm(world, local, host_sk, "R", target_R, wrap_R, h_right, h_up, h_fwd))

    tracks: Dict[str, dict] = {}
    for bi in sorted(modified_set):
        quats = np.array([body_anim.matrix_to_quat(local[f, bi, :3, :3]) for f in range(F)], dtype=np.float64)
        for f in range(1, F):
            if quats[f] @ quats[f - 1] < 0.0:
                quats[f] = -quats[f]
        tracks[host_sk.names[bi]] = {"rotation": quats.round(7).tolist()}

    label = INTERACTION_PRESETS[action][0]
    return {
        "format": body_anim.FORMAT_NAME,
        "version": 1,
        "name": label,
        "fps": fps,
        "loop": loop,
        "frame_count": F,
        "tracks": tracks,
    }

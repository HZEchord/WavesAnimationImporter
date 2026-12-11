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
    "hold_hands": (
        "👫 內建互動：並肩十指牽手",
        {"right": 48.0, "forward": 4.0, "up": 0.0, "yaw": 0.0},
    ),
    "double_hand_hold": (
        "💞 內建互動：面對面雙手牽手",
        {"right": 0.0, "forward": 46.0, "up": 0.0, "yaw": 180.0},
    ),
    "cheek_cup": (
        "🥰 內建互動：單手溫柔捧臉",
        {"right": 0.0, "forward": 46.0, "up": 0.0, "yaw": 180.0},
    ),
    "dance_frame": (
        "💃 內建互動：雙人舞扶腰牽手",
        {"right": 0.0, "forward": 48.0, "up": 0.0, "yaw": 180.0},
    ),
    "kabedon": (
        "🧱 內建互動：單手壁咚凝視",
        {"right": 0.0, "forward": 45.0, "up": 0.0, "yaw": 180.0},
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
    spine_pitch_deg = 1.5
    head_look_w = 0.38
    if action in ("double_hand_hold", "cheek_cup"):
        spine_pitch_deg = 3.8
        head_look_w = 0.45
    elif action == "kabedon":
        spine_pitch_deg = 6.2
        head_look_w = 0.52

    for bone_name, look_weight, pitch_bias_deg in (
        ("Bip001Spine1", 0.12, spine_pitch_deg),
        ("Bip001Neck", 0.22, 0.0),
        ("Bip001Head", head_look_w, 0.0),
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
    elif action == "hold_hands":
        h_pelvis = host_sk.bind[h_idx["Bip001Pelvis"], :3, 3]
        partner_on_right = float(np.mean(p_pelvis - h_pelvis[None, :], axis=0) @ h_right) >= 0.0
        p_lh = p_pos[:, p_idx["Bip001LHand"]] if "Bip001LHand" in p_idx else (waist_center - 16.0 * p_right)
        p_rh = p_pos[:, p_idx["Bip001RHand"]] if "Bip001RHand" in p_idx else (waist_center + 16.0 * p_right)
        # 挑夥伴離主控較近的那隻手牽住
        d_l = float(np.mean(np.linalg.norm(p_lh - h_pelvis[None, :], axis=-1)))
        d_r = float(np.mean(np.linalg.norm(p_rh - h_pelvis[None, :], axis=-1)))
        near_hand = p_lh if d_l <= d_r else p_rh
        sway = (0.9 * np.sin(2.0 * np.pi * 0.45 * t_sec))[:, None] * h_fwd[None, :]
        if partner_on_right:
            target_R = near_hand - 2.2 * lat + 1.2 * p_up + sway + user_offset[None, :]
            wrap_R = _safe_norm(lat * 0.65 - h_up[None, :] * 0.55 + h_fwd[None, :] * 0.35)
        else:
            target_L = near_hand + 2.2 * lat + 1.2 * p_up + sway + user_offset[None, :]
            wrap_L = _safe_norm(-lat * 0.65 - h_up[None, :] * 0.55 + h_fwd[None, :] * 0.35)
    elif action == "double_hand_hold":
        p_lh = p_pos[:, p_idx["Bip001LHand"]] if "Bip001LHand" in p_idx else (waist_center - 16.0 * p_right)
        p_rh = p_pos[:, p_idx["Bip001RHand"]] if "Bip001RHand" in p_idx else (waist_center + 16.0 * p_right)
        # 依主控左右側配對夥伴的雙手，絕不交叉打結；若夥伴手垂太低則微提至舒適牽手高度
        lh_side = float(np.mean(p_lh - p_pelvis, axis=0) @ h_right)
        rh_side = float(np.mean(p_rh - p_pelvis, axis=0) @ h_right)
        hand_on_host_left, hand_on_host_right = (p_lh, p_rh) if lh_side <= rh_side else (p_rh, p_lh)
        meet_L = 0.68 * hand_on_host_left + 0.32 * (waist_center - 14.0 * lat + 4.0 * p_up)
        meet_R = 0.68 * hand_on_host_right + 0.32 * (waist_center + 14.0 * lat + 4.0 * p_up)
        target_L = meet_L - 3.0 * h_fwd[None, :] + 2.0 * p_up + user_offset[None, :]
        target_R = meet_R - 3.0 * h_fwd[None, :] + 2.0 * p_up + user_offset[None, :]
        wrap_L = _safe_norm(h_fwd[None, :] * 0.72 + lat * 0.45 - h_up[None, :] * 0.35)
        wrap_R = _safe_norm(h_fwd[None, :] * 0.72 - lat * 0.45 - h_up[None, :] * 0.35)
    elif action == "cheek_cup":
        caress = (0.7 * np.sin(2.0 * np.pi * 0.55 * t_sec))[:, None] * p_up
        # 右手溫柔捧住夥伴左臉頰，左手自然輕扶夥伴右腰側
        target_R = p_head + 7.8 * lat - 2.2 * p_up - 4.5 * h_fwd[None, :] + caress + user_offset[None, :]
        wrap_R = _safe_norm(h_fwd[None, :] * 0.72 - lat * 0.48 + p_up * 0.42)
        target_L = waist_center - 13.5 * lat - 5.0 * h_fwd[None, :] - 3.0 * p_up + user_offset[None, :]
        wrap_L = _safe_norm(h_fwd[None, :] * 0.60 + lat * 0.70 - h_up[None, :] * 0.30)
    elif action == "dance_frame":
        p_lh = p_pos[:, p_idx["Bip001LHand"]] if "Bip001LHand" in p_idx else (waist_center - 16.0 * p_right)
        p_rh = p_pos[:, p_idx["Bip001RHand"]] if "Bip001RHand" in p_idx else (waist_center + 16.0 * p_right)
        lh_side = float(np.mean(p_lh - p_pelvis, axis=0) @ h_right)
        rh_side = float(np.mean(p_rh - p_pelvis, axis=0) @ h_right)
        hand_on_host_left = p_lh if lh_side <= rh_side else p_rh
        # 右手扶夥伴腰背、左手舉至標準華爾滋牽手高度
        waltz_clasp = 0.38 * hand_on_host_left + 0.62 * (p_spine - 23.0 * lat + 15.0 * p_up - 6.0 * h_fwd[None, :])
        target_L = waltz_clasp + user_offset[None, :]
        wrap_L = _safe_norm(h_fwd[None, :] * 0.55 + h_up[None, :] * 0.65 - lat * 0.35)
        target_R = waist_center + 11.5 * lat + 1.5 * h_fwd[None, :] + user_offset[None, :]
        wrap_R = _safe_norm(h_fwd[None, :] * 0.65 - lat * 0.75)
    elif action == "kabedon":
        # 右掌撐在夥伴臉龐側後方（壁咚手位），上半身微前傾低頭凝視
        target_R = p_head + 19.5 * lat + 4.5 * p_up + 3.5 * h_fwd[None, :] + user_offset[None, :]
        wrap_R = _safe_norm(h_up[None, :] * 0.82 + h_fwd[None, :] * 0.45)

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


def compute_partner_gaze_yaw(
    host_sk: body_anim.Skeleton,
    partner_sk: body_anim.Skeleton,
    partner_clip: dict,
    placement: dict,
) -> np.ndarray:
    """計算雙人互動時夥伴每幀看向主控臉部的水平視線偏角（度，正值=往左看 Pupil_L、負值=往右看 Pupil_R）。"""
    p_world_local = partner_sk.fk(partner_sk.locals_from_clip(partner_clip))
    F = int(p_world_local.shape[0])
    if "Bip001Head" not in partner_sk.index or "Bip001Head" not in host_sk.index:
        return np.zeros(F, dtype=np.float32)

    P = group_bake.placement_matrix(
        right_cm=float(placement.get("right", 0.0)),
        forward_cm=float(placement.get("forward", 48.0)),
        up_cm=float(placement.get("up", 0.0)),
        yaw_deg=float(placement.get("yaw", 180.0)),
    )
    pw = np.einsum("ij,fnjk->fnik", P, p_world_local)
    head_i = partner_sk.index["Bip001Head"]
    p_bind_pos = {name: partner_sk.bind[i, :3, 3] for name, i in partner_sk.index.items()}
    p_basis = retarget.body_basis(p_bind_pos)
    bind_right, bind_fwd = p_basis[:, 0], p_basis[:, 2]
    r_bind_head_T = retarget.rotation_of(partner_sk.bind[head_i]).T

    delta_head = pw[:, head_i, :3, :3] @ r_bind_head_T
    head_left = -np.einsum("fij,j->fi", delta_head, bind_right)
    head_fwd = np.einsum("fij,j->fi", delta_head, bind_fwd)

    host_head = host_sk.bind[host_sk.index["Bip001Head"], :3, 3]
    to_host = _safe_norm(host_head[None, :] - pw[:, head_i, :3, 3])
    fwd_dot = np.sum(to_host * head_fwd, axis=-1)
    left_dot = np.sum(to_host * head_left, axis=-1)
    raw_yaw = np.degrees(np.arctan2(left_dot, np.maximum(fwd_dot, 1e-4)))
    vis = np.clip((fwd_dot - 0.10) / 0.35, 0.0, 1.0)
    return np.clip(raw_yaw * vis, -18.0, 18.0).astype(np.float32)


def generate_natural_idle_clip(sk: body_anim.Skeleton, frames: int = 120, fps: float = 30.0) -> dict:
    """為任意角色骨架程序化生成 4 秒無縫循環「自然呼吸放鬆站姿」（雙手從 A-pose 自然垂放身側、胸口輕微呼吸與頭部微擺），
    讓使用者即使完全沒有外部 .vmd/.fbx 動作檔，也能直接把角色生成在面前進行雙手摸頭／摟腰／牽手互動！"""
    import struct
    import vmd_motion

    header = b"Vocaloid Motion Data 0002\x00\x00\x00\x00\x00" + b"NaturalIdle".ljust(20, b"\x00")
    curve64 = bytes([20] * 8 + [107] * 8) + bytes(48)
    recs = []

    def add_b(name: str, f: int, pos=(0.0, 0.0, 0.0), rx: float = 0.0, ry: float = 0.0, rz: float = 0.0):
        cx, sx = np.cos(rx / 2.0), np.sin(rx / 2.0)
        cy, sy = np.cos(ry / 2.0), np.sin(ry / 2.0)
        cz, sz = np.cos(rz / 2.0), np.sin(rz / 2.0)
        qx = sx * cy * cz - cx * sy * sz
        qy = cx * sy * cz + sx * cy * sz
        qz = cx * cy * sz - sx * sy * cz
        qw = cx * cy * cz + sx * sy * sz
        recs.append(name.encode("shift_jis").ljust(15, b"\x00")[:15] + struct.pack("<I3f4f", f, *pos, qx, qy, qz, qw) + curve64)

    total_f = max(int(frames), 30)
    step = max(1, total_f // 8)
    key_frames = sorted(set(list(range(0, total_f, step)) + [total_f - 1]))
    for f in key_frames:
        ph = 2.0 * np.pi * f / float(total_f)
        br = np.sin(ph)
        add_b("センター", f, (0.0, 0.04 * br, 0.0))
        add_b("上半身", f, rx=np.radians(1.2 * br), rz=np.radians(0.6 * br))
        add_b("上半身2", f, rx=np.radians(1.5 * br))
        add_b("首", f, rx=np.radians(-0.8 * br), ry=np.radians(1.2 * br))
        add_b("頭", f, rx=np.radians(-0.6 * br), ry=np.radians(1.0 * br))
        add_b("左腕", f, rz=np.radians(-37.0 + 0.8 * br), rx=np.radians(3.0))
        add_b("右腕", f, rz=np.radians(37.0 - 0.8 * br), rx=np.radians(3.0))
        add_b("左ひじ", f, ry=np.radians(-8.0), rx=np.radians(-6.0))
        add_b("右ひじ", f, ry=np.radians(8.0), rx=np.radians(-6.0))

    vmd_bytes = header + struct.pack("<I", len(recs)) + b"".join(recs) + struct.pack("<5I", 0, 0, 0, 0, 0)
    src = vmd_motion.VmdMotion(vmd_bytes).sample()
    clip, _ = retarget.retarget(src, sk, name="自然呼吸待機", loop=True, in_place=True, foot_ik=True)
    clip["fps"] = float(fps)
    return clip

"""
tools/auto_calibrate_from_dump.py - 單次 F8 Frame Dump 全自動角色 Hash + 右臂骨骼鏈 + 樞紐座標校準器

原理（對齊 WWMI-Tools `extract_frame_data.py` 真實資料格式）：
  只需在《鳴潮》休息室按【一次 F8】，3DMigoto 即會在 `WWMI/FrameAnalysis-*` 輸出：
    - `<draw>-vb0=<vb0_hash>.buf`       : R32G32B32_FLOAT (12 bytes/頂點) 綁定空間 T/A-Pose 3D 頂點座標
    - `<draw>-vb4=<vb4_hash>.buf`       : R8G8B8A8_UINT + R8G8B8A8_UNORM (8 bytes/頂點，或 16 bytes wide) 骨骼索引與權重
    - `<draw>-ib=<ib_hash>.txt` / `.buf`: 每個 Component 的 `first_index`、`index_count` 與引用頂點範圍
    - `<draw>-vs-cb4=<cb4_hash>.buf`    : 768 x float4 (12288 bytes = 256 根 3x4 骨骼矩陣)

本工具自動：
  1. 掃描最新 `FrameAnalysis-*` 資料夾，找出頂點數最多的主角色 `vb0_hash`、`cb4_hash` 與所有子網格 Components。
  2. 解析 3D 綁定姿勢點雲，自動判斷角色身高軸 (Z) 與雙臂展開軸 (X 或 Y) 及單位尺度 (cm 或 m)。
  3. 針對每個 Component 的 `vb4` 骨骼權重，計算各 `bone_index` 的 3D 加權質心與父子交界關節樞紐點，
     自動沿右臂展開方向追蹤出 `clavicle_r` -> `upper_arm_r` -> `forearm_r` -> `hand_r` 四根骨骼索引與精確樞紐座標！
  4. 自動寫入 `config/characters.json`，並可一鍵重新產生多 Component `PoseOverride` 緩衝區與部署至 `WWMI/Mods`！
"""

from __future__ import annotations

import argparse
import json
import math
import re
import struct
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

Vec3 = Tuple[float, float, float]

DRAW_FILE_RE = re.compile(
    r"^(\d+)-(vb0|vb4|ib|vs-cb4|vs-cb3)=([0-9a-fA-F]+)(?:-vs=[0-9a-fA-F]+)?(?:-ps=[0-9a-fA-F]+)?\.(buf|txt)$",
    re.IGNORECASE,
)
FIRST_IDX_RE = re.compile(r"first[ _]index\s*:\s*(\d+)", re.IGNORECASE)
IDX_COUNT_RE = re.compile(r"index[ _]count\s*:\s*(\d+)", re.IGNORECASE)


@dataclass
class ComponentDumpInfo:
    component_id: int
    draw_id: str
    first_index: int
    index_count: int
    cb4_hash: str
    used_vertices: List[int]
    bones: Dict[str, int] = field(default_factory=dict)
    follower_bones: Dict[str, List[int]] = field(default_factory=dict)
    pivots: Dict[str, List[float]] = field(default_factory=dict)


@dataclass
class CalibratedCharacter:
    vb0_hash: str
    cb4_hash: str
    ib_hash: str
    vertex_count: int
    height_span: float
    arm_span: float
    arm_axis: str
    arm_sign: float
    components: List[ComponentDumpInfo]


def find_latest_frame_analysis(wwmi_dir: Path) -> Optional[Path]:
    if not wwmi_dir.is_dir():
        return None
    dirs = sorted(
        [d for d in wwmi_dir.iterdir() if d.is_dir() and d.name.startswith("FrameAnalysis-")],
        key=lambda d: d.stat().st_mtime,
        reverse=True,
    )
    return dirs[0] if dirs else None


def parse_ib_txt(txt_path: Path) -> Tuple[int, int, List[int]]:
    first_idx = 0
    idx_count = 0
    verts: List[int] = []
    in_data = False
    for line in txt_path.read_text(encoding="utf-8", errors="ignore").splitlines():
        if not in_data:
            m1 = FIRST_IDX_RE.search(line)
            if m1:
                first_idx = int(m1.group(1))
            m2 = IDX_COUNT_RE.search(line)
            if m2:
                idx_count = int(m2.group(1))
            if line.strip().startswith("trianglelist") or line.strip() == "":
                # data lines look like "0: 12 13 14" or "12 13 14"
                pass
        parts = line.split(":")[-1].strip().split()
        if len(parts) == 3 and all(p.isdigit() for p in parts):
            in_data = True
            verts.extend((int(parts[0]), int(parts[1]), int(parts[2])))
    return first_idx, idx_count, verts


def read_positions_vb0(buf_path: Path) -> List[Vec3]:
    raw = buf_path.read_bytes()
    if len(raw) < 36 or len(raw) % 12 != 0:
        return []
    n = len(raw) // 12
    pts = [struct.unpack_from("<3f", raw, i * 12) for i in range(n)]
    # Check finite and reasonable magnitude
    sample = pts[: min(128, n)]
    if not all(all(math.isfinite(c) and abs(c) < 1e5 for c in p) for p in sample):
        return []
    return pts


def read_blend_vb4(
    buf_path: Path, expected_verts: int
) -> List[Tuple[Tuple[int, ...], Tuple[float, ...]]]:
    raw = buf_path.read_bytes()
    if expected_verts <= 0:
        return []
    if len(raw) == expected_verts * 8:
        out = []
        for i in range(expected_verts):
            b0, b1, b2, b3, w0, w1, w2, w3 = struct.unpack_from("<8B", raw, i * 8)
            out.append(((b0, b1, b2, b3), (w0 / 255.0, w1 / 255.0, w2 / 255.0, w3 / 255.0)))
        return out
    if len(raw) == expected_verts * 16:
        out = []
        for i in range(expected_verts):
            vals = struct.unpack_from("<16B", raw, i * 16)
            idxs = vals[:8]
            ws = tuple(w / 255.0 for w in vals[8:16])
            out.append((idxs, ws))
        return out
    return []


def detect_right_arm_chain_from_mesh(
    positions: Sequence[Vec3],
    blends: Sequence[Tuple[Tuple[int, ...], Tuple[float, ...]]],
    vertex_subset: Sequence[int],
    arm_axis_idx: int,
    arm_sign: float,
    up_axis_idx: int,
    shoulder_z_range: Tuple[float, float],
    max_arm_reach: float,
) -> Optional[Tuple[Dict[str, int], Dict[str, List[int]], Dict[str, List[float]]]]:
    """
    從單一 Component 的頂點座標與骨骼權重中，找出位於右臂 T-Pose / 45° A-Pose 走廊內的骨骼，
    依水平外展距離排序選出 (clavicle_r, upper_arm_r, forearm_r, hand_r)、附屬 Twist/手指骨骼 (follower_bones) 與精確關節樞紐。
    """
    bone_w_sum: Dict[int, float] = defaultdict(float)
    bone_pos_sum: Dict[int, List[float]] = defaultdict(lambda: [0.0, 0.0, 0.0])
    bone_arm_Span: Dict[int, List[float]] = defaultdict(list)

    pair_boundary_pts: Dict[Tuple[int, int], List[Tuple[float, Vec3]]] = defaultdict(list)

    z_low, z_high = shoulder_z_range
    depth_axis_idx = 3 - arm_axis_idx - up_axis_idx

    unique_verts = sorted(set(v for v in vertex_subset if 0 <= v < len(positions)))
    if not unique_verts:
        return None

    for vi in unique_verts:
        pos = positions[vi]
        idxs, ws = blends[vi]
        active = [(b, w) for b, w in zip(idxs, ws) if w >= 0.06]
        for b, w in active:
            bone_w_sum[b] += w
            bone_pos_sum[b][0] += pos[0] * w
            bone_pos_sum[b][1] += pos[1] * w
            bone_pos_sum[b][2] += pos[2] * w
            bone_arm_Span[b].append(pos[arm_axis_idx] * arm_sign)

        if len(active) >= 2:
            active_sorted = sorted(active, key=lambda x: x[1], reverse=True)
            (b1, w1), (b2, w2) = active_sorted[0], active_sorted[1]
            if b1 != b2 and w2 >= 0.12:
                key = (min(b1, b2), max(b1, b2))
                pair_boundary_pts[key].append((min(w1, w2), pos))

    # 篩選質心落在右肩～右手指 T-Pose 或 45° A-Pose 走廊內的候選骨骼
    arm_candidates: List[Tuple[float, int, Vec3]] = []
    for b, w_total in bone_w_sum.items():
        if w_total < 2.0:
            continue
        cx = bone_pos_sum[b][0] / w_total
        cy = bone_pos_sum[b][1] / w_total
        cz = bone_pos_sum[b][2] / w_total
        centroid: Vec3 = (cx, cy, cz)

        reach = centroid[arm_axis_idx] * arm_sign
        z_val = centroid[up_axis_idx]
        depth_val = abs(centroid[depth_axis_idx])

        # 排除裙擺/大腿：外展 > 20% 臂寬，或在肩膀高位 (> 75% 身高) 且外展 > 10%
        z_shoulder_high = z_low + 0.65 * (z_high - z_low)
        in_corridor = (reach >= 0.24 * max_arm_reach) or (
            reach >= 0.10 * max_arm_reach and z_val >= z_shoulder_high
        )
        if (
            in_corridor
            and z_low <= z_val <= z_high
            and reach <= 1.02 * max_arm_reach
            and depth_val <= 0.30 * max_arm_reach
        ):
            arm_candidates.append((reach, b, centroid))

    if len(arm_candidates) < 2:
        return None

    arm_candidates.sort(key=lambda item: item[0])

    # 依人形比例分段挑選 4 根主臂骨，並將同區段 Twist / 衣袖 / 手指骨自動歸入 follower_bones！
    bands = [
        ("clavicle_r", 0.08 * max_arm_reach, 0.31 * max_arm_reach),
        ("upper_arm_r", 0.31 * max_arm_reach, 0.63 * max_arm_reach),
        ("forearm_r", 0.63 * max_arm_reach, 0.82 * max_arm_reach),
        ("hand_r", 0.82 * max_arm_reach, 1.03 * max_arm_reach),
    ]

    selected_bones: Dict[str, int] = {}
    selected_centroids: Dict[str, Vec3] = {}
    followers: Dict[str, List[int]] = defaultdict(list)

    for role_name, r_min, r_max in bands:
        # hand_r 主骨僅從手腕/手掌段 (0.82~0.93) 挑選，手指骨 (0.85~1.03) 自動列為 hand_r 的 followers
        leader_max = 0.935 * max_arm_reach if role_name == "hand_r" else r_max
        in_band_leader = [
            (bone_w_sum[b], reach, b, c)
            for (reach, b, c) in arm_candidates
            if r_min <= reach < leader_max and b not in selected_bones.values()
        ]
        if in_band_leader:
            in_band_leader.sort(key=lambda x: x[0], reverse=True)
            _, _, best_b, best_c = in_band_leader[0]
            selected_bones[role_name] = best_b
            selected_centroids[role_name] = best_c

            for (reach, b, _c) in arm_candidates:
                if r_min <= reach < r_max and b != best_b and b not in selected_bones.values():
                    # 排除極內側靠近軀幹胸背的骨骼 (reach < 0.34 * max_arm_reach) 避免拉動胸口衣服
                    if role_name == "clavicle_r" and reach < 0.24 * max_arm_reach:
                        continue
                    followers[role_name].append(b)

    if "upper_arm_r" not in selected_bones and "forearm_r" not in selected_bones:
        return None

    chain = [k for k in ("clavicle_r", "upper_arm_r", "forearm_r", "hand_r") if k in selected_bones]
    pivots: Dict[str, List[float]] = {}
    for idx, role in enumerate(chain):
        b_cur = selected_bones[role]
        pivot_pt: Optional[Vec3] = None
        if idx > 0:
            b_prev = selected_bones[chain[idx - 1]]
            prev_group = [b_prev] + followers.get(chain[idx - 1], [])
            cur_group = [b_cur] + followers.get(role, [])
            b_pts: List[Tuple[float, Vec3]] = []
            for bp in prev_group:
                for bc in cur_group:
                    b_pts.extend(pair_boundary_pts.get((min(bp, bc), max(bp, bc)), []))
            if b_pts:
                sw = sum(w for w, _ in b_pts)
                pivot_pt = (
                    sum(w * p[0] for w, p in b_pts) / sw,
                    sum(w * p[1] for w, p in b_pts) / sw,
                    sum(w * p[2] for w, p in b_pts) / sw,
                )
        if pivot_pt is None:
            c = selected_centroids[role]
            spans = sorted(bone_arm_Span[b_cur])
            inner_reach = spans[max(0, int(len(spans) * 0.1))]
            pt_list = list(c)
            pt_list[arm_axis_idx] = inner_reach * arm_sign
            pivot_pt = (pt_list[0], pt_list[1], pt_list[2])

        pivots[role] = [round(pivot_pt[0], 5), round(pivot_pt[1], 5), round(pivot_pt[2], 5)]

    return selected_bones, dict(followers), pivots


def calibrate_from_frame_dump(dump_dir: Path) -> CalibratedCharacter:
    """從單一 FrameAnalysis 資料夾自動解析主角色 Hash、子網格與右臂骨骼鏈。"""
    draws: Dict[str, Dict[str, Tuple[str, Path]]] = defaultdict(dict)

    for p in sorted(dump_dir.iterdir()):
        m = DRAW_FILE_RE.match(p.name)
        if not m:
            continue
        draw_id, slot, res_hash, ext = m.groups()
        slot_l = slot.lower()
        ext_l = ext.lower()
        key = f"{slot_l}_{ext_l}"
        draws[draw_id][key] = (res_hash.lower(), p)

    # 依 vb0_hash 分組所有含有 vb0.buf + vb4.buf + ib.txt + vs-cb4.buf 的角色 Draw Calls
    vb0_groups: Dict[str, List[Tuple[str, Dict[str, Tuple[str, Path]]]]] = defaultdict(list)
    for draw_id, slots in draws.items():
        if "vb0_buf" in slots and "vb4_buf" in slots and ("vs-cb4_buf" in slots or "vs-cb3_buf" in slots):
            vb0_hash = slots["vb0_buf"][0]
            vb0_groups[vb0_hash].append((draw_id, slots))

    if not vb0_groups:
        raise RuntimeError(
            f"在 {dump_dir} 中找不到同時包含 vb0、vb4 與 vs-cb4 的角色 Draw Call。\n"
            "請確認擷取 F8 時畫面中有目標角色，且 d3dx.ini 的 analyse_options 包含 dump_cb dump_vb dump_ib buf txt。"
        )

    best_char: Optional[CalibratedCharacter] = None

    for vb0_hash, group_draws in vb0_groups.items():
        vb0_path = group_draws[0][1]["vb0_buf"][1]
        positions = read_positions_vb0(vb0_path)
        if len(positions) < 1500:
            continue

        vb4_path = group_draws[0][1]["vb4_buf"][1]
        blends = read_blend_vb4(vb4_path, len(positions))
        if not blends:
            continue

        # 分析角色整體 Bounding Box：身高軸 (UE4 預設 Z = index 2) 與雙臂展開軸 (X=0 或 Y=1)
        xs = [p[0] for p in positions]
        ys = [p[1] for p in positions]
        zs = [p[2] for p in positions]
        spans = [max(xs) - min(xs), max(ys) - min(ys), max(zs) - min(zs)]

        # UE4 Z-up (index 2)；若模型為 Y-up 也能自動偵測
        up_idx = 2 if spans[2] >= spans[1] * 0.8 else 1
        horiz_axes = [i for i in (0, 1, 2) if i != up_idx]
        arm_idx = max(horiz_axes, key=lambda i: spans[i])

        z_min = min(p[up_idx] for p in positions)
        z_max = max(p[up_idx] for p in positions)
        height = z_max - z_min
        if height <= 1e-3:
            continue

        # 肩膀與手臂高度走廊：支援 45° A-Pose (手掌可低至 48% 身高) 與水平 T-Pose (高達 90% 身高)
        sh_z_range = (z_min + 0.48 * height, z_min + 0.90 * height)
        max_reach = max(abs(p[arm_idx]) for p in positions if sh_z_range[0] <= p[up_idx] <= sh_z_range[1])

        # UE4 鳴潮角色若沿 X 軸展開雙臂 (arm_idx == 0，面向 +Y)，左手座標系下解剖學右臂位於 -X (arm_sign = -1.0)；
        # 若沿 Y 軸展開雙臂 (arm_idx == 1，面向 +X)，解剖學右臂位於 +Y (arm_sign = +1.0)。
        arm_sign = -1.0 if arm_idx == 0 else 1.0

        seen_first_indices = set()
        comp_infos: List[ComponentDumpInfo] = []
        cb4_hash_main = "00000000"
        ib_hash_main = "00000000"

        for draw_id, slots in sorted(group_draws, key=lambda x: int(x[0])):
            cb_entry = slots.get("vs-cb4_buf") or slots.get("vs-cb3_buf")
            if not cb_entry:
                continue
            cb_hash, cb_path = cb_entry
            # 確認骨骼 CB 大小足以容納骨骼陣列 (>= 48 * 16 bytes)
            if cb_path.stat().st_size < 768:
                continue

            first_idx = 0
            idx_count = 0
            used_verts: List[int] = []
            if "ib_txt" in slots:
                ib_hash_main = slots["ib_txt"][0]
                first_idx, idx_count, used_verts = parse_ib_txt(slots["ib_txt"][1])
            elif "ib_buf" in slots:
                ib_hash_main = slots["ib_buf"][0]
                used_verts = list(range(len(positions)))

            if (first_idx, idx_count) in seen_first_indices and idx_count > 0:
                continue
            seen_first_indices.add((first_idx, idx_count))
            cb4_hash_main = cb_hash

            if not used_verts:
                used_verts = list(range(len(positions)))

            detected = detect_right_arm_chain_from_mesh(
                positions=positions,
                blends=blends,
                vertex_subset=used_verts,
                arm_axis_idx=arm_idx,
                arm_sign=arm_sign,
                up_axis_idx=up_idx,
                shoulder_z_range=sh_z_range,
                max_arm_reach=max_reach,
            )

            comp = ComponentDumpInfo(
                component_id=len(comp_infos),
                draw_id=draw_id,
                first_index=first_idx,
                index_count=idx_count,
                cb4_hash=cb_hash,
                used_vertices=[],
                bones=detected[0] if detected else {},
                follower_bones=detected[1] if detected else {},
                pivots=detected[2] if detected else {},
            )
            comp_infos.append(comp)

        arm_comps = [c for c in comp_infos if c.bones]
        if arm_comps and (best_char is None or len(positions) > best_char.vertex_count):
            axis_names = ("X", "Y", "Z")
            best_char = CalibratedCharacter(
                vb0_hash=vb0_hash,
                cb4_hash=cb4_hash_main,
                ib_hash=ib_hash_main,
                vertex_count=len(positions),
                height_span=height,
                arm_span=max_reach * 2.0,
                arm_axis=axis_names[arm_idx],
                arm_sign=arm_sign,
                components=comp_infos,
            )

    if best_char is None:
        raise RuntimeError("找到角色 VB0，但未能從頂點權重自動解析出右臂骨骼鏈。")

    return best_char


def update_characters_json_with_calibration(
    characters_json_path: Path, char_key: str, display_name: str, calib: CalibratedCharacter
) -> Dict[str, object]:
    data = json.loads(characters_json_path.read_text(encoding="utf-8"))
    arm_comps = [c for c in calib.components if c.bones]
    primary = max(arm_comps, key=lambda c: len(c.bones))

    # 依據偵測到的手臂展開軸自動設定旋轉軸（例如手臂沿 +Y 展開，則抬手 Pitch 繞 X 軸，肘彎曲繞 Z 軸）
    if calib.arm_axis == "Y":
        pitch_axis, roll_axis, yaw_axis, elbow_axis = "X", "Y", "Z", "Z"
    else:
        pitch_axis, roll_axis, yaw_axis, elbow_axis = "Y", "X", "Z", "Z"

    comp_map: Dict[str, object] = {}
    for c in arm_comps:
        comp_map[str(c.first_index)] = {
            "component_id": c.component_id,
            "first_index": c.first_index,
            "index_count": c.index_count,
            "bones": c.bones,
            "follower_bones": c.follower_bones,
            "bind_pivots_ue4_m": c.pivots,
        }

    entry: Dict[str, object] = {
        "display_name": display_name,
        "hook_mode": "wwmi_vb0_multi_component",
        "vb0_hash": calib.vb0_hash,
        "cb4_hash": calib.cb4_hash,
        "ib_hash": calib.ib_hash,
        "bone_cb_slot": "vs-cb4",
        "bone_matrix_stride_bytes": 48,
        "matrix_mode": "pivot_delta",
        "bones": primary.bones,
        "follower_bones": primary.follower_bones,
        "bind_pivots_ue4_m": primary.pivots,
        "component_bone_map": comp_map,
        "axis_signs": {
            "pitch_axis": pitch_axis,
            "roll_axis": roll_axis,
            "yaw_axis": yaw_axis,
            "elbow_axis": elbow_axis,
            "pitch_sign": -1.0,
            "roll_sign": 1.0,
            "yaw_sign": 1.0,
            "elbow_sign": -1.0,
        },
    }

    data.setdefault("characters", {})[char_key] = entry
    data["default_character"] = char_key
    characters_json_path.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
    return entry


def main() -> None:
    parser = argparse.ArgumentParser(description="從單次 WWMI F8 Frame Dump 全自動校準角色右臂骨骼與 Hash")
    parser.add_argument(
        "--dump-dir",
        type=Path,
        default=None,
        help="FrameAnalysis-* 資料夾路徑（若省略則自動搜尋 D:\\git\\XXMI-Launcher\\WWMI 最新一筆）",
    )
    parser.add_argument("--char-id", default="calibrated_lounge_char", help="寫入 characters.json 的角色 ID")
    parser.add_argument("--name", default="自動校準休息室角色 (Auto-Calibrated)", help="角色顯示名稱")
    args = parser.parse_args()

    project_root = Path(__file__).resolve().parent.parent
    dump_dir = args.dump_dir or find_latest_frame_analysis(Path(r"D:\git\XXMI-Launcher\WWMI"))
    if dump_dir is None or not dump_dir.is_dir():
        raise SystemExit("尚未找到任何 FrameAnalysis-* 資料夾！請先在遊戲休息室按一次 F8。")

    print(f"正在分析 Frame Dump: {dump_dir} ...")
    calib = calibrate_from_frame_dump(dump_dir)
    arm_comps = [c for c in calib.components if c.bones]
    print(
        f"✅ 成功辨識角色！VB0={calib.vb0_hash} | CB4={calib.cb4_hash} | "
        f"頂點數={calib.vertex_count} | 身高跨度={calib.height_span:.2f} | 手臂軸={calib.arm_axis}"
    )
    for c in arm_comps:
        print(
            f"  - Component {c.component_id} (first_index={c.first_index}, count={c.index_count}): "
            f"bones={c.bones} | pivots={c.pivots}"
        )

    cfg_path = project_root / "config" / "characters.json"
    update_characters_json_with_calibration(cfg_path, args.char_id, args.name, calib)
    print(f"已自動更新角色設定至: {cfg_path}")


if __name__ == "__main__":
    main()

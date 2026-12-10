"""
UE4 Left-Handed Z-Up (+X Forward, +Y Right, +Z Up) Arm FK & GPU Skinning Delta Math
Ported & adapted from EndfieldAnimationImporter/src/pose_math.h for Wuthering Waves (WWMI DX11).

Generates 64-byte stride binary buffers (`PoseOverride.buf`) aligned with `ArmRaiseOverride.hlsl`:
  float4 row0       (16 bytes)
  float4 row1       (16 bytes)
  float4 row2       (16 bytes)
  uint32 bone_index (4 bytes)
  float  weight     (4 bytes)
  uint32 mode_flags (4 bytes: 0 = affine_delta, 1 = direct_replace, 2 = live_chain_pivot)
  uint32 parent_slot(4 bytes: parent index in PoseOverrides, 0xFFFFFFFF = root)
Total = 64 bytes per bone entry.
"""

from __future__ import annotations

import math
import struct
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Sequence, Tuple

ENTRY_STRUCT = struct.Struct("<4f4f4fIfII")
assert ENTRY_STRUCT.size == 64, f"Expected 64-byte stride, got {ENTRY_STRUCT.size}"

NO_PARENT = 0xFFFFFFFF

MODE_AFFINE_DELTA = 0
MODE_DIRECT_REPLACE = 1
MODE_LIVE_CHAIN_PIVOT = 2
MODE_COPY_PARENT_DELTA = 3
MODE_USE_SAVED_HAND_DELTA = 4

Vec3 = Tuple[float, float, float]
Quat = Tuple[float, float, float, float]  # (x, y, z, w)
Mat3x3 = Tuple[Vec3, Vec3, Vec3]          # 3 rows of 3 floats
Mat3x4 = Tuple[
    Tuple[float, float, float, float],
    Tuple[float, float, float, float],
    Tuple[float, float, float, float],
]


@dataclass
class ArmPoseParams:
    enabled: bool = True
    clavicle_lift_deg: float = 8.0
    shoulder_pitch_deg: float = 75.0
    shoulder_roll_deg: float = 15.0
    upper_arm_twist_deg: float = 0.0
    elbow_bend_deg: float = 35.0
    wrist_pitch_deg: float = 10.0
    blend_weight: float = 1.0


@dataclass
class PoseOverrideRecord:
    row0: Tuple[float, float, float, float]
    row1: Tuple[float, float, float, float]
    row2: Tuple[float, float, float, float]
    bone_index: int
    weight: float
    mode_flags: int = MODE_LIVE_CHAIN_PIVOT
    parent_slot: int = NO_PARENT

    def pack(self) -> bytes:
        return ENTRY_STRUCT.pack(
            *self.row0,
            *self.row1,
            *self.row2,
            int(self.bone_index) & 0xFFFFFFFF,
            float(self.weight),
            int(self.mode_flags) & 0xFFFFFFFF,
            int(self.parent_slot) & 0xFFFFFFFF,
        )


def quat_normalize(q: Quat) -> Quat:
    x, y, z, w = q
    n = math.sqrt(x * x + y * y + z * z + w * w)
    if n < 1e-8:
        return (0.0, 0.0, 0.0, 1.0)
    inv = 1.0 / n
    return (x * inv, y * inv, z * inv, w * inv)


def quat_multiply(a: Quat, b: Quat) -> Quat:
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    )


def quat_from_axis_angle(axis: Vec3, degrees: float) -> Quat:
    ax, ay, az = axis
    length = math.sqrt(ax * ax + ay * ay + az * az)
    if length < 1e-8 or abs(degrees) < 1e-8:
        return (0.0, 0.0, 0.0, 1.0)
    ax /= length
    ay /= length
    az /= length
    half_rad = math.radians(degrees) * 0.5
    s = math.sin(half_rad)
    c = math.cos(half_rad)
    return quat_normalize((ax * s, ay * s, az * s, c))


def quat_to_mat3x3(q: Quat) -> Mat3x3:
    x, y, z, w = quat_normalize(q)
    xx, yy, zz = x * x, y * y, z * z
    xy, xz, yz = x * y, x * z, y * z
    wx, wy, wz = w * x, w * y, w * z
    return (
        (1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)),
        (2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)),
        (2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)),
    )


def axis_vector(axis_name: str, sign: float = 1.0) -> Vec3:
    a = axis_name.upper().strip()
    if a == "X":
        return (float(sign), 0.0, 0.0)
    if a == "Y":
        return (0.0, float(sign), 0.0)
    if a == "Z":
        return (0.0, 0.0, float(sign))
    raise ValueError(f"Unsupported axis name: {axis_name!r}")


def mat3x3_mul(a: Mat3x3, b: Mat3x3) -> Mat3x3:
    return tuple(
        tuple(
            a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c]
            for c in range(3)
        )
        for r in range(3)
    )  # type: ignore[return-value]


def mat3x3_transpose(m: Mat3x3) -> Mat3x3:
    return (
        (m[0][0], m[1][0], m[2][0]),
        (m[0][1], m[1][1], m[2][1]),
        (m[0][2], m[1][2], m[2][2]),
    )


def build_pivot_affine_3x4(rot: Mat3x3, pivot: Vec3) -> Mat3x4:
    """Construct T(pivot) * R * T(-pivot) as a 3x4 row-major affine matrix."""
    px, py, pz = pivot
    tx = px - (rot[0][0] * px + rot[0][1] * py + rot[0][2] * pz)
    ty = py - (rot[1][0] * px + rot[1][1] * py + rot[1][2] * pz)
    tz = pz - (rot[2][0] * px + rot[2][1] * py + rot[2][2] * pz)
    return (
        (rot[0][0], rot[0][1], rot[0][2], tx),
        (rot[1][0], rot[1][1], rot[1][2], ty),
        (rot[2][0], rot[2][1], rot[2][2], tz),
    )


def mul_affine_3x4(a: Mat3x4, b: Mat3x4) -> Mat3x4:
    """Multiply two 3x4 affine matrices: C = A * B."""
    rows = []
    for r in range(3):
        ar0, ar1, ar2, at = a[r]
        c0 = ar0 * b[0][0] + ar1 * b[1][0] + ar2 * b[2][0]
        c1 = ar0 * b[0][1] + ar1 * b[1][1] + ar2 * b[2][1]
        c2 = ar0 * b[0][2] + ar1 * b[1][2] + ar2 * b[2][2]
        ct = ar0 * b[0][3] + ar1 * b[1][3] + ar2 * b[2][3] + at
        rows.append((c0, c1, c2, ct))
    return (rows[0], rows[1], rows[2])


def transform_point_3x4(m: Mat3x4, p: Vec3) -> Vec3:
    px, py, pz = p
    return (
        m[0][0] * px + m[0][1] * py + m[0][2] * pz + m[0][3],
        m[1][0] * px + m[1][1] * py + m[1][2] * pz + m[1][3],
        m[2][0] * px + m[2][1] * py + m[2][2] * pz + m[2][3],
    )


def compute_arm_local_rotations(
    pose: ArmPoseParams, axis_cfg: Dict[str, object] | None = None
) -> Dict[str, Mat3x3]:
    """
    Compute per-joint local 3x3 delta rotation matrices in UE4 Left-Handed Z-Up space:
      +X = Forward, +Y = Right (along right T-pose arm), +Z = Up.
    """
    cfg = axis_cfg or {}
    pitch_ax = axis_vector(str(cfg.get("pitch_axis", "X")), float(cfg.get("pitch_sign", -1.0)))
    roll_ax = axis_vector(str(cfg.get("roll_axis", "Y")), float(cfg.get("roll_sign", 1.0)))
    yaw_ax = axis_vector(str(cfg.get("yaw_axis", "Z")), float(cfg.get("yaw_sign", 1.0)))
    elbow_ax = axis_vector(str(cfg.get("elbow_axis", "Z")), float(cfg.get("elbow_sign", -1.0)))

    # 1. Clavicle slight upward lift
    q_clav = quat_from_axis_angle(pitch_ax, pose.clavicle_lift_deg)

    # 2. Upper arm: Pitch (lift arm up) * Roll (abduct/adduct) * Twist (along arm axis)
    q_sh_pitch = quat_from_axis_angle(pitch_ax, pose.shoulder_pitch_deg)
    q_sh_roll = quat_from_axis_angle(roll_ax, pose.shoulder_roll_deg)
    q_sh_twist = quat_from_axis_angle(yaw_ax, pose.upper_arm_twist_deg)
    q_upper = quat_multiply(quat_multiply(q_sh_pitch, q_sh_roll), q_sh_twist)

    # 3. Forearm: Elbow flexion
    q_forearm = quat_from_axis_angle(elbow_ax, pose.elbow_bend_deg)

    # 4. Hand: Wrist pitch relaxation
    q_hand = quat_from_axis_angle(pitch_ax, pose.wrist_pitch_deg)

    return {
        "clavicle_r": quat_to_mat3x3(q_clav),
        "upper_arm_r": quat_to_mat3x3(q_upper),
        "forearm_r": quat_to_mat3x3(q_forearm),
        "hand_r": quat_to_mat3x3(q_hand),
    }


def build_character_arm_records(
    char_cfg: Dict[str, object], pose: ArmPoseParams
) -> List[PoseOverrideRecord]:
    """
    Build the 4 ordered PoseOverrideRecord entries (clavicle -> upper_arm -> forearm -> hand)
    for a given character configuration and slider state.
    """
    bones_cfg = dict(char_cfg.get("bones", {}))  # type: ignore[arg-type]
    followers_cfg = dict(char_cfg.get("follower_bones", {}))  # type: ignore[arg-type]
    pivots_cfg = dict(char_cfg.get("bind_pivots_ue4_m", {}))  # type: ignore[arg-type]
    axis_cfg = dict(char_cfg.get("axis_signs", {}))  # type: ignore[arg-type]
    matrix_mode_name = str(char_cfg.get("matrix_mode", "pivot_delta")).lower()

    if matrix_mode_name == "use_saved_hand_delta":
        per_bone_weight = 1.0 if pose.enabled else 0.0
        saved_records: List[PoseOverrideRecord] = []
        seen_b: set[int] = set()
        for b_idx in list(bones_cfg.values()) + [
            fb for fbs in followers_cfg.values() for fb in fbs  # type: ignore[union-attr]
        ]:
            bi = int(b_idx)
            if bi in seen_b:
                continue
            seen_b.add(bi)
            saved_records.append(
                PoseOverrideRecord(
                    row0=(1.0, 0.0, 0.0, 0.0),
                    row1=(0.0, 1.0, 0.0, 0.0),
                    row2=(0.0, 0.0, 1.0, 0.0),
                    bone_index=bi,
                    weight=per_bone_weight,
                    mode_flags=MODE_USE_SAVED_HAND_DELTA,
                    parent_slot=NO_PARENT,
                )
            )
        return saved_records

    if matrix_mode_name in ("pivot_delta", "live_chain_pivot"):
        mode_flag = MODE_LIVE_CHAIN_PIVOT
    elif matrix_mode_name == "direct_replace":
        mode_flag = MODE_DIRECT_REPLACE
    else:
        mode_flag = MODE_AFFINE_DELTA

    local_rots = compute_arm_local_rotations(pose, axis_cfg)
    chain_order = ["clavicle_r", "upper_arm_r", "forearm_r", "hand_r"]
    default_pivots: Dict[str, Vec3] = {
        "clavicle_r": (-6.9, -0.8, 131.6),
        "upper_arm_r": (-13.5, -5.8, 123.5),
        "forearm_r": (-26.5, -3.5, 108.5),
        "hand_r": (-36.5, -0.8, 93.5),
    }

    records: List[PoseOverrideRecord] = []
    cum_delta: Mat3x4 = (
        (1.0, 0.0, 0.0, 0.0),
        (0.0, 1.0, 0.0, 0.0),
        (0.0, 0.0, 1.0, 0.0),
    )

    per_bone_weight = 1.0 if pose.enabled else 0.0
    prev_leader_slot = NO_PARENT

    for bone_key in chain_order:
        if bone_key not in bones_cfg:
            continue
        bone_index = int(bones_cfg[bone_key])
        raw_piv = pivots_cfg.get(bone_key, default_pivots[bone_key])
        bind_pivot: Vec3 = (float(raw_piv[0]), float(raw_piv[1]), float(raw_piv[2]))  # type: ignore[index]
        r_local = local_rots[bone_key]
        parent_slot = prev_leader_slot
        cur_leader_slot = len(records)

        if mode_flag == MODE_LIVE_CHAIN_PIVOT:
            # Pack local 3x3 rotation into .xyz and bind-space joint pivot into .w
            row0 = (r_local[0][0], r_local[0][1], r_local[0][2], bind_pivot[0])
            row1 = (r_local[1][0], r_local[1][1], r_local[1][2], bind_pivot[1])
            row2 = (r_local[2][0], r_local[2][1], r_local[2][2], bind_pivot[2])
            records.append(
                PoseOverrideRecord(
                    row0=row0,
                    row1=row1,
                    row2=row2,
                    bone_index=bone_index,
                    weight=per_bone_weight,
                    mode_flags=MODE_LIVE_CHAIN_PIVOT,
                    parent_slot=parent_slot,
                )
            )
            for fb in followers_cfg.get(bone_key, []):  # type: ignore[attr-defined]
                records.append(
                    PoseOverrideRecord(
                        row0=(1.0, 0.0, 0.0, 0.0),
                        row1=(0.0, 1.0, 0.0, 0.0),
                        row2=(0.0, 0.0, 1.0, 0.0),
                        bone_index=int(fb),
                        weight=per_bone_weight,
                        mode_flags=MODE_COPY_PARENT_DELTA,
                        parent_slot=cur_leader_slot,
                    )
                )
        else:
            # CPU pre-composed hierarchical 3x4 affine delta (or direct matrix)
            r_parent: Mat3x3 = (
                (cum_delta[0][0], cum_delta[0][1], cum_delta[0][2]),
                (cum_delta[1][0], cum_delta[1][1], cum_delta[1][2]),
                (cum_delta[2][0], cum_delta[2][1], cum_delta[2][2]),
            )
            moved_pivot = transform_point_3x4(cum_delta, bind_pivot)
            r_world_local = mat3x3_mul(mat3x3_mul(r_parent, r_local), mat3x3_transpose(r_parent))
            step_delta = build_pivot_affine_3x4(r_world_local, moved_pivot)
            cum_delta = mul_affine_3x4(step_delta, cum_delta)

            records.append(
                PoseOverrideRecord(
                    row0=cum_delta[0],
                    row1=cum_delta[1],
                    row2=cum_delta[2],
                    bone_index=bone_index,
                    weight=per_bone_weight,
                    mode_flags=mode_flag,
                    parent_slot=parent_slot,
                )
            )
            for fb in followers_cfg.get(bone_key, []):  # type: ignore[attr-defined]
                records.append(
                    PoseOverrideRecord(
                        row0=cum_delta[0],
                        row1=cum_delta[1],
                        row2=cum_delta[2],
                        bone_index=int(fb),
                        weight=per_bone_weight,
                        mode_flags=mode_flag,
                        parent_slot=cur_leader_slot,
                    )
                )

        prev_leader_slot = cur_leader_slot

    return records


def write_pose_override_buffer(
    records: Sequence[PoseOverrideRecord], output_path: Path
) -> int:
    """Atomically write 64-byte stride PoseOverride.buf and return total bytes written."""
    output_path.parent.mkdir(parents=True, exist_ok=True)
    payload = b"".join(r.pack() for r in records)
    tmp_path = output_path.with_suffix(output_path.suffix + ".tmp")
    tmp_path.write_bytes(payload)
    tmp_path.replace(output_path)
    return len(payload)

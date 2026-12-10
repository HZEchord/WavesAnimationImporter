"""
Generate and deploy the calibrated Male Rover (VB0=3b64306a, CB4=f02baf77) pose buffers & mod.ini
to D:\\git\\XXMI-Launcher\\WWMI\\Mods\\WuWaLoungeArmRaise, and verify live 3D coordinates against
FrameAnalysis-2026-12-10-023444/deduped/b27cb3bb.buf.
"""

from __future__ import annotations

import pathlib
import struct
import sys
import tkinter as tk

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))

from pose_math_ue4 import (  # noqa: E402
    build_pivot_affine_3x4,
    mat3x3_mul,
    mat3x3_transpose,
    mul_affine_3x4,
    transform_point_3x4,
)
from wuwa_pose_launcher import WuWaPoseLauncherApp  # noqa: E402


def main() -> None:
    r = tk.Tk()
    r.withdraw()
    app = WuWaPoseLauncherApp(r)
    app.apply_buffer(deploy_to_wwmi=True, silent=True)
    print("STATUS:", app.var_status.get())

    chars = app.characters_data["characters"]
    cfg = chars["rover_male_live"]
    pose = app._current_pose()
    from pose_math_ue4 import build_character_arm_records

    recs = build_character_arm_records(cfg, pose)
    r.destroy()

    cb4_path = pathlib.Path(
        r"D:\git\XXMI-Launcher\WWMI\FrameAnalysis-2026-12-10-023444\deduped\b27cb3bb.buf"
    )
    if cb4_path.is_file():
        cb4_raw = cb4_path.read_bytes()
        cb4 = {
            b: (
                struct.unpack_from("<4f", cb4_raw, b * 48),
                struct.unpack_from("<4f", cb4_raw, b * 48 + 16),
                struct.unpack_from("<4f", cb4_raw, b * 48 + 32),
            )
            for b in range(120)
        }
        cums = []
        patched = dict(cb4)
        for i, rec in enumerate(recs):
            orig = patched[rec.bone_index]
            if rec.mode_flags == 2:
                bp = (rec.row0[3], rec.row1[3], rec.row2[3])
                lp = transform_point_3x4(orig, bp)
                pd = ((1.0, 0.0, 0.0, 0.0), (0.0, 1.0, 0.0, 0.0), (0.0, 0.0, 1.0, 0.0))
                if rec.parent_slot < i:
                    pd = cums[rec.parent_slot]
                    lp = transform_point_3x4(pd, lp)
                rp = (
                    (pd[0][0], pd[0][1], pd[0][2]),
                    (pd[1][0], pd[1][1], pd[1][2]),
                    (pd[2][0], pd[2][1], pd[2][2]),
                )
                rl = (
                    (rec.row0[0], rec.row0[1], rec.row0[2]),
                    (rec.row1[0], rec.row1[1], rec.row1[2]),
                    (rec.row2[0], rec.row2[1], rec.row2[2]),
                )
                rw = mat3x3_mul(mat3x3_mul(rp, rl), mat3x3_transpose(rp))
                cur = mul_affine_3x4(build_pivot_affine_3x4(rw, lp), pd)
                cums.append(cur)
                patched[rec.bone_index] = mul_affine_3x4(cur, orig)
            elif rec.mode_flags == 3:
                pd = cums[rec.parent_slot]
                cums.append(pd)
                patched[rec.bone_index] = mul_affine_3x4(pd, orig)

        print("=== Real Male Rover Live 3D Simulation (cm: +Y Forward, +Z Up, -X Right) ===")
        for name, b, pt in [
            ("Shoulder  (38-47)", 47, (-14.101, -6.391, 125.268)),
            ("Elbow     (54-31)", 31, (-26.290, -2.853, 109.545)),
            ("Wrist     (30-29)", 29, (-35.390, -1.374, 95.774)),
            ("Palm      (32)   ", 32, (-39.820, 0.470, 89.790)),
            ("Fingertip (72)   ", 72, (-42.830, 4.650, 80.890)),
        ]:
            before = transform_point_3x4(cb4[b], pt)
            after = transform_point_3x4(patched[b], pt)
            print(
                f"  {name}: IDLE=({before[0]:6.2f}, {before[1]:6.2f}, {before[2]:6.2f})"
                f" -> RAISED=({after[0]:6.2f}, {after[1]:6.2f}, {after[2]:6.2f})"
            )


if __name__ == "__main__":
    main()

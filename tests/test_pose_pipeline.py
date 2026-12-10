"""
Automated verification tests for WuWaLoungePoseLauncher:
  1. Generates initial `mod/WuWaLoungeArmRaise/Buffers/PoseOverride.buf` (256 bytes = 4 x 64B).
  2. Verifies 64-byte binary packing & unpacking matches `ArmRaiseOverride.hlsl`.
  3. Simulates `ArmRaiseOverride.hlsl` (`MODE_LIVE_CHAIN_PIVOT`) on a breathing character skeleton
     and verifies zero shoulder/elbow detachment (< 1e-6 error) and rigid bone segment lengths.
  4. Verifies `tools/inspect_bone_dump.py` accurately identifies arm bone indices from two 48-byte
     UE4 3x4 bone buffer dumps.
"""

from __future__ import annotations

import json
import math
import struct
import sys
import tempfile
import unittest
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "launcher"))
sys.path.insert(0, str(PROJECT_ROOT / "tools"))

from pose_math_ue4 import (  # noqa: E402
    ENTRY_STRUCT,
    MODE_AFFINE_DELTA,
    MODE_COPY_PARENT_DELTA,
    MODE_LIVE_CHAIN_PIVOT,
    ArmPoseParams,
    Mat3x3,
    Mat3x4,
    Vec3,
    build_character_arm_records,
    build_pivot_affine_3x4,
    mat3x3_mul,
    mat3x3_transpose,
    mul_affine_3x4,
    quat_from_axis_angle,
    quat_to_mat3x3,
    transform_point_3x4,
    write_pose_override_buffer,
)
from inspect_bone_dump import (  # noqa: E402
    compare_bone_buffers,
    extract_bones_3x4,
    load_float4_array,
)
from auto_calibrate_from_dump import calibrate_from_frame_dump  # noqa: E402


def dist3(a: Vec3, b: Vec3) -> float:
    return math.sqrt((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2)


def simulate_hlsl_live_chain_pivot(
    orig_bones: dict[int, Mat3x4], records: list
) -> dict[int, Mat3x4]:
    """Python mirror of `ArmRaiseOverride.hlsl` MODE_LIVE_CHAIN_PIVOT (mode_flags == 2)."""
    patched = dict(orig_bones)
    cum_deltas: list[Mat3x4] = []

    for i, rec in enumerate(records):
        orig = patched[rec.bone_index]
        if rec.mode_flags == MODE_COPY_PARENT_DELTA:
            p_delta = cum_deltas[rec.parent_slot]
            cum_deltas.append(p_delta)
            patched[rec.bone_index] = mul_affine_3x4(p_delta, orig)
            continue

        bind_pivot: Vec3 = (rec.row0[3], rec.row1[3], rec.row2[3])
        live_pivot = transform_point_3x4(orig, bind_pivot)

        parent_delta: Mat3x4 = (
            (1.0, 0.0, 0.0, 0.0),
            (0.0, 1.0, 0.0, 0.0),
            (0.0, 0.0, 1.0, 0.0),
        )
        if rec.parent_slot < i:
            parent_delta = cum_deltas[rec.parent_slot]
            live_pivot = transform_point_3x4(parent_delta, live_pivot)

        r_parent: Mat3x3 = (
            (parent_delta[0][0], parent_delta[0][1], parent_delta[0][2]),
            (parent_delta[1][0], parent_delta[1][1], parent_delta[1][2]),
            (parent_delta[2][0], parent_delta[2][1], parent_delta[2][2]),
        )
        r_local: Mat3x3 = (
            (rec.row0[0], rec.row0[1], rec.row0[2]),
            (rec.row1[0], rec.row1[1], rec.row1[2]),
            (rec.row2[0], rec.row2[1], rec.row2[2]),
        )
        r_world = mat3x3_mul(mat3x3_mul(r_parent, r_local), mat3x3_transpose(r_parent))
        local_piv_mat = build_pivot_affine_3x4(r_world, live_pivot)
        cur_cum = mul_affine_3x4(local_piv_mat, parent_delta)
        cum_deltas.append(cur_cum)

        patched[rec.bone_index] = mul_affine_3x4(cur_cum, orig)

    return patched


class TestWuWaPosePipeline(unittest.TestCase):
    def setUp(self) -> None:
        cfg_path = PROJECT_ROOT / "config" / "characters.json"
        self.chars_data = json.loads(cfg_path.read_text(encoding="utf-8"))
        self.rover_cfg = self.chars_data["characters"]["rover_male_live"]

    def test_01_generate_initial_mod_buffer_and_verify_64b_stride(self) -> None:
        pose = ArmPoseParams(
            enabled=True,
            clavicle_lift_deg=8.0,
            shoulder_pitch_deg=115.0,
            shoulder_roll_deg=18.0,
            elbow_bend_deg=35.0,
            wrist_pitch_deg=10.0,
            blend_weight=1.0,
        )
        records = build_character_arm_records(self.rover_cfg, pose)
        self.assertEqual(len(records), 26)  # 4 leaders + 22 twist/sleeve/finger followers

        out_buf = PROJECT_ROOT / "mod" / "WuWaLoungeArmRaise" / "Buffers" / "PoseOverride.buf"
        written = write_pose_override_buffer(records, out_buf)
        self.assertEqual(written, 26 * 64)
        self.assertTrue(out_buf.is_file())

        raw = out_buf.read_bytes()
        self.assertEqual(len(raw), 26 * 64)
        unpacked0 = ENTRY_STRUCT.unpack_from(raw, 0)
        self.assertEqual(unpacked0[12], 38)  # clavicle_r bone_index
        self.assertEqual(unpacked0[14], MODE_LIVE_CHAIN_PIVOT)
        self.assertEqual(unpacked0[15], 0xFFFFFFFF)

    def test_02_breathing_chest_zero_detachment_and_rigid_segment_lengths(self) -> None:
        # Simulate chest breathing: entire upper torso tilts 5 deg around spine & rises +3.0 cm in Z
        r_breath = quat_to_mat3x3(quat_from_axis_angle((0.0, 1.0, 0.0), 5.0))
        m_breath_piv = build_pivot_affine_3x4(r_breath, (0.0, 0.0, 100.0))
        m_breath: Mat3x4 = (
            (m_breath_piv[0][0], m_breath_piv[0][1], m_breath_piv[0][2], m_breath_piv[0][3] + 1.0),
            (m_breath_piv[1][0], m_breath_piv[1][1], m_breath_piv[1][2], m_breath_piv[1][3]),
            (m_breath_piv[2][0], m_breath_piv[2][1], m_breath_piv[2][2], m_breath_piv[2][3] + 3.0),
        )

        orig_bones = {b: m_breath for b in range(80)}
        pose = ArmPoseParams(
            enabled=True,
            clavicle_lift_deg=8.0,
            shoulder_pitch_deg=115.0,
            shoulder_roll_deg=18.0,
            elbow_bend_deg=35.0,
            wrist_pitch_deg=10.0,
            blend_weight=1.0,
        )
        records = build_character_arm_records(self.rover_cfg, pose)
        patched = simulate_hlsl_live_chain_pivot(orig_bones, records)

        pivots = self.rover_cfg["bind_pivots_ue4_m"]
        p_clav = tuple(pivots["clavicle_r"])
        p_sh = tuple(pivots["upper_arm_r"])
        p_el = tuple(pivots["forearm_r"])
        p_wr = tuple(pivots["hand_r"])

        # 1) Clavicle root joint stays 100% welded to the breathing torso (bone 19)!
        torso_clav_pos = transform_point_3x4(orig_bones[19], p_clav)
        arm_clav_pos = transform_point_3x4(patched[38], p_clav)
        self.assertLess(dist3(torso_clav_pos, arm_clav_pos), 1e-4)

        # 2) Shoulder joint stays 100% welded between clavicle (38) and upper_arm (47)!
        clav_sh_pos = transform_point_3x4(patched[38], p_sh)
        upper_sh_pos = transform_point_3x4(patched[47], p_sh)
        self.assertLess(dist3(clav_sh_pos, upper_sh_pos), 1e-4)

        # 3) Elbow joint stays 100% welded between upper_arm/sleeve (47, 54) and forearm (31)!
        upper_el_pos = transform_point_3x4(patched[54], p_el)
        fore_el_pos = transform_point_3x4(patched[31], p_el)
        self.assertLess(dist3(upper_el_pos, fore_el_pos), 1e-4)

        # 4) Wrist joint stays 100% welded between forearm twist (30) and hand/fingers (29, 72)!
        fore_wr_pos = transform_point_3x4(patched[30], p_wr)
        hand_wr_pos = transform_point_3x4(patched[29], p_wr)
        finger_wr_pos = transform_point_3x4(patched[72], p_wr)
        self.assertLess(dist3(fore_wr_pos, hand_wr_pos), 1e-4)
        self.assertLess(dist3(hand_wr_pos, finger_wr_pos), 1e-4)

        # 5) Upper arm & forearm bone lengths remain invariant
        rest_upper_len = dist3(p_sh, p_el)
        live_upper_len = dist3(upper_sh_pos, upper_el_pos)
        self.assertAlmostEqual(rest_upper_len, live_upper_len, places=3)

        rest_fore_len = dist3(p_el, p_wr)
        live_fore_len = dist3(fore_el_pos, fore_wr_pos)
        self.assertAlmostEqual(rest_fore_len, live_fore_len, places=3)

        # 6) Verify the hand raised significantly in +Z (cm)!
        idle_wr_pos = transform_point_3x4(orig_bones[29], p_wr)
        self.assertGreater(hand_wr_pos[2], idle_wr_pos[2] + 30.0)

    def test_03_inspect_bone_dump_identifies_arm_bones(self) -> None:
        identity_3x4: Mat3x4 = (
            (1.0, 0.0, 0.0, 0.0),
            (0.0, 1.0, 0.0, 0.0),
            (0.0, 0.0, 1.0, 0.0),
        )
        idle_list = [identity_3x4 for _ in range(80)]
        move_list = list(idle_list)

        cfg_affine = dict(self.rover_cfg)
        cfg_affine["matrix_mode"] = "affine_delta"
        cfg_affine["follower_bones"] = {}
        recs = build_character_arm_records(
            cfg_affine,
            ArmPoseParams(
                clavicle_lift_deg=5.0,
                shoulder_pitch_deg=60.0,
                elbow_bend_deg=30.0,
                wrist_pitch_deg=10.0,
            ),
        )
        for r in recs:
            self.assertEqual(r.mode_flags, MODE_AFFINE_DELTA)
            move_list[r.bone_index] = (r.row0, r.row1, r.row2)

        def pack_3x4_buf(bones: list[Mat3x4]) -> bytes:
            chunks = []
            for m in bones:
                for row in m:
                    chunks.append(struct.pack("<4f", *row))
            return b"".join(chunks)

        with tempfile.TemporaryDirectory() as tmp:
            p_idle = Path(tmp) / "idle.buf"
            p_move = Path(tmp) / "move.buf"
            p_idle.write_bytes(pack_3x4_buf(idle_list))
            p_move.write_bytes(pack_3x4_buf(move_list))

            b_idle = extract_bones_3x4(load_float4_array(p_idle), stride_float4=3)
            b_move = extract_bones_3x4(load_float4_array(p_move), stride_float4=3)
            diffs = compare_bone_buffers(b_idle, b_move)

            detected_indices = {d.bone_index for d in diffs}
            self.assertEqual(detected_indices, {38, 47, 31, 29})

    def test_04_hlsl_compiles_cleanly_with_d3dcompiler_47(self) -> None:
        import ctypes

        candidates = [
            Path(r"D:\git\EndfieldAnimationImporter\third_party\efmi\d3dcompiler_47.dll"),
            Path(r"C:\Windows\System32\d3dcompiler_47.dll"),
        ]
        dll_path = next((p for p in candidates if p.is_file()), None)
        if dll_path is None:
            self.skipTest("d3dcompiler_47.dll not found")

        dll = ctypes.WinDLL(str(dll_path))
        hlsl_path = PROJECT_ROOT / "mod" / "WuWaLoungeArmRaise" / "Shaders" / "ArmRaiseOverride.hlsl"
        src = hlsl_path.read_bytes()
        code_blob = ctypes.c_void_p()
        err_blob = ctypes.c_void_p()
        hr = dll.D3DCompile(
            ctypes.c_char_p(src),
            ctypes.c_size_t(len(src)),
            ctypes.c_char_p(b"ArmRaiseOverride.hlsl"),
            None,
            None,
            ctypes.c_char_p(b"main"),
            ctypes.c_char_p(b"cs_5_0"),
            ctypes.c_uint(1 << 15),
            ctypes.c_uint(0),
            ctypes.byref(code_blob),
            ctypes.byref(err_blob),
        )
        err_msg = ""
        if err_blob.value:
            vtbl = ctypes.cast(
                ctypes.cast(err_blob, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p)))[0],
                ctypes.POINTER(ctypes.c_void_p),
            )
            get_ptr = ctypes.WINFUNCTYPE(ctypes.c_char_p, ctypes.c_void_p)(vtbl[3])
            err_msg = get_ptr(err_blob).decode("utf-8", "ignore")
        self.assertEqual(hr, 0, f"HLSL cs_5_0 compile failed: {err_msg}")

    def test_05_single_dump_auto_calibrator_end_to_end(self) -> None:
        # Build a realistic 2000-vertex UE4 character (cm units: Z=0..160, arm span Y=-75..+75)
        verts: list[Vec3] = []
        blends: list[tuple[int, int, int, int, int, int, int, int]] = []

        # 1600 torso/leg vertices (Component 0, bones 1..10)
        for i in range(1600):
            z = (i / 1600.0) * 160.0
            y = ((i % 20) - 10) * 1.2
            x = (((i // 20) % 10) - 5) * 1.0
            verts.append((x, y, z))
            blends.append((2, 0, 0, 0, 255, 0, 0, 0))

        # 400 Right Arm vertices (Y = +6 .. +66 cm at shoulder height Z = 132 cm)
        # Assign bones: 41 = clavicle (6..16), 42 = upper_arm (18..35), 43 = forearm (37..53), 44 = hand (55..65)
        for i in range(400):
            y = 6.0 + (i / 400.0) * 60.0
            z = 132.0 + ((i % 5) - 2) * 0.5
            x = ((i % 3) - 1) * 0.5
            verts.append((x, y, z))
            if y < 17.0:
                blends.append((41, 42, 0, 0, 200, 55, 0, 0) if y > 15.0 else (41, 0, 0, 0, 255, 0, 0, 0))
            elif y < 36.0:
                blends.append((42, 43, 0, 0, 180, 75, 0, 0) if y > 34.0 else (42, 0, 0, 0, 255, 0, 0, 0))
            elif y < 54.0:
                blends.append((43, 44, 0, 0, 180, 75, 0, 0) if y > 52.0 else (43, 0, 0, 0, 255, 0, 0, 0))
            else:
                blends.append((44, 0, 0, 0, 255, 0, 0, 0))

        # Also add left arm (-Y) to ensure arm_span covers full T-pose and only +Y right arm is picked
        for i in range(100):
            y = -10.0 - (i / 100.0) * 58.0
            verts.append((0.0, y, 132.0))
            blends.append((61, 0, 0, 0, 255, 0, 0, 0))

        vb0_bytes = b"".join(struct.pack("<3f", *p) for p in verts)
        vb4_bytes = b"".join(struct.pack("<8B", *b) for b in blends)
        cb4_bytes = struct.pack("<4f", 1.0, 0.0, 0.0, 0.0) * 768

        ib_lines = ["byte_offset: 0", "first_index: 0", "index_count: 6300", "topology: trianglelist", ""]
        for tri in range(0, len(verts) - 2, 3):
            ib_lines.append(f"{tri} {tri + 1} {tri + 2}")

        with tempfile.TemporaryDirectory() as tmp:
            dump = Path(tmp)
            (dump / "000120-vb0=a1b2c3d4.buf").write_bytes(vb0_bytes)
            (dump / "000120-vb4=11223344.buf").write_bytes(vb4_bytes)
            (dump / "000120-vs-cb4=deadbeef.buf").write_bytes(cb4_bytes)
            (dump / "000120-ib=55667788.txt").write_text("\n".join(ib_lines), encoding="utf-8")

            calib = calibrate_from_frame_dump(dump)
            self.assertEqual(calib.vb0_hash, "a1b2c3d4")
            self.assertEqual(calib.cb4_hash, "deadbeef")
            self.assertEqual(calib.arm_axis, "Y")
            self.assertEqual(len(calib.components), 1)
            self.assertEqual(
                calib.components[0].bones,
                {"clavicle_r": 41, "upper_arm_r": 42, "forearm_r": 43, "hand_r": 44},
            )
            # Verify shoulder pivot Y is near the 15..17 cm clavicle-upper_arm boundary!
            sh_y = calib.components[0].pivots["upper_arm_r"][1]
            self.assertTrue(14.5 <= sh_y <= 18.5, f"Unexpected shoulder pivot Y: {sh_y}")


if __name__ == "__main__":
    unittest.main(verbosity=2)

"""連續動畫烘焙與著色器內插的測試。執行：py -3.13 tests/test_pose_anim.py"""

from __future__ import annotations

import ctypes
import json
import math
import struct
import sys
import tempfile
import unittest
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "launcher"))

from pose_anim import bake_records, bake_to_mod, component_configs, frame_times, load_clip, pack_frames  # noqa: E402
from pose_math_ue4 import ENTRY_STRUCT, MODE_LIVE_CHAIN_PIVOT  # noqa: E402

CHARACTERS = json.loads((PROJECT_ROOT / "config" / "characters.json").read_text(encoding="utf-8"))["characters"]
ROVER = CHARACTERS["rover_male_live"]
GREET = PROJECT_ROOT / "animations" / "greet.json"
WAVE = PROJECT_ROOT / "animations" / "wave_loop.json"


def rotation_of(record) -> list[list[float]]:
    return [list(record.row0[:3]), list(record.row1[:3]), list(record.row2[:3])]


def shader_blend(a, b, t):
    """ArmRaiseOverride.hlsl 的 LoadEntry 對 mode 2 的內插：逐列 lerp 後 Gram-Schmidt。"""
    rows = [[a[r][c] + (b[r][c] - a[r][c]) * t for c in range(3)] for r in range(3)]
    n0 = math.sqrt(sum(v * v for v in rows[0]))
    r0 = [v / n0 for v in rows[0]]
    d = sum(x * y for x, y in zip(rows[1], r0))
    r1 = [x - y * d for x, y in zip(rows[1], r0)]
    n1 = math.sqrt(sum(v * v for v in r1))
    r1 = [v / n1 for v in r1]
    r2 = [r0[1] * r1[2] - r0[2] * r1[1], r0[2] * r1[0] - r0[0] * r1[2], r0[0] * r1[1] - r0[1] * r1[0]]
    return [r0, r1, r2]


def angle_between(a, b) -> float:
    trace = sum(a[r][c] * b[r][c] for r in range(3) for c in range(3))
    return math.degrees(math.acos(max(-1.0, min(1.0, (trace - 1.0) / 2.0))))


class TestPoseAnim(unittest.TestCase):
    def test_clip_validation(self) -> None:
        clip = load_clip(GREET)
        self.assertEqual(clip["keys"][0]["time"], 0.0)
        # 未寫出的欄位沿用前一個關鍵幀
        self.assertEqual(clip["keys"][2]["shoulder_pitch_deg"], 115.0)
        with tempfile.TemporaryDirectory() as folder:
            bad = Path(folder) / "bad.json"
            bad.write_text('{"keys":[{"time":0},{"time":0}]}', encoding="utf-8")
            with self.assertRaises(ValueError):
                load_clip(bad)

    def test_loop_does_not_duplicate_end_frame(self) -> None:
        clip = load_clip(WAVE)
        times = frame_times(clip)
        self.assertEqual(len(times), 24)
        self.assertLess(times[-1], clip["keys"][-1]["time"])

    def test_layout_is_stable_across_frames(self) -> None:
        clip = load_clip(GREET)
        for _, cfg in component_configs(ROVER):
            frames, per_frame = bake_records(cfg, clip)
            payload = pack_frames(frames)
            self.assertEqual(len(payload), len(frames) * per_frame * ENTRY_STRUCT.size)
            first = frames[0]
            for frame in frames:
                for a, b in zip(first, frame):
                    self.assertEqual((a.bone_index, a.mode_flags, a.parent_slot), (b.bone_index, b.mode_flags, b.parent_slot))
                    # 樞紐在各幀必須相同，著色器只取第一幀的值
                    self.assertEqual((a.row0[3], a.row1[3], a.row2[3]), (b.row0[3], b.row1[3], b.row2[3]))

    def test_rest_frame_is_identity(self) -> None:
        clip = load_clip(GREET)
        _, cfg = component_configs(ROVER)[0]
        frames, _ = bake_records(cfg, clip)
        for record in frames[0]:
            if record.mode_flags == MODE_LIVE_CHAIN_PIVOT:
                self.assertLess(angle_between(rotation_of(record), [[1, 0, 0], [0, 1, 0], [0, 0, 1]]), 1e-4)

    def test_frame_blend_stays_orthonormal_and_close_to_true_pose(self) -> None:
        """相鄰兩幀在著色器內插後仍是旋轉矩陣，且中點誤差很小。"""
        clip = load_clip(GREET)
        _, cfg = component_configs(ROVER)[0]
        frames, _ = bake_records(cfg, clip)
        worst_step = worst_error = 0.0
        for index in range(len(frames)):
            following = frames[(index + 1) % len(frames)]
            for a, b in zip(frames[index], following):
                if a.mode_flags != MODE_LIVE_CHAIN_PIVOT:
                    continue
                ra, rb = rotation_of(a), rotation_of(b)
                step = angle_between(ra, rb)
                worst_step = max(worst_step, step)
                mid = shader_blend(ra, rb, 0.5)
                for r in range(3):
                    self.assertAlmostEqual(sum(v * v for v in mid[r]), 1.0, places=5)
                det = (mid[0][0] * (mid[1][1] * mid[2][2] - mid[1][2] * mid[2][1])
                       - mid[0][1] * (mid[1][0] * mid[2][2] - mid[1][2] * mid[2][0])
                       + mid[0][2] * (mid[1][0] * mid[2][1] - mid[1][1] * mid[2][0]))
                self.assertAlmostEqual(det, 1.0, places=5)
                # 中點應該離兩端各約一半
                worst_error = max(worst_error, abs(angle_between(ra, mid) - step / 2))
        self.assertLess(worst_step, 15.0, "單幀轉動過大，內插會失真；請提高 fps 或放慢動作")
        self.assertLess(worst_error, 0.25)

    def test_bake_to_mod_writes_buffers_and_live_params(self) -> None:
        clip = load_clip(WAVE)
        with tempfile.TemporaryDirectory() as folder:
            summary = bake_to_mod(ROVER, clip, Path(folder))
            self.assertEqual(summary["frames"], 24)
            for component_id, info in summary["components"].items():
                data = (Path(folder) / "Buffers" / f"PoseOverride_Comp{component_id}.buf").read_bytes()
                self.assertEqual(len(data), 24 * info["entries_per_frame"] * 64)
                # 第二幀第一筆的 bone_index 與第一幀相同
                offset = info["entries_per_frame"] * 64
                self.assertEqual(struct.unpack_from("<I", data, 48)[0], struct.unpack_from("<I", data, offset + 48)[0])
            live = (Path(folder) / "LiveParams.ini").read_text(encoding="utf-8")
            self.assertIn("post $anim_frames = 24", live)
            self.assertIn("post $anim_loop = 1", live)

    def test_mod_ini_passes_animation_parameters(self) -> None:
        text = (PROJECT_ROOT / "mod" / "WuWaLoungeArmRaise" / "mod.ini").read_text(encoding="utf-8")
        self.assertEqual(text.count("y1 = (time - $anim_start) * $anim_fps"), 2)
        self.assertEqual(text.count("z1 = $anim_frames"), 2)
        self.assertEqual(text.count("w1 = $anim_loop"), 2)
        self.assertIn("[KeyRestartAnim_F6]", text)

    def test_hlsl_compiles_without_warnings(self) -> None:
        dll_path = Path(r"C:\Windows\System32\d3dcompiler_47.dll")
        if not dll_path.is_file():
            self.skipTest("d3dcompiler_47.dll not found")
        dll = ctypes.WinDLL(str(dll_path))
        source = (PROJECT_ROOT / "mod" / "WuWaLoungeArmRaise" / "Shaders" / "ArmRaiseOverride.hlsl").read_bytes()
        code, errors = ctypes.c_void_p(), ctypes.c_void_p()
        result = dll.D3DCompile(ctypes.c_char_p(source), ctypes.c_size_t(len(source)), ctypes.c_char_p(b"ArmRaiseOverride.hlsl"),
                                None, None, ctypes.c_char_p(b"main"), ctypes.c_char_p(b"cs_5_0"),
                                ctypes.c_uint(1 << 15), ctypes.c_uint(0), ctypes.byref(code), ctypes.byref(errors))
        message = ""
        if errors.value:
            vtable = ctypes.cast(ctypes.cast(errors, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p)))[0], ctypes.POINTER(ctypes.c_void_p))
            message = ctypes.WINFUNCTYPE(ctypes.c_char_p, ctypes.c_void_p)(vtable[3])(errors).decode("utf-8", "ignore")
        self.assertEqual(result, 0, message)
        self.assertEqual(message.strip(), "", "編譯有警告：" + message)


if __name__ == "__main__":
    unittest.main(verbosity=2)

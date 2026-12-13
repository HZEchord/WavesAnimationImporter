from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))

import body_anim
import face_morph

RUST_EXE = ROOT / "target" / "release" / "WavesAnimationImporter.exe"


def _make_stress_clip(sk: body_anim.Skeleton, frame_count: int = 90, name: str = "stress_clip") -> dict:
    """建立含骨盆位移、頭部後仰 60 度（觸發辮子與背部碰撞）、手腕扭轉（觸發扭轉骨分攤）與表情軌的測試片段。"""
    t = np.linspace(0.0, 2.0 * np.pi, frame_count, endpoint=False)
    tracks = {}

    # 1. 骨盆上下與前後擺動
    pel_q = np.zeros((frame_count, 4), dtype=np.float64)
    pel_q[:, 3] = 1.0
    pel_t = np.tile(sk.local_bind[sk.index["Bip001Pelvis"], :3, 3], (frame_count, 1))
    pel_t[:, 2] += 3.0 * np.sin(t)
    pel_t[:, 1] += 2.0 * np.cos(t)
    tracks["Bip001Pelvis"] = {"rotation": pel_q.tolist(), "translation": pel_t.tolist()}

    # 2. 頭部後仰約 60 度（與背部膠囊碰撞）
    head_idx = sk.index["Bip001Head"]
    pitch = np.radians(55.0) * (0.5 - 0.5 * np.cos(t))
    q_pitch = np.zeros((frame_count, 4), dtype=np.float64)
    q_pitch[:, 2] = np.sin(pitch / 2.0)
    q_pitch[:, 3] = np.cos(pitch / 2.0)
    lb_head = sk.local_bind[head_idx, :3, :3]
    head_rot = np.einsum("ij,fjk->fik", lb_head, body_anim.quat_to_matrix(q_pitch))
    head_q = np.array([body_anim.matrix_to_quat(m) for m in head_rot])
    tracks["Bip001Head"] = {"rotation": head_q.tolist()}

    # 3. 右手腕繞前臂長軸扭轉 ±75 度（觸發 follow 扭轉骨）＋右上臂抬起（觸發 counter 扭轉骨）
    for bone_name, max_deg in (("Bip001RHand", 75.0), ("Bip001RUpperArm", 50.0)):
        b_idx = sk.index[bone_name]
        ang = np.radians(max_deg) * np.sin(t)
        q_tw = np.zeros((frame_count, 4), dtype=np.float64)
        q_tw[:, 0] = np.sin(ang / 2.0)
        q_tw[:, 3] = np.cos(ang / 2.0)
        r_b = np.einsum("ij,fjk->fik", sk.local_bind[b_idx, :3, :3], body_anim.quat_to_matrix(q_tw))
        tracks[bone_name] = {"rotation": [body_anim.matrix_to_quat(m).tolist() for m in r_b]}

    return {
        "format": body_anim.FORMAT_NAME,
        "version": 1,
        "name": name,
        "fps": 30.0,
        "loop": True,
        "frame_count": frame_count,
        "tracks": tracks,
        "morphs": {
            "A": (0.5 - 0.5 * np.cos(t * 2.0)).round(4).tolist(),
            "E_Smile_L": (0.4 * np.sin(t).clip(0.0, 1.0)).round(4).tolist(),
        },
    }


def _make_synthetic_custom_char(sdir: Path, char_id: str = "rust_test_idol") -> body_anim.Skeleton:
    base_map = json.loads((ROOT / "skeletons" / "rover_male_bone_map.json").read_text(encoding="utf-8"))
    mesh_dir = sdir / "meshes" / char_id
    tex_dir = mesh_dir / "Textures"
    tex_dir.mkdir(parents=True, exist_ok=True)
    (sdir / "hosts.json").write_bytes((ROOT / "skeletons" / "hosts.json").read_bytes())

    n_verts = 64
    (mesh_dir / "Position.buf").write_bytes(np.zeros((n_verts, 3), dtype="<f4").tobytes())
    (mesh_dir / "Vector.buf").write_bytes(np.zeros((n_verts, 8), dtype=np.int8).tobytes())
    (mesh_dir / "Texcoord.buf").write_bytes(np.zeros((n_verts, 8), dtype="<f2").tobytes())
    (mesh_dir / "Color.buf").write_bytes(np.full((n_verts, 4), 255, dtype=np.uint8).tobytes())
    (mesh_dir / "Blend8.buf").write_bytes(np.zeros((n_verts, 8), dtype=np.uint8).tobytes())
    (mesh_dir / "Blend16.buf").write_bytes(np.zeros((n_verts, 16), dtype=np.uint8).tobytes())
    (mesh_dir / "Index.buf").write_bytes(np.arange(60, dtype="<u4").tobytes())
    for role in ("diffuse", "normal", "lightmap", "mask", "id", "skin", "outline_diffuse"):
        (tex_dir / f"_fallback_{role}.dds").write_bytes(b"DDS " + b"\x00" * 124)

    m_idx = np.array([2, 5, 9, 14, 21], dtype="<u4")
    m_del = np.zeros((len(m_idx), face_morph.NUM_CHANNELS, 4), dtype="<f4")
    m_del[:, 0, 2] = -0.8
    (mesh_dir / "MorphIndices.buf").write_bytes(m_idx.tobytes())
    (mesh_dir / "MorphDeltas.buf").write_bytes(m_del.tobytes())

    custom_map = dict(base_map)
    custom_map["custom_mesh"] = True
    custom_map["host"] = "yangyang"
    custom_map["mesh_dir"] = f"meshes/{char_id}"
    custom_map["shared_skin_dds"] = "_fallback_skin.dds"
    custom_map["sections"] = [
        {
            "section": 0,
            "kind": "body",
            "material": "MI_TestBody",
            "first_index": 0,
            "index_count": 60,
            "vertex_count": n_verts,
            "local_to_skeleton": {"0": 0, "1": 5, "2": 10},
            "textures": {},
        }
    ]
    bmap_path = sdir / f"{char_id}_bone_map.json"
    bmap_path.write_text(json.dumps(custom_map, ensure_ascii=False), encoding="utf-8")
    return body_anim.Skeleton.load(bmap_path)


class RustCoreParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not RUST_EXE.is_file():
            raise unittest.SkipTest(f"Rust release binary not found: {RUST_EXE}")
        cls.rover_sk = body_anim.Skeleton.load(ROOT / "skeletons" / "rover_male_bone_map.json")

    def test_1_embedded_info_and_single_exe_size(self):
        size_mb = RUST_EXE.stat().st_size / (1024 * 1024)
        self.assertLess(size_mb, 5.0, f"Single exe too large: {size_mb:.2f} MB")
        res = subprocess.run([str(RUST_EXE), "info"], capture_output=True, text=True, encoding="utf-8", check=True)
        self.assertIn("embedded rover_male: 171 bones", res.stdout)
        self.assertIn("embedded yangyang:   177 bones", res.stdout)
        print(f"\n[Rust Stage 1] Single EXE size: {size_mb:.2f} MB")

    def test_2_host_rover_male_physics_collision_twist_prop_parity(self):
        clip1 = _make_stress_clip(self.rover_sk, 90, "stress_s1")
        clip2 = _make_stress_clip(self.rover_sk, 60, "stress_s2")
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            c1_path = tpath / "clip1.json"
            c2_path = tpath / "clip2.json"
            c1_path.write_text(json.dumps(clip1), encoding="utf-8")
            c2_path.write_text(json.dumps(clip2), encoding="utf-8")

            py_mod = tpath / "py_mod"
            rs_mod = tpath / "rs_mod"
            (py_mod / "Shaders").mkdir(parents=True, exist_ok=True)
            (py_mod / "Shaders" / "BodyPoseOverride.hlsl").write_bytes(
                (ROOT / "mod" / "WuWaBodyAnim" / "Shaders" / "BodyPoseOverride.hlsl").read_bytes()
            )
            body_anim.bake_slots_to_mod(
                self.rover_sk,
                {1: body_anim.validate_clip(clip1, self.rover_sk), 2: body_anim.validate_clip(clip2, self.rover_sk)},
                py_mod,
                "f02baf77",
                spring=True,
                compact=False,
            )

            subprocess.run(
                [
                    str(RUST_EXE),
                    "bake",
                    "--skeleton",
                    "rover_male",
                    "--slot",
                    f"1={c1_path}",
                    "--slot",
                    f"2={c2_path}",
                    "--out",
                    str(rs_mod),
                ],
                check=True,
                capture_output=True,
                text=True,
                encoding="utf-8",
            )

            py_bufs = sorted((py_mod / "Buffers").glob("*.buf"))
            rs_bufs = sorted((rs_mod / "Buffers").glob("*.buf"))
            self.assertEqual([p.name for p in py_bufs], [p.name for p in rs_bufs])

            worst_diff = 0.0
            for pb, rb in zip(py_bufs, rs_bufs):
                pa = np.fromfile(pb, dtype=body_anim.ENTRY_DTYPE)
                ra = np.fromfile(rb, dtype=body_anim.ENTRY_DTYPE)
                self.assertEqual(len(pa), len(ra), pb.name)
                self.assertTrue(np.array_equal(pa["bone"], ra["bone"]), pb.name)
                self.assertTrue(np.array_equal(pa["mode"], ra["mode"]), pb.name)
                self.assertTrue(np.array_equal(pa["anchor"], ra["anchor"]), pb.name)
                diff = float(np.max(np.abs(pa["m"] - ra["m"])))
                worst_diff = max(worst_diff, diff)
                self.assertLess(diff, 1e-3, f"{pb.name} matrix diff {diff}")

            rs_ini = (rs_mod / "mod.ini").read_text(encoding="utf-8")
            ifs = len(re.findall(r"^\s*if\b", rs_ini, flags=re.M))
            endifs = len(re.findall(r"^\s*endif\b", rs_ini, flags=re.M))
            self.assertEqual(ifs, endifs)
            for name in re.findall(r"ref (ResourcePose_\w+)", rs_ini):
                self.assertIn(f"[{name}]", rs_ini)
            print(f"[Rust Stage 1] rover_male parity max diff: {worst_diff:.2e}")

    def test_3_custom_mesh_and_face_morph_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            sdir = tpath / "skels"
            sk = _make_synthetic_custom_char(sdir, "rust_test_idol")
            bmap_path = sdir / "rust_test_idol_bone_map.json"
            clip1 = _make_stress_clip(sk, 150, "idol_s1")
            clip2 = _make_stress_clip(sk, 90, "idol_s2")
            clip2.pop("morphs", None)   # slot 2 觸發自動自然眨眼
            c1_path = tpath / "c1.json"
            c2_path = tpath / "c2.json"
            c1_path.write_text(json.dumps(clip1), encoding="utf-8")
            c2_path.write_text(json.dumps(clip2), encoding="utf-8")

            py_mod = tpath / "py_mod"
            rs_mod = tpath / "rs_mod"
            body_anim.bake_slots_to_mod(
                sk,
                {1: body_anim.validate_clip(clip1, sk), 2: body_anim.validate_clip(clip2, sk)},
                py_mod,
                "f02baf77",
                spring=False,
            )
            subprocess.run(
                [
                    str(RUST_EXE),
                    "bake",
                    "--skeleton",
                    str(bmap_path),
                    "--slot",
                    f"1={c1_path}",
                    "--slot",
                    f"2={c2_path}",
                    "--out",
                    str(rs_mod),
                    "--no-spring",
                ],
                check=True,
                capture_output=True,
                text=True,
                encoding="utf-8",
            )

            for m_name in ("Morph_Main.buf", "Morph_Main_S2.buf"):
                pm = np.fromfile(py_mod / "Buffers" / m_name, dtype="<f4")
                rm = np.fromfile(rs_mod / "Buffers" / m_name, dtype="<f4")
                self.assertEqual(pm.shape, rm.shape)
                mdiff = float(np.max(np.abs(pm - rm)))
                self.assertLess(mdiff, 1e-4, f"{m_name} diff {mdiff}")

            pa = np.fromfile(py_mod / "Buffers" / "Pose_Section0.buf", dtype=body_anim.ENTRY_DTYPE)
            ra = np.fromfile(rs_mod / "Buffers" / "Pose_Section0.buf", dtype=body_anim.ENTRY_DTYPE)
            self.assertLess(float(np.max(np.abs(pa["m"] - ra["m"]))), 1e-4)

            rs_ini = (rs_mod / "mod.ini").read_text(encoding="utf-8")
            self.assertIn("[CustomShaderFaceMorph]", rs_ini)
            self.assertIn("[ResourceMorph_Main_S2]", rs_ini)
            self.assertTrue((rs_mod / "Shaders" / "FaceMorphOverride.hlsl").is_file())

    def test_4_speed_benchmark_1800_frames(self):
        clip = _make_stress_clip(self.rover_sk, 1800, "bench_60s")
        vclip = body_anim.validate_clip(clip, self.rover_sk)
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            cpath = tpath / "bench.json"
            cpath.write_text(json.dumps(clip), encoding="utf-8")

            py_mod = tpath / "py_bench"
            t0 = time.perf_counter()
            body_anim.bake_slots_to_mod(self.rover_sk, {1: vclip}, py_mod, "f02baf77", spring=True, compact=False)
            py_sec = time.perf_counter() - t0

            rs_mod = tpath / "rs_bench"
            t1 = time.perf_counter()
            subprocess.run(
                [
                    str(RUST_EXE),
                    "bake",
                    "--skeleton",
                    "rover_male",
                    "--slot",
                    f"1={cpath}",
                    "--out",
                    str(rs_mod),
                ],
                check=True,
                capture_output=True,
                text=True,
                encoding="utf-8",
            )
            rs_sec = time.perf_counter() - t1

            speedup = py_sec / max(rs_sec, 1e-6)
            print(f"[Rust Stage 1] 1800-frame bake: Python={py_sec:.3f}s vs Rust={rs_sec:.3f}s (speedup={speedup:.1f}x)")
            self.assertGreater(speedup, 2.0)


if __name__ == "__main__":
    unittest.main(verbosity=2)

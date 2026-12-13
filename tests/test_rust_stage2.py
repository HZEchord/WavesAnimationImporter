from __future__ import annotations

import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))

import body_anim
import face_morph
import fmodel_char
import group_bake
import paired_interaction
import retarget
import vmd_motion

RUST_EXE = ROOT / "target" / "release" / "WavesAnimationImporter.exe"
VMD = ROOT / "tests" / "data" / "synthetic.vmd"
FBX = ROOT / "tests" / "data" / "synthetic_mixamo.fbx"
BLENDER = Path(r"C:\Tools\blender-4.2.23-windows-x64\blender.exe")


def _build_vmd_with_morphs_and_eyes() -> bytes:
    header = b"Vocaloid Motion Data 0002\x00\x00\x00\x00\x00" + b"TestModel".ljust(20, b"\x00")
    bone_records = []
    curve64 = bytes([20] * 8 + [107] * 8) + bytes(48)

    def add_bone(jp_name: str, frame: int, pos=(0.0, 0.0, 0.0), quat=(0.0, 0.0, 0.0, 1.0)):
        raw = jp_name.encode("shift_jis").ljust(15, b"\x00")[:15]
        bone_records.append(raw + struct.pack("<I3f4f", frame, *pos, *quat) + curve64)

    add_bone("センター", 0, (0.0, 0.0, 0.0))
    add_bone("センター", 20, (0.0, 0.5, 0.0))
    ang = np.radians(-12.0)
    add_bone("両目", 0, (0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 1.0))
    add_bone("両目", 20, (0.0, 0.0, 0.0), (0.0, float(np.sin(ang / 2)), 0.0, float(np.cos(ang / 2))))

    morph_records = []
    for m_name, f, w in (("あ", 0, 0.0), ("あ", 10, 0.9), ("あ", 20, 0.1), ("笑い", 10, 0.8)):
        raw_m = m_name.encode("shift_jis").ljust(15, b"\x00")[:15]
        morph_records.append(raw_m + struct.pack("<If", f, w))

    out = bytearray(header)
    out += struct.pack("<I", len(bone_records)) + b"".join(bone_records)
    out += struct.pack("<I", len(morph_records)) + b"".join(morph_records)
    for _ in range(4):
        out += struct.pack("<I", 0)
    return bytes(out)


def _make_synthetic_custom_char(sdir: Path, char_id: str) -> tuple[body_anim.Skeleton, Path]:
    base_map = json.loads((ROOT / "skeletons" / "yangyang_bone_map.json").read_text(encoding="utf-8"))
    mesh_dir = sdir / "meshes" / char_id
    tex_dir = mesh_dir / "Textures"
    tex_dir.mkdir(parents=True, exist_ok=True)
    if not (sdir / "hosts.json").is_file():
        (sdir / "hosts.json").write_bytes((ROOT / "skeletons" / "hosts.json").read_bytes())

    n_verts = 64
    (mesh_dir / "Position.buf").write_bytes(np.zeros((n_verts, 3), dtype="<f4").tobytes())
    (mesh_dir / "Vector.buf").write_bytes(np.zeros((n_verts, 8), dtype=np.int8).tobytes())
    (mesh_dir / "Texcoord.buf").write_bytes(np.zeros((n_verts, 8), dtype="<f2").tobytes())
    (mesh_dir / "Color.buf").write_bytes(np.full((n_verts, 4), 255, dtype=np.uint8).tobytes())
    (mesh_dir / "Blend8.buf").write_bytes(np.zeros((n_verts, 8), dtype=np.uint8).tobytes())
    (mesh_dir / "Blend16.buf").write_bytes(np.zeros((n_verts, 16), dtype=np.uint8).tobytes())
    (mesh_dir / "Index.buf").write_bytes(np.arange(60, dtype="<u4").tobytes())
    # Collect all texture roles referenced in hosts.json
    roles = {"diffuse", "normal", "lightmap", "mask", "id", "skin", "outline_diffuse"}
    hosts_data = json.loads((ROOT / "skeletons" / "hosts.json").read_text(encoding="utf-8"))
    for h in hosts_data.get("hosts", {}).values():
        for sec in h.get("sections", []):
            for t in sec.get("textures", []):
                if t.get("role"):
                    roles.add(t["role"])
    for role in roles:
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
    return body_anim.Skeleton.load(bmap_path), bmap_path


def _check_ini_integrity(tc: unittest.TestCase, ini: str, has_alternate: bool = False) -> None:
    tc.assertNotIn("@ACTOR_PARAMS", ini)
    if has_alternate:
        tc.assertNotIn("@PRIMARY_", ini)
    for name in re.findall(r"ref (Resource\w+)", ini):
        tc.assertIn(f"[{name}]", ini, name)
    for name in re.findall(r"run = (CommandList_\w+)", ini):
        tc.assertIn(f"[{name}]", ini, name)
    for name in re.findall(r"ps-t\[(\w+)\]", ini):
        tc.assertIn(f"[{name}]", ini, name)
    depth = 0
    for line in ini.splitlines():
        s = line.strip()
        if not s or s.startswith(";"):
            continue
        if s.startswith("["):
            tc.assertEqual(depth, 0, f"Unclosed if before {s}")
        word = s.split()[0]
        if word == "if":
            depth += 1
        elif word == "endif":
            depth -= 1
        tc.assertGreaterEqual(depth, 0, s)
    tc.assertEqual(depth, 0)


class RustStage2ParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not RUST_EXE.is_file():
            raise unittest.SkipTest(f"Rust release binary not found: {RUST_EXE}")
        cls.rover_sk = body_anim.Skeleton.load(ROOT / "skeletons" / "rover_male_bone_map.json")
        cls.yang_sk = body_anim.Skeleton.load(ROOT / "skeletons" / "yangyang_bone_map.json")

    def _run(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [str(RUST_EXE), *args],
            check=True,
            capture_output=True,
            text=True,
            encoding="utf-8",
        )

    def test_1_vmd_retarget_morphs_and_eye_gaze_parity(self):
        py_src = vmd_motion.VmdMotion.load(VMD).sample()
        py_clip, _ = retarget.retarget(py_src, self.rover_sk, name="synth")
        py_w = self.rover_sk.fk(self.rover_sk.locals_from_clip(body_anim.validate_clip(py_clip, self.rover_sk)))

        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            out_clip = tpath / "vmd_clip.json"
            self._run("import-motion", "--input", str(VMD), "--skeleton", "rover_male", "--out", str(out_clip), "--name", "synth")
            rs_raw = json.loads(out_clip.read_text(encoding="utf-8"))
            rs_clip = body_anim.validate_clip(rs_raw, self.rover_sk)
            rs_w = self.rover_sk.fk(self.rover_sk.locals_from_clip(rs_clip))
            pos_diff = float(np.max(np.abs(py_w[:, :, :3, 3] - rs_w[:, :, :3, 3])))
            self.assertLess(pos_diff, 1e-3, f"VMD FK pos diff={pos_diff}")

            # VMD with facial morphs and 両目 eye gaze
            vmd2_bytes = _build_vmd_with_morphs_and_eyes()
            vmd2_path = tpath / "morph_eyes.vmd"
            vmd2_path.write_bytes(vmd2_bytes)
            py_src2 = vmd_motion.VmdMotion(vmd2_bytes).sample()
            py_clip2, _ = retarget.retarget(py_src2, self.rover_sk, name="sing")
            rs_clip2_path = tpath / "sing.json"
            self._run("import-motion", "--input", str(vmd2_path), "--skeleton", "rover_male", "--out", str(rs_clip2_path), "--name", "sing")
            rs_clip2 = json.loads(rs_clip2_path.read_text(encoding="utf-8"))
            for ch, arr in py_clip2["morphs"].items():
                self.assertIn(ch, rs_clip2["morphs"])
                mdiff = float(np.max(np.abs(np.array(arr) - np.array(rs_clip2["morphs"][ch]))))
                self.assertLess(mdiff, 1e-4, f"morph {ch} diff={mdiff}")

    def test_2_ufbx_fbx_import_zero_blender_and_parity(self):
        self.assertTrue(FBX.is_file())
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            out_clip = tpath / "fbx_clip.json"
            out_inplace = tpath / "fbx_inplace.json"
            self._run("import-motion", "--input", str(FBX), "--skeleton", "rover_male", "--out", str(out_clip), "--name", "synthetic")
            self._run("import-motion", "--input", str(FBX), "--skeleton", "rover_male", "--out", str(out_inplace), "--in-place")

            rs_raw = json.loads(out_clip.read_text(encoding="utf-8"))
            self.assertEqual(rs_raw["frame_count"], 60)
            self.assertAlmostEqual(rs_raw["fps"], 30.0)
            rs_clip = body_anim.validate_clip(rs_raw, self.rover_sk)
            rs_w = self.rover_sk.fk(self.rover_sk.locals_from_clip(rs_clip))

            rs_in_w = self.rover_sk.fk(self.rover_sk.locals_from_clip(body_anim.validate_clip(json.loads(out_inplace.read_text(encoding="utf-8")), self.rover_sk)))
            pel_i = self.rover_sk.index["Bip001Pelvis"]
            tb = retarget.body_basis({t: self.rover_sk.bind[self.rover_sk.index[t], :3, 3] for t in retarget.REQUIRED})
            right, up, forward = tb.T
            p_in = rs_in_w[:, pel_i, :3, 3]
            self.assertLess(float(np.abs((p_in - p_in[0]) @ forward).max()), 1e-3)

            # Verify expected poses
            arm0 = rs_w[0, self.rover_sk.index["Bip001LHand"], :3, 3] - rs_w[0, self.rover_sk.index["Bip001LUpperArm"], :3, 3]
            self.assertLess(float(arm0 @ right / np.linalg.norm(arm0)), -0.95)
            arm30 = rs_w[30, self.rover_sk.index["Bip001LHand"], :3, 3] - rs_w[30, self.rover_sk.index["Bip001LUpperArm"], :3, 3]
            self.assertGreater(float(arm30 @ forward / np.linalg.norm(arm30)), 0.9)

            # Compare against Blender extraction when available
            if BLENDER.is_file():
                npz_path = tpath / "blender_ref.npz"
                subprocess.run(
                    [str(BLENDER), "--background", "--factory-startup", "--python",
                     str(ROOT / "tools" / "blender_extract_motion.py"), "--", str(FBX), str(npz_path)],
                    check=True,
                    capture_output=True,
                )
                with np.load(npz_path) as data:
                    py_src = {k: data[k] for k in data.files}
                py_clip, _ = retarget.retarget(py_src, self.rover_sk, name="synthetic")
                py_w = self.rover_sk.fk(self.rover_sk.locals_from_clip(body_anim.validate_clip(py_clip, self.rover_sk)))
                pos_diff = float(np.max(np.abs(py_w[:, :, :3, 3] - rs_w[:, :, :3, 3])))
                self.assertLess(pos_diff, 5e-2, f"ufbx vs Blender FBX FK pos diff={pos_diff}")
                print(f"\n[Rust Stage 2] ufbx vs Blender FBX parity max diff: {pos_diff:.2e} cm")

    def test_3_foot_ik_and_paired_1to1_scale_parity(self):
        py_src = vmd_motion.VmdMotion.load(VMD).sample()
        rover_scale = retarget.leg_height_scale(py_src, self.rover_sk)

        res = self._run("import-motion", "--input", str(VMD), "--skeleton", "rover_male", "--print-scale-only")
        rs_scale = json.loads(res.stdout)["leg_height_scale"]
        self.assertAlmostEqual(rover_scale, rs_scale, places=6)

        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            p1_noik = tpath / "rover_noik.json"
            p2_noik = tpath / "yang_noik.json"
            p1 = tpath / "rover.json"
            p2 = tpath / "yang.json"
            for sk_name, out_p in (("rover_male", p1_noik), ("yangyang", p2_noik)):
                self._run(
                    "import-motion", "--input", str(VMD), "--skeleton", sk_name,
                    "--out", str(out_p), "--fixed-scale", repr(rs_scale), "--preserve-origin"
                )
            for sk_name, out_p in (("rover_male", p1), ("yangyang", p2)):
                self._run(
                    "import-motion", "--input", str(VMD), "--skeleton", sk_name,
                    "--out", str(out_p), "--fixed-scale", repr(rs_scale), "--preserve-origin", "--foot-ik"
                )

            c_r = body_anim.validate_clip(json.loads(p1.read_text(encoding="utf-8")), self.rover_sk)
            c_y = body_anim.validate_clip(json.loads(p2.read_text(encoding="utf-8")), self.yang_sk)
            py_c_r, _ = retarget.retarget(py_src, self.rover_sk, fixed_scale=rover_scale, preserve_origin=True, foot_ik=True)
            py_c_y, _ = retarget.retarget(py_src, self.yang_sk, fixed_scale=rover_scale, preserve_origin=True, foot_ik=True)

            w_y_rs = self.yang_sk.fk(self.yang_sk.locals_from_clip(c_y))
            w_y_py = self.yang_sk.fk(self.yang_sk.locals_from_clip(body_anim.validate_clip(py_c_y, self.yang_sk)))
            diff = float(np.max(np.abs(w_y_rs[:, :, :3, 3] - w_y_py[:, :, :3, 3])))
            self.assertLess(diff, 1e-3, f"foot_ik parity diff={diff}")

            w_r_rs = self.rover_sk.fk(self.rover_sk.locals_from_clip(c_r))
            w_r_py = self.rover_sk.fk(self.rover_sk.locals_from_clip(body_anim.validate_clip(py_c_r, self.rover_sk)))
            self.assertLess(float(np.max(np.abs(w_r_rs[:, :, :3, 3] - w_r_py[:, :, :3, 3]))), 1e-3)

            # Without foot_ik, fixed_scale + preserve_origin locks pelvis world displacement 1:1 identically
            w_r0 = self.rover_sk.fk(self.rover_sk.locals_from_clip(body_anim.validate_clip(json.loads(p1_noik.read_text(encoding="utf-8")), self.rover_sk)))
            w_y0 = self.yang_sk.fk(self.yang_sk.locals_from_clip(body_anim.validate_clip(json.loads(p2_noik.read_text(encoding="utf-8")), self.yang_sk)))
            d_r = w_r0[:, self.rover_sk.index["Bip001Pelvis"], :3, 3] - self.rover_sk.bind[self.rover_sk.index["Bip001Pelvis"], :3, 3]
            d_y = w_y0[:, self.yang_sk.index["Bip001Pelvis"], :3, 3] - self.yang_sk.bind[self.yang_sk.index["Bip001Pelvis"], :3, 3]
            np.testing.assert_allclose(d_r, d_y, atol=1e-3)

    def test_4_nine_paired_interaction_poses_gaze_and_natural_idle(self):
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            idle_path = tpath / "idle.json"
            self._run("import-motion", "--input", "__builtin_idle__", "--skeleton", "yangyang", "--out", str(idle_path))
            rs_idle = body_anim.validate_clip(json.loads(idle_path.read_text(encoding="utf-8")), self.yang_sk)
            py_idle = paired_interaction.generate_natural_idle_clip(self.yang_sk)
            w_rs_idle = self.yang_sk.fk(self.yang_sk.locals_from_clip(rs_idle))
            w_py_idle = self.yang_sk.fk(self.yang_sk.locals_from_clip(body_anim.validate_clip(py_idle, self.yang_sk)))
            self.assertLess(float(np.max(np.abs(w_rs_idle[:, :, :3, 3] - w_py_idle[:, :, :3, 3]))), 1e-3)

            worst = 0.0
            for action, (_lbl, place) in paired_interaction.INTERACTION_PRESETS.items():
                out_p = tpath / f"host_{action}.json"
                gaze_p = tpath / f"gaze_{action}.json"
                self._run(
                    "host-interaction",
                    "--host", "rover_male",
                    "--partner", "yangyang",
                    "--partner-clip", str(idle_path),
                    "--action", action,
                    "--right", str(place["right"]),
                    "--forward", str(place["forward"]),
                    "--up", str(place["up"]),
                    "--yaw", str(place["yaw"]),
                    "--offset", "1.0,-1.5,2.0",
                    "--out", str(out_p),
                    "--gaze-out", str(gaze_p),
                )
                rs_h = body_anim.validate_clip(json.loads(out_p.read_text(encoding="utf-8")), self.rover_sk)
                py_h = paired_interaction.generate_host_interaction_clip(
                    self.rover_sk, self.yang_sk, py_idle, action, place, contact_offset_cm=(1.0, -1.5, 2.0)
                )
                w_rs_h = self.rover_sk.fk(self.rover_sk.locals_from_clip(rs_h))
                w_py_h = self.rover_sk.fk(self.rover_sk.locals_from_clip(body_anim.validate_clip(py_h, self.rover_sk)))
                diff = float(np.max(np.abs(w_rs_h[:, :, :3, 3] - w_py_h[:, :, :3, 3])))
                worst = max(worst, diff)
                self.assertLess(diff, 1e-3, f"interaction {action} diff={diff}")

                py_gaze = paired_interaction.compute_partner_gaze_yaw(self.rover_sk, self.yang_sk, py_idle, place)
                rs_gaze = np.array(json.loads(gaze_p.read_text(encoding="utf-8")), dtype=np.float32)
                self.assertLess(float(np.max(np.abs(py_gaze - rs_gaze))), 1e-3, action)

            print(f"[Rust Stage 2] all 9 paired IK poses max diff: {worst:.2e} cm")

    def test_5_bake_stage_group_and_live_spawn_config_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            sdir = tpath / "skels"
            p_sk, p_bmap = _make_synthetic_custom_char(sdir, "stage_idol")
            c_sk, c_bmap = _make_synthetic_custom_char(sdir, "stage_alt")

            vmd_clip_path = tpath / "partner_clip.json"
            self._run("import-motion", "--input", str(VMD), "--skeleton", str(p_bmap), "--out", str(vmd_clip_path))
            p_clip = body_anim.load_clip(vmd_clip_path, p_sk)

            # Case A: rover_male host (native pose host_anim_enabled=False, hide_host=True) + spawn partner
            py_mod = tpath / "py_stage_a"
            rs_mod = tpath / "rs_stage_a"
            dummy_host_clip = {
                "format": body_anim.FORMAT_NAME, "version": 1, "name": "原動作",
                "fps": 30.0, "loop": True, "frame_count": 2, "tracks": {},
            }
            (py_mod / "Shaders").mkdir(parents=True, exist_ok=True)
            (py_mod / "Shaders" / "BodyPoseOverride.hlsl").write_bytes(
                (ROOT / "mod" / "WuWaBodyAnim" / "Shaders" / "BodyPoseOverride.hlsl").read_bytes()
            )
            body_anim.bake_slots_to_mod(
                self.rover_sk, {1: dummy_host_clip}, py_mod, "f02baf77", spring=True, host_anim_enabled=False
            )
            hosts = fmodel_char.load_hosts(sdir)["hosts"]
            group_bake.add_partners(
                py_mod,
                hosts["rover_male"],
                [1],
                [{"skeleton": p_sk, "name": "偶像測試", "clips": {1: p_clip}, "mode": "spawn", "right": 15.0, "forward": 80.0, "up": 0.0, "yaw": 180.0}],
                spring=True,
                hide_host=True,
            )

            job_a = {
                "host_skeleton": "rover_male",
                "host_id": "rover_male",
                "skeletons_dir": str(sdir),
                "host_clips": {},
                "host_anim_enabled": False,
                "out_dir": str(rs_mod),
                "spring": True,
                "hide_host": True,
                "partners": [
                    {
                        "skeleton": str(p_bmap),
                        "name": "偶像測試",
                        "mode": "spawn",
                        "right": 15.0,
                        "forward": 80.0,
                        "up": 0.0,
                        "yaw": 180.0,
                        "clips": {"1": str(vmd_clip_path)},
                    }
                ],
            }
            job_a_path = tpath / "job_a.json"
            job_a_path.write_text(json.dumps(job_a), encoding="utf-8")
            self._run("bake-stage", "--config", str(job_a_path))

            py_bufs = sorted((py_mod / "Buffers").glob("*.buf"))
            rs_bufs = sorted((rs_mod / "Buffers").glob("*.buf"))
            self.assertEqual([p.name for p in py_bufs], [p.name for p in rs_bufs])
            for pb, rb in zip(py_bufs, rs_bufs):
                if pb.name.startswith("Morph_"):
                    self.assertLess(float(np.max(np.abs(np.fromfile(pb, dtype="<f4") - np.fromfile(rb, dtype="<f4")))), 1e-4)
                else:
                    pa = np.fromfile(pb, dtype=body_anim.ENTRY_DTYPE)
                    ra = np.fromfile(rb, dtype=body_anim.ENTRY_DTYPE)
                    self.assertTrue(np.array_equal(pa["bone"], ra["bone"]), pb.name)
                    self.assertLess(float(np.max(np.abs(pa["m"] - ra["m"]))), 1e-3, pb.name)

            rs_ini = (rs_mod / "mod.ini").read_text(encoding="utf-8")
            _check_ini_integrity(self, rs_ini)
            self.assertIn("global $hide_host = 1", rs_ini)
            self.assertIn("global $body_anim_enabled = 0", rs_ini)
            self.assertIn("[CustomShaderFaceMorph]", rs_ini)

            # Live SpawnConfig.ini update must not touch .buf mtime
            any_buf = next((rs_mod / "Buffers").glob("Pose_P1_*.buf"))
            mtime0 = any_buf.stat().st_mtime_ns
            job_a["partners"][0]["forward"] = 42.5
            job_a["hide_host"] = False
            job_a_path.write_text(json.dumps(job_a), encoding="utf-8")
            self._run("write-spawn-config", "--config", str(job_a_path))
            self.assertEqual(any_buf.stat().st_mtime_ns, mtime0)
            cfg_txt = (rs_mod / "SpawnConfig.ini").read_text(encoding="utf-8")
            self.assertIn("post $p1_forward = 42.5", cfg_txt)
            self.assertIn("post $hide_host = 0", cfg_txt)

            # Case B: custom mesh host + alternate mode
            rs_mod_b = tpath / "rs_stage_b"
            job_b = {
                "host_skeleton": str(p_bmap),
                "host_clips": {"1": str(vmd_clip_path)},
                "host_anim_enabled": True,
                "out_dir": str(rs_mod_b),
                "spring": False,
                "partners": [
                    {
                        "skeleton": str(c_bmap),
                        "name": "替換主角",
                        "mode": "alternate",
                        "clips": {"1": str(vmd_clip_path)},
                    }
                ],
            }
            job_b_path = tpath / "job_b.json"
            job_b_path.write_text(json.dumps(job_b), encoding="utf-8")
            self._run("bake-stage", "--config", str(job_b_path))
            ini_b = (rs_mod_b / "mod.ini").read_text(encoding="utf-8")
            _check_ini_integrity(self, ini_b, has_alternate=True)
            self.assertIn("$char_sel = 0, 1", ini_b)
            self.assertIn("if $char_sel == 0", ini_b)
            self.assertIn("if $char_sel == 1", ini_b)


if __name__ == "__main__":
    unittest.main(verbosity=2)

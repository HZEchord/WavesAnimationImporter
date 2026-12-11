from __future__ import annotations

import ctypes
import os
import re
import struct
import sys
import tempfile
import unittest
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

import numpy as np
from PySide6.QtGui import QPixmap
from PySide6.QtWidgets import QApplication

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))

import bgm_player
import body_anim
import face_morph
import fmodel_char
import group_bake
import library
import paired_interaction
import preview_dialog
import retarget
import vmd_motion


def _make_synthetic_custom_char(sdir: Path, char_id: str = "test_idol", with_morphs: bool = True) -> body_anim.Skeleton:
    """基於 rover_male 骨架建立一個輕量自訂網格角色（含 MorphIndices.buf + MorphDeltas.buf），供離線無依賴單元測試。"""
    import json

    base_map = json.loads((ROOT / "skeletons" / "rover_male_bone_map.json").read_text(encoding="utf-8"))
    mesh_dir = sdir / "meshes" / char_id
    tex_dir = mesh_dir / "Textures"
    tex_dir.mkdir(parents=True, exist_ok=True)
    if not (sdir / "hosts.json").is_file():
        (sdir / "hosts.json").write_bytes((ROOT / "skeletons" / "hosts.json").read_bytes())

    n_verts = 64
    pos = np.zeros((n_verts, 3), dtype="<f4")
    pos[:, 2] = np.linspace(0.0, 160.0, n_verts)
    (mesh_dir / "Position.buf").write_bytes(pos.tobytes())
    (mesh_dir / "Vector.buf").write_bytes(np.zeros((n_verts, 8), dtype=np.int8).tobytes())
    (mesh_dir / "Texcoord.buf").write_bytes(np.zeros((n_verts, 8), dtype="<f2").tobytes())
    (mesh_dir / "Color.buf").write_bytes(np.full((n_verts, 4), 255, dtype=np.uint8).tobytes())
    b8 = np.zeros((n_verts, 8), dtype=np.uint8)
    b8[:, 4] = 255
    (mesh_dir / "Blend8.buf").write_bytes(b8.tobytes())
    b16 = np.zeros((n_verts, 16), dtype=np.uint8)
    b16[:, 8] = 255
    (mesh_dir / "Blend16.buf").write_bytes(b16.tobytes())
    idx = np.arange(60, dtype="<u4")
    (mesh_dir / "Index.buf").write_bytes(idx.tobytes())

    for role in ("diffuse", "normal", "lightmap", "mask", "id", "skin", "outline_diffuse"):
        (tex_dir / f"_fallback_{role}.dds").write_bytes(b"DDS " + b"\x00" * 124)

    if with_morphs:
        m_idx = np.array([2, 5, 9, 14, 21], dtype="<u4")
        m_del = np.zeros((len(m_idx), face_morph.NUM_CHANNELS, 4), dtype="<f4")
        m_del[:, 0, 2] = -0.8   # A 口型位移
        m_del[:, 8, 2] = -0.4   # E_Close 眨眼位移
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
            "local_to_skeleton": {"0": base_map["bones"][0]["index"] if "index" in base_map["bones"][0] else 0, "1": 5},
            "textures": {},
        }
    ]
    bmap_path = sdir / f"{char_id}_bone_map.json"
    bmap_path.write_text(json.dumps(custom_map, ensure_ascii=False), encoding="utf-8")
    return body_anim.Skeleton.load(bmap_path)


def _build_vmd_with_morphs_and_eyes() -> bytes:
    """組裝一份含身體骨、両目視線骨與表情（あ、笑い）的測試 VMD 二進位資料。"""
    header = b"Vocaloid Motion Data 0002\x00\x00\x00\x00\x00" + b"TestModel".ljust(20, b"\x00")
    bone_records = []
    curve64 = bytes([20, 20, 20, 20, 20, 20, 20, 20, 107, 107, 107, 107, 107, 107, 107, 107]) + bytes(48)

    def add_bone(jp_name: str, frame: int, pos=(0.0, 0.0, 0.0), quat=(0.0, 0.0, 0.0, 1.0)):
        raw = jp_name.encode("shift_jis").ljust(15, b"\x00")[:15]
        bone_records.append(raw + struct.pack("<I3f4f", frame, *pos, *quat) + curve64)

    add_bone("センター", 0, (0.0, 0.0, 0.0))
    add_bone("センター", 20, (0.0, 0.5, 0.0))
    # 両目繞 Y 軸轉約 -12 度（看向左方 -> +X）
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
    for _ in range(4):   # camera, light, shadow, ik_switch = 0
        out += struct.pack("<I", 0)
    return bytes(out)


class Optimizations1To5Tests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = QApplication.instance() or QApplication([])
        cls.rover_sk = body_anim.Skeleton.load(ROOT / "skeletons" / "rover_male_bone_map.json")
        cls.yang_sk = body_anim.Skeleton.load(ROOT / "skeletons" / "yangyang_bone_map.json")

    def test_1_face_morph_hlsl_compiles_with_d3dcompiler(self):
        hlsl_path = ROOT / "mod" / "WuWaBodyAnim" / "Shaders" / "FaceMorphOverride.hlsl"
        self.assertTrue(hlsl_path.is_file())
        src = hlsl_path.read_bytes()
        d3d = ctypes.windll.d3dcompiler_47
        code_blob = ctypes.c_void_p()
        err_blob = ctypes.c_void_p()
        hr = d3d.D3DCompile(
            src, len(src), b"FaceMorphOverride.hlsl", None, None, b"main", b"cs_5_0",
            0, 0, ctypes.byref(code_blob), ctypes.byref(err_blob),
        )
        self.assertEqual(hr, 0, f"FaceMorphOverride.hlsl D3DCompile failed: hr={hr:#x}")

    def test_2_vmd_facial_morphs_and_eye_gaze_bake_pipeline(self):
        vmd = vmd_motion.VmdMotion(_build_vmd_with_morphs_and_eyes())
        src = vmd.sample()
        self.assertIn("morphs", src)
        self.assertGreater(float(np.max(src["morphs"]["A"])), 0.85)
        self.assertGreater(float(np.max(src["morphs"]["E_Smile_L"])), 0.75)
        self.assertGreater(float(np.max(src["morphs"]["Pupil_L"])), 0.4)

        clip, _ = retarget.retarget(src, self.rover_sk, name="sing_test")
        self.assertIn("morphs", clip)
        validated = body_anim.validate_clip(clip, self.rover_sk)
        self.assertIn("morphs", validated)

        # 自動眨眼：當無閉眼／笑眼軌且長度 >= 4 秒時自動產生柔和眨眼
        long_silent_clip = {"format": body_anim.FORMAT_NAME, "version": 1, "name": "idle", "fps": 30.0, "loop": True, "frame_count": 150, "tracks": {}}
        w_blink = face_morph.build_morph_weights(long_silent_clip, 150, 30.0, auto_blink=True)
        self.assertEqual(w_blink.shape, (150, 16))
        self.assertGreater(float(np.max(w_blink[:, face_morph.CHANNEL_INDEX["E_Close"]])), 0.8)
        self.assertAlmostEqual(float(w_blink[0, face_morph.CHANNEL_INDEX["E_Close"]]), 0.0, places=5)

        # 完整烘焙至自訂網格主角色 + 同框生成夥伴，驗證 Morph 緩衝區與 mod.ini if/endif 平衡
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            sdir = tpath / "skels"
            idol_sk = _make_synthetic_custom_char(sdir, "test_idol", with_morphs=True)
            partner_sk = _make_synthetic_custom_char(sdir, "test_partner", with_morphs=True)
            mod_out = tpath / "mod_out"

            idol_clip, _ = retarget.retarget(src, idol_sk, name="idol_sing")
            p_clip, _ = retarget.retarget(src, partner_sk, name="partner_sing")
            body_anim.bake_slots_to_mod(idol_sk, {1: idol_clip, 2: idol_clip}, mod_out, "f02baf77", spring=False)

            hosts = fmodel_char.load_hosts(ROOT / "skeletons")["hosts"]
            group_bake.add_partners(
                mod_out,
                hosts["yangyang"],
                [1, 2],
                [{"skeleton": partner_sk, "name": "測試夥伴", "clips": {1: p_clip}, "right": 0.0, "forward": 100.0, "up": 0.0, "yaw": 180.0, "mode": "spawn"}],
                spring=False,
            )

            self.assertTrue((mod_out / "Shaders" / "FaceMorphOverride.hlsl").is_file())
            self.assertTrue((mod_out / "Buffers" / "Morph_Main.buf").is_file())
            self.assertTrue((mod_out / "Buffers" / "Morph_Main_S2.buf").is_file())
            self.assertTrue((mod_out / "Buffers" / "Morph_P1_C1.buf").is_file())
            ini_text = (mod_out / "mod.ini").read_text(encoding="utf-8")
            ifs = len(re.findall(r"^\s*if\b", ini_text, flags=re.M))
            endifs = len(re.findall(r"^\s*endif\b", ini_text, flags=re.M))
            self.assertEqual(ifs, endifs, f"Unbalanced if/endif in mod.ini: if={ifs}, endif={endifs}")
            self.assertIn("[CustomShaderFaceMorph]", ini_text)

    def test_3_all_nine_interaction_poses_and_partner_gaze(self):
        self.assertEqual(len(paired_interaction.INTERACTION_PRESETS), 9)
        p_clip = {
            "format": body_anim.FORMAT_NAME, "version": 1, "name": "partner_idle",
            "fps": 30.0, "loop": True, "frame_count": 12, "tracks": {},
        }
        idx = self.rover_sk.index
        l_u1 = float(np.linalg.norm(self.rover_sk.bind[idx["Bip001LForearm"], :3, 3] - self.rover_sk.bind[idx["Bip001LUpperArm"], :3, 3]))
        l_u2 = float(np.linalg.norm(self.rover_sk.bind[idx["Bip001LHand"], :3, 3] - self.rover_sk.bind[idx["Bip001LForearm"], :3, 3]))
        r_u1 = float(np.linalg.norm(self.rover_sk.bind[idx["Bip001RForearm"], :3, 3] - self.rover_sk.bind[idx["Bip001RUpperArm"], :3, 3]))
        r_u2 = float(np.linalg.norm(self.rover_sk.bind[idx["Bip001RHand"], :3, 3] - self.rover_sk.bind[idx["Bip001RForearm"], :3, 3]))

        for action, (_, preset_place) in paired_interaction.INTERACTION_PRESETS.items():
            h_clip = paired_interaction.generate_host_interaction_clip(
                host_sk=self.rover_sk,
                partner_sk=self.yang_sk,
                partner_clip=p_clip,
                action=action,
                placement=preset_place,
            )
            validated = body_anim.validate_clip(h_clip, self.rover_sk)
            w = self.rover_sk.fk(self.rover_sk.locals_from_clip(validated))
            # 驗證所有旋轉嚴格正交且雙臂零拉伸
            rot = w[:, :, :3, :3]
            self.assertTrue(np.allclose(rot @ np.swapaxes(rot, -1, -2), np.eye(3), atol=1e-4), action)
            got_lu1 = np.linalg.norm(w[:, idx["Bip001LForearm"], :3, 3] - w[:, idx["Bip001LUpperArm"], :3, 3], axis=1)
            got_lu2 = np.linalg.norm(w[:, idx["Bip001LHand"], :3, 3] - w[:, idx["Bip001LForearm"], :3, 3], axis=1)
            got_ru1 = np.linalg.norm(w[:, idx["Bip001RForearm"], :3, 3] - w[:, idx["Bip001RUpperArm"], :3, 3], axis=1)
            got_ru2 = np.linalg.norm(w[:, idx["Bip001RHand"], :3, 3] - w[:, idx["Bip001RForearm"], :3, 3], axis=1)
            self.assertTrue(np.allclose(got_lu1, l_u1, atol=1e-3), action)
            self.assertTrue(np.allclose(got_lu2, l_u2, atol=1e-3), action)
            self.assertTrue(np.allclose(got_ru1, r_u1, atol=1e-3), action)
            self.assertTrue(np.allclose(got_ru2, r_u2, atol=1e-3), action)

        # 夥伴面對主控且站偏右側 (right=+30, forward=80, yaw=180) 時，主控位於夥伴的右前方 -> gaze_yaw < 0 (Pupil_R)
        gaze_r = paired_interaction.compute_partner_gaze_yaw(
            self.rover_sk, self.yang_sk, p_clip, {"right": 30.0, "forward": 80.0, "up": 0.0, "yaw": 180.0}
        )
        gaze_l = paired_interaction.compute_partner_gaze_yaw(
            self.rover_sk, self.yang_sk, p_clip, {"right": -30.0, "forward": 80.0, "up": 0.0, "yaw": 180.0}
        )
        self.assertLess(float(np.mean(gaze_r)), -3.0)
        self.assertGreater(float(np.mean(gaze_l)), 3.0)

    def test_4_foot_locking_ik_prevents_floating_on_cross_height_1to1(self):
        # 建立 10 幀站立 VMD 動作，以高個子男漂泊者的 1.4 倍誇張 fixed_scale 套用到秧秧，
        # 未開 foot_ik 時骨盆與腳踝若被抬高或偏移，開啟 foot_ik=True 後雙腳仍貼合地面且腿長零變形
        vmd = vmd_motion.VmdMotion(_build_vmd_with_morphs_and_eyes())
        src = vmd.sample()
        # 模擬來源骨盆被向上拉高但雙腳在來源其實踩在地上（常見跨比例 1:1 浮空情境）
        high_scale = retarget.leg_height_scale(src, self.rover_sk) * 1.25
        src_lifted = dict(src)
        frames_mod = src["frames"].copy()
        pel_s = list(src["names"]).index("下半身")
        frames_mod[:, pel_s, 1, 3] += 0.8   # 骨盆微抬而足首仍在地面
        src_lifted["frames"] = frames_mod

        clip_no_ik, _ = retarget.retarget(src_lifted, self.yang_sk, fixed_scale=high_scale, foot_ik=False)
        clip_ik, _ = retarget.retarget(src_lifted, self.yang_sk, fixed_scale=high_scale, foot_ik=True)

        w_no = self.yang_sk.fk(self.yang_sk.locals_from_clip(body_anim.validate_clip(clip_no_ik, self.yang_sk)))
        w_ik = self.yang_sk.fk(self.yang_sk.locals_from_clip(body_anim.validate_clip(clip_ik, self.yang_sk)))

        lf = self.yang_sk.index["Bip001LFoot"]
        bind_floor_z = float(self.yang_sk.bind[lf, 2, 3])
        err_no = abs(float(w_no[0, lf, 2, 3]) - bind_floor_z)
        err_ik = abs(float(w_ik[0, lf, 2, 3]) - bind_floor_z)
        self.assertLess(err_ik, err_no)
        self.assertLess(err_ik, 0.8)

        # 驗證腿段長度完全守恆
        lt, lc = self.yang_sk.index["Bip001LThigh"], self.yang_sk.index["Bip001LCalf"]
        l1_bind = float(np.linalg.norm(self.yang_sk.bind[lc, :3, 3] - self.yang_sk.bind[lt, :3, 3]))
        l2_bind = float(np.linalg.norm(self.yang_sk.bind[lf, :3, 3] - self.yang_sk.bind[lc, :3, 3]))
        self.assertTrue(np.allclose(np.linalg.norm(w_ik[:, lc, :3, 3] - w_ik[:, lt, :3, 3], axis=1), l1_bind, atol=1e-3))
        self.assertTrue(np.allclose(np.linalg.norm(w_ik[:, lf, :3, 3] - w_ik[:, lc, :3, 3], axis=1), l2_bind, atol=1e-3))

    def test_5_dual_actor_3d_stage_preview_and_bgm_sync(self):
        with tempfile.TemporaryDirectory() as tmp:
            tpath = Path(tmp)
            idol_sk = _make_synthetic_custom_char(tpath / "skels", "idol_preview", with_morphs=True)
            idle_clip = {"format": body_anim.FORMAT_NAME, "version": 1, "name": "idle", "fps": 30.0, "loop": True, "frame_count": 10, "tracks": {}}
            host_clip = paired_interaction.generate_host_interaction_clip(
                self.rover_sk, idol_sk, idle_clip, "hold_hands", {"right": 48.0, "forward": 4.0, "up": 0.0, "yaw": 0.0}
            )
            actors = [
                preview_dialog.build_stage_actor("主控：漂泊者", self.rover_sk, host_clip, palette_index=0),
                preview_dialog.build_stage_actor("#1 偶像角色", idol_sk, idle_clip, right_cm=48.0, forward_cm=4.0, yaw_deg=0.0, palette_index=1),
            ]
            self.assertIsNotNone(actors[1]["silhouette"])
            dlg = preview_dialog.StagePreviewDialog("漂泊者 × 偶像角色", actors, fps=30.0)
            dlg.seek(5)
            pix = QPixmap(640, 480)
            dlg.view.resize(640, 480)
            dlg.view.render(pix)
            dlg.timer.stop()
            self.assertFalse(pix.isNull())

            # BGM 自動同名搜尋與按鍵邊緣觸發測試
            mdir = tpath / "motions"
            mdir.mkdir()
            mp3 = mdir / "Specialist.mp3"
            mp3.write_bytes(b"ID3" + b"\x00" * 32)
            matched = bgm_player.find_matching_bgm(mdir / "Specialist_motion.vmd", [mdir])
            self.assertEqual(matched, mp3.resolve())

            events = []
            poller = bgm_player.BgmKeySyncPoller(
                on_restart_f5=lambda: events.append("F5"),
                on_toggle_f7=lambda: events.append("F7"),
                on_slot_key=lambda s: events.append(f"S{s}"),
            )
            poller.handle_key_snapshot({bgm_player.VK_F5})
            poller.handle_key_snapshot({bgm_player.VK_F5})          # 按住不放不重複觸發
            poller.handle_key_snapshot(set())
            poller.handle_key_snapshot({bgm_player.VK_MENU, bgm_player.VK_NUMPAD1 + 2})   # Alt + NumPad3
            poller.handle_key_snapshot({bgm_player.VK_F7})
            self.assertEqual(events, ["F5", "S3", "F7"])


if __name__ == "__main__":
    unittest.main(verbosity=2)

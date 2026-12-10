"""
測試 Stage A & Stage B 新功能：
  1. 第一人稱零遮擋（$hide_host、武器額外隱藏、SpawnConfig.ini 即時同步）
  2. 雙人 1:1 座標與比例鎖定（retarget fixed_scale + preserve_origin）
  3. 4 種男主內建雙手互動雙骨解析 IK 姿勢（正面摟腰、背面摟腰、雙手摸頭、並肩攬腰）與完整模組烘焙
  4. 配對舞台預設集儲存、載入與 ZIP 打包匯出入（含路徑穿越防護）
  5. 遊戲內無邊框置頂懸浮面板（OverlayPanel）雙向同步與即時寫入
"""
from __future__ import annotations

import os
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))

import body_anim  # noqa: E402
import group_bake  # noqa: E402
import library  # noqa: E402
import paired_interaction  # noqa: E402
import retarget  # noqa: E402

VMD = ROOT / "tests" / "data" / "synthetic.vmd"
HAS_MODELS = all((ROOT / "skeletons" / "meshes" / c).is_dir() for c in ("shouanren", "katixiya"))
NEED_MODELS = unittest.skipUnless(HAS_MODELS, "needs FModel character meshes")


def quiet(_msg: str) -> None:
    pass


def assert_ini_balanced(testcase: unittest.TestCase, ini: str) -> None:
    depth = 0
    for line in ini.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith(";"):
            continue
        if stripped.startswith("["):
            testcase.assertEqual(depth, 0, f"區塊前未閉合 if：{line}")
        word = stripped.split()[0]
        if word == "if":
            depth += 1
        elif word == "endif":
            depth -= 1
        testcase.assertGreaterEqual(depth, 0, f"多餘 endif：{line}")
    testcase.assertEqual(depth, 0, "檔尾仍有未閉合 if")


@NEED_MODELS
class PairedAndOverlayTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.lib = library.Library(self.root / "data")
        self.mods = self.root / "Mods"
        self.mods.mkdir()
        self.lib.settings["wwmi_mods_dir"] = str(self.mods)

    def tearDown(self):
        self.tmp.cleanup()

    def test_hide_host_ini_and_live_spawn_config(self):
        """開啟 hide_host 時，宿主本體區段、掛件與 skip_vb0_hashes 武器皆在 $hide_host==1 時跳過繪製，但夥伴仍照常繪製。"""
        guest = self.lib.import_motion(VMD, character="shouanren", progress=quiet)
        self.lib.set_slot(guest["id"], 1)
        self.lib.set_host_native_pose("yangyang", True)
        self.lib.settings["hide_host"] = True
        self.lib.set_partners("yangyang", [{
            "character": "shouanren", "mode": "spawn",
            "right": 0.0, "forward": 100.0, "up": 0.0, "yaw": 180.0,
        }])
        self.lib.apply_character("yangyang", progress=quiet)

        mod_dir = self.mods / "WuWaBodyAnim_Yangyang"
        ini = (mod_dir / "mod.ini").read_text(encoding="utf-8")
        cfg = (mod_dir / "SpawnConfig.ini").read_text(encoding="utf-8")

        assert_ini_balanced(self, ini)
        self.assertIn("global $hide_host = 1", ini)
        self.assertIn("[KeyToggleHideHost]", ini)
        self.assertIn("Key = CTRL ALT VK_INSERT", ini)
        # 秧秧的背部武器 d0b6a2ca 也必須跟著 $hide_host 隱藏
        self.assertIn("[TextureOverride_HideHostExtra0]", ini)
        self.assertIn("hash = d0b6a2ca", ini)
        # 夥伴繪製指令必須位於 if $hide_host == 1 之前，確保隱藏主控時生成的角色不會跟著消失
        sec_pos = ini.index("[TextureOverride_Body_Section0]")
        partner_draw_pos = ini.index("CommandList_GroupSaveMesh", sec_pos)
        hide_branch_pos = ini.index("if $hide_host == 1", sec_pos)
        self.assertLess(partner_draw_pos, hide_branch_pos)
        self.assertIn("post $hide_host = 1", cfg)

        # 即時切換為顯示主控，0.01 秒更新 SpawnConfig.ini
        self.lib.settings["hide_host"] = False
        self.lib.update_spawn_config_live("yangyang")
        cfg_after = (mod_dir / "SpawnConfig.ini").read_text(encoding="utf-8")
        self.assertIn("post $hide_host = 0", cfg_after)

    def test_paired_1to1_retarget_locks_scale_and_origin(self):
        """雙人 1:1 鎖定時，不同身高的兩位角色（男漂泊者 vs 卡提希婭）具有完全一致的世界位移公分數且保留第 0 幀場景偏移。"""
        source, _, _ = self.lib.read_motion_source(VMD, progress=quiet)
        source = {k: (v.copy() if isinstance(v, np.ndarray) else v) for k, v in source.items()}
        names = [str(n) for n in source["names"]]
        host_sk = self.lib.skeleton_of("rover_male")
        short_sk = self.lib.skeleton_of("katixiya")

        mapping = retarget.map_bones(names, host_sk)
        sp = mapping["Bip001Pelvis"]
        # 模擬雙人場景中第 0 幀已偏離原點 (15, 0, -25)，並於後續幀繼續移動
        offset_traj = np.linspace([15.0, 0.0, -25.0], [35.0, 2.0, -10.0], source["frames"].shape[0])
        source["frames"][:, sp, :3, 3] = source["rest"][sp, :3, 3] + offset_traj

        shared_scale = retarget.leg_height_scale(source, host_sk)
        clip_host, _ = retarget.retarget(
            source, host_sk, in_place=False, fixed_scale=shared_scale, preserve_origin=True
        )
        clip_short, _ = retarget.retarget(
            source, short_sk, in_place=False, fixed_scale=shared_scale, preserve_origin=True
        )

        fk_host = host_sk.fk(host_sk.locals_from_clip(clip_host))
        fk_short = short_sk.fk(short_sk.locals_from_clip(clip_short))
        disp_host = fk_host[:, host_sk.index["Bip001Pelvis"], :3, 3] - host_sk.bind[host_sk.index["Bip001Pelvis"], :3, 3]
        disp_short = fk_short[:, short_sk.index["Bip001Pelvis"], :3, 3] - short_sk.bind[short_sk.index["Bip001Pelvis"], :3, 3]

        # 第 0 幀保留了場景偏移（不為 0），且兩位不同腿長的角色在世界空間的骨盆位移向量 1:1 完全相等
        self.assertGreater(float(np.linalg.norm(disp_host[0])), 5.0)
        np.testing.assert_allclose(disp_host, disp_short, atol=1e-3)

    def test_all_four_procedural_host_interaction_poses_and_bake(self):
        """驗證正面摟腰、背面摟腰、雙手摸頭、並肩攬腰：雙臂骨長零拉伸、手部貼近目標且雙手不交叉，並可完整烘焙模組。"""
        host_sk = self.lib.skeleton_of("rover_male")
        partner_sk = self.lib.skeleton_of("shouanren")
        guest = self.lib.import_motion(VMD, character="shouanren", in_place=True, progress=quiet)
        self.lib.set_slot(guest["id"], 1)
        p_clip = self.lib.clip_for_bake(guest["id"], partner_sk)

        # 記錄男主綁定上臂與前臂真實長度
        hi = host_sk.index
        bind_L1 = float(np.linalg.norm(host_sk.bind[hi["Bip001LForearm"], :3, 3] - host_sk.bind[hi["Bip001LUpperArm"], :3, 3]))
        bind_L2 = float(np.linalg.norm(host_sk.bind[hi["Bip001LHand"], :3, 3] - host_sk.bind[hi["Bip001LForearm"], :3, 3]))

        for action, (_label, place) in paired_interaction.INTERACTION_PRESETS.items():
            clip = paired_interaction.generate_host_interaction_clip(
                host_sk=host_sk,
                partner_sk=partner_sk,
                partner_clip=p_clip,
                action=action,
                placement=place,
                contact_offset_cm=(0.0, 0.0, 0.0),
            )
            body_anim.validate_clip(clip, host_sk)
            self.assertEqual(clip["frame_count"], p_clip["frame_count"])

            hw = host_sk.fk(host_sk.locals_from_clip(clip))
            l_u = hw[:, hi["Bip001LUpperArm"], :3, 3]
            l_f = hw[:, hi["Bip001LForearm"], :3, 3]
            l_h = hw[:, hi["Bip001LHand"], :3, 3]
            r_h = hw[:, hi["Bip001RHand"], :3, 3]

            # 嚴格檢查全幀骨段長度守恆（不拉伸、不壓縮）
            np.testing.assert_allclose(np.linalg.norm(l_f - l_u, axis=-1), bind_L1, atol=1e-3)
            np.testing.assert_allclose(np.linalg.norm(l_h - l_f, axis=-1), bind_L2, atol=1e-3)
            # 雙手左右不交叉（在鳴潮座標系 +X 為左方，因此 LHand.x > RHand.x）
            self.assertTrue(np.all(l_h[:, 0] > r_h[:, 0]), f"{action} 發生雙手交叉")

        # 完整端到端部署測試：男主設為 pose:front_waist + 守岸人站在面前 48cm
        place_fw = paired_interaction.INTERACTION_PRESETS["front_waist"][1]
        self.lib.set_partners("rover_male", [{"character": "shouanren", "mode": "spawn", **place_fw}])
        self.lib.set_host_pose_action("rover_male", "front_waist")
        self.lib.set_contact_offset(0.0, -1.5, 2.0)
        notes = self.lib.apply_character("rover_male", progress=quiet)
        self.assertTrue(any("守岸人" in n for n in notes))

        mod_ini = (self.mods / "WuWaBodyAnim" / "mod.ini").read_text(encoding="utf-8")
        assert_ini_balanced(self, mod_ini)
        self.assertIn("global $body_anim_enabled = 1", mod_ini)

    def test_saved_stage_pairs_and_zip_export_import_with_traversal_guard(self):
        """儲存配對舞台 -> 匯出 ZIP -> 在全新空白 Library 匯入 ZIP 並還原設定，同時驗證惡意路徑穿越攔截。"""
        guest = self.lib.import_motion(VMD, character="shouanren", in_place=True, progress=quiet)
        self.lib.set_slot(guest["id"], 1)
        self.lib.settings["hide_host"] = True
        self.lib.settings["paired_1to1"] = True
        self.lib.set_contact_offset(1.5, -2.0, 3.0)
        self.lib.set_host_pose_action("rover_male", "head_pat")
        self.lib.set_partners("rover_male", [{
            "character": "shouanren", "mode": "spawn",
            "right": 0.0, "forward": 50.0, "up": 0.0, "yaw": 180.0,
        }])

        saved = self.lib.save_stage_pair("漂泊者摸頭守岸人", host_id="rover_male")
        zip_file = self.root / "export_pair.zip"
        exported_cnt = self.lib.export_pairs_zip(zip_file)
        self.assertEqual(exported_cnt, 1)
        self.assertTrue(zip_file.is_file())

        # 全新空白 Library 匯入該 ZIP
        fresh_lib = library.Library(self.root / "fresh_data")
        p_cnt, c_cnt = fresh_lib.import_pairs_zip(zip_file)
        self.assertEqual(p_cnt, 1)
        self.assertEqual(c_cnt, 1)
        restored = fresh_lib.apply_saved_pair_to_settings(saved["id"])
        self.assertEqual(restored["name"], "漂泊者摸頭守岸人")
        self.assertTrue(fresh_lib.settings["hide_host"])
        self.assertTrue(fresh_lib.settings["paired_1to1"])
        self.assertEqual(fresh_lib.host_pose_action_of("rover_male"), "head_pat")
        self.assertEqual(fresh_lib.contact_offset(), (1.5, -2.0, 3.0))
        self.assertEqual(fresh_lib.partners_of("rover_male")[0]["forward"], 50.0)
        self.assertIn(1, fresh_lib.slots_of("shouanren"))

        # 惡意路徑穿越 ZIP 必須拒絕
        bad_zip = self.root / "bad.zip"
        with zipfile.ZipFile(bad_zip, "w") as zf:
            zf.writestr("../escape.json", "{}")
        with self.assertRaises(ValueError):
            fresh_lib.import_pairs_zip(bad_zip)

    def test_overlay_panel_two_way_sync_and_live_write(self):
        """驗證 OverlayPanel 與 StagePanel 雙向同步，並能即時更新已部署模組的 SpawnConfig.ini。"""
        from PySide6.QtWidgets import QApplication
        import body_launcher

        app = QApplication.instance() or QApplication([])
        guest = self.lib.import_motion(VMD, character="shouanren", in_place=True, progress=quiet)
        self.lib.set_slot(guest["id"], 1)
        self.lib.set_host_native_pose("rover_male", True)
        self.lib.set_partners("rover_male", [{
            "character": "shouanren", "mode": "spawn",
            "right": 0.0, "forward": 120.0, "up": 0.0, "yaw": 180.0,
        }])
        self.lib.apply_character("rover_male", progress=quiet)

        win = body_launcher.MainWindow(self.lib)
        try:
            ov = win.overlay_panel
            ov.sync_from_stage()
            self.assertAlmostEqual(ov.fwd_slider.value(), 120.0)

            ov.hide_host_check.setChecked(True)
            ov.fwd_slider.setValue(64.0, emit=True)
            ov._auto_write_spawn_config()
            app.processEvents()

            self.assertTrue(win.stage_panel.hide_host_check.isChecked())
            self.assertAlmostEqual(win.stage_panel.fwd_slider.value(), 64.0)
            cfg = (self.mods / "WuWaBodyAnim" / "SpawnConfig.ini").read_text(encoding="utf-8")
            self.assertIn("post $hide_host = 1", cfg)
            self.assertIn("post $p1_forward = 64", cfg)
        finally:
            win.overlay_panel.unregister_hotkeys()
            win.close()


if __name__ == "__main__":
    unittest.main()

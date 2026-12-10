"""動畫庫後端：匯入、改名、刪除、套用。用法： py -3.13 tests/test_library.py"""
import json, sys, tempfile, unittest
from pathlib import Path
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import body_anim, library


class LibraryTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.lib = library.Library(self.root / "data")
        self.mods = self.root / "Mods"
        self.mods.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_import_vmd_rename_delete(self):
        said = []
        entry = self.lib.import_motion(ROOT / "tests" / "data" / "synthetic.vmd", progress=said.append)
        self.assertEqual(entry["kind"], "VMD")
        self.assertGreater(entry["frames"], 1)
        self.assertTrue(said)
        second = self.lib.import_motion(ROOT / "tests" / "data" / "synthetic.vmd", in_place=True, progress=said.append)
        self.assertNotEqual(entry["name"], second["name"])                 # 同名自動加編號
        self.assertEqual(self.lib.rename(second["id"], entry["name"]), entry["name"] + " (2)")
        with self.assertRaises(ValueError):
            self.lib.rename(second["id"], "   ")
        reopened = library.Library(self.root / "data")                     # 重新開啟後還在
        self.assertEqual([e["id"] for e in reopened.entries], [entry["id"], second["id"]])
        self.lib.delete(entry["id"])
        self.assertFalse(self.lib.clip_path(entry["id"]).exists())
        self.assertEqual(len(self.lib.entries), 1)

    def test_import_json_and_export_round_trip(self):
        entry = self.lib.import_motion(ROOT / "animations" / "body_test.json", progress=lambda _: None)
        self.lib.set_loop(entry["id"], False)
        out = self.root / "out.json"
        self.lib.export_clip(entry["id"], out)
        clip = body_anim.load_clip(out, self.lib.skeleton)
        self.assertFalse(clip["loop"])
        self.assertEqual(clip["frame_count"], entry["frames"])
        with self.assertRaises(ValueError):
            self.lib.import_motion(self.root / "x.bvh", progress=lambda _: None)

    def test_slots_bake_several_clips_into_one_mod(self):
        """兩支動畫放進槽位 1 和 3：模組裡各有一份緩衝區，mod.ini 有切換鍵與調速鍵。"""
        first = self.lib.import_motion(ROOT / "animations" / "body_test.json", progress=lambda _: None)
        second = self.lib.import_motion(ROOT / "animations" / "body_test.json", progress=lambda _: None)
        self.lib.settings["wwmi_mods_dir"] = str(self.mods)
        self.lib.set_slot(second["id"], 3)
        self.lib.set_loop(second["id"], False)
        notes = self.lib.apply(first["id"], progress=lambda _: None)          # 沒有槽位的片段會放到槽位 1
        self.assertEqual(self.lib.slots_of("rover_male"), {1: first["id"], 3: second["id"]})
        target = self.mods / body_anim.MOD_NAME
        ini = (target / "mod.ini").read_text(encoding="utf-8")
        base = (target / "Buffers" / "Pose_Section2.buf").stat().st_size
        self.assertEqual((target / "Buffers" / "Pose_Section2_S3.buf").stat().st_size, base)
        self.assertTrue((target / "Buffers" / "Pose_Prop0_S3.buf").is_file())
        self.assertFalse((target / "_slot3").exists())
        for text in ("Key = ALT VK_NUMPAD1", "Key = ALT VK_NUMPAD3", "Key = NO_CTRL ALT VK_UP", "[CommandList_SlotNext]", "run = CommandList_PlaySlot3", "[ResourcePose_Section2_S3]",
                     "if $anim_slot == 3", "ResourceActivePose = ref ResourcePose_Prop0_S3"):
            self.assertIn(text, ini)
        self.assertNotIn("Key = ALT VK_NUMPAD2", ini)
        slot3 = ini[ini.index("[CommandList_Slot3]"):]
        self.assertIn("$anim_loop = 0", slot3[:300])
        self.assertIn("$body_anim_enabled = 0", slot3[:300])
        self.assertIn("2 個槽位", notes[-2])
        self.lib.set_slot(second["id"], 1)                                    # 換到槽位 1 會把原本的擠掉
        self.assertEqual(self.lib.slots_of("rover_male"), {1: second["id"]})
        self.lib.delete(second["id"])
        self.assertEqual(self.lib.slots_of("rover_male"), {})
        with self.assertRaises(RuntimeError):
            self.lib.apply_character("rover_male", progress=lambda _: None)

    def test_trim_keeps_only_the_chosen_range(self):
        entry = self.lib.import_motion(ROOT / "animations" / "body_test.json", progress=lambda _: None)
        full = self.lib.clip_for_bake(entry["id"], self.lib.skeleton)
        self.assertEqual(self.lib.trim_of(entry["id"]), (0.0, entry["duration"]))
        with self.assertRaises(ValueError):
            self.lib.set_trim(entry["id"], 1.0, 1.1)                          # 短於 0.2 秒
        self.assertEqual(self.lib.set_trim(entry["id"], 1.0, 3.0), (1.0, 3.0))
        cut = self.lib.clip_for_bake(entry["id"], self.lib.skeleton)
        fps = full["fps"]
        self.assertEqual(cut["frame_count"], int(round(2.0 * fps)))
        name = next(n for n, t in full["tracks"].items() if t.get("rotation") is not None)
        self.assertEqual(cut["tracks"][name]["rotation"][0], full["tracks"][name]["rotation"][int(round(1.0 * fps))])
        body_anim.validate_clip(cut, self.lib.skeleton)
        reopened = library.Library(self.root / "data")
        self.assertEqual(reopened.trim_of(entry["id"]), (1.0, 3.0))
        self.lib.set_trim(entry["id"], 0.0, 999.0)                            # 設回整支 = 取消裁切
        self.assertNotIn("trim", self.lib.get(entry["id"]))

    def test_chest_bones_sway_slightly_except_child_bodies(self):
        """身體上下彈跳時，秧秧的胸部骨頭會稍微落後但不超過角度上限；小體型角色與關閉設定時不模擬。"""
        import numpy as np
        sk = self.lib.skeleton_of("yangyang")
        self.assertEqual(sk.spring_exclude, set())
        if any(c["id"] == "katixiya" for c in self.lib.characters):                    # 本機有匯入時才檢查
            self.assertEqual(self.lib.skeleton_of("katixiya").spring_exclude, set())  # FemaleMS：嬌小的成年體型
        sk.source_glb = "X/Role/FemaleS/Someone/Model/a.glb"                          # 孩童體型一律不模擬
        self.assertEqual(self.lib.skeleton_of("yangyang").spring_exclude, {"chest"})
        sk.source_glb = ""
        self.assertEqual(self.lib.skeleton_of("yangyang").spring_exclude, set())
        frames = 90
        world = np.tile(sk.bind, (frames, 1, 1, 1))
        world[:, :, 2, 3] += (12.0 * np.sin(np.arange(frames) / 30.0 * 2 * np.pi * 2.0))[:, None]   # 每秒彈兩下
        out = body_anim.simulate_springs(sk, world, 30, False)
        i = sk.index["L_ChestBone01"]
        rel = np.linalg.inv(world[:, i]) @ out[:, i]
        angle = np.degrees(np.arccos(np.clip((np.trace(rel[:, :3, :3], axis1=1, axis2=2) - 1) / 2, -1, 1)))
        self.assertGreater(angle.max(), 0.5)
        self.assertLess(angle.max(), body_anim.SPRING_PARAMS["chest"]["max_angle"] + 0.5)
        self.lib.settings["chest_physics"] = False
        self.assertEqual(self.lib.skeleton_of("yangyang").spring_exclude, {"chest"})
        still = body_anim.simulate_springs(sk, world, 30, False)
        np.testing.assert_allclose(still[:, i], world[:, i], atol=1e-9)

    def test_apply_needs_mods_dir_then_deploys_and_removes(self):
        entry = self.lib.import_motion(ROOT / "animations" / "body_test.json", progress=lambda _: None)
        with self.assertRaises(RuntimeError):
            self.lib.apply(entry["id"], progress=lambda _: None)
        self.lib.settings["wwmi_mods_dir"] = str(self.mods)
        notes = self.lib.apply(entry["id"], progress=lambda _: None)
        target = self.mods / body_anim.MOD_NAME
        self.assertTrue((target / "mod.ini").is_file())
        self.assertTrue((target / "Shaders" / "BodyPoseOverride.hlsl").is_file())
        self.assertTrue((target / "Buffers" / "Pose_Section2.buf").is_file())
        self.assertIn("F10", notes[-1])
        self.assertEqual(self.lib.settings["applied"], {"rover_male": entry["id"]})
        self.assertTrue(self.lib.is_applied(entry))
        self.assertIn("namespace = WuWaBodyAnim\n", (target / "mod.ini").read_text(encoding="utf-8"))
        self.lib.remove_from_game()
        self.assertFalse(target.exists())
        other = self.mods / body_anim.MOD_NAME                             # 不是本工具產生的資料夾不刪
        other.mkdir()
        (other / "keep.txt").write_text("x")
        with self.assertRaises(RuntimeError):
            self.lib.remove_from_game()
        self.assertTrue((other / "keep.txt").is_file())


if __name__ == "__main__":
    unittest.main()

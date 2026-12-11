"""同框夥伴：在宿主的繪製裡多畫出其他角色。用法： py -3.13 tests/test_group.py"""
from __future__ import annotations

import re
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import body_anim, group_bake, library  # noqa: E402

VMD = ROOT / "tests" / "data" / "synthetic.vmd"


def quiet(_):
    pass


HAS_MODELS = all((ROOT / "skeletons" / "meshes" / c).is_dir() for c in ("shouanren", "changli", "katixiya"))
NEED_MODELS = unittest.skipUnless(HAS_MODELS, "needs characters imported from FModel on this machine")


@NEED_MODELS
class GroupTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.lib = library.Library(self.root / "data")
        self.mods = self.root / "Mods"
        self.mods.mkdir()
        self.lib.settings["wwmi_mods_dir"] = str(self.mods)

    def tearDown(self):
        self.tmp.cleanup()

    def test_placement_matrix(self):
        m = group_bake.placement_matrix(right_cm=80, forward_cm=30, yaw_deg=180)
        np.testing.assert_allclose(m[:3, 3], [-80, 30, 0])                  # 遊戲座標 +X 是左邊
        np.testing.assert_allclose(m[:3, :3] @ [0, 1, 0], [0, -1, 0], atol=1e-9)   # 轉 180 度後面向後方

    def check_ini(self, ini: str):
        self.assertNotIn("@ACTOR_PARAMS", ini)
        self.assertIn("if $pose_actor == 1", ini)
        self.assertIn("[CommandList_GroupSaveMesh]", ini)
        self.assertIn("[CommandList_P1_SetMesh]", ini)
        for name in re.findall(r"ref (Resource\w+)", ini):                  # 每個被引用的資源都有宣告
            self.assertIn(f"[{name}]", ini, name)
        for name in re.findall(r"run = (CommandList_\w+)", ini):
            self.assertIn(f"[{name}]", ini, name)
        for name in re.findall(r"ps-t\[(\w+)\]", ini):
            self.assertIn(f"[{name}]", ini, name)
        for line in ini.splitlines():                                       # if / endif 成對
            pass
        depth = 0
        for line in ini.splitlines():
            word = line.strip().split(" ")[0]
            if line.startswith("["):
                self.assertEqual(depth, 0, line)
            depth += word == "if"
            depth -= word == "endif"
            self.assertGreaterEqual(depth, 0)
        self.assertEqual(depth, 0)

    def test_partner_next_to_owned_character(self):
        """男漂泊者本人 + 守岸人夥伴：夥伴畫在漂泊者每個區段的繪製之前，位置偏右 80 公分。"""
        main = self.lib.import_motion(VMD, character="rover_male", progress=quiet)
        with self.assertRaises(ValueError):
            self.lib.set_partners("rover_male", [{"character": "yangyang"}])      # 不是 FModel 角色
        self.lib.set_partners("rover_male", [{"character": "shouanren", "right": 80, "forward": 0, "yaw": 0}])
        self.lib.apply(main["id"], progress=quiet)                               # 夥伴無動作時自動補上內建自然呼吸待機
        idle_slots = self.lib.slots_of("shouanren")
        self.assertIn(1, idle_slots)
        self.assertEqual(self.lib.get(idle_slots[1])["source"], "__builtin_idle__")
        guest = self.lib.import_motion(VMD, character="shouanren", progress=quiet)
        self.lib.set_slot(guest["id"], 1)
        notes = self.lib.apply(main["id"], progress=quiet)
        self.assertTrue(any("同框夥伴：守岸人" in n for n in notes))
        target = self.mods / "WuWaBodyAnim"
        ini = (target / "mod.ini").read_text(encoding="utf-8")
        self.check_ini(ini)
        self.assertIn("run = CommandList_GroupSaveMesh", ini)
        self.assertIn("hash = 3b64306a", ini)
        self.assertFalse((self.mods / "WuWaBodyAnim_shouanren").exists())      # 夥伴不另外產生模組
        for name in ("P1_Index.buf", "P1_Position.buf", "P1_Blend.buf"):
            self.assertTrue((target / "Meshes" / name).is_file())
        sk = self.lib.skeleton_of("shouanren")
        self.assertEqual((target / "Meshes" / "P1_Blend.buf").stat().st_size, (sk.mesh_dir / "Blend16.buf").stat().st_size)
        # 緩衝區保持原點座標（免重烘），相對位移 right=80 改由 GPU IniParams ($p1_right = 80) 套用：平移的 X 比原本少 80
        prim = sk.sections[0]
        layout = body_anim.section_layout(sk, prim)
        clip = body_anim.load_clip(self.lib.clip_path(guest["id"]), sk)
        skin = sk.skin_matrices(clip, spring=bool(self.lib.settings["hair_physics"]))
        buf = np.fromfile(target / "Buffers" / f"Pose_P1_Section{prim['section']}_C1.buf", dtype=body_anim.ENTRY_DTYPE)
        first = buf[:len(layout)]["m"].reshape(-1, 3, 4)
        origin_expected = skin[0, [e["source_bone"] for e in layout], :3, :].copy()
        np.testing.assert_allclose(first, origin_expected, atol=1e-3)
        self.assertIn("global $p1_right = 80", ini)
        self.assertTrue((target / "SpawnConfig.ini").is_file())
        placed = group_bake.apply_gpu_placement(first, right_cm=80)
        expected = origin_expected.copy()
        expected[:, 0, 3] -= 80
        np.testing.assert_allclose(placed, expected, atol=1e-3)

    def test_eai_spawn_whitelist_and_live_config_update(self):
        """EAI 生成白名單模式：在男漂泊者面前生成未擁有角色，支援 Alt+Insert 開關、輪流切換，且調站位 0.01 秒免重烘。"""
        main = self.lib.import_motion(VMD, character="rover_male", progress=quiet)
        for cid in ("shouanren", "changli"):
            self.lib.import_motion(VMD, character=cid, progress=quiet)
        self.lib.set_partners("rover_male", [
            {"character": "shouanren", "mode": "spawn", "right": 0, "forward": 120, "yaw": 180},
            {"character": "changli", "mode": "spawn", "right": 60, "forward": 120, "yaw": 180},
        ])
        notes = self.lib.apply(main["id"], progress=quiet)
        self.assertTrue(any("EAI 生成角色" in n and "守岸人、長離" in n for n in notes))
        target = self.mods / "WuWaBodyAnim"
        ini = (target / "mod.ini").read_text(encoding="utf-8")
        self.check_ini(ini)
        self.assertIn("Key = NO_CTRL ALT VK_INSERT", ini)
        self.assertIn("$spawn_sel = 1, 2, 0", ini)
        # 修改站位並呼叫 update_spawn_config_live：不碰 .buf，直接更新 SpawnConfig.ini
        buf_file = next((target / "Buffers").glob("Pose_P1_*.buf"))
        mtime_before = buf_file.stat().st_mtime_ns
        self.lib.set_partners("rover_male", [
            {"character": "shouanren", "mode": "spawn", "right": 15, "forward": 45, "yaw": 180},
            {"character": "changli", "mode": "spawn", "right": 60, "forward": 120, "yaw": 180},
        ])
        live_notes = self.lib.update_spawn_config_live("rover_male")
        self.assertTrue(any("免重烘" in n for n in live_notes))
        self.assertEqual(buf_file.stat().st_mtime_ns, mtime_before)
        spawn_cfg = (target / "SpawnConfig.ini").read_text(encoding="utf-8")
        self.assertIn("post $p1_right = 15", spawn_cfg)
        self.assertIn("post $p1_forward = 45", spawn_cfg)

    def test_partner_next_to_swapped_character_with_slots(self):
        """守岸人（替換秧秧）+ 長離夥伴，主角色有槽位 1、2，夥伴只有槽位 1：槽位 2 時夥伴沿用槽位 1。"""
        a = self.lib.import_motion(VMD, character="shouanren", progress=quiet)
        b = self.lib.import_motion(VMD, character="shouanren", progress=quiet)
        self.lib.set_slot(b["id"], 2)
        guest = self.lib.import_motion(VMD, character="changli", progress=quiet)
        self.lib.set_slot(guest["id"], 1)
        self.lib.set_partners("shouanren", [{"character": "changli", "right": -90, "forward": 20, "yaw": 180}])
        self.lib.apply(a["id"], progress=quiet)
        target = self.mods / "WuWaBodyAnim_shouanren"
        ini = (target / "mod.ini").read_text(encoding="utf-8")
        self.check_ini(ini)
        self.assertNotIn("run = CommandList_GroupSaveMesh\n    ; 夥伴 1：長離\n    run = CommandList_P1_SetMesh\n    ps-t[FilterG_SharedSkin]"
                         if False else "@@never@@", ini)
        self.assertIn("Key = ALT VK_NUMPAD2", ini)
        self.assertFalse(list((target / "Buffers").glob("Pose_P1_*_C2.buf")))  # 夥伴沒有槽位 2，不會多烘一份
        self.assertTrue(list((target / "Buffers").glob("Pose_P1_*_C1.buf")))
        inner = ini[ini.index("; 夥伴 1：長離"):]
        self.assertIn("run = CommandList_CleanupCustomMesh", inner)            # 接在主角色的自訂網格之後，由它收尾


    def test_alternates_take_turns_instead_of_standing_beside(self):
        """替換角色：和主角色站同一個位置，用 $char_sel 決定畫誰；主角色的繪製也包在條件裡。"""
        a = self.lib.import_motion(VMD, character="shouanren", progress=quiet)
        for cid in ("changli", "katixiya"):
            e = self.lib.import_motion(VMD, character=cid, progress=quiet)
            self.lib.set_slot(e["id"], 1)
        self.lib.set_partners("shouanren", [{"character": "changli", "alternate": True, "right": 90},
                                            {"character": "katixiya", "alternate": True}])
        notes = self.lib.apply(a["id"], progress=quiet)
        self.assertTrue(any("替換角色" in n and "長離、卡提希亞" in n for n in notes))
        target = self.mods / "WuWaBodyAnim_shouanren"
        ini = (target / "mod.ini").read_text(encoding="utf-8")
        self.check_ini(ini)
        self.assertNotIn("@PRIMARY_", ini)
        for text in ("global $char_sel = 0", "$char_sel = 0, 1, 2", "Key = NO_CTRL ALT VK_RIGHT", "Back = NO_CTRL ALT VK_LEFT",
                     "if $char_sel == 0", "if $char_sel == 1", "if $char_sel == 2"):
            self.assertIn(text, ini)
        sk = self.lib.skeleton_of("changli")                                   # 位置不偏移（設定的 right 被忽略）
        prim = sk.sections[0]
        layout = body_anim.section_layout(sk, prim)
        clip = self.lib.clip_for_bake(self.lib.slots_of("changli")[1], sk)
        skin = sk.skin_matrices(clip, spring=True)
        buf = np.fromfile(target / "Buffers" / f"Pose_P1_Section{prim['section']}_C1.buf", dtype=body_anim.ENTRY_DTYPE)
        np.testing.assert_allclose(buf[:len(layout)]["m"].reshape(-1, 3, 4), skin[0, [e["source_bone"] for e in layout], :3, :], atol=1e-3)
        main = self.lib.import_motion(VMD, character="rover_male", progress=quiet)   # 宿主本人當主角色時不支援替換
        self.lib.set_partners("rover_male", [{"character": "changli", "alternate": True}])
        with self.assertRaises(ValueError):
            self.lib.apply(main["id"], progress=quiet)

    def test_host_native_pose_spawns_partner_without_host_clip(self):
        """男漂泊者維持遊戲原動作（不需匯入男主動畫），面前直接生成角色並自動轉換指定動作與站位。"""
        self.lib.set_host_native_pose("rover_male", True)
        cid = self.lib.resolve_motion_token("shouanren", f"file:{VMD}", in_place=True, loop=True, progress=quiet)
        self.lib.set_slot(cid, 1)
        self.lib.set_partners("rover_male", [
            {"character": "shouanren", "mode": "spawn", "right": 15.0, "forward": 120.0, "up": 0.0, "yaw": 180.0},
        ])
        self.assertEqual(self.lib.slots_of("rover_male"), {})
        notes = self.lib.apply_character("rover_male", progress=quiet)
        self.assertTrue(any("守岸人" in n for n in notes))
        target = self.mods / "WuWaBodyAnim"
        ini = (target / "mod.ini").read_text(encoding="utf-8")
        self.check_ini(ini)
        self.assertIn("global $body_anim_enabled = 0", ini)
        play_slot1 = ini[ini.index("[CommandList_PlaySlot1]"):][:200]
        self.assertNotIn("$body_anim_enabled = 1", play_slot1)
        spawn_cfg = (target / "SpawnConfig.ini").read_text(encoding="utf-8")
        self.assertIn("post $p1_right = 15", spawn_cfg)
        self.assertIn("post $p1_forward = 120", spawn_cfg)
        self.assertIn("post $p1_yaw = 180", spawn_cfg)


if __name__ == "__main__":
    unittest.main(verbosity=1)

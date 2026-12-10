"""一次匯入多位角色、骨頭對不上時的診斷與手動指定。"""
from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import library, retarget, vmd_motion  # noqa: E402

VMD = ROOT / "tests" / "data" / "synthetic.vmd"
quiet = lambda _: None  # noqa: E731


class ImportFlowTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.lib = library.Library(Path(self.tmp.name))

    def tearDown(self):
        self.tmp.cleanup()

    def test_one_file_goes_to_several_characters_and_one_slot(self):
        entries = self.lib.import_motion_multi(VMD, ["rover_male", "yangyang", "rover_male"], progress=quiet, slot=4)
        self.assertEqual([e["character"] for e in entries], ["rover_male", "yangyang"])      # 重複的角色只匯入一次
        for e in entries:
            self.assertEqual(self.lib.slot_of(e["id"]), 4)
        self.assertNotEqual(entries[0]["id"], entries[1]["id"])

    def renamed_source(self):
        source = vmd_motion.VmdMotion.load(VMD).sample()
        names = [str(n) for n in source["names"]]
        return dict(source, names=["XX_" + n if n in ("左腕", "右足") else n for n in names])

    def test_unmatched_required_bones_are_reported(self):
        source = self.renamed_source()
        with self.assertRaises(retarget.BoneMappingError) as caught:
            retarget.retarget(source, self.lib.skeleton_of("rover_male"))
        report = caught.exception.report
        self.assertEqual(report["missing"], ["Bip001LUpperArm", "Bip001RThigh"])
        self.assertIn("XX_左腕", report["unused"])
        self.assertIn("左上臂", str(caught.exception))
        self.assertIn("Bip001Head", report["mapped"])

    def test_manual_mapping_fixes_it_and_is_remembered_per_skeleton(self):
        source = self.renamed_source()
        names = [str(n) for n in source["names"]]
        overrides = {"Bip001LUpperArm": "XX_左腕", "Bip001RThigh": "XX_右足"}
        _, info = retarget.retarget(source, self.lib.skeleton_of("rover_male"), overrides=overrides)
        self.assertEqual(info["mapped"]["Bip001LUpperArm"], "XX_左腕")
        self.lib.set_bone_overrides(names, overrides)
        again = library.Library(Path(self.tmp.name))
        self.assertEqual(again.bone_overrides_for(names), overrides)
        self.assertEqual(again.bone_overrides_for(names[:-1]), {})                            # 不同的骨架不套用


if __name__ == "__main__":
    unittest.main()

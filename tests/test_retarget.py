import subprocess, sys, tempfile, unittest
from pathlib import Path
import numpy as np

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "launcher"))
import body_anim, retarget  # noqa: E402

BLENDER = Path(r"C:\Tools\blender-4.2.23-windows-x64\blender.exe")
FBX = PROJECT_ROOT / "tests" / "data" / "synthetic_mixamo.fbx"


class NameTests(unittest.TestCase):
    def test_normalize_and_aliases(self):
        self.assertEqual(retarget.normalize_name("mixamorig:LeftForeArm"), "leftforearm")
        table = retarget.alias_table()
        self.assertIn("LeftHandMiddle1", table["Bip001LFinger2"])
        self.assertIn("RightHandThumb3", table["Bip001RFinger02"])
        self.assertIn("upperarm_l", table["Bip001LUpperArm"])

    def test_shortest_arc(self):
        rng = np.random.default_rng(3)
        a = rng.normal(size=(40, 3)); a /= np.linalg.norm(a, axis=1, keepdims=True)
        b = rng.normal(size=(40, 3)); b /= np.linalg.norm(b, axis=1, keepdims=True)
        b[0] = -a[0]
        r = retarget.shortest_arc(a, b)
        self.assertTrue(np.allclose(np.einsum("fij,fj->fi", r, a), b, atol=1e-6))
        self.assertTrue(np.allclose(r @ r.transpose(0, 2, 1), np.eye(3), atol=1e-6))
        self.assertTrue(np.allclose(np.linalg.det(r), 1, atol=1e-6))


@unittest.skipUnless(BLENDER.is_file() and FBX.is_file(), "Blender or test FBX not available")
class SyntheticFbxTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sk = body_anim.Skeleton.load(PROJECT_ROOT / "skeletons" / "rover_male_bone_map.json")
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "m.npz"
            subprocess.run([str(BLENDER), "--background", "--factory-startup", "--python",
                            str(PROJECT_ROOT / "tools" / "blender_extract_motion.py"), "--", str(FBX), str(out)],
                           check=True, capture_output=True)
            with np.load(out) as data:
                cls.source = {k: data[k] for k in data.files}
        cls.clip, cls.info = retarget.retarget(cls.source, cls.sk, name="synthetic")
        cls.world = cls.sk.fk(cls.sk.locals_from_clip(body_anim.validate_clip(cls.clip, cls.sk)))
        names = [str(n) for n in cls.source["names"]]
        cls.mapping = retarget.map_bones(names, cls.sk)
        sb = retarget.body_basis({t: cls.source["rest"][s, :3, 3] for t, s in cls.mapping.items()})
        cls.tb = retarget.body_basis({t: cls.sk.bind[cls.sk.index[t], :3, 3] for t in cls.mapping})
        cls.conversion = cls.tb @ sb.T

    def pos(self, name):
        return self.world[:, self.sk.index[name], :3, 3]

    def test_all_humanoid_bones_mapped(self):
        self.assertEqual(len(self.info["mapped"]), 52)
        self.assertEqual(self.clip["frame_count"], 60)
        self.assertAlmostEqual(self.clip["fps"], 30.0)

    def test_segment_directions_match_source(self):
        frames = self.source["frames"]
        for parent, child in retarget.SEGMENT_CHILD.items():
            src = (frames[:, self.mapping[child], :3, 3] - frames[:, self.mapping[parent], :3, 3]) @ self.conversion.T
            got = self.pos(child) - self.pos(parent)
            cos = np.sum(src * got, axis=1) / (np.linalg.norm(src, axis=1) * np.linalg.norm(got, axis=1))
            self.assertLess(np.degrees(np.arccos(np.clip(cos, -1, 1))).max(), 0.5, parent)

    def test_expected_poses(self):
        right, up, forward = self.tb.T
        mid = 30
        arm = self.pos("Bip001LHand")[mid] - self.pos("Bip001LUpperArm")[mid]
        self.assertGreater(arm @ forward / np.linalg.norm(arm), 0.9)             # 左手向前平舉（含 20 度轉腰）
        fore = self.pos("Bip001RHand")[mid] - self.pos("Bip001RForearm")[mid]
        self.assertGreater(fore @ up / np.linalg.norm(fore), 0.95)               # 右前臂朝上
        thigh = self.pos("Bip001LCalf")[mid] - self.pos("Bip001LThigh")[mid]
        self.assertGreater(thigh @ forward / np.linalg.norm(thigh), 0.8)         # 左膝往前抬
        arm0 = self.pos("Bip001LHand")[0] - self.pos("Bip001LUpperArm")[0]
        self.assertLess(arm0 @ right / np.linalg.norm(arm0), -0.95)              # 第一幀為 T 字：左手指向左側

    def test_pelvis_motion_scaled(self):
        right, up, forward = self.tb.T
        pelvis = self.pos("Bip001Pelvis")
        bind = self.sk.bind[self.sk.index["Bip001Pelvis"], :3, 3]
        scale = self.info["height_scale"]
        self.assertAlmostEqual((pelvis[-1] - pelvis[0]) @ forward, 0.3 * scale, delta=0.5)   # 前移 0.3 m
        self.assertAlmostEqual((pelvis[30] - bind) @ up, -0.1 * scale, delta=0.5)            # 下沉 0.1 m
        self.assertLess(abs((pelvis - pelvis[0]) @ right).max(), 0.5)
        clip, _ = retarget.retarget(self.source, self.sk, in_place=True)
        w = self.sk.fk(self.sk.locals_from_clip(body_anim.validate_clip(clip, self.sk)))
        p = w[:, self.sk.index["Bip001Pelvis"], :3, 3]
        self.assertLess(abs((p - p[0]) @ forward).max(), 1e-3)

    def test_rotations_stay_rigid(self):
        r = self.world[:, :, :3, :3]
        self.assertTrue(np.allclose(r @ np.swapaxes(r, -1, -2), np.eye(3), atol=1e-5))
        self.assertTrue(np.allclose(np.linalg.det(r), 1.0, atol=1e-5))


if __name__ == "__main__":
    unittest.main(verbosity=2)

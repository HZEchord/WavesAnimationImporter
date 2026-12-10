import sys, unittest
from pathlib import Path
import numpy as np

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "launcher"))
sys.path.insert(0, str(PROJECT_ROOT / "tools"))
import body_anim, retarget, vmd_motion  # noqa: E402
import make_test_vmd  # noqa: E402
from vmd_motion import INDEX, REST


class VmdTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.motion = vmd_motion.VmdMotion(make_test_vmd.build())
        cls.source = cls.motion.sample()
        cls.w = cls.source["frames"]

    def p(self, name):
        return self.w[:, INDEX[name], :3, 3]

    def test_parse(self):
        self.assertEqual((self.motion.first, self.motion.last), (0, 90))
        self.assertEqual(len(self.w), 91)
        self.assertEqual(set(self.motion.tracks), {"センター", "上半身", "左腕", "右ひじ", "左足ＩＫ", "右足ＩＫ", "左つま先ＩＫ", "右つま先ＩＫ"})
        self.assertEqual(self.motion.ik_used, {"左": 91, "右": 91})
        with self.assertRaises(ValueError):
            vmd_motion.VmdMotion(b"not a vmd file" * 10)

    def test_bezier(self):
        u = np.linspace(0, 1, 11)
        lin = vmd_motion.bezier(u, *(np.full(11, v) for v in (20 / 127, 20 / 127, 107 / 127, 107 / 127)))
        self.assertTrue(np.allclose(lin, u, atol=1e-4))
        ease = vmd_motion.bezier(u, *(np.full(11, v) for v in (64 / 127, 0.0, 64 / 127, 1.0)))
        self.assertLess(ease[2], u[2]); self.assertGreater(ease[8], u[8])     # 慢進慢出
        self.assertAlmostEqual(ease[5], 0.5, delta=0.01)
        self.assertTrue(np.all(np.diff(ease) > 0))

    def test_rest_frame_matches_rest_pose(self):
        self.assertTrue(np.allclose(self.w[0, :, :3, 3], REST, atol=1e-2))

    def test_center_and_ease(self):
        self.assertTrue(np.allclose(self.p("センター")[45] - REST[INDEX["センター"]], [0, -1.5, -2.0], atol=1e-4))
        quarter = (self.p("センター")[11] - REST[INDEX["センター"]])[1] / -1.5
        self.assertLess(quarter, 11 / 45)                                    # 用了慢進曲線，前段比線性慢

    def test_leg_ik_reaches_goal_and_knee_bends_forward(self):
        for side in ("左", "右"):
            goal = self.p(side + "足ＩＫ")
            self.assertLess(np.abs(self.p(side + "足首") - goal).max(), 2e-2, side)
            thigh = np.linalg.norm(self.p(side + "ひざ") - self.p(side + "足"), axis=1)
            calf = np.linalg.norm(self.p(side + "足首") - self.p(side + "ひざ"), axis=1)
            self.assertTrue(np.allclose(thigh, thigh[0], atol=1e-6) and np.allclose(calf, calf[0], atol=1e-6))
            mid = 0.5 * (self.p(side + "足") + self.p(side + "足首"))
            self.assertTrue(np.all((self.p(side + "ひざ") - mid)[:, 2] < 0.05), side)   # 膝蓋在髖踝連線的前方（-Z）
            toe = self.p(side + "つま先") - self.p(side + "足首")
            self.assertLess(np.abs(toe - (REST[INDEX[side + "つま先"]] - REST[INDEX[side + "足首"]])).max(), 2e-2)  # 腳掌保持水平
        self.assertGreater(self.p("左足首")[45, 1] - self.p("左足首")[0, 1], 2.4)

    def test_arm_keys(self):
        arm = self.p("左ひじ")[45] - self.p("左腕")[45]
        arm /= np.linalg.norm(arm)
        up_twist = body_anim.axis_angle([0, 1, 0], 20)
        self.assertTrue(np.allclose(arm, up_twist @ np.array([0, 0, -1.0]), atol=2e-3))   # 朝前，再隨上半身轉 20 度

    def test_retarget_to_game_skeleton(self):
        sk = body_anim.Skeleton.load(PROJECT_ROOT / "skeletons" / "rover_male_bone_map.json")
        clip, info = retarget.retarget(self.source, sk, name="vmd")
        self.assertEqual(len(info["mapped"]), 52)
        self.assertAlmostEqual(abs(info["conversion_det"]), 1.0, places=6)
        world = sk.fk(sk.locals_from_clip(body_anim.validate_clip(clip, sk)))
        pos = lambda n: world[:, sk.index[n], :3, 3]
        tb = retarget.body_basis({t: sk.bind[sk.index[t], :3, 3] for t in info["mapped"]})
        right, up, forward = tb.T
        arm = pos("Bip001LForearm")[45] - pos("Bip001LUpperArm")[45]
        self.assertGreater(arm @ forward / np.linalg.norm(arm), 0.9)
        self.assertGreater((pos("Bip001LFoot")[45] - pos("Bip001LFoot")[0]) @ up, 15)      # 左腳抬高（公分）
        self.assertLess(abs((pos("Bip001RFoot")[45] - pos("Bip001RFoot")[0]) @ up), 3)     # 右腳留在地面
        self.assertLess(np.abs(pos("Bip001RFoot") - pos("Bip001RFoot")[0]).max(), 4)       # 右腳不滑動
        self.assertLess((pos("Bip001Pelvis")[45] - pos("Bip001Pelvis")[0]) @ up, -5)       # 骨盆下沉
        knee = pos("Bip001LCalf")[45] - 0.5 * (pos("Bip001LThigh")[45] + pos("Bip001LFoot")[45])
        self.assertGreater(knee @ forward, 0)


if __name__ == "__main__":
    unittest.main(verbosity=2)

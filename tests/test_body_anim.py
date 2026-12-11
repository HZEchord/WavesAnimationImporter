import ctypes, json, sys, unittest
from pathlib import Path
import numpy as np

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "launcher"))
sys.path.insert(0, str(PROJECT_ROOT / "tools"))
import body_anim  # noqa: E402
from body_anim import Skeleton, matrix_to_quat, quat_to_matrix, FORMAT_NAME  # noqa: E402

MAP = PROJECT_ROOT / "skeletons" / "rover_male_bone_map.json"
DUMP = PROJECT_ROOT.parent / "XXMI-Launcher" / "WWMI" / "FrameAnalysis-2026-12-10-023444"


def bind_clip(frames=2):
    return body_anim.validate_clip({"format": FORMAT_NAME, "version": 1, "fps": 30, "frame_count": frames, "tracks": {}})


class BodyAnimTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sk = Skeleton.load(MAP)

    def test_entry_size_and_quaternion_roundtrip(self):
        self.assertEqual(body_anim.ENTRY.size, 80)
        self.assertEqual(body_anim.ENTRY_DTYPE.itemsize, 80)
        rng = np.random.default_rng(1)
        for _ in range(50):
            q = rng.normal(size=4); q /= np.linalg.norm(q)
            m = quat_to_matrix(q)
            self.assertTrue(np.allclose(quat_to_matrix(matrix_to_quat(m)), m, atol=1e-9))

    def test_bind_pose_gives_identity_skin(self):
        skin = self.sk.skin_matrices(bind_clip())
        self.assertTrue(np.allclose(skin, np.eye(4), atol=1e-3))

    def test_every_section_bone_has_unique_entry(self):
        for section in self.sk.sections:
            layout = body_anim.section_layout(self.sk, section)
            locals_ = [e["local"] for e in layout]
            self.assertEqual(len(locals_), len(set(locals_)))
            self.assertEqual(len(layout), len(section["local_to_skeleton"]))
            for e in layout:
                if e["mode"] == body_anim.MODE_FOLLOW_ANCHOR:
                    self.assertIn(e["anchor_local"], locals_)
                    self.assertTrue(self.sk.names[e["anchor_bone"]].startswith("Bip001"))
                    self.assertEqual(e["source_bone"], e["bone"])

    @unittest.skipUnless(DUMP.is_dir(), "frame dump not available")
    def test_live_pose_roundtrip_reproduces_dump(self):
        """由傾印的即時矩陣回推局部旋轉，烘焙後應得到與傾印相同的骨骼緩衝區。"""
        sk = self.sk
        n = len(sk.names)
        world = np.full((n, 4, 4), np.nan)
        origs = {}
        for section in sk.sections:
            cb = np.frombuffer(next(DUMP.glob(section["draws"][0] + "-vs-cb4=*.buf")).read_bytes(), dtype=np.float32)[:341 * 12].reshape(-1, 3, 4).astype(np.float64)
            origs[section["section"]] = cb
            for local, bone in section["local_to_skeleton"].items():
                if sk.names[bone].startswith("Bip001") and np.isnan(world[bone]).any():
                    m = np.eye(4); m[:3] = cb[int(local)]
                    world[bone] = m @ sk.bind[bone]
        local = sk.local_bind.copy()
        for i, p in enumerate(sk.parents):          # 沒有資料的骨頭假設維持綁定局部姿勢
            if np.isnan(world[i]).any():
                world[i] = local[i] if p < 0 else world[p] @ local[i]
            else:
                local[i] = world[i] if p < 0 else np.linalg.inv(world[p]) @ world[i]
        tracks = {name: {"rotation": [matrix_to_quat(local[i, :3, :3]).tolist()], "translation": [local[i, :3, 3].tolist()]}
                  for i, name in enumerate(sk.names)}
        clip = body_anim.validate_clip({"format": FORMAT_NAME, "version": 1, "fps": 30, "frame_count": 1, "tracks": tracks}, sk)
        skin = sk.skin_matrices(clip)
        for section in sk.sections:
            layout = body_anim.section_layout(sk, section)
            payload = body_anim.pack_section(skin, layout)
            orig = origs[section["section"]]
            out = body_anim.apply_entries(orig, payload, len(layout))
            used = [e["local"] for e in layout]
            err = np.abs(out[used] - orig[used])
            self.assertLess(err[:, :, :3].max(), 2e-3, section["material"])
            self.assertLess(err[:, :, 3].max(), 0.2, section["material"])   # 公分

    @unittest.skipUnless(DUMP.is_dir(), "frame dump not available")
    def test_prop_follows_socket(self):
        """葫蘆經掛件模式處理後，在角色空間的位置應等於「新姿勢的掛點」。"""
        import make_test_body_clip
        sk = self.sk
        self.assertEqual(len(sk.props), 1)
        prop = sk.props[0]
        self.assertEqual(sk.names[prop["anchor"]], "Bip001Spine1")
        def f32(d, slot):
            return np.frombuffer(next(DUMP.glob(f"{d}-{slot}=*.buf")).read_bytes(), dtype=np.float32).astype(np.float64)
        up = sk.sections[2]
        cb = f32(up["draws"][0], "vs-cb4")[:341 * 12].reshape(-1, 3, 4)
        local = {v: int(k) for k, v in up["local_to_skeleton"].items()}
        saved = cb[local[prop["anchor"]]]
        layout = body_anim.section_layout(sk, up)
        self.assertEqual([e["anchor_local"] for e in layout if e["bone"] == prop["anchor"]], [0])
        clip = body_anim.validate_clip(make_test_body_clip.build(sk), sk)
        skin = sk.skin_matrices(clip)
        payload = body_anim.pack_prop(sk, skin, prop)
        gourd = f32("000214", "vs-cb4")[:4 * 12].reshape(4, 3, 4)
        to4 = lambda m: np.vstack([m, [0, 0, 0, 1]])
        live_socket = to4(saved) @ sk.bind[prop["socket"]]           # 掛件空間 → 角色空間（遊戲原本的）
        world = sk.fk(sk.locals_from_clip(clip))
        for frame in (0, 30, 60):
            out = body_anim.apply_prop_entries(gourd, payload, 5, saved, frame)
            for bone in range(4):
                got = live_socket @ to4(out[bone])                   # 遊戲之後還會乘上原本的掛點變換
                want = world[frame, prop["socket"]] @ to4(gourd[bone])
                self.assertLess(np.abs(got - want).max(), 2e-3)

    def _spin_clip(self, frames=60):
        """骨盆繞垂直軸來回轉、右手腕繞前臂軸扭轉的測試片段。"""
        sk = self.sk
        def track(name, axis, angles):
            i = sk.index[name]
            rb = sk.bind[i, :3, :3]
            return [matrix_to_quat(sk.local_bind[i, :3, :3] @ rb.T @ body_anim.axis_angle(axis, a) @ rb).tolist() for a in angles]
        u = np.arange(frames) / frames
        forearm_axis = sk.bind[sk.index["Bip001RHand"], :3, 3] - sk.bind[sk.index["Bip001RForearm"], :3, 3]
        tracks = {"Bip001Pelvis": {"rotation": track("Bip001Pelvis", [0, 0, 1], 90 * np.sin(2 * np.pi * u))},
                  "Bip001RHand": {"rotation": track("Bip001RHand", forearm_axis, 80 * np.sin(2 * np.pi * u))}}
        return body_anim.validate_clip({"format": FORMAT_NAME, "version": 1, "fps": 30, "frame_count": frames, "tracks": tracks}, sk)

    def test_twist_bones_share_wrist_twist(self):
        sk, clip = self.sk, self._spin_clip()
        world = sk.fk(sk.locals_from_clip(clip))
        def delta(name):
            i = sk.index[name]
            return world[:, i, :3, :3] @ sk.bind[i, :3, :3].T
        def angle(a, b):
            d = a @ np.swapaxes(b, -1, -2)
            return np.degrees(np.arccos(np.clip((np.trace(d, axis1=-2, axis2=-1) - 1) / 2, -1, 1)))
        f = 15                                                   # 手腕扭轉 80 度的那一幀
        forearm, hand = delta("Bip001RForearm"), delta("Bip001RHand")
        self.assertAlmostEqual(angle(hand, forearm)[f], 80, delta=0.5)
        self.assertAlmostEqual(angle(delta("Bip001RForeTwist"), forearm)[f], 40, delta=1.0)
        self.assertAlmostEqual(angle(delta("Bip001RForeTwist1"), forearm)[f], 68, delta=1.0)
        # 扭轉骨的位置不變（只繞肢段軸轉）
        for name in ("Bip001RForeTwist", "Bip001RForeTwist1"):
            i = sk.index[name]
            rigid = world[:, sk.index["Bip001RForearm"]] @ np.linalg.inv(sk.bind[sk.index["Bip001RForearm"]]) @ sk.bind[i]
            self.assertLess(np.abs(world[:, i, :3, 3] - rigid[:, :3, 3]).max(), 1e-3)
        # 上臂沒扭轉時，上臂扭轉骨維持綁定相對姿勢
        self.assertLess(angle(delta("Bip001RUpArmTwist"), delta("Bip001RUpperArm")).max(), 0.2)   # 量測雜訊約 0.1 度

    def test_springs_lag_then_settle_and_keep_length(self):
        sk, clip = self.sk, self._spin_clip()
        rigid = sk.fk(sk.locals_from_clip(clip))
        sim = body_anim.simulate_springs(sk, rigid, clip["fps"], clip["loop"])
        hair = [i for i, n in enumerate(sk.names) if n.startswith("Bone_Hair")]
        body = [i for i, n in enumerate(sk.names) if n.startswith("Bip001")]
        self.assertTrue(np.array_equal(sim[:, body], rigid[:, body]))          # 身體骨不受影響
        def angle(a, b):
            d = a @ np.swapaxes(b, -1, -2)
            return np.degrees(np.arccos(np.clip((np.trace(d, axis1=-2, axis2=-1) - 1) / 2, -1, 1)))
        swing = angle(sim[:, hair, :3, :3], rigid[:, hair, :3, :3])
        self.assertGreater(swing.max(), 3.0)                                    # 轉身時頭髮確實落後
        r = sim[:, hair, :3, :3]
        self.assertTrue(np.allclose(r @ np.swapaxes(r, -1, -2), np.eye(3), atol=1e-6))
        for i in hair:                                                          # 骨頭長度不變
            p = sk.parents[i]
            dist = np.linalg.norm(sim[:, i, :3, 3] - sim[:, p, :3, 3], axis=1)
            self.assertTrue(np.allclose(dist, np.linalg.norm(sk.bind[i, :3, 3] - sk.bind[p, :3, 3]), atol=1e-6))
        still = body_anim.validate_clip({"format": FORMAT_NAME, "version": 1, "fps": 30, "frame_count": 30, "tracks": {}}, sk)
        self.assertTrue(np.allclose(sk.skin_matrices(still), np.eye(4), atol=1e-3))   # 靜止時不會自己動

    def test_collision_keeps_braid_out_of_body(self):
        """頭往後仰 60 度時，沒碰撞的辮子會壓進背裡；有碰撞時不會比綁定姿勢更深。"""
        sk = self.sk
        self.assertGreater(len(sk.colliders), 10)
        i = sk.index["Bip001Head"]
        rb = sk.bind[i, :3, :3]
        angles = np.concatenate([np.linspace(0, -60, 20), np.full(40, -60.0)])
        best = None
        for sign in (1, -1):                     # 兩個方向都試，取辮子壓得比較深的那個當測試情境
            quats = [matrix_to_quat(sk.local_bind[i, :3, :3] @ rb.T @ body_anim.axis_angle([1, 0, 0], sign * a) @ rb).tolist() for a in angles]
            clip = body_anim.validate_clip({"format": FORMAT_NAME, "version": 1, "fps": 30, "frame_count": len(angles), "loop": False,
                                            "tracks": {"Bip001Head": {"rotation": quats}}}, sk)
            rigid = sk.fk(sk.locals_from_clip(clip))
            caps = sk.colliders
            m = rigid[:, [sk.index[c["bone"]] for c in caps]]
            a_w = np.einsum("fkij,kj->fki", m[..., :3, :3], np.array([c["a"] for c in caps])) + m[..., :3, 3]
            b_w = np.einsum("fkij,kj->fki", m[..., :3, :3], np.array([c["b"] for c in caps])) + m[..., :3, 3]
            radius = np.array([c["radius"] for c in caps])
            braid = [sk.index[f"Bone_Hair0{n}_L"] for n in range(27, 32)]
            def depth(world):
                worst = 0.0
                for f in range(len(world)):
                    for bone in braid:
                        rest = body_anim._segment_distance(sk.bind[bone, :3, 3], a_w[0], b_w[0])[0]
                        now = body_anim._segment_distance(world[f, bone, :3, 3], a_w[f], b_w[f])[0]
                        worst = max(worst, float((np.minimum(radius, rest) - now).max()))
                return worst
            off = depth(body_anim.simulate_springs(sk, rigid, 30, False, collide=False))
            on = depth(body_anim.simulate_springs(sk, rigid, 30, False, collide=True))
            if best is None or off > best[0]:
                best = (off, on)
        self.assertGreater(best[0], 1.2)        # 沒碰撞：穿進去超過一公分
        self.assertLess(best[1], 0.4)           # 有碰撞：幾乎不穿

    def test_interpolation_keeps_joints_attached(self):
        """以 CPU 重現著色器的幀間內插：高速旋轉時子骨關節仍貼在父骨上。"""
        sk = self.sk
        i, p = sk.index["Bip001RFinger11"], sk.index["Bip001RFinger1"]
        rb = sk.bind[i, :3, :3]
        quats = [matrix_to_quat(sk.local_bind[i, :3, :3] @ rb.T @ body_anim.axis_angle([1, 0, 0], a) @ rb).tolist() for a in (0, 110)]
        clip = body_anim.validate_clip({"format": FORMAT_NAME, "version": 1, "fps": 30, "frame_count": 2,
                                        "tracks": {"Bip001RFinger11": {"rotation": quats}}}, sk)
        skin = sk.skin_matrices(clip, spring=False)
        def midpoint(bone, pivot_fix):
            a, b = skin[0, bone], skin[1, bone]
            r = 0.5 * (a[:3, :3] + b[:3, :3])
            x = r[0] / np.linalg.norm(r[0]); y = r[1] - x * (r[1] @ x); y /= np.linalg.norm(y)
            r = np.stack([x, y, np.cross(x, y)])
            pivot = sk.bind[bone, :3, 3]
            t = 0.5 * (a[:3] @ np.append(pivot, 1) + b[:3] @ np.append(pivot, 1)) - r @ pivot if pivot_fix else 0.5 * (a[:3, 3] + b[:3, 3])
            return r, t
        joint = sk.bind[i, :3, 3]
        gaps = []
        for fix in (False, True):
            (rc, tc), (rp, tp) = midpoint(i, fix), midpoint(p, fix)
            gaps.append(np.linalg.norm((rc @ joint + tc) - (rp @ joint + tp)))
        self.assertGreater(gaps[0], 5.0)       # 舊做法：關節偏離好幾公分
        self.assertLess(gaps[1], 1e-6)         # 新做法：貼合

    def test_test_clip_keeps_feet_planted_and_is_smooth(self):
        import make_test_body_clip
        clip = body_anim.validate_clip(make_test_body_clip.build(self.sk), self.sk)
        world = self.sk.fk(self.sk.locals_from_clip(clip))
        foot = world[:, self.sk.index["Bip001LFoot"], :3, 3]
        self.assertLess(np.abs(foot - self.sk.bind[self.sk.index["Bip001LFoot"], :3, 3]).max(), 1e-2)
        hand = world[:, self.sk.index["Bip001RHand"], :3, 3]
        self.assertGreater(hand[:, 2].max() - hand[0, 2], 30)       # 手確實舉高
        pelvis = world[:, self.sk.index["Bip001Pelvis"], :3, 3]
        self.assertGreater(pelvis[0, 2] - pelvis[:, 2].min(), 10)   # 確實蹲下
        step = np.linalg.norm(np.diff(np.concatenate([hand, hand[:1]]), axis=0), axis=1)
        self.assertLess(step.max(), 8.0)                            # 每幀位移（公分），含循環接點

    def test_mod_ini_and_buffers(self):
        import tempfile, make_test_body_clip
        clip = body_anim.validate_clip(make_test_body_clip.build(self.sk, duration=0.2), self.sk)
        with tempfile.TemporaryDirectory() as tmp:
            summary = body_anim.bake_to_mod(self.sk, clip, Path(tmp), "f02baf77")
            ini = (Path(tmp) / "mod.ini").read_text(encoding="utf-8")
            for s in summary["sections"]:
                size = (Path(tmp) / "Buffers" / f"Pose_Section{s['section']}.buf").stat().st_size
                self.assertEqual(size, s["entries"] * 80 * clip["frame_count"])
                self.assertIn(f"$override_count = {s['entries']}", ini)
            self.assertIn(f"global $anim_frames = {clip['frame_count']}", ini)
            self.assertEqual(ini.count("match_first_index"), len(self.sk.sections))

    def test_hlsl_compiles_without_warnings(self):
        dll_path = Path(r"C:\Windows\System32\d3dcompiler_47.dll")
        if not dll_path.is_file():
            self.skipTest("d3dcompiler_47.dll not found")
        dll = ctypes.WinDLL(str(dll_path))
        source = (PROJECT_ROOT / "mod" / "WuWaBodyAnim" / "Shaders" / "BodyPoseOverride.hlsl").read_bytes()
        code, errors = ctypes.c_void_p(), ctypes.c_void_p()
        result = dll.D3DCompile(ctypes.c_char_p(source), ctypes.c_size_t(len(source)), ctypes.c_char_p(b"BodyPoseOverride.hlsl"),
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

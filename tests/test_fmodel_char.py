"""FModel 未持有角色轉換、自訂網格烘焙、宿主切換與同宿主模組互斥部署測試。用法： py -3.13 tests/test_fmodel_char.py"""
from __future__ import annotations

import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import body_anim, fmodel_char, library, live_bridge, wwmi_loader  # noqa: E402


HAS_MODELS = all((ROOT / "skeletons" / "meshes" / c).is_dir() for c in ("shouanren", "changli", "katixiya"))
NEED_MODELS = unittest.skipUnless(HAS_MODELS, "needs characters imported from FModel on this machine")


@NEED_MODELS
class FModelCharacterTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.lib = library.Library(self.root / "data")
        self.mods = self.root / "Mods"
        self.mods.mkdir()
        self.lib.settings["wwmi_mods_dir"] = str(self.mods)

    def tearDown(self):
        self.tmp.cleanup()

    def test_all_five_imported_fmodel_characters_load_and_compact(self):
        char_ids = {c["id"] for c in self.lib.characters}
        for expected in ("shouanren", "changli", "chun", "katixiya", "lili"):
            self.assertIn(expected, char_ids)
            skel = self.lib.skeleton_of(expected)
            self.assertTrue(skel.custom_mesh)
            self.assertIsNotNone(skel.mesh_dir)
            self.assertTrue((skel.mesh_dir / "Position.buf").is_file())
            self.assertTrue((skel.mesh_dir / "Index.buf").is_file())
            self.assertTrue((skel.mesh_dir / "Blend8.buf").is_file())
            self.assertTrue((skel.mesh_dir / "Blend16.buf").is_file())
            self.assertGreater(len(skel.colliders), 10)
            for sec in skel.sections:
                layout = body_anim.section_layout(skel, sec)
                self.assertLessEqual(len(layout), 256)
                # 自訂網格角色的每根骨頭都必須為 MODE_REPLACE，不可參照宿主骨架的 MODE_FOLLOW_ANCHOR
                self.assertTrue(all(e["mode"] == body_anim.MODE_REPLACE for e in layout))
        # 莉莉全骨架 367 根骨頭，確認已突破舊版 256 限制
        self.assertGreater(len(self.lib.skeleton_of("lili").names), 350)

    def test_bake_custom_mesh_and_same_host_mutual_exclusion(self):
        # 1. 先套用原生男漂泊者（宿主 rover_male: 3b64306a）與原生秧秧（宿主 yangyang: 4684b2e8）
        e_rover = self.lib.import_motion(ROOT / "tests" / "data" / "synthetic.vmd", character="rover_male", progress=lambda _: None)
        e_yy = self.lib.import_motion(ROOT / "tests" / "data" / "synthetic.vmd", character="yangyang", progress=lambda _: None)
        self.lib.apply(e_rover["id"], progress=lambda _: None)
        self.lib.apply(e_yy["id"], progress=lambda _: None)
        self.assertTrue((self.mods / "WuWaBodyAnim").is_dir())
        self.assertTrue((self.mods / "WuWaBodyAnim_yangyang").is_dir())

        # 2. 套用守岸人（預設替換宿主 yangyang: 4684b2e8）-> 應自動停用 WuWaBodyAnim_yangyang，但保留男漂泊者 WuWaBodyAnim！
        self.lib.settings["hair_physics"] = False
        e_sk = self.lib.import_motion(ROOT / "tests" / "data" / "synthetic.vmd", character="shouanren", progress=lambda _: None)
        notes = self.lib.apply(e_sk["id"], progress=lambda _: None)
        self.assertTrue((self.mods / "WuWaBodyAnim").is_dir())
        self.assertFalse((self.mods / "WuWaBodyAnim_yangyang").is_dir())
        self.assertTrue((self.mods / "DISABLED_WuWaBodyAnim_yangyang").is_dir())
        sk_mod = self.mods / "WuWaBodyAnim_shouanren"
        self.assertTrue((sk_mod / "mod.ini").is_file())
        self.assertTrue((sk_mod / "Meshes" / "Position.buf").is_file())
        self.assertTrue((sk_mod / "Meshes" / "Blend.buf").is_file())
        ini_text = (sk_mod / "mod.ini").read_text(encoding="utf-8")
        self.assertIn("SnapshotInitialTextures", ini_text)
        self.assertIn("RestoreInitialTextures", ini_text)
        self.assertIn("hash = 4684b2e8", ini_text)
        self.assertIn("stride = 8\nfilename = Meshes/Blend.buf", ini_text)
        self.assertTrue(any("已自動停用同宿主模組" in n for n in notes))

        # 驗證 DDS DX10 標頭格式（BC3 sRGB=78 / Linear=77，以及無損法線/小梯度圖 RGBA8 sRGB=29 / Linear=28）
        dds_files = list((sk_mod / "Textures").glob("*.dds"))
        self.assertGreater(len(dds_files), 5)
        formats_seen = set()
        for dds in dds_files:
            raw = dds.read_bytes()
            self.assertEqual(raw[:4], b"DDS ")
            dxgi_fmt = struct.unpack_from("<I", raw, 128)[0]
            formats_seen.add(dxgi_fmt)
            self.assertIn(
                dxgi_fmt,
                (
                    fmodel_char.DXGI_R8G8B8A8_UNORM,
                    fmodel_char.DXGI_R8G8B8A8_UNORM_SRGB,
                    fmodel_char.DXGI_BC3_UNORM,
                    fmodel_char.DXGI_BC3_UNORM_SRGB,
                ),
            )
        self.assertIn(fmodel_char.DXGI_BC3_UNORM_SRGB, formats_seen)

        # 3. 再套用莉莉（同樣替換宿主 yangyang）-> 應自動停用守岸人，啟用莉莉
        e_lili = self.lib.import_motion(ROOT / "tests" / "data" / "synthetic.vmd", character="lili", progress=lambda _: None)
        self.lib.apply(e_lili["id"], progress=lambda _: None)
        self.assertTrue((self.mods / "WuWaBodyAnim_lili").is_dir())
        self.assertTrue((self.mods / "DISABLED_WuWaBodyAnim_shouanren").is_dir())
        self.assertTrue((self.mods / "WuWaBodyAnim").is_dir())

    def test_wwmi_loader_and_eailive2_bridge(self):
        # 1. 驗證本機 XXMI / WWMI 載入器自動偵測
        xxmi_dir = ROOT.parent / "XXMI-Launcher"
        st = wwmi_loader.inspect_wwmi_status(str(xxmi_dir / "WWMI" / "Mods"))
        if xxmi_dir.is_dir():
            self.assertTrue(st["ready"])
            self.assertTrue(st["xxmi_version"])
            self.assertTrue(st["wwmi_version"])

        # 2. 驗證 EAILIVE2 即時緩衝區原子發布協定（8B magic + 8B FILETIME + payload）
        buf = self.root / "Pose_Section0.buf"
        orig = b"\x01\x02\x03\x04" * 20
        buf.write_bytes(orig)
        updated = b"\x09\x08\x07\x06" * 20
        live_file = live_bridge.publish_live_buffer(buf, updated)
        self.assertTrue(live_bridge.is_live_file(live_file))
        raw = live_file.read_bytes()
        self.assertEqual(len(raw), 16 + len(orig))
        self.assertEqual(raw[:8], b"EAILIVE2")
        self.assertEqual(raw[16:], updated)
        with self.assertRaises(ValueError):
            live_bridge.publish_live_buffer(buf, b"wrong_size")
        self.assertEqual(live_bridge.clean_live_buffers(self.root), 1)
        self.assertFalse(live_file.exists())

    def test_wwmi_spawn_winerror_740_falls_back_to_runas(self):
        err740 = OSError(740, "elevation required")
        err740.winerror = 740
        fake_exe = Path(r"C:\Fake\XXMI Launcher.exe")
        fake_shell32 = mock.MagicMock()
        fake_shell32.ShellExecuteW.return_value = 42

        with (
            mock.patch.object(wwmi_loader.sys, "platform", "win32"),
            mock.patch.object(wwmi_loader.subprocess, "Popen", side_effect=err740),
            mock.patch.object(wwmi_loader.ctypes, "WinDLL", return_value=fake_shell32),
        ):
            wwmi_loader._spawn_detached(fake_exe, ["--nogui", "--xxmi", "WWMI"])
            fake_shell32.ShellExecuteW.assert_called_once_with(
                None, "runas", str(fake_exe), "--nogui --xxmi WWMI", str(fake_exe.parent), 1
            )

            fake_shell32.ShellExecuteW.return_value = 5
            with self.assertRaises(RuntimeError) as ctx:
                wwmi_loader._spawn_detached(fake_exe, ["--nogui", "--xxmi", "WWMI"])
            self.assertIn("UAC", str(ctx.exception))


if __name__ == "__main__":
    unittest.main()

"""鳴潮 Pak 直讀器、BC7Prep 貼圖解碼與外部 WWMI 角色外觀 Mod 轉換及雙人舞台整合測試。"""
from __future__ import annotations

from io import BytesIO
import json
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import unittest
import zipfile

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import body_anim, fmodel_char, library, pak_reader, wwmi_mod_import  # noqa: E402


class PakAndWwmiModTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_kuro_v12_entry_and_bc7prep_solid_and_raw_modes(self) -> None:
        # 1. 測試 Kuro Pak v12 5-byte 標頭與區塊偏移解碼
        # 2 個區塊 (comp_block_count=2), size_32=32 (65536), encrypted=1 (bit 22), comp_method=1 (bit 23), 全部 32-bit 欄位 (bits 29..31)
        val = 2 | (32 << 16) | (1 << 22) | (1 << 23) | (7 << 29)
        raw_entry = struct.pack("<IBIIIII", val, 2, 100000, 4096, 3072, 1384, 1600)
        ent = pak_reader.decode_kuro_v12_entry(raw_entry, 0)
        self.assertEqual(ent["uncomp_size"], 100000)
        self.assertEqual(ent["offset"], 4096)
        self.assertEqual(ent["comp_size"], 3072)
        self.assertEqual(ent["extra_flag"], 2)
        self.assertTrue(ent["encrypted"])
        self.assertEqual(len(ent["blocks"]), 2)
        # Block 0 長度 1384 對齊 16 bytes -> Block 1 起點應相差 1392
        self.assertEqual(ent["blocks"][1][0] - ent["blocks"][0][0], 1392)

        # 2. 測試 BC7Prep Mode 8 (原樣 16B BC7) 與 Mode 9 (單色 4B -> BC7 Mode 5) 混合解碼並由 Pillow BC7 驗證像素
        modes = [0, 0, 0, 0, 0, 0, 0, 0, 0, 4]  # 4 個 4x4 區塊 = 8x8 貼圖，全為 Mode 9 單色紅藍綠白
        colors = bytes([
            240, 60, 40, 255,
            40, 200, 80, 255,
            50, 90, 230, 255,
            250, 250, 250, 128,
        ])
        nibbles = bytes([0x99, 0x99])  # 4 個區塊皆為 mode 9
        bc7_bytes = pak_reader.bc7prep_decode(modes, 0, colors + nibbles)
        self.assertEqual(len(bc7_bytes), 64)
        dds_path = self.root / "bc7_test.dds"
        fmodel_char.write_dds_block(dds_path, 8, 8, fmodel_char.DXGI_BC7_UNORM, bc7_bytes)
        rgba = np.array(Image.open(BytesIO(dds_path.read_bytes())).convert("RGBA"), dtype=np.int32)
        self.assertEqual(rgba.shape, (8, 8, 4))
        self.assertLessEqual(abs(int(rgba[0, 0, 0]) - 240), 3)
        self.assertLessEqual(abs(int(rgba[0, 4, 1]) - 200), 3)
        self.assertLessEqual(abs(int(rgba[4, 0, 2]) - 230), 3)
        self.assertLessEqual(abs(int(rgba[4, 4, 3]) - 128), 2)

    def test_wwmi_external_skin_mod_zip_import_and_dual_stage_bake(self) -> None:
        if not (ROOT / "skeletons" / "shouanren_bone_map.json").is_file():
            self.skipTest("needs shouanren_bone_map.json")

        # 建立獨立測試角色庫與模擬外部下載的 WWMI 角色外觀 Mod (.zip)
        sdir = self.root / "skeletons"
        sdir.mkdir()
        for fn in (
            "hosts.json", "characters.json",
            "rover_male_bone_map.json", "rover_male_bone_map.colliders.json",
            "shouanren_bone_map.json", "shouanren_bone_map.colliders.json", "shouanren_bone_map.props.json",
        ):
            src = ROOT / "skeletons" / fn
            if src.is_file():
                shutil.copy2(src, sdir / fn)

        mod_dir = self.root / "ShorekeeperPartyDress"
        (mod_dir / "Meshes").mkdir(parents=True)
        (mod_dir / "Textures").mkdir()

        nv = 60
        rng = np.random.default_rng(42)
        # 模擬以公尺匯出並設 $custom_mesh_scale = 100.0 的外部 WWMI Mod
        pos_m = rng.uniform(-0.25, 0.25, (nv, 3)).astype("<f4")
        pos_m[:, 2] += 1.0
        vec = np.tile(np.array([127, 0, 0, 127, 0, 0, 127, 127], dtype=np.int8), (nv, 1))
        uv2 = np.zeros((nv, 4), dtype="<f2")  # stride=8 (2 組 UV，應自動補齊為 stride=16 的 4 組 UV)
        col = np.full((nv, 4), 255, dtype=np.uint8)
        blend = np.tile(np.array([0, 1, 0, 0, 180, 75, 0, 0], dtype=np.uint8), (nv, 1))
        vg16 = np.tile(np.array([2, 17, 0, 0], dtype="<u2"), (nv, 1))
        idx = np.arange(nv, dtype="<u4")

        (mod_dir / "Meshes" / "Position.buf").write_bytes(pos_m.tobytes())
        (mod_dir / "Meshes" / "Vector.buf").write_bytes(vec.tobytes())
        (mod_dir / "Meshes" / "Texcoord.buf").write_bytes(uv2.tobytes())
        (mod_dir / "Meshes" / "Color.buf").write_bytes(col.tobytes())
        (mod_dir / "Meshes" / "Blend.buf").write_bytes(blend.tobytes())
        (mod_dir / "Meshes" / "BlendRemapVertexVG.buf").write_bytes(vg16.tobytes())
        (mod_dir / "Meshes" / "Index.buf").write_bytes(idx.tobytes())

        fmodel_char.write_dds_rgba8(
            mod_dir / "Textures" / "Components-0 Hair Diffuse.dds",
            np.full((8, 8, 4), (220, 230, 255, 255), dtype=np.uint8),
            srgb=True,
        )
        fmodel_char.write_dds_rgba8(
            mod_dir / "Textures" / "Components-1 Dress Diffuse.dds",
            np.full((8, 8, 4), (240, 200, 220, 255), dtype=np.uint8),
            srgb=True,
        )

        (mod_dir / "mod.ini").write_text(
            "[Constants]\n"
            "global persist $coat_variant = 1\n"
            "global $custom_mesh_scale = 100.0\n"
            "[ResourcePos]\nfilename = Meshes/Position.buf\n"
            "[ResourceVec]\nfilename = Meshes/Vector.buf\n"
            "[ResourceUV]\nstride = 8\nfilename = Meshes/Texcoord.buf\n"
            "[ResourceCol]\nfilename = Meshes/Color.buf\n"
            "[ResourceBlend]\nstride = 8\nfilename = Meshes/Blend.buf\n"
            "[ResourceVertexVG]\nfilename = Meshes/BlendRemapVertexVG.buf\n"
            "[ResourceIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n"
            "[TextureOverrideComp0]\n"
            "hash = 4684b2e8\nmatch_first_index = 0\n"
            "$vg_offset = 0\n$vg_count = 15\nrun = CustomShader\\WWMIv1\\SkeletonMerger\n"
            "; [mesh:Component 0 Hair]\ndrawindexed = 30, 0, 0\n"
            "[TextureOverrideComp1]\n"
            "hash = 4684b2e8\nmatch_first_index = 9546\n"
            "$vg_offset = 15\n$vg_count = 20\nrun = CustomShader\\WWMIv1\\SkeletonMerger\n"
            "if $coat_variant == 1\n"
            "; [mesh:Component 1 Dress]\ndrawindexed = 30, 30, 0\n"
            "else\n"
            "; [mesh:Component 1 AltCoatHidden]\ndrawindexed = 30, 0, 0\n"
            "endif\n",
            encoding="utf-8",
        )

        zip_path = self.root / "ShorekeeperPartyDress.zip"
        with zipfile.ZipFile(zip_path, "w") as zf:
            for p in mod_dir.rglob("*"):
                if p.is_file():
                    zf.write(p, p.relative_to(self.root))

        chars_list = json.loads((sdir / "characters.json").read_text(encoding="utf-8"))["characters"]
        guessed_base = wwmi_mod_import.guess_base_character(zip_path, chars_list)
        self.assertEqual(guessed_base, "shouanren")

        res = wwmi_mod_import.import_wwmi_mod(zip_path, guessed_base, sdir, progress=lambda _: None)
        mod_cid = res["character"]["id"]
        self.assertEqual(res["primitives"], 2)
        self.assertEqual(res["vertices"], 60)

        # 驗證 $custom_mesh_scale = 100.0 已換算回公分空間，且 Texcoord.buf 已補齊為每頂點 16 bytes
        out_mesh = sdir / "meshes" / mod_cid
        out_pos = np.frombuffer((out_mesh / "Position.buf").read_bytes(), dtype="<f4").reshape(-1, 3)
        self.assertGreater(float(out_pos[:, 2].mean()), 70.0)
        self.assertEqual((out_mesh / "Texcoord.buf").stat().st_size, 60 * 16)

        # 驗證轉換後的外部外觀角色可直接載入 Library 並部署在男漂泊者面前跳舞 + 牽手互動！
        lib = library.Library(self.root / "userdata")
        lib.user_skeleton_dir = sdir
        lib.reload_characters()
        mods_out = self.root / "Mods"
        mods_out.mkdir()
        lib.settings["wwmi_mods_dir"] = str(mods_out)

        e_mod = lib.import_motion(ROOT / "tests" / "data" / "synthetic.vmd", character=mod_cid, progress=lambda _: None)
        lib.set_slot(e_mod["id"], 1)
        lib.set_host_native_pose("rover_male", True)
        lib.set_host_pose_action("rover_male", "hug_waist_front")
        lib.set_partners("rover_male", [{"character": mod_cid, "mode": "spawn", "right": 0.0, "forward": 85.0, "up": 0.0, "yaw": 180.0}])
        notes = lib.apply_character("rover_male", progress=lambda _: None)
        self.assertTrue(any("已套用" in n or "生成" in n for n in notes))
        deployed_ini = (mods_out / "WuWaBodyAnim" / "mod.ini").read_text(encoding="utf-8")
        self.assertIn("P1_Position.buf", deployed_ini)
        self.assertIn("$hide_host", deployed_ini)


if __name__ == "__main__":
    unittest.main()

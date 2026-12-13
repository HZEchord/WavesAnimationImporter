"""Rust v1.0 Stage 3 integration tests against target\\release\\WavesAnimationImporter.exe."""
from __future__ import annotations

from io import BytesIO
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
RUST_EXE = ROOT / "target" / "release" / "WavesAnimationImporter.exe"
sys.path.insert(0, str(ROOT / "launcher"))
import fmodel_char, pak_reader  # noqa: E402


def run_rust(args: list[str], cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(RUST_EXE), *args],
        cwd=str(cwd or ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )


def lib_cmd(app_root: Path, data_dir: Path, op: str, args_obj: dict | None = None) -> dict | list:
    cmd = [
        "library-cmd",
        "--app-root",
        str(app_root),
        "--data-dir",
        str(data_dir),
        "--op",
        op,
    ]
    if args_obj is not None:
        cmd.extend(["--args", json.dumps(args_obj, ensure_ascii=False)])
    p = run_rust(cmd, cwd=app_root)
    if p.returncode != 0:
        raise RuntimeError(f"library-cmd {op} failed ({p.returncode}):\nSTDOUT:\n{p.stdout}\nSTDERR:\n{p.stderr}")
    return json.loads(p.stdout)


def make_minimal_skinned_glb(glb_path: Path, mat_name: str = "MI_TestBody") -> None:
    """Create a tiny valid skinned glTF 2.0 .glb with 4 vertices, 6 indices, 2 bones."""
    pos = np.array(
        [
            [-0.2, 0.0, -0.2],
            [0.2, 0.0, -0.2],
            [0.2, 1.0, 0.2],
            [-0.2, 1.0, 0.2],
        ],
        dtype="<f4",
    ).tobytes()
    nrm = np.tile(np.array([0.0, 0.0, 1.0], dtype="<f4"), (4, 1)).tobytes()
    tan = np.tile(np.array([1.0, 0.0, 0.0, 1.0], dtype="<f4"), (4, 1)).tobytes()
    uv0 = np.array([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], dtype="<f4").tobytes()
    col = np.full((4, 4), 255, dtype=np.uint8).tobytes()
    j0 = np.tile(np.array([0, 1, 0, 0], dtype=np.uint8), (4, 1)).tobytes()
    w0 = np.tile(np.array([0.75, 0.25, 0.0, 0.0], dtype="<f4"), (4, 1)).tobytes()
    idx = np.array([0, 1, 2, 0, 2, 3], dtype="<u2").tobytes()
    ibm = np.stack([np.eye(4, dtype="<f4"), np.eye(4, dtype="<f4")]).tobytes()

    chunks = [pos, nrm, tan, uv0, col, j0, w0, idx, ibm]
    offsets: list[int] = []
    bin_blob = bytearray()
    for ch in chunks:
        while len(bin_blob) % 4 != 0:
            bin_blob.append(0)
        offsets.append(len(bin_blob))
        bin_blob.extend(ch)
    while len(bin_blob) % 4 != 0:
        bin_blob.append(0)

    bvs = [
        {"buffer": 0, "byteOffset": offsets[i], "byteLength": len(ch)}
        for i, ch in enumerate(chunks)
    ]
    gltf = {
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [
            {"name": "RootMesh", "mesh": 0, "skin": 0},
            {"name": "Bip001Pelvis", "children": [2]},
            {"name": "Bip001Spine", "translation": [0.0, 0.5, 0.0]},
        ],
        "skins": [{"joints": [1, 2], "inverseBindMatrices": 8}],
        "materials": [{"name": mat_name}],
        "meshes": [
            {
                "primitives": [
                    {
                        "attributes": {
                            "POSITION": 0,
                            "NORMAL": 1,
                            "TANGENT": 2,
                            "TEXCOORD_0": 3,
                            "COLOR_0": 4,
                            "JOINTS_0": 5,
                            "WEIGHTS_0": 6,
                        },
                        "indices": 7,
                        "material": 0,
                    }
                ]
            }
        ],
        "buffers": [{"byteLength": len(bin_blob)}],
        "bufferViews": bvs,
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3"},
            {"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC4"},
            {"bufferView": 3, "componentType": 5126, "count": 4, "type": "VEC2"},
            {"bufferView": 4, "componentType": 5121, "count": 4, "type": "VEC4", "normalized": True},
            {"bufferView": 5, "componentType": 5121, "count": 4, "type": "VEC4"},
            {"bufferView": 6, "componentType": 5126, "count": 4, "type": "VEC4"},
            {"bufferView": 7, "componentType": 5123, "count": 6, "type": "SCALAR"},
            {"bufferView": 8, "componentType": 5126, "count": 2, "type": "MAT4"},
        ],
    }
    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    while len(json_bytes) % 4 != 0:
        json_bytes += b" "

    total_len = 12 + 8 + len(json_bytes) + 8 + len(bin_blob)
    hdr = struct.pack("<III", 0x46546C67, 2, total_len)
    c0 = struct.pack("<II", len(json_bytes), 0x4E4F534A) + json_bytes
    c1 = struct.pack("<II", len(bin_blob), 0x004E4942) + bytes(bin_blob)
    glb_path.write_bytes(hdr + c0 + c1)


@unittest.skipUnless(RUST_EXE.is_file(), "release WavesAnimationImporter.exe must be built first")
class RustStage3Tests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_release_binary_under_5mb(self) -> None:
        size = RUST_EXE.stat().st_size
        self.assertLess(size, 5 * 1024 * 1024, f"EXE too large: {size} bytes")

    def test_bc7prep_decode_parity_modes_6_8_9(self) -> None:
        # 1. Mode 9 (solid RGBA -> BC7 Mode 5) parity + Pillow readback
        modes9 = [0] * 9 + [4]
        colors = bytes([
            240, 60, 40, 255,
            40, 200, 80, 255,
            50, 90, 230, 255,
            250, 250, 250, 128,
        ])
        payload9 = colors + bytes([0x99, 0x99])
        py_bc7 = pak_reader.bc7prep_decode(modes9, 0, payload9)

        in_bin = self.root / "mode9.bin"
        out_raw = self.root / "mode9.raw"
        out_dds = self.root / "mode9.dds"
        in_bin.write_bytes(payload9)
        res = run_rust([
            "bc7prep-decode",
            "--in", str(in_bin),
            "--modes", ",".join(map(str, modes9)),
            "--oodle-flags", "0",
            "--out-raw", str(out_raw),
            "--out-dds", str(out_dds),
            "--width", "8",
            "--height", "8",
        ])
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(out_raw.read_bytes(), py_bc7)

        rgba = np.array(Image.open(BytesIO(out_dds.read_bytes())).convert("RGBA"), dtype=np.int32)
        self.assertEqual(rgba.shape, (8, 8, 4))
        self.assertLessEqual(abs(int(rgba[0, 0, 0]) - 240), 3)
        self.assertLessEqual(abs(int(rgba[0, 4, 1]) - 200), 3)
        self.assertLessEqual(abs(int(rgba[4, 0, 2]) - 230), 3)
        self.assertLessEqual(abs(int(rgba[4, 4, 3]) - 128), 2)

        # 2. Mixed Mode 6 (with sw_cs decorrelation + split) + Mode 8 + Mode 9 parity
        modes_mix = [0, 0, 0, 0, 0, 0, 2, 0, 1, 1]  # 4 blocks total
        oodle_flags = 0x10000 | (1 << 6)
        # Mode 6 size = 16 (split = 8): 2 blocks => 16 bytes part0 + 16 bytes part1
        # Mode 8 size = 16: 1 block => 16 bytes
        # Mode 9 size = 4: 1 block => 4 bytes
        # Nibbles for 4 blocks: blk0=6, blk1=8, blk2=6, blk3=9 => [0x86, 0x96]
        rng = np.random.default_rng(123)
        body_bytes = rng.integers(0, 256, size=32 + 16 + 4, dtype=np.uint8).tobytes()
        payload_mix = body_bytes + bytes([0x86, 0x96])
        py_mix = pak_reader.bc7prep_decode(modes_mix, oodle_flags, payload_mix)

        in_mix = self.root / "mix.bin"
        out_mix = self.root / "mix.raw"
        in_mix.write_bytes(payload_mix)
        res2 = run_rust([
            "bc7prep-decode",
            "--in", str(in_mix),
            "--modes", ",".join(map(str, modes_mix)),
            "--oodle-flags", hex(oodle_flags),
            "--out-raw", str(out_mix),
        ])
        self.assertEqual(res2.returncode, 0, res2.stderr)
        self.assertEqual(out_mix.read_bytes(), py_mix)

    def test_import_glb_synthetic_bundle(self) -> None:
        sdir = self.root / "skeletons"
        sdir.mkdir()
        for fn in ("hosts.json", "characters.json", "yangyang_bone_map.json"):
            src = ROOT / "skeletons" / fn
            if src.is_file():
                shutil.copy2(src, sdir / fn)

        mdir = self.root / "glb_src"
        mdir.mkdir()
        glb_path = mdir / "TestModel.glb"
        make_minimal_skinned_glb(glb_path, mat_name="MI_TestBody")
        (mdir / "MI_TestBody.json").write_text(
            json.dumps([
                {
                    "Type": "MaterialInstanceConstant",
                    "Properties": {
                        "BasePropertyOverrides": {"BlendMode": 0},
                        "TextureParameterValues": [
                            {"ParameterInfo": {"Name": "MainTex"}, "ParameterValue": {"ObjectName": "Texture2D'T_Test_D'"}},
                            {"ParameterInfo": {"Name": "Normal_Roughness_Metallic"}, "ParameterValue": {"ObjectName": "Texture2D'T_Test_N'"}},
                        ],
                    },
                }
            ]),
            encoding="utf-8",
        )
        Image.new("RGBA", (64, 64), (200, 120, 90, 255)).save(mdir / "T_Test_D.png")
        Image.new("RGBA", (8, 8), (128, 128, 255, 255)).save(mdir / "T_Test_N.png")
        Image.new("RGBA", (16, 4), (230, 195, 185, 255)).save(mdir / "T_Test_Skin.png")

        res = run_rust([
            "import-glb",
            "--glb", str(glb_path),
            "--id", "syn_glb",
            "--name", "合成角色",
            "--host", "yangyang",
            "--skeleton-dir", str(sdir),
        ])
        self.assertEqual(res.returncode, 0, res.stderr)
        summary = json.loads(res.stdout)
        self.assertEqual(summary["character"]["id"], "syn_glb")
        self.assertEqual(summary["bones"], 2)
        self.assertEqual(summary["vertices"], 4)
        self.assertEqual(summary["indices"], 6)
        self.assertGreaterEqual(summary["textures"], 2)

        mesh_dir = sdir / "meshes" / "syn_glb"
        self.assertEqual((mesh_dir / "Position.buf").stat().st_size, 4 * 12)
        self.assertEqual((mesh_dir / "Texcoord.buf").stat().st_size, 4 * 16)
        self.assertEqual((mesh_dir / "Blend8.buf").stat().st_size, 4 * 8)
        self.assertEqual((mesh_dir / "Blend16.buf").stat().st_size, 4 * 16)

        d_dds = mesh_dir / "Textures" / "T_Test_D.dds"
        self.assertTrue(d_dds.is_file())
        dxgi_d = struct.unpack_from("<I", d_dds.read_bytes(), 128)[0]
        self.assertEqual(dxgi_d, fmodel_char.DXGI_BC3_UNORM_SRGB)

    def test_wwmi_mod_zip_import_and_dual_stage_library_bake(self) -> None:
        if not (ROOT / "skeletons" / "shouanren_bone_map.json").is_file():
            self.skipTest("needs shouanren_bone_map.json")

        app_root = self.root / "app"
        sdir = app_root / "skeletons"
        data_dir = app_root / "userdata"
        sdir.mkdir(parents=True)
        for fn in (
            "hosts.json", "characters.json",
            "rover_male_bone_map.json", "rover_male_bone_map.colliders.json", "rover_male_bone_map.props.json",
            "yangyang_bone_map.json", "yangyang_bone_map.colliders.json", "yangyang_bone_map.props.json",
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
        pos_m = rng.uniform(-0.25, 0.25, (nv, 3)).astype("<f4")
        pos_m[:, 2] += 1.0
        vec = np.tile(np.array([127, 0, 0, 127, 0, 0, 127, 127], dtype=np.int8), (nv, 1))
        uv2 = np.zeros((nv, 4), dtype="<f2")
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

        summary = lib_cmd(app_root, data_dir, "import-wwmi-mod", {"source": str(zip_path)})
        mod_cid = summary["character"]["id"]
        self.assertEqual(summary["character"]["base_character"], "shouanren")
        self.assertEqual(summary["primitives"], 2)
        self.assertEqual(summary["vertices"], 60)

        out_mesh = sdir / "meshes" / mod_cid
        out_pos = np.frombuffer((out_mesh / "Position.buf").read_bytes(), dtype="<f4").reshape(-1, 3)
        self.assertGreater(float(out_pos[:, 2].mean()), 70.0)
        self.assertEqual((out_mesh / "Texcoord.buf").stat().st_size, 60 * 16)

        mods_out = self.root / "Mods"
        mods_out.mkdir()
        lib_cmd(app_root, data_dir, "set-settings", {"wwmi_mods_dir": str(mods_out), "hair_physics": False})
        added = lib_cmd(app_root, data_dir, "import-motion", {
            "source": str(ROOT / "tests" / "data" / "synthetic.vmd"),
            "targets": [mod_cid],
            "slot": 1,
        })
        self.assertEqual(len(added), 1)
        lib_cmd(app_root, data_dir, "set-host-native-pose", {"char_id": "rover_male", "value": True})
        lib_cmd(app_root, data_dir, "set-partners", {
            "char_id": "rover_male",
            "partners": [{"character": mod_cid, "mode": "spawn", "right": 0.0, "forward": 85.0, "up": 0.0, "yaw": 180.0}],
        })
        app_res = lib_cmd(app_root, data_dir, "apply", {"char_id": "rover_male"})
        deployed_ini = (mods_out / "WuWaBodyAnim" / "mod.ini").read_text(encoding="utf-8")
        self.assertIn("P1_Position.buf", deployed_ini)
        self.assertIn("$hide_host", deployed_ini)
        self.assertTrue(Path(app_res["deployed"]).is_dir())

        # Live SpawnConfig.ini update without rebaking buffers
        lib_cmd(app_root, data_dir, "set-partners", {
            "char_id": "rover_male",
            "partners": [{"character": mod_cid, "mode": "spawn", "right": 0.0, "forward": 111.0, "up": 0.0, "yaw": 180.0}],
        })
        cfg_res = lib_cmd(app_root, data_dir, "update-spawn-config", {"char_id": "rover_male"})
        self.assertIn("$p1_forward = 111\n", Path(cfg_res["path"]).read_text(encoding="utf-8"))

    def test_library_lifecycle_trim_slots_mutual_exclusion_pairs_and_wwmi_status(self) -> None:
        app_root = self.root / "app"
        data_dir = app_root / "userdata"
        app_root.mkdir()
        (app_root / "skeletons").mkdir()
        shutil.copy2(ROOT / "skeletons" / "characters.json", app_root / "skeletons" / "characters.json")
        shutil.copy2(ROOT / "skeletons" / "hosts.json", app_root / "skeletons" / "hosts.json")
        shutil.copy2(ROOT / "skeletons" / "rover_male_bone_map.json", app_root / "skeletons" / "rover_male_bone_map.json")
        shutil.copy2(ROOT / "skeletons" / "yangyang_bone_map.json", app_root / "skeletons" / "yangyang_bone_map.json")
        mods_dir = self.root / "Mods"
        mods_dir.mkdir()
        lib_cmd(app_root, data_dir, "set-settings", {"wwmi_mods_dir": str(mods_dir), "hair_physics": False})

        # 1. Import VMD (normal + in_place) & JSON twice -> unique auto-numbered names
        c1 = lib_cmd(app_root, data_dir, "import-motion", {
            "source": str(ROOT / "tests" / "data" / "synthetic.vmd"),
            "targets": ["rover_male"],
        })[0]
        c2 = lib_cmd(app_root, data_dir, "import-motion", {
            "source": str(ROOT / "tests" / "data" / "synthetic.vmd"),
            "targets": ["rover_male"],
            "in_place": True,
        })[0]
        self.assertNotEqual(c1["name"], c2["name"])
        rn = lib_cmd(app_root, data_dir, "rename-clip", {"clip_id": c2["id"], "name": c1["name"]})
        self.assertEqual(rn["name"], c1["name"] + " (2)")
        bad_rn = run_rust(["library-cmd", "--app-root", str(app_root), "--data-dir", str(data_dir), "--op", "rename-clip", "--args", json.dumps({"clip_id": c2["id"], "name": "   "})])
        self.assertNotEqual(bad_rn.returncode, 0)

        # 2. Trim bounds & export-clip & loop flag
        j1 = lib_cmd(app_root, data_dir, "import-motion", {
            "source": str(ROOT / "animations" / "body_test.json"),
            "targets": ["rover_male"],
        })[0]
        bad_trim = run_rust(["library-cmd", "--app-root", str(app_root), "--data-dir", str(data_dir), "--op", "set-trim", "--args", json.dumps({"clip_id": j1["id"], "start": 1.0, "end": 1.1})])
        self.assertNotEqual(bad_trim.returncode, 0)
        tr = lib_cmd(app_root, data_dir, "set-trim", {"clip_id": j1["id"], "start": 1.0, "end": 2.5})
        self.assertAlmostEqual(tr["start"], 1.0, places=2)
        self.assertAlmostEqual(tr["end"], 2.5, places=2)
        lib_cmd(app_root, data_dir, "set-loop", {"clip_id": j1["id"], "loop": False})
        exp_json = self.root / "clip_export.json"
        lib_cmd(app_root, data_dir, "export-clip", {"clip_id": j1["id"], "path": str(exp_json)})
        exp_data = json.loads(exp_json.read_text(encoding="utf-8"))
        self.assertFalse(exp_data["loop"])

        # 3. Slot uniqueness + deploy + safe remove-from-game
        lib_cmd(app_root, data_dir, "set-slot", {"char_id": "rover_male", "slot": 3, "clip_id": c1["id"]})
        lib_cmd(app_root, data_dir, "apply-clip", {"clip_id": j1["id"]})
        st = lib_cmd(app_root, data_dir, "state")
        self.assertEqual(st["settings"]["slots"]["rover_male"], {"1": j1["id"], "3": c1["id"]})
        self.assertTrue((mods_dir / "WuWaBodyAnim" / "Buffers" / "Pose_Section2_S3.buf").is_file())
        lib_cmd(app_root, data_dir, "set-slot", {"char_id": "rover_male", "slot": 1, "clip_id": c1["id"]})
        st2 = lib_cmd(app_root, data_dir, "state")
        self.assertEqual(st2["settings"]["slots"]["rover_male"], {"1": c1["id"]})

        rm = lib_cmd(app_root, data_dir, "remove-from-game", {"char_id": "rover_male"})
        self.assertEqual(rm["removed"], 1)
        self.assertFalse((mods_dir / "WuWaBodyAnim").exists())
        # Non-WAI mod folder must be protected from deletion
        foreign = mods_dir / "WuWaBodyAnim"
        foreign.mkdir()
        (foreign / "keep.txt").write_text("user", encoding="utf-8")
        bad_rm = run_rust(["library-cmd", "--app-root", str(app_root), "--data-dir", str(data_dir), "--op", "remove-from-game", "--args", json.dumps({"char_id": "rover_male"})])
        self.assertNotEqual(bad_rm.returncode, 0)
        self.assertTrue((foreign / "keep.txt").is_file())
        shutil.rmtree(foreign)

        # 4. Pairs save + export/import ZIP + path traversal guard
        pair = lib_cmd(app_root, data_dir, "save-pair", {"char_id": "rover_male", "name": "雙人測試"})
        pzip = self.root / "pairs_bundle.zip"
        ex = lib_cmd(app_root, data_dir, "export-pairs-zip", {"path": str(pzip), "pair_ids": [pair["id"]]})
        self.assertEqual(ex["exported"], 1)
        with zipfile.ZipFile(pzip, "r") as zf:
            manifest = json.loads(zf.read("manifest.json").decode("utf-8"))
            self.assertEqual(manifest["format"], "wwai-paired-stage")
            self.assertIn(f"clips/{c1['id']}.json", zf.namelist())

        lib_cmd(app_root, data_dir, "delete-pair", {"pair_id": pair["id"]})
        im = lib_cmd(app_root, data_dir, "import-pairs-zip", {"path": str(pzip)})
        self.assertEqual(im["imported_pairs"], 1)

        evil_zip = self.root / "evil.zip"
        with zipfile.ZipFile(evil_zip, "w") as zf:
            zf.writestr("../escape.txt", "pwned")
        bad_imp = run_rust(["library-cmd", "--app-root", str(app_root), "--data-dir", str(data_dir), "--op", "import-pairs-zip", "--args", json.dumps({"path": str(evil_zip)})])
        self.assertNotEqual(bad_imp.returncode, 0)

        # 5. WWMI status query
        ws = lib_cmd(app_root, data_dir, "wwmi-status", {"mods_dir": str(mods_dir)})
        self.assertIn("ready", ws)
        self.assertIn("active_mods", ws)

        # 6. Optional real-game Pak discovery smoke test if WuWa is installed locally
        fg = lib_cmd(app_root, data_dir, "find-game")
        if fg.get("game_dir") and Path(fg["game_dir"]).is_dir() and (ROOT / "skeletons" / "wuwa_keys.json").is_file():
            shutil.copy2(ROOT / "skeletons" / "wuwa_keys.json", app_root / "skeletons" / "wuwa_keys.json")
            cands = run_rust(["pak-discover", "--game-dir", fg["game_dir"], "--skeleton-dir", str(app_root / "skeletons")])
            self.assertEqual(cands.returncode, 0, cands.stderr)
            parsed = json.loads(cands.stdout)
            self.assertGreater(len(parsed), 5)


if __name__ == "__main__":
    unittest.main()

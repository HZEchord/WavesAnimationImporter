"""Standalone release verification suite for WavesAnimationImporter v1.2.10.

Tests ONLY the compiled single-executable binary and release package with zero
imports from legacy Python modules.
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import struct
import subprocess
import tempfile
import unittest
import zipfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST_EXE = ROOT / "target" / "release" / "WavesAnimationImporter.exe"
DIST_ZIP = ROOT / "dist" / "WavesAnimationImporter-1.2.10.zip"
VMD_FIXTURE = ROOT / "tests" / "data" / "synthetic.vmd"
FBX_FIXTURE = ROOT / "tests" / "data" / "synthetic_mixamo.fbx"
PRESET_KEYS = [
    "front_waist",
    "back_waist",
    "head_pat",
    "waist_hold",
    "hold_hands",
    "double_hand_hold",
    "cheek_cup",
    "dance_frame",
    "kabedon",
]


def run_rust(args: list[str], cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(RUST_EXE), *args],
        cwd=str(cwd or ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )


def parse_pe_subsystem_and_imports(exe_path: Path) -> tuple[int, list[str], list[str]]:
    raw = exe_path.read_bytes()
    if raw[:2] != b"MZ":
        raise AssertionError("Not a PE executable (missing MZ)")
    pe_off = struct.unpack_from("<I", raw, 0x3C)[0]
    if raw[pe_off : pe_off + 4] != b"PE\x00\x00":
        raise AssertionError("Invalid PE signature")
    num_sec = struct.unpack_from("<H", raw, pe_off + 6)[0]
    opt_size = struct.unpack_from("<H", raw, pe_off + 20)[0]
    opt_off = pe_off + 24
    magic = struct.unpack_from("<H", raw, opt_off)[0]
    if magic != 0x020B:
        raise AssertionError(f"Expected PE32+ (x64), got magic 0x{magic:04x}")
    subsystem = struct.unpack_from("<H", raw, opt_off + 68)[0]
    imp_rva, imp_size = struct.unpack_from("<II", raw, opt_off + 120)

    sec_off = opt_off + opt_size
    sections: list[tuple[int, int, int, int]] = []
    sec_names: list[str] = []
    for i in range(num_sec):
        off = sec_off + i * 40
        sname = raw[off : off + 8].split(b"\x00", 1)[0].decode("ascii", errors="replace")
        vsize, va, rsize, rptr = struct.unpack_from("<IIII", raw, off + 8)
        sections.append((va, max(vsize, rsize), rsize, rptr))
        if vsize > 0 and rsize > 0:
            sec_names.append(sname)

    def rva_to_off(rva: int) -> int | None:
        for va, span, _rsize, rptr in sections:
            if va <= rva < va + span:
                return rptr + (rva - va)
        return None

    dlls: list[str] = []
    if imp_rva and imp_size:
        cur = rva_to_off(imp_rva)
        if cur is not None:
            while cur + 20 <= len(raw):
                orig_first_thunk, _ts, _fwd, name_rva, first_thunk = struct.unpack_from(
                    "<IIIII", raw, cur
                )
                if orig_first_thunk == 0 and name_rva == 0 and first_thunk == 0:
                    break
                name_off = rva_to_off(name_rva)
                if name_off is not None:
                    end = raw.index(0, name_off)
                    dlls.append(raw[name_off:end].decode("ascii", errors="replace"))
                cur += 20
    return subsystem, dlls, sec_names


def write_solid_png(path: Path, width: int, height: int, rgba: tuple[int, int, int, int]) -> None:
    def chunk(tag: bytes, payload: bytes) -> bytes:
        body = tag + payload
        return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    row = b"\x00" + bytes(rgba) * width
    compressed = zlib.compress(row * height)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", compressed) + chunk(b"IEND", b"")
    path.write_bytes(png)


def make_minimal_skinned_glb(glb_path: Path, mat_name: str = "MI_TestBody") -> None:
    pos = struct.pack("<12f", -0.2, 0.0, -0.2, 0.2, 0.0, -0.2, 0.2, 1.0, 0.2, -0.2, 1.0, 0.2)
    nrm = struct.pack("<3f", 0.0, 0.0, 1.0) * 4
    tan = struct.pack("<4f", 1.0, 0.0, 0.0, 1.0) * 4
    uv0 = struct.pack("<8f", 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0)
    col = bytes([255, 255, 255, 255]) * 4
    j0 = bytes([0, 1, 0, 0]) * 4
    w0 = struct.pack("<4f", 0.75, 0.25, 0.0, 0.0) * 4
    idx = struct.pack("<6H", 0, 1, 2, 0, 2, 3)
    eye = [1.0 if i % 5 == 0 else 0.0 for i in range(16)]
    ibm = struct.pack("<32f", *(eye + eye))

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

    bvs = [{"buffer": 0, "byteOffset": offsets[i], "byteLength": len(ch)} for i, ch in enumerate(chunks)]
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


def copy_base_skeletons(dst_skel: Path) -> None:
    dst_skel.mkdir(parents=True, exist_ok=True)
    src_skel = ROOT / "skeletons"
    for fn in (
        "hosts.json",
        "characters.json",
        "rover_male_bone_map.json",
        "rover_male_bone_map.colliders.json",
        "rover_male_bone_map.props.json",
        "yangyang_bone_map.json",
        "yangyang_bone_map.colliders.json",
        "yangyang_bone_map.props.json",
    ):
        p = src_skel / fn
        if p.is_file():
            shutil.copy2(p, dst_skel / fn)


@unittest.skipUnless(RUST_EXE.is_file(), "release WavesAnimationImporter.exe must be built")
class V1ReleaseTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="wai_v1_test_"))

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_01_binary_size_pe_subsystem_and_zero_non_os_dlls(self) -> None:
        size = RUST_EXE.stat().st_size
        self.assertLess(size, 5 * 1024 * 1024, f"EXE too large: {size} bytes")

        subsystem, dlls, sec_names = parse_pe_subsystem_and_imports(RUST_EXE)
        self.assertEqual(subsystem, 2, f"Expected WINDOWS_GUI subsystem (2), got {subsystem}")
        self.assertIn(".rsrc", sec_names, f"Missing embedded PE .rsrc icon section in {sec_names}")
        lowered = [d.lower() for d in dlls]
        for forbidden in ("vcruntime", "msvcp", "ucrtbase", "python", "webview2loader"):
            self.assertFalse(
                any(forbidden in d for d in lowered),
                f"Forbidden non-OS DLL import matching '{forbidden}' in {dlls}",
            )
        self.assertIn("kernel32.dll", lowered)
        self.assertIn("winmm.dll", lowered)
        self.assertIn("comdlg32.dll", lowered)

    def test_02_info_and_gui_smoke(self) -> None:
        res_info = run_rust(["info"])
        self.assertEqual(res_info.returncode, 0, res_info.stderr)
        self.assertIn("WavesAnimationImporter 1.2.10", res_info.stdout)
        self.assertIn("UI=", res_info.stdout)

        res_smoke = run_rust(["gui-smoke", "--window"])
        self.assertEqual(res_smoke.returncode, 0, res_smoke.stderr)
        data = json.loads(res_smoke.stdout)
        self.assertTrue(data["ok"])
        self.assertGreater(data["ui_html_bytes"], 10_000)
        self.assertGreaterEqual(data["characters"], 2)
        self.assertGreaterEqual(data["hosts"], 2)

    def test_03_preview_json_single_and_stage(self) -> None:
        app_root = self.tmp / "app"
        copy_base_skeletons(app_root / "skeletons")
        data_dir = app_root / "userdata"

        r1 = run_rust([
            "preview-json",
            "--app-root", str(app_root),
            "--data-dir", str(data_dir),
            "--char", "rover_male",
            "--motion", "builtin:idle",
        ])
        self.assertEqual(r1.returncode, 0, r1.stderr)
        p1 = json.loads(r1.stdout)
        self.assertEqual(len(p1["actors"]), 1)
        actor = p1["actors"][0]
        raw_j = base64.b64decode(actor["joints_b64"])
        self.assertEqual(len(raw_j), actor["frames"] * actor["bone_count"] * 3 * 4)
        self.assertGreater(len(actor["lines"]), 10)

        req_stage = json.dumps({
            "stage": True,
            "char_id": "rover_male",
            "motion_token": "pose:front_waist",
            "hide_host": False,
            "partners": [
                {
                    "character": "yangyang",
                    "right": 0.0,
                    "forward": 48.0,
                    "up": 0.0,
                    "yaw": 180.0,
                    "motion_token": "builtin:idle",
                }
            ],
        })
        r2 = run_rust([
            "preview-json",
            "--app-root", str(app_root),
            "--data-dir", str(data_dir),
            "--json", req_stage,
        ])
        self.assertEqual(r2.returncode, 0, r2.stderr)
        p2 = json.loads(r2.stdout)
        self.assertEqual(len(p2["actors"]), 2)

    def test_04_vmd_and_fbx_import_and_all_9_interaction_presets(self) -> None:
        self.assertTrue(VMD_FIXTURE.is_file(), f"Missing {VMD_FIXTURE}")
        self.assertTrue(FBX_FIXTURE.is_file(), f"Missing {FBX_FIXTURE}")

        clip_vmd = self.tmp / "vmd_clip.json"
        r_vmd = run_rust([
            "import-motion",
            "--input", str(VMD_FIXTURE),
            "--skeleton", "rover_male",
            "--out", str(clip_vmd),
        ])
        self.assertEqual(r_vmd.returncode, 0, r_vmd.stderr)
        vmd_data = json.loads(clip_vmd.read_text(encoding="utf-8"))
        self.assertGreater(vmd_data["frame_count"], 1)

        clip_fbx = self.tmp / "fbx_clip.json"
        r_fbx = run_rust([
            "import-motion",
            "--input", str(FBX_FIXTURE),
            "--skeleton", "yangyang",
            "--in-place",
            "--out", str(clip_fbx),
        ])
        self.assertEqual(r_fbx.returncode, 0, r_fbx.stderr)
        fbx_data = json.loads(clip_fbx.read_text(encoding="utf-8"))
        self.assertGreater(fbx_data["frame_count"], 1)

        for key in PRESET_KEYS:
            out_pose = self.tmp / f"pose_{key}.json"
            rp = run_rust([
                "host-interaction",
                "--host", "rover_male",
                "--partner", "yangyang",
                "--partner-clip", str(clip_fbx),
                "--action", key,
                "--out", str(out_pose),
            ])
            self.assertEqual(rp.returncode, 0, f"preset {key} failed: {rp.stderr}")
            pdata = json.loads(out_pose.read_text(encoding="utf-8"))
            self.assertEqual(pdata["frame_count"], fbx_data["frame_count"])

    def test_05_import_glb_wwmi_mod_and_library_lifecycle(self) -> None:
        app_root = self.tmp / "app_lib"
        sdir = app_root / "skeletons"
        data_dir = app_root / "userdata"
        copy_base_skeletons(sdir)
        mods_dir = self.tmp / "WWMI_Mods"
        mods_dir.mkdir(parents=True)

        # Synthetic GLB + Material JSON + PNG
        mdir = self.tmp / "glb_src"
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
        write_solid_png(mdir / "T_Test_D.png", 16, 16, (200, 120, 90, 255))
        write_solid_png(mdir / "T_Test_N.png", 8, 8, (128, 128, 255, 255))

        rg = run_rust([
            "import-glb",
            "--glb", str(glb_path),
            "--id", "syn_glb",
            "--name", "合成測試",
            "--host", "yangyang",
            "--skeleton-dir", str(sdir),
        ])
        self.assertEqual(rg.returncode, 0, rg.stderr)
        gsum = json.loads(rg.stdout)
        self.assertEqual(gsum["character"]["id"], "syn_glb")

        # Synthetic WWMI mod ZIP
        wmod = self.tmp / "CustomModSrc"
        (wmod / "Meshes").mkdir(parents=True)
        (wmod / "Textures").mkdir()
        nv = 12
        (wmod / "Meshes" / "Position.buf").write_bytes(struct.pack("<3f", 0.0, 0.0, 1.0) * nv)
        (wmod / "Meshes" / "Vector.buf").write_bytes(bytes([127, 0, 0, 127, 0, 0, 127, 127]) * nv)
        (wmod / "Meshes" / "Texcoord.buf").write_bytes(b"\x00" * (8 * nv))
        (wmod / "Meshes" / "Color.buf").write_bytes(b"\xff\xff\xff\xff" * nv)
        (wmod / "Meshes" / "Blend.buf").write_bytes(bytes([0, 1, 0, 0, 200, 55, 0, 0]) * nv)
        (wmod / "Meshes" / "Index.buf").write_bytes(struct.pack("<12I", *range(nv)))
        (wmod / "mod.ini").write_text(
            "; WWMI synthetic mod\n"
            "[ResourcePos]\nfilename = Meshes/Position.buf\n"
            "[ResourceVec]\nfilename = Meshes/Vector.buf\n"
            "[ResourceUV]\nstride = 8\nfilename = Meshes/Texcoord.buf\n"
            "[ResourceCol]\nfilename = Meshes/Color.buf\n"
            "[ResourceBlend]\nstride = 8\nfilename = Meshes/Blend.buf\n"
            "[ResourceIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n"
            "[TextureOverrideComponent0]\nhash = deadbeef\n"
            "; [mesh:Component 0 Body]\ndrawindexed = 12, 0, 0\n",
            encoding="utf-8",
        )
        mod_zip = self.tmp / "CustomMod.zip"
        with zipfile.ZipFile(mod_zip, "w") as zf:
            for p in wmod.rglob("*"):
                if p.is_file():
                    zf.write(p, f"CustomMod/{p.relative_to(wmod).as_posix()}")

        rw = run_rust([
            "import-wwmi-mod",
            "--source", str(mod_zip),
            "--id", "syn_mod",
            "--name", "外裝測試",
            "--base", "yangyang",
            "--host", "yangyang",
            "--skeleton-dir", str(sdir),
        ])
        self.assertEqual(rw.returncode, 0, rw.stderr)

        # Native BC7Prep decoder check (Mode 9, 2x2 blocks = 8x8 DDS)
        bc7_in = self.tmp / "m9.bin"
        bc7_raw = self.tmp / "m9.raw"
        bc7_dds = self.tmp / "m9.dds"
        bc7_in.write_bytes(b"\x00" * 16 + bytes([0x99, 0x99]))
        rb = run_rust([
            "bc7prep-decode",
            "--in", str(bc7_in),
            "--modes", "0,0,0,0,0,0,0,0,0,4",
            "--oodle-flags", "0",
            "--out-raw", str(bc7_raw),
            "--out-dds", str(bc7_dds),
            "--width", "8",
            "--height", "8",
        ])
        self.assertEqual(rb.returncode, 0, rb.stderr)
        self.assertEqual(bc7_raw.stat().st_size, 64)
        self.assertTrue(bc7_dds.read_bytes().startswith(b"DDS "))

        def lib_cmd(op: str, args: dict) -> dict:
            r = run_rust([
                "library-cmd",
                "--app-root", str(app_root),
                "--data-dir", str(data_dir),
                "--op", op,
                "--args", json.dumps(args),
            ])
            self.assertEqual(r.returncode, 0, f"{op} failed: {r.stderr}")
            return json.loads(r.stdout)

        lib_cmd("set-settings", {"wwmi_mods_dir": str(mods_dir)})
        added = lib_cmd("import-motion", {
            "source": str(FBX_FIXTURE),
            "targets": ["rover_male", "syn_mod"],
            "in_place": True,
            "loop": True,
        })
        self.assertEqual(len(added), 2)
        rover_clip = next(c for c in added if c["character"] == "rover_male")
        mod_clip = next(c for c in added if c["character"] == "syn_mod")

        lib_cmd("set-slot", {"char_id": "rover_male", "slot": 1, "clip_id": rover_clip["id"]})
        lib_cmd("set-slot", {"char_id": "syn_mod", "slot": 1, "clip_id": mod_clip["id"]})
        lib_cmd("set-partners", {
            "char_id": "rover_male",
            "partners": [{"character": "syn_mod", "right": 0.0, "forward": 48.0, "up": 0.0, "yaw": 180.0}],
        })
        applied = lib_cmd("apply", {"char_id": "rover_male"})
        deployed = Path(applied["deployed"])
        ini_text = (deployed / "mod.ini").read_text(encoding="utf-8")
        self.assertIn("P1_Position.buf", ini_text)
        self.assertIn("[KeySlot1_NoNumpad]", ini_text)
        self.assertIn("[KeyCycleExpression]", ini_text)
        spawn_ini = (deployed / "SpawnConfig.ini").read_text(encoding="utf-8")
        self.assertIn("post $no_numpad", spawn_ini)
        self.assertIn("post $expr_preset", spawn_ini)
        self.assertIn("post $expr_blend", spawn_ini)
        self.assertTrue(any(deployed.rglob("BodyPoseOverride.hlsl")))

        # Cross-character universal motion reuse without needing original FBX path
        reused = lib_cmd("reuse-clip", {
            "clip_id": rover_clip["id"],
            "target_char_id": "yangyang",
            "in_place": True,
        })
        self.assertEqual(reused["character"], "yangyang")

        pair = lib_cmd("save-pair", {"name": "雙人測試", "char_id": "rover_male"})
        pzip = self.tmp / "pairs.zip"
        exp = lib_cmd("export-pairs-zip", {"path": str(pzip), "pair_ids": [pair["id"]]})
        self.assertEqual(exp["exported"], 1)
        lib_cmd("delete-pair", {"pair_id": pair["id"]})
        imp = lib_cmd("import-pairs-zip", {"path": str(pzip)})
        self.assertEqual(imp["imported_pairs"], 1)

        # A hostile shared pairs zip: markup in display fields and a UNC source path
        # must be neutralised on import (v1.1.2 UI-injection fix).
        with zipfile.ZipFile(pzip) as zsrc:
            manifest = json.loads(zsrc.read("manifest.json"))
            self.assertGreaterEqual(len(manifest["clips"]), 1)
            base_clip = manifest["clips"][0]
            base_clip_bytes = zsrc.read(f"clips/{base_clip['id']}.json")
        evil_clip = dict(base_clip)
        evil_clip.update({
            "id": "evil0001",
            "name": "<img src=x onerror=\"fetch('/api/open-release-page')\">Dance",
            "kind": "<b>VMD</b>",
            "imported": "<script>1</script>",
            "source": "\\\\evil-host\\share\\dance.vmd",
        })
        evil_pair = dict(manifest["pairs"][0])
        evil_pair.update({"id": "", "name": "<svg onload=alert(1)>Pair"})
        evil_zip = self.tmp / "evil_pairs.zip"
        with zipfile.ZipFile(evil_zip, "w", zipfile.ZIP_DEFLATED) as zdst:
            zdst.writestr("manifest.json", json.dumps({
                "format": manifest["format"],
                "clips": [evil_clip],
                "pairs": [evil_pair],
            }, ensure_ascii=False))
            zdst.writestr("clips/evil0001.json", base_clip_bytes)
        evil_imp = lib_cmd("import-pairs-zip", {"path": str(evil_zip)})
        self.assertEqual(evil_imp["imported_clips"], 1)
        self.assertEqual(evil_imp["imported_pairs"], 1)
        stored_text = "".join(
            p.read_text(encoding="utf-8") for p in data_dir.glob("*.json")
        )
        stored_clip = next(
            c for c in json.loads((data_dir / "library.json").read_text(encoding="utf-8"))["clips"]
            if c["id"] == "evil0001"
        )
        self.assertEqual(stored_clip["source"], "dance.vmd")
        self.assertTrue(stored_clip["name"].endswith("Dance"))
        for needle in ("<img", "<svg", "<script", "<b>", "evil-host"):
            self.assertNotIn(needle, stored_text, f"unsanitised {needle!r} persisted")

        rem = lib_cmd("remove-from-game", {"char_id": "rover_male"})
        self.assertEqual(rem["removed"], 1)

    @unittest.skipUnless(DIST_ZIP.is_file(), "release ZIP must be generated")
    def test_06_release_zip_is_clean_single_exe_package(self) -> None:
        with zipfile.ZipFile(DIST_ZIP, "r") as zf:
            names = set(zf.namelist())
            exe_entry = "WavesAnimationImporter/WavesAnimationImporter.exe"
            self.assertIn(exe_entry, names)
            self.assertIn("WavesAnimationImporter/使用說明.txt", names)
            self.assertIn("WavesAnimationImporter/AI排錯與架構指南.md", names)
            info = zf.getinfo(exe_entry)
            self.assertLess(info.file_size, 5 * 1024 * 1024)
            for n in names:
                low = n.lower()
                self.assertFalse(low.endswith(".dll"), f"Unexpected DLL in ZIP: {n}")
                self.assertFalse(low.endswith(".py") or low.endswith(".pyc"), f"Unexpected Python in ZIP: {n}")
                self.assertNotIn("_internal/", low, f"Unexpected PyInstaller _internal in ZIP: {n}")

    def test_07_standalone_packaged_exe_loads_and_seeds_userdata_skeletons(self) -> None:
        standalone = self.tmp / "standalone_app"
        standalone.mkdir()
        exe_copy = standalone / "WavesAnimationImporter.exe"
        shutil.copy2(RUST_EXE, exe_copy)

        # Build synthetic WWMI mod ZIP using only embedded yangyang base (no skeletons/ folder on disk)
        wmod = self.tmp / "StandaloneModSrc"
        (wmod / "Meshes").mkdir(parents=True)
        (wmod / "Textures").mkdir()
        nv = 12
        (wmod / "Meshes" / "Position.buf").write_bytes(struct.pack("<3f", 0.0, 0.0, 1.0) * nv)
        (wmod / "Meshes" / "Vector.buf").write_bytes(bytes([127, 0, 0, 127, 0, 0, 127, 127]) * nv)
        (wmod / "Meshes" / "Texcoord.buf").write_bytes(b"\x00" * (8 * nv))
        (wmod / "Meshes" / "Color.buf").write_bytes(b"\xff\xff\xff\xff" * nv)
        (wmod / "Meshes" / "Blend.buf").write_bytes(bytes([0, 1, 0, 0, 200, 55, 0, 0]) * nv)
        (wmod / "Meshes" / "Index.buf").write_bytes(struct.pack("<12I", *range(nv)))
        (wmod / "mod.ini").write_text(
            "; Standalone WWMI synthetic mod\n"
            "[ResourcePos]\nfilename = Meshes/Position.buf\n"
            "[ResourceVec]\nfilename = Meshes/Vector.buf\n"
            "[ResourceUV]\nstride = 8\nfilename = Meshes/Texcoord.buf\n"
            "[ResourceCol]\nfilename = Meshes/Color.buf\n"
            "[ResourceBlend]\nstride = 8\nfilename = Meshes/Blend.buf\n"
            "[ResourceIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n"
            "[TextureOverrideComponent0]\nhash = deadbeef\n"
            "; [mesh:Component 0 Body]\ndrawindexed = 12, 0, 0\n",
            encoding="utf-8",
        )
        mod_zip = self.tmp / "StandaloneMod.zip"
        with zipfile.ZipFile(mod_zip, "w") as zf:
            for p in wmod.rglob("*"):
                if p.is_file():
                    zf.write(p, f"StandaloneMod/{p.relative_to(wmod).as_posix()}")

        imp = subprocess.run(
            [
                str(exe_copy),
                "library-cmd",
                "--op",
                "import-wwmi-mod",
                "--args",
                json.dumps({
                    "source": str(mod_zip),
                    "base": "yangyang",
                    "char_id": "standalone_mod",
                    "name": "獨立測試外裝",
                    "host": "yangyang",
                }),
            ],
            cwd=str(standalone),
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        self.assertEqual(imp.returncode, 0, imp.stderr)
        self.assertTrue((standalone / "userdata" / "skeletons" / "characters.json").is_file())

        smoke = subprocess.run(
            [str(exe_copy), "gui-smoke"],
            cwd=str(standalone),
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        self.assertEqual(smoke.returncode, 0, smoke.stderr)
        data = json.loads(smoke.stdout)
        self.assertTrue(data["ok"])
        self.assertGreaterEqual(data["characters"], 3)

    def test_08_diagnostic_log_and_custom_aes_keys(self) -> None:
        standalone = self.tmp / "diag_app"
        standalone.mkdir()
        exe_copy = standalone / "WavesAnimationImporter.exe"
        shutil.copy2(RUST_EXE, exe_copy)

        def run_standalone(args: list[str]) -> subprocess.CompletedProcess[str]:
            return subprocess.run(
                [str(exe_copy), *args],
                cwd=str(standalone),
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                check=False,
            )

        ks0 = run_standalone(["library-cmd", "--op", "keys-status"])
        self.assertEqual(ks0.returncode, 0, ks0.stderr)
        base_dyn = json.loads(ks0.stdout)["dynamic_keys"]

        log_file = standalone / "userdata" / "logs" / "wai.log"
        self.assertTrue(log_file.is_file(), "userdata/logs/wai.log should be created automatically")
        self.assertIn("WAI v1.2.10 Session", log_file.read_text(encoding="utf-8", errors="replace"))

        custom_guid = "AABBCCDDEEFF00112233445566778899"
        custom_key = "0x11223344556677889900AABBCCDDEEFF11223344556677889900AABBCCDDEEFF"
        imp_keys = run_standalone([
            "library-cmd",
            "--op",
            "import-keys",
            "--args",
            json.dumps({"text": f"{custom_guid}={custom_key}\n"}),
        ])
        self.assertEqual(imp_keys.returncode, 0, imp_keys.stderr)
        imp_data = json.loads(imp_keys.stdout)
        self.assertEqual(imp_data["imported_entries"], 1)

        ks1 = run_standalone(["library-cmd", "--op", "keys-status"])
        self.assertEqual(ks1.returncode, 0, ks1.stderr)
        ks1_data = json.loads(ks1.stdout)
        self.assertTrue(ks1_data["user_keys_exists"])
        self.assertGreaterEqual(ks1_data["dynamic_keys"], base_dyn + 1)

        diag_out = standalone / "report.log"
        exp = run_standalone([
            "library-cmd",
            "--op",
            "export-diag",
            "--args",
            json.dumps({"path": str(diag_out)}),
        ])
        self.assertEqual(exp.returncode, 0, exp.stderr)
        self.assertTrue(diag_out.is_file())
        rep_text = diag_out.read_text(encoding="utf-8", errors="replace")
        self.assertIn("[1] WAI 診斷報告與系統環境摘要", rep_text)
        self.assertIn("[2] WWMI\\Mods 裡的其他 Mod", rep_text)
        self.assertIn("[3] 遊戲端 WWMI / 3DMigoto (d3d11_log.txt) 摘要", rep_text)
        self.assertIn("[4] WAI 執行與錯誤日誌 (userdata/logs/wai.log)", rep_text)
        user_prof = os.environ.get("USERPROFILE", "")
        if user_prof and len(user_prof) > 4:
            self.assertNotIn(user_prof.lower(), rep_text.lower())

    def test_09_v12_features_end_to_end(self) -> None:
        mods_dir = self.tmp / "mods_v12"
        data_dir = self.tmp / "data_v12"
        mods_dir.mkdir()
        data_dir.mkdir()

        def lib_cmd(op: str, args_obj: dict | None = None) -> dict:
            cmd = [
                "library-cmd",
                "--data-dir",
                str(data_dir),
                "--op",
                op,
                "--args",
                json.dumps(args_obj or {}),
            ]
            proc = run_rust(cmd)
            self.assertEqual(proc.returncode, 0, f"{op} failed: {proc.stderr}\n{proc.stdout}")
            return json.loads(proc.stdout)

        # 1. Create custom partner character (full 177-bone yangyang rig) and import multi-clip GLB motion
        v12_wmod = self.tmp / "V12PartnerMod"
        (v12_wmod / "Meshes").mkdir(parents=True)
        (v12_wmod / "Textures").mkdir()
        nv = 12
        (v12_wmod / "Meshes" / "Position.buf").write_bytes(struct.pack("<3f", 0.0, 0.0, 1.0) * nv)
        (v12_wmod / "Meshes" / "Vector.buf").write_bytes(bytes([127, 0, 0, 127, 0, 0, 127, 127]) * nv)
        (v12_wmod / "Meshes" / "Texcoord.buf").write_bytes(b"\x00" * (8 * nv))
        (v12_wmod / "Meshes" / "Color.buf").write_bytes(b"\xff\xff\xff\xff" * nv)
        (v12_wmod / "Meshes" / "Blend.buf").write_bytes(bytes([0, 1, 0, 0, 200, 55, 0, 0]) * nv)
        (v12_wmod / "Meshes" / "Index.buf").write_bytes(struct.pack("<12I", *range(nv)))
        (v12_wmod / "mod.ini").write_text(
            "; v1.2 synthetic WWMI partner mod\n"
            "[ResourcePos]\nfilename = Meshes/Position.buf\n"
            "[ResourceVec]\nfilename = Meshes/Vector.buf\n"
            "[ResourceUV]\nstride = 8\nfilename = Meshes/Texcoord.buf\n"
            "[ResourceCol]\nfilename = Meshes/Color.buf\n"
            "[ResourceBlend]\nstride = 8\nfilename = Meshes/Blend.buf\n"
            "[ResourceIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n"
            "[TextureOverrideComponent0]\nhash = deadbeef\n"
            "; [mesh:Component 0 Body]\ndrawindexed = 12, 0, 0\n",
            encoding="utf-8",
        )
        lib_cmd("import-wwmi-mod", {
            "source": str(v12_wmod),
            "base": "yangyang",
            "char_id": "v12_partner",
            "name": "v12夥伴",
            "host": "yangyang",
        })

        glb_path = self.tmp / "dual_dance.glb"
        times = struct.pack("<2f", 0.0, 0.5)
        rot_frames = struct.pack("<4f", 0.0, 0.0, 0.0, 1.0) + struct.pack("<4f", 0.0, 0.2588, 0.0, 0.9659)
        pos_frames = struct.pack("<3f", 0.0, 0.90, 0.0) * 2
        bin_blob = times + rot_frames + pos_frames
        while len(bin_blob) % 4 != 0:
            bin_blob += b"\x00"
        gltf_json = json.dumps({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [
                {"name": "Bip001Pelvis", "children": [1, 9, 12], "translation": [0.0, 0.90, 0.0]},
                {"name": "Bip001Spine", "children": [2, 3, 6], "translation": [0.0, 0.25, 0.0]},
                {"name": "Bip001Head", "translation": [0.0, 0.35, 0.0]},
                {"name": "Bip001LUpperArm", "children": [4], "translation": [0.18, 0.20, 0.0]},
                {"name": "Bip001LForearm", "children": [5], "translation": [0.25, 0.0, 0.0]},
                {"name": "Bip001LHand", "translation": [0.24, 0.0, 0.0]},
                {"name": "Bip001RUpperArm", "children": [7], "translation": [-0.18, 0.20, 0.0]},
                {"name": "Bip001RForearm", "children": [8], "translation": [-0.25, 0.0, 0.0]},
                {"name": "Bip001RHand", "translation": [-0.24, 0.0, 0.0]},
                {"name": "Bip001LThigh", "children": [10], "translation": [0.10, -0.05, 0.0]},
                {"name": "Bip001LCalf", "children": [11], "translation": [0.0, -0.40, 0.0]},
                {"name": "Bip001LFoot", "translation": [0.0, -0.40, 0.0]},
                {"name": "Bip001RThigh", "children": [13], "translation": [-0.10, -0.05, 0.0]},
                {"name": "Bip001RCalf", "children": [14], "translation": [0.0, -0.40, 0.0]},
                {"name": "Bip001RFoot", "translation": [0.0, -0.40, 0.0]},
            ],
            "buffers": [{"byteLength": len(bin_blob)}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 8},
                {"buffer": 0, "byteOffset": 8, "byteLength": 32},
                {"buffer": 0, "byteOffset": 40, "byteLength": 24},
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0.0], "max": [0.5]},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3"},
            ],
            "animations": [
                {
                    "name": "ClipOne",
                    "samplers": [
                        {"input": 0, "interpolation": "LINEAR", "output": 1},
                        {"input": 0, "interpolation": "LINEAR", "output": 2},
                    ],
                    "channels": [
                        {"sampler": 0, "target": {"node": 1, "path": "rotation"}},
                        {"sampler": 1, "target": {"node": 0, "path": "translation"}},
                    ],
                },
                {
                    "name": "ClipTwo",
                    "samplers": [{"input": 0, "interpolation": "LINEAR", "output": 1}],
                    "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}],
                },
            ],
        }).encode("utf-8")
        while len(gltf_json) % 4 != 0:
            gltf_json += b" "
        total_len = 12 + 8 + len(gltf_json) + 8 + len(bin_blob)
        glb_bytes = (
            struct.pack("<III", 0x46546C67, 2, total_len)
            + struct.pack("<II", len(gltf_json), 0x4E4F534A)
            + gltf_json
            + struct.pack("<II", len(bin_blob), 0x004E4942)
            + bin_blob
        )
        glb_path.write_bytes(glb_bytes)

        imp_glb = lib_cmd("import-motion", {
            "source": str(glb_path),
            "targets": ["rover_male", "v12_partner"],
            "in_place": True,
            "loop": True,
        })
        self.assertEqual(len(imp_glb), 4)
        lib_after = json.loads((data_dir / "library.json").read_text(encoding="utf-8"))
        glb_clips = [c for c in lib_after["clips"] if c.get("kind") == "GLTF" and c.get("character") == "rover_male"]
        p_clips = [c for c in lib_after["clips"] if c.get("kind") == "GLTF" and c.get("character") == "v12_partner"]
        self.assertEqual(len(glb_clips), 2)
        self.assertEqual(len(p_clips), 2)

        # 2. Set bone rotation offset, assign slots, configure v1.2 stage (host_vis=1, climax, liquid), bake and inspect outputs
        lib_cmd("set-slot", {"char_id": "rover_male", "slot": 1, "clip_id": glb_clips[0]["id"]})
        lib_cmd("set-slot", {"char_id": "v12_partner", "slot": 1, "clip_id": p_clips[0]["id"]})
        lib_cmd("set-bone-rot-offset", {"char_id": "rover_male", "bone": "Bip001Head", "rx": 12.5, "ry": -5.0, "rz": 0.0})
        lib_cmd("set-settings", {
            "wwmi_mods_dir": str(mods_dir),
            "character": "rover_male",
            "host_vis_mode": 1,
            "climax_auto_link": True,
            "liquid_enabled": True,
            "attach_mode": "auto",
            "partners": {
                "rover_male": [{
                    "character": "v12_partner",
                    "right": 0.0,
                    "forward": 48.0,
                    "up": 0.0,
                    "yaw": 180.0,
                    "mode": "spawn",
                    "alternate": False,
                }]
            },
        })
        baked = lib_cmd("apply", {"char_id": "rover_male"})
        deploy_dir = Path(baked["deployed"])
        mod_ini = (deploy_dir / "mod.ini").read_text(encoding="utf-8")
        spawn_cfg = (deploy_dir / "SpawnConfig.ini").read_text(encoding="utf-8")
        self.assertIn("$host_vis = 1", spawn_cfg)
        self.assertIn("$climax_auto_link = 1", spawn_cfg)
        self.assertIn("[CustomShaderLiquid]", mod_ini)
        self.assertTrue((deploy_dir / "Textures" / "_liquid_gloss.dds").is_file())

        # 3. Scan expressions + Register host from synthetic WWMI mod folder
        expr_scan = lib_cmd("scan-expressions", {"char_id": "yangyang"})
        self.assertEqual(len(expr_scan.get("shared_emotions", [])), 8)

        host_mod = self.tmp / "HostCustomMod"
        shutil.copytree(v12_wmod, host_mod)
        host_ini = (host_mod / "mod.ini").read_text(encoding="utf-8").replace("deadbeef", "deadcafe")
        (host_mod / "mod.ini").write_text(host_ini + "\n[TextureOverrideShapeKey]\nhash = cafe1234\n", encoding="utf-8")
        host_reg = lib_cmd("import-host-mod", {
            "source": str(host_mod),
            "host_id": "custom_host_test",
            "name": "測試自訂宿主",
        })
        self.assertEqual(host_reg["id"], "custom_host_test")
        hosts_file = data_dir / "skeletons" / "hosts.json"
        self.assertTrue(hosts_file.is_file())
        self.assertIn("custom_host_test", hosts_file.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()

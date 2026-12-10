"""
新增一個角色：比對 FModel 匯出的 .glb 與 WWMI 畫面傾印，產生骨頭對照表並登記到 skeletons/characters.json。

用法： py -3.13 tools/add_character.py <id> <顯示名稱> <model.glb> [FrameAnalysis 資料夾]
  - 傾印時該角色必須在畫面上、穿預設外觀。不給資料夾就用 WWMI 底下最新的一份。
  - 會自動在傾印裡找出這個模型的 vb0 hash（頂點數與位置都要吻合）。
"""
from __future__ import annotations
import json, re, subprocess, sys
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
from glb_skeleton import Glb  # noqa: E402


def find_vb0_hash(glb: Glb, dump: Path) -> str:
    prims = glb.json["meshes"][0]["primitives"]
    total = sum(glb.json["accessors"][p["attributes"]["POSITION"]]["count"] for p in prims)
    positions = np.concatenate([glb.accessor(p["attributes"]["POSITION"]).astype(np.float64) for p in prims])
    extent = np.sort(positions.max(axis=0) - positions.min(axis=0)) * 100.0
    seen = {}
    for f in dump.iterdir():
        m = re.match(r"^\d+-vb0=([0-9a-f]+).*\.buf$", f.name)
        if m and m.group(1) not in seen and f.stat().st_size == total * 12:
            seen[m.group(1)] = f
    matches = []
    for vb0, f in seen.items():
        v = np.frombuffer(f.read_bytes(), dtype=np.float32).reshape(-1, 3).astype(np.float64)
        if np.allclose(np.sort(v.max(axis=0) - v.min(axis=0)), extent, atol=0.5):
            matches.append(vb0)
    if len(matches) != 1:
        raise SystemExit(f"在 {dump.name} 找到 {len(matches)} 個吻合的模型（頂點數 {total}）。"
                         "請確認傾印時這個角色在畫面上、穿的是預設外觀。")
    return matches[0]


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if len(sys.argv) < 4:
        print(__doc__)
        return 2
    character_id, name, glb_path = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    if len(sys.argv) > 4:
        dump = Path(sys.argv[4])
    else:
        settings = json.loads((ROOT / "config" / "launcher_settings.json").read_text(encoding="utf-8"))
        dumps = sorted(Path(settings["wwmi_mods_dir"]).parent.glob("FrameAnalysis-*"))
        if not dumps:
            raise SystemExit("找不到 FrameAnalysis 資料夾")
        dump = dumps[-1]
    vb0 = find_vb0_hash(Glb(glb_path), dump)
    print(f"{name}：vb0 = {vb0}（{dump.name}）")
    bone_map = f"{character_id}_bone_map.json"
    code = subprocess.call([sys.executable, str(ROOT / "tools" / "map_bones_from_dump.py"), str(glb_path), str(dump), vb0,
                            str(ROOT / "skeletons" / bone_map)])
    if code:
        return code
    code = subprocess.call([sys.executable, str(ROOT / "tools" / "make_colliders.py"), str(glb_path), str(ROOT / "skeletons" / bone_map)])
    if code:
        return code
    data = json.loads((ROOT / "skeletons" / bone_map).read_text(encoding="utf-8"))
    problems = [f"區段 {s['section']} {s['material']}：{'沒有對到繪製' if not s['draws'] else '骨頭連續性檢查偏大'}"
                for s in data["sections"]
                if not s["draws"] or (s["joint_continuity_check"] and s["joint_continuity_check"]["p90_gap_cm"] > 0.5)]
    registry_file = ROOT / "skeletons" / "characters.json"
    registry = json.loads(registry_file.read_text(encoding="utf-8"))
    entry = {"id": character_id, "name": name, "bone_map": bone_map,
             "mod_name": "WuWaBodyAnim" if character_id == "rover_male" else f"WuWaBodyAnim_{character_id}"}
    registry["characters"] = [c for c in registry["characters"] if c["id"] != character_id] + [entry]
    registry_file.write_text(json.dumps(registry, ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"已登記 {name}（{len(data['bones'])} 根骨頭，{len(data['sections'])} 個區段）")
    for problem in problems:
        print("  注意：" + problem)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

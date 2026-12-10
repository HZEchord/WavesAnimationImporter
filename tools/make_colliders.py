"""
從模型量出身體的膠囊碰撞體，給頭髮衣襬的擺動模擬用。

用法： py -3.13 tools/make_colliders.py <model.glb> <skeletons/xxx_bone_map.json>
輸出： 同資料夾的 xxx_bone_map.colliders.json
  每個碰撞體：{bone, a, b, radius}，a、b 是膠囊軸兩端在該骨頭座標裡的位置（公分）。
做法：取主要綁在該骨頭（含它的扭轉骨）上的頂點，主成分方向當膠囊軸，垂直距離的 85 百分位當半徑。
頭髮的網格不算（不然頭的碰撞體會把頭髮也包進去）。
"""
from __future__ import annotations
import json, sys
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
sys.path.insert(0, str(ROOT / "launcher"))
from glb_skeleton import Glb  # noqa: E402
import body_anim  # noqa: E402

# 碰撞體所在骨頭 → 一併計入的輔助骨（扭轉骨等）
GROUPS = {"Bip001Head": [], "Bip001Neck": [], "Bip001Spine2": [], "Bip001Spine1": [], "Bip001Spine": [], "Bip001Pelvis": []}
for s in "LR":
    GROUPS[f"Bip001{s}Clavicle"] = [f"Bip001_Shoulder_{s}_M", f"Bip001_Shoulder_{s}_F", f"Bip001_Shoulder_{s}_B"]
    GROUPS[f"Bip001{s}UpperArm"] = [f"Bip001{s}UpArmTwist", f"Bip001{s}UpArmTwist1", f"Bip001{s}UpArmTwist2"]
    GROUPS[f"Bip001{s}Forearm"] = [f"Bip001{s}ForeTwist", f"Bip001{s}ForeTwist1", f"Bip001{s}ForeTwist2", f"Bip001_{s}_Elbow_F", f"Bip001_{s}_Elbow_B"]
    GROUPS[f"Bip001{s}Hand"] = [f"Bip001{s}Finger{i}{j}" for i in range(5) for j in ("", "1", "2", "3")]
    GROUPS[f"Bip001{s}Thigh"] = [f"Bip001{s}ThighTwist", f"Bip001{s}ThighTwist1", f"Bip001{s}ThighTwist2",
                                 f"Bip001_Leg_{s}_M", f"Bip001_Leg_{s}_F", f"Bip001_Leg_{s}_B"]
    GROUPS[f"Bip001{s}Calf"] = [f"Bip001_{s}_Calf", f"Bip001_{s}_CalfTwist", f"Bip001_{s}_Knee_F", f"Bip001_{s}_Knee_B"]
SKIP_MATERIALS = ("hair", "bangs", "eye", "star")


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    glb, map_path = Glb(Path(sys.argv[1])), Path(sys.argv[2])
    skeleton = body_anim.Skeleton.load(map_path)
    owner = {}
    for bone, helpers in GROUPS.items():
        for name in [bone] + helpers:
            if name in skeleton.index:
                owner[skeleton.index[name]] = bone
    points = {bone: [] for bone in GROUPS}
    for prim in glb.json["meshes"][0]["primitives"]:
        material = glb.json["materials"][prim["material"]]["name"].lower()
        if any(word in material for word in SKIP_MATERIALS):
            continue
        pos = glb.accessor(prim["attributes"]["POSITION"]).astype(np.float64)[:, [0, 2, 1]] * 100.0
        joints = glb.accessor(prim["attributes"]["JOINTS_0"]).astype(np.int64)
        weights = glb.accessor(prim["attributes"]["WEIGHTS_0"]).astype(np.float64)
        # 把同一組骨頭的權重加總，超過一半才算這組的頂點
        for bone in GROUPS:
            members = [i for i, b in owner.items() if b == bone]
            share = (weights * np.isin(joints, members)).sum(axis=1)
            points[bone].append(pos[share > 0.5])
    colliders = []
    for bone, chunks in points.items():
        cloud = np.concatenate(chunks) if chunks else np.zeros((0, 3))
        if bone not in skeleton.index or len(cloud) < 30:
            continue
        inverse = skeleton.inv_bind[skeleton.index[bone]]
        if bone == "Bip001Head":
            # 後腦被頭髮網格蓋住（頭髮不計入），只有臉的前半。用臉寬當直徑、臉的最前緣往後退一個半徑當球心。
            x_low, x_high = np.percentile(cloud[:, 0], [2, 98])
            z_low, z_high = np.percentile(cloud[:, 2], [2, 98])
            radius = float(max(x_high - x_low, z_high - z_low) / 2)
            middle = np.array([(x_low + x_high) / 2, np.percentile(cloud[:, 1], 98) - radius, (z_low + z_high) / 2])
            a = inverse[:3, :3] @ middle + inverse[:3, 3]
            colliders.append({"bone": bone, "a": [round(float(v), 3) for v in a], "b": [round(float(v), 3) for v in a],
                              "radius": round(radius, 3)})
            print(f"{bone:18s} 頂點 {len(cloud):5d}  半徑 {radius:5.1f} cm  球")
            continue
        center = cloud.mean(axis=0)
        _, _, vt = np.linalg.svd(cloud - center, full_matrices=False)
        axis = vt[0]
        along = (cloud - center) @ axis
        radial = np.linalg.norm((cloud - center) - np.outer(along, axis), axis=1)
        radius = float(np.percentile(radial, 85))
        low, high = np.percentile(along, [3, 97])
        half = max((high - low) / 2 - radius, 0.0)
        middle = center + axis * (low + high) / 2
        a = inverse[:3, :3] @ (middle - axis * half) + inverse[:3, 3]
        b = inverse[:3, :3] @ (middle + axis * half) + inverse[:3, 3]
        colliders.append({"bone": bone, "a": [round(float(v), 3) for v in a], "b": [round(float(v), 3) for v in b],
                          "radius": round(radius, 3)})
        print(f"{bone:18s} 頂點 {len(cloud):5d}  半徑 {radius:5.1f} cm  軸長 {2 * half:5.1f} cm")
    out = map_path.with_name(map_path.stem + ".colliders.json")
    out.write_text(json.dumps({"colliders": colliders}, ensure_ascii=False, indent=1), encoding="utf-8")
    print("已寫出", out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

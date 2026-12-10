"""
產生全身測試動畫（深蹲 + 雙手側舉 + 轉腰 + 點頭），用來驗證全身播放管線。
用法： py -3.13 tools/make_test_body_clip.py animations/body_test.json
"""
from __future__ import annotations
import json, sys
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
from body_anim import Skeleton, axis_angle, matrix_to_quat, FORMAT_NAME  # noqa: E402

X, Y, Z = np.eye(3)


def build(skeleton: Skeleton, fps: float = 30.0, duration: float = 4.0) -> dict:
    frames = int(round(duration * fps))
    idx = skeleton.index
    bind_rot = skeleton.bind[:, :3, :3]
    local_bind_rot = skeleton.local_bind[:, :3, :3]

    def pose(deltas: dict, root_offset=np.zeros(3)) -> np.ndarray:
        """deltas: {骨名: 元件空間旋轉矩陣}，以關節為軸疊加在綁定姿勢上。回傳元件空間矩陣。"""
        local = skeleton.local_bind.copy()
        for name, d in deltas.items():
            i = idx[name]
            local[i, :3, :3] = local_bind_rot[i] @ bind_rot[i].T @ d @ bind_rot[i]
        local[idx["Bip001"], :3, 3] += bind_rot[skeleton.parents[idx["Bip001"]]].T @ root_offset
        return local, skeleton.fk(local[None])[0]

    def signed(name: str, axis, probe: str, direction) -> float:
        """回傳讓 probe 骨往 direction 移動的旋轉正負號。"""
        _, world = pose({name: axis_angle(axis, 10)})
        return 1.0 if np.dot(world[idx[probe], :3, 3] - skeleton.bind[idx[probe], :3, 3], direction) > 0 else -1.0

    forward = skeleton.bind[idx["Bip001LToe0"], :3, 3] - skeleton.bind[idx["Bip001LFoot"], :3, 3]
    forward = np.array([0, np.sign(forward[1]), 0.0])
    s_thigh = {s: signed(f"Bip001{s}Thigh", X, f"Bip001{s}Calf", forward) for s in "LR"}
    s_arm = {s: signed(f"Bip001{s}UpperArm", Y, f"Bip001{s}Hand", Z) for s in "LR"}
    s_elbow = {s: signed(f"Bip001{s}Forearm", Y, f"Bip001{s}Hand", Z) for s in "LR"}
    s_head = signed("Bip001Head", X, "Bip001Head", -Z) if False else 1.0

    tracks = {}
    rot_frames, root_frames = {}, []
    foot0 = skeleton.bind[idx["Bip001LFoot"], :3, 3]
    for f in range(frames):
        u = f / frames
        wave = 0.5 - 0.5 * np.cos(2 * np.pi * u)          # 0 → 1 → 0
        swing = np.sin(2 * np.pi * u)                      # -1..1
        knee = 55.0 * wave
        deltas = {"Bip001Spine1": axis_angle(Z, 25 * swing), "Bip001Head": axis_angle(X, s_head * 15 * np.sin(4 * np.pi * u))}
        for s in "LR":
            deltas[f"Bip001{s}Thigh"] = axis_angle(X, s_thigh[s] * knee)
            deltas[f"Bip001{s}Calf"] = axis_angle(X, -s_thigh[s] * 2 * knee)
            deltas[f"Bip001{s}Foot"] = axis_angle(X, s_thigh[s] * knee)
            deltas[f"Bip001{s}UpperArm"] = axis_angle(Y, s_arm[s] * 110 * wave)
            deltas[f"Bip001{s}Forearm"] = axis_angle(Y, s_elbow[s] * 30 * wave)
        _, world = pose(deltas)
        offset = foot0 - world[idx["Bip001LFoot"], :3, 3]   # 把腳固定在原地
        local, _ = pose(deltas, offset)
        for name in deltas:
            rot_frames.setdefault(name, []).append(matrix_to_quat(local[idx[name], :3, :3]).round(7).tolist())
        root_frames.append(local[idx["Bip001"], :3, 3].round(5).tolist())
    for name, values in rot_frames.items():
        tracks[name] = {"rotation": values}
    tracks["Bip001"] = {"translation": root_frames}
    return {"format": FORMAT_NAME, "version": 1, "name": "body_test", "fps": fps, "loop": True, "frame_count": frames, "tracks": tracks}


if __name__ == "__main__":
    skeleton = Skeleton.load(ROOT / "skeletons" / "rover_male_bone_map.json")
    out = Path(sys.argv[1])
    out.write_text(json.dumps(build(skeleton), separators=(",", ":")), encoding="utf-8")
    print("wrote", out)

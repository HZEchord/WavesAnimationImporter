"""
連續動畫烘焙：把一段以關鍵幀描述的手臂動作取樣成多幀 PoseOverride 緩衝區。

緩衝區佈局（與 ArmRaiseOverride.hlsl 的 LoadEntry 對應）：
  frame 0 的全部 entry、frame 1 的全部 entry、...，每幀 entry 數與順序完全相同。
著色器依 (time - $anim_start) * $anim_fps 取相鄰兩幀內插。

Clip JSON 格式：
{
  "name": "greet",
  "fps": 30,
  "loop": true,
  "keys": [
    {"time": 0.0, "shoulder_pitch_deg": 0, ...},
    {"time": 0.6, "shoulder_pitch_deg": 115, ...}
  ]
}
未寫出的角度欄位沿用前一個關鍵幀的值（第一個關鍵幀預設 0）。
loop 為 true 時，最後一個關鍵幀的時間即循環長度，其姿勢應與第一個相同。
"""

from __future__ import annotations

import json
import math
from pathlib import Path
from typing import Dict, List, Sequence, Tuple

from pose_math_ue4 import ArmPoseParams, PoseOverrideRecord, build_character_arm_records

ANGLE_FIELDS = (
    "clavicle_lift_deg",
    "shoulder_pitch_deg",
    "shoulder_roll_deg",
    "upper_arm_twist_deg",
    "elbow_bend_deg",
    "wrist_pitch_deg",
)

MAX_FRAMES = 18000  # 30 fps 下 10 分鐘


def load_clip(path: Path) -> dict:
    clip = json.loads(Path(path).read_text(encoding="utf-8"))
    fps = float(clip.get("fps", 30))
    if not 1 <= fps <= 120:
        raise ValueError("fps 必須在 1 到 120 之間")
    keys = clip.get("keys")
    if not isinstance(keys, list) or len(keys) < 2:
        raise ValueError("至少需要兩個關鍵幀")
    resolved: List[Dict[str, float]] = []
    current = {name: 0.0 for name in ANGLE_FIELDS}
    previous_time = -1.0
    for raw in keys:
        time = float(raw["time"])
        if not math.isfinite(time) or time <= previous_time:
            raise ValueError("關鍵幀時間必須遞增")
        for name in ANGLE_FIELDS:
            if name in raw:
                value = float(raw[name])
                if not math.isfinite(value):
                    raise ValueError(f"{name} 不是有限數值")
                current[name] = value
        resolved.append({"time": time, **current})
        previous_time = time
    if resolved[0]["time"] != 0.0:
        raise ValueError("第一個關鍵幀的時間必須是 0")
    return {
        "name": str(clip.get("name", Path(path).stem)),
        "fps": fps,
        "loop": bool(clip.get("loop", True)),
        "keys": resolved,
    }


def _ease(u: float) -> float:
    """smoothstep：關鍵幀處速度為零，動作不會突然起停。"""
    return u * u * (3.0 - 2.0 * u)


def sample_pose(clip: dict, time: float) -> ArmPoseParams:
    keys = clip["keys"]
    if time <= keys[0]["time"]:
        a = b = keys[0]
        u = 0.0
    elif time >= keys[-1]["time"]:
        a = b = keys[-1]
        u = 0.0
    else:
        index = next(i for i in range(1, len(keys)) if keys[i]["time"] >= time)
        a, b = keys[index - 1], keys[index]
        u = _ease((time - a["time"]) / (b["time"] - a["time"]))
    values = {name: a[name] + (b[name] - a[name]) * u for name in ANGLE_FIELDS}
    return ArmPoseParams(enabled=True, blend_weight=1.0, **values)


def frame_times(clip: dict) -> List[float]:
    duration = clip["keys"][-1]["time"]
    fps = clip["fps"]
    count = int(round(duration * fps))
    if clip["loop"]:
        # 循環：最後一幀之後接回第 0 幀，所以不重複取樣終點
        count = max(count, 2)
        times = [i / fps for i in range(count)]
    else:
        count = max(count + 1, 2)
        times = [min(i / fps, duration) for i in range(count)]
    if len(times) > MAX_FRAMES:
        raise ValueError(f"動畫過長：{len(times)} 幀，上限 {MAX_FRAMES}")
    return times


def component_configs(char_cfg: dict) -> List[Tuple[int, dict]]:
    """回傳 [(component_id, 子設定)]，邏輯與啟動器 apply_buffer 相同。"""
    result: List[Tuple[int, dict]] = []
    raw = char_cfg.get("component_bone_map", {})
    if isinstance(raw, dict):
        for key, value in raw.items():
            if key in ("comment", "default") or not isinstance(value, dict) or "bones" not in value:
                continue
            sub = dict(char_cfg)
            sub["bones"] = value["bones"]
            sub["follower_bones"] = value.get("follower_bones", {})
            for name in ("matrix_mode", "bind_pivots_ue4_m"):
                if name in value:
                    sub[name] = value[name]
            result.append((int(value.get("component_id", len(result))), sub))
    return result


def bake_records(char_cfg: dict, clip: dict) -> Tuple[List[List[PoseOverrideRecord]], int]:
    """回傳 (逐幀的 record 列表, 每幀 entry 數)。"""
    frames: List[List[PoseOverrideRecord]] = []
    per_frame = -1
    for time in frame_times(clip):
        records = build_character_arm_records(char_cfg, sample_pose(clip, time))
        if per_frame < 0:
            per_frame = len(records)
        elif len(records) != per_frame:
            raise ValueError("各幀 entry 數不一致")
        frames.append(records)
    if per_frame <= 0:
        raise ValueError("此角色設定沒有可覆寫的骨骼")
    return frames, per_frame


def pack_frames(frames: Sequence[Sequence[PoseOverrideRecord]]) -> bytes:
    return b"".join(record.pack() for frame in frames for record in frame)


def write_atomic(path: Path, payload: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_bytes(payload)
    temporary.replace(path)


def bake_to_mod(char_cfg: dict, clip: dict, mod_dir: Path) -> dict:
    """
    把動畫寫進模組資料夾的 Buffers 與 LiveParams.ini。
    mod.ini 的角色區段由啟動器維護，這裡不改它，只檢查每幀 entry 數是否一致。
    """
    buffers = Path(mod_dir) / "Buffers"
    frames, per_frame = bake_records(char_cfg, clip)
    write_atomic(buffers / "PoseOverride.buf", pack_frames(frames))
    summary = {
        "clip": clip["name"],
        "frames": len(frames),
        "fps": clip["fps"],
        "loop": clip["loop"],
        "duration": len(frames) / clip["fps"],
        "entries_per_frame": per_frame,
        "components": {},
    }
    for component_id, sub_cfg in component_configs(char_cfg):
        sub_frames, sub_count = bake_records(sub_cfg, clip)
        payload = pack_frames(sub_frames)
        write_atomic(buffers / f"PoseOverride_Comp{component_id}.buf", payload)
        summary["components"][component_id] = {"entries_per_frame": sub_count, "bytes": len(payload)}

    live = (
        "; Auto-generated by bake_arm_animation.py - animation clip parameters\n"
        "namespace = WuWaLoungeArmRaise\n\n"
        "[Constants]\n"
        "post $arm_raise_enabled = 1\n"
        "post $blend_weight = 1.000000\n"
        f"post $override_count = {per_frame}\n"
        f"post $anim_frames = {len(frames)}\n"
        f"post $anim_fps = {clip['fps']:.6f}\n"
        f"post $anim_loop = {1 if clip['loop'] else 0}\n"
        "post $anim_start = 0\n"
    )
    (Path(mod_dir) / "LiveParams.ini").write_text(live, encoding="utf-8", newline="\n")
    return summary

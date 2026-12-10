"""
VMD（MMD 動作）→ 鳴潮全身動畫 clip。不需要 Blender。

用法： py -3.13 tools/retarget_vmd.py <in.vmd> <out.json> [--in-place] [--no-loop] [--bake] [--deploy]
"""
from __future__ import annotations
import argparse, json, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import body_anim, retarget, vmd_motion  # noqa: E402


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser()
    parser.add_argument("vmd", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--skeleton", type=Path, default=ROOT / "skeletons" / "rover_male_bone_map.json")
    parser.add_argument("--in-place", action="store_true", help="去掉水平位移，角色留在原地")
    parser.add_argument("--no-loop", action="store_true")
    parser.add_argument("--bake", action="store_true")
    parser.add_argument("--deploy", action="store_true")
    args = parser.parse_args()

    skeleton = body_anim.Skeleton.load(args.skeleton)
    motion = vmd_motion.VmdMotion.load(args.vmd)
    source = motion.sample()
    clip, info = retarget.retarget(source, skeleton, name=args.vmd.stem, loop=not args.no_loop, in_place=args.in_place)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(clip, separators=(",", ":")), encoding="utf-8")
    print(f"{clip['name']}: {clip['frame_count']} 幀 @ {clip['fps']:g} fps（{clip['frame_count'] / clip['fps']:.1f} 秒），"
          f"有動作的骨頭 {len(motion.tracks)} 根，身高比例 {info['height_scale']:.3f}")
    for side, frames in motion.ik_used.items():
        print(f"  {side}腿 IK：{frames} 幀")
    if motion.ignored:
        top = sorted(motion.ignored.items(), key=lambda kv: -kv[1])[:12]
        print("  未使用的骨名：" + "、".join(f"{n}({c})" for n, c in top))
    print(f"已寫出 {args.output}")
    if args.bake or args.deploy:
        command = [sys.executable, str(ROOT / "tools" / "bake_body_animation.py"), str(args.output), "--skeleton", str(args.skeleton)]
        return subprocess.call(command + (["--deploy"] if args.deploy else []))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

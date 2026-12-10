"""
FBX 動作 → 鳴潮全身動畫 clip。

用法： py -3.13 tools/retarget_fbx.py <in.fbx> <out.json> [--in-place] [--no-loop] [--bake] [--deploy]
需要 Blender（預設 C:\\Tools\\blender-4.2.23-windows-x64\\blender.exe，可用 --blender 指定）。
"""
from __future__ import annotations
import argparse, json, subprocess, sys, tempfile
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import body_anim, retarget  # noqa: E402

DEFAULT_BLENDER = Path(r"C:\Tools\blender-4.2.23-windows-x64\blender.exe")


def extract(fbx: Path, blender: Path, out: Path) -> dict:
    result = subprocess.run([str(blender), "--background", "--factory-startup", "--python",
                             str(ROOT / "tools" / "blender_extract_motion.py"), "--", str(fbx), str(out)],
                            capture_output=True, text=True, encoding="utf-8", errors="replace")
    if result.returncode != 0 or not out.is_file():
        raise RuntimeError("Blender 擷取失敗：\n" + (result.stdout[-1500:] + result.stderr[-1500:]))
    with np.load(out, allow_pickle=False) as data:
        return {k: data[k] for k in data.files}


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser()
    parser.add_argument("fbx", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--skeleton", type=Path, default=ROOT / "skeletons" / "rover_male_bone_map.json")
    parser.add_argument("--blender", type=Path, default=DEFAULT_BLENDER)
    parser.add_argument("--in-place", action="store_true", help="去掉水平位移，角色留在原地")
    parser.add_argument("--no-loop", action="store_true")
    parser.add_argument("--no-align", action="store_true", help="不做肢段方向校正")
    parser.add_argument("--bake", action="store_true", help="順便烘焙成模組")
    parser.add_argument("--deploy", action="store_true", help="烘焙並部署到 WWMI Mods")
    args = parser.parse_args()

    skeleton = body_anim.Skeleton.load(args.skeleton)
    with tempfile.TemporaryDirectory() as tmp:
        source = extract(args.fbx.resolve(), args.blender, Path(tmp) / "motion.npz")
    clip, info = retarget.retarget(source, skeleton, name=args.fbx.stem, loop=not args.no_loop,
                                   in_place=args.in_place, align_directions=not args.no_align)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(clip, separators=(",", ":")), encoding="utf-8")
    print(f"{clip['name']}: {clip['frame_count']} 幀 @ {clip['fps']:g} fps，對應 {len(info['mapped'])} 根骨頭，"
          f"身高比例 {info['height_scale']:.3f}")
    print(f"已寫出 {args.output}")
    if args.bake or args.deploy:
        command = [sys.executable, str(ROOT / "tools" / "bake_body_animation.py"), str(args.output), "--skeleton", str(args.skeleton)]
        return subprocess.call(command + (["--deploy"] if args.deploy else []))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

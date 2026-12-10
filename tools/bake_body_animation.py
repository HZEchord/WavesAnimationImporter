"""
把全身動畫 clip 烘焙成 WuWaBodyAnim 模組。

用法： py -3.13 tools/bake_body_animation.py <clip.json> [--skeleton skeletons/rover_male_bone_map.json] [--deploy]
不會對遊戲送出任何按鍵；部署後請自己在遊戲內按 F10 重新載入。
"""
from __future__ import annotations
import argparse, json, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import body_anim  # noqa: E402


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser()
    parser.add_argument("clip", type=Path)
    parser.add_argument("--skeleton", type=Path, default=ROOT / "skeletons" / "rover_male_bone_map.json")
    parser.add_argument("--cb-hash", default="f02baf77")
    parser.add_argument("--deploy", action="store_true")
    parser.add_argument("--no-spring", action="store_true", help="不加頭髮衣襬的離線擺動")
    args = parser.parse_args()

    skeleton = body_anim.Skeleton.load(args.skeleton)
    clip = body_anim.load_clip(args.clip, skeleton)
    if clip["unknown_bones"]:
        print("警告：以下骨名不在骨架中，已忽略：", ", ".join(clip["unknown_bones"][:20]))
    mod_dir = ROOT / "mod" / body_anim.MOD_NAME
    summary = body_anim.bake_to_mod(skeleton, clip, mod_dir, args.cb_hash, spring=not args.no_spring)
    print(f"{summary['clip']}: {summary['frames']} 幀 @ {summary['fps']:g} fps，{summary['duration']:.2f} 秒，loop={summary['loop']}")
    for s in summary["sections"]:
        print(f"  區段 {s['section']} {s['material']:34s} {s['entries']:3d} 筆（跟隨 {s['follow']:2d}） {s['bytes'] / 1024:8.1f} KB")
    for prop in summary["props"]:
        print(f"  掛件 {prop['name']}（跟隨 {prop['anchor']}） {prop['bytes'] / 1024:.1f} KB")
    if args.deploy:
        settings = json.loads((ROOT / "config" / "launcher_settings.json").read_text(encoding="utf-8"))
        for note in body_anim.deploy(mod_dir, Path(settings["wwmi_mods_dir"])):
            print(note)
        print("請在遊戲內按 F10 重新載入模組。")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

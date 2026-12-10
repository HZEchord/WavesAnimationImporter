"""
把一段手臂動畫烘焙成多幀緩衝區，並可部署到 WWMI Mods。

用法：
  py -3.13 tools/bake_arm_animation.py animations/greet.json
  py -3.13 tools/bake_arm_animation.py animations/greet.json --deploy
  py -3.13 tools/bake_arm_animation.py animations/wave_loop.json --character rover_male_live --deploy

部署只複製模組檔案，不會對遊戲送出任何按鍵；回遊戲後請自己按 F10 重載。
"""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))

from pose_anim import bake_to_mod, component_configs, load_clip  # noqa: E402

MOD_NAME = "WuWaLoungeArmRaise"


def check_mod_ini(mod_dir: Path, char_cfg: dict, summary: dict) -> list[str]:
    """mod.ini 的角色區段由啟動器產生；確認它和這次烘焙的 entry 數相符。"""
    problems: list[str] = []
    text = (mod_dir / "mod.ini").read_text(encoding="utf-8")
    if "$anim_frames" not in text or "y1 = (time - $anim_start) * $anim_fps" not in text:
        problems.append("mod.ini 缺少動畫參數，請確認使用的是支援動畫的版本")
    vb0 = str(char_cfg.get("vb0_hash", "")).strip()
    if not vb0 or vb0 == "00000000":
        problems.append("此角色尚未校準（vb0_hash 為空）")
    elif f"hash = {vb0}" not in text:
        problems.append(f"mod.ini 目前鎖定的不是這個角色（找不到 hash = {vb0}），請先用啟動器部署一次該角色")
    for component_id, info in summary["components"].items():
        section = f"[TextureOverride_TargetCharacter_Comp{component_id}]"
        if section not in text:
            problems.append(f"mod.ini 缺少 {section}")
            continue
        body = text.split(section, 1)[1].split("\n[", 1)[0]
        if f"$override_count = {info['entries_per_frame']}" not in body:
            problems.append(f"{section} 的 $override_count 與烘焙結果 {info['entries_per_frame']} 不符")
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("clip", type=Path)
    parser.add_argument("--character", default=None)
    parser.add_argument("--deploy", action="store_true", help="複製到設定檔中的 WWMI Mods 目錄")
    args = parser.parse_args()

    settings = json.loads((ROOT / "config" / "launcher_settings.json").read_text(encoding="utf-8"))
    characters = json.loads((ROOT / "config" / "characters.json").read_text(encoding="utf-8"))["characters"]
    character_id = args.character or settings.get("selected_character")
    if character_id not in characters:
        print(f"找不到角色設定：{character_id}", file=sys.stderr)
        return 2
    char_cfg = characters[character_id]
    if not component_configs(char_cfg):
        print("此角色沒有 component_bone_map，尚不支援動畫烘焙", file=sys.stderr)
        return 2

    clip = load_clip(args.clip)
    mod_dir = ROOT / "mod" / MOD_NAME
    summary = bake_to_mod(char_cfg, clip, mod_dir)
    print(json.dumps(summary, ensure_ascii=False, indent=2))

    problems = check_mod_ini(mod_dir, char_cfg, summary)
    for problem in problems:
        print("問題：" + problem, file=sys.stderr)
    if problems:
        return 3

    if args.deploy:
        mods_root = Path(str(settings.get("wwmi_mods_dir", "")))
        if not mods_root.is_dir():
            print(f"WWMI Mods 目錄不存在：{mods_root}", file=sys.stderr)
            return 4
        target = mods_root / MOD_NAME
        # 逐檔覆蓋，不先刪除整個資料夾
        shutil.copytree(mod_dir, target, dirs_exist_ok=True)
        print(f"已部署至 {target}；回遊戲按 F10 重載，F6 從頭播放，F7 開關。")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

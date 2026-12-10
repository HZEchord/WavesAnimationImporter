"""
從 FModel 匯出的 .glb（與同資料夾的 .png / MI_*.json）離線新增未持有角色到 WuWaAnimationImporter。

用法：
  py -3.13 tools/add_fmodel_character.py <char_id> <顯示名稱> <model.glb> [--host yangyang|rover_male]
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "launcher"))
import fmodel_char  # noqa: E402


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description="從 FModel .glb 新增未持有角色")
    ap.add_argument("char_id", help="角色英文代號（小寫英文/數字/底線，如 shouanren）")
    ap.add_argument("display_name", help="顯示名稱（如 守岸人）")
    ap.add_argument("glb_path", type=Path, help="FModel 匯出的 R2T1...Md10011.glb 路徑")
    ap.add_argument("--host", default="yangyang", help="要替換的場上已擁有宿主（預設 yangyang，亦可選 rover_male）")
    args = ap.parse_args()

    info = fmodel_char.import_fmodel_glb(
        glb_path=args.glb_path,
        char_id=args.char_id,
        display_name=args.display_name,
        skeleton_dir=ROOT / "skeletons",
        host_id=args.host,
    )
    print(
        f"完成：{info['character']['name']} ({info['character']['id']}) → 宿主 {args.host} | "
        f"骨頭 {info['bones']} | 區段 {info['primitives']} | 頂點 {info['vertices']} | "
        f"貼圖 {info['textures']} | 碰撞體 {info['colliders']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

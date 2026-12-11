"""
把動畫匯入器打包成免安裝資料夾與 ZIP。

用法： py -3.13 tools/build_package.py
輸出： dist/WavesAnimationImporter/（含 exe）與 dist/WavesAnimationImporter-<版本>.zip
不含遊戲檔案、模型匯出與任何動作檔。
"""
from __future__ import annotations
import json, os, re, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAME = "WavesAnimationImporter"
HOSTS = ("rover_male", "yangyang")          # 只附宿主的骨架資料；由 FModel 匯入的角色不隨套件散布
RESOURCES = [
    "mod/WuWaBodyAnim/Shaders/BodyPoseOverride.hlsl",
    "mod/WuWaBodyAnim/Shaders/FaceMorphOverride.hlsl",
    "tools/blender_extract_motion.py",
]
README = """鳴潮動畫匯入器（WavesAnimationImporter） {version}

把 FBX / VMD 動作套到鳴潮的角色上，只在自己的畫面上看得到。

需要
  1. XXMI Launcher 與 WWMI（沒有的話，首次設定會從官方下載 XXMI；WWMI 要在 XXMI 視窗裡按安裝）
  2. 匯入 FBX 時需要 Blender 4.2 以上；只匯入 VMD 不需要（沒有的話第一次匯入 FBX 時會詢問是否下載）
  3. 未擁有的官方角色可直接從本機《鳴潮》遊戲封包一鍵直讀載入（免安裝 FModel）；亦可匯入外部 WWMI 外觀 Mod

使用
  1. 解壓整個資料夾，開啟 {name}.exe
  2. 第一次開啟會跳出「首次設定」，照步驟做完（路徑也可以到「設定」手動填）
  3. 在「雙人舞台・生成角色」選主控姿勢（含 9 組內建雙人互動 IK 姿勢）、面前生成角色與動作檔（可綁定 .mp3/.wav 音樂同步播歌）
  4. 可先按「3D 雙人舞台預覽」免進遊戲檢查兩人站位、雙手接觸點與模型輪廓，確認無誤後按「套用舞台到遊戲」
  5. 回到遊戲按 F10 重新載入模組（支援 VMD 唱歌口型、臉部表情、自動自然眨眼與眼神視線對應）

遊戲內按鍵
  Alt+數字鍵盤 0（或 Ctrl+Alt+0） 呼出／收起遊戲置頂懸浮控制面板
  Ctrl+Alt+Insert 第一人稱零遮擋（隱藏場上主控本體與武器，保留面前生成角色）
  F7 開關動畫　F5 從頭播放
  Alt+數字鍵盤 1～9 播放槽位（正在播的再按一次停止）　Alt+PgDn/PgUp 下一個/上一個槽位
  Alt+↑/↓ 調速　Alt+→/← 輪流顯示替換或生成的角色
  Alt+Insert 顯示/隱藏生成角色　Ctrl+Alt+方向鍵 移動　Ctrl+Alt+PgUp/PgDn 旋轉　Alt+Delete 清除微調

說明
  - 本工具只產生 WWMI 模組檔案並複製到 Mods 資料夾，不讀寫遊戲行程、不修改遊戲檔案、不送按鍵。
  - 只改畫面：碰撞、鏡頭、其他玩家看到的樣子都不變。
  - 動畫庫與設定存在本資料夾的 userdata 裡，備份或搬家時整個資料夾帶走即可。
  - 本套件不含遊戲模型、貼圖與動作檔。
  - 使用第三方模組有違反遊戲服務條款的風險，請自行評估。
"""


def main() -> int:
    source = (ROOT / "launcher" / "body_launcher.py").read_text(encoding="utf-8")
    version = re.search(r'^VERSION = "([^"]+)"', source, re.M).group(1)
    manifest = json.loads((ROOT / "module.json").read_text(encoding="utf-8"))
    if manifest["version"] != version:
        raise SystemExit(f"module.json 的版本（{manifest['version']}）與啟動器（{version}）不一致")
    dist, work = ROOT / "dist", ROOT / "build"
    app_dir = dist / NAME
    preserved_ud = work / "_preserved_userdata"
    if preserved_ud.exists():
        shutil.rmtree(preserved_ud, ignore_errors=True)
    dist_motions = app_dir / "motions"
    if dist_motions.exists() or dist_motions.is_symlink():
        if dist_motions.is_symlink() or (hasattr(dist_motions, "is_junction") and dist_motions.is_junction()):
            os.rmdir(dist_motions)
        elif dist_motions.is_dir() and (ROOT / "motions").is_dir():
            for src in dist_motions.rglob("*"):
                if src.is_file():
                    rel = src.relative_to(dist_motions)
                    dst = ROOT / "motions" / rel
                    if not dst.exists():
                        dst.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copy2(src, dst)
    if (app_dir / "userdata").is_dir():
        work.mkdir(parents=True, exist_ok=True)
        shutil.move(str(app_dir / "userdata"), str(preserved_ud))
    shutil.rmtree(app_dir, ignore_errors=True)
    command = [sys.executable, "-m", "PyInstaller", "--noconfirm", "--clean", "--windowed", "--onedir", "--name", NAME,
               "--distpath", str(dist), "--workpath", str(work), "--specpath", str(work),
               "--paths", str(ROOT / "launcher"),
               "--exclude-module", "tkinter", "--exclude-module", "matplotlib",
               "--exclude-module", "scipy", "--exclude-module", "pandas", "--exclude-module", "IPython"]
    resources = RESOURCES + ["skeletons/characters.json", "skeletons/hosts.json", "skeletons/wuwa_keys.json"]
    resources += [f"skeletons/{p.name}" for h in HOSTS for p in sorted((ROOT / "skeletons").glob(f"{h}_bone_map*.json"))]
    for item in resources:
        command += ["--add-data", f"{ROOT / item};{Path(item).parent.as_posix()}"]
    command.append(str(ROOT / "launcher" / "body_launcher.py"))
    subprocess.run(command, check=True)
    # 打包散發版只保留內建宿主的 characters.json 項目，不包含開發機本機已載入的自訂角色紀錄
    bundled_chars_path = dist / NAME / "_internal" / "skeletons" / "characters.json"
    if bundled_chars_path.is_file():
        all_chars = json.loads(bundled_chars_path.read_text(encoding="utf-8")).get("characters", [])
        clean_chars = {"characters": [c for c in all_chars if c.get("id") in HOSTS]}
        bundled_chars_path.write_text(json.dumps(clean_chars, ensure_ascii=False, indent=1), encoding="utf-8")
    (dist / NAME / "使用說明.txt").write_text(README.format(version=version, name=NAME), encoding="utf-8-sig")
    archive = shutil.make_archive(str(dist / f"{NAME}-{version}"), "zip", root_dir=dist, base_dir=NAME)
    if preserved_ud.is_dir():
        shutil.move(str(preserved_ud), str(app_dir / "userdata"))
    if sys.platform == "win32" and (ROOT / "motions").is_dir() and not (app_dir / "motions").exists():
        subprocess.run(["cmd", "/c", "mklink", "/J", str(app_dir / "motions"), str(ROOT / "motions")],
                       check=False, capture_output=True)
    size = Path(archive).stat().st_size / 1048576
    print(f"已打包：{archive}（{size:.1f} MB）")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

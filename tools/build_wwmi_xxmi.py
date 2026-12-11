"""自訂編譯支援免 F10 即時熱更新緩衝區（EAILIVE2）的開源 XXMI d3d11.dll（移植自 EAI 專案 build_xxmi.py + patch_live_buffers.py）。

用途：
  當系統已安裝 Visual Studio 2022 C++ Build Tools (MSBuild) 時，可對開源 SpectrumQT/XXMI-Libs-Package (v1.4.5+)
  套用 EAILIVE2 檔案熱更新擴充並編譯出 d3d11.dll，使 launcher/live_bridge.py 可在免按 F10 的情況下直推更新緩衝區。
  （註：部署自訂 d3d11.dll 至 XXMI Launcher 時，需在 XXMI Launcher 的 WWMI 設定勾選 Unsafe Mode 以允許自編譯 DLL。）

用法：
  py -3.13 tools/build_wwmi_xxmi.py --source <XXMI-Libs-Package.tar.gz 或原始碼目錄> --build-dir E:\xxmi_build
"""
from __future__ import annotations

import argparse
import re
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EAI_PATCH = ROOT.parent / "EndfieldAnimationImporter" / "third_party" / "efmi" / "patch_live_buffers.py"


def find_msbuild(configured: str = "") -> str:
    if configured and Path(configured).is_file():
        return configured
    found = shutil.which("msbuild")
    if found:
        return found
    vswhere = Path(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe")
    if vswhere.is_file():
        res = subprocess.run(
            [str(vswhere), "-latest", "-products", "*", "-requires", "Microsoft.Component.MSBuild", "-find", r"MSBuild\**\Bin\MSBuild.exe"],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
        )
        lines = [line.strip() for line in res.stdout.splitlines() if line.strip() and Path(line.strip()).is_file()]
        if lines:
            return lines[0]
    raise RuntimeError("找不到 MSBuild.exe。請先安裝 Visual Studio 2022 Build Tools（勾選 C++ 桌面開發與 Windows SDK）。")


def apply_live_buffer_patch(source_root: Path, patch_script: Path) -> None:
    if not patch_script.is_file():
        raise FileNotFoundError(f"找不到 patch_live_buffers.py：{patch_script}")
    subprocess.run([sys.executable, str(patch_script), str(source_root)], check=True)


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description="編譯支援 EAILIVE2 免 F10 熱更新的 XXMI d3d11.dll")
    ap.add_argument("--source", required=True, type=Path, help="XXMI-Libs-Package .tar.gz 檔案或解壓後的原始碼資料夾")
    ap.add_argument("--build-dir", required=True, type=Path, help="暫存建置目錄（建議放在 E:\\xxmi_build）")
    ap.add_argument("--patch-script", type=Path, default=EAI_PATCH, help="patch_live_buffers.py 路徑")
    ap.add_argument("--msbuild", default="", help="MSBuild.exe 路徑（留空則自動透過 vswhere 尋找）")
    args = ap.parse_args()

    msbuild = find_msbuild(args.msbuild)
    build = args.build_dir.resolve()
    if build.exists():
        shutil.rmtree(build)
    build.mkdir(parents=True, exist_ok=True)

    if args.source.is_dir():
        source = build / "src"
        shutil.copytree(args.source, source)
    else:
        with tarfile.open(args.source) as archive:
            archive.extractall(build, filter="data")
        subdirs = [p for p in build.iterdir() if p.is_dir()]
        source = subdirs[0]

    print("套用 EAILIVE2 即時緩衝區熱更新補丁…")
    apply_live_buffer_patch(source, args.patch_script)

    (source / "version.generated.h").write_text(
        '#define VERSION_MAJOR 1\n#define VERSION_MINOR 4\n'
        '#define VERSION_REVISION 5\n#define VERSION_BUILD 0\n'
        '#define VER_COMPANYNAME_STR "WuWaAnimationImporter (XXMI LiveBuffer)"\n'
        '#define VER_COMMENTS_STR "https://github.com/SpectrumQT/XXMI-Libs-Package"\n',
        encoding="ascii",
    )
    project = source / "DirectX11" / "DirectX11.vcxproj"
    text = project.read_text(encoding="utf-8-sig")
    text = re.sub(r"^ *<Exec Command=\".*generate-version\.ps1.*?/>\n", "", text, flags=re.M)
    text = text.replace("<MultiProcessorCompilation>true</MultiProcessorCompilation>",
                        "<DebugInformationFormat>OldStyle</DebugInformationFormat>")
    project.write_text(text, encoding="utf-8")

    print(f"使用 MSBuild 編譯 DirectX11 (x64 Zip Release)：{msbuild}")
    subprocess.run(
        [msbuild, "StereovisionHacks.sln", "/t:DirectX11", "/p:Configuration=Zip Release", "/p:Platform=x64",
         "/m:1", "/nr:false", "/v:minimal"],
        check=True, cwd=source,
    )
    out_dll = source / "x64" / "Zip Release" / "d3d11.dll"
    print(f"編譯完成：{out_dll} ({out_dll.stat().st_size / 1048576:.2f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

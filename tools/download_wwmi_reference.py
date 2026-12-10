"""
Download the latest official SpectrumQT/WWMI-Package release archive
into D:\\git\\WuWaLoungePoseLauncher\\third_party\\wwmi_package_ref\\WWMI-Package.zip
so we can inspect WWMI's exact d3dx.ini, KeyBindings, and SkeletonMerger HLSL shaders.
"""

from __future__ import annotations

import json
import urllib.request
from pathlib import Path

API_URL = "https://api.github.com/repos/SpectrumQT/WWMI-Package/releases/latest"
DEST_DIR = Path(r"D:\git\WuWaLoungePoseLauncher\third_party\wwmi_package_ref")


def main() -> None:
    DEST_DIR.mkdir(parents=True, exist_ok=True)
    req = urllib.request.Request(
        API_URL,
        headers={"User-Agent": "WuWaLoungePoseLauncher-Setup/1.0"},
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        release = json.loads(resp.read().decode("utf-8"))

    tag = release.get("tag_name", "unknown")
    assets = release.get("assets", [])
    dl_url = ""
    out_name = "WWMI-Package.zip"
    for asset in assets:
        name = str(asset.get("name", ""))
        if name.lower().endswith(".zip"):
            dl_url = str(asset["browser_download_url"])
            out_name = name
            break
    if not dl_url:
        dl_url = str(release.get("zipball_url", ""))
        out_name = f"WWMI-Package-{tag}.zip"

    print(f"Downloading {out_name} ({tag}) from {dl_url} ...")
    dl_req = urllib.request.Request(
        dl_url,
        headers={"User-Agent": "WuWaLoungePoseLauncher-Setup/1.0"},
    )
    with urllib.request.urlopen(dl_req, timeout=120) as dl_resp:
        data = dl_resp.read()

    out_path = DEST_DIR / "WWMI-Package.zip"
    out_path.write_bytes(data)
    print(f"Saved {len(data)} bytes to {out_path}")


if __name__ == "__main__":
    main()

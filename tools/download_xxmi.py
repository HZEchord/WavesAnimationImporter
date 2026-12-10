"""
Download the latest official XXMI-Launcher-Portable release from
https://github.com/SpectrumQT/XXMI-Launcher/releases/latest
into D:\\git\\XXMI-Launcher\\XXMI-Launcher-Portable.zip
"""

from __future__ import annotations

import json
import urllib.request
from pathlib import Path

API_URL = "https://api.github.com/repos/SpectrumQT/XXMI-Launcher/releases/latest"
DEST_DIR = Path(r"D:\git\XXMI-Launcher")
DEST_ZIP = DEST_DIR / "XXMI-Launcher-Portable.zip"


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
    portable_asset = None
    for asset in assets:
        name = str(asset.get("name", ""))
        if "portable" in name.lower() and name.lower().endswith(".zip"):
            portable_asset = asset
            break

    if not portable_asset:
        raise RuntimeError(f"Could not find Portable .zip in release {tag}: {[a.get('name') for a in assets]}")

    dl_url = str(portable_asset["browser_download_url"])
    if not dl_url.startswith("https://github.com/SpectrumQT/XXMI-Launcher/"):
        raise RuntimeError(f"Unexpected download URL: {dl_url}")

    size_mb = int(portable_asset.get("size", 0)) / (1024 * 1024)
    print(f"Downloading {portable_asset['name']} ({tag}, {size_mb:.1f} MB) from {dl_url} ...")

    dl_req = urllib.request.Request(
        dl_url,
        headers={"User-Agent": "WuWaLoungePoseLauncher-Setup/1.0"},
    )
    with urllib.request.urlopen(dl_req, timeout=180) as dl_resp:
        data = dl_resp.read()

    DEST_ZIP.write_bytes(data)
    print(f"Saved {len(data)} bytes to {DEST_ZIP}")


if __name__ == "__main__":
    main()

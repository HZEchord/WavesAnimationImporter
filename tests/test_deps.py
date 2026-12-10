"""外部程式的下載與偵測：不連網，只測挑選、核對與解壓的邏輯。"""
import hashlib
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "launcher"))
import deps


class DepsTest(unittest.TestCase):
    def test_picks_portable_zip_and_digest(self):
        release = {"tag_name": "v9", "assets": [
            {"name": "XXMI-Launcher-Installer-Online-v9.msi", "browser_download_url": deps.XXMI_DOWNLOAD_PREFIX + "v9/a.msi"},
            {"name": "XXMI-Launcher-Portable-v9.zip", "size": 5, "digest": "sha256:abc",
             "browser_download_url": deps.XXMI_DOWNLOAD_PREFIX + "v9/XXMI-Launcher-Portable-v9.zip"}]}
        asset = deps.pick_xxmi_asset(release)
        self.assertEqual((asset["tag"], asset["sha256"], asset["size"]), ("v9", "abc", 5))

    def test_rejects_download_from_elsewhere(self):
        release = {"assets": [{"name": "XXMI-Launcher-Portable.zip", "browser_download_url": "https://example.com/x.zip"}]}
        with self.assertRaises(deps.DownloadError):
            deps.pick_xxmi_asset(release)
        with self.assertRaises(deps.DownloadError):
            deps.fetch_text("https://example.com/")
        with self.assertRaises(deps.DownloadError):
            deps.download("https://example.com/x.zip", Path(tempfile.mkdtemp()) / "x.zip")

    def test_picks_newest_blender(self):
        html = "blender-4.2.9-windows-x64.zip blender-4.2.23-windows-x64.zip blender-4.2.23-linux-x64.tar.xz"
        self.assertEqual(deps.pick_blender(html), "blender-4.2.23-windows-x64.zip")
        with self.assertRaises(deps.DownloadError):
            deps.pick_blender("nothing here")

    def test_safe_extract_blocks_escape(self):
        tmp = Path(tempfile.mkdtemp())
        good, bad = tmp / "good.zip", tmp / "bad.zip"
        with zipfile.ZipFile(good, "w") as z:
            z.writestr("Resources/Bin/XXMI Launcher.exe", b"x")
        with zipfile.ZipFile(bad, "w") as z:
            z.writestr("../escaped.txt", b"x")
        deps.safe_extract(good, tmp / "out")
        self.assertTrue(deps.is_xxmi_root(tmp / "out"))
        with self.assertRaises(deps.DownloadError):
            deps.safe_extract(bad, tmp / "out2")
        self.assertFalse((tmp / "escaped.txt").exists())

    def test_install_refuses_foreign_folder_and_keeps_existing(self):
        tmp = Path(tempfile.mkdtemp())
        (tmp / "other").mkdir()
        (tmp / "other" / "file.txt").write_text("x")
        with self.assertRaises(deps.DownloadError):
            deps.install_xxmi(tmp / "other", asset={"name": "a.zip", "url": "", "size": 0, "sha256": ""})
        exe = tmp / "have" / "Resources" / "Bin" / "XXMI Launcher.exe"
        exe.parent.mkdir(parents=True)
        exe.write_bytes(b"x")
        self.assertEqual(deps.install_xxmi(tmp / "have"), tmp / "have")      # 已經有就不下載

    def test_steam_library_parsing_and_game_lookup(self):
        self.assertEqual(deps.steam_libraries('"path"\t\t"D:\\\\SteamLibrary"'), [Path("D:\\SteamLibrary")])
        tmp = Path(tempfile.mkdtemp()) / "Wuthering Waves Game"
        (tmp / deps.GAME_EXE).parent.mkdir(parents=True)
        (tmp / deps.GAME_EXE).write_bytes(b"x")
        self.assertEqual(deps.find_game([tmp]), tmp)


if __name__ == "__main__":
    unittest.main()

"""首次設定精靈：把「載入模組的 XXMI Launcher」和「匯入 FBX 用的 Blender」準備好。

能自動的都自動（下載、解壓、填路徑）；必須由使用者親手做的只有：在 XXMI 視窗裡按一次安裝 WWMI。
"""
from __future__ import annotations

from pathlib import Path
from typing import Callable, Optional

from PySide6.QtCore import QThread, QUrl, Qt, Signal
from PySide6.QtGui import QDesktopServices
from PySide6.QtWidgets import (QDialog, QDialogButtonBox, QFileDialog, QGridLayout, QLabel, QMessageBox, QProgressBar,
                               QPushButton, QVBoxLayout)

import deps
import library
import wwmi_loader

OK, TODO, OPTIONAL = "✔", "●", "○"


def tools_dir() -> Path:
    return library.APP_ROOT / "tools"


class DownloadThread(QThread):
    message = Signal(str)
    fraction = Signal(float)
    succeeded = Signal(object)
    failed = Signal(str)

    def __init__(self, job: Callable, parent=None):
        super().__init__(parent)
        self.job, self.stop = job, False

    def run(self) -> None:
        try:
            self.succeeded.emit(self.job(self.message.emit, self.fraction.emit, lambda: self.stop))
        except Exception as error:
            self.failed.emit(str(error))


class DownloadDialog(QDialog):
    """跑一個下載工作並顯示進度；結束後 .result 是工作的回傳值，失敗或取消則是 None（.error 有原因）。"""

    def __init__(self, title: str, job: Callable, parent=None):
        super().__init__(parent)
        self.setWindowTitle(title)
        self.result, self.error = None, ""
        self.label = QLabel("準備中…")
        self.label.setWordWrap(True)
        self.bar = QProgressBar()
        self.bar.setRange(0, 1000)
        buttons = QDialogButtonBox(QDialogButtonBox.Cancel)
        buttons.rejected.connect(self.cancel)
        layout = QVBoxLayout(self)
        for widget in (self.label, self.bar, buttons):
            layout.addWidget(widget)
        self.resize(460, 130)
        self.thread = DownloadThread(job, self)
        self.thread.message.connect(self.label.setText)
        self.thread.fraction.connect(lambda f: self.bar.setValue(int(f * 1000)))
        self.thread.succeeded.connect(self.on_done)
        self.thread.failed.connect(self.on_failed)
        self.thread.start()

    def on_done(self, value) -> None:
        self.result = value
        self.accept()

    def on_failed(self, text: str) -> None:
        self.error = text
        self.reject()

    def cancel(self) -> None:
        self.thread.stop = True
        self.label.setText("正在取消…")

    def closeEvent(self, event) -> None:
        self.thread.stop = True
        self.thread.wait(5000)
        super().closeEvent(event)


def run_download(title: str, job: Callable, parent=None):
    dialog = DownloadDialog(title, job, parent)
    dialog.exec()
    dialog.thread.wait()
    if dialog.result is None and dialog.error and dialog.error != "已取消下載":
        QMessageBox.warning(parent, title, dialog.error)
    return dialog.result


def download_blender(lib: library.Library, parent=None) -> Optional[Path]:
    """問過使用者後下載 Blender 可攜版，成功時寫進設定並回傳 blender.exe。"""
    target = tools_dir()
    if deps.free_space_mb(target) < 1500:
        QMessageBox.warning(parent, "下載 Blender", f"{target} 所在的磁碟剩餘空間不到 1.5 GB，請先清出空間。")
        return None
    answer = QMessageBox.question(
        parent, "下載 Blender",
        "匯入 FBX 需要 Blender 來讀檔（只匯入 VMD 不需要）。\n\n"
        f"要從 Blender 官方網站下載 4.2 LTS 可攜版嗎？約 350 MB，解壓後約 1 GB，會放在：\n{target}\n\n"
        "不會安裝到系統，刪掉那個資料夾就等於移除。")
    if answer != QMessageBox.Yes:
        return None
    exe = run_download("下載 Blender", lambda p, f, c: deps.install_blender(target, p, f, c), parent)
    if exe:
        lib.settings["blender_path"] = str(exe)
        lib.save()
    return exe


class SetupDialog(QDialog):
    def __init__(self, lib: library.Library, parent=None):
        super().__init__(parent)
        self.lib = lib
        self.setWindowTitle("首次設定")
        intro = QLabel("本工具只產生模組檔案；把模組載入遊戲的是 XXMI Launcher 和它的 WWMI 套件。"
                       "下面由上往下做完，之後就不用再開這個視窗。")
        intro.setWordWrap(True)
        self.marks = [QLabel() for _ in range(4)]
        self.texts = [QLabel() for _ in range(4)]
        for text in self.texts:
            text.setWordWrap(True)
            text.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.xxmi_download = QPushButton("自動下載")
        self.xxmi_download.clicked.connect(self.download_xxmi)
        self.xxmi_pick = QPushButton("我已經有了…")
        self.xxmi_pick.clicked.connect(self.pick_xxmi)
        self.wwmi_open = QPushButton("開啟 XXMI")
        self.wwmi_open.clicked.connect(self.open_xxmi)
        self.wwmi_check = QPushButton("重新檢查")
        self.wwmi_check.clicked.connect(self.refresh)
        self.blender_download = QPushButton("現在下載")
        self.blender_download.clicked.connect(self.get_blender)
        grid = QGridLayout()
        grid.setColumnStretch(1, 1)
        rows = ((self.xxmi_download, self.xxmi_pick), (self.wwmi_open, self.wwmi_check), (), (self.blender_download,))
        for row, buttons in enumerate(rows):
            grid.addWidget(self.marks[row], row, 0, Qt.AlignTop)
            grid.addWidget(self.texts[row], row, 1)
            for column, button in enumerate(buttons):
                grid.addWidget(button, row, 2 + column, Qt.AlignTop)
        note = QLabel("XXMI 第一次啟動時 Windows 會詢問是否允許管理員權限，防毒軟體也可能跳出警告，這兩個要由你自己決定。"
                      "未擁有的官方角色可直接從本機《鳴潮》遊戲封包一鍵直讀載入，無須另外安裝 FModel。")
        note.setWordWrap(True)
        note.setStyleSheet("color: gray")
        page = QPushButton("XXMI 官方發布頁")
        page.setFlat(True)
        page.clicked.connect(lambda: QDesktopServices.openUrl(QUrl(deps.XXMI_PAGE)))
        buttons = QDialogButtonBox(QDialogButtonBox.Close)
        buttons.button(QDialogButtonBox.Close).setText("關閉")
        buttons.addButton(page, QDialogButtonBox.HelpRole)
        buttons.rejected.connect(self.accept)
        layout = QVBoxLayout(self)
        layout.addWidget(intro)
        layout.addLayout(grid)
        layout.addWidget(note)
        layout.addWidget(buttons)
        self.resize(720, 380)
        self.refresh()

    # ---- 狀態 --------------------------------------------------------------------------------------
    def status(self) -> dict:
        return wwmi_loader.inspect_wwmi_status(self.lib.settings["wwmi_mods_dir"], self.lib.settings.get("xxmi_root", ""))

    def refresh(self) -> None:
        st = self.status()
        has_xxmi, ready = bool(st["launcher_exe"]), bool(st["ready"])
        if ready and st["mods_dir"] and not self.lib.settings["wwmi_mods_dir"]:
            self.lib.settings["wwmi_mods_dir"] = st["mods_dir"]
            self.lib.save()
        game = st["game_folder"] or deps.find_game()
        blender = library.find_blender(self.lib.settings["blender_path"])
        rows = (
            (has_xxmi, TODO, f"<b>1. XXMI Launcher</b><br>已找到：{st['xxmi_root']}" if has_xxmi else
             f"<b>1. XXMI Launcher</b><br>還沒有。按「自動下載」會從官方發布頁抓可攜版（約 60 MB）放到 {tools_dir()}，不會安裝到系統。"),
            (ready, TODO, f"<b>2. WWMI 套件</b><br>已安裝（WWMI {st['wwmi_version'] or '?'}）。模組會放到 {st['mods_dir']}" if ready else
             "<b>2. WWMI 套件</b><br>還沒安裝。按「開啟 XXMI」，在它的視窗選 <b>WWMI</b>（鳴潮的圖示）並按安裝，"
             "裝完回來按「重新檢查」。這一步要由你在 XXMI 裡操作。"),
            (bool(game), OPTIONAL, f"<b>3. 遊戲位置</b><br>{game}" if game else
             "<b>3. 遊戲位置</b><br>沒有自動找到。XXMI 第一次啟動遊戲時會請你選遊戲資料夾，在那裡設定即可。"),
            (bool(blender), OPTIONAL, f"<b>4. Blender（選用）</b><br>已找到：{blender}" if blender else
             "<b>4. Blender（選用）</b><br>只有匯入 FBX 才需要；只用 VMD 可以跳過。之後第一次匯入 FBX 時也會再問。"),
        )
        for (done, pending, html), mark, text in zip(rows, self.marks, self.texts):
            mark.setText(OK if done else pending)
            mark.setStyleSheet("color: #4caf50; font-size: 16px" if done else "color: #e0a030; font-size: 16px"
                               if pending == TODO else "color: gray; font-size: 16px")
            text.setText(html)
        self.xxmi_download.setVisible(not has_xxmi)
        self.xxmi_pick.setVisible(not has_xxmi)
        self.wwmi_open.setEnabled(has_xxmi)
        self.wwmi_open.setVisible(not ready)
        self.wwmi_check.setVisible(not ready)
        self.blender_download.setVisible(not blender)

    def ready(self) -> bool:
        return bool(self.status()["ready"])

    # ---- 動作 --------------------------------------------------------------------------------------
    def download_xxmi(self) -> None:
        target = tools_dir() / "XXMI-Launcher"
        if deps.free_space_mb(target) < 500:
            QMessageBox.warning(self, "下載 XXMI Launcher", f"{target} 所在的磁碟剩餘空間不到 500 MB。")
            return
        root = run_download("下載 XXMI Launcher", lambda p, f, c: deps.install_xxmi(target, p, f, c), self)
        if root:
            self.lib.settings["xxmi_root"] = str(root)
            self.lib.save()
        self.refresh()

    def pick_xxmi(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "選擇 XXMI Launcher 的資料夾（裡面有 Resources 和 WWMI）")
        if not folder:
            return
        if not deps.is_xxmi_root(Path(folder)):
            QMessageBox.warning(self, "首次設定", "這個資料夾裡找不到 Resources\\Bin\\XXMI Launcher.exe。")
            return
        self.lib.settings["xxmi_root"] = folder
        self.lib.save()
        self.refresh()

    def open_xxmi(self) -> None:
        try:
            wwmi_loader.open_xxmi_gui(self.lib.settings["wwmi_mods_dir"], self.lib.settings.get("xxmi_root", ""))
        except Exception as error:
            QMessageBox.warning(self, "首次設定", str(error))

    def get_blender(self) -> None:
        download_blender(self.lib, self)
        self.refresh()

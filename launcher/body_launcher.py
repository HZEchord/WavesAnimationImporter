"""
鳴潮動畫匯入器：獨立視窗。匯入 FBX / VMD、管理動畫庫、套用到遊戲。

只產生 WWMI 模組檔案並複製到 Mods 資料夾；不讀寫遊戲行程、不送按鍵。
用法： py -3.13 launcher/body_launcher.py [--data <資料夾>] [--smoke-test <截圖.png>]
"""
from __future__ import annotations
import argparse, sys, traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from PySide6.QtCore import Qt, QThread, QTimer, Signal, QUrl
from PySide6.QtGui import QDesktopServices, QFont
from PySide6.QtWidgets import (QApplication, QCheckBox, QComboBox, QDialog, QDialogButtonBox, QDoubleSpinBox, QFileDialog, QFormLayout,
                               QGroupBox, QHBoxLayout, QHeaderView, QInputDialog, QLabel, QLineEdit, QMainWindow,
                               QMessageBox, QPlainTextEdit, QPushButton, QSplitter, QTableWidget, QTableWidgetItem,
                               QVBoxLayout, QWidget, QAbstractItemView)

import re
import fmodel_char
import library
import wwmi_loader
from partner_dialog import PartnerDialog
from preview_dialog import PreviewDialog
from setup_dialog import SetupDialog, download_blender
from import_dialog import BoneMapDialog, FModelGuideDialog, ImportTargetsDialog, PartsDialog
import retarget

APP_TITLE = "鳴潮動畫匯入器"
VERSION = "0.8.0"

STYLE = """
QWidget { font-size: 10pt; }
QGroupBox { font-weight: 600; border: 1px solid palette(mid); border-radius: 6px; margin-top: 10px; padding: 10px 8px 8px 8px; }
QGroupBox::title { subcontrol-origin: margin; left: 10px; padding: 0 4px; }
QPushButton { padding: 6px 14px; }
QPushButton#primary { font-weight: 600; padding: 8px 18px; }
QTableWidget { border: 1px solid palette(mid); border-radius: 6px; }
QPlainTextEdit { border: 1px solid palette(mid); border-radius: 6px; }
"""


class Worker(QThread):
    progress = Signal(str)
    finished_ok = Signal(object)
    failed = Signal(str)

    def __init__(self, job):
        super().__init__()
        self.job = job

    def run(self):
        try:
            self.finished_ok.emit(self.job(self.progress.emit))
        except Exception as error:  # 顯示給使用者，細節寫進日誌
            traceback.print_exc()
            self.failed.emit(str(error) or error.__class__.__name__)


def duration_text(seconds: float) -> str:
    return f"{int(seconds // 60)}:{seconds % 60:04.1f}"


def _guess_char_id_from_glb(glb_path: Path) -> str:
    m = re.search(r"R2T1([A-Za-z0-9]+?)Md", glb_path.stem)
    raw = (m.group(1) if m else glb_path.stem).lower()
    raw = re.sub(r"[^a-z0-9_]+", "_", raw).strip("_")
    return raw or "fmodel_char"


class FModelImportDialog(QDialog):
    def __init__(self, glb_path: Path, hosts: list, parent=None):
        super().__init__(parent)
        self.setWindowTitle("從 FModel 匯入未持有角色")
        self.resize(460, 220)
        guessed = _guess_char_id_from_glb(glb_path)
        self.name_edit = QLineEdit(guessed.capitalize())
        self.id_edit = QLineEdit(guessed)
        self.host_combo = QComboBox()
        for h in hosts:
            self.host_combo.addItem(h["name"], h["id"])

        form = QFormLayout()
        form.addRow("模型檔案：", QLabel(glb_path.name))
        form.addRow("角色顯示名稱：", self.name_edit)
        form.addRow("英文代號（小寫）：", self.id_edit)
        form.addRow("替換場上宿主：", self.host_combo)
        hint = QLabel("提示：請確認 FModel 已將同資料夾內的貼圖（.png）與材質（MI_*.json）一併匯出。")
        hint.setWordWrap(True)

        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)

        layout = QVBoxLayout(self)
        layout.addLayout(form)
        layout.addWidget(hint)
        layout.addWidget(buttons)


class MainWindow(QMainWindow):
    def __init__(self, lib: library.Library):
        super().__init__()
        self.lib = lib
        self.worker = None
        self.setWindowTitle(f"{APP_TITLE} {VERSION}")
        self.resize(1120, 740)

        # ---- 頂部：鳴潮模組載入器（XXMI / WWMI）整合列 ----
        self.loader_status_label = QLabel()
        self.loader_status_label.setWordWrap(True)
        self.launch_game_button = QPushButton("▶ 啟動鳴潮（自動掛載 WWMI）")
        self.launch_game_button.setObjectName("primary")
        self.launch_game_button.setToolTip("像 EAI.Launcher 一樣直接透過 XXMI 無視窗模式啟動《鳴潮》並掛載 WWMI 載入器。")
        self.launch_game_button.clicked.connect(self.launch_game)
        self.open_xxmi_button = QPushButton("XXMI 設定")
        self.open_xxmi_button.clicked.connect(self.open_xxmi)
        self.refresh_loader_button = QPushButton("重新檢測")
        self.refresh_loader_button.clicked.connect(self.refresh_loader_status)
        loader_row = QHBoxLayout()
        loader_row.addWidget(self.loader_status_label, 1)
        self.setup_button = QPushButton("首次設定…")
        self.setup_button.setToolTip("自動下載 XXMI Launcher、檢查 WWMI 是否裝好、選擇性下載 Blender。")
        self.setup_button.clicked.connect(self.show_setup)
        loader_row.addWidget(self.setup_button)
        loader_row.addWidget(self.refresh_loader_button)
        loader_row.addWidget(self.open_xxmi_button)
        loader_row.addWidget(self.launch_game_button)
        loader_box = QGroupBox("鳴潮模組載入器（XXMI / WWMI）")
        loader_box.setLayout(loader_row)

        # ---- 左：動畫庫 ----
        self.table = QTableWidget(0, 4)
        self.table.setHorizontalHeaderLabels(["名稱", "長度", "來源", "匯入時間"])
        self.table.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.table.setSelectionMode(QAbstractItemView.SingleSelection)
        self.table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.table.verticalHeader().setVisible(False)
        self.table.horizontalHeader().setSectionResizeMode(0, QHeaderView.Stretch)
        self.table.itemSelectionChanged.connect(self.refresh_detail)
        self.table.itemDoubleClicked.connect(lambda _: self.rename())

        self.import_button = QPushButton("匯入 FBX / VMD…")
        self.import_button.clicked.connect(self.import_files)
        self.in_place = QCheckBox("原地播放")
        self.in_place.setToolTip("去掉動作裡的水平位移，角色留在原地。走位大的舞蹈建議勾選，否則模型會離開角色實際位置。")
        self.import_loop = QCheckBox("循環")
        self.import_loop.setChecked(True)
        self.character_box = QComboBox()
        self.character_box.currentIndexChanged.connect(self.change_character)
        self.character_box.setToolTip("動畫是針對各角色的骨架換算的，每個角色有自己的動畫庫。")
        self.add_fmodel_button = QPushButton("＋ FModel 角色…")
        self.add_fmodel_button.setToolTip("從 FModel 匯出的 .glb（含同目錄 .png 與 MI_*.json）直接載入未抽到的角色。")
        self.add_fmodel_button.clicked.connect(self.import_fmodel_character)
        self.scan_fmodel_button = QPushButton("掃描 FModel 庫")
        self.scan_fmodel_button.setToolTip("自動掃描 C:\\Tools\\FModel\\Output\\Exports 底下所有尚未匯入的鳴潮角色模型並一鍵轉入角色庫。")
        self.scan_fmodel_button.clicked.connect(self.scan_fmodel_exports)
        character_row = QHBoxLayout()
        character_row.addWidget(QLabel("角色"))
        character_row.addWidget(self.character_box, 1)
        character_row.addWidget(self.add_fmodel_button)
        character_row.addWidget(self.scan_fmodel_button)
        self.fmodel_guide_button = QPushButton("?")
        self.fmodel_guide_button.setFixedWidth(28)
        self.fmodel_guide_button.setToolTip("FModel 匯出說明：要匯出哪些檔案、怎麼設定")
        self.fmodel_guide_button.clicked.connect(self.show_fmodel_guide)
        character_row.addWidget(self.fmodel_guide_button)

        self.host_label = QLabel("場上替換宿主")
        self.host_box = QComboBox()
        for h in lib.hosts():
            self.host_box.addItem(h["name"], h["id"])
        self.host_box.currentIndexChanged.connect(self.change_host)
        self.host_box.setToolTip("未持有角色在遊戲內會覆蓋這位已上陣角色的外觀與動作（重新套用動畫後按 F10 生效）。")
        self.host_row_widget = QWidget()
        host_row = QHBoxLayout(self.host_row_widget)
        host_row.setContentsMargins(0, 0, 0, 0)
        host_row.addWidget(self.host_label)
        host_row.addWidget(self.host_box, 1)
        self.parts_button = QPushButton("部位…")
        self.parts_button.setToolTip("某一塊模型的顏色或光影不對、或沒有出現時，在這裡改它算哪個部位，或把它隱藏。")
        self.parts_button.clicked.connect(self.edit_parts)
        host_row.addWidget(self.parts_button)
        self.populate_characters(select=lib.settings["character"])

        import_row = QHBoxLayout()
        import_row.addWidget(self.import_button)
        import_row.addWidget(self.in_place)
        import_row.addWidget(self.import_loop)
        import_row.addStretch(1)

        self.empty_hint = QLabel("這個角色的動畫庫是空的。按「匯入 FBX / VMD…」選擇動作檔；VMD 可直接匯入，FBX 需要 Blender。")
        self.empty_hint.setWordWrap(True)
        left = QVBoxLayout()
        left.addLayout(character_row)
        left.addWidget(self.host_row_widget)
        left.addLayout(import_row)
        left.addWidget(self.empty_hint)
        left.addWidget(self.table, 1)
        left_box = QGroupBox("動畫庫")
        left_box.setLayout(left)

        # ---- 右：選取的動畫 ----
        self.detail_name = QLabel()
        name_font = QFont(self.font())
        name_font.setPointSize(13)
        name_font.setBold(True)
        self.detail_name.setFont(name_font)
        self.detail_name.setWordWrap(True)
        self.detail_info = QLabel()
        self.detail_info.setWordWrap(True)
        self.detail_info.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.loop_check = QCheckBox("循環播放")
        self.loop_check.clicked.connect(self.toggle_loop)
        self.slot_box = QComboBox()
        self.slot_box.addItem("不放進遊戲", 0)
        for k in range(1, library.body_anim.MAX_SLOTS + 1):
            self.slot_box.addItem(f"槽位 {k}（Alt+數字鍵盤 {k}）", k)
        self.slot_box.setToolTip("一個角色最多帶 9 支動畫進遊戲，遊戲內按 Alt+數字鍵盤（或 Alt+PgDn/PgUp 依序）切換。編號最小的槽位是載入後的預設動作。\n改完槽位後要按「套用到遊戲」才會生效。")
        self.slot_box.activated.connect(self.change_slot)
        self.trim_start = QDoubleSpinBox()
        self.trim_end = QDoubleSpinBox()
        for spin in (self.trim_start, self.trim_end):
            spin.setDecimals(1)
            spin.setSingleStep(0.5)
            spin.setSuffix(" 秒")
            spin.setKeyboardTracking(False)
            spin.editingFinished.connect(self.change_trim)
        trim_row = QHBoxLayout()
        trim_row.addWidget(QLabel("只播放"))
        trim_row.addWidget(self.trim_start, 1)
        trim_row.addWidget(QLabel("到"))
        trim_row.addWidget(self.trim_end, 1)
        slot_row = QHBoxLayout()
        slot_row.addWidget(QLabel("動作槽位"))
        slot_row.addWidget(self.slot_box, 1)
        self.apply_button = QPushButton("套用到遊戲（此角色的全部槽位）")
        self.apply_button.setObjectName("primary")
        self.apply_button.setDefault(True)
        self.apply_button.clicked.connect(self.apply)
        self.preview_button = QPushButton("預覽動作…")
        self.preview_button.setToolTip("把骨架畫成線條人播放，不用進遊戲就能檢查動作方向、姿勢與裁切範圍。")
        self.preview_button.clicked.connect(self.preview)
        self.rename_button = QPushButton("重新命名")
        self.rename_button.clicked.connect(self.rename)
        self.export_button = QPushButton("另存片段 JSON…")
        self.export_button.clicked.connect(self.export)
        self.delete_button = QPushButton("刪除")
        self.delete_button.clicked.connect(self.delete)
        manage_row = QHBoxLayout()
        for button in (self.preview_button, self.rename_button, self.export_button, self.delete_button):
            manage_row.addWidget(button)
        manage_row.addStretch(1)
        detail = QVBoxLayout()
        detail.addWidget(self.detail_name)
        detail.addWidget(self.detail_info)
        detail.addWidget(self.loop_check)
        detail.addLayout(trim_row)
        detail.addLayout(slot_row)
        self.partner_button = QPushButton()
        self.partner_button.setToolTip("像 EAI 一樣在此角色面前動態生成未擁有角色（可輪流切換或多人同框），並調整站位。")
        self.partner_button.clicked.connect(self.edit_partners)
        self.live_place_button = QPushButton("⚡ 免重烘更新站位")
        self.live_place_button.setToolTip("0.01 秒直接寫入 SpawnConfig.ini 更新生成角色位置與角度，不必重新烘焙緩衝區！")
        self.live_place_button.clicked.connect(self.push_live_placement)
        partner_row = QHBoxLayout()
        partner_row.addWidget(self.partner_button, 1)
        partner_row.addWidget(self.live_place_button)
        detail.addLayout(partner_row)
        detail.addWidget(self.apply_button)
        detail.addLayout(manage_row)
        detail_box = QGroupBox("選取的動畫")
        detail_box.setLayout(detail)

        # ---- 右：設定 ----
        self.mods_edit = QLineEdit(lib.settings["wwmi_mods_dir"])
        self.mods_edit.setPlaceholderText("例如 …\\XXMI-Launcher\\WWMI\\Mods")
        self.mods_edit.editingFinished.connect(self.save_settings)
        mods_browse = QPushButton("選擇…")
        mods_browse.clicked.connect(self.browse_mods)
        mods_row = QHBoxLayout()
        mods_row.addWidget(self.mods_edit, 1)
        mods_row.addWidget(mods_browse)
        self.blender_edit = QLineEdit(lib.settings["blender_path"])
        self.blender_edit.editingFinished.connect(self.save_settings)
        blender_browse = QPushButton("選擇…")
        blender_browse.clicked.connect(self.browse_blender)
        blender_row = QHBoxLayout()
        blender_row.addWidget(self.blender_edit, 1)
        blender_row.addWidget(blender_browse)
        self.hair_check = QCheckBox("頭髮與衣襬跟著動作甩動（套用時計算，長動畫較慢）")
        self.hair_check.setChecked(bool(lib.settings["hair_physics"]))
        self.hair_check.clicked.connect(self.save_settings)
        self.chest_check = QCheckBox("胸部跟著動作輕微晃動（孩童體型角色除外）")
        self.chest_check.setChecked(bool(lib.settings.get("chest_physics", True)))
        self.chest_check.clicked.connect(self.save_settings)
        self.compact_check = QCheckBox("長動畫（>30秒）智慧 15fps 緩衝區瘦身（省 50% 記憶體與載入時間，GPU 自動樞軸補幀）")
        self.compact_check.setChecked(bool(lib.settings.get("compact_buffers", True)))
        self.compact_check.clicked.connect(self.save_settings)
        self.remove_button = QPushButton("從遊戲移除此角色的模組")
        self.remove_button.clicked.connect(self.remove_from_game)
        open_data = QPushButton("開啟資料目錄")
        open_data.clicked.connect(lambda: QDesktopServices.openUrl(QUrl.fromLocalFile(str(lib.data_dir))))
        tools_row = QHBoxLayout()
        tools_row.addWidget(self.remove_button)
        tools_row.addWidget(open_data)
        tools_row.addStretch(1)
        form = QVBoxLayout()
        form.addWidget(QLabel("WWMI Mods 資料夾"))
        form.addLayout(mods_row)
        form.addWidget(QLabel("Blender（匯入 FBX 用）"))
        form.addLayout(blender_row)
        form.addWidget(self.hair_check)
        form.addWidget(self.chest_check)
        form.addWidget(self.compact_check)
        form.addLayout(tools_row)
        settings_box = QGroupBox("設定")
        settings_box.setLayout(form)

        keys = QLabel(
            "遊戲內按鍵：<b>F10</b> 重載模組　<b>F7</b> 開關主角動畫（生成角色會繼續播放）　<b>F5</b> 從頭播放　"
            "<b>Alt+數字鍵盤 1–9</b> 播放槽位（再按停止）　<b>Alt+PgDn/PgUp</b> 下一個／上一個槽位　<b>Alt+↑/↓</b> 變速｜"
            "<b>Alt+Insert</b> 生成/收起未擁有角色　<b>Alt+←/→</b> 切換角色　<b>Ctrl+Alt+方向鍵</b> 走位　<b>Ctrl+Alt+PgUp/PgDn</b> 旋轉　<b>Alt+Delete</b> 重設"
        )
        keys.setWordWrap(True)
        self.log = QPlainTextEdit()
        self.log.setReadOnly(True)
        self.log.setPlaceholderText("訊息會顯示在這裡")

        right = QVBoxLayout()
        right.addWidget(detail_box)
        right.addWidget(settings_box)
        right.addWidget(keys)
        right.addWidget(self.log, 1)
        right_widget = QWidget()
        right_widget.setLayout(right)

        splitter = QSplitter()
        splitter.addWidget(left_box)
        splitter.addWidget(right_widget)
        splitter.setStretchFactor(0, 5)
        splitter.setStretchFactor(1, 4)
        splitter.setSizes([580, 540])
        root_layout = QVBoxLayout()
        root_layout.setContentsMargins(8, 6, 8, 6)
        root_layout.addWidget(loader_box)
        root_layout.addWidget(splitter, 1)
        central = QWidget()
        central.setLayout(root_layout)
        self.setCentralWidget(central)
        self.statusBar().showMessage("就緒")
        self.refresh_loader_status()
        self.refresh_table()
        self.refresh_blender_hint()

    # ---- 顯示 -------------------------------------------------------------------------------
    def say(self, text: str) -> None:
        self.log.appendPlainText(text)
        self.statusBar().showMessage(text.splitlines()[-1])

    def selected_id(self) -> str:
        row = self.table.currentRow()
        return self.table.item(row, 0).data(Qt.UserRole) if row >= 0 else ""

    def refresh_table(self, select: str = "") -> None:
        select = select or self.selected_id()
        self.table.setRowCount(0)
        entries = self.lib.entries_of(self.lib.settings["character"])
        for entry in entries:
            row = self.table.rowCount()
            self.table.insertRow(row)
            slot = self.lib.slot_of(entry["id"])
            name = QTableWidgetItem((f"［{slot}］" if slot else "") + entry["name"])
            name.setData(Qt.UserRole, entry["id"])
            cells = [name, QTableWidgetItem(duration_text(entry["duration"])), QTableWidgetItem(entry["kind"]),
                     QTableWidgetItem(entry["imported"])]
            for column, cell in enumerate(cells):
                self.table.setItem(row, column, cell)
            if entry["id"] == select:
                self.table.selectRow(row)
        self.table.resizeColumnsToContents()
        self.table.horizontalHeader().setSectionResizeMode(0, QHeaderView.Stretch)
        self.empty_hint.setVisible(not entries)
        self.table.setVisible(bool(entries))
        if entries and self.table.currentRow() < 0:
            self.table.selectRow(0)
        self.refresh_detail()

    def refresh_detail(self) -> None:
        partners = self.lib.partners_of(self.lib.settings["character"])
        names = [self.lib.character(p["character"])["name"] for p in partners]
        self.partner_button.setText("✨ 生成未擁有角色／同框白名單：" + ("、".join(names) if names else "無") + "…")
        self.partner_button.setEnabled(self.worker is None)
        self.live_place_button.setEnabled(self.worker is None and bool(partners))
        clip_id = self.selected_id()
        has = bool(clip_id)
        for widget in (self.apply_button, self.preview_button, self.rename_button, self.export_button, self.delete_button, self.loop_check, self.slot_box,
                       self.trim_start, self.trim_end):
            widget.setEnabled(has and self.worker is None)
        if not has:
            self.detail_name.setText("尚未選取")
            self.detail_info.setText("從左邊的動畫庫選一支動畫。")
            return
        entry = self.lib.get(clip_id)
        self.detail_name.setText(entry["name"])
        lines = [f"{entry['frames']} 幀 @ {entry['fps']:g} fps，{duration_text(entry['duration'])}",
                 f"來源：{entry['source']}（{entry['kind']}）" + ("，原地播放" if entry["in_place"] else ""), entry["detail"]]
        self.detail_info.setText("\n".join(lines))
        self.loop_check.setChecked(entry["loop"])
        self.slot_box.setCurrentIndex(self.lib.slot_of(clip_id))
        start, end = self.lib.trim_of(clip_id)
        for spin, value in ((self.trim_start, start), (self.trim_end, end)):
            spin.blockSignals(True)
            spin.setRange(0.0, entry["duration"])
            spin.setValue(value)
            spin.blockSignals(False)

    def refresh_blender_hint(self) -> None:
        found = library.find_blender(self.lib.settings["blender_path"])
        self.blender_edit.setPlaceholderText(f"已自動找到：{found}" if found else "未偵測到；只匯入 VMD 可以留空")

    def populate_characters(self, select: str = "") -> None:
        self.character_box.blockSignals(True)
        self.character_box.clear()
        for character in self.lib.characters:
            tag = f" [FModel → {character.get('host', 'yangyang')}]" if character.get("custom_mesh") else ""
            self.character_box.addItem(character["name"] + tag, character["id"])
        idx = max(0, self.character_box.findData(select or self.lib.settings["character"]))
        self.character_box.setCurrentIndex(idx)
        self.character_box.blockSignals(False)
        self.refresh_host_controls()

    def refresh_host_controls(self) -> None:
        cid = self.character_box.currentData()
        if not cid:
            self.host_row_widget.setVisible(False)
            return
        character = self.lib.character(cid)
        is_custom = bool(character.get("custom_mesh"))
        self.host_row_widget.setVisible(is_custom)
        if is_custom:
            self.host_box.blockSignals(True)
            self.host_box.setCurrentIndex(max(0, self.host_box.findData(character.get("host", "yangyang"))))
            self.host_box.blockSignals(False)

    def set_busy(self, busy: bool) -> None:
        for widget in (self.import_button, self.remove_button, self.character_box, self.add_fmodel_button,
                       self.scan_fmodel_button, self.host_box, self.launch_game_button):
            widget.setEnabled(not busy)
        self.refresh_detail()

    def run_job(self, job, done) -> None:
        if self.worker is not None:
            return
        self.worker = Worker(job)
        self.worker.progress.connect(self.say)
        def finish(callback, payload):
            self.worker = None
            self.set_busy(False)
            callback(payload)
        self.worker.finished_ok.connect(lambda result: finish(done, result))
        self.worker.failed.connect(lambda message: finish(self.show_error, message))
        self.set_busy(True)
        self.worker.start()

    def show_error(self, message: str) -> None:
        self.say("失敗：" + message)
        QMessageBox.warning(self, APP_TITLE, message)

    # ---- 動作 -------------------------------------------------------------------------------
    def change_character(self) -> None:
        cid = self.character_box.currentData()
        if not cid:
            return
        self.lib.settings["character"] = cid
        self.lib.save()
        self.refresh_host_controls()
        self.refresh_table()

    def change_host(self) -> None:
        cid = self.character_box.currentData()
        hid = self.host_box.currentData()
        if not cid or not hid:
            return
        character = self.lib.character(cid)
        if not character.get("custom_mesh") or character.get("host") == hid:
            return
        self.lib.set_character_host(cid, hid)
        self.populate_characters(select=cid)
        self.say(f"已將「{character['name']}」的場上替換宿主改為 {self.host_box.currentText()}（請重新按「套用到遊戲」再於遊戲內按 F10）。")

    def import_fmodel_character(self) -> None:
        default_dir = r"C:\Tools\FModel\Output\Exports" if Path(r"C:\Tools\FModel\Output\Exports").is_dir() else ""
        path_str, _ = QFileDialog.getOpenFileName(self, "選擇 FModel 匯出的角色主模型 (.glb)", default_dir, "glTF Binary (*.glb)")
        if not path_str:
            return
        glb_path = Path(path_str)
        if not self.confirm_export_ok([(glb_path.stem, glb_path)]):
            return
        dlg = FModelImportDialog(glb_path, self.lib.hosts(), parent=self)
        if dlg.exec() != QDialog.Accepted:
            return
        display_name = dlg.name_edit.text().strip()
        char_id = dlg.id_edit.text().strip().lower()
        host_id = dlg.host_combo.currentData()
        if not display_name or not re.fullmatch(r"[a-z0-9_]+", char_id):
            self.show_error("請輸入顯示名稱，且英文代號僅能包含小寫英文字母、數字與底線。")
            return
        def job(progress):
            return self.lib.import_fmodel_character(glb_path, char_id, display_name, host_id=host_id, progress=progress)
        def done(info):
            c = info["character"]
            self.populate_characters(select=c["id"])
            self.refresh_table()
            self.say(
                f"已匯入 FModel 角色「{c['name']}」（{info['bones']} 根骨頭、{info['vertices']} 頂點、{info['textures']} 張貼圖）。"
                "現在可為此角色匯入 FBX / VMD 動畫並套用到遊戲！"
            )
        self.run_job(job, done)

    def import_files(self) -> None:
        paths, _ = QFileDialog.getOpenFileNames(self, "選擇動作檔", "", "動作檔 (*.vmd *.fbx *.json);;所有檔案 (*)")
        if not paths:
            return
        if any(p.lower().endswith(".fbx") for p in paths) and library.find_blender(self.lib.settings["blender_path"]) is None:
            if download_blender(self.lib, self) is None:
                self.say("沒有 Blender 就無法讀 FBX。可以改匯入 VMD，或在「設定」指定 blender.exe 的位置。")
                return
            self.blender_edit.setText(self.lib.settings["blender_path"])
            self.refresh_blender_hint()
        characters, slot = [self.lib.settings["character"]], 0
        if len(self.lib.characters) > 1:
            dialog = ImportTargetsDialog(len(paths), self.lib.characters, self.lib.settings["character"],
                                         library.body_anim.MAX_SLOTS, self)
            if dialog.exec() != QDialog.Accepted or not dialog.characters():
                return
            characters, slot = dialog.characters(), dialog.slot()
        self.import_paths([Path(p) for p in paths], characters, slot, [])

    def import_paths(self, paths, characters, slot, imported) -> None:
        """依序匯入；遇到骨頭對不上的檔案就停下來請使用者指定，再從那個檔案接著做。"""
        in_place, loop = self.in_place.isChecked(), self.import_loop.isChecked()
        def job(progress):
            results = []
            for index, path in enumerate(paths):
                progress(f"匯入 {path.name}")
                try:
                    results += self.lib.import_motion_multi(path, characters, in_place=in_place, loop=loop, progress=progress, slot=slot)
                except retarget.BoneMappingError as error:
                    source, _, _ = self.lib.read_motion_source(path, lambda _: None)
                    return {"results": results, "stuck": index, "report": error.report, "names": [str(n) for n in source["names"]]}
            return {"results": results, "stuck": None}
        def done(outcome):
            done_entries = imported + outcome["results"]
            if outcome["stuck"] is None:
                if done_entries:
                    self.say(f"已匯入 {len(done_entries)} 支：" + "、".join(dict.fromkeys(e["name"] for e in done_entries)))
                    mine = [e for e in done_entries if e["character"] == self.lib.settings["character"]]
                    self.refresh_table(select=(mine or done_entries)[-1]["id"])
                return
            path, names = paths[outcome["stuck"]], outcome["names"]
            dialog = BoneMapDialog(path.name, outcome["report"], names, self.lib.bone_overrides_for(names), self)
            if dialog.exec() != QDialog.Accepted or not dialog.overrides():
                self.say(f"已略過 {path.name}：骨架對不上。")
                rest = paths[outcome["stuck"] + 1:]
            else:
                self.lib.set_bone_overrides(names, {**self.lib.bone_overrides_for(names), **dialog.overrides()})
                rest = paths[outcome["stuck"]:]
            if rest:
                self.import_paths(rest, characters, slot, done_entries)
            elif done_entries:
                self.refresh_table(select=done_entries[-1]["id"])
        self.run_job(job, done)

    def apply(self) -> None:
        clip_id = self.selected_id()
        self.save_settings()
        problem = self.lib.mods_dir_problem()
        if problem:
            self.show_error(problem + "\n請在「設定」選擇 XXMI Launcher 底下的 WWMI\\Mods 資料夾。")
            return
        def done(notes):
            self.say("\n".join(notes))
            self.refresh_table(select=clip_id)
            self.refresh_loader_status()
        self.run_job(lambda progress: self.lib.apply(clip_id, progress), done)

    def refresh_loader_status(self) -> None:
        st = wwmi_loader.inspect_wwmi_status(self.mods_edit.text().strip().strip('"'), self.lib.settings.get("xxmi_root", ""))
        if st["ready"] and not self.mods_edit.text().strip() and st["mods_dir"]:
            self.mods_edit.setText(st["mods_dir"])
            self.lib.settings["wwmi_mods_dir"] = st["mods_dir"]
            self.lib.save()
        self.loader_status_label.setText(st["summary"])
        self.launch_game_button.setEnabled(bool(st["ready"]) and self.worker is None)
        self.open_xxmi_button.setEnabled(bool(st["launcher_exe"]))

    def show_setup(self) -> None:
        SetupDialog(self.lib, self).exec()
        self.lib.settings["setup_done"] = True
        self.lib.save()
        if self.lib.settings["wwmi_mods_dir"] and not self.mods_edit.text().strip():
            self.mods_edit.setText(self.lib.settings["wwmi_mods_dir"])
        self.blender_edit.setText(self.lib.settings["blender_path"])
        self.refresh_blender_hint()
        self.refresh_loader_status()

    def needs_setup(self) -> bool:
        if self.lib.settings.get("setup_done"):
            return False
        st = wwmi_loader.inspect_wwmi_status(self.lib.settings["wwmi_mods_dir"], self.lib.settings.get("xxmi_root", ""))
        return not st["ready"]

    def launch_game(self) -> None:
        self.save_settings()
        try:
            msg = wwmi_loader.launch_game_with_wwmi(self.lib.settings["wwmi_mods_dir"], self.lib.settings.get("xxmi_root", ""))
            self.say(msg)
        except Exception as error:
            self.show_error(str(error))

    def open_xxmi(self) -> None:
        try:
            self.say(wwmi_loader.open_xxmi_gui(self.lib.settings["wwmi_mods_dir"], self.lib.settings.get("xxmi_root", "")))
        except Exception as error:
            self.show_error(str(error))

    def scan_fmodel_exports(self) -> None:
        exports_dir = Path(self.lib.settings.get("fmodel_exports_dir") or r"C:\Tools\FModel\Output\Exports")
        if not exports_dir.is_dir():
            chosen = QFileDialog.getExistingDirectory(self, "選擇 FModel 的 Exports 資料夾", "")
            if not chosen:
                return
            exports_dir = Path(chosen)
            self.lib.settings["fmodel_exports_dir"] = str(exports_dir)
            self.lib.save()
        found = fmodel_char.discover_fmodel_exports(exports_dir, self.lib.characters)
        new_items = [x for x in found if not x["imported"]]
        if not found:
            self.show_error(f"在 {exports_dir} 找不到任何角色模型（R2T1*Md*.glb）。\n請先用 FModel 匯出角色，步驟見「FModel 匯出說明」。")
            return
        if new_items and not self.confirm_export_ok([(x["name"], Path(x["glb_path"])) for x in new_items]):
            return
        if not new_items:
            self.say(f"已掃描 {exports_dir}：共發現 {len(found)} 位 FModel 角色模型，皆已在角色庫中！")
            return
        def job(progress):
            imported = []
            for item in new_items:
                progress(f"自動轉換未擁有角色：{item['name']} ({item['char_id']})…")
                host_id = "rover_male" if item["char_id"] == "yangyang_fmodel" else "yangyang"
                imported.append(self.lib.import_fmodel_character(
                    Path(item["glb_path"]), item["char_id"], item["name"], host_id=host_id, progress=progress
                ))
            return imported
        def done(results):
            self.populate_characters()
            self.refresh_table()
            self.say("已一鍵匯入 FModel 角色：" + "、".join(r["character"]["name"] for r in results))
        self.run_job(job, done)

    def confirm_export_ok(self, items) -> bool:
        """匯入前檢查 FModel 匯出資料夾；有問題就列出來，讓使用者決定要不要繼續。回傳是否繼續。"""
        lines, fatal = [], False
        for name, glb_path in items:
            report = fmodel_char.inspect_export(glb_path)
            fatal = fatal or report["fatal"]
            lines += [f"【{name}】{problem}" for problem in report["problems"]]
        if not lines:
            return True
        text = "匯出的資料看起來不完整：\n\n" + "\n".join(lines)
        if fatal:
            self.show_error(text + "\n\n無法匯入。步驟見「FModel 匯出說明」。")
            return False
        answer = QMessageBox.question(self, APP_TITLE, text + "\n\n仍然要匯入嗎？（可以之後補齊再重新匯入）")
        return answer == QMessageBox.Yes

    def preview(self) -> None:
        clip_id = self.selected_id()
        if not clip_id:
            return
        entry = self.lib.get(clip_id)
        try:
            skeleton = self.lib.skeleton_of(entry["character"])
            clip = self.lib.clip_for_bake(clip_id, skeleton)
            trim = self.lib.trim_of(clip_id) if entry.get("trim") else None
            PreviewDialog(entry["name"], skeleton, clip, trim, self).exec()
        except Exception as error:
            traceback.print_exc()
            self.show_error(f"無法預覽：{error}")

    def edit_parts(self) -> None:
        cid = self.lib.settings["character"]
        character = self.lib.character(cid)
        dialog = PartsDialog(character["name"], self.lib.parts_of(cid), fmodel_char.PART_KINDS, self)
        if dialog.exec() != QDialog.Accepted:
            return
        changed = self.lib.set_part_kinds(cid, dialog.kinds())
        self.say(f"已更新「{character['name']}」{changed} 塊模型的部位。請重新按「套用到遊戲」，再到遊戲內按 F10。" if changed
                 else "部位沒有變更。")

    def show_fmodel_guide(self) -> None:
        FModelGuideDialog(self).exec()

    def push_live_placement(self) -> None:
        self.save_settings()
        try:
            notes = self.lib.update_spawn_config_live(self.lib.settings["character"])
            self.say("\n".join(notes))
        except Exception as error:
            self.show_error(str(error))

    def edit_partners(self) -> None:
        cid = self.lib.settings["character"]
        candidates = self.lib.partner_candidates(cid)
        if not candidates:
            self.show_error("還沒有可以生成的角色。請先用「掃描 FModel 庫」或「＋ FModel 角色…」匯入。")
            return
        char_meta = self.lib.character(cid)
        dialog = PartnerDialog(char_meta["name"], bool(char_meta.get("custom_mesh")), candidates, self.lib.partners_of(cid), parent=self)
        if dialog.exec() != QDialog.Accepted:
            return
        self.lib.set_partners(cid, dialog.partners())
        self.refresh_detail()
        if dialog.live_only:
            self.push_live_placement()
            return
        missing = [
            self.lib.character(p["character"])["name"]
            for p in self.lib.partners_of(cid)
            if not self.lib.slots_of(p["character"]) and not self.lib.entries_of(p["character"])
        ]
        self.say("生成角色白名單已儲存，按「套用到遊戲」後生效。" + (f"注意：{'、'.join(missing)} 動畫庫尚無動作。" if missing else ""))

    def change_trim(self) -> None:
        clip_id = self.selected_id()
        if not clip_id:
            return
        before = self.lib.trim_of(clip_id)
        try:
            after = self.lib.set_trim(clip_id, self.trim_start.value(), self.trim_end.value())
        except ValueError as error:
            self.say(str(error))
            after = before
        if after != before:
            self.say(f"播放範圍改為 {after[0]:.1f}–{after[1]:.1f} 秒，重新套用後生效。")
        self.refresh_detail()

    def change_slot(self) -> None:
        clip_id = self.selected_id()
        if not clip_id:
            return
        slot = self.slot_box.currentData()
        self.lib.set_slot(clip_id, slot)
        name = self.lib.get(clip_id)["name"]
        self.say((f"「{name}」放進槽位 {slot}。" if slot else f"「{name}」已從槽位取出。") + "按「套用到遊戲」後生效。")
        self.refresh_table(select=clip_id)

    def rename(self) -> None:
        clip_id = self.selected_id()
        if not clip_id or self.worker is not None:
            return
        name, ok = QInputDialog.getText(self, "重新命名", "名稱", text=self.lib.get(clip_id)["name"])
        if ok and name.strip():
            self.say("已改名為「" + self.lib.rename(clip_id, name) + "」。若此動畫已在遊戲中，重新套用後名稱才會更新。")
            self.refresh_table(select=clip_id)

    def toggle_loop(self) -> None:
        clip_id = self.selected_id()
        if clip_id:
            self.lib.set_loop(clip_id, self.loop_check.isChecked())
            self.say("循環設定已儲存，重新套用後生效。")

    def export(self) -> None:
        clip_id = self.selected_id()
        target, _ = QFileDialog.getSaveFileName(self, "另存片段 JSON", self.lib.get(clip_id)["name"] + ".json", "片段 JSON (*.json)")
        if target:
            self.lib.export_clip(clip_id, Path(target))
            self.say(f"已另存 {target}")

    def delete(self) -> None:
        clip_id = self.selected_id()
        entry = self.lib.get(clip_id)
        box = QMessageBox(QMessageBox.Question, APP_TITLE, f"從動畫庫刪除「{entry['name']}」？\n原始的 {entry['kind']} 檔不會被刪除。", parent=self)
        confirm = box.addButton("刪除", QMessageBox.DestructiveRole)
        box.addButton("取消", QMessageBox.RejectRole)
        box.exec()
        if box.clickedButton() is confirm:
            self.lib.delete(clip_id)
            self.say(f"已刪除「{entry['name']}」。")
            self.refresh_table()

    def remove_from_game(self) -> None:
        self.save_settings()
        try:
            self.say("\n".join(self.lib.remove_from_game()))
        except RuntimeError as error:
            self.show_error(str(error))
        self.refresh_table()
        self.refresh_loader_status()

    def save_settings(self) -> None:
        self.lib.settings["wwmi_mods_dir"] = self.mods_edit.text().strip().strip('"')
        self.lib.settings["blender_path"] = self.blender_edit.text().strip().strip('"')
        self.lib.settings["hair_physics"] = self.hair_check.isChecked()
        self.lib.settings["chest_physics"] = self.chest_check.isChecked()
        self.lib.settings["compact_buffers"] = self.compact_check.isChecked()
        self.lib.save()
        self.refresh_blender_hint()
        self.refresh_loader_status()

    def browse_mods(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "選擇 WWMI 的 Mods 資料夾", self.mods_edit.text())
        if folder:
            self.mods_edit.setText(str(Path(folder)))
            self.save_settings()

    def browse_blender(self) -> None:
        path, _ = QFileDialog.getOpenFileName(self, "選擇 blender.exe", self.blender_edit.text(), "blender.exe (blender.exe)")
        if path:
            self.blender_edit.setText(str(Path(path)))
            self.save_settings()

    def closeEvent(self, event) -> None:
        if self.worker is not None:
            QMessageBox.information(self, APP_TITLE, "還在處理中，請等它完成再關閉。")
            event.ignore()
            return
        self.save_settings()
        event.accept()


def main() -> int:
    import multiprocessing
    multiprocessing.freeze_support()              # 打包成 exe 後，平行烘焙的子行程要靠這行啟動
    parser = argparse.ArgumentParser()
    parser.add_argument("--data", type=Path, default=None)
    parser.add_argument("--smoke-test", type=Path, default=None, help="建立視窗、存一張截圖後結束")
    parser.add_argument("--check-downloads", type=Path, default=None, help="查詢官方發布頁並把結果寫到這個檔案")
    parser.add_argument("--self-test", nargs=3, metavar=("動作檔", "MODS", "報告"), default=None,
                        help="不開視窗：匯入動作檔、套用到指定資料夾，把結果寫進報告檔")
    args = parser.parse_args()
    if args.check_downloads:                    # 打包後確認執行檔連得上官方發布頁（不下載檔案）
        try:
            import deps
            text = f"{deps.xxmi_latest()}\n{deps.blender_latest()}\nOK"
        except Exception:
            text = traceback.format_exc()
        args.check_downloads.write_text(text, encoding="utf-8")
        return 0 if text.endswith("OK") else 1
    if args.self_test:
        motion, mods, report = (Path(x) for x in args.self_test)
        lines = []
        try:
            lib = library.Library(args.data)
            lib.settings["wwmi_mods_dir"] = str(mods)
            entry = lib.import_motion(motion, progress=lines.append)
            lines += lib.apply(entry["id"], progress=lines.append) + ["OK"]
        except Exception:
            lines.append(traceback.format_exc())
        report.write_text(chr(10).join(lines), encoding="utf-8")
        return 0 if lines[-1] == "OK" else 1
    app = QApplication(sys.argv[:1])
    app.setStyleSheet(STYLE)
    window = MainWindow(library.Library(args.data))
    if args.smoke_test:
        window.show()
        app.processEvents()
        window.grab().save(str(args.smoke_test))
        return 0
    window.show()
    if window.needs_setup():
        QTimer.singleShot(0, window.show_setup)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())

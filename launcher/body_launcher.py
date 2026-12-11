"""
鳴潮動畫匯入器：獨立視窗。匯入 FBX / VMD、雙人舞台面前生成角色、管理動畫庫、套用到遊戲。

介面設計參考 EndfieldAnimationImporter (EAI)：
  - 左側深色導覽側邊欄（分頁切換＋常用目錄與指南快捷鈕）
  - 預設首頁「雙人舞台・生成角色」：選主控（預設漂泊者・男）、選面前要生成的任意角色、選動作與拖曳調站位
  - 只產生 WWMI 模組檔案並複製到 Mods 資料夾；不讀寫遊戲行程、不送按鍵。
用法： py -3.13 launcher/body_launcher.py [--data <資料夾>] [--smoke-test <截圖.png>]
"""
from __future__ import annotations
import argparse, re, sys, traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from PySide6.QtCore import Qt, QThread, QTimer, Signal, QUrl
from PySide6.QtGui import QDesktopServices, QFont
from PySide6.QtWidgets import (
    QAbstractItemView, QApplication, QButtonGroup, QCheckBox, QComboBox, QDialog,
    QDialogButtonBox, QDoubleSpinBox, QFileDialog, QFormLayout, QFrame, QGroupBox,
    QHBoxLayout, QHeaderView, QInputDialog, QLabel, QLineEdit, QMainWindow,
    QMessageBox, QPlainTextEdit, QPushButton, QSplitter, QStackedWidget,
    QTableWidget, QTableWidgetItem, QVBoxLayout, QWidget,
)

import fmodel_char
import library
import retarget
import wwmi_loader
import wwmi_mod_import
from import_dialog import BoneMapDialog, MotionImportDialog, PakCharacterDialog, PartsDialog, WwmiModImportDialog
from partner_dialog import PartnerDialog
from preview_dialog import PreviewDialog
from setup_dialog import SetupDialog, download_blender
from stage_panel import StagePanel
from overlay_panel import OverlayPanel

APP_TITLE = "鳴潮動畫匯入器"
VERSION = "0.9.5"

# 對齊 EndfieldAnimationImporter (launcher_window.inc + ui/index.html) 的深色科技配色
STYLE = """
QWidget {
    font-family: "Microsoft JhengHei UI", "Segoe UI", sans-serif;
    font-size: 10pt;
    color: #eaf0f6;
    background-color: #0f151d;
}
QDialog, QMessageBox {
    background-color: #131b25;
}
QFrame#eaiSidebar {
    background-color: #161e28;
    border-right: 1px solid #243242;
}
QLabel#brandLogo {
    font-family: "Segoe UI", sans-serif;
    font-size: 24pt;
    font-weight: 800;
    color: #f9ae6c;
    background: transparent;
}
QLabel#brandSub {
    font-size: 9pt;
    color: #9eb2c4;
    background: transparent;
}
QFrame#topHeaderBar {
    background-color: #151e29;
    border: 1px solid #263547;
    border-radius: 8px;
}
QFrame#eaiActorBar {
    background-color: #142830;
    border: 1px solid #2a5560;
    border-radius: 8px;
}
QFrame#eaiActorBar QLabel {
    background: transparent;
    color: #d9f2f0;
}
QLabel#actorBarTitle {
    font-weight: 700;
    color: #7ee0d8;
}
QFrame#subCard, QFrame#stageActionBar {
    background-color: #141d28;
    border: 1px solid #253547;
    border-radius: 7px;
}
QFrame#stageActionBar QLabel, QFrame#subCard QLabel, QFrame#topHeaderBar QLabel {
    background: transparent;
}
QLabel#mutedHint {
    color: #93a8bc;
    font-size: 9pt;
}
QGroupBox {
    background-color: #131b25;
    font-weight: 700;
    border: 1px solid #253445;
    border-radius: 8px;
    margin-top: 10px;
    padding: 12px 10px 10px 10px;
}
QGroupBox::title {
    subcontrol-origin: margin;
    left: 12px;
    padding: 0 6px;
    color: #f9ae6c;
}
QGroupBox QLabel, QGroupBox QCheckBox {
    background: transparent;
}
QCheckBox {
    spacing: 6px;
}
QCheckBox::indicator {
    width: 15px;
    height: 15px;
    border: 1px solid #4e6882;
    border-radius: 3px;
    background-color: #0e141c;
}
QCheckBox::indicator:hover {
    border-color: #f9ae6c;
}
QCheckBox::indicator:checked {
    background-color: #d98236;
    border-color: #f9ae6c;
}
QPushButton {
    background-color: #1d2836;
    border: 1px solid #304256;
    border-radius: 6px;
    padding: 6px 12px;
    color: #eaf0f6;
}
QPushButton:hover:!disabled {
    background-color: #273649;
    border-color: #46607d;
}
QPushButton:pressed:!disabled {
    background-color: #1a2430;
}
QPushButton:disabled {
    color: #5c6f82;
    background-color: #151d27;
    border-color: #202c3a;
}
QPushButton#primary {
    background-color: #d98236;
    border: 1px solid #f9ae6c;
    color: #10151c;
    font-weight: 700;
    padding: 8px 16px;
}
QPushButton#primary:hover:!disabled {
    background-color: #eea055;
}
QPushButton#primary:disabled {
    background-color: #3a322b;
    border-color: #52453a;
    color: #8c8278;
}
QPushButton#tealAction {
    background-color: #1f5f68;
    border: 1px solid #399ca8;
    color: #eaf9fa;
    font-weight: 600;
    padding: 8px 14px;
}
QPushButton#tealAction:hover:!disabled {
    background-color: #287782;
}
QPushButton#navBtn {
    text-align: left;
    padding: 10px 14px;
    border-radius: 6px;
    border: 1px solid transparent;
    background-color: transparent;
    color: #b8c9d9;
    font-weight: 600;
}
QPushButton#navBtn:hover {
    background-color: #1e2a38;
    color: #ffffff;
}
QPushButton#navBtn:checked {
    background-color: #263547;
    border: 1px solid #f9ae6c;
    color: #f9ae6c;
}
QPushButton#sideToolBtn {
    text-align: left;
    padding: 7px 12px;
    background-color: #1b2532;
    border: 1px solid #2a394b;
    color: #c7d6e4;
    font-size: 9.5pt;
}
QPushButton#sideToolBtn:hover {
    background-color: #243243;
}
QPushButton#slotPill {
    padding: 5px 11px;
    border-radius: 13px;
    background-color: #18222e;
    border: 1px solid #2b3c4f;
    color: #a9bdd0;
}
QPushButton#slotPill:checked {
    background-color: #3a2b1d;
    border: 1px solid #f9ae6c;
    color: #f9ae6c;
    font-weight: 700;
}
QPushButton#fineStepBtn {
    padding: 2px 0px;
    font-weight: 700;
    background-color: #1f2c3b;
}
QLineEdit, QComboBox, QDoubleSpinBox, QPlainTextEdit, QTableWidget, QListWidget {
    background-color: #0e141c;
    border: 1px solid #2c3d50;
    border-radius: 5px;
    padding: 5px 8px;
    color: #eaf0f6;
    selection-background-color: #2b547e;
}
QComboBox::drop-down {
    border: none;
    width: 22px;
}
QHeaderView::section {
    background-color: #18222f;
    color: #b8cadb;
    padding: 5px 8px;
    border: none;
    border-bottom: 1px solid #2a3a4d;
    font-weight: 600;
}
QSlider::groove:horizontal {
    height: 6px;
    background: #202d3c;
    border-radius: 3px;
}
QSlider::sub-page:horizontal {
    background: #2e8a94;
    border-radius: 3px;
}
QSlider::handle:horizontal {
    background: #f9ae6c;
    border: 1px solid #ffd2a6;
    width: 14px;
    margin: -5px 0;
    border-radius: 7px;
}
QStatusBar {
    background-color: #121922;
    color: #9eb2c4;
    border-top: 1px solid #223040;
}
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
        self.resize(1240, 800)

        # ---- 1. 左側 EAI 風格導覽欄 (Sidebar) ----
        sidebar = QFrame()
        sidebar.setObjectName("eaiSidebar")
        sidebar.setFixedWidth(215)
        side_lay = QVBoxLayout(sidebar)
        side_lay.setContentsMargins(14, 16, 14, 14)
        side_lay.setSpacing(6)

        logo = QLabel("WAI")
        logo.setObjectName("brandLogo")
        sub = QLabel(f"WavesAnimation\nImporter  ·  v{VERSION}")
        sub.setObjectName("brandSub")
        side_lay.addWidget(logo)
        side_lay.addWidget(sub)
        side_lay.addSpacing(12)

        self.nav_group = QButtonGroup(self)
        self.nav_group.setExclusive(True)
        nav_items = [
            ("🎭  雙人舞台・生成角色", 0),
            ("📦  動作庫與角色模型", 1),
            ("⚙  物理與系統設定", 2),
        ]
        for label, page_idx in nav_items:
            btn = QPushButton(label)
            btn.setObjectName("navBtn")
            btn.setCheckable(True)
            if page_idx == 0:
                btn.setChecked(True)
            btn.clicked.connect(lambda _=False, idx=page_idx: self.switch_page(idx))
            self.nav_group.addButton(btn, page_idx)
            side_lay.addWidget(btn)

        side_lay.addStretch(1)
        quick_title = QLabel("快捷工具與目錄")
        quick_title.setObjectName("brandSub")
        side_lay.addWidget(quick_title)

        open_mods_btn = QPushButton("📂  開啟 Mods 資料夾")
        open_mods_btn.setObjectName("sideToolBtn")
        open_mods_btn.clicked.connect(self.open_mods_folder)

        open_data_btn = QPushButton("🗂  開啟資料目錄")
        open_data_btn.setObjectName("sideToolBtn")
        open_data_btn.clicked.connect(lambda: QDesktopServices.openUrl(QUrl.fromLocalFile(str(lib.data_dir))))

        pak_side_btn = QPushButton("⚡  從鳴潮直讀角色…")
        pak_side_btn.setObjectName("sideToolBtn")
        pak_side_btn.setToolTip("免 FModel：直接從本機《鳴潮》遊戲封包載入角色模型與原生 BC7 貼圖。")
        pak_side_btn.clicked.connect(self.scan_game_pak_characters)

        skin_side_btn = QPushButton("👗  匯入外部外觀 Mod…")
        skin_side_btn.setObjectName("sideToolBtn")
        skin_side_btn.setToolTip("匯入社群下載的 WWMI 角色外觀 Mod 資料夾或 .zip 壓縮包。")
        skin_side_btn.clicked.connect(self.import_wwmi_mod_character)

        self.setup_button = QPushButton("🔧  首次設定精靈…")
        self.setup_button.setObjectName("sideToolBtn")
        self.setup_button.setToolTip("自動下載 XXMI Launcher、檢查 WWMI 是否裝好、選擇性下載 Blender。")
        self.setup_button.clicked.connect(self.show_setup)

        for b in (open_mods_btn, open_data_btn, pak_side_btn, skin_side_btn, self.setup_button):
            side_lay.addWidget(b)

        # ---- 2. 右側頂部：WWMI 啟動與載入器狀態列 ----
        header_bar = QFrame()
        header_bar.setObjectName("topHeaderBar")
        loader_row = QHBoxLayout(header_bar)
        loader_row.setContentsMargins(14, 8, 14, 8)
        loader_row.setSpacing(8)

        self.loader_status_label = QLabel()
        self.loader_status_label.setWordWrap(True)
        self.refresh_loader_button = QPushButton("重新檢測")
        self.refresh_loader_button.clicked.connect(self.refresh_loader_status)
        self.open_xxmi_button = QPushButton("XXMI 設定")
        self.open_xxmi_button.clicked.connect(self.open_xxmi)
        self.overlay_button = QPushButton("📌 遊戲懸浮面板 (Alt+Num0)")
        self.overlay_button.setObjectName("tealAction")
        self.overlay_button.setToolTip(
            "呼出／收起無邊框置頂半透明控制面板（在遊戲設定「無邊框視窗」時，按 Alt+數字鍵盤0 或 Ctrl+Alt+0 隨時開關）"
        )
        self.overlay_button.clicked.connect(self.toggle_overlay_panel)
        self.launch_game_button = QPushButton("▶ 啟動鳴潮（自動掛載 WWMI）")
        self.launch_game_button.setObjectName("primary")
        self.launch_game_button.setToolTip("像 EAI.Launcher 一樣直接透過 XXMI 無視窗模式啟動《鳴潮》並掛載 WWMI 載入器。")
        self.launch_game_button.clicked.connect(self.launch_game)

        loader_row.addWidget(self.loader_status_label, 1)
        loader_row.addWidget(self.refresh_loader_button)
        loader_row.addWidget(self.open_xxmi_button)
        loader_row.addWidget(self.overlay_button)
        loader_row.addWidget(self.launch_game_button)

        # ---- 3. 分頁內容區 (QStackedWidget) ----
        self.pages = QStackedWidget()

        # [Page 0] EAI 雙人舞台・面前生成
        self.stage_panel = StagePanel(
            lib=self.lib,
            run_job_fn=self.run_job,
            say_fn=self.say,
            error_fn=self.show_error,
            preview_fn=self.preview_character_clip,
            scan_pak_fn=self.scan_game_pak_characters,
            add_wwmi_mod_fn=self.import_wwmi_mod_character,
            sync_library_fn=lambda: self.refresh_table(),
            parent=self,
        )
        self.pages.addWidget(self.stage_panel)

        # [Page 1] 動作庫與角色模型（完整管理頁）
        self.pages.addWidget(self._build_library_page())

        # [Page 2] 物理與系統設定頁
        self.pages.addWidget(self._build_settings_page())

        # ---- 4. 底部常駐日誌與快捷鍵提示（對齊 EAI 啟動與宿主日誌） ----
        log_box = QGroupBox("執行進度與遊戲快捷鍵")
        log_lay = QVBoxLayout(log_box)
        log_lay.setContentsMargins(10, 6, 10, 8)
        log_lay.setSpacing(4)
        keys = QLabel(
            "快捷鍵：<b>Alt+Num0</b>（或 <b>Ctrl+Alt+0</b>）呼出遊戲置頂懸浮面板｜<b>Ctrl+Alt+Insert</b> 第一人稱隱藏主控｜"
            "<b>F10</b> 重載模組｜<b>Alt+Insert</b> 顯示/收起生成角色｜<b>Alt+←/→</b> 切換生成角色｜"
            "<b>Ctrl+Alt+方向鍵</b> 走位｜<b>Ctrl+Alt+PgUp/PgDn</b> 旋轉｜<b>Alt+小鍵盤 1–9</b> 槽位｜<b>Alt+↑/↓</b> 變速｜<b>F7</b> 開關主控動作"
        )
        keys.setObjectName("mutedHint")
        keys.setWordWrap(True)
        self.log = QPlainTextEdit()
        self.log.setReadOnly(True)
        self.log.setPlaceholderText("準備就緒。在「雙人舞台・生成角色」選好面前要生成的角色、動作與站位後，按「套用舞台到遊戲」即可！")
        self.log.setMaximumHeight(105)
        log_lay.addWidget(keys)
        log_lay.addWidget(self.log)

        # ---- 組合主畫面 ----
        right_area = QVBoxLayout()
        right_area.setContentsMargins(12, 10, 12, 8)
        right_area.setSpacing(10)
        right_area.addWidget(header_bar)
        right_area.addWidget(self.pages, 1)
        right_area.addWidget(log_box)
        right_widget = QWidget()
        right_widget.setLayout(right_area)

        root_layout = QHBoxLayout()
        root_layout.setContentsMargins(0, 0, 0, 0)
        root_layout.setSpacing(0)
        root_layout.addWidget(sidebar)
        root_layout.addWidget(right_widget, 1)
        central = QWidget()
        central.setLayout(root_layout)
        self.setCentralWidget(central)

        self.overlay_panel = OverlayPanel(self.stage_panel)
        self.statusBar().showMessage("就緒")
        self.populate_characters(select=lib.settings["character"])
        self.refresh_loader_status()
        self.refresh_table()
        self.refresh_blender_hint()

    def toggle_overlay_panel(self) -> None:
        self.overlay_panel.toggle_overlay()

    def _build_library_page(self) -> QWidget:
        # 左：單角色動畫庫列表
        self.table = QTableWidget(0, 4)
        self.table.setHorizontalHeaderLabels(["名稱", "長度", "來源", "匯入時間"])
        self.table.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.table.setSelectionMode(QAbstractItemView.SingleSelection)
        self.table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.table.verticalHeader().setVisible(False)
        self.table.horizontalHeader().setSectionResizeMode(0, QHeaderView.Stretch)
        self.table.itemSelectionChanged.connect(self.refresh_detail)
        self.table.itemDoubleClicked.connect(lambda _: self.rename())

        self.import_button = QPushButton("批次匯入動作…")
        self.import_button.clicked.connect(self.import_files)
        self.in_place = QCheckBox("原地播放")
        self.in_place.setToolTip("去掉動作裡的水平位移，角色留在原地。走位大的舞蹈建議勾選。")
        self.import_loop = QCheckBox("循環")
        self.import_loop.setChecked(True)
        self.character_box = QComboBox()
        self.character_box.currentIndexChanged.connect(self.change_character)
        self.character_box.setToolTip("每個角色有獨立的骨架換算動畫庫與部位材質設定。")
        self.scan_pak_button = QPushButton("⚡ 從遊戲直讀角色…")
        self.scan_pak_button.clicked.connect(self.scan_game_pak_characters)
        self.add_wwmi_mod_button = QPushButton("👗 匯入外觀 Mod…")
        self.add_wwmi_mod_button.clicked.connect(self.import_wwmi_mod_character)
        self.add_fmodel_button = QPushButton("匯入 .glb…")
        self.add_fmodel_button.clicked.connect(self.import_fmodel_character)

        character_row = QHBoxLayout()
        character_row.addWidget(QLabel("檢視角色"))
        character_row.addWidget(self.character_box, 1)
        character_row.addWidget(self.scan_pak_button)
        character_row.addWidget(self.add_wwmi_mod_button)
        character_row.addWidget(self.add_fmodel_button)

        self.host_label = QLabel("單獨替換時之宿主")
        self.host_box = QComboBox()
        for h in self.lib.hosts():
            self.host_box.addItem(h["name"], h["id"])
        self.host_box.currentIndexChanged.connect(self.change_host)
        self.host_row_widget = QWidget()
        host_row = QHBoxLayout(self.host_row_widget)
        host_row.setContentsMargins(0, 0, 0, 0)
        host_row.addWidget(self.host_label)
        host_row.addWidget(self.host_box, 1)
        self.parts_button = QPushButton("調整模型部位材質…")
        self.parts_button.clicked.connect(self.edit_parts)
        host_row.addWidget(self.parts_button)

        import_row = QHBoxLayout()
        import_row.addWidget(self.import_button)
        import_row.addWidget(self.in_place)
        import_row.addWidget(self.import_loop)
        import_row.addStretch(1)

        self.empty_hint = QLabel("這個角色的動畫庫目前是空的。可按「批次匯入動作…」，或直接在「雙人舞台」選動作自動轉換。")
        self.empty_hint.setWordWrap(True)
        self.empty_hint.setObjectName("mutedHint")

        left = QVBoxLayout()
        left.addLayout(character_row)
        left.addWidget(self.host_row_widget)
        left.addLayout(import_row)
        left.addWidget(self.empty_hint)
        left.addWidget(self.table, 1)
        left_box = QGroupBox("角色模型與專屬動畫庫")
        left_box.setLayout(left)

        # 右：選取的動畫細節（裁剪、槽位、預覽、改名、刪除、單角色部署）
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
        self.slot_box.addItem("不放進槽位", 0)
        for k in range(1, library.body_anim.MAX_SLOTS + 1):
            self.slot_box.addItem(f"槽位 {k}（Alt+小鍵盤 {k}）", k)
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
        trim_row.addWidget(QLabel("裁剪區間：只播放"))
        trim_row.addWidget(self.trim_start, 1)
        trim_row.addWidget(QLabel("到"))
        trim_row.addWidget(self.trim_end, 1)

        slot_row = QHBoxLayout()
        slot_row.addWidget(QLabel("動作槽位"))
        slot_row.addWidget(self.slot_box, 1)

        self.partner_button = QPushButton()
        self.partner_button.clicked.connect(self.edit_partners)
        self.live_place_button = QPushButton("⚡ 免重烘更新站位")
        self.live_place_button.clicked.connect(self.push_live_placement)
        partner_row = QHBoxLayout()
        partner_row.addWidget(self.partner_button, 1)
        partner_row.addWidget(self.live_place_button)

        self.apply_button = QPushButton("套用此角色全部槽位到遊戲")
        self.apply_button.setObjectName("primary")
        self.apply_button.clicked.connect(self.apply)

        self.preview_button = QPushButton("👁 預覽動作…")
        self.preview_button.clicked.connect(self.preview)
        self.rename_button = QPushButton("重新命名")
        self.rename_button.clicked.connect(self.rename)
        self.export_button = QPushButton("另存 JSON…")
        self.export_button.clicked.connect(self.export)
        self.delete_button = QPushButton("刪除")
        self.delete_button.clicked.connect(self.delete)
        manage_row = QHBoxLayout()
        for button in (self.preview_button, self.rename_button, self.export_button, self.delete_button):
            manage_row.addWidget(button)
        manage_row.addStretch(1)

        self.remove_button = QPushButton("從遊戲移除此角色的模組")
        self.remove_button.clicked.connect(self.remove_from_game)

        detail = QVBoxLayout()
        detail.addWidget(self.detail_name)
        detail.addWidget(self.detail_info)
        detail.addWidget(self.loop_check)
        detail.addLayout(trim_row)
        detail.addLayout(slot_row)
        detail.addLayout(partner_row)
        detail.addWidget(self.apply_button)
        detail.addLayout(manage_row)
        detail.addStretch(1)
        detail.addWidget(self.remove_button)
        detail_box = QGroupBox("選取的動畫片段管理")
        detail_box.setLayout(detail)

        splitter = QSplitter()
        splitter.addWidget(left_box)
        splitter.addWidget(detail_box)
        splitter.setStretchFactor(0, 6)
        splitter.setStretchFactor(1, 4)
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.addWidget(splitter)
        return page

    def _build_settings_page(self) -> QWidget:
        lib = self.lib
        phys_box = QGroupBox("二次物理擺動與緩衝區最佳化")
        phys_lay = QVBoxLayout(phys_box)
        phys_lay.setSpacing(10)

        self.chest_check = QCheckBox("胸部跟著動作輕微晃動（自動套用至所有含胸骨與 ZSpring 胸骨之角色）")
        self.chest_check.setChecked(bool(lib.settings.get("chest_physics", True)))
        self.chest_check.clicked.connect(self.save_settings)

        self.hair_check = QCheckBox("頭髮與衣襬跟著動作甩動（含軀幹／手臂／手掌膠囊防穿模碰撞，長動畫首次計算較慢）")
        self.hair_check.setChecked(bool(lib.settings["hair_physics"]))
        self.hair_check.clicked.connect(self.save_settings)

        self.foot_ik_check = QCheckBox("腳底防穿地與水平防滑步雙骨 Leg IK（跨身高 1:1 配對與匯入新動作時自動貼合地面）")
        self.foot_ik_check.setChecked(bool(lib.settings.get("foot_ik", True)))
        self.foot_ik_check.clicked.connect(self.save_settings)

        self.compact_check = QCheckBox("長動畫（>30秒）智慧 15fps 緩衝區瘦身（省 50% 記憶體與載入時間，GPU 自動樞軸正交補幀）")
        self.compact_check.setChecked(bool(lib.settings.get("compact_buffers", True)))
        self.compact_check.clicked.connect(self.save_settings)

        phys_lay.addWidget(self.chest_check)
        phys_lay.addWidget(self.hair_check)
        phys_lay.addWidget(self.foot_ik_check)
        phys_lay.addWidget(self.compact_check)

        paths_box = QGroupBox("外部工具與模組路徑")
        paths_lay = QVBoxLayout(paths_box)
        paths_lay.setSpacing(8)

        self.mods_edit = QLineEdit(lib.settings["wwmi_mods_dir"])
        self.mods_edit.setPlaceholderText("例如 …\\XXMI-Launcher\\WWMI\\Mods")
        self.mods_edit.editingFinished.connect(self.save_settings)
        mods_browse = QPushButton("瀏覽…")
        mods_browse.clicked.connect(self.browse_mods)
        mods_row = QHBoxLayout()
        mods_row.addWidget(self.mods_edit, 1)
        mods_row.addWidget(mods_browse)

        self.blender_edit = QLineEdit(lib.settings["blender_path"])
        self.blender_edit.editingFinished.connect(self.save_settings)
        blender_browse = QPushButton("瀏覽…")
        blender_browse.clicked.connect(self.browse_blender)
        blender_row = QHBoxLayout()
        blender_row.addWidget(self.blender_edit, 1)
        blender_row.addWidget(blender_browse)

        self.game_dir_edit = QLineEdit(lib.settings.get("game_dir", ""))
        self.game_dir_edit.editingFinished.connect(self.save_settings)
        game_browse = QPushButton("瀏覽…")
        game_browse.clicked.connect(self.browse_game_dir)
        game_row = QHBoxLayout()
        game_row.addWidget(self.game_dir_edit, 1)
        game_row.addWidget(game_browse)

        paths_lay.addWidget(QLabel("WWMI Mods 部署資料夾："))
        paths_lay.addLayout(mods_row)
        paths_lay.addWidget(QLabel("《鳴潮》遊戲目錄（Wuthering Waves Game，直讀角色封包用，留空自動偵測）："))
        paths_lay.addLayout(game_row)
        paths_lay.addWidget(QLabel("Blender 執行檔路徑（僅匯入 FBX 時需要，只用 VMD 可留空）："))
        paths_lay.addLayout(blender_row)

        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(12)
        lay.addWidget(phys_box)
        lay.addWidget(paths_box)
        lay.addStretch(1)
        return page

    # ---- 導覽與顯示 -------------------------------------------------------------------------
    def switch_page(self, index: int) -> None:
        self.pages.setCurrentIndex(index)
        btn = self.nav_group.button(index)
        if btn and not btn.isChecked():
            btn.setChecked(True)
        if index == 0:
            self.stage_panel.reload_all()
        elif index == 1:
            self.refresh_table()

    def open_mods_folder(self) -> None:
        mods = self.lib.settings.get("wwmi_mods_dir", "").strip()
        if mods and Path(mods).is_dir():
            QDesktopServices.openUrl(QUrl.fromLocalFile(str(Path(mods))))
        else:
            self.show_error("尚未設定有效的 WWMI Mods 資料夾，請先到「物理與系統設定」或「首次設定精靈」設定。")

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
        self.partner_button.setText("✨ 白名單表格編輯：" + ("、".join(names) if names else "無") + "…")
        self.partner_button.setEnabled(self.worker is None)
        self.live_place_button.setEnabled(self.worker is None and bool(partners))
        clip_id = self.selected_id()
        has = bool(clip_id)
        for widget in (self.apply_button, self.preview_button, self.rename_button, self.export_button,
                       self.delete_button, self.loop_check, self.slot_box, self.trim_start, self.trim_end):
            widget.setEnabled(has and self.worker is None)
        if not has:
            self.detail_name.setText("尚未選取動畫")
            self.detail_info.setText("從左邊的動畫庫選一支動畫片段，或切換至「雙人舞台・生成角色」直接配對。")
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
        gdir = self.lib.resolve_game_dir()
        self.game_dir_edit.setPlaceholderText(f"已自動找到：{gdir}" if gdir else "未偵測到；請選擇含 Client 資料夾的 Wuthering Waves Game 目錄")

    def populate_characters(self, select: str = "") -> None:
        self.character_box.blockSignals(True)
        self.character_box.clear()
        for character in self.lib.characters:
            if not character.get("custom_mesh"):
                tag = " [場上宿主]"
            elif character.get("source_kind") == "wwmi_mod":
                tag = f" [外觀 Mod → {character.get('host', 'yangyang')}]"
            elif character.get("source_kind") == "pak_direct":
                tag = f" [遊戲直讀 → {character.get('host', 'yangyang')}]"
            else:
                tag = f" [自訂模型 → {character.get('host', 'yangyang')}]"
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
        self.stage_panel.setEnabled(not busy)
        if hasattr(self, "overlay_panel"):
            self.overlay_panel.bake_btn.setEnabled(not busy)
        for widget in (self.import_button, self.remove_button, self.character_box, self.add_fmodel_button,
                       self.scan_pak_button, self.add_wwmi_mod_button, self.host_box, self.launch_game_button):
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

    # ---- 動作與角色操作 ---------------------------------------------------------------------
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
            self.stage_panel.reload_all()
            self.say(
                f"已匯入 FModel 角色「{c['name']}」（{info['bones']} 根骨頭、{info['vertices']} 頂點、{info['textures']} 張貼圖）。"
                "現在可在「雙人舞台・生成角色」選單中直接選她生成並指定動作！"
            )
        self.run_job(job, done)

    def import_files(self) -> None:
        dialog = MotionImportDialog(self.lib.available_motions, self.lib.characters, self.lib.settings["character"],
                                    library.body_anim.MAX_SLOTS, self.lib.add_motion_dir, self)
        if dialog.exec() != QDialog.Accepted:
            return
        paths, characters, slot = dialog.paths(), dialog.characters(), dialog.slot()
        if any(p.suffix.lower() == ".fbx" for p in paths) and library.find_blender(self.lib.settings["blender_path"]) is None:
            if download_blender(self.lib, self) is None:
                self.say("沒有 Blender 就無法讀 FBX。可以改匯入 VMD，或在「物理與系統設定」指定 blender.exe 的位置。")
                return
            self.blender_edit.setText(self.lib.settings["blender_path"])
            self.refresh_blender_hint()
        self.import_paths(paths, characters, slot, [])

    def import_paths(self, paths, characters, slot, imported) -> None:
        in_place, loop = self.in_place.isChecked(), self.import_loop.isChecked()
        def job(progress):
            results = []
            for index, path in enumerate(paths):
                progress(f"匯入 {path.name}")
                number = slot + index + len({e["source"] for e in imported}) if slot else 0
                number = number if number <= library.body_anim.MAX_SLOTS else 0
                try:
                    results += self.lib.import_motion_multi(path, characters, in_place=in_place, loop=loop, progress=progress, slot=number)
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
                    self.stage_panel.reload_all()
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
                self.stage_panel.reload_all()
        self.run_job(job, done)

    def apply(self) -> None:
        clip_id = self.selected_id()
        self.save_settings()
        problem = self.lib.mods_dir_problem()
        if problem:
            self.show_error(problem + "\n請在「物理與系統設定」選擇 XXMI Launcher 底下的 WWMI\\Mods 資料夾。")
            return
        # 從單角色動畫庫明確套用某支動畫時，代表要播放該角色的動作
        entry = self.lib.get(clip_id)
        self.lib.set_host_native_pose(entry["character"], False)
        def done(notes):
            self.say("\n".join(notes))
            self.refresh_table(select=clip_id)
            self.stage_panel.reload_all()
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

    def scan_game_pak_characters(self) -> None:
        gdir = self.lib.resolve_game_dir()
        if gdir is None or not gdir.is_dir():
            chosen = QFileDialog.getExistingDirectory(self, "選擇《鳴潮》的 Wuthering Waves Game 資料夾（內含 Client）", "")
            if not chosen:
                return
            cand = Path(chosen)
            if (cand / "Wuthering Waves Game" / "Client").is_dir():
                cand = cand / "Wuthering Waves Game"
            self.game_dir_edit.setText(str(cand))
            self.save_settings()
            gdir = cand
        try:
            found = self.lib.discover_pak_characters(gdir)
        except Exception as error:
            self.show_error(f"讀取遊戲封包失敗：{error}")
            return
        if not found:
            self.show_error(f"在 {gdir} 的封包內找不到角色模型，請確認路徑為含 Client 資料夾的 Wuthering Waves Game 目錄。")
            return
        dlg = PakCharacterDialog(gdir, found, parent=self)
        if dlg.exec() != QDialog.Accepted:
            return
        selected = dlg.selected_items()
        if not selected:
            return
        def done(result):
            imported, failed = result
            select_id = imported[-1]["character"]["id"] if len(imported) == 1 else ""
            self.populate_characters(select=select_id)
            self.refresh_table()
            self.stage_panel.reload_all()
            text = f"已從《鳴潮》遊戲封包直讀載入 {len(imported)} 位角色：" + "、".join(r["character"]["name"] for r in imported)
            if failed:
                text += f"\n{len(failed)} 位失敗：" + "；".join(f"{name}（{why}）" for name, why in failed)
            self.say(text)
        self.run_job(lambda progress: self.lib.import_pak_characters(selected, gdir, progress), done)

    def import_wwmi_mod_character(self) -> None:
        default_dir = self.lib.settings.get("wwmi_mods_dir", "")
        dlg = WwmiModImportDialog(
            characters=self.lib.characters,
            hosts=self.lib.hosts(),
            default_dir=default_dir if Path(default_dir).is_dir() else "",
            guess_fn=wwmi_mod_import.guess_base_character,
            parent=self,
        )
        if dlg.exec() != QDialog.Accepted:
            return
        mod_src = dlg.mod_source()
        base_cid = dlg.base_character_id()
        disp_name = dlg.display_name()
        host_id = dlg.host_id()
        if not mod_src or not base_cid or not disp_name:
            self.show_error("請選擇有效的外觀 Mod 來源、基底角色骨架並輸入顯示名稱。")
            return
        def job(progress):
            return self.lib.import_wwmi_mod_character(
                mod_source=mod_src, base_char_id=base_cid, display_name=disp_name, host_id=host_id, progress=progress
            )
        def done(info):
            c = info["character"]
            self.populate_characters(select=c["id"])
            self.refresh_table()
            self.stage_panel.reload_all()
            self.say(
                f"已匯入外部 WWMI 外觀角色「{c['name']}」（套用 {base_cid} 骨架，{info['vertices']} 頂點、{info['textures']} 張貼圖）。"
                "現在可直接在雙人舞台選擇此外觀生成並套用任何動作！"
            )
        self.run_job(job, done)

    def confirm_export_ok(self, items) -> bool:
        lines, fatal = [], False
        for name, glb_path in items:
            report = fmodel_char.inspect_export(glb_path)
            fatal = fatal or report["fatal"]
            lines += [f"【{name}】{problem}" for problem in report["problems"]]
        if not lines:
            return True
        text = "匯出的資料看起來不完整：\n\n" + "\n".join(lines)
        if fatal:
            self.show_error(text + "\n\n無法匯入此 .glb 模型。")
            return False
        answer = QMessageBox.question(self, APP_TITLE, text + "\n\n仍然要匯入嗎？")
        return answer == QMessageBox.Yes

    def preview_character_clip(self, character_id: str, clip_id: str) -> None:
        entry = self.lib.get(clip_id)
        try:
            skeleton = self.lib.skeleton_of(character_id)
            clip = self.lib.clip_for_bake(clip_id, skeleton)
            trim = self.lib.trim_of(clip_id) if entry.get("trim") else None
            cname = self.lib.character(character_id)["name"]
            PreviewDialog(f"{cname} · {entry['name']}", skeleton, clip, trim, self).exec()
        except Exception as error:
            traceback.print_exc()
            self.show_error(f"無法預覽：{error}")

    def preview(self) -> None:
        clip_id = self.selected_id()
        if not clip_id:
            return
        entry = self.lib.get(clip_id)
        self.preview_character_clip(entry["character"], clip_id)

    def edit_parts(self) -> None:
        cid = self.lib.settings["character"]
        character = self.lib.character(cid)
        dialog = PartsDialog(character["name"], self.lib.parts_of(cid), fmodel_char.PART_KINDS, self)
        if dialog.exec() != QDialog.Accepted:
            return
        changed = self.lib.set_part_kinds(cid, dialog.kinds())
        self.say(f"已更新「{character['name']}」{changed} 塊模型的部位。請重新套用到遊戲，再到遊戲內按 F10。" if changed
                 else "部位沒有變更。")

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
            self.show_error("還沒有可以生成的角色。請先點「⚡ 從遊戲直讀角色」或「👗 匯入外觀 Mod…」載入角色模型。")
            return
        char_meta = self.lib.character(cid)
        dialog = PartnerDialog(char_meta["name"], bool(char_meta.get("custom_mesh")), candidates, self.lib.partners_of(cid), parent=self)
        if dialog.exec() != QDialog.Accepted:
            return
        self.lib.set_partners(cid, dialog.partners())
        self.refresh_detail()
        self.stage_panel.reload_all()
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
        self.stage_panel.reload_all()

    def rename(self) -> None:
        clip_id = self.selected_id()
        if not clip_id or self.worker is not None:
            return
        name, ok = QInputDialog.getText(self, "重新命名", "名稱", text=self.lib.get(clip_id)["name"])
        if ok and name.strip():
            self.say("已改名為「" + self.lib.rename(clip_id, name) + "」。若此動畫已在遊戲中，重新套用後名稱才會更新。")
            self.refresh_table(select=clip_id)
            self.stage_panel.reload_all()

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
            self.stage_panel.reload_all()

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
        self.lib.settings["game_dir"] = self.game_dir_edit.text().strip().strip('"')
        self.lib.settings["blender_path"] = self.blender_edit.text().strip().strip('"')
        self.lib.settings["hair_physics"] = self.hair_check.isChecked()
        self.lib.settings["chest_physics"] = self.chest_check.isChecked()
        self.lib.settings["foot_ik"] = self.foot_ik_check.isChecked()
        self.lib.settings["compact_buffers"] = self.compact_check.isChecked()
        self.lib.save()
        self.refresh_blender_hint()
        self.refresh_loader_status()

    def browse_mods(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "選擇 WWMI 的 Mods 資料夾", self.mods_edit.text())
        if folder:
            self.mods_edit.setText(str(Path(folder)))
            self.save_settings()

    def browse_game_dir(self) -> None:
        start = self.game_dir_edit.text() or str(self.lib.resolve_game_dir() or "")
        folder = QFileDialog.getExistingDirectory(self, "選擇《鳴潮》的 Wuthering Waves Game 資料夾（內含 Client）", start)
        if folder:
            cand = Path(folder)
            if (cand / "Wuthering Waves Game" / "Client").is_dir():
                cand = cand / "Wuthering Waves Game"
            self.game_dir_edit.setText(str(cand))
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
        if hasattr(self, "overlay_panel"):
            self.overlay_panel.hide()
            self.overlay_panel.unregister_hotkeys()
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
    if args.check_downloads:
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
        window.overlay_panel.unregister_hotkeys()
        return 0
    window.show()
    if window.needs_setup():
        QTimer.singleShot(0, window.show_setup)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())

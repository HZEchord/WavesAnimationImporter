"""
遊戲內無邊框置頂半透明懸浮控制面板（外部桌面視窗層，不注入遊戲行程、不碰記憶體）：
在鳴潮設定為「無邊框視窗（Borderless Windowed）」時，於遊戲中按全域熱鍵：
  - Alt + 數字鍵盤 0（避開 WWMI 預設單按 NumPad0 的 Shader Hunting 綠字模式）
  - 或 Ctrl + Alt + 0（無獨立數字鍵盤的筆電／短鍵盤通用）
即可隨時呼出／收起此置頂面板，免切出遊戲直接調整：
  1. 第一人稱零遮擋（隱藏主控網格與武器，保留面前生成角色）
  2. 生成角色開關、角色模型切換、主控內建互動姿勢／動作切換
  3. 往前／往右／高度／朝向滑桿（自動 0.01 秒即時寫入 SpawnConfig.ini）與一鍵重新烘焙
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes
import sys
from typing import Callable, Optional

from PySide6.QtCore import QAbstractNativeEventFilter, QPoint, QTimer, Qt
from PySide6.QtGui import QGuiApplication
from PySide6.QtWidgets import (
    QApplication, QCheckBox, QComboBox, QFrame, QGridLayout, QHBoxLayout,
    QLabel, QPushButton, QVBoxLayout, QWidget,
)

import group_bake
from stage_panel import FineStepSlider, StagePanel


WM_HOTKEY = 0x0312
MOD_ALT = 0x0001
MOD_CONTROL = 0x0002
MOD_NOREPEAT = 0x4000
VK_NUMPAD0 = 0x60
VK_0 = 0x30

HOTKEY_ID_ALT_NUM0 = 0x5741
HOTKEY_ID_CTRL_ALT_0 = 0x5742


class _WinHotkeyFilter(QAbstractNativeEventFilter):
    """攔截 Windows 訊息佇列中的 WM_HOTKEY（無需 HWND 視窗焦點即可全域觸發）。"""

    def __init__(self, callback: Callable[[], None]):
        super().__init__()
        self._callback = callback

    def nativeEventFilter(self, event_type, message):
        if event_type in (b"windows_generic_MSG", "windows_generic_MSG") and message:
            try:
                msg = wintypes.MSG.from_address(int(message))
                if msg.message == WM_HOTKEY and msg.wParam in (HOTKEY_ID_ALT_NUM0, HOTKEY_ID_CTRL_ALT_0):
                    self._callback()
                    return True, 0
            except Exception:
                pass
        return False, 0


OVERLAY_QSS = """
QWidget#overlayRoot {
    background-color: rgba(13, 20, 30, 236);
    border: 1px solid #385576;
    border-radius: 10px;
    color: #e6eef7;
    font-family: "Microsoft JhengHei UI", "Segoe UI", sans-serif;
    font-size: 9.5pt;
}
QFrame#overlayHeader {
    background-color: rgba(23, 35, 51, 245);
    border-top-left-radius: 9px;
    border-top-right-radius: 9px;
    border-bottom: 1px solid #2d445e;
}
QLabel#overlayTitle {
    color: #7cc0ff;
    font-weight: 700;
    font-size: 10pt;
}
QLabel#overlayStatus {
    color: #9bb3cb;
    font-size: 8.5pt;
}
QComboBox, QDoubleSpinBox {
    background-color: #0e1622;
    border: 1px solid #2e435c;
    border-radius: 5px;
    padding: 3px 6px;
    color: #e6eef7;
}
QPushButton {
    background-color: #1c2b3d;
    border: 1px solid #324a66;
    border-radius: 5px;
    padding: 4px 8px;
    color: #e6eef7;
}
QPushButton:hover {
    background-color: #273c54;
    border-color: #4f79a8;
}
QPushButton#overlayPrimary {
    background-color: #1f6feb;
    border-color: #388bfd;
    color: #ffffff;
    font-weight: 700;
}
QPushButton#overlayPrimary:hover {
    background-color: #388bfd;
}
QPushButton#overlayTeal {
    background-color: #165b63;
    border-color: #258d99;
    color: #e8fcff;
    font-weight: 600;
}
QPushButton#overlayTeal:hover {
    background-color: #1d7580;
}
QPushButton#overlayWinBtn {
    background-color: transparent;
    border: none;
    color: #a9c1d9;
    font-weight: 700;
    padding: 2px 7px;
}
QPushButton#overlayWinBtn:hover {
    background-color: #2c4159;
    color: #ffffff;
}
"""


class OverlayPanel(QWidget):
    """無邊框置頂遊戲懸浮控制面板，與 StagePanel 雙向同步。"""

    def __init__(self, stage_panel: StagePanel, parent: Optional[QWidget] = None):
        super().__init__(
            parent,
            Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint,
        )
        self.stage = stage_panel
        self.lib = stage_panel.lib
        self._syncing = False
        self._collapsed = False
        self._drag_offset: Optional[QPoint] = None
        self._registered_hotkey_ids: list[int] = []
        self._hotkey_filter: Optional[_WinHotkeyFilter] = None

        self.setAttribute(Qt.WA_TranslucentBackground, True)
        self.setFixedWidth(440)

        self._live_timer = QTimer(self)
        self._live_timer.setSingleShot(True)
        self._live_timer.setInterval(90)
        self._live_timer.timeout.connect(self._auto_write_spawn_config)

        self._build_ui()
        self.stage.bgmStateChanged.connect(self._refresh_bgm_row)
        self.register_hotkeys()
        app = QApplication.instance()
        if app is not None:
            app.aboutToQuit.connect(self.unregister_hotkeys)
            app.aboutToQuit.connect(self.stage.stop_bgm_playback)

    def _build_ui(self) -> None:
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)

        self.card = QFrame(self)
        self.card.setObjectName("overlayRoot")
        self.card.setStyleSheet(OVERLAY_QSS)
        outer.addWidget(self.card)

        root = QVBoxLayout(self.card)
        root.setContentsMargins(0, 0, 0, 10)
        root.setSpacing(8)

        # ---- 可拖曳標題列 ----
        self.header = QFrame()
        self.header.setObjectName("overlayHeader")
        self.header.setCursor(Qt.SizeAllCursor)
        h_lay = QHBoxLayout(self.header)
        h_lay.setContentsMargins(12, 7, 8, 7)
        h_lay.setSpacing(6)

        title = QLabel("📌 WAI 遊戲懸浮面板  (Alt+Num0 / Ctrl+Alt+0)")
        title.setObjectName("overlayTitle")

        self.opacity_btn = QPushButton("透")
        self.opacity_btn.setObjectName("overlayWinBtn")
        self.opacity_btn.setToolTip("切換面板半透明度（78% / 95%）")
        self.opacity_btn.clicked.connect(self._toggle_opacity)

        self.collapse_btn = QPushButton("—")
        self.collapse_btn.setObjectName("overlayWinBtn")
        self.collapse_btn.setToolTip("摺疊／展開控制區")
        self.collapse_btn.clicked.connect(self._toggle_collapse)

        close_btn = QPushButton("✕")
        close_btn.setObjectName("overlayWinBtn")
        close_btn.setToolTip("隱藏懸浮面板（隨時按 Alt+Num0 或 Ctrl+Alt+0 再次呼出）")
        close_btn.clicked.connect(self.hide)

        h_lay.addWidget(title, 1)
        h_lay.addWidget(self.opacity_btn)
        h_lay.addWidget(self.collapse_btn)
        h_lay.addWidget(close_btn)
        root.addWidget(self.header)

        # ---- 主控制內容區 ----
        self.body = QWidget()
        b_lay = QVBoxLayout(self.body)
        b_lay.setContentsMargins(12, 2, 12, 0)
        b_lay.setSpacing(7)

        # 1) 第一人稱零遮擋 + 生成開關
        toggles_row = QHBoxLayout()
        toggles_row.setSpacing(10)
        self.hide_host_check = QCheckBox("👁 隱藏主控（第一人稱貼臉）")
        self.hide_host_check.setToolTip("隱藏場上主控自己的身體與武器（遊戲內快捷鍵 Ctrl+Alt+Insert），鏡頭貼近生成角色完全不穿模遮擋！")
        self.hide_host_check.toggled.connect(self._on_hide_host_toggled)

        self.spawn_en_check = QCheckBox("✨ 顯示生成角色")
        self.spawn_en_check.setToolTip("開關面前生成的角色（遊戲內快捷鍵 Alt+Insert）")
        self.spawn_en_check.toggled.connect(self._on_spawn_enabled_toggled)

        toggles_row.addWidget(self.hide_host_check)
        toggles_row.addWidget(self.spawn_en_check)
        b_lay.addLayout(toggles_row)

        # 2) 主控互動姿勢與生成角色／動作快選
        grid = QGridLayout()
        grid.setHorizontalSpacing(6)
        grid.setVerticalSpacing(6)

        grid.addWidget(QLabel("主控姿勢："), 0, 0)
        self.host_motion_combo = QComboBox()
        self.host_motion_combo.currentIndexChanged.connect(self._on_host_motion_changed)
        grid.addWidget(self.host_motion_combo, 0, 1, 1, 2)

        grid.addWidget(QLabel("生成欄位："), 1, 0)
        self.slot_idx_combo = QComboBox()
        for i in range(group_bake.MAX_PARTNERS):
            self.slot_idx_combo.addItem(f"欄位 #{i + 1}", i)
        self.slot_idx_combo.currentIndexChanged.connect(self._on_partner_tab_changed)
        grid.addWidget(self.slot_idx_combo, 1, 1)

        self.char_combo = QComboBox()
        self.char_combo.setMaxVisibleItems(18)
        self.char_combo.currentIndexChanged.connect(self._on_char_changed)
        grid.addWidget(self.char_combo, 1, 2)

        grid.addWidget(QLabel("角色動作："), 2, 0)
        self.motion_combo = QComboBox()
        self.motion_combo.setMaxVisibleItems(18)
        self.motion_combo.currentIndexChanged.connect(self._on_motion_changed)
        grid.addWidget(self.motion_combo, 2, 1, 1, 2)
        grid.setColumnStretch(2, 1)
        b_lay.addLayout(grid)

        # 3) 四軸微調滑桿
        self.fwd_slider = FineStepSlider("往前距離", -500.0, 500.0, 5.0, 120.0, decimals=1, suffix=" cm")
        self.right_slider = FineStepSlider("往右偏移", -500.0, 500.0, 5.0, 0.0, decimals=1, suffix=" cm")
        self.up_slider = FineStepSlider("上下高度", -200.0, 200.0, 2.0, 0.0, decimals=1, suffix=" cm")
        self.yaw_slider = FineStepSlider("面對朝向", -180.0, 180.0, 15.0, 180.0, decimals=0, suffix="°")
        for s in (self.fwd_slider, self.right_slider, self.up_slider, self.yaw_slider):
            s.valueChanged.connect(self._on_slider_changed)
            b_lay.addWidget(s)

        # 快速站位預設列
        preset_row = QHBoxLayout()
        preset_row.setSpacing(5)
        for lbl, vals in (
            ("面對面 120", (0.0, 120.0, 0.0, 180.0)),
            ("貼近互動 48", (0.0, 48.0, 0.0, 180.0)),
            ("背後環抱 44", (0.0, 44.0, 0.0, 0.0)),
            ("右側並肩 42", (42.0, 6.0, 0.0, 0.0)),
        ):
            btn = QPushButton(lbl)
            btn.clicked.connect(lambda _=False, v=vals: self._apply_preset(*v))
            preset_row.addWidget(btn)
        b_lay.addLayout(preset_row)

        # 3.5) 舞蹈 BGM 快捷播放列
        bgm_bar = QHBoxLayout()
        bgm_bar.setSpacing(5)
        self.bgm_info_label = QLabel("🎵 BGM：未綁定")
        self.bgm_info_label.setObjectName("overlayStatus")
        self.bgm_play_btn = QPushButton("▶")
        self.bgm_play_btn.setFixedWidth(34)
        self.bgm_play_btn.setToolTip("播放／暫停目前動作綁定的音樂（遊戲內 F7）")
        self.bgm_play_btn.clicked.connect(self.stage.toggle_bgm_playback)
        self.bgm_restart_btn = QPushButton("⏮")
        self.bgm_restart_btn.setFixedWidth(34)
        self.bgm_restart_btn.setToolTip("從 0:00 重頭播放音樂（遊戲內 F5）")
        self.bgm_restart_btn.clicked.connect(self.stage.restart_bgm_playback)
        self.bgm_stop_btn = QPushButton("■")
        self.bgm_stop_btn.setFixedWidth(34)
        self.bgm_stop_btn.setToolTip("停止音樂")
        self.bgm_stop_btn.clicked.connect(self.stage.stop_bgm_playback)
        bgm_bar.addWidget(self.bgm_info_label, 1)
        bgm_bar.addWidget(self.bgm_play_btn)
        bgm_bar.addWidget(self.bgm_restart_btn)
        bgm_bar.addWidget(self.bgm_stop_btn)
        b_lay.addLayout(bgm_bar)

        # 4) 執行按鈕列
        act_row = QHBoxLayout()
        act_row.setSpacing(6)
        self.live_btn = QPushButton("⚡ 寫入站位 (按 F10)")
        self.live_btn.setObjectName("overlayTeal")
        self.live_btn.clicked.connect(self._push_live_now)

        self.bake_btn = QPushButton("🚀 套用角色／動作變更")
        self.bake_btn.setObjectName("overlayPrimary")
        self.bake_btn.clicked.connect(self._trigger_bake)

        act_row.addWidget(self.live_btn)
        act_row.addWidget(self.bake_btn, 1)
        b_lay.addLayout(act_row)

        self.status_label = QLabel("提示：遊戲設「無邊框視窗」即可置頂顯示；站位變動自動寫入，遊戲內按 F10 載入。")
        self.status_label.setObjectName("overlayStatus")
        self.status_label.setWordWrap(True)
        b_lay.addWidget(self.status_label)

        root.addWidget(self.body)

    # ------------------------------------------------------------------
    # 全域熱鍵註冊／釋放（Alt+NumPad0 與 Ctrl+Alt+0）
    # ------------------------------------------------------------------
    def register_hotkeys(self) -> bool:
        if sys.platform != "win32" or self._registered_hotkey_ids:
            return bool(self._registered_hotkey_ids)
        app = QApplication.instance()
        if app is None:
            return False
        try:
            user32 = ctypes.windll.user32
            combos = [
                (HOTKEY_ID_ALT_NUM0, MOD_ALT | MOD_NOREPEAT, VK_NUMPAD0),
                (HOTKEY_ID_CTRL_ALT_0, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_0),
            ]
            for hk_id, mods, vk in combos:
                if user32.RegisterHotKey(None, hk_id, mods, vk):
                    self._registered_hotkey_ids.append(hk_id)
            if self._registered_hotkey_ids and self._hotkey_filter is None:
                self._hotkey_filter = _WinHotkeyFilter(self.toggle_overlay)
                app.installNativeEventFilter(self._hotkey_filter)
        except Exception:
            pass
        return bool(self._registered_hotkey_ids)

    def unregister_hotkeys(self) -> None:
        if sys.platform == "win32" and self._registered_hotkey_ids:
            try:
                user32 = ctypes.windll.user32
                for hk_id in self._registered_hotkey_ids:
                    user32.UnregisterHotKey(None, hk_id)
            except Exception:
                pass
            self._registered_hotkey_ids.clear()
        app = QApplication.instance()
        if app is not None and self._hotkey_filter is not None:
            app.removeNativeEventFilter(self._hotkey_filter)
            self._hotkey_filter = None

    def toggle_overlay(self) -> None:
        if self.isVisible():
            self.hide()
        else:
            self.show_overlay()

    def show_overlay(self) -> None:
        self.sync_from_stage()
        if self.pos().x() <= 0 and self.pos().y() <= 0:
            screen = QGuiApplication.primaryScreen()
            if screen is not None:
                geo = screen.availableGeometry()
                self.move(geo.right() - self.width() - 28, geo.top() + 72)
        self.show()
        self.raise_()

    # ------------------------------------------------------------------
    # 視窗拖曳、摺疊與透明度
    # ------------------------------------------------------------------
    def mousePressEvent(self, event):
        if event.button() == Qt.LeftButton and self.header.geometry().contains(event.position().toPoint()):
            self._drag_offset = event.globalPosition().toPoint() - self.frameGeometry().topLeft()
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event):
        if self._drag_offset is not None and (event.buttons() & Qt.LeftButton):
            self.move(event.globalPosition().toPoint() - self._drag_offset)
            event.accept()
            return
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event):
        self._drag_offset = None
        super().mouseReleaseEvent(event)

    def _toggle_opacity(self) -> None:
        low = self.windowOpacity() > 0.88
        self.setWindowOpacity(0.78 if low else 0.98)

    def _toggle_collapse(self) -> None:
        self._collapsed = not self._collapsed
        self.body.setVisible(not self._collapsed)
        self.collapse_btn.setText("□" if self._collapsed else "—")
        self.adjustSize()

    # ------------------------------------------------------------------
    # 與 StagePanel 雙向狀態同步
    # ------------------------------------------------------------------
    def sync_from_stage(self) -> None:
        self._syncing = True
        try:
            self.hide_host_check.setChecked(bool(self.lib.settings.get("hide_host", False)))
            self.spawn_en_check.setChecked(bool(self.lib.settings.get("spawn_enabled", True)))

            # 同步主控動作選單
            self.host_motion_combo.clear()
            for i in range(self.stage.host_motion_combo.count()):
                self.host_motion_combo.addItem(
                    self.stage.host_motion_combo.itemText(i),
                    self.stage.host_motion_combo.itemData(i),
                )
            self.host_motion_combo.setCurrentIndex(self.stage.host_motion_combo.currentIndex())

            # 同步欄位 #1..#6
            for i in range(group_bake.MAX_PARTNERS):
                self.slot_idx_combo.setItemText(i, self.stage.partner_tab_buttons[i].text())
            self.slot_idx_combo.setCurrentIndex(self.stage._active_partner_idx)

            # 同步角色選單（顯示完整候選，不受關鍵字過濾限制）
            host_id = self.stage.current_host_id()
            active = self.stage._draft_partners[self.stage._active_partner_idx]
            sel_cid = active["character"] if active else ""
            self.char_combo.clear()
            self.char_combo.addItem("（無 — 不生成）", "")
            for c in self.lib.partner_candidates(host_id):
                self.char_combo.addItem(c["name"], c["id"])
            self.char_combo.setCurrentIndex(max(0, self.char_combo.findData(sel_cid)))

            # 同步動作選單
            self.motion_combo.clear()
            for i in range(self.stage.partner_motion_combo.count()):
                self.motion_combo.addItem(
                    self.stage.partner_motion_combo.itemText(i),
                    self.stage.partner_motion_combo.itemData(i),
                )
            self.motion_combo.setCurrentIndex(self.stage.partner_motion_combo.currentIndex())

            has_char = bool(sel_cid)
            self.motion_combo.setEnabled(has_char)
            for s, src in (
                (self.fwd_slider, self.stage.fwd_slider),
                (self.right_slider, self.stage.right_slider),
                (self.up_slider, self.stage.up_slider),
                (self.yaw_slider, self.stage.yaw_slider),
            ):
                s.setEnabled(has_char)
                s.setValue(src.value(), emit=False)
            self._refresh_bgm_row()
        finally:
            self._syncing = False

    def _refresh_bgm_row(self) -> None:
        bgm_path, _ = self.stage.current_bound_bgm()
        cur = bgm_path or self.stage.bgm_player.current_path
        playing = self.stage.bgm_player.is_playing()
        self.bgm_info_label.setText(f"🎵 BGM：{cur.name}" if cur else "🎵 BGM：未綁定")
        self.bgm_play_btn.setText("⏸" if playing else "▶")
        self.bgm_play_btn.setEnabled(cur is not None)
        self.bgm_restart_btn.setEnabled(cur is not None)
        self.bgm_stop_btn.setEnabled(cur is not None and (playing or self.stage.bgm_player.is_paused()))

    def _on_hide_host_toggled(self, checked: bool) -> None:
        if self._syncing:
            return
        self.lib.settings["hide_host"] = bool(checked)
        self.lib.save()
        if hasattr(self.stage, "hide_host_check"):
            self.stage._loading = True
            self.stage.hide_host_check.setChecked(checked)
            self.stage._loading = False
            self.stage._update_summary_and_map()
        self._live_timer.start()

    def _on_spawn_enabled_toggled(self, checked: bool) -> None:
        if self._syncing:
            return
        self.lib.settings["spawn_enabled"] = bool(checked)
        self.lib.save()
        self._live_timer.start()

    def _on_host_motion_changed(self) -> None:
        if self._syncing:
            return
        tok = self.host_motion_combo.currentData()
        idx = self.stage.host_motion_combo.findData(tok)
        if idx >= 0:
            self.stage.host_motion_combo.setCurrentIndex(idx)
            self.sync_from_stage()
            self.status_label.setText("已切換主控姿勢，請點「🚀 套用角色／動作變更」重新烘焙後於遊戲按 F10。")

    def _on_partner_tab_changed(self) -> None:
        if self._syncing:
            return
        idx = int(self.slot_idx_combo.currentData() or 0)
        self.stage._select_partner_tab(idx)
        self.sync_from_stage()

    def _on_char_changed(self) -> None:
        if self._syncing:
            return
        cid = self.char_combo.currentData() or ""
        if self.stage.char_filter_edit.text():
            self.stage.char_filter_edit.clear()
        idx = self.stage.partner_char_combo.findData(cid)
        if idx >= 0:
            self.stage.partner_char_combo.setCurrentIndex(idx)
        self.sync_from_stage()
        self.status_label.setText("已變更生成角色模型，請點「🚀 套用角色／動作變更」烘焙部署後按 F10。")

    def _on_motion_changed(self) -> None:
        if self._syncing:
            return
        tok = self.motion_combo.currentData()
        idx = self.stage.partner_motion_combo.findData(tok)
        if idx >= 0:
            self.stage.partner_motion_combo.setCurrentIndex(idx)
        self.sync_from_stage()
        self.status_label.setText("已變更角色動作，請點「🚀 套用角色／動作變更」烘焙部署後按 F10。")

    def _on_slider_changed(self, _val: float = 0.0) -> None:
        if self._syncing:
            return
        self.stage.fwd_slider.setValue(self.fwd_slider.value(), emit=False)
        self.stage.right_slider.setValue(self.right_slider.value(), emit=False)
        self.stage.up_slider.setValue(self.up_slider.value(), emit=False)
        self.stage.yaw_slider.setValue(self.yaw_slider.value(), emit=False)
        self.stage._on_pose_slider_changed()
        self._live_timer.start()

    def _apply_preset(self, r: float, f: float, u: float, y: float) -> None:
        self.stage._apply_pose_preset(r, f, u, y)
        self.sync_from_stage()
        self._live_timer.start()

    def _auto_write_spawn_config(self) -> None:
        self.stage._commit_draft_partners_to_settings()
        try:
            self.lib.update_spawn_config_live(self.stage.current_host_id())
            self.status_label.setText("✅ 已即時寫入 SpawnConfig.ini（0.01 秒免重烘；在遊戲內按 F10 立即生效）。")
        except Exception:
            self.status_label.setText("已更新舞台站位設定（首次部署或換角色請點「🚀 套用角色／動作變更」）。")

    def _push_live_now(self) -> None:
        self.stage.push_live_placement()
        self._auto_write_spawn_config()

    def _trigger_bake(self) -> None:
        self.status_label.setText("⏳ 正在背景轉換動作與烘焙模組，完成後於遊戲內按 F10 重新載入…")
        self.stage.apply_stage()

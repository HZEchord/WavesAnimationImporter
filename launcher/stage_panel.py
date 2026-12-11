"""EAI 風格「雙人舞台・面前生成」主面板。

參考 EndfieldAnimationImporter (EAI) 的互動角色列 (#actorBar)、配角／主控校準區與微調滑桿 (.fine-step)：
  1. 選場上主控角色（預設：漂泊者・男），可讓主控「保持遊戲原本動作／自由走動」或播放指定動作。
  2. 從下拉選單任選一位已有模型的角色（支援關鍵字即時篩選與最多 6 位同框／輪播欄位）生成在面前。
  3. 直接在同一個畫面用選單決定生成角色的動作（若該角色尚未轉過該支動作，套用或預覽時自動轉換骨架）。
  4. 以 EAI 式「− / 滑桿 / + / 數值」與互動式 2D 俯視站位雷達圖（滑鼠拖曳移位、滾輪旋轉）決定位置與朝向。
"""
from __future__ import annotations

import math
from pathlib import Path
from typing import Callable, Dict, List, Optional

from PySide6.QtCore import QPointF, QRectF, Qt, Signal
from PySide6.QtGui import QBrush, QColor, QFont, QPainter, QPainterPath, QPen, QPolygonF
from PySide6.QtWidgets import (
    QButtonGroup, QCheckBox, QComboBox, QDoubleSpinBox, QFileDialog, QFrame,
    QGridLayout, QGroupBox, QHBoxLayout, QInputDialog, QLabel, QLineEdit,
    QPushButton, QSlider, QVBoxLayout, QWidget,
)

import bgm_player
import body_anim
import group_bake
import library
import paired_interaction
import preview_dialog


class FineStepSlider(QWidget):
    """對齊 EAI ui/index.html 的 .fine-step 控制列：標題 + [−] + 滑桿 + [+] + 數值輸入框。"""

    valueChanged = Signal(float)

    def __init__(self, label: str, minimum: float, maximum: float, step: float,
                 initial: float = 0.0, decimals: int = 1, suffix: str = " cm", parent=None):
        super().__init__(parent)
        self._scale = 10 ** decimals
        self._step = step
        self._updating = False

        title = QLabel(label)
        title.setMinimumWidth(82)

        self.minus_btn = QPushButton("−")
        self.minus_btn.setObjectName("fineStepBtn")
        self.minus_btn.setFixedWidth(28)
        self.minus_btn.setToolTip(f"{-step:g}{suffix}")
        self.minus_btn.clicked.connect(lambda: self.setValue(self.value() - self._step, emit=True))

        self.slider = QSlider(Qt.Horizontal)
        self.slider.setRange(int(round(minimum * self._scale)), int(round(maximum * self._scale)))
        self.slider.setSingleStep(max(1, int(round(step * self._scale))))
        self.slider.setPageStep(max(1, int(round(step * 2 * self._scale))))
        self.slider.valueChanged.connect(self._on_slider)

        self.plus_btn = QPushButton("+")
        self.plus_btn.setObjectName("fineStepBtn")
        self.plus_btn.setFixedWidth(28)
        self.plus_btn.setToolTip(f"+{step:g}{suffix}")
        self.plus_btn.clicked.connect(lambda: self.setValue(self.value() + self._step, emit=True))

        self.spin = QDoubleSpinBox()
        self.spin.setDecimals(decimals)
        self.spin.setRange(minimum, maximum)
        self.spin.setSingleStep(step)
        self.spin.setSuffix(suffix)
        self.spin.setFixedWidth(110)
        self.spin.valueChanged.connect(self._on_spin)

        row = QHBoxLayout(self)
        row.setContentsMargins(0, 2, 0, 2)
        row.setSpacing(6)
        row.addWidget(title)
        row.addWidget(self.minus_btn)
        row.addWidget(self.slider, 1)
        row.addWidget(self.plus_btn)
        row.addWidget(self.spin)
        self.setValue(initial, emit=False)

    def value(self) -> float:
        return float(self.spin.value())

    def setValue(self, val: float, emit: bool = False) -> None:
        clamped = max(self.spin.minimum(), min(self.spin.maximum(), float(val)))
        self._updating = True
        self.spin.setValue(clamped)
        self.slider.setValue(int(round(clamped * self._scale)))
        self._updating = False
        if emit:
            self.valueChanged.emit(self.value())

    def _on_slider(self, raw: int) -> None:
        if self._updating:
            return
        self._updating = True
        self.spin.setValue(raw / self._scale)
        self._updating = False
        self.valueChanged.emit(self.value())

    def _on_spin(self, val: float) -> None:
        if self._updating:
            return
        self._updating = True
        self.slider.setValue(int(round(val * self._scale)))
        self._updating = False
        self.valueChanged.emit(self.value())


class StageMapWidget(QWidget):
    """俯視 2D 舞台站位雷達圖：中心為主控（面向正上方 +Forward），滑鼠拖曳可移動生成角色、滾輪旋轉朝向。"""

    positionDragged = Signal(float, float)   # (right_cm, forward_cm)
    yawScrolled = Signal(float)              # new yaw_deg
    actorClicked = Signal(int)               # partner slot index 0..5

    RANGE_CM = 260.0

    def __init__(self, parent=None):
        super().__init__(parent)
        self.host_name = "漂泊者（男）"
        self.actors: List[Optional[dict]] = [None] * group_bake.MAX_PARTNERS
        self.active_index = 0
        self._dragging = False
        self.setMinimumSize(250, 230)
        self.setCursor(Qt.CrossCursor)
        self.setToolTip("滑鼠左鍵拖曳可調整目前生成角色的前後／左右位置；滾輪可旋轉角色朝向（每格 15°）。")

    def set_state(self, host_name: str, actors: List[Optional[dict]], active_index: int) -> None:
        self.host_name = host_name
        self.actors = list(actors)
        self.active_index = active_index
        self.update()

    def _scale_and_origin(self):
        w, h = self.width(), self.height()
        # 主控放在偏下方 (50%, 68%)，讓前方 (+forward) 擁有更寬敞的視野空間
        cx, cy = w * 0.5, h * 0.66
        px_per_cm = min(w, h) / (self.RANGE_CM * 1.45)
        return cx, cy, px_per_cm

    def _cm_to_px(self, right_cm: float, forward_cm: float) -> QPointF:
        cx, cy, s = self._scale_and_origin()
        return QPointF(cx + right_cm * s, cy - forward_cm * s)

    def _px_to_cm(self, pt: QPointF):
        cx, cy, s = self._scale_and_origin()
        right = round((pt.x() - cx) / max(s, 1e-6), 1)
        forward = round((cy - pt.y()) / max(s, 1e-6), 1)
        return right, forward

    def mousePressEvent(self, event):
        if event.button() != Qt.LeftButton:
            return
        pos = event.position()
        # 先檢查是否點到其他已啟用的生成角色圓點
        for idx, actor in enumerate(self.actors):
            if not actor or not actor.get("character"):
                continue
            pt = self._cm_to_px(actor["right"], actor["forward"])
            if math.hypot(pos.x() - pt.x(), pos.y() - pt.y()) <= 15.0:
                if idx != self.active_index:
                    self.actorClicked.emit(idx)
                self._dragging = True
                return
        self._dragging = True
        actor = self.actors[self.active_index]
        if actor and actor.get("character") and actor.get("mode") != "alternate":
            r, f = self._px_to_cm(pos)
            self.positionDragged.emit(r, f)

    def mouseMoveEvent(self, event):
        if not self._dragging:
            return
        actor = self.actors[self.active_index]
        if actor and actor.get("character") and actor.get("mode") != "alternate":
            r, f = self._px_to_cm(event.position())
            self.positionDragged.emit(r, f)

    def mouseReleaseEvent(self, event):
        self._dragging = False

    def wheelEvent(self, event):
        actor = self.actors[self.active_index]
        if not actor or not actor.get("character") or actor.get("mode") == "alternate":
            return
        steps = 1 if event.angleDelta().y() > 0 else -1
        yaw = float(actor.get("yaw", 180.0)) + steps * 15.0
        while yaw > 180.0:
            yaw -= 360.0
        while yaw < -180.0:
            yaw += 360.0
        self.yawScrolled.emit(yaw)

    def _draw_facing_marker(self, painter: QPainter, center: QPointF, yaw_deg: float,
                            color: QColor, radius: float, filled: bool = True) -> None:
        # yaw = 0 為朝上 (+Forward)，+90 為朝左 (+X) 或依遊戲定義：在 BodyPoseOverride.hlsl 中 yaw 正值為逆時針 (+X 左方)
        rad = math.radians(yaw_deg)
        dx = -math.sin(rad)
        dy = -math.cos(rad)
        tip = QPointF(center.x() + dx * (radius + 10.0), center.y() + dy * (radius + 10.0))
        left = QPointF(center.x() + dx * (radius + 1.0) - dy * 5.0, center.y() + dy * (radius + 1.0) + dx * 5.0)
        right = QPointF(center.x() + dx * (radius + 1.0) + dy * 5.0, center.y() + dy * (radius + 1.0) - dx * 5.0)

        painter.setPen(QPen(color, 2.0))
        painter.setBrush(QBrush(color if filled else QColor(20, 28, 38)))
        painter.drawEllipse(center, radius, radius)
        painter.setBrush(QBrush(color))
        painter.drawPolygon(QPolygonF([tip, left, right]))

    def paintEvent(self, event):
        painter = QPainter(self)
        painter.setRenderHint(QPainter.Antialiasing)
        rect = QRectF(0.5, 0.5, self.width() - 1.0, self.height() - 1.0)
        path = QPainterPath()
        path.addRoundedRect(rect, 8.0, 8.0)
        painter.fillPath(path, QColor(15, 22, 31))
        painter.setPen(QPen(QColor(45, 59, 77), 1.0))
        painter.drawPath(path)

        cx, cy, s = self._scale_and_origin()

        # 50cm 格線與 100cm / 200cm 距離環
        grid_pen = QPen(QColor(27, 38, 52), 1.0)
        painter.setPen(grid_pen)
        step_px = 50.0 * s
        if step_px >= 12.0:
            k = -10
            while k <= 10:
                gx = cx + k * step_px
                gy = cy + k * step_px
                if 2 < gx < self.width() - 2:
                    painter.drawLine(QPointF(gx, 4), QPointF(gx, self.height() - 4))
                if 2 < gy < self.height() - 2:
                    painter.drawLine(QPointF(4, gy), QPointF(self.width() - 4, gy))
                k += 1

        ring_pen = QPen(QColor(38, 54, 72), 1.0, Qt.DashLine)
        painter.setPen(ring_pen)
        for dist_cm in (100.0, 200.0):
            r_px = dist_cm * s
            painter.drawEllipse(QPointF(cx, cy), r_px, r_px)

        # 十字基準線
        axis_pen = QPen(QColor(52, 71, 94), 1.2)
        painter.setPen(axis_pen)
        painter.drawLine(QPointF(cx, 6), QPointF(cx, self.height() - 6))
        painter.drawLine(QPointF(6, cy), QPointF(self.width() - 6, cy))

        small_font = QFont(self.font())
        small_font.setPointSize(8)
        painter.setFont(small_font)
        painter.setPen(QColor(115, 136, 158))
        painter.drawText(QRectF(8, 6, 120, 18), Qt.AlignLeft | Qt.AlignVCenter, "俯視站位（上＝主控前方）")
        painter.drawText(QRectF(self.width() - 78, 6, 70, 18), Qt.AlignRight | Qt.AlignVCenter, "每格 50cm")

        # 畫主控角色（中心 0,0，朝向 0° 正上方）
        host_pt = QPointF(cx, cy)
        self._draw_facing_marker(painter, host_pt, 0.0, QColor(94, 174, 248), 8.5, filled=True)
        painter.setPen(QColor(186, 218, 250))
        painter.drawText(QRectF(cx - 70, cy + 11, 140, 18), Qt.AlignHCenter | Qt.AlignTop, f"主控：{self.host_name}")

        # 畫各生成／同框角色
        for idx, actor in enumerate(self.actors):
            if not actor or not actor.get("character"):
                continue
            is_sel = (idx == self.active_index)
            r_cm = 0.0 if actor.get("mode") == "alternate" else float(actor.get("right", 0.0))
            f_cm = 0.0 if actor.get("mode") == "alternate" else float(actor.get("forward", 120.0))
            yaw = 0.0 if actor.get("mode") == "alternate" else float(actor.get("yaw", 180.0))
            pt = self._cm_to_px(r_cm, f_cm)
            pt.setX(max(14.0, min(self.width() - 14.0, pt.x())))
            pt.setY(max(14.0, min(self.height() - 14.0, pt.y())))
            col = QColor(249, 174, 108) if is_sel else QColor(62, 184, 176)
            if is_sel:
                # 距離連線
                painter.setPen(QPen(QColor(249, 174, 108, 110), 1.2, Qt.DotLine))
                painter.drawLine(host_pt, pt)
            self._draw_facing_marker(painter, pt, yaw, col, 9.5 if is_sel else 7.5, filled=is_sel)
            painter.setPen(QColor(255, 226, 194) if is_sel else QColor(168, 222, 218))
            label = f"#{idx + 1} {actor.get('name', '')}"
            painter.drawText(QRectF(pt.x() - 75, pt.y() - 27, 150, 18), Qt.AlignHCenter | Qt.AlignBottom, label)


class StagePanel(QWidget):
    """EAI 式「雙人舞台・面前生成」頁面。"""

    bgmStateChanged = Signal()

    def __init__(
        self,
        lib: library.Library,
        run_job_fn: Callable,
        say_fn: Callable[[str], None],
        error_fn: Callable[[str], None],
        preview_fn: Callable[[str, str], None],
        scan_pak_fn: Callable[[], None],
        add_wwmi_mod_fn: Callable[[], None],
        sync_library_fn: Callable[[], None],
        parent=None,
    ):
        super().__init__(parent)
        self.lib = lib
        self._run_job = run_job_fn
        self._say = say_fn
        self._error = error_fn
        self._preview_clip = preview_fn
        self._scan_pak = scan_pak_fn
        self._add_wwmi_mod = add_wwmi_mod_fn
        self._sync_library = sync_library_fn

        self._loading = False
        self._active_partner_idx = 0
        self._extra_motion_files: List[Path] = []
        # 暫存每位夥伴在各槽位待套用的動作 token：{character_id: {slot_int: token_str}}
        self._pending_partner_motions: Dict[str, Dict[int, str]] = {}
        self._pending_host_motion: Dict[str, str] = {}
        self._draft_partners: List[Optional[dict]] = [None] * group_bake.MAX_PARTNERS
        self._active_bgm_slot = 1
        self.bgm_player = bgm_player.BgmPlayer(self)
        self.bgm_player.set_volume(int(self.lib.settings.get("bgm_volume", 75)))
        self.bgm_poller = bgm_player.BgmKeySyncPoller(
            on_restart_f5=self._on_game_hotkey_f5,
            on_toggle_f7=self._on_game_hotkey_f7,
            on_slot_key=self._on_game_hotkey_slot,
            parent=self,
        )

        self._build_ui()
        self.reload_all()
        self.bgm_poller.set_enabled(bool(self.lib.settings.get("bgm_sync_keys", True)))

    def _build_ui(self) -> None:
        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(8)

        # ==== 0. 已儲存雙人配對舞台與 ZIP 匯出入列（對齊 EAI 已配對動畫列） ====
        pair_bar = QHBoxLayout()
        pair_bar.setSpacing(6)
        pair_bar.addWidget(QLabel("💾 已儲存配對舞台："))
        self.pair_combo = QComboBox()
        self.pair_combo.setMinimumWidth(210)
        self.load_pair_btn = QPushButton("載入配對")
        self.load_pair_btn.setToolTip("將選取的雙人配對角色、站位、互動姿勢與槽位載入至目前舞台")
        self.load_pair_btn.clicked.connect(self._load_selected_pair)
        self.save_pair_btn = QPushButton("＋ 儲存目前配對…")
        self.save_pair_btn.clicked.connect(self._save_current_pair)
        self.del_pair_btn = QPushButton("刪除")
        self.del_pair_btn.clicked.connect(self._delete_selected_pair)
        self.export_zip_btn = QPushButton("📤 匯出 ZIP")
        self.export_zip_btn.setToolTip("將已儲存的雙人配對設定連同引用到的動作片段打包成 .zip 分享或備份")
        self.export_zip_btn.clicked.connect(self._export_pairs_zip)
        self.import_zip_btn = QPushButton("📥 匯入 ZIP")
        self.import_zip_btn.setToolTip("匯入雙人配對舞台 .zip 壓縮包（含路徑安全檢查與動作自動載入）")
        self.import_zip_btn.clicked.connect(self._import_pairs_zip)
        pair_bar.addWidget(self.pair_combo, 1)
        pair_bar.addWidget(self.load_pair_btn)
        pair_bar.addWidget(self.save_pair_btn)
        pair_bar.addWidget(self.del_pair_btn)
        pair_bar.addWidget(self.export_zip_btn)
        pair_bar.addWidget(self.import_zip_btn)
        root.addLayout(pair_bar)

        # ==== 1. 頂部主控角色列（對齊 EAI #actorBar） ====
        actor_bar = QFrame()
        actor_bar.setObjectName("eaiActorBar")
        ab_layout = QHBoxLayout(actor_bar)
        ab_layout.setContentsMargins(14, 9, 14, 9)
        ab_layout.setSpacing(9)

        host_tag = QLabel("🎮 場上主控")
        host_tag.setObjectName("actorBarTitle")
        self.host_combo = QComboBox()
        self.host_combo.setMinimumWidth(135)
        self.host_combo.currentIndexChanged.connect(self._on_host_changed)

        sep = QLabel("｜")
        sep.setStyleSheet("color: #3d5a73;")

        host_anim_label = QLabel("主控動作")
        self.host_motion_combo = QComboBox()
        self.host_motion_combo.setMinimumWidth(240)
        self.host_motion_combo.currentIndexChanged.connect(self._on_host_motion_changed)

        self.host_browse_btn = QPushButton("📂 挑動作…")
        self.host_browse_btn.setToolTip("從電腦挑選要給主控角色播放的 .vmd / .fbx / .json 動作檔")
        self.host_browse_btn.clicked.connect(self._browse_host_motion)

        self.host_preview_btn = QPushButton("👁 預覽")
        self.host_preview_btn.setToolTip("預覽主控角色目前選取的動作")
        self.host_preview_btn.clicked.connect(self._preview_host_motion)

        self.hide_host_check = QCheckBox("👁 隱藏主控（第一人稱）")
        self.hide_host_check.setToolTip(
            "開啟後隱藏場上主控自己的身體與武器（生成的角色仍正常顯示），拉近鏡頭貼臉完全零遮擋！\n"
            "遊戲內也可隨時按 Ctrl+Alt+Insert 0 秒即時切換。"
        )
        self.hide_host_check.toggled.connect(self._on_hide_host_toggled)

        ab_layout.addWidget(host_tag)
        ab_layout.addWidget(self.host_combo)
        ab_layout.addWidget(sep)
        ab_layout.addWidget(host_anim_label)
        ab_layout.addWidget(self.host_motion_combo, 1)
        ab_layout.addWidget(self.host_browse_btn)
        ab_layout.addWidget(self.host_preview_btn)
        ab_layout.addWidget(self.hide_host_check)
        root.addWidget(actor_bar)

        # 內建雙手互動姿勢的手部接觸微調列（僅在選取「內建互動」時自動展開）
        self.contact_bar = QFrame()
        self.contact_bar.setObjectName("subCard")
        cb_lay = QHBoxLayout(self.contact_bar)
        cb_lay.setContentsMargins(12, 5, 12, 5)
        cb_lay.setSpacing(8)
        cb_lay.addWidget(QLabel("🤲 雙手接觸點微調（依女角身高／體型微調手掌落點）："))
        self.contact_r_spin = QDoubleSpinBox()
        self.contact_f_spin = QDoubleSpinBox()
        self.contact_u_spin = QDoubleSpinBox()
        for prefix, sp in (("左右 ", self.contact_r_spin), ("前後 ", self.contact_f_spin), ("上下 ", self.contact_u_spin)):
            sp.setRange(-35.0, 35.0)
            sp.setDecimals(1)
            sp.setSingleStep(1.0)
            sp.setPrefix(prefix)
            sp.setSuffix(" cm")
            sp.setFixedWidth(116)
            sp.valueChanged.connect(self._on_contact_offset_changed)
            cb_lay.addWidget(sp)
        snap_btn = QPushButton("套用此姿勢建議站位")
        snap_btn.clicked.connect(self._snap_active_partner_to_pose_preset)
        reset_off_btn = QPushButton("歸零")
        reset_off_btn.clicked.connect(lambda: self._set_contact_spins(0.0, 0.0, 0.0))
        cb_lay.addWidget(snap_btn)
        cb_lay.addWidget(reset_off_btn)
        cb_lay.addStretch(1)
        self.contact_bar.setVisible(False)
        root.addWidget(self.contact_bar)

        # ==== 2. 生成角色欄位切換列 (#1 ～ #6) ====
        slot_bar = QHBoxLayout()
        slot_bar.setSpacing(6)
        slot_bar.addWidget(QLabel("✨ 面前生成角色欄位："))
        self.partner_tab_group = QButtonGroup(self)
        self.partner_tab_group.setExclusive(True)
        self.partner_tab_buttons: List[QPushButton] = []
        for idx in range(group_bake.MAX_PARTNERS):
            btn = QPushButton(f"#{idx + 1}")
            btn.setCheckable(True)
            btn.setObjectName("slotPill")
            if idx == 0:
                btn.setChecked(True)
            btn.clicked.connect(lambda _=False, i=idx: self._select_partner_tab(i))
            self.partner_tab_group.addButton(btn, idx)
            self.partner_tab_buttons.append(btn)
            slot_bar.addWidget(btn)
        slot_bar.addStretch(1)
        self.clear_partner_btn = QPushButton("✕ 移除此欄位角色")
        self.clear_partner_btn.clicked.connect(self._clear_current_partner)
        slot_bar.addWidget(self.clear_partner_btn)
        root.addLayout(slot_bar)

        # ==== 3. 中央雙欄卡片：左（角色＆動作選擇）＋ 右（俯視站位＆四軸微調） ====
        mid = QHBoxLayout()
        mid.setSpacing(12)

        # ---- 左卡：選角色與動作 ----
        left_box = QGroupBox("① 選擇生成角色與動作")
        left_lay = QVBoxLayout(left_box)
        left_lay.setSpacing(10)

        # 角色篩選 + 下拉選單
        filter_row = QHBoxLayout()
        self.char_filter_edit = QLineEdit()
        self.char_filter_edit.setPlaceholderText("🔍 輸入名稱篩選角色（例如：守岸人、長離、千咲、贊妮…）")
        self.char_filter_edit.textChanged.connect(self._repopulate_partner_char_combo)
        self.scan_char_btn = QPushButton("⚡ 從遊戲直讀角色")
        self.scan_char_btn.setToolTip("免安裝 FModel！直接唯讀掃描本機《鳴潮》遊戲封包並載入官方角色與外觀")
        self.scan_char_btn.clicked.connect(self._scan_pak)
        self.add_char_btn = QPushButton("👗 匯入外觀 Mod…")
        self.add_char_btn.setToolTip("匯入社群下載的外部 WWMI 角色外觀 Mod（資料夾或 .zip），套用骨架生成並跳舞")
        self.add_char_btn.clicked.connect(self._add_wwmi_mod)
        filter_row.addWidget(self.char_filter_edit, 1)
        filter_row.addWidget(self.scan_char_btn)
        filter_row.addWidget(self.add_char_btn)
        left_lay.addLayout(filter_row)

        char_grid = QGridLayout()
        char_grid.setHorizontalSpacing(8)
        char_grid.setVerticalSpacing(8)
        char_grid.addWidget(QLabel("生成角色模型："), 0, 0)
        self.partner_char_combo = QComboBox()
        self.partner_char_combo.setMaxVisibleItems(22)
        self.partner_char_combo.currentIndexChanged.connect(self._on_partner_char_changed)
        char_grid.addWidget(self.partner_char_combo, 0, 1)

        char_grid.addWidget(QLabel("顯示模式："), 1, 0)
        self.partner_mode_combo = QComboBox()
        self.partner_mode_combo.addItem("面前生成（預設・遊戲內可開關／切換）", "spawn")
        self.partner_mode_combo.addItem("固定同框（並肩常駐演出）", "companion")
        self.partner_mode_combo.currentIndexChanged.connect(self._on_partner_mode_changed)
        char_grid.addWidget(self.partner_mode_combo, 1, 1)
        char_grid.setColumnStretch(1, 1)
        left_lay.addLayout(char_grid)

        # 動作選擇子框
        motion_frame = QFrame()
        motion_frame.setObjectName("subCard")
        mf_lay = QVBoxLayout(motion_frame)
        mf_lay.setContentsMargins(10, 10, 10, 10)
        mf_lay.setSpacing(8)

        slot_pick_row = QHBoxLayout()
        slot_pick_row.addWidget(QLabel("動作快捷槽位："))
        self.anim_slot_combo = QComboBox()
        for k in range(1, body_anim.MAX_SLOTS + 1):
            suffix = "（載入預設播放）" if k == 1 else f"（Alt+小鍵盤 {k}）"
            self.anim_slot_combo.addItem(f"槽位 {k} {suffix}", k)
        self.anim_slot_combo.currentIndexChanged.connect(self._on_anim_slot_changed)
        slot_pick_row.addWidget(self.anim_slot_combo, 1)
        mf_lay.addLayout(slot_pick_row)

        motion_pick_row = QHBoxLayout()
        motion_pick_row.addWidget(QLabel("播放動作："))
        self.partner_motion_combo = QComboBox()
        self.partner_motion_combo.setMaxVisibleItems(20)
        self.partner_motion_combo.currentIndexChanged.connect(self._on_partner_motion_changed)
        motion_pick_row.addWidget(self.partner_motion_combo, 1)
        mf_lay.addLayout(motion_pick_row)

        motion_opts = QHBoxLayout()
        self.partner_browse_btn = QPushButton("📂 挑動作檔…")
        self.partner_browse_btn.setToolTip("挑選任意 .vmd / .fbx / .json 動作檔，套用時自動轉換為此角色的骨架")
        self.partner_browse_btn.clicked.connect(self._browse_partner_motion)
        self.partner_inplace_check = QCheckBox("原地播放")
        self.partner_inplace_check.setChecked(True)
        self.partner_inplace_check.setToolTip("自動轉換動作檔時去掉大幅度水平位移，讓角色留在你指定的站位上跳舞")
        self.paired_1to1_check = QCheckBox("🔗 雙人 1:1 鎖定")
        self.paired_1to1_check.setToolTip(
            "匯入成對的雙人互動／雙人舞動作檔時勾選：\n"
            "自動鎖定與主控相同的世界空間腿長比例，並保留動作檔原始場景距離（不強制將第一幀歸零）"
        )
        self.paired_1to1_check.toggled.connect(self._on_paired_1to1_toggled)
        self.partner_loop_check = QCheckBox("循環播放")
        self.partner_loop_check.setChecked(True)
        self.partner_loop_check.clicked.connect(self._on_partner_loop_toggled)
        self.partner_preview_btn = QPushButton("👁 預覽動作")
        self.partner_preview_btn.clicked.connect(self._preview_partner_motion)
        motion_opts.addWidget(self.partner_browse_btn)
        motion_opts.addWidget(self.partner_inplace_check)
        motion_opts.addWidget(self.paired_1to1_check)
        motion_opts.addWidget(self.partner_loop_check)
        motion_opts.addStretch(1)
        motion_opts.addWidget(self.partner_preview_btn)
        mf_lay.addLayout(motion_opts)

        self.partner_motion_hint = QLabel()
        self.partner_motion_hint.setWordWrap(True)
        self.partner_motion_hint.setObjectName("mutedHint")
        mf_lay.addWidget(self.partner_motion_hint)

        bgm_row = QHBoxLayout()
        bgm_row.setSpacing(6)
        self.bgm_name_label = QLabel("🎵 音樂：未綁定")
        self.bgm_name_label.setObjectName("mutedHint")
        self.bgm_bind_btn = QPushButton("🎵 綁定音樂…")
        self.bgm_bind_btn.setToolTip("為目前選取的舞蹈動作綁定 .mp3 / .wav 音樂檔（同資料夾同名音訊會自動配對）")
        self.bgm_bind_btn.clicked.connect(self._browse_bgm_for_current_motion)
        self.bgm_clear_btn = QPushButton("✕")
        self.bgm_clear_btn.setObjectName("fineStepBtn")
        self.bgm_clear_btn.setFixedWidth(30)
        self.bgm_clear_btn.setToolTip("解除此動作的音樂綁定")
        self.bgm_clear_btn.clicked.connect(self._clear_bgm_for_current_motion)
        self.bgm_play_btn = QPushButton("▶ 播放")
        self.bgm_play_btn.clicked.connect(self.toggle_bgm_playback)
        self.bgm_stop_btn = QPushButton("■")
        self.bgm_stop_btn.setObjectName("fineStepBtn")
        self.bgm_stop_btn.setFixedWidth(30)
        self.bgm_stop_btn.setToolTip("停止播放音樂")
        self.bgm_stop_btn.clicked.connect(self.stop_bgm_playback)
        self.bgm_vol_slider = QSlider(Qt.Horizontal)
        self.bgm_vol_slider.setRange(0, 100)
        self.bgm_vol_slider.setFixedWidth(72)
        self.bgm_vol_slider.setToolTip("舞蹈 BGM 音量")
        self.bgm_vol_slider.valueChanged.connect(self._on_bgm_volume_changed)
        bgm_row.addWidget(self.bgm_name_label, 1)
        bgm_row.addWidget(self.bgm_bind_btn)
        bgm_row.addWidget(self.bgm_clear_btn)
        bgm_row.addWidget(self.bgm_play_btn)
        bgm_row.addWidget(self.bgm_stop_btn)
        bgm_row.addWidget(self.bgm_vol_slider)
        mf_lay.addLayout(bgm_row)

        self.bgm_sync_check = QCheckBox("🎵 跟隨遊戲內 F5（重頭）／F7（暫停）／Alt+小鍵盤 1~9（切槽位）同步播歌")
        self.bgm_sync_check.setToolTip("唯讀偵測按鍵，不攔截遊戲操作、不碰遊戲記憶體；在遊戲內按 F5 重播動作時自動從 0:00 同步播歌！")
        self.bgm_sync_check.toggled.connect(self._on_bgm_sync_toggled)
        mf_lay.addWidget(self.bgm_sync_check)

        left_lay.addWidget(motion_frame)
        left_lay.addStretch(1)

        # ---- 右卡：位置與朝向（俯視圖 + EAI fine-step 滑桿） ----
        right_box = QGroupBox("② 決定站位與朝向（相對主控角色）")
        right_lay = QVBoxLayout(right_box)
        right_lay.setSpacing(6)

        self.stage_map = StageMapWidget()
        self.stage_map.positionDragged.connect(self._on_map_dragged)
        self.stage_map.yawScrolled.connect(self._on_map_yaw)
        self.stage_map.actorClicked.connect(self._select_partner_tab)
        right_lay.addWidget(self.stage_map, 1)

        self.fwd_slider = FineStepSlider("往前距離", -500.0, 500.0, 10.0, 120.0, decimals=1, suffix=" cm")
        self.right_slider = FineStepSlider("往右偏移", -500.0, 500.0, 10.0, 0.0, decimals=1, suffix=" cm")
        self.up_slider = FineStepSlider("上下高度", -200.0, 200.0, 2.0, 0.0, decimals=1, suffix=" cm")
        self.yaw_slider = FineStepSlider("面對朝向", -180.0, 180.0, 15.0, 180.0, decimals=0, suffix="°")
        for s in (self.fwd_slider, self.right_slider, self.up_slider, self.yaw_slider):
            s.valueChanged.connect(self._on_pose_slider_changed)
            right_lay.addWidget(s)

        preset_row = QHBoxLayout()
        preset_row.setSpacing(6)
        presets = [
            ("面對面 120cm", (0.0, 120.0, 0.0, 180.0)),
            ("近距互動 55cm", (0.0, 55.0, 0.0, 180.0)),
            ("右側並肩", (85.0, 0.0, 0.0, 0.0)),
            ("左側並肩", (-85.0, 0.0, 0.0, 0.0)),
        ]
        for title, vals in presets:
            b = QPushButton(title)
            b.clicked.connect(lambda _=False, v=vals: self._apply_pose_preset(*v))
            preset_row.addWidget(b)
        btn_v = QPushButton("🎵 多人 V 字隊形")
        btn_v.setToolTip("將目前已設定的多位生成角色自動排成扇形／V 字同框隊形")
        btn_v.clicked.connect(self._arrange_v_formation)
        preset_row.addWidget(btn_v)
        right_lay.addLayout(preset_row)

        mid.addWidget(left_box, 11)
        mid.addWidget(right_box, 10)
        root.addLayout(mid, 1)

        # ==== 4. 底部一鍵執行列 ====
        action_bar = QFrame()
        action_bar.setObjectName("stageActionBar")
        act_lay = QHBoxLayout(action_bar)
        act_lay.setContentsMargins(12, 8, 12, 8)
        act_lay.setSpacing(10)

        self.stage_summary_label = QLabel()
        self.stage_summary_label.setWordWrap(True)

        self.preview_stage_btn = QPushButton("👁 3D 雙人舞台預覽")
        self.preview_stage_btn.setToolTip("免進遊戲！在 3D 視窗中同時預覽主控與所有生成角色的站位、雙手 IK 接觸落點與服裝點雲輪廓")
        self.preview_stage_btn.clicked.connect(self.preview_stage_3d)

        self.live_place_btn = QPushButton("⚡ 僅更新站位（0.01 秒免重烘）")
        self.live_place_btn.setObjectName("tealAction")
        self.live_place_btn.setToolTip("若角色與動作未變更、只調整了位置或角度，點此瞬間更新 SpawnConfig.ini，免重算緩衝區！")
        self.live_place_btn.clicked.connect(self.push_live_placement)

        self.apply_stage_btn = QPushButton("🚀 套用舞台到遊戲（自動轉動作＋烘焙部署）")
        self.apply_stage_btn.setObjectName("primary")
        self.apply_stage_btn.clicked.connect(self.apply_stage)

        act_lay.addWidget(self.stage_summary_label, 1)
        act_lay.addWidget(self.preview_stage_btn)
        act_lay.addWidget(self.live_place_btn)
        act_lay.addWidget(self.apply_stage_btn)
        root.addWidget(action_bar)

    # ------------------------------------------------------------------
    # 資料載入與狀態同步
    # ------------------------------------------------------------------
    def current_host_id(self) -> str:
        return self.host_combo.currentData() or "rover_male"

    def reload_all(self) -> None:
        self._loading = True
        self._refresh_pair_combo()
        self.hide_host_check.setChecked(bool(self.lib.settings.get("hide_host", False)))
        self.paired_1to1_check.setChecked(bool(self.lib.settings.get("paired_1to1", False)))
        self.bgm_vol_slider.setValue(int(self.lib.settings.get("bgm_volume", 75)))
        self.bgm_sync_check.setChecked(bool(self.lib.settings.get("bgm_sync_keys", True)))
        off_r, off_f, off_u = self.lib.contact_offset()
        self.contact_r_spin.setValue(off_r)
        self.contact_f_spin.setValue(off_f)
        self.contact_u_spin.setValue(off_u)
        prev_host = self.host_combo.currentData()
        hosts = [c for c in self.lib.characters if not c.get("custom_mesh")]
        self.host_combo.clear()
        for c in hosts:
            self.host_combo.addItem(c["name"], c["id"])
        want_host = prev_host if any(c["id"] == prev_host for c in hosts) else "rover_male"
        self.host_combo.setCurrentIndex(max(0, self.host_combo.findData(want_host)))
        self._loading = False
        self._load_host_stage(self.current_host_id())

    def _refresh_pair_combo(self, select_id: str = "") -> None:
        prev = select_id or (self.pair_combo.currentData() or "")
        self.pair_combo.blockSignals(True)
        self.pair_combo.clear()
        if not self.lib.pairs:
            self.pair_combo.addItem("（尚無已儲存的雙人配對舞台）", "")
        else:
            for item in self.lib.pairs:
                p_names = "、".join(
                    self.lib.character(p["character"])["name"]
                    for p in item.get("partners", [])
                    if any(c["id"] == p.get("character") for c in self.lib.characters)
                ) or "無夥伴"
                self.pair_combo.addItem(f"{item['name']}　[{p_names}]", item["id"])
        idx = self.pair_combo.findData(prev)
        self.pair_combo.setCurrentIndex(max(0, idx))
        self.pair_combo.blockSignals(False)
        has_pairs = bool(self.lib.pairs)
        self.load_pair_btn.setEnabled(has_pairs)
        self.del_pair_btn.setEnabled(has_pairs)
        self.export_zip_btn.setEnabled(has_pairs)

    def _load_host_stage(self, host_id: str) -> None:
        self._loading = True
        # 1) 主控動作選單（含「保持原動作」＋ EAI 式 4 種內建雙手互動 IK 姿勢 ＋ 動畫庫／資料夾動作）
        self.host_motion_combo.clear()
        self.host_motion_combo.addItem("🧍 保持遊戲原本動作／自由走動（推薦：僅生成面前角色）", "native")
        for preset in paired_interaction.preset_choices():
            self.host_motion_combo.addItem(f"{preset['label']}　[自動雙臂 IK 貼合 #1 角色]", preset["token"])
        for ch in self.lib.motion_choices_for(host_id):
            self.host_motion_combo.addItem(ch["label"], ch["token"])
        for extra in self._extra_motion_files:
            tok = f"file:{extra}"
            if self.host_motion_combo.findData(tok) < 0:
                self.host_motion_combo.addItem(f"⚡ {extra.stem}　[{extra.suffix[1:].upper()} · 自動轉換骨架]", tok)

        pose_action = self.lib.host_pose_action_of(host_id)
        keep_native = self.lib.host_keeps_native_pose(host_id)
        host_slots = self.lib.slots_of(host_id)
        pending_tok = self._pending_host_motion.get(host_id, "")
        if pending_tok and self.host_motion_combo.findData(pending_tok) >= 0:
            self.host_motion_combo.setCurrentIndex(self.host_motion_combo.findData(pending_tok))
        elif pose_action and self.host_motion_combo.findData(f"pose:{pose_action}") >= 0:
            self.host_motion_combo.setCurrentIndex(self.host_motion_combo.findData(f"pose:{pose_action}"))
        elif keep_native or not host_slots:
            self.host_motion_combo.setCurrentIndex(0)
        else:
            first_cid = host_slots[min(host_slots)]
            idx = self.host_motion_combo.findData(f"clip:{first_cid}")
            self.host_motion_combo.setCurrentIndex(max(0, idx))

        cur_host_tok = self.host_motion_combo.currentData() or "native"
        self.contact_bar.setVisible(paired_interaction.is_pose_token(cur_host_tok))

        # 2) 載入此主控儲存的夥伴清單到 6 個欄位
        saved = self.lib.partners_of(host_id)
        self._draft_partners = [None] * group_bake.MAX_PARTNERS
        for i, p in enumerate(saved[:group_bake.MAX_PARTNERS]):
            cname = self.lib.character(p["character"])["name"]
            self._draft_partners[i] = {
                "character": p["character"],
                "name": cname,
                "mode": group_bake.partner_mode(p) if group_bake.partner_mode(p) != "alternate" else "spawn",
                "right": float(p.get("right", 0.0)),
                "forward": float(p.get("forward", 120.0)),
                "up": float(p.get("up", 0.0)),
                "yaw": float(p.get("yaw", 180.0)),
            }
        if self._active_partner_idx >= group_bake.MAX_PARTNERS:
            self._active_partner_idx = 0
        self._loading = False
        self._refresh_partner_tabs()
        self._load_active_partner_into_controls()
        self._update_summary_and_map()

    def _refresh_partner_tabs(self) -> None:
        for i, btn in enumerate(self.partner_tab_buttons):
            p = self._draft_partners[i]
            if p and p.get("character"):
                btn.setText(f"#{i + 1} {p['name']}")
            else:
                btn.setText(f"#{i + 1}（空）")
            btn.setChecked(i == self._active_partner_idx)

    def _repopulate_partner_char_combo(self) -> None:
        host_id = self.current_host_id()
        candidates = self.lib.partner_candidates(host_id)
        keyword = self.char_filter_edit.text().strip().lower()
        active = self._draft_partners[self._active_partner_idx]
        selected_cid = active["character"] if active else ""

        self._loading = True
        self.partner_char_combo.clear()
        self.partner_char_combo.addItem("（無 — 此欄位不生成角色）", "")
        for c in candidates:
            if keyword and keyword not in c["name"].lower() and keyword not in c["id"].lower():
                if c["id"] != selected_cid:
                    continue
            clip_cnt = len(self.lib.entries_of(c["id"]))
            badge = f"　（已轉 {clip_cnt} 支動作）" if clip_cnt else ""
            self.partner_char_combo.addItem(c["name"] + badge, c["id"])
        idx = self.partner_char_combo.findData(selected_cid)
        self.partner_char_combo.setCurrentIndex(max(0, idx))
        self._loading = False

    def _load_active_partner_into_controls(self) -> None:
        self._repopulate_partner_char_combo()
        p = self._draft_partners[self._active_partner_idx]
        self._loading = True
        has_char = bool(p and p.get("character"))
        if has_char:
            m_idx = self.partner_mode_combo.findData(p.get("mode", "spawn"))
            self.partner_mode_combo.setCurrentIndex(max(0, m_idx))
            self.fwd_slider.setValue(p["forward"], emit=False)
            self.right_slider.setValue(p["right"], emit=False)
            self.up_slider.setValue(p["up"], emit=False)
            self.yaw_slider.setValue(p["yaw"], emit=False)
        else:
            self.partner_mode_combo.setCurrentIndex(0)
            self.fwd_slider.setValue(120.0, emit=False)
            self.right_slider.setValue(0.0, emit=False)
            self.up_slider.setValue(0.0, emit=False)
            self.yaw_slider.setValue(180.0, emit=False)

        for w in (self.partner_mode_combo, self.anim_slot_combo, self.partner_motion_combo,
                  self.partner_browse_btn, self.partner_inplace_check, self.partner_loop_check,
                  self.partner_preview_btn, self.fwd_slider, self.right_slider, self.up_slider,
                  self.yaw_slider, self.clear_partner_btn):
            w.setEnabled(has_char)
        self._loading = False
        self._refresh_slot_and_motion_combos()

    def _effective_partner_slot_token(self, cid: str, slot: int) -> str:
        pending = self._pending_partner_motions.get(cid, {})
        if slot in pending:
            return pending[slot]
        slots = self.lib.slots_of(cid)
        if slot in slots:
            return f"clip:{slots[slot]}"
        return ""

    def _refresh_slot_and_motion_combos(self) -> None:
        p = self._draft_partners[self._active_partner_idx]
        self._loading = True
        cur_slot = int(self.anim_slot_combo.currentData() or 1)
        if not p or not p.get("character"):
            self.partner_motion_combo.clear()
            self.partner_motion_combo.addItem("請先在上方選擇要生成的角色模型", "")
            self.partner_motion_hint.setText("從「生成角色模型」下拉選單挑一位已有模型的角色，即可為她指定動作與面前站位。")
            self._loading = False
            return

        cid = p["character"]
        choices = self.lib.motion_choices_for(cid)
        for extra in self._extra_motion_files:
            tok = f"file:{extra}"
            if not any(ch["token"] == tok for ch in choices):
                choices.append({
                    "token": tok, "kind": "file", "path": str(extra), "name": extra.stem,
                    "label": f"⚡ {extra.stem}　[{extra.suffix[1:].upper()} · 自動轉換骨架]",
                    "source": extra.name, "in_place": True, "loop": True,
                })
        choice_names = {ch["token"]: ch["name"] for ch in choices}

        # 更新 1..9 槽位下拉選單文字，標示各槽位已選的動作
        for idx in range(self.anim_slot_combo.count()):
            s_num = int(self.anim_slot_combo.itemData(idx))
            tok = self._effective_partner_slot_token(cid, s_num)
            assigned = choice_names.get(tok, "")
            tag = f" → {assigned}" if assigned else ("（預設槽位）" if s_num == 1 else "（未設定）")
            self.anim_slot_combo.setItemText(idx, f"槽位 {s_num}{tag}")

        # 更新動作選單
        self.partner_motion_combo.clear()
        if cur_slot > 1:
            self.partner_motion_combo.addItem("（此槽位不另外指定動作 — 沿用預設槽位）", "")
        for ch in choices:
            self.partner_motion_combo.addItem(ch["label"], ch["token"])
        if self.partner_motion_combo.count() == 0:
            self.partner_motion_combo.addItem("（尚無可用動作 — 請點下方「挑動作檔…」）", "")

        tok = self._effective_partner_slot_token(cid, cur_slot)
        if not tok and cur_slot == 1 and choices:
            # 槽位 1 若還沒指定過動作，預設自動幫使用者預選第一支可用動作！
            tok = choices[0]["token"]
            self._pending_partner_motions.setdefault(cid, {})[1] = tok

        m_idx = self.partner_motion_combo.findData(tok)
        self.partner_motion_combo.setCurrentIndex(max(0, m_idx))

        if tok.startswith("clip:"):
            entry = self.lib.get(tok[5:])
            self.partner_loop_check.setChecked(bool(entry["loop"]))
            self.partner_inplace_check.setChecked(bool(entry.get("in_place", True)))
            self.partner_inplace_check.setEnabled(False)
            self.partner_motion_hint.setText(f"已備妥「{p['name']}」專屬骨架動作：{entry['frames']} 幀（{entry['duration']:.1f} 秒）。")
        elif tok.startswith("file:"):
            self.partner_inplace_check.setEnabled(True)
            self.partner_motion_hint.setText(f"⚡ 套用或預覽時，將自動為「{p['name']}」進行骨架重定向與胸骨／頭髮物理計算。")
        else:
            self.partner_inplace_check.setEnabled(True)
            self.partner_motion_hint.setText("此槽位未額外指定動作，切換至此槽位時將播放這位角色的預設動作。")
        self._loading = False
        self._refresh_bgm_ui()

    def _commit_draft_partners_to_settings(self) -> List[dict]:
        """把目前畫面上非空的生成角色欄位同步寫回 Library.settings['partners'][host_id]。"""
        host_id = self.current_host_id()
        active_list = []
        for item in self._draft_partners:
            if item and item.get("character"):
                active_list.append({
                    "character": item["character"],
                    "mode": item.get("mode", "spawn"),
                    "alternate": False,
                    "right": float(item.get("right", 0.0)),
                    "forward": float(item.get("forward", 120.0)),
                    "up": float(item.get("up", 0.0)),
                    "yaw": float(item.get("yaw", 180.0)),
                })
        self.lib.set_partners(host_id, active_list)
        return active_list

    def _update_summary_and_map(self) -> None:
        host_id = self.current_host_id()
        host_name = self.lib.character(host_id)["name"]
        self.stage_map.set_state(host_name, self._draft_partners, self._active_partner_idx)

        active = [p for p in self._draft_partners if p and p.get("character")]
        host_tok = self.host_motion_combo.currentData() or "native"
        self.host_preview_btn.setEnabled(host_tok != "native" and (not paired_interaction.is_pose_token(host_tok) or bool(active)))
        self.preview_stage_btn.setEnabled(host_tok != "native" or bool(active))
        hide_tag = " · 隱藏主控(第一人稱)" if self.hide_host_check.isChecked() else ""
        host_desc = ("保持遊戲原動作" if host_tok == "native" else self.host_motion_combo.currentText().split("　")[0]) + hide_tag
        if active:
            names = "、".join(
                f"{p['name']} (前{p['forward']:g}/右{p['right']:g}cm/{p['yaw']:g}°)"
                for p in active
            )
            self.stage_summary_label.setText(f"舞台配置｜主控：{host_name}［{host_desc}］ ＋ 生成：{names}")
            self.live_place_btn.setEnabled(True)
        else:
            self.stage_summary_label.setText(f"舞台配置｜主控：{host_name}［{host_desc}］（尚未選擇面前生成的角色）")
            self.live_place_btn.setEnabled(False)
        self._refresh_bgm_ui()

    # ------------------------------------------------------------------
    # UI 事件處理
    # ------------------------------------------------------------------
    def _on_host_changed(self) -> None:
        if self._loading:
            return
        self._load_host_stage(self.current_host_id())

    def _on_host_motion_changed(self) -> None:
        if self._loading:
            return
        host_id = self.current_host_id()
        tok = self.host_motion_combo.currentData() or "native"
        self._pending_host_motion[host_id] = tok
        is_pose = paired_interaction.is_pose_token(tok)
        self.contact_bar.setVisible(is_pose)
        if is_pose:
            action = paired_interaction.pose_action_of(tok)
            self.lib.set_host_pose_action(host_id, action)
            # 自動將 #1 夥伴切換到最適合該雙手互動的預設近距站位
            self._snap_active_partner_to_pose_preset(target_index=0)
        else:
            self.lib.set_host_pose_action(host_id, "")
            self.lib.set_host_native_pose(host_id, tok == "native")
        self._update_summary_and_map()

    def _on_hide_host_toggled(self, checked: bool) -> None:
        if self._loading:
            return
        self.lib.settings["hide_host"] = bool(checked)
        self.lib.save()
        self._update_summary_and_map()

    def _on_paired_1to1_toggled(self, checked: bool) -> None:
        if self._loading:
            return
        self.lib.settings["paired_1to1"] = bool(checked)
        self.lib.save()
        if checked:
            self.partner_inplace_check.setChecked(False)

    def _set_contact_spins(self, r: float, f: float, u: float) -> None:
        self._loading = True
        self.contact_r_spin.setValue(r)
        self.contact_f_spin.setValue(f)
        self.contact_u_spin.setValue(u)
        self._loading = False
        self._on_contact_offset_changed()

    def _on_contact_offset_changed(self) -> None:
        if self._loading:
            return
        self.lib.set_contact_offset(
            self.contact_r_spin.value(),
            self.contact_f_spin.value(),
            self.contact_u_spin.value(),
        )

    def _snap_active_partner_to_pose_preset(self, target_index: Optional[int] = None) -> None:
        tok = self.host_motion_combo.currentData() or ""
        action = paired_interaction.pose_action_of(tok)
        if not action:
            return
        place = paired_interaction.INTERACTION_PRESETS[action][1]
        idx = self._active_partner_idx if target_index is None else target_index
        p = self._draft_partners[idx]
        if p and p.get("character"):
            p["right"] = place["right"]
            p["forward"] = place["forward"]
            p["up"] = place["up"]
            p["yaw"] = place["yaw"]
            self._commit_draft_partners_to_settings()
            if idx == self._active_partner_idx:
                self._load_active_partner_into_controls()
            self._update_summary_and_map()

    # ------------------------------------------------------------------
    # 配對舞台預設集儲存／載入／ZIP 匯出入
    # ------------------------------------------------------------------
    def _save_current_pair(self) -> None:
        self._commit_draft_partners_to_settings()
        host_id = self.current_host_id()
        active = [p for p in self._draft_partners if p and p.get("character")]
        default_name = f"{self.lib.character(host_id)['name']} × {active[0]['name']}" if active else "我的雙人舞台"
        name, ok = QInputDialog.getText(self, "儲存雙人配對舞台", "配對舞台名稱（同名會覆蓋更新）：", text=default_name)
        if not ok or not name.strip():
            return
        try:
            pair = self.lib.save_stage_pair(name.strip(), host_id=host_id)
            self._refresh_pair_combo(select_id=pair["id"])
            self._say(f"已儲存雙人配對舞台：「{pair['name']}」。")
        except Exception as err:
            self._error(str(err))

    def _load_selected_pair(self) -> None:
        pid = self.pair_combo.currentData() or ""
        if not pid:
            return
        try:
            pair = self.lib.apply_saved_pair_to_settings(pid)
            self._pending_host_motion.clear()
            self._pending_partner_motions.clear()
            self.reload_all()
            self._sync_library()
            self._say(f"已載入雙人配對舞台：「{pair['name']}」（按「套用舞台到遊戲」即可部署，或按「僅更新站位」快速同步座標）。")
        except Exception as err:
            self._error(str(err))

    def _delete_selected_pair(self) -> None:
        pid = self.pair_combo.currentData() or ""
        if not pid:
            return
        self.lib.delete_stage_pair(pid)
        self._refresh_pair_combo()
        self._say("已刪除選取的配對舞台預設。")

    def _export_pairs_zip(self) -> None:
        if not self.lib.pairs:
            self._error("請先按「＋ 儲存目前配對…」建立至少一組配對舞台，再匯出成 ZIP。")
            return
        path_str, _ = QFileDialog.getSaveFileName(self, "匯出雙人配對舞台壓縮包", "paired_stage.zip", "ZIP 壓縮包 (*.zip)")
        if not path_str:
            return
        try:
            count = self.lib.export_pairs_zip(Path(path_str))
            self._say(f"已匯出 {count} 組雙人配對舞台（含關聯動作片段）至：{path_str}")
        except Exception as err:
            self._error(str(err))

    def _import_pairs_zip(self) -> None:
        path_str, _ = QFileDialog.getOpenFileName(self, "匯入雙人配對舞台壓縮包", "", "ZIP 壓縮包 (*.zip)")
        if not path_str:
            return
        try:
            p_cnt, c_cnt = self.lib.import_pairs_zip(Path(path_str))
            self._refresh_pair_combo()
            self._sync_library()
            self._say(f"已成功匯入 {p_cnt} 組雙人配對舞台、{c_cnt} 支新動作片段！可從上方下拉選單按「載入配對」。")
        except Exception as err:
            self._error(str(err))

    def _select_partner_tab(self, index: int) -> None:
        self._active_partner_idx = index
        self._refresh_partner_tabs()
        self._load_active_partner_into_controls()
        self._update_summary_and_map()

    def _clear_current_partner(self) -> None:
        self._draft_partners[self._active_partner_idx] = None
        self._commit_draft_partners_to_settings()
        self._refresh_partner_tabs()
        self._load_active_partner_into_controls()
        self._update_summary_and_map()

    def _on_partner_char_changed(self) -> None:
        if self._loading:
            return
        cid = self.partner_char_combo.currentData() or ""
        if not cid:
            self._draft_partners[self._active_partner_idx] = None
        else:
            prev = self._draft_partners[self._active_partner_idx]
            cname = self.lib.character(cid)["name"]
            # 多位角色預設微幅錯開站位避免完全重疊
            default_right = 0.0 if self._active_partner_idx == 0 else (
                65.0 * ((self._active_partner_idx + 1) // 2) * (1 if self._active_partner_idx % 2 == 1 else -1)
            )
            self._draft_partners[self._active_partner_idx] = {
                "character": cid,
                "name": cname,
                "mode": prev["mode"] if prev else "spawn",
                "right": prev["right"] if prev else default_right,
                "forward": prev["forward"] if prev else 120.0,
                "up": prev["up"] if prev else 0.0,
                "yaw": prev["yaw"] if prev else 180.0,
            }
        self._commit_draft_partners_to_settings()
        self._refresh_partner_tabs()
        self._load_active_partner_into_controls()
        self._update_summary_and_map()

    def _on_partner_mode_changed(self) -> None:
        if self._loading:
            return
        p = self._draft_partners[self._active_partner_idx]
        if p and p.get("character"):
            p["mode"] = self.partner_mode_combo.currentData() or "spawn"
            self._commit_draft_partners_to_settings()
            self._update_summary_and_map()

    def _on_anim_slot_changed(self) -> None:
        if self._loading:
            return
        self._refresh_slot_and_motion_combos()

    def _on_partner_motion_changed(self) -> None:
        if self._loading:
            return
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        cid = p["character"]
        slot = int(self.anim_slot_combo.currentData() or 1)
        tok = self.partner_motion_combo.currentData() or ""
        self._pending_partner_motions.setdefault(cid, {})[slot] = tok
        if tok.startswith("clip:"):
            self.lib.set_slot(tok[5:], slot)
            self._sync_library()
        elif tok == "" and slot in self.lib.slots_of(cid):
            self.lib.set_slot(self.lib.slots_of(cid)[slot], 0)
            self._sync_library()
        self._refresh_slot_and_motion_combos()

    def _on_partner_loop_toggled(self) -> None:
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        tok = self.partner_motion_combo.currentData() or ""
        if tok.startswith("clip:"):
            self.lib.set_loop(tok[5:], self.partner_loop_check.isChecked())
            self._sync_library()

    def _on_pose_slider_changed(self, _val: float = 0.0) -> None:
        if self._loading:
            return
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        p["forward"] = self.fwd_slider.value()
        p["right"] = self.right_slider.value()
        p["up"] = self.up_slider.value()
        p["yaw"] = self.yaw_slider.value()
        self._commit_draft_partners_to_settings()
        self._update_summary_and_map()

    def _on_map_dragged(self, right_cm: float, forward_cm: float) -> None:
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        self.right_slider.setValue(right_cm, emit=False)
        self.fwd_slider.setValue(forward_cm, emit=False)
        self._on_pose_slider_changed()

    def _on_map_yaw(self, yaw_deg: float) -> None:
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        self.yaw_slider.setValue(yaw_deg, emit=False)
        self._on_pose_slider_changed()

    def _apply_pose_preset(self, right_cm: float, forward_cm: float, up_cm: float, yaw_deg: float) -> None:
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        self.right_slider.setValue(right_cm, emit=False)
        self.fwd_slider.setValue(forward_cm, emit=False)
        self.up_slider.setValue(up_cm, emit=False)
        self.yaw_slider.setValue(yaw_deg, emit=False)
        self._on_pose_slider_changed()

    def _arrange_v_formation(self) -> None:
        offsets = [(0.0, 115.0), (70.0, 145.0), (-70.0, 145.0), (135.0, 175.0), (-135.0, 175.0), (0.0, 185.0)]
        k = 0
        for p in self._draft_partners:
            if not p or not p.get("character"):
                continue
            rx, fy = offsets[min(k, len(offsets) - 1)]
            p["right"], p["forward"], p["up"], p["yaw"] = rx, fy, 0.0, 180.0
            p["mode"] = "companion"
            k += 1
        self._commit_draft_partners_to_settings()
        self._load_active_partner_into_controls()
        self._update_summary_and_map()
        if k:
            self._say(f"已將 {k} 位生成角色排成面前 V 字同框隊形（朝向 180° 面對主控）。")

    # ------------------------------------------------------------------
    # 挑動作檔、預覽、即時站位、一鍵烘焙套用
    # ------------------------------------------------------------------
    def _browse_host_motion(self) -> None:
        path_str, _ = QFileDialog.getOpenFileName(self, "選擇主控角色的動作檔", "", "動作檔 (*.vmd *.fbx *.json)")
        if not path_str:
            return
        path = Path(path_str)
        if path not in self._extra_motion_files:
            self._extra_motion_files.append(path)
        host_id = self.current_host_id()
        tok = f"file:{path}"
        self._pending_host_motion[host_id] = tok
        self.lib.set_host_native_pose(host_id, False)
        self._load_host_stage(host_id)

    def _browse_partner_motion(self) -> None:
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        path_str, _ = QFileDialog.getOpenFileName(self, f"選擇「{p['name']}」的動作檔", "", "動作檔 (*.vmd *.fbx *.json)")
        if not path_str:
            return
        path = Path(path_str)
        if path not in self._extra_motion_files:
            self._extra_motion_files.append(path)
        cid = p["character"]
        slot = int(self.anim_slot_combo.currentData() or 1)
        self._pending_partner_motions.setdefault(cid, {})[slot] = f"file:{path}"
        self._refresh_slot_and_motion_combos()

    def _preview_host_motion(self) -> None:
        host_id = self.current_host_id()
        tok = self.host_motion_combo.currentData() or "native"
        if tok == "native":
            return
        if paired_interaction.is_pose_token(tok):
            self.preview_stage_3d()
            return
        self._resolve_and_preview(host_id, tok, in_place=False, loop=True)

    def preview_stage_3d(self) -> None:
        """開啟 3D 雙人／多人舞台預覽視窗（若選中了尚未轉換骨架的原始動作檔，先自動轉換再彈出視窗）。"""
        host_id = self.current_host_id()
        host_tok = self.host_motion_combo.currentData() or "native"
        active_partners = self._commit_draft_partners_to_settings()
        is_pose = paired_interaction.is_pose_token(host_tok)
        if host_tok == "native" and not active_partners:
            self._error("請先選擇至少一位要生成的角色，或為主控選擇動作後再預覽舞台。")
            return
        if is_pose and not active_partners:
            self._error("預覽內建雙手互動姿勢前，請先在欄位 #1 選擇一位面前生成的角色！")
            return

        cur_slot = int(self.anim_slot_combo.currentData() or 1)
        inplace_pref = self.partner_inplace_check.isChecked()
        loop_pref = self.partner_loop_check.isChecked()
        use_1to1 = bool(self.paired_1to1_check.isChecked())

        partner_tokens: List[tuple] = []
        needs_job = host_tok.startswith("file:")
        for p in active_partners:
            cid = p["character"]
            tok = self._effective_partner_slot_token(cid, cur_slot) or self._effective_partner_slot_token(cid, 1)
            if not tok:
                choices = self.lib.motion_choices_for(cid)
                tok = choices[0]["token"] if choices else ""
            if tok.startswith("file:"):
                needs_job = True
            partner_tokens.append((p, tok))

        def open_dialog(resolved_host_cid: str, resolved_partners: List[tuple]) -> None:
            host_sk = self.lib.skeleton_of(host_id)
            host_name = self.lib.character(host_id)["name"]
            hide_host = bool(self.hide_host_check.isChecked())
            partner_clips_loaded = []
            for idx, (p, p_clip_id) in enumerate(resolved_partners, start=1):
                p_sk = self.lib.skeleton_of(p["character"])
                if p_clip_id:
                    p_clip = self.lib.clip_for_bake(p_clip_id, p_sk)
                else:
                    p_clip = {"format": body_anim.FORMAT_NAME, "version": 1, "name": "靜止站姿", "fps": 30.0, "loop": True, "frame_count": 1, "tracks": {}}
                partner_clips_loaded.append((idx, p, p_sk, p_clip))

            if is_pose and partner_clips_loaded:
                _, p0, p0_sk, p0_clip = partner_clips_loaded[0]
                host_clip = paired_interaction.generate_host_interaction_clip(
                    host_sk=host_sk,
                    partner_sk=p0_sk,
                    partner_clip=p0_clip,
                    action=paired_interaction.pose_action_of(host_tok),
                    placement=p0,
                    contact_offset_cm=self.lib.contact_offset(),
                )
            elif resolved_host_cid:
                host_clip = self.lib.clip_for_bake(resolved_host_cid, host_sk)
            else:
                host_clip = {"format": body_anim.FORMAT_NAME, "version": 1, "name": "主控原點", "fps": 30.0, "loop": True, "frame_count": 1, "tracks": {}}

            actors = [
                preview_dialog.build_stage_actor(
                    name=f"主控：{host_name}",
                    skeleton=host_sk,
                    clip=host_clip,
                    palette_index=0,
                    ghost=hide_host,
                )
            ]
            for idx, p, p_sk, p_clip in partner_clips_loaded:
                is_alt = (p.get("mode") == "alternate")
                actors.append(
                    preview_dialog.build_stage_actor(
                        name=f"#{idx} {self.lib.character(p['character'])['name']}",
                        skeleton=p_sk,
                        clip=p_clip,
                        right_cm=0.0 if is_alt else float(p.get("right", 0.0)),
                        forward_cm=0.0 if is_alt else float(p.get("forward", 120.0)),
                        up_cm=0.0 if is_alt else float(p.get("up", 0.0)),
                        yaw_deg=0.0 if is_alt else float(p.get("yaw", 180.0)),
                        palette_index=idx,
                    )
                )
            base_fps = float(partner_clips_loaded[0][3]["fps"]) if partner_clips_loaded else float(host_clip["fps"])
            title_names = " × ".join([host_name] + [self.lib.character(p["character"])["name"] for _, p, _, _ in partner_clips_loaded])
            dlg = preview_dialog.StagePreviewDialog(title_names, actors, fps=base_fps, loop=True, parent=self)
            dlg.exec()

        if not needs_job:
            h_cid = host_tok[5:] if host_tok.startswith("clip:") else ""
            p_res = [(p, tok[5:] if tok.startswith("clip:") else "") for p, tok in partner_tokens]
            open_dialog(h_cid, p_res)
            return

        def job(progress):
            h_cid = ""
            if host_tok.startswith("clip:") or host_tok.startswith("file:"):
                h_cid = self.lib.resolve_motion_token(
                    host_id, host_tok, in_place=False, loop=True, progress=progress,
                    paired_1to1=use_1to1, scale_reference_character=host_id,
                )
            p_res = []
            for p, tok in partner_tokens:
                cid = p["character"]
                c_id = self.lib.resolve_motion_token(
                    cid, tok, in_place=inplace_pref, loop=loop_pref, progress=progress,
                    paired_1to1=use_1to1, scale_reference_character=host_id,
                ) if tok else ""
                if c_id:
                    self.lib.set_slot(c_id, cur_slot if self._effective_partner_slot_token(cid, cur_slot) == tok else 1)
                p_res.append((p, c_id))
            return h_cid, p_res

        def done(result):
            h_cid, p_res = result
            if h_cid:
                self._pending_host_motion[host_id] = f"clip:{h_cid}"
            for p, c_id in p_res:
                if c_id:
                    self._pending_partner_motions.setdefault(p["character"], {})[cur_slot] = f"clip:{c_id}"
            self._load_host_stage(host_id)
            self._sync_library()
            open_dialog(h_cid, p_res)

        self._run_job(job, done)

    def _preview_partner_motion(self) -> None:
        p = self._draft_partners[self._active_partner_idx]
        if not p or not p.get("character"):
            return
        tok = self.partner_motion_combo.currentData() or ""
        if not tok:
            self._error("請先選擇一支要預覽的動作。")
            return
        self._resolve_and_preview(
            p["character"],
            tok,
            in_place=self.partner_inplace_check.isChecked(),
            loop=self.partner_loop_check.isChecked(),
        )

    def _resolve_and_preview(self, character_id: str, token: str, in_place: bool, loop: bool) -> None:
        if token.startswith("clip:"):
            self._preview_clip(character_id, token[5:])
            return
        use_1to1 = bool(self.paired_1to1_check.isChecked())
        ref_host = self.current_host_id()
        def job(progress):
            return self.lib.resolve_motion_token(
                character_id, token, in_place=in_place, loop=loop, progress=progress,
                paired_1to1=use_1to1, scale_reference_character=ref_host,
            )
        def done(clip_id):
            if character_id == self.current_host_id():
                self._pending_host_motion[character_id] = f"clip:{clip_id}"
            else:
                slot = int(self.anim_slot_combo.currentData() or 1)
                self._pending_partner_motions.setdefault(character_id, {})[slot] = f"clip:{clip_id}"
                self.lib.set_slot(clip_id, slot)
            self._load_host_stage(self.current_host_id())
            self._sync_library()
            self._preview_clip(character_id, clip_id)
        self._run_job(job, done)

    def push_live_placement(self) -> None:
        self._commit_draft_partners_to_settings()
        try:
            notes = self.lib.update_spawn_config_live(self.current_host_id())
            self._say("\n".join(notes))
        except Exception as error:
            self._error(str(error))

    # ------------------------------------------------------------------
    # 舞蹈 BGM 音訊綁定與遊戲熱鍵同步播放
    # ------------------------------------------------------------------
    def current_motion_source_and_loop(self) -> tuple[str, bool]:
        """取得目前舞台焦點動作的原始檔名／路徑與循環設定（優先取目前欄位生成角色，若無則取主控動作）。"""
        p = self._draft_partners[self._active_partner_idx]
        if p and p.get("character"):
            tok = self.partner_motion_combo.currentData() or ""
            if tok.startswith("clip:"):
                e = self.lib.get(tok[5:])
                return str(e.get("source") or e["name"]), bool(e.get("loop", True))
            if tok.startswith("file:"):
                return tok[5:], bool(self.partner_loop_check.isChecked())
        host_tok = self.host_motion_combo.currentData() or "native"
        if host_tok.startswith("clip:"):
            e = self.lib.get(host_tok[5:])
            return str(e.get("source") or e["name"]), bool(e.get("loop", True))
        if host_tok.startswith("file:"):
            return host_tok[5:], True
        return "", True

    def current_bound_bgm(self) -> tuple[Optional[Path], bool]:
        src, loop = self.current_motion_source_and_loop()
        if src:
            found = self.lib.bgm_for_source(src)
            if found is not None:
                return found, loop
        return self.lib.bgm_for_slot(self.current_host_id(), int(self.anim_slot_combo.currentData() or 1))

    def _refresh_bgm_ui(self) -> None:
        src, _ = self.current_motion_source_and_loop()
        bgm_path, _ = self.current_bound_bgm()
        has_motion = bool(src)
        self.bgm_bind_btn.setEnabled(has_motion)
        self.bgm_clear_btn.setEnabled(has_motion and bgm_path is not None)
        if bgm_path is not None:
            self.bgm_name_label.setText(f"🎵 音樂：{bgm_path.name}")
            self.bgm_name_label.setToolTip(str(bgm_path))
        elif has_motion:
            self.bgm_name_label.setText("🎵 音樂：（未綁定 — 點右方綁定 .mp3/.wav）")
            self.bgm_name_label.setToolTip("")
        else:
            self.bgm_name_label.setText("🎵 音樂：（請先選擇動作）")
            self.bgm_name_label.setToolTip("")

        playing = self.bgm_player.is_playing()
        self.bgm_play_btn.setText("⏸ 暫停" if playing else "▶ 播放")
        self.bgm_play_btn.setEnabled(bgm_path is not None or self.bgm_player.current_path is not None)
        self.bgm_stop_btn.setEnabled(self.bgm_player.current_path is not None and (playing or self.bgm_player.is_paused()))
        self.bgmStateChanged.emit()

    def _browse_bgm_for_current_motion(self) -> None:
        src, _ = self.current_motion_source_and_loop()
        if not src:
            self._error("請先選擇一支動作，再為它綁定音樂檔。")
            return
        path_str, _ = QFileDialog.getOpenFileName(
            self, "選擇這支舞蹈動作的配樂", "", "音樂檔 (*.mp3 *.wav *.m4a *.flac *.ogg)"
        )
        if not path_str:
            return
        audio = Path(path_str)
        self.lib.set_bgm_for_source(src, audio)
        self._say(f"已將音樂「{audio.name}」綁定至動作「{Path(src).stem}」。")
        self._refresh_bgm_ui()

    def _clear_bgm_for_current_motion(self) -> None:
        src, _ = self.current_motion_source_and_loop()
        if not src:
            return
        self.lib.set_bgm_for_source(src, None)
        self.bgm_player.stop()
        self._refresh_bgm_ui()

    def toggle_bgm_playback(self) -> None:
        bgm_path, loop = self.current_bound_bgm()
        if bgm_path is not None and self.bgm_player.current_path != bgm_path:
            self.bgm_player.play(bgm_path, loop=loop, volume=self.bgm_vol_slider.value())
        else:
            if self.bgm_player.current_path is None and bgm_path is not None:
                self.bgm_player.play(bgm_path, loop=loop, volume=self.bgm_vol_slider.value())
            else:
                self.bgm_player.toggle_pause()
        self._refresh_bgm_ui()

    def restart_bgm_playback(self) -> None:
        bgm_path, loop = self.current_bound_bgm()
        target = bgm_path or self.bgm_player.current_path
        if target is not None and target.is_file():
            self.bgm_player.play(target, loop=loop, volume=self.bgm_vol_slider.value())
        self._refresh_bgm_ui()

    def stop_bgm_playback(self) -> None:
        self.bgm_player.stop()
        self._refresh_bgm_ui()

    def _on_bgm_volume_changed(self, val: int) -> None:
        self.bgm_player.set_volume(val)
        if not self._loading:
            self.lib.settings["bgm_volume"] = int(val)
            self.lib.save()

    def _on_bgm_sync_toggled(self, checked: bool) -> None:
        self.bgm_poller.set_enabled(checked)
        if not self._loading:
            self.lib.settings["bgm_sync_keys"] = bool(checked)
            self.lib.save()

    def _on_game_hotkey_f5(self) -> None:
        bgm_path, loop = self.lib.bgm_for_slot(self.current_host_id(), self._active_bgm_slot)
        if bgm_path is None:
            bgm_path, loop = self.current_bound_bgm()
        if bgm_path is not None:
            self.bgm_player.play(bgm_path, loop=loop, volume=self.bgm_vol_slider.value())
            self._refresh_bgm_ui()

    def _on_game_hotkey_f7(self) -> None:
        if self.bgm_player.current_path is not None:
            self.bgm_player.toggle_pause()
            self._refresh_bgm_ui()
        else:
            self._on_game_hotkey_f5()

    def _on_game_hotkey_slot(self, slot: int) -> None:
        host_id = self.current_host_id()
        if (
            self._active_bgm_slot == slot
            and self.bgm_player.is_playing()
            and not self.lib.host_keeps_native_pose(host_id)
        ):
            self.bgm_player.pause()
            self._refresh_bgm_ui()
            return
        self._active_bgm_slot = slot
        bgm_path, loop = self.lib.bgm_for_slot(host_id, slot)
        if bgm_path is not None:
            self.bgm_player.play(bgm_path, loop=loop, volume=self.bgm_vol_slider.value())
        else:
            self.bgm_player.stop()
        self._refresh_bgm_ui()

    def apply_stage(self) -> None:
        problem = self.lib.mods_dir_problem()
        if problem:
            self._error(problem + "\n請到左側「物理與系統設定」指定 WWMI\\Mods 資料夾。")
            return
        host_id = self.current_host_id()
        host_tok = self.host_motion_combo.currentData() or "native"
        active_partners = self._commit_draft_partners_to_settings()
        is_pose = paired_interaction.is_pose_token(host_tok)
        if host_tok == "native" and not active_partners:
            self._error("目前主控設為「保持遊戲原本動作」，且尚未選擇任何要生成的角色。\n請在左側「生成角色模型」選一位角色，或為主控選一支動作！")
            return
        if is_pose and not active_partners:
            self._error("內建雙手互動姿勢需要至少在欄位 #1 選擇一位面前生成的角色，才能自動對齊她的腰部／頭部計算雙臂 IK！")
            return

        # 收集待轉換與綁定槽位的計畫
        inplace_pref = self.partner_inplace_check.isChecked()
        loop_pref = self.partner_loop_check.isChecked()
        use_1to1 = bool(self.paired_1to1_check.isChecked())
        partner_plans: Dict[str, Dict[int, str]] = {}
        for p in active_partners:
            cid = p["character"]
            p_map = dict(self._pending_partner_motions.get(cid, {}))
            if not p_map and not self.lib.slots_of(cid):
                choices = self.lib.motion_choices_for(cid)
                if choices:
                    p_map[1] = choices[0]["token"]
            partner_plans[cid] = p_map

        def job(progress):
            # 1) 所有生成角色的動作自動轉換與槽位掛載（先準備夥伴槽位，供主控內建互動 IK 參照）
            for cid, slot_tokens in partner_plans.items():
                for slot_num, tok in sorted(slot_tokens.items()):
                    if not tok:
                        continue
                    c_clip = self.lib.resolve_motion_token(
                        cid, tok, in_place=inplace_pref, loop=loop_pref, progress=progress,
                        paired_1to1=use_1to1, scale_reference_character=host_id,
                    )
                    if c_clip:
                        self.lib.set_slot(c_clip, slot_num)

            # 2) 主控動作準備
            if is_pose:
                self.lib.set_host_pose_action(host_id, paired_interaction.pose_action_of(host_tok))
            elif host_tok == "native":
                self.lib.set_host_pose_action(host_id, "")
                self.lib.set_host_native_pose(host_id, True)
            else:
                self.lib.set_host_pose_action(host_id, "")
                self.lib.set_host_native_pose(host_id, False)
                h_clip = self.lib.resolve_motion_token(
                    host_id, host_tok, in_place=False, loop=True, progress=progress,
                    paired_1to1=use_1to1, scale_reference_character=host_id,
                )
                if h_clip and not self.lib.slot_of(h_clip):
                    self.lib.set_slot(h_clip, 1)

            # 3) 烘焙物理與部署到 WWMI Mods
            return self.lib.apply_character(host_id, progress=progress)

        def done(notes):
            self._pending_partner_motions.clear()
            if is_pose:
                self._pending_host_motion[host_id] = host_tok
            elif host_tok != "native" and self.lib.slots_of(host_id):
                first_cid = self.lib.slots_of(host_id)[min(self.lib.slots_of(host_id))]
                self._pending_host_motion[host_id] = f"clip:{first_cid}"
            self._load_host_stage(host_id)
            self._sync_library()
            self._say("\n".join(notes))

        self._run_job(job, done)

"""EAI 式未擁有角色生成白名單與同框夥伴設定視窗。"""
from __future__ import annotations

from typing import List

from PySide6.QtWidgets import (
    QComboBox, QDialog, QDialogButtonBox, QDoubleSpinBox, QGridLayout,
    QHBoxLayout, QLabel, QPushButton, QVBoxLayout,
)

import group_bake


class PartnerDialog(QDialog):
    def __init__(self, main_name: str, main_is_custom: bool, candidates: List[dict], current: List[dict], parent=None):
        super().__init__(parent)
        self.live_only = False
        self._candidates = candidates
        self._main_is_custom = main_is_custom
        self.setWindowTitle(f"生成未擁有角色／同框白名單 — {main_name}")
        intro = QLabel(
            f"參考 EAI 模型生成機制，最多可為「{main_name}」掛載 {group_bake.MAX_PARTNERS} 位未擁有角色：\n"
            "• 「EAI 生成（面前）」：在主角面前生成未擁有角色（預設前方 120cm 面對面），遊戲內按 Alt+Insert 生成/收起、Alt+Home / Alt+End（或 Alt+←/→）輪流切換角色（最後一檔為全部同框）、Ctrl+Alt+方向鍵與 Ctrl+Alt+PgUp/PgDn 即時走位旋轉免按 F10！\n"
            "• 「固定同框」：固定站在指定偏移位置一起跳舞／互動（在遊戲內按 F7 可暫停主角自己的動畫；生成的角色會跟著宿主移動）。\n"
            "• 修改站位座標後點「⚡ 僅更新站位（0.01 秒免重烘）」即可瞬間寫入 SpawnConfig.ini，不必重新烘焙緩衝區！"
        )
        intro.setWordWrap(True)

        preset_row = QHBoxLayout()
        btn_whitelist = QPushButton("✨ 一鍵帶入未擁有角色白名單（面前 120cm 面對面）")
        btn_whitelist.clicked.connect(self.fill_eai_whitelist)
        btn_stage = QPushButton("🎵 排成女團 V 字齊舞隊形")
        btn_stage.clicked.connect(self.fill_stage_formation)
        btn_clear = QPushButton("清空全部")
        btn_clear.clicked.connect(self.clear_all)
        for b in (btn_whitelist, btn_stage, btn_clear):
            preset_row.addWidget(b)
        preset_row.addStretch(1)

        grid = QGridLayout()
        headers = ["欄位", "未擁有角色", "生成／顯示方式", "往右 (cm)", "往前 (cm)", "高度 (cm)", "朝向 (度)"]
        for column, text in enumerate(headers):
            grid.addWidget(QLabel(text), 0, column)

        self.rows = []
        for i in range(group_bake.MAX_PARTNERS):
            who = QComboBox()
            who.addItem("（無）", "")
            for c in candidates:
                who.addItem(c["name"], c["id"])

            mode = QComboBox()
            mode.addItem("EAI 生成（面前・可切換）", "spawn")
            mode.addItem("固定同框（並肩演出）", "companion")
            if main_is_custom:
                mode.addItem("替換主角色（原點變身）", "alternate")

            right, forward, up, yaw = QDoubleSpinBox(), QDoubleSpinBox(), QDoubleSpinBox(), QDoubleSpinBox()
            for spin in (right, forward, up):
                spin.setRange(-1000.0, 1000.0)
                spin.setSingleStep(10.0 if spin is not up else 2.0)
                spin.setDecimals(1)
            yaw.setRange(-180.0, 180.0)
            yaw.setSingleStep(15.0)
            yaw.setDecimals(0)

            if i < len(current):
                p = current[i]
                who.setCurrentIndex(max(0, who.findData(p["character"])))
                m_val = group_bake.partner_mode(p)
                if m_val == "alternate" and not main_is_custom:
                    m_val = "spawn"
                mode.setCurrentIndex(max(0, mode.findData(m_val)))
                right.setValue(float(p.get("right", 0.0)))
                forward.setValue(float(p.get("forward", 120.0 if m_val == "spawn" else 0.0)))
                up.setValue(float(p.get("up", 0.0)))
                yaw.setValue(float(p.get("yaw", 180.0 if m_val == "spawn" else 0.0)))
            else:
                mode.setCurrentIndex(0)
                right.setValue(0.0)
                forward.setValue(120.0)
                up.setValue(0.0)
                yaw.setValue(180.0)

            def sync(_=None, mode=mode, spins=(right, forward, up, yaw)):
                is_alt = (mode.currentData() == "alternate")
                for spin in spins:
                    spin.setEnabled(not is_alt)

            mode.currentIndexChanged.connect(sync)
            sync()

            grid.addWidget(QLabel(f"#{i + 1}"), i + 1, 0)
            for col_offset, widget in enumerate((who, mode, right, forward, up, yaw), start=1):
                grid.addWidget(widget, i + 1, col_offset)
            self.rows.append((who, mode, right, forward, up, yaw))

        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.button(QDialogButtonBox.Ok).setText("儲存白名單（需套用到遊戲）")
        live_btn = buttons.addButton("⚡ 僅更新站位（0.01 秒免重烘）", QDialogButtonBox.ActionRole)
        live_btn.setToolTip("若白名單角色成員未變、只微調了前後左右或角度，點此直接更新 SpawnConfig.ini 免重烘！")
        live_btn.clicked.connect(self._accept_live)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)

        layout = QVBoxLayout(self)
        layout.addWidget(intro)
        layout.addLayout(preset_row)
        layout.addLayout(grid)
        layout.addWidget(buttons)
        self.resize(820, 400)

    def _accept_live(self) -> None:
        self.live_only = True
        self.accept()

    def clear_all(self) -> None:
        for who, *_ in self.rows:
            who.setCurrentIndex(0)

    def fill_eai_whitelist(self) -> None:
        preferred = ["shouanren", "changli", "chun", "katixiya", "lili", "yangyang_fmodel"]
        avail = [c["id"] for c in self._candidates]
        ordered = [cid for cid in preferred if cid in avail] + [cid for cid in avail if cid not in preferred]
        for i, (who, mode, right, forward, up, yaw) in enumerate(self.rows):
            if i < len(ordered):
                who.setCurrentIndex(max(0, who.findData(ordered[i])))
                mode.setCurrentIndex(max(0, mode.findData("spawn")))
                # 單一顯示時站在正前方 120cm 面對面；切到「全部同框」時微幅扇形排開不重疊
                spread = 0.0 if i == 0 else (55.0 * ((i + 1) // 2) * (1 if i % 2 == 1 else -1))
                right.setValue(spread)
                forward.setValue(120.0 + abs(spread) * 0.25)
                up.setValue(0.0)
                yaw.setValue(180.0)
            else:
                who.setCurrentIndex(0)

    def fill_stage_formation(self) -> None:
        offsets = [(85.0, -45.0), (-85.0, -45.0), (165.0, -90.0), (-165.0, -90.0), (0.0, -110.0), (0.0, 120.0)]
        active_idx = 0
        for who, mode, right, forward, up, yaw in self.rows:
            if not who.currentData():
                continue
            mode.setCurrentIndex(max(0, mode.findData("companion")))
            rx, fy = offsets[min(active_idx, len(offsets) - 1)]
            right.setValue(rx)
            forward.setValue(fy)
            up.setValue(0.0)
            yaw.setValue(0.0)
            active_idx += 1

    def partners(self) -> List[dict]:
        out = []
        for who, mode, right, forward, up, yaw in self.rows:
            cid = who.currentData()
            if not cid:
                continue
            m_val = mode.currentData()
            out.append({
                "character": cid,
                "mode": m_val,
                "alternate": (m_val == "alternate"),
                "right": right.value(),
                "forward": forward.value(),
                "up": up.value(),
                "yaw": yaw.value(),
            })
        return out

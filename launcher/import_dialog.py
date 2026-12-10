"""匯入動作時的兩個視窗：選擇要套用的角色與槽位、手動指定對不上的骨頭。"""
from __future__ import annotations

from typing import Dict, List

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFormLayout, QLabel, QListWidget,
                               QListWidgetItem, QVBoxLayout)

import retarget


class ImportTargetsDialog(QDialog):
    """同一個動作檔要匯入給哪些角色、放進哪個槽位。"""

    def __init__(self, file_count: int, characters: List[dict], current_id: str, max_slots: int, parent=None):
        super().__init__(parent)
        self.setWindowTitle("匯入動作")
        intro = QLabel(f"要把這 {file_count} 個動作檔匯入給哪些角色？\n"
                       "每位角色的體型不同，動作會各自重新計算；檔案只需要讀取一次。")
        intro.setWordWrap(True)
        self.list = QListWidget()
        for c in characters:
            item = QListWidgetItem(c["name"])
            item.setData(Qt.UserRole, c["id"])
            item.setFlags(item.flags() | Qt.ItemIsUserCheckable)
            item.setCheckState(Qt.Checked if c["id"] == current_id else Qt.Unchecked)
            self.list.addItem(item)
        self.all_check = QCheckBox("全選")
        self.all_check.toggled.connect(self.toggle_all)
        self.slot_box = QComboBox()
        self.slot_box.addItem("先不放進槽位", 0)
        for k in range(1, max_slots + 1):
            self.slot_box.addItem(f"每位角色都放進槽位 {k}", k)
        self.slot_box.setEnabled(file_count == 1)
        self.slot_box.setToolTip("同框或替換的角色要播同一支舞時，把它們放進同一個槽位。一次匯入多個檔案時無法指定。")
        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        for widget in (intro, self.all_check, self.list, self.slot_box, buttons):
            layout.addWidget(widget)
        self.resize(380, 420)

    def toggle_all(self, checked: bool) -> None:
        for i in range(self.list.count()):
            self.list.item(i).setCheckState(Qt.Checked if checked else Qt.Unchecked)

    def characters(self) -> List[str]:
        return [self.list.item(i).data(Qt.UserRole) for i in range(self.list.count())
                if self.list.item(i).checkState() == Qt.Checked]

    def slot(self) -> int:
        return int(self.slot_box.currentData()) if self.slot_box.isEnabled() else 0


class BoneMapDialog(QDialog):
    """來源骨架對不上時，列出缺的骨頭讓使用者從來源骨名裡挑。選過的會記住，下次同一種骨架自動套用。"""

    def __init__(self, file_name: str, report: dict, source_names: List[str], current: Dict[str, str], parent=None):
        super().__init__(parent)
        self.setWindowTitle("指定骨頭對應")
        mapped, missing = report["mapped"], report["missing"]
        intro = QLabel(
            f"「{file_name}」的骨架有 {len(source_names)} 根骨頭，自動對上了 {len(mapped)} 根，"
            f"但有 {len(missing)} 根必要的骨頭找不到。\n請替下面每一項選出來源檔案裡對應的骨頭。"
            "選好後會記住，之後同一種骨架的檔案會自動套用。")
        intro.setWordWrap(True)
        form = QFormLayout()
        self.boxes: Dict[str, QComboBox] = {}
        candidates = report["unused"] + sorted(set(source_names) - set(report["unused"]))   # 還沒用到的排前面
        for target in missing:
            box = QComboBox()
            box.setEditable(True)                       # 可以打字搜尋
            box.addItem("（請選擇）", "")
            for name in candidates:
                box.addItem(name, name)
            if current.get(target) in source_names:
                box.setCurrentIndex(box.findData(current[target]))
            form.addRow(f"{retarget.TARGET_LABELS.get(target, target)}（{target}）", box)
            self.boxes[target] = box
        found = QLabel("已自動對上：" + "、".join(f"{retarget.TARGET_LABELS.get(t, t)}←{s}" for t, s in sorted(mapped.items())
                                           if t in retarget.TARGET_LABELS) if mapped else "沒有任何骨頭自動對上。")
        found.setWordWrap(True)
        found.setStyleSheet("color: gray")
        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        layout.addWidget(intro)
        layout.addLayout(form)
        layout.addWidget(found)
        layout.addWidget(buttons)
        self.resize(560, 420)

    def overrides(self) -> Dict[str, str]:
        result = {}
        for target, box in self.boxes.items():
            index = box.findText(box.currentText())
            name = box.itemData(index) if index >= 0 else ""
            if name:
                result[target] = name
        return result

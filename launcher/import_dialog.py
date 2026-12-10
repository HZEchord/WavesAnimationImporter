"""匯入動作時的兩個視窗：選擇要套用的角色與槽位、手動指定對不上的骨頭。"""
from __future__ import annotations

from pathlib import Path
from typing import Callable, Dict, List

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFileDialog, QFormLayout, QHBoxLayout, QLabel, QLineEdit,
                               QListWidget, QListWidgetItem, QPushButton, QTableWidget, QTableWidgetItem, QVBoxLayout)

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


class MotionImportDialog(QDialog):
    """一個視窗選完「哪些動作」「給哪些角色」「放進哪些槽位」。動作從動作資料夾列出，不用自己找檔案。"""

    def __init__(self, motions: Callable[[], List[dict]], characters: List[dict], current_id: str, max_slots: int,
                 add_folder: Callable[[Path], None], parent=None):
        super().__init__(parent)
        self.setWindowTitle("匯入動作")
        self.motions_source, self.add_folder_callback, self.max_slots = motions, add_folder, max_slots
        self.names = {c["id"]: c["name"] for c in characters}
        self.extra: List[Path] = []
        self.motion_list = QListWidget()
        self.motion_list.itemChanged.connect(self.update_summary)
        add_dir = QPushButton("加入動作資料夾…")
        add_dir.setToolTip("把放 VMD / FBX 的資料夾加進清單，之後每次都會列出裡面的動作。")
        add_dir.clicked.connect(self.add_folder)
        browse = QPushButton("挑個別檔案…")
        browse.clicked.connect(self.browse)
        motion_buttons = QHBoxLayout()
        motion_buttons.addWidget(add_dir)
        motion_buttons.addWidget(browse)
        self.character_list = QListWidget()
        for c in characters:
            item = QListWidgetItem(c["name"])
            item.setData(Qt.UserRole, c["id"])
            item.setFlags(item.flags() | Qt.ItemIsUserCheckable)
            item.setCheckState(Qt.Checked if c["id"] == current_id else Qt.Unchecked)
            self.character_list.addItem(item)
        self.character_list.itemChanged.connect(self.update_summary)
        self.all_check = QCheckBox("全選")
        self.all_check.toggled.connect(self.toggle_all)
        self.slot_box = QComboBox()
        self.slot_box.addItem("先不放進槽位", 0)
        for k in range(1, max_slots + 1):
            self.slot_box.addItem(f"從槽位 {k} 開始依序放", k)
        self.slot_box.setToolTip("勾了幾支動作就依序佔幾個槽位，每位角色都一樣。要在遊戲裡輪流換角色時，各角色的同一槽位必須是同一支舞。")
        self.summary = QLabel()
        self.summary.setWordWrap(True)
        self.summary.setStyleSheet("color: gray")
        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.button(QDialogButtonBox.Ok).setText("匯入")
        buttons.button(QDialogButtonBox.Cancel).setText("取消")
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        self.ok_button = buttons.button(QDialogButtonBox.Ok)
        left, right = QVBoxLayout(), QVBoxLayout()
        left.addWidget(QLabel("① 動作"))
        left.addWidget(self.motion_list, 1)
        left.addLayout(motion_buttons)
        right.addWidget(QLabel("② 給哪些角色"))
        right.addWidget(self.all_check)
        right.addWidget(self.character_list, 1)
        columns = QHBoxLayout()
        columns.addLayout(left, 3)
        columns.addLayout(right, 2)
        layout = QVBoxLayout(self)
        layout.addLayout(columns, 1)
        layout.addWidget(QLabel("③ 槽位"))
        layout.addWidget(self.slot_box)
        layout.addWidget(self.summary)
        layout.addWidget(buttons)
        self.resize(760, 560)
        self.reload()

    def reload(self) -> None:
        checked = {str(p).lower() for p in self.paths()}
        self.motion_list.blockSignals(True)
        self.motion_list.clear()
        listed = self.motions_source()
        known = {str(Path(m["path"]).resolve()).lower() for m in listed}
        listed += [{"path": p, "name": p.stem, "folder": str(p.parent), "owners": set()} for p in self.extra
                   if str(p.resolve()).lower() not in known]
        for m in listed:
            have = f"　已有 {len(m['owners'])} 位角色" if m["owners"] else ""
            item = QListWidgetItem(f"{m['name']}　[{Path(m['path']).suffix[1:].upper()}]{have}")
            item.setToolTip(str(m["path"]))
            item.setData(Qt.UserRole, str(m["path"]))
            item.setFlags(item.flags() | Qt.ItemIsUserCheckable)
            item.setCheckState(Qt.Checked if str(m["path"]).lower() in checked else Qt.Unchecked)
            self.motion_list.addItem(item)
        self.motion_list.blockSignals(False)
        if not listed:
            self.summary.setText("還沒有任何動作檔。按「加入動作資料夾…」選放 VMD / FBX 的資料夾，或「挑個別檔案…」。")
        self.update_summary()

    def add_folder(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "選擇放動作檔的資料夾")
        if folder:
            self.add_folder_callback(Path(folder))
            self.reload()

    def browse(self) -> None:
        paths, _ = QFileDialog.getOpenFileNames(self, "選擇動作檔", "", "動作檔 (*.vmd *.fbx *.json);;所有檔案 (*)")
        if not paths:
            return
        self.extra += [Path(p) for p in paths]
        self.reload()
        wanted = {str(Path(p)).lower() for p in paths}
        for i in range(self.motion_list.count()):
            if self.motion_list.item(i).data(Qt.UserRole).lower() in wanted:
                self.motion_list.item(i).setCheckState(Qt.Checked)

    def toggle_all(self, checked: bool) -> None:
        for i in range(self.character_list.count()):
            self.character_list.item(i).setCheckState(Qt.Checked if checked else Qt.Unchecked)

    def paths(self) -> List[Path]:
        return [Path(self.motion_list.item(i).data(Qt.UserRole)) for i in range(self.motion_list.count())
                if self.motion_list.item(i).checkState() == Qt.Checked]

    def characters(self) -> List[str]:
        return [self.character_list.item(i).data(Qt.UserRole) for i in range(self.character_list.count())
                if self.character_list.item(i).checkState() == Qt.Checked]

    def slot(self) -> int:
        return int(self.slot_box.currentData())

    def update_summary(self, *_) -> None:
        motions, people = len(self.paths()), len(self.characters())
        self.ok_button.setEnabled(bool(motions and people))
        if not self.motion_list.count():
            return
        text = f"將匯入 {motions} 支動作 × {people} 位角色。已經有的不會重複匯入。"
        if motions * people > 30:
            text += f"　數量較多，每支長動作每位角色約佔 15 MB 並需要幾秒到十幾秒。"
        self.summary.setText(text)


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


class PakCharacterDialog(QDialog):
    """列出從本機《鳴潮》遊戲 .pak 掃描到的所有官方角色與外觀，支援搜尋與一鍵批次直讀（免 FModel）。"""

    def __init__(self, game_dir: Path, candidates: List[dict], parent=None):
        super().__init__(parent)
        self.setWindowTitle("從《鳴潮》遊戲封包直讀角色模型（免 FModel）")
        self._candidates = candidates
        unimported_cnt = sum(1 for c in candidates if not c["imported"])

        intro = QLabel(
            f"已唯讀掃描《鳴潮》遊戲封包（<code>{game_dir}</code>）：共發現 <b>{len(candidates)}</b> 位角色／外觀模型"
            f"（尚有 <b>{unimported_cnt}</b> 位未載入）。\n勾選要載入的角色後按「開始直讀」，即可直接解出骨架、碰撞體與原生 BC7 貼圖供雙人舞台生成！"
        )
        intro.setWordWrap(True)

        top_row = QHBoxLayout()
        self.search_edit = QLineEdit()
        self.search_edit.setPlaceholderText("🔍 搜尋角色名稱或代號（如：守岸人、長離、卡提希亞、外觀…）")
        self.search_edit.textChanged.connect(self._apply_filter)
        btn_unimp = QPushButton("勾選全部未載入")
        btn_unimp.clicked.connect(self._select_unimported)
        btn_none = QPushButton("全部取消")
        btn_none.clicked.connect(self._select_none)
        top_row.addWidget(self.search_edit, 1)
        top_row.addWidget(btn_unimp)
        top_row.addWidget(btn_none)

        self.list = QListWidget()
        for item_data in candidates:
            suffix = "　[已在角色庫，勾選可重讀更新]" if item_data["imported"] else "　[未載入]"
            it = QListWidgetItem(f"{item_data['name']}  ({item_data['char_id']}){suffix}")
            it.setData(Qt.UserRole, item_data)
            it.setFlags(it.flags() | Qt.ItemIsUserCheckable)
            it.setCheckState(Qt.Unchecked if item_data["imported"] else Qt.Checked)
            self.list.addItem(it)
        self.list.itemChanged.connect(self._update_summary)

        self.summary = QLabel()
        self.summary.setStyleSheet("color: #93a9c2")
        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.button(QDialogButtonBox.Ok).setText("⚡ 開始直讀載入")
        buttons.button(QDialogButtonBox.Cancel).setText("取消")
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        self.ok_btn = buttons.button(QDialogButtonBox.Ok)

        layout = QVBoxLayout(self)
        layout.addWidget(intro)
        layout.addLayout(top_row)
        layout.addWidget(self.list, 1)
        layout.addWidget(self.summary)
        layout.addWidget(buttons)
        self.resize(620, 520)
        self._update_summary()

    def _apply_filter(self, text: str) -> None:
        kw = text.strip().lower()
        for i in range(self.list.count()):
            it = self.list.item(i)
            d = it.data(Qt.UserRole)
            hit = (not kw) or (kw in d["name"].lower()) or (kw in d["char_id"].lower()) or (kw in d["model_stem"].lower())
            it.setHidden(not hit)

    def _select_unimported(self) -> None:
        self.list.blockSignals(True)
        for i in range(self.list.count()):
            it = self.list.item(i)
            if not it.isHidden():
                it.setCheckState(Qt.Unchecked if it.data(Qt.UserRole)["imported"] else Qt.Checked)
        self.list.blockSignals(False)
        self._update_summary()

    def _select_none(self) -> None:
        self.list.blockSignals(True)
        for i in range(self.list.count()):
            self.list.item(i).setCheckState(Qt.Unchecked)
        self.list.blockSignals(False)
        self._update_summary()

    def selected_items(self) -> List[dict]:
        return [self.list.item(i).data(Qt.UserRole) for i in range(self.list.count())
                if self.list.item(i).checkState() == Qt.Checked]

    def _update_summary(self, *_) -> None:
        sel = self.selected_items()
        self.ok_btn.setEnabled(bool(sel))
        self.summary.setText(f"已勾選 {len(sel)} 位角色（平均每位約需 1.5～4 秒，全程唯讀不修改任何遊戲檔案）。")


class WwmiModImportDialog(QDialog):
    """匯入社群下載之外部 WWMI 角色外觀 Mod（支援直接挑 Mod 資料夾或 .zip 壓縮包）。"""

    def __init__(self, characters: List[dict], hosts: List[dict], default_dir: str = "",
                 guess_fn: Callable[[Path, List[dict]], str] = lambda p, cs: cs[0]["id"], parent=None):
        super().__init__(parent)
        self.setWindowTitle("匯入外部 WWMI 角色外觀 Mod")
        self._characters = characters
        self._default_dir = default_dir
        self._guess_fn = guess_fn

        self.source_edit = QLineEdit()
        self.source_edit.setPlaceholderText("請選擇下載好的 WWMI 角色外觀 Mod 資料夾或 .zip 壓縮檔…")
        self.source_edit.textChanged.connect(self._on_source_changed)
        pick_dir_btn = QPushButton("📂 選資料夾…")
        pick_dir_btn.clicked.connect(self._pick_folder)
        pick_zip_btn = QPushButton("📦 選 .zip…")
        pick_zip_btn.clicked.connect(self._pick_zip)
        src_row = QHBoxLayout()
        src_row.addWidget(self.source_edit, 1)
        src_row.addWidget(pick_dir_btn)
        src_row.addWidget(pick_zip_btn)

        self.base_combo = QComboBox()
        self.base_combo.setEditable(True)
        for c in characters:
            if c.get("source_kind") == "wwmi_mod":
                continue
            self.base_combo.addItem(f"{c['name']} ({c['id']})", c["id"])
        self.base_combo.currentIndexChanged.connect(self._sync_default_name)

        self.name_edit = QLineEdit()
        self.host_combo = QComboBox()
        for h in hosts:
            self.host_combo.addItem(h["name"], h["id"])

        form = QFormLayout()
        form.addRow("外觀 Mod 來源：", src_row)
        form.addRow("套用基底角色骨架：", self.base_combo)
        form.addRow("角色庫顯示名稱：", self.name_edit)
        form.addRow("單獨替換宿主：", self.host_combo)

        hint = QLabel(
            "說明：將自動解析該 WWMI 外觀 Mod 的 .ini 預設組件、頂點權重與 .dds 貼圖，對接至所選基底角色的骨架與胸骨／頭髮物理；"
            "完成後即可在男漂泊者面前生成此外觀、播放任意 VMD/FBX 動作並進行雙人互動！"
        )
        hint.setWordWrap(True)
        hint.setStyleSheet("color: #93a9c2")

        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.button(QDialogButtonBox.Ok).setText("👗 轉換並加入角色庫")
        buttons.button(QDialogButtonBox.Cancel).setText("取消")
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        self.ok_btn = buttons.button(QDialogButtonBox.Ok)
        self.ok_btn.setEnabled(False)

        layout = QVBoxLayout(self)
        layout.addLayout(form)
        layout.addWidget(hint)
        layout.addWidget(buttons)
        self.resize(580, 275)

    def _pick_folder(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "選擇外部 WWMI 角色外觀 Mod 資料夾", self._default_dir)
        if folder:
            self.source_edit.setText(str(Path(folder)))

    def _pick_zip(self) -> None:
        path, _ = QFileDialog.getOpenFileName(
            self, "選擇外部 WWMI 外觀壓縮包或 .ini", self._default_dir,
            "WWMI 外觀壓縮包或設定 (*.zip *.ini);;所有檔案 (*)",
        )
        if path:
            p = Path(path)
            self.source_edit.setText(str(p.parent if p.suffix.lower() == ".ini" else p))

    def _on_source_changed(self, text: str) -> None:
        p = Path(text.strip().strip('"')) if text.strip() else None
        valid = bool(p and (p.is_dir() or (p.is_file() and p.suffix.lower() == ".zip")))
        self.ok_btn.setEnabled(valid)
        if valid and p is not None:
            guessed = self._guess_fn(p, self._characters)
            idx = self.base_combo.findData(guessed)
            if idx >= 0:
                self.base_combo.blockSignals(True)
                self.base_combo.setCurrentIndex(idx)
                self.base_combo.blockSignals(False)
            self._sync_default_name()

    def _sync_default_name(self, *_) -> None:
        src = self.mod_source()
        stem = src.stem if src else "Mod"
        raw_label = self.base_combo.currentText().split(" (", 1)[0].replace("（生成用）", "").replace("（男・生成用）", "")
        self.name_edit.setText(f"{raw_label} [外觀: {stem}]")

    def mod_source(self) -> Optional[Path]:
        txt = self.source_edit.text().strip().strip('"')
        return Path(txt) if txt else None

    def base_character_id(self) -> str:
        idx = self.base_combo.currentIndex()
        if idx >= 0 and self.base_combo.itemData(idx):
            return str(self.base_combo.itemData(idx))
        m = re.search(r"\(([a-z0-9_]+)\)\s*$", self.base_combo.currentText())
        return m.group(1) if m else ""

    def display_name(self) -> str:
        return self.name_edit.text().strip()

    def host_id(self) -> str:
        return str(self.host_combo.currentData() or "yangyang")


class PartsDialog(QDialog):
    """列出角色模型的每一塊，讓使用者改它算哪個部位（決定用宿主的哪一種著色）或隱藏。"""

    def __init__(self, character_name: str, parts: List[dict], kinds: List[tuple], parent=None):
        super().__init__(parent)
        self.setWindowTitle(f"部位分配 — {character_name}")
        intro = QLabel("每一塊模型會借用宿主對應部位的著色方式來畫。自動判斷是依材質名稱猜的；"
                       "如果某一塊顏色或光影不對、或沒有出現，可以在這裡改它的部位，或選「隱藏」不畫。\n"
                       "改完要重新按「套用到遊戲」，動作不需要重新計算。")
        intro.setWordWrap(True)
        self.table = QTableWidget(len(parts), 3)
        self.table.setHorizontalHeaderLabels(["材質", "頂點數", "部位"])
        self.table.verticalHeader().setVisible(False)
        self.boxes = {}
        self.auto = {p["section"]: p["auto_kind"] for p in parts}
        for row, part in enumerate(parts):
            name = QTableWidgetItem(part["material"])
            name.setFlags(name.flags() & ~Qt.ItemIsEditable)
            count = QTableWidgetItem(str(part["vertex_count"]))
            count.setFlags(count.flags() & ~Qt.ItemIsEditable)
            box = QComboBox()
            for kind, label in kinds:
                box.addItem(label + ("（自動判斷）" if kind == part["auto_kind"] else ""), kind)
            box.setCurrentIndex(max(0, box.findData(part["kind"])))
            self.table.setItem(row, 0, name)
            self.table.setItem(row, 1, count)
            self.table.setCellWidget(row, 2, box)
            self.boxes[part["section"]] = box
        self.table.resizeColumnsToContents()
        self.table.horizontalHeader().setStretchLastSection(True)
        reset = QPushButton("全部還原成自動判斷")
        reset.clicked.connect(self.reset)
        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        for widget in (intro, self.table, reset, buttons):
            layout.addWidget(widget)
        self.resize(640, 460)

    def reset(self) -> None:
        for section, box in self.boxes.items():
            box.setCurrentIndex(max(0, box.findData(self.auto[section])))

    def kinds(self) -> Dict[int, str]:
        return {section: box.currentData() for section, box in self.boxes.items()}

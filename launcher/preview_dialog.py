"""在啟動器裡預覽動作：把骨架畫成線條人播放，不用進遊戲就能看動作方向、姿勢和裁切範圍對不對。

畫的是骨架不是模型，所以看不到衣服和臉；頭髮、衣襬的擺動要等這支動作套用過（有烘焙快取）才會顯示。
"""
from __future__ import annotations

from pathlib import Path
from typing import List, Optional, Tuple

import numpy as np
from PySide6.QtCore import QPointF, Qt, QTimer
from PySide6.QtGui import QColor, QPainter, QPen
from PySide6.QtWidgets import (QCheckBox, QDialog, QHBoxLayout, QLabel, QPushButton, QSlider, QVBoxLayout, QWidget)

import body_anim

CHUNK = 400


def joint_positions(skeleton: body_anim.Skeleton, clip: dict) -> Tuple[np.ndarray, bool]:
    """回傳 (F, N, 3) 的關節位置（元件空間，公分）與是否含頭髮衣襬擺動。"""
    frames, count = clip["frame_count"], len(skeleton.names)
    bind_pos = skeleton.bind[:, :3, 3]
    cache = clip.get("_skin_cache")
    if cache and Path(cache).is_file():
        skin = np.load(cache, mmap_mode="r")
        if skin.shape == (frames, count, 4, 4):
            out = np.empty((frames, count, 3), dtype=np.float32)
            for start in range(0, frames, CHUNK):
                part = np.asarray(skin[start:start + CHUNK], dtype=np.float32)
                out[start:start + CHUNK] = np.einsum("fnij,nj->fni", part[:, :, :3, :3], bind_pos) + part[:, :, :3, 3]
            return out, True
    local = skeleton.locals_from_clip(clip)
    out = np.empty((frames, count, 3), dtype=np.float32)
    for start in range(0, frames, CHUNK):
        out[start:start + CHUNK] = skeleton.fk(local[start:start + CHUNK])[:, :, :3, 3]
    return out, False


def bone_groups(skeleton: body_anim.Skeleton) -> List[Tuple[int, int, str]]:
    """要畫的線段：[(父, 子, 種類)]。種類決定顏色：body / hair / cloth / chest。臉部和零碎的輔助骨不畫。"""
    lines = []
    for i, parent in enumerate(skeleton.parents):
        if parent < 0 or skeleton.parents[parent] < 0:      # 根骨到骨盆那條線只是從地面拉上來的直線，不畫
            continue
        name = skeleton.names[i]
        if name.startswith(body_anim.DRIVEN_PREFIX):
            if any(tag in name for tag in ("Twist", "Footsteps", "Prop")):
                continue
            lines.append((parent, i, "body"))
        else:
            kind = body_anim.spring_kind(name)
            if kind:
                lines.append((parent, i, kind))
    return lines


class SkeletonView(QWidget):
    COLORS = {"body": QColor(235, 235, 235), "hair": QColor(240, 200, 90), "cloth": QColor(110, 180, 255), "chest": QColor(255, 140, 170)}

    def __init__(self, positions: np.ndarray, lines: List[Tuple[int, int, str]], centre_bone: int, parent=None):
        super().__init__(parent)
        self.positions, self.lines = positions, lines
        self.frame, self.yaw, self.follow = 0, 0.0, True
        self.drag: Optional[float] = None
        used = sorted({i for line in lines for i in line[:2]})
        cloud = positions[:, used]
        self.height = float(max(cloud[..., 2].max() - min(cloud[..., 2].min(), 0.0), 50.0))
        self.root = np.asarray(positions[:, centre_bone, :2])
        self.reach = float(max(np.percentile(np.abs(cloud[..., :2] - self.root[:, None, :]), 99.5), 30.0))
        self.setMinimumSize(420, 420)
        self.setCursor(Qt.OpenHandCursor)

    def mousePressEvent(self, event):
        self.drag = event.position().x()

    def mouseMoveEvent(self, event):
        if self.drag is not None:
            self.yaw += (event.position().x() - self.drag) * 0.6
            self.drag = event.position().x()
            self.update()

    def mouseReleaseEvent(self, event):
        self.drag = None

    def paintEvent(self, event):
        painter = QPainter(self)
        painter.setRenderHint(QPainter.Antialiasing)
        painter.fillRect(self.rect(), QColor(28, 30, 34))
        w, h = self.width(), self.height_px()
        scale = min(w / (2.4 * self.reach), h / (1.25 * self.height))
        pose = self.positions[self.frame]
        centre = self.root[self.frame] if self.follow else self.root[0]
        rad = np.radians(self.yaw)
        c, s = np.cos(rad), np.sin(rad)
        dx, dy = pose[:, 0] - centre[0], pose[:, 1] - centre[1]
        sx = w / 2 + (dx * c + dy * s) * scale                      # 角色面向 +Y、左手在 +X：正面看時左手在畫面右邊
        depth = -dx * s + dy * c
        ground = h * 0.92
        sy = ground - pose[:, 2] * scale
        painter.setPen(QPen(QColor(70, 74, 82), 1))
        painter.drawLine(QPointF(0, ground), QPointF(w, ground))
        order = sorted(self.lines, key=lambda line: depth[line[1]])  # 遠的先畫
        for parent, child, kind in order:
            colour = QColor(self.COLORS[kind])
            colour.setAlpha(255 if depth[child] >= 0 else 150)
            painter.setPen(QPen(colour, 2.4 if kind == "body" else 1.3, Qt.SolidLine, Qt.RoundCap))
            painter.drawLine(QPointF(sx[parent], sy[parent]), QPointF(sx[child], sy[child]))

    def height_px(self) -> int:
        return super().height()


class PreviewDialog(QDialog):
    def __init__(self, title: str, skeleton: body_anim.Skeleton, clip: dict, trim: Optional[Tuple[float, float]] = None, parent=None):
        super().__init__(parent)
        self.setWindowTitle(f"預覽 — {title}")
        positions, with_springs = joint_positions(skeleton, clip)
        self.fps, self.frames, self.loop = float(clip["fps"]), int(clip["frame_count"]), bool(clip.get("loop", True))
        centre = skeleton.index.get("Bip001Pelvis", 0)
        self.view = SkeletonView(positions, bone_groups(skeleton), centre)
        self.slider = QSlider(Qt.Horizontal)
        self.slider.setRange(0, self.frames - 1)
        self.slider.valueChanged.connect(self.seek)
        self.play_button = QPushButton("暫停")
        self.play_button.clicked.connect(self.toggle)
        self.time_label = QLabel()
        self.follow_check = QCheckBox("鏡頭跟著角色")
        self.follow_check.setChecked(True)
        self.follow_check.toggled.connect(self.set_follow)
        controls = QHBoxLayout()
        for widget in (self.play_button, self.slider, self.time_label, self.follow_check):
            controls.addWidget(widget, 1 if widget is self.slider else 0)
        note = ("白＝身體　黃＝頭髮　藍＝衣襬　粉＝胸部。拖曳畫面可旋轉。" if with_springs else
                "白＝身體。這支動作還沒套用過，頭髮和衣襬的擺動要套用後才看得到。拖曳畫面可旋轉。")
        if trim:
            note += f"\n已設定只播放 {trim[0]:.1f} 到 {trim[1]:.1f} 秒；這裡顯示的就是裁切後的範圍。"
        hint = QLabel(note)
        hint.setWordWrap(True)
        hint.setStyleSheet("color: gray")
        layout = QVBoxLayout(self)
        layout.addWidget(self.view, 1)
        layout.addLayout(controls)
        layout.addWidget(hint)
        self.timer = QTimer(self)
        self.timer.timeout.connect(self.advance)
        self.timer.start(max(15, int(1000 / self.fps)))
        self.seek(0)
        self.resize(560, 640)

    def set_follow(self, on: bool) -> None:
        self.view.follow = on
        self.view.update()

    def toggle(self) -> None:
        if self.timer.isActive():
            self.timer.stop()
            self.play_button.setText("播放")
        else:
            if self.slider.value() >= self.frames - 1:
                self.slider.setValue(0)
            self.timer.start()
            self.play_button.setText("暫停")

    def advance(self) -> None:
        nxt = self.slider.value() + 1
        if nxt >= self.frames:
            if not self.loop:
                self.toggle()
                return
            nxt = 0
        self.slider.setValue(nxt)

    def seek(self, frame: int) -> None:
        self.view.frame = frame
        self.time_label.setText(f"{frame / self.fps:5.1f} / {(self.frames - 1) / self.fps:.1f} 秒")
        self.view.update()

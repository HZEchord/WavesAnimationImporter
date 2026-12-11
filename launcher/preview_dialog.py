"""在啟動器裡 3D 預覽單人動作與雙人／多人互動舞台：
支援滑鼠左鍵旋轉（水平 Yaw ＋ 垂直俯仰 Pitch）、右鍵平移、滾輪縮放、50cm 地面格線、
雙人相對站位與雙臂 IK 接觸檢視，以及自訂角色模型輕量輪廓點雲顯示。
"""
from __future__ import annotations

from pathlib import Path
from typing import Dict, List, Optional, Tuple

import numpy as np
from PySide6.QtCore import QPointF, QRectF, Qt, QTimer
from PySide6.QtGui import QColor, QFont, QPainter, QPen, QPolygonF
from PySide6.QtWidgets import (
    QCheckBox, QComboBox, QDialog, QHBoxLayout, QLabel, QPushButton, QSlider, QVBoxLayout, QWidget,
)

import body_anim
import group_bake

CHUNK = 400

ACTOR_PALETTES: Tuple[Dict[str, QColor], ...] = (
    # 0: 主控（天空藍）
    {
        "body": QColor(94, 174, 248),
        "hair": QColor(240, 205, 105),
        "cloth": QColor(125, 210, 255),
        "chest": QColor(255, 150, 185),
        "cloud": QColor(120, 190, 255, 95),
        "accent": QColor(186, 224, 255),
    },
    # 1: 生成角色 #1（暖珊瑚橘）
    {
        "body": QColor(249, 174, 108),
        "hair": QColor(255, 218, 120),
        "cloth": QColor(255, 150, 195),
        "chest": QColor(255, 120, 165),
        "cloud": QColor(255, 190, 140, 105),
        "accent": QColor(255, 226, 194),
    },
    # 2: 生成角色 #2（青綠）
    {
        "body": QColor(62, 204, 192),
        "hair": QColor(235, 215, 120),
        "cloth": QColor(130, 235, 220),
        "chest": QColor(255, 150, 190),
        "cloud": QColor(90, 220, 205, 95),
        "accent": QColor(180, 245, 238),
    },
    # 3: 生成角色 #3（薰衣草紫）
    {
        "body": QColor(185, 142, 255),
        "hair": QColor(245, 215, 140),
        "cloth": QColor(210, 175, 255),
        "chest": QColor(255, 155, 205),
        "cloud": QColor(195, 160, 255, 95),
        "accent": QColor(228, 210, 255),
    },
)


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


def _world_transforms_for_preview(skeleton: body_anim.Skeleton, clip: dict) -> Tuple[np.ndarray, np.ndarray, bool]:
    """回傳 (positions (F,N,3), skin_mats (F,N,4,4), with_springs)。"""
    frames, count = int(clip["frame_count"]), len(skeleton.names)
    bind_pos = skeleton.bind[:, :3, 3].astype(np.float32)
    cache = clip.get("_skin_cache")
    if cache and Path(cache).is_file():
        skin_mmap = np.load(cache, mmap_mode="r")
        if skin_mmap.shape == (frames, count, 4, 4):
            skin = np.asarray(skin_mmap, dtype=np.float32)
            pos = np.einsum("fnij,nj->fni", skin[:, :, :3, :3], bind_pos) + skin[:, :, :3, 3]
            return pos, skin, True
    local = skeleton.locals_from_clip(clip)
    inv_bind = skeleton.inv_bind.astype(np.float32)
    pos = np.empty((frames, count, 3), dtype=np.float32)
    skin = np.empty((frames, count, 4, 4), dtype=np.float32)
    for start in range(0, frames, CHUNK):
        w = skeleton.fk(local[start:start + CHUNK]).astype(np.float32)
        pos[start:start + CHUNK] = w[:, :, :3, 3]
        skin[start:start + CHUNK] = np.einsum("fnij,njk->fnik", w, inv_bind)
    return pos, skin, False


def sample_mesh_silhouette(skeleton: body_anim.Skeleton, max_points: int = 1800) -> Optional[Tuple[np.ndarray, np.ndarray]]:
    """從自訂角色 Meshes/Position.buf + Blend8.buf + Index.buf 抽樣輕量模型頂點與主導骨骼索引，
    回傳 (bind_pts (K, 3) float32, skel_bones (K,) int32)，供 3D 預覽即時蒙皮顯示服裝／臉部輪廓。"""
    if not skeleton.custom_mesh or skeleton.mesh_dir is None:
        return None
    pos_path = skeleton.mesh_dir / "Position.buf"
    b8_path = skeleton.mesh_dir / "Blend8.buf"
    idx_path = skeleton.mesh_dir / "Index.buf"
    if not (pos_path.is_file() and b8_path.is_file() and idx_path.is_file()):
        return None
    try:
        total_v = int(pos_path.stat().st_size // 12)
        if total_v <= 0 or b8_path.stat().st_size != total_v * 8:
            return None
        pos = np.frombuffer(pos_path.read_bytes(), dtype="<f4").reshape(total_v, 3)
        b8 = np.frombuffer(b8_path.read_bytes(), dtype=np.uint8).reshape(total_v, 8)
        idx_buf = np.frombuffer(idx_path.read_bytes(), dtype="<u4")

        vert_bone = np.full(total_v, -1, dtype=np.int32)
        for sec in skeleton.sections:
            fi = int(sec.get("first_index", 0))
            ic = int(sec.get("index_count", 0))
            if ic <= 0 or fi + ic > len(idx_buf):
                continue
            sec_verts = np.unique(idx_buf[fi:fi + ic])
            sec_verts = sec_verts[sec_verts < total_v]
            if len(sec_verts) == 0:
                continue
            to_skel = {int(k): int(v) for k, v in sec.get("local_to_skeleton", {}).items()}
            max_loc = max(to_skel.keys(), default=0) + 1
            lut = np.zeros(max(max_loc, 256), dtype=np.int32)
            for k_loc, v_sk in to_skel.items():
                if 0 <= k_loc < len(lut):
                    lut[k_loc] = v_sk
            dom_slot = np.argmax(b8[sec_verts, 4:8], axis=1)
            loc_joint = b8[sec_verts, dom_slot]
            vert_bone[sec_verts] = lut[loc_joint]

        valid = np.flatnonzero((vert_bone >= 0) & (vert_bone < len(skeleton.names)))
        if len(valid) == 0:
            return None
        stride = max(1, len(valid) // max_points)
        picked = valid[::stride][:max_points]
        return pos[picked].astype(np.float32).copy(), vert_bone[picked].copy()
    except Exception:
        return None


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


def build_stage_actor(
    name: str,
    skeleton: body_anim.Skeleton,
    clip: dict,
    right_cm: float = 0.0,
    forward_cm: float = 0.0,
    up_cm: float = 0.0,
    yaw_deg: float = 0.0,
    palette_index: int = 0,
    ghost: bool = False,
) -> dict:
    """建立 StagePreviewDialog 用的單一角色 3D 預覽資料包（已套用相對舞台站位矩陣）。"""
    pos_local, skin_local, with_springs = _world_transforms_for_preview(skeleton, clip)
    P = group_bake.placement_matrix(right_cm=right_cm, forward_cm=forward_cm, up_cm=up_cm, yaw_deg=yaw_deg).astype(np.float32)
    rot_p, trans_p = P[:3, :3], P[:3, 3]
    pos_world = np.einsum("ij,fnj->fni", rot_p, pos_local) + trans_p[None, None, :]
    skin_world = np.einsum("ij,fnjk->fnik", P, skin_local)
    sil = sample_mesh_silhouette(skeleton)
    key_joints = [
        skeleton.index[k]
        for k in ("Bip001Head", "Bip001LHand", "Bip001RHand", "Bip001LFoot", "Bip001RFoot")
        if k in skeleton.index
    ]
    return {
        "name": name,
        "positions": pos_world,
        "skin": skin_world,
        "lines": bone_groups(skeleton),
        "pelvis": skeleton.index.get("Bip001Pelvis", 0),
        "head": skeleton.index.get("Bip001Head", skeleton.index.get("Bip001Pelvis", 0)),
        "hands": [skeleton.index[k] for k in ("Bip001LHand", "Bip001RHand") if k in skeleton.index],
        "key_joints": key_joints,
        "silhouette": sil,
        "frames": int(pos_world.shape[0]),
        "fps": float(clip.get("fps", 30.0)),
        "loop": bool(clip.get("loop", True)),
        "with_springs": with_springs,
        "placement": (float(right_cm), float(forward_cm), float(up_cm), float(yaw_deg)),
        "palette": ACTOR_PALETTES[palette_index % len(ACTOR_PALETTES)],
        "ghost": bool(ghost),
    }


class SkeletonView(QWidget):
    COLORS = {"body": QColor(235, 235, 235), "hair": QColor(240, 200, 90), "cloth": QColor(110, 180, 255), "chest": QColor(255, 140, 170)}

    def __init__(self, positions: np.ndarray, lines: List[Tuple[int, int, str]], centre_bone: int, parent=None):
        super().__init__(parent)
        self.positions, self.lines = positions, lines
        self.frame, self.yaw, self.pitch, self.zoom, self.follow = 0, 0.0, 12.0, 1.0, True
        self.pan_x, self.pan_y = 0.0, 0.0
        self._drag_pos: Optional[QPointF] = None
        self._drag_btn = Qt.NoButton
        used = sorted({i for line in lines for i in line[:2]}) or [0]
        cloud = positions[:, used]
        self.height = float(max(cloud[..., 2].max() - min(cloud[..., 2].min(), 0.0), 50.0))
        self.root = np.asarray(positions[:, centre_bone, :2])
        self.reach = float(max(np.percentile(np.abs(cloud[..., :2] - self.root[:, None, :]), 99.5), 30.0))
        self.setMinimumSize(420, 420)
        self.setCursor(Qt.OpenHandCursor)

    def mousePressEvent(self, event):
        self._drag_pos = event.position()
        self._drag_btn = event.button()
        self.setCursor(Qt.ClosedHandCursor)

    def mouseMoveEvent(self, event):
        if self._drag_pos is not None:
            dx = event.position().x() - self._drag_pos.x()
            dy = event.position().y() - self._drag_pos.y()
            if self._drag_btn == Qt.RightButton:
                self.pan_x += dx
                self.pan_y += dy
            else:
                self.yaw += dx * 0.6
                self.pitch = max(-60.0, min(75.0, self.pitch + dy * 0.45))
            self._drag_pos = event.position()
            self.update()

    def mouseReleaseEvent(self, event):
        self._drag_pos = None
        self._drag_btn = Qt.NoButton
        self.setCursor(Qt.OpenHandCursor)

    def wheelEvent(self, event):
        factor = 1.12 if event.angleDelta().y() > 0 else (1.0 / 1.12)
        self.zoom = max(0.35, min(4.0, self.zoom * factor))
        self.update()

    def _project(self, pts: np.ndarray, centre_xy: np.ndarray, scale: float, cx_px: float, ground_py: float):
        rad_y = np.radians(self.yaw)
        rad_p = np.radians(self.pitch)
        cy, sy = np.cos(rad_y), np.sin(rad_y)
        cp, sp = np.cos(rad_p), np.sin(rad_p)
        dx = pts[:, 0] - centre_xy[0]
        dy = pts[:, 1] - centre_xy[1]
        dz = pts[:, 2]
        rx = dx * cy + dy * sy
        ry = -dx * sy + dy * cy
        sx = cx_px + rx * scale
        scr_y = ground_py - (dz * cp - ry * sp) * scale
        depth = ry * cp + dz * sp
        return sx, scr_y, depth

    def paintEvent(self, event):
        painter = QPainter(self)
        painter.setRenderHint(QPainter.Antialiasing)
        painter.fillRect(self.rect(), QColor(24, 28, 36))
        w, h = self.width(), self.height_px()
        scale = min(w / (2.4 * self.reach), h / (1.35 * self.height)) * self.zoom
        pose = self.positions[self.frame]
        centre = self.root[self.frame] if self.follow else self.root[0]
        cx_px = w * 0.5 + self.pan_x
        ground_py = h * 0.86 + self.pan_y

        # 畫 50cm 3D 地面格線
        grid_pts = []
        for g in range(-150, 151, 50):
            grid_pts.append(([centre[0] - 150, centre[1] + g, 0.0], [centre[0] + 150, centre[1] + g, 0.0]))
            grid_pts.append(([centre[0] + g, centre[1] - 150, 0.0], [centre[0] + g, centre[1] + 150, 0.0]))
        g_arr = np.array([p for seg in grid_pts for p in seg], dtype=np.float32)
        gx, gy, _ = self._project(g_arr, centre, scale, cx_px, ground_py)
        painter.setPen(QPen(QColor(46, 54, 68), 1.0))
        for k in range(0, len(gx), 2):
            painter.drawLine(QPointF(gx[k], gy[k]), QPointF(gx[k + 1], gy[k + 1]))

        sx, sy, depth = self._project(pose, centre, scale, cx_px, ground_py)
        order = sorted(self.lines, key=lambda line: depth[line[1]])
        for parent, child, kind in order:
            colour = QColor(self.COLORS[kind])
            colour.setAlpha(255 if depth[child] >= 0 else 155)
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
        note = ("白＝身體　黃＝頭髮　藍＝衣襬　粉＝胸部。左鍵拖曳旋轉／俯仰、右鍵平移、滾輪縮放。" if with_springs else
                "白＝身體。這支動作還沒套用過，頭髮和衣襬的擺動要套用後才看得到。左鍵拖曳旋轉／俯仰、右鍵平移、滾輪縮放。")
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
        self.resize(600, 660)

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
        self.time_label.setText(f"{frame / self.fps:5.1f} / {(self.frames - 1) / max(self.fps, 1.0):.1f} 秒")
        self.view.update()


class StageCanvasView(QWidget):
    """雙人／多人互動舞台 3D 預覽畫布：同台繪製主控與所有生成角色的站位、雙臂 IK 接觸點與模型輪廓點雲。"""

    def __init__(self, actors: List[dict], base_fps: float = 30.0, parent=None):
        super().__init__(parent)
        self.actors = actors
        self.base_fps = max(float(base_fps), 1.0)
        self.frame = 0
        self.yaw = 32.0
        self.pitch = 16.0
        self.zoom = 1.0
        self.pan_x = 0.0
        self.pan_y = 0.0
        self.show_silhouette = True
        self.show_labels = True
        self._drag_pos: Optional[QPointF] = None
        self._drag_btn = Qt.NoButton

        all_pts = []
        for a in actors:
            used = sorted({i for ln in a["lines"] for i in ln[:2]}) or [0]
            all_pts.append(a["positions"][:, used].reshape(-1, 3))
        merged = np.concatenate(all_pts, axis=0) if all_pts else np.zeros((1, 3), dtype=np.float32)
        self.center_xy = np.mean(merged[:, :2], axis=0)
        self.stage_height = float(max(merged[:, 2].max() - min(merged[:, 2].min(), 0.0), 140.0))
        span_xy = float(np.percentile(np.abs(merged[:, :2] - self.center_xy[None, :]), 99.0)) if len(merged) else 80.0
        self.stage_reach = float(max(span_xy, 75.0))
        self.setMinimumSize(640, 480)
        self.setCursor(Qt.OpenHandCursor)

    def reset_camera(self) -> None:
        self.yaw, self.pitch, self.zoom = 32.0, 16.0, 1.0
        self.pan_x, self.pan_y = 0.0, 0.0
        self.update()

    def mousePressEvent(self, event):
        self._drag_pos = event.position()
        self._drag_btn = event.button()
        self.setCursor(Qt.ClosedHandCursor)

    def mouseMoveEvent(self, event):
        if self._drag_pos is not None:
            dx = event.position().x() - self._drag_pos.x()
            dy = event.position().y() - self._drag_pos.y()
            if self._drag_btn == Qt.RightButton:
                self.pan_x += dx
                self.pan_y += dy
            else:
                self.yaw += dx * 0.55
                self.pitch = max(-60.0, min(78.0, self.pitch + dy * 0.45))
            self._drag_pos = event.position()
            self.update()

    def mouseReleaseEvent(self, event):
        self._drag_pos = None
        self._drag_btn = Qt.NoButton
        self.setCursor(Qt.OpenHandCursor)

    def wheelEvent(self, event):
        factor = 1.13 if event.angleDelta().y() > 0 else (1.0 / 1.13)
        self.zoom = max(0.30, min(4.5, self.zoom * factor))
        self.update()

    def _project(self, pts: np.ndarray, scale: float, cx_px: float, ground_py: float):
        rad_y = np.radians(self.yaw)
        rad_p = np.radians(self.pitch)
        cy, sy = np.cos(rad_y), np.sin(rad_y)
        cp, sp = np.cos(rad_p), np.sin(rad_p)
        dx = pts[:, 0] - self.center_xy[0]
        dy = pts[:, 1] - self.center_xy[1]
        dz = pts[:, 2]
        rx = dx * cy + dy * sy
        ry = -dx * sy + dy * cy
        sx = cx_px + rx * scale
        scr_y = ground_py - (dz * cp - ry * sp) * scale
        depth = ry * cp + dz * sp
        return sx, scr_y, depth

    def _actor_frame_index(self, actor: dict) -> int:
        t_sec = self.frame / self.base_fps
        af = int(round(t_sec * actor["fps"]))
        cnt = max(int(actor["frames"]), 1)
        return (af % cnt) if actor["loop"] else min(af, cnt - 1)

    def paintEvent(self, event):
        painter = QPainter(self)
        painter.setRenderHint(QPainter.Antialiasing)
        painter.fillRect(self.rect(), QColor(16, 22, 31))
        w, h = self.width(), super().height()
        scale = min(w / (2.5 * self.stage_reach), h / (1.42 * self.stage_height)) * self.zoom
        cx_px = w * 0.5 + self.pan_x
        ground_py = h * 0.82 + self.pan_y

        # 1. 3D 舞台 50cm 地面網格與主控前方 (+Y) 方向箭頭
        extent = int(max(200, ((int(self.stage_reach) // 50) + 2) * 50))
        grid_segs = []
        for g in range(-extent, extent + 1, 50):
            grid_segs.append(([self.center_xy[0] - extent, self.center_xy[1] + g, 0.0],
                              [self.center_xy[0] + extent, self.center_xy[1] + g, 0.0]))
            grid_segs.append(([self.center_xy[0] + g, self.center_xy[1] - extent, 0.0],
                              [self.center_xy[0] + g, self.center_xy[1] + extent, 0.0]))
        g_pts = np.array([p for seg in grid_segs for p in seg], dtype=np.float32)
        gx, gy, _ = self._project(g_pts, scale, cx_px, ground_py)
        painter.setPen(QPen(QColor(33, 46, 62), 1.0))
        for k in range(0, len(gx), 2):
            painter.drawLine(QPointF(gx[k], gy[k]), QPointF(gx[k + 1], gy[k + 1]))

        # 主控原點 (0,0,0) 與 +Forward (+Y) 基準軸
        axis_pts = np.array([
            [0.0, 0.0, 0.2],
            [0.0, 65.0, 0.2],
            [-8.0, 52.0, 0.2],
            [8.0, 52.0, 0.2],
        ], dtype=np.float32)
        ax, ay, _ = self._project(axis_pts, scale, cx_px, ground_py)
        painter.setPen(QPen(QColor(74, 134, 198, 170), 2.0))
        painter.drawLine(QPointF(ax[0], ay[0]), QPointF(ax[1], ay[1]))
        painter.setBrush(QColor(74, 134, 198, 170))
        painter.drawPolygon(QPolygonF([QPointF(ax[1], ay[1]), QPointF(ax[2], ay[2]), QPointF(ax[3], ay[3])]))

        # 2. 收集所有角色的骨骼線段、模型點雲與手部／頭部節點並依深度排序繪製
        draw_segments = []
        hand_markers = []
        label_items = []

        for actor in self.actors:
            af = self._actor_frame_index(actor)
            pose = actor["positions"][af]
            pal = actor["palette"]
            alpha_mul = 0.35 if actor.get("ghost") else 1.0

            # 輕量模型點雲輪廓
            if self.show_silhouette and actor.get("silhouette") is not None:
                bind_pts, v_bones = actor["silhouette"]
                mats = actor["skin"][af, v_bones]
                skinned_pts = np.einsum("kij,kj->ki", mats[:, :3, :3], bind_pts) + mats[:, :3, 3]
                px, py, _ = self._project(skinned_pts, scale, cx_px, ground_py)
                c_dot = QColor(pal["cloud"])
                c_dot.setAlpha(int(c_dot.alpha() * alpha_mul))
                painter.setPen(QPen(c_dot, 2.2, Qt.SolidLine, Qt.RoundCap))
                for xi, yi in zip(px, py):
                    painter.drawPoint(QPointF(float(xi), float(yi)))

            sx, sy, depth = self._project(pose, scale, cx_px, ground_py)
            for p_i, c_i, kind in actor["lines"]:
                col = QColor(pal.get(kind, pal["body"]))
                base_a = 245 if depth[c_i] >= 0 else 165
                col.setAlpha(int(base_a * alpha_mul))
                width = 2.8 if kind == "body" else 1.4
                draw_segments.append((float(depth[c_i]), sx[p_i], sy[p_i], sx[c_i], sy[c_i], col, width))

            for hi in actor["hands"]:
                c_h = QColor(255, 240, 150, int(235 * alpha_mul))
                hand_markers.append((sx[hi], sy[hi], c_h))

            head_i = actor["head"]
            label_items.append((sx[head_i], sy[head_i] - 18.0, actor["name"], pal["accent"], actor.get("ghost", False)))

        draw_segments.sort(key=lambda item: item[0])
        for _, x0, y0, x1, y1, col, width in draw_segments:
            painter.setPen(QPen(col, width, Qt.SolidLine, Qt.RoundCap))
            painter.drawLine(QPointF(x0, y0), QPointF(x1, y1))

        # 手掌關節高亮點（方便檢查牽手、摟腰、捧臉、摸頭落點）
        for hx, hy, col in hand_markers:
            painter.setPen(QPen(QColor(20, 26, 34), 1.2))
            painter.setBrush(col)
            painter.drawEllipse(QPointF(float(hx), float(hy)), 3.8, 3.8)

        if self.show_labels:
            font = QFont(self.font())
            font.setPointSize(9)
            font.setBold(True)
            painter.setFont(font)
            for lx, ly, name, col, is_ghost in label_items:
                c_txt = QColor(col)
                if is_ghost:
                    c_txt.setAlpha(140)
                painter.setPen(c_txt)
                tag = f"{name}（遊戲內隱藏）" if is_ghost else name
                painter.drawText(QRectF(float(lx) - 90.0, float(ly) - 18.0, 180.0, 22.0), Qt.AlignHCenter | Qt.AlignBottom, tag)


class StagePreviewDialog(QDialog):
    """雙人／多人同台 3D 互動預覽視窗。"""

    def __init__(self, title: str, actors: List[dict], fps: float = 30.0, loop: bool = True, parent=None):
        super().__init__(parent)
        self.setWindowTitle(f"3D 雙人舞台預覽 — {title}")
        self.base_fps = max(float(fps), 1.0)
        self.speed = 1.0
        self.loop = bool(loop)
        max_dur = max((a["frames"] / max(a["fps"], 1.0) for a in actors), default=1.0)
        self.frames = max(int(round(max_dur * self.base_fps)), 1)

        self.view = StageCanvasView(actors, base_fps=self.base_fps)

        self.play_button = QPushButton("暫停")
        self.play_button.clicked.connect(self.toggle)

        self.slider = QSlider(Qt.Horizontal)
        self.slider.setRange(0, max(0, self.frames - 1))
        self.slider.valueChanged.connect(self.seek)

        self.time_label = QLabel()

        self.speed_combo = QComboBox()
        for label, sp in (("0.25× 慢動作", 0.25), ("0.5× 慢速", 0.5), ("1.0× 原速", 1.0), ("1.5× 倍速", 1.5)):
            self.speed_combo.addItem(label, sp)
        self.speed_combo.setCurrentIndex(2)
        self.speed_combo.currentIndexChanged.connect(self._on_speed_changed)

        self.sil_check = QCheckBox("模型輪廓點雲")
        self.sil_check.setChecked(True)
        self.sil_check.toggled.connect(self._on_sil_toggled)

        self.label_check = QCheckBox("角色名稱")
        self.label_check.setChecked(True)
        self.label_check.toggled.connect(self._on_label_toggled)

        reset_btn = QPushButton("重置視角")
        reset_btn.clicked.connect(self.view.reset_camera)

        controls = QHBoxLayout()
        controls.addWidget(self.play_button)
        controls.addWidget(self.slider, 1)
        controls.addWidget(self.time_label)
        controls.addWidget(self.speed_combo)
        controls.addWidget(self.sil_check)
        controls.addWidget(self.label_check)
        controls.addWidget(reset_btn)

        hint = QLabel(
            "藍＝主控角色　橘／青＝面前生成角色　亮黃圓點＝手腕落點（可檢查牽手／摟腰／摸頭／捧臉是否貼合）。"
            "滑鼠左鍵拖曳旋轉／俯仰、右鍵拖曳平移、滾輪縮放。"
        )
        hint.setWordWrap(True)
        hint.setStyleSheet("color: #8fa6c0;")

        layout = QVBoxLayout(self)
        layout.addWidget(self.view, 1)
        layout.addLayout(controls)
        layout.addWidget(hint)

        self.timer = QTimer(self)
        self.timer.timeout.connect(self.advance)
        self._restart_timer()
        self.seek(0)
        self.resize(840, 680)

    def _restart_timer(self) -> None:
        interval = max(12, int(round(1000.0 / (self.base_fps * max(self.speed, 0.1)))))
        self.timer.setInterval(interval)
        if self.play_button.text() == "暫停":
            self.timer.start()

    def _on_speed_changed(self) -> None:
        self.speed = float(self.speed_combo.currentData() or 1.0)
        self._restart_timer()

    def _on_sil_toggled(self, checked: bool) -> None:
        self.view.show_silhouette = bool(checked)
        self.view.update()

    def _on_label_toggled(self, checked: bool) -> None:
        self.view.show_labels = bool(checked)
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
        if self.frames <= 1:
            return
        nxt = self.slider.value() + 1
        if nxt >= self.frames:
            if not self.loop:
                self.toggle()
                return
            nxt = 0
        self.slider.setValue(nxt)

    def seek(self, frame: int) -> None:
        self.view.frame = frame
        self.time_label.setText(f"{frame / self.base_fps:5.1f} / {max(0, self.frames - 1) / self.base_fps:.1f} 秒")
        self.view.update()

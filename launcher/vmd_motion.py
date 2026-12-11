"""
VMD（MMD 動作檔）解析與取樣。

VMD 只存「骨名 + 關鍵幀」，不含骨架，所以這裡內建一副標準 MMD 骨架（位置為常見比例的近似值）。
流程：解析 → 逐軌以貝茲曲線內插 → FK → 解腿部 IK（足ＩＫ／つま先ＩＫ）→ 輸出各骨的世界矩陣，
格式與 Blender 擷取結果相同，可直接交給 retarget.retarget()。

座標沿用 MMD 原生（Y 向上、角色面向 -Z、左側為 +X）；手性差異由重定向的解剖基準自動處理。
"""
from __future__ import annotations

import struct
from pathlib import Path
from typing import Dict, List, Optional, Tuple

import numpy as np

from body_anim import quat_to_matrix
from retarget import shortest_arc

FPS = 30.0
MAX_FRAMES = 18000
MAX_KEYS = 2_000_000

# 骨名: (父骨, 靜止位置)。單位為 MMD 單位（約 8 公分）。
_BONES: List[Tuple[str, Optional[str], Tuple[float, float, float]]] = [
    ("全ての親", None, (0, 0, 0)), ("センター", "全ての親", (0, 8.0, 0)), ("グルーブ", "センター", (0, 8.2, 0)),
    ("腰", "グルーブ", (0, 12.0, 0.1)), ("下半身", "腰", (0, 12.0, 0)), ("上半身", "腰", (0, 12.0, 0)),
    ("上半身2", "上半身", (0, 13.6, -0.1)), ("上半身3", "上半身2", (0, 14.8, 0.0)), ("首", "上半身3", (0, 16.4, 0.2)),
    ("頭", "首", (0, 17.3, 0.1)),
]
_FINGERS = [("親指", ["０", "１", "２"], 0.55), ("人指", ["１", "２", "３"], 0.25), ("中指", ["１", "２", "３"], 0.0),
            ("薬指", ["１", "２", "３"], -0.22), ("小指", ["１", "２", "３"], -0.42)]
for _jp, _sx in (("左", 1.0), ("右", -1.0)):
    _arm = np.array([0.80 * _sx, -0.60, 0.0])                      # A 字站姿的手臂方向
    _shoulder = np.array([1.6 * _sx, 15.6, 0.2])
    _elbow, _wrist = _shoulder + _arm * 2.6, _shoulder + _arm * 5.0
    _BONES += [(_jp + "肩", "上半身3", (0.35 * _sx, 15.9, 0.2)), (_jp + "腕", _jp + "肩", tuple(_shoulder)),
               (_jp + "腕捩", _jp + "腕", tuple(_shoulder + _arm * 1.5)), (_jp + "ひじ", _jp + "腕捩", tuple(_elbow)),
               (_jp + "手捩", _jp + "ひじ", tuple(_elbow + _arm * 1.4)), (_jp + "手首", _jp + "手捩", tuple(_wrist))]
    for _finger, _digits, _z in _FINGERS:
        _parent = _jp + "手首"
        for _j, _digit in enumerate(_digits):
            _pos = _wrist + _arm * (0.5 + 0.35 * _j) + np.array([0, 0, -_z])
            _BONES.append((_jp + _finger + _digit, _parent, tuple(_pos)))
            _parent = _jp + _finger + _digit
    _BONES += [(_jp + "足", "下半身", (0.9 * _sx, 11.2, 0.0)), (_jp + "ひざ", _jp + "足", (0.9 * _sx, 6.1, -0.2)),
               (_jp + "足首", _jp + "ひざ", (0.9 * _sx, 1.0, 0.3)), (_jp + "つま先", _jp + "足首", (0.9 * _sx, 0.0, -1.4)),
               (_jp + "足ＩＫ", "全ての親", (0.9 * _sx, 1.0, 0.3)), (_jp + "つま先ＩＫ", _jp + "足ＩＫ", (0.9 * _sx, 0.0, -1.4))]

NAMES = [b[0] for b in _BONES]
INDEX = {n: i for i, n in enumerate(NAMES)}
PARENTS = [INDEX[b[1]] if b[1] else -1 for b in _BONES]
REST = np.array([b[2] for b in _BONES], dtype=np.float64)
_ALIASES = {"左足IK": "左足ＩＫ", "右足IK": "右足ＩＫ", "左つま先IK": "左つま先ＩＫ", "右つま先IK": "右つま先ＩＫ",
            "左親指0": "左親指０", "右親指0": "右親指０"}


def _decode(raw: bytes) -> str:
    raw = raw.split(b"\x00", 1)[0]
    name = raw.decode("shift_jis", errors="ignore")
    for half, full in zip("0123456789", "０１２３４５６７８９"):       # 指骨編號統一成全形
        if name[-1:] == half and name[:-1].endswith("指"):
            name = name[:-1] + full
    return _ALIASES.get(name, name)


class Track:
    def __init__(self):
        self.frames: List[int] = []
        self.offsets: List[Tuple[float, float, float]] = []
        self.rotations: List[Tuple[float, float, float, float]] = []
        self.curves: List[bytes] = []

    def finish(self):
        order = np.argsort(np.array(self.frames), kind="stable")
        frames = np.array(self.frames)[order]
        keep = np.ones(len(frames), dtype=bool)
        keep[:-1] = frames[1:] != frames[:-1]                       # 同一幀重複時取最後一筆
        self.f = frames[keep]
        self.offset = np.array(self.offsets, dtype=np.float64)[order][keep]
        q = np.array(self.rotations, dtype=np.float64)[order][keep]
        norm = np.linalg.norm(q, axis=1, keepdims=True)
        self.rotation = np.where(norm > 1e-6, q / np.maximum(norm, 1e-12), [0, 0, 0, 1.0])
        self.curve = np.frombuffer(b"".join(np.array(self.curves, dtype=object)[order][keep]), dtype=np.uint8).reshape(-1, 16) / 127.0

    def has_offset(self) -> bool:
        return bool(np.abs(self.offset).max() > 1e-7)


def bezier(u: np.ndarray, x1, y1, x2, y2) -> np.ndarray:
    """MMD 內插曲線：控制點 (0,0),(x1,y1),(x2,y2),(1,1)，給 x=u 求 y。以二分法解參數。"""
    lo, hi = np.zeros_like(u), np.ones_like(u)
    for _ in range(24):
        s = 0.5 * (lo + hi)
        x = 3 * (1 - s) ** 2 * s * x1 + 3 * (1 - s) * s ** 2 * x2 + s ** 3
        lo, hi = np.where(x < u, s, lo), np.where(x < u, hi, s)
    s = 0.5 * (lo + hi)
    return 3 * (1 - s) ** 2 * s * y1 + 3 * (1 - s) * s ** 2 * y2 + s ** 3


def slerp(a: np.ndarray, b: np.ndarray, t: np.ndarray) -> np.ndarray:
    dot = np.sum(a * b, axis=1)
    b = np.where(dot[:, None] < 0, -b, b)
    dot = np.clip(np.abs(dot), 0, 1)
    theta = np.arccos(dot)
    sin = np.sin(theta)
    near = sin < 1e-6
    wa = np.where(near, 1 - t, np.sin((1 - t) * theta) / np.where(near, 1, sin))
    wb = np.where(near, t, np.sin(t * theta) / np.where(near, 1, sin))
    q = a * wa[:, None] + b * wb[:, None]
    return q / np.linalg.norm(q, axis=1, keepdims=True)


class VmdMotion:
    def __init__(self, data: bytes):
        if data[:25] == b"Vocaloid Motion Data 0002":
            pos = 30 + 20
        elif data[:25] == b"Vocaloid Motion Data file":
            pos = 30 + 10
        else:
            raise ValueError("不是 VMD 檔案")
        (count,) = struct.unpack_from("<I", data, pos); pos += 4
        if count > MAX_KEYS or pos + count * 111 > len(data):
            raise ValueError("VMD 骨骼關鍵幀數量不合理")
        self.tracks: Dict[str, Track] = {}
        self.eye_tracks: Dict[str, Track] = {}
        self.ignored: Dict[str, int] = {}
        for _ in range(count):
            name = _decode(data[pos:pos + 15])
            frame, px, py, pz, qx, qy, qz, qw = struct.unpack_from("<I3f4f", data, pos + 15)
            curve = data[pos + 47:pos + 63]                          # 64 位元組中的前 16 個即四條曲線的控制點
            pos += 111
            values = (px, py, pz, qx, qy, qz, qw)
            if name in ("両目", "左目", "右目"):
                if all(np.isfinite(values)):
                    et = self.eye_tracks.setdefault(name, Track())
                    et.frames.append(frame); et.offsets.append((px, py, pz)); et.rotations.append((qx, qy, qz, qw)); et.curves.append(curve)
                continue
            if name not in INDEX:
                self.ignored[name] = self.ignored.get(name, 0) + 1
                continue
            if not all(np.isfinite(values)) or max(abs(px), abs(py), abs(pz)) > 1e5:
                raise ValueError(f"{name} 的關鍵幀含無效數值")
            track = self.tracks.setdefault(name, Track())
            track.frames.append(frame); track.offsets.append((px, py, pz)); track.rotations.append((qx, qy, qz, qw)); track.curves.append(curve)
        if not self.tracks:
            raise ValueError("VMD 內沒有可用的身體骨骼動作（可能是鏡頭或表情檔）")
        for track in self.tracks.values():
            track.finish()
        for et in self.eye_tracks.values():
            et.finish()
        self.first = int(min(t.f[0] for t in self.tracks.values()))
        self.last = int(max(t.f[-1] for t in self.tracks.values()))
        # 讀取 23-byte 臉部表情／口型關鍵幀，再略過鏡頭、燈光、陰影，讀 IK 開關
        self.morph_keys: Dict[str, Tuple[np.ndarray, np.ndarray]] = {}
        self.ik_switch: Dict[str, List[Tuple[int, bool]]] = {}
        try:
            (m_cnt,) = struct.unpack_from("<I", data, pos); pos += 4
            if m_cnt <= MAX_KEYS and pos + m_cnt * 23 <= len(data):
                raw_morphs: Dict[str, Tuple[List[int], List[float]]] = {}
                for _ in range(m_cnt):
                    mname = _decode(data[pos:pos + 15])
                    mframe, mweight = struct.unpack_from("<If", data, pos + 15)
                    pos += 23
                    if mname and np.isfinite(mweight):
                        mf_list, mw_list = raw_morphs.setdefault(mname, ([], []))
                        mf_list.append(int(mframe))
                        mw_list.append(float(mweight))
                for mname, (mf_list, mw_list) in raw_morphs.items():
                    order = np.argsort(np.asarray(mf_list, dtype=np.int64), kind="stable")
                    f_arr = np.asarray(mf_list, dtype=np.float64)[order]
                    w_arr = np.asarray(mw_list, dtype=np.float64)[order]
                    keep = np.ones(len(f_arr), dtype=bool)
                    keep[:-1] = f_arr[1:] != f_arr[:-1]
                    self.morph_keys[mname] = (f_arr[keep], w_arr[keep])
            else:
                pos += m_cnt * 23
            for size in (61, 28, 9):
                (n,) = struct.unpack_from("<I", data, pos); pos += 4 + n * size
            (n,) = struct.unpack_from("<I", data, pos); pos += 4
            for _ in range(n):
                frame, _show, m = struct.unpack_from("<IBI", data, pos); pos += 9
                for _ in range(m):
                    name = _decode(data[pos:pos + 20]); enabled = data[pos + 20] != 0; pos += 21
                    self.ik_switch.setdefault(name, []).append((frame, enabled))
        except (struct.error, IndexError):
            pass                                                     # 舊版 VMD 沒有這些區段

    @classmethod
    def load(cls, path: Path) -> "VmdMotion":
        return cls(Path(path).read_bytes())

    def _sample_any_track(self, track: Optional[Track], frames: np.ndarray):
        n = len(frames)
        if track is None:
            return np.zeros((n, 3)), np.tile([0, 0, 0, 1.0], (n, 1))
        right = np.clip(np.searchsorted(track.f, frames, side="right"), 1, len(track.f) - 1) if len(track.f) > 1 else np.zeros(n, dtype=int)
        left = np.maximum(right - 1, 0)
        span = np.maximum(track.f[right] - track.f[left], 1)
        u = np.clip((frames - track.f[left]) / span, 0.0, 1.0)
        c = track.curve[right]                                       # 曲線存在「後一個」關鍵幀上
        offset = np.empty((n, 3))
        for ch in range(3):
            w = bezier(u, c[:, ch], c[:, 4 + ch], c[:, 8 + ch], c[:, 12 + ch])
            offset[:, ch] = track.offset[left, ch] + (track.offset[right, ch] - track.offset[left, ch]) * w
        w = bezier(u, c[:, 3], c[:, 7], c[:, 11], c[:, 15])
        return offset, slerp(track.rotation[left], track.rotation[right], w)

    def _sample_track(self, name: str, frames: np.ndarray):
        return self._sample_any_track(self.tracks.get(name), frames)

    def _sample_morphs(self, frames: np.ndarray) -> Dict[str, np.ndarray]:
        import face_morph

        F = len(frames)
        channels: Dict[str, np.ndarray] = {}
        for mname, (mf, mw) in self.morph_keys.items():
            targets = face_morph.map_vmd_morph_name(mname)
            if not targets or len(mf) == 0:
                continue
            vals = np.full(F, mw[0], dtype=np.float64) if len(mf) == 1 else np.interp(frames, mf, mw)
            vals = np.clip(vals, 0.0, 1.0)
            if float(np.max(vals)) <= 1e-4:
                continue
            for ch_name, scale in targets:
                prev = channels.get(ch_name)
                cur = np.clip(vals * float(scale), 0.0, 1.0)
                channels[ch_name] = cur if prev is None else np.clip(prev + cur, 0.0, 1.0)

        if self.eye_tracks:
            eye_rot = np.tile(np.eye(3, dtype=np.float64), (F, 1, 1))
            if "両目" in self.eye_tracks:
                _, q_both = self._sample_any_track(self.eye_tracks["両目"], frames)
                eye_rot = quat_to_matrix(q_both)
            lr_tracks = [self.eye_tracks[k] for k in ("左目", "右目") if k in self.eye_tracks]
            if lr_tracks:
                gaze_dirs = []
                for et in lr_tracks:
                    _, q_e = self._sample_any_track(et, frames)
                    r_e = eye_rot @ quat_to_matrix(q_e)
                    gaze_dirs.append(r_e @ np.array([0.0, 0.0, -1.0]))
                g = np.mean(gaze_dirs, axis=0)
            else:
                g = eye_rot @ np.array([0.0, 0.0, -1.0])
            # MMD: +X 為角色左方、-Z 為角色正前方
            yaw_deg = np.degrees(np.arctan2(g[:, 0], np.maximum(-g[:, 2], 1e-6)))
            pl = np.clip(yaw_deg / 18.0, 0.0, 1.0)
            pr = np.clip(-yaw_deg / 18.0, 0.0, 1.0)
            if float(np.max(pl)) > 1e-4:
                channels["Pupil_L"] = np.maximum(channels.get("Pupil_L", np.zeros(F)), pl)
            if float(np.max(pr)) > 1e-4:
                channels["Pupil_R"] = np.maximum(channels.get("Pupil_R", np.zeros(F)), pr)

        return {k: v.astype(np.float32) for k, v in channels.items() if float(np.max(v)) > 1e-4}

    def _ik_enabled(self, name: str, frames: np.ndarray) -> np.ndarray:
        enabled = np.ones(len(frames), dtype=bool)
        for frame, state in sorted(self.ik_switch.get(name, [])):
            enabled[frames >= frame] = state
        return enabled

    def sample(self) -> dict:
        """回傳 {names, parents, rest, frames, fps}，矩陣為 MMD 座標下的世界矩陣。"""
        frames = np.arange(self.first, self.last + 1, dtype=np.float64)
        if len(frames) > MAX_FRAMES:
            raise ValueError(f"動作過長：{len(frames)} 幀，上限 {MAX_FRAMES}")
        F, N = len(frames), len(NAMES)
        world = np.tile(np.eye(4), (F, N, 1, 1))
        key_rot = {}
        for i, name in enumerate(NAMES):
            offset, quat = self._sample_track(name, frames)
            rot = quat_to_matrix(quat)
            key_rot[name] = rot
            p = PARENTS[i]
            if p < 0:
                world[:, i, :3, :3], world[:, i, :3, 3] = rot, REST[i] + offset
            else:
                world[:, i, :3, :3] = world[:, p, :3, :3] @ rot
                world[:, i, :3, 3] = world[:, p, :3, 3] + np.einsum("fij,fj->fi", world[:, p, :3, :3], REST[i] - REST[p] + offset)

        self.ik_used = {}
        for side in ("左", "右"):
            ik = side + "足ＩＫ"
            if ik not in self.tracks:
                continue                                             # 沒有 IK 關鍵幀：腿本來就是用旋轉做的
            active = self._ik_enabled(ik, frames)
            self.ik_used[side] = int(active.sum())
            hip, knee, ankle, toe = (INDEX[side + n] for n in ("足", "ひざ", "足首", "つま先"))
            upper, lower, foot = REST[knee] - REST[hip], REST[ankle] - REST[knee], REST[toe] - REST[ankle]
            lu, ll = np.linalg.norm(upper), np.linalg.norm(lower)
            h = world[:, hip, :3, 3]
            d = world[:, INDEX[ik], :3, 3] - h
            dist = np.clip(np.linalg.norm(d, axis=1), abs(lu - ll) + 1e-3, lu + ll - 1e-3)
            d = d / np.maximum(np.linalg.norm(d, axis=1, keepdims=True), 1e-9)
            gamma = np.arccos(np.clip((lu * lu + ll * ll - dist * dist) / (2 * lu * ll), -1, 1))     # 膝蓋內角
            gamma0 = np.arccos(np.clip(-(upper @ lower) / (lu * ll), -1, 1))
            phi = -(gamma0 - gamma)                                  # 膝蓋只繞 X 軸彎，負值為往後折
            cos, sin = np.cos(phi), np.sin(phi)
            rx = np.tile(np.eye(3), (F, 1, 1))
            rx[:, 1, 1], rx[:, 1, 2], rx[:, 2, 1], rx[:, 2, 2] = cos, -sin, sin, cos
            rh0 = world[:, hip, :3, :3]
            chain = upper + np.einsum("fij,j->fi", rx, lower)
            a0 = np.einsum("fij,fj->fi", rh0, chain)
            rh = shortest_arc(a0 / np.linalg.norm(a0, axis=1, keepdims=True), d) @ rh0
            rk = rh @ rx
            knee_pos = h + np.einsum("fij,j->fi", rh, upper)
            ankle_pos = knee_pos + np.einsum("fij,j->fi", rk, lower)
            ra0 = rk @ key_rot[side + "足首"]
            toe_goal = world[:, INDEX[side + "つま先ＩＫ"], :3, 3] - ankle_pos
            cur = np.einsum("fij,j->fi", ra0, foot)
            ok = np.linalg.norm(toe_goal, axis=1) > 1e-6
            toe_goal = toe_goal / np.maximum(np.linalg.norm(toe_goal, axis=1, keepdims=True), 1e-9)
            ra = np.where(ok[:, None, None], shortest_arc(cur / np.linalg.norm(cur, axis=1, keepdims=True), toe_goal) @ ra0, ra0)
            toe_pos = ankle_pos + np.einsum("fij,j->fi", ra, foot)
            for bone, rot, pos in ((hip, rh, h), (knee, rk, knee_pos), (ankle, ra, ankle_pos), (toe, ra, toe_pos)):
                world[active, bone, :3, :3] = rot[active]
                world[active, bone, :3, 3] = pos[active]

        rest = np.tile(np.eye(4), (N, 1, 1))
        rest[:, :3, 3] = REST
        morphs = self._sample_morphs(frames)
        out = {"names": np.array(NAMES), "parents": np.array(PARENTS), "rest": rest, "frames": world, "fps": FPS}
        if morphs:
            out["morphs"] = morphs
        return out

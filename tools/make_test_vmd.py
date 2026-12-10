"""
產生合成 VMD 測試動作（不需任何外部檔案）。
用法： py -3.13 tools/make_test_vmd.py tests/data/synthetic.vmd
動作（90 幀）：センター下沉並前移、左手向前平舉、右手肘彎曲、左腳以足ＩＫ抬高往前踏、轉上半身。
"""
from __future__ import annotations
import math, struct, sys
from pathlib import Path

LINEAR = bytes([20, 20, 20, 20, 20, 20, 20, 20, 107, 107, 107, 107, 107, 107, 107, 107])
EASE = bytes([64, 64, 64, 64, 0, 0, 0, 0, 64, 64, 64, 64, 127, 127, 127, 127])


def quat(axis, degrees):
    r = math.radians(degrees) / 2
    s = math.sin(r)
    return (axis[0] * s, axis[1] * s, axis[2] * s, math.cos(r))


def key(name, frame, offset=(0, 0, 0), rotation=(0, 0, 0, 1), curve=LINEAR):
    raw = name.encode("shift_jis").ljust(15, b"\x00")
    return raw + struct.pack("<I3f4f", frame, *offset, *rotation) + (curve * 4)


def build() -> bytes:
    keys = []
    for frame, w in ((0, 0.0), (45, 1.0), (90, 0.0)):
        curve = EASE if frame else LINEAR
        keys += [
            key("センター", frame, (0, -1.5 * w, -2.0 * w), curve=curve),
            key("上半身", frame, rotation=quat((0, 1, 0), 20 * w), curve=curve),
            # 左手：由 A 字站姿（朝左下）轉到朝前（-Z）
            key("左腕", frame, rotation=quat((0, 1, 0), 90 * w) if w == 0 else mul(quat((0, 1, 0), 90 * w), quat((0, 0, 1), 36.87 * w)), curve=curve),
            key("右ひじ", frame, rotation=quat((0, 1, 0), 80 * w), curve=curve),
            key("左足ＩＫ", frame, (0, 2.5 * w, -3.0 * w), curve=curve),
            key("右足ＩＫ", frame, (0, 0, 0), curve=curve),
            key("左つま先ＩＫ", frame, curve=curve),
            key("右つま先ＩＫ", frame, curve=curve),
        ]
    header = b"Vocaloid Motion Data 0002".ljust(30, b"\x00") + "テスト".encode("shift_jis").ljust(20, b"\x00")
    body = struct.pack("<I", len(keys)) + b"".join(keys)
    tail = struct.pack("<IIII", 0, 0, 0, 0)                           # 表情、鏡頭、燈光、陰影
    ik = struct.pack("<I", 1) + struct.pack("<IBI", 0, 1, 2) + b"".join(
        n.encode("shift_jis").ljust(20, b"\x00") + b"\x01" for n in ("左足ＩＫ", "右足ＩＫ"))
    return header + body + tail + ik


def mul(a, b):
    ax, ay, az, aw = a; bx, by, bz, bw = b
    return (aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz)


if __name__ == "__main__":
    out = Path(sys.argv[1])
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(build())
    print("wrote", out)

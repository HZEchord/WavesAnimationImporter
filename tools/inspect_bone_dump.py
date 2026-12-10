"""
tools/inspect_bone_dump.py - 《鳴潮》WWMI 3DMigoto F8 Frame Dump 骨骼索引與關節樞紐自動定位工具

功能：
  1. 支援比對兩份骨骼緩衝區（`--idle` 待機姿勢 vs `--move` 抬手/揮手瞬間）：
     - 同時支援二進位 `.buf` 與 3DMigoto FrameAnalysis 文字檔 `*-cb4=...txt` / `*-u0=...txt`！
     - 自動支援 48-byte (`3x4` float4x3，UE4 標準) 與 64-byte (`4x4` float4x4) 步長，以及 CB Header 偏移。
     - 計算每根骨骼的旋轉角度變化 (deg)、平移變化量與 Frobenius 差異分數，由大到小排序輸出手臂對應 `bone_index`。
  2. 自動最小平方法關節樞紐擬合 (`estimate_joint_pivot`)：
     - 利用剛體旋轉不動點原理 `(R_delta - I) * P_live = -t_delta` 或 `(M_move - M_idle) * [P_bind, 1] = 0`，
       直接從兩組姿勢矩陣反推出該骨骼在綁定空間的旋轉樞紐 `bind_pivots_ue4_m`，供 Phase 3 消除手臂脫臼！
  3. 支援整個 `FrameAnalysis-*` 資料夾掃描 (`--scan-dir`)：
     - 自動列出含有疑似骨骼矩陣陣列（多組正交 3x3 基底）的 `vs-cb3` / `vs-cb4` / `cs-u0` 資源與對應的 Draw Call IB Hash！
"""

from __future__ import annotations

import argparse
import math
import re
import struct
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

Mat3x4 = Tuple[
    Tuple[float, float, float, float],
    Tuple[float, float, float, float],
    Tuple[float, float, float, float],
]

FLOAT_LINE_RE = re.compile(
    r"^\s*(?:cb\d+\[\d+\]|buf\[\d+\]|\+?\d+)\s*:\s*"
    r"([-+0-9.eE]+)\s*,?\s*([-+0-9.eE]+)\s*,?\s*([-+0-9.eE]+)\s*,?\s*([-+0-9.eE]+)"
)


@dataclass
class BoneDiffResult:
    bone_index: int
    frobenius_diff: float
    rotation_angle_deg: float
    translation_diff: float
    estimated_bind_pivot: Optional[Tuple[float, float, float]]


def load_float4_array(path: Path) -> List[Tuple[float, float, float, float]]:
    """讀取 .buf 二進位檔或 3DMigoto FrameAnalysis .txt 常數緩衝區傾印檔為 float4 列表。"""
    if path.suffix.lower() == ".txt":
        rows: List[Tuple[float, float, float, float]] = []
        for line in path.read_text(encoding="utf-8", errors="ignore").splitlines():
            m = FLOAT_LINE_RE.match(line)
            if m:
                rows.append(
                    (float(m.group(1)), float(m.group(2)), float(m.group(3)), float(m.group(4)))
                )
        if not rows:
            raise ValueError(f"無法從文字檔解析出任何 float4 資料列：{path}")
        return rows

    raw = path.read_bytes()
    n_vec4 = len(raw) // 16
    if n_vec4 == 0:
        raise ValueError(f"二進位緩衝區過小 (< 16 bytes)：{path}")
    out: List[Tuple[float, float, float, float]] = []
    for i in range(n_vec4):
        out.append(struct.unpack_from("<4f", raw, i * 16))
    return out


def extract_bones_3x4(
    vec4s: Sequence[Tuple[float, float, float, float]],
    stride_float4: int = 3,
    offset_float4: int = 0,
    transpose_layout: bool = False,
) -> List[Mat3x4]:
    bones: List[Mat3x4] = []
    idx = offset_float4
    while idx + stride_float4 <= len(vec4s):
        if not transpose_layout:
            r0, r1, r2 = vec4s[idx], vec4s[idx + 1], vec4s[idx + 2]
        else:
            c0, c1, c2 = vec4s[idx], vec4s[idx + 1], vec4s[idx + 2]
            c3 = vec4s[idx + 3] if stride_float4 >= 4 else (0.0, 0.0, 0.0, 1.0)
            r0 = (c0[0], c1[0], c2[0], c3[0])
            r1 = (c0[1], c1[1], c2[1], c3[1])
            r2 = (c0[2], c1[2], c2[2], c3[2])
        bones.append((r0, r1, r2))
        idx += stride_float4
    return bones


def is_plausible_bone_3x4(m: Mat3x4, scale_tol: Tuple[float, float] = (0.2, 5.0)) -> bool:
    """檢查 3x3 基底是否近似正交縮放旋轉矩陣（過濾全 0 或非骨骼雜訊常數）。"""
    vals = [v for row in m for v in row]
    if not all(math.isfinite(v) for v in vals):
        return False
    norms = []
    for r in range(3):
        rx, ry, rz, _ = m[r]
        n = math.sqrt(rx * rx + ry * ry + rz * rz)
        if not (scale_tol[0] <= n <= scale_tol[1]):
            return False
        norms.append(n)
    # 檢查列向量近似垂直
    d01 = abs(m[0][0] * m[1][0] + m[0][1] * m[1][1] + m[0][2] * m[1][2]) / (norms[0] * norms[1])
    d02 = abs(m[0][0] * m[2][0] + m[0][1] * m[2][1] + m[0][2] * m[2][2]) / (norms[0] * norms[2])
    return d01 < 0.15 and d02 < 0.15


def solve_3x3_tikhonov(
    a: List[List[float]], b: List[float], reg: float = 1e-4
) -> Optional[Tuple[float, float, float]]:
    """以正規方程 (A^T A + reg * I) x = A^T b 解 3D 最小平方不動點 P_bind。"""
    ata = [[0.0] * 3 for _ in range(3)]
    atb = [0.0] * 3
    for r in range(3):
        for i in range(3):
            atb[i] += a[r][i] * b[r]
            for j in range(3):
                ata[i][j] += a[r][i] * a[r][j]
    for i in range(3):
        ata[i][i] += reg

    # 高斯消去法 (3x3)
    aug = [ata[i] + [atb[i]] for i in range(3)]
    for col in range(3):
        piv = max(range(col, 3), key=lambda r: abs(aug[r][col]))
        if abs(aug[piv][col]) < 1e-10:
            return None
        aug[col], aug[piv] = aug[piv], aug[col]
        div = aug[col][col]
        for j in range(col, 4):
            aug[col][j] /= div
        for r in range(3):
            if r != col:
                factor = aug[r][col]
                for j in range(col, 4):
                    aug[r][j] -= factor * aug[col][j]
    return (aug[0][3], aug[1][3], aug[2][3])


def estimate_bind_pivot(m_idle: Mat3x4, m_move: Mat3x4) -> Optional[Tuple[float, float, float]]:
    """
    若某骨骼繞其父關節樞紐 P_bind 發生純旋轉，則兩幀的蒙皮變換滿足：
      M_idle * [P_bind, 1]^T == M_move * [P_bind, 1]^T
      => (R_move - R_idle) * P_bind = t_idle - t_move
    注意：因為繞軸旋轉沿旋轉軸方向自由度無窮，加入微小 Tikhonov 正則化可得最小範數穩定估計點。
    """
    a = [
        [m_move[r][0] - m_idle[r][0], m_move[r][1] - m_idle[r][1], m_move[r][2] - m_idle[r][2]]
        for r in range(3)
    ]
    b = [m_idle[r][3] - m_move[r][3] for r in range(3)]
    return solve_3x3_tikhonov(a, b, reg=1e-3)


def compare_bone_buffers(
    idle_bones: Sequence[Mat3x4], move_bones: Sequence[Mat3x4]
) -> List[BoneDiffResult]:
    n = min(len(idle_bones), len(move_bones))
    results: List[BoneDiffResult] = []
    for idx in range(n):
        m0 = idle_bones[idx]
        m1 = move_bones[idx]
        vals0 = [v for row in m0 for v in row]
        vals1 = [v for row in m1 for v in row]
        if not (all(math.isfinite(v) for v in vals0) and all(math.isfinite(v) for v in vals1)):
            continue

        frob_sq = sum((a - b) ** 2 for a, b in zip(vals0, vals1))
        frob = math.sqrt(frob_sq)
        if frob < 1e-5:
            continue

        tdiff = math.sqrt(sum((m1[r][3] - m0[r][3]) ** 2 for r in range(3)))

        # 估計相對旋轉角：trace(R1 * R0^T) = 1 + 2 cos(theta)
        trace = 0.0
        for r in range(3):
            n0 = math.sqrt(m0[r][0] ** 2 + m0[r][1] ** 2 + m0[r][2] ** 2)
            n1 = math.sqrt(m1[r][0] ** 2 + m1[r][1] ** 2 + m1[r][2] ** 2)
            if n0 > 1e-6 and n1 > 1e-6:
                trace += (
                    m1[r][0] * m0[r][0] + m1[r][1] * m0[r][1] + m1[r][2] * m0[r][2]
                ) / (n0 * n1)
        cos_theta = max(-1.0, min(1.0, (trace - 1.0) * 0.5))
        angle_deg = math.degrees(math.acos(cos_theta))

        pivot = estimate_bind_pivot(m0, m1) if angle_deg >= 3.0 else None
        results.append(
            BoneDiffResult(
                bone_index=idx,
                frobenius_diff=frob,
                rotation_angle_deg=angle_deg,
                translation_diff=tdiff,
                estimated_bind_pivot=pivot,
            )
        )

    results.sort(key=lambda r: (r.rotation_angle_deg, r.frobenius_diff), reverse=True)
    return results


def scan_frame_analysis_dir(dump_dir: Path) -> List[Dict[str, object]]:
    """掃描 3DMigoto FrameAnalysis 資料夾，找出疑似內含角色骨骼矩陣的 vs-cb3 / vs-cb4 / cs-u0 檔案。"""
    draw_ib_map: Dict[str, str] = {}
    ib_re = re.compile(r"^(\d+)-ib=([0-9a-fA-F]+)")
    cb_re = re.compile(r"^(\d+)-(vs-cb[234]|cs-u[01]|vs-t0)=([0-9a-fA-F]+)\.(buf|txt)$", re.IGNORECASE)

    for p in dump_dir.iterdir():
        m_ib = ib_re.match(p.name)
        if m_ib:
            draw_ib_map[m_ib.group(1)] = m_ib.group(2)

    candidates: List[Dict[str, object]] = []
    seen_hashes = set()
    for p in sorted(dump_dir.iterdir()):
        m_cb = cb_re.match(p.name)
        if not m_cb:
            continue
        draw_id, slot, res_hash, _ext = m_cb.groups()
        key = (slot.lower(), res_hash.lower())
        if key in seen_hashes:
            continue
        try:
            vec4s = load_float4_array(p)
            bones = extract_bones_3x4(vec4s, stride_float4=3, offset_float4=0)
            valid_count = sum(1 for b in bones if is_plausible_bone_3x4(b))
            if valid_count >= 25:
                seen_hashes.add(key)
                candidates.append(
                    {
                        "draw_id": draw_id,
                        "ib_hash": draw_ib_map.get(draw_id, "unknown"),
                        "slot": slot.lower(),
                        "resource_hash": res_hash,
                        "plausible_bones": valid_count,
                        "total_slots": len(bones),
                        "file": p.name,
                    }
                )
        except Exception:
            continue

    candidates.sort(key=lambda c: int(c["plausible_bones"]), reverse=True)  # type: ignore[arg-type]
    return candidates


def main() -> None:
    parser = argparse.ArgumentParser(
        description="鳴潮 WWMI F8 Frame Dump 骨骼索引差異排序與樞紐定位工具"
    )
    parser.add_argument("--idle", type=Path, help="待機姿勢的骨骼緩衝區 (.buf 或 .txt)")
    parser.add_argument("--move", type=Path, help="抬手/揮手瞬間的骨骼緩衝區 (.buf 或 .txt)")
    parser.add_argument("--scan-dir", type=Path, help="掃描整個 FrameAnalysis-* 資料夾尋找骨骼 CB 與角色 IB Hash")
    parser.add_argument("--stride", type=int, default=48, choices=[48, 64], help="每個骨骼矩陣 byte 步長 (預設 48 = 3x4)")
    parser.add_argument("--offset-float4", type=int, default=0, help="緩衝區開頭非骨骼 header 的 float4 數量 (預設 0)")
    parser.add_argument("--transpose", action="store_true", help="以 4x3 轉置主序解析矩陣")
    parser.add_argument("--top", type=int, default=20, help="顯示前 N 名差異最大的骨骼")
    args = parser.parse_args()

    if args.scan_dir:
        cands = scan_frame_analysis_dir(args.scan_dir)
        print(f"=== FrameAnalysis 骨骼緩衝區掃描結果 ({args.scan_dir}) ===")
        if not cands:
            print("未找到含有 >= 25 個正交 3x4 骨骼矩陣的常數緩衝區檔案。")
        for c in cands[:25]:
            print(
                f"Draw {c['draw_id']} | IB={c['ib_hash']} | Slot={c['slot']} | "
                f"ValidBones={c['plausible_bones']}/{c['total_slots']} | File={c['file']}"
            )
        if not (args.idle and args.move):
            return

    if not (args.idle and args.move):
        parser.error("請提供 `--idle <檔案> --move <檔案>` 或 `--scan-dir <FrameAnalysis目錄>`。")

    stride_f4 = args.stride // 16
    v_idle = load_float4_array(args.idle)
    v_move = load_float4_array(args.move)
    b_idle = extract_bones_3x4(v_idle, stride_f4, args.offset_float4, args.transpose)
    b_move = extract_bones_3x4(v_move, stride_f4, args.offset_float4, args.transpose)

    diffs = compare_bone_buffers(b_idle, b_move)
    print(
        f"=== 骨骼矩陣差異分析 (Idle={len(b_idle)} bones, Move={len(b_move)} bones, Stride={args.stride}B) ==="
    )
    print(f"{'Rank':<5} {'BoneIdx':<8} {'RotDeg':<10} {'TransDiff':<12} {'FrobScore':<12} {'EstimatedBindPivot (x, y, z)'}")
    print("-" * 86)
    for rank, item in enumerate(diffs[: args.top], start=1):
        piv_str = (
            f"[{item.estimated_bind_pivot[0]:.4f}, {item.estimated_bind_pivot[1]:.4f}, {item.estimated_bind_pivot[2]:.4f}]"
            if item.estimated_bind_pivot
            else "-"
        )
        print(
            f"{rank:<5} {item.bone_index:<8} {item.rotation_angle_deg:<10.2f} "
            f"{item.translation_diff:<12.4f} {item.frobenius_diff:<12.4f} {piv_str}"
        )


if __name__ == "__main__":
    main()

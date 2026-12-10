"""
比對 FModel 匯出的 .glb 與 WWMI frame dump，求出每個網格區段的
「緩衝區骨骼編號（cb4 內的 local index）→ 骨架骨骼」對照表，並用傾印中的骨骼矩陣驗證。

用法： py -3.13 tools/map_bones_from_dump.py <model.glb> <FrameAnalysis 資料夾> <vb0 hash> <輸出.json>
"""
from __future__ import annotations
import itertools, json, re, sys
from collections import Counter, defaultdict
from pathlib import Path
import numpy as np
sys.path.insert(0, str(Path(__file__).resolve().parent))
from glb_skeleton import Glb

def main() -> int:
    glb_path, dump, vb0_hash, out_path = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3], Path(sys.argv[4])
    glb = Glb(glb_path)
    bones = glb.skeleton()
    prims = glb.json["meshes"][0]["primitives"]
    mats = [glb.json["materials"][p["material"]]["name"] for p in prims]
    gpos = [glb.accessor(p["attributes"]["POSITION"]).astype(np.float64) for p in prims]
    gjoint = [glb.accessor(p["attributes"]["JOINTS_0"]).astype(np.int64) for p in prims]
    gweight = [glb.accessor(p["attributes"]["WEIGHTS_0"]).astype(np.float64) for p in prims]
    gicount = [glb.json["accessors"][p["indices"]]["count"] for p in prims]
    base = np.cumsum([0] + [len(p) for p in gpos])
    first_index = np.cumsum([0] + gicount)

    draws = defaultdict(dict)
    for f in dump.iterdir():
        m = re.match(r"^(\d+)-(vb0|vb4|ib|vs-cb4)=([0-9a-f]+).*\.(buf|txt)$", f.name)
        if m: draws[m.group(1)][m.group(2) + "_" + m.group(4)] = (m.group(3), f)
    mine = {d: s for d, s in draws.items() if s.get("vb0_buf", ("",))[0] == vb0_hash and "vb4_buf" in s and "ib_txt" in s and "vs-cb4_buf" in s}
    any_draw = next(iter(mine.values()))
    vpos = np.frombuffer(any_draw["vb0_buf"][1].read_bytes(), dtype=np.float32).reshape(-1, 3).astype(np.float64)
    vb4 = np.frombuffer(any_draw["vb4_buf"][1].read_bytes(), dtype=np.uint8).reshape(len(vpos), -1)
    assert len(vpos) == base[-1], (len(vpos), base[-1])
    half = vb4.shape[1] // 2
    vidx, vw = vb4[:, :half].astype(np.int64), vb4[:, half:].astype(np.float64) / 255.0

    # 座標軸轉換：glTF (Y-up, 公尺) → 遊戲 (Z-up, 公分)。窮舉軸排列與正負號，取誤差最小者。
    allg = np.concatenate(gpos)
    best = None
    for perm in itertools.permutations(range(3)):
        for signs in itertools.product((1, -1), repeat=3):
            cand = allg[:, perm] * np.array(signs) * 100.0
            err = float(np.abs(cand - vpos).max())
            if best is None or err < best[0]: best = (err, perm, signs)
    err, perm, signs = best
    print(f"axis: game = glb[{perm}] * {signs} * 100, max position error {err:.4f} cm")
    A = np.zeros((3, 3)); 
    for r in range(3): A[r, perm[r]] = signs[r] * 100.0
    bind_pos = {b["index"]: A @ b["bind_world"][:3, 3] for b in bones}
    P = A / 100.0  # 純軸置換（含正負號），可能是鏡射
    def bind_game(m):
        """glTF 綁定矩陣 → 遊戲軸向（公分）的 3x4 列主序矩陣。"""
        return np.hstack([P @ m[:3, :3] @ P.T, (A @ m[:3, 3]).reshape(3, 1)])

    # 每個 draw 對應哪個區段
    section_draws = defaultdict(list)
    for d, s in sorted(mine.items()):
        text = s["ib_txt"][1].read_text(errors="ignore")[:400]
        fi = int(re.search(r"first index: (\d+)", text).group(1)); ic = int(re.search(r"index count: (\d+)", text).group(1))
        for si in range(len(prims)):
            if first_index[si] == fi and gicount[si] == ic: section_draws[si].append(d)

    result = {"model": glb_path.name, "vb0_hash": vb0_hash, "axis_perm": list(perm), "axis_signs": list(signs),
              "bones": [{"index": b["index"], "name": b["name"], "parent": b["parent"], "bind_position_cm": [round(float(v), 4) for v in bind_pos[b["index"]]],
                         "bind_matrix_cm": [[round(float(v), 7) for v in row] for row in bind_game(b["bind_world"])]} for b in bones],
              "sections": []}
    for si in range(len(prims)):
        sl = slice(base[si], base[si + 1])
        votes = defaultdict(Counter)
        li, lw, gj, gw = vidx[sl], vw[sl], gjoint[si], gweight[si]
        for v in range(len(gj)):
            dl = sorted(((w, i) for w, i in zip(lw[v], li[v]) if w > 0), reverse=True)
            dg = sorted(((w, j) for w, j in zip(gw[v], gj[v]) if w > 1e-4), reverse=True)
            if len(dl) == 1 and len(dg) >= 1: votes[dl[0][1]][dg[0][1]] += 3
            for k in range(min(len(dl), len(dg))):
                unique_l = all(abs(dl[k][0] - o[0]) > 0.02 for n, o in enumerate(dl) if n != k)
                unique_g = all(abs(dg[k][0] - o[0]) > 0.02 for n, o in enumerate(dg) if n != k)
                if unique_l and unique_g and abs(dl[k][0] - dg[k][0]) < 0.03: votes[dl[k][1]][dg[k][1]] += 1
        mapping, weak = {}, []
        for local, counter in sorted(votes.items()):
            (top, n), total = counter.most_common(1)[0], sum(counter.values())
            mapping[int(local)] = int(top)
            if n / total < 0.9: weak.append((int(local), bones[top]["name"], n, total))
        entry = {"section": si, "material": mats[si], "first_index": int(first_index[si]), "index_count": int(gicount[si]),
                 "vertex_count": int(len(gj)), "draws": section_draws.get(si, []),
                 "local_to_skeleton": {str(k): v for k, v in mapping.items()},
                 "local_to_name": {str(k): bones[v]["name"] for k, v in mapping.items()}}
        # 用該區段 draw 的 cb4 驗證：子骨原點經父骨矩陣與經自身矩陣後應落在同一點（剛體連接）
        check = None
        if section_draws.get(si):
            cb = np.frombuffer(mine[section_draws[si][0]]["vs-cb4_buf"][1].read_bytes(), dtype=np.float32).reshape(-1, 4)
            inv = {g: l for l, g in mapping.items()}
            def mat(local): return cb[local * 3: local * 3 + 3].astype(np.float64)
            gaps = []
            for g, l in inv.items():
                p = bones[g]["parent"]
                if p in inv:
                    h = np.append(bind_pos[g], 1.0)
                    gaps.append((float(np.linalg.norm(mat(l) @ h - mat(inv[p]) @ h)), bones[g]["name"]))
            if gaps:
                arr = np.array([g[0] for g in gaps])
                check = {"pairs": len(gaps), "median_gap_cm": round(float(np.median(arr)), 4), "p90_gap_cm": round(float(np.percentile(arr, 90)), 4),
                         "worst": [(n, round(g, 3)) for g, n in sorted(gaps, reverse=True)[:5]]}
        entry["joint_continuity_check"] = check
        result["sections"].append(entry)
        print(f"section {si} {mats[si]:34s} first_index={first_index[si]:6d} count={gicount[si]:6d} draws={len(section_draws.get(si, []))} mapped_bones={len(mapping)} weak={len(weak)} check={check}")
        for w in weak[:6]: print("    weak:", w)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(result, ensure_ascii=False, indent=1), encoding="utf-8")
    print("wrote", out_path)
    return 0

if __name__ == "__main__":
    raise SystemExit(main())

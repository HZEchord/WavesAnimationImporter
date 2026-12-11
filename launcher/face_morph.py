"""臉部表情、唱歌口型與眼神視線系統（VMD Morph / 眼球骨 → 鳴潮原生 16 通道 MorphTarget）。

架構：
1. 鳴潮角色臉部與眼球僅綁定在 `Bip001Head` 單一骨頭上，眨眼、微笑、口型（A/I/U/E/O）與瞳孔視線（Pupil_L/R）
   皆存於 `USkeletalMesh` 內的 `UMorphTarget` 頂點位移表。
2. 擷取每個角色 16 個核心表情通道中有實際位移的稀疏臉部頂點（約 1,500～2,800 點）：
   - `MorphIndices.buf` (uint32 × M)
   - `MorphDeltas.buf`  (float4 × M × 16)
3. 烘焙動作時輸出逐幀 16 通道權重 `MorphWeights.buf`（每幀 64 bytes）：
   - 自動轉換 VMD 表情軌（あいうえお、まばたき、笑い、ウィンク、にやり、困る、怒り…）與眼球骨（両目／左目／右目）。
   - 若動作本身未含眨眼軌，自動合成自然柔和的週期眨眼；雙人互動模式下並可自動微調瞳孔視線看向主控。
"""
from __future__ import annotations

import json
from pathlib import Path
import struct
from typing import Dict, List, Optional, Tuple

import numpy as np

# 16 個標準化鳴潮 MorphTarget 通道（固定順序對應 FaceMorphOverride.hlsl w0..w3）
MORPH_CHANNELS: Tuple[str, ...] = (
    "A",          # 0: 張嘴 あ / Ah
    "I",          # 1: 口型 い / Ih
    "U",          # 2: 口型 う / Uh
    "E",          # 3: 口型 え / Eh
    "O",          # 4: 口型 お / Oh
    "M_Smile_L",  # 5: 左嘴角上揚微笑
    "M_Smile_R",  # 6: 右嘴角上揚微笑
    "M_Laugh",    # 7: 開口露齒笑 ワ / Laugh
    "E_Close",    # 8: 雙眼閉合眨眼 まばたき
    "E_Smile_L",  # 9: 左眼笑眼彎彎 笑い / ウィンク
    "E_Smile_R",  # 10: 右眼笑眼彎彎 笑い / ウィンク右
    "B_Happy",    # 11: 眉毛柔和／開心 にこり
    "B_Sad",      # 12: 眉毛困擾／八字眉 困る
    "B_Anger",    # 13: 眉毛生氣／皺眉 怒り
    "Pupil_L",    # 14: 瞳孔往左看
    "Pupil_R",    # 15: 瞳孔往右看
)
CHANNEL_INDEX: Dict[str, int] = {name: i for i, name in enumerate(MORPH_CHANNELS)}
NUM_CHANNELS = len(MORPH_CHANNELS)

# 鳴潮不同體型角色的 UMorphTarget 名稱候選對照
WUWA_TARGET_CANDIDATES: Dict[str, Tuple[str, ...]] = {
    "A": ("A", "M_A", "Aa"),
    "I": ("I", "M_I"),
    "U": ("U", "M_U"),
    "E": ("E", "M_E"),
    "O": ("O", "M_O"),
    "M_Smile_L": ("M_Smile_L",),
    "M_Smile_R": ("M_Smile_R",),
    "M_Laugh": ("M_Laugh", "M_OpenSmall"),
    "E_Close": ("E_Close",),
    "E_Smile_L": ("E_Smile_L",),
    "E_Smile_R": ("E_Smile_R",),
    "B_Happy": ("B_Happy", "B_Cheerful"),
    "B_Sad": ("B_Sad",),
    "B_Anger": ("B_Anger",),
    "Pupil_L": ("Pupil_L",),
    "Pupil_R": ("Pupil_R",),
}

# MMD VMD 日文／英文常見表情名稱 -> [(通道名, 權重倍率), ...]
VMD_MORPH_MAP: Dict[str, Tuple[Tuple[str, float], ...]] = {
    # 口型（唱歌對嘴）
    "あ": (("A", 1.0),),
    "あ２": (("A", 0.85),),
    "あ2": (("A", 0.85),),
    "い": (("I", 1.0),),
    "う": (("U", 1.0),),
    "え": (("E", 1.0),),
    "お": (("O", 1.0),),
    "ワ": (("M_Laugh", 1.0),),
    "ω": (("M_Smile_L", 0.7), ("M_Smile_R", 0.7)),
    "にやり": (("M_Smile_L", 0.9), ("M_Smile_R", 0.9)),
    "にやり２": (("M_Smile_L", 1.0), ("M_Smile_R", 1.0)),
    "にっこり": (("M_Smile_L", 0.8), ("M_Smile_R", 0.8), ("B_Happy", 0.6)),
    "口角上げ": (("M_Smile_L", 0.9), ("M_Smile_R", 0.9)),
    "微笑": (("M_Smile_L", 0.65), ("M_Smile_R", 0.65)),
    # 眼睛（眨眼、笑眼、單眼眨）
    "まばたき": (("E_Close", 1.0),),
    "blink": (("E_Close", 1.0),),
    "笑い": (("E_Smile_L", 1.0), ("E_Smile_R", 1.0), ("M_Smile_L", 0.35), ("M_Smile_R", 0.35)),
    "なごみ": (("E_Smile_L", 0.8), ("E_Smile_R", 0.8)),
    "ウィンク": (("E_Smile_L", 1.0),),
    "ウィンク２": (("E_Smile_L", 1.0),),
    "ウィンク右": (("E_Smile_R", 1.0),),
    "ｳｨﾝｸ右": (("E_Smile_R", 1.0),),
    "ウィンク２右": (("E_Smile_R", 1.0),),
    # 眉毛與情緒
    "にこり": (("B_Happy", 1.0),),
    "上": (("B_Happy", 0.6),),
    "困る": (("B_Sad", 1.0),),
    "真面目": (("B_Anger", 0.45),),
    "怒り": (("B_Anger", 1.0),),
    # 英文 VRM / ARKit 常見別名
    "a": (("A", 1.0),),
    "aa": (("A", 1.0),),
    "i": (("I", 1.0),),
    "ih": (("I", 1.0),),
    "u": (("U", 1.0),),
    "ou": (("U", 1.0),),
    "e": (("E", 1.0),),
    "ee": (("E", 1.0),),
    "o": (("O", 1.0),),
    "oh": (("O", 1.0),),
    "joy": (("E_Smile_L", 0.9), ("E_Smile_R", 0.9), ("M_Smile_L", 0.7), ("M_Smile_R", 0.7)),
    "happy": (("E_Smile_L", 0.8), ("E_Smile_R", 0.8), ("M_Smile_L", 0.7), ("M_Smile_R", 0.7)),
    "fun": (("M_Smile_L", 0.8), ("M_Smile_R", 0.8), ("B_Happy", 0.6)),
    "sorrow": (("B_Sad", 1.0),),
    "angry": (("B_Anger", 1.0),),
}


def map_vmd_morph_name(raw_name: str) -> Tuple[Tuple[str, float], ...]:
    key = raw_name.strip()
    if key in VMD_MORPH_MAP:
        return VMD_MORPH_MAP[key]
    low = key.lower()
    return VMD_MORPH_MAP.get(low, ())


def extract_uasset_morph_buffers(
    uasset_bytes: bytes,
    uexp_bytes: bytes,
    active_sections: List[dict],
    total_out_verts: int,
) -> Optional[Tuple[bytes, bytes, int]]:
    """從角色 USkeletalMesh 的 .uasset+.uexp 擷取 16 通道稀疏臉部 MorphIndices.buf 與 MorphDeltas.buf。
    回傳 (indices_bytes, deltas_bytes, morph_vert_count)，若無任何表情資料則回傳 None。
    """
    import pak_reader

    names, imports, exports, full = pak_reader.parse_uasset_package(uasset_bytes, uexp_bytes)
    export_by_upper = {e["name"].upper(): e for e in exports if e["class"] == "MorphTarget"}
    if not export_by_upper:
        return None

    # 建立原始 LOD0 頂點編號 -> 輸出合併緩衝區頂點編號對照表
    src_to_out = np.full(max(total_out_verts * 2, 131072), -1, dtype=np.int32)
    out_cursor = 0
    for sec in active_sections:
        bv, nv = int(sec["base_vertex"]), int(sec["num_vertices"])
        if bv + nv > len(src_to_out):
            new_arr = np.full(bv + nv + 1024, -1, dtype=np.int32)
            new_arr[:len(src_to_out)] = src_to_out
            src_to_out = new_arr
        src_to_out[bv:bv + nv] = np.arange(out_cursor, out_cursor + nv, dtype=np.int32)
        out_cursor += nv

    dense_deltas = np.zeros((total_out_verts, NUM_CHANNELS, 3), dtype=np.float32)
    any_found = False
    delta_dtype = np.dtype([("pos", "<f4", (3,)), ("nrm", "<f4", (3,)), ("idx", "<u4")])

    for ch_idx, ch_name in enumerate(MORPH_CHANNELS):
        exp = None
        for cand in WUWA_TARGET_CANDIDATES[ch_name]:
            exp = export_by_upper.get(cand.upper())
            if exp is not None:
                break
        if exp is None:
            continue

        r = pak_reader._Reader(full, exp["serial_offset"])
        pak_reader._read_tagged_properties(r, names, imports, exports)
        if r.i32() == 1:
            r.skip(16)
        r.skip(2)  # FStripDataFlags
        lod_cnt = r.i32()
        if lod_cnt <= 0:
            continue
        delta_cnt = r.i32()
        if delta_cnt <= 0 or r.tell() + delta_cnt * 28 > exp["serial_offset"] + exp["serial_size"]:
            continue
        arr = np.frombuffer(r.read(delta_cnt * 28), dtype=delta_dtype)
        s_idx = arr["idx"]
        valid = s_idx < len(src_to_out)
        if not np.any(valid):
            continue
        out_v = src_to_out[s_idx[valid]]
        keep = (out_v >= 0) & (out_v < total_out_verts)
        if not np.any(keep):
            continue
        dense_deltas[out_v[keep], ch_idx, :] = arr["pos"][valid][keep]
        any_found = True

    if not any_found:
        return None

    # 僅保留在任一表情通道位移 > 0.001 cm 的頂點（通常約 1,500～2,800 點，極致精簡）
    max_disp = np.max(np.linalg.norm(dense_deltas, axis=2), axis=1)
    active_verts = np.flatnonzero(max_disp > 1e-3).astype(np.uint32)
    if len(active_verts) == 0:
        return None

    m_count = int(len(active_verts))
    sparse_f4 = np.zeros((m_count, NUM_CHANNELS, 4), dtype="<f4")
    sparse_f4[:, :, :3] = dense_deltas[active_verts]
    return active_verts.astype("<u4").tobytes(), sparse_f4.tobytes(), m_count


def has_morph_buffers(mesh_dir: Optional[Path]) -> bool:
    if mesh_dir is None:
        return False
    return (mesh_dir / "MorphIndices.buf").is_file() and (mesh_dir / "MorphDeltas.buf").is_file()


def morph_vertex_count(mesh_dir: Optional[Path]) -> int:
    if not has_morph_buffers(mesh_dir):
        return 0
    return int((mesh_dir / "MorphIndices.buf").stat().st_size // 4)


def ensure_character_morph_buffers(
    char_id: str,
    mesh_dir: Optional[Path],
    skeleton_dir: Path,
    game_dir: Optional[Path] = None,
    tools_dir: Optional[Path] = None,
) -> int:
    """若該自訂角色尚無 MorphIndices.buf 且本機有《鳴潮》遊戲目錄，自動從 Pak 補齊 16 通道臉部表情表！"""
    if mesh_dir is None or not mesh_dir.is_dir():
        return 0
    if has_morph_buffers(mesh_dir):
        return morph_vertex_count(mesh_dir)
    if game_dir is None or not Path(game_dir).is_dir():
        return 0
    pos_file = mesh_dir / "Position.buf"
    if not pos_file.is_file():
        return 0
    total_verts = int(pos_file.stat().st_size // 12)
    try:
        import body_anim
        import pak_reader

        cands = pak_reader.discover_pak_characters(Path(game_dir), skeleton_dir, tools_dir=tools_dir)
        hit = next((c for c in cands if c["char_id"] == char_id), None)
        if hit is None:
            return 0
        st = pak_reader.KuroPakStore(Path(game_dir), skeleton_dir, tools_dir=tools_dir, include_hd=False)
        try:
            ua = st.read_file(f"{hit['vfs_path']}.uasset")
            ue = st.read_file(f"{hit['vfs_path']}.uexp")
        finally:
            st.close()
        sk = pak_reader.parse_skeletal_mesh(ua, ue)
        active_secs = [s for s in sk["sections"] if not s["disabled"] and s["num_vertices"] > 0 and s["index_count"] > 0]
        sum_nv = sum(int(s["num_vertices"]) for s in active_secs)
        if sum_nv != total_verts:
            return 0
        extracted = extract_uasset_morph_buffers(ua, ue, active_secs, total_verts)
        if extracted is None:
            return 0
        idx_b, del_b, m_cnt = extracted
        body_anim.write_atomic(mesh_dir / "MorphIndices.buf", idx_b)
        body_anim.write_atomic(mesh_dir / "MorphDeltas.buf", del_b)
        return m_cnt
    except Exception:
        return 0


def build_morph_weights(
    clip: dict,
    frame_count: int,
    fps: float,
    auto_blink: bool = True,
    gaze_yaw_deg: Optional[np.ndarray] = None,
    gentle_smile: float = 0.0,
) -> np.ndarray:
    """組裝 (frame_count, 16) float32 臉部表情權重矩陣（範圍 0..1）。"""
    F = max(int(frame_count), 1)
    weights = np.zeros((F, NUM_CHANNELS), dtype=np.float32)
    raw_morphs: Dict[str, List[float]] = clip.get("morphs", {}) or {}
    for ch_name, seq in raw_morphs.items():
        if ch_name in CHANNEL_INDEX:
            arr = np.asarray(seq, dtype=np.float32).ravel()
            if len(arr) == F:
                weights[:, CHANNEL_INDEX[ch_name]] = np.clip(arr, 0.0, 1.0)
            elif len(arr) > 0:
                xs = np.linspace(0, len(arr) - 1, F)
                weights[:, CHANNEL_INDEX[ch_name]] = np.clip(np.interp(xs, np.arange(len(arr)), arr), 0.0, 1.0)

    # 若動作未帶眨眼或笑眼，自動補上柔和自然眨眼（每 3.8 秒一次 0.16 秒餘弦眨眼）
    eye_activity = weights[:, CHANNEL_INDEX["E_Close"]] + weights[:, CHANNEL_INDEX["E_Smile_L"]] + weights[:, CHANNEL_INDEX["E_Smile_R"]]
    if auto_blink and float(np.max(eye_activity)) < 0.05 and F >= int(max(fps, 10.0)):
        t = np.arange(F, dtype=np.float64) / max(float(fps), 1.0)
        period = 3.8
        dur = 0.16
        # 避開第 0 幀與最後一幀，確保循環無接縫跳動
        phase = (t + 1.4) % period
        in_blink = (phase < dur) & (t > 0.2) & (t < (F - 2) / max(float(fps), 1.0))
        blink_curve = np.zeros(F, dtype=np.float32)
        blink_curve[in_blink] = (0.5 * (1.0 - np.cos(2.0 * np.pi * phase[in_blink] / dur))).astype(np.float32)
        weights[:, CHANNEL_INDEX["E_Close"]] = blink_curve

    if gentle_smile > 0.0:
        for s_ch in ("M_Smile_L", "M_Smile_R"):
            ci = CHANNEL_INDEX[s_ch]
            weights[:, ci] = np.maximum(weights[:, ci], float(gentle_smile))

    if gaze_yaw_deg is not None:
        g = np.asarray(gaze_yaw_deg, dtype=np.float32).ravel()
        if len(g) == F:
            # 水平視線偏角（最大 ±18° 對應 1.0 瞳孔位移）
            norm_g = np.clip(g / 18.0, -1.0, 1.0)
            weights[:, CHANNEL_INDEX["Pupil_L"]] = np.maximum(weights[:, CHANNEL_INDEX["Pupil_L"]], np.clip(norm_g, 0.0, 1.0))
            weights[:, CHANNEL_INDEX["Pupil_R"]] = np.maximum(weights[:, CHANNEL_INDEX["Pupil_R"]], np.clip(-norm_g, 0.0, 1.0))

    # 避免閉眼與笑眼同時疊加造成眼皮穿模
    eye_smile = 0.5 * (weights[:, CHANNEL_INDEX["E_Smile_L"]] + weights[:, CHANNEL_INDEX["E_Smile_R"]])
    weights[:, CHANNEL_INDEX["E_Close"]] *= np.clip(1.0 - eye_smile * 1.2, 0.0, 1.0)
    return np.clip(weights, 0.0, 1.0).astype("<f4")

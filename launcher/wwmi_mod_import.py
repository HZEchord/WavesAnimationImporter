"""外部 WWMI 角色外觀 Mod（資料夾或 .zip）直讀轉換器（對齊 EAI 掃描外部 EFMI 角色 Mod 之體驗）。

功能：
1. 直接解析社群（如 GameBanana）下載之 WWMI 角色外觀 Mod（`.ini` + `Meshes/*.buf` + `Textures/*.dds`，或 `.zip` 壓縮包）。
2. 自動模擬 `[Constants]` 預設開關狀態（避免同部位多套切換服裝重疊破圖），解析各繪製區段之 `drawindexed`、材質貼圖與 `$custom_mesh_scale`。
3. 自動對接目標基底角色骨架（支援 WWMI `SkeletonMerger` `$vg_offset/$vg_count`、`FullRangeVGBuffer` 16-bit 頂點群組 `cs-t35`、
   `ForwardMap` `cs-t37` 與標準 8-bit `Blend.buf`），將權重壓縮轉換為本工具雙宿主通用之 `Blend8.buf` / `Blend16.buf`。
4. 轉換完成後即成為獨立外觀角色（例如 `守岸人 [外觀: 晚禮服]`），可在男漂泊者面前生成、套用任意 VMD/FBX 舞蹈與胸骨／頭髮物理，並進行雙人互動！
"""
from __future__ import annotations

import json
from pathlib import Path
import re
import shutil
import struct
import tempfile
from typing import Callable, Dict, List, Optional, Tuple
import zipfile

import numpy as np

import deps
import fmodel_char
import pak_reader

SRGB_DXGI_FORMATS = {29, 72, 75, 78, 91, 99}


def _slugify(text: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "_", text.lower()).strip("_")
    return s[:28] or "skin"


def _inspect_dds_header(dds_path: Path) -> Tuple[int, int, int, bool]:
    """回傳 (width, height, dxgi_format, is_srgb)。支援標準 DX10 與傳統 FourCC/BitMask DDS 標頭。"""
    raw = dds_path.read_bytes()[:148]
    if len(raw) < 128 or raw[:4] != b"DDS ":
        return (0, 0, 0, False)
    height, width = struct.unpack_from("<II", raw, 12)
    pf_flags, fourcc = struct.unpack_from("<I4s", raw, 80)
    if (pf_flags & 0x4) and fourcc == b"DX10" and len(raw) >= 148:
        (dxgi_fmt,) = struct.unpack_from("<I", raw, 128)
        return (int(width), int(height), int(dxgi_fmt), int(dxgi_fmt) in SRGB_DXGI_FORMATS)
    # 傳統非 DX10 DDS 標頭（FourCC DXT1/DXT5/ATI2/BC5U 或未壓縮 RGBA）沒有內嵌 sRGB 旗標
    fmt_map = {b"DXT1": 71, b"DXT3": 74, b"DXT5": 77, b"ATI2": 83, b"BC5U": 83}
    return (int(width), int(height), fmt_map.get(fourcc, 28), False)


def _classify_dds_role(dds_path: Path, res_name: str, comp_kind: str, slot_hint: str = "") -> str:
    """綜合資源名稱、檔名關鍵字、PS 槽位與 DDS DXGI sRGB 標頭判定貼圖角色。"""
    tag = f"{res_name} {dds_path.stem}".lower()
    w, h, dxgi, is_srgb = _inspect_dds_header(dds_path)

    if any(k in tag for k in ("_skin", "skinramp", "ramp")):
        return "skin"
    if any(k in tag for k in ("_hm", "hairmask", "hair_mask")):
        return "hair_mask"
    if any(k in tag for k in ("_ftm", "typemask", "type_mask")):
        return "type_mask"
    if any(k in tag for k in ("_rgid", "regionid")):
        return "region_id"
    if any(k in tag for k in ("_id", "idmap", "idmask", "id_mask")) and not tag.endswith("guid"):
        return "id_mask"
    if any(k in tag for k in ("normal", "lightmap", "_n", "-n")) or re.search(r"(?:^|[_\-\s])n$", dds_path.stem.lower()):
        return "normal"
    if any(k in tag for k in ("mask",)) and comp_kind in ("bangs", "hair"):
        return "hair_mask"
    if any(k in tag for k in ("diffuse", "albedo", "basecolor", "maintex", "color")) or re.search(r"(?:^|[_\-\s])d$", dds_path.stem.lower()):
        return "diffuse"

    if is_srgb:
        return "skin" if (0 < h <= 64 and w >= 128) else "diffuse"
    if dxgi == 83:  # BC5 雙通道必定為法線貼圖
        return "normal"
    if slot_hint == "ps-t0":
        return "diffuse"
    if slot_hint == "ps-t1":
        return "hair_mask" if comp_kind in ("bangs", "hair") else "normal"
    return "diffuse"


def _eval_ini_cond(expr: str, env: Dict[str, float]) -> bool:
    """安全求值 3DMigoto INI 條件式（如 `$swapvar == 0 && $hat == 1`）。"""
    s = expr.strip()
    if not s:
        return True

    def repl_var(m: re.Match) -> str:
        vname = m.group(0).lower()
        return str(float(env.get(vname, 0.0)))

    s = re.sub(r"\$[A-Za-z0-9_]+", repl_var, s)
    s = s.replace("&&", " and ").replace("||", " or ")
    s = re.sub(r"!(?!=)", " not ", s)
    if not re.fullmatch(r"[0-9.\s+\-*/%<>=!()andort]+", s):
        return True
    try:
        return bool(eval(s, {"__builtins__": {}}, {}))  # noqa: S307 - 白名單純算術比較字元
    except Exception:
        return True


def _find_mod_ini_files(mod_root: Path) -> List[Path]:
    inis = []
    for p in sorted(mod_root.rglob("*.ini")):
        parts_upper = [pt.upper() for pt in p.relative_to(mod_root).parts]
        if any(pt.startswith("DISABLED") for pt in parts_upper):
            continue
        inis.append(p)
    return inis


def guess_base_character(mod_source: Path, characters: List[dict]) -> str:
    """從外部 WWMI Mod 的資料夾名稱、INI 註解或 VB0 雜湊自動推測對應的基底角色 id。"""
    probe_text = mod_source.stem.lower()
    if mod_source.is_dir():
        for ini in _find_mod_ini_files(mod_source)[:3]:
            try:
                probe_text += "\n" + ini.read_text(encoding="utf-8", errors="ignore")[:8000].lower()
            except Exception:
                pass

    # 1. 比對現有角色 id 與中文名稱
    existing_ids = {c["id"] for c in characters}
    for c in characters:
        cid = c["id"].lower()
        cname = re.sub(r"（.*?）|\(.*?\)", "", c["name"]).strip().lower()
        if cid in ("rover_male_fmodel", "yangyang_fmodel") or "_skin" in cid or "_mod_" in cid:
            continue
        if (len(cid) >= 4 and cid in probe_text) or (len(cname) >= 2 and cname in probe_text):
            return c["id"]

    # 2. 比對英文別名 / 內部代號（如 shorekeeper -> shouanren, cartethyia -> katixiya, camellya -> chun, carlotta -> kamola/kelaita）
    aliases = {
        "shorekeeper": "shouanren",
        "changli": "changli",
        "camellya": "chun",
        "cartethyia": "katixiya",
        "fleurdelys": "fuludelisi",
        "jinhsi": "jinxi",
        "yinlin": "yinlin",
        "carlotta": "kamola" if "kamola" in existing_ids else "kelaita",
        "cantarella": "kanteleila" if "kanteleila" in existing_ids else "kanterelei",
        "zhezhi": "zhezhi",
        "phoebe": "feibi",
        "zani": "zanni",
        "roccia": "luokeke",
        "brant": "bulante",
        "ciaccona": "xiakong",
        "lupa": "lupa",
        "phrolova": "fuluoluo",
        "augusta": "aogusita",
        "iuno": "younuo",
        "sanhua": "sanhua",
        "baizhi": "bailian" if "bailian" in existing_ids else "baizhi",
        "verina": "jueyuan" if "jueyuan" in existing_ids else "weina",
        "encore": "anke",
        "jianxin": "jianxin",
        "chixia": "maxiaofang" if "maxiaofang" in existing_ids else "chixia",
        "danjin": "taidaonv" if "taidaonv" in existing_ids else "danjin",
        "taoqi": "taohua" if "taohua" in existing_ids else "taoqi",
        "rover": "rover_female" if "female" in probe_text or "f_" in probe_text else "rover_male",
        "yangyang": "yangyang",
    }
    for kw, target_id in aliases.items():
        if kw in probe_text and target_id in existing_ids:
            return target_id
    for raw_k, (cid, _) in fmodel_char.KNOWN_FMODEL_NAMES.items():
        if len(raw_k) >= 4 and raw_k in probe_text and cid in existing_ids:
            return cid
    return "shouanren" if "shouanren" in existing_ids else (characters[0]["id"] if characters else "yangyang")


def parse_wwmi_mod_folder(mod_root: Path, var_overrides: Optional[Dict[str, float]] = None) -> dict:
    """解析 WWMI 角色外觀 Mod 資料夾中的 .ini、緩衝區與繪製區段。"""
    mod_root = Path(mod_root)
    inis = _find_mod_ini_files(mod_root)
    if not inis:
        raise ValueError(f"在 {mod_root} 找不到任何有效的 .ini 設定檔")

    sections_raw: List[Tuple[Path, str, List[str]]] = []
    for ini_path in inis:
        cur_name = ""
        cur_lines: List[str] = []
        for raw_line in ini_path.read_text(encoding="utf-8", errors="ignore").splitlines():
            stripped = raw_line.strip()
            if not stripped:
                continue
            if stripped.startswith("[") and stripped.endswith("]"):
                if cur_name:
                    sections_raw.append((ini_path, cur_name, cur_lines))
                cur_name = stripped[1:-1].strip()
                cur_lines = []
            elif cur_name:
                cur_lines.append(stripped)
        if cur_name:
            sections_raw.append((ini_path, cur_name, cur_lines))

    # 1. 收集 [Constants] 預設變數與 [Resource*] 檔案資源
    constants: Dict[str, float] = {"$custom_mesh_scale": 1.0}
    resources: Dict[str, dict] = {}
    tex_overrides_by_hash: Dict[str, str] = {}
    section_map: Dict[str, Tuple[Path, List[str]]] = {}

    for ini_path, sname, lines in sections_raw:
        slow = sname.lower()
        section_map[slow] = (ini_path, lines)
        if slow == "constants":
            for ln in lines:
                if ln.startswith(";"):
                    continue
                m = re.match(r"(?:global\s+)?(?:persist\s+)?(\$[A-Za-z0-9_]+)\s*=\s*([-+]?\d+(?:\.\d+)?)", ln, re.IGNORECASE)
                if m:
                    constants[m.group(1).lower()] = float(m.group(2))
        elif slow.startswith("resource"):
            info: Dict[str, str] = {"name": sname}
            for ln in lines:
                if ln.startswith(";") or "=" not in ln:
                    continue
                k, v = [x.strip() for x in ln.split("=", 1)]
                info[k.lower()] = v
            if "filename" in info:
                fpath = (ini_path.parent / info["filename"].replace("\\", "/")).resolve()
                if fpath.is_file():
                    info["abs_path"] = str(fpath)
                    resources[slow] = info
        elif slow.startswith("textureoverride"):
            thash = ""
            tthis = ""
            for ln in lines:
                if ln.startswith(";") or "=" not in ln:
                    continue
                k, v = [x.strip() for x in ln.split("=", 1)]
                if k.lower() == "hash":
                    thash = v.lower()
                elif k.lower() == "this" and v.lower().startswith("resource"):
                    tthis = v.lower()
            if thash and tthis in resources:
                tex_overrides_by_hash[thash] = tthis

    if var_overrides:
        for k, v in var_overrides.items():
            constants[k.lower() if k.startswith("$") else f"${k.lower()}"] = float(v)

    # 2. 自動辨識網格緩衝區資源（Position / Vector / Texcoord / Color / Blend / Index / VG Remap）
    buffers: Dict[str, dict] = {}
    for rkey, rinfo in resources.items():
        p = Path(rinfo["abs_path"])
        if p.suffix.lower() not in (".buf", ".ib", ".vb"):
            continue
        tag = f"{rkey} {p.name.lower()}"
        if "position" in tag and "position" not in buffers:
            buffers["position"] = rinfo
        elif "vector" in tag and "vector" not in buffers:
            buffers["vector"] = rinfo
        elif "texcoord" in tag and "texcoord" not in buffers:
            buffers["texcoord"] = rinfo
        elif "color" in tag and "color" not in buffers:
            buffers["color"] = rinfo
        elif ("vertexvg" in tag or "fullrangevg" in tag) and "vertex_vg" not in buffers:
            buffers["vertex_vg"] = rinfo
        elif "forward" in tag and "remap" in tag and "forward_map" not in buffers:
            buffers["forward_map"] = rinfo
        elif "reverse" in tag and "remap" in tag:
            continue
        elif "shapekey" in tag:
            continue
        elif "blend" in tag and "remap" not in tag and "blend" not in buffers:
            buffers["blend"] = rinfo
        elif "index" in tag and "index" not in buffers:
            buffers["index"] = rinfo

    # 若 INI 透過 vb0/vb1/ib/cs-t35 綁定而資源名稱未含關鍵字，從區段指令補齊
    slot_to_buf = {"vb0": "position", "vb1": "vector", "vb2": "texcoord", "vb3": "color", "vb4": "blend", "ib": "index", "cs-t35": "vertex_vg", "cs-t37": "forward_map"}
    for _ini_path, _sname, lines in sections_raw:
        for ln in lines:
            if ln.startswith(";") or "=" not in ln:
                continue
            k, v = [x.strip() for x in ln.split("=", 1)]
            kl = k.lower()
            vl = re.sub(r"^(?:ref|copy)\s+", "", v.strip(), flags=re.IGNORECASE).lower()
            if kl in slot_to_buf and slot_to_buf[kl] not in buffers and vl in resources:
                buffers[slot_to_buf[kl]] = resources[vl]

    missing_core = [k for k in ("position", "index", "blend") if k not in buffers]
    if missing_core:
        raise ValueError(f"此 WWMI Mod 缺少必要的網格緩衝區：{', '.join(missing_core)}")

    # 3. 展開區段與 CommandList，擷取 (a) SkeletonMerger ($vg_offset/$vg_count) 與 (b) 各組件 drawindexed + 貼圖綁定
    vg_merges: List[dict] = []
    draws: List[dict] = []

    def walk_lines(lines: List[str], state: dict, depth: int = 0) -> None:
        if depth > 12:
            return
        cond_stack: List[Tuple[bool, bool, bool]] = []  # (parent_active, cur_active, any_taken)

        def is_active() -> bool:
            return all(pa and cur for pa, cur, _ in cond_stack)

        for ln in lines:
            if ln.startswith(";"):
                m_mesh = re.search(r"\[mesh:([^\]]+)\]", ln, re.IGNORECASE)
                if m_mesh and is_active():
                    state["mesh_label"] = m_mesh.group(1).strip()
                continue
            low = ln.lower()
            if low.startswith("if "):
                pa = is_active()
                res = _eval_ini_cond(ln[3:], state["env"]) if pa else False
                cond_stack.append((pa, res, res))
                continue
            if low.startswith(("elif ", "else if ")):
                if cond_stack:
                    pa, _cur, taken = cond_stack[-1]
                    expr = ln[5:] if low.startswith("elif ") else ln[8:]
                    res = (not taken) and (_eval_ini_cond(expr, state["env"]) if pa else False)
                    cond_stack[-1] = (pa, res, taken or res)
                continue
            if low == "else":
                if cond_stack:
                    pa, _cur, taken = cond_stack[-1]
                    res = pa and (not taken)
                    cond_stack[-1] = (pa, res, True)
                continue
            if low == "endif":
                if cond_stack:
                    cond_stack.pop()
                continue

            if not is_active() or "=" not in ln:
                continue
            k, v = [x.strip() for x in ln.split("=", 1)]
            kl, vl = k.lower(), v.lower()
            if kl == "match_first_index":
                try:
                    state["match_first_index"] = int(v)
                except ValueError:
                    pass
            elif kl.startswith("$"):
                try:
                    state["env"][kl] = float(v)
                except ValueError:
                    pass
            elif kl.startswith("ps-t") or kl.startswith("resource") or kl == "this":
                rref = re.sub(r"^(?:ref|copy)\s+", "", vl).strip()
                if rref in resources and Path(resources[rref]["abs_path"]).suffix.lower() == ".dds":
                    state["textures"][kl] = resources[rref]
            elif kl == "run":
                if "skeletonmerger" in vl:
                    vg_merges.append({
                        "match_first_index": state.get("match_first_index", -1),
                        "vg_offset": int(round(state["env"].get("$vg_offset", 0.0))),
                        "vg_count": int(round(state["env"].get("$vg_count", 0.0))),
                    })
                elif vl in section_map:
                    walk_lines(section_map[vl][1], state, depth + 1)
            elif kl == "drawindexed":
                parts = [p.strip() for p in v.split(",")]
                if len(parts) >= 3:
                    try:
                        icnt, fidx, bvert = int(parts[0]), int(parts[1]), int(parts[2])
                    except ValueError:
                        continue
                    if icnt > 0:
                        draws.append({
                            "index_count": icnt,
                            "first_index": fidx,
                            "base_vertex": bvert,
                            "match_first_index": state.get("match_first_index", -1),
                            "mesh_label": state.get("mesh_label", "") or state.get("section_name", ""),
                            "blend_remap_id": int(round(state["env"].get("$blend_remap_id", 0.0))),
                            "weights_per_vertex": int(round(state["env"].get("$weights_per_vertex_count", 0.0))),
                            "custom_mesh_scale": float(state["env"].get("$custom_mesh_scale", 1.0)),
                            "textures": dict(state["textures"]),
                        })

    for _ini_path, sname, lines in sections_raw:
        if sname.lower().startswith("textureoverride"):
            st = {
                "section_name": sname,
                "mesh_label": "",
                "match_first_index": -1,
                "env": dict(constants),
                "textures": {},
            }
            walk_lines(lines, st, 0)

    if not draws:
        raise ValueError("在此 WWMI Mod 的 .ini 內找不到任何有效的 drawindexed 繪製區段")

    # 去重相同 (first_index, index_count, base_vertex) 的重複呼叫
    unique_draws: List[dict] = []
    seen_ranges: set[Tuple[int, int, int]] = set()
    for d in draws:
        rk = (d["first_index"], d["index_count"], d["base_vertex"])
        if rk not in seen_ranges:
            seen_ranges.add(rk)
            unique_draws.append(d)

    # 同時掃描資料夾內所有 .dds，供依組件編號（如 Components-0 ... .dds）自動補齊由 hash 觸發的貼圖
    all_dds = [p for p in sorted(mod_root.rglob("*.dds")) if not any(pt.upper().startswith("DISABLED") for pt in p.relative_to(mod_root).parts)]

    return {
        "buffers": buffers,
        "vg_merges": vg_merges,
        "draws": unique_draws,
        "constants": constants,
        "all_dds": all_dds,
        "tex_overrides_by_hash": tex_overrides_by_hash,
        "resources": resources,
    }


def _build_vg_to_skeleton_map(
    base_bone_map: dict,
    vg_merges: List[dict],
    skeleton_dir: Path,
    game_dir: Optional[Path] = None,
) -> Dict[int, int]:
    """建立 WWMI MergedSkeleton VG 編號 -> 基底角色全骨架 bone index 對照表。"""
    num_bones = len(base_bone_map["bones"])
    base_sections = base_bone_map.get("sections", [])

    # 若基底角色舊版 bone_map 尚未記錄 ue4_bone_map 且本機有鳴潮遊戲目錄，直接從 Pak 補讀精確 GPU Section BoneMap
    has_ue4_bmap = any("ue4_bone_map" in s for s in base_sections)
    ue4_sections_by_first_idx: Dict[int, List[int]] = {}
    ue4_sections_list: List[List[int]] = []

    if has_ue4_bmap:
        for s in base_sections:
            bm = [int(x) for x in s.get("ue4_bone_map", [])]
            if bm:
                ue4_sections_by_first_idx[int(s.get("ue4_base_index", s.get("first_index", -1)))] = bm
                ue4_sections_list.append(bm)
    elif game_dir and Path(game_dir).is_dir():
        try:
            cid = base_bone_map.get("character_id", "")
            cand_chars = pak_reader.discover_pak_characters(Path(game_dir), skeleton_dir)
            hit = next((c for c in cand_chars if c["char_id"] == cid or (cid == "yangyang" and c["char_id"] == "yangyang_fmodel") or (cid == "rover_male" and c["char_id"] == "rover_male_fmodel")), None)
            if hit:
                st = pak_reader.KuroPakStore(Path(game_dir), skeleton_dir, include_hd=False)
                try:
                    sk = pak_reader.parse_skeletal_mesh(
                        st.read_file(f"{hit['vfs_path']}.uasset"),
                        st.read_file(f"{hit['vfs_path']}.uexp"),
                    )
                    base_name_to_idx = {b["name"]: b["index"] for b in base_bone_map["bones"]}
                    for sec in sk["sections"]:
                        remapped_bm = [base_name_to_idx.get(sk["bones"][int(b)]["name"], 0) for b in sec["bone_map"]]
                        ue4_sections_by_first_idx[int(sec["base_index"])] = remapped_bm
                        ue4_sections_list.append(remapped_bm)
                finally:
                    st.close()
        except Exception:
            pass

    if not ue4_sections_list:
        for s in base_sections:
            l2s = s.get("local_to_skeleton", {})
            if l2s:
                mx = max(int(k) for k in l2s)
                bm = [int(l2s.get(str(i), l2s.get(i, 0))) for i in range(mx + 1)]
                if "first_index" in s:
                    ue4_sections_by_first_idx[int(s["first_index"])] = bm
                ue4_sections_list.append(bm)

    vg_map: Dict[int, int] = {}
    if vg_merges:
        for ci, vm in enumerate(vg_merges):
            mfi = vm["match_first_index"]
            voff = vm["vg_offset"]
            vcnt = vm["vg_count"]
            bm = ue4_sections_by_first_idx.get(mfi)
            if bm is None:
                # 依 vg_count 相符或組件順序 fallback
                bm = next((cand for cand in ue4_sections_list if len(cand) == vcnt), None)
                if bm is None and ci < len(ue4_sections_list):
                    bm = ue4_sections_list[ci]
            if bm:
                for k in range(min(vcnt, len(bm))):
                    vg_map[voff + k] = min(max(int(bm[k]), 0), num_bones - 1)

    # 未被 SkeletonMerger 覆蓋的 VG 編號直接對應基底全骨架 0..N-1（相容單一全骨架 VG 匯出之 Mod）
    for b in range(num_bones):
        vg_map.setdefault(b, b)
    return vg_map


def import_wwmi_mod(
    mod_source: Path,
    base_char_id: str,
    skeleton_dir: Path,
    char_id: str = "",
    display_name: str = "",
    host_id: str = "yangyang",
    game_dir: Optional[Path] = None,
    var_overrides: Optional[Dict[str, float]] = None,
    progress: Callable[[str], None] = print,
) -> dict:
    """匯入外部 WWMI 角色外觀 Mod（資料夾或 .zip），套用 base_char_id 的骨架並註冊為可生成跳舞角色。"""
    mod_source = Path(mod_source)
    skeleton_dir = Path(skeleton_dir)
    chars_data = json.loads((skeleton_dir / "characters.json").read_text(encoding="utf-8"))
    base_entry = next((c for c in chars_data["characters"] if c["id"] == base_char_id), None)
    if base_entry is None:
        raise ValueError(f"找不到基底角色：{base_char_id}")
    base_bone_map = json.loads((skeleton_dir / base_entry["bone_map"]).read_text(encoding="utf-8"))
    bones = base_bone_map["bones"]
    parents = [b["parent"] for b in bones]

    tmp_ctx = tempfile.TemporaryDirectory() if (mod_source.is_file() and mod_source.suffix.lower() == ".zip") else None
    try:
        if tmp_ctx is not None:
            progress(f"解壓縮外部 WWMI 外觀壓縮包：{mod_source.name}…")
            extract_dir = Path(tmp_ctx.name)
            deps.safe_extract(mod_source, extract_dir)
            mod_root = extract_dir
        else:
            mod_root = mod_source

        mod_label = mod_source.stem
        base_clean_name = re.sub(r"（生成用）|（男・生成用）", "", base_entry["name"]).strip()
        if not char_id:
            base_slug = re.sub(r"_fmodel$", "", base_char_id)
            char_id = f"{base_slug}_mod_{_slugify(mod_label)}"
        if not display_name:
            display_name = f"{base_clean_name} [外觀: {mod_label}]"

        progress(f"解析 WWMI 外觀設定與網格緩衝區：{mod_label}…")
        parsed = parse_wwmi_mod_folder(mod_root, var_overrides=var_overrides)
        bufs = parsed["buffers"]
        vg_to_skel = _build_vg_to_skeleton_map(base_bone_map, parsed["vg_merges"], skeleton_dir, game_dir=game_dir)

        pos_raw = Path(bufs["position"]["abs_path"]).read_bytes()
        total_verts = len(pos_raw) // 12
        positions = np.frombuffer(pos_raw, dtype="<f4", count=total_verts * 3).reshape(total_verts, 3).copy()

        if "vector" in bufs:
            vec_raw = Path(bufs["vector"]["abs_path"]).read_bytes()
            vectors = np.frombuffer(vec_raw, dtype=np.int8, count=total_verts * 8).reshape(total_verts, 8).copy()
        else:
            vectors = np.zeros((total_verts, 8), dtype=np.int8)
            vectors[:, 0] = 127
            vectors[:, 6] = 127
            vectors[:, 7] = 127

        if "texcoord" in bufs:
            uv_info = bufs["texcoord"]
            uv_raw = Path(uv_info["abs_path"]).read_bytes()
            uv_stride = int(uv_info.get("stride", 0)) or (len(uv_raw) // max(total_verts, 1))
            n_uv = max(1, min(4, uv_stride // 4))
            uv_src = np.frombuffer(uv_raw, dtype="<f2", count=total_verts * (uv_stride // 2)).reshape(total_verts, uv_stride // 2)
            uv4 = np.empty((total_verts, 4, 2), dtype="<f2")
            for uvi in range(4):
                uv4[:, uvi, :] = uv_src[:, uvi * 2: uvi * 2 + 2] if uvi < n_uv else uv_src[:, 0:2]
            texcoords = uv4.reshape(total_verts, 8)
        else:
            texcoords = np.zeros((total_verts, 8), dtype="<f2")

        if "color" in bufs:
            col_raw = Path(bufs["color"]["abs_path"]).read_bytes()
            colors = np.frombuffer(col_raw, dtype=np.uint8, count=total_verts * 4).reshape(total_verts, 4).copy()
        else:
            colors = np.full((total_verts, 4), 255, dtype=np.uint8)

        idx_info = bufs["index"]
        idx_raw = Path(idx_info["abs_path"]).read_bytes()
        idx_fmt = idx_info.get("format", "").upper()
        is_u16_ib = "R16_UINT" in idx_fmt or int(idx_info.get("stride", 4)) in (2, 6)
        indices_all = np.frombuffer(idx_raw, dtype="<u2" if is_u16_ib else "<u4").astype(np.uint32)

        blend_info = bufs["blend"]
        blend_raw = Path(blend_info["abs_path"]).read_bytes()
        blend_stride = int(blend_info.get("stride", 0)) or (len(blend_raw) // max(total_verts, 1))
        n_inf = 8 if blend_stride >= 16 else 4
        blend_mat = np.frombuffer(blend_raw, dtype=np.uint8, count=total_verts * blend_stride).reshape(total_verts, blend_stride)
        blend_j = blend_mat[:, :n_inf].astype(np.int32)
        blend_w = blend_mat[:, n_inf: n_inf * 2].astype(np.float32)

        full_vg: Optional[np.ndarray] = None
        if "vertex_vg" in bufs:
            vg_raw = Path(bufs["vertex_vg"]["abs_path"]).read_bytes()
            vg_per_v = max(1, (len(vg_raw) // 2) // max(total_verts, 1))
            full_vg = np.frombuffer(vg_raw, dtype="<u2", count=total_verts * vg_per_v).reshape(total_verts, vg_per_v).astype(np.int32)

        fwd_map: Optional[np.ndarray] = None
        if "forward_map" in bufs:
            fwd_raw = Path(bufs["forward_map"]["abs_path"]).read_bytes()
            fwd_map = np.frombuffer(fwd_raw, dtype="<u2").astype(np.int32)

        max_vg_id = max(
            int(full_vg.max()) if full_vg is not None and full_vg.size else 0,
            int(fwd_map.max()) if fwd_map is not None and fwd_map.size else 0,
            int(blend_j.max()) if blend_j.size else 0,
            max(vg_to_skel.keys(), default=0),
        )
        vg_lut = np.zeros(max_vg_id + 1, dtype=np.int32)
        for k_vg, v_sk in vg_to_skel.items():
            if 0 <= k_vg <= max_vg_id:
                vg_lut[k_vg] = v_sk

        # 準備基底角色原始各區段 kind 與貼圖（當外部 Mod 只改部分部件或未自帶貼圖時可自動沿用基底貼圖！）
        base_mesh_tex_dir = skeleton_dir / "meshes" / base_char_id / "Textures"
        base_sec_by_mfi: Dict[int, dict] = {}
        for bs in base_bone_map.get("sections", []):
            mfi_key = int(bs.get("ue4_base_index", bs.get("first_index", -1)))
            if mfi_key >= 0:
                base_sec_by_mfi[mfi_key] = bs

        tex_dir = skeleton_dir / "meshes" / char_id / "Textures"
        tex_dir.mkdir(parents=True, exist_ok=True)
        copied_dds: Dict[Path, str] = {}
        shared_skin_dds = ""

        def stage_dds(src_dds: Path) -> str:
            src_res = src_dds.resolve()
            if src_res not in copied_dds:
                dst_name = src_res.name
                if (tex_dir / dst_name).exists() and (tex_dir / dst_name).resolve() != src_res:
                    dst_name = f"{len(copied_dds)}_{dst_name}"
                shutil.copy2(src_res, tex_dir / dst_name)
                copied_dds[src_res] = dst_name
            return copied_dds[src_res]

        # 若 Mod 含有 Skin Ramp 貼圖或基底角色已有 shared_skin_dds，先複製備用
        for dds_cand in parsed["all_dds"]:
            if _classify_dds_role(dds_cand, dds_cand.stem, "cloth") == "skin":
                shared_skin_dds = stage_dds(dds_cand)
                break
        if not shared_skin_dds and base_bone_map.get("shared_skin_dds"):
            base_skin = base_mesh_tex_dir / base_bone_map["shared_skin_dds"]
            if base_skin.is_file():
                shared_skin_dds = stage_dds(base_skin)

        pos_parts, vec_parts, uv_parts, col_parts, b8_parts, b16_parts, idx_parts = [], [], [], [], [], [], []
        prim_clouds = []
        sections_meta = []
        vertex_offset = 0
        index_offset = 0

        for di, d in enumerate(parsed["draws"]):
            fidx, icnt, bvert = d["first_index"], d["index_count"], d["base_vertex"]
            raw_slice = indices_all[fidx:fidx + icnt].astype(np.int64) + int(bvert)
            if len(raw_slice) == 0:
                continue
            v_min = int(raw_slice.min())
            v_max = int(raw_slice.max())
            if v_min < 0 or v_max >= total_verts:
                continue
            nv = v_max - v_min + 1
            local_idx = (raw_slice - v_min + vertex_offset).astype("<u4")

            scale = float(d.get("custom_mesh_scale", 1.0)) or 1.0
            pos_cm = positions[v_min:v_max + 1] * scale
            pos_parts.append(pos_cm.astype("<f4"))
            vec_parts.append(vectors[v_min:v_max + 1])
            uv_parts.append(texcoords[v_min:v_max + 1])
            col_parts.append(colors[v_min:v_max + 1])

            # 解析該繪製區段的頂點權重與 MergedVG -> 基底骨架對照
            w_slice = blend_w[v_min:v_max + 1]
            if full_vg is not None:
                w_cnt = min(full_vg.shape[1], w_slice.shape[1])
                vg_ids = full_vg[v_min:v_max + 1, :w_cnt]
                w_use = w_slice[:, :w_cnt]
            elif fwd_map is not None and len(fwd_map) >= (d["blend_remap_id"] + 1) * 512:
                rid_off = d["blend_remap_id"] * 512
                loc_ids = np.clip(blend_j[v_min:v_max + 1], 0, 511)
                vg_ids = fwd_map[rid_off + loc_ids]
                w_use = w_slice
            else:
                vg_ids = blend_j[v_min:v_max + 1]
                w_use = w_slice

            skel_j_all = vg_lut[np.clip(vg_ids, 0, max_vg_id)]
            if skel_j_all.shape[1] > 4:
                top4 = np.argsort(-w_use, axis=1)[:, :4]
                rows = np.arange(nv)[:, None]
                joints4, weights4 = skel_j_all[rows, top4], w_use[rows, top4]
            else:
                joints4, weights4 = skel_j_all, w_use

            loc_j, u8_w, local_to_skel = fmodel_char._compact_primitive_bones(joints4, weights4, parents)
            b8_parts.append(np.hstack([loc_j, u8_w]))
            z4 = np.zeros((nv, 4), dtype=np.uint8)
            b16_parts.append(np.hstack([loc_j, z4, u8_w, z4]))
            idx_parts.append(local_idx)

            # 判定部位種類（優先依基底角色對應 match_first_index，其次依 mesh 註解名稱）
            base_sec = base_sec_by_mfi.get(d["match_first_index"])
            if base_sec is None and di < len(base_bone_map.get("sections", [])):
                cand_bs = base_bone_map["sections"][di]
                if d["match_first_index"] < 0:
                    base_sec = cand_bs
            label = d["mesh_label"] or (base_sec["material"] if base_sec else f"Part{di}")
            kind = base_sec["kind"] if base_sec else fmodel_char.classify_primitive(label, 0)
            if any(k in label.lower() for k in ("bang", "hair", "face", "eye", "alpha")):
                kind = fmodel_char.classify_primitive(label, 0)

            prim_clouds.append((kind, pos_cm.astype(np.float64), joints4, weights4))

            # 收集此區段的 .dds 貼圖：1. INI 直接綁定 -> 2. 檔名含 Component 編號 -> 3. 基底角色同部位貼圖保底
            role_dds: Dict[str, str] = {}
            for slot_k, rinfo in d["textures"].items():
                p_dds = Path(rinfo["abs_path"])
                role = _classify_dds_role(p_dds, rinfo["name"], kind, slot_hint=slot_k)
                role_dds.setdefault(role, stage_dds(p_dds))

            comp_idx = -1
            if base_sec is not None:
                comp_idx = int(base_sec.get("section", -1))
            m_comp = re.search(r"component[\s_\-]*(\d+)", label, re.IGNORECASE)
            if m_comp:
                comp_idx = int(m_comp.group(1))
            if comp_idx >= 0:
                pat = re.compile(rf"(?:components?|part)[\s_\-]*0*{comp_idx}(?!\d)", re.IGNORECASE)
                for p_dds in parsed["all_dds"]:
                    if pat.search(p_dds.stem):
                        role = _classify_dds_role(p_dds, p_dds.stem, kind)
                        role_dds.setdefault(role, stage_dds(p_dds))

            if "diffuse" not in role_dds:
                kind_kws = {
                    "bangs": ("bang",),
                    "hair": ("hair",),
                    "face": ("face",),
                    "eye": ("eye",),
                    "up": ("up", "top", "shirt", "coat"),
                    "down": ("down", "skirt", "pants", "leg", "shoe"),
                    "cloth": ("body", "cloth", "dress", "suit"),
                }.get(kind, ())
                for p_dds in parsed["all_dds"]:
                    low_stem = p_dds.stem.lower()
                    if any(kw in low_stem for kw in kind_kws):
                        role = _classify_dds_role(p_dds, p_dds.stem, kind)
                        role_dds.setdefault(role, stage_dds(p_dds))

            if "diffuse" not in role_dds and len(parsed["draws"]) == 1:
                for p_dds in parsed["all_dds"]:
                    role = _classify_dds_role(p_dds, p_dds.stem, kind)
                    role_dds.setdefault(role, stage_dds(p_dds))

            if base_sec and base_mesh_tex_dir.is_dir():
                for b_role, b_fname in base_sec.get("textures", {}).items():
                    if b_role not in role_dds and (base_mesh_tex_dir / b_fname).is_file():
                        role_dds[b_role] = stage_dds(base_mesh_tex_dir / b_fname)

            if "diffuse" in role_dds and "outline_diffuse" not in role_dds:
                role_dds["outline_diffuse"] = role_dds["diffuse"]
            if shared_skin_dds and "skin" not in role_dds:
                role_dds["skin"] = shared_skin_dds

            sections_meta.append({
                "section": len(sections_meta),
                "kind": kind,
                "material": label,
                "blend_mode": 1 if kind == "alpha" else 0,
                "first_index": index_offset,
                "index_count": icnt,
                "vertex_count": nv,
                "local_to_skeleton": local_to_skel,
                "textures": role_dds,
            })
            vertex_offset += nv
            index_offset += icnt

        if not sections_meta:
            raise ValueError("外部 WWMI Mod 的繪製區段索引超出緩衝區範圍，無法轉換")

        return fmodel_char.write_character_bundle(
            char_id=char_id,
            display_name=display_name,
            skeleton_dir=skeleton_dir,
            bones=bones,
            sections_meta=sections_meta,
            prim_clouds=prim_clouds,
            pos_parts=pos_parts,
            vec_parts=vec_parts,
            uv_parts=uv_parts,
            col_parts=col_parts,
            b8_parts=b8_parts,
            b16_parts=b16_parts,
            idx_parts=idx_parts,
            host_id=host_id,
            shared_skin_dds=shared_skin_dds,
            extra_bone_map={
                "source_kind": "wwmi_mod",
                "base_character": base_char_id,
                "source_wwmi_mod": str(mod_source),
            },
            extra_char_entry={
                "source_kind": "wwmi_mod",
                "base_character": base_char_id,
            },
            texture_count=len(copied_dds),
            progress=progress,
        )
    finally:
        if tmp_ctx is not None:
            tmp_ctx.cleanup()

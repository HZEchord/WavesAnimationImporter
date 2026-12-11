"""同框夥伴與 EAI 式未擁有角色動態生成系統。

做法（純 DX11 渲染層，不碰遊戲記憶體、不繞過反作弊）：
    1. 每個生成角色／同框夥伴的蒙皮矩陣一律在「自身原點座標」烘焙（不再把位移寫死進幾百 MB 的 .buf），
       相對主角的空間位置（right / forward / up / yaw）改透過 GPU IniParams (x2, y2, z2, w2) 即時套用！
    2. 支援三種顯示模式：
       - "spawn"（EAI 生成白名單）：預設在主角前方生成 1 位未擁有角色（面對面 180°），
         遊戲內按 Alt+Insert 一鍵生成／移除、按 Alt+Home / Alt+End 輪流切換白名單中的角色（或切到「全部同框」），
         按 Ctrl+Alt+方向鍵（前後左右 10cm）與 Ctrl+Alt+PgUp/PgDn（旋轉 15°）、Ctrl+Alt+Home/End（高度 2cm）即時移動免按 F10！
       - "companion"（固定同框夥伴）：只要 $spawn_enabled == 1 就固定站在指定偏移位置同框演出。
       - "alternate"（替換主角色）：站在主角色原點取代主角色外觀，按 Alt+→ / Alt+← 輪流切換。
    3. 站位與開關參數獨立同步至 SpawnConfig.ini，在啟動器調整站位後按「即時更新站位」只需 0.01 秒寫入設定檔，完全不必重新烘焙緩衝區！
"""
from __future__ import annotations

import re
import shutil
from pathlib import Path
from typing import Dict, List, Tuple

import numpy as np

import body_anim

MAX_PARTNERS = 6
NL = chr(10)
MESH_FILES = ("Index.buf", "Position.buf", "Vector.buf", "Texcoord.buf", "Color.buf")
SPAWN_CONFIG_MARKER = "; WWAI SPAWN CONFIG v1"

SAVE_MESH_INI = """[ResourceGroupIB]
[ResourceGroupVB0]
[ResourceGroupVB1]
[ResourceGroupVB2]
[ResourceGroupVB3]
[ResourceGroupVB4]
[ResourceGroupVB6]

[CommandList_GroupSaveMesh]
run = SnapshotInitialTextures
ResourceGroupIB = ref ib
ResourceGroupVB0 = ref vb0
ResourceGroupVB1 = ref vb1
ResourceGroupVB2 = ref vb2
ResourceGroupVB3 = ref vb3
ResourceGroupVB4 = ref vb4
ResourceGroupVB6 = ref vb6

[CommandList_GroupRestoreMesh]
ib = ref ResourceGroupIB
vb0 = ref ResourceGroupVB0
vb1 = ref ResourceGroupVB1
vb2 = ref ResourceGroupVB2
vb3 = ref ResourceGroupVB3
vb4 = ref ResourceGroupVB4
vb6 = ref ResourceGroupVB6
ResourceGroupIB = null
ResourceGroupVB0 = null
ResourceGroupVB1 = null
ResourceGroupVB2 = null
ResourceGroupVB3 = null
ResourceGroupVB4 = null
ResourceGroupVB6 = null
run = RestoreInitialTextures

"""

PARTNER_MESH_INI = """; ---- 生成／同框角色 {n}：{name} ----
[ResourceP{n}Index]
type = Buffer
format = DXGI_FORMAT_R32_UINT
stride = 12
filename = Meshes/P{n}_Index.buf

[ResourceP{n}Position]
type = Buffer
format = DXGI_FORMAT_R32G32B32_FLOAT
stride = 12
filename = Meshes/P{n}_Position.buf

[ResourceP{n}Vector]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_SNORM
stride = 8
filename = Meshes/P{n}_Vector.buf

[ResourceP{n}Texcoord]
type = Buffer
format = DXGI_FORMAT_R16G16_FLOAT
stride = 16
filename = Meshes/P{n}_Texcoord.buf

[ResourceP{n}Color]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_UNORM
stride = 4
filename = Meshes/P{n}_Color.buf

[ResourceP{n}Blend]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_UINT
stride = {blend_stride}
filename = Meshes/P{n}_Blend.buf

[CommandList_P{n}_SetMesh]
{morph_cmd}ib = ResourceP{n}Index
vb0 = ResourceP{n}Position
vb1 = ResourceP{n}Vector
vb2 = ResourceP{n}Texcoord
vb3 = ResourceP{n}Color
vb4 = ResourceP{n}Blend
vb6 = null

"""

SPAWN_LIVE_KEYS_INI = """; ---- EAI 式遊戲內即時生成／走位／旋轉快捷鍵（0 秒生效，免按 F10） ----
[KeyToggleSpawn]
Key = NO_CTRL ALT VK_INSERT
type = cycle
$spawn_enabled = 0, 1

[KeyNudgeForward]
Key = CTRL ALT VK_UP
run = CommandList_SpawnNudgeForward

[CommandList_SpawnNudgeForward]
$spawn_nudge_forward = $spawn_nudge_forward + 10.0

[KeyNudgeBack]
Key = CTRL ALT VK_DOWN
run = CommandList_SpawnNudgeBack

[CommandList_SpawnNudgeBack]
$spawn_nudge_forward = $spawn_nudge_forward - 10.0

[KeyNudgeLeft]
Key = CTRL ALT VK_LEFT
run = CommandList_SpawnNudgeLeft

[CommandList_SpawnNudgeLeft]
$spawn_nudge_right = $spawn_nudge_right - 10.0

[KeyNudgeRight]
Key = CTRL ALT VK_RIGHT
run = CommandList_SpawnNudgeRight

[CommandList_SpawnNudgeRight]
$spawn_nudge_right = $spawn_nudge_right + 10.0

[KeyRotateLeft]
Key = CTRL ALT VK_PRIOR
run = CommandList_SpawnRotateLeft

[CommandList_SpawnRotateLeft]
$spawn_nudge_yaw = $spawn_nudge_yaw + 15.0

[KeyRotateRight]
Key = CTRL ALT VK_NEXT
run = CommandList_SpawnRotateRight

[CommandList_SpawnRotateRight]
$spawn_nudge_yaw = $spawn_nudge_yaw - 15.0

[KeyNudgeUp]
Key = CTRL ALT VK_HOME
run = CommandList_SpawnNudgeUp

[CommandList_SpawnNudgeUp]
$spawn_nudge_up = $spawn_nudge_up + 2.0

[KeyNudgeDown]
Key = CTRL ALT VK_END
run = CommandList_SpawnNudgeDown

[CommandList_SpawnNudgeDown]
$spawn_nudge_up = $spawn_nudge_up - 2.0

[KeyResetSpawnNudge]
Key = NO_CTRL ALT VK_DELETE
run = CommandList_SpawnResetNudge

[CommandList_SpawnResetNudge]
$spawn_nudge_right = 0.0
$spawn_nudge_forward = 0.0
$spawn_nudge_up = 0.0
$spawn_nudge_yaw = 0.0
$anim_base = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
$anim_start = time
$anim_speed = 1.0

"""


def partner_mode(p: dict) -> str:
    if p.get("mode") in ("spawn", "companion", "alternate"):
        return p["mode"]
    return "alternate" if p.get("alternate") else "companion"


def placement_matrix(right_cm: float = 0.0, forward_cm: float = 0.0, up_cm: float = 0.0, yaw_deg: float = 0.0) -> np.ndarray:
    """夥伴相對宿主的位置。遊戲座標：+X 是角色的左邊、+Y 是前方、+Z 是上方；yaw 正值 = 往左轉。"""
    a = np.radians(yaw_deg)
    m = np.eye(4)
    m[:3, :3] = [[np.cos(a), -np.sin(a), 0.0], [np.sin(a), np.cos(a), 0.0], [0.0, 0.0, 1.0]]
    m[:3, 3] = [-right_cm, forward_cm, up_cm]
    return m


def apply_gpu_placement(entries_m: np.ndarray, right_cm: float = 0.0, forward_cm: float = 0.0,
                        up_cm: float = 0.0, yaw_deg: float = 0.0) -> np.ndarray:
    """以 CPU 重現 BodyPoseOverride.hlsl 的 ApplyPlacement (x2=-right, y2=forward, z2=up, w2=yaw)，供單元測試驗證。"""
    p = placement_matrix(right_cm, forward_cm, up_cm, yaw_deg)
    out = np.empty_like(entries_m, dtype=np.float64)
    out[:, :, :3] = np.einsum("ij,bkj->bik", p[:3, :3], entries_m[:, :, :3])
    out[:, :, 3] = entries_m[:, :, 3] @ p[:3, :3].T + p[:3, 3]
    return out


def _slot_clip_plan(primary_slots: List[int], partner_clips: Dict[int, dict]) -> Dict[int, int]:
    """主角色每個槽位，夥伴要播自己的哪個槽位：有同號的用同號，沒有就用夥伴編號最小的。"""
    fallback = min(partner_clips)
    return {slot: (slot if slot in partner_clips else fallback) for slot in primary_slots}


def build_spawn_config_ini(mod_name: str, partners: List[dict], spawn_enabled: bool = True, default_spawn_sel: int = -1,
                           hide_host: bool = False) -> str:
    """產生獨立的 1KB SpawnConfig.ini，修改站位或預設生成角色時只需重寫此檔並按 F10（0.01 秒免重烘）。"""
    spawns = [i for i, p in enumerate(partners, start=1) if partner_mode(p) == "spawn"]
    if default_spawn_sel < 0:
        default_spawn_sel = spawns[0] if spawns else 0
    lines = [
        SPAWN_CONFIG_MARKER,
        f"; 由 WuWaAnimationImporter 自動產生：修改站位／預設生成對象免重烘緩衝區",
        f"namespace = {mod_name}",
        "",
        "[Constants]",
        f"post $spawn_enabled = {1 if spawn_enabled else 0}",
        f"post $hide_host = {1 if hide_host else 0}",
        f"post $spawn_sel = {default_spawn_sel}",
        "post $spawn_nudge_right = 0.0",
        "post $spawn_nudge_forward = 0.0",
        "post $spawn_nudge_up = 0.0",
        "post $spawn_nudge_yaw = 0.0",
    ]
    for n, p in enumerate(partners, start=1):
        if partner_mode(p) == "alternate":
            r, f, u, y = 0.0, 0.0, 0.0, 0.0
        else:
            r = float(p.get("right", 0.0))
            f = float(p.get("forward", 120.0 if partner_mode(p) == "spawn" else 0.0))
            u = float(p.get("up", 0.0))
            y = float(p.get("yaw", 180.0 if partner_mode(p) == "spawn" else 0.0))
        lines += [
            f"post $p{n}_right = {r:g}",
            f"post $p{n}_forward = {f:g}",
            f"post $p{n}_up = {u:g}",
            f"post $p{n}_yaw = {y:g}",
        ]
    lines.append("")
    return "\n".join(lines)


def write_spawn_config(mod_dir: Path, mod_name: str, partners: List[dict], spawn_enabled: bool = True,
                       default_spawn_sel: int = -1, hide_host: bool = False) -> Path:
    cfg_path = Path(mod_dir) / "SpawnConfig.ini"
    payload = build_spawn_config_ini(mod_name, partners, spawn_enabled=spawn_enabled,
                                     default_spawn_sel=default_spawn_sel, hide_host=hide_host)
    body_anim.write_atomic(cfg_path, payload.encode("utf-8"))
    return cfg_path


def add_partners(mod_dir: Path, host: dict, primary_slots: List[int], partners: List[dict], spring: bool = True,
                 progress=None, compact: bool = False, mod_name: str = "", spawn_enabled: bool = True,
                 hide_host: bool = False) -> dict:
    """partners: [{"skeleton", "name", "clips": {槽位: clip}, "right", "forward", "up", "yaw", "mode"|"alternate"}]。"""
    import face_morph
    import fmodel_char

    if len(partners) > MAX_PARTNERS:
        raise ValueError(f"同框／生成角色最多 {MAX_PARTNERS} 位")
    mod_dir = Path(mod_dir)
    ini_path = mod_dir / "mod.ini"
    ini = ini_path.read_text(encoding="utf-8")
    if not mod_name:
        m_ns = re.search(r"^namespace\s*=\s*(\S+)", ini, flags=re.M)
        mod_name = m_ns.group(1) if m_ns else body_anim.MOD_NAME
    blend_stride = int(host["blend_stride"])
    primary_slots = sorted(primary_slots)
    first_slot = primary_slots[0]
    for sub in ("Meshes", "Textures", "Buffers"):
        (mod_dir / sub).mkdir(parents=True, exist_ok=True)

    decl: List[str] = [SAVE_MESH_INI]
    for hsec in host["sections"]:
        for ti, ht in enumerate(hsec.get("textures", [])):
            decl.append(f"[FilterG_H{hsec['section']}_T{ti}]\nmatch_format = {ht['format']}\nmatch_dhash = {ht['dhash']}\n\n")
    shared_skin = host.get("shared_textures", {}).get("skin_ramp")
    if shared_skin:
        decl.append(f"[FilterG_SharedSkin]\nmatch_format = {shared_skin['format']}\nmatch_dhash = {shared_skin['dhash']}\n\n")

    draws: Dict[int, List[str]] = {hsec["section"]: [] for hsec in host["sections"]}
    alternates: List[int] = []
    spawns: List[int] = []
    companions: List[int] = []
    actor_params: List[str] = []
    extra_globals: List[str] = [
        f"global $spawn_enabled = {1 if spawn_enabled else 0}",
        "global $spawn_sel = 0",
        "global $spawn_nudge_right = 0.0",
        "global $spawn_nudge_forward = 0.0",
        "global $spawn_nudge_up = 0.0",
        "global $spawn_nudge_yaw = 0.0",
    ]
    shared_tex_pool: Dict[Tuple[str, int], str] = {}
    max_partner_morph_verts = 0
    summary = {"partners": [], "bytes": 0}

    for n, partner in enumerate(partners, start=1):
        sk: body_anim.Skeleton = partner["skeleton"]
        if not sk.custom_mesh or sk.mesh_dir is None or not sk.mesh_dir.is_dir():
            raise ValueError(f"「{partner['name']}」不是由 FModel 匯入的角色，不能當同框夥伴")
        clips: Dict[int, dict] = partner["clips"]
        if not clips:
            raise ValueError(f"「{partner['name']}」沒有任何動畫放進槽位")
        mode = partner_mode(partner)
        alternate = (mode == "alternate")
        if progress:
            label_kind = "替換角色" if alternate else ("生成角色" if mode == "spawn" else "同框夥伴")
            progress(f"{label_kind} {n}：{partner['name']}")

        for name in MESH_FILES:
            shutil.copyfile(sk.mesh_dir / name, mod_dir / "Meshes" / f"P{n}_{name}")
        shutil.copyfile(sk.mesh_dir / ("Blend8.buf" if blend_stride == 8 else "Blend16.buf"), mod_dir / "Meshes" / f"P{n}_Blend.buf")
        p_morph_verts = face_morph.morph_vertex_count(sk.mesh_dir)
        if p_morph_verts > 0:
            max_partner_morph_verts = max(max_partner_morph_verts, p_morph_verts)
            shutil.copyfile(sk.mesh_dir / "MorphIndices.buf", mod_dir / "Meshes" / f"P{n}_MorphIndices.buf")
            shutil.copyfile(sk.mesh_dir / "MorphDeltas.buf", mod_dir / "Meshes" / f"P{n}_MorphDeltas.buf")
            extra_globals.append(f"global $p{n}_pos_inited = 0")

        def texture(dds_name: str, role: str) -> str:
            src = sk.mesh_dir / "Textures" / dds_name
            if not src.is_file():
                dds_name = f"_fallback_{role}.dds"
                src = sk.mesh_dir / "Textures" / dds_name
            pool_key = (dds_name, src.stat().st_size)
            if pool_key not in shared_tex_pool:
                res = f"ResourceGTex{len(shared_tex_pool)}"
                dst_name = dds_name if dds_name.startswith("_fallback_") else f"P{n}_{dds_name}"
                shutil.copyfile(src, mod_dir / "Textures" / dst_name)
                decl.append(f"[{res}]\nfilename = Textures/{dst_name}\n\n")
                shared_tex_pool[pool_key] = res
            return shared_tex_pool[pool_key]

        routed = fmodel_char.route_primitives_to_host(sk.sections, host)
        prims = [p for plist in routed.values() for p in plist]
        layouts = {p["section"]: body_anim.section_layout(sk, p) for p in prims}

        if alternate:
            alternates.append(n)
            r0, f0, u0, y0 = 0.0, 0.0, 0.0, 0.0
        elif mode == "spawn":
            spawns.append(n)
            r0 = float(partner.get("right", 0.0))
            f0 = float(partner.get("forward", 120.0))
            u0 = float(partner.get("up", 0.0))
            y0 = float(partner.get("yaw", 180.0))
        else:
            companions.append(n)
            r0 = float(partner.get("right", 0.0))
            f0 = float(partner.get("forward", 0.0))
            u0 = float(partner.get("up", 0.0))
            y0 = float(partner.get("yaw", 0.0))

        extra_globals += [
            f"global $p{n}_right = {r0:g}",
            f"global $p{n}_forward = {f0:g}",
            f"global $p{n}_up = {u0:g}",
            f"global $p{n}_yaw = {y0:g}",
        ]

        plan = _slot_clip_plan(primary_slots, clips)
        baked_clip_meta: Dict[int, dict] = {}
        for source in sorted(set(plan.values())):
            clip = clips[source]
            if progress:
                progress(f"　槽位 {source}：{clip['name']}")
            # 一律在角色自身原點烘焙，位移與旋轉由 GPU IniParams 即時套用（調站位永不需重烘！）
            skin, bake_clip = body_anim.compact_skin_and_clip(sk.skin_matrices(clip, spring=spring), clip, compact=compact)
            baked_clip_meta[source] = bake_clip
            for p in prims:
                pid = p["section"]
                payload = body_anim.pack_section(skin, layouts[pid])
                body_anim.write_atomic(mod_dir / "Buffers" / f"Pose_P{n}_Section{pid}_C{source}.buf", payload)
                summary["bytes"] += len(payload)
                decl.append(f"[ResourcePose_P{n}_Section{pid}_C{source}]\ntype = StructuredBuffer\nstride = 80\n"
                            f"filename = Buffers/Pose_P{n}_Section{pid}_C{source}.buf\n\n")
            if p_morph_verts > 0:
                m_weights = face_morph.build_morph_weights(
                    bake_clip,
                    bake_clip["frame_count"],
                    bake_clip["fps"],
                    auto_blink=True,
                    gaze_yaw_deg=bake_clip.get("_gaze_yaw"),
                    gentle_smile=float(bake_clip.get("_gentle_smile", 0.0)),
                )
                m_payload = m_weights.tobytes()
                body_anim.write_atomic(mod_dir / "Buffers" / f"Morph_P{n}_C{source}.buf", m_payload)
                summary["bytes"] += len(m_payload)
                decl.append(f"[ResourceMorph_P{n}_C{source}]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\n"
                            f"filename = Buffers/Morph_P{n}_C{source}.buf\n\n")

        # 這個夥伴各槽位的幀數、fps、循環 + GPU 動態空間偏移 (x2, y2, z2, w2)
        default = baked_clip_meta[plan[first_slot]]
        morph_cmd = ""
        if p_morph_verts > 0:
            pos_floats = int((sk.mesh_dir / "Position.buf").stat().st_size // 4)
            decl.append(
                f"[ResourceP{n}BasePosFloat]\ntype = Buffer\nformat = DXGI_FORMAT_R32_FLOAT\nfilename = Meshes/P{n}_Position.buf\n\n"
                f"[ResourceP{n}MorphIndices]\ntype = Buffer\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/P{n}_MorphIndices.buf\n\n"
                f"[ResourceP{n}MorphDeltas]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Meshes/P{n}_MorphDeltas.buf\n\n"
                f"[ResourceP{n}PosRW]\ntype = RWBuffer\nformat = R32_FLOAT\narray = {pos_floats}\n\n"
            )
            m_lines = [
                f"if $p{n}_pos_inited == 0",
                f"    ResourceP{n}PosRW = copy ResourceP{n}Position",
                f"    $p{n}_pos_inited = 1",
                "endif",
                "local $bak_mz = z",
                "local $bak_my1 = y1",
                "local $bak_mz1 = z1",
                "local $bak_mw1 = w1",
                f"z = {p_morph_verts}",
                f"ResourceActiveMorph = ref ResourceMorph_P{n}_C{plan[first_slot]}",
                f"y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {default['fps']:g}",
                f"z1 = {default['frame_count']}",
                f"w1 = {1 if default['loop'] else 0}",
            ]
            for slot in primary_slots[1:]:
                mc = baked_clip_meta[plan[slot]]
                m_lines += [
                    f"if $anim_slot == {slot}",
                    f"    ResourceActiveMorph = ref ResourceMorph_P{n}_C{plan[slot]}",
                    f"    y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {mc['fps']:g}",
                    f"    z1 = {mc['frame_count']}",
                    f"    w1 = {1 if mc['loop'] else 0}",
                    "endif",
                ]
            m_lines += [
                f"cs-u0 = ref ResourceP{n}PosRW",
                f"cs-t101 = ref ResourceP{n}BasePosFloat",
                f"cs-t102 = ref ResourceP{n}MorphIndices",
                f"cs-t103 = ref ResourceP{n}MorphDeltas",
                "cs-t104 = ref ResourceActiveMorph",
                "run = CustomShaderFaceMorph",
                "cs-u0 = null",
                "cs-t101 = null",
                "cs-t102 = null",
                "cs-t103 = null",
                "cs-t104 = null",
                "z = $bak_mz",
                "y1 = $bak_my1",
                "z1 = $bak_mz1",
                "w1 = $bak_mw1",
                f"ResourceP{n}Position = copy ResourceP{n}PosRW",
            ]
            morph_cmd = "\n".join(m_lines) + "\n"
        decl.append(PARTNER_MESH_INI.format(n=n, name=partner["name"], blend_stride=blend_stride, morph_cmd=morph_cmd))
        lines = [
            f"    if $pose_actor == {n}",
            f"        y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {default['fps']:g}",
            f"        z1 = {default['frame_count']}",
            f"        w1 = {1 if default['loop'] else 0}",
        ]
        if alternate:
            lines += ["        x2 = 0", "        y2 = 0", "        z2 = 0", "        w2 = 0"]
        else:
            lines += [
                f"        x2 = 0 - ($p{n}_right + $spawn_nudge_right)",
                f"        y2 = $p{n}_forward + $spawn_nudge_forward",
                f"        z2 = $p{n}_up + $spawn_nudge_up",
                f"        w2 = $p{n}_yaw + $spawn_nudge_yaw",
            ]
        for slot in primary_slots[1:]:
            c = baked_clip_meta[plan[slot]]
            lines += [
                f"        if $anim_slot == {slot}",
                f"            y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {c['fps']:g}",
                f"            z1 = {c['frame_count']}",
                f"            w1 = {1 if c['loop'] else 0}",
                "        endif",
            ]
        lines.append("    endif")
        actor_params.append("\n".join(lines))

        for hsec in host["sections"]:
            hs = hsec["section"]
            if not routed.get(hs):
                continue
            block = [f"    ; 夥伴 {n}：{partner['name']}", f"    run = CommandList_P{n}_SetMesh"]
            for p in routed[hs]:
                pid = p["section"]
                ptex = p.get("textures", {})
                if shared_skin:
                    block.append(f"    ps-t[FilterG_SharedSkin] = ref {texture(sk.shared_skin_dds or '_fallback_skin.dds', 'skin')}")
                for ti, ht in enumerate(hsec.get("textures", [])):
                    role = ht["role"]
                    block.append(f"    ps-t[FilterG_H{hs}_T{ti}] = ref {texture(ptex.get(role, f'_fallback_{role}.dds'), role)}")
                block.append(f"    $override_count = {len(layouts[pid])}")
                block.append(f"    ResourceActivePose = ref ResourcePose_P{n}_Section{pid}_C{plan[first_slot]}")
                for slot in primary_slots[1:]:
                    block += [f"    if $anim_slot == {slot}",
                              f"        ResourceActivePose = ref ResourcePose_P{n}_Section{pid}_C{plan[slot]}", "    endif"]
                block += [f"    $pose_actor = {n}", "    run = CommandList_ApplyBodyPose",
                          f"    drawindexed = {p['index_count']}, {p['first_index']}, 0",
                          "    run = CommandList_RestoreBodyCBs", "    $pose_actor = 0"]
            if alternate:
                block = [f"    if $char_sel == {n}"] + block + ["    endif"]
            elif mode == "spawn":
                block = ["    if $spawn_enabled == 1", f"    if $spawn_sel == 0 || $spawn_sel == {n}"] + block + ["    endif", "    endif"]
            else:
                block = ["    if $spawn_enabled == 1"] + block + ["    endif"]
            draws[hs] += block
        summary["partners"].append({"name": partner["name"], "primitives": len(prims), "alternate": alternate, "mode": mode,
                                    "slots": {slot: clips[source]["name"] for slot, source in plan.items()}})

    def fill(match):
        kind, hs = match.group(1), int(match.group(2))
        block = draws.get(hs, [])
        if not block:
            return match.group(0)
        if kind == "FULL":
            block = ["    run = CommandList_GroupSaveMesh"] + block + ["    run = CommandList_GroupRestoreMesh"]
        return "\n".join(block)

    ini, used = re.subn(r"^; @PARTNERS_(FULL|INNER) (\d+)$", fill, ini, flags=re.M)
    if not used:
        raise RuntimeError("mod.ini 裡找不到同框夥伴的標記，請先重新烘焙主角色")
    ini = ini.replace("; @ACTOR_PARAMS", NL.join(actor_params))

    default_spawn_sel = spawns[0] if spawns else 0
    extra_globals[1] = f"global $spawn_sel = {default_spawn_sel}"

    if spawns or companions:
        decl.append(SPAWN_LIVE_KEYS_INI)
    if len(spawns) >= 1:
        # 預設輪流切換：第1位 → 第2位 → … → 0 (白名單全部同框)
        cycle_vals = spawns + ([0] if len(spawns) > 1 else [])
        if len(cycle_vals) > 1:
            choices = ", ".join(str(v) for v in cycle_vals)
            decl.append("; Alt+Home / Alt+End 輪流切換生成的未擁有角色（最後一檔為全部同框）" + NL
                        + "[KeyCycleSpawnedCharacter]" + NL
                        + "Key = NO_CTRL ALT VK_HOME" + NL
                        + "Back = NO_CTRL ALT VK_END" + NL
                        + "type = cycle" + NL
                        + f"$spawn_sel = {choices}" + NL + NL)

    if "; @PRIMARY_BEGIN" not in ini:
        for hi, shash in enumerate(host.get("skip_vb0_hashes", [])):
            decl.append(
                f"[TextureOverride_HideHostExtra{hi}]\n"
                f"hash = {shash}\n"
                f"if $hide_host == 1\n"
                f"    handling = skip\n"
                f"endif\n\n"
            )

    if alternates:
        if "; @PRIMARY_BEGIN" not in ini:
            raise ValueError("替換角色只能用在由 FModel 匯入的主角色上；要看宿主本人請在遊戲內按 F7")
        ini = ini.replace("; @PRIMARY_BEGIN", "    if $char_sel == 0").replace("; @PRIMARY_END", "    endif")
        extra_globals.append("global $char_sel = 0")
        choices = ", ".join(str(v) for v in [0] + alternates)
        decl.append("; Alt+→ / Alt+← 輪流顯示主角色與替換角色" + NL + "[KeyCycleCharacter]" + NL + "Key = NO_CTRL ALT VK_RIGHT" + NL
                    + "Back = NO_CTRL ALT VK_LEFT" + NL + "type = cycle" + NL + f"$char_sel = {choices}" + NL + NL)
    elif len(spawns) > 1:
        # 主角沒有設定 alternate 時，Alt+→ / Alt+← 也一併支援切換生成的未擁有角色，操作更直覺！
        choices = ", ".join(str(v) for v in spawns + [0])
        decl.append("; Alt+→ / Alt+← 亦可輪流切換生成的未擁有角色" + NL + "[KeyCycleSpawnedArrow]" + NL + "Key = NO_CTRL ALT VK_RIGHT" + NL
                    + "Back = NO_CTRL ALT VK_LEFT" + NL + "type = cycle" + NL + f"$spawn_sel = {choices}" + NL + NL)

    if max_partner_morph_verts > 0:
        if body_anim.FACE_SHADER_FILE.is_file():
            (mod_dir / "Shaders").mkdir(parents=True, exist_ok=True)
            shutil.copyfile(body_anim.FACE_SHADER_FILE, mod_dir / "Shaders" / body_anim.FACE_SHADER_FILE.name)
        req_groups = max(64, (max_partner_morph_verts + 63) // 64)
        if "[ResourceActiveMorph]" not in ini:
            decl.append("[ResourceActiveMorph]\n\n")
        if "[CustomShaderFaceMorph]" in ini:
            def _bump_dispatch(m):
                cur_g = int(m.group(2))
                return f"{m.group(1)}dispatch = {max(cur_g, req_groups)}, 1, 1"
            ini = re.sub(r"(\[CustomShaderFaceMorph\][\s\S]{0,200}?)dispatch = (\d+), 1, 1", _bump_dispatch, ini)
        else:
            decl.append(
                "[CustomShaderFaceMorph]\n"
                "cs = Shaders/FaceMorphOverride.hlsl\n"
                "vs = null\nps = null\nhs = null\nds = null\ngs = null\n"
                f"dispatch = {req_groups}, 1, 1\n\n"
            )

    ini = ini.replace("global $pose_actor = 0", "global $pose_actor = 0" + NL + NL.join(extra_globals))
    if hide_host:
        ini = ini.replace("global $hide_host = 0", "global $hide_host = 1")
    body_anim.write_atomic(ini_path, (ini + "\n" + "".join(decl)).encode("utf-8"))
    write_spawn_config(mod_dir, mod_name, partners, spawn_enabled=spawn_enabled,
                       default_spawn_sel=default_spawn_sel, hide_host=hide_host)
    return summary

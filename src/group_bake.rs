use crate::bake::{
    compact_skin_and_clip, copy_blend, copy_texcoords, copy_vertex_colors, factor_shader_block, fmt_fps, glass_shader_block, morph_weights_bytes, pack_section, push_glass_or_opaque_draw, route_primitives_to_host,
    section_layout, section_pass, write_atomic, HostProfile, LayoutEntry, PoseEntry, SectionPass, MOD_NAME,
};
use crate::embedded;
use crate::face_morph;
use crate::interaction::{build_liquid_buffers, write_liquid_gloss_dds};
use crate::math::{Mat4, MAT4_IDENTITY};
use crate::skeleton::{Clip, Skeleton};
use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_PARTNERS: usize = 6;
pub const MESH_FILES: [&str; 3] = [
    "Index.buf",
    "Position.buf",
    "Vector.buf",
];
pub const SPAWN_CONFIG_MARKER: &str = "; WWAI SPAWN CONFIG v1";

const SAVE_MESH_INI: &str = "[ResourceGroupIB]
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

";

const SPAWN_LIVE_KEYS_INI: &str = "; ---- EAI 式遊戲內即時生成／走位／旋轉快捷鍵（0 秒生效，免按 F10） ----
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

";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartnerMode {
    Spawn,
    Companion,
    Alternate,
}

impl PartnerMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            PartnerMode::Spawn => "spawn",
            PartnerMode::Companion => "companion",
            PartnerMode::Alternate => "alternate",
        }
    }

    pub fn from_opts(mode: Option<&str>, alternate: bool) -> Self {
        match mode {
            Some("spawn") => PartnerMode::Spawn,
            Some("companion") => PartnerMode::Companion,
            Some("alternate") => PartnerMode::Alternate,
            _ => {
                if alternate {
                    PartnerMode::Alternate
                } else {
                    PartnerMode::Companion
                }
            }
        }
    }
}

pub struct PartnerSpec {
    pub skeleton: Skeleton,
    pub id: String,
    pub name: String,
    pub clips: BTreeMap<usize, Clip>,
    pub right: f64,
    pub forward: f64,
    pub up: f64,
    pub yaw: f64,
    pub mode: PartnerMode,
    pub bone_offsets: Option<BTreeMap<String, [f64; 3]>>,
}

/// What can change on a finished stage without baking it again.
#[derive(Debug, Clone, PartialEq)]
pub struct StagePlace {
    pub mode: PartnerMode,
    pub right: f64,
    pub forward: f64,
    pub up: f64,
    pub yaw: f64,
    /// `None` on stages from versions that cannot hide a single character.
    pub shown: Option<bool>,
}

impl PartnerSpec {
    pub fn placement(&self) -> StagePlace {
        StagePlace {
            mode: self.mode,
            right: self.right,
            forward: self.forward,
            up: self.up,
            yaw: self.yaw,
            shown: Some(true),
        }
    }
}

const PARTNER_PREFIX: &str = "; WAI PARTNER ";

/// Mode and character of everyone baked into a stage, in the order of `$p1`, `$p2` and so on.
/// Empty for stages of versions that did not note it down.
pub fn stage_partners(mod_ini: &str) -> Vec<(PartnerMode, String)> {
    mod_ini
        .lines()
        .filter_map(|l| {
            let (_, rest) = l.trim().strip_prefix(PARTNER_PREFIX)?.split_once(" = ")?;
            let (mode, id) = rest.split_once(' ')?;
            Some((PartnerMode::from_opts(Some(mode), false), id.to_string()))
        })
        .collect()
}

pub fn placement_matrix(right_cm: f64, forward_cm: f64, up_cm: f64, yaw_deg: f64) -> Mat4 {
    let a = yaw_deg.to_radians();
    let (sa, ca) = a.sin_cos();
    let mut m = MAT4_IDENTITY;
    m[0][0] = ca;
    m[0][1] = -sa;
    m[1][0] = sa;
    m[1][1] = ca;
    m[0][3] = -right_cm;
    m[1][3] = forward_cm;
    m[2][3] = up_cm;
    m
}

fn slot_clip_plan(primary_slots: &[usize], partner_clips: &BTreeMap<usize, Clip>) -> BTreeMap<usize, usize> {
    let fallback = *partner_clips.keys().next().unwrap();
    primary_slots
        .iter()
        .map(|&s| (s, if partner_clips.contains_key(&s) { s } else { fallback }))
        .collect()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LiveStageOptions {
    pub no_numpad: bool,
    pub expr_preset: usize,
    pub expr_blend: f64,
    pub expr_smile: f64,
    pub expr_eye: f64,
    pub expr_mouth: f64,
    pub expr_brow: f64,
    pub expr_gaze: f64,
    pub host_vis: u8,
    pub climax_auto_link: bool,
    pub climax_expr_set: usize,
    pub climax_rate: f64,
    pub climax_threshold: f64,
    pub liquid_enabled: bool,
    pub liquid_mode: u8,
    pub liquid_anchor: [f32; 3],
    pub enable_liquid_mesh: bool,
}

pub fn build_spawn_config_ini_ext(
    mod_name: &str,
    partners: &[StagePlace],
    spawn_enabled: bool,
    default_spawn_sel: i32,
    hide_host: bool,
    live: &LiveStageOptions,
) -> String {
    let sel = default_spawn_sel.max(0); // 0 = everyone

    let eff_host_vis = if hide_host { 3 } else { live.host_vis.min(3) };
    let eff_climax_set = live.climax_expr_set.clamp(1, 3);
    let eff_rate = if live.climax_rate > 0.001 { live.climax_rate } else { 0.08 };
    let eff_thresh = live.climax_threshold.clamp(0.5, 2.0);
    let mut lines = vec![
        SPAWN_CONFIG_MARKER.to_string(),
        "; 由 WuWaAnimationImporter 自動產生：修改站位／預設生成／表情／無小鍵盤／高潮連動免重烘緩衝區".to_string(),
        format!("namespace = {mod_name}"),
        String::new(),
        "[Constants]".to_string(),
        format!("post $spawn_enabled = {}", u8::from(spawn_enabled)),
        format!("post $hide_host = {}", u8::from(eff_host_vis == 3)),
        format!("post $host_vis = {eff_host_vis}"),
        format!("post $spawn_sel = {sel}"),
        format!("post $no_numpad = {}", u8::from(live.no_numpad)),
        format!("post $expr_preset = {}", live.expr_preset.min(5)),
        format!("post $expr_blend = {}", fmt_fps(live.expr_blend)),
        format!("post $expr_smile = {}", fmt_fps(live.expr_smile)),
        format!("post $expr_eye = {}", fmt_fps(live.expr_eye)),
        format!("post $expr_mouth = {}", fmt_fps(live.expr_mouth)),
        format!("post $expr_brow = {}", fmt_fps(live.expr_brow)),
        format!("post $expr_gaze = {}", fmt_fps(live.expr_gaze)),
        format!("post $climax_auto_link = {}", u8::from(live.climax_auto_link)),
        format!("post $climax_set = {eff_climax_set}"),
        format!("post $climax_rate = {}", fmt_fps(eff_rate)),
        format!("post $climax_thresh = {}", fmt_fps(eff_thresh)),
        format!("post $liquid_enabled = {}", u8::from(live.liquid_enabled)),
        format!("post $liquid_mode = {}", live.liquid_mode.min(2)),
        "post $spawn_nudge_right = 0.0".to_string(),
        "post $spawn_nudge_forward = 0.0".to_string(),
        "post $spawn_nudge_up = 0.0".to_string(),
        "post $spawn_nudge_yaw = 0.0".to_string(),
    ];

    for (idx, p) in partners.iter().enumerate() {
        let n = idx + 1;
        let (r, f, u, y) = if p.mode == PartnerMode::Alternate {
            (0.0, 0.0, 0.0, 0.0)
        } else {
            (p.right, p.forward, p.up, p.yaw)
        };
        lines.push(format!("post $p{n}_right = {}", fmt_fps(r)));
        lines.push(format!("post $p{n}_forward = {}", fmt_fps(f)));
        lines.push(format!("post $p{n}_up = {}", fmt_fps(u)));
        lines.push(format!("post $p{n}_yaw = {}", fmt_fps(y)));
        if let Some(shown) = p.shown {
            lines.push(format!("post $p{n}_on = {}", u8::from(shown)));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn write_spawn_config(
    mod_dir: &Path,
    mod_name: &str,
    partners: &[PartnerSpec],
    spawn_enabled: bool,
    default_spawn_sel: i32,
    hide_host: bool,
) -> Result<PathBuf> {
    write_spawn_config_ext(
        mod_dir,
        mod_name,
        &partners.iter().map(PartnerSpec::placement).collect::<Vec<_>>(),
        spawn_enabled,
        default_spawn_sel,
        hide_host,
        &LiveStageOptions::default(),
    )
}

pub fn write_spawn_config_ext(
    mod_dir: &Path,
    mod_name: &str,
    partners: &[StagePlace],
    spawn_enabled: bool,
    default_spawn_sel: i32,
    hide_host: bool,
    live: &LiveStageOptions,
) -> Result<PathBuf> {
    let cfg_path = mod_dir.join("SpawnConfig.ini");
    let payload = build_spawn_config_ini_ext(
        mod_name,
        partners,
        spawn_enabled,
        default_spawn_sel,
        hide_host,
        live,
    );
    write_atomic(&cfg_path, payload.as_bytes())?;
    Ok(cfg_path)
}

pub struct GroupPartnerSummary {
    pub name: String,
    pub primitives: usize,
    pub alternate: bool,
    pub mode: &'static str,
}

pub struct GroupBakeSummary {
    pub partners: Vec<GroupPartnerSummary>,
    pub bytes: usize,
}

pub(crate) fn add_partners(
    mod_dir: &Path,
    host: &HostProfile,
    primary_slots: &[usize],
    partners: &[PartnerSpec],
    spring: bool,
    compact: bool,
    mod_name: &str,
    spawn_enabled: bool,
    hide_host: bool,
) -> Result<GroupBakeSummary> {
    add_partners_ext(
        mod_dir,
        host,
        primary_slots,
        partners,
        spring,
        compact,
        mod_name,
        spawn_enabled,
        hide_host,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_partners_ext(
    mod_dir: &Path,
    host: &HostProfile,
    primary_slots: &[usize],
    partners: &[PartnerSpec],
    spring: bool,
    compact: bool,
    mod_name: &str,
    spawn_enabled: bool,
    hide_host: bool,
    live: Option<&LiveStageOptions>,
    attached_partner: Option<usize>,
) -> Result<GroupBakeSummary> {
    if partners.len() > MAX_PARTNERS {
        bail!("同框／生成角色最多 {MAX_PARTNERS} 位");
    }

    let ini_path = mod_dir.join("mod.ini");
    let mut ini = fs::read_to_string(&ini_path)
        .with_context(|| format!("failed to read {}", ini_path.display()))?;
    let eff_mod_name = if mod_name.is_empty() {
        let re_ns = Regex::new(r"(?m)^namespace\s*=\s*(\S+)").unwrap();
        re_ns
            .captures(&ini)
            .map(|c| c[1].to_string())
            .unwrap_or_else(|| MOD_NAME.to_string())
    } else {
        mod_name.to_string()
    };

    let blend_stride = host.blend_stride;
    let mut sorted_primary = primary_slots.to_vec();
    sorted_primary.sort_unstable();
    sorted_primary.dedup();
    if sorted_primary.is_empty() {
        bail!("primary_slots 不可為空");
    }
    let first_slot = sorted_primary[0];

    for sub in ["Meshes", "Textures", "Buffers", "Shaders"] {
        fs::create_dir_all(mod_dir.join(sub))?;
    }
    write_atomic(
        &mod_dir.join("Shaders").join("WaiGlass.hlsl"),
        embedded::wai_glass_hlsl()?.as_bytes(),
    )?;

    // Validate partners up front
    let mut plans: Vec<BTreeMap<usize, usize>> = Vec::with_capacity(partners.len());
    let mut bake_jobs: Vec<(usize, usize)> = Vec::new();
    for (idx, partner) in partners.iter().enumerate() {
        let sk = &partner.skeleton;
        if !sk.custom_mesh || sk.mesh_dir.as_ref().map(|d| !d.is_dir()).unwrap_or(true) {
            bail!(
                "「{}」不是由 FModel 匯入的角色，不能當同框夥伴",
                partner.name
            );
        }
        if partner.clips.is_empty() {
            bail!("「{}」沒有任何動畫放進槽位", partner.name);
        }
        let plan = slot_clip_plan(&sorted_primary, &partner.clips);
        let unique_sources: BTreeSet<usize> = plan.values().copied().collect();
        for source in unique_sources {
            bake_jobs.push((idx, source));
        }
        plans.push(plan);
    }

    // Parallel skinning & compaction across all (partner, slot) jobs
    let baked_results: Vec<(usize, usize, Vec<Vec<Mat4>>, Clip)> = bake_jobs
        .into_par_iter()
        .map(|(p_idx, source)| {
            let p = &partners[p_idx];
            let clip = &p.clips[&source];
            let skin = p
                .skeleton
                .skin_matrices_with_offsets(clip, spring, p.bone_offsets.as_ref());
            let (skin_c, clip_c) = compact_skin_and_clip(skin, clip, compact);
            (p_idx, source, skin_c, clip_c)
        })
        .collect();

    let mut baked_map: HashMap<(usize, usize), (Vec<Vec<Mat4>>, Clip)> = HashMap::new();
    for (p_idx, source, s, c) in baked_results {
        baked_map.insert((p_idx, source), (s, c));
    }

    let mut decl: Vec<String> = vec![SAVE_MESH_INI.to_string()];
    for hsec in &host.sections {
        for (ti, ht) in hsec.textures.iter().enumerate() {
            decl.push(format!(
                "[FilterG_H{}_T{ti}]\nmatch_format = {}\nmatch_dhash = {}\n\n",
                hsec.section, ht.format, ht.dhash
            ));
        }
    }
    let shared_skin = host.shared_textures.get("skin_ramp");
    if let Some(ss) = shared_skin {
        decl.push(format!(
            "[FilterG_SharedSkin]\nmatch_format = {}\nmatch_dhash = {}\n\n",
            ss.format, ss.dhash
        ));
    }

    let mut draws: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for hsec in &host.sections {
        draws.insert(hsec.section, Vec::new());
    }
    let mut alternates: Vec<usize> = Vec::new();
    let mut spawns: Vec<usize> = Vec::new();
    let mut companions: Vec<usize> = Vec::new();
    let mut actor_params: Vec<String> = Vec::new();
    let mut extra_globals: Vec<String> = vec![
        format!("global $spawn_enabled = {}", u8::from(spawn_enabled)),
        "global $spawn_sel = 0".to_string(),
        "global $spawn_nudge_right = 0.0".to_string(),
        "global $spawn_nudge_forward = 0.0".to_string(),
        "global $spawn_nudge_up = 0.0".to_string(),
        "global $spawn_nudge_yaw = 0.0".to_string(),
    ];
    let live_opts = live.copied().unwrap_or_default();
    let mut liquid_drawn = false;
    let mut liquid_decl = String::new();
    let mut shared_tex_pool: HashMap<(String, u64), String> = HashMap::new();
    let mut max_partner_morph_verts = 0usize;
    let mut total_bytes = 0usize;
    let mut summaries = Vec::with_capacity(partners.len());

    for (idx, partner) in partners.iter().enumerate() {
        let n = idx + 1;
        let sk = &partner.skeleton;
        let mesh_dir = sk.mesh_dir.as_ref().unwrap();
        let alternate = partner.mode == PartnerMode::Alternate;

        for name in MESH_FILES {
            fs::copy(
                mesh_dir.join(name),
                mod_dir.join("Meshes").join(format!("P{n}_{name}")),
            )?;
        }
        copy_vertex_colors(sk, mesh_dir, &mod_dir.join("Meshes").join(format!("P{n}_Color.buf")))?;
        copy_texcoords(mesh_dir, &mod_dir.join("Meshes").join(format!("P{n}_Texcoord.buf")))?;
        let blend_src = if blend_stride == 8 {
            "Blend8.buf"
        } else {
            "Blend16.buf"
        };
        copy_blend(sk, mesh_dir, blend_src, &mod_dir.join("Meshes").join(format!("P{n}_Blend.buf")))?;

        let p_morph_verts = face_morph::write_augmented_morph_buffers(
            sk,
            mesh_dir,
            &mod_dir
                .join("Meshes")
                .join(format!("P{n}_MorphIndices.buf")),
            &mod_dir
                .join("Meshes")
                .join(format!("P{n}_MorphDeltas.buf")),
        )?;
        if p_morph_verts > 0 {
            max_partner_morph_verts = max_partner_morph_verts.max(p_morph_verts);
            extra_globals.push(format!("global $p{n}_pos_inited = 0"));
        }

        let mut texture_res = |dds_name_in: &str, role: &str, decl_vec: &mut Vec<String>| -> Result<String> {
            let mut dds_name = dds_name_in.to_string();
            let mut src = mesh_dir.join("Textures").join(&dds_name);
            if !src.is_file() {
                dds_name = format!("_fallback_{role}.dds");
                src = mesh_dir.join("Textures").join(&dds_name);
            }
            let size = fs::metadata(&src)
                .with_context(|| format!("missing texture {}", src.display()))?
                .len();
            let key = (dds_name.clone(), size);
            if let Some(existing) = shared_tex_pool.get(&key) {
                return Ok(existing.clone());
            }
            let res = format!("ResourceGTex{}", shared_tex_pool.len());
            let dst_name = if dds_name.starts_with("_fallback_") {
                dds_name
            } else {
                format!("P{n}_{dds_name}")
            };
            fs::copy(&src, mod_dir.join("Textures").join(&dst_name))?;
            decl_vec.push(format!("[{res}]\nfilename = Textures/{dst_name}\n\n"));
            shared_tex_pool.insert(key, res.clone());
            Ok(res)
        };

        let routed = route_primitives_to_host(&sk.sections, host, Some(mesh_dir));
        let prims: Vec<_> = routed.values().flat_map(|v| v.iter().copied()).collect();
        let mut layouts: HashMap<usize, Vec<LayoutEntry>> = HashMap::new();
        for &p in &prims {
            layouts.insert(p.section, section_layout(sk, p)?);
            match section_pass(p, Some(mesh_dir)) {
                SectionPass::Glass => {
                    let mut dds_name = p
                        .textures
                        .get("diffuse")
                        .cloned()
                        .unwrap_or_else(|| "_fallback_diffuse.dds".to_string());
                    if !mesh_dir.join("Textures").join(&dds_name).is_file() {
                        dds_name = "_fallback_diffuse.dds".to_string();
                    }
                    let diffuse_res = texture_res(&dds_name, "diffuse", &mut decl)?;
                    decl.push(glass_shader_block(
                        &format!("CustomShader_WaiGlass_P{n}_Sec{pid}", pid = p.section),
                        &diffuse_res,
                        p.index_count,
                        p.first_index,
                    ));
                }
                SectionPass::Factor(op) => {
                    decl.push(factor_shader_block(
                        &format!("CustomShader_WaiAlpha_P{n}_Sec{pid}", pid = p.section),
                        op,
                        p.index_count,
                        p.first_index,
                    ));
                }
                SectionPass::Opaque => {}
            }
        }

        let (r0, f0, u0, y0) = if alternate {
            alternates.push(n);
            (0.0, 0.0, 0.0, 0.0)
        } else {
            if partner.mode == PartnerMode::Spawn {
                spawns.push(n);
            } else {
                companions.push(n);
            }
            (partner.right, partner.forward, partner.up, partner.yaw)
        };
        extra_globals.push(format!("global $p{n}_right = {}", fmt_fps(r0)));
        extra_globals.push(format!("global $p{n}_forward = {}", fmt_fps(f0)));
        extra_globals.push(format!("global $p{n}_up = {}", fmt_fps(u0)));
        extra_globals.push(format!("global $p{n}_yaw = {}", fmt_fps(y0)));
        extra_globals.push(format!("global $p{n}_on = 1"));
        extra_globals.push(format!("{PARTNER_PREFIX}{n} = {} {}", partner.mode.as_str(), partner.id));

        let plan = &plans[idx];
        let unique_sources: BTreeSet<usize> = plan.values().copied().collect();
        let mut baked_meta: HashMap<usize, Clip> = HashMap::new();
        for source in unique_sources {
            let (skin, bake_clip) = &baked_map[&(idx, source)];
            for &p in &prims {
                let pid = p.section;
                let payload = pack_section(skin, &layouts[&pid]);
                total_bytes += payload.len();
                write_atomic(
                    &mod_dir
                        .join("Buffers")
                        .join(format!("Pose_P{n}_Section{pid}_C{source}.buf")),
                    &payload,
                )?;
                decl.push(format!(
                    "[ResourcePose_P{n}_Section{pid}_C{source}]\ntype = StructuredBuffer\nstride = 80\nfilename = Buffers/Pose_P{n}_Section{pid}_C{source}.buf\n\n"
                ));
            }
            if p_morph_verts > 0 {
                let m_payload = morph_weights_bytes(bake_clip);
                total_bytes += m_payload.len();
                write_atomic(
                    &mod_dir
                        .join("Buffers")
                        .join(format!("Morph_P{n}_C{source}.buf")),
                    &m_payload,
                )?;
                decl.push(format!(
                    "[ResourceMorph_P{n}_C{source}]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Buffers/Morph_P{n}_C{source}.buf\n\n"
                ));
            }
            baked_meta.insert(source, bake_clip.clone());
        }

        let default_clip = &baked_meta[&plan[&first_slot]];
        let mut morph_cmd = String::new();
        if p_morph_verts > 0 {
            let pos_floats = fs::metadata(mesh_dir.join("Position.buf"))?.len() / 4;
            decl.push(format!(
                "[ResourceP{n}BasePosFloat]\ntype = Buffer\nformat = DXGI_FORMAT_R32_FLOAT\nfilename = Meshes/P{n}_Position.buf\n\n\
[ResourceP{n}MorphIndices]\ntype = Buffer\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/P{n}_MorphIndices.buf\n\n\
[ResourceP{n}MorphDeltas]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Meshes/P{n}_MorphDeltas.buf\n\n\
[ResourceP{n}PosRW]\ntype = RWBuffer\nformat = R32_FLOAT\narray = {pos_floats}\n\n"
            ));
            let mut m_lines = vec![
                format!("if $p{n}_pos_inited == 0"),
                format!("    ResourceP{n}PosRW = copy ResourceP{n}Position"),
                format!("    $p{n}_pos_inited = 1"),
                "endif".to_string(),
                "local $bak_mz = z".to_string(),
                "local $bak_my1 = y1".to_string(),
                "local $bak_mz1 = z1".to_string(),
                "local $bak_mw1 = w1".to_string(),
                "local $bak_mx2 = x2".to_string(),
                "local $bak_my2 = y2".to_string(),
                "local $bak_mz2 = z2".to_string(),
                "local $bak_mw2 = w2".to_string(),
                "local $bak_mx3 = x3".to_string(),
                "local $bak_my3 = y3".to_string(),
                "local $bak_mz3 = z3".to_string(),
                "local $bak_mw3 = w3".to_string(),
                format!("z = {p_morph_verts}"),
                format!("ResourceActiveMorph = ref ResourceMorph_P{n}_C{}", plan[&first_slot]),
                format!(
                    "y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {}",
                    fmt_fps(default_clip.fps)
                ),
                format!("z1 = {}", default_clip.frame_count),
                format!("w1 = {}", u8::from(default_clip.loop_anim)),
                "x2 = $expr_blend".to_string(),
                "y2 = $expr_smile".to_string(),
                "z2 = $expr_eye".to_string(),
                "w2 = $expr_mouth".to_string(),
                "x3 = $expr_brow".to_string(),
                "y3 = $expr_gaze".to_string(),
                "z3 = $climax_set * $climax_auto_link".to_string(),
                "w3 = ((time - $anim_start) * $anim_speed * $climax_rate) / $climax_thresh".to_string(),
            ];
            for &slot in &sorted_primary[1..] {
                let mc = &baked_meta[&plan[&slot]];
                m_lines.push(format!("if $anim_slot == {slot}"));
                m_lines.push(format!("    ResourceActiveMorph = ref ResourceMorph_P{n}_C{}", plan[&slot]));
                m_lines.push(format!(
                    "    y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {}",
                    fmt_fps(mc.fps)
                ));
                m_lines.push(format!("    z1 = {}", mc.frame_count));
                m_lines.push(format!("    w1 = {}", u8::from(mc.loop_anim)));
                m_lines.push("endif".to_string());
            }
            m_lines.extend([
                format!("cs-u0 = ref ResourceP{n}PosRW"),
                format!("cs-t101 = ref ResourceP{n}BasePosFloat"),
                format!("cs-t102 = ref ResourceP{n}MorphIndices"),
                format!("cs-t103 = ref ResourceP{n}MorphDeltas"),
                "cs-t104 = ref ResourceActiveMorph".to_string(),
                "run = CustomShaderFaceMorph".to_string(),
                "cs-u0 = null".to_string(),
                "cs-t101 = null".to_string(),
                "cs-t102 = null".to_string(),
                "cs-t103 = null".to_string(),
                "cs-t104 = null".to_string(),
                "z = $bak_mz".to_string(),
                "y1 = $bak_my1".to_string(),
                "z1 = $bak_mz1".to_string(),
                "w1 = $bak_mw1".to_string(),
                "x2 = $bak_mx2".to_string(),
                "y2 = $bak_my2".to_string(),
                "z2 = $bak_mz2".to_string(),
                "w2 = $bak_mw2".to_string(),
                "x3 = $bak_mx3".to_string(),
                "y3 = $bak_my3".to_string(),
                "z3 = $bak_mz3".to_string(),
                "w3 = $bak_mw3".to_string(),
                format!("ResourceP{n}Position = copy ResourceP{n}PosRW"),
            ]);
            morph_cmd = format!("{}\n", m_lines.join("\n"));
        }

        decl.push(format!(
            "; ---- 生成／同框角色 {n}：{pname} ----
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

",
            pname = partner.name
        ));

        if !alternate && attached_partner.is_some() {
            let is_primary_att = attached_partner == Some(n);
            let guard = if is_primary_att {
                format!("    if $pose_actor == 0 && $spawn_enabled == 1 && $p{n}_on == 1")
            } else {
                let att = attached_partner.unwrap();
                format!("    if $pose_actor == 0 && $spawn_enabled == 1 && $p{att}_on == 0 && $p{n}_on == 1 && w3 < 5000")
            };
            let mut host_track_lines = vec![guard];
            if partner.mode == PartnerMode::Spawn {
                host_track_lines.push(format!("        if $spawn_sel == 0 || $spawn_sel == {n}"));
                host_track_lines.push(format!("            x3 = 0 - ($p{n}_right + $spawn_nudge_right)"));
                host_track_lines.push(format!("            y3 = $p{n}_forward + $spawn_nudge_forward"));
                host_track_lines.push(format!("            z3 = $p{n}_up + $spawn_nudge_up"));
                host_track_lines.push(format!("            w3 = ($p{n}_yaw + $spawn_nudge_yaw) + 10000"));
                host_track_lines.push("        endif".to_string());
            } else {
                host_track_lines.push(format!("        x3 = 0 - ($p{n}_right + $spawn_nudge_right)"));
                host_track_lines.push(format!("        y3 = $p{n}_forward + $spawn_nudge_forward"));
                host_track_lines.push(format!("        z3 = $p{n}_up + $spawn_nudge_up"));
                host_track_lines.push(format!("        w3 = ($p{n}_yaw + $spawn_nudge_yaw) + 10000"));
            }
            host_track_lines.push("    endif".to_string());
            actor_params.push(host_track_lines.join("\n"));
        }

        let mut ap_lines = vec![
            format!("    if $pose_actor == {n}"),
            format!(
                "        y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {}",
                fmt_fps(default_clip.fps)
            ),
            format!("        z1 = {}", default_clip.frame_count),
            format!("        w1 = {}", u8::from(default_clip.loop_anim)),
        ];
        if alternate {
            ap_lines.extend([
                "        x2 = 0".to_string(),
                "        y2 = 0".to_string(),
                "        z2 = 0".to_string(),
                "        w2 = 0".to_string(),
            ]);
        } else {
            ap_lines.extend([
                format!("        x2 = 0 - ($p{n}_right + $spawn_nudge_right)"),
                format!("        y2 = $p{n}_forward + $spawn_nudge_forward"),
                format!("        z2 = $p{n}_up + $spawn_nudge_up"),
                format!("        w2 = $p{n}_yaw + $spawn_nudge_yaw"),
            ]);
        }
        for &slot in &sorted_primary[1..] {
            let c = &baked_meta[&plan[&slot]];
            ap_lines.push(format!("        if $anim_slot == {slot}"));
            ap_lines.push(format!(
                "            y1 = ($anim_base / $anim_fps + (time - $anim_start) * $anim_speed) * {}",
                fmt_fps(c.fps)
            ));
            ap_lines.push(format!("            z1 = {}", c.frame_count));
            ap_lines.push(format!("            w1 = {}", u8::from(c.loop_anim)));
            ap_lines.push("        endif".to_string());
        }
        ap_lines.push("    endif".to_string());
        actor_params.push(ap_lines.join("\n"));

        for hsec in &host.sections {
            let hs = hsec.section;
            let Some(plist) = routed.get(&hs) else {
                continue;
            };
            if plist.is_empty() {
                continue;
            }
            let mut block = vec![
                format!("    ; 夥伴 {n}：{}", partner.name),
                format!("    run = CommandList_P{n}_SetMesh"),
            ];
            for &p in plist {
                let pid = p.section;
                if shared_skin.is_some() {
                    let sd = if sk.shared_skin_dds.is_empty() {
                        "_fallback_skin.dds"
                    } else {
                        &sk.shared_skin_dds
                    };
                    let res = texture_res(sd, "skin", &mut decl)?;
                    block.push(format!("    ps-t[FilterG_SharedSkin] = ref {res}"));
                }
                for (ti, ht) in hsec.textures.iter().enumerate() {
                    let role = &ht.role;
                    let dds_name = p
                        .textures
                        .get(role)
                        .map(|s| s.as_str())
                        .unwrap_or("_fallback");
                    let res = if dds_name == "_fallback" {
                        texture_res(&format!("_fallback_{role}.dds"), role, &mut decl)?
                    } else {
                        texture_res(dds_name, role, &mut decl)?
                    };
                    block.push(format!("    ps-t[FilterG_H{hs}_T{ti}] = ref {res}"));
                }
                block.push(format!("    $override_count = {}", layouts[&pid].len()));
                block.push(format!(
                    "    ResourceActivePose = ref ResourcePose_P{n}_Section{pid}_C{}",
                    plan[&first_slot]
                ));
                for &slot in &sorted_primary[1..] {
                    block.push(format!("    if $anim_slot == {slot}"));
                    block.push(format!(
                        "        ResourceActivePose = ref ResourcePose_P{n}_Section{pid}_C{}",
                        plan[&slot]
                    ));
                    block.push("    endif".to_string());
                }
                block.push(format!("    $pose_actor = {n}"));
                block.push("    run = CommandList_ApplyBodyPose".to_string());
                match section_pass(p, Some(mesh_dir)) {
                    SectionPass::Glass => {
                        push_glass_or_opaque_draw(
                            &mut block,
                            "    ",
                            &format!("CustomShader_WaiGlass_P{n}_Sec{pid}"),
                            p.index_count,
                            p.first_index,
                        );
                    }
                    SectionPass::Factor(_) => {
                        block.push(format!("    run = CustomShader_WaiAlpha_P{n}_Sec{pid}"));
                    }
                    SectionPass::Opaque => {
                        block.push(format!(
                            "    drawindexed = {}, {}, 0",
                            p.index_count, p.first_index
                        ));
                    }
                }
                block.push("    run = CommandList_RestoreBodyCBs".to_string());
                block.push("    $pose_actor = 0".to_string());
            }

            let liq_partner_n = attached_partner.unwrap_or(1);
            if n == liq_partner_n && live_opts.enable_liquid_mesh && !liquid_drawn && matches!(hsec.kind.as_str(), "up" | "body" | "cloth" | "down") {
                liquid_drawn = true;
                write_atomic(
                    &mod_dir.join("Shaders").join("LiquidOverride.hlsl"),
                    embedded::liquid_hlsl()?.as_bytes(),
                )?;
                let lbuf = build_liquid_buffers(0, blend_stride);
                write_atomic(&mod_dir.join("Meshes").join("Liquid_Index.buf"), &lbuf.index_buf)?;
                write_atomic(&mod_dir.join("Meshes").join("Liquid_Position.buf"), &lbuf.pos_buf)?;
                write_atomic(&mod_dir.join("Meshes").join("Liquid_Vector.buf"), &lbuf.vec_buf)?;
                write_atomic(&mod_dir.join("Meshes").join("Liquid_Texcoord.buf"), &lbuf.uv_buf)?;
                write_atomic(&mod_dir.join("Meshes").join("Liquid_Color.buf"), &lbuf.col_buf)?;
                write_atomic(&mod_dir.join("Meshes").join("Liquid_Blend.buf"), &lbuf.blend_buf)?;
                write_liquid_gloss_dds(&mod_dir.join("Textures").join("_liquid_gloss.dds"))?;

                let anchor_name = if live_opts.liquid_mode == 2 {
                    "Bip001Head"
                } else {
                    "Bip001Pelvis"
                };
                let anchor_bi = sk
                    .index
                    .get(anchor_name)
                    .copied()
                    .or_else(|| sk.index.get("Bip001Pelvis").copied())
                    .unwrap_or(0);
                let ab = &sk.bind[anchor_bi];
                let piv = [ab[0][3] as f32, ab[1][3] as f32, ab[2][3] as f32, 0.0];
                let ax = ab[0][3] as f32;
                let ay = (ab[1][3] as f32) - if live_opts.liquid_mode == 2 { 8.0 } else { 5.0 };
                let az = (ab[2][3] as f32) - if live_opts.liquid_mode == 2 { 3.5 } else { 2.0 };
                let unique_liq: BTreeSet<usize> = plan.values().copied().collect();
                for src_slot in &unique_liq {
                    let (skin, _) = &baked_map[&(idx, *src_slot)];
                    let mut entries = Vec::with_capacity(skin.len());
                    for fm in skin {
                        let m = &fm[anchor_bi];
                        entries.push(PoseEntry {
                            m: [
                                m[0][0] as f32, m[0][1] as f32, m[0][2] as f32, m[0][3] as f32,
                                m[1][0] as f32, m[1][1] as f32, m[1][2] as f32, m[1][3] as f32,
                                m[2][0] as f32, m[2][1] as f32, m[2][2] as f32, m[2][3] as f32,
                            ],
                            bone: 0,
                            weight: 1.0,
                            mode: 1,
                            anchor: u32::MAX,
                            pivot: piv,
                        });
                    }
                    let bytes = PoseEntry::as_bytes(&entries);
                    write_atomic(
                        &mod_dir.join("Buffers").join(format!("Pose_P1_Liquid_C{src_slot}.buf")),
                        bytes,
                    )?;
                    liquid_decl.push_str(&format!(
                        "[ResourcePose_P1_Liquid_C{src_slot}]\ntype = StructuredBuffer\nstride = 80\nfilename = Buffers/Pose_P1_Liquid_C{src_slot}.buf\n\n"
                    ));
                }

                let pos_floats = lbuf.vertex_count * 3;
                liquid_decl.push_str(&format!(
                    "[ResourceLiquidIndex]\ntype = Buffer\nformat = DXGI_FORMAT_R32_UINT\nstride = 12\nfilename = Meshes/Liquid_Index.buf\n\n\
[ResourceLiquidPosition]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32_FLOAT\nstride = 12\nfilename = Meshes/Liquid_Position.buf\n\n\
[ResourceLiquidPosRW]\ntype = RWBuffer\nformat = R32_FLOAT\narray = {pos_floats}\n\n\
[ResourceLiquidVector]\ntype = Buffer\nformat = DXGI_FORMAT_R8G8B8A8_SNORM\nstride = 8\nfilename = Meshes/Liquid_Vector.buf\n\n\
[ResourceLiquidTexcoord]\ntype = Buffer\nformat = DXGI_FORMAT_R16G16_FLOAT\nstride = 4\nfilename = Meshes/Liquid_Texcoord.buf\n\n\
[ResourceLiquidColor]\ntype = Buffer\nformat = DXGI_FORMAT_R8G8B8A8_UNORM\nstride = 4\nfilename = Meshes/Liquid_Color.buf\n\n\
[ResourceLiquidBlend]\ntype = Buffer\nformat = DXGI_FORMAT_R8G8B8A8_UINT\nstride = {blend_stride}\nfilename = Meshes/Liquid_Blend.buf\n\n\
[ResourceLiquidTex]\nfilename = Textures/_liquid_gloss.dds\n\n\
[CustomShaderLiquid]\ncs = Shaders/LiquidOverride.hlsl\nvs = null\nps = null\nhs = null\nds = null\ngs = null\ndispatch = 2, 1, 1\n\n"
                ));

                let mut lcmd = String::from(
                    "[CommandList_DrawP1Liquid]\n\
local $bak_lz = z\nlocal $bak_lw = w\n\
local $bak_lx1 = x1\nlocal $bak_ly1 = y1\nlocal $bak_lz1 = z1\nlocal $bak_lw1 = w1\n\
local $bak_lx2 = x2\nlocal $bak_ly2 = y2\nlocal $bak_lz2 = z2\n\
if $liquid_test_time >= 0 && (time - $liquid_test_time) < 7.5\n\
    z = time - $liquid_test_time\n\
else\n\
    z = -1.0\n\
endif\n\
w = $liquid_enabled\n\
x1 = $liquid_mode\n",
                );
                lcmd.push_str(&format!(
                    "y1 = {}\nz1 = {}\nw1 = {}\n",
                    fmt_fps(ax as f64),
                    fmt_fps(ay as f64),
                    fmt_fps(az as f64)
                ));
                lcmd.push_str(
                    "x2 = $climax_auto_link\n\
y2 = ((time - $anim_start) * $anim_speed * $climax_rate) / $climax_thresh\n\
z2 = $climax_thresh / ($anim_speed * $climax_rate)\n\
cs-u0 = ref ResourceLiquidPosRW\n\
run = CustomShaderLiquid\n\
cs-u0 = null\n\
z = $bak_lz\nw = $bak_lw\n\
x1 = $bak_lx1\ny1 = $bak_ly1\nz1 = $bak_lz1\nw1 = $bak_lw1\n\
x2 = $bak_lx2\ny2 = $bak_ly2\nz2 = $bak_lz2\n\
ResourceLiquidPosition = copy ResourceLiquidPosRW\n\
ib = ResourceLiquidIndex\n\
vb0 = ResourceLiquidPosition\n\
vb1 = ResourceLiquidVector\n\
vb2 = ResourceLiquidTexcoord\n\
vb3 = ResourceLiquidColor\n\
vb4 = ResourceLiquidBlend\n\
vb6 = null\n",
                );
                for (ti, ht) in hsec.textures.iter().enumerate() {
                    if ht.role == "diffuse" || ht.role == "outline_diffuse" {
                        lcmd.push_str(&format!("ps-t[FilterG_H{hs}_T{ti}] = ref ResourceLiquidTex\n"));
                    }
                }
                lcmd.push_str(&format!(
                    "$override_count = 1\nResourceActivePose = ref ResourcePose_P1_Liquid_C{}\n",
                    plan[&first_slot]
                ));
                for &slot in &sorted_primary[1..] {
                    lcmd.push_str(&format!(
                        "if $anim_slot == {slot}\n    ResourceActivePose = ref ResourcePose_P1_Liquid_C{}\nendif\n",
                        plan[&slot]
                    ));
                }
                lcmd.push_str(&format!(
                    "$pose_actor = {n}\nrun = CommandList_ApplyBodyPose\ndrawindexed = {}, 0, 0\nrun = CommandList_RestoreBodyCBs\n$pose_actor = 0\n\n",
                    lbuf.index_count
                ));
                liquid_decl.push_str(&lcmd);

                block.push("    if $liquid_enabled == 1".to_string());
                block.push("        run = CommandList_DrawP1Liquid".to_string());
                block.push("    endif".to_string());
            }

            let wrapped = if alternate {
                let mut w = vec![format!("    if $char_sel == {n}")];
                w.extend(block);
                w.push("    endif".to_string());
                w
            } else if partner.mode == PartnerMode::Spawn {
                let mut w = vec![
                    format!("    if $spawn_enabled == 1 && $p{n}_on == 1"),
                    format!("    if $spawn_sel == 0 || $spawn_sel == {n}"),
                ];
                w.extend(block);
                w.push("    endif".to_string());
                w.push("    endif".to_string());
                w
            } else {
                let mut w = vec![format!("    if $spawn_enabled == 1 && $p{n}_on == 1")];
                w.extend(block);
                w.push("    endif".to_string());
                w
            };
            draws.get_mut(&hs).unwrap().extend(wrapped);
        }

        summaries.push(GroupPartnerSummary {
            name: partner.name.clone(),
            primitives: prims.len(),
            alternate,
            mode: partner.mode.as_str(),
        });
    }

    let re_markers = Regex::new(r"(?m)^; @PARTNERS_(FULL|INNER) (\d+)$").unwrap();
    let mut used = 0usize;
    ini = re_markers
        .replace_all(&ini, |caps: &regex::Captures| {
            let kind = &caps[1];
            let hs: usize = caps[2].parse().unwrap_or(0);
            let Some(block) = draws.get(&hs).filter(|b| !b.is_empty()) else {
                return caps[0].to_string();
            };
            used += 1;
            if kind == "FULL" {
                let mut out = Vec::with_capacity(block.len() + 2);
                out.push("    run = CommandList_GroupSaveMesh".to_string());
                out.extend(block.iter().cloned());
                out.push("    run = CommandList_GroupRestoreMesh".to_string());
                out.join("\n")
            } else {
                block.join("\n")
            }
        })
        .into_owned();
    if used == 0 {
        bail!("mod.ini 裡找不到同框夥伴的標記，請先重新烘焙主角色");
    }

    ini = ini.replace("; @ACTOR_PARAMS", &actor_params.join("\n"));

    if !spawns.is_empty() || !companions.is_empty() {
        decl.push(SPAWN_LIVE_KEYS_INI.to_string());
    }
    if !spawns.is_empty() {
        let mut cycle_vals = spawns.clone();
        if spawns.len() > 1 {
            cycle_vals.insert(0, 0);
        }
        if cycle_vals.len() > 1 {
            let choices: String = cycle_vals
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            decl.push(format!(
                "; Alt+Home / Alt+End 輪流切換生成的未擁有角色（第一檔為全部同框）\n\
[KeyCycleSpawnedCharacter]\n\
Key = NO_CTRL ALT VK_HOME\n\
Back = NO_CTRL ALT VK_END\n\
type = cycle\n\
$spawn_sel = {choices}\n\n"
            ));
        }
    }

    if !ini.contains("; @PRIMARY_BEGIN") {
        for (hi, shash) in host.skip_vb0_hashes.iter().enumerate() {
            decl.push(format!(
                "[TextureOverride_HideHostExtra{hi}]\nhash = {shash}\nif $hide_host == 1 || $host_vis >= 2\n    handling = skip\nendif\n\n"
            ));
        }
    }

    let alternate_skip = if alternates.is_empty() {
        ""
    } else {
        "    if $char_sel != 0\n        handling = skip\n    endif\n"
    };
    ini = ini.replace("; @ALTERNATE_SKIP\n", alternate_skip);

    if !alternates.is_empty() {
        if !ini.contains("; @PRIMARY_BEGIN") {
            bail!("替換角色只能用在由 FModel 匯入的主角色上；要看宿主本人請在遊戲內按 F7");
        }
        ini = ini
            .replace("; @PRIMARY_BEGIN", "    if $char_sel == 0")
            .replace("; @PRIMARY_END", "    endif");
        extra_globals.push("global $char_sel = 0".to_string());
        let mut choices_vec = vec![0usize];
        choices_vec.extend_from_slice(&alternates);
        let choices = choices_vec
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        decl.push(format!(
            "; Alt+→ / Alt+← 輪流顯示主角色與替換角色\n[KeyCycleCharacter]\nKey = NO_CTRL ALT VK_RIGHT\nBack = NO_CTRL ALT VK_LEFT\ntype = cycle\n$char_sel = {choices}\n\n"
        ));
    } else if spawns.len() > 1 {
        let mut choices_vec = spawns.clone();
        choices_vec.insert(0, 0);
        let choices = choices_vec
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        decl.push(format!(
            "; Alt+→ / Alt+← 亦可輪流切換生成的未擁有角色\n[KeyCycleSpawnedArrow]\nKey = NO_CTRL ALT VK_RIGHT\nBack = NO_CTRL ALT VK_LEFT\ntype = cycle\n$spawn_sel = {choices}\n\n"
        ));
    }

    if !liquid_decl.is_empty() {
        decl.push(liquid_decl);
    }

    if max_partner_morph_verts > 0 {
        write_atomic(
            &mod_dir.join("Shaders").join("FaceMorphOverride.hlsl"),
            embedded::face_morph_hlsl()?.as_bytes(),
        )?;
        let req_groups = ((max_partner_morph_verts + 63) / 64).max(64);
        if !ini.contains("[ResourceActiveMorph]") {
            decl.push("[ResourceActiveMorph]\n\n".to_string());
        }
        if ini.contains("[CustomShaderFaceMorph]") {
            let re_disp = Regex::new(r"(?s)(\[CustomShaderFaceMorph\].{0,200}?)dispatch = (\d+), 1, 1")
                .unwrap();
            ini = re_disp
                .replace(&ini, |caps: &regex::Captures| {
                    let cur_g: usize = caps[2].parse().unwrap_or(0);
                    format!("{}dispatch = {}, 1, 1", &caps[1], cur_g.max(req_groups))
                })
                .into_owned();
        } else {
            decl.push(format!(
                "[CustomShaderFaceMorph]\n\
cs = Shaders/FaceMorphOverride.hlsl\n\
vs = null\nps = null\nhs = null\nds = null\ngs = null\n\
dispatch = {req_groups}, 1, 1\n\n"
            ));
        }
    }

    ini = ini.replace(
        "global $pose_actor = 0",
        &format!("global $pose_actor = 0\n{}", extra_globals.join("\n")),
    );
    if hide_host || live_opts.host_vis == 3 {
        ini = ini.replace("global $hide_host = 0", "global $hide_host = 1");
    }

    let full_ini = format!("{ini}\n{}", decl.concat());
    write_atomic(&ini_path, full_ini.as_bytes())?;
    write_spawn_config_ext(
        mod_dir,
        &eff_mod_name,
        &partners.iter().map(PartnerSpec::placement).collect::<Vec<_>>(),
        spawn_enabled,
        0,
        hide_host,
        &live_opts,
    )?;

    Ok(GroupBakeSummary {
        partners: summaries,
        bytes: total_bytes,
    })
}

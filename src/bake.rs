use crate::embedded;
use crate::face_morph;
use crate::math::{mat4_inv_affine, mat4_mul, Mat4};
use crate::skeleton::{Clip, PropBinding, PropDef, SectionDef, Skeleton, DRIVEN_PREFIX};
use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

pub const MODE_REPLACE: u32 = 1;
pub const MODE_FOLLOW_ANCHOR: u32 = 5;
pub const MODE_PROP: u32 = 6;
pub const MODE_CONST: u32 = 7;
pub const MODE_DIH_AIM: u32 = 8;
pub const NO_SLOT: u32 = 0xFFFF_FFFF;
pub const MAX_ENTRIES: usize = 341;
pub const MAX_SLOTS: usize = 9;
pub const COMPACT_THRESHOLD_FRAMES: usize = 900;
pub const MOD_NAME: &str = "WuWaBodyAnim";

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PoseEntry {
    pub m: [f32; 12],
    pub bone: u32,
    pub weight: f32,
    pub mode: u32,
    pub anchor: u32,
    pub pivot: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<PoseEntry>() == 80);

impl PoseEntry {
    pub fn as_bytes(entries: &[PoseEntry]) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                entries.as_ptr() as *const u8,
                std::mem::size_of_val(entries),
            )
        }
    }
}

pub struct LayoutEntry {
    pub local: u32,
    pub source_bone: usize,
    pub mode: u32,
    pub anchor_local: u32,
    pub pivot: [f32; 3],
}

pub fn section_layout(skeleton: &Skeleton, section: &SectionDef) -> Result<Vec<LayoutEntry>> {
    let mut to_skel: BTreeMap<u32, usize> = BTreeMap::new();
    let mut to_local: HashMap<usize, u32> = HashMap::new();
    for (k, &v) in &section.local_to_skeleton {
        let loc: u32 = k
            .parse()
            .with_context(|| format!("invalid local_to_skeleton key {k}"))?;
        to_skel.insert(loc, v);
        to_local.insert(v, loc);
    }

    let mut layout = Vec::with_capacity(to_skel.len());
    for (local, bone) in to_skel {
        let mut mode = MODE_REPLACE;
        let mut anchor_local = skeleton
            .anchor_slots
            .get(&bone)
            .map(|&s| s as u32)
            .unwrap_or(NO_SLOT);
        if !skeleton.custom_mesh && !skeleton.names[bone].starts_with(DRIVEN_PREFIX) {
            let anchor = skeleton.anchor_of(bone);
            if anchor >= 0 {
                if let Some(&al) = to_local.get(&(anchor as usize)) {
                    mode = MODE_FOLLOW_ANCHOR;
                    anchor_local = al;
                }
            }
        }
        let b = &skeleton.bind[bone];
        layout.push(LayoutEntry {
            local,
            source_bone: bone,
            mode,
            anchor_local,
            pivot: [b[0][3] as f32, b[1][3] as f32, b[2][3] as f32],
        });
    }

    let has_dih = layout.iter().any(|e| {
        matches!(
            skeleton.names[e.source_bone].as_str(),
            "Bip001DihBase" | "Bip001DihShaft"
        )
    });
    if has_dih && layout.len() + 1 <= MAX_ENTRIES {
        let tgt_idx = layout.len() as u32;
        for e in &mut layout {
            if matches!(
                skeleton.names[e.source_bone].as_str(),
                "Bip001DihBase" | "Bip001DihShaft"
            ) {
                e.mode = MODE_DIH_AIM;
                e.anchor_local = tgt_idx;
            }
        }
        layout.push(LayoutEntry {
            local: NO_SLOT,
            source_bone: 0,
            mode: MODE_CONST,
            anchor_local: NO_SLOT,
            pivot: [0.0; 3],
        });
    }

    if layout.len() > MAX_ENTRIES {
        bail!(
            "區段 {} 有 {} 根骨頭，超過上限 {}",
            section.section,
            layout.len(),
            MAX_ENTRIES
        );
    }
    Ok(layout)
}

#[inline]
fn mat4_to_f32_row12(m: &Mat4) -> [f32; 12] {
    [
        m[0][0] as f32,
        m[0][1] as f32,
        m[0][2] as f32,
        m[0][3] as f32,
        m[1][0] as f32,
        m[1][1] as f32,
        m[1][2] as f32,
        m[1][3] as f32,
        m[2][0] as f32,
        m[2][1] as f32,
        m[2][2] as f32,
        m[2][3] as f32,
    ]
}

pub fn pack_section(skin: &[Vec<Mat4>], layout: &[LayoutEntry]) -> Vec<u8> {
    pack_section_with_clip(skin, None, layout)
}

pub fn pack_section_with_clip(
    skin: &[Vec<Mat4>],
    clip: Option<&Clip>,
    layout: &[LayoutEntry],
) -> Vec<u8> {
    let frames = skin.len();
    let count = layout.len();
    let dih_tgt = clip.and_then(|c| c.tracks.get("__wai_dih_tgt"));
    let dih_base = clip.and_then(|c| c.tracks.get("__wai_dih_base"));
    let mut out = Vec::with_capacity(frames * count);
    for (fi, frame_mats) in skin.iter().enumerate() {
        for e in layout {
            if e.mode == MODE_CONST && e.local == NO_SLOT {
                let r0 = dih_tgt
                    .and_then(|t| t.rotation.as_ref())
                    .and_then(|v| v.get(fi.min(v.len().saturating_sub(1))))
                    .copied()
                    .unwrap_or([0.0; 4]);
                let r1 = dih_base
                    .and_then(|t| t.rotation.as_ref())
                    .and_then(|v| v.get(fi.min(v.len().saturating_sub(1))))
                    .copied()
                    .unwrap_or([0.0; 4]);
                let u2 = dih_tgt
                    .and_then(|t| t.translation.as_ref())
                    .and_then(|v| v.get(fi.min(v.len().saturating_sub(1))))
                    .copied()
                    .unwrap_or([0.0; 3]);
                out.push(PoseEntry {
                    m: [
                        r0[0] as f32,
                        r0[1] as f32,
                        r0[2] as f32,
                        r0[3] as f32,
                        r1[0] as f32,
                        r1[1] as f32,
                        r1[2] as f32,
                        r1[3] as f32,
                        u2[0] as f32,
                        u2[1] as f32,
                        u2[2] as f32,
                        0.0,
                    ],
                    bone: 0,
                    weight: 1.0,
                    mode: MODE_CONST,
                    anchor: NO_SLOT,
                    pivot: [0.0; 4],
                });
            } else {
                out.push(PoseEntry {
                    m: mat4_to_f32_row12(&frame_mats[e.source_bone]),
                    bone: e.local,
                    weight: 1.0,
                    mode: e.mode,
                    anchor: e.anchor_local,
                    pivot: [e.pivot[0], e.pivot[1], e.pivot[2], 0.0],
                });
            }
        }
    }
    PoseEntry::as_bytes(&out).to_vec()
}

pub fn pack_prop(skeleton: &Skeleton, skin: &[Vec<Mat4>], prop: &PropBinding) -> Vec<u8> {
    let frames = skin.len();
    let count = 1 + prop.bone_count;
    let k = &skeleton.bind[prop.socket];
    let k_inv = mat4_inv_affine(k);
    let k_inv_12 = mat4_to_f32_row12(&k_inv);

    let anchor_bind = &skeleton.bind[prop.anchor];
    let ab_t = [anchor_bind[0][3], anchor_bind[1][3], anchor_bind[2][3]];
    let piv_vec = [
        (k_inv[0][0] * ab_t[0] + k_inv[0][1] * ab_t[1] + k_inv[0][2] * ab_t[2] + k_inv[0][3])
            as f32,
        (k_inv[1][0] * ab_t[0] + k_inv[1][1] * ab_t[1] + k_inv[1][2] * ab_t[2] + k_inv[1][3])
            as f32,
        (k_inv[2][0] * ab_t[0] + k_inv[2][1] * ab_t[1] + k_inv[2][2] * ab_t[2] + k_inv[2][3])
            as f32,
        0.0,
    ];
    let anchor_slot = skeleton.anchor_slots[&prop.anchor] as u32;

    let mut out = Vec::with_capacity(frames * count);
    for frame_mats in skin {
        out.push(PoseEntry {
            m: k_inv_12,
            bone: 0,
            weight: 1.0,
            mode: MODE_CONST,
            anchor: anchor_slot,
            pivot: [0.0; 4],
        });
        let prop_mat = mat4_to_f32_row12(&mat4_mul(&frame_mats[prop.anchor], k));
        for bi in 0..(count - 1) {
            out.push(PoseEntry {
                m: prop_mat,
                bone: bi as u32,
                weight: 1.0,
                mode: MODE_PROP,
                anchor: anchor_slot,
                pivot: piv_vec,
            });
        }
    }
    PoseEntry::as_bytes(&out).to_vec()
}

pub fn compact_skin_and_clip(
    skin: Vec<Vec<Mat4>>,
    clip: &Clip,
    compact: bool,
) -> (Vec<Vec<Mat4>>, Clip) {
    if !compact || skin.len() <= COMPACT_THRESHOLD_FRAMES || clip.fps < 24.0 {
        return (skin, clip.clone());
    }
    let stride = 2usize;
    let sub: Vec<Vec<Mat4>> = skin.into_iter().step_by(stride).collect();
    let n_sub = sub.len();
    let mut slim = clip.clone();
    slim.frame_count = n_sub;
    slim.fps = clip.fps / stride as f64;
    if !slim.morphs.is_empty() {
        for vals in slim.morphs.values_mut() {
            *vals = vals.iter().copied().step_by(stride).take(n_sub).collect();
        }
    }
    if let Some(gy) = &slim.gaze_yaw {
        slim.gaze_yaw = Some(gy.iter().copied().step_by(stride).take(n_sub).collect());
    }
    for (k, tr) in &mut slim.tracks {
        if k.starts_with("__wai_dih_") {
            if let Some(rot) = &mut tr.rotation {
                *rot = rot.iter().copied().step_by(stride).take(n_sub).collect();
            }
            if let Some(trans) = &mut tr.translation {
                *trans = trans.iter().copied().step_by(stride).take(n_sub).collect();
            }
        }
    }
    (sub, slim)
}

pub fn write_atomic(path: &Path, payload: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        "{}.tmp",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("out")
    );
    let tmp = path.with_file_name(tmp_name);
    fs::write(&tmp, payload)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub(crate) fn fmt_fps(v: f64) -> String {
    if v.abs() < 1e-12 {
        return "0".to_string();
    }
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e12 {
        return format!("{}", v.round() as i64);
    }
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

#[derive(Debug, Deserialize)]
struct HostsRoot {
    hosts: HashMap<String, HostProfile>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct HostProfile {
    pub vb0_hash: String,
    #[serde(default)]
    pub legacy_vb0_hashes: Vec<String>,
    #[serde(default)]
    pub cb_hash: String,
    pub blend_stride: usize,
    #[serde(default)]
    pub skip_vb0_hashes: Vec<String>,
    #[serde(default)]
    pub props: Vec<PropDef>,
    #[serde(default)]
    pub shared_textures: HashMap<String, HostTexSlot>,
    pub sections: Vec<HostSection>,
}

pub(crate) const BUILTIN_HOST_IDS: &[&str] = &["yangyang", "rover_male", "rover_male_skin2"];

/// Maps pre-4.0 Wuthering Waves character VB0 hashes to their 4.0+ hash so both built-in and
/// user-registered hosts keep working across major game updates.
pub(crate) fn upgrade_wuwa_40_vb0_hash(vb0: &str) -> Option<&'static str> {
    let low = vb0.trim().to_ascii_lowercase();
    match low.as_str() {
        "3b64306a" | "52c1090e" | "b8b24b6c" | "101e8dbb" | "1e003b5a" | "8b386efa"
        | "b22dacf9" | "e18ca2cc" | "c9db8418" | "d53c2cc7" => Some("15397a17"),
        "c8bde3d3" | "c698c02f" | "f1f5aa2a" => Some("c6d7293e"),
        "b7b6abd9" | "a38211d3" | "2330a489" | "680c3e35" | "25a5716a" | "4d3d06a6"
        | "06482222" | "bd26f515" | "3533a957" | "e8b5a730" | "be84b775" => Some("06fb2903"),
        "5ad6ac5d" | "aa9d9edb" | "e8b0d332" => Some("3b03a370"),
        _ => None,
    }
}

pub(crate) fn collect_vb0_hashes(primary: &str, extras: &[String]) -> Vec<String> {
    fn push_uniq(out: &mut Vec<String>, h: &str) {
        let clean = h.trim().to_ascii_lowercase();
        if !clean.is_empty() && !out.contains(&clean) {
            out.push(clean);
        }
    }
    let mut out = Vec::new();
    if let Some(upgraded) = upgrade_wuwa_40_vb0_hash(primary) {
        push_uniq(&mut out, upgraded);
    }
    push_uniq(&mut out, primary);
    for ex in extras {
        push_uniq(&mut out, ex);
    }
    if out.first().map(|s| s.as_str()) == Some("15397a17") {
        push_uniq(&mut out, "3b64306a");
    } else if out.first().map(|s| s.as_str()) == Some("c6d7293e") {
        push_uniq(&mut out, "c8bde3d3");
    }
    out
}

#[derive(Debug, Deserialize)]
pub(crate) struct HostTexSlot {
    pub role: String,
    pub format: String,
    pub dhash: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct HostSection {
    pub section: usize,
    pub kind: String,
    pub material: String,
    pub first_index: usize,
    pub index_count: usize,
    #[serde(default)]
    pub textures: Vec<HostTexSlot>,
}

pub(crate) fn load_host_by_id(host_id: &str, skeletons_dir: Option<&Path>) -> Result<HostProfile> {
    let mut root: HostsRoot = serde_json::from_str(&embedded::hosts_json()?)?;
    if let Some(candidate) = skeletons_dir.map(|d| d.join("hosts.json")).filter(|p| p.is_file()) {
        if let Ok(raw) = fs::read_to_string(&candidate) {
            if let Ok(disk) = serde_json::from_str::<HostsRoot>(&raw) {
                for (k, v) in disk.hosts {
                    if !BUILTIN_HOST_IDS.contains(&k.as_str()) {
                        root.hosts.insert(k, v);
                    }
                }
            }
        }
    }
    let key = if host_id.is_empty() { "yangyang" } else { host_id };
    let mut host = root
        .hosts
        .remove(key)
        .with_context(|| format!("hosts.json 找不到宿主定義：{key}"))?;
    let all_hashes = collect_vb0_hashes(&host.vb0_hash, &host.legacy_vb0_hashes);
    if let Some(first) = all_hashes.first() {
        host.vb0_hash = first.clone();
        host.legacy_vb0_hashes = all_hashes[1..].to_vec();
    }
    Ok(host)
}

pub(crate) fn load_host_profile(skeleton: &Skeleton) -> Result<HostProfile> {
    let skel_dir = skeleton
        .mesh_dir
        .as_ref()
        .and_then(|md| md.parent().and_then(|p| p.parent()));
    load_host_by_id(&skeleton.host_id, skel_dir)
}

pub(crate) fn host_vis_limit_for_kind(kind: &str) -> u8 {
    match kind {
        "hair" | "bangs" | "face" | "eye" | "star" => 1,
        "up" => 2,
        _ => 3,
    }
}

/// When a custom-mesh host carries articulated phallus bones (`Bip001Dih*` / `Penis*` / `Cock*`),
/// extracts contiguous index slices containing only triangles weighted to those phallus bones and
/// appends them to `Index.buf` so `$host_vis == 2` ("Penis Only") hides the entire body except the
/// phallus without duplicating vertex buffers or pose buffers.
fn extract_phallus_index_slices(
    skeleton: &Skeleton,
    mesh_dir: &Path,
) -> Option<(Vec<u8>, HashMap<usize, (usize, usize)>)> {
    if !skeleton.custom_mesh {
        return None;
    }
    let dih_skel_ids: HashSet<usize> = skeleton
        .names
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            let low = n.to_ascii_lowercase();
            if low.contains("dih")
                || low.contains("penis")
                || low.contains("phallus")
                || low.contains("cock")
            {
                Some(i)
            } else {
                None
            }
        })
        .collect();
    if dih_skel_ids.is_empty() {
        return None;
    }
    let idx_raw = fs::read(mesh_dir.join("Index.buf")).ok()?;
    let (b_raw, stride) = if let Ok(b8) = fs::read(mesh_dir.join("Blend8.buf")) {
        (b8, 8usize)
    } else {
        let b = fs::read(mesh_dir.join("Blend.buf")).ok()?;
        let s = fs::metadata(mesh_dir.join("Position.buf"))
            .ok()
            .and_then(|m| {
                let nv = (m.len() / 12) as usize;
                (nv > 0 && b.len() == nv * 16).then_some(16usize)
            })
            .unwrap_or(8usize);
        (b, s)
    };
    if idx_raw.len() < 12 || idx_raw.len() % 4 != 0 || b_raw.len() < stride {
        return None;
    }
    let total_v = b_raw.len() / stride;
    let total_idx = idx_raw.len() / 4;
    let mut out_bytes = idx_raw.clone();
    let mut next_first = total_idx;
    let mut slices: HashMap<usize, (usize, usize)> = HashMap::new();

    for sec in &skeleton.sections {
        let dih_locals: HashSet<u8> = sec
            .local_to_skeleton
            .iter()
            .filter_map(|(k, &sk_i)| {
                if dih_skel_ids.contains(&sk_i) {
                    k.parse::<u8>().ok()
                } else {
                    None
                }
            })
            .collect();
        if dih_locals.is_empty() {
            continue;
        }
        let fi = sec.first_index;
        let ic = sec.index_count;
        if ic < 3 || fi + ic > total_idx {
            continue;
        }
        let slice_start = next_first;
        let mut added = 0usize;
        let mut t = fi;
        while t + 2 < fi + ic {
            let v0 = u32::from_le_bytes(idx_raw[t * 4..t * 4 + 4].try_into().unwrap()) as usize;
            let v1 =
                u32::from_le_bytes(idx_raw[(t + 1) * 4..(t + 1) * 4 + 4].try_into().unwrap())
                    as usize;
            let v2 =
                u32::from_le_bytes(idx_raw[(t + 2) * 4..(t + 2) * 4 + 4].try_into().unwrap())
                    as usize;
            if v0 < total_v && v1 < total_v && v2 < total_v {
                let dih_w = |v: usize| -> u16 {
                    let o = v * stride;
                    let half = stride / 2;
                    let mut s = 0u16;
                    for k in 0..half {
                        if dih_locals.contains(&b_raw[o + k]) {
                            s += b_raw[o + half + k] as u16;
                        }
                    }
                    s
                };
                let (w0, w1, w2) = (dih_w(v0), dih_w(v1), dih_w(v2));
                if w0 > 0 && w1 > 0 && w2 > 0 && (w0 + w1 + w2) >= 96 {
                    out_bytes.extend_from_slice(&(v0 as u32).to_le_bytes());
                    out_bytes.extend_from_slice(&(v1 as u32).to_le_bytes());
                    out_bytes.extend_from_slice(&(v2 as u32).to_le_bytes());
                    added += 3;
                }
            }
            t += 3;
        }
        if added > 0 {
            slices.insert(sec.section, (slice_start, added));
            next_first += added;
        }
    }

    if slices.is_empty() {
        None
    } else {
        Some((out_bytes, slices))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SectionPass {
    Opaque,
    Factor(f32),
    Glass,
}

fn leftover_default_translucent_opacity(op: f32) -> bool {
    (op - 0.42).abs() < 0.006
}

fn section_wants_translucent_pass(sec: &SectionDef) -> bool {
    sec.blend_mode == Some(2)
        || sec.kind == "alpha"
        || sec.opacity.is_some_and(leftover_default_translucent_opacity)
}

fn diffuse_rgba(sec: &SectionDef, mesh_dir: Option<&Path>) -> Option<Vec<u8>> {
    let dir = mesh_dir?;
    let diff = sec.textures.get("diffuse")?;
    crate::fmodel_char::decode_dds_rgba8(&dir.join("Textures").join(diff)).map(|d| d.rgba)
}

fn coverage_factor_from_rgba(rgba: &[u8]) -> Option<f32> {
    let mut vis: Vec<u8> = rgba
        .chunks_exact(4)
        .filter_map(|px| (px[3] > 16).then_some(px[3]))
        .collect();
    if vis.is_empty() {
        return None;
    }
    vis.sort_unstable();
    let median = vis[vis.len() / 2];
    crate::fmodel_char::sampled_alpha_is_coverage(median)
        .then(|| (median as f32 / 255.0).clamp(0.08, 0.92))
}

pub(crate) fn section_pass(sec: &SectionDef, mesh_dir: Option<&Path>) -> SectionPass {
    if sec.opacity_from_blend {
        if let Some(op) = sec.opacity {
            if op < 0.94 {
                return SectionPass::Factor(op.clamp(0.08, 0.92));
            }
        }
    }
    if let Some(rgba) = diffuse_rgba(sec, mesh_dir) {
        if crate::fmodel_char::diffuse_is_coverage_veil(&rgba) {
            if let Some(op) = sec.opacity.filter(|op| {
                *op < 0.94 && !leftover_default_translucent_opacity(*op)
            }) {
                return SectionPass::Factor(op.clamp(0.08, 0.92));
            }
            if let Some(op) = coverage_factor_from_rgba(&rgba) {
                return SectionPass::Factor(op);
            }
        } else if section_wants_translucent_pass(sec) {
            return SectionPass::Glass;
        }
    }
    if let Some(op) = sec.opacity {
        if leftover_default_translucent_opacity(op)
            || crate::fmodel_char::opacity_matches_native_wuwa_shading(op)
            || section_wants_translucent_pass(sec)
        {
            return SectionPass::Glass;
        }
        if op < 0.94 {
            return SectionPass::Factor(op.clamp(0.08, 0.92));
        }
    }
    if section_wants_translucent_pass(sec) {
        return SectionPass::Glass;
    }
    SectionPass::Opaque
}

pub(crate) fn section_draws_late(sec: &SectionDef, mesh_dir: Option<&Path>) -> bool {
    !matches!(section_pass(sec, mesh_dir), SectionPass::Opaque)
}

pub(crate) fn push_glass_or_opaque_draw(
    body_lines: &mut Vec<String>,
    indent: &str,
    shader_name: &str,
    index_count: usize,
    first_index: usize,
) {
    body_lines.push(format!("{indent}if $wai_glass == 1"));
    body_lines.push(format!("{indent}    run = {shader_name}"));
    body_lines.push(format!("{indent}else"));
    body_lines.push(format!(
        "{indent}    drawindexed = {index_count}, {first_index}, 0"
    ));
    body_lines.push(format!("{indent}endif"));
}

pub(crate) fn glass_shader_block(
    shader_name: &str,
    diffuse_res: &str,
    index_count: usize,
    first_index: usize,
) -> String {
    format!(
        "[{shader_name}]\n\
ps = Shaders/WaiGlass.hlsl\n\
ps-t100 = ref {diffuse_res}\n\
blend = ADD SRC_ALPHA INV_SRC_ALPHA\n\
depth_write_mask = ZERO\n\
depth_stencil_state_merge = true\n\
drawindexed = {index_count}, {first_index}, 0\n\
ps-t100 = null\n\n"
    )
}

pub(crate) fn factor_shader_block(
    shader_name: &str,
    opacity: f32,
    index_count: usize,
    first_index: usize,
) -> String {
    let op_s = fmt_fps(opacity as f64);
    format!(
        "[{shader_name}]\n\
blend = ADD BLEND_FACTOR INV_BLEND_FACTOR\n\
blend_factor[0] = {op_s}\n\
blend_factor[1] = {op_s}\n\
blend_factor[2] = {op_s}\n\
blend_factor[3] = 1\n\
depth_write_mask = ZERO\n\
depth_stencil_state_merge = true\n\
drawindexed = {index_count}, {first_index}, 0\n\n"
    )
}

pub(crate) fn route_primitives_to_host<'a>(
    primitives: &'a [SectionDef],
    host: &HostProfile,
    mesh_dir: Option<&Path>,
) -> BTreeMap<usize, Vec<&'a SectionDef>> {
    let mut by_kind: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut routed: BTreeMap<usize, Vec<&'a SectionDef>> = BTreeMap::new();
    for sec in &host.sections {
        by_kind.entry(sec.kind.as_str()).or_default().push(sec.section);
        routed.insert(sec.section, Vec::new());
    }
    let find_slot = |cands: &[&str]| -> Option<usize> {
        for k in cands {
            if let Some(list) = by_kind.get(k) {
                if let Some(&first) = list.first() {
                    return Some(first);
                }
            }
        }
        None
    };
    // Route translucent primitives to the body/outfit host section drawn latest in the frame
    // (`first_index` max) so every opaque body section writes depth & G-Buffer before outer veils.
    let alpha_slot = host
        .sections
        .iter()
        .filter(|s| matches!(s.kind.as_str(), "up" | "down" | "body" | "cloth"))
        .max_by_key(|s| s.first_index)
        .or_else(|| host.sections.iter().max_by_key(|s| s.first_index))
        .map(|s| s.section);

    let has_inner_fur = primitives.iter().any(|p| {
        let m = p.material.trim().to_ascii_lowercase();
        m.ends_with(" fur")
            && !crate::fmodel_char::is_fur_shell_material(&p.material)
            && p.kind != "fur"
    });
    let first_fur_sec = if has_inner_fur {
        primitives
            .iter()
            .find(|p| p.material.trim().to_ascii_lowercase().ends_with(" fur"))
            .map(|p| p.section)
    } else {
        None
    };

    for prim in primitives {
        let is_shell_fur = prim.kind == "fur"
            || crate::fmodel_char::is_fur_shell_material(&prim.material)
            || (first_fur_sec.is_some_and(|s| prim.section > s)
                && prim.material.trim().to_ascii_lowercase().ends_with(" fur")
                && prim.vertex_count > prim.index_count / 2);
        if is_shell_fur {
            continue;
        }
        let is_translucent = section_draws_late(prim, mesh_dir);
        let slot = if is_translucent && !matches!(prim.kind.as_str(), "hidden" | "star" | "fur") {
            alpha_slot.or_else(|| find_slot(&["down", "up", "body"]))
        } else {
            match prim.kind.as_str() {
                "hidden" | "star" | "fur" => None,
                "bangs" => find_slot(&["bangs", "hair"]),
                "hair" => find_slot(&["hair", "bangs"]),
                "face" => find_slot(&["face"]),
                "eye" => find_slot(&["eye"]),
                "down" => find_slot(&["down", "up"]),
                "cloth" => find_slot(&["body", "up", "down"]),
                "alpha" => alpha_slot.or_else(|| find_slot(&["down", "up", "body"])),
                _ => find_slot(&["up", "body", "down"]),
            }
        };
        if let Some(s) = slot {
            routed.get_mut(&s).unwrap().push(prim);
        }
    }
    for list in routed.values_mut() {
        list.sort_by_key(|p| u8::from(section_draws_late(p, mesh_dir)));
    }
    routed
}

fn mod_ini_head(
    mod_name: &str,
    target_vb0: &str,
    clip_name: &str,
    frames: usize,
    fps_str: &str,
    loop_flag: u8,
    cb_hash: &str,
) -> String {
    format!(
        "; ==============================================================================
; {mod_name} - 鳴潮全身動畫播放模組（純 DX11 渲染層骨骼緩衝區覆寫）
; TARGET_VB0 = {target_vb0}
; 本檔由 WuWaAnimationImporter 產生，請勿手改；重新烘焙會整份覆寫。
; 動畫：{clip_name}　幀數：{frames}　fps：{fps_str}
; F7 = 開關動畫／角色替換　F5 = 從頭播放　Alt+數字鍵盤 1–9 = 動作槽位　Alt+PgDn/PgUp = 下一個／上一個槽位　Alt+↑/↓ = 加減速　Ctrl+Alt+G = 水晶玻璃／不透明
; ==============================================================================

namespace = {mod_name}

[Constants]
global $body_anim_enabled = 1
global $hide_host = 0
global $host_vis = 0
global persist $wai_glass = 1
global $blend_weight = 1.0
global $override_count = 0
global $anim_frames = {frames}
global $anim_fps = {fps_str}
global $anim_loop = {loop_flag}
global $anim_start = 0
global $anim_base = 0
global $anim_speed = 1.0
global $anim_slot = 1
global $pose_actor = 0
global $place_right = 0.0
global $place_forward = 0.0
global $place_up = 0.0
global $place_yaw = 0.0
global $active_cb4_patched = 0
global $active_cb3_patched = 0
global $no_numpad = 0
global $expr_preset = 0
global $expr_blend = 0.0
global $expr_smile = 0.0
global $expr_eye = 0.0
global $expr_mouth = 0.0
global $expr_brow = 0.0
global $expr_gaze = 0.0
global $climax_auto_link = 0
global $climax_set = 1
global $climax_rate = 0.08
global $climax_thresh = 1.0
global $liquid_enabled = 0
global $liquid_mode = 0
global $liquid_test_time = -999.0

[KeyCycleExpression]
Key = CTRL ALT M
type = cycle
$expr_preset = 0, 1, 2, 3, 4, 5
run = CommandList_ApplyExprPreset

[KeyTestLiquid]
Key = CTRL ALT L
run = CommandList_TestLiquid

[CommandList_TestLiquid]
$liquid_enabled = 1
$liquid_test_time = time

[CommandList_ApplyExprPreset]
if $expr_preset == 0
    $expr_blend = 0.0
elif $expr_preset == 1
    $expr_blend = 0.85
    $expr_smile = 0.75
    $expr_eye = -0.35
    $expr_mouth = 0.05
    $expr_brow = 0.0
    $expr_gaze = 0.0
elif $expr_preset == 2
    $expr_blend = 0.90
    $expr_smile = 0.10
    $expr_eye = 0.38
    $expr_mouth = 0.18
    $expr_brow = -0.85
    $expr_gaze = 0.0
elif $expr_preset == 3
    $expr_blend = 0.90
    $expr_smile = 0.80
    $expr_eye = -0.75
    $expr_mouth = 0.35
    $expr_brow = -0.35
    $expr_gaze = 0.0
elif $expr_preset == 4
    $expr_blend = 0.95
    $expr_smile = 0.45
    $expr_eye = 0.58
    $expr_mouth = 0.75
    $expr_brow = -0.90
    $expr_gaze = 0.0
elif $expr_preset == 5
    $expr_blend = 0.90
    $expr_smile = 0.0
    $expr_eye = 0.15
    $expr_mouth = 0.12
    $expr_brow = 0.80
    $expr_gaze = 0.40
endif

[KeyToggleBodyAnim_F7]
Key = no_modifiers VK_F7
type = cycle
$body_anim_enabled = 0, 1

; Ctrl+Alt+Insert = 主控 4 段顯示切換（0=全部顯示 / 1=僅隱藏頭部 / 2=僅顯示陰莖 / 3=全部隱藏）
[KeyToggleHideHost]
Key = CTRL ALT VK_INSERT
type = cycle
$host_vis = 0, 1, 2, 3
run = CommandList_SyncHideHost

[KeyToggleWaiGlass]
Key = CTRL ALT G
type = cycle
$wai_glass = 0, 1

[CommandList_SyncHideHost]
if $host_vis == 3
    $hide_host = 1
else
    $hide_host = 0
endif

[KeyRestartBodyAnim_F5]
Key = no_modifiers VK_F5
run = CommandList_RestartBodyAnim

[CommandList_RestartBodyAnim]
$anim_base = 0
$anim_start = time

; 變速時先把已播放的幀數存進 $anim_base，畫面才不會跳
[KeySpeedUp]
Key = NO_CTRL ALT VK_UP
run = CommandList_SpeedUp

[KeySpeedDown]
Key = NO_CTRL ALT VK_DOWN
run = CommandList_SpeedDown

[CommandList_SpeedUp]
if $anim_speed < 1.95
    $anim_base = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    $anim_start = time
    $anim_speed = $anim_speed + 0.1
endif

[CommandList_SpeedDown]
if $anim_speed > 0.55
    $anim_base = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    $anim_start = time
    $anim_speed = $anim_speed - 0.1
endif

[ResourceActivePose]

[ResourcePatchedBoneRW]
type = RWBuffer
format = R32G32B32A32_FLOAT
array = 1024

[ResourceSavedAnchorsRW]
type = RWBuffer
format = R32G32B32A32_FLOAT
array = 48

[ResourcePatchedBoneCB4]
[ResourcePatchedBoneCB3]
[ResourceOrigCB4]
[ResourceOrigCB3]

[TextureOverride_MarkBoneDataCB]
hash = {cb_hash}
match_priority = 0
; 所有 WWMI 模組共用同一個標記值。用不同的值時，排序在後面的模組會蓋掉其他模組的標記，骨架就套不上。
filter_index = 3381.7777

"
    )
}

const MOD_INI_TAIL: &str = "[CommandList_ApplyBodyPose]
$active_cb4_patched = 0
$active_cb3_patched = 0
local $bak_x = x
local $bak_y = y
local $bak_y1 = y1
local $bak_z1 = z1
local $bak_w1 = w1
local $bak_x2 = x2
local $bak_y2 = y2
local $bak_z2 = z2
local $bak_w2 = w2
local $bak_x3 = x3
local $bak_y3 = y3
local $bak_z3 = z3
local $bak_w3 = w3
CheckTextureOverride = vs-cb3
CheckTextureOverride = vs-cb4

if vs-cb4 == 3381.7777
    ResourceOrigCB4 = ref vs-cb4
    cs-cb8 = ref vs-cb4
    cs-u0 = ref ResourcePatchedBoneRW
    cs-u1 = ref ResourceSavedAnchorsRW
    cs-t100 = ref ResourceActivePose
    x = $blend_weight
    y = $override_count
    y1 = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    z1 = $anim_frames
    w1 = $anim_loop
    x2 = 0 - $place_right
    y2 = $place_forward
    z2 = $place_up
    w2 = $place_yaw
    x3 = 0
    y3 = 0
    z3 = 0
    w3 = 0
; @ACTOR_PARAMS
    run = CustomShaderBodyPose
    ResourcePatchedBoneCB4 = copy ResourcePatchedBoneRW
    vs-cb4 = ref ResourcePatchedBoneCB4
    $active_cb4_patched = 1
endif

if vs-cb3 == 3381.7777
    ResourceOrigCB3 = ref vs-cb3
    cs-cb8 = ref vs-cb3
    cs-u0 = ref ResourcePatchedBoneRW
    cs-u1 = ref ResourceSavedAnchorsRW
    cs-t100 = ref ResourceActivePose
    x = $blend_weight
    y = $override_count
    y1 = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed
    z1 = $anim_frames
    w1 = $anim_loop
    x2 = 0 - $place_right
    y2 = $place_forward
    z2 = $place_up
    w2 = $place_yaw
    x3 = 0
    y3 = 0
    z3 = 0
    w3 = 0
; @ACTOR_PARAMS
    run = CustomShaderBodyPose
    ResourcePatchedBoneCB3 = copy ResourcePatchedBoneRW
    vs-cb3 = ref ResourcePatchedBoneCB3
    $active_cb3_patched = 1
endif

x = $bak_x
y = $bak_y
y1 = $bak_y1
z1 = $bak_z1
w1 = $bak_w1
x2 = $bak_x2
y2 = $bak_y2
z2 = $bak_z2
w2 = $bak_w2
x3 = $bak_x3
y3 = $bak_y3
z3 = $bak_z3
w3 = $bak_w3
cs-cb8 = null
cs-u0 = null
cs-u1 = null
cs-t100 = null

[CommandList_RestoreBodyCBs]
if $active_cb4_patched == 1
    vs-cb4 = ref ResourceOrigCB4
    $active_cb4_patched = 0
endif
if $active_cb3_patched == 1
    vs-cb3 = ref ResourceOrigCB3
    $active_cb3_patched = 0
endif

[CustomShaderBodyPose]
cs = Shaders/BodyPoseOverride.hlsl
vs = null
ps = null
hs = null
ds = null
gs = null
dispatch = 1, 1, 1
";

fn mod_ini_custom_mesh(blend_stride: usize) -> String {
    format!(
        "[ResourceBypassIB]
[ResourceBypassVB0]
[ResourceBypassVB1]
[ResourceBypassVB2]
[ResourceBypassVB3]
[ResourceBypassVB4]
[ResourceBypassVB6]

[ResourceCustomIndexBuffer]
type = Buffer
format = DXGI_FORMAT_R32_UINT
stride = 12
filename = Meshes/Index.buf

[ResourceCustomPositionBuffer]
type = Buffer
format = DXGI_FORMAT_R32G32B32_FLOAT
stride = 12
filename = Meshes/Position.buf

[ResourceCustomVectorBuffer]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_SNORM
stride = 8
filename = Meshes/Vector.buf

[ResourceCustomTexcoordBuffer]
type = Buffer
format = DXGI_FORMAT_R16G16_FLOAT
stride = 16
filename = Meshes/Texcoord.buf

[ResourceCustomColorBuffer]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_UNORM
stride = 4
filename = Meshes/Color.buf

[ResourceCustomBlendBuffer]
type = Buffer
format = DXGI_FORMAT_R8G8B8A8_UINT
stride = {blend_stride}
filename = Meshes/Blend.buf

[CommandList_OverrideCustomMesh]
ResourceBypassIB = ref ib
ResourceBypassVB0 = ref vb0
ResourceBypassVB1 = ref vb1
ResourceBypassVB2 = ref vb2
ResourceBypassVB3 = ref vb3
ResourceBypassVB4 = ref vb4
ResourceBypassVB6 = ref vb6
; @CUSTOM_FACE_MORPH
ib = ResourceCustomIndexBuffer
vb0 = ResourceCustomPositionBuffer
vb1 = ResourceCustomVectorBuffer
vb2 = ResourceCustomTexcoordBuffer
vb3 = ResourceCustomColorBuffer
vb4 = ResourceCustomBlendBuffer
vb6 = null

[CommandList_CleanupCustomMesh]
ib = ref ResourceBypassIB
vb0 = ref ResourceBypassVB0
vb1 = ref ResourceBypassVB1
vb2 = ref ResourceBypassVB2
vb3 = ref ResourceBypassVB3
vb4 = ref ResourceBypassVB4
vb6 = ref ResourceBypassVB6
ResourceBypassIB = null
ResourceBypassVB0 = null
ResourceBypassVB1 = null
ResourceBypassVB2 = null
ResourceBypassVB3 = null
ResourceBypassVB4 = null
ResourceBypassVB6 = null
run = RestoreInitialTextures

"
    )
}

pub struct BakedSlotMeta {
    pub frames: usize,
    pub fps: f64,
    pub loop_anim: bool,
    pub name: String,
}

pub(crate) fn morph_weights_bytes(clip: &Clip) -> Vec<u8> {
    let w = face_morph::build_gpu_morph_weights(
        clip,
        clip.frame_count,
        clip.fps,
        true,
        clip.gaze_yaw.as_deref(),
        clip.gentle_smile,
    );
    unsafe {
        std::slice::from_raw_parts(w.as_ptr() as *const u8, std::mem::size_of_val(w.as_slice()))
            .to_vec()
    }
}

fn slot_cycle_ini(order: &[usize]) -> String {
    let mut out = Vec::new();
    for (key, vk, step) in [("Next", "VK_NEXT", 1_isize), ("Prev", "VK_PRIOR", -1_isize)] {
        out.push(format!("[KeySlot{key}]"));
        out.push(format!("Key = NO_CTRL ALT {vk}"));
        out.push(format!("run = CommandList_Slot{key}"));
        out.push(String::new());
        out.push(format!("[CommandList_Slot{key}]"));
        out.push("local $cur = $anim_slot".to_string());
        let len = order.len() as isize;
        for (i, &slot) in order.iter().enumerate() {
            let next_idx = ((i as isize + step).rem_euclid(len)) as usize;
            out.push(format!("if $cur == {slot}"));
            out.push(format!("    run = CommandList_PlaySlot{}", order[next_idx]));
            out.push("endif".to_string());
        }
        out.push(String::new());
    }
    format!("{}\n", out.join("\n"))
}

pub fn bake_slots_to_mod(
    skeleton: &Skeleton,
    clips: &BTreeMap<usize, Clip>,
    mod_dir: &Path,
    cb_hash: &str,
    spring: bool,
    mod_name: &str,
    compact: bool,
    host_anim_enabled: bool,
) -> Result<BTreeMap<usize, BakedSlotMeta>> {
    bake_slots_to_mod_ext(
        skeleton,
        clips,
        mod_dir,
        cb_hash,
        spring,
        mod_name,
        compact,
        host_anim_enabled,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn bake_slots_to_mod_ext(
    skeleton: &Skeleton,
    clips: &BTreeMap<usize, Clip>,
    mod_dir: &Path,
    cb_hash: &str,
    spring: bool,
    mod_name: &str,
    compact: bool,
    host_anim_enabled: bool,
    bone_offsets: Option<&BTreeMap<String, [f64; 3]>>,
) -> Result<BTreeMap<usize, BakedSlotMeta>> {
    if clips.is_empty() || clips.keys().any(|&k| !(1..=MAX_SLOTS).contains(&k)) {
        bail!("槽位必須是 1–{MAX_SLOTS}，且至少要有一個");
    }

    let slot_list: Vec<(usize, &Clip)> = clips.iter().map(|(&k, v)| (k, v)).collect();
    let computed: Vec<(usize, Vec<Vec<Mat4>>, Clip)> = slot_list
        .par_iter()
        .map(|&(slot, clip)| {
            let skin = skeleton.skin_matrices_with_offsets(clip, spring, bone_offsets);
            let (skin_c, clip_c) = compact_skin_and_clip(skin, clip, compact);
            (slot, skin_c, clip_c)
        })
        .collect();

    let mut skin_by_slot: BTreeMap<usize, (Vec<Vec<Mat4>>, Clip)> = BTreeMap::new();
    for (slot, s, c) in computed {
        skin_by_slot.insert(slot, (s, c));
    }

    for sub in ["Buffers", "Meshes", "Textures"] {
        let p = mod_dir.join(sub);
        if p.is_dir() {
            fs::remove_dir_all(&p)?;
        }
    }
    write_atomic(
        &mod_dir.join("Shaders").join("BodyPoseOverride.hlsl"),
        embedded::body_pose_hlsl()?.as_bytes(),
    )?;
    write_atomic(
        &mod_dir.join("Shaders").join("WaiGlass.hlsl"),
        embedded::wai_glass_hlsl()?.as_bytes(),
    )?;

    let order: Vec<usize> = skin_by_slot.keys().copied().collect();
    let first = order[0];

    let (first_skin, first_clip) = &skin_by_slot[&first];
    let mut resource_names: Vec<String> = Vec::new();
    let mut has_main_morph = false;

    let mut ini = if !skeleton.custom_mesh {
        let all_vb0 = collect_vb0_hashes(&skeleton.vb0_hash, &[]);
        let primary_vb0 = all_vb0
            .first()
            .map(String::as_str)
            .unwrap_or(skeleton.vb0_hash.as_str());
        let mut s = mod_ini_head(
            mod_name,
            primary_vb0,
            &first_clip.name,
            first_clip.frame_count,
            &fmt_fps(first_clip.fps),
            u8::from(first_clip.loop_anim),
            cb_hash,
        );
        for sec in &skeleton.sections {
            let layout = section_layout(skeleton, sec)?;
            let payload = pack_section_with_clip(first_skin, Some(first_clip), &layout);
            let sid = sec.section;
            write_atomic(
                &mod_dir.join("Buffers").join(format!("Pose_Section{sid}.buf")),
                &payload,
            )?;
            let rname = format!("Section{sid}");
            resource_names.push(rname);
            let vis_lim = host_vis_limit_for_kind(&sec.kind);
            s.push_str(&format!(
                "[ResourcePose_Section{sid}]\ntype = StructuredBuffer\nstride = 80\nfilename = Buffers/Pose_Section{sid}.buf\n\n"
            ));
            for (vi, vb0_cur) in all_vb0.iter().enumerate() {
                let sec_tag = if vi == 0 {
                    format!("Section{sid}")
                } else {
                    format!("Section{sid}_Legacy{vi}")
                };
                s.push_str(&format!(
                    "; {mat}
[TextureOverride_Body_{sec_tag}]
hash = {vb0}
match_first_index = {fi}
match_index_count = {ic}
; 比其他模組先執行，讀到的才是遊戲原本的骨架
match_priority = -1
; @PARTNERS_FULL {sid}
if $host_vis >= {vis_lim} || $hide_host == 1
    handling = skip
else
    if $body_anim_enabled == 1
        $override_count = {cnt}
        ResourceActivePose = ref ResourcePose_Section{sid}
        run = CommandList_ApplyBodyPose
        post run = CommandList_RestoreBodyCBs
    endif
endif

",
                    mat = sec.material,
                    vb0 = vb0_cur,
                    fi = sec.first_index,
                    ic = sec.index_count,
                    cnt = layout.len()
                ));
            }
        }

        for (pid, prop) in skeleton.props.iter().enumerate() {
            let payload = pack_prop(skeleton, first_skin, prop);
            write_atomic(
                &mod_dir.join("Buffers").join(format!("Pose_Prop{pid}.buf")),
                &payload,
            )?;
            resource_names.push(format!("Prop{pid}"));
            s.push_str(&format!(
                "[ResourcePose_Prop{pid}]
type = StructuredBuffer
stride = 80
filename = Buffers/Pose_Prop{pid}.buf

; 掛件：{pname}（掛點 {socket}）
[TextureOverride_Body_Prop{pid}]
hash = {vb0}
if $host_vis >= 2 || $hide_host == 1
    handling = skip
else
    if $body_anim_enabled == 1
        $override_count = {cnt}
        ResourceActivePose = ref ResourcePose_Prop{pid}
        run = CommandList_ApplyBodyPose
        post run = CommandList_RestoreBodyCBs
    endif
endif

",
                pname = prop.name,
                socket = prop.socket_bone,
                vb0 = prop.vb0_hash,
                cnt = 1 + prop.bone_count
            ));
        }
        s.push_str(MOD_INI_TAIL);
        s
    } else {
        let mesh_dir = skeleton
            .mesh_dir
            .as_ref()
            .filter(|d| d.is_dir())
            .context("找不到自訂角色網格目錄")?;
        let host = load_host_profile(skeleton)?;
        let all_host_vb0 = collect_vb0_hashes(&host.vb0_hash, &host.legacy_vb0_hashes);
        let host_vb0 = all_host_vb0
            .first()
            .map(String::as_str)
            .unwrap_or(host.vb0_hash.as_str());
        let blend_stride = host.blend_stride;
        for sub in ["Buffers", "Meshes", "Textures"] {
            fs::create_dir_all(mod_dir.join(sub))?;
        }
        let phallus_only = extract_phallus_index_slices(skeleton, mesh_dir);
        if let Some((ref ext_idx, _)) = phallus_only {
            write_atomic(&mod_dir.join("Meshes").join("Index.buf"), ext_idx)?;
        } else {
            fs::copy(
                mesh_dir.join("Index.buf"),
                mod_dir.join("Meshes").join("Index.buf"),
            )?;
        }
        for buf_name in ["Position.buf", "Vector.buf"] {
            fs::copy(mesh_dir.join(buf_name), mod_dir.join("Meshes").join(buf_name))?;
        }
        copy_vertex_colors(skeleton, mesh_dir, &mod_dir.join("Meshes").join("Color.buf"))?;
        copy_texcoords(mesh_dir, &mod_dir.join("Meshes").join("Texcoord.buf"))?;
        let blend_src = if blend_stride == 8 {
            "Blend8.buf"
        } else {
            "Blend16.buf"
        };
        copy_blend(skeleton, mesh_dir, blend_src, &mod_dir.join("Meshes").join("Blend.buf"))?;

        let m_count = face_morph::write_augmented_morph_buffers(
            skeleton,
            mesh_dir,
            &mod_dir.join("Meshes").join("MorphIndices.buf"),
            &mod_dir.join("Meshes").join("MorphDeltas.buf"),
        )?;
        let mut head_text = mod_ini_head(
            mod_name,
            host_vb0,
            &first_clip.name,
            first_clip.frame_count,
            &fmt_fps(first_clip.fps),
            u8::from(first_clip.loop_anim),
            cb_hash,
        );
        let mut custom_mesh_text = mod_ini_custom_mesh(blend_stride);
        let mut face_morph_tail = String::new();

        if m_count > 0 {
            has_main_morph = true;
            write_atomic(
                &mod_dir.join("Shaders").join("FaceMorphOverride.hlsl"),
                embedded::face_morph_hlsl()?.as_bytes(),
            )?;
            let m_payload = morph_weights_bytes(first_clip);
            write_atomic(&mod_dir.join("Buffers").join("Morph_Main.buf"), &m_payload)?;
            let pos_floats = fs::metadata(mesh_dir.join("Position.buf"))?.len() / 4;
            let dispatch_groups = ((m_count + 63) / 64).max(64);
            head_text = head_text.replace(
                "global $pose_actor = 0",
                "global $pose_actor = 0\nglobal $custom_pos_inited = 0",
            );
            custom_mesh_text = custom_mesh_text.replace(
                "; @CUSTOM_FACE_MORPH",
                "if $custom_pos_inited == 0\n\
    ResourceCustomPosRW = copy ResourceCustomPositionBuffer\n\
    $custom_pos_inited = 1\n\
endif\n\
ResourceActiveMorph = ref ResourceMorph_Main\n\
run = CommandList_RunCustomFaceMorph",
            );
            face_morph_tail = format!(
                "\n[ResourceActiveMorph]\n\n\
[ResourceCustomBasePosFloat]\ntype = Buffer\nformat = DXGI_FORMAT_R32_FLOAT\nfilename = Meshes/Position.buf\n\n\
[ResourceCustomMorphIndices]\ntype = Buffer\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/MorphIndices.buf\n\n\
[ResourceCustomMorphDeltas]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Meshes/MorphDeltas.buf\n\n\
[ResourceCustomPosRW]\ntype = RWBuffer\nformat = R32_FLOAT\narray = {pos_floats}\n\n\
[ResourceMorph_Main]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Buffers/Morph_Main.buf\n\n\
[CommandList_RunCustomFaceMorph]\n\
local $bak_mz = z\nlocal $bak_my1 = y1\nlocal $bak_mz1 = z1\nlocal $bak_mw1 = w1\n\
local $bak_mx2 = x2\nlocal $bak_my2 = y2\nlocal $bak_mz2 = z2\nlocal $bak_mw2 = w2\n\
local $bak_mx3 = x3\nlocal $bak_my3 = y3\nlocal $bak_mz3 = z3\nlocal $bak_mw3 = w3\n\
z = {m_count}\n\
y1 = $anim_base + (time - $anim_start) * $anim_fps * $anim_speed\n\
z1 = $anim_frames\nw1 = $anim_loop\n\
x2 = $expr_blend\ny2 = $expr_smile\nz2 = $expr_eye\nw2 = $expr_mouth\n\
x3 = $expr_brow\ny3 = $expr_gaze\n\
z3 = $climax_set * $climax_auto_link\n\
w3 = ((time - $anim_start) * $anim_speed * $climax_rate) / $climax_thresh\n\
cs-u0 = ref ResourceCustomPosRW\n\
cs-t101 = ref ResourceCustomBasePosFloat\n\
cs-t102 = ref ResourceCustomMorphIndices\n\
cs-t103 = ref ResourceCustomMorphDeltas\n\
cs-t104 = ref ResourceActiveMorph\n\
run = CustomShaderFaceMorph\n\
cs-u0 = null\ncs-t101 = null\ncs-t102 = null\ncs-t103 = null\ncs-t104 = null\n\
z = $bak_mz\ny1 = $bak_my1\nz1 = $bak_mz1\nw1 = $bak_mw1\n\
x2 = $bak_mx2\ny2 = $bak_my2\nz2 = $bak_mz2\nw2 = $bak_mw2\n\
x3 = $bak_mx3\ny3 = $bak_my3\nz3 = $bak_mz3\nw3 = $bak_mw3\n\
ResourceCustomPositionBuffer = copy ResourceCustomPosRW\n\n\
[CustomShaderFaceMorph]\n\
cs = Shaders/FaceMorphOverride.hlsl\n\
vs = null\nps = null\nhs = null\nds = null\ngs = null\n\
dispatch = {dispatch_groups}, 1, 1\n"
            );
        }

        let routed = route_primitives_to_host(&skeleton.sections, &host, Some(mesh_dir));
        let mut ini_parts = vec![head_text, custom_mesh_text];
        let mut tex_res_map: HashMap<String, String> = HashMap::new();

        let mut ensure_tex_resource = |dds_name: &str, parts: &mut Vec<String>| -> Result<String> {
            if let Some(existing) = tex_res_map.get(dds_name) {
                return Ok(existing.clone());
            }
            let res_name = format!("ResourceCustomTex{}", tex_res_map.len());
            let src_dds = mesh_dir.join("Textures").join(dds_name);
            fs::copy(&src_dds, mod_dir.join("Textures").join(dds_name)).with_context(|| {
                format!("failed to copy texture {}", src_dds.display())
            })?;
            tex_res_map.insert(dds_name.to_string(), res_name.clone());
            parts.push(format!("[{res_name}]\nfilename = Textures/{dds_name}\n\n"));
            Ok(res_name)
        };

        let mut shared_skin_res = String::new();
        if let Some(shared_skin) = host.shared_textures.get("skin_ramp") {
            let mut skin_dds = if skeleton.shared_skin_dds.is_empty() {
                "_fallback_skin.dds".to_string()
            } else {
                skeleton.shared_skin_dds.clone()
            };
            if !mesh_dir.join("Textures").join(&skin_dds).is_file() {
                skin_dds = "_fallback_skin.dds".to_string();
            }
            shared_skin_res = ensure_tex_resource(&skin_dds, &mut ini_parts)?;
            ini_parts.push(format!(
                "[Filter_Shared_skin]\nmatch_format = {}\nmatch_dhash = {}\n\n",
                shared_skin.format, shared_skin.dhash
            ));
        }

        for hsec in &host.sections {
            for (ti, ht) in hsec.textures.iter().enumerate() {
                ini_parts.push(format!(
                    "[Filter_H{}_T{}_{}]\nmatch_format = {}\nmatch_dhash = {}\n\n",
                    hsec.section, ti, ht.role, ht.format, ht.dhash
                ));
            }
        }

        let mut prim_counts: HashMap<usize, usize> = HashMap::new();
        let mut prim_layouts: HashMap<usize, Vec<LayoutEntry>> = HashMap::new();
        for prims in routed.values() {
            for &prim in prims {
                let pid = prim.section;
                let layout = section_layout(skeleton, prim)?;
                let payload = pack_section_with_clip(first_skin, Some(first_clip), &layout);
                write_atomic(
                    &mod_dir.join("Buffers").join(format!("Pose_Section{pid}.buf")),
                    &payload,
                )?;
                prim_counts.insert(pid, layout.len());
                prim_layouts.insert(pid, layout);
                resource_names.push(format!("Section{pid}"));
                ini_parts.push(format!(
                    "[ResourcePose_Section{pid}]\ntype = StructuredBuffer\nstride = 80\nfilename = Buffers/Pose_Section{pid}.buf\n\n"
                ));
            }
        }

        let mut seen_hashes = HashSet::new();
        let mut skip_hashes = Vec::new();
        for h in host
            .skip_vb0_hashes
            .iter()
            .chain(host.props.iter().map(|p| &p.vb0_hash))
        {
            if seen_hashes.insert(h.clone()) {
                skip_hashes.push(h.clone());
            }
        }
        for (si, shash) in skip_hashes.iter().enumerate() {
            ini_parts.push(format!(
                "[TextureOverride_SkipHostAttachment{si}]\nhash = {shash}\nif $body_anim_enabled == 1 || $host_vis >= 2 || $hide_host == 1\n    handling = skip\nendif\n\n"
            ));
        }

        for hsec in &host.sections {
            let hs = hsec.section;
            let prims = &routed[&hs];
            // An imported look cannot follow the game's own motion. With "keep the game's own
            // motion" the original character therefore stays on screen, the spawned characters
            // are drawn right away, and F7 swaps in the imported look.
            let native_block = if host_anim_enabled {
                String::new()
            } else {
                format!(
                    "; @PARTNERS_FULL {hs}\n\
if $body_anim_enabled == 0\n\
    if $host_vis >= {} || $hide_host == 1\n\
        handling = skip\n\
    endif\n\
; @ALTERNATE_SKIP\n\
endif\n",
                    host_vis_limit_for_kind(&hsec.kind)
                )
            };
            if prims.is_empty() {
                for (vi, h_vb0) in all_host_vb0.iter().enumerate() {
                    let htag = if vi == 0 {
                        format!("HostSection{hs}")
                    } else {
                        format!("HostSection{hs}_Legacy{vi}")
                    };
                    ini_parts.push(format!(
                        "; Host Section {hs}: {} (hidden)\n\
[TextureOverride_Body_{htag}]\n\
hash = {h_vb0}\n\
match_first_index = {}\n\
match_index_count = {}\n\
match_priority = -1\n\
{native_block}\
if $body_anim_enabled == 1\n\
    handling = skip\n\
{}\
endif\n\n",
                        hsec.material,
                        hsec.first_index,
                        hsec.index_count,
                        if host_anim_enabled { format!("; @PARTNERS_FULL {hs}\n") } else { String::new() }
                    ));
                }
                continue;
            }
            let mats_joined: Vec<&str> = prims.iter().map(|p| p.material.as_str()).collect();
            let mut body_lines = vec![
                "if $body_anim_enabled == 1".to_string(),
                "    handling = skip".to_string(),
                "    run = SnapshotInitialTextures".to_string(),
                "    run = CommandList_OverrideCustomMesh".to_string(),
            ];
            if !shared_skin_res.is_empty() {
                body_lines.push(format!("    ps-t[Filter_Shared_skin] = ref {shared_skin_res}"));
            }
            body_lines.push("; @PRIMARY_BEGIN".to_string());
            for &prim in prims {
                let pid = prim.section;
                let base_vis_lim = host_vis_limit_for_kind(&prim.kind);
                let phallus_slice = phallus_only
                    .as_ref()
                    .and_then(|(_, pmap)| pmap.get(&pid).copied());
                let vis_lim = if phallus_only.is_some() {
                    if phallus_slice.is_some() {
                        3
                    } else {
                        base_vis_lim.min(2)
                    }
                } else {
                    base_vis_lim
                };
                body_lines.push(format!("    ; Draw {} ({})", prim.material, prim.kind));
                body_lines.push(format!("    if $host_vis < {vis_lim}"));
                for (ti, ht) in hsec.textures.iter().enumerate() {
                    let role = &ht.role;
                    let mut dds_name = prim
                        .textures
                        .get(role)
                        .cloned()
                        .unwrap_or_else(|| format!("_fallback_{role}.dds"));
                    if !mesh_dir.join("Textures").join(&dds_name).is_file() {
                        dds_name = format!("_fallback_{role}.dds");
                    }
                    let res_name = ensure_tex_resource(&dds_name, &mut ini_parts)?;
                    body_lines.push(format!("        ps-t[Filter_H{hs}_T{ti}_{role}] = ref {res_name}"));
                }
                body_lines.push(format!("        $override_count = {}", prim_counts[&pid]));
                body_lines.push(format!("        ResourceActivePose = ref ResourcePose_Section{pid}"));
                body_lines.push("        run = CommandList_ApplyBodyPose".to_string());
                let pass = section_pass(prim, Some(mesh_dir));
                let mut diffuse_dds = prim
                    .textures
                    .get("diffuse")
                    .cloned()
                    .unwrap_or_else(|| "_fallback_diffuse.dds".to_string());
                if !mesh_dir.join("Textures").join(&diffuse_dds).is_file() {
                    diffuse_dds = "_fallback_diffuse.dds".to_string();
                }
                let diffuse_res = ensure_tex_resource(&diffuse_dds, &mut ini_parts)?;
                if let Some((p_fidx, p_icnt)) = phallus_slice {
                    body_lines.push("        if $host_vis == 2".to_string());
                    body_lines.push(format!("            drawindexed = {p_icnt}, {p_fidx}, 0"));
                    body_lines.push("        else".to_string());
                    match pass {
                        SectionPass::Glass => {
                            ini_parts.push(glass_shader_block(
                                &format!("CustomShader_WaiGlass_Sec{pid}"),
                                &diffuse_res,
                                prim.index_count,
                                prim.first_index,
                            ));
                            push_glass_or_opaque_draw(
                                &mut body_lines,
                                "            ",
                                &format!("CustomShader_WaiGlass_Sec{pid}"),
                                prim.index_count,
                                prim.first_index,
                            );
                        }
                        SectionPass::Factor(op) => {
                            ini_parts.push(factor_shader_block(
                                &format!("CustomShader_WaiAlpha_Sec{pid}"),
                                op,
                                prim.index_count,
                                prim.first_index,
                            ));
                            body_lines.push(format!("            run = CustomShader_WaiAlpha_Sec{pid}"));
                        }
                        SectionPass::Opaque => {
                            body_lines.push(format!(
                                "            drawindexed = {}, {}, 0",
                                prim.index_count, prim.first_index
                            ));
                        }
                    }
                    body_lines.push("        endif".to_string());
                } else {
                    match pass {
                        SectionPass::Glass => {
                            ini_parts.push(glass_shader_block(
                                &format!("CustomShader_WaiGlass_Sec{pid}"),
                                &diffuse_res,
                                prim.index_count,
                                prim.first_index,
                            ));
                            push_glass_or_opaque_draw(
                                &mut body_lines,
                                "        ",
                                &format!("CustomShader_WaiGlass_Sec{pid}"),
                                prim.index_count,
                                prim.first_index,
                            );
                        }
                        SectionPass::Factor(op) => {
                            ini_parts.push(factor_shader_block(
                                &format!("CustomShader_WaiAlpha_Sec{pid}"),
                                op,
                                prim.index_count,
                                prim.first_index,
                            ));
                            body_lines.push(format!("        run = CustomShader_WaiAlpha_Sec{pid}"));
                        }
                        SectionPass::Opaque => {
                            body_lines.push(format!(
                                "        drawindexed = {}, {}, 0",
                                prim.index_count, prim.first_index
                            ));
                        }
                    }
                }
                body_lines.push("        run = CommandList_RestoreBodyCBs".to_string());
                body_lines.push("    endif".to_string());
            }
            body_lines.push("; @PRIMARY_END".to_string());
            if host_anim_enabled {
                body_lines.push(format!("; @PARTNERS_INNER {hs}"));
            }
            body_lines.push("    run = CommandList_CleanupCustomMesh".to_string());
            body_lines.push("endif\n\n".to_string());
            let shared_body = body_lines.join("\n");
            let mats_comment = mats_joined.join(", ");
            for (vi, h_vb0) in all_host_vb0.iter().enumerate() {
                let htag = if vi == 0 {
                    format!("HostSection{hs}")
                } else {
                    format!("HostSection{hs}_Legacy{vi}")
                };
                let lines = [
                    format!("; Host Section {hs}: {} -> {mats_comment}", hsec.material),
                    format!("[TextureOverride_Body_{htag}]"),
                    format!("hash = {h_vb0}"),
                    format!("match_first_index = {}", hsec.first_index),
                    format!("match_index_count = {}", hsec.index_count),
                    format!("match_priority = -1\n{}", native_block.trim_end()).trim_end().to_string(),
                    shared_body.clone(),
                ];
                ini_parts.push(lines.join("\n"));
            }
        }
        ini_parts.push(MOD_INI_TAIL.to_string());
        if !face_morph_tail.is_empty() {
            ini_parts.push(face_morph_tail);
        }
        ini_parts.concat()
    };

    let mut baked_meta = BTreeMap::new();
    baked_meta.insert(
        first,
        BakedSlotMeta {
            frames: first_clip.frame_count,
            fps: first_clip.fps,
            loop_anim: first_clip.loop_anim,
            name: first_clip.name.clone(),
        },
    );

    if order.len() > 1 {
        let mut layouts_cache: HashMap<usize, Vec<LayoutEntry>> = HashMap::new();
        for sec in &skeleton.sections {
            layouts_cache.insert(sec.section, section_layout(skeleton, sec)?);
        }

        for &slot in &order[1..] {
            let (slot_skin, slot_clip) = &skin_by_slot[&slot];
            baked_meta.insert(
                slot,
                BakedSlotMeta {
                    frames: slot_clip.frame_count,
                    fps: slot_clip.fps,
                    loop_anim: slot_clip.loop_anim,
                    name: slot_clip.name.clone(),
                },
            );
            for rname in &resource_names {
                if let Some(sid_str) = rname.strip_prefix("Section") {
                    let sid: usize = sid_str.parse()?;
                    let layout = &layouts_cache[&sid];
                    let payload = pack_section_with_clip(slot_skin, Some(slot_clip), layout);
                    write_atomic(
                        &mod_dir
                            .join("Buffers")
                            .join(format!("Pose_{rname}_S{slot}.buf")),
                        &payload,
                    )?;
                } else if let Some(pid_str) = rname.strip_prefix("Prop") {
                    let pid: usize = pid_str.parse()?;
                    let payload = pack_prop(skeleton, slot_skin, &skeleton.props[pid]);
                    write_atomic(
                        &mod_dir
                            .join("Buffers")
                            .join(format!("Pose_{rname}_S{slot}.buf")),
                        &payload,
                    )?;
                }
            }
            if has_main_morph {
                let m_payload = morph_weights_bytes(slot_clip);
                write_atomic(
                    &mod_dir.join("Buffers").join(format!("Morph_Main_S{slot}.buf")),
                    &m_payload,
                )?;
            }
        }

        let re_pose = regex::Regex::new(r"(?m)^([ \t]*)ResourceActivePose = ref ResourcePose_(\w+)$")?;
        ini = re_pose
            .replace_all(&ini, |caps: &regex::Captures| {
                let indent = &caps[1];
                let rname = &caps[2];
                let mut lines = vec![caps[0].to_string()];
                for &slot in &order[1..] {
                    lines.push(format!("{indent}if $anim_slot == {slot}"));
                    lines.push(format!("{indent}    ResourceActivePose = ref ResourcePose_{rname}_S{slot}"));
                    lines.push(format!("{indent}endif"));
                }
                lines.join("\n")
            })
            .into_owned();

        if has_main_morph {
            let re_morph = regex::Regex::new(r"(?m)^([ \t]*)ResourceActiveMorph = ref ResourceMorph_Main$")?;
            ini = re_morph
                .replace_all(&ini, |caps: &regex::Captures| {
                    let indent = &caps[1];
                    let mut lines = vec![caps[0].to_string()];
                    for &slot in &order[1..] {
                        lines.push(format!("{indent}if $anim_slot == {slot}"));
                        lines.push(format!("{indent}    ResourceActiveMorph = ref ResourceMorph_Main_S{slot}"));
                        lines.push(format!("{indent}endif"));
                    }
                    lines.join("\n")
                })
                .into_owned();
        }
    }

    let mut extra = String::new();
    for &slot in &order[1..] {
        for rname in &resource_names {
            extra.push_str(&format!(
                "[ResourcePose_{rname}_S{slot}]\ntype = StructuredBuffer\nstride = 80\nfilename = Buffers/Pose_{rname}_S{slot}.buf\n\n"
            ));
        }
        if has_main_morph {
            extra.push_str(&format!(
                "[ResourceMorph_Main_S{slot}]\ntype = Buffer\nformat = DXGI_FORMAT_R32G32B32A32_FLOAT\nfilename = Buffers/Morph_Main_S{slot}.buf\n\n"
            ));
        }
    }

    for &slot in &order {
        let meta = &baked_meta[&slot];
        let fps_s = fmt_fps(meta.fps);
        let loop_i = u8::from(meta.loop_anim);
        if host_anim_enabled {
            extra.push_str(&format!(
                "[KeySlot{slot}]
Key = ALT VK_NUMPAD{slot}
run = CommandList_Slot{slot}

[KeySlot{slot}_NoNumpad]
Key = CTRL ALT {slot}
run = CommandList_NoNumpadSlot{slot}

[CommandList_NoNumpadSlot{slot}]
if $no_numpad == 1
    run = CommandList_Slot{slot}
endif

; 槽位 {slot}：{}（正在播這個槽位時再按一次 = 停止，回到遊戲原本的樣子）
[CommandList_Slot{slot}]
if $anim_slot == {slot} && $body_anim_enabled == 1
    $body_anim_enabled = 0
else
    run = CommandList_PlaySlot{slot}
endif

[CommandList_PlaySlot{slot}]
$body_anim_enabled = 1
$anim_slot = {slot}
$anim_frames = {}
$anim_fps = {fps_s}
$anim_loop = {loop_i}
$anim_base = 0
$anim_start = time

",
                meta.name, meta.frames
            ));
        } else {
            extra.push_str(&format!(
                "[KeySlot{slot}]
Key = ALT VK_NUMPAD{slot}
run = CommandList_Slot{slot}

[KeySlot{slot}_NoNumpad]
Key = CTRL ALT {slot}
run = CommandList_NoNumpadSlot{slot}

[CommandList_NoNumpadSlot{slot}]
if $no_numpad == 1
    run = CommandList_Slot{slot}
endif

; 槽位 {slot}：{}（主控維持遊戲原動作，僅切換生成／同框角色的動作槽位）
[CommandList_Slot{slot}]
run = CommandList_PlaySlot{slot}

[CommandList_PlaySlot{slot}]
$anim_slot = {slot}
$anim_frames = {}
$anim_fps = {fps_s}
$anim_loop = {loop_i}
$anim_base = 0
$anim_start = time

",
                meta.name, meta.frames
            ));
        }
    }
    extra.push_str(&slot_cycle_ini(&order));

    ini = ini.replace("global $anim_slot = 1", &format!("global $anim_slot = {first}"));
    if !host_anim_enabled {
        ini = ini.replace("global $body_anim_enabled = 1", "global $body_anim_enabled = 0");
    }
    let full_ini = format!("{STAGE_FORMAT_PREFIX}{STAGE_FORMAT}\n{ini}\n{extra}");
    write_atomic(&mod_dir.join("mod.ini"), full_ini.as_bytes())?;
    Ok(baked_meta)
}

/// Red, green and blue that Blender gives to geometry without vertex colours. Parts that a mod
/// author added (bodies under removed clothes, mostly) often still have it. No game model uses
/// it, and the game reads outline width and shading from these values.
const UNPAINTED: [u8; 3] = [255, 128, 128];
/// Colour of ordinary skin and clothes in the game's models.
const PLAIN_COLOR: [u8; 4] = [0, 90, 0, 255];

/// Gives unpainted vertices the typical colour of the painted ones in the same part, and
/// converts legacy 1.0 magenta skin-mask vertex colours (`R >= 180, B >= 180`, used by 1.0 body
/// templates such as Encore/Verina and community nude bases) into the 4.0 host body convention
/// `[0, G, 0, 255]` so skin does not blow out into fullbright white bloom on 4.0 host shaders.
fn repair_vertex_colors(colors: &mut [u8], indices: &[u32], sections: &[SectionDef]) -> usize {
    let mut repaired = 0;
    for sec in sections {
        let is_body_like = !matches!(
            sec.kind.as_str(),
            "face" | "eye" | "hair" | "bangs" | "star" | "hidden" | "fur"
        );
        let end = (sec.first_index + sec.index_count).min(indices.len());
        let mut verts: Vec<usize> = indices[sec.first_index.min(end)..end]
            .iter()
            .map(|&v| v as usize)
            .filter(|&v| v * 4 + 4 <= colors.len())
            .collect();
        verts.sort_unstable();
        verts.dedup();
        if is_body_like {
            for &v in &verts {
                let c = &mut colors[v * 4..v * 4 + 4];
                if c[0..3] != UNPAINTED && c[0] >= 180 && c[2] >= 180 && c[1] <= 175 {
                    let g = c[1].clamp(55, 110);
                    c.copy_from_slice(&[0, g, 0, 255]);
                    repaired += 1;
                }
            }
        }
        let (bare, painted): (Vec<usize>, Vec<usize>) =
            verts.into_iter().partition(|&v| colors[v * 4..v * 4 + 3] == UNPAINTED);
        if bare.is_empty() {
            continue;
        }
        let mut fill = PLAIN_COLOR;
        if !painted.is_empty() {
            for (c, f) in fill.iter_mut().enumerate() {
                let mut vals: Vec<u8> = painted.iter().map(|&v| colors[v * 4 + c]).collect();
                vals.sort_unstable();
                *f = vals[vals.len() / 2];
            }
        }
        for &v in &bare {
            colors[v * 4..v * 4 + 4].copy_from_slice(&fill);
        }
        repaired += bare.len();
    }
    repaired
}

/// Copies Color.buf into the stage. The repair happens here rather than while importing, so
/// characters that were imported earlier only have to be applied again.
pub(crate) fn copy_vertex_colors(skeleton: &Skeleton, mesh_dir: &Path, dst: &Path) -> Result<()> {
    let mut colors = fs::read(mesh_dir.join("Color.buf"))?;
    let indices: Vec<u32> = fs::read(mesh_dir.join("Index.buf"))?
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let repaired = repair_vertex_colors(&mut colors, &indices, &skeleton.sections);
    if repaired > 0 {
        crate::diag::info("STAGE", &format!("gave {repaired} unpainted vertices a normal colour"));
    }
    write_atomic(dst, &colors)
}

/// Replaces texture coordinates that are not numbers with 0; returns how many there were.
/// The values are 16-bit floats, where an exponent of all ones means infinity or NaN.
fn repair_texcoords(uv: &mut [u8]) -> usize {
    let mut repaired = 0;
    for v in uv.chunks_exact_mut(2) {
        if v[1] & 0x7C == 0x7C {
            v.copy_from_slice(&[0, 0]);
            repaired += 1;
        }
    }
    repaired
}

/// Copies Texcoord.buf into the stage. Geometry that a mod author added can have NaN in the
/// second UV set (the outline direction, where 0 means "along the normal"). The male Rover's
/// shaders drop every triangle that touches such a vertex, so the whole body vanishes.
pub(crate) fn copy_texcoords(mesh_dir: &Path, dst: &Path) -> Result<()> {
    let mut uv = fs::read(mesh_dir.join("Texcoord.buf"))?;
    let repaired = repair_texcoords(&mut uv);
    if repaired > 0 {
        crate::diag::info("STAGE", &format!("replaced {repaired} invalid texture coordinates"));
    }
    write_atomic(dst, &uv)
}

/// How far above and below the ankle joint (cm) an added leg goes over from calf to foot.
const ANKLE_BLEND_CM: f32 = 3.0;

/// Lets the end of an added leg follow the foot. Authors who put a bare leg into a shoe often
/// bind all of it to the calf, so its end pokes out of the shoe as soon as the ankle bends.
/// `added` tells which vertices a mod author added; everything else keeps its weights.
fn bind_leg_ends_to_feet(
    blend: &mut [u8],
    stride: usize,
    positions: &[[f32; 3]],
    indices: &[u32],
    added: &dyn Fn(usize) -> bool,
    skeleton: &Skeleton,
) -> usize {
    let half = stride / 2;
    let mut done = HashSet::new();
    let mut changed = 0;
    for sec in &skeleton.sections {
        let bones: HashMap<u8, usize> = sec
            .local_to_skeleton
            .iter()
            .filter_map(|(k, &v)| Some((k.parse::<u8>().ok()?, v)))
            .collect();
        let feet: Vec<(u8, [f32; 3])> = bones
            .iter()
            .filter(|(_, &b)| matches!(skeleton.names[b].as_str(), "Bip001LFoot" | "Bip001RFoot"))
            .map(|(&l, &b)| (l, [0, 1, 2].map(|r| skeleton.bind[b][r][3] as f32)))
            .collect();
        if feet.is_empty() {
            continue;
        }
        let end = (sec.first_index + sec.index_count).min(indices.len());
        for &v in &indices[sec.first_index.min(end)..end] {
            let v = v as usize;
            if v >= positions.len() || (v + 1) * stride > blend.len() || !added(v) || !done.insert(v) {
                continue;
            }
            let p = positions[v];
            let side = |f: &[f32; 3]| (f[0] - p[0]).hypot(f[1] - p[1]);
            let Some(&(foot, joint)) = feet.iter().min_by(|a, b| side(&a.1).total_cmp(&side(&b.1))) else {
                continue;
            };
            let t = ((joint[2] + ANKLE_BLEND_CM - p[2]) / (2.0 * ANKLE_BLEND_CM)).clamp(0.0, 1.0);
            let share = (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8;
            let (ids, weights) = blend[v * stride..(v + 1) * stride].split_at_mut(half);
            let only_calf = ids.iter().zip(weights.iter()).filter(|(_, &w)| w > 0).all(|(i, _)| {
                bones.get(i).is_some_and(|&b| skeleton.names[b].contains("Calf"))
            });
            let Some(free) = weights.iter().position(|&w| w == 0) else { continue };
            if share == 0 || !only_calf || side(&joint) > 12.0 {
                continue;
            }
            let keep = 255 - share as u32;
            for w in weights.iter_mut() {
                *w = (*w as u32 * keep / 255) as u8;
            }
            let rest = keep - weights.iter().map(|&w| w as u32).sum::<u32>();
            if let Some(w) = weights.iter_mut().max_by_key(|w| **w) {
                *w += rest as u8;
            }
            // With nothing left for the calf the rounding rest is 0, so this slot is still free.
            ids[free] = foot;
            weights[free] = share;
            changed += 1;
        }
    }
    changed
}

#[inline]
fn smoothstep_thigh(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Surgically tapers overly long `Bip001Pelvis` weight tails along the upper femur cylinder
/// (`t` in `-0.02..0.48`, tight radius `<= 0.34 * femur_len`) so deep hip flexion eliminates the
/// anterior inguinal LBS collapse notch and posterior gluteal-fold spike without altering the
/// buttock contour, central vulva/perineum, mid/lower thigh, or original `Thigh/ThighTwist` ratios.
fn taper_upper_thigh_pelvis_tail(
    blend: &mut [u8],
    stride: usize,
    positions: &[[f32; 3]],
    indices: &[u32],
    skeleton: &Skeleton,
) -> usize {
    if !skeleton.custom_mesh || !matches!(stride, 8 | 16) || positions.is_empty() {
        return 0;
    }
    let Some(&pelv_g) = skeleton.index.get("Bip001Pelvis") else {
        return 0;
    };
    let half = stride / 2;
    let nv = positions.len().min(blend.len() / stride);

    // Detect bind-pose forward Y sign (+1 or -1) from Foot -> Toe0.
    let fwd_y_sign = if let (Some(&ft), Some(&to)) = (
        skeleton.index.get("Bip001LFoot"),
        skeleton.index.get("Bip001LToe0"),
    ) {
        if skeleton.bind[to][1][3] >= skeleton.bind[ft][1][3] {
            1.0_f64
        } else {
            -1.0_f64
        }
    } else {
        1.0_f64
    };

    let mut changed = 0usize;
    let mut seen_sec_v = vec![false; nv];

    for sec in &skeleton.sections {
        if matches!(
            sec.kind.as_str(),
            "hair" | "bangs" | "face" | "eye" | "star" | "fur" | "hidden"
        ) {
            continue;
        }
        let end = (sec.first_index + sec.index_count).min(indices.len());
        if sec.first_index >= end {
            continue;
        }
        let l2s: HashMap<u8, usize> = sec
            .local_to_skeleton
            .iter()
            .filter_map(|(k, &v)| Some((k.parse::<u8>().ok()?, v)))
            .collect();
        if !l2s.values().any(|&g| g == pelv_g) {
            continue;
        }

        let mut sec_verts: Vec<usize> = Vec::new();
        for &raw_vi in &indices[sec.first_index..end] {
            let vi = raw_vi as usize;
            if vi < nv && !seen_sec_v[vi] {
                seen_sec_v[vi] = true;
                sec_verts.push(vi);
            }
        }
        for &vi in &sec_verts {
            seen_sec_v[vi] = false;
        }

        for (side, sign) in [("L", 1.0_f64), ("R", -1.0_f64)] {
            let (Some(&th_g), Some(&ca_g)) = (
                skeleton.index.get(&format!("Bip001{side}Thigh")),
                skeleton.index.get(&format!("Bip001{side}Calf")),
            ) else {
                continue;
            };
            let mut thigh_fam: HashSet<usize> = HashSet::from([th_g]);
            for suffix in ["ThighTwist", "ThighTwist1", "ThighTwist2"] {
                if let Some(&g) = skeleton.index.get(&format!("Bip001{side}{suffix}")) {
                    thigh_fam.insert(g);
                }
            }
            if !l2s.values().any(|g| thigh_fam.contains(g)) {
                continue;
            }

            let hip_p = [
                skeleton.bind[th_g][0][3],
                skeleton.bind[th_g][1][3],
                skeleton.bind[th_g][2][3],
            ];
            let knee_p = [
                skeleton.bind[ca_g][0][3],
                skeleton.bind[ca_g][1][3],
                skeleton.bind[ca_g][2][3],
            ];
            let seg = [
                knee_p[0] - hip_p[0],
                knee_p[1] - hip_p[1],
                knee_p[2] - hip_p[2],
            ];
            let seg_l2 = seg[0] * seg[0] + seg[1] * seg[1] + seg[2] * seg[2];
            if seg_l2 < 64.0 {
                continue;
            }
            let seg_len = seg_l2.sqrt();
            let hip_x = hip_p[0].abs().max(4.0);

            for &vi in &sec_verts {
                let p = [
                    positions[vi][0] as f64,
                    positions[vi][1] as f64,
                    positions[vi][2] as f64,
                ];
                let sx = p[0] * sign;
                if sx < 0.42 * hip_x {
                    continue;
                }
                let rel = [p[0] - hip_p[0], p[1] - hip_p[1], p[2] - hip_p[2]];
                let t = (rel[0] * seg[0] + rel[1] * seg[1] + rel[2] * seg[2]) / seg_l2;
                if !(-0.02..=0.48).contains(&t) {
                    continue;
                }
                let proj = [
                    rel[0] - t * seg[0],
                    rel[1] - t * seg[1],
                    rel[2] - t * seg[2],
                ];
                let rad = (proj[0] * proj[0] + proj[1] * proj[1] + proj[2] * proj[2]).sqrt();
                if rad > 0.34 * seg_len {
                    continue;
                }
                let ant_off = (p[1] - (hip_p[1] + t * seg[1])) * fwd_y_sign;
                if ant_off < -0.26 * seg_len {
                    continue;
                }

                let bo = vi * stride;
                let mut w_pelv = 0.0_f64;
                let mut w_th = 0.0_f64;
                let mut w_tot = 0.0_f64;
                for k in 0..half {
                    let wt = blend[bo + half + k] as f64;
                    if wt <= 0.0 {
                        continue;
                    }
                    w_tot += wt;
                    if let Some(&g) = l2s.get(&blend[bo + k]) {
                        if g == pelv_g {
                            w_pelv += wt;
                        } else if thigh_fam.contains(&g) {
                            w_th += wt;
                        }
                    }
                }
                if w_pelv <= 0.0 || w_th <= 0.0 || (w_pelv + w_th) < 0.90 * w_tot {
                    continue;
                }

                let lat_f = smoothstep_thigh(0.42 * hip_x, 0.72 * hip_x, sx);
                let ant_blend = smoothstep_thigh(-1.5, 1.5, ant_off);
                let t_start = 0.14 * (1.0 - ant_blend);
                let t_end = 0.28 * (1.0 - ant_blend) + 0.14 * ant_blend;
                let ax_f = smoothstep_thigh(t_start, t_end, t);
                let cap_pelv = (w_pelv + w_th) * (1.0 - lat_f * ax_f);
                if cap_pelv >= w_pelv - 0.5 {
                    continue;
                }

                let new_pelv = cap_pelv;
                let scale_th = ((w_pelv + w_th) - new_pelv) / w_th;
                let mut new_w = [0.0_f64; 8];
                let mut new_l = [0u8; 8];
                let mut sum_w = 0.0_f64;
                for k in 0..half {
                    let loc = blend[bo + k];
                    let wt = blend[bo + half + k] as f64;
                    if wt <= 0.0 {
                        continue;
                    }
                    let fw = match l2s.get(&loc) {
                        Some(&g) if g == pelv_g => new_pelv * (wt / w_pelv),
                        Some(&g) if thigh_fam.contains(&g) => wt * scale_th,
                        _ => wt,
                    };
                    new_l[k] = loc;
                    new_w[k] = fw;
                    sum_w += fw;
                }
                if sum_w <= 1e-6 {
                    continue;
                }
                let mut q_w = [0i32; 8];
                let mut q_sum = 0i32;
                let mut max_slot = 0usize;
                for k in 0..half {
                    let qv = ((new_w[k] / sum_w) * 255.0).round() as i32;
                    q_w[k] = qv;
                    q_sum += qv;
                    if qv > q_w[max_slot] {
                        max_slot = k;
                    }
                }
                q_w[max_slot] += 255 - q_sum;
                for k in 0..half {
                    let fw = q_w[k].clamp(0, 255) as u8;
                    blend[bo + k] = if fw > 0 { new_l[k] } else { 0 };
                    blend[bo + half + k] = fw;
                }
                changed += 1;
            }
        }
    }
    changed
}

/// Copies the bone weights into the stage.
pub(crate) fn copy_blend(skeleton: &Skeleton, mesh_dir: &Path, src: &str, dst: &Path) -> Result<()> {
    let mut blend = fs::read(mesh_dir.join(src))?;
    let colors = fs::read(mesh_dir.join("Color.buf"))?;
    let added = |v: usize| colors.get(v * 4..v * 4 + 3).is_some_and(|c| c == UNPAINTED);
    let need_geom = skeleton.custom_mesh || (0..colors.len() / 4).any(added);
    if need_geom {
        let floats = |name: &str| -> Result<Vec<[u8; 4]>> {
            Ok(fs::read(mesh_dir.join(name))?.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect())
        };
        let positions: Vec<[f32; 3]> = floats("Position.buf")?
            .chunks_exact(3)
            .map(|c| [f32::from_le_bytes(c[0]), f32::from_le_bytes(c[1]), f32::from_le_bytes(c[2])])
            .collect();
        let indices: Vec<u32> = floats("Index.buf")?.into_iter().map(u32::from_le_bytes).collect();
        let stride = blend.len() / positions.len().max(1);
        if matches!(stride, 8 | 16) {
            if (0..colors.len() / 4).any(added) {
                let n = bind_leg_ends_to_feet(&mut blend, stride, &positions, &indices, &added, skeleton);
                if n > 0 {
                    crate::diag::info("STAGE", &format!("bound {n} leg vertices to the feet"));
                }
            }
            let nt = taper_upper_thigh_pelvis_tail(&mut blend, stride, &positions, &indices, skeleton);
            if nt > 0 {
                crate::diag::info(
                    "STAGE",
                    &format!("smoothed upper-thigh pelvis crease on {nt} vertices"),
                );
            }
        }
    }
    write_atomic(dst, &blend)
}

const STAGE_FORMAT_PREFIX: &str = "; WAI STAGE FORMAT ";

/// Raise this whenever the generated stage changes in a way players need: stages in the game
/// folder keep their old files until they are applied again, so the program then asks for it.
/// Format 1 is everything up to 1.2.8, which wrote no number.
pub const STAGE_FORMAT: u32 = 4;

/// The format of a stage in the game folder, read from its mod.ini.
pub fn stage_format_of(mod_ini: &str) -> u32 {
    mod_ini
        .lines()
        .take(5)
        .find_map(|l| l.strip_prefix(STAGE_FORMAT_PREFIX)?.trim().parse().ok())
        .unwrap_or(1)
}

#[cfg(test)]
mod marker_tests {
    use super::*;

    /// WWMI mods all tag the game's bone buffer with this value. 3DMigoto keeps only one tag per
    /// buffer, so any other value makes this stage or the other mods lose their skeleton.
    #[test]
    fn added_geometry_gets_the_colour_of_its_part() {
        let sec = |first_index: usize, index_count: usize| -> SectionDef {
            serde_json::from_value(serde_json::json!({
                "section": 0, "material": "m", "first_index": first_index,
                "index_count": index_count, "local_to_skeleton": {}
            }))
            .unwrap()
        };
        let mut c = vec![
            0, 70, 0, 255, 0, 80, 0, 255, 0, 90, 0, 250, // painted
            255, 128, 128, 102, 255, 128, 128, 128, // added, same part
            255, 128, 128, 255, // a part with nothing painted
            255, 0, 0, 255, // a face colour that only looks similar
            255, 89, 255, 77, // 1.0 legacy magenta skin-mask vertex colour on body
        ];
        let n = repair_vertex_colors(
            &mut c,
            &[0, 1, 2, 2, 3, 4, 5, 5, 5, 6, 6, 6, 7, 7, 7],
            &[sec(0, 6), sec(6, 3), sec(9, 3), sec(12, 3)],
        );
        assert_eq!(n, 4);
        assert_eq!(c[..12], [0, 70, 0, 255, 0, 80, 0, 255, 0, 90, 0, 250]);
        assert_eq!(c[12..20], [0, 80, 0, 255, 0, 80, 0, 255]);
        assert_eq!(c[20..24], PLAIN_COLOR);
        assert_eq!(c[24..28], [255, 0, 0, 255]);
        assert_eq!(c[28..32], [0, 89, 0, 255]);
    }

    #[test]
    fn invalid_texture_coordinates_become_zero() {
        // 1.0, -0.5, NaN as written by the exporter, infinity, the largest valid value
        let mut uv = [0x00, 0x3C, 0x00, 0xB8, 0xFF, 0xFF, 0x00, 0x7C, 0xFF, 0x7B];
        assert_eq!(repair_texcoords(&mut uv), 2);
        assert_eq!(uv, [0x00, 0x3C, 0x00, 0xB8, 0, 0, 0, 0, 0xFF, 0x7B]);
    }

    #[test]
    fn added_leg_ends_follow_the_foot() {
        let mut sk = crate::skeleton::Skeleton::load_builtin("rover_male").unwrap();
        let bone = |n: &str| sk.names.iter().position(|x| x == n).unwrap();
        let (calf, foot) = (bone("Bip001LCalf"), bone("Bip001LFoot"));
        let j: [f32; 3] = [0, 1, 2].map(|r| sk.bind[foot][r][3] as f32);
        let mut sec = sk.sections[0].clone();
        (sec.first_index, sec.index_count) = (0, 6);
        sec.local_to_skeleton = [("0".to_string(), calf), ("1".to_string(), foot)].into();
        sk.sections = vec![sec];
        let at = |dz: f32| [j[0], j[1], j[2] + dz];
        // high on the calf, at the joint, inside the shoe, the same but not added by the author,
        // already on the foot, and another leg end
        let pos = [at(10.0), at(0.0), at(-5.0), at(-5.0), at(-5.0), at(-9.0)];
        let mut b = Vec::new();
        for v in 0..6u8 {
            b.extend([(v == 4) as u8, 0, 0, 0, 255, 0, 0, 0]);
        }
        let old = b.clone();
        assert_eq!(bind_leg_ends_to_feet(&mut b, 8, &pos, &[0, 1, 2, 3, 4, 5], &|v| v != 3, &sk), 3);
        assert_eq!(b[..8], old[..8]);
        assert_eq!(b[24..40], old[24..40]);
        assert_eq!(b[8..16], [0, 1, 0, 0, 127, 128, 0, 0]);
        assert_eq!(b[16..24], [0, 1, 0, 0, 0, 255, 0, 0]);
        assert!(b.chunks_exact(8).all(|c| c[4..].iter().map(|&w| w as u32).sum::<u32>() == 255));
    }

    #[test]
    fn bone_buffer_marker_is_the_one_every_wwmi_mod_uses() {
        let source = include_str!("bake.rs").split("mod marker_tests").next().unwrap();
        assert_eq!(source.matches("3381.7777").count(), 3);
        assert_eq!(MOD_INI_TAIL.matches("== 3381.7777").count(), 2);
        assert_eq!(source.matches("match_priority = -1").count(), 3);
    }

    #[test]
    fn rover_male_40_host_carries_new_and_legacy_vb0_hashes() {
        let h1 = load_host_by_id("rover_male", None).unwrap();
        assert_eq!(h1.vb0_hash, "15397a17");
        assert!(h1.legacy_vb0_hashes.contains(&"3b64306a".to_string()));

        let h2 = load_host_by_id("rover_male_skin2", None).unwrap();
        assert_eq!(h2.vb0_hash, "c6d7293e");
        assert!(h2.legacy_vb0_hashes.contains(&"c8bde3d3".to_string()));

        let upgraded = collect_vb0_hashes("b7b6abd9", &[]);
        assert_eq!(upgraded, vec!["06fb2903".to_string(), "b7b6abd9".to_string()]);
    }

    #[test]
    fn translucent_primitives_route_to_last_body_section_after_opaque_draws() {
        let host = load_host_by_id("rover_male", None).unwrap();
        let mk_sec = |section: usize, kind: &str, mat: &str, opacity: Option<f32>| -> SectionDef {
            SectionDef {
                section,
                kind: kind.to_string(),
                auto_kind: None,
                material: mat.to_string(),
                blend_mode: Some(if opacity.is_some() { 2 } else { 0 }),
                opacity,
                opacity_from_blend: false,
                first_index: section * 300,
                index_count: 300,
                vertex_count: 100,
                ue4_base_index: None,
                ue4_bone_map: Vec::new(),
                local_to_skeleton: BTreeMap::new(),
                textures: HashMap::new(),
            }
        };
        let prims = vec![
            mk_sec(0, "alpha", "Component 7 veil", Some(0.35)),
            mk_sec(1, "down", "Component 3 legs", None),
            mk_sec(2, "up", "Component 2 torso", None),
        ];
        let routed = route_primitives_to_host(&prims, &host, None);
        // On `rover_male`, Section 3 (`down`, first_index 88566) is the latest body section;
        // opaque `legs` must draw BEFORE translucent `veil` inside Section 3!
        let sec3: Vec<usize> = routed[&3].iter().map(|p| p.section).collect();
        assert_eq!(sec3, vec![1, 0]);
        let sec2: Vec<usize> = routed[&2].iter().map(|p| p.section).collect();
        assert_eq!(sec2, vec![2]);
    }

    #[test]
    fn crystal_sections_use_glass_pass_instead_of_flat_forty_percent() {
        let tmp = std::env::temp_dir().join(format!("wai_glass_pass_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("Textures")).unwrap();
        crate::fmodel_char::write_dds_rgba8(
            &tmp.join("Textures").join("crystal.dds"),
            8,
            8,
            &[190, 196, 220, 102].repeat(64),
            true,
        )
        .unwrap();
        crate::fmodel_char::write_dds_rgba8(
            &tmp.join("Textures").join("veil.dds"),
            8,
            8,
            &[190, 150, 130, 40].repeat(64),
            true,
        )
        .unwrap();

        let crystal = SectionDef {
            section: 0,
            kind: "alpha".into(),
            auto_kind: None,
            material: "MI_CrystalDown".into(),
            blend_mode: Some(2),
            opacity: Some(0.42),
            opacity_from_blend: false,
            first_index: 0,
            index_count: 3,
            vertex_count: 3,
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: BTreeMap::new(),
            textures: HashMap::from([("diffuse".into(), "crystal.dds".into())]),
        };
        let veil = SectionDef {
            textures: HashMap::from([("diffuse".into(), "veil.dds".into())]),
            opacity: Some(40.0 / 255.0),
            material: "transparentveil".into(),
            ..crystal.clone()
        };
        let authored = SectionDef {
            opacity: Some(0.4),
            opacity_from_blend: true,
            ..crystal.clone()
        };

        assert_eq!(section_pass(&crystal, Some(&tmp)), SectionPass::Glass);
        assert!(matches!(section_pass(&veil, Some(&tmp)), SectionPass::Factor(_)));
        assert_eq!(section_pass(&authored, Some(&tmp)), SectionPass::Factor(0.4));
        let already_imported = SectionDef {
            opacity: Some(102.0 / 255.0),
            blend_mode: Some(1),
            material: "MI_CrystalDown".into(),
            ..crystal.clone()
        };
        assert_eq!(section_pass(&already_imported, Some(&tmp)), SectionPass::Glass);
        let glass = glass_shader_block("CustomShader_WaiGlass_Sec0", "ResourceDiff", 3, 0);
        assert!(glass.contains("blend = ADD SRC_ALPHA INV_SRC_ALPHA"), "{glass}");
        assert!(glass.contains("ps = Shaders/WaiGlass.hlsl"), "{glass}");
        assert!(!glass.contains("BLEND_FACTOR"), "{glass}");
        let mut toggle = Vec::new();
        push_glass_or_opaque_draw(&mut toggle, "", "CustomShader_WaiGlass_Sec0", 3, 0);
        let toggle = toggle.join("\n");
        assert!(toggle.contains("if $wai_glass == 1"), "{toggle}");
        assert!(toggle.contains("run = CustomShader_WaiGlass_Sec0"), "{toggle}");
        assert!(toggle.contains("drawindexed = 3, 0, 0"), "{toggle}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn phallus_index_slice_isolates_only_phallus_weighted_triangles() {
        let mut sk = Skeleton::load_builtin("rover_male").unwrap();
        let dih_idx = sk.names.len();
        sk.names.push("Bip001DihBase".to_string());
        sk.index.insert("Bip001DihBase".to_string(), dih_idx);
        let thigh_idx = *sk.index.get("Bip001LThigh").expect("Bip001LThigh in rover_male");
        sk.custom_mesh = true;
        sk.sections = vec![SectionDef {
            section: 0,
            kind: "down".to_string(),
            auto_kind: None,
            material: "RyuBody".to_string(),
            blend_mode: None,
            opacity: None,
            opacity_from_blend: false,
            first_index: 0,
            index_count: 6,
            vertex_count: 6,
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: BTreeMap::from([
                ("0".to_string(), thigh_idx),
                ("1".to_string(), dih_idx),
            ]),
            textures: HashMap::new(),
        }];

        let tmp = std::env::temp_dir().join(format!("wai_phallus_slice_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // 6 vertices: 0..3 weighted to thigh (local bone 0), 3..6 weighted to dih (local bone 1)
        let mut blend = Vec::new();
        for v in 0..6 {
            let b = if v < 3 { 0u8 } else { 1u8 };
            blend.extend_from_slice(&[b, 0, 0, 0, 255, 0, 0, 0]);
        }
        fs::write(tmp.join("Blend.buf"), &blend).unwrap();
        let mut idx_raw = Vec::new();
        for idx in [0u32, 1, 2, 3, 4, 5] {
            idx_raw.extend_from_slice(&idx.to_le_bytes());
        }
        fs::write(tmp.join("Index.buf"), &idx_raw).unwrap();

        let (merged_idx, slices) = extract_phallus_index_slices(&sk, &tmp).expect("phallus slice");
        let _ = fs::remove_dir_all(&tmp);

        assert_eq!(slices.get(&0), Some(&(6, 3)), "only the 2nd triangle (3 indices) belongs to phallus");
        assert_eq!(merged_idx.len(), (6 + 3) * 4);
    }

    #[test]
    fn upper_thigh_pelvis_tail_taper_spares_buttock_vulva_and_mid_thigh() {
        let mut sk = Skeleton::load_builtin("yangyang").unwrap();
        sk.custom_mesh = true;
        let pelv_i = sk.index["Bip001Pelvis"];
        let lth_i = sk.index["Bip001LThigh"];
        let ltw_i = sk.index["Bip001LThighTwist"];
        let lca_i = sk.index["Bip001LCalf"];

        let hip = [
            sk.bind[lth_i][0][3] as f32,
            sk.bind[lth_i][1][3] as f32,
            sk.bind[lth_i][2][3] as f32,
        ];
        let seg_z = (sk.bind[lth_i][2][3] - sk.bind[lca_i][2][3]) as f32;
        let fwd_sign = if sk.bind[sk.index["Bip001LToe0"]][1][3] >= sk.bind[sk.index["Bip001LFoot"]][1][3] {
            1.0_f32
        } else {
            -1.0_f32
        };

        // v0: anterior upper-thigh crease (t=0.12, ant_off=+3cm) -> Pelvis should drop strongly
        // v1: posterior buttock (t=0.10, ant_off=-10cm) -> untouched
        // v2: medial vulva/crotch (x=0.1*hip_x) -> untouched
        // v3: mid-thigh (t=0.55) -> untouched
        let positions = [
            [hip[0] * 1.0, hip[1] + 3.0 * fwd_sign, hip[2] - 0.12 * seg_z],
            [hip[0] * 1.0, hip[1] - 10.0 * fwd_sign, hip[2] - 0.10 * seg_z],
            [hip[0] * 0.1, hip[1] + 1.0 * fwd_sign, hip[2] - 0.15 * seg_z],
            [hip[0] * 1.0, hip[1] + 2.0 * fwd_sign, hip[2] - 0.55 * seg_z],
        ];
        sk.sections = vec![SectionDef {
            section: 0,
            kind: "down".to_string(),
            auto_kind: None,
            material: "nude".to_string(),
            blend_mode: None,
            opacity: None,
            opacity_from_blend: false,
            first_index: 0,
            index_count: 6,
            vertex_count: 4,
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: BTreeMap::from([
                ("0".to_string(), pelv_i),
                ("1".to_string(), ltw_i),
            ]),
            textures: HashMap::new(),
        }];

        let mut blend = Vec::new();
        for _ in 0..4 {
            blend.extend_from_slice(&[0, 1, 0, 0, 150, 105, 0, 0]);
        }
        let indices = [0u32, 1, 2, 1, 2, 3];
        let changed = taper_upper_thigh_pelvis_tail(&mut blend, 8, &positions, &indices, &sk);
        assert_eq!(changed, 1, "only anterior upper-thigh vertex v0 should be tapered");
        assert!(blend[4] < 60, "v0 Pelvis weight should drop well below 60, got {}", blend[4]);
        assert_eq!(blend[8 + 4], 150, "buttock v1 must stay untouched");
        assert_eq!(blend[16 + 4], 150, "medial vulva v2 must stay untouched");
        assert_eq!(blend[24 + 4], 150, "mid-thigh v3 must stay untouched");
    }
}

use crate::bake::write_atomic;
use crate::math::{mat4_trans, vec3_norm, vec3_sub, Vec3};
use crate::physics;
use crate::skeleton::{Clip, Skeleton};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::fs;
use std::path::Path;

pub const GPU_MORPH_FLOATS: usize = 20;
pub const PELVIC_SPREAD_CHANNEL: &str = "V_Spread";

pub const MORPH_CHANNELS: [&str; 16] = [
    "A",
    "I",
    "U",
    "E",
    "O",
    "M_Smile_L",
    "M_Smile_R",
    "M_Laugh",
    "E_Close",
    "E_Smile_L",
    "E_Smile_R",
    "B_Happy",
    "B_Sad",
    "B_Anger",
    "Pupil_L",
    "Pupil_R",
];
pub const NUM_CHANNELS: usize = MORPH_CHANNELS.len();

pub fn channel_index(name: &str) -> Option<usize> {
    MORPH_CHANNELS.iter().position(|&c| c == name)
}

pub fn map_vmd_morph_name(raw_name: &str) -> &'static [(&'static str, f32)] {
    let key = raw_name.trim();
    match key {
        "あ" => &[("A", 1.0)],
        "あ２" | "あ2" => &[("A", 0.85)],
        "い" => &[("I", 1.0)],
        "う" => &[("U", 1.0)],
        "え" => &[("E", 1.0)],
        "お" => &[("O", 1.0)],
        "ワ" => &[("M_Laugh", 1.0)],
        "ω" => &[("M_Smile_L", 0.7), ("M_Smile_R", 0.7)],
        "にやり" => &[("M_Smile_L", 0.9), ("M_Smile_R", 0.9)],
        "にやり２" => &[("M_Smile_L", 1.0), ("M_Smile_R", 1.0)],
        "にっこり" => &[("M_Smile_L", 0.8), ("M_Smile_R", 0.8), ("B_Happy", 0.6)],
        "口角上げ" => &[("M_Smile_L", 0.9), ("M_Smile_R", 0.9)],
        "微笑" => &[("M_Smile_L", 0.65), ("M_Smile_R", 0.65)],
        "まばたき" => &[("E_Close", 1.0)],
        "笑い" => &[
            ("E_Smile_L", 1.0),
            ("E_Smile_R", 1.0),
            ("M_Smile_L", 0.35),
            ("M_Smile_R", 0.35),
        ],
        "なごみ" => &[("E_Smile_L", 0.8), ("E_Smile_R", 0.8)],
        "ウィンク" | "ウィンク２" => &[("E_Smile_L", 1.0)],
        "ウィンク右" | "ｳｨﾝｸ右" | "ウィンク２右" => &[("E_Smile_R", 1.0)],
        "にこり" => &[("B_Happy", 1.0)],
        "上" => &[("B_Happy", 0.6)],
        "困る" => &[("B_Sad", 1.0)],
        "真面目" => &[("B_Anger", 0.45)],
        "怒り" => &[("B_Anger", 1.0)],
        _ => match key.to_lowercase().as_str() {
            "blink" => &[("E_Close", 1.0)],
            "a" | "aa" => &[("A", 1.0)],
            "i" | "ih" => &[("I", 1.0)],
            "u" | "ou" => &[("U", 1.0)],
            "e" | "ee" => &[("E", 1.0)],
            "o" | "oh" => &[("O", 1.0)],
            "joy" => &[
                ("E_Smile_L", 0.9),
                ("E_Smile_R", 0.9),
                ("M_Smile_L", 0.7),
                ("M_Smile_R", 0.7),
            ],
            "happy" => &[
                ("E_Smile_L", 0.8),
                ("E_Smile_R", 0.8),
                ("M_Smile_L", 0.7),
                ("M_Smile_R", 0.7),
            ],
            "fun" => &[("M_Smile_L", 0.8), ("M_Smile_R", 0.8), ("B_Happy", 0.6)],
            "sorrow" => &[("B_Sad", 1.0)],
            "angry" => &[("B_Anger", 1.0)],
            _ => &[],
        },
    }
}

pub fn has_morph_buffers(mesh_dir: Option<&Path>) -> bool {
    let Some(dir) = mesh_dir else {
        return false;
    };
    dir.join("MorphIndices.buf").is_file() && dir.join("MorphDeltas.buf").is_file()
}

pub fn morph_vertex_count(mesh_dir: Option<&Path>) -> usize {
    if !has_morph_buffers(mesh_dir) {
        return 0;
    }
    let dir = mesh_dir.unwrap();
    let len = std::fs::metadata(dir.join("MorphIndices.buf"))
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    len / 4
}

pub fn build_morph_weights(
    clip: &Clip,
    frame_count: usize,
    fps: f64,
    auto_blink: bool,
    gaze_yaw_deg: Option<&[f32]>,
    gentle_smile: f32,
) -> Vec<[f32; NUM_CHANNELS]> {
    let f_cnt = frame_count.max(1);
    let mut weights = vec![[0.0_f32; NUM_CHANNELS]; f_cnt];

    for (ch_name, seq) in &clip.morphs {
        let Some(ci) = channel_index(ch_name) else {
            continue;
        };
        if seq.len() == f_cnt {
            for (f, &v) in seq.iter().enumerate() {
                weights[f][ci] = v.clamp(0.0, 1.0);
            }
        } else if !seq.is_empty() {
            let last = (seq.len() - 1) as f64;
            for f in 0..f_cnt {
                let x = if f_cnt > 1 {
                    (f as f64) * last / ((f_cnt - 1) as f64)
                } else {
                    0.0
                };
                let lo = (x.floor() as usize).min(seq.len() - 1);
                let hi = (lo + 1).min(seq.len() - 1);
                let frac = (x - lo as f64) as f32;
                let v = seq[lo] * (1.0 - frac) + seq[hi] * frac;
                weights[f][ci] = v.clamp(0.0, 1.0);
            }
        }
    }

    let c_e_close = 8;
    let c_e_smile_l = 9;
    let c_e_smile_r = 10;
    let c_m_smile_l = 5;
    let c_m_smile_r = 6;
    let c_pupil_l = 14;
    let c_pupil_r = 15;

    let mut max_eye_activity = 0.0_f32;
    for row in &weights {
        let act = row[c_e_close] + row[c_e_smile_l] + row[c_e_smile_r];
        if act > max_eye_activity {
            max_eye_activity = act;
        }
    }

    if auto_blink && max_eye_activity < 0.05 && f_cnt >= fps.max(10.0) as usize {
        let eff_fps = fps.max(1.0);
        let period = 3.8_f64;
        let dur = 0.16_f64;
        let t_end = (f_cnt as f64 - 2.0) / eff_fps;
        for f in 0..f_cnt {
            let t = f as f64 / eff_fps;
            let phase = (t + 1.4).rem_euclid(period);
            if phase < dur && t > 0.2 && t < t_end {
                let val = 0.5 * (1.0 - (2.0 * PI * phase / dur).cos());
                weights[f][c_e_close] = val as f32;
            }
        }
    }

    if gentle_smile > 0.0 {
        for row in &mut weights {
            row[c_m_smile_l] = row[c_m_smile_l].max(gentle_smile);
            row[c_m_smile_r] = row[c_m_smile_r].max(gentle_smile);
        }
    }

    if let Some(g) = gaze_yaw_deg {
        if g.len() == f_cnt {
            for (f, &yaw) in g.iter().enumerate() {
                let norm_g = (yaw / 18.0).clamp(-1.0, 1.0);
                weights[f][c_pupil_l] = weights[f][c_pupil_l].max(norm_g.clamp(0.0, 1.0));
                weights[f][c_pupil_r] = weights[f][c_pupil_r].max((-norm_g).clamp(0.0, 1.0));
            }
        }
    }

    for row in &mut weights {
        let eye_smile = 0.5 * (row[c_e_smile_l] + row[c_e_smile_r]);
        let factor = (1.0 - eye_smile * 1.2).clamp(0.0, 1.0);
        row[c_e_close] *= factor;
        for v in row.iter_mut() {
            *v = v.clamp(0.0, 1.0);
        }
    }

    weights
}

pub fn build_gpu_morph_weights(
    clip: &Clip,
    frame_count: usize,
    fps: f64,
    auto_blink: bool,
    gaze_yaw_deg: Option<&[f32]>,
    gentle_smile: f32,
) -> Vec<[f32; GPU_MORPH_FLOATS]> {
    let base = build_morph_weights(clip, frame_count, fps, auto_blink, gaze_yaw_deg, gentle_smile);
    let f_cnt = base.len();
    let mut out = vec![[0.0_f32; GPU_MORPH_FLOATS]; f_cnt];
    for (f, row) in base.into_iter().enumerate() {
        out[f][..NUM_CHANNELS].copy_from_slice(&row);
    }
    if let Some(seq) = clip.morphs.get(PELVIC_SPREAD_CHANNEL) {
        if seq.len() == f_cnt {
            for (f, &v) in seq.iter().enumerate() {
                out[f][16] = v.clamp(0.0, 1.15);
            }
        } else if !seq.is_empty() {
            let last = (seq.len() - 1) as f64;
            for f in 0..f_cnt {
                let x = if f_cnt > 1 {
                    (f as f64) * last / ((f_cnt - 1) as f64)
                } else {
                    0.0
                };
                let lo = (x.floor() as usize).min(seq.len() - 1);
                let hi = (lo + 1).min(seq.len() - 1);
                let frac = (x - lo as f64) as f32;
                let v = seq[lo] * (1.0 - frac) + seq[hi] * frac;
                out[f][16] = v.clamp(0.0, 1.15);
            }
        }
    }
    out
}

pub fn is_female_skeleton_for_pelvic_morph(sk: &Skeleton) -> bool {
    if sk.index.contains_key("Bip001DihBase") {
        return false;
    }
    if sk.names.iter().any(|n| physics::spring_kind(n) == Some("chest")) {
        return true;
    }
    let mesh_id = sk
        .mesh_dir
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    const MALE_PREFIXES: &[&str] = &[
        "rover_male",
        "playermale",
        "jiyan",
        "kakaluo",
        "calcharo",
        "lingyang",
        "yuanwu",
        "motefei",
        "mortefi",
        "qiushui",
        "aalto",
        "xiangliyao",
        "bulante",
        "brant",
        "qiuyuan",
        "geshulin",
        "scar",
        "christoforo",
    ];
    if MALE_PREFIXES.iter().any(|p| mesh_id.starts_with(p)) {
        return false;
    }
    sk.index.contains_key("Bip001Pelvis")
        && sk.index.contains_key("Bip001LThigh")
        && sk.index.contains_key("Bip001RThigh")
}

/// Scale-invariant anatomical vulva/pelvic entrance detector in bind space (`cm`), returning
/// `(bind_entrance_cm, hip_scale_s)` across all female body heights (`FemaleS`..`FemaleXL`).
pub fn detect_female_vulva_bind_center(sk: &Skeleton, mesh_dir: &Path) -> Option<(Vec3, f64)> {
    let &pelvis_idx = sk.index.get("Bip001Pelvis")?;
    let pos_raw = fs::read(mesh_dir.join("Position.buf")).ok()?;
    let total_v = pos_raw.len() / 12;
    if total_v < 64 {
        return None;
    }
    let pv = mat4_trans(&sk.bind[pelvis_idx]);
    let (hips, hw) = match (sk.index.get("Bip001LThigh"), sk.index.get("Bip001RThigh")) {
        (Some(&li), Some(&ri)) => {
            let lt = mat4_trans(&sk.bind[li]);
            let rt = mat4_trans(&sk.bind[ri]);
            let h = [
                0.5 * (lt[0] + rt[0]),
                0.5 * (lt[1] + rt[1]),
                0.5 * (lt[2] + rt[2]),
            ];
            let w = vec3_norm(vec3_sub(rt, lt)).max(8.0);
            (h, w)
        }
        _ => (pv, 14.0),
    };
    let s = (hw / 14.0).clamp(0.65, 1.80);

    let mut zs = Vec::new();
    let mut ys = Vec::new();
    for v in 0..total_v {
        let o = v * 12;
        let px = f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64;
        let py = f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()) as f64;
        let pz = f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()) as f64;
        if (px - hips[0]).abs() <= 0.95 * s
            && (py - hips[1]) >= -2.8 * s
            && (py - hips[1]) <= 3.5 * s
            && (pz - hips[2]) >= -9.6 * s
            && (pz - hips[2]) <= -2.0 * s
        {
            zs.push(pz);
            ys.push(py);
        }
    }
    if zs.len() < 12 {
        return None;
    }
    zs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let z_ent = zs[(zs.len() * 20) / 100];
    let y_ant = ys[(ys.len() * 72) / 100];
    Some(([hips[0], y_ant + 0.95 * s, z_ent + 0.45 * s], s))
}

fn is_core_pelvic_body_bone(sk: &Skeleton, bi: usize) -> bool {
    let Some(name) = sk.names.get(bi) else {
        return false;
    };
    let lc = name.to_ascii_lowercase();
    if lc.contains("piao")
        || lc.contains("skirt")
        || lc.contains("ribbon")
        || lc.contains("cloak")
        || lc.contains("tail")
        || lc.contains("hair")
        || lc.contains("prop")
        || lc.contains("weapon")
    {
        return false;
    }
    if matches!(
        name.as_str(),
        "Bip001" | "Bip001Pelvis" | "Bip001Spine" | "Bip001LThigh" | "Bip001RThigh"
    ) {
        return true;
    }
    if lc.contains("thigh") || lc.contains("pelvis") || lc.contains("butt") || lc.contains("groin") || lc.contains("pussy") || lc.contains("vag") || lc.contains("labia") {
        return true;
    }
    let p = *sk.parents.get(bi).unwrap_or(&-1);
    if p >= 0 {
        if let Some(pname) = sk.names.get(p as usize) {
            if matches!(
                pname.as_str(),
                "Bip001Pelvis" | "Bip001LThigh" | "Bip001RThigh"
            ) {
                return true;
            }
        }
    }
    false
}

/// Writes `MorphIndices.buf` and `MorphDeltas.buf` into the baked mod directory, automatically
/// augmenting any female character's morph buffers with universal anatomical vulva/labia parting
/// deltas stored in `.w` of channels `0..3` (zero impact on the 16 facial channels).
pub fn write_augmented_morph_buffers(
    sk: &Skeleton,
    mesh_dir: &Path,
    dst_indices: &Path,
    dst_deltas: &Path,
) -> Result<usize> {
    let mut indices_u32: Vec<u32> = Vec::new();
    let mut deltas_f32: Vec<f32> = Vec::new();
    let mut idx_lookup: HashMap<u32, usize> = HashMap::new();

    if has_morph_buffers(Some(mesh_dir)) {
        let raw_i = fs::read(mesh_dir.join("MorphIndices.buf"))?;
        let raw_d = fs::read(mesh_dir.join("MorphDeltas.buf"))?;
        let m_cnt = raw_i.len() / 4;
        if raw_d.len() >= m_cnt * NUM_CHANNELS * 16 {
            indices_u32.reserve(m_cnt + 2048);
            deltas_f32.reserve((m_cnt + 2048) * NUM_CHANNELS * 4);
            for i in 0..m_cnt {
                let vi = u32::from_le_bytes(raw_i[i * 4..i * 4 + 4].try_into().unwrap());
                idx_lookup.insert(vi, indices_u32.len());
                indices_u32.push(vi);
            }
            for chunk in raw_d[..m_cnt * NUM_CHANNELS * 16].chunks_exact(4) {
                deltas_f32.push(f32::from_le_bytes(chunk.try_into().unwrap()));
            }
        }
    }

    if is_female_skeleton_for_pelvic_morph(sk) {
        if let Some((ent, s)) = detect_female_vulva_bind_center(sk, mesh_dir) {
            if let (Ok(pos_raw), Ok(idx_raw)) = (
                fs::read(mesh_dir.join("Position.buf")),
                fs::read(mesh_dir.join("Index.buf")),
            ) {
                let total_v = pos_raw.len() / 12;
                let blend_info = fs::read(mesh_dir.join("Blend16.buf"))
                    .map(|b| (b, 16usize))
                    .or_else(|_| fs::read(mesh_dir.join("Blend8.buf")).map(|b| (b, 8usize)))
                    .ok();

                let core_bones: HashSet<usize> = (0..sk.names.len())
                    .filter(|&bi| is_core_pelvic_body_bone(sk, bi))
                    .collect();

                // Weld triangle centroid accumulation by 0.05 mm quantized 3D position so UV-split
                // seams (including the inner roof of sculpted 3D vaginal pouches and island borders)
                // always receive identical continuous displacement and never rip open into holes.
                let pos_key = |vi: usize| -> (i32, i32, i32) {
                    let o = vi * 12;
                    let px = f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64;
                    let py = f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()) as f64;
                    let pz = f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()) as f64;
                    (
                        (px * 200.0).round() as i32,
                        (py * 200.0).round() as i32,
                        (pz * 200.0).round() as i32,
                    )
                };
                let mut pos_cx_sum: HashMap<(i32, i32, i32), (f64, u32)> = HashMap::new();
                let mut body_vert_ok = vec![false; total_v];

                let idx_u32: Vec<u32> = idx_raw
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                    .collect();

                let read_px = |vi: usize| -> f64 {
                    let o = vi * 12;
                    f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64
                };

                for sec in &sk.sections {
                    if matches!(
                        sec.kind.as_str(),
                        "hair" | "bangs" | "face" | "eye" | "star" | "fur" | "hidden"
                    ) {
                        continue;
                    }
                    let l2s: HashMap<u8, usize> = sec
                        .local_to_skeleton
                        .iter()
                        .filter_map(|(k, &v)| Some((k.parse::<u8>().ok()?, v)))
                        .collect();

                    let end = (sec.first_index + sec.index_count).min(idx_u32.len());
                    let slice = &idx_u32[sec.first_index.min(end)..end];
                    for tri in slice.chunks_exact(3) {
                        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                        if i0 >= total_v || i1 >= total_v || i2 >= total_v {
                            continue;
                        }
                        let cx = (read_px(i0) + read_px(i1) + read_px(i2)) / 3.0;
                        for &vi in &[i0, i1, i2] {
                            let entry = pos_cx_sum.entry(pos_key(vi)).or_insert((0.0, 0));
                            entry.0 += cx;
                            entry.1 += 1;
                            if !body_vert_ok[vi] {
                                if let Some((ref blend_buf, stride)) = blend_info {
                                    let half = stride / 2;
                                    let bo = vi * stride;
                                    if bo + stride <= blend_buf.len() {
                                        let mut core_w = 0u32;
                                        let mut tot_w = 0u32;
                                        for k in 0..half {
                                            let wt = blend_buf[bo + half + k] as u32;
                                            if wt > 0 {
                                                tot_w += wt;
                                                let loc = blend_buf[bo + k];
                                                if l2s
                                                    .get(&loc)
                                                    .is_some_and(|g| core_bones.contains(g))
                                                {
                                                    core_w += wt;
                                                }
                                            }
                                        }
                                        if tot_w > 0 && core_w * 100 >= tot_w * 55 {
                                            body_vert_ok[vi] = true;
                                        }
                                    }
                                } else {
                                    body_vert_ok[vi] = true;
                                }
                            }
                        }
                    }
                }

                for vi in 0..total_v {
                    if !body_vert_ok[vi] {
                        continue;
                    }
                    let Some(&(cx_sum, cx_cnt)) = pos_cx_sum.get(&pos_key(vi)).filter(|x| x.1 > 0)
                    else {
                        continue;
                    };
                    let o = vi * 12;
                    let px = f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64;
                    let py = f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()) as f64;
                    let pz = f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()) as f64;

                    let rx = (px - ent[0]) / s;
                    let ry = (py - ent[1]) / s;
                    let rz = (pz - ent[2]) / s;

                    // Separable water-tight fusiform (`()`) opening:
                    // 1. Longitudinal stiffness `env_long`: pinned rigid (`0.0` with zero slope) at
                    //    both the anterior clitoris (`ry >= -0.22`) and posterior fourchette
                    //    (`ry <= -2.68`), peaking softly only across the middle vaginal orifice
                    //    (`ry = -1.45`) via bell curve `(1 - ty^2)^2` so ends never stretch into flat bars.
                    let ty = (ry + 1.45) / 1.23;
                    if ty.abs() >= 1.0 {
                        continue;
                    }
                    let env_long = (1.0 - ty * ty).powi(2);

                    // 2. Transverse cross-section `env_cross`: smooth plateau `(1 - u^1.5)^2` across
                    //    inner/outer labia (`|rx| <= 2.60`, `rz` centered at `-0.55`) without bulging thighs.
                    let dz_c = rz + 0.55;
                    let rz_norm = if dz_c < 0.0 { dz_c / 2.80 } else { dz_c / 2.90 };
                    let rx_norm = rx / 2.60;
                    let u_cross = rx_norm * rx_norm + rz_norm * rz_norm;
                    if u_cross >= 1.0 {
                        continue;
                    }
                    let env_cross = (1.0 - u_cross * u_cross.sqrt()).powi(2);
                    let env = env_long * env_cross;

                    let avg_cx = ((cx_sum / cx_cnt as f64) - ent[0]) / s;
                    let eff_x = 0.50 * rx + 0.50 * avg_cx;
                    let lat_dir = eff_x / (eff_x * eff_x + 0.10 * 0.10).sqrt();

                    let dx = (1.65 * s * env * lat_dir) as f32;
                    let dy = 0.0_f32;
                    let dz = (0.52 * s * env * (1.0 - 0.52 * lat_dir.abs())) as f32;

                    if (dx * dx + dy * dy + dz * dz) < 1e-6 {
                        continue;
                    }

                    let vi_u32 = vi as u32;
                    if let Some(&m_idx) = idx_lookup.get(&vi_u32) {
                        let base = m_idx * NUM_CHANNELS * 4;
                        deltas_f32[base + 3] = dx;
                        deltas_f32[base + 7] = dy;
                        deltas_f32[base + 11] = dz;
                    } else {
                        let m_idx = indices_u32.len();
                        idx_lookup.insert(vi_u32, m_idx);
                        indices_u32.push(vi_u32);
                        let start = deltas_f32.len();
                        deltas_f32.resize(start + NUM_CHANNELS * 4, 0.0);
                        deltas_f32[start + 3] = dx;
                        deltas_f32[start + 7] = dy;
                        deltas_f32[start + 11] = dz;
                    }
                }
            }
        }
    }

    let total_m = indices_u32.len();
    if total_m == 0 {
        return Ok(0);
    }

    let mut raw_out_i = Vec::with_capacity(total_m * 4);
    for &vi in &indices_u32 {
        raw_out_i.extend_from_slice(&vi.to_le_bytes());
    }
    let raw_out_d: &[u8] = unsafe {
        std::slice::from_raw_parts(
            deltas_f32.as_ptr() as *const u8,
            deltas_f32.len() * std::mem::size_of::<f32>(),
        )
    };
    write_atomic(dst_indices, &raw_out_i)?;
    write_atomic(dst_deltas, raw_out_d)?;
    Ok(total_m)
}

pub fn shared_emotion_presets() -> Vec<serde_json::Value> {
    serde_json::json!([
        { "id": "smile", "zh": "微笑", "en": "Smile", "ja": "笑顔", "blend": 0.85, "smile": 0.75, "eye": -0.35, "mouth": 0.05, "brow": 0.0, "gaze": 0.0 },
        { "id": "shy", "zh": "害羞", "en": "Shy", "ja": "照れ", "blend": 0.85, "smile": 0.45, "eye": 0.25, "mouth": 0.12, "brow": -0.55, "gaze": 0.35 },
        { "id": "angry", "zh": "生氣", "en": "Angry", "ja": "怒り", "blend": 0.90, "smile": 0.0, "eye": 0.05, "mouth": 0.15, "brow": 0.90, "gaze": 0.0 },
        { "id": "tsundere", "zh": "傲嬌", "en": "Tsundere", "ja": "ツンデレ", "blend": 0.90, "smile": 0.0, "eye": 0.15, "mouth": 0.12, "brow": 0.80, "gaze": 0.45 },
        { "id": "surprised", "zh": "驚訝", "en": "Surprised", "ja": "驚き", "blend": 0.88, "smile": 0.0, "eye": -0.05, "mouth": 0.70, "brow": -0.25, "gaze": 0.0 },
        { "id": "reluctant", "zh": "羞憤忍耐", "en": "Reluctant", "ja": "恥じらい我慢", "blend": 0.90, "smile": 0.10, "eye": 0.38, "mouth": 0.18, "brow": -0.85, "gaze": 0.0 },
        { "id": "bliss", "zh": "嬌羞愉悅", "en": "Bliss", "ja": "嬌羞・歓喜", "blend": 0.90, "smile": 0.80, "eye": -0.75, "mouth": 0.35, "brow": -0.35, "gaze": 0.0 },
        { "id": "dazed", "zh": "迷離沉淪", "en": "Dazed", "ja": "恍惚・没入", "blend": 0.95, "smile": 0.45, "eye": 0.58, "mouth": 0.75, "brow": -0.90, "gaze": 0.0 }
    ])
    .as_array()
    .cloned()
    .unwrap_or_default()
}

pub fn inspect_character_active_morphs(mesh_dir: Option<&Path>) -> Vec<serde_json::Value> {
    let m_cnt = morph_vertex_count(mesh_dir);
    if m_cnt == 0 {
        return Vec::new();
    }
    let deltas_path = mesh_dir.unwrap().join("MorphDeltas.buf");
    let Ok(raw) = std::fs::read(&deltas_path) else {
        return Vec::new();
    };
    let expected = m_cnt * NUM_CHANNELS * 16;
    if raw.len() < expected {
        return Vec::new();
    }
    let mut active_verts = [0usize; NUM_CHANNELS];
    let mut max_delta = [0.0_f32; NUM_CHANNELS];
    for v in 0..m_cnt {
        for ch in 0..NUM_CHANNELS {
            let off = (v * NUM_CHANNELS + ch) * 16;
            let dx = f32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
            let dy = f32::from_le_bytes(raw[off + 4..off + 8].try_into().unwrap());
            let dz = f32::from_le_bytes(raw[off + 8..off + 12].try_into().unwrap());
            let norm = (dx * dx + dy * dy + dz * dz).sqrt();
            if norm >= 0.01 {
                active_verts[ch] += 1;
                if norm > max_delta[ch] {
                    max_delta[ch] = norm;
                }
            }
        }
    }

    let mut out = Vec::new();
    for (ci, &cname) in MORPH_CHANNELS.iter().enumerate() {
        if active_verts[ci] == 0 {
            continue;
        }
        let (label, smile, eye, mouth, brow, gaze) = match cname {
            "A" | "I" | "U" | "E" | "O" => (format!("口型 {cname}"), 0.05, 0.0, 0.85, 0.0, 0.0),
            "M_Smile_L" | "M_Smile_R" => ("嘴角微笑".to_string(), 0.85, 0.0, 0.05, 0.0, 0.0),
            "M_Laugh" => ("開朗大笑".to_string(), 0.85, -0.5, 0.65, 0.0, 0.0),
            "E_Close" => ("閉眼 / 待機眨眼".to_string(), 0.0, 0.90, 0.0, 0.0, 0.0),
            "E_Smile_L" | "E_Smile_R" => ("眯眼笑眼".to_string(), 0.65, -0.90, 0.10, 0.0, 0.0),
            "B_Happy" => ("溫和喜悅眉".to_string(), 0.50, -0.20, 0.05, 0.0, 0.0),
            "B_Sad" => ("柔弱哀怨眉".to_string(), 0.0, 0.20, 0.10, -0.90, 0.0),
            "B_Anger" => ("慍怒傲嬌眉".to_string(), 0.0, 0.05, 0.05, 0.90, 0.0),
            "Pupil_L" => ("眼神向左凝視".to_string(), 0.0, 0.0, 0.0, 0.0, 0.85),
            "Pupil_R" => ("眼神向右凝視".to_string(), 0.0, 0.0, 0.0, 0.0, -0.85),
            _ => (cname.to_string(), 0.0, 0.0, 0.0, 0.0, 0.0),
        };
        out.push(serde_json::json!({
            "channel": cname,
            "label": label,
            "active_verts": active_verts[ci],
            "max_delta_cm": (max_delta[ci] * 100.0).round() / 100.0,
            "studio": {
                "blend": 0.90,
                "smile": smile,
                "eye": eye,
                "mouth": mouth,
                "brow": brow,
                "gaze": gaze
            }
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn petite_female_rigs_without_chest_springs_enable_pelvic_morph_while_males_do_not() {
        let mut sk = Skeleton::load_builtin("yangyang").unwrap();
        // Simulate a FemaleS rig (like Encore / Verina / Lily) hosted on rover_male with no chest jiggle bones.
        sk.host_id = "rover_male".to_string();
        sk.names.retain(|n| !n.contains("Chest"));
        sk.index = sk
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        sk.mesh_dir = Some(std::path::PathBuf::from("skeletons/meshes/anke_mod_encore_wardrobe_3_7"));
        assert!(is_female_skeleton_for_pelvic_morph(&sk));

        // Male character prefix without Dih rig is still excluded.
        sk.mesh_dir = Some(std::path::PathBuf::from("skeletons/meshes/rover_male_mod_malerover_3_7_updated"));
        assert!(!is_female_skeleton_for_pelvic_morph(&sk));

        // Explicit phallus rig is always excluded regardless of mesh folder name.
        sk.mesh_dir = Some(std::path::PathBuf::from("skeletons/meshes/custom_skin"));
        let idx = sk.names.len();
        sk.names.push("Bip001DihBase".to_string());
        sk.index.insert("Bip001DihBase".to_string(), idx);
        assert!(!is_female_skeleton_for_pelvic_morph(&sk));
    }
}

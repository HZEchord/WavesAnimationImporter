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

#[inline]
fn quantile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let pos = (q.clamp(0.0, 1.0) * ((sorted.len() - 1) as f64)).round() as usize;
    sorted[pos.min(sorted.len() - 1)]
}

#[inline]
fn quantile_unsorted(vals: &mut [f64], q: f64) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    quantile_sorted(vals, q)
}

struct PelvicMeshAnalysis {
    orifice_bind: Vec3,
    hip_scale: f64,
    body_vert_ok: Vec<bool>,
}

fn analyze_female_pelvic_mesh(sk: &Skeleton, mesh_dir: &Path) -> Option<PelvicMeshAnalysis> {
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

    let read_pt = |vi: usize| -> Vec3 {
        let o = vi * 12;
        [
            f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64,
            f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()) as f64,
            f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()) as f64,
        ]
    };

    let idx_u32: Option<Vec<u32>> = fs::read(mesh_dir.join("Index.buf")).ok().map(|raw| {
        raw.chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    });
    let blend_info = fs::read(mesh_dir.join("Blend16.buf"))
        .map(|b| (b, 16usize))
        .or_else(|_| fs::read(mesh_dir.join("Blend8.buf")).map(|b| (b, 8usize)))
        .ok();

    let core_bones: HashSet<usize> = (0..sk.names.len())
        .filter(|&bi| is_core_pelvic_body_bone(sk, bi))
        .collect();

    let mut body_vert_ok = vec![false; total_v];
    let mut ok_count = 0usize;
    if let Some(ref idx_buf) = idx_u32 {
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
            let end = (sec.first_index + sec.index_count).min(idx_buf.len());
            for &raw_vi in &idx_buf[sec.first_index.min(end)..end] {
                let vi = raw_vi as usize;
                if vi >= total_v || body_vert_ok[vi] {
                    continue;
                }
                let is_ok = if let Some((ref blend_buf, stride)) = blend_info {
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
                                if l2s.get(&loc).is_some_and(|g| core_bones.contains(g)) {
                                    core_w += wt;
                                }
                            }
                        }
                        tot_w > 0 && core_w * 100 >= tot_w * 55
                    } else {
                        false
                    }
                } else {
                    true
                };
                if is_ok {
                    body_vert_ok[vi] = true;
                    ok_count += 1;
                }
            }
        }
    }
    if ok_count < 24 {
        body_vert_ok.fill(true);
    }

    // 1. Central sagittal crotch arch bottom Z via spatial Y-bins (immune to high-density internal pouches).
    let mut c_arch: Vec<Vec3> = Vec::new();
    for &x_lim in &[0.80 * s, 1.50 * s] {
        c_arch.clear();
        for (vi, &is_ok) in body_vert_ok.iter().enumerate() {
            if !is_ok {
                continue;
            }
            let p = read_pt(vi);
            if (p[0] - hips[0]).abs() <= x_lim
                && p[1] >= hips[1] - 5.5 * s
                && p[1] <= hips[1] + 5.2 * s
                && p[2] >= hips[2] - 10.2 * s
                && p[2] <= hips[2] - 1.2 * s
            {
                c_arch.push(p);
            }
        }
        if c_arch.len() >= 8 {
            break;
        }
    }
    if c_arch.len() < 8 {
        return None;
    }

    let sample_bin_z_floor = |pts: &[Vec3]| -> f64 {
        let y0 = hips[1] - 5.0 * s;
        let y1 = hips[1] + 4.8 * s;
        let n_bins = 15usize;
        let step = (y1 - y0) / (n_bins as f64);
        let mut lows = Vec::new();
        for b in 0..n_bins {
            let lo = y0 + (b as f64) * step;
            let hi = lo + step;
            let mut bin_zs: Vec<f64> = pts
                .iter()
                .filter(|p| p[1] >= lo && p[1] < hi)
                .map(|p| p[2])
                .collect();
            if bin_zs.len() >= 2 {
                lows.push(quantile_unsorted(&mut bin_zs, 0.18));
            }
        }
        if !lows.is_empty() {
            quantile_unsorted(&mut lows, 0.20)
        } else {
            let mut all_z: Vec<f64> = pts.iter().map(|p| p[2]).collect();
            quantile_unsorted(&mut all_z, 0.12)
        }
    };
    let mut z_bot = sample_bin_z_floor(&c_arch);

    // 2. Iteratively recentered lateral symmetry plane `x_c` so slightly off-center custom nude
    //    meshes (e.g. +1.5 mm lateral shift) split left/right labia cleanly along the true slit.
    let mut x_c = hips[0];
    for win_mult in [2.40, 1.55, 1.10] {
        let mut xs: Vec<f64> = Vec::new();
        for (vi, &is_ok) in body_vert_ok.iter().enumerate() {
            if !is_ok {
                continue;
            }
            let p = read_pt(vi);
            if (p[0] - x_c).abs() <= win_mult * s
                && p[1] >= hips[1] - 4.8 * s
                && p[1] <= hips[1] + 4.8 * s
                && p[2] >= z_bot - 0.5 * s
                && p[2] <= z_bot + 2.4 * s
            {
                xs.push(p[0]);
            }
        }
        if xs.len() >= 10 {
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut mids = [
                0.5 * (quantile_sorted(&xs, 0.10) + quantile_sorted(&xs, 0.90)),
                0.5 * (quantile_sorted(&xs, 0.20) + quantile_sorted(&xs, 0.80)),
                0.5 * (quantile_sorted(&xs, 0.30) + quantile_sorted(&xs, 0.70)),
                quantile_sorted(&xs, 0.50),
            ];
            x_c = quantile_unsorted(&mut mids, 0.50).clamp(hips[0] - 0.45 * s, hips[0] + 0.45 * s);
        }
    }

    // Refine `z_bot` in the narrow sagittal plane `|x - x_c| <= 0.52 * s` (avoiding thigh garters).
    let c_narrow: Vec<Vec3> = (0..total_v)
        .filter(|&vi| body_vert_ok[vi])
        .map(read_pt)
        .filter(|p| {
            (p[0] - x_c).abs() <= 0.52 * s
                && p[1] >= hips[1] - 5.2 * s
                && p[1] <= hips[1] + 5.2 * s
                && p[2] >= hips[2] - 10.2 * s
                && p[2] <= hips[2] - 1.2 * s
        })
        .collect();
    if c_narrow.len() >= 12 {
        z_bot = sample_bin_z_floor(&c_narrow);
    }

    // 3. Spatial Z-slice pelvic anterior-posterior body hull `[y_back, y_front]`.
    let mut hull_backs = Vec::new();
    let mut hull_fronts = Vec::new();
    let z0 = z_bot + 1.2 * s;
    let z1 = z_bot + 5.6 * s;
    let z_step = (z1 - z0) / 8.0;
    for k in 0..8 {
        let zlo = z0 + (k as f64) * z_step;
        let zhi = zlo + z_step;
        let mut slice_ys: Vec<f64> = Vec::new();
        for (vi, &is_ok) in body_vert_ok.iter().enumerate() {
            if !is_ok {
                continue;
            }
            let p = read_pt(vi);
            if (p[0] - x_c).abs() <= 3.0 * s
                && p[2] >= zlo
                && p[2] < zhi
                && p[1] >= hips[1] - 12.5 * s
                && p[1] <= hips[1] + 10.5 * s
            {
                slice_ys.push(p[1]);
            }
        }
        if slice_ys.len() >= 8 {
            slice_ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            hull_backs.push(quantile_sorted(&slice_ys, 0.04));
            hull_fronts.push(quantile_sorted(&slice_ys, 0.96));
        }
    }
    let mut y_orifice = if !hull_backs.is_empty() {
        let yb = quantile_unsorted(&mut hull_backs, 0.50);
        let yf = quantile_unsorted(&mut hull_fronts, 0.50);
        yb + 0.65 * (yf - yb)
    } else {
        hips[1]
    };

    // 4. Direct split-labia inner-island lock when present (e.g. Tedom/standard sculpted labia minora),
    //    falling back to sagittal slit refinement for unified 3D vaginal canal meshes.
    if let Some(ref idx_buf) = idx_u32 {
        let mut in_groin = vec![false; total_v];
        for (vi, &is_ok) in body_vert_ok.iter().enumerate() {
            if !is_ok {
                continue;
            }
            let p = read_pt(vi);
            if (p[0] - x_c).abs() <= 3.2 * s
                && p[1] >= hips[1] - 7.5 * s
                && p[1] <= hips[1] + 6.5 * s
                && p[2] >= z_bot - 1.0 * s
                && p[2] <= z_bot + 5.5 * s
            {
                in_groin[vi] = true;
            }
        }
        let mut uf: Vec<u32> = (0..total_v as u32).collect();
        let find_uf = |uf: &mut [u32], mut a: u32| -> u32 {
            let mut r = a;
            while uf[r as usize] != r {
                r = uf[r as usize];
            }
            while uf[a as usize] != r {
                let nxt = uf[a as usize];
                uf[a as usize] = r;
                a = nxt;
            }
            r
        };
        for sec in &sk.sections {
            if matches!(
                sec.kind.as_str(),
                "hair" | "bangs" | "face" | "eye" | "star" | "fur" | "hidden"
            ) {
                continue;
            }
            let end = (sec.first_index + sec.index_count).min(idx_buf.len());
            for tri in idx_buf[sec.first_index.min(end)..end].chunks_exact(3) {
                let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                if i0 >= total_v || i1 >= total_v || i2 >= total_v {
                    continue;
                }
                if in_groin[i0] || in_groin[i1] || in_groin[i2] {
                    let r0 = find_uf(&mut uf, tri[0]);
                    let r1 = find_uf(&mut uf, tri[1]);
                    if r0 != r1 {
                        uf[r0 as usize] = r1;
                    }
                    let r1b = find_uf(&mut uf, r1);
                    let r2 = find_uf(&mut uf, tri[2]);
                    if r1b != r2 {
                        uf[r1b as usize] = r2;
                    }
                }
            }
        }
        let mut isl_map: HashMap<u32, Vec<usize>> = HashMap::new();
        for (vi, &ig) in in_groin.iter().enumerate() {
            if ig {
                let r = find_uf(&mut uf, vi as u32);
                isl_map.entry(r).or_default().push(vi);
            }
        }
        let mut inner_ys: Vec<f64> = Vec::new();
        let mut inner_zs: Vec<f64> = Vec::new();
        let mut has_l = false;
        let mut has_r = false;
        for vs in isl_map.values() {
            if !(16..=1500).contains(&vs.len()) {
                continue;
            }
            let mut rmin = f64::INFINITY;
            let mut rmax = f64::NEG_INFINITY;
            let mut rsum = 0.0_f64;
            let mut ymin = f64::INFINITY;
            let mut ymax = f64::NEG_INFINITY;
            let mut zs_i = Vec::with_capacity(vs.len());
            for &vi in vs {
                let p = read_pt(vi);
                let rx = (p[0] - x_c) / s;
                rmin = rmin.min(rx);
                rmax = rmax.max(rx);
                rsum += rx;
                ymin = ymin.min(p[1]);
                ymax = ymax.max(p[1]);
                zs_i.push(p[2]);
            }
            let rmean = rsum / (vs.len() as f64);
            if rmin >= -0.32 && rmean > 0.035 && (0.12..=1.35).contains(&rmax) {
                has_r = true;
                inner_ys.push(ymin);
                inner_ys.push(ymax);
                inner_zs.push(quantile_unsorted(&mut zs_i, 0.25));
            } else if rmax <= 0.32 && rmean < -0.035 && (-1.35..=-0.12).contains(&rmin) {
                has_l = true;
                inner_ys.push(ymin);
                inner_ys.push(ymax);
                inner_zs.push(quantile_unsorted(&mut zs_i, 0.25));
            }
        }
        if has_l && has_r && inner_ys.len() >= 4 {
            let y_lo = inner_ys.iter().copied().fold(f64::INFINITY, f64::min);
            let y_hi = inner_ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            // Center directly inside the anatomical vaginal vestibule (slightly anterior/upward of
            // the posterior fourchette so supine and upright penetration enter dead-center).
            y_orifice = 0.5 * (y_lo + y_hi) + 0.14 * s;
            let z_med = quantile_unsorted(&mut inner_zs, 0.50);
            let z_orifice = z_med + 0.28 * s;
            return Some(PelvicMeshAnalysis {
                orifice_bind: [x_c, y_orifice, z_orifice],
                hip_scale: s,
                body_vert_ok,
            });
        }
    }

    let mut z_orifice = z_bot + 0.52 * s;
    {
        let mut slit_ys = Vec::new();
        let mut slit_zs = Vec::new();
        for (vi, &is_ok) in body_vert_ok.iter().enumerate() {
            if !is_ok {
                continue;
            }
            let p = read_pt(vi);
            if (p[0] - x_c).abs() <= 0.65 * s
                && p[1] >= y_orifice - 2.2 * s
                && p[1] <= y_orifice + 2.2 * s
                && p[2] >= z_bot - 0.4 * s
                && p[2] <= z_bot + 2.2 * s
            {
                slit_ys.push(p[1]);
                slit_zs.push(p[2]);
            }
        }
        if slit_ys.len() >= 36 {
            slit_ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let y_slit_mid = 0.5 * (quantile_sorted(&slit_ys, 0.20) + quantile_sorted(&slit_ys, 0.80));
            y_orifice = 0.40 * y_orifice + 0.60 * y_slit_mid + 0.14 * s;
            z_orifice = quantile_unsorted(&mut slit_zs, 0.26) + 0.30 * s;
        }
    }

    Some(PelvicMeshAnalysis {
        orifice_bind: [x_c, y_orifice, z_orifice],
        hip_scale: s,
        body_vert_ok,
    })
}

/// Detects the exact 3D vaginal vestibule/canal orifice `[x_c, y_orifice, z_orifice]` in bind
/// space (`cm`) and `hip_scale_s` across all female body heights and custom WWMI nude bases.
pub fn detect_female_vulva_orifice_bind(sk: &Skeleton, mesh_dir: &Path) -> Option<(Vec3, f64)> {
    let res = analyze_female_pelvic_mesh(sk, mesh_dir)?;
    Some((res.orifice_bind, res.hip_scale))
}

/// Scale-invariant anatomical anterior vulva reference in bind space (`cm`), returning
/// `([x_c, y_orifice + 1.15 * s, z_orifice], hip_scale_s)` across all female body heights.
#[allow(dead_code)]
pub fn detect_female_vulva_bind_center(sk: &Skeleton, mesh_dir: &Path) -> Option<(Vec3, f64)> {
    let (orif, s) = detect_female_vulva_orifice_bind(sk, mesh_dir)?;
    Some(([orif[0], orif[1] + 1.15 * s, orif[2]], s))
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
        if let Some(analysis) = analyze_female_pelvic_mesh(sk, mesh_dir) {
            let orif = analysis.orifice_bind;
            let s = analysis.hip_scale;
            let body_vert_ok = analysis.body_vert_ok;
            if let (Ok(pos_raw), Ok(idx_raw)) = (
                fs::read(mesh_dir.join("Position.buf")),
                fs::read(mesh_dir.join("Index.buf")),
            ) {
                let total_v = pos_raw.len() / 12;
                let read_pt = |vi: usize| -> Vec3 {
                    let o = vi * 12;
                    [
                        f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64,
                        f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()) as f64,
                        f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()) as f64,
                    ]
                };

                let idx_u32: Vec<u32> = idx_raw
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                    .collect();

                // Classify connected UV/mesh islands inside the pelvic groin box so one-sided
                // sculpted labia lips whose closed inner edges tuck ~0.3 mm across `orif[0]`
                // still peel 100% outward to their own anatomical side (`-1` left, `+1` right),
                // while 3D-welded roof/commissure seam vertices shared by both sides cancel to `0`.
                let mut in_groin = vec![false; total_v];
                for vi in 0..total_v.min(body_vert_ok.len()) {
                    if !body_vert_ok[vi] {
                        continue;
                    }
                    let p = read_pt(vi);
                    if (p[0] - orif[0]).abs() <= 3.3 * s
                        && (p[1] - orif[1]).abs() <= 6.8 * s
                        && (p[2] - orif[2]) >= -2.5 * s
                        && (p[2] - orif[2]) <= 5.5 * s
                    {
                        in_groin[vi] = true;
                    }
                }
                let mut uf: Vec<u32> = (0..total_v as u32).collect();
                let find_uf = |uf: &mut [u32], mut a: u32| -> u32 {
                    let mut r = a;
                    while uf[r as usize] != r {
                        r = uf[r as usize];
                    }
                    while uf[a as usize] != r {
                        let nxt = uf[a as usize];
                        uf[a as usize] = r;
                        a = nxt;
                    }
                    r
                };
                for sec in &sk.sections {
                    if matches!(
                        sec.kind.as_str(),
                        "hair" | "bangs" | "face" | "eye" | "star" | "fur" | "hidden"
                    ) {
                        continue;
                    }
                    let end = (sec.first_index + sec.index_count).min(idx_u32.len());
                    for tri in idx_u32[sec.first_index.min(end)..end].chunks_exact(3) {
                        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                        if i0 >= total_v || i1 >= total_v || i2 >= total_v {
                            continue;
                        }
                        if in_groin[i0] || in_groin[i1] || in_groin[i2] {
                            let r0 = find_uf(&mut uf, tri[0]);
                            let r1 = find_uf(&mut uf, tri[1]);
                            if r0 != r1 {
                                uf[r0 as usize] = r1;
                            }
                            let r1b = find_uf(&mut uf, r1);
                            let r2 = find_uf(&mut uf, tri[2]);
                            if r1b != r2 {
                                uf[r1b as usize] = r2;
                            }
                        }
                    }
                }
                // Accumulate `(rmin, rmax, rsum, cnt)` per groin island root
                let mut isl_bounds: HashMap<u32, (f64, f64, f64, usize)> = HashMap::new();
                for (vi, &ig) in in_groin.iter().enumerate() {
                    if !ig {
                        continue;
                    }
                    let r = find_uf(&mut uf, vi as u32);
                    let rx = (read_pt(vi)[0] - orif[0]) / s;
                    let e = isl_bounds
                        .entry(r)
                        .or_insert((f64::INFINITY, f64::NEG_INFINITY, 0.0, 0));
                    e.0 = e.0.min(rx);
                    e.1 = e.1.max(rx);
                    e.2 += rx;
                    e.3 += 1;
                }
                let mut isl_side: HashMap<u32, i8> = HashMap::new();
                for (&r, &(rmin, rmax, rsum, cnt)) in &isl_bounds {
                    let rmean = rsum / (cnt.max(1) as f64);
                    let side = if rmin >= -0.34 && rmean > 0.035 && rmax > 0.12 {
                        1i8
                    } else if rmax <= 0.34 && rmean < -0.035 && rmin < -0.12 {
                        -1i8
                    } else {
                        0i8
                    };
                    isl_side.insert(r, side);
                }

                // Weld lateral bias by 0.05 mm quantized 3D position so UV seams stay water-tight
                // while distinct left/right labia islands part symmetrically across their full span.
                let pos_key = |p: Vec3| -> (i32, i32, i32) {
                    (
                        (p[0] * 200.0).round() as i32,
                        (p[1] * 200.0).round() as i32,
                        (p[2] * 200.0).round() as i32,
                    )
                };
                // `(neg_sum, neg_cnt, pos_sum, pos_cnt, zero_sum, zero_cnt)` per welded 3D point
                let mut pos_eff_map: HashMap<(i32, i32, i32), (f64, u32, f64, u32, f64, u32)> =
                    HashMap::new();

                for sec in &sk.sections {
                    if matches!(
                        sec.kind.as_str(),
                        "hair" | "bangs" | "face" | "eye" | "star" | "fur" | "hidden"
                    ) {
                        continue;
                    }
                    let end = (sec.first_index + sec.index_count).min(idx_u32.len());
                    for tri in idx_u32[sec.first_index.min(end)..end].chunks_exact(3) {
                        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                        if i0 >= total_v || i1 >= total_v || i2 >= total_v {
                            continue;
                        }
                        if !(in_groin[i0] || in_groin[i1] || in_groin[i2]) {
                            continue;
                        }
                        let (p0, p1, p2) = (read_pt(i0), read_pt(i1), read_pt(i2));
                        let tri_rx = (((p0[0] + p1[0] + p2[0]) / 3.0) - orif[0]) / s;
                        let r = find_uf(&mut uf, tri[0]);
                        let side = isl_side.get(&r).copied().unwrap_or(0);
                        let tri_eff = if side > 0 {
                            tri_rx.max(0.14)
                        } else if side < 0 {
                            tri_rx.min(-0.14)
                        } else {
                            tri_rx
                        };
                        for p in [p0, p1, p2] {
                            let entry = pos_eff_map
                                .entry(pos_key(p))
                                .or_insert((0.0, 0, 0.0, 0, 0.0, 0));
                            if side < 0 {
                                entry.0 += tri_eff;
                                entry.1 += 1;
                            } else if side > 0 {
                                entry.2 += tri_eff;
                                entry.3 += 1;
                            } else {
                                entry.4 += tri_eff;
                                entry.5 += 1;
                            }
                        }
                    }
                }

                for vi in 0..total_v.min(body_vert_ok.len()) {
                    if !body_vert_ok[vi] || !in_groin[vi] {
                        continue;
                    }
                    let p = read_pt(vi);
                    let Some(&(neg_sum, neg_cnt, pos_sum, pos_cnt, zero_sum, zero_cnt)) =
                        pos_eff_map
                            .get(&pos_key(p))
                            .filter(|x| (x.1 + x.3 + x.5) > 0)
                    else {
                        continue;
                    };

                    let rx = (p[0] - orif[0]) / s;
                    let ry_o = (p[1] - orif[1]) / s;
                    let rz_o = (p[2] - orif[2]) / s;

                    // Full-slit plateau fusiform (`()`) opening across both inner & outer labia:
                    // 1. Longitudinal envelope `(1 - |ty|^3)^2` spans the complete vaginal vestibule
                    //    and labia minora/majora (`ry_o` in `[-2.25, +2.35]`) with a wide central
                    //    plateau (no triangular middle pinch) while pinning smoothly to `0.0` at
                    //    the anterior clitoral hood (`+2.35`) and posterior fourchette (`-2.25`,
                    //    well ahead of the anus).
                    let ty = if ry_o < 0.0 { ry_o / 2.25 } else { ry_o / 2.35 };
                    if ty.abs() >= 1.0 {
                        continue;
                    }
                    let t_abs = ty.abs();
                    let env_long = (1.0 - t_abs * t_abs * t_abs).powi(2);

                    // 2. Transverse cross-section `(1 - u^1.5)^2` covers lower labia majora,
                    //    inner labia minora, and sculpted 3D vaginal canal walls (`rz_o` in `[-2.0, +4.5]`).
                    let dz_c = rz_o - 0.65;
                    let rz_norm = if dz_c < 0.0 { dz_c / 2.65 } else { dz_c / 3.85 };
                    let rx_norm = rx / 2.80;
                    let u_cross = rx_norm * rx_norm + rz_norm * rz_norm;
                    if u_cross >= 1.0 {
                        continue;
                    }
                    let env_cross = (1.0 - u_cross * u_cross.sqrt()).powi(2);
                    let env = env_long * env_cross;

                    let eff_x = if pos_cnt > 0 && neg_cnt == 0 && zero_cnt == 0 {
                        let avg_eff = pos_sum / (pos_cnt as f64);
                        (0.35 * rx + 0.65 * avg_eff).max(0.10)
                    } else if neg_cnt > 0 && pos_cnt == 0 && zero_cnt == 0 {
                        let avg_eff = neg_sum / (neg_cnt as f64);
                        (0.35 * rx + 0.65 * avg_eff).min(-0.10)
                    } else if neg_cnt > 0 && pos_cnt > 0 {
                        // Welded left/right UV seam (commissure or inner roof): pin lateral
                        // direction strictly to true 3D `rx` so asymmetric quad diagonals (`//`)
                        // never pull a midline seam vertex sideways.
                        0.25 * rx
                    } else {
                        let tot = (neg_cnt + pos_cnt + zero_cnt) as f64;
                        let avg_eff = (neg_sum + pos_sum + zero_sum) / tot;
                        0.50 * rx + 0.50 * avg_eff
                    };
                    let lat_dir = eff_x / (eff_x * eff_x + 0.025 * 0.025).sqrt();

                    let dx = (1.72 * s * env * lat_dir) as f32;
                    let dy = (0.10 * s * env * (ry_o / 1.85).clamp(-1.0, 1.0)) as f32;
                    let dz = (0.50 * s * env * (1.0 - 0.48 * lat_dir.abs())) as f32;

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

    #[test]
    fn split_labia_shifted_mesh_parts_symmetrically_without_wrong_way_pull() {
        use crate::skeleton::SectionDef;
        use std::collections::BTreeMap;

        let mut sk = Skeleton::load_builtin("yangyang").unwrap();
        sk.custom_mesh = true;
        let pelv_i = sk.index["Bip001Pelvis"];
        let lth_i = sk.index["Bip001LThigh"];
        let rth_i = sk.index["Bip001RThigh"];
        let hip_z = sk.bind[lth_i][2][3] as f32;
        let x_shift = 0.16_f32; // +1.6 mm lateral mesh asymmetry (like aimisi_mod)

        // Build a synthetic split-labia pelvic mesh:
        // - Left lip island (vertices on -X side with inner free edge overlapping +0.04 cm past x_shift)
        // - Right lip island (vertices on +X side with inner free edge overlapping -0.04 cm past x_shift)
        // - Shared welded commissure vertices at front/back where left & right coincide in 3D
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut left_lip_verts: Vec<usize> = Vec::new();
        let mut right_lip_verts: Vec<usize> = Vec::new();
        let mut welded_seam_verts: Vec<usize> = Vec::new();

        let ny = 9usize;
        let y0 = -1.5_f32;
        let y1 = 1.3_f32;
        let z_floor = hip_z - 4.2;

        // Left lip strip (2 columns: outer x_shift - 0.85, inner free edge x_shift + 0.035)
        let left_base = positions.len();
        for iy in 0..ny {
            let fy = iy as f32 / (ny - 1) as f32;
            let y = y0 + (y1 - y0) * fy;
            positions.push([x_shift - 0.85, y, z_floor + 0.25]);
            let vi_in = positions.len();
            let x_in = if iy == 0 || iy == ny - 1 {
                x_shift // shared commissure coordinate
            } else {
                x_shift + 0.035 // slightly overlaps midline!
            };
            positions.push([x_in, y, z_floor]);
            if iy == 0 || iy == ny - 1 {
                welded_seam_verts.push(vi_in);
            } else {
                left_lip_verts.push(vi_in);
            }
        }
        for iy in 0..(ny - 1) {
            let a = (left_base + iy * 2) as u32;
            let b = a + 1;
            let c = a + 2;
            let d = a + 3;
            indices.extend_from_slice(&[a, b, c, b, d, c]);
        }

        // Right lip strip (2 columns: inner free edge x_shift - 0.035, outer x_shift + 0.85)
        let right_base = positions.len();
        for iy in 0..ny {
            let fy = iy as f32 / (ny - 1) as f32;
            let y = y0 + (y1 - y0) * fy;
            let vi_in = positions.len();
            let x_in = if iy == 0 || iy == ny - 1 {
                x_shift // shared commissure coordinate (UV-split duplicate vertex at identical 3D pos)
            } else {
                x_shift - 0.035 // slightly overlaps midline!
            };
            positions.push([x_in, y, z_floor]);
            if iy == 0 || iy == ny - 1 {
                welded_seam_verts.push(vi_in);
            } else {
                right_lip_verts.push(vi_in);
            }
            positions.push([x_shift + 0.85, y, z_floor + 0.25]);
        }
        for iy in 0..(ny - 1) {
            let a = (right_base + iy * 2) as u32;
            let b = a + 1;
            let c = a + 2;
            let d = a + 3;
            indices.extend_from_slice(&[a, b, c, b, d, c]);
        }

        // Surrounding pelvic bowl vertices for realistic bounding distribution
        let bowl_base = positions.len();
        for ix in -4_i32..=4 {
            for iy in -4_i32..=4 {
                if ix == 0 {
                    continue;
                }
                let x = x_shift + ix as f32 * 1.1;
                let y = -0.4 + iy as f32 * 1.2;
                let z = z_floor + 0.6 + (ix.abs() as f32) * 0.45;
                positions.push([x, y, z]);
            }
        }
        for k in bowl_base..positions.len().saturating_sub(2) {
            indices.extend_from_slice(&[k as u32, (k + 1) as u32, (k + 2) as u32]);
        }

        let v_count = positions.len();
        sk.sections = vec![SectionDef {
            section: 0,
            kind: "body".to_string(),
            auto_kind: None,
            material: "transparentbody".to_string(),
            blend_mode: None,
            opacity: None,
            first_index: 0,
            index_count: indices.len(),
            vertex_count: v_count,
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: BTreeMap::from([
                ("0".to_string(), pelv_i),
                ("1".to_string(), lth_i),
                ("2".to_string(), rth_i),
            ]),
            textures: std::collections::HashMap::new(),
        }];

        let tmp = std::env::temp_dir().join(format!("wai_vulva_morph_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        sk.mesh_dir = Some(tmp.clone());

        let mut pos_raw = Vec::with_capacity(v_count * 12);
        let mut blend_raw = Vec::with_capacity(v_count * 8);
        for p in &positions {
            for c in p {
                pos_raw.extend_from_slice(&c.to_le_bytes());
            }
            blend_raw.extend_from_slice(&[0, 0, 0, 0, 255, 0, 0, 0]);
        }
        let mut idx_raw = Vec::with_capacity(indices.len() * 4);
        for idx in &indices {
            idx_raw.extend_from_slice(&idx.to_le_bytes());
        }
        fs::write(tmp.join("Position.buf"), &pos_raw).unwrap();
        fs::write(tmp.join("Blend8.buf"), &blend_raw).unwrap();
        fs::write(tmp.join("Index.buf"), &idx_raw).unwrap();

        let (orifice, _) = detect_female_vulva_orifice_bind(&sk, &tmp).expect("orifice detected");
        assert!(
            (orifice[0] - x_shift as f64).abs() < 0.05,
            "expected detected X center near {x_shift}, got {}",
            orifice[0]
        );

        let out_idx = tmp.join("OutIndices.buf");
        let out_del = tmp.join("OutDeltas.buf");
        let m_count = write_augmented_morph_buffers(&sk, &tmp, &out_idx, &out_del).unwrap();
        assert!(m_count > 0);

        let idx_bytes = fs::read(&out_idx).unwrap();
        let del_bytes = fs::read(&out_del).unwrap();
        let _ = fs::remove_dir_all(&tmp);

        let mut dx_by_v: std::collections::HashMap<usize, f32> = std::collections::HashMap::new();
        for i in 0..m_count {
            let vi = u32::from_le_bytes(idx_bytes[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
            let base = i * NUM_CHANNELS * 16 + 12;
            let dx = f32::from_le_bytes(del_bytes[base..base + 4].try_into().unwrap());
            dx_by_v.insert(vi, dx);
        }

        // Every overlapping left inner-lip vertex must pull strictly to -X, and every right inner-lip vertex strictly to +X!
        for vi in &left_lip_verts {
            let dx = dx_by_v.get(vi).copied().unwrap_or(0.0);
            assert!(dx < -0.15, "left inner lip vertex {vi} pulled wrong way or too weakly: dx={dx}");
        }
        for vi in &right_lip_verts {
            let dx = dx_by_v.get(vi).copied().unwrap_or(0.0);
            assert!(dx > 0.15, "right inner lip vertex {vi} pulled wrong way or too weakly: dx={dx}");
        }
        // Welded shared 3D commissure vertices must have zero lateral tear
        for vi in &welded_seam_verts {
            let dx = dx_by_v.get(vi).copied().unwrap_or(0.0);
            assert!(dx.abs() < 1e-4, "welded commissure vertex {vi} tore laterally: dx={dx}");
        }
    }
}

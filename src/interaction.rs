use crate::fmodel_char::write_dds_rgba8;
use crate::group_bake::placement_matrix;
use crate::math::{
    mat3_mul, mat3_mul_vec3, mat3_to_quat, mat3_transpose, mat4_inv_affine, mat4_mul, mat4_rot,
    mat4_trans, quat_to_mat3, vec3_add, vec3_cross, vec3_dot, vec3_norm, vec3_normalize,
    vec3_scale, vec3_sub, Mat4, Vec3,
};
use crate::retarget::{body_basis, mat3_col};
use crate::skeleton::{Clip, Skeleton, Track};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct ContactAnalysis {
    pub avg_contact_rate: f64,
    pub engaged_frames: usize,
    pub mouth_active: bool,
    pub liquid_mode: u8,
    pub liquid_anchor: [f32; 3],
    pub marker_world: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttachTarget {
    Off,
    Auto,
    Mouth,
    Chest,
    ChestMouth,
    Pelvis,
    LeftHand,
    RightHand,
    Foot,
    Armpit,
}

impl AttachTarget {
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Self::Off,
            "mouth" | "oral" => Self::Mouth,
            "chest" | "paizuri" | "boobjob" => Self::Chest,
            "chest_mouth" | "paizuri_oral" | "chestmouth" => Self::ChestMouth,
            "pelvis" | "vagina" => Self::Pelvis,
            "left_hand" | "lefthand" | "lhand" => Self::LeftHand,
            "right_hand" | "righthand" | "rhand" => Self::RightHand,
            "foot" | "footjob" | "feet" => Self::Foot,
            "armpit" | "axilla" | "armpitjob" => Self::Armpit,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AttachExtraParams {
    pub oral_girth_pct: f64,
    pub oral_lip_margin_cm: f64,
    pub breast_partner_hands: bool,
    pub breast_host_hands: bool,
    pub palm_anchor_pct: f64,
    pub hand_breast_offset: [f64; 3],
    pub foot_mode: String,
    pub foot_sole_rot: [f64; 3],
    pub eye_follow_mode: String,
}

impl Default for AttachExtraParams {
    fn default() -> Self {
        Self {
            oral_girth_pct: 72.0,
            oral_lip_margin_cm: 0.0,
            breast_partner_hands: false,
            breast_host_hands: false,
            palm_anchor_pct: 55.0,
            hand_breast_offset: [0.0, 0.0, 0.0],
            foot_mode: "auto".to_string(),
            foot_sole_rot: [0.0, 0.0, 0.0],
            eye_follow_mode: "host_face".to_string(),
        }
    }
}

#[derive(Clone, Copy)]
struct AttachAxes {
    right: Vec3,
    up: Vec3,
    forward: Vec3,
}

#[derive(Clone, Copy)]
struct MouthEntrance {
    center: Vec3,
    axes: AttachAxes,
    half_width_cm: f64,
    half_height_cm: f64,
}

const QUAT_IDENTITY: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

fn mat4_transform_point(m: &Mat4, p: Vec3) -> Vec3 {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ]
}

#[inline]
fn safe_normalize(v: Vec3, fallback: Vec3) -> Vec3 {
    let n = vec3_norm(v);
    if n > 1e-8 {
        vec3_scale(v, 1.0 / n)
    } else {
        fallback
    }
}

fn quat_normalize(q: [f64; 4]) -> [f64; 4] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n > 1e-12 {
        [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
    } else {
        QUAT_IDENTITY
    }
}

fn quat_nlerp(a: [f64; 4], mut b: [f64; 4], t: f64) -> [f64; 4] {
    let t = t.clamp(0.0, 1.0);
    if a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3] < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    quat_normalize([
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ])
}

fn quat_rotate_vec3(q: [f64; 4], v: Vec3) -> Vec3 {
    mat3_mul_vec3(&quat_to_mat3(q), v)
}

/// EAI `AimRotation`: minimal-arc rotation from `orig` to `aim`, clamped to `max_angle_rad`.
fn aim_rotation_clamped(orig: Vec3, aim: Vec3, max_angle_rad: f64) -> [f64; 4] {
    let lo = vec3_norm(orig);
    let la = vec3_norm(aim);
    if lo < 1e-6 || la < 1e-6 {
        return QUAT_IDENTITY;
    }
    let u = vec3_scale(orig, 1.0 / lo);
    let v = vec3_scale(aim, 1.0 / la);
    let axis_raw = vec3_cross(u, v);
    let sine = vec3_norm(axis_raw);
    let cosine = vec3_dot(u, v).clamp(-1.0, 1.0);
    if sine < 1e-5 {
        return QUAT_IDENTITY;
    }
    let axis = vec3_scale(axis_raw, 1.0 / sine);
    let angle = sine.atan2(cosine).min(max_angle_rad);
    let half = 0.5 * angle;
    let sh = half.sin();
    [axis[0] * sh, axis[1] * sh, axis[2] * sh, half.cos()]
}

fn offset_anchor(anchor: Vec3, axes: &AttachAxes, cm: [f64; 3]) -> Vec3 {
    vec3_add(
        anchor,
        vec3_add(
            vec3_scale(axes.right, cm[0]),
            vec3_add(vec3_scale(axes.up, cm[1]), vec3_scale(axes.forward, cm[2])),
        ),
    )
}

fn skeleton_basis_vectors(sk: &Skeleton) -> (Vec3, Vec3) {
    let mut pts = std::collections::HashMap::new();
    for &bname in &[
        "Bip001Pelvis",
        "Bip001Head",
        "Bip001LThigh",
        "Bip001RThigh",
        "Bip001LFoot",
        "Bip001RFoot",
        "Bip001LUpperArm",
        "Bip001RUpperArm",
    ] {
        if let Some(&idx) = sk.index.get(bname) {
            pts.insert(bname.to_string(), mat4_trans(&sk.bind[idx]));
        }
    }
    if pts.len() >= 4 {
        let basis = body_basis(&pts);
        (
            vec3_normalize(mat3_col(&basis, 2)), // forward
            vec3_normalize(mat3_col(&basis, 1)), // up
        )
    } else {
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0])
    }
}

fn bone_frame_from_mats(
    bind_mat: &Mat4,
    world_mat: &Mat4,
    bind_fwd: Vec3,
    bind_up: Vec3,
) -> (Vec3, Vec3, Vec3) {
    let pos = mat4_trans(world_mat);
    let b_rot_t = mat3_transpose(&mat4_rot(bind_mat));
    let w_rot = mat4_rot(world_mat);
    let fwd = vec3_normalize(mat3_mul_vec3(&w_rot, mat3_mul_vec3(&b_rot_t, bind_fwd)));
    let up = vec3_normalize(mat3_mul_vec3(&w_rot, mat3_mul_vec3(&b_rot_t, bind_up)));
    (pos, fwd, up)
}

/// Computes the exact 3D lip center in `Bip001Head`-local bind space from the character's
/// `A` (channel 0) and `O` (channel 4) facial morph vertices if available on disk.
fn detect_lip_local_in_head(sk: &Skeleton, head_idx: usize) -> Option<Vec3> {
    let md = sk.mesh_dir.as_ref()?;
    let pos_raw = fs::read(md.join("Position.buf")).ok()?;
    let mi_raw = fs::read(md.join("MorphIndices.buf")).ok()?;
    let del_raw = fs::read(md.join("MorphDeltas.buf")).ok()?;
    let m_cnt = mi_raw.len() / 4;
    let total_v = pos_raw.len() / 12;
    if m_cnt == 0 || total_v == 0 || del_raw.len() < m_cnt * 16 * 16 {
        return None;
    }

    let mut sum = [0.0_f64; 3];
    let mut w_sum = 0.0_f64;
    for i in 0..m_cnt {
        let vi = u32::from_le_bytes(mi_raw[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
        if vi >= total_v {
            continue;
        }
        let d_base = i * 16 * 16;
        // Channel 0 ('A') and Channel 4 ('O')
        let norm_ch = |ch: usize| -> f64 {
            let o = d_base + ch * 16;
            let dx = f32::from_le_bytes(del_raw[o..o + 4].try_into().unwrap()) as f64;
            let dy = f32::from_le_bytes(del_raw[o + 4..o + 8].try_into().unwrap()) as f64;
            let dz = f32::from_le_bytes(del_raw[o + 8..o + 12].try_into().unwrap()) as f64;
            (dx * dx + dy * dy + dz * dz).sqrt()
        };
        let w = norm_ch(0) + norm_ch(4);
        if w < 0.20 {
            continue;
        }
        let po = vi * 12;
        let px = f32::from_le_bytes(pos_raw[po..po + 4].try_into().unwrap()) as f64;
        let py = f32::from_le_bytes(pos_raw[po + 4..po + 8].try_into().unwrap()) as f64;
        let pz = f32::from_le_bytes(pos_raw[po + 8..po + 12].try_into().unwrap()) as f64;
        sum[0] += px * w;
        sum[1] += py * w;
        sum[2] += pz * w;
        w_sum += w;
    }
    if w_sum < 1e-4 {
        return None;
    }
    let lip_bind = [sum[0] / w_sum, sum[1] / w_sum, sum[2] / w_sum];
    let head_pos = mat4_trans(&sk.bind[head_idx]);
    if vec3_norm(vec3_sub(lip_bind, head_pos)) > 25.0 {
        return None;
    }
    let inv_head = mat4_inv_affine(&sk.bind[head_idx]);
    Some(mat4_transform_point(&inv_head, lip_bind))
}

fn partner_mouth_entrance(
    partner_sk: &Skeleton,
    p_world_frame: &[Mat4],
    pmat: &Mat4,
    p_head_i: usize,
    p_neck_i: Option<usize>,
    p_bfwd: Vec3,
    p_bup: Vec3,
    lip_local_head: Option<Vec3>,
    attach_offset: [f64; 3],
) -> MouthEntrance {
    let pw_head = mat4_mul(pmat, &p_world_frame[p_head_i]);
    let (ph_pos, ph_fwd, ph_up) =
        bone_frame_from_mats(&partner_sk.bind[p_head_i], &pw_head, p_bfwd, p_bup);
    let mut up = if let Some(ni) = p_neck_i {
        let pw_neck = mat4_mul(pmat, &p_world_frame[ni]);
        let d = vec3_sub(ph_pos, mat4_trans(&pw_neck));
        if vec3_norm(d) > 0.5 {
            vec3_normalize(d)
        } else {
            ph_up
        }
    } else {
        ph_up
    };
    let out_raw = vec3_sub(ph_fwd, vec3_scale(up, vec3_dot(ph_fwd, up)));
    let outward = if vec3_norm(out_raw) > 1e-4 {
        vec3_normalize(out_raw)
    } else {
        ph_fwd
    };
    let right_raw = vec3_cross(up, outward);
    let right = if vec3_norm(right_raw) > 1e-4 {
        vec3_normalize(right_raw)
    } else {
        [1.0, 0.0, 0.0]
    };
    up = vec3_normalize(vec3_cross(outward, right));

    let raw_center = if let Some(loc) = lip_local_head {
        mat4_transform_point(&pw_head, loc)
    } else {
        // Calibrated WuWa Bip001Head -> Lip offset (+6.0 cm forward, +0.3 cm up)
        vec3_add(ph_pos, vec3_add(vec3_scale(outward, 6.0), vec3_scale(up, 0.3)))
    };
    let axes = AttachAxes {
        right,
        up,
        forward: outward,
    };
    MouthEntrance {
        center: offset_anchor(raw_center, &axes, attach_offset),
        axes,
        half_width_cm: 1.8,
        half_height_cm: 0.75,
    }
}

/// Detects the anatomical pelvic/vaginal canal orifice in `Bip001Pelvis`-local bind space and
/// returns `(pelvis_local_orifice_cm, hip_scale_s)` across all female body scales (`FemaleS`..`FemaleXL`).
/// Directly shares the exact 3D vestibule center `[x_c, y_orifice, z_orifice]` with `V_Spread`
/// vulva parting and One-Click Pose Auto-Align so shaft entry and parted opening coincide 1:1.
fn detect_pelvis_local_in_hips(
    sk: &Skeleton,
    pelvis_idx: usize,
    _p_bfwd: Vec3,
) -> Option<(Vec3, f64)> {
    let md = sk.mesh_dir.as_ref()?;
    let (bind_orifice, s) = crate::face_morph::detect_female_vulva_orifice_bind(sk, md)?;
    let inv_pelvis = mat4_inv_affine(&sk.bind[pelvis_idx]);
    Some((mat4_transform_point(&inv_pelvis, bind_orifice), s))
}

/// Evaluates rotated 3D alignment points in world space (`cm`) for One-Click Pose Auto-Align:
/// returns `(host_phallus_entry_pt, host_phallus_base_pt, partner_target_anchor_pt)` at a given
/// frame using the exact rotated `Bip001DihBase..DihTip` (or virtual shaft) and mesh-detected
/// 3D vulva / lip / cleavage / foot / armpit / palm anchors.
pub struct PoseAlignContext {
    h_bfwd: Vec3,
    h_bup: Vec3,
    p_bfwd: Vec3,
    p_bup: Vec3,
    h_pelvis_i: usize,
    p_pelvis_i: usize,
    p_head_i: usize,
    p_neck_i: Option<usize>,
    dih_base_i: Option<usize>,
    dih_tip_i: Option<usize>,
    lip_local_head: Option<Vec3>,
    pelvis_local_hips: Option<(Vec3, f64)>,
    breast_roots: (Option<usize>, Option<usize>),
}

impl PoseAlignContext {
    pub fn new(host_sk: &Skeleton, partner_sk: &Skeleton) -> Self {
        let (h_bfwd, h_bup) = skeleton_basis_vectors(host_sk);
        let (p_bfwd, p_bup) = skeleton_basis_vectors(partner_sk);
        let h_pelvis_i = host_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
        let p_pelvis_i = partner_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
        let p_head_i = partner_sk
            .index
            .get("Bip001Head")
            .copied()
            .unwrap_or(p_pelvis_i);
        let p_neck_i = partner_sk.index.get("Bip001Neck").copied();
        Self {
            h_bfwd,
            h_bup,
            p_bfwd,
            p_bup,
            h_pelvis_i,
            p_pelvis_i,
            p_head_i,
            p_neck_i,
            dih_base_i: host_sk.index.get("Bip001DihBase").copied(),
            dih_tip_i: host_sk.index.get("Bip001DihTip").copied(),
            lip_local_head: detect_lip_local_in_head(partner_sk, p_head_i),
            pelvis_local_hips: detect_pelvis_local_in_hips(partner_sk, p_pelvis_i, p_bfwd),
            breast_roots: find_partner_breast_roots(partner_sk),
        }
    }

    /// Returns `(phallus_base, phallus_tip, phallus_pelvic_entry)` in host world space (`cm`).
    pub fn host_phallus_points(&self, host_sk: &Skeleton, h_frame: &[Mat4]) -> (Vec3, Vec3, Vec3) {
        let (b, t) = if let (Some(bi), Some(ti)) = (self.dih_base_i, self.dih_tip_i) {
            (mat4_trans(&h_frame[bi]), mat4_trans(&h_frame[ti]))
        } else {
            let (hp_pos, hp_fwd, hp_up) = bone_frame_from_mats(
                &host_sk.bind[self.h_pelvis_i],
                &h_frame[self.h_pelvis_i],
                self.h_bfwd,
                self.h_bup,
            );
            let r_pelv = mat3_mul(
                &mat4_rot(&h_frame[self.h_pelvis_i]),
                &mat3_transpose(&mat4_rot(&host_sk.bind[self.h_pelvis_i])),
            );
            let virtual_shaft =
                vec3_add(vec3_scale(self.h_bfwd, 17.8), vec3_scale(self.h_bup, 3.0));
            let base = vec3_sub(vec3_add(hp_pos, vec3_scale(hp_fwd, 2.5)), vec3_scale(hp_up, 9.5));
            let tip = vec3_add(base, mat3_mul_vec3(&r_pelv, virtual_shaft));
            (base, tip)
        };
        // At median pelvic thrust, the vaginal orifice sits ~42% from shaft base toward tip
        // so the shaft enters coaxially (~58% depth) with natural exterior base clearance.
        let entry = vec3_add(b, vec3_scale(vec3_sub(t, b), 0.42));
        (b, t, entry)
    }

    /// Returns the partner's rotated 3D anatomical target point under placement `pmat`.
    pub fn partner_anchor_point(
        &self,
        partner_sk: &Skeleton,
        p_frame: &[Mat4],
        pmat: &Mat4,
        mode: &str,
        probe_base: Vec3,
    ) -> Vec3 {
        let zero = [0.0; 3];
        match mode {
            "mouth" => {
                partner_mouth_entrance(
                    partner_sk,
                    p_frame,
                    pmat,
                    self.p_head_i,
                    self.p_neck_i,
                    self.p_bfwd,
                    self.p_bup,
                    self.lip_local_head,
                    zero,
                )
                .center
            }
            "chest" | "chest_mouth" => {
                partner_cleavage_anchor(
                    partner_sk,
                    p_frame,
                    pmat,
                    self.p_bfwd,
                    self.p_bup,
                    self.breast_roots,
                    zero,
                )
                .0
            }
            "foot" => partner_foot_anchor(partner_sk, p_frame, pmat, probe_base, "auto", zero, zero)
                .map(|x| x.0)
                .unwrap_or_else(|| mat4_trans(&mat4_mul(pmat, &p_frame[self.p_pelvis_i]))),
            "armpit" => {
                partner_armpit_anchor(
                    partner_sk,
                    p_frame,
                    pmat,
                    probe_base,
                    self.p_bfwd,
                    self.p_bup,
                    zero,
                )
                .map(|x| x.0)
                .unwrap_or_else(|| mat4_trans(&mat4_mul(pmat, &p_frame[self.p_pelvis_i])))
            }
            "left_hand" => partner_palm_anchor(partner_sk, p_frame, pmat, true, zero)
                .map(|x| x.0)
                .unwrap_or_else(|| mat4_trans(&mat4_mul(pmat, &p_frame[self.p_pelvis_i]))),
            "right_hand" => partner_palm_anchor(partner_sk, p_frame, pmat, false, zero)
                .map(|x| x.0)
                .unwrap_or_else(|| mat4_trans(&mat4_mul(pmat, &p_frame[self.p_pelvis_i]))),
            _ => {
                partner_pelvic_anchor(
                    partner_sk,
                    p_frame,
                    pmat,
                    self.p_pelvis_i,
                    self.p_bfwd,
                    self.p_bup,
                    self.pelvis_local_hips,
                    zero,
                )
                .0
            }
        }
    }
}

/// Solves for the internal virtual canal aim target `E + s * C` while constraining the perpendicular
/// offset at the entrance `E` to `<= 1.65 cm`, so the shaft always passes cleanly through the
/// opening `E` at steep angles while turning perpendicular into `C` as the base approaches `E`.
#[inline]
fn virtual_canal_aim_target(
    probe_base: Vec3,
    entrance: Vec3,
    canal_inward: Vec3,
    shaft_len: f64,
) -> Vec3 {
    let v = vec3_sub(entrance, probe_base);
    let d = vec3_norm(v);
    if d >= shaft_len || d < 1e-4 {
        return if d < 1e-4 {
            vec3_add(entrance, vec3_scale(canal_inward, shaft_len))
        } else {
            entrance
        };
    }
    let b_proj = vec3_dot(v, canal_inward);
    let disc = (b_proj * b_proj + (shaft_len * shaft_len - d * d)).max(0.0);
    let mut s = (-b_proj + disc.sqrt()).clamp(0.0, shaft_len * 0.90);

    // Constrain perpendicular miss at entrance E: miss ≈ (d * s * sin_theta) / (d + s) <= 1.65 cm
    let cos_t = (b_proj / d).clamp(-1.0, 1.0);
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    const MAX_ENTRANCE_MISS_CM: f64 = 1.65;
    if d * sin_t > MAX_ENTRANCE_MISS_CM + 1e-4 {
        let s_cap = (MAX_ENTRANCE_MISS_CM * d) / (d * sin_t - MAX_ENTRANCE_MISS_CM);
        s = s.min(s_cap);
    }
    vec3_add(entrance, vec3_scale(canal_inward, s))
}

/// Clamps the projected internal shaft tip inside an anatomical safe corridor around `entrance`
/// (preventing upward belly-wall or nasal/cheek pierce-out when a paired animation lifts the
/// partner higher than the host's pelvis) while keeping entrance radial miss `<= max_miss_cm`.
#[allow(clippy::too_many_arguments)]
#[inline]
fn clamp_canal_tip_corridor(
    probe_base: Vec3,
    entrance: Vec3,
    aim_pt: Vec3,
    shaft_len: f64,
    axes: &AttachAxes,
    fwd_range: (f64, f64),
    up_range: (f64, f64),
    max_lat: f64,
    max_miss_cm: f64,
    mid_fwd_max: Option<f64>,
) -> Vec3 {
    let v_ent = vec3_sub(entrance, probe_base);
    let d = vec3_norm(v_ent);
    if d >= shaft_len - 0.4 || d < 1e-4 {
        return aim_pt;
    }
    let raw_dir = safe_normalize(vec3_sub(aim_pt, probe_base), safe_normalize(v_ent, axes.up));
    let raw_tip = vec3_add(probe_base, vec3_scale(raw_dir, shaft_len));
    let rel = vec3_sub(raw_tip, entrance);
    let u_r = vec3_dot(rel, axes.right);
    let u_up = vec3_dot(rel, axes.up);
    let u_fwd = vec3_dot(rel, axes.forward);

    let mut c_r = u_r.clamp(-max_lat, max_lat);
    let c_up = u_up.clamp(up_range.0, up_range.1);
    let mut c_fwd = u_fwd.clamp(fwd_range.0, fwd_range.1);

    // Also guard the mid-shaft joint (`Bip001DihShaft`, at `0.5 * shaft_len`) so its dorsal
    // surface (`radius ~2.12 cm`) cannot poke through the lower pubic mons before bending.
    if let Some(m_max) = mid_fwd_max {
        let raw_mid = vec3_add(probe_base, vec3_scale(raw_dir, 0.5 * shaft_len));
        let rel_m = vec3_sub(raw_mid, entrance);
        let m_up = vec3_dot(rel_m, axes.up);
        let m_fwd = vec3_dot(rel_m, axes.forward);
        if m_up > 0.10 && m_fwd > m_max {
            c_fwd = (c_fwd - 2.0 * (m_fwd - m_max)).clamp(fwd_range.0, fwd_range.1);
        }
        let m_lat = vec3_dot(rel_m, axes.right);
        if m_up > 0.10 && m_lat.abs() > max_lat * 0.85 {
            c_r = c_r.clamp(-max_lat * 0.85, max_lat * 0.85);
        }
    }

    if (c_r - u_r).abs() < 1e-4 && (c_up - u_up).abs() < 1e-4 && (c_fwd - u_fwd).abs() < 1e-4 {
        return aim_pt;
    }

    let safe_tip = vec3_add(
        entrance,
        vec3_add(
            vec3_scale(axes.right, c_r),
            vec3_add(vec3_scale(axes.up, c_up), vec3_scale(axes.forward, c_fwd)),
        ),
    );
    // Keep the straight rod passing through the entrance gate within `max_miss_cm`.
    let miss_of = |target: Vec3| -> f64 {
        let dir = safe_normalize(vec3_sub(target, probe_base), raw_dir);
        let proj = vec3_dot(v_ent, dir).clamp(0.0, shaft_len);
        vec3_norm(vec3_sub(v_ent, vec3_scale(dir, proj)))
    };
    if miss_of(safe_tip) <= max_miss_cm {
        return safe_tip;
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..8 {
        let mid = 0.5 * (lo + hi);
        let cand = vec3_add(
            vec3_scale(raw_tip, 1.0 - mid),
            vec3_scale(safe_tip, mid),
        );
        if miss_of(cand) <= max_miss_cm {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    vec3_add(vec3_scale(raw_tip, 1.0 - lo), vec3_scale(safe_tip, lo))
}

/// Computes the clamped safe internal tip position when a rigid straight shaft entering steeply
/// from below (`ΔZ` high) would still exit the anterior belly wall or upper palate, allowing the
/// mid-shaft joint (`Bip001DihShaft`) to curve smoothly inside the internal canal.
#[allow(clippy::too_many_arguments)]
#[inline]
fn distal_shaft_corridor_tip(
    probe_base: Vec3,
    aimed_tip: Vec3,
    entrance: Vec3,
    shaft_len: f64,
    axes: &AttachAxes,
    fwd_range: (f64, f64),
    up_range: (f64, f64),
    max_lat: f64,
) -> Option<Vec3> {
    let d = vec3_norm(vec3_sub(entrance, probe_base));
    if d >= shaft_len - 0.5 || d < 1e-4 {
        return None;
    }
    let rel = vec3_sub(aimed_tip, entrance);
    let u_r = vec3_dot(rel, axes.right);
    let u_up = vec3_dot(rel, axes.up);
    let u_fwd = vec3_dot(rel, axes.forward);
    let c_r = u_r.clamp(-max_lat, max_lat);
    let c_up = u_up.clamp(up_range.0, up_range.1);
    let c_fwd = u_fwd.clamp(fwd_range.0, fwd_range.1);
    if (c_r - u_r).abs() < 1e-4 && (c_up - u_up).abs() < 1e-4 && (c_fwd - u_fwd).abs() < 1e-4 {
        return None;
    }
    Some(vec3_add(
        entrance,
        vec3_add(
            vec3_scale(axes.right, c_r),
            vec3_add(vec3_scale(axes.up, c_up), vec3_scale(axes.forward, c_fwd)),
        ),
    ))
}

/// Calibrated WuWa `PelvicAnchor` in cm using bind-calibrated `Bip001Pelvis` axes (avoiding the
/// static `+11..18°` forward bind tilt of `Bip001Spine - hips` that would push the shaft toward
/// the anterior belly skin, while still pulling backward during lumbar hyperlordosis).
fn partner_pelvic_anchor(
    partner_sk: &Skeleton,
    p_world_frame: &[Mat4],
    pmat: &Mat4,
    p_pelvis_i: usize,
    p_bfwd: Vec3,
    p_bup: Vec3,
    pelvis_local_hips: Option<(Vec3, f64)>,
    attach_offset: [f64; 3],
) -> (Vec3, AttachAxes, f64) {
    let pw_pelvis = mat4_mul(pmat, &p_world_frame[p_pelvis_i]);
    let (pp_pos, pp_fwd, pp_up) =
        bone_frame_from_mats(&partner_sk.bind[p_pelvis_i], &pw_pelvis, p_bfwd, p_bup);
    let detected_s = pelvis_local_hips.map(|(_, s)| s);

    let (Some(&li), Some(&ri)) = (
        partner_sk.index.get("Bip001LThigh"),
        partner_sk.index.get("Bip001RThigh"),
    ) else {
        let axes = AttachAxes {
            right: vec3_normalize(vec3_cross(pp_up, pp_fwd)),
            up: pp_up,
            forward: pp_fwd,
        };
        let raw = if let Some((loc, _)) = pelvis_local_hips {
            mat4_transform_point(&pw_pelvis, loc)
        } else {
            vec3_add(pp_pos, vec3_sub(vec3_scale(pp_fwd, 0.2), vec3_scale(pp_up, 5.4)))
        };
        return (offset_anchor(raw, &axes, attach_offset), axes, detected_s.unwrap_or(1.0));
    };

    let left = mat4_trans(&mat4_mul(pmat, &p_world_frame[li]));
    let right_hip = mat4_trans(&mat4_mul(pmat, &p_world_frame[ri]));
    let across = vec3_sub(right_hip, left);
    let width = vec3_norm(across);
    let hip_scale = detected_s.unwrap_or_else(|| (width / 14.0).clamp(0.65, 1.80));
    if width < 1.0 {
        let axes = AttachAxes {
            right: vec3_normalize(vec3_cross(pp_up, pp_fwd)),
            up: pp_up,
            forward: pp_fwd,
        };
        return (offset_anchor(pp_pos, &axes, attach_offset), axes, hip_scale);
    }
    let across_u = vec3_scale(across, 1.0 / width);
    let hips = vec3_scale(vec3_add(left, right_hip), 0.5);

    // Bind-calibrated pelvis vertical axis (`0°` static forward bias across all female rigs),
    // pulling gently backward when `Bip001Spine` arches into lumbar lordosis so the upper shaft
    // follows the deformed lower abdomen without ever leaning forward on spine crunches.
    let mut base_up = pp_up;
    if let Some(&si) = partner_sk.index.get("Bip001Spine") {
        let pw_spine = mat4_mul(pmat, &p_world_frame[si]);
        let (_, _, sp_up) =
            bone_frame_from_mats(&partner_sk.bind[si], &pw_spine, p_bfwd, p_bup);
        let arch_back = vec3_dot(sp_up, pp_fwd).min(0.0);
        if arch_back < -1e-3 {
            base_up = safe_normalize(
                vec3_add(pp_up, vec3_scale(pp_fwd, 0.42 * arch_back)),
                pp_up,
            );
        }
    }

    let up_ortho = vec3_sub(base_up, vec3_scale(across_u, vec3_dot(base_up, across_u)));
    let up = if vec3_norm(up_ortho) > 1e-4 {
        vec3_normalize(up_ortho)
    } else {
        pp_up
    };
    let mut forward = vec3_normalize(vec3_cross(across_u, up));
    if vec3_dot(forward, pp_fwd) < 0.0 {
        forward = vec3_scale(forward, -1.0);
    }
    let right = vec3_normalize(vec3_cross(up, forward));
    let axes = AttachAxes { right, up, forward };
    let raw = if let Some((loc, _)) = pelvis_local_hips {
        mat4_transform_point(&pw_pelvis, loc)
    } else {
        vec3_add(
            hips,
            vec3_scale(vec3_sub(vec3_scale(forward, 0.06), vec3_scale(up, 0.37)), width),
        )
    };
    (offset_anchor(raw, &axes, attach_offset), axes, hip_scale)
}

/// EAI `PalmAnchor` + `PalmAxes` adapted to WuWa cm coordinates, with adjustable wrist->finger %.
fn partner_palm_anchor(
    partner_sk: &Skeleton,
    p_world_frame: &[Mat4],
    pmat: &Mat4,
    left_side: bool,
    attach_offset: [f64; 3],
) -> Option<(Vec3, AttachAxes)> {
    partner_palm_anchor_pct(partner_sk, p_world_frame, pmat, left_side, 55.0, attach_offset)
}

fn partner_palm_anchor_pct(
    partner_sk: &Skeleton,
    p_world_frame: &[Mat4],
    pmat: &Mat4,
    left_side: bool,
    palm_pct: f64,
    attach_offset: [f64; 3],
) -> Option<(Vec3, AttachAxes)> {
    let prefix = if left_side { "Bip001L" } else { "Bip001R" };
    let hand_i = *partner_sk.index.get(&format!("{prefix}Hand"))?;
    let mid_i = *partner_sk.index.get(&format!("{prefix}Finger2"))?;
    let wrist = mat4_trans(&mat4_mul(pmat, &p_world_frame[hand_i]));
    let middle = mat4_trans(&mat4_mul(pmat, &p_world_frame[mid_i]));
    let frac = (palm_pct / 100.0).clamp(0.0, 1.15);
    let raw = vec3_add(wrist, vec3_scale(vec3_sub(middle, wrist), frac));

    let up_v = vec3_sub(middle, wrist);
    let up = if vec3_norm(up_v) > 1e-4 {
        vec3_normalize(up_v)
    } else {
        [0.0, 0.0, 1.0]
    };

    let axes = if let (Some(&idx_i), Some(&lit_i)) = (
        partner_sk.index.get(&format!("{prefix}Finger1")),
        partner_sk.index.get(&format!("{prefix}Finger4")),
    ) {
        let index_p = mat4_trans(&mat4_mul(pmat, &p_world_frame[idx_i]));
        let little_p = mat4_trans(&mat4_mul(pmat, &p_world_frame[lit_i]));
        let side = vec3_sub(little_p, index_p);
        let fwd_raw = vec3_cross(side, up);
        if vec3_norm(fwd_raw) > 1e-4 {
            let mut forward = vec3_normalize(fwd_raw);
            if !left_side {
                forward = vec3_scale(forward, -1.0);
            }
            let right = vec3_normalize(vec3_cross(up, forward));
            AttachAxes { right, up, forward }
        } else {
            AttachAxes {
                right: [1.0, 0.0, 0.0],
                up,
                forward: [0.0, 1.0, 0.0],
            }
        }
    } else {
        AttachAxes {
            right: [1.0, 0.0, 0.0],
            up,
            forward: [0.0, 1.0, 0.0],
        }
    };

    Some((offset_anchor(raw, &axes, attach_offset), axes))
}

fn find_partner_breast_roots(partner_sk: &Skeleton) -> (Option<usize>, Option<usize>) {
    let mut left_b: Option<usize> = None;
    let mut right_b: Option<usize> = None;
    for (i, n) in partner_sk.names.iter().enumerate() {
        let is_br = (n.contains("Chest") && !n.contains("Piao"))
            || n.starts_with("ZSpring_Spine_")
            || n.to_ascii_lowercase().contains("breast");
        if !is_br {
            continue;
        }
        let p = partner_sk.parents[i];
        if p >= 0 {
            let pn = &partner_sk.names[p as usize];
            if (pn.contains("Chest") && !pn.contains("Piao"))
                || pn.starts_with("ZSpring_Spine_")
                || pn.to_ascii_lowercase().contains("breast")
            {
                continue;
            }
        }
        let bx = mat4_trans(&partner_sk.bind[i])[0];
        if bx > 0.8 && left_b.is_none() {
            left_b = Some(i);
        } else if bx < -0.8 && right_b.is_none() {
            right_b = Some(i);
        }
    }
    (left_b, right_b)
}

fn partner_cleavage_anchor(
    partner_sk: &Skeleton,
    p_world_frame: &[Mat4],
    pmat: &Mat4,
    p_bfwd: Vec3,
    p_bup: Vec3,
    breast_roots: (Option<usize>, Option<usize>),
    attach_offset: [f64; 3],
) -> (Vec3, AttachAxes) {
    let sp_i = partner_sk
        .index
        .get("Bip001Spine2")
        .or_else(|| partner_sk.index.get("Bip001Spine1"))
        .or_else(|| partner_sk.index.get("Bip001Pelvis"))
        .copied()
        .unwrap_or(0);
    let pw_sp = mat4_mul(pmat, &p_world_frame[sp_i]);
    let (sp_pos, sp_fwd, sp_up) = bone_frame_from_mats(&partner_sk.bind[sp_i], &pw_sp, p_bfwd, p_bup);
    let right = safe_normalize(vec3_cross(sp_up, sp_fwd), [1.0, 0.0, 0.0]);
    let axes = AttachAxes {
        right,
        up: sp_up,
        forward: sp_fwd,
    };
    let raw = if let (Some(li), Some(ri)) = breast_roots {
        let lp = mat4_trans(&mat4_mul(pmat, &p_world_frame[li]));
        let rp = mat4_trans(&mat4_mul(pmat, &p_world_frame[ri]));
        let mid = vec3_scale(vec3_add(lp, rp), 0.5);
        vec3_add(mid, vec3_scale(sp_fwd, 2.8))
    } else {
        vec3_sub(vec3_add(sp_pos, vec3_scale(sp_fwd, 10.8)), vec3_scale(sp_up, 1.2))
    };
    (offset_anchor(raw, &axes, attach_offset), axes)
}

fn partner_foot_anchor(
    partner_sk: &Skeleton,
    p_world_frame: &[Mat4],
    pmat: &Mat4,
    probe_base: Vec3,
    foot_mode: &str,
    foot_sole_rot: [f64; 3],
    attach_offset: [f64; 3],
) -> Option<(Vec3, AttachAxes, bool)> {
    let lf = *partner_sk.index.get("Bip001LFoot")?;
    let rf = *partner_sk.index.get("Bip001RFoot")?;
    let lt = partner_sk.index.get("Bip001LToe0").copied().unwrap_or(lf);
    let rt = partner_sk.index.get("Bip001RToe0").copied().unwrap_or(rf);

    let l_ank = mat4_trans(&mat4_mul(pmat, &p_world_frame[lf]));
    let r_ank = mat4_trans(&mat4_mul(pmat, &p_world_frame[rf]));
    let l_toe = mat4_trans(&mat4_mul(pmat, &p_world_frame[lt]));
    let r_toe = mat4_trans(&mat4_mul(pmat, &p_world_frame[rt]));

    let l_arch = vec3_add(vec3_scale(l_ank, 0.45), vec3_scale(l_toe, 0.55));
    let r_arch = vec3_add(vec3_scale(r_ank, 0.45), vec3_scale(r_toe, 0.55));
    let arch_gap = vec3_norm(vec3_sub(r_arch, l_arch));

    let use_double = match foot_mode.trim().to_ascii_lowercase().as_str() {
        "double_foot" | "double" => true,
        "single_sole" | "single" => false,
        _ => arch_gap <= 16.5,
    };

    if use_double {
        let center = vec3_scale(vec3_add(l_arch, r_arch), 0.5);
        let right = safe_normalize(vec3_sub(r_arch, l_arch), [1.0, 0.0, 0.0]);
        let fwd_toe = safe_normalize(
            vec3_add(vec3_sub(l_toe, l_ank), vec3_sub(r_toe, r_ank)),
            [0.0, -1.0, 0.0],
        );
        let up = safe_normalize(vec3_cross(fwd_toe, right), [0.0, 0.0, 1.0]);
        let forward = safe_normalize(vec3_cross(right, up), fwd_toe);
        let axes = AttachAxes { right, up, forward };
        Some((offset_anchor(center, &axes, attach_offset), axes, true))
    } else {
        let dl = vec3_norm(vec3_sub(l_arch, probe_base));
        let dr = vec3_norm(vec3_sub(r_arch, probe_base));
        let (ank, toe, arch, is_left) = if dl <= dr {
            (l_ank, l_toe, l_arch, true)
        } else {
            (r_ank, r_toe, r_arch, false)
        };
        let mut forward = safe_normalize(vec3_sub(toe, ank), [0.0, -1.0, 0.0]);
        let side_hint = if is_left { [1.0, 0.0, 0.0] } else { [-1.0, 0.0, 0.0] };
        let mut up = safe_normalize(vec3_cross(forward, side_hint), [0.0, 0.0, 1.0]);
        let mut right = safe_normalize(vec3_cross(up, forward), [1.0, 0.0, 0.0]);
        // Apply high-heel sole plane rotation (pitch / roll / yaw in degrees)
        if foot_sole_rot[0].abs() + foot_sole_rot[1].abs() + foot_sole_rot[2].abs() > 1e-3 {
            let rp = crate::math::rotations_about(right, foot_sole_rot[0].to_radians());
            forward = mat3_mul_vec3(&rp, forward);
            up = mat3_mul_vec3(&rp, up);
            let rr = crate::math::rotations_about(forward, foot_sole_rot[1].to_radians());
            right = mat3_mul_vec3(&rr, right);
            up = mat3_mul_vec3(&rr, up);
            let ry = crate::math::rotations_about(up, foot_sole_rot[2].to_radians());
            right = mat3_mul_vec3(&ry, right);
            forward = mat3_mul_vec3(&ry, forward);
        }
        // Keep sole contact point flush outside the anti-clip sole plane (+2.2 cm clearance)
        let sole_pt = vec3_sub(arch, vec3_scale(up, 2.2));
        let axes = AttachAxes { right, up, forward };
        Some((offset_anchor(sole_pt, &axes, attach_offset), axes, false))
    }
}

fn partner_armpit_anchor(
    partner_sk: &Skeleton,
    p_world_frame: &[Mat4],
    pmat: &Mat4,
    probe_base: Vec3,
    p_bfwd: Vec3,
    p_bup: Vec3,
    attach_offset: [f64; 3],
) -> Option<(Vec3, AttachAxes, bool)> {
    let lu = *partner_sk.index.get("Bip001LUpperArm")?;
    let ru = *partner_sk.index.get("Bip001RUpperArm")?;
    let sp = partner_sk
        .index
        .get("Bip001Spine2")
        .or_else(|| partner_sk.index.get("Bip001Spine1"))
        .copied()
        .unwrap_or(0);
    let pw_sp = mat4_mul(pmat, &p_world_frame[sp]);
    let (sp_pos, sp_fwd, sp_up) = bone_frame_from_mats(&partner_sk.bind[sp], &pw_sp, p_bfwd, p_bup);
    let l_sh = mat4_trans(&mat4_mul(pmat, &p_world_frame[lu]));
    let r_sh = mat4_trans(&mat4_mul(pmat, &p_world_frame[ru]));
    let l_ax = vec3_add(
        vec3_add(vec3_scale(l_sh, 0.68), vec3_scale(sp_pos, 0.32)),
        vec3_sub(vec3_scale(sp_fwd, 1.8), vec3_scale(sp_up, 3.4)),
    );
    let r_ax = vec3_add(
        vec3_add(vec3_scale(r_sh, 0.68), vec3_scale(sp_pos, 0.32)),
        vec3_sub(vec3_scale(sp_fwd, 1.8), vec3_scale(sp_up, 3.4)),
    );
    let is_left = vec3_norm(vec3_sub(l_ax, probe_base)) <= vec3_norm(vec3_sub(r_ax, probe_base));
    let pt = if is_left { l_ax } else { r_ax };
    let right = safe_normalize(vec3_cross(sp_up, sp_fwd), [1.0, 0.0, 0.0]);
    let axes = AttachAxes {
        right,
        up: sp_up,
        forward: sp_fwd,
    };
    Some((offset_anchor(pt, &axes, attach_offset), axes, is_left))
}

/// Measured Ryu shaft cross-section radius (cm) at normalized axial position `s` in `0.0..=1.0`.
fn shaft_radius_cm(s: f64) -> f64 {
    let s = s.clamp(0.0, 1.0);
    if s < 0.86 {
        2.12
    } else {
        let t = ((s - 0.86) / 0.14).clamp(0.0, 1.0);
        // Smooth glans taper toward rounded tip
        2.05 * (1.0 - 0.52 * t * t)
    }
}

/// EAI `OpeningForThickness` in cm (soft knee at 1.8 cm).
fn opening_for_thickness_cm(thickness_cm: f64) -> f64 {
    if !thickness_cm.is_finite() || thickness_cm <= 0.0 {
        return 0.0;
    }
    const KNEE_CM: f64 = 1.8;
    if thickness_cm <= KNEE_CM {
        thickness_cm
    } else {
        KNEE_CM + KNEE_CM * (1.0 - (-(thickness_cm - KNEE_CM) / KNEE_CM).exp())
    }
}

/// EAI `LipOpening` anti-flapping state machine with front-entry insertion check,
/// dynamic vertical aperture retention, 0.12 s missing-contact grace, and asymmetric smoothing.
#[derive(Clone, Copy, Default)]
struct LipOpeningState {
    touching: bool,
    opening_cm: f64,
    requested_cm: f64,
    missing_time: f64,
}

impl LipOpeningState {
    fn has_entered(&self) -> bool {
        self.requested_cm > 0.0
    }

    fn step_frame(
        &mut self,
        mouth: &MouthEntrance,
        base_world: Vec3,
        tip_world: Vec3,
        dt: f64,
    ) {
        let to_lip = |w: Vec3| -> Vec3 {
            let d = vec3_sub(w, mouth.center);
            [
                vec3_dot(d, mouth.axes.right),
                vec3_dot(d, mouth.axes.up),
                vec3_dot(d, mouth.axes.forward),
            ]
        };
        let b_lip = to_lip(base_world);
        let t_lip = to_lip(tip_world);
        let seg = vec3_sub(t_lip, b_lip);
        let seg_len = vec3_norm(seg);

        // Front-entry requirement: groin base must sit in front of lip plane (z >= -2.0 cm)
        // and shaft must advance inward toward the mouth (b_lip.z > t_lip.z + 0.2 cm).
        let front_oriented = seg_len >= 4.0 && b_lip[2] >= -2.0 && (b_lip[2] - t_lip[2]) > 0.2;

        let mut contact = false;
        let mut retained = false;
        let mut inserted = false;
        let mut sample_cm = 0.0;

        if front_oriented {
            let axis = vec3_scale(seg, 1.0 / seg_len);
            // Closest point on shaft segment [b_lip, t_lip] to lip origin (0, 0, 0)
            let s_origin = (-vec3_dot(b_lip, axis) / seg_len).clamp(0.0, 1.0);
            let closest = vec3_add(b_lip, vec3_scale(seg, s_origin));
            let r_here = shaft_radius_cm(s_origin);

            let pad_x = mouth.half_width_cm * 0.85 + r_here;
            let pad_y = mouth.half_height_cm + r_here;
            contact = closest[0].abs() <= pad_x
                && closest[1].abs() <= pad_y
                && closest[2] >= -4.5
                && closest[2] <= r_here + 0.6;

            let min_z = t_lip[2].min(closest[2]);
            let inside = contact && min_z <= 0.45;
            if contact {
                let already = self.has_entered();
                inserted = !already && inside;
                if inserted || already {
                    // EAI ShaftThickness: measure cross-section perpendicular to shaft axis at mouth
                    let lat_err = (closest[0] * closest[0] + closest[1] * closest[1] * 0.35).sqrt();
                    let eff_r = (r_here * 1.08).max(0.8);
                    let chord = if lat_err < eff_r {
                        2.0 * (eff_r * eff_r - lat_err * lat_err).sqrt()
                    } else {
                        0.6
                    };
                    // Scale smoothly with insertion depth near the lips so initial kiss/entry is silky
                    let depth_cm = (0.6 - min_z).clamp(0.0, 2.4);
                    let depth_fac = (0.35 + 0.65 * (depth_cm / 2.4)).clamp(0.35, 1.0);
                    sample_cm = opening_for_thickness_cm(chord * depth_fac);
                }
            } else if self.touching {
                let open_half_y =
                    (mouth.half_height_cm + 0.45 + r_here).max(self.opening_cm * 0.75 + 0.45 + r_here);
                let open_half_x = mouth.half_width_cm + 0.55 + r_here;
                retained = closest[0].abs() <= open_half_x
                    && closest[1].abs() <= open_half_y
                    && closest[2] >= -5.5
                    && closest[2] <= r_here + 1.2;
            }
        }

        let elapsed = if dt.is_finite() && dt > 0.0 {
            dt.min(0.05)
        } else {
            1.0 / 30.0
        };
        if contact || (self.touching && retained) {
            self.missing_time = 0.0;
            if contact {
                self.touching = true;
                if inserted || self.has_entered() {
                    if sample_cm > 0.0 && sample_cm.is_finite() {
                        self.requested_cm = sample_cm;
                    } else if !self.has_entered() {
                        self.requested_cm = opening_for_thickness_cm(0.6);
                    }
                }
            }
        } else if self.touching {
            self.missing_time += elapsed;
            if self.missing_time >= 0.12 {
                self.requested_cm = 0.0;
                self.touching = false;
            }
        }
        let release = if self.touching { 5.0 } else { 12.0 };
        let rate = if self.requested_cm > self.opening_cm {
            20.0
        } else {
            release
        };
        self.opening_cm += (self.requested_cm - self.opening_cm) * (1.0 - (-rate * elapsed).exp());
    }
}

fn sample_track_value(seq: &[f32], frame: usize, total_frames: usize) -> f32 {
    if seq.is_empty() {
        return 0.0;
    }
    if seq.len() == total_frames {
        return seq[frame];
    }
    let idx = ((frame as f64) * ((seq.len() - 1) as f64) / ((total_frames.max(1) - 1).max(1) as f64))
        .round() as usize;
    seq[idx.min(seq.len() - 1)]
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_pair_contact_and_apply_mouth(
    host_sk: &Skeleton,
    host_clip: &mut Clip,
    host_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    partner_sk: &Skeleton,
    partner_clip: &mut Clip,
    partner_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    placement: [f64; 4],
    attach_mode: &str,
    attach_offset: [f64; 3],
) -> ContactAnalysis {
    analyze_pair_contact_and_apply_mouth_ext(
        host_sk,
        host_clip,
        host_offsets,
        partner_sk,
        partner_clip,
        partner_offsets,
        placement,
        attach_mode,
        attach_offset,
        &AttachExtraParams::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_pair_contact_and_apply_mouth_ext(
    host_sk: &Skeleton,
    host_clip: &mut Clip,
    host_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    partner_sk: &Skeleton,
    partner_clip: &mut Clip,
    partner_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    placement: [f64; 4],
    attach_mode: &str,
    attach_offset: [f64; 3],
    extra: &AttachExtraParams,
) -> ContactAnalysis {
    let target_mode = AttachTarget::parse(attach_mode);
    let dih_base_i = host_sk.index.get("Bip001DihBase").copied();
    let dih_shaft_i = host_sk.index.get("Bip001DihShaft").copied();
    let dih_tip_i = host_sk.index.get("Bip001DihTip").copied();
    let has_dih_rig = dih_base_i.is_some() && dih_tip_i.is_some();

    // Remove any stale auto-aim tracks before computing fresh FK
    if has_dih_rig {
        host_clip.tracks.remove("Bip001DihBase");
        host_clip.tracks.remove("Bip001DihShaft");
        host_clip.tracks.remove("__wai_dih_tgt");
        host_clip.tracks.remove("__wai_dih_base");
    }

    // If host is a 1-frame static pose while partner plays a multi-frame animation and host has
    // an articulated phallus rig, expand host_clip frames so the phallus can track continuously.
    if has_dih_rig
        && target_mode != AttachTarget::Off
        && host_clip.frame_count == 1
        && partner_clip.frame_count > 1
    {
        let new_n = partner_clip.frame_count;
        host_clip.frame_count = new_n;
        host_clip.fps = partner_clip.fps;
        host_clip.loop_anim = partner_clip.loop_anim;
        for tr in host_clip.tracks.values_mut() {
            if let Some(rot) = &mut tr.rotation {
                if rot.len() == 1 {
                    *rot = vec![rot[0]; new_n];
                }
            }
            if let Some(trans) = &mut tr.translation {
                if trans.len() == 1 {
                    *trans = vec![trans[0]; new_n];
                }
            }
        }
    }

    let h_cnt = host_clip.frame_count.max(1);
    let p_cnt = partner_clip.frame_count.max(1);
    let f_cnt = h_cnt.max(p_cnt);
    let fps = partner_clip.fps.max(host_clip.fps).max(15.0);
    let dt = 1.0 / fps;

    let (h_bfwd, h_bup) = skeleton_basis_vectors(host_sk);
    let (p_bfwd, p_bup) = skeleton_basis_vectors(partner_sk);
    let h_pelvis_i = host_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
    let p_pelvis_i = partner_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
    let p_head_i = partner_sk
        .index
        .get("Bip001Head")
        .copied()
        .unwrap_or(p_pelvis_i);
    let p_neck_i = partner_sk.index.get("Bip001Neck").copied();
    let lip_local_head = detect_lip_local_in_head(partner_sk, p_head_i);
    let pelvis_local_hips = detect_pelvis_local_in_hips(partner_sk, p_pelvis_i, p_bfwd);

    let h_world = host_sk.fk(&host_sk.locals_from_clip_with_offsets(host_clip, host_offsets));
    let p_world =
        partner_sk.fk(&partner_sk.locals_from_clip_with_offsets(partner_clip, partner_offsets));
    let pmat = placement_matrix(placement[0], placement[1], placement[2], placement[3]);
    let inv_pmat = mat4_inv_affine(&pmat);

    let virtual_shaft_bind = vec3_add(vec3_scale(h_bfwd, 17.8), vec3_scale(h_bup, 3.0));
    let bind_shaft_dir = if let (Some(bi), Some(ti)) = (dih_base_i, dih_tip_i) {
        vec3_sub(mat4_trans(&host_sk.bind[ti]), mat4_trans(&host_sk.bind[bi]))
    } else {
        virtual_shaft_bind
    };

    if target_mode == AttachTarget::Off {
        let m0 = partner_mouth_entrance(
            partner_sk,
            &p_world[0],
            &pmat,
            p_head_i,
            p_neck_i,
            p_bfwd,
            p_bup,
            lip_local_head,
            attach_offset,
        );
        return ContactAnalysis {
            avg_contact_rate: 0.0,
            engaged_frames: 0,
            mouth_active: false,
            liquid_mode: 0,
            liquid_anchor: [
                mat4_trans(&partner_sk.bind[p_pelvis_i])[0] as f32,
                mat4_trans(&partner_sk.bind[p_pelvis_i])[1] as f32,
                mat4_trans(&partner_sk.bind[p_pelvis_i])[2] as f32,
            ],
            marker_world: [m0.center[0] as f32, m0.center[1] as f32, m0.center[2] as f32],
        };
    }

    // Maximum bend angle (75 degrees) lets the base rotate into perpendicular alignment with
    // oral and pelvic virtual canals without unnatural base kinking.
    const MAX_AIM_RAD: f64 = 75.0 * PI / 180.0;
    const MAX_DISTAL_BEND_RAD: f64 = 65.0 * PI / 180.0;
    let smooth_step = 1.0 - (-24.0 * dt.min(0.05)).exp();

    let mut q_aim_bind_frames = vec![QUAT_IDENTITY; f_cnt];
    let mut q_distal_bind_frames = vec![QUAT_IDENTITY; f_cnt];
    let mut mouth_frames = Vec::with_capacity(f_cnt);
    let mut base_frames = Vec::with_capacity(f_cnt);
    let mut mid_aimed_frames = Vec::with_capacity(f_cnt);
    let mut shaft_len_frames = Vec::with_capacity(f_cnt);
    let mut tip_aimed_frames = Vec::with_capacity(f_cnt);
    let mut marker_frames = Vec::with_capacity(f_cnt);
    let mut pelvis_entrance_frames = Vec::with_capacity(f_cnt);
    let mut engaged_flag_frames = Vec::with_capacity(f_cnt);
    let mut contact_score_frames = vec![0.0_f64; f_cnt];
    let mut total_engaged_count = 0usize;
    let mut oral_engaged_count = 0usize;
    let mut pelvic_engaged_count = 0usize;
    let mut chest_engaged_count = 0usize;
    let mut foot_engaged_count = 0usize;
    let mut armpit_engaged_count = 0usize;
    let breast_roots = find_partner_breast_roots(partner_sk);
    let h_head_i = host_sk.index.get("Bip001Head").copied().unwrap_or(h_pelvis_i);
    let mut cleavage_frames = Vec::with_capacity(f_cnt);
    let mut breast_squeeze_l = vec![0.0_f64; f_cnt];
    let mut breast_squeeze_r = vec![0.0_f64; f_cnt];
    let mut foot_curl_frames = vec![0.0_f64; f_cnt];
    let mut gaze_deg_frames = vec![0.0_f32; f_cnt];

    let mut engaged = false;
    let mut active_auto_kind = AttachTarget::Mouth;
    let mut prev_aimed_tip: Option<Vec3> = None;
    let max_hold_frames = ((0.75 / dt.max(0.01)).round() as usize).clamp(8, 30);
    let mut hold_left = 0usize;
    let mut q_cur = QUAT_IDENTITY;
    let mut q_distal_cur = QUAT_IDENTITY;
    let mut hand_l_engaged_count = 0usize;
    let mut hand_r_engaged_count = 0usize;

    let warm_frames = if (host_clip.loop_anim || partner_clip.loop_anim) && f_cnt > 4 {
        12.min(f_cnt)
    } else {
        0
    };

    for pass_i in 0..(warm_frames + f_cnt) {
        let f = if pass_i < warm_frames {
            f_cnt - warm_frames + pass_i
        } else {
            pass_i - warm_frames
        };
        let recording = pass_i >= warm_frames;

        let hf = (f * (h_world.len() - 1)) / (f_cnt.max(2) - 1).max(1);
        let pf = (f * (p_world.len() - 1)) / (f_cnt.max(2) - 1).max(1);

        let (probe_base, probe_tip, w_rot_base) = if let (Some(bi), Some(ti)) = (dih_base_i, dih_tip_i) {
            (
                mat4_trans(&h_world[hf][bi]),
                mat4_trans(&h_world[hf][ti]),
                mat4_rot(&h_world[hf][bi]),
            )
        } else {
            let (hp_pos, hp_fwd, hp_up) = bone_frame_from_mats(
                &host_sk.bind[h_pelvis_i],
                &h_world[hf][h_pelvis_i],
                h_bfwd,
                h_bup,
            );
            let r_pelv = mat3_mul(
                &mat4_rot(&h_world[hf][h_pelvis_i]),
                &mat3_transpose(&mat4_rot(&host_sk.bind[h_pelvis_i])),
            );
            let b = vec3_sub(vec3_add(hp_pos, vec3_scale(hp_fwd, 2.5)), vec3_scale(hp_up, 9.0));
            let t = vec3_add(b, mat3_mul_vec3(&r_pelv, virtual_shaft_bind));
            (b, t, r_pelv)
        };
        let shaft_len = vec3_norm(vec3_sub(probe_tip, probe_base)).max(12.0);
        let w_rot_base_t = mat3_transpose(&w_rot_base);

        let mouth = partner_mouth_entrance(
            partner_sk,
            &p_world[pf],
            &pmat,
            p_head_i,
            p_neck_i,
            p_bfwd,
            p_bup,
            lip_local_head,
            attach_offset,
        );
        let (pelvis_pt, pelvis_axes, pelvis_scale) = partner_pelvic_anchor(
            partner_sk,
            &p_world[pf],
            &pmat,
            p_pelvis_i,
            p_bfwd,
            p_bup,
            pelvis_local_hips,
            attach_offset,
        );
        let l_palm = partner_palm_anchor_pct(
            partner_sk,
            &p_world[pf],
            &pmat,
            true,
            extra.palm_anchor_pct,
            attach_offset,
        );
        let r_palm = partner_palm_anchor_pct(
            partner_sk,
            &p_world[pf],
            &pmat,
            false,
            extra.palm_anchor_pct,
            attach_offset,
        );
        let (cleavage_pt, cleavage_axes) = partner_cleavage_anchor(
            partner_sk,
            &p_world[pf],
            &pmat,
            p_bfwd,
            p_bup,
            breast_roots,
            attach_offset,
        );
        let foot_anc = partner_foot_anchor(
            partner_sk,
            &p_world[pf],
            &pmat,
            probe_base,
            &extra.foot_mode,
            extra.foot_sole_rot,
            attach_offset,
        );
        let armpit_anc = partner_armpit_anchor(
            partner_sk,
            &p_world[pf],
            &pmat,
            probe_base,
            p_bfwd,
            p_bup,
            attach_offset,
        );

        let eff_tip_for = |is_eng: bool| -> Vec3 {
            if is_eng {
                prev_aimed_tip.unwrap_or(probe_tip)
            } else {
                probe_tip
            }
        };

        // Evaluate EAI target gates in cm
        let check_mouth = |is_eng: bool, explicit: bool| -> Option<(Vec3, f64)> {
            let entry = vec3_sub(probe_tip, mouth.center);
            let raw_tip_dist = vec3_norm(entry);
            let tip_dist = if is_eng {
                raw_tip_dist.min(vec3_norm(vec3_sub(eff_tip_for(true), mouth.center)))
            } else {
                raw_tip_dist
            };
            let reach_vec = vec3_sub(mouth.center, probe_base);
            let reach = vec3_norm(reach_vec);
            let base_front = vec3_dot(vec3_sub(probe_base, mouth.center), mouth.axes.forward);
            let tip_front = vec3_dot(vec3_sub(eff_tip_for(is_eng), mouth.center), mouth.axes.forward);
            let at_lips = tip_dist < 3.0 && tip_front.abs() < 2.2;
            // Reject rear approach behind head
            if !at_lips && (base_front < -8.5 || (base_front < -2.5 && tip_front < -3.5)) {
                return None;
            }
            let max_tip_dist = if explicit {
                if is_eng { 26.0 } else { 22.0 }
            } else if is_eng {
                20.5
            } else {
                14.0
            };
            let max_reach = shaft_len * if explicit { 1.60 } else if is_eng { 1.52 } else { 1.32 };
            if tip_dist > max_tip_dist || reach > max_reach || reach < 1.5 {
                return None;
            }
            if !is_eng && !explicit {
                let lat = vec3_dot(entry, mouth.axes.right).abs();
                let vert = vec3_dot(entry, mouth.axes.up).abs();
                if lat > mouth.half_width_cm + 8.5 || vert > 11.5 {
                    return None;
                }
            }
            let score = (1.0 - (tip_dist / max_tip_dist)).clamp(0.05, 1.0);
            // Virtual oral canal: guide the entered tip along the internal oral/throat axis
            // (-forward, slightly -up) so the shaft base turns perpendicular to the lip entrance.
            let oral_canal = safe_normalize(
                vec3_sub(
                    vec3_scale(mouth.axes.forward, -0.97),
                    vec3_scale(mouth.axes.up, 0.16),
                ),
                vec3_scale(mouth.axes.forward, -1.0),
            );
            let raw_aim = virtual_canal_aim_target(probe_base, mouth.center, oral_canal, shaft_len);
            let aim_pt = clamp_canal_tip_corridor(
                probe_base,
                mouth.center,
                raw_aim,
                shaft_len,
                &mouth.axes,
                (-11.8, -0.3),
                (-2.85, 1.85),
                2.0,
                1.95,
                None,
            );
            Some((aim_pt, score))
        };

        let s_pelvis = pelvis_scale.clamp(0.70, 1.35);
        let pel_fwd_range = (-2.8 * s_pelvis, 0.35 * s_pelvis);
        let pel_up_range = (0.3, 13.2 * s_pelvis);
        let pel_max_lat = 2.2 * s_pelvis;

        let check_pelvis = |is_eng: bool, explicit: bool| -> Option<(Vec3, f64)> {
            let reach_vec = vec3_sub(pelvis_pt, probe_base);
            let reach = vec3_norm(reach_vec);
            let raw_tip_dist = vec3_norm(vec3_sub(pelvis_pt, probe_tip));
            let tip_dist = if is_eng {
                raw_tip_dist.min(vec3_norm(vec3_sub(pelvis_pt, eff_tip_for(true))))
            } else {
                raw_tip_dist
            };
            let shaft_vec = vec3_sub(probe_tip, probe_base);
            let max_reach = shaft_len * if explicit || is_eng { 1.65 } else { 1.30 };
            let max_tip = if explicit {
                28.0
            } else if is_eng {
                (shaft_len * 1.45).max(24.5)
            } else {
                (shaft_len * 1.18).max(19.5)
            };
            if reach < 1.5 || reach > max_reach || tip_dist > max_tip {
                return None;
            }
            if !explicit && !is_eng && vec3_dot(reach_vec, shaft_vec) < 0.08 * reach * shaft_len {
                return None;
            }
            let score = (1.0 - (tip_dist / max_tip)).clamp(0.05, 1.0);
            // Virtual pelvic canal: guide the entered tip along the internal vaginal canal
            // (+up with slight +0.03 forward hug) while keeping both mid-shaft and glans
            // >= 2.25 cm behind the anterior lower belly & mons pubis skin across all scales.
            let pelvic_canal = safe_normalize(
                vec3_add(
                    vec3_scale(pelvis_axes.up, 0.999),
                    vec3_scale(pelvis_axes.forward, 0.03),
                ),
                pelvis_axes.up,
            );
            let raw_aim = virtual_canal_aim_target(probe_base, pelvis_pt, pelvic_canal, shaft_len);
            let aim_pt = clamp_canal_tip_corridor(
                probe_base,
                pelvis_pt,
                raw_aim,
                shaft_len,
                &pelvis_axes,
                pel_fwd_range,
                pel_up_range,
                pel_max_lat,
                2.35 * s_pelvis,
                Some(0.15 * s_pelvis),
            );
            Some((aim_pt, score))
        };

        let check_hand = |palm: Option<(Vec3, AttachAxes)>, is_eng: bool, explicit: bool| -> Option<(Vec3, f64)> {
            let (pt, _) = palm?;
            let raw_tip_dist = vec3_norm(vec3_sub(pt, probe_tip));
            let tip_dist = if is_eng {
                raw_tip_dist.min(vec3_norm(vec3_sub(pt, eff_tip_for(true))))
            } else {
                raw_tip_dist
            };
            let reach_vec = vec3_sub(pt, probe_base);
            let reach = vec3_norm(reach_vec);
            let shaft = vec3_sub(probe_tip, probe_base);
            let max_tip = if explicit { 22.0 } else if is_eng { 13.5 } else { 8.5 };
            if tip_dist > max_tip || reach < 1.5 || (shaft_len - reach).abs() > (if explicit { 14.0 } else if is_eng { 9.5 } else { 7.5 }) {
                return None;
            }
            if !explicit && !is_eng && vec3_dot(shaft, reach_vec) < 0.45 * shaft_len * reach {
                return None;
            }
            let score = (1.0 - (tip_dist / max_tip)).clamp(0.05, 1.0);
            Some((pt, score))
        };

        let check_chest = |is_eng: bool, explicit: bool| -> Option<(Vec3, f64)> {
            let reach = vec3_norm(vec3_sub(cleavage_pt, probe_base));
            let raw_tip_dist = vec3_norm(vec3_sub(cleavage_pt, probe_tip));
            let tip_dist = if is_eng {
                raw_tip_dist.min(vec3_norm(vec3_sub(cleavage_pt, eff_tip_for(true))))
            } else {
                raw_tip_dist
            };
            let max_reach = shaft_len * if explicit || is_eng { 1.65 } else { 1.32 };
            let max_tip = if explicit { 26.0 } else if is_eng { 20.0 } else { 14.5 };
            if reach < 1.5 || reach > max_reach || tip_dist > max_tip {
                return None;
            }
            let score = (1.0 - (tip_dist / max_tip)).clamp(0.05, 1.0);
            let chest_canal = safe_normalize(
                vec3_add(
                    vec3_scale(cleavage_axes.up, 0.92),
                    vec3_scale(cleavage_axes.forward, 0.38),
                ),
                cleavage_axes.up,
            );
            let aim_pt = virtual_canal_aim_target(probe_base, cleavage_pt, chest_canal, shaft_len);
            Some((aim_pt, score))
        };

        let check_foot = |is_eng: bool, explicit: bool| -> Option<(Vec3, f64)> {
            let (pt, f_axes, is_dbl) = foot_anc?;
            let reach = vec3_norm(vec3_sub(pt, probe_base));
            let raw_tip_dist = vec3_norm(vec3_sub(pt, probe_tip));
            let tip_dist = if is_eng {
                raw_tip_dist.min(vec3_norm(vec3_sub(pt, eff_tip_for(true))))
            } else {
                raw_tip_dist
            };
            let max_reach = shaft_len * if explicit || is_eng { 1.70 } else { 1.32 };
            let max_tip = if explicit { 26.0 } else if is_eng { 18.0 } else { 12.5 };
            if reach < 1.5 || reach > max_reach || tip_dist > max_tip {
                return None;
            }
            let score = (1.0 - (tip_dist / max_tip)).clamp(0.05, 1.0);
            let aim_pt = if is_dbl {
                let canal = safe_normalize(
                    vec3_add(vec3_scale(f_axes.up, 0.85), vec3_scale(f_axes.forward, 0.52)),
                    f_axes.up,
                );
                virtual_canal_aim_target(probe_base, pt, canal, shaft_len)
            } else {
                // Single sole plane: keep tip flush along the anti-clipping sole plane
                let raw = vec3_add(pt, vec3_scale(f_axes.forward, 3.5));
                let pen = vec3_dot(vec3_sub(raw, pt), f_axes.up);
                if pen > 0.0 {
                    vec3_sub(raw, vec3_scale(f_axes.up, pen))
                } else {
                    raw
                }
            };
            Some((aim_pt, score))
        };

        let check_armpit = |is_eng: bool, explicit: bool| -> Option<(Vec3, f64)> {
            let (pt, ax_axes, _) = armpit_anc?;
            let reach = vec3_norm(vec3_sub(pt, probe_base));
            let raw_tip_dist = vec3_norm(vec3_sub(pt, probe_tip));
            let tip_dist = if is_eng {
                raw_tip_dist.min(vec3_norm(vec3_sub(pt, eff_tip_for(true))))
            } else {
                raw_tip_dist
            };
            let max_reach = shaft_len * if explicit || is_eng { 1.65 } else { 1.28 };
            let max_tip = if explicit { 25.0 } else if is_eng { 18.0 } else { 12.0 };
            if reach < 1.5 || reach > max_reach || tip_dist > max_tip {
                return None;
            }
            let score = (1.0 - (tip_dist / max_tip)).clamp(0.05, 1.0);
            let canal = safe_normalize(
                vec3_sub(vec3_scale(ax_axes.up, 0.35), vec3_scale(ax_axes.forward, 0.93)),
                vec3_scale(ax_axes.forward, -1.0),
            );
            let aim_pt = virtual_canal_aim_target(probe_base, pt, canal, shaft_len);
            Some((aim_pt, score))
        };

        let chosen: Option<(AttachTarget, Vec3, f64)> = match target_mode {
            AttachTarget::Mouth => check_mouth(engaged, true).map(|(p, s)| (AttachTarget::Mouth, p, s)),
            AttachTarget::Chest => check_chest(engaged, true).map(|(p, s)| (AttachTarget::Chest, p, s)),
            AttachTarget::ChestMouth => check_mouth(engaged, true)
                .map(|(p, s)| (AttachTarget::Mouth, p, s))
                .or_else(|| check_chest(engaged, true).map(|(p, s)| (AttachTarget::Chest, p, s))),
            AttachTarget::Pelvis => check_pelvis(engaged, true).map(|(p, s)| (AttachTarget::Pelvis, p, s)),
            AttachTarget::LeftHand => check_hand(l_palm, engaged, true).map(|(p, s)| (AttachTarget::LeftHand, p, s)),
            AttachTarget::RightHand => check_hand(r_palm, engaged, true).map(|(p, s)| (AttachTarget::RightHand, p, s)),
            AttachTarget::Foot => check_foot(engaged, true).map(|(p, s)| (AttachTarget::Foot, p, s)),
            AttachTarget::Armpit => check_armpit(engaged, true).map(|(p, s)| (AttachTarget::Armpit, p, s)),
            AttachTarget::Auto => {
                let try_kind = |k: AttachTarget| -> Option<(AttachTarget, Vec3, f64)> {
                    let is_cur = engaged && active_auto_kind == k;
                    match k {
                        AttachTarget::Mouth => check_mouth(is_cur, false).map(|(p, s)| (k, p, s)),
                        AttachTarget::Pelvis => check_pelvis(is_cur, false).map(|(p, s)| (k, p, s)),
                        AttachTarget::Chest => check_chest(is_cur, false).map(|(p, s)| (k, p, s)),
                        AttachTarget::LeftHand => check_hand(l_palm, is_cur, false).map(|(p, s)| (k, p, s)),
                        AttachTarget::RightHand => check_hand(r_palm, is_cur, false).map(|(p, s)| (k, p, s)),
                        AttachTarget::Foot => check_foot(is_cur, false).map(|(p, s)| (k, p, s)),
                        AttachTarget::Armpit => check_armpit(is_cur, false).map(|(p, s)| (k, p, s)),
                        _ => None,
                    }
                };
                let all_kinds = [
                    AttachTarget::Mouth,
                    AttachTarget::Pelvis,
                    AttachTarget::Chest,
                    AttachTarget::LeftHand,
                    AttachTarget::RightHand,
                    AttachTarget::Foot,
                    AttachTarget::Armpit,
                ];
                if engaged {
                    try_kind(active_auto_kind).or_else(|| {
                        all_kinds
                            .into_iter()
                            .filter(|&k| k != active_auto_kind)
                            .find_map(try_kind)
                    })
                } else {
                    all_kinds.into_iter().find_map(try_kind)
                }
            }
            AttachTarget::Off => None,
        };

        let anchor_for_kind = |k: AttachTarget| -> Vec3 {
            match k {
                AttachTarget::Pelvis => pelvis_pt,
                AttachTarget::Chest | AttachTarget::ChestMouth => cleavage_pt,
                AttachTarget::LeftHand => l_palm.map(|x| x.0).unwrap_or(pelvis_pt),
                AttachTarget::RightHand => r_palm.map(|x| x.0).unwrap_or(pelvis_pt),
                AttachTarget::Foot => foot_anc.map(|x| x.0).unwrap_or(pelvis_pt),
                AttachTarget::Armpit => armpit_anc.map(|x| x.0).unwrap_or(cleavage_pt),
                _ => mouth.center,
            }
        };

        let default_marker = match target_mode {
            AttachTarget::Pelvis => pelvis_pt,
            AttachTarget::Chest => cleavage_pt,
            AttachTarget::ChestMouth => mouth.center,
            AttachTarget::LeftHand => l_palm.map(|x| x.0).unwrap_or(mouth.center),
            AttachTarget::RightHand => r_palm.map(|x| x.0).unwrap_or(mouth.center),
            AttachTarget::Foot => foot_anc.map(|x| x.0).unwrap_or(pelvis_pt),
            AttachTarget::Armpit => armpit_anc.map(|x| x.0).unwrap_or(cleavage_pt),
            AttachTarget::Auto => anchor_for_kind(active_auto_kind),
            _ => mouth.center,
        };

        let (q_desired, marker_pt, c_score) = if let Some((kind, anchor_pt, score)) = chosen {
            engaged = true;
            hold_left = max_hold_frames;
            active_auto_kind = kind;
            if recording {
                total_engaged_count += 1;
                match kind {
                    AttachTarget::Mouth => oral_engaged_count += 1,
                    AttachTarget::Pelvis => pelvic_engaged_count += 1,
                    AttachTarget::Chest | AttachTarget::ChestMouth => chest_engaged_count += 1,
                    AttachTarget::LeftHand => hand_l_engaged_count += 1,
                    AttachTarget::RightHand => hand_r_engaged_count += 1,
                    AttachTarget::Foot => foot_engaged_count += 1,
                    AttachTarget::Armpit => armpit_engaged_count += 1,
                    _ => {}
                }
            }
            let world_dir = vec3_sub(anchor_pt, probe_base);
            let bind_dir = mat3_mul_vec3(&w_rot_base_t, world_dir);
            (
                aim_rotation_clamped(bind_shaft_dir, bind_dir, MAX_AIM_RAD),
                anchor_pt,
                score,
            )
        } else if hold_left > 0 && target_mode != AttachTarget::Off {
            let hold_pt = anchor_for_kind(active_auto_kind);
            let reach = vec3_norm(vec3_sub(hold_pt, probe_base));
            if (1.5..=shaft_len * 2.05).contains(&reach) {
                hold_left -= 1;
                engaged = hold_left > 0;
                let keep_w = (hold_left as f64 / max_hold_frames.max(1) as f64).clamp(0.15, 1.0);
                let world_dir = vec3_sub(hold_pt, probe_base);
                let bind_dir = mat3_mul_vec3(&w_rot_base_t, world_dir);
                let q_aim = aim_rotation_clamped(bind_shaft_dir, bind_dir, MAX_AIM_RAD);
                (
                    quat_nlerp(QUAT_IDENTITY, q_aim, keep_w),
                    hold_pt,
                    0.05 * keep_w,
                )
            } else {
                hold_left = 0;
                engaged = false;
                (QUAT_IDENTITY, default_marker, 0.0)
            }
        } else {
            engaged = false;
            (QUAT_IDENTITY, default_marker, 0.0)
        };

        q_cur = quat_nlerp(q_cur, q_desired, smooth_step);
        let has_shaft_joint = dih_shaft_i.is_some();
        let (q_b_cur, q_s0_cur) = if has_shaft_joint {
            (
                quat_nlerp(QUAT_IDENTITY, q_cur, 0.92),
                quat_nlerp(QUAT_IDENTITY, q_cur, 0.08),
            )
        } else {
            (q_cur, QUAT_IDENTITY)
        };
        let prox_half_bind = quat_rotate_vec3(q_b_cur, vec3_scale(bind_shaft_dir, 0.5));
        let mid_pt = vec3_add(probe_base, mat3_mul_vec3(&w_rot_base, prox_half_bind));
        let r_after_b = mat3_mul(&w_rot_base, &quat_to_mat3(q_b_cur));
        let r_after_s0 = mat3_mul(&r_after_b, &quat_to_mat3(q_s0_cur));
        let straight_tip = vec3_add(
            mid_pt,
            mat3_mul_vec3(&r_after_s0, vec3_scale(bind_shaft_dir, 0.5)),
        );

        let safe_distal = if engaged && has_shaft_joint {
            match active_auto_kind {
                AttachTarget::Pelvis => distal_shaft_corridor_tip(
                    probe_base,
                    straight_tip,
                    pelvis_pt,
                    shaft_len,
                    &pelvis_axes,
                    pel_fwd_range,
                    pel_up_range,
                    pel_max_lat,
                ),
                AttachTarget::Mouth => distal_shaft_corridor_tip(
                    probe_base,
                    straight_tip,
                    mouth.center,
                    shaft_len,
                    &mouth.axes,
                    (-11.8, -0.3),
                    (-2.85, 1.85),
                    2.0,
                ),
                _ => None,
            }
        } else {
            None
        };
        let q_distal_desired = if let Some(st_pt) = safe_distal {
            let desired_local =
                mat3_mul_vec3(&mat3_transpose(&r_after_s0), vec3_sub(st_pt, mid_pt));
            aim_rotation_clamped(bind_shaft_dir, desired_local, MAX_DISTAL_BEND_RAD)
        } else {
            QUAT_IDENTITY
        };
        q_distal_cur = quat_nlerp(q_distal_cur, q_distal_desired, smooth_step);
        let distal_half_bind = quat_rotate_vec3(q_distal_cur, vec3_scale(bind_shaft_dir, 0.5));
        let aimed_tip = vec3_add(mid_pt, mat3_mul_vec3(&r_after_s0, distal_half_bind));

        prev_aimed_tip = Some(aimed_tip);

        if recording {
            q_aim_bind_frames[f] = q_cur;
            q_distal_bind_frames[f] = q_distal_cur;
            mouth_frames.push(mouth);
            base_frames.push(probe_base);
            mid_aimed_frames.push(mid_pt);
            shaft_len_frames.push(shaft_len);
            tip_aimed_frames.push(aimed_tip);
            marker_frames.push(marker_pt);
            pelvis_entrance_frames.push(pelvis_pt);
            cleavage_frames.push(cleavage_pt);
            engaged_flag_frames.push(if engaged { 1.0 } else { 0.0 });
            contact_score_frames[f] = c_score;

            let mut sq_l = 0.0_f64;
            let mut sq_r = 0.0_f64;
            let cleav_dist = vec3_norm(vec3_sub(mid_pt, cleavage_pt))
                .min(vec3_norm(vec3_sub(aimed_tip, cleavage_pt)));
            let paizuri_near = matches!(
                target_mode,
                AttachTarget::Chest | AttachTarget::ChestMouth | AttachTarget::Mouth | AttachTarget::Auto
            ) && cleav_dist < 8.5;
            if paizuri_near || (engaged && matches!(active_auto_kind, AttachTarget::Chest | AttachTarget::ChestMouth)) {
                let s = (1.0 - cleav_dist / 9.5).clamp(0.15, 1.0);
                sq_l = sq_l.max(s);
                sq_r = sq_r.max(s);
            }
            if engaged && active_auto_kind == AttachTarget::Armpit {
                if let Some((_, _, is_l)) = armpit_anc {
                    if is_l {
                        sq_l = sq_l.max(0.75);
                    } else {
                        sq_r = sq_r.max(0.75);
                    }
                }
            }
            if extra.breast_partner_hands || extra.breast_host_hands {
                let (lb_pt, rb_pt) = (
                    vec3_add(cleavage_pt, vec3_scale(cleavage_axes.right, -5.5)),
                    vec3_add(cleavage_pt, vec3_scale(cleavage_axes.right, 5.5)),
                );
                let mut hands: Vec<Vec3> = Vec::with_capacity(4);
                let hb_l = [-extra.hand_breast_offset[0], extra.hand_breast_offset[1], extra.hand_breast_offset[2]];
                let hb_r = [extra.hand_breast_offset[0], extra.hand_breast_offset[1], extra.hand_breast_offset[2]];
                if extra.breast_partner_hands {
                    if let Some((pt, ax)) = l_palm {
                        hands.push(offset_anchor(pt, &ax, hb_l));
                    }
                    if let Some((pt, ax)) = r_palm {
                        hands.push(offset_anchor(pt, &ax, hb_r));
                    }
                }
                if extra.breast_host_hands {
                    let id_mat = crate::math::MAT4_IDENTITY;
                    if let Some((pt, _)) = partner_palm_anchor_pct(host_sk, &h_world[hf], &id_mat, true, extra.palm_anchor_pct, hb_l) {
                        hands.push(pt);
                    }
                    if let Some((pt, _)) = partner_palm_anchor_pct(host_sk, &h_world[hf], &id_mat, false, extra.palm_anchor_pct, hb_r) {
                        hands.push(pt);
                    }
                }
                for hp in hands {
                    let dl = vec3_norm(vec3_sub(hp, lb_pt));
                    let dr = vec3_norm(vec3_sub(hp, rb_pt));
                    if dl < 16.5 {
                        sq_l = sq_l.max((1.0 - dl / 16.5).clamp(0.0, 1.0));
                    }
                    if dr < 16.5 {
                        sq_r = sq_r.max((1.0 - dr / 16.5).clamp(0.0, 1.0));
                    }
                }
            }
            breast_squeeze_l[f] = sq_l;
            breast_squeeze_r[f] = sq_r;

            if engaged && active_auto_kind == AttachTarget::Foot {
                foot_curl_frames[f] = c_score.clamp(0.2, 1.0);
            }

            if !extra.eye_follow_mode.eq_ignore_ascii_case("off") {
                let host_head_w = mat4_trans(&h_world[hf][h_head_i]);
                let pw_head = mat4_mul(&pmat, &p_world[pf][p_head_i]);
                let (ph_pos, ph_fwd, ph_up) =
                    bone_frame_from_mats(&partner_sk.bind[p_head_i], &pw_head, p_bfwd, p_bup);
                let ph_right = safe_normalize(vec3_cross(ph_up, ph_fwd), [1.0, 0.0, 0.0]);
                let to_h = vec3_sub(host_head_w, ph_pos);
                let fwd_d = vec3_dot(to_h, ph_fwd);
                let right_d = vec3_dot(to_h, ph_right);
                if fwd_d > 3.0 {
                    gaze_deg_frames[f] = right_d.atan2(fwd_d).to_degrees().clamp(-22.0, 22.0) as f32;
                }
            }
        }
    }

    // Write articulated phallus aiming tracks (+ live GPU target metadata) onto host_clip
    if let Some(bi) = dih_base_i {
        // Choose a single consistent anatomical fallback target across the whole clip for Auto mode
        // so live GPU placement nudges (`SpawnConfig.ini` / `Alt+WASD`) never jump between mouth
        // and pelvis from frame to frame.
        let clip_prefer_pelvis = match target_mode {
            AttachTarget::Pelvis => true,
            AttachTarget::Mouth => false,
            _ => {
                if pelvic_engaged_count > 0 || oral_engaged_count > 0 {
                    pelvic_engaged_count >= oral_engaged_count
                        && pelvic_engaged_count >= hand_l_engaged_count.max(hand_r_engaged_count)
                } else {
                    let mut sum_m = 0.0_f64;
                    let mut sum_p = 0.0_f64;
                    for k in 0..f_cnt {
                        sum_m += vec3_norm(vec3_sub(mouth_frames[k].center, base_frames[k]));
                        sum_p += vec3_norm(vec3_sub(pelvis_entrance_frames[k], base_frames[k]));
                    }
                    sum_p <= sum_m
                }
            }
        };

        let r_local_bind_base = mat4_rot(&host_sk.local_bind[bi]);
        let mut base_rots = Vec::with_capacity(h_cnt);
        let mut shaft_rots = Vec::with_capacity(h_cnt);
        let mut meta_tgt_rot = Vec::with_capacity(h_cnt);
        let mut meta_tgt_unp = Vec::with_capacity(h_cnt);
        let mut meta_base_rot = Vec::with_capacity(h_cnt);
        let has_shaft = dih_shaft_i.is_some();
        for hf in 0..h_cnt {
            let f = (hf * (f_cnt - 1)) / (h_cnt.max(2) - 1).max(1);
            let q_full = q_aim_bind_frames[f];
            let (q_b, q_s) = if has_shaft {
                let q_s0 = quat_nlerp(QUAT_IDENTITY, q_full, 0.08);
                let r_s = mat3_mul(&quat_to_mat3(q_s0), &quat_to_mat3(q_distal_bind_frames[f]));
                (
                    quat_nlerp(QUAT_IDENTITY, q_full, 0.92),
                    quat_normalize(mat3_to_quat(&r_s)),
                )
            } else {
                (q_full, QUAT_IDENTITY)
            };
            let r_b = mat3_mul(&r_local_bind_base, &quat_to_mat3(q_b));
            base_rots.push(quat_normalize(mat3_to_quat(&r_b)));
            if has_shaft {
                shaft_rots.push(q_s);
            }
            let is_eng = engaged_flag_frames[f] > 0.5;
            let mw = if is_eng {
                marker_frames[f]
            } else if clip_prefer_pelvis {
                pelvis_entrance_frames[f]
            } else {
                mouth_frames[f].center
            };
            let unp = mat4_transform_point(&inv_pmat, mw);
            let bw = base_frames[f];
            let (ref_pt, e_flag) = if target_mode == AttachTarget::Off {
                (tip_aimed_frames[f], 0.0)
            } else if is_eng {
                (mw, 1.0)
            } else {
                (tip_aimed_frames[f], 0.25)
            };
            meta_tgt_rot.push([ref_pt[0], ref_pt[1], ref_pt[2], e_flag]);
            meta_tgt_unp.push(unp);
            meta_base_rot.push([bw[0], bw[1], bw[2], shaft_len_frames[f]]);
        }
        host_clip.tracks.insert(
            "Bip001DihBase".to_string(),
            Track {
                rotation: Some(base_rots),
                translation: None,
            },
        );
        if has_shaft {
            host_clip.tracks.insert(
                "Bip001DihShaft".to_string(),
                Track {
                    rotation: Some(shaft_rots),
                    translation: None,
                },
            );
        }
        host_clip.tracks.insert(
            "__wai_dih_tgt".to_string(),
            Track {
                rotation: Some(meta_tgt_rot),
                translation: Some(meta_tgt_unp),
            },
        );
        host_clip.tracks.insert(
            "__wai_dih_base".to_string(),
            Track {
                rotation: Some(meta_base_rot),
                translation: None,
            },
        );
    }

    // Run EAI front-entry cross-section mouth opening across frames (with Oral Girth Fit % & Lip Margin)
    let check_oral_morphs = matches!(
        target_mode,
        AttachTarget::Mouth | AttachTarget::ChestMouth | AttachTarget::Auto
    );
    let girth_scale = (extra.oral_girth_pct / 72.0).clamp(0.45, 1.75);
    let lip_margin = extra.oral_lip_margin_cm.clamp(-1.5, 2.5);
    let mut lip_state = LipOpeningState::default();
    let mut open_cm_frames = vec![0.0_f64; f_cnt];
    if check_oral_morphs {
        for pass_i in 0..(warm_frames + f_cnt) {
            let f = if pass_i < warm_frames {
                f_cnt - warm_frames + pass_i
            } else {
                pass_i - warm_frames
            };
            lip_state.step_frame(&mouth_frames[f], base_frames[f], tip_aimed_frames[f], dt);
            if pass_i >= warm_frames {
                let adj = if lip_state.opening_cm > 0.05 {
                    (lip_state.opening_cm * girth_scale + lip_margin * 0.45).max(0.06)
                } else {
                    0.0
                };
                open_cm_frames[f] = adj;
            }
        }
    }

    let peak_open_cm = open_cm_frames.iter().copied().fold(0.0_f64, f64::max);
    let mouth_triggered = check_oral_morphs && peak_open_cm > 0.08;

    if mouth_triggered {
        let base_a = partner_clip.morphs.get("A").cloned().unwrap_or_default();
        let base_o = partner_clip.morphs.get("O").cloned().unwrap_or_default();
        let mut new_a = Vec::with_capacity(p_cnt);
        let mut new_o = Vec::with_capacity(p_cnt);
        for pf in 0..p_cnt {
            let f = (pf * (f_cnt - 1)) / (p_cnt.max(2) - 1).max(1);
            let open_norm = (open_cm_frames[f] / 2.65).clamp(0.0, 1.0);
            let va = ((open_norm * 0.62) as f32).clamp(0.0, 0.88);
            let vo = ((open_norm * 0.98) as f32).clamp(0.0, 1.0);
            new_a.push(sample_track_value(&base_a, pf, p_cnt).max(va));
            new_o.push(sample_track_value(&base_o, pf, p_cnt).max(vo));
        }
        partner_clip.morphs.insert("A".to_string(), new_a);
        partner_clip.morphs.insert("O".to_string(), new_o);
    }

    if breast_squeeze_l.iter().any(|&v| v > 0.04) || breast_squeeze_r.iter().any(|&v| v > 0.04) {
        let p_locals = partner_sk.locals_from_clip_with_offsets(partner_clip, partner_offsets);
        for (b_opt, sq_arr, sign) in [
            (breast_roots.0, &breast_squeeze_l, -1.0_f64),
            (breast_roots.1, &breast_squeeze_r, 1.0_f64),
        ] {
            let Some(bi) = b_opt else { continue };
            if sq_arr.iter().all(|&v| v <= 0.04) {
                continue;
            }
            let p_parent = partner_sk.parents[bi];
            if p_parent < 0 {
                continue;
            }
            let p_parent = p_parent as usize;
            let mut sm_sq = vec![0.0_f64; f_cnt];
            let mut cur_s = sq_arr[0];
            let a_sm = 1.0 - (-12.0 * dt.min(0.05)).exp();
            for f in 0..f_cnt {
                cur_s += (sq_arr[f] - cur_s) * a_sm;
                sm_sq[f] = cur_s;
            }
            let mut new_rots = Vec::with_capacity(p_cnt);
            for pf in 0..p_cnt {
                let f = (pf * (f_cnt - 1)) / (p_cnt.max(2) - 1).max(1);
                let r_orig = mat4_rot(&p_locals[pf][bi]);
                let s = sm_sq[f];
                if s > 0.01 {
                    let r_par_w = mat4_rot(&p_world[pf][p_parent]);
                    let up_local = mat3_mul_vec3(&mat3_transpose(&r_par_w), [0.0, 0.0, 1.0]);
                    let ang = sign * s * 0.21;
                    let r_delta = crate::math::rotations_about(up_local, ang);
                    let r_new = mat3_mul(&r_delta, &r_orig);
                    new_rots.push(quat_normalize(mat3_to_quat(&r_new)));
                } else {
                    new_rots.push(quat_normalize(mat3_to_quat(&r_orig)));
                }
            }
            let b_name = partner_sk.names[bi].clone();
            let prev_t = partner_clip.tracks.get(&b_name).and_then(|t| t.translation.clone());
            partner_clip.tracks.insert(
                b_name,
                Track {
                    rotation: Some(new_rots),
                    translation: prev_t,
                },
            );
        }
    }

    if foot_engaged_count > 0 && foot_curl_frames.iter().any(|&v| v > 0.05) {
        let p_locals = partner_sk.locals_from_clip_with_offsets(partner_clip, partner_offsets);
        for toe_name in ["Bip001LToe0", "Bip001RToe0"] {
            let Some(&ti) = partner_sk.index.get(toe_name) else {
                continue;
            };
            let mut new_rots = Vec::with_capacity(p_cnt);
            for pf in 0..p_cnt {
                let f = (pf * (f_cnt - 1)) / (p_cnt.max(2) - 1).max(1);
                let r_orig = mat4_rot(&p_locals[pf][ti]);
                let c = foot_curl_frames[f];
                let r_delta = crate::math::rotations_about([0.0, 0.0, 1.0], -0.26 * c);
                let r_new = mat3_mul(&r_orig, &r_delta);
                new_rots.push(quat_normalize(mat3_to_quat(&r_new)));
            }
            let prev_t = partner_clip.tracks.get(toe_name).and_then(|t| t.translation.clone());
            partner_clip.tracks.insert(
                toe_name.to_string(),
                Track {
                    rotation: Some(new_rots),
                    translation: prev_t,
                },
            );
        }
    }

    if !extra.eye_follow_mode.eq_ignore_ascii_case("off")
        && gaze_deg_frames.iter().any(|&g| g.abs() > 0.5)
    {
        let mut p_gaze = Vec::with_capacity(p_cnt);
        for pf in 0..p_cnt {
            let f = (pf * (f_cnt - 1)) / (p_cnt.max(2) - 1).max(1);
            p_gaze.push(gaze_deg_frames[f]);
        }
        partner_clip.gaze_yaw = Some(p_gaze);
    }

    // Dynamic cross-section vulva/labia parting (`V_Spread`) across frames when pelvically engaged
    let check_pelvic_morphs = matches!(
        target_mode,
        AttachTarget::Pelvis | AttachTarget::Auto
    ) && pelvic_engaged_count > 0;
    if check_pelvic_morphs {
        let mut spread_frames = vec![0.0_f64; f_cnt];
        let mut cur_spread = 0.0_f64;
        let k_open = 1.0 - (-dt / 0.035).exp();
        let k_close = 1.0 - (-dt / 0.095).exp();
        for pass_i in 0..(warm_frames + f_cnt) {
            let f = if pass_i < warm_frames {
                f_cnt - warm_frames + pass_i
            } else {
                pass_i - warm_frames
            };
            let b_w = base_frames[f];
            let m_w = mid_aimed_frames[f];
            let t_w = tip_aimed_frames[f];
            let e_w = pelvis_entrance_frames[f];
            let seg1 = vec3_sub(m_w, b_w);
            let seg2 = vec3_sub(t_w, m_w);
            let len1 = vec3_norm(seg1);
            let len2 = vec3_norm(seg2);
            let mut req_spread = 0.0_f64;
            if engaged_flag_frames[f] > 0.5 && (len1 + len2) > 4.0 {
                let seg_dist = |a: Vec3, seg: Vec3, slen: f64| -> f64 {
                    if slen < 1e-4 {
                        return vec3_norm(vec3_sub(e_w, a));
                    }
                    let u = vec3_scale(seg, 1.0 / slen);
                    let s = (vec3_dot(vec3_sub(e_w, a), u) / slen).clamp(0.0, 1.0);
                    vec3_norm(vec3_sub(vec3_add(a, vec3_scale(seg, s)), e_w))
                };
                // Measure radial alignment against the actual 2-joint curved shaft polyline
                // `[b_w -> m_w, m_w -> t_w]` rather than the straight chord `b_w -> t_w`.
                let radial_miss = seg_dist(b_w, seg1, len1).min(seg_dist(m_w, seg2, len2));
                let reach_ent = vec3_norm(vec3_sub(e_w, b_w));
                let pen_cm = shaft_len_frames[f] - reach_ent;
                // Begin parting the outer labia majora (`pen_cm >= -2.5 cm`, ~1.3 cm outside the
                // deeper canal orifice) as soon as the glans presses into the outer lips.
                if pen_cm >= -2.5 && radial_miss <= 5.2 {
                    let s_cross = (reach_ent / shaft_len_frames[f].max(1.0)).clamp(0.0, 1.0);
                    let r_here = shaft_radius_cm(s_cross);
                    let entry_ramp = ((pen_cm + 2.5) / 3.1).clamp(0.0, 1.0);
                    let align_f = (1.0 - (radial_miss - 2.2).max(0.0) / 3.0).clamp(0.0, 1.0);
                    req_spread = ((r_here / 1.72) * entry_ramp * align_f).clamp(0.0, 1.15);
                }
            }
            let alpha = if req_spread >= cur_spread { k_open } else { k_close };
            cur_spread += (req_spread - cur_spread) * alpha;
            if pass_i >= warm_frames {
                spread_frames[f] = cur_spread;
            }
        }
        let peak_spread = spread_frames.iter().copied().fold(0.0_f64, f64::max);
        if peak_spread > 0.03 {
            let mut v_seq = Vec::with_capacity(p_cnt);
            for pf in 0..p_cnt {
                let f = (pf * (f_cnt - 1)) / (p_cnt.max(2) - 1).max(1);
                v_seq.push((spread_frames[f] as f32).clamp(0.0, 1.15));
            }
            partner_clip.morphs.insert(
                crate::face_morph::PELVIC_SPREAD_CHANNEL.to_string(),
                v_seq,
            );
        }
    }

    // Coupled thrust-to-spine chest recoil: when a partner motion was imported with `in_place`
    // (stripping MMD center recoil so her ribcage barely moves while the host thrusts), transfer
    // a subtle, rhythmic spine micro-rocking synchronized with pelvic thrust depth so soft breast
    // springs respond naturally to every thrust.
    if pelvic_engaged_count > 0 && p_cnt >= 8 {
        let spine_opt = partner_sk
            .index
            .get("Bip001Spine1")
            .or_else(|| partner_sk.index.get("Bip001Spine2"))
            .copied();
        let chest_ref_i = partner_sk
            .index
            .get("Bip001Spine2")
            .copied()
            .or(spine_opt)
            .unwrap_or(p_pelvis_i);
        if let Some(si) = spine_opt {
            let sp_parent = partner_sk.parents[si];
            if sp_parent >= 0 {
                let sp_parent = sp_parent as usize;
                let mut min_c = [f64::INFINITY; 3];
                let mut max_c = [f64::NEG_INFINITY; 3];
                for fw in &p_world {
                    let pt = mat4_trans(&fw[chest_ref_i]);
                    for a in 0..3 {
                        min_c[a] = min_c[a].min(pt[a]);
                        max_c[a] = max_c[a].max(pt[a]);
                    }
                }
                let own_chest_span = vec3_norm(vec3_sub(max_c, min_c));
                if own_chest_span < 3.6 {
                    let mut pen_series = vec![0.0_f64; f_cnt];
                    for f in 0..f_cnt {
                        if engaged_flag_frames[f] > 0.5 {
                            let r = vec3_norm(vec3_sub(pelvis_entrance_frames[f], base_frames[f]));
                            pen_series[f] = (shaft_len_frames[f] - r).clamp(0.0, 16.0);
                        }
                    }
                    let half_w = ((0.45 * fps).round() as usize).clamp(4, 30);
                    let mut osc = vec![0.0_f64; f_cnt];
                    let mut osc_min = f64::INFINITY;
                    let mut osc_max = f64::NEG_INFINITY;
                    for f in 0..f_cnt {
                        let mut sum = 0.0;
                        let mut cnt = 0usize;
                        let lo = f.saturating_sub(half_w);
                        let hi = (f + half_w).min(f_cnt - 1);
                        for k in lo..=hi {
                            sum += pen_series[k];
                            cnt += 1;
                        }
                        let v = pen_series[f] - sum / (cnt.max(1) as f64);
                        osc[f] = v;
                        osc_min = osc_min.min(v);
                        osc_max = osc_max.max(v);
                    }
                    if osc_max - osc_min >= 0.6 {
                        let gain = (1.0 - own_chest_span / 3.6).clamp(0.15, 1.0);
                        let inv_p_rot = mat4_rot(&inv_pmat);
                        let p_locals = partner_sk
                            .locals_from_clip_with_offsets(partner_clip, partner_offsets);
                        let mut new_rots = Vec::with_capacity(p_cnt);
                        for pf in 0..p_cnt {
                            let f = (pf * (f_cnt - 1)) / (p_cnt.max(2) - 1).max(1);
                            let thrust_w = safe_normalize(
                                vec3_sub(pelvis_entrance_frames[f], base_frames[f]),
                                [0.0, -1.0, 0.0],
                            );
                            let thrust_unp = mat3_mul_vec3(&inv_p_rot, thrust_w);
                            let spine_up_unp = safe_normalize(
                                vec3_sub(
                                    mat4_trans(&p_world[pf][chest_ref_i]),
                                    mat4_trans(&p_world[pf][p_pelvis_i]),
                                ),
                                [0.0, 0.0, 1.0],
                            );
                            let axis_unp = safe_normalize(
                                vec3_cross(spine_up_unp, thrust_unp),
                                [1.0, 0.0, 0.0],
                            );
                            let r_parent = mat4_rot(&p_world[pf][sp_parent]);
                            let axis_local =
                                mat3_mul_vec3(&mat3_transpose(&r_parent), axis_unp);
                            let ang = (osc[f] * 0.019 * gain).clamp(-0.075, 0.075);
                            let r_delta = crate::math::rotations_about(axis_local, ang);
                            let r_orig = mat4_rot(&p_locals[pf][si]);
                            let r_new = mat3_mul(&r_delta, &r_orig);
                            new_rots.push(quat_normalize(mat3_to_quat(&r_new)));
                        }
                        let spine_name = partner_sk.names[si].clone();
                        let prev_trans = partner_clip
                            .tracks
                            .get(&spine_name)
                            .and_then(|t| t.translation.clone());
                        partner_clip.tracks.insert(
                            spine_name,
                            Track {
                                rotation: Some(new_rots),
                                translation: prev_trans,
                            },
                        );
                    }
                }
            }
        }
    }

    let first_marker = marker_frames
        .first()
        .map(|p| [p[0] as f32, p[1] as f32, p[2] as f32])
        .unwrap_or([0.0, 0.0, 0.0]);
    let avg_contact = (contact_score_frames.iter().sum::<f64>() / f_cnt as f64).clamp(0.0, 1.0);

    if mouth_triggered
        || matches!(target_mode, AttachTarget::Mouth | AttachTarget::ChestMouth)
            && (oral_engaged_count > 0 || target_mode == AttachTarget::Mouth)
    {
        let h_bind = mat4_trans(&partner_sk.bind[p_head_i]);
        return ContactAnalysis {
            avg_contact_rate: avg_contact.max(0.25),
            engaged_frames: total_engaged_count,
            mouth_active: true,
            liquid_mode: 2,
            liquid_anchor: [h_bind[0] as f32, (h_bind[1] + 5.8) as f32, h_bind[2] as f32],
            marker_world: first_marker,
        };
    }

    let p_bind = mat4_trans(&partner_sk.bind[p_pelvis_i]);
    let upper_liquid = matches!(
        target_mode,
        AttachTarget::Chest | AttachTarget::ChestMouth | AttachTarget::Armpit
    ) || chest_engaged_count > 0
        || armpit_engaged_count > 0;
    let is_pelvis = matches!(target_mode, AttachTarget::Pelvis | AttachTarget::Foot)
        || pelvic_engaged_count > 0
        || foot_engaged_count > 0
        || upper_liquid;
    let h_bind = mat4_trans(&partner_sk.bind[p_head_i]);
    let _ = cleavage_frames.len();
    ContactAnalysis {
        avg_contact_rate: avg_contact,
        engaged_frames: total_engaged_count,
        mouth_active: false,
        liquid_mode: if upper_liquid { 2 } else if is_pelvis { 1 } else { 0 },
        liquid_anchor: if upper_liquid {
            [h_bind[0] as f32, (h_bind[1] + 5.8) as f32, (h_bind[2] - 14.0) as f32]
        } else {
            [p_bind[0] as f32, (p_bind[1] + 4.0) as f32, (p_bind[2] - 3.0) as f32]
        },
        marker_world: first_marker,
    }
}

/// Computes the per-frame 3D world-space green position marker (`定位綠點`) on the partner's
/// active attachment target anchor (mouth / chest / pelvis / hand / foot / armpit + XYZ cm offset).
pub fn attachment_marker_for_preview(
    partner_sk: &Skeleton,
    partner_clip: &Clip,
    partner_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    placement: [f64; 4],
    attach_mode: &str,
    attach_offset: [f64; 3],
) -> Vec<[f32; 3]> {
    let target_mode = AttachTarget::parse(attach_mode);
    let (p_bfwd, p_bup) = skeleton_basis_vectors(partner_sk);
    let p_pelvis_i = partner_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
    let p_head_i = partner_sk
        .index
        .get("Bip001Head")
        .copied()
        .unwrap_or(p_pelvis_i);
    let p_neck_i = partner_sk.index.get("Bip001Neck").copied();
    let lip_local_head = detect_lip_local_in_head(partner_sk, p_head_i);
    let pelvis_local_hips = detect_pelvis_local_in_hips(partner_sk, p_pelvis_i, p_bfwd);
    let breast_roots = find_partner_breast_roots(partner_sk);
    let p_world =
        partner_sk.fk(&partner_sk.locals_from_clip_with_offsets(partner_clip, partner_offsets));
    let pmat = placement_matrix(placement[0], placement[1], placement[2], placement[3]);

    let mut out = Vec::with_capacity(p_world.len());
    for wf in &p_world {
        let pt = match target_mode {
            AttachTarget::Pelvis => {
                partner_pelvic_anchor(
                    partner_sk,
                    wf,
                    &pmat,
                    p_pelvis_i,
                    p_bfwd,
                    p_bup,
                    pelvis_local_hips,
                    attach_offset,
                )
                .0
            }
            AttachTarget::Chest => {
                partner_cleavage_anchor(partner_sk, wf, &pmat, p_bfwd, p_bup, breast_roots, attach_offset).0
            }
            AttachTarget::Foot => partner_foot_anchor(
                partner_sk,
                wf,
                &pmat,
                [0.0, 0.0, 70.0],
                "auto",
                [0.0; 3],
                attach_offset,
            )
            .map(|x| x.0)
            .unwrap_or_else(|| {
                partner_pelvic_anchor(
                    partner_sk,
                    wf,
                    &pmat,
                    p_pelvis_i,
                    p_bfwd,
                    p_bup,
                    pelvis_local_hips,
                    attach_offset,
                )
                .0
            }),
            AttachTarget::Armpit => partner_armpit_anchor(
                partner_sk,
                wf,
                &pmat,
                [0.0, 0.0, 100.0],
                p_bfwd,
                p_bup,
                attach_offset,
            )
            .map(|x| x.0)
            .unwrap_or_else(|| {
                partner_cleavage_anchor(partner_sk, wf, &pmat, p_bfwd, p_bup, breast_roots, attach_offset).0
            }),
            AttachTarget::LeftHand => partner_palm_anchor(partner_sk, wf, &pmat, true, attach_offset)
                .map(|x| x.0)
                .unwrap_or_else(|| {
                    partner_mouth_entrance(
                        partner_sk,
                        wf,
                        &pmat,
                        p_head_i,
                        p_neck_i,
                        p_bfwd,
                        p_bup,
                        lip_local_head,
                        attach_offset,
                    )
                    .center
                }),
            AttachTarget::RightHand => partner_palm_anchor(partner_sk, wf, &pmat, false, attach_offset)
                .map(|x| x.0)
                .unwrap_or_else(|| {
                    partner_mouth_entrance(
                        partner_sk,
                        wf,
                        &pmat,
                        p_head_i,
                        p_neck_i,
                        p_bfwd,
                        p_bup,
                        lip_local_head,
                        attach_offset,
                    )
                    .center
                }),
            _ => {
                partner_mouth_entrance(
                    partner_sk,
                    wf,
                    &pmat,
                    p_head_i,
                    p_neck_i,
                    p_bfwd,
                    p_bup,
                    lip_local_head,
                    attach_offset,
                )
                .center
            }
        };
        out.push([pt[0] as f32, pt[1] as f32, pt[2] as f32]);
    }
    out
}

pub struct LiquidMeshBuffers {
    pub index_buf: Vec<u8>,
    pub pos_buf: Vec<u8>,
    pub vec_buf: Vec<u8>,
    pub uv_buf: Vec<u8>,
    pub col_buf: Vec<u8>,
    pub blend_buf: Vec<u8>,
    pub index_count: usize,
    pub vertex_count: usize,
}

pub fn build_liquid_buffers(bone_local_idx: u8, blend_stride: usize) -> LiquidMeshBuffers {
    const DROPS: usize = 12;
    const VERTS_PER_DROP: usize = 6;
    const TRIS: [[u32; 3]; 8] = [
        [4, 0, 2],
        [4, 2, 1],
        [4, 1, 3],
        [4, 3, 0],
        [5, 2, 0],
        [5, 1, 2],
        [5, 3, 1],
        [5, 0, 3],
    ];
    let n_verts = DROPS * VERTS_PER_DROP;
    let mut index_buf = Vec::with_capacity(DROPS * 8 * 3 * 4);
    for d in 0..DROPS {
        let base = (d * VERTS_PER_DROP) as u32;
        for tri in TRIS {
            for k in tri {
                index_buf.extend_from_slice(&(base + k).to_le_bytes());
            }
        }
    }

    let pos_buf = vec![0u8; n_verts * 12];
    let mut vec_buf = Vec::with_capacity(n_verts * 8);
    let mut uv_buf = Vec::with_capacity(n_verts * 4);
    let mut col_buf = Vec::with_capacity(n_verts * 4);
    let mut blend_buf = Vec::with_capacity(n_verts * blend_stride);

    let normals: [[i8; 4]; 6] = [
        [127, 0, 0, 127],
        [-127, 0, 0, 127],
        [0, 127, 0, 127],
        [0, -127, 0, 127],
        [0, 0, 127, 127],
        [0, 0, -127, 127],
    ];
    let uv_half = 0x3C00_u16.to_le_bytes();

    for v in 0..n_verts {
        let n = normals[v % 6];
        vec_buf.extend_from_slice(&[n[0] as u8, n[1] as u8, n[2] as u8, n[3] as u8]);
        vec_buf.extend_from_slice(&[0u8, 0, 127, 127]);
        uv_buf.extend_from_slice(&uv_half);
        uv_buf.extend_from_slice(&uv_half);
        col_buf.extend_from_slice(&[245, 248, 255, 225]);
        if blend_stride == 8 {
            blend_buf.extend_from_slice(&[bone_local_idx, 0, 0, 0, 255, 0, 0, 0]);
        } else {
            blend_buf.extend_from_slice(&[bone_local_idx, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0]);
        }
    }

    LiquidMeshBuffers {
        index_buf,
        pos_buf,
        vec_buf,
        uv_buf,
        col_buf,
        blend_buf,
        index_count: DROPS * 8 * 3,
        vertex_count: n_verts,
    }
}

pub fn write_liquid_gloss_dds(path: &Path) -> Result<()> {
    let w = 16u32;
    let h = 16u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f32 + 0.5) / w as f32 - 0.5;
            let dy = (y as f32 + 0.5) / h as f32 - 0.5;
            let spec = (1.0 - (dx * dx + dy * dy).sqrt() * 1.4).clamp(0.0, 1.0);
            let i = ((y * w + x) * 4) as usize;
            rgba[i] = (232.0 + 23.0 * spec) as u8;
            rgba[i + 1] = (236.0 + 19.0 * spec) as u8;
            rgba[i + 2] = (244.0 + 11.0 * spec) as u8;
            rgba[i + 3] = (175.0 + 65.0 * spec) as u8;
        }
    }
    write_dds_rgba8(path, w, h, &rgba, true)
}

pub fn ensure_sounds_folders(data_dir: &Path) -> Result<PathBuf> {
    let root = data_dir.join("sounds");
    for sub in [
        "impact",
        "oral",
        "climax",
        "oral_climax",
        "voice_light",
        "voice_deep",
        "packs",
    ] {
        fs::create_dir_all(root.join(sub))?;
    }
    let readme = root.join("使用說明.txt");
    if !readme.is_file() {
        let txt = "WAI 自訂互動音效與聲線套組目錄說明\r\n\
            ====================================\r\n\
            可將自己的 .wav / .mp3 / .ogg / .flac 放入對應資料夾，或於「聲音管理」匯入／匯出聲線套組 ZIP：\r\n\
            - impact\\       節奏撞擊音效\r\n\
            - oral\\         口部／濕潤音效\r\n\
            - climax\\       高潮／射精音效\r\n\
            - oral_climax\\  口交高潮專屬人聲\r\n\
            - voice_light\\  少女聲線\r\n\
            - voice_deep\\   御姐聲線\r\n\
            - packs\\<名稱>\\{moan,oral,climax,oral_climax}\\  自訂角色聲線套組\r\n";
        let _ = fs::write(&readme, txt.as_bytes());
    }
    Ok(root)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InteractionAudioConfig {
    pub climax_auto_link: bool,
    pub climax_without_contact: bool,
    #[serde(default)]
    pub climax_trigger_mode: String,
    #[serde(default)]
    pub clip_duration_sec: f64,
    #[serde(default)]
    pub climax_cues_sec: Vec<f64>,
    pub climax_expr_set: usize,
    pub climax_threshold: f64,
    pub liquid_enabled: bool,
    pub audio_link_enabled: bool,
    pub sfx_impact_vol: i32,
    pub sfx_oral_vol: i32,
    pub sfx_climax_vol: i32,
    pub voice_mode: String,
    pub voice_vol: i32,
    pub mouth_active: bool,
    pub has_contact: bool,
    pub sounds_dir: String,
}

impl Default for InteractionAudioConfig {
    fn default() -> Self {
        Self {
            climax_auto_link: false,
            climax_without_contact: false,
            climax_trigger_mode: "auto".to_string(),
            clip_duration_sec: 12.0,
            climax_cues_sec: Vec::new(),
            climax_expr_set: 1,
            climax_threshold: 1.0,
            liquid_enabled: false,
            audio_link_enabled: false,
            sfx_impact_vol: 70,
            sfx_oral_vol: 70,
            sfx_climax_vol: 80,
            voice_mode: "off".to_string(),
            voice_vol: 75,
            mouth_active: false,
            has_contact: true,
            sounds_dir: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ClimaxStatus {
    pub active: bool,
    pub playing: bool,
    pub paused: bool,
    pub progress: f64,
    pub stage: usize,
    pub speed: f64,
    pub expr_set: usize,
    pub climax_count: u32,
}

#[cfg(target_os = "windows")]
mod audio_win {
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(psz_sound: *const u16, hmod: usize, fdw_sound: u32) -> i32;
        fn mciSendStringW(
            lpsz_command: *const u16,
            lpsz_return_string: *mut u16,
            cch_return: u32,
            hwnd_callback: usize,
        ) -> u32;
    }

    pub fn play_wav_memory(wav: &[u8]) {
        const SND_ASYNC: u32 = 0x0001;
        const SND_NODEFAULT: u32 = 0x0002;
        const SND_MEMORY: u32 = 0x0004;
        unsafe {
            PlaySoundW(
                wav.as_ptr() as *const u16,
                0,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }

    pub fn stop_memory_sound() {
        unsafe {
            PlaySoundW(std::ptr::null(), 0, 0);
        }
    }

    pub fn play_file_mci(alias: &str, path: &std::path::Path, vol_0_100: i32) {
        let pstr = path.to_string_lossy();
        let send = |cmd: &str| {
            let w: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let mut r = [0u16; 64];
            unsafe {
                mciSendStringW(w.as_ptr(), r.as_mut_ptr(), 63, 0);
            }
        };
        send(&format!("stop {alias}"));
        send(&format!("close {alias}"));
        let is_wav = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("wav"))
            .unwrap_or(false);
        let ty = if is_wav { "waveaudio" } else { "mpegvideo" };
        send(&format!("open \"{pstr}\" type {ty} alias {alias}"));
        send(&format!("setaudio {alias} volume to {}", vol_0_100.clamp(0, 100) * 10));
        send(&format!("play {alias} from 0"));
    }
}

#[cfg(not(target_os = "windows"))]
mod audio_win {
    pub fn play_wav_memory(_wav: &[u8]) {}
    pub fn stop_memory_sound() {}
    pub fn play_file_mci(_alias: &str, _path: &std::path::Path, _vol_0_100: i32) {}
}

#[derive(Clone, Copy)]
enum CueKind {
    Impact,
    Oral,
    Climax,
    OralClimax,
    VoiceLight,
    VoiceDeep,
}

fn synth_pcm_wav(kind: CueKind, vol_pct: i32) -> Vec<u8> {
    let amp = (vol_pct.clamp(0, 100) as f64 / 100.0) * 0.45;
    let sr = 22050u32;
    let dur_s = match kind {
        CueKind::Impact => 0.14,
        CueKind::Oral => 0.19,
        CueKind::Climax | CueKind::OralClimax => 0.75,
        CueKind::VoiceLight | CueKind::VoiceDeep => 0.42,
    };
    let n_samples = (sr as f64 * dur_s) as usize;
    let mut pcm = Vec::with_capacity(44 + n_samples * 2);
    let data_bytes = (n_samples * 2) as u32;
    pcm.extend_from_slice(b"RIFF");
    pcm.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    pcm.extend_from_slice(b"WAVEfmt ");
    pcm.extend_from_slice(&16u32.to_le_bytes());
    pcm.extend_from_slice(&1u16.to_le_bytes()); // PCM
    pcm.extend_from_slice(&1u16.to_le_bytes()); // Mono
    pcm.extend_from_slice(&sr.to_le_bytes());
    pcm.extend_from_slice(&(sr * 2).to_le_bytes());
    pcm.extend_from_slice(&2u16.to_le_bytes());
    pcm.extend_from_slice(&16u16.to_le_bytes());
    pcm.extend_from_slice(b"data");
    pcm.extend_from_slice(&data_bytes.to_le_bytes());

    let mut lfsr = 0xACE1_u32;
    for i in 0..n_samples {
        let t = i as f64 / sr as f64;
        lfsr ^= lfsr << 13;
        lfsr ^= lfsr >> 17;
        lfsr ^= lfsr << 5;
        let noise = ((lfsr & 0xFFFF) as f64 / 32768.0) - 1.0;

        let s = match kind {
            CueKind::Impact => {
                let env = (-t * 28.0).exp() * (t * 80.0).min(1.0);
                let thud = (2.0 * PI * (135.0 * (-t * 14.0).exp() + 48.0) * t).sin();
                (0.78 * thud + 0.22 * noise) * env
            }
            CueKind::Oral => {
                let env = (-t * 16.0).exp() * (t * 45.0).min(1.0);
                let bubble = (2.0 * PI * (480.0 + 360.0 * (-t * 18.0).exp()) * t).sin();
                (0.55 * bubble + 0.45 * noise) * env
            }
            CueKind::Climax | CueKind::OralClimax => {
                let env = (-t * 3.4).exp() * (t * 22.0).min(1.0);
                let shimmer = (2.0 * PI * 320.0 * t).sin() * 0.5
                    + (2.0 * PI * 480.0 * t).sin() * 0.35
                    + (2.0 * PI * 640.0 * t).sin() * 0.20;
                shimmer * env
            }
            CueKind::VoiceLight => {
                let env = (-t * 5.2).exp() * (t * 24.0).min(1.0);
                let f0 = 490.0 - 95.0 * t + 14.0 * (2.0 * PI * 5.5 * t).sin();
                ((2.0 * PI * f0 * t).sin() * 0.72 + (2.0 * PI * f0 * 2.0 * t).sin() * 0.22) * env
            }
            CueKind::VoiceDeep => {
                let env = (-t * 5.0).exp() * (t * 20.0).min(1.0);
                let f0 = 265.0 - 55.0 * t + 10.0 * (2.0 * PI * 4.8 * t).sin();
                ((2.0 * PI * f0 * t).sin() * 0.76 + (2.0 * PI * f0 * 2.0 * t).sin() * 0.24) * env
            }
        };
        let q = (s * amp * 32767.0).round().clamp(-32767.0, 32767.0) as i16;
        pcm.extend_from_slice(&q.to_le_bytes());
    }
    pcm
}

struct EngineInner {
    cfg: InteractionAudioConfig,
    playing: bool,
    paused: bool,
    speed: f64,
    progress: f64,
    anim_time_sec: f64,
    lead_voiced: bool,
    climax_count: u32,
    beat_acc: f64,
    voice_acc: f64,
    pick_seq: usize,
    stop_flag: bool,
}

pub struct InteractionAudioEngine {
    inner: Arc<Mutex<EngineInner>>,
    wav_slots: Arc<Mutex<(Vec<u8>, Vec<u8>)>>,
    worker: Option<JoinHandle<()>>,
}

impl InteractionAudioEngine {
    pub fn start(
        initial: InteractionAudioConfig,
        on_tick: impl Fn(ClimaxStatus) + Send + 'static,
    ) -> Self {
        let inner = Arc::new(Mutex::new(EngineInner {
            cfg: initial,
            playing: false,
            paused: false,
            speed: 1.0,
            progress: 0.0,
            anim_time_sec: 0.0,
            lead_voiced: false,
            climax_count: 0,
            beat_acc: 0.0,
            voice_acc: 0.0,
            pick_seq: 0,
            stop_flag: false,
        }));
        let wav_slots = Arc::new(Mutex::new((Vec::new(), Vec::new())));
        let in_t = Arc::clone(&inner);
        let ws_t = Arc::clone(&wav_slots);

        let worker = thread::spawn(move || {
            let mut last_t = Instant::now();
            let mut last_emit = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(80));
                let dt = last_t.elapsed().as_secs_f64().clamp(0.0, 0.25);
                last_t = Instant::now();

                let mut trigger_cues: Vec<(CueKind, i32, String, String)> = Vec::new();
                let mut status_out: Option<ClimaxStatus> = None;

                {
                    let Ok(mut st) = in_t.lock() else { break };
                    if st.stop_flag {
                        break;
                    }
                    let cue_mode = st.cfg.climax_trigger_mode.eq_ignore_ascii_case("cues")
                        && !st.cfg.climax_cues_sec.is_empty();
                    let no_contact = st.cfg.climax_without_contact
                        || st.cfg.climax_trigger_mode.eq_ignore_ascii_case("no_contact");
                    let can_build = st.cfg.climax_auto_link
                        && st.playing
                        && !st.paused
                        && (cue_mode || no_contact || st.cfg.has_contact);

                    let queue_voice = |cues: &mut Vec<(CueKind, i32, String, String)>,
                                       vmode: &str,
                                       vvol: i32,
                                       sdir: &str| {
                        if vvol <= 0 || vmode == "off" {
                            return;
                        }
                        let kind = if vmode == "deep" {
                            CueKind::VoiceDeep
                        } else {
                            CueKind::VoiceLight
                        };
                        cues.push((kind, vvol, sdir.to_string(), vmode.to_string()));
                    };

                    if can_build && cue_mode {
                        // EAI v5.7.6: Pink markers mark the exact climax-end + ejaculation moment;
                        // lead-in voice & expression start automatically ahead of the marker.
                        let dur = st.cfg.clip_duration_sec.max(1.0);
                        let prev_t = st.anim_time_sec;
                        let step_t = dt * st.speed;
                        let next_t = (prev_t + step_t) % dur;
                        st.anim_time_sec = next_t;
                        st.beat_acc += step_t;

                        let lead_win = (2.6 / st.speed.max(0.5)).min(dur * 0.45).max(0.35);
                        let mut hit_cue = false;
                        let mut min_rem = dur;
                        for &ct_raw in &st.cfg.climax_cues_sec {
                            let ct = ct_raw.rem_euclid(dur);
                            let crossed = if next_t >= prev_t {
                                ct > prev_t && ct <= next_t
                            } else {
                                ct > prev_t || ct <= next_t
                            };
                            if crossed {
                                hit_cue = true;
                            }
                            let rem = (ct - next_t).rem_euclid(dur);
                            if rem < min_rem {
                                min_rem = rem;
                            }
                        }

                        if hit_cue {
                            st.progress = 0.0;
                            st.lead_voiced = false;
                            st.climax_count += 1;
                            if st.cfg.audio_link_enabled && st.cfg.sfx_climax_vol > 0 {
                                let ck = if st.cfg.mouth_active {
                                    CueKind::OralClimax
                                } else {
                                    CueKind::Climax
                                };
                                trigger_cues.push((
                                    ck,
                                    st.cfg.sfx_climax_vol,
                                    st.cfg.sounds_dir.clone(),
                                    st.cfg.voice_mode.clone(),
                                ));
                            }
                        } else if min_rem <= lead_win {
                            let frac = (1.0 - min_rem / lead_win).clamp(0.0, 0.99);
                            st.progress = 0.68 + 0.31 * frac;
                            if !st.lead_voiced && st.cfg.audio_link_enabled {
                                st.lead_voiced = true;
                                queue_voice(
                                    &mut trigger_cues,
                                    &st.cfg.voice_mode,
                                    st.cfg.voice_vol,
                                    &st.cfg.sounds_dir,
                                );
                            }
                        } else {
                            st.lead_voiced = false;
                            let cycle_span = (dur - lead_win).max(0.5);
                            let elapsed_after = (cycle_span - (min_rem - lead_win)).clamp(0.0, cycle_span);
                            st.progress = (0.65 * (elapsed_after / cycle_span)).clamp(0.0, 0.65);
                            if st.cfg.audio_link_enabled && st.beat_acc >= 0.42 {
                                st.beat_acc = 0.0;
                                if st.cfg.mouth_active && st.cfg.sfx_oral_vol > 0 {
                                    trigger_cues.push((
                                        CueKind::Oral,
                                        st.cfg.sfx_oral_vol,
                                        st.cfg.sounds_dir.clone(),
                                        st.cfg.voice_mode.clone(),
                                    ));
                                } else if st.cfg.sfx_impact_vol > 0 {
                                    trigger_cues.push((
                                        CueKind::Impact,
                                        st.cfg.sfx_impact_vol,
                                        st.cfg.sounds_dir.clone(),
                                        st.cfg.voice_mode.clone(),
                                    ));
                                }
                            }
                        }
                    } else if can_build {
                        let base_rate = 0.075 / st.cfg.climax_threshold.clamp(0.5, 2.0);
                        st.progress += dt * st.speed * base_rate;
                        st.beat_acc += dt * st.speed;
                        st.voice_acc += dt * st.speed;

                        if st.progress >= 1.0 {
                            st.progress = 0.0;
                            st.climax_count += 1;
                            if st.cfg.audio_link_enabled && st.cfg.sfx_climax_vol > 0 {
                                let ck = if st.cfg.mouth_active {
                                    CueKind::OralClimax
                                } else {
                                    CueKind::Climax
                                };
                                trigger_cues.push((
                                    ck,
                                    st.cfg.sfx_climax_vol,
                                    st.cfg.sounds_dir.clone(),
                                    st.cfg.voice_mode.clone(),
                                ));
                            }
                        } else if st.cfg.audio_link_enabled {
                            if st.beat_acc >= 0.42 {
                                st.beat_acc = 0.0;
                                if st.cfg.mouth_active && st.cfg.sfx_oral_vol > 0 {
                                    trigger_cues.push((
                                        CueKind::Oral,
                                        st.cfg.sfx_oral_vol,
                                        st.cfg.sounds_dir.clone(),
                                        st.cfg.voice_mode.clone(),
                                    ));
                                } else if st.cfg.sfx_impact_vol > 0 {
                                    trigger_cues.push((
                                        CueKind::Impact,
                                        st.cfg.sfx_impact_vol,
                                        st.cfg.sounds_dir.clone(),
                                        st.cfg.voice_mode.clone(),
                                    ));
                                }
                            }
                            if st.voice_acc >= 2.2 && st.cfg.voice_vol > 0 {
                                st.voice_acc = 0.0;
                                queue_voice(
                                    &mut trigger_cues,
                                    &st.cfg.voice_mode,
                                    st.cfg.voice_vol,
                                    &st.cfg.sounds_dir,
                                );
                            }
                        }
                    }

                    if last_emit.elapsed() >= Duration::from_millis(200) || !trigger_cues.is_empty()
                    {
                        last_emit = Instant::now();
                        let stage = if st.progress < 0.34 {
                            1
                        } else if st.progress < 0.72 {
                            2
                        } else {
                            3
                        };
                        status_out = Some(ClimaxStatus {
                            active: st.cfg.climax_auto_link,
                            playing: st.playing,
                            paused: st.paused,
                            progress: (st.progress * 1000.0).round() / 1000.0,
                            stage,
                            speed: st.speed,
                            expr_set: st.cfg.climax_expr_set,
                            climax_count: st.climax_count,
                        });
                    }
                }

                for (kind, vol, sdir, vmode) in trigger_cues {
                    Self::dispatch_cue(&in_t, &ws_t, kind, vol, &sdir, &vmode);
                }
                if let Some(s) = status_out {
                    on_tick(s);
                }
            }
        });

        Self {
            inner,
            wav_slots,
            worker: Some(worker),
        }
    }

    fn dispatch_cue(
        inner: &Arc<Mutex<EngineInner>>,
        wav_slots: &Arc<Mutex<(Vec<u8>, Vec<u8>)>>,
        kind: CueKind,
        vol: i32,
        sounds_dir: &str,
        voice_mode: &str,
    ) {
        if vol <= 0 {
            return;
        }
        let pack_id = voice_mode.strip_prefix("pack:");
        let mut candidate_folders: Vec<(PathBuf, &'static str)> = Vec::new();
        if !sounds_dir.is_empty() {
            let root = Path::new(sounds_dir);
            if let Some(pid) = pack_id {
                let pdir = root.join("packs").join(pid);
                match kind {
                    CueKind::VoiceLight | CueKind::VoiceDeep => {
                        candidate_folders.push((pdir.join("moan"), "moan"));
                    }
                    CueKind::Oral => {
                        candidate_folders.push((pdir.join("oral"), "oral"));
                    }
                    CueKind::OralClimax => {
                        candidate_folders.push((pdir.join("oral_climax"), "oral_climax"));
                        candidate_folders.push((pdir.join("climax"), "climax"));
                    }
                    CueKind::Climax => {
                        candidate_folders.push((pdir.join("climax"), "climax"));
                    }
                    CueKind::Impact => {}
                }
            }
            match kind {
                CueKind::Impact => candidate_folders.push((root.join("impact"), "impact")),
                CueKind::Oral => candidate_folders.push((root.join("oral"), "oral")),
                CueKind::OralClimax => {
                    candidate_folders.push((root.join("oral_climax"), "oral_climax"));
                    candidate_folders.push((root.join("climax"), "climax"));
                }
                CueKind::Climax => candidate_folders.push((root.join("climax"), "climax")),
                CueKind::VoiceLight => {
                    candidate_folders.push((root.join("voice_light"), "voice_light"))
                }
                CueKind::VoiceDeep => {
                    candidate_folders.push((root.join("voice_deep"), "voice_deep"))
                }
            }
        }
        for (folder, sub) in candidate_folders {
            if let Ok(rd) = fs::read_dir(&folder) {
                let mut files: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .and_then(|s| s.to_str())
                                .map(|e| {
                                    matches!(
                                        e.to_ascii_lowercase().as_str(),
                                        "wav" | "mp3" | "ogg" | "m4a" | "flac"
                                    )
                                })
                                .unwrap_or(false)
                    })
                    .collect();
                files.sort();
                if !files.is_empty() {
                    let seq = inner
                        .lock()
                        .map(|mut g| {
                            g.pick_seq = g.pick_seq.wrapping_add(1);
                            g.pick_seq
                        })
                        .unwrap_or(0);
                    let chosen = &files[seq % files.len()];
                    let alias = format!("wai_cue_{sub}");
                    audio_win::play_file_mci(&alias, chosen, vol);
                    return;
                }
            }
        }
        let wav = synth_pcm_wav(kind, vol);
        if let Ok(mut slots) = wav_slots.lock() {
            audio_win::stop_memory_sound();
            slots.1 = std::mem::take(&mut slots.0);
            slots.0 = wav;
            audio_win::play_wav_memory(&slots.0);
        }
    }

    pub fn update_config(&self, cfg: InteractionAudioConfig) {
        if let Ok(mut st) = self.inner.lock() {
            st.cfg = cfg;
        }
    }

    pub fn set_playback(&self, playing: bool, paused: bool, reset_progress: bool) {
        if let Ok(mut st) = self.inner.lock() {
            st.playing = playing;
            st.paused = paused;
            if reset_progress {
                st.progress = 0.0;
                st.anim_time_sec = 0.0;
                st.lead_voiced = false;
            }
        }
    }

    pub fn adjust_speed(&self, delta: f64) {
        if let Ok(mut st) = self.inner.lock() {
            st.speed = (st.speed + delta).clamp(0.5, 2.0);
        }
    }

    pub fn preview_slot(&self, slot_key: &str) {
        let (sdir, vmode, vol) = self
            .inner
            .lock()
            .map(|st| {
                (
                    st.cfg.sounds_dir.clone(),
                    st.cfg.voice_mode.clone(),
                    st.cfg.voice_vol.max(70),
                )
            })
            .unwrap_or_else(|_| (String::new(), "light".to_string(), 75));
        let owned_vmode;
        let (kind, eff_vmode) = if let Some(rest) = slot_key.strip_prefix("pack:") {
            if let Some((pid, sub)) = rest.rsplit_once(':') {
                owned_vmode = format!("pack:{pid}");
                let k = match sub {
                    "oral" => CueKind::Oral,
                    "climax" => CueKind::Climax,
                    "oral_climax" => CueKind::OralClimax,
                    _ => CueKind::VoiceLight,
                };
                (k, owned_vmode.as_str())
            } else {
                (CueKind::VoiceLight, slot_key)
            }
        } else {
            match slot_key {
                "impact" => (CueKind::Impact, vmode.as_str()),
                "oral" => (CueKind::Oral, "off"),
                "climax" => (CueKind::Climax, "off"),
                "oral_climax" => (CueKind::OralClimax, "off"),
                "voice_deep" | "deep" => (CueKind::VoiceDeep, "deep"),
                _ => (CueKind::VoiceLight, "light"),
            }
        };
        Self::dispatch_cue(&self.inner, &self.wav_slots, kind, vol, &sdir, eff_vmode);
    }

    pub fn test_climax_now(&self) -> ClimaxStatus {
        let (vol, sdir, vmode, vvol, mouth_on, status) = {
            let Ok(mut st) = self.inner.lock() else {
                return ClimaxStatus::default();
            };
            st.progress = 1.0;
            st.climax_count += 1;
            let status = ClimaxStatus {
                active: st.cfg.climax_auto_link,
                playing: st.playing,
                paused: st.paused,
                progress: 1.0,
                stage: 3,
                speed: st.speed,
                expr_set: st.cfg.climax_expr_set,
                climax_count: st.climax_count,
            };
            (
                st.cfg.sfx_climax_vol.max(50),
                st.cfg.sounds_dir.clone(),
                st.cfg.voice_mode.clone(),
                st.cfg.voice_vol,
                st.cfg.mouth_active,
                status,
            )
        };
        let ck = if mouth_on {
            CueKind::OralClimax
        } else {
            CueKind::Climax
        };
        Self::dispatch_cue(&self.inner, &self.wav_slots, ck, vol, &sdir, &vmode);
        if vvol > 0 && vmode != "off" {
            let vk = if vmode == "deep" {
                CueKind::VoiceDeep
            } else {
                CueKind::VoiceLight
            };
            Self::dispatch_cue(&self.inner, &self.wav_slots, vk, vvol, &sdir, &vmode);
        }
        status
    }

    pub fn status(&self) -> ClimaxStatus {
        self.inner
            .lock()
            .map(|st| {
                let stage = if st.progress < 0.34 {
                    1
                } else if st.progress < 0.72 {
                    2
                } else {
                    3
                };
                ClimaxStatus {
                    active: st.cfg.climax_auto_link,
                    playing: st.playing,
                    paused: st.paused,
                    progress: (st.progress * 1000.0).round() / 1000.0,
                    stage,
                    speed: st.speed,
                    expr_set: st.cfg.climax_expr_set,
                    climax_count: st.climax_count,
                }
            })
            .unwrap_or_default()
    }
}

impl Drop for InteractionAudioEngine {
    fn drop(&mut self) {
        if let Ok(mut st) = self.inner.lock() {
            st.stop_flag = true;
        }
        audio_win::stop_memory_sound();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

pub const VOICE_PACK_SLOTS: &[&str] = &["moan", "oral", "climax", "oral_climax"];
pub const SHARED_AUDIO_SLOTS: &[&str] = &[
    "impact",
    "oral",
    "climax",
    "oral_climax",
    "voice_light",
    "voice_deep",
];
const AUDIO_FILE_EXTS: &[&str] = &["wav", "mp3", "ogg", "m4a", "flac"];
const MAX_VOICE_ZIP_BYTES: u64 = 256 * 1024 * 1024;

pub fn sanitize_pack_id(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '`' | '&'
                )
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    trimmed.chars().take(48).collect()
}

fn is_supported_audio_path(p: &Path) -> bool {
    p.extension()
        .and_then(|s| s.to_str())
        .map(|e| AUDIO_FILE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn list_audio_files_in(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_file() && is_supported_audio_path(&p) {
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    out.push(name.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

pub fn create_voice_pack(sounds_dir: &Path, pack_name: &str) -> anyhow::Result<String> {
    let pid = sanitize_pack_id(pack_name);
    if pid.is_empty() {
        anyhow::bail!("聲線套組名稱不可為空");
    }
    let pdir = sounds_dir.join("packs").join(&pid);
    for slot in VOICE_PACK_SLOTS {
        fs::create_dir_all(pdir.join(slot))?;
    }
    Ok(pid)
}

pub fn list_audio_assets(sounds_dir: &Path) -> anyhow::Result<serde_json::Value> {
    let mut shared = serde_json::Map::new();
    for &slot in SHARED_AUDIO_SLOTS {
        shared.insert(
            slot.to_string(),
            serde_json::json!(list_audio_files_in(&sounds_dir.join(slot))),
        );
    }

    let mut packs = Vec::new();
    let packs_root = sounds_dir.join("packs");
    if let Ok(rd) = fs::read_dir(&packs_root) {
        let mut pack_dirs: Vec<(String, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_dir() {
                    let id = sanitize_pack_id(&e.file_name().to_string_lossy());
                    if !id.is_empty() {
                        return Some((id, p));
                    }
                }
                None
            })
            .collect();
        pack_dirs.sort_by(|a, b| a.0.cmp(&b.0));
        for (pid, pdir) in pack_dirs {
            let mut slots = serde_json::Map::new();
            let mut total = 0usize;
            for &slot in VOICE_PACK_SLOTS {
                let files = list_audio_files_in(&pdir.join(slot));
                total += files.len();
                slots.insert(slot.to_string(), serde_json::json!(files));
            }
            packs.push(serde_json::json!({
                "id": pid,
                "total_files": total,
                "slots": slots,
            }));
        }
    }

    Ok(serde_json::json!({
        "sounds_dir": sounds_dir.to_string_lossy(),
        "shared": shared,
        "packs": packs,
    }))
}

pub fn import_audio_file_to_slot(
    sounds_dir: &Path,
    pack_id: Option<&str>,
    slot: &str,
    src_file: &Path,
) -> anyhow::Result<String> {
    if !src_file.is_file() || !is_supported_audio_path(src_file) {
        anyhow::bail!("不支援的音訊檔案格式（支援 WAV / MP3 / OGG / M4A / FLAC）");
    }
    let target_dir = if let Some(raw_pid) = pack_id.filter(|s| !s.trim().is_empty()) {
        let pid = sanitize_pack_id(raw_pid);
        if pid.is_empty() || !VOICE_PACK_SLOTS.contains(&slot) {
            anyhow::bail!("無效的聲線套組或槽位：{slot}");
        }
        sounds_dir.join("packs").join(pid).join(slot)
    } else {
        if !SHARED_AUDIO_SLOTS.contains(&slot) {
            anyhow::bail!("無效的音效槽位：{slot}");
        }
        sounds_dir.join(slot)
    };
    fs::create_dir_all(&target_dir)?;
    let raw_fname = src_file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("clip.wav");
    let fname = sanitize_pack_id(raw_fname);
    let safe_fname = if fname.is_empty() {
        "clip.wav".to_string()
    } else {
        fname
    };
    let dst = target_dir.join(&safe_fname);
    fs::copy(src_file, &dst)?;
    Ok(safe_fname)
}

pub fn export_voice_packs_zip(
    sounds_dir: &Path,
    pack_ids: &[String],
    zip_path: &Path,
) -> anyhow::Result<usize> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    let packs_root = sounds_dir.join("packs");
    let mut selected: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&packs_root) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_dir() {
                continue;
            }
            let pid = sanitize_pack_id(&ent.file_name().to_string_lossy());
            if pid.is_empty() {
                continue;
            }
            if pack_ids.is_empty() || pack_ids.iter().any(|x| x == &pid) {
                selected.push((pid, p));
            }
        }
    }
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    if selected.is_empty() {
        anyhow::bail!("目前沒有可匯出的自訂聲線套組");
    }
    if let Some(par) = zip_path.parent() {
        fs::create_dir_all(par)?;
    }
    let f = fs::File::create(zip_path)?;
    let mut zw = ZipWriter::new(f);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let pack_names: Vec<String> = selected.iter().map(|(id, _)| id.clone()).collect();
    let manifest = serde_json::json!({
        "format": "wwai-voice-packs",
        "version": 1,
        "packs": pack_names,
    });
    zw.start_file("manifest.json", opts)?;
    zw.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())?;

    for (pid, pdir) in &selected {
        for &slot in VOICE_PACK_SLOTS {
            let sdir = pdir.join(slot);
            if let Ok(rd) = fs::read_dir(&sdir) {
                for ent in rd.flatten() {
                    let fp = ent.path();
                    if fp.is_file() && is_supported_audio_path(&fp) {
                        if let Some(fname) = fp.file_name().and_then(|s| s.to_str()) {
                            let arc_path = format!("packs/{pid}/{slot}/{fname}");
                            zw.start_file(arc_path, opts)?;
                            zw.write_all(&fs::read(&fp)?)?;
                        }
                    }
                }
            }
        }
    }
    zw.finish()?;
    Ok(selected.len())
}

pub fn import_voice_pack_zip(sounds_dir: &Path, zip_path: &Path) -> anyhow::Result<(usize, usize)> {
    use std::collections::HashSet;
    use std::io::Read;
    use zip::ZipArchive;

    let f = fs::File::open(zip_path)?;
    let mut za = ZipArchive::new(f)?;
    let mut imported_packs: HashSet<String> = HashSet::new();
    let mut imported_files = 0usize;
    let fallback_pack = zip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(sanitize_pack_id)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "CustomPack".to_string());

    for i in 0..za.len() {
        let mut entry = za.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        if entry.size() > MAX_VOICE_ZIP_BYTES {
            anyhow::bail!("音訊壓縮包內檔案過大：{}", entry.name());
        }
        let norm = entry.name().replace('\\', "/");
        if norm.starts_with('/') || norm.contains("..") {
            continue;
        }
        let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() || parts.last() == Some(&"manifest.json") {
            continue;
        }
        let fname = sanitize_pack_id(parts.last().copied().unwrap_or(""));
        if fname.is_empty() || !is_supported_audio_path(Path::new(&fname)) {
            continue;
        }

        let (pid, slot) = if parts.len() >= 4 && parts[0] == "packs" && VOICE_PACK_SLOTS.contains(&parts[2]) {
            (sanitize_pack_id(parts[1]), parts[2])
        } else if parts.len() >= 3 && VOICE_PACK_SLOTS.contains(&parts[parts.len() - 2]) {
            (sanitize_pack_id(parts[parts.len() - 3]), parts[parts.len() - 2])
        } else if parts.len() == 2 && VOICE_PACK_SLOTS.contains(&parts[0]) {
            (fallback_pack.clone(), parts[0])
        } else {
            continue;
        };
        if pid.is_empty() {
            continue;
        }

        let pdir = sounds_dir.join("packs").join(&pid);
        for &s in VOICE_PACK_SLOTS {
            fs::create_dir_all(pdir.join(s))?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        let dst = pdir.join(slot).join(&fname);
        if dst.is_file() {
            if let Ok(existing) = fs::read(&dst) {
                if existing == bytes {
                    imported_packs.insert(pid);
                    continue;
                }
            }
        }
        fs::write(&dst, &bytes)?;
        imported_packs.insert(pid);
        imported_files += 1;
    }

    if imported_packs.is_empty() {
        anyhow::bail!("壓縮包內找不到有效的聲線套組音檔（需包含 moan / oral / climax / oral_climax 音訊槽位）");
    }
    Ok((imported_packs.len(), imported_files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skeleton::FORMAT_NAME;

    #[test]
    fn front_entry_mouth_opening_only_on_front_approach() {
        let host_sk = Skeleton::load_builtin("rover_male").unwrap();
        let part_sk = Skeleton::load_builtin("yangyang").unwrap();
        let host_clip = Clip {
            format: FORMAT_NAME.to_string(),
            version: 1,
            name: "host".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 5,
            tracks: std::collections::HashMap::new(),
            morphs: std::collections::HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let mut host_front = host_clip.clone();
        let mut front_partner = host_clip.clone();
        // Place partner directly in front at +20 cm facing host (yaw=180) and elevated -55 cm so tip enters mouth
        let res_front = analyze_pair_contact_and_apply_mouth(
            &host_sk,
            &mut host_front,
            None,
            &part_sk,
            &mut front_partner,
            None,
            [0.0, 20.0, -55.0, 180.0],
            "auto",
            [0.0, 0.0, 0.0],
        );
        assert!(res_front.mouth_active, "front approach should activate mouth contact: {res_front:?}");
        assert!(front_partner.morphs.get("O").map(|v| v[2]).unwrap_or(0.0) > 0.20);
        assert!(front_partner.morphs.get("A").map(|v| v[2]).unwrap_or(0.0) > 0.15);

        let mut host_rear = host_clip.clone();
        let mut rear_partner = host_clip.clone();
        // Same offset, but facing AWAY (yaw=0 -> tip approaches back of head!)
        let res_rear = analyze_pair_contact_and_apply_mouth(
            &host_sk,
            &mut host_rear,
            None,
            &part_sk,
            &mut rear_partner,
            None,
            [0.0, 20.0, -55.0, 0.0],
            "auto",
            [0.0, 0.0, 0.0],
        );
        assert!(!res_rear.mouth_active, "rear approach must NOT open mouth: {res_rear:?}");
    }

    #[test]
    fn articulated_dih_bones_aim_toward_mouth_anchor() {
        let mut host_sk = Skeleton::load_builtin("rover_male").unwrap();
        let pelvis_idx = host_sk.index["Bip001Pelvis"];
        let mk_mat = |p: [f64; 3]| -> Mat4 {
            [
                [1.0, 0.0, 0.0, p[0]],
                [0.0, 1.0, 0.0, p[1]],
                [0.0, 0.0, 1.0, p[2]],
                [0.0, 0.0, 0.0, 1.0],
            ]
        };
        let add_bone = |sk: &mut Skeleton, name: &str, parent: usize, pos: [f64; 3]| -> usize {
            let idx = sk.names.len();
            let b = mk_mat(pos);
            let inv = mat4_inv_affine(&b);
            let lb = mat4_mul(&sk.inv_bind[parent], &b);
            sk.names.push(name.to_string());
            sk.parents.push(parent as i32);
            sk.index.insert(name.to_string(), idx);
            sk.bind.push(b);
            sk.inv_bind.push(inv);
            sk.local_bind.push(lb);
            idx
        };
        let i_base = add_bone(&mut host_sk, "Bip001DihBase", pelvis_idx, [0.0, 1.5, 74.0]);
        let i_shaft = add_bone(&mut host_sk, "Bip001DihShaft", i_base, [0.0, 10.2, 77.0]);
        let i_tip = add_bone(&mut host_sk, "Bip001DihTip", i_shaft, [0.0, 19.0, 80.1]);

        let part_sk = Skeleton::load_builtin("yangyang").unwrap();
        let mut host_clip = Clip {
            format: FORMAT_NAME.to_string(),
            version: 1,
            name: "host".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 10,
            tracks: std::collections::HashMap::new(),
            morphs: std::collections::HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let mut part_clip = host_clip.clone();
        // Place partner mouth ~9 cm below and 4 cm to the side of the un-aimed tip
        let res = analyze_pair_contact_and_apply_mouth(
            &host_sk,
            &mut host_clip,
            None,
            &part_sk,
            &mut part_clip,
            None,
            [4.0, 21.0, -65.0, 180.0],
            "mouth",
            [0.0, 0.0, 0.0],
        );
        assert!(res.mouth_active, "mouth mode should engage and open mouth");
        assert!(res.engaged_frames > 0);
        assert!(host_clip.tracks.contains_key("Bip001DihBase"));
        assert!(host_clip.tracks.contains_key("Bip001DihShaft"));
        assert!(host_clip.tracks.contains_key("__wai_dih_tgt"));
        assert!(host_clip.tracks.contains_key("__wai_dih_base"));
        let fk_after = host_sk.fk(&host_sk.locals_from_clip_with_offsets(&host_clip, None));
        let tip_after = mat4_trans(&fk_after[9][i_tip]);
        let target = [
            res.marker_world[0] as f64,
            res.marker_world[1] as f64,
            res.marker_world[2] as f64,
        ];
        let err_before = vec3_norm(vec3_sub([0.0, 19.0, 80.1], target));
        let err_after = vec3_norm(vec3_sub(tip_after, target));
        assert!(
            err_after < err_before * 0.45,
            "aimed tip should move closer to mouth anchor: before={err_before:.2} after={err_after:.2}"
        );

        let mut sec = host_sk.sections[0].clone();
        let next_loc = sec.local_to_skeleton.len();
        sec.local_to_skeleton.insert(next_loc.to_string(), i_base);
        sec.local_to_skeleton.insert((next_loc + 1).to_string(), i_shaft);
        let layout = crate::bake::section_layout(&host_sk, &sec).unwrap();
        let dih_entries: Vec<_> = layout
            .iter()
            .filter(|e| e.mode == crate::bake::MODE_DIH_AIM)
            .collect();
        assert_eq!(dih_entries.len(), 2);
        let const_idx = dih_entries[0].anchor_local as usize;
        assert_eq!(layout[const_idx].mode, crate::bake::MODE_CONST);
        let skin = host_sk.skin_matrices_with_offsets(&host_clip, false, None);
        let packed = crate::bake::pack_section_with_clip(&skin, Some(&host_clip), &layout);
        assert_eq!(packed.len(), host_clip.frame_count * layout.len() * 80);

        // Pelvic insertion drives `V_Spread` cross-section vulva parting channel
        let mut host_pel = Clip {
            format: FORMAT_NAME.to_string(),
            version: 1,
            name: "host_pel".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 10,
            tracks: std::collections::HashMap::new(),
            morphs: std::collections::HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let mut part_pel = host_pel.clone();
        let res_pel = analyze_pair_contact_and_apply_mouth(
            &host_sk,
            &mut host_pel,
            None,
            &part_sk,
            &mut part_pel,
            None,
            [0.0, 12.0, -3.0, 180.0],
            "pelvis",
            [0.0, 0.0, 0.0],
        );
        assert!(res_pel.engaged_frames > 0, "pelvis mode should engage");
        let v_spread = part_pel
            .morphs
            .get(crate::face_morph::PELVIC_SPREAD_CHANNEL)
            .expect("pelvic penetration should populate V_Spread morph channel");
        assert!(
            v_spread.iter().copied().fold(0.0_f32, f32::max) > 0.35,
            "V_Spread should open during deep pelvic penetration"
        );

        // High supine partner (`ΔZ = +6 cm`, leaned back `-80 deg`) clamps internal shaft tip
        // beneath the anterior belly skin (`u_fwd <= 2.4 cm`) instead of piercing out.
        let lean = 80.0_f64.to_radians();
        let axes = AttachAxes {
            right: [1.0, 0.0, 0.0],
            up: [0.0, lean.sin(), lean.cos()],
            forward: [0.0, -lean.cos(), lean.sin()],
        };
        let b = [0.0, -2.5, 0.0];
        let e = [0.0, 0.0, 6.0];
        let l = 17.5;
        let canal = safe_normalize(
            vec3_add(vec3_scale(axes.up, 0.96), vec3_scale(axes.forward, 0.22)),
            axes.up,
        );
        let raw_aim = virtual_canal_aim_target(b, e, canal, l);
        let raw_dir = vec3_normalize(vec3_sub(raw_aim, b));
        let raw_tip = vec3_add(b, vec3_scale(raw_dir, l));
        let raw_fwd = vec3_dot(vec3_sub(raw_tip, e), axes.forward);
        assert!(raw_fwd > 4.0, "unclamped high supine tip would pierce belly: {raw_fwd:.2}");

        let clamped_aim = clamp_canal_tip_corridor(
            b,
            e,
            raw_aim,
            l,
            &axes,
            (-2.8, 0.35),
            (0.3, 13.2),
            2.2,
            2.35,
            Some(0.15),
        );
        let c_dir = vec3_normalize(vec3_sub(clamped_aim, b));
        let straight_c_tip = vec3_add(b, vec3_scale(c_dir, l));
        let mid_c = vec3_add(b, vec3_scale(c_dir, 0.5 * l));
        let safe_d = distal_shaft_corridor_tip(
            b,
            straight_c_tip,
            e,
            l,
            &axes,
            (-2.8, 0.35),
            (0.3, 13.2),
            2.2,
        )
        .expect("steep high supine pose should activate mid-shaft corridor curve");
        let distal_dir = vec3_normalize(vec3_sub(safe_d, mid_c));
        let c_tip = vec3_add(mid_c, vec3_scale(distal_dir, 0.5 * l));
        let c_fwd = vec3_dot(vec3_sub(c_tip, e), axes.forward);
        assert!(
            c_fwd < raw_fwd - 3.5 && c_fwd <= 0.85,
            "2-bone curved tip must stay safely beneath belly skin including glans radius: raw={raw_fwd:.2} curved={c_fwd:.2}"
        );
    }

    #[test]
    fn chest_foot_armpit_attach_modes_and_voice_pack_zip_roundtrip() {
        let host_sk = Skeleton::load_builtin("rover_male").unwrap();
        let part_sk = Skeleton::load_builtin("yangyang").unwrap();
        let base_clip = Clip {
            format: FORMAT_NAME.to_string(),
            version: 1,
            name: "test".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 4,
            tracks: std::collections::HashMap::new(),
            morphs: std::collections::HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let ext = AttachExtraParams {
            breast_partner_hands: true,
            foot_mode: "double_foot".to_string(),
            ..AttachExtraParams::default()
        };
        for (mode, z_off) in [("chest", -40.0), ("chest_mouth", -48.0), ("foot", 70.0), ("armpit", -42.0)] {
            let mut hc = base_clip.clone();
            let mut pc = base_clip.clone();
            let res = analyze_pair_contact_and_apply_mouth_ext(
                &host_sk,
                &mut hc,
                None,
                &part_sk,
                &mut pc,
                None,
                [8.0, 22.0, z_off, 180.0],
                mode,
                [0.0, 0.0, 0.0],
                &ext,
            );
            assert!(res.liquid_mode >= 1, "mode {mode} should classify liquid target");
            assert!(pc.gaze_yaw.is_some(), "eye_follow host_face should populate gaze_yaw");
        }

        // Voice pack ZIP export & import roundtrip with deduplication
        let tmp = std::env::temp_dir().join(format!("wai_vpack_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let s1 = ensure_sounds_folders(&tmp.join("d1")).unwrap();
        let pid = create_voice_pack(&s1, "SweetGirl").unwrap();
        let dummy_wav = tmp.join("sample.wav");
        fs::write(&dummy_wav, synth_pcm_wav(CueKind::VoiceLight, 60)).unwrap();
        import_audio_file_to_slot(&s1, Some(&pid), "oral_climax", &dummy_wav).unwrap();

        let zip_p = tmp.join("packs.zip");
        let exp_n = export_voice_packs_zip(&s1, &[], &zip_p).unwrap();
        assert_eq!(exp_n, 1);

        let s2 = ensure_sounds_folders(&tmp.join("d2")).unwrap();
        let (imp_p, imp_f) = import_voice_pack_zip(&s2, &zip_p).unwrap();
        assert_eq!((imp_p, imp_f), (1, 1));
        // Re-importing identical ZIP deduplicates existing identical audio files
        let (imp_p2, imp_f2) = import_voice_pack_zip(&s2, &zip_p).unwrap();
        assert_eq!((imp_p2, imp_f2), (1, 0));
        let _ = fs::remove_dir_all(&tmp);
    }
}

use crate::group_bake::placement_matrix;
use crate::math::{
    mat3_mul, mat3_mul_vec3, mat3_to_quat, mat3_transpose, mat4_inv_affine, mat4_mul, mat4_rot,
    mat4_trans, rotations_about, vec3_add, vec3_cross, vec3_dot, vec3_norm, vec3_scale, vec3_sub,
    Mat3, Mat4, Vec3,
};
use crate::retarget::{body_basis, retarget, rotation_of, shortest_arc_one, RetargetOptions};
use crate::skeleton::{Clip, Skeleton, Track, FORMAT_NAME};
use crate::vmd::VmdMotion;
use anyhow::{bail, Result};
use encoding_rs::SHIFT_JIS;
use std::collections::{BTreeSet, HashMap};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub right: f64,
    pub forward: f64,
    pub up: f64,
    pub yaw: f64,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            right: 0.0,
            forward: 48.0,
            up: 0.0,
            yaw: 180.0,
        }
    }
}

pub struct InteractionPreset {
    pub key: &'static str,
    pub label: &'static str,
    pub placement: Placement,
}

pub const INTERACTION_PRESETS: &[InteractionPreset] = &[
    InteractionPreset {
        key: "front_waist",
        label: "🤝 內建互動：正面雙手摟腰",
        placement: Placement {
            right: 0.0,
            forward: 48.0,
            up: 0.0,
            yaw: 180.0,
        },
    },
    InteractionPreset {
        key: "back_waist",
        label: "🫂 內建互動：背面雙手摟腰",
        placement: Placement {
            right: 0.0,
            forward: 44.0,
            up: 0.0,
            yaw: 0.0,
        },
    },
    InteractionPreset {
        key: "head_pat",
        label: "🫳 內建互動：雙手摸頭",
        placement: Placement {
            right: 0.0,
            forward: 50.0,
            up: 0.0,
            yaw: 180.0,
        },
    },
    InteractionPreset {
        key: "waist_hold",
        label: "🕺 內建互動：並肩單手攬腰",
        placement: Placement {
            right: 42.0,
            forward: 6.0,
            up: 0.0,
            yaw: 0.0,
        },
    },
    InteractionPreset {
        key: "hold_hands",
        label: "👫 內建互動：並肩十指牽手",
        placement: Placement {
            right: 48.0,
            forward: 4.0,
            up: 0.0,
            yaw: 0.0,
        },
    },
    InteractionPreset {
        key: "double_hand_hold",
        label: "💞 內建互動：面對面雙手牽手",
        placement: Placement {
            right: 0.0,
            forward: 46.0,
            up: 0.0,
            yaw: 180.0,
        },
    },
    InteractionPreset {
        key: "cheek_cup",
        label: "🥰 內建互動：單手溫柔捧臉",
        placement: Placement {
            right: 0.0,
            forward: 46.0,
            up: 0.0,
            yaw: 180.0,
        },
    },
    InteractionPreset {
        key: "dance_frame",
        label: "💃 內建互動：雙人舞扶腰牽手",
        placement: Placement {
            right: 0.0,
            forward: 48.0,
            up: 0.0,
            yaw: 180.0,
        },
    },
    InteractionPreset {
        key: "kabedon",
        label: "🧱 內建互動：單手壁咚凝視",
        placement: Placement {
            right: 0.0,
            forward: 45.0,
            up: 0.0,
            yaw: 180.0,
        },
    },
];

pub fn find_preset(action: &str) -> Option<&'static InteractionPreset> {
    INTERACTION_PRESETS.iter().find(|p| p.key == action)
}

pub fn is_pose_token(token: &str) -> bool {
    token
        .strip_prefix("pose:")
        .and_then(find_preset)
        .is_some()
}

pub fn pose_action_of(token: &str) -> &str {
    if is_pose_token(token) {
        &token[5..]
    } else {
        ""
    }
}

#[inline]
fn safe_norm(v: Vec3) -> Vec3 {
    let n = vec3_norm(v).max(1e-8);
    [v[0] / n, v[1] / n, v[2] / n]
}

fn dynamic_actor_axes(
    world: &[Vec<Mat4>],
    sk: &Skeleton,
) -> (Vec<Vec3>, Vec<Vec3>, Vec<Vec3>) {
    let f_cnt = world.len();
    let idx = &sk.index;
    let i_head = idx["Bip001Head"];
    let i_pel = idx["Bip001Pelvis"];
    let i_rt = idx["Bip001RThigh"];
    let i_lt = idx["Bip001LThigh"];

    let mut right = Vec::with_capacity(f_cnt);
    let mut up = Vec::with_capacity(f_cnt);
    let mut fwd = Vec::with_capacity(f_cnt);

    for f in 0..f_cnt {
        let u = safe_norm(vec3_sub(
            mat4_trans(&world[f][i_head]),
            mat4_trans(&world[f][i_pel]),
        ));
        let r_raw = vec3_sub(
            mat4_trans(&world[f][i_rt]),
            mat4_trans(&world[f][i_lt]),
        );
        let r = safe_norm(vec3_sub(r_raw, vec3_scale(u, vec3_dot(r_raw, u))));
        let fw = safe_norm(vec3_cross(r, u));
        up.push(u);
        right.push(r);
        fwd.push(fw);
    }

    if let (Some(&i_toe), Some(&i_foot)) = (idx.get("Bip001LToe0"), idx.get("Bip001LFoot")) {
        let mut dots = Vec::with_capacity(f_cnt);
        for f in 0..f_cnt {
            let t_raw = vec3_sub(
                mat4_trans(&world[f][i_toe]),
                mat4_trans(&world[f][i_foot]),
            );
            let t = vec3_sub(t_raw, vec3_scale(up[f], vec3_dot(t_raw, up[f])));
            dots.push(vec3_dot(t, fwd[f]));
        }
        dots.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = if f_cnt == 0 {
            0.0
        } else if f_cnt % 2 == 1 {
            dots[f_cnt / 2]
        } else {
            0.5 * (dots[f_cnt / 2 - 1] + dots[f_cnt / 2])
        };
        if median < 0.0 {
            for fw in &mut fwd {
                *fw = vec3_scale(*fw, -1.0);
            }
        }
    }

    (right, up, fwd)
}

#[inline]
fn set_mat4_rot(m: &mut Mat4, r: &Mat3) {
    for row in 0..3 {
        for col in 0..3 {
            m[row][col] = r[row][col];
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_two_bone_arm(
    world: &mut [Vec<Mat4>],
    local: &mut [Vec<Mat4>],
    host_sk: &Skeleton,
    side: &str,
    wrist_target: &[Vec3],
    wrap_dir: Option<&[Vec3]>,
    h_right: Vec3,
    h_up: Vec3,
    h_fwd: Vec3,
) -> Vec<usize> {
    let idx = &host_sk.index;
    let u_name = format!("Bip001{side}UpperArm");
    let f_name = format!("Bip001{side}Forearm");
    let h_name = format!("Bip001{side}Hand");
    let (Some(&u_i), Some(&f_i), Some(&h_i)) =
        (idx.get(&u_name), idx.get(&f_name), idx.get(&h_name))
    else {
        return Vec::new();
    };
    let c_name = format!("Bip001{side}Clavicle");
    let mut modified = Vec::new();
    let f_cnt = world.len();
    let side_sign = if side == "R" { 1.0 } else { -1.0 };

    // 1. Clavicle follow (18%)
    if let Some(&c_i) = idx.get(&c_name) {
        let p_c = host_sk.parents[c_i];
        for f in 0..f_cnt {
            let w_c0 = if p_c < 0 {
                local[f][c_i]
            } else {
                mat4_mul(&world[f][p_c as usize], &local[f][c_i])
            };
            let w_u_pre = mat4_mul(&w_c0, &host_sk.local_bind[u_i]);
            let c_pos = mat4_trans(&w_c0);
            let orig_cu = safe_norm(vec3_sub(mat4_trans(&w_u_pre), c_pos));
            let to_tgt = safe_norm(vec3_sub(wrist_target[f], c_pos));
            let blended_cu = safe_norm(vec3_add(
                vec3_scale(orig_cu, 0.82),
                vec3_scale(to_tgt, 0.18),
            ));
            let r_delta = shortest_arc_one(orig_cu, blended_cu);
            let mut w_c = w_c0;
            let r_new = mat3_mul(&r_delta, &mat4_rot(&w_c0));
            set_mat4_rot(&mut w_c, &r_new);
            world[f][c_i] = w_c;
            local[f][c_i] = if p_c >= 0 {
                mat4_mul(&mat4_inv_affine(&world[f][p_c as usize]), &w_c)
            } else {
                w_c
            };
        }
        modified.push(c_i);
    }

    // 2. Shoulder / elbow / wrist positions under current clavicle
    let p_u = host_sk.parents[u_i];
    let mut w_u0_list = Vec::with_capacity(f_cnt);
    let mut s_list = Vec::with_capacity(f_cnt);
    let mut v1_0_list = Vec::with_capacity(f_cnt);
    let mut l1_sum = 0.0_f64;
    let mut l2_sum = 0.0_f64;

    for f in 0..f_cnt {
        let w_u0 = if p_u < 0 {
            host_sk.local_bind[u_i]
        } else {
            mat4_mul(&world[f][p_u as usize], &host_sk.local_bind[u_i])
        };
        let w_f0 = mat4_mul(&w_u0, &host_sk.local_bind[f_i]);
        let w_h0 = mat4_mul(&w_f0, &host_sk.local_bind[h_i]);
        let s = mat4_trans(&w_u0);
        let e0 = mat4_trans(&w_f0);
        let w0 = mat4_trans(&w_h0);
        let v1_0 = vec3_sub(e0, s);
        let v2_0 = vec3_sub(w0, e0);
        l1_sum += vec3_norm(v1_0);
        l2_sum += vec3_norm(v2_0);
        w_u0_list.push(w_u0);
        s_list.push(s);
        v1_0_list.push(v1_0);
    }

    let l1 = l1_sum / f_cnt as f64;
    let l2 = l2_sum / f_cnt as f64;
    let min_d = (l1 - l2).abs() + 1.2;
    let max_d = (min_d + 0.5).max(l1 + l2 - 1.2);
    let pole_hint = vec3_sub(
        vec3_sub(vec3_scale(h_right, side_sign * 0.38), vec3_scale(h_fwd, 0.52)),
        vec3_scale(h_up, 0.76),
    );
    let mid_i = idx.get(&format!("Bip001{side}Finger2")).copied();

    for f in 0..f_cnt {
        let s = s_list[f];
        let diff = vec3_sub(wrist_target[f], s);
        let d_raw = vec3_norm(diff);
        let d = d_raw.clamp(min_d, max_d);
        let dir_st = vec3_scale(diff, 1.0 / d_raw.max(1e-6));
        let w_tgt = vec3_add(s, vec3_scale(dir_st, d));

        let cos_alpha = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d).max(1e-6)).clamp(-1.0, 1.0);
        let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();

        let mut pole_perp = vec3_sub(pole_hint, vec3_scale(dir_st, vec3_dot(pole_hint, dir_st)));
        if vec3_norm(pole_perp) < 1e-4 {
            let alt = vec3_scale(h_fwd, -1.0);
            pole_perp = vec3_sub(alt, vec3_scale(dir_st, vec3_dot(alt, dir_st)));
        }
        pole_perp = safe_norm(pole_perp);

        let e_tgt = vec3_add(
            vec3_add(s, vec3_scale(dir_st, l1 * cos_alpha)),
            vec3_scale(pole_perp, l1 * sin_alpha),
        );

        let r_delta1 = shortest_arc_one(safe_norm(v1_0_list[f]), safe_norm(vec3_sub(e_tgt, s)));
        let mut w_u = w_u0_list[f];
        let r_u = mat3_mul(&r_delta1, &mat4_rot(&w_u));
        set_mat4_rot(&mut w_u, &r_u);
        world[f][u_i] = w_u;
        local[f][u_i] = if p_u >= 0 {
            mat4_mul(&mat4_inv_affine(&world[f][p_u as usize]), &w_u)
        } else {
            w_u
        };

        let w_f_pre = mat4_mul(&w_u, &host_sk.local_bind[f_i]);
        let w_h_pre = mat4_mul(&w_f_pre, &host_sk.local_bind[h_i]);
        let f_pos = mat4_trans(&w_f_pre);
        let v2_pre = vec3_sub(mat4_trans(&w_h_pre), f_pos);
        let r_delta2 = shortest_arc_one(safe_norm(v2_pre), safe_norm(vec3_sub(w_tgt, f_pos)));
        let mut w_f = w_f_pre;
        let r_f = mat3_mul(&r_delta2, &mat4_rot(&w_f_pre));
        set_mat4_rot(&mut w_f, &r_f);
        world[f][f_i] = w_f;
        local[f][f_i] = mat4_mul(&mat4_inv_affine(&w_u), &w_f);

        let w_h_after = mat4_mul(&w_f, &host_sk.local_bind[h_i]);
        let mut w_h = w_h_after;
        if let (Some(wd), Some(m_i)) = (wrap_dir, mid_i) {
            let w_m_after = mat4_mul(&w_h_after, &host_sk.local_bind[m_i]);
            let cur_fdir = safe_norm(vec3_sub(mat4_trans(&w_m_after), mat4_trans(&w_h_after)));
            let want_fdir = safe_norm(vec3_add(
                vec3_scale(cur_fdir, 0.45),
                vec3_scale(safe_norm(wd[f]), 0.55),
            ));
            let r_hand_delta = shortest_arc_one(cur_fdir, want_fdir);
            let r_h = mat3_mul(&r_hand_delta, &mat4_rot(&w_h_after));
            set_mat4_rot(&mut w_h, &r_h);
        }
        world[f][h_i] = w_h;
        local[f][h_i] = mat4_mul(&mat4_inv_affine(&w_f), &w_h);
    }

    modified.push(u_i);
    modified.push(f_i);
    modified.push(h_i);
    modified
}

pub fn generate_host_interaction_clip(
    host_sk: &Skeleton,
    partner_sk: &Skeleton,
    partner_clip: &Clip,
    action: &str,
    placement: &Placement,
    contact_offset_cm: [f64; 3],
) -> Result<Clip> {
    let Some(preset) = find_preset(action) else {
        bail!("不支援的內建互動姿勢：{action}");
    };

    let p_world_local = partner_sk.fk(&partner_sk.locals_from_clip(partner_clip));
    let f_cnt = p_world_local.len();
    let fps = partner_clip.fps;
    let loop_anim = partner_clip.loop_anim;

    let p_mat = placement_matrix(
        placement.right,
        placement.forward,
        placement.up,
        placement.yaw,
    );
    let pw: Vec<Vec<Mat4>> = p_world_local
        .iter()
        .map(|row| row.iter().map(|m| mat4_mul(&p_mat, m)).collect())
        .collect();

    let h_bind_pos: HashMap<String, Vec3> = host_sk
        .index
        .iter()
        .map(|(n, &i)| (n.clone(), mat4_trans(&host_sk.bind[i])))
        .collect();
    let h_basis = body_basis(&h_bind_pos);
    let h_right = [h_basis[0][0], h_basis[1][0], h_basis[2][0]];
    let h_up = [h_basis[0][1], h_basis[1][1], h_basis[2][1]];
    let h_fwd = [h_basis[0][2], h_basis[1][2], h_basis[2][2]];

    let (p_right, p_up, p_fwd) = dynamic_actor_axes(&pw, partner_sk);
    let lat: Vec<Vec3> = (0..f_cnt)
        .map(|f| {
            if vec3_dot(p_right[f], h_right) >= 0.0 {
                p_right[f]
            } else {
                vec3_scale(p_right[f], -1.0)
            }
        })
        .collect();

    let user_offset = vec3_add(
        vec3_add(
            vec3_scale(h_right, contact_offset_cm[0]),
            vec3_scale(h_fwd, contact_offset_cm[1]),
        ),
        vec3_scale(h_up, contact_offset_cm[2]),
    );

    let p_idx = &partner_sk.index;
    let i_pel = p_idx["Bip001Pelvis"];
    let i_spine = p_idx
        .get("Bip001Spine1")
        .copied()
        .unwrap_or_else(|| p_idx["Bip001Spine"]);
    let i_head = p_idx["Bip001Head"];

    let p_pelvis: Vec<Vec3> = (0..f_cnt).map(|f| mat4_trans(&pw[f][i_pel])).collect();
    let p_spine: Vec<Vec3> = (0..f_cnt).map(|f| mat4_trans(&pw[f][i_spine])).collect();
    let p_head: Vec<Vec3> = (0..f_cnt).map(|f| mat4_trans(&pw[f][i_head])).collect();

    let n_bones = host_sk.names.len();
    let mut local = vec![host_sk.local_bind.clone(); f_cnt];
    let mut world = host_sk.fk(&local);
    let mut modified_set = BTreeSet::new();

    let h_idx = &host_sk.index;
    let eff_fps = fps.max(1.0);
    let breath: Vec<f64> = (0..f_cnt)
        .map(|f| (2.0 * PI * 0.35 * (f as f64 / eff_fps)).sin() * 1.1_f64.to_radians())
        .collect();

    let (spine_pitch_deg, head_look_w) = match action {
        "double_hand_hold" | "cheek_cup" => (3.8, 0.45),
        "kabedon" => (6.2, 0.52),
        _ => (1.5, 0.38),
    };

    for (bone_name, look_weight, pitch_bias_deg) in [
        ("Bip001Spine1", 0.12_f64, spine_pitch_deg),
        ("Bip001Neck", 0.22_f64, 0.0_f64),
        ("Bip001Head", head_look_w, 0.0_f64),
    ] {
        let Some(&bi) = h_idx.get(bone_name) else {
            continue;
        };
        let pb = host_sk.parents[bi];
        for f in 0..f_cnt {
            let w0 = if pb < 0 {
                local[f][bi]
            } else {
                mat4_mul(&world[f][pb as usize], &local[f][bi])
            };
            let look_dir = safe_norm(vec3_sub(p_head[f], mat4_trans(&w0)));
            let r_comp = vec3_dot(look_dir, h_right).clamp(-0.45, 0.45);
            let u_comp = vec3_dot(look_dir, h_up).clamp(-0.38, 0.38);
            let clamped_dir = safe_norm(vec3_add(
                vec3_add(vec3_scale(h_fwd, 0.65), vec3_scale(h_right, r_comp)),
                vec3_scale(h_up, u_comp),
            ));
            let blend_dir = safe_norm(vec3_add(
                vec3_scale(h_fwd, 1.0 - look_weight),
                vec3_scale(clamped_dir, look_weight),
            ));
            let mut r_look = shortest_arc_one(h_fwd, blend_dir);
            if bone_name == "Bip001Spine1" {
                let r_breath = rotations_about(h_right, breath[f] + pitch_bias_deg.to_radians());
                r_look = mat3_mul(&r_breath, &r_look);
            }
            let mut w_new = w0;
            let r_new = mat3_mul(&r_look, &mat4_rot(&w0));
            set_mat4_rot(&mut w_new, &r_new);
            world[f][bi] = w_new;
            local[f][bi] = if pb >= 0 {
                mat4_mul(&mat4_inv_affine(&world[f][pb as usize]), &w_new)
            } else {
                w_new
            };
            for ci in (bi + 1)..n_bones {
                let pci = host_sk.parents[ci];
                world[f][ci] = if pci < 0 {
                    local[f][ci]
                } else {
                    mat4_mul(&world[f][pci as usize], &local[f][ci])
                };
            }
        }
        modified_set.insert(bi);
    }

    let waist_center: Vec<Vec3> = (0..f_cnt)
        .map(|f| vec3_add(p_pelvis[f], vec3_scale(vec3_sub(p_spine[f], p_pelvis[f]), 0.46)))
        .collect();

    let partner_hand = |name: &str, sign: f64| -> Vec<Vec3> {
        if let Some(&hi) = p_idx.get(name) {
            (0..f_cnt).map(|f| mat4_trans(&pw[f][hi])).collect()
        } else {
            (0..f_cnt)
                .map(|f| vec3_add(waist_center[f], vec3_scale(p_right[f], 16.0 * sign)))
                .collect()
        }
    };

    let mut target_l: Option<Vec<Vec3>> = None;
    let mut target_r: Option<Vec<Vec3>> = None;
    let mut wrap_l: Option<Vec<Vec3>> = None;
    let mut wrap_r: Option<Vec<Vec3>> = None;

    match action {
        "front_waist" => {
            target_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        vec3_add(
                            vec3_sub(
                                vec3_sub(waist_center[f], vec3_scale(lat[f], 13.0)),
                                vec3_scale(h_fwd, 4.5),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            target_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        vec3_add(
                            vec3_sub(
                                vec3_add(waist_center[f], vec3_scale(lat[f], 13.0)),
                                vec3_scale(h_fwd, 4.5),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            wrap_l = Some(
                (0..f_cnt)
                    .map(|f| safe_norm(vec3_add(vec3_scale(h_fwd, 0.65), vec3_scale(lat[f], 0.75))))
                    .collect(),
            );
            wrap_r = Some(
                (0..f_cnt)
                    .map(|f| safe_norm(vec3_sub(vec3_scale(h_fwd, 0.65), vec3_scale(lat[f], 0.75))))
                    .collect(),
            );
        }
        "back_waist" => {
            target_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        vec3_add(
                            vec3_add(
                                vec3_sub(waist_center[f], vec3_scale(lat[f], 11.5)),
                                vec3_scale(p_fwd[f], 7.5),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            target_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        vec3_add(
                            vec3_add(
                                vec3_add(waist_center[f], vec3_scale(lat[f], 11.5)),
                                vec3_scale(p_fwd[f], 7.5),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            wrap_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        safe_norm(vec3_sub(vec3_scale(lat[f], 0.85), vec3_scale(p_fwd[f], 0.45)))
                    })
                    .collect(),
            );
            wrap_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        safe_norm(vec3_sub(vec3_scale(lat[f], -0.85), vec3_scale(p_fwd[f], 0.45)))
                    })
                    .collect(),
            );
        }
        "head_pat" => {
            let mut tl = Vec::with_capacity(f_cnt);
            let mut tr = Vec::with_capacity(f_cnt);
            let mut wl = Vec::with_capacity(f_cnt);
            let mut wr = Vec::with_capacity(f_cnt);
            for f in 0..f_cnt {
                let t_sec = f as f64 / eff_fps;
                let pat = 1.6 * (2.0 * PI * 1.35 * t_sec).sin();
                let head_top = vec3_add(p_head[f], vec3_scale(p_up[f], 13.5));
                let l_pos = vec3_add(
                    vec3_sub(
                        vec3_sub(vec3_sub(head_top, vec3_scale(lat[f], 8.5)), vec3_scale(h_fwd, 3.0)),
                        vec3_scale(p_up[f], 2.0),
                    ),
                    user_offset,
                );
                let r_pos = vec3_add(
                    vec3_add(
                        vec3_sub(vec3_add(head_top, vec3_scale(lat[f], 6.0)), vec3_scale(h_fwd, 2.0)),
                        vec3_scale(h_up, pat),
                    ),
                    user_offset,
                );
                tl.push(l_pos);
                tr.push(r_pos);
                wl.push(safe_norm(vec3_sub(
                    vec3_add(vec3_scale(h_fwd, 0.6), vec3_scale(lat[f], 0.5)),
                    vec3_scale(h_up, 0.5),
                )));
                wr.push(safe_norm(vec3_sub(
                    vec3_sub(vec3_scale(h_fwd, 0.75), vec3_scale(lat[f], 0.35)),
                    vec3_scale(h_up, 0.4),
                )));
            }
            target_l = Some(tl);
            target_r = Some(tr);
            wrap_l = Some(wl);
            wrap_r = Some(wr);
        }
        "waist_hold" => {
            let h_pelvis = mat4_trans(&host_sk.bind[h_idx["Bip001Pelvis"]]);
            let avg_dot = p_pelvis
                .iter()
                .map(|&pp| vec3_dot(vec3_sub(pp, h_pelvis), h_right))
                .sum::<f64>()
                / f_cnt as f64;
            if avg_dot >= 0.0 {
                target_r = Some(
                    (0..f_cnt)
                        .map(|f| {
                            vec3_add(
                                vec3_sub(
                                    vec3_add(waist_center[f], vec3_scale(lat[f], 11.5)),
                                    vec3_scale(p_fwd[f], 3.0),
                                ),
                                user_offset,
                            )
                        })
                        .collect(),
                );
                wrap_r = Some(
                    (0..f_cnt)
                        .map(|f| {
                            safe_norm(vec3_add(vec3_scale(lat[f], -0.75), vec3_scale(p_fwd[f], 0.65)))
                        })
                        .collect(),
                );
            } else {
                target_l = Some(
                    (0..f_cnt)
                        .map(|f| {
                            vec3_add(
                                vec3_sub(
                                    vec3_sub(waist_center[f], vec3_scale(lat[f], 11.5)),
                                    vec3_scale(p_fwd[f], 3.0),
                                ),
                                user_offset,
                            )
                        })
                        .collect(),
                );
                wrap_l = Some(
                    (0..f_cnt)
                        .map(|f| {
                            safe_norm(vec3_add(vec3_scale(lat[f], 0.75), vec3_scale(p_fwd[f], 0.65)))
                        })
                        .collect(),
                );
            }
        }
        "hold_hands" => {
            let h_pelvis = mat4_trans(&host_sk.bind[h_idx["Bip001Pelvis"]]);
            let avg_dot = p_pelvis
                .iter()
                .map(|&pp| vec3_dot(vec3_sub(pp, h_pelvis), h_right))
                .sum::<f64>()
                / f_cnt as f64;
            let p_lh = partner_hand("Bip001LHand", -1.0);
            let p_rh = partner_hand("Bip001RHand", 1.0);
            let d_l: f64 = p_lh
                .iter()
                .map(|&v| vec3_norm(vec3_sub(v, h_pelvis)))
                .sum::<f64>()
                / f_cnt as f64;
            let d_r: f64 = p_rh
                .iter()
                .map(|&v| vec3_norm(vec3_sub(v, h_pelvis)))
                .sum::<f64>()
                / f_cnt as f64;
            let near_hand = if d_l <= d_r { p_lh } else { p_rh };
            if avg_dot >= 0.0 {
                target_r = Some(
                    (0..f_cnt)
                        .map(|f| {
                            let sway = 0.9 * (2.0 * PI * 0.45 * (f as f64 / eff_fps)).sin();
                            vec3_add(
                                vec3_add(
                                    vec3_add(
                                        vec3_sub(near_hand[f], vec3_scale(lat[f], 2.2)),
                                        vec3_scale(p_up[f], 1.2),
                                    ),
                                    vec3_scale(h_fwd, sway),
                                ),
                                user_offset,
                            )
                        })
                        .collect(),
                );
                wrap_r = Some(
                    (0..f_cnt)
                        .map(|f| {
                            safe_norm(vec3_add(
                                vec3_sub(vec3_scale(lat[f], 0.65), vec3_scale(h_up, 0.55)),
                                vec3_scale(h_fwd, 0.35),
                            ))
                        })
                        .collect(),
                );
            } else {
                target_l = Some(
                    (0..f_cnt)
                        .map(|f| {
                            let sway = 0.9 * (2.0 * PI * 0.45 * (f as f64 / eff_fps)).sin();
                            vec3_add(
                                vec3_add(
                                    vec3_add(
                                        vec3_add(near_hand[f], vec3_scale(lat[f], 2.2)),
                                        vec3_scale(p_up[f], 1.2),
                                    ),
                                    vec3_scale(h_fwd, sway),
                                ),
                                user_offset,
                            )
                        })
                        .collect(),
                );
                wrap_l = Some(
                    (0..f_cnt)
                        .map(|f| {
                            safe_norm(vec3_add(
                                vec3_sub(vec3_scale(lat[f], -0.65), vec3_scale(h_up, 0.55)),
                                vec3_scale(h_fwd, 0.35),
                            ))
                        })
                        .collect(),
                );
            }
        }
        "double_hand_hold" => {
            let p_lh = partner_hand("Bip001LHand", -1.0);
            let p_rh = partner_hand("Bip001RHand", 1.0);
            let lh_side: f64 = (0..f_cnt)
                .map(|f| vec3_dot(vec3_sub(p_lh[f], p_pelvis[f]), h_right))
                .sum::<f64>()
                / f_cnt as f64;
            let rh_side: f64 = (0..f_cnt)
                .map(|f| vec3_dot(vec3_sub(p_rh[f], p_pelvis[f]), h_right))
                .sum::<f64>()
                / f_cnt as f64;
            let (hand_hl, hand_hr) = if lh_side <= rh_side {
                (p_lh, p_rh)
            } else {
                (p_rh, p_lh)
            };
            target_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        let ref_l = vec3_add(
                            vec3_sub(waist_center[f], vec3_scale(lat[f], 14.0)),
                            vec3_scale(p_up[f], 4.0),
                        );
                        let meet_l = vec3_add(vec3_scale(hand_hl[f], 0.68), vec3_scale(ref_l, 0.32));
                        vec3_add(
                            vec3_add(vec3_sub(meet_l, vec3_scale(h_fwd, 3.0)), vec3_scale(p_up[f], 2.0)),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            target_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        let ref_r = vec3_add(
                            vec3_add(waist_center[f], vec3_scale(lat[f], 14.0)),
                            vec3_scale(p_up[f], 4.0),
                        );
                        let meet_r = vec3_add(vec3_scale(hand_hr[f], 0.68), vec3_scale(ref_r, 0.32));
                        vec3_add(
                            vec3_add(vec3_sub(meet_r, vec3_scale(h_fwd, 3.0)), vec3_scale(p_up[f], 2.0)),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            wrap_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        safe_norm(vec3_sub(
                            vec3_add(vec3_scale(h_fwd, 0.72), vec3_scale(lat[f], 0.45)),
                            vec3_scale(h_up, 0.35),
                        ))
                    })
                    .collect(),
            );
            wrap_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        safe_norm(vec3_sub(
                            vec3_sub(vec3_scale(h_fwd, 0.72), vec3_scale(lat[f], 0.45)),
                            vec3_scale(h_up, 0.35),
                        ))
                    })
                    .collect(),
            );
        }
        "cheek_cup" => {
            target_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        let caress = 0.7 * (2.0 * PI * 0.55 * (f as f64 / eff_fps)).sin();
                        vec3_add(
                            vec3_add(
                                vec3_sub(
                                    vec3_sub(vec3_add(p_head[f], vec3_scale(lat[f], 7.8)), vec3_scale(p_up[f], 2.2)),
                                    vec3_scale(h_fwd, 4.5),
                                ),
                                vec3_scale(p_up[f], caress),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            wrap_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        safe_norm(vec3_add(
                            vec3_sub(vec3_scale(h_fwd, 0.72), vec3_scale(lat[f], 0.48)),
                            vec3_scale(p_up[f], 0.42),
                        ))
                    })
                    .collect(),
            );
            target_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        vec3_add(
                            vec3_sub(
                                vec3_sub(vec3_sub(waist_center[f], vec3_scale(lat[f], 13.5)), vec3_scale(h_fwd, 5.0)),
                                vec3_scale(p_up[f], 3.0),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            wrap_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        safe_norm(vec3_sub(
                            vec3_add(vec3_scale(h_fwd, 0.60), vec3_scale(lat[f], 0.70)),
                            vec3_scale(h_up, 0.30),
                        ))
                    })
                    .collect(),
            );
        }
        "dance_frame" => {
            let p_lh = partner_hand("Bip001LHand", -1.0);
            let p_rh = partner_hand("Bip001RHand", 1.0);
            let lh_side: f64 = (0..f_cnt)
                .map(|f| vec3_dot(vec3_sub(p_lh[f], p_pelvis[f]), h_right))
                .sum::<f64>()
                / f_cnt as f64;
            let rh_side: f64 = (0..f_cnt)
                .map(|f| vec3_dot(vec3_sub(p_rh[f], p_pelvis[f]), h_right))
                .sum::<f64>()
                / f_cnt as f64;
            let hand_hl = if lh_side <= rh_side { p_lh } else { p_rh };
            target_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        let ref_pt = vec3_sub(
                            vec3_add(vec3_sub(p_spine[f], vec3_scale(lat[f], 23.0)), vec3_scale(p_up[f], 15.0)),
                            vec3_scale(h_fwd, 6.0),
                        );
                        let clasp = vec3_add(vec3_scale(hand_hl[f], 0.38), vec3_scale(ref_pt, 0.62));
                        vec3_add(clasp, user_offset)
                    })
                    .collect(),
            );
            wrap_l = Some(
                (0..f_cnt)
                    .map(|f| {
                        safe_norm(vec3_sub(
                            vec3_add(vec3_scale(h_fwd, 0.55), vec3_scale(h_up, 0.65)),
                            vec3_scale(lat[f], 0.35),
                        ))
                    })
                    .collect(),
            );
            target_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        vec3_add(
                            vec3_add(
                                vec3_add(waist_center[f], vec3_scale(lat[f], 11.5)),
                                vec3_scale(h_fwd, 1.5),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            wrap_r = Some(
                (0..f_cnt)
                    .map(|f| safe_norm(vec3_sub(vec3_scale(h_fwd, 0.65), vec3_scale(lat[f], 0.75))))
                    .collect(),
            );
        }
        "kabedon" => {
            target_r = Some(
                (0..f_cnt)
                    .map(|f| {
                        vec3_add(
                            vec3_add(
                                vec3_add(
                                    vec3_add(p_head[f], vec3_scale(lat[f], 19.5)),
                                    vec3_scale(p_up[f], 4.5),
                                ),
                                vec3_scale(h_fwd, 3.5),
                            ),
                            user_offset,
                        )
                    })
                    .collect(),
            );
            wrap_r = Some(vec![
                safe_norm(vec3_add(vec3_scale(h_up, 0.82), vec3_scale(h_fwd, 0.45)));
                f_cnt
            ]);
        }
        _ => unreachable!(),
    }

    if let Some(tl) = &target_l {
        modified_set.extend(solve_two_bone_arm(
            &mut world,
            &mut local,
            host_sk,
            "L",
            tl,
            wrap_l.as_deref(),
            h_right,
            h_up,
            h_fwd,
        ));
    }
    if let Some(tr) = &target_r {
        modified_set.extend(solve_two_bone_arm(
            &mut world,
            &mut local,
            host_sk,
            "R",
            tr,
            wrap_r.as_deref(),
            h_right,
            h_up,
            h_fwd,
        ));
    }

    let mut tracks = HashMap::new();
    for bi in modified_set {
        let mut quats: Vec<[f64; 4]> = (0..f_cnt)
            .map(|f| mat3_to_quat(&mat4_rot(&local[f][bi])))
            .collect();
        for f in 1..f_cnt {
            let dot = quats[f][0] * quats[f - 1][0]
                + quats[f][1] * quats[f - 1][1]
                + quats[f][2] * quats[f - 1][2]
                + quats[f][3] * quats[f - 1][3];
            if dot < 0.0 {
                quats[f] = [-quats[f][0], -quats[f][1], -quats[f][2], -quats[f][3]];
            }
        }
        let rot: Vec<[f64; 4]> = quats
            .into_iter()
            .map(|q| {
                [
                    (q[0] * 1e7).round() / 1e7,
                    (q[1] * 1e7).round() / 1e7,
                    (q[2] * 1e7).round() / 1e7,
                    (q[3] * 1e7).round() / 1e7,
                ]
            })
            .collect();
        tracks.insert(
            host_sk.names[bi].clone(),
            Track {
                rotation: Some(rot),
                translation: None,
            },
        );
    }

    Ok(Clip {
        format: FORMAT_NAME.to_string(),
        version: 1,
        name: preset.label.to_string(),
        fps,
        loop_anim,
        frame_count: f_cnt,
        tracks,
        morphs: HashMap::new(),
        gaze_yaw: None,
        gentle_smile: 0.0,
    })
}

pub fn compute_partner_gaze_yaw(
    host_sk: &Skeleton,
    partner_sk: &Skeleton,
    partner_clip: &Clip,
    placement: &Placement,
) -> Vec<f32> {
    let p_world_local = partner_sk.fk(&partner_sk.locals_from_clip(partner_clip));
    let f_cnt = p_world_local.len();
    let (Some(&head_i), Some(&h_head_i)) = (
        partner_sk.index.get("Bip001Head"),
        host_sk.index.get("Bip001Head"),
    ) else {
        return vec![0.0; f_cnt];
    };

    let p_mat = placement_matrix(
        placement.right,
        placement.forward,
        placement.up,
        placement.yaw,
    );
    let p_bind_pos: HashMap<String, Vec3> = partner_sk
        .index
        .iter()
        .map(|(n, &i)| (n.clone(), mat4_trans(&partner_sk.bind[i])))
        .collect();
    let p_basis = body_basis(&p_bind_pos);
    let bind_right = [p_basis[0][0], p_basis[1][0], p_basis[2][0]];
    let bind_fwd = [p_basis[0][2], p_basis[1][2], p_basis[2][2]];
    let r_bind_head_t = mat3_transpose(&rotation_of(&partner_sk.bind[head_i]));
    let host_head = mat4_trans(&host_sk.bind[h_head_i]);

    let mut out = Vec::with_capacity(f_cnt);
    for f in 0..f_cnt {
        let pw_head = mat4_mul(&p_mat, &p_world_local[f][head_i]);
        let delta_head = mat3_mul(&mat4_rot(&pw_head), &r_bind_head_t);
        let head_left = vec3_scale(mat3_mul_vec3(&delta_head, bind_right), -1.0);
        let head_fwd = mat3_mul_vec3(&delta_head, bind_fwd);
        let to_host = safe_norm(vec3_sub(host_head, mat4_trans(&pw_head)));
        let fwd_dot = vec3_dot(to_host, head_fwd);
        let left_dot = vec3_dot(to_host, head_left);
        let raw_yaw = left_dot.atan2(fwd_dot.max(1e-4)).to_degrees();
        let vis = ((fwd_dot - 0.10) / 0.35).clamp(0.0, 1.0);
        out.push((raw_yaw * vis).clamp(-18.0, 18.0) as f32);
    }
    out
}

pub fn generate_natural_idle_clip(sk: &Skeleton, frames: usize, fps: f64) -> Result<Clip> {
    let mut vmd = Vec::new();
    let mut header = b"Vocaloid Motion Data 0002\x00\x00\x00\x00\x00".to_vec();
    let mut model = b"NaturalIdle".to_vec();
    model.resize(20, 0);
    header.extend_from_slice(&model);
    vmd.extend_from_slice(&header);

    let mut curve64 = [0u8; 64];
    for b in &mut curve64[..8] {
        *b = 20;
    }
    for b in &mut curve64[8..16] {
        *b = 107;
    }

    let mut recs: Vec<u8> = Vec::new();
    let mut count = 0u32;

    let mut add_b = |name: &str, f: u32, pos: [f32; 3], rx: f64, ry: f64, rz: f64| {
        let (sx, cx) = (rx * 0.5).sin_cos();
        let (sy, cy) = (ry * 0.5).sin_cos();
        let (sz, cz) = (rz * 0.5).sin_cos();
        let qx = (sx * cy * cz - cx * sy * sz) as f32;
        let qy = (cx * sy * cz + sx * cy * sz) as f32;
        let qz = (cx * cy * sz - sx * sy * cz) as f32;
        let qw = (cx * cy * cz + sx * sy * sz) as f32;

        let (enc, _, _) = SHIFT_JIS.encode(name);
        let mut raw_name = [0u8; 15];
        let copy_len = enc.len().min(15);
        raw_name[..copy_len].copy_from_slice(&enc[..copy_len]);
        recs.extend_from_slice(&raw_name);
        recs.extend_from_slice(&f.to_le_bytes());
        recs.extend_from_slice(&pos[0].to_le_bytes());
        recs.extend_from_slice(&pos[1].to_le_bytes());
        recs.extend_from_slice(&pos[2].to_le_bytes());
        recs.extend_from_slice(&qx.to_le_bytes());
        recs.extend_from_slice(&qy.to_le_bytes());
        recs.extend_from_slice(&qz.to_le_bytes());
        recs.extend_from_slice(&qw.to_le_bytes());
        recs.extend_from_slice(&curve64);
        count += 1;
    };

    let total_f = frames.max(30);
    let step = (total_f / 8).max(1);
    let mut key_frames: Vec<usize> = (0..total_f).step_by(step).collect();
    if *key_frames.last().unwrap() != total_f - 1 {
        key_frames.push(total_f - 1);
    }

    for &f in &key_frames {
        let ph = 2.0 * PI * (f as f64) / (total_f as f64);
        let br = ph.sin();
        let fu = f as u32;
        add_b("センター", fu, [0.0, (0.04 * br) as f32, 0.0], 0.0, 0.0, 0.0);
        add_b("上半身", fu, [0.0; 3], (1.2 * br).to_radians(), 0.0, (0.6 * br).to_radians());
        add_b("上半身2", fu, [0.0; 3], (1.5 * br).to_radians(), 0.0, 0.0);
        add_b("首", fu, [0.0; 3], (-0.8 * br).to_radians(), (1.2 * br).to_radians(), 0.0);
        add_b("頭", fu, [0.0; 3], (-0.6 * br).to_radians(), (1.0 * br).to_radians(), 0.0);
        add_b("左腕", fu, [0.0; 3], 3.0_f64.to_radians(), 0.0, (-37.0 + 0.8 * br).to_radians());
        add_b("右腕", fu, [0.0; 3], 3.0_f64.to_radians(), 0.0, (37.0 - 0.8 * br).to_radians());
        add_b("左ひじ", fu, [0.0; 3], (-6.0_f64).to_radians(), (-8.0_f64).to_radians(), 0.0);
        add_b("右ひじ", fu, [0.0; 3], (-6.0_f64).to_radians(), 8.0_f64.to_radians(), 0.0);
    }

    vmd.extend_from_slice(&count.to_le_bytes());
    vmd.extend_from_slice(&recs);
    vmd.extend_from_slice(&[0u8; 20]);

    let src = VmdMotion::from_bytes(&vmd)?.sample()?;
    let (mut clip, _) = retarget(
        &src,
        sk,
        &RetargetOptions {
            name: "自然呼吸待機",
            loop_anim: true,
            in_place: true,
            foot_ik: true,
            preserve_toe_bind: true,
            ..Default::default()
        },
    )?;
    clip.fps = fps;
    Ok(clip)
}

#[cfg(test)]
mod idle_tests {
    use super::*;
    use crate::math::{mat3_mul, mat3_transpose, mat4_rot};

    /// The idle stands still, so the feet must keep the angle the model was built with.
    #[test]
    fn idle_keeps_the_ankle_straight() {
        for id in ["rover_male", "yangyang"] {
            let sk = Skeleton::load_builtin(id).unwrap();
            let clip = generate_natural_idle_clip(&sk, 30, 30.0).unwrap();
            let world = sk.fk(&sk.locals_from_clip(&clip));
            for bone in ["Bip001LFoot", "Bip001RFoot", "Bip001LToe0", "Bip001RToe0"] {
                let i = sk.index[bone];
                let r = mat3_mul(&mat4_rot(&world[0][i]), &mat3_transpose(&mat4_rot(&sk.bind[i])));
                let deg = ((r[0][0] + r[1][1] + r[2][2] - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees();
                assert!(deg < 1.0, "{id} {bone} is bent by {deg:.1} degrees");
            }
        }
    }
}

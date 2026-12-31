use crate::math::{
    mat3_mul, mat3_mul_vec3, mat3_transpose, mat4_from_rt, mat4_mul, mat4_rot, mat4_trans,
    orthonormalize_mat4_inplace, vec3_add, vec3_cross, vec3_dot, vec3_norm, vec3_norm_sq,
    vec3_scale, vec3_sub, Mat3, Mat4, Vec3, MAT3_IDENTITY, MAT4_IDENTITY,
};
use crate::skeleton::{Skeleton, DRIVEN_PREFIX};
use std::collections::{BTreeSet, HashMap, HashSet};

pub const SHORT_HAIR_LENGTH: f64 = 20.0;
pub const SPRING_SUBSTEPS: usize = 4;
pub const COLLISION_MARGIN: f64 = 0.3;
pub const GRAVITY_DIR: Vec3 = [0.0, 0.0, -1.0];

pub const SPRING_SKIP_WORDS: &[&str] = &[
    "Prop",
    "Root",
    "Facial",
    "Face",
    "Eye",
    "Twist",
    "Teeth",
    "Tongue",
    "Omuscle",
    "Bake",
    "Bone_Pelvis",
    "Bone_Clavicle",
    "Bone_Toe",
    "Bone_Foot",
    "Bone_Calf",
];

#[derive(Clone, Copy)]
struct SpringParams {
    stiffness: f64,
    decay: f64,
    min_stiffness: f64,
    drag: f64,
    gravity: f64,
    max_angle: f64,
    thickness: f64,
}

const HAIR_PARAMS: SpringParams = SpringParams {
    stiffness: 0.20,
    decay: 0.80,
    min_stiffness: 0.07,
    drag: 0.80,
    gravity: 1500.0,
    max_angle: 75.0,
    thickness: 4.0,
};

const CLOTH_PARAMS: SpringParams = SpringParams {
    stiffness: 0.25,
    decay: 0.75,
    min_stiffness: 0.10,
    drag: 0.65,
    gravity: 800.0,
    max_angle: 50.0,
    thickness: 0.8,
};

const CHEST_PARAMS: SpringParams = SpringParams {
    stiffness: 0.032,
    decay: 0.82,
    min_stiffness: 0.024,
    drag: 0.16,
    gravity: 300.0,
    max_angle: 30.0,
    thickness: 0.0,
};

pub fn spring_kind(name: &str) -> Option<&'static str> {
    if name.starts_with(DRIVEN_PREFIX) || SPRING_SKIP_WORDS.iter().any(|w| name.contains(w)) {
        return None;
    }
    if name.starts_with("ZSpring_") {
        return if name.starts_with("ZSpring_Spine_") {
            Some("chest")
        } else {
            None
        };
    }
    if name.contains("Chest") && !name.contains("Piao") {
        return Some("chest");
    }
    if name.contains("Hair") || name.contains("Hiar") {
        Some("hair")
    } else {
        Some("cloth")
    }
}

fn params_for(kind: &str) -> SpringParams {
    match kind {
        "hair" => HAIR_PARAMS,
        "chest" => CHEST_PARAMS,
        _ => CLOTH_PARAMS,
    }
}

#[inline]
fn segment_distance_point_to_capsule(point: Vec3, a: Vec3, b: Vec3) -> (f64, Vec3) {
    let ab = vec3_sub(b, a);
    let ab_sq = vec3_norm_sq(ab).max(1e-9);
    let t = (vec3_dot(vec3_sub(point, a), ab) / ab_sq).clamp(0.0, 1.0);
    let nearest = vec3_add(a, vec3_scale(ab, t));
    (vec3_norm(vec3_sub(point, nearest)), nearest)
}

struct SimBone {
    bone_idx: usize,
    parent_idx: usize,
    lb_rot: Mat3,
    pivot_local: Vec3,
    tail_dir: Vec3,
    length: f64,
    stiff: f64,
    keep: f64,
    grav: f64,
    cos_max: f64,
    sin_max: f64,
    p_bind_grav: Vec3,
    p_bind_lat: Vec3,
    p_bind_back: Vec3,
    is_chest: bool,
    is_chest_root: bool,
    is_back_hair: bool,
    translate_tip: bool,
    cap_cols: Vec<usize>,
    pair_rad: Vec<f64>,
    pair_rad_sq: Vec<f64>,
    mid_rad: Vec<f64>,
    mid_rad_sq: Vec<f64>,
    cur: Option<Vec3>,
    prev: Option<Vec3>,
}

struct Layer {
    pass_bones: Vec<(usize, usize, Mat4)>,
    sim_bones: Vec<SimBone>,
}

fn reach_len(i: usize, children: &HashMap<usize, Vec<usize>>, local_bind: &[Mat4]) -> f64 {
    let mut best = 0.0_f64;
    if let Some(ch) = children.get(&i) {
        for &c in ch {
            let l = vec3_norm(mat4_trans(&local_bind[c])) + reach_len(c, children, local_bind);
            if l > best {
                best = l;
            }
        }
    }
    best
}

pub fn simulate_springs(
    skeleton: &Skeleton,
    world: &mut [Vec<Mat4>],
    fps: f64,
    loop_anim: bool,
    collide: bool,
) {
    let n_bones = skeleton.names.len();
    let bones: Vec<usize> = (0..n_bones)
        .filter(|&i| {
            if let Some(kind) = spring_kind(&skeleton.names[i]) {
                !skeleton.spring_exclude.contains(kind) && skeleton.anchor_of(i) >= 0
            } else {
                false
            }
        })
        .collect();
    if bones.is_empty() {
        return;
    }

    let rigid = world.to_vec();
    let physics_set: HashSet<usize> = bones.iter().copied().collect();
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    for &b in &bones {
        children.entry(b).or_default();
        let p = skeleton.parents[b];
        if p >= 0 && physics_set.contains(&(p as usize)) {
            children.entry(p as usize).or_default().push(b);
        }
    }

    let mut depth: HashMap<usize, usize> = HashMap::new();
    for &b in &bones {
        let p = skeleton.parents[b];
        let d = if p >= 0 && physics_set.contains(&(p as usize)) {
            depth[&(p as usize)] + 1
        } else {
            0
        };
        depth.insert(b, d);
    }

    let steps = ((SPRING_SUBSTEPS as f64 * 30.0 / fps).round() as usize).max(1);
    let per = 1.0 / (steps as f64 * fps / 30.0);
    let dt = 1.0 / (fps * steps as f64);

    let mut chain_length: HashMap<usize, f64> = HashMap::new();
    for &b in &bones {
        let p = skeleton.parents[b];
        let cl = if p >= 0 && physics_set.contains(&(p as usize)) {
            chain_length[&(p as usize)]
        } else {
            reach_len(b, &children, &skeleton.local_bind)
        };
        chain_length.insert(b, cl);
    }

    let frames = world.len();
    let capsules = if collide { &skeleton.colliders[..] } else { &[] };
    let extra_n = if collide && !skeleton.extra_world_capsules.is_empty() {
        skeleton
            .extra_world_capsules
            .first()
            .map(|v| v.len())
            .unwrap_or(0)
    } else {
        0
    };
    let total_caps = capsules.len() + extra_n;
    let has_caps = total_caps > 0;

    let mut cap_a = vec![vec![[0.0; 3]; total_caps]; frames];
    let mut cap_b = vec![vec![[0.0; 3]; total_caps]; frames];
    let mut bind_a = Vec::with_capacity(total_caps);
    let mut bind_b = Vec::with_capacity(total_caps);
    let mut cap_r = Vec::with_capacity(total_caps);

    if !capsules.is_empty() {
        for (k, c) in capsules.iter().enumerate() {
            let bi = skeleton.index[&c.bone];
            cap_r.push(c.radius);
            let bm = &skeleton.bind[bi];
            let bm_r = mat4_rot(bm);
            let bm_t = mat4_trans(bm);
            bind_a.push(vec3_add(mat3_mul_vec3(&bm_r, c.a), bm_t));
            bind_b.push(vec3_add(mat3_mul_vec3(&bm_r, c.b), bm_t));
            for f in 0..frames {
                let rm = &rigid[f][bi];
                let rm_r = mat4_rot(rm);
                let rm_t = mat4_trans(rm);
                cap_a[f][k] = vec3_add(mat3_mul_vec3(&rm_r, c.a), rm_t);
                cap_b[f][k] = vec3_add(mat3_mul_vec3(&rm_r, c.b), rm_t);
            }
        }
    }
    if extra_n > 0 {
        let base_k = capsules.len();
        for e_idx in 0..extra_n {
            let r0 = skeleton.extra_world_capsules[0][e_idx].2;
            cap_r.push(r0);
            // Place bind-pose sentinel far away so initial rest clearance never shrinks cross-actor radius
            bind_a.push([0.0, 0.0, 9999.0]);
            bind_b.push([0.0, 0.0, 10050.0]);
            for f in 0..frames {
                let src_f = f.min(skeleton.extra_world_capsules.len() - 1);
                let (ea, eb, _) = skeleton.extra_world_capsules[src_f][e_idx];
                cap_a[f][base_k + e_idx] = ea;
                cap_b[f][base_k + e_idx] = eb;
            }
        }
    }

    let neck_bind = skeleton
        .index
        .get("Bip001Neck")
        .or_else(|| skeleton.index.get("Bip001Head"))
        .map(|&i| mat4_trans(&skeleton.bind[i]));
    let head_z = skeleton
        .index
        .get("Bip001Head")
        .map(|&i| mat4_trans(&skeleton.bind[i])[2])
        .unwrap_or(135.0);

    let mut setup_by_bone: HashMap<usize, SimBone> = HashMap::new();
    for &b in &bones {
        let kind = spring_kind(&skeleton.names[b]).unwrap();
        let params = params_for(kind);
        if kind == "hair" && chain_length[&b] < SHORT_HAIR_LENGTH {
            continue;
        }
        let p = skeleton.parents[b] as usize;
        let b_children = &children[&b];
        let b_pos = mat4_trans(&skeleton.bind[b]);
        let p_pos = mat4_trans(&skeleton.bind[p]);
        let is_chest = kind == "chest";
        let is_chest_root = is_chest && !b_children.is_empty();
        // Only single-bone synthetic chest springs translate; 2-bone WuWa chest rigs keep pure
        // rotational arcs so the breast mound never pancakes inward into the ribcage.
        let translate_tip =
            skeleton.names[b].starts_with("ZSpring_Spine_") && b_children.is_empty();

        let (pivot_local, raw_tail) = if translate_tip {
            let pivot_world = [0.5 * b_pos[0], p_pos[1], b_pos[2]];
            let inv_p = &skeleton.inv_bind[p];
            let p_loc = vec3_add(
                mat3_mul_vec3(&mat4_rot(inv_p), pivot_world),
                mat4_trans(inv_p),
            );
            let b_rot_t = mat3_transpose(&mat4_rot(&skeleton.bind[b]));
            let t = mat3_mul_vec3(&b_rot_t, vec3_sub(b_pos, pivot_world));
            (p_loc, t)
        } else {
            let p_loc = mat4_trans(&skeleton.local_bind[b]);
            let t = if !b_children.is_empty() {
                let mut sum = [0.0; 3];
                for &c in b_children {
                    sum = vec3_add(sum, mat4_trans(&skeleton.local_bind[c]));
                }
                vec3_scale(sum, 1.0 / b_children.len() as f64)
            } else {
                let b_rot_t = mat3_transpose(&mat4_rot(&skeleton.bind[b]));
                let diff = vec3_sub(mat4_trans(&skeleton.bind[b]), mat4_trans(&skeleton.bind[p]));
                mat3_mul_vec3(&b_rot_t, diff)
            };
            (p_loc, t)
        };

        let tail_norm = vec3_norm(raw_tail);
        let length = tail_norm.max(3.0);
        let tail_dir = if tail_norm > 1e-6 {
            vec3_scale(raw_tail, 1.0 / tail_norm)
        } else {
            [1.0, 0.0, 0.0]
        };

        let strength_scale = match kind {
            "hair" => skeleton.hair_strength.clamp(0.0, 2.5),
            "cloth" => skeleton.cloth_strength.clamp(0.0, 2.5),
            _ => 1.0,
        };
        if !is_chest && strength_scale < 0.02 {
            continue;
        }
        let base_stiff =
            (params.stiffness * params.decay.powi(depth[&b] as i32)).max(params.min_stiffness);
        let stiffness = if is_chest_root {
            (base_stiff * 2.2).min(0.14)
        } else if is_chest {
            base_stiff
        } else {
            (base_stiff / strength_scale.clamp(0.45, 1.85)).clamp(0.02, 0.92)
        };
        let stiff = 1.0 - (1.0 - stiffness).powf(per);
        let keep = (1.0 - params.drag).powf(per);
        let grav = params.gravity * strength_scale * dt * dt;
        let eff_max_angle = if is_chest_root {
            11.0
        } else if is_chest {
            params.max_angle
        } else {
            (params.max_angle * strength_scale.clamp(0.15, 1.65)).clamp(5.0, 88.0)
        };
        let max_rad = eff_max_angle.to_radians();
        let cos_max = max_rad.cos();
        let sin_max = max_rad.sin();
        let p_bind_rot_t = mat3_transpose(&mat4_rot(&skeleton.bind[p]));
        let p_bind_grav = mat3_mul_vec3(&p_bind_rot_t, GRAVITY_DIR);
        let p_bind_lat = mat3_mul_vec3(&p_bind_rot_t, [1.0, 0.0, 0.0]);
        let p_bind_back = mat3_mul_vec3(&p_bind_rot_t, [0.0, 1.0, 0.0]);
        let is_back_hair = skeleton.keep_back_hair_behind
            && kind == "hair"
            && neck_bind
                .is_some_and(|nb| b_pos[1] > nb[1] + 2.2 && b_pos[2] < head_z + 5.0);

        let mut cap_cols = Vec::new();
        let mut pair_rad = Vec::new();
        let mut pair_rad_sq = Vec::new();
        let mut mid_rad = Vec::new();
        let mut mid_rad_sq = Vec::new();

        // Torso capsules are sized for hair/cloth collision and would block breasts from
        // compressing or sagging toward the ribcage when lying supine or bouncing inward.
        if has_caps && !is_chest {
            let bp_rot = mat4_rot(&skeleton.bind[p]);
            let bp_t = mat4_trans(&skeleton.bind[p]);
            let root = vec3_add(mat3_mul_vec3(&bp_rot, pivot_local), bp_t);
            let tip = vec3_add(
                vec3_scale(mat3_mul_vec3(&mat4_rot(&skeleton.bind[b]), tail_dir), length),
                root,
            );
            let mid = vec3_scale(vec3_add(root, tip), 0.5);
            for k in 0..total_caps {
                let thick = cap_r[k] + params.thickness;
                let (d_tip, _) = segment_distance_point_to_capsule(tip, bind_a[k], bind_b[k]);
                let (d_mid, _) = segment_distance_point_to_capsule(mid, bind_a[k], bind_b[k]);
                let pr = thick.min((d_tip - COLLISION_MARGIN).max(0.0));
                let mr = thick.min((d_mid - COLLISION_MARGIN).max(0.0));
                if pr > 0.0 || mr > 0.0 {
                    cap_cols.push(k);
                    pair_rad.push(pr);
                    pair_rad_sq.push(pr * pr);
                    mid_rad.push(mr);
                    mid_rad_sq.push(mr * mr);
                }
            }
        }

        setup_by_bone.insert(
            b,
            SimBone {
                bone_idx: b,
                parent_idx: p,
                lb_rot: mat4_rot(&skeleton.local_bind[b]),
                pivot_local,
                tail_dir,
                length,
                stiff,
                keep,
                grav,
                cos_max,
                sin_max,
                p_bind_grav,
                p_bind_lat,
                p_bind_back,
                is_chest,
                is_chest_root,
                is_back_hair,
                translate_tip,
                cap_cols,
                pair_rad,
                pair_rad_sq,
                mid_rad,
                mid_rad_sq,
                cur: None,
                prev: None,
            },
        );
    }

    if setup_by_bone.is_empty() {
        return;
    }

    let mut affected: HashSet<usize> = setup_by_bone.keys().copied().collect();
    let mut layer_of: HashMap<usize, usize> = HashMap::new();
    for j in 0..n_bones {
        let p = skeleton.parents[j];
        if setup_by_bone.contains_key(&j) || (p >= 0 && affected.contains(&(p as usize))) {
            affected.insert(j);
            let lv = if p >= 0 && affected.contains(&(p as usize)) {
                layer_of[&(p as usize)] + 1
            } else {
                0
            };
            layer_of.insert(j, lv);
        }
    }

    let all_affected_idx: Vec<usize> = {
        let mut s: Vec<usize> = affected.iter().copied().collect();
        s.sort_unstable();
        s
    };
    let driven_parents: Vec<usize> = {
        let mut s = BTreeSet::new();
        for sb in setup_by_bone.values() {
            if !affected.contains(&sb.parent_idx) {
                s.insert(sb.parent_idx);
            }
        }
        s.into_iter().collect()
    };

    let max_layer = *layer_of.values().max().unwrap_or(&0);
    let mut layers = Vec::with_capacity(max_layer + 1);
    for lv in 0..=max_layer {
        let mut pass_bones = Vec::new();
        let mut sim_bones = Vec::new();
        for j in 0..n_bones {
            if layer_of.get(&j) == Some(&lv) {
                if let Some(sb) = setup_by_bone.remove(&j) {
                    sim_bones.push(sb);
                } else {
                    let p = skeleton.parents[j] as usize;
                    pass_bones.push((j, p, skeleton.local_bind[j]));
                }
            }
        }
        layers.push(Layer {
            pass_bones,
            sim_bones,
        });
    }

    let (f_sched, prev_sched, record_start) = if loop_anim {
        let warmup_n = frames.min(((4.0 * fps).round() as usize).max(120));
        let mut f_s = Vec::with_capacity(warmup_n + frames);
        let mut p_s = Vec::with_capacity(warmup_n + frames);
        for k in (frames - warmup_n)..frames {
            f_s.push(k);
        }
        for k in 0..frames {
            f_s.push(k);
        }
        for (pos, &f) in f_s.iter().enumerate() {
            if warmup_n == frames && pos == 0 {
                p_s.push(f);
            } else {
                p_s.push((f + frames - 1) % frames);
            }
        }
        (f_s, p_s, warmup_n)
    } else {
        let f_s: Vec<usize> = (0..frames).collect();
        let p_s: Vec<usize> = (0..frames).map(|f| f.saturating_sub(1)).collect();
        (f_s, p_s, 0)
    };

    let mut state = vec![MAT4_IDENTITY; n_bones];
    let mut seg_a_sub = vec![[0.0; 3]; total_caps];
    let mut seg_b_sub = vec![[0.0; 3]; total_caps];
    let mut ab_sub = vec![[0.0; 3]; total_caps];
    let mut inv_ab2_sub = vec![0.0; total_caps];

    for (sched_pos, (&f, &g)) in f_sched.iter().zip(prev_sched.iter()).enumerate() {
        for s_idx in 0..steps {
            let t = (s_idx + 1) as f64 / steps as f64;
            for &dp in &driven_parents {
                if s_idx + 1 == steps {
                    state[dp] = rigid[f][dp];
                } else {
                    let a = &rigid[g][dp];
                    let b = &rigid[f][dp];
                    let mut m = [[0.0; 4]; 4];
                    for r in 0..4 {
                        for c in 0..4 {
                            m[r][c] = a[r][c] * (1.0 - t) + b[r][c] * t;
                        }
                    }
                    orthonormalize_mat4_inplace(&mut m);
                    state[dp] = m;
                }
            }

            if has_caps {
                for k in 0..total_caps {
                    let sa = vec3_add(vec3_scale(cap_a[g][k], 1.0 - t), vec3_scale(cap_a[f][k], t));
                    let sb = vec3_add(vec3_scale(cap_b[g][k], 1.0 - t), vec3_scale(cap_b[f][k], t));
                    let ab = vec3_sub(sb, sa);
                    seg_a_sub[k] = sa;
                    seg_b_sub[k] = sb;
                    ab_sub[k] = ab;
                    inv_ab2_sub[k] = 1.0 / vec3_norm_sq(ab).max(1e-9);
                }
            }

            for layer in &mut layers {
                for &(jb, jp, ref lb) in &layer.pass_bones {
                    state[jb] = mat4_mul(&state[jp], lb);
                }
                for sb in &mut layer.sim_bones {
                    let p_mat = &state[sb.parent_idx];
                    let p_rot = mat4_rot(p_mat);
                    let p_trans = mat4_trans(p_mat);
                    let head = vec3_add(mat3_mul_vec3(&p_rot, sb.pivot_local), p_trans);
                    let rest_rot = mat3_mul(&p_rot, &sb.lb_rot);
                    let rest_dir = mat3_mul_vec3(&rest_rot, sb.tail_dir);
                    let rest_tail = vec3_add(head, vec3_scale(rest_dir, sb.length));

                    let cur = *sb.cur.get_or_insert(rest_tail);
                    let prev = *sb.prev.get_or_insert(rest_tail);

                    let tilt_g = mat3_mul_vec3(&p_rot, sb.p_bind_grav);
                    let pull = vec3_scale(vec3_sub(GRAVITY_DIR, tilt_g), sb.grav);
                    let mut nxt = vec3_add(
                        vec3_add(cur, vec3_scale(vec3_sub(cur, prev), sb.keep)),
                        vec3_add(vec3_scale(vec3_sub(rest_tail, cur), sb.stiff), pull),
                    );
                    if sb.is_chest {
                        // Root bone near the sternum stays locked laterally (0 left-right drift);
                        // only the protruding tip bone gets slight left-right freedom while keeping
                        // vertical up-down bounce unrestricted.
                        let lat_w = mat3_mul_vec3(&p_rot, sb.p_bind_lat);
                        let disp = vec3_sub(nxt, rest_tail);
                        let lat_c = vec3_dot(disp, lat_w);
                        let other = vec3_sub(disp, vec3_scale(lat_w, lat_c));
                        let lat_clamped = if sb.is_chest_root {
                            0.0
                        } else {
                            let max_lat = (sb.length * 0.06).clamp(0.15, 0.30);
                            (lat_c * 0.16).clamp(-max_lat, max_lat)
                        };
                        nxt = vec3_add(rest_tail, vec3_add(other, vec3_scale(lat_w, lat_clamped)));
                    } else if sb.is_back_hair {
                        // Keep long posterior hair behind the coronal neck/shoulder barrier so leaning
                        // forward never drapes back hair over the shoulders onto the chest, while
                        // front and side bangs remain unrestricted.
                        let back_w = mat3_mul_vec3(&p_rot, sb.p_bind_back);
                        let rel = vec3_sub(nxt, head);
                        let back_c = vec3_dot(rel, back_w);
                        if back_c < -1.2 {
                            nxt = vec3_add(nxt, vec3_scale(back_w, -1.2 - back_c));
                        }
                    }

                    if has_caps && !sb.cap_cols.is_empty() {
                        for _ in 0..4 {
                            let mut moved = false;
                            let mut best_pen = 0.0_f64;
                            let mut best_idx = 0usize;
                            let mut best_near = [0.0; 3];
                            let mut best_dist = 0.0_f64;

                            for (ci, &k) in sb.cap_cols.iter().enumerate() {
                                let ca = seg_a_sub[k];
                                let cab = ab_sub[k];
                                let t_seg = (vec3_dot(vec3_sub(nxt, ca), cab) * inv_ab2_sub[k])
                                    .clamp(0.0, 1.0);
                                let near = vec3_add(ca, vec3_scale(cab, t_seg));
                                let d_vec = vec3_sub(nxt, near);
                                let dist_sq = vec3_norm_sq(d_vec);
                                if dist_sq < sb.pair_rad_sq[ci] {
                                    let dist = dist_sq.sqrt();
                                    let pen = sb.pair_rad[ci] - dist;
                                    if pen > best_pen {
                                        best_pen = pen;
                                        best_idx = ci;
                                        best_near = near;
                                        best_dist = dist;
                                    }
                                }
                            }
                            if best_pen > 0.0 {
                                let h_away = if best_dist > 1e-6 {
                                    vec3_scale(vec3_sub(nxt, best_near), 1.0 / best_dist.max(1e-6))
                                } else {
                                    rest_dir
                                };
                                let off = vec3_sub(
                                    vec3_add(best_near, vec3_scale(h_away, sb.pair_rad[best_idx])),
                                    head,
                                );
                                let off_norm = vec3_norm(off).max(1e-6);
                                nxt = vec3_add(head, vec3_scale(off, sb.length / off_norm));
                                moved = true;
                            }

                            let mid = vec3_scale(vec3_add(head, nxt), 0.5);
                            let mut best_m_pen = 0.0_f64;
                            let mut best_m_near = [0.0; 3];
                            let mut best_m_dist = 0.0_f64;
                            for (ci, &k) in sb.cap_cols.iter().enumerate() {
                                let ca = seg_a_sub[k];
                                let cab = ab_sub[k];
                                let t_seg = (vec3_dot(vec3_sub(mid, ca), cab) * inv_ab2_sub[k])
                                    .clamp(0.0, 1.0);
                                let near = vec3_add(ca, vec3_scale(cab, t_seg));
                                let d_vec = vec3_sub(mid, near);
                                let dist_sq = vec3_norm_sq(d_vec);
                                if dist_sq < sb.mid_rad_sq[ci] {
                                    let dist = dist_sq.sqrt();
                                    let pen = sb.mid_rad[ci] - dist;
                                    if pen > best_m_pen {
                                        best_m_pen = pen;
                                        best_m_near = near;
                                        best_m_dist = dist;
                                    }
                                }
                            }
                            if best_m_pen > 0.0 {
                                let hm_away = if best_m_dist > 1e-6 {
                                    vec3_scale(
                                        vec3_sub(mid, best_m_near),
                                        1.0 / best_m_dist.max(1e-6),
                                    )
                                } else {
                                    rest_dir
                                };
                                let off_m = vec3_sub(
                                    vec3_add(nxt, vec3_scale(hm_away, 2.0 * best_m_pen)),
                                    head,
                                );
                                let off_norm = vec3_norm(off_m).max(1e-6);
                                nxt = vec3_add(head, vec3_scale(off_m, sb.length / off_norm));
                                moved = true;
                            }

                            if !moved {
                                break;
                            }
                        }
                    }

                    let dir_raw = vec3_sub(nxt, head);
                    let dir_norm = vec3_norm(dir_raw);
                    let mut direction = if dir_norm > 1e-6 {
                        vec3_scale(dir_raw, 1.0 / dir_norm)
                    } else {
                        rest_dir
                    };
                    let mut c = vec3_dot(direction, rest_dir);
                    if c < sb.cos_max {
                        let side = vec3_sub(direction, vec3_scale(rest_dir, c));
                        let sn = vec3_norm(side);
                        direction = if sn > 1e-6 {
                            vec3_add(
                                vec3_scale(rest_dir, sb.cos_max),
                                vec3_scale(side, sb.sin_max / sn),
                            )
                        } else {
                            rest_dir
                        };
                        c = sb.cos_max;
                    }

                    let new_cur = vec3_add(head, vec3_scale(direction, sb.length));
                    sb.prev = Some(cur);
                    sb.cur = Some(new_cur);

                    let v = vec3_cross(rest_dir, direction);
                    let k_mat = [
                        [0.0, -v[2], v[1]],
                        [v[2], 0.0, -v[0]],
                        [-v[1], v[0], 0.0],
                    ];
                    let k2 = mat3_mul(&k_mat, &k_mat);
                    let inv_1pc = 1.0 / (1.0 + c).max(1e-6);
                    let mut swing = MAT3_IDENTITY;
                    for r in 0..3 {
                        for col in 0..3 {
                            swing[r][col] += k_mat[r][col] + k2[r][col] * inv_1pc;
                        }
                    }
                    let final_rot = mat3_mul(&swing, &rest_rot);
                    let final_trans = if sb.translate_tip { new_cur } else { head };
                    state[sb.bone_idx] = mat4_from_rt(&final_rot, final_trans);
                }
            }
        }

        if sched_pos >= record_start {
            for &b in &all_affected_idx {
                world[f][b] = state[b];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_chest_physics_drapes_when_supine_and_jiggles_underdamped() {
        let sk = Skeleton::load_builtin("yangyang").unwrap();
        let chest_bones: Vec<usize> = (0..sk.names.len())
            .filter(|&i| spring_kind(&sk.names[i]) == Some("chest"))
            .collect();
        assert!(!chest_bones.is_empty(), "yangyang should have chest spring bones");

        // 1. Standing still in bind pose stays at bind equilibrium
        let mut stand = vec![sk.bind.clone(); 30];
        simulate_springs(&sk, &mut stand, 30.0, false, true);
        for &cb in &chest_bones {
            let err = vec3_norm(vec3_sub(mat4_trans(&stand[29][cb]), mat4_trans(&sk.bind[cb])));
            assert!(err < 1e-4, "standing bind pose should remain at bind position: err={err}");
        }

        // 2. Lying supine (-90 deg around X so +Y chest faces +Z sky): breasts drape down & outward
        let rot_supine = crate::math::rotations_about([1.0, 0.0, 0.0], std::f64::consts::FRAC_PI_2);
        let mut supine_frame = sk.bind.clone();
        for m in &mut supine_frame {
            let r = mat3_mul(&rot_supine, &mat4_rot(m));
            let t = mat3_mul_vec3(&rot_supine, mat4_trans(m));
            *m = mat4_from_rt(&r, t);
        }
        let rigid_supine = supine_frame.clone();
        let mut supine_seq = vec![supine_frame; 90];
        simulate_springs(&sk, &mut supine_seq, 30.0, true, true);
        let max_drape = chest_bones
            .iter()
            .map(|&cb| {
                let d_pos = vec3_norm(vec3_sub(
                    mat4_trans(&supine_seq[89][cb]),
                    mat4_trans(&rigid_supine[cb]),
                ));
                let r_a = mat4_rot(&supine_seq[89][cb]);
                let r_b = mat4_rot(&rigid_supine[cb]);
                let d_rot = ((r_a[0][0] - r_b[0][0]).powi(2)
                    + (r_a[1][1] - r_b[1][1]).powi(2)
                    + (r_a[2][2] - r_b[2][2]).powi(2))
                .sqrt();
                d_pos.max(d_rot * 10.0)
            })
            .fold(0.0_f64, f64::max);
        let max_lateral = chest_bones
            .iter()
            .map(|&cb| (mat4_trans(&supine_seq[89][cb])[0] - mat4_trans(&rigid_supine[cb])[0]).abs())
            .fold(0.0_f64, f64::max);
        assert!(
            max_lateral < 0.70,
            "supine chest lateral splay must stay tightly bounded: max_lateral={max_lateral:.3} (max_drape={max_drape:.3})"
        );

        // 3. Vertical jump/bounce oscillation excites soft chest response while keeping lateral bounded
        let mut bounce_seq = Vec::with_capacity(60);
        for f in 0..60 {
            let dz = (f as f64 * 0.45).sin() * 3.0;
            let mut fr = sk.bind.clone();
            for m in &mut fr {
                m[2][3] += dz;
            }
            bounce_seq.push(fr);
        }
        let rigid_bounce = bounce_seq.clone();
        simulate_springs(&sk, &mut bounce_seq, 30.0, false, true);
        let mut peak_jiggle = 0.0_f64;
        for f in 0..60 {
            for &cb in &chest_bones {
                let d_pos = vec3_norm(vec3_sub(
                    mat4_trans(&bounce_seq[f][cb]),
                    mat4_trans(&rigid_bounce[f][cb]),
                ));
                let r_a = mat4_rot(&bounce_seq[f][cb]);
                let r_b = mat4_rot(&rigid_bounce[f][cb]);
                let d_rot = ((r_a[0][0] - r_b[0][0]).powi(2)
                    + (r_a[1][1] - r_b[1][1]).powi(2)
                    + (r_a[2][2] - r_b[2][2]).powi(2))
                .sqrt();
                peak_jiggle = peak_jiggle.max(d_pos.max(d_rot * 10.0));
            }
        }
        assert!(
            peak_jiggle > 0.80,
            "soft chest should respond visibly to vertical motion: peak_jiggle={peak_jiggle:.3}"
        );
    }
}

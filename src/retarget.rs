use crate::math::{
    mat3_mul, mat3_mul_vec3, mat3_to_quat, mat3_transpose, mat4_inv_affine, mat4_mul, mat4_rot,
    mat4_trans, vec3_add, vec3_cross, vec3_dot, vec3_norm, vec3_normalize, vec3_scale, vec3_sub,
    Mat3, Mat4, Vec3, MAT3_IDENTITY,
};
use crate::skeleton::{Clip, Skeleton, Track, FORMAT_NAME};
use anyhow::{anyhow, Result};
use std::collections::{HashMap, HashSet};
use std::fmt;

#[derive(Debug, Clone)]
pub struct MotionSource {
    pub names: Vec<String>,
    pub parents: Vec<i32>,
    pub rest: Vec<Mat4>,
    pub frames: Vec<Vec<Mat4>>,
    pub fps: f64,
    pub morphs: HashMap<String, Vec<f32>>,
}

pub const REQUIRED: &[&str] = &[
    "Bip001Pelvis",
    "Bip001Head",
    "Bip001LUpperArm",
    "Bip001LForearm",
    "Bip001LHand",
    "Bip001LThigh",
    "Bip001LCalf",
    "Bip001LFoot",
    "Bip001RUpperArm",
    "Bip001RForearm",
    "Bip001RHand",
    "Bip001RThigh",
    "Bip001RCalf",
    "Bip001RFoot",
];

pub const SEGMENT_CHILD: &[(&str, &str)] = &[
    ("Bip001LClavicle", "Bip001LUpperArm"),
    ("Bip001LUpperArm", "Bip001LForearm"),
    ("Bip001LForearm", "Bip001LHand"),
    ("Bip001LHand", "Bip001LFinger2"),
    ("Bip001LThigh", "Bip001LCalf"),
    ("Bip001LCalf", "Bip001LFoot"),
    ("Bip001LFoot", "Bip001LToe0"),
    ("Bip001RClavicle", "Bip001RUpperArm"),
    ("Bip001RUpperArm", "Bip001RForearm"),
    ("Bip001RForearm", "Bip001RHand"),
    ("Bip001RHand", "Bip001RFinger2"),
    ("Bip001RThigh", "Bip001RCalf"),
    ("Bip001RCalf", "Bip001RFoot"),
    ("Bip001RFoot", "Bip001RToe0"),
];

pub fn target_label(name: &str) -> String {
    match name {
        "Bip001Pelvis" => "骨盆".into(),
        "Bip001Spine" => "腰".into(),
        "Bip001Spine1" => "胸".into(),
        "Bip001Spine2" => "上胸".into(),
        "Bip001Neck" => "脖子".into(),
        "Bip001Head" => "頭".into(),
        _ => {
            for (s, side) in [("L", "左"), ("R", "右")] {
                let prefix = format!("Bip001{s}");
                if let Some(rest) = name.strip_prefix(&prefix) {
                    let lbl = match rest {
                        "Clavicle" => "鎖骨",
                        "UpperArm" => "上臂",
                        "Forearm" => "前臂",
                        "Hand" => "手",
                        "Thigh" => "大腿",
                        "Calf" => "小腿",
                        "Foot" => "腳",
                        "Toe0" => "腳尖",
                        _ => return name.to_string(),
                    };
                    return format!("{side}{lbl}");
                }
            }
            name.to_string()
        }
    }
}

pub fn normalize_name(name: &str) -> String {
    let tail = name.rsplit(':').next().unwrap_or(name);
    let lowered = tail.to_lowercase().replace("mixamorig", "");
    lowered.chars().filter(|ch| ch.is_alphanumeric()).collect()
}

pub fn alias_table() -> Vec<(String, Vec<String>)> {
    let mut table: Vec<(String, Vec<String>)> = vec![
        (
            "Bip001Pelvis".into(),
            vec!["Hips".into(), "Pelvis".into(), "Bip001 Pelvis".into()],
        ),
        (
            "Bip001Spine".into(),
            vec!["Spine".into(), "spine_01".into(), "Bip001 Spine".into()],
        ),
        (
            "Bip001Spine1".into(),
            vec![
                "Spine1".into(),
                "spine_02".into(),
                "Chest".into(),
                "Bip001 Spine1".into(),
            ],
        ),
        (
            "Bip001Spine2".into(),
            vec![
                "Spine2".into(),
                "spine_03".into(),
                "UpperChest".into(),
                "Bip001 Spine2".into(),
            ],
        ),
        (
            "Bip001Neck".into(),
            vec!["Neck".into(), "neck_01".into(), "Bip001 Neck".into()],
        ),
        (
            "Bip001Head".into(),
            vec!["Head".into(), "Bip001 Head".into()],
        ),
    ];

    let limbs = [
        ("Clavicle", ["{long}Shoulder", "Shoulder.{s}", "clavicle_{l}"]),
        ("UpperArm", ["{long}Arm", "UpperArm.{s}", "upperarm_{l}"]),
        ("Forearm", ["{long}ForeArm", "LowerArm.{s}", "lowerarm_{l}"]),
        ("Hand", ["{long}Hand", "Hand.{s}", "hand_{l}"]),
        ("Thigh", ["{long}UpLeg", "UpperLeg.{s}", "thigh_{l}"]),
        ("Calf", ["{long}Leg", "LowerLeg.{s}", "calf_{l}"]),
        ("Foot", ["{long}Foot", "Foot.{s}", "foot_{l}"]),
        ("Toe0", ["{long}ToeBase", "Toe.{s}", "ball_{l}"]),
    ];
    let fingers = [
        ("Thumb", "thumb"),
        ("Index", "index"),
        ("Middle", "middle"),
        ("Ring", "ring"),
        ("Pinky", "pinky"),
    ];

    for (s, long) in [("L", "Left"), ("R", "Right")] {
        let l = s.to_lowercase();
        for (target, choices) in &limbs {
            let mut list: Vec<String> = choices
                .iter()
                .map(|c| {
                    c.replace("{long}", long)
                        .replace("{s}", s)
                        .replace("{l}", &l)
                })
                .collect();
            if *target == "Toe0" {
                list.insert(2, format!("Toes.{s}"));
            }
            list.push(format!("Bip001 {s} {target}"));
            table.push((format!("Bip001{s}{target}"), list));
        }
        for (digit, (mixamo, ue)) in fingers.iter().enumerate() {
            for joint in 0..3 {
                let suffix = if joint == 0 {
                    String::new()
                } else {
                    joint.to_string()
                };
                let target = format!("Bip001{s}Finger{digit}{suffix}");
                let vrm_prefix = if *mixamo == "Pinky" { "Little" } else { mixamo };
                let vrm_seg = ["Proximal", "Intermediate", "Distal"][joint];
                let vrm = format!("{vrm_prefix}{vrm_seg}.{s}");
                let list = vec![
                    format!("{long}Hand{mixamo}{}", joint + 1),
                    vrm,
                    format!("{ue}_0{}_{l}", joint + 1),
                    format!("Bip001 {s} Finger{digit}{suffix}"),
                ];
                table.push((target, list));
            }
        }
    }

    let mut by_key: HashMap<String, usize> = table
        .iter()
        .enumerate()
        .map(|(idx, (k, _))| (k.clone(), idx))
        .collect();

    let mmd_torso = [
        ("Bip001Pelvis", "下半身"),
        ("Bip001Spine", "上半身"),
        ("Bip001Spine1", "上半身2"),
        ("Bip001Spine2", "上半身3"),
        ("Bip001Neck", "首"),
        ("Bip001Head", "頭"),
    ];
    for (target, jp) in mmd_torso {
        if let Some(&idx) = by_key.get(target) {
            table[idx].1.push(jp.to_string());
        }
    }

    let mmd_limbs = [
        ("Clavicle", "肩"),
        ("UpperArm", "腕"),
        ("Forearm", "ひじ"),
        ("Hand", "手首"),
        ("Thigh", "足"),
        ("Calf", "ひざ"),
        ("Foot", "足首"),
        ("Toe0", "つま先"),
    ];
    let mmd_fingers = [
        ("親指", ['０', '１', '２']),
        ("人指", ['１', '２', '３']),
        ("中指", ['１', '２', '３']),
        ("薬指", ['１', '２', '３']),
        ("小指", ['１', '２', '３']),
    ];
    for (s, side) in [("L", "左"), ("R", "右")] {
        for (target, jp) in mmd_limbs {
            let key = format!("Bip001{s}{target}");
            if let Some(&idx) = by_key.get(&key) {
                table[idx].1.push(format!("{side}{jp}"));
            }
        }
        for (digit, (jp, digits)) in mmd_fingers.iter().enumerate() {
            for joint in 0..3 {
                let suffix = if joint == 0 {
                    String::new()
                } else {
                    joint.to_string()
                };
                let key = format!("Bip001{s}Finger{digit}{suffix}");
                if let Some(&idx) = by_key.get(&key) {
                    table[idx].1.push(format!("{side}{jp}{}", digits[joint]));
                }
            }
        }
    }
    let _ = &mut by_key;
    table
}

#[derive(Debug, Clone)]
pub struct DiagnoseReport {
    pub mapping: HashMap<String, usize>,
    pub mapped: HashMap<String, String>,
    pub missing: Vec<String>,
    pub unused: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BoneMappingError {
    pub report: DiagnoseReport,
    pub message: String,
}

impl fmt::Display for BoneMappingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BoneMappingError {}

pub fn diagnose(
    source_names: &[String],
    skeleton: &Skeleton,
    overrides: Option<&HashMap<String, String>>,
) -> DiagnoseReport {
    let mut normalized: HashMap<String, usize> = HashMap::new();
    for (i, name) in source_names.iter().enumerate() {
        normalized.entry(normalize_name(name)).or_insert(i);
    }

    let mut mapping: HashMap<String, usize> = HashMap::new();
    for (target, choices) in alias_table() {
        if !skeleton.index.contains_key(&target) {
            continue;
        }
        for choice in choices {
            if let Some(&idx) = normalized.get(&normalize_name(&choice)) {
                mapping.insert(target, idx);
                break;
            }
        }
    }

    if let Some(ov) = overrides {
        for (target, source_name) in ov {
            if skeleton.index.contains_key(target) {
                if let Some(idx) = source_names.iter().position(|n| n == source_name) {
                    mapping.insert(target.clone(), idx);
                }
            }
        }
    }

    let used: HashSet<usize> = mapping.values().copied().collect();
    let mapped: HashMap<String, String> = mapping
        .iter()
        .map(|(t, &i)| (t.clone(), source_names[i].clone()))
        .collect();
    let missing: Vec<String> = REQUIRED
        .iter()
        .filter(|&&n| !mapping.contains_key(n))
        .map(|&n| n.to_string())
        .collect();
    let unused: Vec<String> = source_names
        .iter()
        .enumerate()
        .filter(|(i, _)| !used.contains(i))
        .map(|(_, n)| n.clone())
        .collect();

    DiagnoseReport {
        mapping,
        mapped,
        missing,
        unused,
    }
}

pub fn map_bones(
    source_names: &[String],
    skeleton: &Skeleton,
    overrides: Option<&HashMap<String, String>>,
) -> std::result::Result<HashMap<String, usize>, BoneMappingError> {
    let report = diagnose(source_names, skeleton, overrides);
    if !report.missing.is_empty() {
        let labels: Vec<String> = report.missing.iter().map(|n| target_label(n)).collect();
        let message = format!(
            "來源骨架對不上這些必要的骨頭：{}。請手動指定對應的來源骨頭。",
            labels.join("、")
        );
        return Err(BoneMappingError { report, message });
    }
    Ok(report.mapping)
}

#[inline]
pub fn rotation_of(m: &Mat4) -> Mat3 {
    let mut out = [[0.0; 3]; 3];
    for c in 0..3 {
        let col = [m[0][c], m[1][c], m[2][c]];
        let n = vec3_norm(col);
        if n > 0.0 {
            out[0][c] = col[0] / n;
            out[1][c] = col[1] / n;
            out[2][c] = col[2] / n;
        }
    }
    out
}

#[inline]
fn mat3_det(m: &Mat3) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

#[inline]
fn mat3_from_cols(c0: Vec3, c1: Vec3, c2: Vec3) -> Mat3 {
    [
        [c0[0], c1[0], c2[0]],
        [c0[1], c1[1], c2[1]],
        [c0[2], c1[2], c2[2]],
    ]
}

#[inline]
pub fn mat3_col(m: &Mat3, c: usize) -> Vec3 {
    [m[0][c], m[1][c], m[2][c]]
}

pub fn body_basis(pos: &HashMap<String, Vec3>) -> Mat3 {
    let right_raw = vec3_sub(pos["Bip001RThigh"], pos["Bip001LThigh"]);
    let up = vec3_normalize(vec3_sub(pos["Bip001Head"], pos["Bip001Pelvis"]));
    let right = vec3_normalize(vec3_sub(right_raw, vec3_scale(up, vec3_dot(right_raw, up))));
    let mut forward = vec3_cross(right, up);
    if let (Some(&toe), Some(&foot)) = (pos.get("Bip001LToe0"), pos.get("Bip001LFoot")) {
        let h_raw = vec3_sub(toe, foot);
        let hint = vec3_sub(h_raw, vec3_scale(up, vec3_dot(h_raw, up)));
        if vec3_norm(hint) > 1e-6 && vec3_dot(hint, forward) < 0.0 {
            forward = vec3_scale(forward, -1.0);
        }
    }
    mat3_from_cols(right, up, forward)
}

pub fn shortest_arc_one(a: Vec3, b: Vec3) -> Mat3 {
    let v = vec3_cross(a, b);
    let c = vec3_dot(a, b);
    if c < -0.9999 {
        let mut axis = vec3_cross(a, [1.0, 0.0, 0.0]);
        if vec3_norm(axis) < 1e-6 {
            axis = vec3_cross(a, [0.0, 1.0, 0.0]);
        }
        axis = vec3_normalize(axis);
        return [
            [
                2.0 * axis[0] * axis[0] - 1.0,
                2.0 * axis[0] * axis[1],
                2.0 * axis[0] * axis[2],
            ],
            [
                2.0 * axis[1] * axis[0],
                2.0 * axis[1] * axis[1] - 1.0,
                2.0 * axis[1] * axis[2],
            ],
            [
                2.0 * axis[2] * axis[0],
                2.0 * axis[2] * axis[1],
                2.0 * axis[2] * axis[2] - 1.0,
            ],
        ];
    }
    let k = [
        [0.0, -v[2], v[1]],
        [v[2], 0.0, -v[0]],
        [-v[1], v[0], 0.0],
    ];
    let k2 = mat3_mul(&k, &k);
    let scale = 1.0 / (1.0 + c).max(1e-6);
    let mut r = MAT3_IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] += k[i][j] + k2[i][j] * scale;
        }
    }
    r
}

pub fn canonical_world_basis(basis: &Mat3) -> Mat3 {
    let snap = |v: Vec3| -> Vec3 {
        let mut out = [0.0, 0.0, 0.0];
        let mut best = 0;
        if v[1].abs() > v[best].abs() {
            best = 1;
        }
        if v[2].abs() > v[best].abs() {
            best = 2;
        }
        out[best] = if v[best] >= 0.0 { 1.0 } else { -1.0 };
        out
    };
    let c0 = mat3_col(basis, 0);
    let c1 = mat3_col(basis, 1);
    let c2 = mat3_col(basis, 2);
    let c_up = snap(c1);
    let r_proj = vec3_sub(c0, vec3_scale(c_up, vec3_dot(c0, c_up)));
    let c_right = snap(r_proj);
    let mut c_fwd = vec3_cross(c_right, c_up);
    if vec3_dot(c_fwd, c2) < 0.0 {
        c_fwd = vec3_scale(c_fwd, -1.0);
    }
    mat3_from_cols(c_right, c_up, c_fwd)
}

pub fn leg_height_scale(
    source: &MotionSource,
    skeleton: &Skeleton,
    overrides: Option<&HashMap<String, String>>,
) -> Result<f64> {
    let mapping = map_bones(&source.names, skeleton, overrides).map_err(|e| anyhow!(e.message))?;
    let s_pos: HashMap<String, Vec3> = mapping
        .iter()
        .map(|(t, &s)| (t.clone(), mat4_trans(&source.rest[s])))
        .collect();
    let t_pos: HashMap<String, Vec3> = mapping
        .keys()
        .map(|t| (t.clone(), mat4_trans(&skeleton.bind[skeleton.index[t]])))
        .collect();
    let source_basis = body_basis(&s_pos);
    let target_basis = body_basis(&t_pos);
    let sp = mapping["Bip001Pelvis"];
    let sl = mapping["Bip001LFoot"];
    let sr = mapping["Bip001RFoot"];
    let s_up = mat3_col(&source_basis, 1);
    let t_up = mat3_col(&target_basis, 1);
    let s_mid = vec3_scale(vec3_add(mat4_trans(&source.rest[sl]), mat4_trans(&source.rest[sr])), 0.5);
    let source_leg = vec3_dot(vec3_sub(mat4_trans(&source.rest[sp]), s_mid), s_up);
    let t_mid = vec3_scale(
        vec3_add(
            mat4_trans(&skeleton.bind[skeleton.index["Bip001LFoot"]]),
            mat4_trans(&skeleton.bind[skeleton.index["Bip001RFoot"]]),
        ),
        0.5,
    );
    let target_leg = vec3_dot(
        vec3_sub(mat4_trans(&skeleton.bind[skeleton.index["Bip001Pelvis"]]), t_mid),
        t_up,
    );
    Ok(target_leg / source_leg)
}

#[allow(clippy::too_many_arguments)]
fn solve_foot_locking_ik(
    skeleton: &Skeleton,
    world: &mut [Vec<Mat4>],
    local: &mut [Vec<Mat4>],
    frames: &[Vec<Mat4>],
    rest: &[Mat4],
    mapping: &HashMap<String, usize>,
    s_up: Vec3,
    target_basis: &Mat3,
    leg_ratio: f64,
    height_scale: f64,
    in_place: bool,
) {
    let tidx = &skeleton.index;
    let c_basis = canonical_world_basis(target_basis);
    let c_up = mat3_col(&c_basis, 1);
    let t_fwd = mat3_col(target_basis, 2);
    let f_cnt = world.len();
    let pelvis_index = tidx["Bip001Pelvis"];

    struct LegGoal {
        th_i: usize,
        ca_i: usize,
        fo_i: usize,
        goals: Vec<Vec3>,
        stance_weights: Vec<f64>,
    }
    let mut legs: Vec<LegGoal> = Vec::new();

    for side in ["L", "R"] {
        let th_n = format!("Bip001{side}Thigh");
        let ca_n = format!("Bip001{side}Calf");
        let fo_n = format!("Bip001{side}Foot");
        let (Some(&th_i), Some(&ca_i), Some(&fo_i), Some(&s_fo)) = (
            tidx.get(&th_n),
            tidx.get(&ca_n),
            tidx.get(&fo_n),
            mapping.get(&fo_n),
        ) else {
            continue;
        };
        if skeleton.parents[ca_i] != th_i as i32 || skeleton.parents[fo_i] != ca_i as i32 {
            continue;
        }
        let rest_fo = mat4_trans(&rest[s_fo]);
        let mut s_h = Vec::with_capacity(f_cnt);
        for f in 0..f_cnt {
            let s_pos = mat4_trans(&frames[f][s_fo]);
            s_h.push(vec3_dot(vec3_sub(s_pos, rest_fo), s_up) * leg_ratio);
        }
        let mut s_vel = vec![0.0_f64; f_cnt];
        if f_cnt > 1 {
            for f in 1..f_cnt {
                let p0 = mat4_trans(&frames[f - 1][s_fo]);
                let p1 = mat4_trans(&frames[f][s_fo]);
                s_vel[f] = vec3_norm(vec3_sub(p1, p0)) * height_scale.abs();
            }
            s_vel[0] = s_vel[1];
        }

        let t_floor = vec3_dot(mat4_trans(&skeleton.bind[fo_i]), c_up);
        let mut horiz: Vec<Vec3> = Vec::with_capacity(f_cnt);
        let mut want_h = Vec::with_capacity(f_cnt);
        let mut w_stance = Vec::with_capacity(f_cnt);

        for f in 0..f_cnt {
            let cur_a = mat4_trans(&world[f][fo_i]);
            let cur_up = vec3_dot(cur_a, c_up);
            let t_h = cur_up - t_floor;
            let ws = ((3.5 - s_h[f].abs()) / 2.5).clamp(0.0, 1.0);
            let mut wh = (1.0 - ws) * t_h + ws * s_h[f].max(0.0);
            if s_h[f] >= -0.8 {
                wh = wh.max(s_h[f].min(0.0));
            }
            horiz.push(vec3_sub(cur_a, vec3_scale(c_up, cur_up)));
            want_h.push(wh);
            w_stance.push(ws);
        }

        if !in_place && f_cnt >= 4 {
            let planted: Vec<bool> = (0..f_cnt)
                .map(|f| s_h[f].abs() < 2.5 && s_vel[f] < 0.45)
                .collect();
            let mut cursor = 0;
            while cursor < f_cnt {
                if !planted[cursor] {
                    cursor += 1;
                    continue;
                }
                let mut end_c = cursor;
                while end_c + 1 < f_cnt && planted[end_c + 1] {
                    end_c += 1;
                }
                let span_len = end_c - cursor + 1;
                if span_len >= 3 {
                    let mut sum = [0.0; 3];
                    for pos in &horiz[cursor..=end_c] {
                        sum = vec3_add(sum, *pos);
                    }
                    let anchor_xy = vec3_scale(sum, 1.0 / span_len as f64);
                    let mut ew = vec![1.0_f64; span_len];
                    if cursor > 0 {
                        ew[0] = 0.45;
                        if span_len > 3 {
                            ew[1] = 0.80;
                        }
                    }
                    if end_c < f_cnt - 1 {
                        ew[span_len - 1] = ew[span_len - 1].min(0.45);
                        if span_len > 3 {
                            ew[span_len - 2] = ew[span_len - 2].min(0.80);
                        }
                    }
                    for (k, f_idx) in (cursor..=end_c).enumerate() {
                        let w = ew[k];
                        horiz[f_idx] = vec3_add(
                            vec3_scale(horiz[f_idx], 1.0 - w),
                            vec3_scale(anchor_xy, w),
                        );
                    }
                }
                cursor = end_c + 1;
            }
        }

        let goals: Vec<Vec3> = (0..f_cnt)
            .map(|f| vec3_add(horiz[f], vec3_scale(c_up, t_floor + want_h[f])))
            .collect();
        legs.push(LegGoal {
            th_i,
            ca_i,
            fo_i,
            goals,
            stance_weights: w_stance,
        });
    }

    if legs.is_empty() {
        return;
    }

    let mut pelvis_drop = vec![0.0_f64; f_cnt];
    for leg in &legs {
        let l1 = vec3_norm(vec3_sub(
            mat4_trans(&skeleton.bind[leg.ca_i]),
            mat4_trans(&skeleton.bind[leg.th_i]),
        ));
        let l2 = vec3_norm(vec3_sub(
            mat4_trans(&skeleton.bind[leg.fo_i]),
            mat4_trans(&skeleton.bind[leg.ca_i]),
        ));
        let max_reach = (l1 + l2 - 0.35).max(1.0);
        for f in 0..f_cnt {
            let hip_to_goal = vec3_sub(mat4_trans(&world[f][leg.th_i]), leg.goals[f]);
            let cur_vert = vec3_dot(hip_to_goal, c_up);
            let horiz_vec = vec3_sub(hip_to_goal, vec3_scale(c_up, cur_vert));
            let horiz_sq = vec3_dot(horiz_vec, horiz_vec);
            let avail_vert = (max_reach * max_reach - horiz_sq).max(1.0).sqrt();
            let excess = (cur_vert - avail_vert).max(0.0) * leg.stance_weights[f];
            if excess > pelvis_drop[f] {
                pelvis_drop[f] = excess;
            }
        }
    }

    if pelvis_drop.iter().copied().fold(0.0_f64, f64::max) > 1e-3 {
        if f_cnt >= 3 {
            let orig = pelvis_drop.clone();
            for f in 0..f_cnt {
                let prev = orig[if f == 0 { 0 } else { f - 1 }];
                let curr = orig[f];
                let next = orig[(f + 1).min(f_cnt - 1)];
                pelvis_drop[f] = 0.25 * prev + 0.50 * curr + 0.25 * next;
            }
        }
        let p_pel = skeleton.parents[pelvis_index];
        let n_bones = skeleton.names.len();
        for f in 0..f_cnt {
            world[f][pelvis_index][0][3] -= pelvis_drop[f] * c_up[0];
            world[f][pelvis_index][1][3] -= pelvis_drop[f] * c_up[1];
            world[f][pelvis_index][2][3] -= pelvis_drop[f] * c_up[2];
            local[f][pelvis_index] = if p_pel >= 0 {
                mat4_mul(&mat4_inv_affine(&world[f][p_pel as usize]), &world[f][pelvis_index])
            } else {
                world[f][pelvis_index]
            };
            for i in (pelvis_index + 1)..n_bones {
                let p = skeleton.parents[i];
                world[f][i] = if p < 0 {
                    local[f][i]
                } else {
                    mat4_mul(&world[f][p as usize], &local[f][i])
                };
            }
        }
    }

    for leg in &legs {
        let th_i = leg.th_i;
        let ca_i = leg.ca_i;
        let fo_i = leg.fo_i;

        let mut max_err = 0.0_f64;
        let mut l1_sum = 0.0_f64;
        let mut l2_sum = 0.0_f64;
        for f in 0..f_cnt {
            let h = mat4_trans(&world[f][th_i]);
            let k0 = mat4_trans(&world[f][ca_i]);
            let a0 = mat4_trans(&world[f][fo_i]);
            let err = vec3_norm(vec3_sub(leg.goals[f], a0));
            if err > max_err {
                max_err = err;
            }
            l1_sum += vec3_norm(vec3_sub(k0, h));
            l2_sum += vec3_norm(vec3_sub(a0, k0));
        }
        if max_err <= 1e-3 {
            continue;
        }
        let l1 = l1_sum / f_cnt as f64;
        let l2 = l2_sum / f_cnt as f64;
        let min_d = (l1 - l2).abs() + 0.4;
        let max_d = (min_d + 0.4).max(l1 + l2 - 0.25);
        let p_th = skeleton.parents[th_i];

        for f in 0..f_cnt {
            let goal = leg.goals[f];
            let r_foot_orig = mat4_rot(&world[f][fo_i]);
            let h = mat4_trans(&world[f][th_i]);
            let k0 = mat4_trans(&world[f][ca_i]);
            let a0 = mat4_trans(&world[f][fo_i]);

            let v1_0 = vec3_sub(k0, h);
            let diff = vec3_sub(goal, h);
            let d_raw = vec3_norm(diff);
            let d = d_raw.clamp(min_d, max_d);
            let dir_ha = vec3_scale(diff, 1.0 / d_raw.max(1e-6));
            let a_tgt = vec3_add(h, vec3_scale(dir_ha, d));

            let cos_alpha = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d).max(1e-6)).clamp(-1.0, 1.0);
            let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();

            let d0_raw = vec3_sub(a0, h);
            let dir_0 = vec3_scale(d0_raw, 1.0 / vec3_norm(d0_raw).max(1e-6));
            let fk_pole = vec3_sub(v1_0, vec3_scale(dir_0, vec3_dot(v1_0, dir_0)));
            let pole_hint = vec3_add(fk_pole, vec3_scale(t_fwd, 0.08 * l1));
            let mut pole_perp = vec3_sub(pole_hint, vec3_scale(dir_ha, vec3_dot(pole_hint, dir_ha)));
            if vec3_norm(pole_perp) < 1e-4 {
                pole_perp = vec3_sub(t_fwd, vec3_scale(dir_ha, vec3_dot(t_fwd, dir_ha)));
            }
            let pn = vec3_norm(pole_perp).max(1e-8);
            pole_perp = vec3_scale(pole_perp, 1.0 / pn);

            let k_tgt = vec3_add(
                vec3_add(h, vec3_scale(dir_ha, l1 * cos_alpha)),
                vec3_scale(pole_perp, l1 * sin_alpha),
            );

            let u_v1 = vec3_scale(v1_0, 1.0 / vec3_norm(v1_0).max(1e-8));
            let kt_vec = vec3_sub(k_tgt, h);
            let u_kt = vec3_scale(kt_vec, 1.0 / vec3_norm(kt_vec).max(1e-8));
            let r_d1 = shortest_arc_one(u_v1, u_kt);

            let mut w_th = world[f][th_i];
            let r_th = mat3_mul(&r_d1, &mat4_rot(&world[f][th_i]));
            for r in 0..3 {
                for c in 0..3 {
                    w_th[r][c] = r_th[r][c];
                }
            }
            world[f][th_i] = w_th;
            local[f][th_i] = if p_th >= 0 {
                mat4_mul(&mat4_inv_affine(&world[f][p_th as usize]), &w_th)
            } else {
                w_th
            };

            let w_ca_pre = mat4_mul(&w_th, &local[f][ca_i]);
            let w_fo_pre = mat4_mul(&w_ca_pre, &local[f][fo_i]);
            let ca_pos = mat4_trans(&w_ca_pre);
            let v2_pre = vec3_sub(mat4_trans(&w_fo_pre), ca_pos);
            let u_v2 = vec3_scale(v2_pre, 1.0 / vec3_norm(v2_pre).max(1e-8));
            let at_vec = vec3_sub(a_tgt, ca_pos);
            let u_at = vec3_scale(at_vec, 1.0 / vec3_norm(at_vec).max(1e-8));
            let r_d2 = shortest_arc_one(u_v2, u_at);

            let mut w_ca = w_ca_pre;
            let r_ca = mat3_mul(&r_d2, &mat4_rot(&w_ca_pre));
            for r in 0..3 {
                for c in 0..3 {
                    w_ca[r][c] = r_ca[r][c];
                }
            }
            world[f][ca_i] = w_ca;
            local[f][ca_i] = mat4_mul(&mat4_inv_affine(&w_th), &w_ca);

            let mut w_fo = mat4_mul(&w_ca, &local[f][fo_i]);
            for r in 0..3 {
                for c in 0..3 {
                    w_fo[r][c] = r_foot_orig[r][c];
                }
            }
            world[f][fo_i] = w_fo;
            local[f][fo_i] = mat4_mul(&mat4_inv_affine(&w_ca), &w_fo);
        }
    }
}

#[derive(Debug, Clone)]
pub struct RetargetOptions<'a> {
    pub name: &'a str,
    pub loop_anim: bool,
    pub in_place: bool,
    pub align_directions: bool,
    pub overrides: Option<&'a HashMap<String, String>>,
    pub fixed_scale: Option<f64>,
    pub preserve_origin: bool,
    pub foot_ik: bool,
    pub preserve_toe_bind: bool,
}

impl<'a> Default for RetargetOptions<'a> {
    fn default() -> Self {
        Self {
            name: "clip",
            loop_anim: true,
            in_place: false,
            align_directions: true,
            overrides: None,
            fixed_scale: None,
            preserve_origin: false,
            foot_ik: false,
            preserve_toe_bind: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RetargetInfo {
    pub mapped: HashMap<String, String>,
    pub height_scale: f64,
    pub conversion_det: f64,
    pub unmapped_source: Vec<String>,
}

#[inline]
fn round_n(v: f64, scale: f64) -> f64 {
    (v * scale).round() / scale
}

/// Whether the foot points forward (flat or raised on a heel) rather than straight down.
fn rests_standing(foot: Vec3, toe: Vec3, basis: &Mat3) -> bool {
    let d = vec3_sub(toe, foot);
    let n = vec3_norm(d);
    n > 1e-6
        && (vec3_dot(d, mat3_col(basis, 1)) / n).abs() < 0.9
        && vec3_dot(d, mat3_col(basis, 2)) / n > 0.3
}

pub fn retarget(
    source: &MotionSource,
    skeleton: &Skeleton,
    opts: &RetargetOptions<'_>,
) -> std::result::Result<(Clip, RetargetInfo), BoneMappingError> {
    let mapping = map_bones(&source.names, skeleton, opts.overrides)?;
    let f_cnt = source.frames.len();
    let tidx = &skeleton.index;
    let tbind_rot: Vec<Mat3> = skeleton.bind.iter().map(rotation_of).collect();
    let tbind_pos: Vec<Vec3> = skeleton.bind.iter().map(mat4_trans).collect();

    let s_pos: HashMap<String, Vec3> = mapping
        .iter()
        .map(|(t, &s)| (t.clone(), mat4_trans(&source.rest[s])))
        .collect();
    let t_pos: HashMap<String, Vec3> = mapping
        .keys()
        .map(|t| (t.clone(), tbind_pos[tidx[t]]))
        .collect();
    let source_basis = body_basis(&s_pos);
    let target_basis = body_basis(&t_pos);
    let source_basis_t = mat3_transpose(&source_basis);
    let conversion = mat3_mul(&target_basis, &source_basis_t);
    let conversion_t = mat3_transpose(&conversion);

    // 3. Rotation delta
    let mut world_rot: HashMap<usize, Vec<Mat3>> = HashMap::new();
    for (target, &s) in &mapping {
        if opts.preserve_toe_bind && (target == "Bip001LToe0" || target == "Bip001RToe0") {
            continue;
        }
        let ti = tidx[target];
        let s_rest_r_t = mat3_transpose(&rotation_of(&source.rest[s]));
        let tb_r = &tbind_rot[ti];
        let mut rots = Vec::with_capacity(f_cnt);
        for f in 0..f_cnt {
            let delta = mat3_mul(&rotation_of(&source.frames[f][s]), &s_rest_r_t);
            let mapped_delta = mat3_mul(&conversion, &mat3_mul(&delta, &conversion_t));
            rots.push(mat3_mul(&mapped_delta, tb_r));
        }
        world_rot.insert(ti, rots);
    }

    // 4. Segment direction alignment
    if opts.align_directions {
        for &(target, child) in SEGMENT_CHILD {
            if opts.preserve_toe_bind && (child == "Bip001LToe0" || child == "Bip001RToe0") {
                continue;
            }
            let (Some(&s_t), Some(&s_c)) = (mapping.get(target), mapping.get(child)) else {
                continue;
            };
            // Copying the source's foot direction would press a high-heeled foot flat and
            // bend the ankle. The rotation relative to the rest pose is already right when
            // the source rests in a normal stand, so only align feet when it does not.
            if child.ends_with("Toe0")
                && rests_standing(mat4_trans(&source.rest[s_t]), mat4_trans(&source.rest[s_c]), &source_basis)
            {
                continue;
            }
            let (i, c) = (tidx[target], tidx[child]);
            let bind_dir = vec3_sub(tbind_pos[c], tbind_pos[i]);
            if vec3_norm(bind_dir) < 1e-6 {
                continue;
            }
            let mut src_dirs = Vec::with_capacity(f_cnt);
            let mut min_norm = f64::INFINITY;
            for f in 0..f_cnt {
                let raw = vec3_sub(
                    mat4_trans(&source.frames[f][s_c]),
                    mat4_trans(&source.frames[f][s_t]),
                );
                let conv = mat3_mul_vec3(&conversion, raw);
                let n = vec3_norm(conv);
                if n < min_norm {
                    min_norm = n;
                }
                src_dirs.push(vec3_scale(conv, 1.0 / n.max(1e-18)));
            }
            if min_norm < 1e-9 {
                continue;
            }
            let tb_r_t = mat3_transpose(&tbind_rot[i]);
            let wr = world_rot.get_mut(&i).unwrap();
            for f in 0..f_cnt {
                let rel = mat3_mul(&wr[f], &tb_r_t);
                let obs = vec3_normalize(mat3_mul_vec3(&rel, bind_dir));
                let align = shortest_arc_one(obs, src_dirs[f]);
                wr[f] = mat3_mul(&align, &wr[f]);
            }
        }
    }

    // 5. Pelvis displacement
    let sp = mapping["Bip001Pelvis"];
    let sl = mapping["Bip001LFoot"];
    let sr = mapping["Bip001RFoot"];
    let s_up = mat3_col(&source_basis, 1);
    let t_up = mat3_col(&target_basis, 1);
    let s_mid = vec3_scale(
        vec3_add(mat4_trans(&source.rest[sl]), mat4_trans(&source.rest[sr])),
        0.5,
    );
    let source_leg = vec3_dot(vec3_sub(mat4_trans(&source.rest[sp]), s_mid), s_up);
    let t_mid = vec3_scale(
        vec3_add(tbind_pos[tidx["Bip001LFoot"]], tbind_pos[tidx["Bip001RFoot"]]),
        0.5,
    );
    let target_leg = vec3_dot(vec3_sub(tbind_pos[tidx["Bip001Pelvis"]], t_mid), t_up);
    let height_scale = opts.fixed_scale.unwrap_or(target_leg / source_leg);

    let rest_pelvis = mat4_trans(&source.rest[sp]);
    let pelvis_0 = mat4_trans(&source.frames[0][sp]);
    let origin_ref = if opts.preserve_origin && !opts.in_place {
        rest_pelvis
    } else {
        pelvis_0
    };
    let disp_basis = if opts.fixed_scale.is_some() || opts.preserve_origin {
        canonical_world_basis(&target_basis)
    } else {
        target_basis
    };

    let mut displacement = Vec::with_capacity(f_cnt);
    for f in 0..f_cnt {
        let p_f = mat4_trans(&source.frames[f][sp]);
        let mut comps = mat3_mul_vec3(&source_basis_t, vec3_sub(p_f, origin_ref));
        comps[1] = vec3_dot(vec3_sub(p_f, rest_pelvis), s_up);
        if opts.in_place {
            comps[0] = 0.0;
            comps[2] = 0.0;
        }
        displacement.push(vec3_scale(mat3_mul_vec3(&disp_basis, comps), height_scale));
    }

    // FK across skeleton order
    let n_bones = skeleton.names.len();
    let mut local = vec![skeleton.local_bind.clone(); f_cnt];
    let mut world = vec![vec![[ [0.0; 4]; 4 ]; n_bones]; f_cnt];
    let pelvis_index = tidx["Bip001Pelvis"];

    for (i, &p) in skeleton.parents.iter().enumerate() {
        let rot_track = world_rot.get(&i);
        for f in 0..f_cnt {
            let mut w = if p < 0 {
                local[f][i]
            } else {
                mat4_mul(&world[f][p as usize], &local[f][i])
            };
            if let Some(rots) = rot_track {
                let r = rots[f];
                for row in 0..3 {
                    for col in 0..3 {
                        w[row][col] = r[row][col];
                    }
                }
                if i == pelvis_index {
                    w[0][3] = tbind_pos[i][0] + displacement[f][0];
                    w[1][3] = tbind_pos[i][1] + displacement[f][1];
                    w[2][3] = tbind_pos[i][2] + displacement[f][2];
                }
                local[f][i] = if p >= 0 {
                    mat4_mul(&mat4_inv_affine(&world[f][p as usize]), &w)
                } else {
                    w
                };
            }
            world[f][i] = w;
        }
    }

    if opts.foot_ik {
        solve_foot_locking_ik(
            skeleton,
            &mut world,
            &mut local,
            &source.frames,
            &source.rest,
            &mapping,
            s_up,
            &target_basis,
            target_leg / source_leg,
            height_scale,
            opts.in_place,
        );
    }

    let mut mapped_indices: Vec<usize> = world_rot.keys().copied().collect();
    mapped_indices.sort_unstable();

    let mut tracks: HashMap<String, Track> = HashMap::new();
    for i in mapped_indices {
        let mut quats: Vec<[f64; 4]> = (0..f_cnt)
            .map(|f| mat3_to_quat(&mat4_rot(&local[f][i])))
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
        let rot_rounded: Vec<[f64; 4]> = quats
            .into_iter()
            .map(|q| {
                [
                    round_n(q[0], 1e7),
                    round_n(q[1], 1e7),
                    round_n(q[2], 1e7),
                    round_n(q[3], 1e7),
                ]
            })
            .collect();
        let translation = if i == pelvis_index {
            Some(
                (0..f_cnt)
                    .map(|f| {
                        let t = mat4_trans(&local[f][i]);
                        [
                            round_n(t[0], 1e5),
                            round_n(t[1], 1e5),
                            round_n(t[2], 1e5),
                        ]
                    })
                    .collect(),
            )
        } else {
            None
        };
        tracks.insert(
            skeleton.names[i].clone(),
            Track {
                rotation: Some(rot_rounded),
                translation,
            },
        );
    }

    let mut morphs_out: HashMap<String, Vec<f32>> = HashMap::new();
    for (ch, arr) in &source.morphs {
        if arr.len() != f_cnt {
            continue;
        }
        let max_v = arr.iter().copied().fold(0.0_f32, f32::max);
        if max_v > 1e-4 {
            let rounded: Vec<f32> = arr
                .iter()
                .map(|&v| ((v.clamp(0.0, 1.0) as f64 * 1e4).round() / 1e4) as f32)
                .collect();
            morphs_out.insert(ch.clone(), rounded);
        }
    }
    if !morphs_out.contains_key("A") {
        if let Some(jaw_idx) = source
            .names
            .iter()
            .position(|nm| matches!(normalize_name(nm).as_str(), "jaw" | "chin" | "顎"))
        {
            let r_rest_t = mat3_transpose(&rotation_of(&source.rest[jaw_idx]));
            let mut jaw_vals = Vec::with_capacity(f_cnt);
            let mut max_j = 0.0_f64;
            for f in 0..f_cnt {
                let jd = mat3_mul(&rotation_of(&source.frames[f][jaw_idx]), &r_rest_t);
                let tr = (jd[0][0] + jd[1][1] + jd[2][2]).clamp(-1.0, 3.0);
                let ang_deg = (0.5 * (tr - 1.0)).clamp(-1.0, 1.0).acos().to_degrees();
                let v = ((ang_deg - 1.5) / 22.0).clamp(0.0, 1.0);
                if v > max_j {
                    max_j = v;
                }
                jaw_vals.push(((v * 1e4).round() / 1e4) as f32);
            }
            if max_j > 0.02 {
                morphs_out.insert("A".to_string(), jaw_vals);
            }
        }
    }

    let clip = Clip {
        format: FORMAT_NAME.to_string(),
        version: 1,
        name: opts.name.to_string(),
        fps: source.fps,
        loop_anim: opts.loop_anim,
        frame_count: f_cnt,
        tracks,
        morphs: morphs_out,
        gaze_yaw: None,
        gentle_smile: 0.0,
    };

    let used: HashSet<usize> = mapping.values().copied().collect();
    let info = RetargetInfo {
        mapped: mapping
            .iter()
            .map(|(t, &s)| (t.clone(), source.names[s].clone()))
            .collect(),
        height_scale,
        conversion_det: mat3_det(&conversion),
        unmapped_source: source
            .names
            .iter()
            .enumerate()
            .filter(|(i, _)| !used.contains(i))
            .map(|(_, nm)| nm.clone())
            .collect(),
    };
    Ok((clip, info))
}

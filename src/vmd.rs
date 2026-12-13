use crate::face_morph;
use crate::math::{
    mat3_mul, mat3_mul_vec3, mat4_from_rt, quat_to_mat3, vec3_add, vec3_dot, vec3_norm,
    vec3_normalize, vec3_scale, vec3_sub, Mat3, Mat4, Vec3, MAT3_IDENTITY, MAT4_IDENTITY,
};
use crate::retarget::{shortest_arc_one, MotionSource};
use anyhow::{bail, Context, Result};
use encoding_rs::SHIFT_JIS;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

pub const FPS: f64 = 30.0;
pub const MAX_FRAMES: usize = 18_000;
pub const MAX_KEYS: usize = 2_000_000;

struct MmdSkeletonTable {
    names: Vec<String>,
    parents: Vec<i32>,
    rest: Vec<Vec3>,
    index: HashMap<String, usize>,
}

fn build_mmd_skeleton() -> MmdSkeletonTable {
    let mut raw: Vec<(String, Option<String>, Vec3)> = vec![
        ("全ての親".into(), None, [0.0, 0.0, 0.0]),
        ("センター".into(), Some("全ての親".into()), [0.0, 8.0, 0.0]),
        ("グルーブ".into(), Some("センター".into()), [0.0, 8.2, 0.0]),
        ("腰".into(), Some("グルーブ".into()), [0.0, 12.0, 0.1]),
        ("下半身".into(), Some("腰".into()), [0.0, 12.0, 0.0]),
        ("上半身".into(), Some("腰".into()), [0.0, 12.0, 0.0]),
        ("上半身2".into(), Some("上半身".into()), [0.0, 13.6, -0.1]),
        ("上半身3".into(), Some("上半身2".into()), [0.0, 14.8, 0.0]),
        ("首".into(), Some("上半身3".into()), [0.0, 16.4, 0.2]),
        ("頭".into(), Some("首".into()), [0.0, 17.3, 0.1]),
    ];

    let fingers: [(&str, [&str; 3], f64); 5] = [
        ("親指", ["０", "１", "２"], 0.55),
        ("人指", ["１", "２", "３"], 0.25),
        ("中指", ["１", "２", "３"], 0.0),
        ("薬指", ["１", "２", "３"], -0.22),
        ("小指", ["１", "２", "３"], -0.42),
    ];

    for (jp, sx) in [("左", 1.0_f64), ("右", -1.0_f64)] {
        let arm = [0.80 * sx, -0.60, 0.0];
        let shoulder = [1.6 * sx, 15.6, 0.2];
        let elbow = vec3_add(shoulder, vec3_scale(arm, 2.6));
        let wrist = vec3_add(shoulder, vec3_scale(arm, 5.0));

        raw.push((
            format!("{jp}肩"),
            Some("上半身3".into()),
            [0.35 * sx, 15.9, 0.2],
        ));
        raw.push((format!("{jp}腕"), Some(format!("{jp}肩")), shoulder));
        raw.push((
            format!("{jp}腕捩"),
            Some(format!("{jp}腕")),
            vec3_add(shoulder, vec3_scale(arm, 1.5)),
        ));
        raw.push((format!("{jp}ひじ"), Some(format!("{jp}腕捩")), elbow));
        raw.push((
            format!("{jp}手捩"),
            Some(format!("{jp}ひじ")),
            vec3_add(elbow, vec3_scale(arm, 1.4)),
        ));
        raw.push((format!("{jp}手首"), Some(format!("{jp}手捩")), wrist));

        for (finger, digits, z_off) in &fingers {
            let mut parent = format!("{jp}手首");
            for (j, digit) in digits.iter().enumerate() {
                let mut pos = vec3_add(wrist, vec3_scale(arm, 0.5 + 0.35 * j as f64));
                pos[2] -= *z_off;
                let fname = format!("{jp}{finger}{digit}");
                raw.push((fname.clone(), Some(parent), pos));
                parent = fname;
            }
        }

        raw.push((
            format!("{jp}足"),
            Some("下半身".into()),
            [0.9 * sx, 11.2, 0.0],
        ));
        raw.push((
            format!("{jp}ひざ"),
            Some(format!("{jp}足")),
            [0.9 * sx, 6.1, -0.2],
        ));
        raw.push((
            format!("{jp}足首"),
            Some(format!("{jp}ひざ")),
            [0.9 * sx, 1.0, 0.3],
        ));
        raw.push((
            format!("{jp}つま先"),
            Some(format!("{jp}足首")),
            [0.9 * sx, 0.0, -1.4],
        ));
        raw.push((
            format!("{jp}足ＩＫ"),
            Some("全ての親".into()),
            [0.9 * sx, 1.0, 0.3],
        ));
        raw.push((
            format!("{jp}つま先ＩＫ"),
            Some(format!("{jp}足ＩＫ")),
            [0.9 * sx, 0.0, -1.4],
        ));
    }

    let mut names = Vec::with_capacity(raw.len());
    let mut index = HashMap::with_capacity(raw.len());
    let mut rest = Vec::with_capacity(raw.len());
    for (i, (nm, _, pos)) in raw.iter().enumerate() {
        names.push(nm.clone());
        index.insert(nm.clone(), i);
        rest.push(*pos);
    }
    let parents: Vec<i32> = raw
        .iter()
        .map(|(_, p, _)| p.as_ref().map(|pn| index[pn] as i32).unwrap_or(-1))
        .collect();

    MmdSkeletonTable {
        names,
        parents,
        rest,
        index,
    }
}

fn decode_name(raw: &[u8]) -> String {
    let nul_pos = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let slice = &raw[..nul_pos];
    let (decoded, _, _) = SHIFT_JIS.decode(slice);
    let mut name = decoded.into_owned();
    if let Some(last) = name.chars().last() {
        if let Some(d) = last.to_digit(10) {
            let prefix_len = name.len() - last.len_utf8();
            let prefix = &name[..prefix_len];
            if prefix.ends_with('指') {
                let full = ['０', '１', '２', '３', '４', '５', '６', '７', '８', '９'][d as usize];
                name = format!("{prefix}{full}");
            }
        }
    }
    match name.as_str() {
        "左足IK" => "左足ＩＫ".to_string(),
        "右足IK" => "右足ＩＫ".to_string(),
        "左つま先IK" => "左つま先ＩＫ".to_string(),
        "右つま先IK" => "右つま先ＩＫ".to_string(),
        "左親指0" => "左親指０".to_string(),
        "右親指0" => "右親指０".to_string(),
        _ => name,
    }
}

#[derive(Default, Clone)]
struct RawKey {
    frame: u32,
    seq: usize,
    offset: Vec3,
    rotation: [f64; 4],
    curve: [f64; 16],
}

#[derive(Clone)]
pub struct VmdTrack {
    pub frames: Vec<u32>,
    pub offsets: Vec<Vec3>,
    pub rotations: Vec<[f64; 4]>,
    pub curves: Vec<[f64; 16]>,
}

impl VmdTrack {
    fn from_raw(mut keys: Vec<RawKey>) -> Self {
        keys.sort_by_key(|k| (k.frame, k.seq));
        let mut dedup: Vec<RawKey> = Vec::with_capacity(keys.len());
        for k in keys {
            if let Some(last) = dedup.last_mut() {
                if last.frame == k.frame {
                    *last = k;
                    continue;
                }
            }
            dedup.push(k);
        }
        let mut frames = Vec::with_capacity(dedup.len());
        let mut offsets = Vec::with_capacity(dedup.len());
        let mut rotations = Vec::with_capacity(dedup.len());
        let mut curves = Vec::with_capacity(dedup.len());
        for k in dedup {
            frames.push(k.frame);
            offsets.push(k.offset);
            let q = k.rotation;
            let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
            if n > 1e-6 {
                rotations.push([q[0] / n, q[1] / n, q[2] / n, q[3] / n]);
            } else {
                rotations.push([0.0, 0.0, 0.0, 1.0]);
            }
            curves.push(k.curve);
        }
        Self {
            frames,
            offsets,
            rotations,
            curves,
        }
    }

    fn sample(&self, frame: u32) -> (Vec3, [f64; 4]) {
        let len = self.frames.len();
        if len == 1 {
            return (self.offsets[0], self.rotations[0]);
        }
        let right = self.frames.partition_point(|&f| f <= frame).clamp(1, len - 1);
        let left = right - 1;
        let span = (self.frames[right] - self.frames[left]).max(1) as f64;
        let u = ((frame as f64 - self.frames[left] as f64) / span).clamp(0.0, 1.0);
        let c = &self.curves[right];
        let mut offset = [0.0; 3];
        for ch in 0..3 {
            let w = bezier(u, c[ch], c[4 + ch], c[8 + ch], c[12 + ch]);
            offset[ch] =
                self.offsets[left][ch] + (self.offsets[right][ch] - self.offsets[left][ch]) * w;
        }
        let rw = bezier(u, c[3], c[7], c[11], c[15]);
        let rot = slerp(self.rotations[left], self.rotations[right], rw);
        (offset, rot)
    }
}

pub fn bezier(u: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..24 {
        let s = 0.5 * (lo + hi);
        let om = 1.0 - s;
        let x = 3.0 * om * om * s * x1 + 3.0 * om * s * s * x2 + s * s * s;
        if x < u {
            lo = s;
        } else {
            hi = s;
        }
    }
    let s = 0.5 * (lo + hi);
    let om = 1.0 - s;
    3.0 * om * om * s * y1 + 3.0 * om * s * s * y2 + s * s * s
}

pub fn slerp(a: [f64; 4], mut b: [f64; 4], t: f64) -> [f64; 4] {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        dot = -dot;
    }
    let dot = dot.clamp(0.0, 1.0);
    let theta = dot.acos();
    let sin = theta.sin();
    let (wa, wb) = if sin < 1e-6 {
        (1.0 - t, t)
    } else {
        (((1.0 - t) * theta).sin() / sin, (t * theta).sin() / sin)
    };
    let mut q = [
        a[0] * wa + b[0] * wb,
        a[1] * wa + b[1] * wb,
        a[2] * wa + b[2] * wb,
        a[3] * wa + b[3] * wb,
    ];
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n > 0.0 {
        q[0] /= n;
        q[1] /= n;
        q[2] /= n;
        q[3] /= n;
    }
    q
}

#[inline]
fn read_u32_le(data: &[u8], pos: &mut usize) -> Option<u32> {
    let slice = data.get(*pos..*pos + 4)?;
    *pos += 4;
    Some(u32::from_le_bytes(slice.try_into().unwrap()))
}

#[inline]
fn read_f32_le(data: &[u8], pos: usize) -> f32 {
    f32::from_le_bytes(data[pos..pos + 4].try_into().unwrap())
}

pub struct VmdMotion {
    pub tracks: HashMap<String, VmdTrack>,
    pub eye_tracks: HashMap<String, VmdTrack>,
    pub morph_keys: HashMap<String, (Vec<f64>, Vec<f64>)>,
    pub ik_switch: HashMap<String, Vec<(u32, bool)>>,
    pub first: u32,
    pub last: u32,
}

impl VmdMotion {
    pub fn load(path: &Path) -> Result<Self> {
        let data = fs::read(path).with_context(|| format!("failed to read VMD {}", path.display()))?;
        Self::from_bytes(&data)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut pos = if data.starts_with(b"Vocaloid Motion Data 0002") {
            50usize
        } else if data.starts_with(b"Vocaloid Motion Data file") {
            40usize
        } else {
            bail!("不是 VMD 檔案");
        };

        let skel = build_mmd_skeleton();
        let count = read_u32_le(data, &mut pos).context("VMD 檔頭不完整")? as usize;
        if count > MAX_KEYS || pos + count * 111 > data.len() {
            bail!("VMD 骨骼關鍵幀數量不合理");
        }

        let mut raw_tracks: HashMap<String, Vec<RawKey>> = HashMap::new();
        let mut raw_eyes: HashMap<String, Vec<RawKey>> = HashMap::new();

        for seq in 0..count {
            let name = decode_name(&data[pos..pos + 15]);
            let frame = u32::from_le_bytes(data[pos + 15..pos + 19].try_into().unwrap());
            let px = read_f32_le(data, pos + 19) as f64;
            let py = read_f32_le(data, pos + 23) as f64;
            let pz = read_f32_le(data, pos + 27) as f64;
            let qx = read_f32_le(data, pos + 31) as f64;
            let qy = read_f32_le(data, pos + 35) as f64;
            let qz = read_f32_le(data, pos + 39) as f64;
            let qw = read_f32_le(data, pos + 43) as f64;
            let mut curve = [0.0_f64; 16];
            for ci in 0..16 {
                curve[ci] = data[pos + 47 + ci] as f64 / 127.0;
            }
            pos += 111;

            let vals = [px, py, pz, qx, qy, qz, qw];
            if matches!(name.as_str(), "両目" | "左目" | "右目") {
                if vals.iter().all(|v| v.is_finite()) {
                    raw_eyes.entry(name).or_default().push(RawKey {
                        frame,
                        seq,
                        offset: [px, py, pz],
                        rotation: [qx, qy, qz, qw],
                        curve,
                    });
                }
                continue;
            }
            if !skel.index.contains_key(&name) {
                continue;
            }
            if !vals.iter().all(|v| v.is_finite()) || px.abs().max(py.abs()).max(pz.abs()) > 1e5 {
                bail!("{name} 的關鍵幀含無效數值");
            }
            raw_tracks.entry(name).or_default().push(RawKey {
                frame,
                seq,
                offset: [px, py, pz],
                rotation: [qx, qy, qz, qw],
                curve,
            });
        }

        if raw_tracks.is_empty() {
            bail!("VMD 內沒有可用的身體骨骼動作（可能是鏡頭或表情檔）");
        }

        let tracks: HashMap<String, VmdTrack> = raw_tracks
            .into_iter()
            .map(|(k, v)| (k, VmdTrack::from_raw(v)))
            .collect();
        let eye_tracks: HashMap<String, VmdTrack> = raw_eyes
            .into_iter()
            .map(|(k, v)| (k, VmdTrack::from_raw(v)))
            .collect();

        let first = tracks.values().map(|t| t.frames[0]).min().unwrap_or(0);
        let last = tracks
            .values()
            .map(|t| *t.frames.last().unwrap())
            .max()
            .unwrap_or(0);

        let mut morph_keys: HashMap<String, (Vec<f64>, Vec<f64>)> = HashMap::new();
        let mut ik_switch: HashMap<String, Vec<(u32, bool)>> = HashMap::new();

        if let Some(m_cnt_u) = read_u32_le(data, &mut pos) {
            let m_cnt = m_cnt_u as usize;
            if m_cnt <= MAX_KEYS && pos + m_cnt * 23 <= data.len() {
                let mut raw_m: HashMap<String, Vec<(u32, usize, f64)>> = HashMap::new();
                for seq in 0..m_cnt {
                    let mname = decode_name(&data[pos..pos + 15]);
                    let mframe = u32::from_le_bytes(data[pos + 15..pos + 19].try_into().unwrap());
                    let mweight = read_f32_le(data, pos + 19) as f64;
                    pos += 23;
                    if !mname.is_empty() && mweight.is_finite() {
                        raw_m.entry(mname).or_default().push((mframe, seq, mweight));
                    }
                }
                for (mname, mut list) in raw_m {
                    list.sort_by_key(|k| (k.0, k.1));
                    let mut dedup: Vec<(u32, usize, f64)> = Vec::with_capacity(list.len());
                    for k in list {
                        if let Some(last) = dedup.last_mut() {
                            if last.0 == k.0 {
                                *last = k;
                                continue;
                            }
                        }
                        dedup.push(k);
                    }
                    let mf: Vec<f64> = dedup.iter().map(|k| k.0 as f64).collect();
                    let mw: Vec<f64> = dedup.iter().map(|k| k.2).collect();
                    morph_keys.insert(mname, (mf, mw));
                }

                // Skip camera (61B), light (28B), self-shadow (9B)
                let mut ok = true;
                for size in [61usize, 28, 9] {
                    if let Some(n) = read_u32_le(data, &mut pos) {
                        let skip = (n as usize).saturating_mul(size);
                        if pos + skip <= data.len() {
                            pos += skip;
                        } else {
                            ok = false;
                            break;
                        }
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    if let Some(n_ik) = read_u32_le(data, &mut pos) {
                        for _ in 0..n_ik {
                            if pos + 9 > data.len() {
                                break;
                            }
                            let frame = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
                            let m = u32::from_le_bytes(data[pos + 5..pos + 9].try_into().unwrap()) as usize;
                            pos += 9;
                            if pos + m * 21 > data.len() {
                                break;
                            }
                            for _ in 0..m {
                                let name = decode_name(&data[pos..pos + 20]);
                                let enabled = data[pos + 20] != 0;
                                pos += 21;
                                ik_switch.entry(name).or_default().push((frame, enabled));
                            }
                        }
                    }
                }
            }
        }

        Ok(Self {
            tracks,
            eye_tracks,
            morph_keys,
            ik_switch,
            first,
            last,
        })
    }

    fn ik_enabled(&self, name: &str, frames: &[u32]) -> Vec<bool> {
        let mut enabled = vec![true; frames.len()];
        if let Some(list) = self.ik_switch.get(name) {
            let mut sorted = list.clone();
            sorted.sort_by_key(|k| k.0);
            for (kframe, state) in sorted {
                for (i, &f) in frames.iter().enumerate() {
                    if f >= kframe {
                        enabled[i] = state;
                    }
                }
            }
        }
        enabled
    }

    fn sample_morphs(&self, frames: &[u32]) -> HashMap<String, Vec<f32>> {
        let f_cnt = frames.len();
        let mut channels: HashMap<String, Vec<f64>> = HashMap::new();

        for (mname, (mf, mw)) in &self.morph_keys {
            let targets = face_morph::map_vmd_morph_name(mname);
            if targets.is_empty() || mf.is_empty() {
                continue;
            }
            let mut vals = vec![0.0_f64; f_cnt];
            let mut max_v = 0.0_f64;
            for (fi, &fr) in frames.iter().enumerate() {
                let v = if mf.len() == 1 {
                    mw[0]
                } else {
                    interp_1d(fr as f64, mf, mw)
                }
                .clamp(0.0, 1.0);
                vals[fi] = v;
                if v > max_v {
                    max_v = v;
                }
            }
            if max_v <= 1e-4 {
                continue;
            }
            for &(ch_name, scale) in targets {
                let entry = channels
                    .entry(ch_name.to_string())
                    .or_insert_with(|| vec![0.0_f64; f_cnt]);
                for fi in 0..f_cnt {
                    let cur = (vals[fi] * scale as f64).clamp(0.0, 1.0);
                    entry[fi] = (entry[fi] + cur).clamp(0.0, 1.0);
                }
            }
        }

        if !self.eye_tracks.is_empty() {
            let eye_both: Vec<Mat3> = if let Some(tr) = self.eye_tracks.get("両目") {
                frames.iter().map(|&f| quat_to_mat3(tr.sample(f).1)).collect()
            } else {
                vec![MAT3_IDENTITY; f_cnt]
            };
            let lr: Vec<&VmdTrack> = ["左目", "右目"]
                .iter()
                .filter_map(|&k| self.eye_tracks.get(k))
                .collect();

            let mut pl_vec = vec![0.0_f64; f_cnt];
            let mut pr_vec = vec![0.0_f64; f_cnt];
            let mut max_pl = 0.0_f64;
            let mut max_pr = 0.0_f64;

            for (fi, &fr) in frames.iter().enumerate() {
                let g = if !lr.is_empty() {
                    let mut sum = [0.0; 3];
                    for tr in &lr {
                        let r_e = mat3_mul(&eye_both[fi], &quat_to_mat3(tr.sample(fr).1));
                        let dir = mat3_mul_vec3(&r_e, [0.0, 0.0, -1.0]);
                        sum = vec3_add(sum, dir);
                    }
                    vec3_scale(sum, 1.0 / lr.len() as f64)
                } else {
                    mat3_mul_vec3(&eye_both[fi], [0.0, 0.0, -1.0])
                };
                let yaw_deg = g[0].atan2((-g[2]).max(1e-6)).to_degrees();
                let pl = (yaw_deg / 18.0).clamp(0.0, 1.0);
                let pr = (-yaw_deg / 18.0).clamp(0.0, 1.0);
                pl_vec[fi] = pl;
                pr_vec[fi] = pr;
                if pl > max_pl {
                    max_pl = pl;
                }
                if pr > max_pr {
                    max_pr = pr;
                }
            }
            if max_pl > 1e-4 {
                let entry = channels
                    .entry("Pupil_L".to_string())
                    .or_insert_with(|| vec![0.0_f64; f_cnt]);
                for fi in 0..f_cnt {
                    entry[fi] = entry[fi].max(pl_vec[fi]);
                }
            }
            if max_pr > 1e-4 {
                let entry = channels
                    .entry("Pupil_R".to_string())
                    .or_insert_with(|| vec![0.0_f64; f_cnt]);
                for fi in 0..f_cnt {
                    entry[fi] = entry[fi].max(pr_vec[fi]);
                }
            }
        }

        let mut out = HashMap::new();
        for (k, v) in channels {
            let max_v = v.iter().copied().fold(0.0_f64, f64::max);
            if max_v > 1e-4 {
                out.insert(k, v.into_iter().map(|x| x as f32).collect());
            }
        }
        out
    }

    pub fn sample(&self) -> Result<MotionSource> {
        let skel = build_mmd_skeleton();
        let f_cnt = (self.last - self.first + 1) as usize;
        if f_cnt > MAX_FRAMES {
            bail!("動作過長：{f_cnt} 幀，上限 {MAX_FRAMES}");
        }
        let frames_u32: Vec<u32> = (self.first..=self.last).collect();
        let n_bones = skel.names.len();

        let mut world = vec![vec![MAT4_IDENTITY; n_bones]; f_cnt];
        let mut key_rot: HashMap<&str, Vec<Mat3>> = HashMap::new();

        for (i, name) in skel.names.iter().enumerate() {
            let track = self.tracks.get(name);
            let mut rots = Vec::with_capacity(f_cnt);
            let p = skel.parents[i];
            for (fi, &fr) in frames_u32.iter().enumerate() {
                let (off, q) = match track {
                    Some(tr) => tr.sample(fr),
                    None => ([0.0; 3], [0.0, 0.0, 0.0, 1.0]),
                };
                let rot = quat_to_mat3(q);
                rots.push(rot);
                if p < 0 {
                    world[fi][i] = mat4_from_rt(&rot, vec3_add(skel.rest[i], off));
                } else {
                    let pu = p as usize;
                    let pr = [
                        [world[fi][pu][0][0], world[fi][pu][0][1], world[fi][pu][0][2]],
                        [world[fi][pu][1][0], world[fi][pu][1][1], world[fi][pu][1][2]],
                        [world[fi][pu][2][0], world[fi][pu][2][1], world[fi][pu][2][2]],
                    ];
                    let wr = mat3_mul(&pr, &rot);
                    let pt = [world[fi][pu][0][3], world[fi][pu][1][3], world[fi][pu][2][3]];
                    let rel = vec3_add(vec3_sub(skel.rest[i], skel.rest[pu]), off);
                    let wt = vec3_add(pt, mat3_mul_vec3(&pr, rel));
                    world[fi][i] = mat4_from_rt(&wr, wt);
                }
            }
            key_rot.insert(name.as_str(), rots);
        }

        for side in ["左", "右"] {
            let ik_name = format!("{side}足ＩＫ");
            if !self.tracks.contains_key(&ik_name) {
                continue;
            }
            let active = self.ik_enabled(&ik_name, &frames_u32);
            let hip = skel.index[&format!("{side}足")];
            let knee = skel.index[&format!("{side}ひざ")];
            let ankle = skel.index[&format!("{side}足首")];
            let toe = skel.index[&format!("{side}つま先")];
            let ik_idx = skel.index[&ik_name];
            let toe_ik_idx = skel.index[&format!("{side}つま先ＩＫ")];
            let ankle_key = format!("{side}足首");
            let ankle_key_rots = &key_rot[ankle_key.as_str()];

            let upper = vec3_sub(skel.rest[knee], skel.rest[hip]);
            let lower = vec3_sub(skel.rest[ankle], skel.rest[knee]);
            let foot = vec3_sub(skel.rest[toe], skel.rest[ankle]);
            let lu = vec3_norm(upper);
            let ll = vec3_norm(lower);
            let gamma0 = (-vec3_dot(upper, lower) / (lu * ll)).clamp(-1.0, 1.0).acos();
            let min_d = (lu - ll).abs() + 1e-3;
            let max_d = lu + ll - 1e-3;

            for fi in 0..f_cnt {
                if !active[fi] {
                    continue;
                }
                let h = [world[fi][hip][0][3], world[fi][hip][1][3], world[fi][hip][2][3]];
                let ik_pos = [
                    world[fi][ik_idx][0][3],
                    world[fi][ik_idx][1][3],
                    world[fi][ik_idx][2][3],
                ];
                let d_vec = vec3_sub(ik_pos, h);
                let d_len = vec3_norm(d_vec);
                let dist = d_len.clamp(min_d, max_d);
                let d = vec3_scale(d_vec, 1.0 / d_len.max(1e-9));
                let gamma = ((lu * lu + ll * ll - dist * dist) / (2.0 * lu * ll))
                    .clamp(-1.0, 1.0)
                    .acos();
                let phi = -(gamma0 - gamma);
                let (sin_p, cos_p) = phi.sin_cos();
                let rx: Mat3 = [
                    [1.0, 0.0, 0.0],
                    [0.0, cos_p, -sin_p],
                    [0.0, sin_p, cos_p],
                ];
                let rh0 = [
                    [world[fi][hip][0][0], world[fi][hip][0][1], world[fi][hip][0][2]],
                    [world[fi][hip][1][0], world[fi][hip][1][1], world[fi][hip][1][2]],
                    [world[fi][hip][2][0], world[fi][hip][2][1], world[fi][hip][2][2]],
                ];
                let chain = vec3_add(upper, mat3_mul_vec3(&rx, lower));
                let a0 = mat3_mul_vec3(&rh0, chain);
                let rh = mat3_mul(&shortest_arc_one(vec3_normalize(a0), d), &rh0);
                let rk = mat3_mul(&rh, &rx);
                let knee_pos = vec3_add(h, mat3_mul_vec3(&rh, upper));
                let ankle_pos = vec3_add(knee_pos, mat3_mul_vec3(&rk, lower));
                let ra0 = mat3_mul(&rk, &ankle_key_rots[fi]);
                let toe_ik_pos = [
                    world[fi][toe_ik_idx][0][3],
                    world[fi][toe_ik_idx][1][3],
                    world[fi][toe_ik_idx][2][3],
                ];
                let toe_goal_raw = vec3_sub(toe_ik_pos, ankle_pos);
                let tg_len = vec3_norm(toe_goal_raw);
                let cur = mat3_mul_vec3(&ra0, foot);
                let ra = if tg_len > 1e-6 {
                    let tg = vec3_scale(toe_goal_raw, 1.0 / tg_len.max(1e-9));
                    mat3_mul(&shortest_arc_one(vec3_normalize(cur), tg), &ra0)
                } else {
                    ra0
                };
                let toe_pos = vec3_add(ankle_pos, mat3_mul_vec3(&ra, foot));

                world[fi][hip] = mat4_from_rt(&rh, h);
                world[fi][knee] = mat4_from_rt(&rk, knee_pos);
                world[fi][ankle] = mat4_from_rt(&ra, ankle_pos);
                world[fi][toe] = mat4_from_rt(&ra, toe_pos);
            }
        }

        let rest: Vec<Mat4> = skel
            .rest
            .iter()
            .map(|&p| mat4_from_rt(&MAT3_IDENTITY, p))
            .collect();
        let morphs = self.sample_morphs(&frames_u32);

        Ok(MotionSource {
            names: skel.names,
            parents: skel.parents,
            rest,
            frames: world,
            fps: FPS,
            morphs,
        })
    }
}

fn interp_1d(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    let last = xs.len() - 1;
    if x >= xs[last] {
        return ys[last];
    }
    let right = xs.partition_point(|&v| v <= x).clamp(1, last);
    let left = right - 1;
    let span = xs[right] - xs[left];
    if span.abs() < 1e-12 {
        return ys[right];
    }
    let t = (x - xs[left]) / span;
    ys[left] + (ys[right] - ys[left]) * t
}
